//! Microsoft OneDrive (Graph API v1.0) OAuth 2.0 + PKCE file uploader
//! (`ShareX.UploadersLib/FileUploaders/OneDrive.cs`).

use crate::UploadData;
use crate::config::{OneDriveFileInfo, UploadersConfig};
use crate::http::{self, Body, Job, Method};
use crate::oauth::oauth2::{self, OAuth2ClientConfig};
use crate::oauth::{OAuth2ChallengeMethod, OAuth2Info};
use crate::result::UploadResult;
use crate::url;
use serde::{Deserialize, Serialize};
use sharex_l10n::{tr, uploaders as s};

pub const AUTHORIZATION_ENDPOINT: &str = "https://login.microsoftonline.com/common/oauth2/v2.0/authorize";
pub const TOKEN_ENDPOINT: &str = "https://login.microsoftonline.com/common/oauth2/v2.0/token";
pub const GRAPH_API_BASE: &str = "https://graph.microsoft.com";
pub const SCOPE: &str = "offline_access files.readwrite";
pub const CALLBACK_URL: &str = "https://getsharex.com/callback/";
/// The size of each upload session request: Microsoft Graph takes ranges that are a multiple of 320 KiB and under 60 MiB
/// (C# sends 64 MiB, which is neither).
pub const MAX_SEGMENT_SIZE: usize = 180 * 320 * 1024;
const _: () = assert!(MAX_SEGMENT_SIZE % (320 * 1024) == 0 && MAX_SEGMENT_SIZE < 60 * 1024 * 1024);

/// `OneDriveLinkType` (`OneDrive.cs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OneDriveLinkType {
    Embed,
    Read,
    Edit,
}

impl OneDriveLinkType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Embed => "embed",
            Self::Read => "view",
            Self::Edit => "edit",
        }
    }
}

use crate::config::de_null_default;

/// `OneDrivePermission` (`OneDrive.cs`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OneDrivePermission {
    pub link: Option<OneDriveShareableLink>,
}

/// `OneDriveShareableLink` (`OneDrive.cs`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OneDriveShareableLink {
    #[serde(rename = "webUrl", deserialize_with = "de_null_default")]
    pub web_url: String,
    #[serde(rename = "webHtml", deserialize_with = "de_null_default")]
    pub web_html: String,
}

/// `OneDriveFileList` (`OneDrive.cs`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OneDriveFileList {
    #[serde(deserialize_with = "de_null_default")]
    pub value: Vec<OneDriveFileInfo>,
}

/// `OneDriveUploadSession` (`OneDrive.cs`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OneDriveUploadSession {
    #[serde(rename = "uploadUrl", deserialize_with = "de_null_default")]
    pub upload_url: String,
    #[serde(rename = "nextExpectedRanges", deserialize_with = "de_null_default")]
    pub next_expected_ranges: Vec<String>,
}

/// Returns the Microsoft Identity v2.0 OAuth 2.0 + PKCE client configuration for OneDrive.
pub fn oauth2_config() -> OAuth2ClientConfig {
    OAuth2ClientConfig {
        authorization_endpoint: AUTHORIZATION_ENDPOINT.into(),
        token_endpoint: TOKEN_ENDPOINT.into(),
        user_info_endpoint: None,
        scope: SCOPE.into(),
        pkce: Some(OAuth2ChallengeMethod::Sha256),
        extra_auth_params: Vec::new(),
        extra_token_params: Vec::new(),
    }
}

fn oauth2_config_with_token(token_endpoint: &str) -> OAuth2ClientConfig {
    let mut cfg = oauth2_config();
    cfg.token_endpoint = token_endpoint.to_string();
    cfg
}

/// Builds the OneDrive OAuth 2.0 + PKCE authorization URL (`OneDrive.GetAuthorizationURLAsync`).
pub fn authorization_url(info: &mut OAuth2Info) -> String {
    let cfg = oauth2_config();
    oauth2::build_authorization_url(info, &cfg, Some(CALLBACK_URL), None)
}

/// Exchanges an authorization `code` for an OAuth 2.0 token (`OneDrive.GetAccessTokenAsync`).
pub fn exchange_code(job: &Job, errors: &mut Vec<String>, info: &mut OAuth2Info, code: &str) -> bool {
    exchange_code_at(job, errors, info, code, TOKEN_ENDPOINT)
}

/// Exchanges an authorization `code` against a configurable token endpoint, for tests.
pub fn exchange_code_at(
    job: &Job,
    errors: &mut Vec<String>,
    info: &mut OAuth2Info,
    code: &str,
    token_endpoint: &str,
) -> bool {
    let cfg = oauth2_config_with_token(token_endpoint);
    oauth2::exchange_code(job, errors, info, &cfg, code, Some(CALLBACK_URL))
}

/// Refreshes an expired OneDrive access token, preserving the existing `refresh_token` (`OneDrive.RefreshAccessTokenAsync`).
pub fn refresh_token(job: &Job, errors: &mut Vec<String>, info: &mut OAuth2Info) -> bool {
    refresh_token_at(job, errors, info, TOKEN_ENDPOINT)
}

/// Refreshes an expired access token against a configurable token endpoint, for tests.
pub fn refresh_token_at(
    job: &Job,
    errors: &mut Vec<String>,
    info: &mut OAuth2Info,
    token_endpoint: &str,
) -> bool {
    let cfg = oauth2_config_with_token(token_endpoint);
    oauth2::refresh_token(job, errors, info, &cfg)
}

fn check_auth(
    job: &Job,
    errors: &mut Vec<String>,
    auth: Option<&mut OAuth2Info>,
    token_endpoint: &str,
) -> Option<(String, String)> {
    let Some(info) = auth else {
        errors.push(tr(s::UploaderErrors_Login_is_required).into());
        return None;
    };
    let cfg = oauth2_config_with_token(token_endpoint);
    if !oauth2::ensure_authorized(job, errors, info, &cfg, None) {
        return None;
    }
    info.bearer_header()
}

fn encode_item_id(id: &str) -> String {
    // Consumer OneDrive item IDs contain `!` (e.g. `D4B9F1234567890A!105`), which Graph expects literal.
    id.split('!')
        .map(|part| url::url_encode(part, false))
        .collect::<Vec<_>>()
        .join("!")
}

fn folder_path(folder_id: &str) -> String {
    if folder_id.is_empty() {
        "me/drive/root".into()
    } else {
        format!("me/drive/items/{}", encode_item_id(folder_id))
    }
}

/// Lists child folders inside `folder_id` (or root when empty) (`OneDrive.GetPathInfoAsync`).
pub fn get_path_info(
    job: &Job,
    errors: &mut Vec<String>,
    auth: &mut OAuth2Info,
    folder_id: &str,
) -> Option<OneDriveFileList> {
    get_path_info_at(job, errors, auth, folder_id, GRAPH_API_BASE, TOKEN_ENDPOINT)
}

/// Lists child folders against configurable Graph and token endpoints, for tests.
pub fn get_path_info_at(
    job: &Job,
    errors: &mut Vec<String>,
    auth: &mut OAuth2Info,
    folder_id: &str,
    graph_base: &str,
    token_endpoint: &str,
) -> Option<OneDriveFileList> {
    let bearer = check_auth(job, errors, Some(auth), token_endpoint)?;
    let path = folder_path(folder_id);
    let endpoint = format!(
        "{}/v1.0/{path}/children?select=id,name&filter=folder%20ne%20null",
        graph_base.trim_end_matches('/')
    );
    let resp = http::request(job, errors, Method::Get, &endpoint, &[bearer], Body::None)?;
    resp.json_if_success()
}

/// Creates a shareable link against a configurable Graph API base URL, for tests.
pub fn create_shareable_link_at(
    job: &Job,
    errors: &mut Vec<String>,
    auth: &OAuth2Info,
    item_id: &str,
    link_type: OneDriveLinkType,
    graph_base: &str,
) -> Option<String> {
    let bearer = auth.bearer_header()?;
    let endpoint = format!(
        "{}/v1.0/me/drive/items/{}/createLink",
        graph_base.trim_end_matches('/'),
        encode_item_id(item_id)
    );
    let body = serde_json::json!({
        "type": link_type.as_str(),
        "scope": "anonymous",
    })
    .to_string()
    .into_bytes();
    let resp = http::request(
        job,
        errors,
        Method::Post,
        &endpoint,
        &[bearer],
        Body::json(body),
    )?;
    let perm: OneDrivePermission = resp.json_if_success()?;
    perm.link.map(|l| l.web_url).filter(|u| !u.is_empty())
}

fn create_session(
    job: &Job,
    errors: &mut Vec<String>,
    bearer: &(String, String),
    folder_id: &str,
    file_name: &str,
    graph_base: &str,
) -> Option<String> {
    let path = folder_path(folder_id);
    let endpoint = format!(
        "{}/v1.0/{path}:/{}:/createUploadSession",
        graph_base.trim_end_matches('/'),
        url::url_encode(file_name, false)
    );
    let body = serde_json::json!({
        "item": {
            "@microsoft.graph.conflictBehavior": "replace"
        }
    })
    .to_string()
    .into_bytes();
    let resp = http::request(
        job,
        errors,
        Method::Post,
        &endpoint,
        std::slice::from_ref(bearer),
        Body::json(body),
    )?;
    let session: OneDriveUploadSession = resp.json_if_success()?;
    (!session.upload_url.is_empty()).then_some(session.upload_url)
}

/// Uploads `data` as `file_name` to OneDrive (`OneDrive.UploadCoreAsync`).
pub fn upload(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    // The refreshed token goes back to the caller to store (#1799).
    crate::oauth::refreshed::upload_refreshing(crate::oauth::OAuthAccount::OneDrive, config, |auth| upload_with_auth(job, config, auth, data, file_name))
}

/// Uploads to OneDrive with an explicit mutable [`OAuth2Info`] so refreshed tokens can be persisted.
pub fn upload_with_auth(
    job: &Job,
    config: &UploadersConfig,
    auth: Option<&mut OAuth2Info>,
    data: UploadData,
    file_name: &str,
) -> UploadResult {
    upload_at(job, config, auth, data, file_name, GRAPH_API_BASE, TOKEN_ENDPOINT)
}

/// Uploads to OneDrive against configurable Graph and token endpoints, for tests.
pub fn upload_at(
    job: &Job,
    config: &UploadersConfig,
    auth: Option<&mut OAuth2Info>,
    data: UploadData,
    file_name: &str,
    graph_base: &str,
    token_endpoint: &str,
) -> UploadResult {
    upload_with_segment_size_at(job, config, auth, data, file_name, graph_base, token_endpoint, MAX_SEGMENT_SIZE)
}

/// Uploads to OneDrive with a custom segment size and endpoints, for testing chunked uploads and abort handling.
#[allow(clippy::too_many_arguments)]
pub fn upload_with_segment_size_at(
    job: &Job,
    config: &UploadersConfig,
    mut auth: Option<&mut OAuth2Info>,
    data: UploadData,
    file_name: &str,
    graph_base: &str,
    token_endpoint: &str,
    segment_size: usize,
) -> UploadResult {
    let mut result = UploadResult::default();
    let Some(bearer) = check_auth(job, &mut result.errors, auth.as_deref_mut(), token_endpoint) else {
        return result;
    };

    let meta_job = job.without_progress();
    let Some(session_url) = create_session(
        &meta_job,
        &mut result.errors,
        &bearer,
        &config.onedrive_v2_selected_folder.id,
        file_name,
        graph_base,
    ) else {
        return result;
    };

    let total = data.len();
    let step = segment_size.max(1) as u64;
    let content_type = http::mime_type(file_name);
    let mut position = 0u64;
    let last_resp = loop {
        let end_exclusive = (position.saturating_add(step)).min(total);
        let headers = if end_exclusive > position {
            vec![(
                "Content-Range".to_string(),
                format!("bytes {position}-{}/{total}", end_exclusive - 1),
            )]
        } else {
            Vec::new()
        };
        let body = Body::StreamRange { data: data.clone(), content_type: Some(content_type.clone()), position, len: end_exclusive - position };
        let resp = http::request(job, &mut result.errors, Method::Put, &session_url, &headers, body);
        match resp {
            Some(r) if r.is_success() => {
                position = end_exclusive;
                if position >= total {
                    break r;
                }
            }
            maybe_resp => {
                if let Some(r) = maybe_resp {
                    result.record_response(r);
                }
                if !job.is_cancelled() {
                    let mut ignored = Vec::new();
                    let _ = http::request(&meta_job, &mut ignored, Method::Delete, &session_url, &[], Body::None);
                }
                return result;
            }
        }
    };

    result.record_response(last_resp);
    if let Ok(upload_info) = serde_json::from_str::<OneDriveFileInfo>(&result.response)
        && !upload_info.id.is_empty()
    {
        result.is_success = true;
        if config.onedrive_auto_create_shareable_link {
            if let Some(oauth) = auth.as_deref() {
                let link_type = if config.onedrive_use_direct_link {
                    OneDriveLinkType::Embed
                } else {
                    OneDriveLinkType::Read
                };
                if let Some(link) =
                    create_shareable_link_at(&meta_job, &mut result.errors, oauth, &upload_info.id, link_type, graph_base)
                {
                    result.url = link;
                }
            }
        } else {
            result.url = upload_info.web_url.unwrap_or_default();
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use crate::oauth::OAuth2Token;
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::sync::Mutex;
    use crate::test_server::serve_sequence;
    use std::thread;

    #[test]
    fn onedrive_oauth_pkce_refresh_and_path_info() {
        let mut auth = OAuth2Info::new("od-cid", "od-sec");
        let auth_url = authorization_url(&mut auth);
        assert!(auth_url.starts_with(AUTHORIZATION_ENDPOINT), "{auth_url}");
        assert!(auth_url.contains("scope=offline_access+files.readwrite"), "{auth_url}");
        assert!(auth_url.contains("code_challenge="), "{auth_url}");
        assert!(auth_url.contains("code_challenge_method=S256"), "{auth_url}");
        let verifier = auth.proof.as_ref().unwrap().code_verifier.clone();

        let (base, recorded) = serve_sequence::<String>(vec![
            (
                "200 OK",
                r#"{"access_token":"od-tok-1","refresh_token":"od-ref-1","expires_in":3600,"token_type":"Bearer"}"#.into(),
            ),
            // Refresh without replacement refresh_token -> existing preserved
            (
                "200 OK",
                r#"{"access_token":"od-tok-2","expires_in":3600,"token_type":"Bearer"}"#.into(),
            ),
            // GetPathInfoAsync
            (
                "200 OK",
                r#"{"value":[{"id":"fld-1","name":"Screenshots"}]}"#.into(),
            ),
        ]);

        let token_ep = format!("{base}/token");
        let mut errors = Vec::new();
        assert!(exchange_code_at(&Job::default(), &mut errors, &mut auth, "od-code", &token_ep));
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(auth.token.as_ref().unwrap().access_token, "od-tok-1");
        assert!(auth.proof.is_none());

        assert!(refresh_token_at(&Job::default(), &mut errors, &mut auth, &token_ep));
        assert_eq!(auth.token.as_ref().unwrap().access_token, "od-tok-2");
        assert_eq!(auth.token.as_ref().unwrap().refresh_token, "od-ref-1");

        let list = get_path_info_at(&Job::default(), &mut errors, &mut auth, "D4B9F1234567890A!105", &base, &token_ep).unwrap();
        assert_eq!(list.value.len(), 1);
        assert_eq!(list.value[0].id, "fld-1");
        assert_eq!(list.value[0].name, "Screenshots");

        let reqs = recorded.lock().unwrap();
        assert!(reqs[0].contains(&format!("code_verifier={verifier}")), "{}", reqs[0]);
        assert!(reqs[0].contains("grant_type=authorization_code"), "{}", reqs[0]);
        assert!(reqs[1].contains("grant_type=refresh_token") && reqs[1].contains("refresh_token=od-ref-1"), "{}", reqs[1]);
        assert!(
            reqs[2].starts_with("GET /v1.0/me/drive/items/D4B9F1234567890A!105/children?select=id,name&filter=folder%20ne%20null HTTP/1.1"),
            "{}",
            reqs[2]
        );
        assert!(reqs[2].contains("Authorization: Bearer od-tok-2"), "{}", reqs[2]);
    }

    #[test]
    fn onedrive_chunked_upload_embed_link_and_direct_weburl() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let session_url = format!("{base}/upload-session/abc");
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let rec = recorded.clone();
        let responses = vec![
            (
                "200 OK",
                serde_json::json!({ "uploadUrl": session_url, "nextExpectedRanges": null }).to_string(),
            ),
            ("202 Accepted", r#"{"nextExpectedRanges":["5-11"]}"#.into()),
            ("202 Accepted", r#"{"nextExpectedRanges":["10-11"]}"#.into()),
            ("200 OK", r#"{"id":"D4B9F1234567890A!201","name":"clip.bin","webUrl":"https://1drv.ms/item-1"}"#.into()),
            ("200 OK", r#"{"link":{"webUrl":"https://1drv.ms/embed/item-1","webHtml":null}}"#.into()),
            // Second upload: AutoCreateShareableLink = false, custom folder with `!`
            ("200 OK", serde_json::json!({ "uploadUrl": format!("{base}/upload-session/def") }).to_string()),
            ("200 OK", r#"{"id":"item-2","name":"shot.png","webUrl":"https://1drv.ms/item-2"}"#.into()),
            // Third upload: empty 200 OK body `{}` should NOT mark success or call createLink
            ("200 OK", serde_json::json!({ "uploadUrl": format!("{base}/upload-session/empty") }).to_string()),
            ("200 OK", r#"{}"#.into()),
        ];

        thread::spawn(move || {
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let mut content_length = None;
                let mut header_end = None;
                loop {
                    let n = stream.read(&mut tmp).unwrap();
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if header_end.is_none()
                        && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        header_end = Some(pos + 4);
                        let head = String::from_utf8_lossy(&buf[..pos]);
                        for line in head.lines() {
                            if let Some((k, v)) = line.split_once(':')
                                && k.eq_ignore_ascii_case("content-length")
                            {
                                content_length = v.trim().parse::<usize>().ok();
                            }
                        }
                    }
                    if let Some(end) = header_end
                        && buf.len() >= end + content_length.unwrap_or(0)
                    {
                        break;
                    }
                }
                rec.lock().unwrap().push(String::from_utf8_lossy(&buf).into_owned());
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });

        let mut auth = OAuth2Info {
            client_id: "od-cid".into(),
            client_secret: "od-sec".into(),
            token: Some(OAuth2Token {
                access_token: "od-tok".into(),
                refresh_token: "od-ref".into(),
                expires_in: 3600,
                token_type: Some("Bearer".into()),
                scope: Some(String::new()),
                expire_date: Some("2099-01-01T00:00:00Z".into()),
            }),
            proof: None,
            legacy_proof: None,
            secret_ref: None,
        };

        let cfg = UploadersConfig {
            onedrive_auto_create_shareable_link: true,
            onedrive_use_direct_link: true,
            ..Default::default()
        };
        let res = upload_with_segment_size_at(
            &Job::default(),
            &cfg,
            Some(&mut auth),
            UploadData::from(b"0123456789ab".to_vec()),
            "clip.bin",
            &base,
            &format!("{base}/token"),
            5,
        );
        assert!(res.is_success && res.errors.is_empty(), "{:?}", res.errors);
        assert_eq!(res.url, "https://1drv.ms/embed/item-1");

        let cfg2 = UploadersConfig {
            onedrive_v2_selected_folder: OneDriveFileInfo {
                id: "D4B9F1234567890A!105".into(),
                name: "Shots".into(),
                web_url: None,
            },
            onedrive_auto_create_shareable_link: false,
            ..Default::default()
        };
        let res2 = upload_at(
            &Job::default(),
            &cfg2,
            Some(&mut auth),
            UploadData::from(b"PNG".to_vec()),
            "shot.png",
            &base,
            &format!("{base}/token"),
        );
        assert!(res2.is_success && res2.errors.is_empty(), "{:?}", res2.errors);
        assert_eq!(res2.url, "https://1drv.ms/item-2");

        let res3 = upload_at(
            &Job::default(),
            &cfg,
            Some(&mut auth),
            UploadData::from(b"EMPTY".to_vec()),
            "empty.bin",
            &base,
            &format!("{base}/token"),
        );
        assert!(!res3.is_success && res3.url.is_empty());

        let reqs = recorded.lock().unwrap();
        assert_eq!(reqs.len(), 9);
        assert!(reqs[0].starts_with("POST /v1.0/me/drive/root:/clip.bin:/createUploadSession HTTP/1.1"), "{}", reqs[0]);
        assert!(reqs[0].contains(r#"{"item":{"@microsoft.graph.conflictBehavior":"replace"}}"#), "{}", reqs[0]);
        assert!(reqs[1].starts_with("PUT /upload-session/abc HTTP/1.1") && reqs[1].contains("Content-Range: bytes 0-4/12"), "{}", reqs[1]);
        assert!(reqs[2].contains("Content-Range: bytes 5-9/12"), "{}", reqs[2]);
        assert!(reqs[3].contains("Content-Range: bytes 10-11/12"), "{}", reqs[3]);
        assert!(reqs[4].starts_with("POST /v1.0/me/drive/items/D4B9F1234567890A!201/createLink HTTP/1.1"), "{}", reqs[4]);
        assert!(reqs[4].contains(r#""type":"embed""#) && reqs[4].contains(r#""scope":"anonymous""#), "{}", reqs[4]);
        assert!(reqs[5].starts_with("POST /v1.0/me/drive/items/D4B9F1234567890A!105:/shot.png:/createUploadSession HTTP/1.1"), "{}", reqs[5]);
    }

    #[test]
    fn onedrive_segment_failure_deletes_session() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let session_url = format!("{base}/upload-session/fail");
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let rec = recorded.clone();
        let responses = vec![
            ("200 OK", serde_json::json!({ "uploadUrl": session_url }).to_string()),
            ("202 Accepted", r#"{"nextExpectedRanges":["5-9"]}"#.into()),
            ("500 Internal Server Error", r#"{"error":"boom"}"#.into()),
            ("204 No Content", String::new()),
        ];
        thread::spawn(move || {
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let mut content_length = None;
                let mut header_end = None;
                loop {
                    let n = stream.read(&mut tmp).unwrap();
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if header_end.is_none()
                        && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        header_end = Some(pos + 4);
                        let head = String::from_utf8_lossy(&buf[..pos]);
                        for line in head.lines() {
                            if let Some((k, v)) = line.split_once(':')
                                && k.eq_ignore_ascii_case("content-length")
                            {
                                content_length = v.trim().parse::<usize>().ok();
                            }
                        }
                    }
                    if let Some(end) = header_end
                        && buf.len() >= end + content_length.unwrap_or(0)
                    {
                        break;
                    }
                }
                rec.lock().unwrap().push(String::from_utf8_lossy(&buf).into_owned());
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });

        let mut auth = OAuth2Info {
            client_id: "od-cid".into(),
            client_secret: "od-sec".into(),
            token: Some(OAuth2Token {
                access_token: "od-tok".into(),
                refresh_token: "od-ref".into(),
                expires_in: 3600,
                token_type: Some("Bearer".into()),
                scope: Some(String::new()),
                expire_date: Some("2099-01-01T00:00:00Z".into()),
            }),
            proof: None,
            legacy_proof: None,
            secret_ref: None,
        };
        let res = upload_with_segment_size_at(
            &Job::default(),
            &UploadersConfig::default(),
            Some(&mut auth),
            UploadData::from(b"0123456789".to_vec()),
            "fail.bin",
            &base,
            &format!("{base}/token"),
            5,
        );
        assert!(!res.is_success && res.is_error());
        let reqs = recorded.lock().unwrap();
        assert_eq!(reqs.len(), 4);
        assert!(reqs[3].starts_with("DELETE /upload-session/fail HTTP/1.1"), "{}", reqs[3]);
    }

    #[test]
    fn onedrive_config_roundtrip() {
        let cfg = UploadersConfig {
            onedrive_v2_selected_folder: OneDriveFileInfo {
                id: "fld-42".into(),
                name: "Uploads".into(),
                web_url: Some("https://1drv.ms/f/42".into()),
            },
            onedrive_auto_create_shareable_link: false,
            onedrive_use_direct_link: true,
            ..Default::default()
        };
        let json = serde_json::to_value(&cfg).unwrap();
        assert_eq!(json["OneDriveV2SelectedFolder"]["id"], "fld-42");
        assert_eq!(json["OneDriveV2SelectedFolder"]["webUrl"], "https://1drv.ms/f/42");
        assert_eq!(json["OneDriveAutoCreateShareableLink"], false);
        assert_eq!(json["OneDriveUseDirectLink"], true);
        let parsed: UploadersConfig = serde_json::from_value(json).unwrap();
        assert_eq!(parsed.onedrive_v2_selected_folder, cfg.onedrive_v2_selected_folder);
        assert!(!parsed.onedrive_auto_create_shareable_link);
        assert!(parsed.onedrive_use_direct_link);
    }
}
