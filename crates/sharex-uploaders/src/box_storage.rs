//! Box API v2.0 OAuth 2.0 file uploader (`ShareX.UploadersLib/FileUploaders/Box.cs`).

use crate::UploadData;
use crate::config::{BoxFileEntry, BoxShareAccessLevel, UploadersConfig};
use crate::http::{self, Body, Job, Method, Multipart};
use crate::oauth::coordinator::RefreshCoordinator;
use crate::oauth::{OAuth2Info, OAuth2Token};
use crate::result::UploadResult;
use crate::url;
use serde::{Deserialize, Serialize};
use sharex_l10n::{tr, uploaders as s};

pub const AUTHORIZE_URL: &str = "https://www.box.com/api/oauth2/authorize";
pub const TOKEN_URL: &str = "https://www.box.com/api/oauth2/token";
pub const API_BASE: &str = "https://api.box.com";
pub const UPLOAD_BASE: &str = "https://upload.box.com";

use crate::config::de_null_default;

/// `BoxFileInfo` (`Box.cs`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BoxFileInfo {
    #[serde(deserialize_with = "de_null_default")]
    pub entries: Vec<BoxFileEntry>,
}

/// Builds Box's OAuth 2.0 authorization URL (`Box.GetAuthorizationURLAsync`).
pub fn authorization_url(client_id: &str) -> String {
    authorization_url_with(client_id, AUTHORIZE_URL)
}

pub fn authorization_url_with(client_id: &str, authorize_url: &str) -> String {
    url::with_query(
        authorize_url,
        &[("response_type".into(), "code".into()), ("client_id".into(), client_id.into())],
    )
}

/// Exchanges a Box authorization `code` for an access token via multipart form data (`Box.GetAccessTokenAsync`).
pub fn exchange_code(job: &Job, errors: &mut Vec<String>, info: &mut OAuth2Info, code: &str) -> bool {
    exchange_code_at(job, errors, info, code, TOKEN_URL)
}

/// Exchanges a Box authorization `code` against a configurable token endpoint, for tests.
pub fn exchange_code_at(
    job: &Job,
    errors: &mut Vec<String>,
    info: &mut OAuth2Info,
    code: &str,
    token_url: &str,
) -> bool {
    let form = Multipart::new(vec![
        ("grant_type".into(), "authorization_code".into()),
        ("code".into(), code.into()),
        ("client_id".into(), info.client_id.clone()),
        ("client_secret".into(), info.client_secret.clone()),
    ]);
    let Some(resp) = http::request(job, errors, Method::Post, token_url, &[], Body::Multipart(form)) else {
        return false;
    };
    let Some(token) = crate::oauth::oauth2::token_from_response(&resp) else {
        return false;
    };
    info.token = Some(token);
    true
}

/// Refreshes an expired Box access token via multipart form data (`Box.RefreshAccessTokenAsync`).
pub fn refresh_token(job: &Job, errors: &mut Vec<String>, info: &mut OAuth2Info) -> bool {
    refresh_token_at(job, errors, info, TOKEN_URL)
}

/// Refreshes an expired Box access token against a configurable token endpoint, for tests.
pub fn refresh_token_at(
    job: &Job,
    errors: &mut Vec<String>,
    info: &mut OAuth2Info,
    token_url: &str,
) -> bool {
    let Some(token) = refreshed_token(job, errors, info, token_url) else {
        return false;
    };
    info.token = Some(token);
    true
}

/// Refreshes an expired Box access token, sharing the refresh with the uploads that run at the same time (#1810).
///
/// Box takes a refresh token once and gives a new one back, so of the uploads that start with the same expired
/// token only one can refresh it. The uploads that share the settings share the coordinator, so the one that
/// refreshes first gives its token to the others instead of every one of them being refused.
pub fn refresh_token_with_coordinator(
    job: &Job,
    errors: &mut Vec<String>,
    info: &mut OAuth2Info,
    coordinator: &RefreshCoordinator,
) -> bool {
    refresh_token_coordinated(job, errors, info, TOKEN_URL, Some(coordinator))
}

/// The token a refresh of the Box access token gives, or none when the refresh failed.
fn refreshed_token(
    job: &Job,
    errors: &mut Vec<String>,
    info: &OAuth2Info,
    token_url: &str,
) -> Option<OAuth2Token> {
    let existing_refresh = info.refresh_token_value()?;
    refreshed_token_with(job, errors, info, token_url, &existing_refresh)
}

/// The token a refresh of the given refresh token gives, or none when the refresh failed.
fn refreshed_token_with(
    job: &Job,
    errors: &mut Vec<String>,
    info: &OAuth2Info,
    token_url: &str,
    refresh_token: &str,
) -> Option<OAuth2Token> {
    if info.client_id.is_empty() || info.client_secret.is_empty() {
        return None;
    }
    let form = Multipart::new(vec![
        ("grant_type".into(), "refresh_token".into()),
        ("refresh_token".into(), refresh_token.to_string()),
        ("client_id".into(), info.client_id.clone()),
        ("client_secret".into(), info.client_secret.clone()),
    ]);
    let resp = http::request(job, errors, Method::Post, token_url, &[], Body::Multipart(form))?;
    let mut token = crate::oauth::oauth2::token_from_response(&resp)?;
    if token.refresh_token.is_empty() {
        token.refresh_token = refresh_token.to_string();
    }
    Some(token)
}

/// Refreshes the Box access token, taking the token another upload refreshed for the same rotating refresh token
/// when there is one (#1810).
fn refresh_token_coordinated(
    job: &Job,
    errors: &mut Vec<String>,
    info: &mut OAuth2Info,
    token_url: &str,
    coordinator: Option<&RefreshCoordinator>,
) -> bool {
    let Some(coordinator) = coordinator else {
        return refresh_token_at(job, errors, info, token_url);
    };
    let Some(refresh_token) = info.refresh_token_value() else {
        return false;
    };
    let Some(token) = coordinator.refresh(&refresh_token, |token| refreshed_token_with(job, errors, info, token_url, token)) else {
        return false;
    };
    info.token = Some(token);
    true
}

fn check_auth(
    job: &Job,
    errors: &mut Vec<String>,
    auth: Option<&mut OAuth2Info>,
    token_url: &str,
    coordinator: Option<&RefreshCoordinator>,
) -> Option<(String, String)> {
    let Some(info) = auth else {
        errors.push(crate::services::login_required("Box"));
        return None;
    };
    if !info.is_authorized() {
        errors.push(crate::services::login_required("Box"));
        return None;
    }
    if info.token.as_ref().is_some_and(OAuth2Token::is_expired)
        && !refresh_token_coordinated(job, errors, info, token_url, coordinator)
    {
        errors.push(tr(s::UploaderErrors_Refresh_access_token_failed).into());
        return None;
    }
    info.bearer_header()
}

/// Lists items inside a Box folder (`Box.GetFilesAsync`).
pub fn get_files(
    job: &Job,
    errors: &mut Vec<String>,
    auth: &mut OAuth2Info,
    folder_id: &str,
) -> Option<BoxFileInfo> {
    get_files_with_coordinator(job, errors, auth, folder_id, None)
}

/// Lists items inside a Box folder (`Box.GetFilesAsync`), coordinating token refresh with concurrent uploads.
pub fn get_files_with_coordinator(
    job: &Job,
    errors: &mut Vec<String>,
    auth: &mut OAuth2Info,
    folder_id: &str,
    coordinator: Option<&RefreshCoordinator>,
) -> Option<BoxFileInfo> {
    get_files_at_with_coordinator(job, errors, auth, folder_id, API_BASE, TOKEN_URL, coordinator)
}

/// Lists items inside a Box folder against configurable API and token URLs, for tests.
pub fn get_files_at(
    job: &Job,
    errors: &mut Vec<String>,
    auth: &mut OAuth2Info,
    folder_id: &str,
    api_base: &str,
    token_url: &str,
) -> Option<BoxFileInfo> {
    get_files_at_with_coordinator(job, errors, auth, folder_id, api_base, token_url, None)
}

/// Lists items inside a Box folder against configurable API and token URLs with an optional [`RefreshCoordinator`].
pub fn get_files_at_with_coordinator(
    job: &Job,
    errors: &mut Vec<String>,
    auth: &mut OAuth2Info,
    folder_id: &str,
    api_base: &str,
    token_url: &str,
    coordinator: Option<&RefreshCoordinator>,
) -> Option<BoxFileInfo> {
    let bearer = check_auth(job, errors, Some(auth), token_url, coordinator)?;
    let id = if folder_id.is_empty() { "0" } else { folder_id };
    let endpoint = format!("{}/2.0/folders/{}/items", api_base.trim_end_matches('/'), url::url_encode(id, false));
    let resp = http::request(job, errors, Method::Get, &endpoint, &[bearer], Body::None)?;
    resp.json_if_success()
}

/// Creates a shared link against a configurable API base URL, for tests.
pub fn create_shared_link_at(
    job: &Job,
    errors: &mut Vec<String>,
    auth: &OAuth2Info,
    file_id: &str,
    access_level: BoxShareAccessLevel,
    api_base: &str,
) -> Option<String> {
    let bearer = auth.bearer_header()?;
    let endpoint = format!("{}/2.0/files/{}", api_base.trim_end_matches('/'), url::url_encode(file_id, false));
    let access = access_level.name().to_ascii_lowercase();
    let body = serde_json::json!({
        "shared_link": {
            "access": access,
        }
    })
    .to_string()
    .into_bytes();
    let resp = http::request(
        job,
        errors,
        Method::Put,
        &endpoint,
        &[bearer],
        Body::json(body),
    )?;
    let entry: BoxFileEntry = resp.json_if_success()?;
    entry.shared_link.and_then(|s| s.url).filter(|u| !u.is_empty())
}

/// Uploads `data` as `file_name` to Box (`Box.UploadCoreAsync`).
pub fn upload(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    upload_config_at(job, config, data, file_name, UPLOAD_BASE, API_BASE, TOKEN_URL)
}

/// [`upload`] against configurable upload, API and token URLs, for tests: the account in `config`, and the token
/// it refreshed on the result (#1799).
#[doc(hidden)]
pub fn upload_config_at(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str, upload_base: &str, api_base: &str, token_url: &str) -> UploadResult {
    // The refreshed token goes back to the caller to store (#1799).
    crate::oauth::refreshed::upload_refreshing(crate::oauth::OAuthAccount::Box, config, |auth| {
        upload_at(job, config, auth, data, file_name, upload_base, api_base, token_url)
    })
}

/// Uploads to Box with an explicit mutable [`OAuth2Info`] so refreshed tokens can be persisted.
pub fn upload_with_auth(
    job: &Job,
    config: &UploadersConfig,
    auth: Option<&mut OAuth2Info>,
    data: UploadData,
    file_name: &str,
) -> UploadResult {
    upload_at(job, config, auth, data, file_name, UPLOAD_BASE, API_BASE, TOKEN_URL)
}

/// Uploads to Box against configurable upload, API, and token URLs, for tests.
#[allow(clippy::too_many_arguments)]
pub fn upload_at(
    job: &Job,
    config: &UploadersConfig,
    mut auth: Option<&mut OAuth2Info>,
    data: UploadData,
    file_name: &str,
    upload_base: &str,
    api_base: &str,
    token_url: &str,
) -> UploadResult {
    let mut result = UploadResult::default();
    let Some(bearer) = check_auth(job, &mut result.errors, auth.as_deref_mut(), token_url, Some(&config.refresh_coordinator)) else {
        return result;
    };

    let folder_id = if config.box_selected_folder.id.is_empty() {
        "0"
    } else {
        config.box_selected_folder.id.as_str()
    };
    let form = Multipart::new(vec![("parent_id".into(), folder_id.to_string())]).file("filename", file_name, data);
    let upload_url = format!("{}/api/2.0/files/content", upload_base.trim_end_matches('/'));
    let Some(resp) = http::request(job, &mut result.errors, Method::Post, &upload_url, &[bearer], Body::Multipart(form)) else {
        return result;
    };

    let ok = result.record_response(resp);
    if !ok {
        return result;
    }

    let Ok(file_info) = serde_json::from_str::<BoxFileInfo>(&result.response) else {
        return result;
    };
    let Some(file_entry) = file_info.entries.into_iter().next() else {
        return result;
    };
    result.is_success = true;

    if config.box_share {
        if let Some(oauth) = auth.as_deref() {
            let meta_job = job.without_progress();
            if let Some(url) = create_shared_link_at(
                &meta_job,
                &mut result.errors,
                oauth,
                &file_entry.id,
                config.box_share_access_level,
                api_base,
            ) {
                result.url = url;
            }
        }
    } else {
        let parent_id = file_entry
            .parent
            .as_deref()
            .map(|p| p.id.as_str())
            .filter(|id| !id.is_empty())
            .unwrap_or(folder_id);
        result.url = format!("https://app.box.com/files/0/f/{parent_id}/1/f_{}", file_entry.id);
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_server::serve_sequence;

    #[test]
    fn box_oauth_get_files_upload_share_and_fallback_url() {
        assert_eq!(
            authorization_url("box-cid"),
            "https://www.box.com/api/oauth2/authorize?response_type=code&client_id=box-cid"
        );

        let (base, recorded) = serve_sequence(vec![
            // 1. Exchange code
            ("200 OK", r#"{"access_token":"box-tok-1","refresh_token":"box-ref-1","expires_in":3600,"token_type":"bearer"}"#),
            // 2. Get files
            ("200 OK", r#"{"entries":[{"type":"folder","id":"99","name":"Shots"}]}"#),
            // 3. Upload 1 with share=true -> upload + create_shared_link
            ("200 OK", r#"{"entries":[{"type":"file","id":"file-1","name":"shot.png","parent":{"type":"folder","id":"99","name":"Shots"}}]}"#),
            ("200 OK", r#"{"type":"file","id":"file-1","shared_link":{"url":"https://app.box.com/s/shared1"}}"#),
            // 4. Expired token refresh + upload 2 with share=false (fallback URL)
            ("200 OK", r#"{"access_token":"box-tok-2","refresh_token":"box-ref-2","expires_in":3600,"token_type":"bearer"}"#),
            ("200 OK", r#"{"entries":[{"type":"file","id":"file-2","name":"raw.bin","parent":{"type":"folder","id":"0","name":"All Files"}}]}"#),
        ]);

        let token_url = format!("{base}/token");
        let mut auth = OAuth2Info::new("box-cid", "box-sec");
        let mut errors = Vec::new();
        assert!(exchange_code_at(&Job::default(), &mut errors, &mut auth, "box-code", &token_url));
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(auth.token.as_ref().unwrap().access_token, "box-tok-1");

        let items = get_files_at(&Job::default(), &mut errors, &mut auth, "99", &base, &token_url).unwrap();
        assert_eq!(items.entries.len(), 1);
        assert_eq!(items.entries[0].id, "99");

        let cfg = UploadersConfig {
            box_selected_folder: BoxFileEntry {
                id: "99".into(),
                name: "Shots".into(),
                ..Default::default()
            },
            box_share: true,
            box_share_access_level: BoxShareAccessLevel::Collaborators,
            ..Default::default()
        };
        let res1 = upload_at(&Job::default(), &cfg, Some(&mut auth), UploadData::from(b"PNGDATA".to_vec()), "shot.png", &base, &base, &token_url);
        assert!(res1.is_success && res1.errors.is_empty(), "{:?}", res1.errors);
        assert_eq!(res1.url, "https://app.box.com/s/shared1");

        // Expire token and disable sharing to verify refresh + app.box.com fallback URL.
        auth.token.as_mut().unwrap().expire_date = Some("2020-01-01T00:00:00Z".into());
        let cfg2 = UploadersConfig {
            box_selected_folder: BoxFileEntry {
                id: String::new(),
                ..Default::default()
            },
            box_share: false,
            ..Default::default()
        };
        let res2 = upload_at(&Job::default(), &cfg2, Some(&mut auth), UploadData::from(b"RAW".to_vec()), "raw.bin", &base, &base, &token_url);
        assert!(res2.is_success && res2.errors.is_empty(), "{:?}", res2.errors);
        assert_eq!(res2.url, "https://app.box.com/files/0/f/0/1/f_file-2");
        assert_eq!(auth.token.as_ref().unwrap().access_token, "box-tok-2");

        let reqs = recorded.lock().unwrap();
        assert!(reqs[0].contains("multipart/form-data") && reqs[0].contains("grant_type") && reqs[0].contains("authorization_code"), "{}", reqs[0]);
        assert!(reqs[1].starts_with("GET /2.0/folders/99/items HTTP/1.1"), "{}", reqs[1]);
        assert!(reqs[2].starts_with("POST /api/2.0/files/content HTTP/1.1"), "{}", reqs[2]);
        assert!(reqs[2].contains("name=\"parent_id\"\r\n\r\n99\r\n"), "{}", reqs[2]);
        assert!(reqs[2].contains("name=\"filename\"; filename=\"shot.png\""), "{}", reqs[2]);
        assert!(reqs[3].starts_with("PUT /2.0/files/file-1 HTTP/1.1"), "{}", reqs[3]);
        assert!(reqs[3].contains(r#"{"shared_link":{"access":"collaborators"}}"#), "{}", reqs[3]);
        assert!(reqs[4].contains("grant_type") && reqs[4].contains("refresh_token") && reqs[4].contains("box-ref-1"), "{}", reqs[4]);
        assert!(reqs[5].contains("name=\"parent_id\"\r\n\r\n0\r\n"), "{}", reqs[5]);
    }

    /// #1799: Box gives a new refresh token on every refresh and takes each one once. The token an upload refreshed
    /// comes back on the result; stored and saved, the next upload refreshes with the new one.
    #[test]
    fn box_upload_reports_the_rotated_refresh_token_for_the_next_upload() {
        use crate::oauth::OAuthAccount;
        let (base, recorded) = serve_sequence(vec![
            ("200 OK", r#"{"access_token":"box-tok-2","refresh_token":"box-ref-2","expires_in":3600,"token_type":"bearer"}"#),
            ("200 OK", r#"{"entries":[{"type":"file","id":"file-1","name":"a.png","parent":{"type":"folder","id":"0","name":"All Files"}}]}"#),
            ("200 OK", r#"{"access_token":"box-tok-3","refresh_token":"box-ref-3","expires_in":3600,"token_type":"bearer"}"#),
            ("200 OK", r#"{"entries":[{"type":"file","id":"file-2","name":"b.png","parent":{"type":"folder","id":"0","name":"All Files"}}]}"#),
        ]);
        let token_url = format!("{base}/token");
        let expired = |access: &str, refresh: &str| OAuth2Token {
            access_token: access.into(),
            refresh_token: refresh.into(),
            expires_in: 3600,
            expire_date: Some("2020-01-01T00:00:00Z".into()),
            ..Default::default()
        };
        let mut app = UploadersConfig {
            box_oauth2_info: Some(OAuth2Info { token: Some(expired("box-tok-1", "box-ref-1")), ..OAuth2Info::new("box-cid", "box-sec") }),
            // No shared link: one request per upload after the refresh.
            box_share: false,
            ..Default::default()
        };

        // Upload 1 refreshes with box-ref-1 and reports box-ref-2.
        let res1 = upload_config_at(&Job::default(), &app.clone(), UploadData::from(b"A".to_vec()), "a.png", &base, &base, &token_url);
        assert!(res1.is_success && res1.errors.is_empty(), "{:?}", res1.errors);
        let refreshed = res1.refreshed_oauth.expect("the refreshed token comes back");
        assert_eq!(refreshed.account, OAuthAccount::Box);
        assert_eq!(refreshed.token.refresh_token, "box-ref-2");
        // The upload read a copy: the settings themselves still hold box-ref-1 until stored.
        assert_eq!(app.box_oauth2_info.as_ref().unwrap().token.as_ref().unwrap().refresh_token, "box-ref-1");

        // A sign-out during the upload wins over the refresh.
        let mut signed_out = app.clone();
        signed_out.box_oauth2_info.as_mut().unwrap().token = None;
        assert!(!refreshed.store_into(&mut signed_out));
        assert_eq!(signed_out.box_oauth2_info.as_ref().unwrap().token, None);

        // Stored and saved, then read back as the next start would.
        assert!(refreshed.store_into(&mut app));
        let dir = std::env::temp_dir().join(format!("sharex-box-rotate-{}-{}", std::process::id(), fastrand::u64(..)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("UploadersConfig.json");
        app.save(&path, None).unwrap();
        let mut app = UploadersConfig::load(&path, None);
        let _ = std::fs::remove_dir_all(&dir);
        let token = app.box_oauth2_info.as_mut().unwrap().token.as_mut().unwrap();
        assert_eq!((token.access_token.as_str(), token.refresh_token.as_str()), ("box-tok-2", "box-ref-2"));

        // An hour later the access token has expired again: upload 2 refreshes with box-ref-2, not box-ref-1.
        token.expire_date = Some("2020-01-01T00:00:00Z".into());
        let res2 = upload_config_at(&Job::default(), &app, UploadData::from(b"B".to_vec()), "b.png", &base, &base, &token_url);
        assert!(res2.is_success && res2.errors.is_empty(), "{:?}", res2.errors);
        assert_eq!(res2.refreshed_oauth.unwrap().token.refresh_token, "box-ref-3");

        let reqs = recorded.lock().unwrap();
        assert!(reqs[0].contains("box-ref-1"), "{}", reqs[0]);
        assert!(reqs[1].contains("Bearer box-tok-2"), "{}", reqs[1]);
        assert!(reqs[2].contains("box-ref-2") && !reqs[2].contains("box-ref-1"), "{}", reqs[2]);
        assert!(reqs[3].contains("Bearer box-tok-3"), "{}", reqs[3]);
    }

    /// An upload whose token was still valid refreshes nothing and reports nothing to store.
    #[test]
    fn box_upload_with_a_valid_token_reports_no_refresh() {
        let (base, _recorded) = serve_sequence(vec![(
            "200 OK",
            r#"{"entries":[{"type":"file","id":"file-1","name":"a.png","parent":{"type":"folder","id":"0","name":"All Files"}}]}"#,
        )]);
        let valid = OAuth2Token { access_token: "box-tok".into(), refresh_token: "box-ref".into(), expires_in: 3600, expire_date: Some("2099-01-01T00:00:00Z".into()), ..Default::default() };
        let cfg = UploadersConfig { box_oauth2_info: Some(OAuth2Info { token: Some(valid), ..OAuth2Info::new("box-cid", "box-sec") }), box_share: false, ..Default::default() };
        let res = upload_config_at(&Job::default(), &cfg, UploadData::from(b"A".to_vec()), "a.png", &base, &base, &format!("{base}/token"));
        assert!(res.is_success, "{:?}", res.errors);
        assert!(res.refreshed_oauth.is_none());
    }

    /// #1810: Box takes a refresh token once, so of the uploads that start with the same expired token only one can
    /// refresh it. The upload that starts with the token another upload already refreshed takes that token instead
    /// of sending the one Box replaced.
    #[test]
    fn an_upload_takes_the_token_another_upload_refreshed() {
        let (base, recorded) = serve_sequence(vec![
            // The first upload refreshes: Box takes box-ref-1 and gives box-ref-2.
            ("200 OK", r#"{"access_token":"box-tok-2","refresh_token":"box-ref-2","expires_in":3600,"token_type":"bearer"}"#),
            ("200 OK", r#"{"entries":[{"type":"file","id":"file-1","name":"a.png","parent":{"type":"folder","id":"0","name":"All Files"}}]}"#),
            // The second upload starts with the token the first one started with, so it must not refresh again.
            ("200 OK", r#"{"entries":[{"type":"file","id":"file-2","name":"b.png","parent":{"type":"folder","id":"0","name":"All Files"}}]}"#),
        ]);
        let token_url = format!("{base}/token");
        let expired = OAuth2Token {
            access_token: "box-tok-1".into(),
            refresh_token: "box-ref-1".into(),
            expires_in: 3600,
            expire_date: Some("2020-01-01T00:00:00Z".into()),
            ..Default::default()
        };
        // The settings of the account: every upload task copies them, and the copies share the refreshes.
        let config = UploadersConfig {
            box_oauth2_info: Some(OAuth2Info { token: Some(expired), ..OAuth2Info::new("box-cid", "box-sec") }),
            box_share: false,
            ..Default::default()
        };

        let first = upload_config_at(&Job::default(), &config, UploadData::from(b"A".to_vec()), "a.png", &base, &base, &token_url);
        assert!(first.is_success && first.errors.is_empty(), "{:?}", first.errors);

        // The second upload starts with the token the first one started with: it takes the token the first one got.
        let second = upload_config_at(&Job::default(), &config, UploadData::from(b"B".to_vec()), "b.png", &base, &base, &token_url);
        assert!(second.is_success && second.errors.is_empty(), "{:?}", second.errors);

        let reqs = recorded.lock().unwrap();
        assert_eq!(reqs.len(), 3, "the token is refreshed once: {reqs:?}");
        assert!(reqs[0].contains("box-ref-1"), "{}", reqs[0]);
        assert!(reqs[1].contains("Bearer box-tok-2"), "{}", reqs[1]);
        assert!(reqs[2].contains("Bearer box-tok-2"), "{}", reqs[2]);
        // Both uploads report the token they ended with, so the app can store it.
        assert_eq!(first.refreshed_oauth.as_ref().unwrap().token.refresh_token, "box-ref-2");
        assert_eq!(second.refreshed_oauth.as_ref().unwrap().token.refresh_token, "box-ref-2");
    }

    #[test]
    fn box_get_files_shares_refresh_with_coordinator() {
        let (base, recorded) = serve_sequence(vec![
            ("200 OK", r#"{"access_token":"box-tok-2","refresh_token":"box-ref-2","expires_in":3600,"token_type":"bearer"}"#),
            ("200 OK", r#"{"entries":[{"type":"folder","id":"99","name":"Shots"}]}"#),
            ("200 OK", r#"{"entries":[{"type":"file","id":"file-1","name":"a.png","parent":{"type":"folder","id":"0","name":"All Files"}}]}"#),
        ]);
        let token_url = format!("{base}/token");
        let expired = OAuth2Token {
            access_token: "box-tok-1".into(),
            refresh_token: "box-ref-1".into(),
            expires_in: 3600,
            expire_date: Some("2020-01-01T00:00:00Z".into()),
            ..Default::default()
        };
        let auth_template = OAuth2Info { token: Some(expired), ..OAuth2Info::new("box-cid", "box-sec") };
        let config = UploadersConfig {
            box_oauth2_info: Some(auth_template.clone()),
            box_share: false,
            ..Default::default()
        };

        let mut get_files_auth = auth_template;
        let mut errors = Vec::new();
        let items = get_files_at_with_coordinator(
            &Job::default(),
            &mut errors,
            &mut get_files_auth,
            "0",
            &base,
            &token_url,
            Some(&config.refresh_coordinator),
        )
        .unwrap();
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(items.entries.len(), 1);
        assert_eq!(get_files_auth.token.as_ref().unwrap().refresh_token, "box-ref-2");

        // An upload starting with the same expired token reuses the refresh performed by get_files.
        let res = upload_config_at(&Job::default(), &config, UploadData::from(b"A".to_vec()), "a.png", &base, &base, &token_url);
        assert!(res.is_success && res.errors.is_empty(), "{:?}", res.errors);
        assert_eq!(res.refreshed_oauth.as_ref().unwrap().token.refresh_token, "box-ref-2");

        let reqs = recorded.lock().unwrap();
        assert_eq!(reqs.len(), 3, "the token is refreshed once across get_files and upload: {reqs:?}");
        assert!(reqs[0].contains("box-ref-1"), "{}", reqs[0]);
        assert!(reqs[1].contains("Bearer box-tok-2"), "{}", reqs[1]);
        assert!(reqs[2].contains("Bearer box-tok-2"), "{}", reqs[2]);
    }

    #[test]
    fn box_config_roundtrip() {
        let cfg = UploadersConfig {
            box_selected_folder: BoxFileEntry {
                entry_type: "folder".into(),
                id: "12345".into(),
                sequence_id: Some("1".into()),
                etag: Some("0".into()),
                name: "ShareX".into(),
                shared_link: None,
                parent: None,
            },
            box_share: false,
            box_share_access_level: BoxShareAccessLevel::Company,
            ..Default::default()
        };
        let json = serde_json::to_value(&cfg).unwrap();
        assert_eq!(json["BoxSelectedFolder"]["type"], "folder");
        assert_eq!(json["BoxSelectedFolder"]["id"], "12345");
        assert_eq!(json["BoxShare"], false);
        assert_eq!(json["BoxShareAccessLevel"], "Company");
        let parsed: UploadersConfig = serde_json::from_value(json).unwrap();
        assert_eq!(parsed.box_selected_folder, cfg.box_selected_folder);
        assert!(!parsed.box_share);
        assert_eq!(parsed.box_share_access_level, BoxShareAccessLevel::Company);
    }
}
