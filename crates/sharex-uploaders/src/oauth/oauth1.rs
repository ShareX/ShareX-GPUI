//! OAuth 1.0a signing and token helpers (`ShareX.UploadersLib/OAuth/OAuthManager.cs`, RFC 5849).

use crate::crypto;
use crate::http::{self, Body, Job, Method};
use crate::oauth::{OAuth1SignatureMethod, OAuthInfo};
use crate::url;
use base64::Engine as _;
use sharex_l10n::{tr, uploaders as s};
use std::collections::BTreeMap;

pub const PARAM_CONSUMER_KEY: &str = "oauth_consumer_key";
pub const PARAM_SIGNATURE_METHOD: &str = "oauth_signature_method";
pub const PARAM_SIGNATURE: &str = "oauth_signature";
pub const PARAM_TIMESTAMP: &str = "oauth_timestamp";
pub const PARAM_NONCE: &str = "oauth_nonce";
pub const PARAM_VERSION: &str = "oauth_version";
pub const PARAM_TOKEN: &str = "oauth_token";
pub const PARAM_TOKEN_SECRET: &str = "oauth_token_secret";
pub const PARAM_VERIFIER: &str = "oauth_verifier";
pub const PARAM_CALLBACK: &str = "oauth_callback";

/// Signed OAuth 1.0a request output: the query URL and the parameter map, for a form.
#[derive(Clone, PartialEq, Eq)]
pub struct SignedOAuth1Request {
    pub url: String,
    pub signature: String,
    pub signature_base: String,
    pub parameters: BTreeMap<String, String>,
}

impl std::fmt::Debug for SignedOAuth1Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use crate::oauth::redact_str;
        let params: BTreeMap<&str, &str> = self.parameters.iter().map(|(k, v)| (k.as_str(), redact_str(v))).collect();
        f.debug_struct("SignedOAuth1Request")
            .field("url", &redact_str(&self.url))
            .field("signature", &redact_str(&self.signature))
            .field("signature_base", &redact_str(&self.signature_base))
            .field("parameters", &params)
            .finish()
    }
}

/// Normalizes a URL per RFC 5849 §3.4.1.2 (`OAuthManager.NormalizeUrl`):
/// lowercase scheme and host, omit default ports (`http:80`, `https:443`, `ftp:20`), strip query and fragment.
pub fn normalize_url(raw_url: &str) -> String {
    let without_frag = raw_url.split('#').next().unwrap_or(raw_url);
    let without_query = without_frag.split('?').next().unwrap_or(without_frag);
    let Some((scheme, rest)) = without_query.split_once("://") else {
        return without_query.to_string();
    };
    let scheme_lower = scheme.to_ascii_lowercase();
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (host, port) = if authority.starts_with('[') {
        match authority.find(']') {
            Some(end) => {
                let h = &authority[..=end];
                let p = authority[end + 1..].strip_prefix(':');
                (h, p)
            }
            None => (authority, None),
        }
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => (h, Some(p)),
            _ => (authority, None),
        }
    };
    let host_lower = host.to_ascii_lowercase();
    let port_str = match (scheme_lower.as_str(), port) {
        ("http", Some("80")) | ("https", Some("443")) | ("ftp", Some("20")) | (_, None) => String::new(),
        (_, Some(p)) => format!(":{p}"),
    };
    format!("{scheme_lower}://{host_lower}{port_str}{path}")
}

/// Encodes and sorts OAuth parameters per RFC 5849 §3.4.1.3.2 (`OAuthManager.NormalizeParameters`).
pub fn normalize_parameters(params: &[(String, String)]) -> String {
    let mut encoded: Vec<(String, String)> = params
        .iter()
        .map(|(k, v)| (url::url_encode(k, false), url::url_encode(v, false)))
        .collect();
    encoded.sort();
    encoded.into_iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&")
}

/// Builds the RFC 5849 signature base string (`METHOD&encoded_url&encoded_params`).
pub fn signature_base_string(method: Method, normalized_url: &str, normalized_params: &str) -> String {
    format!(
        "{}&{}&{}",
        method.as_str(),
        url::url_encode(normalized_url, false),
        url::url_encode(normalized_params, false)
    )
}

/// Computes the base64-encoded `HMAC-SHA1` OAuth 1.0a signature (`OAuthManager.GenerateSignature`).
pub fn hmac_sha1_signature(signature_base: &str, consumer_secret: &str, token_secret: Option<&str>) -> String {
    let key = format!(
        "{}&{}",
        url::url_encode(consumer_secret, false),
        token_secret.map(|s| url::url_encode(s, false)).unwrap_or_default()
    );
    let mac = crypto::hmac_sha1(key.as_bytes(), signature_base.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(mac)
}

/// Signs an OAuth 1.0a request using current UTC timestamp and a CSPRNG nonce (`OAuthManager.GenerateQuery`).
pub fn sign_request(
    raw_url: &str,
    args: &[(String, String)],
    method: Method,
    oauth: &OAuthInfo,
) -> Result<SignedOAuth1Request, String> {
    let timestamp = crypto::unix_now_secs().to_string();
    let nonce = crypto::random_alphanumeric(12);
    sign_request_with(raw_url, args, method, oauth, &timestamp, &nonce)
}

/// Deterministic OAuth 1.0a signing with explicit `timestamp` and `nonce` (for RFC 5849 test vectors).
pub fn sign_request_with(
    raw_url: &str,
    args: &[(String, String)],
    method: Method,
    oauth: &OAuthInfo,
    timestamp: &str,
    nonce: &str,
) -> Result<SignedOAuth1Request, String> {
    if oauth.consumer_key.is_empty()
        || (oauth.signature_method == OAuth1SignatureMethod::HMAC_SHA1 && oauth.consumer_secret.is_empty())
        || (oauth.signature_method == OAuth1SignatureMethod::RSA_SHA1 && oauth.consumer_private_key.is_empty())
    {
        return Err(tr(s::OAuthManager_Consumer_credentials_are_empty).to_string());
    }

    let sig_method_name = match oauth.signature_method {
        OAuth1SignatureMethod::HMAC_SHA1 => "HMAC-SHA1",
        OAuth1SignatureMethod::RSA_SHA1 => return Err(tr(s::OAuthManager_Unsupported_signature_method).to_string()),
    };

    let mut params = BTreeMap::<String, String>::new();
    params.insert(PARAM_VERSION.into(), if oauth.oauth_version.is_empty() { "1.0".into() } else { oauth.oauth_version.clone() });
    params.insert(PARAM_NONCE.into(), nonce.into());
    params.insert(PARAM_TIMESTAMP.into(), timestamp.into());
    params.insert(PARAM_CONSUMER_KEY.into(), oauth.consumer_key.clone());
    params.insert(PARAM_SIGNATURE_METHOD.into(), sig_method_name.into());

    let token_secret = if !oauth.user_token.is_empty() && !oauth.user_secret.is_empty() {
        params.insert(PARAM_TOKEN.into(), oauth.user_token.clone());
        Some(oauth.user_secret.as_str())
    } else if !oauth.auth_token.is_empty() && !oauth.auth_secret.is_empty() {
        params.insert(PARAM_TOKEN.into(), oauth.auth_token.clone());
        if !oauth.auth_verifier.is_empty() {
            params.insert(PARAM_VERIFIER.into(), oauth.auth_verifier.clone());
        }
        Some(oauth.auth_secret.as_str())
    } else {
        None
    };

    // Collect URL query parameters if any, plus explicit args (args override).
    let mut all_params: Vec<(String, String)> = params.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    for (k, v) in url::parse_query(raw_url) {
        if !params.contains_key(&k) {
            all_params.push((k, v));
        }
    }
    for (k, v) in args {
        params.insert(k.clone(), v.clone());
        if let Some(slot) = all_params.iter_mut().find(|(ek, _)| ek == k) {
            slot.1 = v.clone();
        } else {
            all_params.push((k.clone(), v.clone()));
        }
    }

    let normalized_url = normalize_url(raw_url);
    let normalized_params = normalize_parameters(&all_params);
    let signature_base = signature_base_string(method, &normalized_url, &normalized_params);
    let signature = hmac_sha1_signature(&signature_base, &oauth.consumer_secret, token_secret);

    params.insert(PARAM_SIGNATURE.into(), signature.clone());

    let signed_url = format!("{normalized_url}?{normalized_params}&{PARAM_SIGNATURE}={}", url::url_encode(&signature, false));

    Ok(SignedOAuth1Request { url: signed_url, signature, signature_base, parameters: params })
}

/// Parses a request-token response (`oauth_token=...&oauth_token_secret=...`), stores `auth_token` and
/// `auth_secret` on `oauth`, and returns the browser authorization URL (`OAuthManager.GetAuthorizationURL`).
pub fn parse_request_token_response(
    request_token_response: &str,
    oauth: &mut OAuthInfo,
    authorize_url: &str,
    callback: Option<&str>,
) -> Option<String> {
    let pairs = parse_form_pairs(request_token_response);
    let token = pairs.get(PARAM_TOKEN)?;
    if token.is_empty() || crate::legacy_secrets::is_protected(token) {
        return None;
    }
    let secret = pairs.get(PARAM_TOKEN_SECRET);
    if secret.is_some_and(|s| crate::legacy_secrets::is_protected(s)) {
        return None;
    }
    oauth.auth_token = token.clone();
    if let Some(secret) = secret {
        oauth.auth_secret = secret.clone();
    }
    let mut url = format!("{authorize_url}?{PARAM_TOKEN}={}", url::url_encode(token, false));
    if let Some(cb) = callback.filter(|c| !c.is_empty()) {
        url.push_str(&format!("&{PARAM_CALLBACK}={}", url::url_encode(cb, false)));
    }
    Some(url)
}

/// Parses an access-token response (`oauth_token=...&oauth_token_secret=...`), stores `user_token` and
/// `user_secret` on `oauth`, and returns all parsed key/value pairs (`OAuthManager.ParseAccessTokenResponse`).
pub fn parse_access_token_response(access_token_response: &str, oauth: &mut OAuthInfo) -> Option<BTreeMap<String, String>> {
    let pairs = parse_form_pairs(access_token_response);
    let token = pairs.get(PARAM_TOKEN)?;
    let secret = pairs.get(PARAM_TOKEN_SECRET)?;
    if token.is_empty()
        || secret.is_empty()
        || crate::legacy_secrets::is_protected(token)
        || crate::legacy_secrets::is_protected(secret)
    {
        return None;
    }
    oauth.user_token = token.clone();
    oauth.user_secret = secret.clone();
    Some(pairs)
}

/// Requests an OAuth 1.0a temporary token from `request_token_url` and returns the browser authorization URL.
pub fn fetch_authorization_url(
    job: &Job,
    errors: &mut Vec<String>,
    oauth: &mut OAuthInfo,
    request_token_url: &str,
    authorize_url: &str,
    callback: Option<&str>,
    method: Method,
) -> Option<String> {
    // Clear previous user tokens before starting a fresh request-token exchange.
    oauth.auth_token.clear();
    oauth.auth_secret.clear();
    oauth.auth_verifier.clear();
    oauth.user_token.clear();
    oauth.user_secret.clear();

    let mut args = Vec::new();
    if let Some(cb) = callback.filter(|c| !c.is_empty()) {
        args.push((PARAM_CALLBACK.into(), cb.into()));
    }
    let signed = match sign_request(request_token_url, &args, method, oauth) {
        Ok(s) => s,
        Err(e) => {
            errors.push(e);
            return None;
        }
    };
    let resp = http::request(job, errors, method, &signed.url, &[], Body::None)?;
    if !resp.is_success() {
        return None;
    }
    parse_request_token_response(&resp.text, oauth, authorize_url, callback)
}

/// Exchanges an OAuth 1.0a `verifier` (PIN or callback verifier) for a long-lived user token.
pub fn exchange_verifier(
    job: &Job,
    errors: &mut Vec<String>,
    oauth: &mut OAuthInfo,
    access_token_url: &str,
    verifier: &str,
    method: Method,
) -> Option<BTreeMap<String, String>> {
    oauth.auth_verifier = verifier.to_string();
    let signed = match sign_request(access_token_url, &[], method, oauth) {
        Ok(s) => s,
        Err(e) => {
            errors.push(e);
            return None;
        }
    };
    let resp = http::request(job, errors, method, &signed.url, &[], Body::None)?;
    if !resp.is_success() {
        return None;
    }
    parse_access_token_response(&resp.text, oauth)
}

fn parse_form_pairs(body: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for pair in body.trim().split('&').filter(|s| !s.is_empty()) {
        match pair.split_once('=') {
            Some((k, v)) => {
                out.insert(url::url_decode(k), url::url_decode(v));
            }
            None => {
                out.insert(url::url_decode(pair), String::new());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oauth1_parsers_reject_dpapi_prefixed_tokens_and_secrets() {
        let mut oauth = OAuthInfo::default();
        assert_eq!(
            parse_request_token_response("oauth_token=$DPAPIEncrypted$AQAA&oauth_token_secret=sec", &mut oauth, "https://a/auth", None),
            None
        );
        assert_eq!(
            parse_request_token_response("oauth_token=tok&oauth_token_secret=$DPAPIEncrypted$AQAA", &mut oauth, "https://a/auth", None),
            None
        );
        assert!(oauth.auth_token.is_empty() && oauth.auth_secret.is_empty());

        assert_eq!(
            parse_access_token_response("oauth_token=$DPAPIEncrypted$AQAA&oauth_token_secret=sec", &mut oauth),
            None
        );
        assert_eq!(
            parse_access_token_response("oauth_token=tok&oauth_token_secret=$DPAPIEncrypted$AQAA", &mut oauth),
            None
        );
        assert!(oauth.user_token.is_empty() && oauth.user_secret.is_empty());

        let pairs = parse_access_token_response("oauth_token=tok&oauth_token_secret=sec", &mut oauth).unwrap();
        assert_eq!(pairs.get(PARAM_TOKEN).map(String::as_str), Some("tok"));
        assert_eq!(oauth.user_token, "tok");
        assert_eq!(oauth.user_secret, "sec");
    }

    #[test]
    fn signed_oauth1_request_debug_redacts_secrets() {
        let req = SignedOAuth1Request {
            url: "https://api.example.com/oauth?oauth_signature=SECRET_SIG".into(),
            signature: "SECRET_SIG_FIELD".into(),
            signature_base: "GET&https%3A%2F%2Fapi.example.com&SECRET_BASE".into(),
            parameters: BTreeMap::from([(PARAM_TOKEN.into(), "SECRET_TOKEN".into())]),
        };
        let dbg = format!("{req:?}");
        for secret in ["SECRET_SIG", "SECRET_SIG_FIELD", "SECRET_BASE", "SECRET_TOKEN"] {
            assert!(!dbg.contains(secret), "SignedOAuth1Request Debug leaked {secret}: {dbg}");
        }
        assert!(dbg.contains("<redacted>"), "{dbg}");
    }
}
