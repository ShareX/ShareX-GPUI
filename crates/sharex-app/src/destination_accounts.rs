//! The account card at the top of a Destination settings page (`DestinationSettingsAccounts`): the sign-in and login rows
//! of each provider.
//!
//! Every account is the one of `UploadersConfig`, which the uploaders read for a destination chosen without routes, and
//! which `UploadersConfig.json` keeps as C# ShareX does. Nothing here reads or writes destination instances, routes or
//! the secret store.
//!
//! Every sign-in uses ShareX's own client ([`sharex_uploaders::api_keys`], C# `UploaderOAuthClientFactory`), and
//! Disconnect removes the whole account, as C# does. A build without the keys reports "Authorization failed".

use crate::destination_pages::{self as pages, Step};
use crate::destination_settings::{DestinationUiState, status_row};
use crate::state::AppState;
use gpui::{App, Entity};
use serde_json::Value;
use sharex_l10n::{tr, uploaders as s};
use sharex_ui::settings::{Card, Row};
use sharex_uploaders::instance_oauth::{self, PendingCode};
use sharex_uploaders::legacy_secrets as legacy;
use sharex_uploaders::oauth::{OAuth2Info, OAuthInfo, OAuthUserInfo};
use sharex_uploaders::{Job, UploadersConfig, api_keys, box_storage, file_hosts, image_hosts, imgur, mega, onedrive, shorteners, text_hosts};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// How long a browser sign-in waits for the provider's redirect before it gives up.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(180);

/// A sign-in that opened the authorization page and waits for the code. Nothing is stored until it succeeds.
#[derive(Clone)]
pub(crate) enum Pending {
    Code(Box<PendingCode>),
    Bitly(OAuth2Info),
    OAuth1(OAuthInfo),
}

/// A provider that signs in by showing a code to paste (`BasicOAuth2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CodeProvider {
    Imgur,
    Gist,
    Dropbox,
    OneDrive,
    Box,
    Bitly,
}

impl CodeProvider {
    fn account(self, config: &mut UploadersConfig) -> &mut Option<OAuth2Info> {
        match self {
            Self::Imgur => &mut config.imgur_oauth2_info,
            Self::Gist => &mut config.gist_oauth2_info,
            Self::Dropbox => &mut config.dropbox_oauth2_info,
            Self::OneDrive => &mut config.onedrive_v2_oauth2_info,
            Self::Box => &mut config.box_oauth2_info,
            Self::Bitly => &mut config.bitly_oauth2_info,
        }
    }

    fn account_ref(self, config: &UploadersConfig) -> Option<&OAuth2Info> {
        match self {
            Self::Imgur => config.imgur_oauth2_info.as_ref(),
            Self::Gist => config.gist_oauth2_info.as_ref(),
            Self::Dropbox => config.dropbox_oauth2_info.as_ref(),
            Self::OneDrive => config.onedrive_v2_oauth2_info.as_ref(),
            Self::Box => config.box_oauth2_info.as_ref(),
            Self::Bitly => config.bitly_oauth2_info.as_ref(),
        }
    }

    /// ShareX's own client of this provider, if this build has one.
    fn client(self) -> Option<(String, String)> {
        api_keys::oauth2_client(self.uploader()).map(|(id, secret)| (id.to_string(), secret.to_string()))
    }

    /// The uploader id [`instance_oauth`] knows; bit.ly has its own code exchange.
    fn uploader(self) -> &'static str {
        match self {
            Self::Imgur => "Imgur",
            Self::Gist => "Gist",
            Self::Dropbox => "Dropbox",
            Self::OneDrive => "OneDrive",
            Self::Box => "Box",
            Self::Bitly => "Bitly",
        }
    }

    fn oauth_prefix(self) -> &'static str {
        match self {
            Self::Imgur => "/ImgurOAuth2Info/",
            Self::Gist => "/GistOAuth2Info/",
            Self::Dropbox => "/DropboxOAuth2Info/",
            Self::OneDrive => "/OneDriveV2OAuth2Info/",
            Self::Box => "/BoxOAuth2Info/",
            Self::Bitly => "/BitlyOAuth2Info/",
        }
    }
}

/// A Google account, signed in through the loopback redirect (`LoopbackOAuth`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GoogleProvider {
    Drive,
    YouTube,
    CloudStorage,
}

impl GoogleProvider {
    fn uploader(self) -> &'static str {
        match self {
            Self::Drive => "GoogleDrive",
            Self::YouTube => "YouTube",
            Self::CloudStorage => "GoogleCloudStorage",
        }
    }

    fn oauth_prefix(self) -> &'static str {
        match self {
            Self::Drive => "/GoogleDriveOAuth2Info/",
            Self::YouTube => "/YouTubeOAuth2Info/",
            Self::CloudStorage => "/GoogleCloudStorageOAuth2Info/",
        }
    }

    fn account(self, config: &UploadersConfig) -> (Option<&OAuth2Info>, Option<&OAuthUserInfo>) {
        match self {
            Self::Drive => (config.google_drive_oauth2_info.as_ref(), config.google_drive_user_info.as_ref()),
            Self::YouTube => (config.youtube_oauth2_info.as_ref(), config.youtube_user_info.as_ref()),
            Self::CloudStorage => (config.google_cloud_storage_oauth2_info.as_ref(), config.google_cloud_storage_user_info.as_ref()),
        }
    }

    /// `setAccount`.
    pub(crate) fn set_account(self, config: &mut UploadersConfig, info: Option<OAuth2Info>, user: Option<OAuthUserInfo>) {
        match self {
            Self::Drive => (config.google_drive_oauth2_info, config.google_drive_user_info) = (info, user),
            Self::YouTube => (config.youtube_oauth2_info, config.youtube_user_info) = (info, user),
            Self::CloudStorage => (config.google_cloud_storage_oauth2_info, config.google_cloud_storage_user_info) = (info, user),
        }
        config.legacy_secrets.forget_prefix(self.oauth_prefix());
    }

    /// ShareX's own Google client, if this build has one: C# signs all three in with it (`CreateGoogle`).
    fn client(self) -> Option<(String, String)> {
        api_keys::oauth2_client(self.uploader()).map(|(id, secret)| (id.to_string(), secret.to_string()))
    }
}

/// Disconnect for a pasted-code OAuth 2.0 provider: removes the account (`setInfo(null)`) and drops any preserved
/// legacy token blobs.
pub(crate) fn disconnect_code(provider: CodeProvider, config: &mut UploadersConfig) {
    *provider.account(config) = None;
    config.legacy_secrets.forget_prefix(provider.oauth_prefix());
}

/// Disconnect for a Google loopback OAuth 2.0 provider: removes the account and its user (`setAccount(null, null)`)
/// and drops any preserved legacy token blobs.
pub(crate) fn disconnect_google(provider: GoogleProvider, config: &mut UploadersConfig) {
    provider.set_account(config, None, None);
}

/// Disconnect for Flickr OAuth 1.0a: removes the account and drops any preserved legacy token blobs.
pub(crate) fn disconnect_flickr(config: &mut UploadersConfig) {
    config.flickr_oauth_info = None;
    config.legacy_secrets.forget_prefix("/FlickrOAuthInfo/");
}

fn connected_text(connected: bool) -> &'static str {
    tr(if connected { s::DestinationSettings_Connected } else { s::DestinationSettings_Not_connected })
}

/// What a connect or login reports: the status line and whether it is a success.
type Report = (String, Option<bool>);

fn success(ok: bool, failure: sharex_l10n::Key) -> Report {
    (if ok { tr(s::DestinationSettings_Connected).into() } else { tr(failure).into() }, Some(ok))
}

/// The first sanitized error of a request, else the C# failure text.
fn failed(errors: Vec<String>, failure: sharex_l10n::Key) -> Report {
    (first_error(&errors, failure), Some(false))
}

/// The first of `errors` that can be shown, sanitized; `fallback` when none can.
pub(crate) fn first_error(errors: &[String], fallback: sharex_l10n::Key) -> String {
    errors.iter().find_map(|e| sanitize_status_text(e)).unwrap_or_else(|| tr(fallback).into())
}

/// Sanitizes an error string before showing it in a Destination Settings status row, stripping raw HTTP `error_report`
/// sections (signed URLs, query parameters, headers, bodies, stack traces), URL credentials/queries/fragments, and
/// control characters.
pub(crate) fn sanitize_status_error(raw: &str, fallback: sharex_l10n::Key) -> String {
    sanitize_status_text(raw).unwrap_or_else(|| tr(fallback).into())
}

fn sanitize_status_text(raw: &str) -> Option<String> {
    const MAX_CHARS: usize = 200;
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let report_header = format!("{}\n", tr(s::Uploader_Error_message));
    let first_line = if let Some(rest) = normalized.strip_prefix(&report_header).or_else(|| normalized.strip_prefix("Error message:\n")) {
        rest.split("\n\n").next().unwrap_or("").lines().map(str::trim).find(|l| !l.is_empty())?
    } else {
        normalized.lines().map(str::trim).find(|l| !l.is_empty())?
    };

    if first_line.starts_with('<') || first_line.starts_with('{') || first_line.starts_with('[') {
        return None;
    }

    let without_urls = strip_urls_for_status(first_line);
    if has_query_secret_pair(&without_urls) {
        return None;
    }
    let clean: String = without_urls.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let clean = clean.trim();
    if clean.is_empty() {
        return None;
    }
    if clean.chars().count() > MAX_CHARS {
        let mut truncated: String = clean.chars().take(MAX_CHARS - 1).collect();
        truncated.push('…');
        Some(truncated)
    } else {
        Some(clean.to_string())
    }
}

fn has_query_secret_pair(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    [
        "oauth_signature=",
        "oauth_consumer_secret=",
        "oauth_token_secret=",
        "oauth_verifier=",
        "client_secret=",
        "access_token=",
        "refresh_token=",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn strip_urls_for_status(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut cursor = 0;
    while let Some(rel) = line[cursor..].find("://") {
        let colon = cursor + rel;
        let scheme_start = line[cursor..colon]
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')))
            .map_or(cursor, |idx| cursor + idx + line[cursor + idx..].chars().next().map_or(1, char::len_utf8));
        let scheme = &line[scheme_start..colon];
        let valid_scheme = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && (scheme_start == 0 || !line[..scheme_start].ends_with(|c: char| c.is_ascii_alphanumeric()));
        if !valid_scheme {
            out.push_str(&line[cursor..colon + 3]);
            cursor = colon + 3;
            continue;
        }

        out.push_str(&line[cursor..colon + 3]);
        let body_start = colon + 3;
        let raw_end = line[body_start..]
            .find(|c: char| c.is_whitespace() || matches!(c, '\x22' | '\'' | '<' | '>' | ')' | ']'))
            .map_or(line.len(), |end| body_start + end);
        let raw_span = &line[body_start..raw_end];
        let trimmed_span = raw_span.trim_end_matches([':', ';', ',', '.']);
        let suffix = &raw_span[trimmed_span.len()..];

        let without_qf = trimmed_span.split(['?', '#']).next().unwrap_or("");
        let (authority, path) = match without_qf.find('/') {
            Some(slash) => (&without_qf[..slash], &without_qf[slash..]),
            None => (without_qf, ""),
        };
        let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        out.push_str(host);
        out.push_str(path);
        out.push_str(suffix);
        cursor = raw_end;
    }
    out.push_str(&line[cursor..]);
    out
}

pub(crate) fn job(cx: &App, ui: &Entity<DestinationUiState>, page: &'static str) -> Job {
    Job { proxy: crate::upload::job_proxy(&AppState::get(cx).config), cancel: ui.read(cx).cancel_flag(page), ..Default::default() }
}

/// Runs `work` off the UI thread and hands its result to `apply`, which stores what it signed in and says what the status
/// line shows. A result of a request the user has since replaced or disconnected is dropped.
fn run<T: Send + 'static>(
    ui: &Entity<DestinationUiState>,
    page: &'static str,
    cx: &mut App,
    work: impl FnOnce(Job) -> T + Send + 'static,
    apply: impl FnOnce(T, &mut App) -> Report + 'static,
) {
    let generation = ui.update(cx, |ui, _| ui.restart(page));
    let job = job(cx, ui, page);
    let work = sharex_ui::large_stack::spawn("destination-account", move || work(job));
    let ui = ui.clone();
    cx.spawn(async move |cx| {
        let outcome = work.await;
        cx.update(|cx| {
            if !ui.read(cx).is_current(page, generation) {
                return;
            }
            let (text, connected) = match outcome {
                Ok(result) => apply(result, cx),
                Err(e) => (e.to_string(), Some(false)),
            };
            ui.update(cx, |ui, cx| {
                ui.set_status(page, text, connected);
                cx.notify();
            });
            // The window may have closed, and saved, while the request ran.
            if ui.read(cx).closed() {
                AppState::get_mut(cx).save_uploaders();
            }
            cx.refresh_windows();
        });
    })
    .detach();
}

fn report(ui: &Entity<DestinationUiState>, page: &'static str, text: impl Into<String>, connected: Option<bool>, cx: &mut App) {
    let text = text.into();
    ui.update(cx, |ui, cx| {
        ui.set_status(page, text, connected);
        cx.notify();
    });
    cx.refresh_windows();
}

/// A button of a card.
type Button = (gpui::SharedString, Rc<dyn Fn(&mut gpui::Window, &mut App)>);

fn button(label: sharex_l10n::Key, action: impl Fn(&mut App) + 'static) -> Button {
    (tr(label).into(), Rc::new(move |_, cx| action(cx)))
}

fn open_button(label: sharex_l10n::Key, url: impl Fn(&App) -> Option<String> + 'static) -> Button {
    button(label, move |cx| {
        if let Some(url) = url(cx) {
            sharex_core::shell::open_url(&url);
        }
    })
}

/// A text box over one of the window's own values, which the settings do not keep (a code, a user name, a password).
fn own_box(ui: &Entity<DestinationUiState>, page: &'static str, field: &'static str, label: sharex_l10n::Key) -> Row {
    let (get, set) = (ui.clone(), ui.clone());
    Row::text(
        tr(label),
        move |cx| get.read(cx).field(page, field),
        move |value, cx| set.update(cx, |ui, _| ui.set_field(page, field, value)),
    )
}

/// A text box over a setting.
fn setting_box(label: sharex_l10n::Key, path: Vec<Step>) -> Row {
    let get = path.clone();
    Row::text(
        tr(label),
        move |cx| pages::get_text(&AppState::get(cx).uploaders, &get),
        move |value, cx| {
            if let Err(e) = pages::set(&mut AppState::get_mut(cx).uploaders, &path, Value::String(value)) {
                log::warn!("destination settings: {e}");
            }
        },
    )
}

/// The account card of page `page`, if it has one.
pub(crate) fn card(page: &'static str, ui: &Entity<DestinationUiState>, config: &UploadersConfig) -> Option<Card> {
    Some(match page {
        "imgur" => code_card(page, CodeProvider::Imgur, ui),
        "gist" => code_card(page, CodeProvider::Gist, ui),
        "dropbox" => code_card(page, CodeProvider::Dropbox, ui),
        "onedrive" => code_card(page, CodeProvider::OneDrive, ui),
        "box" => code_card(page, CodeProvider::Box, ui),
        "bitly" => code_card(page, CodeProvider::Bitly, ui),
        "google-drive" => google_card(page, GoogleProvider::Drive, ui),
        "youtube" => google_card(page, GoogleProvider::YouTube, ui),
        "google-cloud-storage" => google_card(page, GoogleProvider::CloudStorage, ui),
        "flickr" => flickr_card(page, ui),
        "mega" => mega_card(page, ui),
        "imageshack" => imageshack_card(page, ui),
        "pastebin" => pastebin_card(page, ui),
        "paste-ee" => Card::new(
            tr(s::DestinationSettings_Account),
            vec![Row::buttons(vec![open_button(s::DestinationSettings_Get_user_key, |_| {
                Some(format!("https://paste.ee/account/api/authorize/{}", api_keys::PASTE_EE_KEY))
            })])],
        ),
        "puush" => key_login_card(page, "puush", vec![Step::Key("PuushAPIKey")], ui),
        "lobfile" => key_login_card(page, "LobFile", vec![Step::Key("LithiioSettings"), Step::Key("UserAPIKey")], ui),
        "pushbullet" => pushbullet_card(page, ui, config),
        _ => return None,
    })
    .map(|c| c.label_width(crate::destination_settings::LABEL_WIDTH))
}

fn code_card(page: &'static str, provider: CodeProvider, ui: &Entity<DestinationUiState>) -> Card {
    let status = status_row(ui, page, s::DestinationSettings_Status, move |cx| {
        let connected = provider.account_ref(&AppState::get(cx).uploaders).is_some_and(OAuth2Info::is_authorized);
        (connected_text(connected).into(), Some(connected))
    });
    let (open, complete, refresh, clear) = (ui.clone(), ui.clone(), ui.clone(), ui.clone());
    Card::new(
        tr(s::DestinationSettings_Account),
        vec![
            status,
            own_box(ui, page, "code", s::DestinationSettings_Authorization_code),
            Row::buttons(vec![
                button(s::DestinationSettings_Open_authorization_page, move |cx| open_code_page(&open, page, provider, cx)),
                button(s::DestinationSettings_Complete_authorization, move |cx| complete_code(&complete, page, provider, cx)),
                button(s::DestinationSettings_Refresh_token, move |cx| refresh_token(&refresh, page, provider, cx)),
                button(s::DestinationSettings_Disconnect, move |cx| {
                    disconnect_code(provider, &mut AppState::get_mut(cx).uploaders);
                    clear.update(cx, |ui, _| ui.forget(page));
                    cx.refresh_windows();
                }),
            ]),
        ],
    )
}

/// The pending sign-in of a pasted-code provider and the page to open, with ShareX's own client (`createInfo()`).
pub(crate) fn begin_code(provider: CodeProvider) -> Result<(Pending, String), String> {
    begin_code_with(provider, provider.client())
}

/// [`begin_code`] with the given client; `None` reports "Authorization failed".
pub(crate) fn begin_code_with(provider: CodeProvider, client: Option<(String, String)>) -> Result<(Pending, String), String> {
    let client = client.ok_or_else(|| tr(s::DestinationSettings_Authorization_failed).to_string())?;
    if provider == CodeProvider::Bitly {
        let url = shorteners::bitly_authorization_url(&client.0);
        return Ok((Pending::Bitly(OAuth2Info::new(client.0, client.1)), url));
    }
    let oauth = instance_oauth::oauth2_client_config_for(provider.uploader()).ok_or("no OAuth client configuration")?;
    let pending = instance_oauth::begin_pasted_code(provider.uploader(), client, &oauth)?;
    let url = pending.url.clone();
    Ok((Pending::Code(Box::new(pending)), url))
}

fn open_code_page(ui: &Entity<DestinationUiState>, page: &'static str, provider: CodeProvider, cx: &mut App) {
    match begin_code(provider) {
        Ok((pending, url)) => {
            ui.update(cx, |ui, _| {
                ui.restart(page);
                ui.set_pending(page, pending);
            });
            sharex_core::shell::open_url(&url);
            report(ui, page, tr(s::DestinationSettings_Authorization_page_opened), None, cx);
        }
        Err(e) => report(ui, page, sanitize_status_error(&e, s::DestinationSettings_Authorization_failed), Some(false), cx),
    }
}

fn complete_code(ui: &Entity<DestinationUiState>, page: &'static str, provider: CodeProvider, cx: &mut App) {
    let code = ui.read(cx).field(page, "code").trim().to_string();
    let pending = ui.read(cx).pending(page);
    let Some(pending) = pending.filter(|_| !code.is_empty()) else {
        return report(ui, page, tr(s::DestinationSettings_Authorization_failed), Some(false), cx);
    };
    let reset_ui = ui.clone();
    run(
        ui,
        page,
        cx,
        move |job| match pending {
            Pending::Code(pending) => instance_oauth::complete_pasted_code(&job, &pending, &code).map(|signed| signed.into_account()),
            Pending::Bitly(mut info) => {
                let mut errors = Vec::new();
                if shorteners::bitly_exchange_code(&job, &mut errors, &mut info, &code) {
                    Ok(info)
                } else {
                    Err(failed(errors, s::DestinationSettings_Authorization_failed).0)
                }
            }
            Pending::OAuth1(_) => Err(tr(s::DestinationSettings_Authorization_failed).into()),
        },
        move |result, cx| match result {
            Ok(info) => {
                let config = &mut AppState::get_mut(cx).uploaders;
                *provider.account(config) = Some(info);
                config.legacy_secrets.forget_prefix(provider.oauth_prefix());
                reset_ui.update(cx, |ui, _| ui.reset_provider_state(page));
                success(true, s::DestinationSettings_Authorization_failed)
            }
            Err(e) => (sanitize_status_error(&e, s::DestinationSettings_Authorization_failed), Some(false)),
        },
    );
}

/// `Refresh token`: only Imgur, OneDrive and Box have one (`IOAuth2`); the others report the failure C# does.
fn refresh_token(ui: &Entity<DestinationUiState>, page: &'static str, provider: CodeProvider, cx: &mut App) {
    let account = provider.account_ref(&AppState::get(cx).uploaders).cloned();
    let Some(mut info) = account.filter(|_| matches!(provider, CodeProvider::Imgur | CodeProvider::OneDrive | CodeProvider::Box)) else {
        return report(ui, page, tr(s::DestinationSettings_Token_refresh_failed), Some(false), cx);
    };
    // Box takes a refresh token once, so the refresh here shares the one the uploads that run at the same time
    // make, instead of the two of them taking the same token (#1810).
    let coordinator = AppState::get(cx).uploaders.refresh_coordinator.clone();
    run(
        ui,
        page,
        cx,
        move |job| {
            let mut errors = Vec::new();
            let ok = match provider {
                CodeProvider::Imgur => imgur::refresh_access_token(&job, &mut errors, &mut info),
                CodeProvider::OneDrive => onedrive::refresh_token(&job, &mut errors, &mut info),
                _ => box_storage::refresh_token_with_coordinator(&job, &mut errors, &mut info, &coordinator),
            };
            if ok { Ok(info) } else { Err(failed(errors, s::DestinationSettings_Token_refresh_failed).0) }
        },
        move |result, cx| match result {
            Ok(info) => {
                let config = &mut AppState::get_mut(cx).uploaders;
                *provider.account(config) = Some(info);
                config.legacy_secrets.forget_prefix(provider.oauth_prefix());
                success(true, s::DestinationSettings_Token_refresh_failed)
            }
            Err(e) => (sanitize_status_error(&e, s::DestinationSettings_Token_refresh_failed), Some(false)),
        },
    );
}

fn google_card(page: &'static str, provider: GoogleProvider, ui: &Entity<DestinationUiState>) -> Card {
    let status = status_row(ui, page, s::DestinationSettings_Status, move |cx| {
        let (info, user) = provider.account(&AppState::get(cx).uploaders);
        let connected = info.as_ref().is_some_and(|i| OAuth2Info::is_authorized(i));
        let name = user.map(|u| u.name.trim()).filter(|n| connected && !n.is_empty());
        let text = match name {
            Some(name) => tr(s::DestinationSettings_Connected_as).replace("{0}", name),
            None => connected_text(connected).into(),
        };
        (text, Some(connected))
    });
    let (connect, disconnect) = (ui.clone(), ui.clone());
    Card::new(
        tr(s::DestinationSettings_Account),
        vec![
            status,
            Row::buttons(vec![
                button(s::DestinationSettings_Connect_account, move |cx| connect_google(&connect, page, provider, cx)),
                button(s::DestinationSettings_Disconnect, move |cx| {
                    disconnect_google(provider, &mut AppState::get_mut(cx).uploaders);
                    // Also stops a sign-in that waits for the browser.
                    disconnect.update(cx, |ui, _| ui.forget(page));
                    cx.refresh_windows();
                }),
            ]),
        ],
    )
}

fn connect_google(ui: &Entity<DestinationUiState>, page: &'static str, provider: GoogleProvider, cx: &mut App) {
    let client = provider.client();
    let (Some(client), Some(oauth)) = (client, instance_oauth::oauth2_client_config_for(provider.uploader())) else {
        return report(ui, page, tr(s::DestinationSettings_Authorization_failed), Some(false), cx);
    };
    // `OAuthListenerWindowIntegration.Show`: the waiting window, closed when the sign-in ends.
    let waiting: Rc<std::cell::RefCell<Option<crate::oauth_listener_window::Waiting>>> = Rc::default();
    let finished = waiting.clone();
    run(
        ui,
        page,
        cx,
        move |job| {
            instance_oauth::authorize_instance(&job, provider.uploader(), client, &oauth, sharex_core::shell::open_url, SIGN_IN_TIMEOUT)
                .map(|signed| {
                    let user = OAuthUserInfo { name: signed.who.clone(), ..Default::default() };
                    (signed.into_account(), user)
                })
        },
        move |result, cx| {
            if let Some(waiting) = finished.borrow_mut().take() {
                waiting.finish(cx);
            }
            match result {
                Ok((info, user)) => {
                    let name = user.name.clone();
                    provider.set_account(&mut AppState::get_mut(cx).uploaders, Some(info), Some(user));
                    let text = if name.trim().is_empty() {
                        tr(s::DestinationSettings_Connected).into()
                    } else {
                        tr(s::DestinationSettings_Connected_as).replace("{0}", &name)
                    };
                    (text, Some(true))
                }
                Err(e) => (sanitize_status_error(&e, s::DestinationSettings_Authorization_failed), Some(false)),
            }
        },
    );
    report(ui, page, tr(s::DestinationSettings_Authorization_page_opened), None, cx);
    // Cancel stops the sign-in as Disconnect does, which leaves the account as it was.
    let cancel = ui.clone();
    let window = crate::oauth_listener_window::open(
        ui.read(cx).cancel_flag(page),
        move |cx| {
            cancel.update(cx, |ui, cx| {
                ui.forget(page);
                cx.notify();
            });
            cx.refresh_windows();
        },
        cx,
    );
    *waiting.borrow_mut() = Some(window);
}

/// Flickr (OAuth 1.0a, `FlickrOAuth`).
fn flickr_card(page: &'static str, ui: &Entity<DestinationUiState>) -> Card {
    let status = status_row(ui, page, s::DestinationSettings_Status, move |cx| {
        let connected = AppState::get(cx).uploaders.flickr_oauth_info.as_ref().is_some_and(OAuthInfo::is_authorized);
        (connected_text(connected).into(), Some(connected))
    });
    let (open, complete, clear) = (ui.clone(), ui.clone(), ui.clone());
    Card::new(
        tr(s::DestinationSettings_Account),
        vec![
            status,
            own_box(ui, page, "code", s::DestinationSettings_Verification_code),
            Row::buttons(vec![
                button(s::DestinationSettings_Open_authorization_page, move |cx| open_oauth1_page(&open, page, cx)),
                button(s::DestinationSettings_Complete_authorization, move |cx| complete_oauth1(&complete, page, cx)),
                button(s::DestinationSettings_Disconnect, move |cx| {
                    disconnect_flickr(&mut AppState::get_mut(cx).uploaders);
                    clear.update(cx, |ui, _| ui.forget(page));
                    cx.refresh_windows();
                }),
            ]),
        ],
    )
}

fn open_oauth1_page(ui: &Entity<DestinationUiState>, page: &'static str, cx: &mut App) {
    // `UploaderOAuthClientFactory.CreateFlickr`.
    let Some(mut info) = api_keys::oauth1_info("Flickr") else {
        return report(ui, page, tr(s::DestinationSettings_Authorization_failed), Some(false), cx);
    };
    let pending = ui.clone();
    run(
        ui,
        page,
        cx,
        move |job| {
            let mut errors = Vec::new();
            image_hosts::flickr_authorization_url(&job, &mut errors, &mut info).map(|url| (info, url)).ok_or(errors)
        },
        move |result, cx| match result {
            Ok((info, url)) => {
                if !pending.read(cx).closed() {
                    pending.update(cx, |ui, _| ui.set_pending(page, Pending::OAuth1(info)));
                    sharex_core::shell::open_url(&url);
                }
                (tr(s::DestinationSettings_Authorization_page_opened).into(), None)
            }
            Err(errors) => failed(errors, s::DestinationSettings_Authorization_failed),
        },
    );
}

pub(crate) fn take_oauth1_verifier(pending: Option<Pending>, raw_code: &str) -> Option<(OAuthInfo, String)> {
    let code = raw_code.trim();
    match pending.filter(|_| !code.is_empty()) {
        Some(Pending::OAuth1(info)) => Some((info, code.to_string())),
        _ => None,
    }
}

fn complete_oauth1(ui: &Entity<DestinationUiState>, page: &'static str, cx: &mut App) {
    let raw_code = ui.read(cx).field(page, "code");
    let Some((mut info, code)) = take_oauth1_verifier(ui.read(cx).pending(page), &raw_code) else {
        return report(ui, page, tr(s::DestinationSettings_Authorization_failed), Some(false), cx);
    };
    run(
        ui,
        page,
        cx,
        move |job| {
            let mut errors = Vec::new();
            if image_hosts::flickr_access_token(&job, &mut errors, &mut info, &code) {
                Ok(info)
            } else {
                Err(errors)
            }
        },
        move |result, cx| match result {
            Ok(info) => {
                let config = &mut AppState::get_mut(cx).uploaders;
                config.flickr_oauth_info = Some(info);
                config.legacy_secrets.forget_prefix("/FlickrOAuthInfo/");
                success(true, s::DestinationSettings_Authorization_failed)
            }
            Err(errors) => failed(errors, s::DestinationSettings_Authorization_failed),
        },
    );
}

/// A change of the MEGA user name or password signs the account out, as the C# boxes do.
pub(crate) fn disconnect_mega(config: &mut UploadersConfig) {
    config.mega_session_id.clear();
    config.mega_master_key.clear();
    config.mega_selected_folder = Default::default();
    config.legacy_secrets.forget_prefix("/Mega");
}

pub(crate) fn apply_mega_session(config: &mut UploadersConfig, session: mega::MegaSessionInfo) {
    // C# empties the password box once it has a session.
    config.mega_password.clear();
    disconnect_mega(config);
    config.mega_session_id = session.session_id;
    config.mega_master_key = session.master_key;
    config.legacy_secrets.forget_pointer("/MegaPassword");
}

fn mega_box(ui: &Entity<DestinationUiState>, page: &'static str, label: sharex_l10n::Key, password: bool) -> Row {
    let ui = ui.clone();
    let row = Row::text(
        tr(label),
        move |cx| {
            let config = &AppState::get(cx).uploaders;
            if password { config.mega_password.clone() } else { config.mega_email.clone() }
        },
        move |value, cx| {
            let config = &mut AppState::get_mut(cx).uploaders;
            let stored = if password { &mut config.mega_password } else { &mut config.mega_email };
            if *stored != value {
                let protected_input = legacy::is_protected(&value);
                if protected_input && (!password || !sharex_uploaders::sys::HAS_DPAPI) {
                    return;
                }
                *stored = value.clone();
                disconnect_mega(config);
                if password && protected_input {
                    config.legacy_secrets.mark_entered("/MegaPassword", &value);
                }
                ui.update(cx, |ui, _| ui.forget(page));
            }
        },
    );
    if password { row.password() } else { row }
}

fn mega_card(page: &'static str, ui: &Entity<DestinationUiState>) -> Card {
    let status = status_row(ui, page, s::DestinationSettings_Status, |cx| {
        let config = &AppState::get(cx).uploaders;
        let connected = !config.mega_session_id.trim().is_empty() && !config.mega_master_key.trim().is_empty();
        (connected_text(connected).into(), Some(connected))
    });
    let (login, disconnect) = (ui.clone(), ui.clone());
    Card::new(
        tr(s::DestinationSettings_Account),
        vec![
            mega_box(ui, page, s::DestinationSettings_Field_Email, false),
            mega_box(ui, page, s::DestinationSettings_Field_Password, true),
            Row::buttons(vec![
                button(s::DestinationSettings_Log_in, move |cx| log_in_mega(&login, page, cx)),
                button(s::DestinationSettings_Disconnect, move |cx| {
                    disconnect_mega(&mut AppState::get_mut(cx).uploaders);
                    disconnect.update(cx, |ui, _| ui.forget(page));
                    cx.refresh_windows();
                }),
            ]),
            status,
        ],
    )
}

fn log_in_mega(ui: &Entity<DestinationUiState>, page: &'static str, cx: &mut App) {
    let config = &AppState::get(cx).uploaders;
    let (email, password) = (config.mega_email.clone(), config.mega_password.clone());
    let prompt = crate::upload_dialogs::AppInteraction::new(cx);
    let reset_ui = ui.clone();
    run(
        ui,
        page,
        cx,
        move |job| match mega::login(&job, &email, &password, None) {
            // `MegaApiException` -26: the account asks for a two-factor code.
            Err(e) if e == mega::mega_api_error_message(-26) && !job.cancel.load(Ordering::Relaxed) => {
                use sharex_uploaders::Interaction as _;
                match prompt.input_box(tr(s::DestinationSettings_Enter_current_two_factor_authentication_code), "") {
                    Some(code) if !job.cancel.load(Ordering::Relaxed) => mega::login(&job, &email, &password, Some(&code)),
                    _ => Err(e),
                }
            }
            result => result,
        },
        move |result, cx| match result {
            Ok(session) => {
                apply_mega_session(&mut AppState::get_mut(cx).uploaders, session);
                reset_ui.update(cx, |ui, _| ui.reset_provider_state(page));
                success(true, s::DestinationSettings_Login_failed)
            }
            Err(e) => (sanitize_status_error(&e, s::DestinationSettings_Login_failed), Some(false)),
        },
    );
}

fn imageshack_card(page: &'static str, ui: &Entity<DestinationUiState>) -> Card {
    let status = status_row(ui, page, s::DestinationSettings_Status, |cx| {
        let connected = AppState::get(cx).uploaders.image_shack_settings.auth_token.as_deref().is_some_and(|t| !t.is_empty());
        (connected_text(connected).into(), Some(connected))
    });
    let login = ui.clone();
    Card::new(
        tr(s::DestinationSettings_Account),
        vec![
            status,
            Row::buttons(vec![
                button(s::DestinationSettings_Log_in, move |cx| {
                    let mut options = AppState::get(cx).uploaders.image_shack_settings.clone();
                    run(
                        &login,
                        page,
                        cx,
                        move |job| {
                            let mut errors = Vec::new();
                            let ok = image_hosts::imageshack_authenticate(&job, &mut errors, &mut options);
                            if ok { Ok(options.auth_token) } else { Err(errors) }
                        },
                        |result, cx| match result {
                            Ok(token) => {
                                AppState::get_mut(cx).uploaders.image_shack_settings.auth_token = token;
                                success(true, s::DestinationSettings_Login_failed)
                            }
                            Err(errors) => failed(errors, s::DestinationSettings_Login_failed),
                        },
                    );
                }),
                open_button(s::DestinationSettings_Public_profile, |cx| {
                    let name = AppState::get(cx).uploaders.image_shack_settings.username.clone().filter(|n| !n.trim().is_empty())?;
                    Some(format!("https://imageshack.com/user/{}", sharex_uploaders::url::url_encode(name.trim(), false)))
                }),
                open_button(s::DestinationSettings_My_images, |_| Some("https://imageshack.com/my/images".into())),
            ]),
        ],
    )
}

fn pastebin_card(page: &'static str, ui: &Entity<DestinationUiState>) -> Card {
    let status = status_row(ui, page, s::DestinationSettings_Status, |cx| {
        let connected = AppState::get(cx).uploaders.pastebin_settings.user_key.as_deref().is_some_and(|k| !k.is_empty());
        (connected_text(connected).into(), Some(connected))
    });
    let login = ui.clone();
    Card::new(
        tr(s::DestinationSettings_Account),
        vec![
            status,
            Row::buttons(vec![
                button(s::DestinationSettings_Log_in, move |cx| {
                    let mut settings = AppState::get(cx).uploaders.pastebin_settings.clone();
                    run(
                        &login,
                        page,
                        cx,
                        move |job| {
                            let mut errors = Vec::new();
                            let key = api_keys::PASTEBIN_KEY;
                            let ok = text_hosts::pastebin_login(&job, &mut errors, key, &mut settings);
                            if ok { Ok(settings.user_key) } else { Err(errors) }
                        },
                        |result, cx| match result {
                            Ok(key) => {
                                let config = &mut AppState::get_mut(cx).uploaders;
                                config.pastebin_settings.user_key = key;
                                config.legacy_secrets.forget_pointer("/PastebinSettings/UserKey");
                                success(true, s::DestinationSettings_Login_failed)
                            }
                            Err(errors) => failed(errors, s::DestinationSettings_Login_failed),
                        },
                    );
                }),
                open_button(s::DestinationSettings_Register, |_| Some("https://pastebin.com/signup".into())),
            ]),
        ],
    )
}

/// puush and LobFile: log in with a user name and password to fetch the API key (`UserPasswordLogin`).
fn key_login_card(page: &'static str, service: &'static str, key_path: Vec<Step>, ui: &Entity<DestinationUiState>) -> Card {
    let status = status_row(ui, page, s::DestinationSettings_Status, |_| {
        (tr(s::DestinationSettings_Enter_credentials_to_retrieve_API_key).into(), None)
    });
    let (login, path) = (ui.clone(), key_path.clone());
    Card::new(
        tr(s::DestinationSettings_Service_account).replace("{0}", service),
        vec![
            own_box(ui, page, "username", s::DestinationSettings_Email_or_username),
            own_box(ui, page, "password", s::DestinationSettings_Password).password(),
            setting_box(s::DestinationSettings_API_key, key_path).password(),
            Row::buttons(vec![button(s::DestinationSettings_Log_in, move |cx| {
                let username = login.read(cx).field(page, "username");
                let password = login.read(cx).field(page, "password");
                let (path, ui) = (path.clone(), login.clone());
                run(
                    &login,
                    page,
                    cx,
                    move |job| {
                        if service == "puush" {
                            file_hosts::puush_login(&job, &username, &password).ok_or_else(|| tr(s::DestinationSettings_Login_failed).to_string())
                        } else {
                            file_hosts::lobfile_fetch_api_key_at(&job, &username, &password, file_hosts::LOBFILE_API_URL)
                        }
                    },
                    move |result, cx| match result {
                        Ok(key) if !key.trim().is_empty() => match pages::set(&mut AppState::get_mut(cx).uploaders, &path, Value::String(key)) {
                            Ok(()) => {
                                ui.update(cx, |ui, _| ui.set_field(page, "password", String::new()));
                                (tr(s::DestinationSettings_API_key_retrieved).into(), Some(true))
                            }
                            Err(e) => (sanitize_status_error(&e, s::DestinationSettings_Login_failed), Some(false)),
                        },
                        Ok(_) => (tr(s::DestinationSettings_Login_failed).into(), Some(false)),
                        Err(e) => (sanitize_status_error(&e, s::DestinationSettings_Login_failed), Some(false)),
                    },
                );
            })]),
            status,
        ],
    )
}

fn pushbullet_card(page: &'static str, ui: &Entity<DestinationUiState>, config: &UploadersConfig) -> Card {
    let refresh = ui.clone();
    let count = status_row(ui, page, s::DestinationSettings_Status, |cx| {
        let count = AppState::get(cx).uploaders.pushbullet_settings.device_list.len();
        let text = match count {
            0 => tr(s::DestinationSettings_No_devices_loaded).to_string(),
            1 => tr(s::DestinationSettings_Device_count_singular).replace("{0}", "1"),
            n => tr(s::DestinationSettings_Device_count_plural).replace("{0}", &n.to_string()),
        };
        (text, None)
    });
    Card::new(
        tr(s::DestinationSettings_Account_and_devices),
        vec![
            setting_box(s::DestinationSettings_API_key, vec![Step::Key("PushbulletSettings"), Step::Key("UserAPIKey")]).password(),
            Row::combo(
                tr(s::DestinationSettings_Device),
                device_names(config),
                |cx| {
                    let s = &AppState::get(cx).uploaders.pushbullet_settings;
                    usize::try_from(s.selected_device).ok().filter(|&i| i < s.device_list.len()).unwrap_or(0)
                },
                |index, cx| {
                    AppState::get_mut(cx).uploaders.pushbullet_settings.selected_device = index as i32;
                },
            ),
            Row::buttons(vec![button(s::DestinationSettings_Refresh_devices, move |cx| {
                let key = AppState::get(cx).uploaders.pushbullet_settings.user_api_key.clone();
                run(
                    &refresh,
                    page,
                    cx,
                    move |job| file_hosts::pushbullet_get_devices(&job, &key),
                    |result, cx| match result {
                        Ok(devices) => {
                            let settings = &mut AppState::get_mut(cx).uploaders.pushbullet_settings;
                            if usize::try_from(settings.selected_device).ok().is_none_or(|i| i >= devices.len()) {
                                settings.selected_device = if devices.is_empty() { -1 } else { 0 };
                            }
                            settings.device_list = devices;
                            let count = settings.device_list.len();
                            let key = if count == 1 { s::DestinationSettings_Device_count_singular } else { s::DestinationSettings_Device_count_plural };
                            let text = if count == 0 { tr(s::DestinationSettings_No_devices_loaded).into() } else { tr(key).replace("{0}", &count.to_string()) };
                            (text, None)
                        }
                        Err(e) => (sanitize_status_error(&e, s::Common_Unknown_error), Some(false)),
                    },
                );
            })]),
            count,
        ],
    )
}

/// The names of the Pushbullet devices, for the drop-down.
fn device_names(config: &UploadersConfig) -> Vec<gpui::SharedString> {
    config
        .pushbullet_settings
        .device_list
        .iter()
        .map(|d| d.name.clone().unwrap_or_else(|| tr(s::DestinationSettings_Unnamed_device).into()).into())
        .collect()
}

#[cfg(test)]
#[path = "destination_accounts_tests.rs"]
mod tests;
