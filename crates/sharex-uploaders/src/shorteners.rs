//! Authenticated URL shorteners: bit.ly (OAuth 2.0) and Firebase Dynamic Links
//! (`ShareX.UploadersLib/URLShorteners/BitlyURLShortener.cs` and `FirebaseDynamicLinksURLShortener.cs`).

use crate::config::UploadersConfig;
use crate::http::{self, Body, Job, Method};
use crate::oauth::{OAuth2Info, OAuth2Token};
use crate::result::UploadResult;
use crate::services::invalid_config;
use crate::url;
use serde::{Deserialize, Serialize};

pub const BITLY_AUTHORIZE_URL: &str = "https://bitly.com/oauth/authorize";
pub const BITLY_API_BASE: &str = "https://api-ssl.bitly.com";
pub const SHAREX_CALLBACK_URL: &str = "https://getsharex.com/callback/";
pub const FIREBASE_SHORT_LINKS_URL: &str = "https://firebasedynamiclinks.googleapis.com/v1/shortLinks";

/// Builds bit.ly's OAuth 2.0 authorization URL (`BitlyURLShortener.GetAuthorizationURLAsync`).
pub fn bitly_authorization_url(client_id: &str) -> String {
    bitly_authorization_url_with(client_id, BITLY_AUTHORIZE_URL, SHAREX_CALLBACK_URL)
}

pub fn bitly_authorization_url_with(client_id: &str, authorize_url: &str, redirect_uri: &str) -> String {
    url::with_query(
        authorize_url,
        &[("client_id".into(), client_id.into()), ("redirect_uri".into(), redirect_uri.into())],
    )
}

/// Exchanges a bit.ly OAuth authorization `code` for an access token (`BitlyURLShortener.GetAccessTokenAsync`).
pub fn bitly_exchange_code(job: &Job, errors: &mut Vec<String>, info: &mut OAuth2Info, code: &str) -> bool {
    bitly_exchange_code_at(job, errors, info, code, &format!("{BITLY_API_BASE}/oauth/access_token"), SHAREX_CALLBACK_URL)
}

pub fn bitly_exchange_code_at(
    job: &Job,
    errors: &mut Vec<String>,
    info: &mut OAuth2Info,
    code: &str,
    token_url: &str,
    redirect_uri: &str,
) -> bool {
    let args = vec![
        ("client_id".to_string(), info.client_id.clone()),
        ("client_secret".to_string(), info.client_secret.clone()),
        ("code".to_string(), code.to_string()),
        ("redirect_uri".to_string(), redirect_uri.to_string()),
    ];
    let Some(resp) = http::request(
        job,
        errors,
        Method::Post,
        token_url,
        &[],
        Body::form(&args),
    ) else {
        return false;
    };
    if !resp.is_success() || resp.text.is_empty() {
        return false;
    }

    // bit.ly returns form-urlencoded `access_token=...&login=...`, or JSON when requested.
    let token_str = crate::oauth::oauth2::parse_token_response(&resp.text)
        .map(|t| t.access_token)
        .or_else(|| {
            resp.text.trim().split('&').find_map(|pair| {
                let (k, v) = pair.split_once('=')?;
                (url::url_decode(k) == "access_token").then(|| url::url_decode(v))
            })
        });
    let Some(access_token) = token_str.filter(|t| !t.is_empty() && !crate::legacy_secrets::is_protected(t)) else {
        return false;
    };
    info.token = Some(OAuth2Token { access_token, ..Default::default() });
    true
}

#[derive(Serialize)]
struct BitlyShortenRequest<'a> {
    long_url: &'a str,
    domain: &'a str,
}

#[derive(Deserialize)]
struct BitlyShortenResponse {
    link: Option<String>,
}

/// Shortens `long_url` with bit.ly v4 (`BitlyURLShortener.ShortenURLCoreAsync`).
pub fn bitly_shorten(job: &Job, config: &UploadersConfig, long_url: &str) -> UploadResult {
    bitly_shorten_at(job, config, config.bitly_oauth2_info.as_ref(), long_url, BITLY_API_BASE)
}

pub fn bitly_shorten_at(
    job: &Job,
    config: &UploadersConfig,
    auth: Option<&OAuth2Info>,
    long_url: &str,
    api_base: &str,
) -> UploadResult {
    let mut result = UploadResult { url: long_url.to_string(), ..Default::default() };
    if long_url.is_empty() {
        return result;
    }
    let Some(bearer) = auth.and_then(OAuth2Info::bearer_header) else {
        result.errors.push(crate::services::login_required("bit.ly"));
        return result;
    };

    let domain = if config.bitly_domain.is_empty() { "bit.ly" } else { &config.bitly_domain };
    let body = serde_json::to_vec(&BitlyShortenRequest { long_url, domain }).unwrap_or_default();
    let endpoint = format!("{}/v4/shorten", api_base.trim_end_matches('/'));
    if let Some(resp) = http::request(
        job,
        &mut result.errors,
        Method::Post,
        &endpoint,
        &[bearer],
        Body::json(body),
    ) {
        result.set_response(&resp);
        if resp.is_success()
            && let Ok(parsed) = serde_json::from_str::<BitlyShortenResponse>(&resp.text)
            && let Some(link) = parsed.link.filter(|l| !l.is_empty())
        {
            result.is_success = true;
            result.shortened_url = link;
        }
    }
    result
}

#[derive(Serialize)]
struct FirebaseRequest<'a> {
    #[serde(rename = "dynamicLinkInfo")]
    dynamic_link_info: FirebaseDynamicLinkInfo<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    suffix: Option<FirebaseSuffix<'a>>,
}

#[derive(Serialize)]
struct FirebaseDynamicLinkInfo<'a> {
    #[serde(rename = "dynamicLinkDomain")]
    dynamic_link_domain: &'a str,
    link: &'a str,
}

#[derive(Serialize)]
struct FirebaseSuffix<'a> {
    option: &'a str,
}

#[derive(Deserialize)]
struct FirebaseResponse {
    #[serde(rename = "shortLink")]
    short_link: Option<String>,
}

/// Shortens `long_url` with Firebase Dynamic Links (`FirebaseDynamicLinksURLShortener.ShortenURLCoreAsync`).
pub fn firebase_shorten(job: &Job, config: &UploadersConfig, long_url: &str) -> UploadResult {
    firebase_shorten_at(job, config, long_url, FIREBASE_SHORT_LINKS_URL)
}

pub fn firebase_shorten_at(job: &Job, config: &UploadersConfig, long_url: &str, endpoint: &str) -> UploadResult {
    let mut result = UploadResult { url: long_url.to_string(), ..Default::default() };
    if long_url.is_empty() {
        return result;
    }
    if config.firebase_web_api_key.is_empty() || config.firebase_dynamic_link_domain.is_empty() {
        result.errors.push(invalid_config("Firebase Dynamic Links"));
        return result;
    }

    let domain = url::remove_prefix(&config.firebase_dynamic_link_domain);
    let payload = FirebaseRequest {
        dynamic_link_info: FirebaseDynamicLinkInfo { dynamic_link_domain: domain, link: long_url },
        suffix: config.firebase_is_short.then_some(FirebaseSuffix { option: "SHORT" }),
    };
    let body = serde_json::to_vec(&payload).unwrap_or_default();
    let req_url = url::with_query(
        endpoint,
        &[
            ("key".into(), config.firebase_web_api_key.clone()),
            ("fields".into(), "shortLink".into()),
        ],
    );
    if let Some(resp) = http::request(
        job,
        &mut result.errors,
        Method::Post,
        &req_url,
        &[],
        Body::json(body),
    ) {
        result.set_response(&resp);
        if resp.is_success()
            && let Ok(parsed) = serde_json::from_str::<FirebaseResponse>(&resp.text)
            && let Some(short) = parsed.short_link.filter(|s| !s.is_empty())
        {
            result.is_success = true;
            result.shortened_url = short;
        }
    }
    result
}

