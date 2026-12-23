//! Sign-in and token refresh of a destination instance's own OAuth 2.0 account (R008 §3.1, §3.9, ShareX#80).
//!
//! An instance's account lives only in its secret entry (`instance.secret_ref`): `<ConfigKey>.client_secret`,
//! `.access_token`, `.refresh_token` and `.expire_date`. Its settings JSON keeps just `{"Client_ID": ...}` under the
//! account key, so no token appears in `FileTypeRoutes.json`. Nothing here reads or writes `UploadersConfig.json` or
//! another instance's entry.
//!
//! Sign-in is split in two so a UI can run the slow half off its thread: [`authorize_instance`] talks to the browser
//! and the provider and touches no store, [`commit_sign_in`] writes the result to the instance's entry.

use crate::config::UploadersConfig;
use crate::http::Job;
use crate::image_hosts;
use crate::instance_secrets::{
    instance_secret_key, load_instance_secrets, oauth_keys_for, oauth1_ref, oauth2_slot_mut, seal_instance,
};
use crate::instances::DestinationInstance;
use crate::oauth::listener::{OAuthListenerError, authorize_in_browser};
use crate::oauth::oauth2::{self, OAuth2ClientConfig};
use crate::oauth::pasted::{normalize_pasted_code, normalize_pasted_verifier};
use crate::oauth::secrets::SecretStore;
use crate::oauth::{OAuth2ChallengeMethod, OAuth2Info, OAuth2Token, OAuthInfo};
use crate::{box_storage, dropbox, gcs, gist, google_drive, imgur, onedrive, youtube};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;
use sharex_l10n::{tr, uploaders as s};

/// Held while this module reads and changes an instance's secret entry, so a refresh finishing late, a sign-in and a
/// sign-out in this process never interleave their read-modify-write of one entry.
static ENTRY_LOCK: Mutex<()> = Mutex::new(());

fn entry_guard() -> std::sync::MutexGuard<'static, ()> {
    ENTRY_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// The `UploadersConfig` key of the signed-in user's name an uploader shows next to its account, if it has one.
fn user_info_key(uploader: &str) -> Option<&'static str> {
    match uploader {
        "GoogleDrive" => Some("GoogleDriveUserInfo"),
        "YouTube" => Some("YouTubeUserInfo"),
        "GoogleCloudStorage" => Some("GoogleCloudStorageUserInfo"),
        _ => None,
    }
}

/// Replaces the stored user info with the new account's (or an empty one), so the previous account's name never stays
/// next to other tokens. An empty object, not a missing key: a missing key lets the legacy account's name show through.
fn set_user_info(settings: &mut Value, uploader: &str, who: &str) {
    if let (Some(key), Value::Object(map)) = (user_info_key(uploader), settings) {
        map.insert(key.to_string(), json!({ "name": who }));
    }
}

/// The authorization and token endpoints and scope an OAuth 2.0 uploader signs in with, as the Rust uploaders already
/// use them (the uploaders' own `oauth2_config()` where there is one, else their authorize and token constants).
/// `None` for an uploader with no OAuth 2.0 account (Flickr is OAuth 1.0a and is not handled here).
pub fn oauth2_client_config_for(uploader: &str) -> Option<OAuth2ClientConfig> {
    let plain = |authorization: &str, token: String, scope: &str| OAuth2ClientConfig {
        authorization_endpoint: authorization.into(),
        token_endpoint: token,
        user_info_endpoint: None,
        scope: scope.into(),
        pkce: None,
        extra_auth_params: Vec::new(),
        extra_token_params: Vec::new(),
    };
    let with_pkce = |mut c: OAuth2ClientConfig| {
        c.pkce = Some(OAuth2ChallengeMethod::Sha256);
        c
    };
    Some(match uploader {
        // Dropbox and Box support PKCE (RFC 7636); it is sent on both mechanisms.
        "Dropbox" => with_pkce(plain(dropbox::AUTHORIZE_URL, format!("{}/oauth2/token", dropbox::API_BASE), "")),
        "Imgur" => plain(
            &format!("{}/oauth2/authorize", imgur::IMGUR_API_BASE),
            format!("{}/oauth2/token", imgur::IMGUR_API_BASE),
            "",
        ),
        // GitHub's standard OAuth endpoints, which support PKCE.
        "Gist" => with_pkce(plain(gist::AUTHORIZE_URL, gist::ACCESS_TOKEN_URL.into(), "gist")),
        "Box" => with_pkce(plain(box_storage::AUTHORIZE_URL, box_storage::TOKEN_URL.into(), "")),
        "OneDrive" => onedrive::oauth2_config(),
        "GoogleDrive" => google_drive::oauth2_config(),
        "YouTube" => youtube::oauth2_config(),
        "GoogleCloudStorage" => gcs::oauth2_config(),
        _ => return None,
    })
}

/// Whether `uploader` signs in with OAuth 1.0a (Flickr).
pub fn is_oauth1_uploader(uploader: &str) -> bool {
    uploader == "Flickr"
}

/// Whether `uploader` supports per-instance OAuth sign-in (OAuth 2.0 or OAuth 1.0a).
pub fn supports_instance_sign_in(uploader: &str) -> bool {
    oauth2_client_config_for(uploader).is_some() || is_oauth1_uploader(uploader)
}

fn oauth2_account_key_for(uploader: &str) -> Option<&'static str> {
    oauth2_client_config_for(uploader)?;
    oauth_keys_for(uploader).first().copied()
}

fn oauth1_account_key_for(uploader: &str) -> Option<&'static str> {
    is_oauth1_uploader(uploader).then(|| oauth_keys_for(uploader).first().copied()).flatten()
}

/// The `UploadersConfig` account key of an OAuth 2.0 or OAuth 1.0a uploader (`"DropboxOAuth2Info"`,
/// `"FlickrOAuthInfo"`), `None` for any other.
pub fn account_key_for(uploader: &str) -> Option<&'static str> {
    supports_instance_sign_in(uploader).then(|| oauth_keys_for(uploader).first().copied()).flatten()
}

/// A client ID and secret copied from the legacy account of `uploader` (never its tokens), for an instance that has
/// none of its own. `None` when the legacy account has no client ID.
pub fn legacy_client_for(uploader: &str, config: &UploadersConfig) -> Option<(String, String)> {
    let key = oauth2_account_key_for(uploader)?;
    let mut copy = config.clone();
    let info = oauth2_slot_mut(&mut copy, key)?.as_ref()?;
    (!info.client_id.is_empty()).then(|| (info.client_id.clone(), info.client_secret.clone()))
}

/// A consumer key and secret copied from the legacy OAuth 1.0a account of `uploader` (never its tokens), for an
/// instance that has none of its own. `None` when the legacy account has no consumer key or secret.
pub fn legacy_oauth1_consumer_for(uploader: &str, config: &UploadersConfig) -> Option<(String, String)> {
    let key = oauth1_account_key_for(uploader)?;
    let info = oauth1_ref(config, key)?.as_ref()?;
    (!info.consumer_key.is_empty() && !info.consumer_secret.is_empty())
        .then(|| (info.consumer_key.clone(), info.consumer_secret.clone()))
}

fn secret_of(secrets: &BTreeMap<String, String>, key: &str, field: &str) -> Option<String> {
    secrets.get(&format!("{key}.{field}")).cloned().filter(|v| !v.is_empty())
}

/// Whether the instance has a stored access token (OAuth 2.0) or user token & secret (OAuth 1.0a). Reads the store; a
/// missing or unreadable entry is "not signed in".
pub fn is_signed_in(store: &dyn SecretStore, instance: &DestinationInstance) -> bool {
    let Some(key) = account_key_for(&instance.uploader) else { return false };
    let Ok(s) = load_instance_secrets(store, instance.secret_ref.as_deref()) else { return false };
    if is_oauth1_uploader(&instance.uploader) {
        secret_of(&s, key, "UserToken").is_some() && secret_of(&s, key, "user_secret").is_some()
    } else {
        secret_of(&s, key, "access_token").is_some()
    }
}

/// The client ID and secret the instance signs in with: its own (`Client_ID` in its settings, the secret in its entry),
/// else `fallback` (see [`legacy_client_for`]). Fails with a plain message when there is none.
pub fn resolve_client(
    store: &dyn SecretStore,
    instance: &DestinationInstance,
    fallback: Option<(String, String)>,
) -> Result<(String, String), String> {
    let key = oauth2_account_key_for(&instance.uploader).ok_or_else(|| format!("{} does not sign in with OAuth 2.0.", instance.uploader))?;
    let secrets = load_instance_secrets(store, instance.secret_ref.as_deref())
        .map_err(|e| tr(s::DestinationInstance_Credentials_unreadable).replace("{0}", &instance.name).replace("{1}", &e.to_string()))?;
    let id = instance
        .settings
        .get(key)
        .and_then(|o| o.get("Client_ID"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(id) = id {
        // A secret typed into the settings JSON (`Client_Secret`) is newer than the one a sign-in stored.
        let secret = secret_of(&secrets, key, "Client_Secret").or_else(|| secret_of(&secrets, key, "client_secret")).unwrap_or_default();
        return Ok((id, secret));
    }
    fallback.filter(|(id, _)| !id.is_empty()).ok_or_else(|| {
        format!("'{}' has no Client_ID. Add {{\"{key}\": {{\"Client_ID\": \"...\", \"Client_Secret\": \"...\"}}}} to its settings, apply them, then sign in.", instance.name)
    })
}

/// A completed browser sign-in, not yet stored. Holds tokens: it has no `Debug` on purpose.
pub struct SignedIn {
    account_key: &'static str,
    info: OAuth2Info,
    /// The account's display name when the provider reports one (Google), else empty.
    pub who: String,
}

impl SignedIn {
    /// The signed-in account itself, for a caller that keeps it in `UploadersConfig` rather than in an instance.
    pub fn into_account(self) -> OAuth2Info {
        self.info
    }
}

/// Runs the browser sign-in for `uploader` on a fresh account. Touches no store and no instance, so it can run on a
/// background thread. Cancel through `job.cancel`.
pub fn authorize_instance(
    job: &Job,
    uploader: &str,
    client: (String, String),
    config: &OAuth2ClientConfig,
    open_browser: impl FnOnce(&str),
    timeout: Duration,
) -> Result<SignedIn, String> {
    let account_key = oauth2_account_key_for(uploader).ok_or_else(|| format!("{uploader} does not sign in with OAuth 2.0."))?;
    let mut info = OAuth2Info::new(client.0, client.1);
    let mut errors = Vec::new();
    match authorize_in_browser(job, &mut errors, &mut info, config, open_browser, timeout) {
        Ok(()) => {}
        Err(OAuthListenerError::Cancelled) => return Err(tr(s::SignIn_Cancelled).into()),
        Err(OAuthListenerError::Timeout) => return Err(tr(s::SignIn_Timed_out).into()),
        Err(OAuthListenerError::AuthorizationFailed(m)) => {
            let detail = if errors.is_empty() { crate::oauth::listener::sanitize_provider_text(&m) } else { oauth_error_detail(&errors) };
            return Err(tr(s::SignIn_Failed).replace("{0}", &detail));
        }
        Err(e) => return Err(tr(s::SignIn_Failed).replace("{0}", &e.to_string())),
    }
    finish_signed_in(job, &mut errors, info, account_key, config)
}

/// A short, safe reason for a failed token request. `errors` holds the full HTTP report (request address, headers
/// and body), which must not reach the status line, so only the OAuth `"error"` value is taken from it.
fn oauth_error_detail(errors: &[String]) -> String {
    let text = errors.join("\n");
    let code = text
        .split_once("\"error\"")
        .map(|(_, rest)| rest.trim_start().trim_start_matches(':').trim_start())
        .and_then(|rest| rest.strip_prefix('"'))
        .map(|rest| rest.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ' ')).take(60).collect::<String>())
        .filter(|c| !c.is_empty());
    match code {
        Some(c) => format!("the provider answered \"{c}\""),
        None => "the provider did not accept the code".into(),
    }
}

/// Checks the token and looks up who signed in, for both mechanisms.
fn finish_signed_in(
    job: &Job,
    errors: &mut Vec<String>,
    info: OAuth2Info,
    account_key: &'static str,
    config: &OAuth2ClientConfig,
) -> Result<SignedIn, String> {
    if !info.is_authorized() {
        return Err(tr(s::SignIn_Not_accepted).into());
    }
    let mut who = String::new();
    if let Some(endpoint) = config.user_info_endpoint.as_deref()
        && let Some(user) = oauth2::fetch_user_info(job, errors, &info, endpoint)
    {
        who = user.name;
    }
    Ok(SignedIn { account_key, info, who })
}

/// How an instance signs in. See [`default_sign_in_method`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignInMethod {
    /// RFC 8252 loopback redirect: the app listens on `127.0.0.1` and the browser returns the code to it.
    Loopback,
    /// The provider shows a code (or PIN) after approval and the user pastes it into the app.
    PastedCode,
}

/// The mechanism ShareX's own client app of `uploader` can use, because it decides which redirect URIs are
/// registered with the provider and we cannot register new ones. Google accepts any loopback port for a desktop
/// client. Dropbox, Box, OneDrive and Gist were registered with `https://getsharex.com/callback/` (or none, so the
/// provider shows the code) and Imgur uses a PIN: all five stay on a pasted code.
pub fn default_sign_in_method(uploader: &str) -> SignInMethod {
    match uploader {
        "Dropbox" | "Box" | "OneDrive" | "Gist" | "Imgur" => SignInMethod::PastedCode,
        _ => SignInMethod::Loopback,
    }
}

/// The settings key, under the account object, that picks the mechanism (`"Sign_In_Method": "Loopback"` or
/// `"PastedCode"`). It applies to every instance that has it, also one using ShareX's shared client app (then a
/// provider that rejects the redirect gives a plain error); without it the provider's default is used.
pub const SIGN_IN_METHOD_KEY: &str = "Sign_In_Method";

/// The mechanism of `instance`: its `Sign_In_Method` setting if it has one, else [`default_sign_in_method`].
/// Imgur is always a PIN (its sign-in has no redirect).
pub fn sign_in_method_for(instance: &DestinationInstance) -> SignInMethod {
    let default = default_sign_in_method(&instance.uploader);
    if instance.uploader == "Imgur" {
        return default;
    }
    let chosen = account_key_for(&instance.uploader)
        .and_then(|k| instance.settings.get(k))
        .and_then(|o| o.get(SIGN_IN_METHOD_KEY))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase());
    match chosen.as_deref() {
        Some("loopback") => SignInMethod::Loopback,
        Some("pastedcode" | "pasted_code" | "pasted") => SignInMethod::PastedCode,
        _ => default,
    }
}

/// The redirect URI sent with a pasted-code sign-in: the page that shows the code. `None` sends none (Dropbox and
/// Box then use the one registered with the app, as ShareX 18 does); Imgur uses a PIN, not a redirect.
pub fn pasted_redirect_uri(uploader: &str) -> Option<&'static str> {
    match uploader {
        "OneDrive" => Some(onedrive::CALLBACK_URL),
        "Gist" => Some(gist::SHAREX_CALLBACK_URL),
        _ => None,
    }
}

/// A pasted-code sign-in that has opened the browser and waits for the code. Holds the PKCE verifier and the
/// client secret: it has no `Debug` on purpose.
#[derive(Clone)]
pub struct PendingCode {
    uploader: String,
    account_key: &'static str,
    info: OAuth2Info,
    config: OAuth2ClientConfig,
    redirect_uri: Option<String>,
    /// The address to open in the browser.
    pub url: String,
}

/// Builds the authorization address of a pasted-code sign-in (PKCE where configured, no loopback, no `state`:
/// the user carries the code by hand, so there is no redirect to forge). Opens nothing and stores nothing.
pub fn begin_pasted_code(uploader: &str, client: (String, String), config: &OAuth2ClientConfig) -> Result<PendingCode, String> {
    let account_key = oauth2_account_key_for(uploader).ok_or_else(|| format!("{uploader} does not sign in with OAuth 2.0."))?;
    let mut info = OAuth2Info::new(client.0, client.1);
    let redirect_uri = pasted_redirect_uri(uploader).map(str::to_string);
    let url = if uploader == "Imgur" {
        imgur::authorization_url(&info.client_id)
    } else {
        oauth2::build_authorization_url(&mut info, config, redirect_uri.as_deref(), None)
    };
    Ok(PendingCode { uploader: uploader.to_string(), account_key, info, config: config.clone(), redirect_uri, url })
}

/// Exchanges the pasted `code` (or PIN, or the whole redirect address) for tokens. Touches no store. On an error the
/// pending sign-in is unchanged, so the user can paste again.
pub fn complete_pasted_code(job: &Job, pending: &PendingCode, code: &str) -> Result<SignedIn, String> {
    complete_pasted_code_at(job, pending, code, None)
}

/// [`complete_pasted_code`] with the Imgur API base overridden, for tests (the other providers take their endpoint
/// from the config).
pub fn complete_pasted_code_at(job: &Job, pending: &PendingCode, code: &str, imgur_api_base: Option<&str>) -> Result<SignedIn, String> {
    let code = normalize_pasted_code(code)?;
    let mut info = pending.info.clone();
    let mut errors = Vec::new();
    let ok = if pending.uploader == "Imgur" {
        imgur::exchange_pin_at(job, &mut errors, &mut info, &code, imgur_api_base.unwrap_or(imgur::IMGUR_API_BASE))
    } else {
        oauth2::exchange_code(job, &mut errors, &mut info, &pending.config, &code, pending.redirect_uri.as_deref())
    };
    if !ok {
        let detail = oauth_error_detail(&errors);
        return Err(tr(s::SignIn_Failed).replace("{0}", &detail));
    }
    finish_signed_in(job, &mut errors, info, pending.account_key, &pending.config)
}

fn account_extra(key: &str, info: &OAuth2Info) -> BTreeMap<String, String> {
    let token = info.token.clone().unwrap_or_default();
    let mut extra = BTreeMap::new();
    extra.insert(format!("{key}.client_secret"), info.client_secret.clone());
    extra.insert(format!("{key}.access_token"), token.access_token);
    extra.insert(format!("{key}.refresh_token"), token.refresh_token);
    extra.insert(format!("{key}.expire_date"), token.expire_date.unwrap_or_default());
    // The settings-JSON spelling is replaced by the canonical entry above.
    extra.insert(format!("{key}.Client_Secret"), String::new());
    extra
}

fn set_account_object(settings: &mut Value, key: &str, client_id: &str) {
    if !settings.is_object() {
        *settings = json!({});
    }
    if let Value::Object(map) = settings {
        // The chosen sign-in mechanism is a setting, not a credential: it survives a sign-in.
        let method = map.get(key).and_then(|o| o.get(SIGN_IN_METHOD_KEY)).cloned();
        let mut account = serde_json::Map::new();
        account.insert("Client_ID".into(), json!(client_id));
        if let Some(m) = method {
            account.insert(SIGN_IN_METHOD_KEY.into(), m);
        }
        map.insert(key.to_string(), Value::Object(account));
    }
}

/// Stores a completed sign-in as the instance's own account: tokens and client secret in its secret entry, only the
/// `Client_ID` in its settings. The instance stays (or becomes) sealed. All or nothing: on an error `instance` is
/// unchanged and the store was not written. Call it against the instance as it is now (not a copy taken before the
/// browser opened), so a settings change made meanwhile is kept.
pub fn commit_sign_in(store: &dyn SecretStore, instance: &mut DestinationInstance, signed: &SignedIn) -> Result<(), String> {
    if oauth2_account_key_for(&instance.uploader) != Some(signed.account_key) {
        return Err(tr(s::DestinationInstance_Changed_while_signing_in).into());
    }
    let mut candidate = instance.clone();
    set_account_object(&mut candidate.settings, signed.account_key, &signed.info.client_id);
    set_user_info(&mut candidate.settings, &candidate.uploader.clone(), &signed.who);
    let extra = account_extra(signed.account_key, &signed.info);
    let _guard = entry_guard();
    seal_instance(store, &mut candidate, Some(&extra))
        .map_err(|e| tr(s::DestinationInstance_Account_not_stored).replace("{0}", &instance.name).replace("{1}", &e.to_string()))?;
    *instance = candidate;
    Ok(())
}

/// [`authorize_instance`] with explicit endpoints (tests point them at a mock), then [`commit_sign_in`]. Returns who
/// signed in, or an empty string. On any failure or timeout nothing is stored and `instance` is unchanged.
pub fn sign_in_instance_with_config(
    job: &Job,
    store: &dyn SecretStore,
    instance: &mut DestinationInstance,
    fallback_client: Option<(String, String)>,
    config: &OAuth2ClientConfig,
    open_browser: impl FnOnce(&str),
    timeout: Duration,
) -> Result<String, String> {
    let client = resolve_client(store, instance, fallback_client)?;
    let signed = authorize_instance(job, &instance.uploader, client, config, open_browser, timeout)?;
    commit_sign_in(store, instance, &signed)?;
    Ok(signed.who)
}

/// The consumer key and secret an OAuth 1.0a instance signs in with: its own (`ConsumerKey` in its settings, the
/// secret in its entry), else `fallback` (see [`legacy_oauth1_consumer_for`]). Fails with a plain message when there
/// is none.
pub fn resolve_oauth1_consumer(
    store: &dyn SecretStore,
    instance: &DestinationInstance,
    fallback: Option<(String, String)>,
) -> Result<(String, String), String> {
    let key = oauth1_account_key_for(&instance.uploader)
        .ok_or_else(|| format!("{} does not sign in with OAuth 1.0a.", instance.uploader))?;
    let secrets = load_instance_secrets(store, instance.secret_ref.as_deref())
        .map_err(|e| tr(s::DestinationInstance_Credentials_unreadable).replace("{0}", &instance.name).replace("{1}", &e.to_string()))?;
    let consumer_key = instance
        .settings
        .get(key)
        .and_then(|o| o.get("ConsumerKey"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(ck) = consumer_key {
        let secret = secret_of(&secrets, key, "ConsumerSecret")
            .or_else(|| secret_of(&secrets, key, "consumer_secret"))
            .unwrap_or_default();
        if !secret.is_empty() {
            return Ok((ck, secret));
        }
    }
    fallback
        .filter(|(ck, cs)| !ck.is_empty() && !cs.is_empty())
        .ok_or_else(|| {
            format!(
                "'{}' has no ConsumerKey / ConsumerSecret. Add {{\"{key}\": {{\"ConsumerKey\": \"...\", \"ConsumerSecret\": \"...\"}}}} to its settings, apply them, then sign in.",
                instance.name
            )
        })
}

/// OAuth 1.0a request-token, authorize, and access-token endpoints.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OAuth1Endpoints {
    pub request_token_url: String,
    pub authorize_url: String,
    pub access_token_url: String,
}

/// Real provider OAuth 1.0a endpoints for `uploader`.
pub fn oauth1_endpoints_for(uploader: &str) -> Result<OAuth1Endpoints, String> {
    match uploader {
        "Flickr" => Ok(OAuth1Endpoints {
            request_token_url: image_hosts::FLICKR_REQUEST_TOKEN_URL.into(),
            authorize_url: image_hosts::FLICKR_AUTHORIZE_URL.into(),
            access_token_url: image_hosts::FLICKR_ACCESS_TOKEN_URL.into(),
        }),
        _ => Err(format!("{uploader} does not sign in with OAuth 1.0a.")),
    }
}

/// An OAuth 1.0a sign-in that obtained a request token and waits for the pasted verifier. Holds consumer and request
/// token secrets: it has no `Debug` on purpose.
#[derive(Clone)]
pub struct PendingOAuth1 {
    uploader: String,
    account_key: &'static str,
    info: OAuthInfo,
    access_token_url: String,
    /// The authorization address to open in the browser.
    pub url: String,
}

/// A completed OAuth 1.0a sign-in, not yet stored. Holds tokens: it has no `Debug` on purpose.
pub struct SignedInOAuth1 {
    account_key: &'static str,
    info: OAuthInfo,
    /// The account's display name when the provider reports one, else empty.
    pub who: String,
}

impl SignedInOAuth1 {
    /// The signed-in OAuth 1.0a account itself.
    pub fn into_account(self) -> OAuthInfo {
        self.info
    }
}

/// Starts an OAuth 1.0a sign-in for `uploader` using its live provider endpoints. Makes an HTTP request to obtain a
/// request token, so call this off the UI thread. Touches no store.
pub fn begin_oauth1(job: &Job, uploader: &str, consumer: (String, String)) -> Result<PendingOAuth1, String> {
    let endpoints = oauth1_endpoints_for(uploader)?;
    begin_oauth1_at(job, uploader, consumer, &endpoints)
}

/// [`begin_oauth1`] with explicit endpoints (for tests and custom endpoints).
pub fn begin_oauth1_at(
    job: &Job,
    uploader: &str,
    consumer: (String, String),
    endpoints: &OAuth1Endpoints,
) -> Result<PendingOAuth1, String> {
    let account_key = oauth1_account_key_for(uploader)
        .ok_or_else(|| format!("{uploader} does not sign in with OAuth 1.0a."))?;
    if consumer.0.is_empty() || consumer.1.is_empty() {
        return Err(tr(s::DestinationInstance_Consumer_required).into());
    }
    let mut info = OAuthInfo::new(consumer.0, consumer.1);
    let mut errors = Vec::new();
    let url = match uploader {
        "Flickr" => image_hosts::flickr_authorization_url_at(
            job,
            &mut errors,
            &mut info,
            &endpoints.request_token_url,
            &endpoints.authorize_url,
        ),
        _ => return Err(format!("{uploader} does not sign in with OAuth 1.0a.")),
    };
    if job.is_cancelled() {
        return Err(tr(s::SignIn_Cancelled).into());
    }
    let Some(url) = url else {
        return Err(tr(s::SignIn_Not_accepted).into());
    };
    Ok(PendingOAuth1 {
        uploader: uploader.to_string(),
        account_key,
        info,
        access_token_url: endpoints.access_token_url.clone(),
        url,
    })
}

/// Exchanges the pasted OAuth 1.0a `verifier` (bare PIN/code or callback URL) for long-lived user tokens. Touches no
/// store. On an error `pending` is unchanged so the user can paste again.
pub fn complete_oauth1(job: &Job, pending: &PendingOAuth1, verifier: &str) -> Result<SignedInOAuth1, String> {
    let verifier = normalize_pasted_verifier(verifier)?;
    let mut info = pending.info.clone();
    let mut errors = Vec::new();
    let who = String::new();
    let ok = match pending.uploader.as_str() {
        "Flickr" => image_hosts::flickr_access_token_at(job, &mut errors, &mut info, &verifier, &pending.access_token_url),
        _ => return Err(format!("{} does not sign in with OAuth 1.0a.", pending.uploader)),
    };
    if job.is_cancelled() {
        return Err(tr(s::SignIn_Cancelled).into());
    }
    if !ok || !info.is_authorized() {
        return Err(tr(s::SignIn_Not_accepted).into());
    }
    Ok(SignedInOAuth1 { account_key: pending.account_key, info, who })
}

fn oauth1_account_extra(key: &str, info: &OAuthInfo) -> BTreeMap<String, String> {
    let mut extra = BTreeMap::new();
    extra.insert(format!("{key}.consumer_secret"), info.consumer_secret.clone());
    extra.insert(format!("{key}.UserToken"), info.user_token.clone());
    extra.insert(format!("{key}.user_secret"), info.user_secret.clone());
    // Clear temporary request tokens and any settings-JSON spelling of the consumer secret.
    extra.insert(format!("{key}.ConsumerSecret"), String::new());
    extra.insert(format!("{key}.AuthToken"), String::new());
    extra.insert(format!("{key}.auth_secret"), String::new());
    extra.insert(format!("{key}.auth_verifier"), String::new());
    extra
}

fn set_oauth1_account_object(settings: &mut Value, key: &str, consumer_key: &str) {
    if !settings.is_object() {
        *settings = json!({});
    }
    if let Value::Object(map) = settings {
        let mut account = serde_json::Map::new();
        account.insert("ConsumerKey".into(), json!(consumer_key));
        map.insert(key.to_string(), Value::Object(account));
    }
}

/// Stores a completed OAuth 1.0a sign-in as the instance's own account: consumer secret and user tokens in its secret
/// entry, only `ConsumerKey` in its settings. The instance
/// stays (or becomes) sealed. All or nothing: on an error `instance` is unchanged and the store was not written.
pub fn commit_oauth1_sign_in(
    store: &dyn SecretStore,
    instance: &mut DestinationInstance,
    signed: &SignedInOAuth1,
) -> Result<(), String> {
    if oauth1_account_key_for(&instance.uploader) != Some(signed.account_key) {
        return Err(tr(s::DestinationInstance_Changed_while_signing_in).into());
    }
    let mut candidate = instance.clone();
    set_oauth1_account_object(&mut candidate.settings, signed.account_key, &signed.info.consumer_key);
    let extra = oauth1_account_extra(signed.account_key, &signed.info);
    let _guard = entry_guard();
    seal_instance(store, &mut candidate, Some(&extra))
        .map_err(|e| tr(s::DestinationInstance_Account_not_stored).replace("{0}", &instance.name).replace("{1}", &e.to_string()))?;
    *instance = candidate;
    Ok(())
}

/// Deletes this instance's tokens from its own secret entry. It keeps the account object (`Client_ID` / `ConsumerKey`)
/// and app secret, so the instance stays sealed and can sign in again. Another instance and `UploadersConfig.json` are
/// not touched.
pub fn sign_out_instance(store: &dyn SecretStore, instance: &mut DestinationInstance) -> Result<(), String> {
    let Some(key) = account_key_for(&instance.uploader) else { return Ok(()) };
    if instance.secret_ref.is_none() {
        return Ok(());
    }
    let mut extra = BTreeMap::new();
    let mut candidate = instance.clone();
    if is_oauth1_uploader(&instance.uploader) {
        for field in ["UserToken", "user_secret", "AuthToken", "auth_secret", "auth_verifier"] {
            extra.insert(format!("{key}.{field}"), String::new());
        }
    } else {
        for field in ["access_token", "refresh_token", "expire_date"] {
            extra.insert(format!("{key}.{field}"), String::new());
        }
        set_user_info(&mut candidate.settings, &candidate.uploader.clone(), "");
    }
    let _guard = entry_guard();
    seal_instance(store, &mut candidate, Some(&extra))
        .map_err(|e| tr(s::DestinationInstance_Account_not_removed).replace("{0}", &instance.name).replace("{1}", &e.to_string()))?;
    *instance = candidate;
    Ok(())
}

/// Uploaders that refresh an expired token themselves in C# ShareX. Dropbox and Gist do not (C# only checks the token
/// is present), so they are not refreshed here either.
fn refreshes_in_csharp(uploader: &str) -> bool {
    matches!(uploader, "Imgur" | "OneDrive" | "Box" | "GoogleDrive" | "YouTube" | "GoogleCloudStorage")
}

/// What a refresh before an upload did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RefreshReport {
    /// The upload uses a freshly refreshed token.
    pub refreshed: bool,
    /// Text for the user when the new token could not be stored (the provider may have invalidated the old refresh
    /// token, so the account may need a new sign-in). Put it in the upload result.
    pub warning: Option<String>,
}

/// Refreshes the sealed instance's expired token in `cfg` (the instance applied on top of the legacy config, in memory)
/// and writes the new token to that instance's own secret entry, so the next upload does not refresh again. Uploaders
/// refresh on a clone that is dropped after the upload, so without this a refreshed token (and a rotated refresh token)
/// would be lost. `Err` means the refresh itself failed; the upload then reports its own login error.
///
/// The write-back is a compare-and-swap (see `persist_token`): a sign-in, sign-out or removal that happened while the
/// refresh was running wins, and the refreshed token is dropped for the entry.
pub fn refresh_before_upload(job: &Job, store: &dyn SecretStore, instance: &DestinationInstance, cfg: &mut UploadersConfig) -> Result<RefreshReport, String> {
    refresh_before_upload_at(job, store, instance, cfg, None)
}

/// [`refresh_before_upload`] with an endpoint override for tests: the API base for Imgur, the token endpoint otherwise.
pub fn refresh_before_upload_at(
    job: &Job,
    store: &dyn SecretStore,
    instance: &DestinationInstance,
    cfg: &mut UploadersConfig,
    endpoint: Option<&str>,
) -> Result<RefreshReport, String> {
    let none = RefreshReport::default();
    let Some(secret_ref) = instance.secret_ref.as_deref() else { return Ok(none) };
    let uploader = instance.uploader.as_str();
    if !refreshes_in_csharp(uploader) {
        return Ok(none);
    }
    let Some(key) = oauth2_account_key_for(uploader) else { return Ok(none) };
    let Some(Some(info)) = oauth2_slot_mut(cfg, key) else { return Ok(none) };
    let expired = info.token.as_ref().is_some_and(OAuth2Token::is_expired);
    let has_refresh = info.token.as_ref().is_some_and(|t| !t.refresh_token.is_empty());
    if !info.is_authorized() || !expired || !has_refresh {
        return Ok(none);
    }
    let started = info.token.as_ref().map(|t| t.refresh_token.clone()).unwrap_or_default();
    let mut fresh = info.clone();
    let mut errors = Vec::new();
    let ok = match uploader {
        "Imgur" => imgur::refresh_access_token_at(job, &mut errors, &mut fresh, endpoint.unwrap_or(imgur::IMGUR_API_BASE)),
        // Box takes a refresh token once: uploads that start together share the one refresh (#1810).
        "Box" => box_storage::refresh_token_coordinated(
            job,
            &mut errors,
            &mut fresh,
            endpoint.unwrap_or(box_storage::TOKEN_URL),
            Some(&cfg.refresh_coordinator),
        ),
        "OneDrive" => onedrive::refresh_token_at(job, &mut errors, &mut fresh, endpoint.unwrap_or(onedrive::TOKEN_ENDPOINT)),
        _ => {
            let mut config = oauth2_client_config_for(uploader).ok_or_else(|| "no OAuth 2.0 configuration".to_string())?;
            if let Some(e) = endpoint {
                config.token_endpoint = e.to_string();
            }
            oauth2::refresh_token(job, &mut errors, &mut fresh, &config)
        }
    };
    if !ok {
        return Err(tr(s::DestinationInstance_Token_not_refreshed).replace("{0}", &instance.name));
    }
    // This upload uses the refreshed account whether or not it could be stored.
    let stored = persist_token(store, secret_ref, key, &started, &fresh);
    if let Some(slot) = oauth2_slot_mut(cfg, key) {
        *slot = Some(fresh);
    }
    let warning = stored.err().map(|e| {
        tr(s::DestinationInstance_Refreshed_not_stored).replace("{0}", &instance.name).replace("{1}", &e)
    });
    Ok(RefreshReport { refreshed: true, warning })
}

/// Stores the token an upload of `instance` refreshed by itself, if its entry still holds the one the upload started from.
pub(crate) fn store_refreshed(store: &dyn SecretStore, instance: &DestinationInstance, refreshed: &crate::oauth::RefreshedOAuth) -> Result<bool, String> {
    let (Some(secret_ref), Some(key)) = (instance.secret_ref.as_deref(), oauth2_account_key_for(&instance.uploader)) else { return Ok(false) };
    let started = refreshed.initial_token.as_ref().map(|t| t.refresh_token.as_str()).unwrap_or_default();
    let info = OAuth2Info { token: Some(refreshed.token.clone()), ..Default::default() };
    persist_token(store, secret_ref, key, started, &info)
        .map_err(|e| tr(s::DestinationInstance_Refreshed_not_stored).replace("{0}", &instance.name).replace("{1}", &e))
}

/// Writes the token fields of `info` into the entry at `secret_ref`, and only those three fields, if the entry still holds
/// the refresh token this refresh started from. `Ok(false)`: the entry changed (a newer sign-in or sign-out) or is gone
/// (the instance was removed), so nothing is written and no entry is created.
fn persist_token(store: &dyn SecretStore, secret_ref: &str, key: &str, started: &str, info: &OAuth2Info) -> Result<bool, String> {
    let _guard = entry_guard();
    let fail = |e: &dyn std::fmt::Display| e.to_string();
    if store.get(secret_ref).map_err(|e| fail(&e))?.is_none() {
        return Ok(false);
    }
    let mut secrets = load_instance_secrets(store, Some(secret_ref)).map_err(|e| fail(&e))?;
    let current = secret_of(&secrets, key, "refresh_token").unwrap_or_default();
    if current != started {
        return Ok(false);
    }
    let token = info.token.clone().unwrap_or_default();
    for (field, value) in [
        ("access_token", token.access_token),
        ("refresh_token", token.refresh_token),
        ("expire_date", token.expire_date.unwrap_or_default()),
    ] {
        let path = format!("{key}.{field}");
        if value.is_empty() {
            secrets.remove(&path);
        } else {
            secrets.insert(path, value);
        }
    }
    let json = serde_json::to_string(&secrets).map_err(|e| fail(&e))?;
    store.set(secret_ref, &json).map_err(|e| fail(&e))?;
    Ok(true)
}

/// A copy of an instance's secret entry, to put back if the route table cannot be written after the entry was.
pub struct EntrySnapshot {
    key: String,
    raw: Option<String>,
}

/// Remembers the entry `instance` is (or would be) stored under. Take it before [`commit_sign_in`] or [`sign_out_instance`].
pub fn snapshot_entry(store: &dyn SecretStore, instance: &DestinationInstance) -> Result<EntrySnapshot, String> {
    let key = instance.secret_ref.clone().unwrap_or_else(|| instance_secret_key(&instance.uploader, &instance.id));
    let raw = store.get(&key).map_err(|e| tr(s::DestinationInstance_Credentials_unreadable).replace("{0}", &instance.name).replace("{1}", &e.to_string()))?;
    Ok(EntrySnapshot { key, raw })
}

/// Puts the entry back exactly as it was when the snapshot was taken (deleting it if it did not exist).
pub fn restore_entry(store: &dyn SecretStore, snapshot: &EntrySnapshot) {
    let _guard = entry_guard();
    let result = match &snapshot.raw {
        Some(raw) => store.set(&snapshot.key, raw),
        None => store.delete(&snapshot.key),
    };
    if let Err(e) = result {
        log::warn!("The secret entry {} could not be restored: {e}", snapshot.key);
    }
}
