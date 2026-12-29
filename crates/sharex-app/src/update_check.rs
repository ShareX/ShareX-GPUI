//! The update check (AS-11, #37): `GitHubUpdateChecker` and `UpdateMessageWindow` of the C# app, for the Rust app.
//!
//! The Rust app is a different program from the C# releases, so it checks the releases of `ShareX/ShareX-GPUI`
//! and `ShareX/ShareX` (pre-releases too when the update channel is Pre-release) for a version newer than this
//! build's. Releases in `ShareX/ShareX` are only considered when their assets are the ones of the Rust app.
//!
//! As in the C# app, the check only looks for a newer release; nothing is downloaded until the person says yes in the
//! update window. When the install may be updated by the app itself, the window asks whether to download and install
//! the update; on yes the release is downloaded, checked against the SHA-256 digest the GitHub API lists for it
//! (`sharex-updater`) and put in place (in the slot that is not running, in the installer of Windows, or in the bundle of macOS), and
//! the new version starts. When the install may not be updated (Linux installs, a program of the system), when the
//! setting `DisableSelfUpdate` is on, or when anything about the release is not what it must be, nothing is
//! downloaded and the window offers the release page. "Install dev build" is not built.
//!
//! The version comparison, the release parsing and the choice of the newest release are pure and tested. The request
//! goes through the shared http layer of `sharex-uploaders` (so the proxy settings apply) on a background thread with
//! a timeout; the startup check is silent unless a newer version exists.

use chrono::{DateTime, Utc};
use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use gpui::{
    div, prelude::FluentBuilder, px, size, App, AppContext, Context, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window,
};
use sharex_core::UpdateChannel;
use sharex_icons::app as i;
use sharex_l10n::{helpers as h, main as m, tr};
use sharex_ui::{content_text, hsla, icon, Theme};
use sharex_updater::extract::{self, ArchiveFormat, Budget};
use sharex_updater::mode::InstallMode;
use sharex_updater::release::{self, Asset, AssetKind, Digest};
use sharex_updater::slots::SlotStore;
use sharex_updater::swap;
use sharex_uploaders::http::{self, Body, Job, Method};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::dialog_style::{close, dialog_button};
use crate::state::AppState;
use sharex_ui::size_to_content::{fit_to_content, text_block, Fit, Placement};
use std::cell::RefCell;
use std::rc::Rc;

/// The version of this build.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// The GitHub API the releases come from.
pub const API_URL: &str = "https://api.github.com";
const REPOSITORY: &str = release::REPO;
const TARGET_REPOSITORY: &str = release::TARGET_REPO;
const REPOSITORIES: &[&str] = release::ALLOWED_REPOS;
/// The GitHub web host where the files of a release are downloaded from.
pub const RELEASE_HOST: &str = "https://github.com";
/// How long a request of the check may take before it counts as failed.
const TIMEOUT: Duration = Duration::from_secs(15);
/// GitHub's anonymous API allowance refills hourly, so a wait is never longer than this, even
/// with a wrong local clock or an odd header.
const MAX_RATE_LIMIT_WAIT: chrono::TimeDelta = chrono::TimeDelta::hours(1);
/// Wait when GitHub reports a rate limit without saying when it ends.
const DEFAULT_RATE_LIMIT_WAIT: chrono::TimeDelta = chrono::TimeDelta::minutes(1);
/// How long the download of a file of a release may take: it only ends one that got stuck, so a slow connection (256
/// kbit/s) still gets through. The user can cancel it.
fn download_timeout(bytes: u64) -> Duration {
    Duration::from_secs(300 + bytes / (32 * 1024))
}
/// The most bytes a file of a release may have.
const MAX_ASSET_BYTES: usize = 1024 * 1024 * 1024;

/// A version number: `18.0.1`, `v1.2`, `0.2.0-rc.1`. The launcher compares versions with the same type.
pub use sharex_updater::version::Version;

/// Which tags are Rust app releases. The Rust app is on the 0.x line (and will stay below the C# app's 8.x and later
/// tags), so only versions with a major number up to this are ever offered: a C# tag such as `v22.4.0` can never be
/// taken for an update.
pub const MAX_RUST_MAJOR: u64 = 7;

/// The page of a release in `repo` (validated against `release::ALLOWED_REPOS`, defaulting to `REPOSITORY`),
/// built here from the tag and never taken from the response (`html_url` is not trusted).
pub fn release_page_url_for(repo: &str, tag: &str) -> String {
    let repo = if release::is_allowed_repo(repo) { repo } else { REPOSITORY };
    format!("https://github.com/{repo}/releases/tag/{}", encode_segment(tag))
}

/// The download base URL (`{host}/{repo}`) for `repo` (validated against `release::ALLOWED_REPOS`).
pub fn release_base_for(host: &str, repo: &str) -> Result<String, String> {
    if !release::is_allowed_repo(repo) {
        return Err(format!("the repository {repo:?} is not allowed"));
    }
    Ok(format!("{}/{repo}", host.trim_end_matches('/')))
}

/// A part of a URL, encoded so that nothing but a name is in it.
fn encode_segment(text: &str) -> String {
    sharex_uploaders::url::url_encode(text, false)
}

/// Where the files of a release are.
pub fn release_files_url(base: &str, tag: &str) -> String {
    format!("{}/releases/download/{}/", base.trim_end_matches('/'), encode_segment(tag))
}

/// The URL of one file of a release.
pub fn release_file_url(base: &str, tag: &str, file: &str) -> String {
    format!("{}{}", release_files_url(base, tag), encode_segment(file))
}

/// Drops control characters (other than newline and tab) and the invisible bidirectional and zero-width characters
/// that could make text read differently from what it is.
pub fn sanitize(text: &str) -> String {
    text.chars()
        .filter(|c| match c {
            '\n' | '\t' => true,
            '\r' => false,
            c if c.is_control() => false,
            '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206F}' | '\u{FEFF}' => false,
            _ => true,
        })
        .collect()
}

/// One release of the GitHub API (`GitHubRelease`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// Repository this release came from (always from `release::ALLOWED_REPOS`, never from untrusted JSON).
    pub repo: String,
    pub tag_name: String,
    pub prerelease: bool,
    pub draft: bool,
    /// The files of the release.
    pub assets: Vec<Asset>,
}

impl Release {
    pub fn version(&self) -> Option<Version> {
        Version::parse(&self.tag_name)
    }

    /// Where the Open release page button goes.
    pub fn page_url(&self) -> String {
        release_page_url_for(&self.repo, &self.tag_name)
    }
}

/// Parses the releases list of the GitHub API for `repo` (must be in `release::ALLOWED_REPOS`). Entries without a
/// tag are dropped; `None` when `repo` is not allowed or the text is not a JSON array.
pub fn parse_releases_for(repo: &str, json: &str) -> Option<Vec<Release>> {
    if !release::is_allowed_repo(repo) {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let text = |item: &serde_json::Value, key: &str| item.get(key).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let flag = |item: &serde_json::Value, key: &str| item.get(key).and_then(|v| v.as_bool()).unwrap_or(false);
    let assets = |item: &serde_json::Value| {
        let assets = item.get("assets").and_then(|v| v.as_array()).map(Vec::as_slice).unwrap_or_default();
        assets
            .iter()
            .map(|asset| Asset {
                name: text(asset, "name"),
                size: asset.get("size").and_then(|v| v.as_u64()).unwrap_or(0),
                sha256: Digest::from_github(&text(asset, "digest")),
            })
            .collect()
    };
    let releases = value
        .as_array()?
        .iter()
        .map(|item| Release {
            repo: repo.to_string(),
            tag_name: text(item, "tag_name"),
            prerelease: flag(item, "prerelease"),
            draft: flag(item, "draft"),
            assets: assets(item),
        })
        .filter(|r| !r.tag_name.is_empty())
        .collect();
    Some(releases)
}

fn is_eligible_release(release: &Release, version: &Version) -> bool {
    let is_rust = release::is_rust_release(&release.assets, version);
    match release.repo.as_str() {
        TARGET_REPOSITORY => is_rust,
        REPOSITORY => is_rust || version.major() <= MAX_RUST_MAJOR,
        _ => false,
    }
}

fn repo_priority(repo: &str) -> u8 {
    match repo {
        TARGET_REPOSITORY => 1,
        _ => 0,
    }
}

/// The newest eligible release that is newer than `current`: drafts and tags that are not versions are skipped, and
/// so are pre-releases unless `include_pre_release`. On a version tie between the two repos, `ShareX/ShareX` wins.
pub fn newest_update(releases: &[Release], current: &Version, include_pre_release: bool) -> Option<Release> {
    releases
        .iter()
        .filter(|r| !r.draft)
        .filter_map(|r| r.version().map(|v| (v, r)))
        .filter(|(v, r)| is_eligible_release(r, v))
        .filter(|(v, r)| include_pre_release || !(r.prerelease || v.is_pre_release()))
        .filter(|(v, _)| v > current)
        .max_by(|a, b| a.0.cmp(&b.0).then_with(|| repo_priority(&a.1.repo).cmp(&repo_priority(&b.1.repo))))
        .map(|(_, r)| r.clone())
}

/// The outcome of a check (`UpdateStatus`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateStatus {
    Checking,
    UpToDate,
    Failed,
    /// GitHub's hourly request limit for this internet connection is used up until this time.
    RateLimited(DateTime<Utc>),
    Available(Release),
}

/// When GitHub accepts requests again, after it reported a rate limit.
static RATE_LIMITED_UNTIL: Mutex<Option<DateTime<Utc>>> = Mutex::new(None);

/// The end of a rate limit that is still running at `now`. A stored time further away than any
/// real limit means the clock moved back, so it no longer counts.
fn active_rate_limit(until: Option<DateTime<Utc>>, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    until.filter(|until| *until > now && *until - now <= MAX_RATE_LIMIT_WAIT)
}

/// When to ask again if `response` is GitHub's rate limit reply. Any other 403 returns `None`.
fn rate_limit_reset(response: &http::ResponseInfo, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    if !matches!(response.status, 403 | 429) {
        return None;
    }
    let number = |name| response.header(name).and_then(|v| v.trim().parse::<i64>().ok());
    let wait = if let Some(seconds) = number("retry-after") {
        chrono::TimeDelta::try_seconds(seconds).unwrap_or(MAX_RATE_LIMIT_WAIT)
    } else if number("x-ratelimit-remaining") == Some(0) {
        number("x-ratelimit-reset")
            .and_then(|epoch| DateTime::from_timestamp(epoch, 0))
            .map_or(DEFAULT_RATE_LIMIT_WAIT, |reset| reset - now)
    } else if response.status == 429 {
        DEFAULT_RATE_LIMIT_WAIT
    } else {
        return None;
    };
    Some(now + wait.clamp(chrono::TimeDelta::seconds(1), MAX_RATE_LIMIT_WAIT))
}

/// Lets the next check ask GitHub again. Retry uses this, because the limit belongs to an internet
/// address and may be gone after switching network, VPN or proxy.
pub fn forget_rate_limit() {
    *RATE_LIMITED_UNTIL.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// The localized About message for a rate limit, with the end in local time, rounded up to the
/// next minute so that the time shown is never too early.
pub fn rate_limit_message(until: DateTime<Utc>) -> String {
    let shown = (until + chrono::TimeDelta::milliseconds(59_999)).with_timezone(&chrono::Local);
    tr(m::AboutWindow_UpdateCheckRateLimited).replace("{0}", &shown.format("%H:%M").to_string())
}

/// Asks `base_url` (the GitHub API) for the releases of both `ShareX/ShareX-GPUI` and `ShareX/ShareX`, and picks
/// the newest eligible update. Succeeds as long as at least one repo responds cleanly; returns `Failed` only when
/// every repo fails.
pub fn check(base_url: &str, job: &Job, current: &str, include_pre_release: bool, timeout: Duration) -> UpdateStatus {
    check_with_rate_limit(base_url, job, current, include_pre_release, timeout, None)
}

fn check_cached(request: &CheckRequest) -> UpdateStatus {
    check_with_rate_limit(
        &request.base_url,
        &request.job,
        &request.current,
        request.include_pre_release,
        request.timeout,
        Some(&RATE_LIMITED_UNTIL),
    )
}

fn check_with_rate_limit(
    base_url: &str,
    job: &Job,
    current: &str,
    include_pre_release: bool,
    timeout: Duration,
    rate_limit: Option<&Mutex<Option<DateTime<Utc>>>>,
) -> UpdateStatus {
    let Some(current) = Version::parse(current) else {
        log::warn!("update check: this build's version {current:?} is not a version");
        return UpdateStatus::Failed;
    };
    if let Some(cache) = rate_limit {
        let blocked = *cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(until) = active_rate_limit(blocked, Utc::now()) {
            log::warn!("update check not completed: GitHub rate limit reached until {until}");
            return UpdateStatus::RateLimited(until);
        }
    }
    let headers = [("Accept".to_string(), "application/vnd.github+json".to_string())];
    let deadline = Instant::now() + timeout;
    let mut all_releases = Vec::new();
    let mut any_succeeded = false;
    let mut rate_limited = None;
    for (index, &repo) in REPOSITORIES.iter().enumerate() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            log::info!("update check for {repo} skipped: timeout exhausted");
            continue;
        }
        let repos_left = (REPOSITORIES.len() - index) as u32;
        let repo_timeout = remaining / repos_left;
        let url = format!("{}/repos/{repo}/releases?per_page=30", base_url.trim_end_matches('/'));
        let response = match http::send_with_timeout(job, Method::Get, &url, &headers, Body::None, Some(repo_timeout)) {
            Ok(response) => response,
            Err(e) => {
                log::info!("update check for {repo} failed: {e:#}");
                continue;
            }
        };
        if let Some(until) = rate_limit_reset(&response, Utc::now()) {
            log::warn!("update check not completed: GitHub rate limit reached until {until}");
            if let Some(cache) = rate_limit {
                *cache.lock().unwrap_or_else(|e| e.into_inner()) = Some(until);
            }
            rate_limited = Some(until);
            break;
        }
        if !response.is_success() {
            log::info!("update check for {repo} failed: HTTP {}", response.status);
            continue;
        }
        match parse_releases_for(repo, &response.text) {
            Some(releases) => {
                any_succeeded = true;
                all_releases.extend(releases);
            }
            None => {
                log::info!("update check for {repo} failed: the releases are not JSON");
            }
        }
    }
    if !any_succeeded {
        return match rate_limited {
            Some(until) => UpdateStatus::RateLimited(until),
            None => UpdateStatus::Failed,
        };
    }
    match newest_update(&all_releases, &current, include_pre_release) {
        Some(release) => UpdateStatus::Available(release),
        None => UpdateStatus::UpToDate,
    }
}

fn include_pre_release(channel: UpdateChannel) -> bool {
    channel == UpdateChannel::PreRelease
}

/// What the updater has ready for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StagedAction {
    /// The new version is in the slot that is not running: ShareX exits and the launcher starts it.
    RestartToSlot,
    /// The new AppImage is verified in memory: it is swapped over the running file before restarting.
    SwapAppImageAndRestart,
    /// The new bundle of macOS is ready: it is put in place when ShareX exits and starts again.
    SwapMacOsBundleAndRestart,
    /// The installer of Windows is ready: it is run when the user asks for it.
    LaunchInstaller {
        /// The file of the installer.
        path: PathBuf,
        /// What the file of the installer must hash to.
        sha256: Digest,
    },
}

/// What the updater staged: the release tag, the action and the bytes that go with it.
pub struct StagedUpdate {
    /// The release tag this staged update belongs to.
    pub tag: String,
    /// What the user is asked to do.
    pub action: StagedAction,
    /// The verified AppImage bytes ready to swap in place on Linux.
    pub appimage: Option<Vec<u8>>,
    /// The bundle of macOS that is ready, when the bundle is the thing that is swapped.
    pub bundle: Option<PathBuf>,
}

/// Removes the staging directory of a staged macOS bundle that is not put in place.
fn cleanup_staged_bundle(bundle: Option<PathBuf>) {
    if let Some(bundle) = bundle
        && let Some(staging) = bundle.parent()
    {
        let _ = std::fs::remove_dir_all(staging);
    }
}

/// What the background thread needs to stage an update.
pub struct Staging<'a> {
    /// Where the files of the release are downloaded from.
    pub base: &'a str,
    /// The release to stage.
    pub release: &'a Release,
    /// The job the requests go through: the proxy of the app and the flag that cancels them.
    pub job: &'a Job,
    /// The version that is running.
    pub current: &'a str,
    /// The install this build runs in.
    pub mode: &'a InstallMode,
    /// The root of the slots, when the launcher told the app where they are.
    ///
    /// The launcher knows where the slots are; the detection of the install mode does not always find them. The
    /// root here is the one the launcher gave, and the one of the install mode is the one to fall back to.
    pub slot_root: Option<PathBuf>,
}

/// Downloads the release and puts it in place, the way the install of this build needs it.
///
/// Everything is checked before anything is written: the release has to be newer than what is running, and the bytes
/// of the download have to hash to the digest GitHub lists for it. Platform trust comes from OS code signing on
/// Windows and macOS. When anything is not right, the reason is the error and nothing is written: the version that is
/// running keeps running.
pub fn stage_update(staging: &Staging) -> Result<StagedUpdate, String> {
    let tag = staging.release.tag_name.clone();
    let version = staging.release.version().ok_or_else(|| format!("the tag {tag:?} is not a version"))?;
    // An old release is never put in place.
    let current = Version::parse(staging.current).ok_or_else(|| format!("the running version {:?} is not a version", staging.current))?;
    if version <= current {
        return Err(format!("{version} is not newer than the running {current}"));
    }

    let kind = asset_kind(staging.mode).ok_or_else(|| "this install takes no file of a release".to_string())?;
    let asset = release::select_asset(&staging.release.assets, &version, std::env::consts::OS, std::env::consts::ARCH, kind)
        .map_err(|error| error.to_string())?;
    let version = version.to_string();
    match staging.mode {
        InstallMode::AbSlot { root } => {
            let root = staging.slot_root.clone().or_else(slot_root).unwrap_or_else(|| root.clone());
            let store = SlotStore::new(root);
            // Asked before the download: a version the launcher put on the skiplist failed to start twice, so it is
            // not put in a slot again.
            if store.load().map_err(|error| error.to_string())?.is_failed_version(&version) {
                return Err(format!("the version {version} failed to start and is not offered again"));
            }
            let bytes = download_asset(staging, asset)?;
            swap::stage_into_inactive_slot(&store, &version, asset, &bytes).map_err(|error| error.to_string())?;
            Ok(StagedUpdate {
                tag,
                action: StagedAction::RestartToSlot,
                appimage: None,
                bundle: None,
            })
        }
        InstallMode::WindowsInstallerFallback { installer_dir } => {
            let sha256 = asset.digest().map_err(|error| error.to_string())?;
            let bytes = download_asset(staging, asset)?;
            let path = swap::prepare_windows_installer(installer_dir, asset, &bytes).map_err(|error| error.to_string())?;
            Ok(StagedUpdate {
                tag,
                action: StagedAction::LaunchInstaller { path, sha256 },
                appimage: None,
                bundle: None,
            })
        }
        InstallMode::LinuxAppImage { .. } => {
            let bytes = download_asset(staging, asset)?;
            asset.verify(&bytes).map_err(|error| error.to_string())?;
            Ok(StagedUpdate {
                tag,
                action: StagedAction::SwapAppImageAndRestart,
                appimage: Some(bytes),
                bundle: None,
            })
        }
        InstallMode::MacOsBundle { bundle } => {
            let bytes = download_asset(staging, asset)?;
            let staged = stage_macos_bundle(asset, &bytes, bundle)?;
            Ok(StagedUpdate {
                tag,
                action: StagedAction::SwapMacOsBundleAndRestart,
                appimage: None,
                bundle: Some(staged),
            })
        }
        InstallMode::NotifyOnly { reason } => Err(reason.clone()),
    }
}

/// What this install takes from a release.
fn asset_kind(mode: &InstallMode) -> Option<AssetKind> {
    match mode {
        InstallMode::AbSlot { .. } => Some(AssetKind::Slot),
        InstallMode::WindowsInstallerFallback { .. } => Some(AssetKind::Installer),
        InstallMode::LinuxAppImage { .. } => Some(AssetKind::AppImage),
        InstallMode::MacOsBundle { .. } => Some(AssetKind::MacOsApp),
        InstallMode::NotifyOnly { .. } => None,
    }
}

/// Downloads a file of the release, and no more bytes than GitHub says it has.
fn download_asset(staging: &Staging, asset: &Asset) -> Result<Vec<u8>, String> {
    if asset.size > MAX_ASSET_BYTES as u64 {
        return Err(format!("{} is {} bytes, bigger than the {MAX_ASSET_BYTES} byte limit", asset.name, asset.size));
    }
    let url = release_file_url(staging.base, &staging.release.tag_name, &asset.name);
    http::download_bytes_with_timeout(staging.job, &url, asset.size as usize, download_timeout(asset.size))
        .map_err(|error| format!("{error:#}"))
}

/// Unpacks the new bundle of macOS next to the old one, so that the two may be exchanged in one step.
fn stage_macos_bundle(asset: &Asset, bytes: &[u8], bundle: &Path) -> Result<PathBuf, String> {
    asset.verify(bytes).map_err(|error| error.to_string())?;
    let format = ArchiveFormat::from_file_name(&asset.name).ok_or_else(|| format!("{} is not an archive this build can unpack", asset.name))?;
    let root = bundle.parent().ok_or_else(|| format!("{} has no folder", bundle.display()))?;
    let (staging, _extracted) = extract::extract_into_staging(bytes, format, root, &Budget::default()).map_err(|error| error.to_string())?;
    // The bundle is the .app folder in the folder that was unpacked, and it must hold Contents/MacOS/sharex.
    let found = std::fs::read_dir(&staging)
        .map_err(|error| error.to_string())
        .and_then(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .find(|path| path.extension().is_some_and(|extension| extension == "app"))
                .ok_or_else(|| "the payload of the release holds no bundle of macOS".to_string())
        })
        .and_then(|app| {
            let exe = app.join("Contents").join("MacOS").join("sharex");
            if sharex_updater::sys::symlink_metadata_or_none(&exe)
                .ok()
                .flatten()
                .is_some_and(|m| !sharex_updater::sys::is_reparse_point(&m) && m.is_file())
            {
                Ok(app)
            } else {
                Err(format!("the bundle {} does not hold Contents/MacOS/sharex", app.display()))
            }
        });
    if found.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    found
}

/// The root of the slots, when the launcher started this program: the launcher knows where they are.
fn slot_root() -> Option<PathBuf> {
    parse_slot_root(std::env::var_os(sharex_updater::sys::SLOT_ROOT_ENV))
}

fn parse_slot_root(value: Option<std::ffi::OsString>) -> Option<PathBuf> {
    value
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

/// What a check needs to know: the proxy of the app and the channel. The download of an update goes through it too.
struct CheckRequest {
    /// Where the releases are listed.
    base_url: String,
    /// The host where the files of a release are downloaded from (`{release_host}/{repo}`).
    release_host: String,
    /// The job the requests go through.
    job: Job,
    /// The version that is running.
    current: String,
    /// Whether the pre-releases are offered too.
    include_pre_release: bool,
    /// How long the check may take.
    timeout: Duration,
}

/// Builds the job and the flags of an update check, or `None` when `SystemOptions.DisableUpdateCheck` is set.
fn check_request(config: &sharex_core::settings::ApplicationConfig) -> Option<CheckRequest> {
    if config.disable_update_check() {
        return None;
    }
    Some(CheckRequest {
        base_url: API_URL.to_string(),
        release_host: RELEASE_HOST.to_string(),
        job: Job {
            proxy: crate::upload::job_proxy(config),
            ..Default::default()
        },
        current: CURRENT_VERSION.to_string(),
        include_pre_release: include_pre_release(config.update_channel),
        timeout: TIMEOUT,
    })
}

/// Runs a check with the app's proxy and update channel off the UI thread and hands the status to `done` on it.
///
/// The check only reads the list of the releases (`GitHubUpdateChecker.CheckUpdateAsync`): nothing is downloaded
/// until the person says yes in the update window.
pub fn check_in_background(cx: &mut App, done: impl FnOnce(UpdateStatus, &mut App) + 'static) {
    // `SystemOptions.DisableUpdateCheck`, read before every request: nothing is sent and `done` never runs.
    let Some(request) = check_request(&AppState::get(cx).config) else {
        return;
    };
    cx.spawn(async move |cx| {
        let status = on_thread("update-check", move || check_cached(&request))
            .await
            .unwrap_or(UpdateStatus::Failed);
        cx.update(|cx| done(status, cx));
    })
    .detach();
}

/// Runs `work` on a thread of its own and waits for its result without holding up the UI thread. `None` when the
/// thread could not be started.
async fn on_thread<T: Send + 'static>(name: &str, work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (sender, receiver) = async_channel::bounded(1);
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let _ = sender.send_blocking(work());
        })
        .ok()?;
    receiver.recv().await.ok()
}

/// Whether an install in `mode` may download and install updates itself.
fn can_self_update_for_mode(
    config: &sharex_core::settings::ApplicationConfig,
    mode: &InstallMode,
    has_launcher: bool,
) -> bool {
    if config.disable_self_update() {
        return false;
    }
    match mode {
        InstallMode::NotifyOnly { reason } => {
            log::info!("updates are not installed by ShareX: {reason}");
            false
        }
        InstallMode::AbSlot { .. } if !has_launcher => {
            log::info!("updates are not installed by ShareX: this install has no launcher to restart into the new slot");
            false
        }
        InstallMode::AbSlot { .. }
        | InstallMode::LinuxAppImage { .. }
        | InstallMode::MacOsBundle { .. }
        | InstallMode::WindowsInstallerFallback { .. } => true,
    }
}

/// Whether the update window may offer to download and install the update itself. When it may not (the setting
/// `DisableSelfUpdate`, a system-managed install, or a slot install without a launcher), the window offers the
/// release page only.
fn can_self_update(config: &sharex_core::settings::ApplicationConfig) -> bool {
    let mode = sharex_updater::mode::detect_install_mode();
    let has_launcher = sharex_core::paths::launcher_path().is_some();
    can_self_update_for_mode(config, &mode, has_launcher)
}

/// Downloads the release and puts it in place, when this install may be updated by the app itself.
fn stage_in_background(request: &CheckRequest, release: &Release) -> Option<StagedUpdate> {
    let mode = sharex_updater::mode::detect_install_mode();
    if matches!(mode, InstallMode::AbSlot { .. }) && sharex_core::paths::launcher_path().is_none() {
        log::info!(
            "the update of {} is not staged: this install has no launcher to restart into the new slot",
            release.tag_name
        );
        return None;
    }
    stage_in_background_with(request, release, &mode)
}

fn stage_in_background_with(
    request: &CheckRequest,
    release: &Release,
    mode: &InstallMode,
) -> Option<StagedUpdate> {
    if let InstallMode::NotifyOnly { reason } = mode {
        log::info!("the update of {} is not staged: {reason}", release.tag_name);
        return None;
    }
    let base = match release_base_for(&request.release_host, &release.repo) {
        Ok(base) => base,
        Err(error) => {
            log::info!("the update of {} is not staged: {error}", release.tag_name);
            return None;
        }
    };
    let staging = Staging {
        base: &base,
        release,
        job: &request.job,
        current: &request.current,
        mode,
        slot_root: slot_root(),
    };
    match stage_update(&staging) {
        Ok(staged) => {
            log::info!("the update of {} is ready", release.tag_name);
            Some(staged)
        }
        Err(error) => {
            log::info!("the update of {} is not staged: {error}", release.tag_name);
            None
        }
    }
}

/// `GitHubUpdateManager.UpdateCheckInterval`.
const AUTO_CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// `AllowAutoUpdate = !SystemOptions.DisableUpdateCheck && AutoCheckUpdate`.
pub(crate) fn should_auto_check(config: &sharex_core::settings::ApplicationConfig) -> bool {
    !config.disable_update_check() && config.auto_check_update
}

/// `GitHubUpdateManager`'s timer and state for this run.
#[derive(Default)]
struct AutoUpdate {
    /// Which timer runs; a timer whose number is no longer this one stops at its next tick (`Dispose`).
    timer: u64,
    running: bool,
    /// `AutoUpdateEnabled = false`: an update window the timer opened was closed without opening the release page,
    /// so the timer opens no other one this run.
    declined: bool,
    /// `firstUpdateCheck` is over: later update windows open without taking the focus (`ShowActivated`).
    checked_once: bool,
}
impl gpui::Global for AutoUpdate {}

/// `ConfigureAutoUpdate` at startup, and again whenever the settings change (`ApplicationSettingsRuntime.Apply`):
/// with `AutoCheckUpdate` on, a check now and then every hour, in the background. Silent when up to date or offline;
/// a newer version opens the update window.
pub fn auto_check(cx: &mut App) {
    configure_auto_check(cx);
    let mut allowed = should_auto_check(&AppState::get(cx).config);
    let mut channel = AppState::get(cx).config.update_channel;
    cx.observe_global::<AppState>(move |cx| {
        let now = should_auto_check(&AppState::get(cx).config);
        let now_channel = AppState::get(cx).config.update_channel;
        if now != allowed {
            allowed = now;
            channel = now_channel;
            configure_auto_check(cx);
        } else if now_channel != channel {
            channel = now_channel;
            // The channel changed: the check runs now, so that the releases of the new channel are looked at at
            // once and not an hour later.
            if now {
                timer_tick(cx);
            }
        }
    })
    .detach();
}

fn configure_auto_check(cx: &mut App) {
    let allowed = should_auto_check(&AppState::get(cx).config);
    let state = cx.default_global::<AutoUpdate>();
    if !allowed {
        state.running = false;
        state.timer += 1;
        return;
    }
    if state.running {
        return;
    }
    state.running = true;
    state.timer += 1;
    let timer = state.timer;
    cx.spawn(async move |cx| {
        loop {
            let current = cx.update(|cx| cx.try_global::<AutoUpdate>().is_some_and(|s| s.timer == timer));
            if !current {
                break;
            }
            cx.update(timer_tick);
            cx.background_executor().timer(AUTO_CHECK_INTERVAL).await;
        }
    })
    .detach();
}

/// `TimerCallback`: a check, unless the person declined an update this run or the update window is open.
fn timer_tick(cx: &mut App) {
    if cx.global::<AutoUpdate>().declined || update_window_open(cx) {
        return;
    }
    let started_pre_release = include_pre_release(AppState::get(cx).config.update_channel);
    check_in_background(cx, move |status, cx| {
        // The settings may have changed while GitHub answered: an answer for automatic checks that were turned
        // off, or for the channel that was left, changes nothing (the channel change runs a check of its own).
        let config = &AppState::get(cx).config;
        let auto_check = should_auto_check(config);
        let now_pre_release = check_request(config).map(|r| r.include_pre_release);
        if !timer_answer_counts(started_pre_release, auto_check, now_pre_release) {
            log::info!("an update check answer is dropped: the update settings changed while it ran");
            return;
        }
        let activate = !cx.global::<AutoUpdate>().checked_once;
        cx.global_mut::<AutoUpdate>().checked_once = true;
        if let UpdateStatus::Available(release) = status
            && !cx.global::<AutoUpdate>().declined
        {
            open_window(release, Opener::Timer { activate }, cx);
        }
    });
}

/// Whether GitHub's answer to an automatic check that started on the pre-release channel (`started_pre_release`)
/// still counts: automatic checks are still on (`auto_check`) and the channel is the same. `now_pre_release` is
/// the channel now, or `None` when update checks are off.
fn timer_answer_counts(started_pre_release: bool, auto_check: bool, now_pre_release: Option<bool>) -> bool {
    auto_check && now_pre_release == Some(started_pre_release)
}

/// Whether the update window is open (`UpdateMessageWindow.IsOpen`). A handle to a closed window fails to update.
fn update_window_open(cx: &mut App) -> bool {
    match cx.try_global::<OpenUpdateWindow>().and_then(|w| w.0) {
        Some(handle) => handle.update(cx, |_, _, _| ()).is_ok(),
        None => false,
    }
}

/// Who opens the update window.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Opener {
    /// The About window's link: activated, and closing it changes nothing.
    Person,
    /// The hourly check (`StartAsync(updateChecker, firstUpdateCheck)`): only the first one takes the focus, and closing
    /// it without saying yes or opening the release page stops the checks for this run.
    Timer { activate: bool },
}

impl Opener {
    /// Whether the window takes the focus (`ShowActivated`).
    fn takes_focus(self) -> bool {
        self != Opener::Timer { activate: false }
    }
}

/// The text of the Current/Latest version lines (`UpdateMessageWindow.BuildMessage`).
pub fn version_lines(current: &str, release: &Release) -> (String, String) {
    let latest = release.version().map(|v| v.to_string()).unwrap_or_else(|| sanitize(&release.tag_name));
    let mut latest_line = format!("{}: {latest}", tr(h::UpdateMessageBox_UpdateMessageBox_LatestVersion));
    if release.prerelease || release.version().is_some_and(|v| v.is_pre_release()) {
        latest_line.push_str(&format!(" ({})", tr(h::UpdateChannel_PreRelease)));
    }
    (format!("{}: {}", tr(h::UpdateMessageBox_UpdateMessageBox_CurrentVersion), sanitize(current)), latest_line)
}

/// Opens the update window for `release`: the versions, a link to the changelog and the question whether to download and
/// install the update (or, when this install is not updated by ShareX, a button that opens the release page).
pub fn show(release: Release, cx: &mut App) {
    open_window(release, Opener::Person, cx);
}

fn open_window(release: Release, opener: Opener, cx: &mut App) {
    let activate = opener.takes_focus();
    // One update window at a time (`UpdateMessageWindow.IsOpen`): the startup check and the About link share it. A
    // handle to a closed window fails to update, which counts as closed.
    cx.default_global::<OpenUpdateWindow>();
    if let Some(handle) = cx.global::<OpenUpdateWindow>().0
        && handle.update(cx, |_, window, _| if activate { window.activate_window() }).is_ok()
    {
        return;
    }
    cx.global_mut::<OpenUpdateWindow>().0 = None;
    let Some(opening) = sharex_ui::single_window::begin_with("update window", cx, move |window: &gpui::WindowHandle<UpdateWindow>, cx| {
        if activate {
            sharex_ui::single_window::OpenedWindow::activate(window, cx);
        }
    }) else {
        return;
    };
    let can_download = can_self_update(&AppState::get(cx).config);
    // `Width="400"`, `SizeToContent="Height"`, `CanResize="False"`, `CenterScreen`: it opens at a guess and fits
    // its height to the content on the first frame.
    let bounds = sharex_ui::window_place::centered(None, size(px(WIDTH), px(300.0)), cx);
    let title = SharedString::from(tr(h::UpdateMessageBox_UpdateMessageBox_update_is_available));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        is_resizable: false,
        app_id: sharex_ui::window_icon::app_id(),
        focus: activate,
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        if activate {
            window.activate_window();
        }
        // Kept as the window opens, so that a second request finds it.
        cx.global_mut::<OpenUpdateWindow>().0 = window.window_handle().downcast::<UpdateWindow>();
        cx.new(|cx| {
            cx.on_release(move |this: &mut UpdateWindow, cx| {
                // A download that is still running stops when the window closes.
                if let Download::Downloading { cancel, .. } = &this.download {
                    cancel.store(true, Ordering::Relaxed);
                }
                // `if (StartAsync(...) == DialogResult.No) AutoUpdateEnabled = false`: closed without saying yes or
                // opening the release page.
                if matches!(opener, Opener::Timer { .. }) && !this.accepted {
                    cx.default_global::<AutoUpdate>().declined = true;
                }
            })
            .detach();
            UpdateWindow {
                accepted: false,
                release,
                can_download,
                download: Download::Idle,
                focus: sharex_ui::focus::initial_focus(window, cx),
                fit: Rc::new(RefCell::new(Fit::default())),
            }
        })
    });
    opening.detached(opened, "update window", cx);
}

/// The open update window.
#[derive(Default)]
struct OpenUpdateWindow(Option<gpui::WindowHandle<UpdateWindow>>);
impl gpui::Global for OpenUpdateWindow {}

/// `UpdateMessageWindow`'s `Width`.
const WIDTH: f32 = 400.0;
/// The width of the message card's content: the window less its margin (18), the card's padding (14) and border (1).
const CARD_CONTENT_WIDTH: f32 = WIDTH - 2.0 * (18.0 + 14.0 + 1.0);

/// Where the download of the update the window offers is.
enum Download {
    /// Not asked for yet.
    Idle,
    /// The release is being downloaded, checked and put in place; `cancel` stops it.
    Downloading { since: Instant, cancel: Arc<AtomicBool> },
    /// The download, its checks or putting it in place failed: the release page is the way out.
    Failed,
}

struct UpdateWindow {
    /// Yes or Open release page was clicked (`DialogResult.Yes`).
    accepted: bool,
    release: Release,
    /// Whether this install may download and install the update itself.
    can_download: bool,
    download: Download,
    focus: FocusHandle,
    /// The window fitted to its content's height.
    fit: Rc<RefCell<Fit>>,
}

impl UpdateWindow {
    /// Yes: downloads the release, checks it against its digest and puts it in place on a thread of its
    /// own, then starts the new version (`DownloaderForm` with `AutoStartInstall`).
    fn start_download(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.accepted = true;
        let Some(request) = check_request(&AppState::get(cx).config) else {
            self.download = Download::Failed;
            cx.notify();
            return;
        };
        self.download = Download::Downloading { since: Instant::now(), cancel: request.job.cancel.clone() };
        cx.notify();
        let release = self.release.clone();
        cx.spawn_in(window, async move |this, cx| {
            let mut staged = on_thread("update-download", move || stage_in_background(&request, &release)).await.flatten();
            let _ = this.update_in(cx, |this, window, cx| this.finish_download(staged.take(), window, cx));
            // The window was closed while the update downloaded: what was unpacked for it is not kept.
            if let Some(staged) = staged {
                cleanup_staged_bundle(staged.bundle);
            }
        })
        .detach();
    }

    fn finish_download(&mut self, staged: Option<StagedUpdate>, window: &mut Window, cx: &mut Context<Self>) {
        if staged.is_some_and(|staged| apply_update(staged, cx)) {
            close(window, cx);
        } else {
            self.download = Download::Failed;
            cx.notify();
        }
    }
}

impl Render for UpdateWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx);
        let (p, font_family, lh) = (theme.palette.clone(), theme.font_family, theme.line_height);
        let (current, latest) = version_lines(CURRENT_VERSION, &self.release);
        let url = self.release.page_url();
        let offer_download = self.can_download && matches!(self.download, Download::Idle);
        // The heading row (`Grid ColumnDefinitions="Auto,*" ColumnSpacing="10"`): the download icon (21) in a 42x42
        // `Background.Panel` box with radius 6, and `HeaderText` at 20, SemiBold, in `Accent.Text`, wrapping.
        let header = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .size(px(42.0))
                    .flex_none()
                    .rounded(px(6.0))
                    .bg(hsla(p.background_panel))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(i::DOWNLOAD, 21.0, p.accent_icon)),
            )
            .child(text_block(20.0, lh).flex_1().min_w_0().text_color(hsla(p.accent_text)).child(sharex_ui::line_text::wrapping(tr(h::UpdateMessageWindow_Header))));
        // `Border.message-card` (`Background.Panel`, 1px border, radius 6, padding 14) with a `StackPanel Spacing="18"`:
        // the versions as the message (15, Normal), then the View changelog link (`lblViewChangelog`). The C# app's
        // link goes to its own changelog; this app's changelog is the page of the release.
        let changelog_url = url.clone();
        let changelog = div().flex().child(
            sharex_ui::a11y::button(div().id("view-changelog"), tr(m::UpdateMessageWindow_ViewChangelog))
                .text_size(px(15.0))
                .line_height(gpui::relative(lh))
                .font_weight(FontWeight::NORMAL)
                .text_color(hsla(p.link))
                .underline()
                .cursor_pointer()
                .on_click(move |_, _, _| crate::menus::open_url(&changelog_url))
                .map(|d| sharex_ui::focus::tab_stop(d, true, &p))
                .child(tr(m::UpdateMessageWindow_ViewChangelog)),
        );
        // The question of the message ("Would you like to download and install it?"), at the top of the card as in
        // `UpdateMessageBox`.
        let question = offer_download
            .then(|| text_block(15.0, lh).font_weight(FontWeight::NORMAL).child(sharex_ui::line_text::wrapping(tr(h::UpdateMessageBox_UpdateMessageBox_))));
        // Where the download is, under the versions.
        let status: Option<gpui::AnyElement> = match &self.download {
            Download::Idle => None,
            Download::Downloading { since, .. } => Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(content_text(div()).font_weight(FontWeight::NORMAL).child(tr(h::DownloaderForm_StartDownload_Downloading_)))
                    .child(sharex_ui::progress::indeterminate_bar_width(since.elapsed(), CARD_CONTENT_WIDTH, 4.0, &p, window))
                    .into_any_element(),
            ),
            Download::Failed => Some(
                text_block(15.0, lh)
                    .font_weight(FontWeight::NORMAL)
                    .child(sharex_ui::line_text::wrapping(tr(m::UpdateMessageWindow_DownloadFailed)))
                    .into_any_element(),
            ),
        };
        let body = div()
            .p(px(14.0))
            .bg(hsla(p.background_panel))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(6.0))
            .flex()
            .flex_col()
            .gap(px(18.0))
            .children(question)
            .child(text_block(15.0, lh).font_weight(FontWeight::NORMAL).child(format!("{current}\n{latest}")))
            .child(changelog)
            .children(status);
        // `StackPanel Orientation="Horizontal" Spacing="7" HorizontalAlignment="Right"`: Yes and No on Windows
        // (Download and restart and Close on Linux/macOS) when the update may be downloaded here, Cancel while it
        // downloads, and the release page and Close otherwise.
        let mut buttons: Vec<gpui::AnyElement> = Vec::new();
        if matches!(self.download, Download::Downloading { .. }) {
            buttons.push(
                content_text(dialog_button("cancel", tr(h::DownloaderForm_StartDownload_Cancel), 96.0, false, true, &p))
                    .on_click(cx.listener(|_, _, window, cx| close(window, cx)))
                    .into_any_element(),
            );
        } else {
            // Open release page only when the update can't be downloaded here (or its download failed).
            if !offer_download {
                buttons.push(
                    content_text(dialog_button("open-release", tr(m::UpdateMessageWindow_OpenReleasePage), 96.0, true, true, &p))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.accepted = true;
                            crate::menus::open_url(&url);
                            close(window, cx);
                        }))
                        .into_any_element(),
                );
            }
            if offer_download {
                let (primary_id, primary_label, secondary_id, secondary_label) = download_dialog_buttons();
                buttons.push(
                    content_text(dialog_button(primary_id, primary_label, 96.0, true, true, &p))
                        .on_click(cx.listener(|_, _, window, cx| {
                            // The new version starts as soon as it is downloaded, which closes ShareX.
                            let (view, handle) = (cx.entity().downgrade(), window.window_handle());
                            cx.defer(move |cx| crate::unsaved::before_closing(cx, move |cx| {
                                let _ = handle.update(cx, |_, window, cx| view.update(cx, |this, cx| this.start_download(window, cx)));
                            }));
                        }))
                        .into_any_element(),
                );
                buttons.push(
                    content_text(dialog_button(secondary_id, secondary_label, 96.0, false, true, &p))
                        .on_click(cx.listener(|_, _, window, cx| close(window, cx)))
                        .into_any_element(),
                );
            } else {
                buttons.push(
                    content_text(dialog_button("close", tr(h::OutputBoxWindow_Close), 96.0, false, true, &p))
                        .on_click(cx.listener(|_, _, window, cx| close(window, cx)))
                        .into_any_element(),
                );
            }
        }
        let footer = div().flex().justify_end().gap(px(7.0)).children(buttons);
        div()
            .id("update-dialog")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .text_font(font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(lh))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .on_key_down(cx.listener(|_, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key.as_str() == "escape" {
                    close(window, cx);
                }
            }))
            // `Grid RowDefinitions="Auto,Auto,Auto" RowSpacing="14" Margin="18"`.
            .child(
                div()
                    .relative()
                    .p(px(18.0))
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(fit_to_content(self.fit.clone(), Placement::CenterScreen))
                    .child(header)
                    .child(body)
                    .child(footer),
            )
    }
}

/// The primary and secondary buttons shown when self-update download is offered.
///
/// Windows keeps the classic "Yes" and "No" buttons; Linux and macOS show "Download and restart" and "Close".
fn download_dialog_buttons() -> (&'static str, &'static str, &'static str, &'static str) {
    #[cfg(target_os = "windows")]
    {
        (
            "yes",
            tr(h::MyMessageBox_MyMessageBox_Yes),
            "no",
            tr(h::MyMessageBox_MyMessageBox_No),
        )
    }
    #[cfg(not(target_os = "windows"))]
    {
        (
            "download-and-restart",
            tr(m::UpdateMessageWindow_DownloadAndRestart),
            "close",
            tr(h::OutputBoxWindow_Close),
        )
    }
}

/// Puts the downloaded update in place and starts ShareX again. `false` when that failed: the version that is
/// running keeps running.
///
/// The bundle of macOS is put in place first, so that the program that starts again is the new one. The installer of
/// Windows does it itself: it closes ShareX and starts it again when it is done.
fn apply_update(staged: StagedUpdate, cx: &mut App) -> bool {
    match staged.action {
        StagedAction::RestartToSlot => restart_to_update(cx),
        StagedAction::SwapAppImageAndRestart => match staged.appimage {
            Some(bytes) if swap_linux_appimage(&bytes) => restart_to_update(cx),
            _ => false,
        },
        StagedAction::SwapMacOsBundleAndRestart => match staged.bundle {
            Some(bundle) if swap_macos_bundle(&bundle) => restart_to_update(cx),
            bundle => {
                cleanup_staged_bundle(bundle);
                false
            }
        },
        StagedAction::LaunchInstaller { path, sha256 } => install_update(&path, &sha256, cx),
    }
}

/// Starts ShareX again with the new version and leaves.
fn restart_to_update(cx: &mut App) -> bool {
    let path = effective_executable_path();
    if path.as_os_str().is_empty() {
        log::error!("the update is ready, but the program to start again is not known");
        return false;
    }
    // The flags that set this instance up (portable, sandbox, a folder of its own) go with it, so that the new
    // version runs the way this one does.
    let mut arguments: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|argument| argument.to_string_lossy().into_owned())
        .filter(|argument| {
            (argument.starts_with('-') || argument.starts_with('/'))
                && crate::is_process_setup_flag(argument.trim_start_matches(['-', '/']))
        })
        .collect();
    // The new instance waits for this one to be gone, so that it gets the channel of the single instance.
    arguments.push("-restart-after".to_string());
    arguments.push(std::process::id().to_string());
    if let Err(error) = std::process::Command::new(&path).args(&arguments).spawn() {
        log::error!("starting {} again failed: {error}", path.display());
        return false;
    }
    crate::exit(cx);
    true
}

/// The program to start when ShareX starts itself again: the launcher when the launcher started this program, so
/// that the version in the other slot is the one that starts; the AppImage when the program runs from one, so that
/// the new file is the one that starts; the program itself otherwise.
pub fn effective_executable_path() -> PathBuf {
    if let Some(appimage) = sharex_updater::sys::appimage_path() {
        return appimage;
    }
    // The launcher when the launcher started this program: the path of it is checked, so that a path of the
    // environment that points at another program is never started.
    sharex_core::paths::effective_executable_path().unwrap_or_default()
}

/// Replaces the running AppImage file with the verified download bytes.
fn swap_linux_appimage(bytes: &[u8]) -> bool {
    let Some(path) = sharex_updater::sys::appimage_path() else {
        log::error!("the AppImage path is not known, so it was not swapped");
        return false;
    };
    match swap::swap_linux_appimage(&path, bytes) {
        Ok(_) => true,
        Err(error) => {
            log::error!("the AppImage was not swapped: {error}");
            false
        }
    }
}

/// Exchanges the bundle of macOS with the one that is ready.
fn swap_macos_bundle(staged: &Path) -> bool {
    let team = sharex_updater::sys::macos_team_id();
    let Some(bundle) = std::env::current_exe().ok().and_then(|exe| sharex_updater::mode::bundle_of(&exe)) else {
        log::error!("the bundle of macOS is not known, so it was not swapped");
        return false;
    };
    match swap::swap_macos_bundle(&bundle, staged, team.as_deref()) {
        Ok(()) => {
            // The folder the bundle was unpacked into is empty now that the bundle is in its place.
            if let Some(folder) = staged.parent() {
                let _ = std::fs::remove_dir_all(folder);
            }
            true
        }
        Err(error) => {
            log::error!("the bundle of macOS was not swapped: {error}");
            false
        }
    }
}

/// Runs the installer of the release and leaves: the installer closes ShareX and starts it again when it is done.
fn install_update(path: &Path, sha256: &Digest, cx: &mut App) -> bool {
    match swap::launch_windows_installer(path, sha256) {
        Ok(()) => {
            crate::exit(cx);
            true
        }
        Err(error) => {
            log::error!("the installer of the release was not started: {error}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Read, Write};

    fn release_page_url(tag: &str) -> String {
        release_page_url_for(REPOSITORY, tag)
    }

    fn parse_releases(json: &str) -> Option<Vec<Release>> {
        parse_releases_for(REPOSITORY, json)
    }

    #[test]
    fn only_the_first_hourly_update_window_takes_the_focus() {
        assert!(Opener::Person.takes_focus());
        assert!(Opener::Timer { activate: true }.takes_focus());
        assert!(!Opener::Timer { activate: false }.takes_focus());
        assert_eq!(AUTO_CHECK_INTERVAL, Duration::from_secs(3600));
    }

    #[test]
    fn an_automatic_check_answer_after_a_settings_change_is_dropped() {
        // Automatic checks turned off while GitHub answered: nothing is opened.
        assert!(!timer_answer_counts(false, false, Some(false)));
        // Update checks turned off altogether.
        assert!(!timer_answer_counts(false, true, None));
        // Pre-release to stable (or back) while GitHub answered: the old channel's answer is dropped.
        assert!(!timer_answer_counts(true, true, Some(false)));
        assert!(!timer_answer_counts(false, true, Some(true)));
        // Nothing changed: it counts.
        assert!(timer_answer_counts(false, true, Some(false)));
        assert!(timer_answer_counts(true, true, Some(true)));
    }

    const T: Duration = Duration::from_secs(5);

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(v("18.0.1") < v("18.0.2"));
        assert!(v("18.0.10") > v("18.0.9"));
        assert!(v("1.2") == v("1.2.0"));
        assert!(v("2.0") > v("1.99.99"));
        assert!(v("0.1.0") < v("0.1.0.1"));
    }

    #[test]
    fn a_v_prefix_and_build_metadata_are_ignored() {
        assert_eq!(v("v1.2.3"), v("1.2.3"));
        assert_eq!(v("V1.2.3+abc"), v("1.2.3"));
        assert_eq!(v("v1.2.3").to_string(), "1.2.3");
    }

    #[test]
    fn pre_releases_sort_below_their_release() {
        assert!(v("1.0.0-rc.1") < v("1.0.0"));
        assert!(v("1.0.0-alpha") < v("1.0.0-beta"));
        assert!(v("1.0.0-rc.2") < v("1.0.0-rc.10"));
        assert!(v("1.0.0-rc") < v("1.0.0-rc.1"));
        assert!(v("1.0.0-rc.1") > v("0.9.9"));
        assert!(v("1.0.0-1") < v("1.0.0-alpha"));
        assert!(v("1.0.0-rc.1").is_pre_release());
        assert_eq!(v("1.0.0-rc.1").to_string(), "1.0.0-rc.1");
    }

    #[test]
    fn malformed_versions_are_refused() {
        for bad in ["", "v", "abc", "1..2", "1.2.x", "1.2.3.4.5", "-1", "1.0-", "nightly-2026", "1,2"] {
            assert_eq!(Version::parse(bad), None, "{bad:?}");
        }
    }

    const FIXTURE: &str = r#"[
        {"tag_name":"v0.3.0-rc.1","html_url":"https://github.com/ShareX/ShareX-GPUI/releases/tag/v0.3.0-rc.1","body":"RC notes","prerelease":true,"draft":false,"published_at":"2026-12-03T10:00:00Z"},
        {"tag_name":"v0.9.0","html_url":"https://github.com/ShareX/ShareX-GPUI/releases/tag/v0.9.0","body":"Draft","prerelease":false,"draft":true,"published_at":null},
        {"tag_name":"v0.2.0","html_url":"https://github.com/ShareX/ShareX-GPUI/releases/tag/v0.2.0","body":"- Added things\n- Fixed things","prerelease":false,"draft":false,"published_at":"2026-12-01T10:00:00Z"},
        {"tag_name":"nightly","html_url":"https://github.com/ShareX/ShareX-GPUI/releases/tag/nightly","body":null,"prerelease":false,"draft":false},
        {"tag_name":"v0.1.0","html_url":"https://github.com/ShareX/ShareX-GPUI/releases/tag/v0.1.0","body":"","prerelease":false,"draft":false,"published_at":"2026-11-01T10:00:00Z"},
        {"html_url":"https://example.com/no-tag"}
    ]"#;

    #[test]
    fn releases_are_parsed_from_the_api() {
        let releases = parse_releases(FIXTURE).unwrap();
        assert_eq!(releases.len(), 5);
        assert_eq!(releases[0].tag_name, "v0.3.0-rc.1");
        assert!(releases[0].prerelease);
        assert!(releases[1].draft);
        assert_eq!(parse_releases("{}"), None);
        assert_eq!(parse_releases("not json"), None);
        assert_eq!(parse_releases("[]"), Some(vec![]));
    }

    #[test]
    fn the_release_page_is_built_from_the_tag_and_ignores_the_response() {
        assert_eq!(release_page_url("v0.2.0"), "https://github.com/ShareX/ShareX-GPUI/releases/tag/v0.2.0");
        assert_eq!(release_page_url("v0.2.0-rc.1"), "https://github.com/ShareX/ShareX-GPUI/releases/tag/v0.2.0-rc.1");
        assert_eq!(release_page_url("a/b?c#d@e"), "https://github.com/ShareX/ShareX-GPUI/releases/tag/a%2Fb%3Fc%23d%40e");
        for html_url in [
            "https://github.com.evil.example/ShareX/ShareX-GPUI/releases/tag/v0.2.0",
            "http://github.com/ShareX/ShareX-GPUI/releases/tag/v0.2.0",
            "file:///etc/passwd",
            "https://user:pw@github.com/x",
            "https://github.com:444/x",
        ] {
            let json = format!(r#"[{{"tag_name":"v0.2.0","html_url":"{html_url}","body":"","prerelease":false,"draft":false}}]"#);
            let release = newest_update(&parse_releases(&json).unwrap(), &v("0.1.0"), false).unwrap();
            assert_eq!(release.page_url(), "https://github.com/ShareX/ShareX-GPUI/releases/tag/v0.2.0");
        }
    }

    #[test]
    fn c_sharp_tags_are_never_offered() {
        let json = r#"[{"tag_name":"v22.4.0","html_url":"","prerelease":false,"draft":false},{"tag_name":"v8.0.0","html_url":"","prerelease":false,"draft":false},{"tag_name":"v0.2.0","html_url":"","prerelease":false,"draft":false}]"#;
        let releases = parse_releases(json).unwrap();
        assert_eq!(newest_update(&releases, &v("0.1.0"), true).unwrap().tag_name, "v0.2.0");
        assert_eq!(newest_update(&releases, &v("0.2.0"), true), None);
        assert_eq!(newest_update(&releases[..2], &v("0.1.0"), true), None);
    }

    #[test]
    fn control_and_bidi_characters_are_stripped() {
        assert_eq!(sanitize("a\u{202E}b\u{0007}c\r\nd\te\u{200B}f\u{2066}g\u{FEFF}"), "abc\nd\tefg");
        assert_eq!(Version::parse("1.0.0-rc\u{202E}1"), None);
        let release = Release {
            repo: REPOSITORY.into(),
            tag_name: "x\u{202E}y\u{0001}".into(),
            prerelease: false,
            draft: false,
            assets: Vec::new(),
        };
        assert_eq!(version_lines("0.1.0", &release).1, "Latest version: xy");
    }

    #[test]
    fn the_newest_release_wins_and_drafts_and_odd_tags_are_skipped() {
        let releases = parse_releases(FIXTURE).unwrap();
        let found = newest_update(&releases, &v("0.1.0"), false).unwrap();
        assert_eq!(found.tag_name, "v0.2.0");
        assert_eq!(newest_update(&releases, &v("0.2.0"), false), None);
        assert_eq!(newest_update(&releases, &v("0.2.0"), true).unwrap().tag_name, "v0.3.0-rc.1");
        assert_eq!(newest_update(&releases, &v("0.3.0"), true), None);
        assert_eq!(newest_update(&[], &v("0.1.0"), true), None);
    }

    /// Serves `responses` one per connection on a local port; the thread ends after the last.
    fn serve(responses: Vec<String>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for response in responses {
                let Ok((mut stream, _)) = listener.accept() else { break };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                requests.push(String::from_utf8_lossy(&buf[..n]).into_owned());
                let _ = stream.write_all(response.as_bytes());
            }
            requests
        });
        (base, handle)
    }

    fn ok(body: &str) -> String {
        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }

    /// Serves HTTP responses using `handler(request_line)` for `count` connections.
    fn serve_router(
        count: usize,
        handler: impl Fn(&str) -> (u16, &'static str, Vec<u8>) + Send + 'static,
    ) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for _ in 0..count {
                let Ok((mut stream, _)) = listener.accept() else { break };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let line = req.lines().next().unwrap_or("");
                let (status, reason, body) = handler(line);
                requests.push(req);
                let head = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
                let _ = stream.flush();
            }
            requests
        });
        (base, handle)
    }

    #[test]
    fn check_finds_an_update_on_a_fake_server() {
        let (base, server) = serve(vec![ok(FIXTURE), ok("[]")]);
        let status = check(&base, &Job::default(), "0.1.0", false, T);
        match status {
            UpdateStatus::Available(release) => {
                assert_eq!(release.repo, REPOSITORY);
                assert_eq!(release.tag_name, "v0.2.0");
            }
            other => panic!("{other:?}"),
        }
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].starts_with("GET /repos/ShareX/ShareX-GPUI/releases"), "{}", requests[0]);
        assert!(requests[1].starts_with("GET /repos/ShareX/ShareX/releases"), "{}", requests[1]);
        assert!(requests[0].to_ascii_lowercase().contains("accept: application/vnd.github+json"));
    }

    #[test]
    fn target_repo_csharp_releases_are_ignored() {
        let csharp = r#"[
            {"tag_name":"v22.5.0","html_url":"https://github.com/ShareX/ShareX/releases/tag/v22.5.0","prerelease":false,"draft":false,"assets":[{"name":"ShareX-22.5.0-setup.exe"}]},
            {"tag_name":"v22.4.0","html_url":"https://github.com/ShareX/ShareX/releases/tag/v22.4.0","prerelease":false,"draft":false,"assets":[]}
        ]"#;
        let releases = parse_releases_for(TARGET_REPOSITORY, csharp).unwrap();
        assert!(releases.iter().all(|r| r.repo == TARGET_REPOSITORY));
        assert_eq!(newest_update(&releases, &v("0.1.0"), true), None);

        let (base, server) = serve(vec![ok("[]"), ok(csharp)]);
        assert_eq!(check(&base, &Job::default(), "0.1.0", true, T), UpdateStatus::UpToDate);
        server.join().unwrap();
    }

    #[test]
    fn target_repo_rust_releases_are_detected_and_staged_from_target_repo() {
        for version in ["0.5.0", "23.0.0"] {
            let tag = format!("v{version}");
            let archive = slot_archive();
            // Include a sibling platform asset just like a real multi-platform Rust release: on Windows, Phase 1
            // names (`ShareX-<v>-portable-<arch>.zip`) intentionally do not trigger `is_rust_release` by themselves.
            let sibling_name = if cfg!(windows) {
                format!("ShareX-{version}-linux-x64.tar.gz")
            } else {
                format!("ShareX-{version}-windows-x64-setup.exe")
            };
            let assets = format!(
                r#"{{"name":"{}","size":{},"digest":"sha256:{}"}},{{"name":"{sibling_name}","size":1,"digest":"sha256:{}"}}"#,
                slot_name(version),
                archive.len(),
                Digest::of(&archive),
                Digest::of(b"x"),
            );
            let api_json = release_json_with(version, &assets);
            let asset_path = format!("/{TARGET_REPOSITORY}/releases/download/{tag}/{}", slot_name(version));
            let asset_path_check = asset_path.clone();
            let (base, server) = serve_router(3, move |line| {
                if line.starts_with("GET /repos/ShareX/ShareX-GPUI/releases") {
                    (200, "OK", b"[]".to_vec())
                } else if line.starts_with("GET /repos/ShareX/ShareX/releases") {
                    (200, "OK", api_json.clone())
                } else if line.starts_with(&format!("GET {asset_path_check} ")) {
                    (200, "OK", archive.clone())
                } else {
                    (404, "Not Found", format!("unexpected: {line}").into_bytes())
                }
            });

            let root = temp_root(&format!("target-repo-{version}"));
            let mode = InstallMode::AbSlot { root: root.clone() };
            let outcome = check_and_stage_with(&request(base.clone(), base), &mode);
            match outcome.status {
                UpdateStatus::Available(release) => {
                    assert_eq!(release.repo, TARGET_REPOSITORY);
                    assert_eq!(release.tag_name, tag);
                    assert_eq!(
                        release.page_url(),
                        format!("https://github.com/ShareX/ShareX/releases/tag/{tag}")
                    );
                }
                other => panic!("{other:?}"),
            }
            assert_eq!(
                outcome.staged.expect("target repo release should stage").action,
                StagedAction::RestartToSlot
            );
            let requests = server.join().unwrap();
            assert_eq!(requests.len(), 3);
            assert!(requests[2].starts_with(&format!("GET {asset_path} ")), "{}", requests[2]);
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn target_repo_phase1_windows_release_requires_os_sibling_and_selects_phase1_asset() {
        let setup_digest = Digest::of(b"setup");
        let zip_digest = Digest::of(b"zip");
        let linux_digest = Digest::of(b"linux");
        let phase1_only = format!(
            r#"[{{"tag_name":"v23.0.0","prerelease":false,"draft":false,"assets":[
                {{"name":"ShareX-23.0.0-setup-x64.exe","size":5,"digest":"sha256:{setup_digest}"}},
                {{"name":"ShareX-23.0.0-portable-x64.zip","size":3,"digest":"sha256:{zip_digest}"}}
            ]}}]"#
        );
        let parsed = parse_releases_for(TARGET_REPOSITORY, &phase1_only).unwrap();
        assert_eq!(newest_update(&parsed, &v("0.1.0"), false), None);

        let with_linux_sibling = format!(
            r#"[{{"tag_name":"v23.0.0","prerelease":false,"draft":false,"assets":[
                {{"name":"ShareX-23.0.0-setup-x64.exe","size":5,"digest":"sha256:{setup_digest}"}},
                {{"name":"ShareX-23.0.0-portable-x64.zip","size":3,"digest":"sha256:{zip_digest}"}},
                {{"name":"ShareX-23.0.0-linux-x64.tar.gz","size":5,"digest":"sha256:{linux_digest}"}}
            ]}}]"#
        );
        let parsed = parse_releases_for(TARGET_REPOSITORY, &with_linux_sibling).unwrap();
        let chosen = newest_update(&parsed, &v("0.1.0"), false).expect("sibling linux- asset marks Rust release");
        assert_eq!(chosen.repo, TARGET_REPOSITORY);
        assert_eq!(chosen.tag_name, "v23.0.0");
        let ver = chosen.version().unwrap();
        assert_eq!(
            release::select_asset(&chosen.assets, &ver, "windows", "x86_64", AssetKind::Installer).unwrap().name,
            "ShareX-23.0.0-setup-x64.exe"
        );
        assert_eq!(
            release::select_asset(&chosen.assets, &ver, "windows", "x86_64", AssetKind::Slot).unwrap().name,
            "ShareX-23.0.0-portable-x64.zip"
        );
    }

    #[test]
    fn newest_version_wins_across_repos_and_target_repo_wins_ties() {
        let gpui_05 = r#"[{"tag_name":"v0.5.0","html_url":"","prerelease":false,"draft":false,"assets":[{"name":"ShareX-0.5.0-windows-x64-setup.exe"}]}]"#;
        let target_05 = r#"[{"tag_name":"v0.5.0","html_url":"","prerelease":false,"draft":false,"assets":[{"name":"ShareX-0.5.0-windows-x64-setup.exe"}]}]"#;
        let (base, server) = serve(vec![ok(gpui_05), ok(target_05)]);
        match check(&base, &Job::default(), "0.1.0", false, T) {
            UpdateStatus::Available(r) => {
                assert_eq!(r.tag_name, "v0.5.0");
                assert_eq!(r.repo, TARGET_REPOSITORY);
            }
            other => panic!("{other:?}"),
        }
        server.join().unwrap();

        let gpui_06 = r#"[{"tag_name":"v0.6.0","html_url":"","prerelease":false,"draft":false,"assets":[{"name":"ShareX-0.6.0-windows-x64-setup.exe"}]}]"#;
        let (base, server) = serve(vec![ok(gpui_06), ok(target_05)]);
        match check(&base, &Job::default(), "0.1.0", false, T) {
            UpdateStatus::Available(r) => {
                assert_eq!(r.tag_name, "v0.6.0");
                assert_eq!(r.repo, REPOSITORY);
            }
            other => panic!("{other:?}"),
        }
        server.join().unwrap();

        let target_23 = r#"[{"tag_name":"v23.0.0","html_url":"","prerelease":false,"draft":false,"assets":[{"name":"ShareX-23.0.0-windows-x64-setup.exe"}]}]"#;
        let (base, server) = serve(vec![ok(gpui_06), ok(target_23)]);
        match check(&base, &Job::default(), "0.1.0", false, T) {
            UpdateStatus::Available(r) => {
                assert_eq!(r.tag_name, "v23.0.0");
                assert_eq!(r.repo, TARGET_REPOSITORY);
            }
            other => panic!("{other:?}"),
        }
        server.join().unwrap();
    }

    #[test]
    fn gpui_repo_accepts_low_majors_and_high_majors_with_rust_assets() {
        let json = r#"[
            {"tag_name":"v23.0.0","html_url":"","prerelease":false,"draft":false,"assets":[]},
            {"tag_name":"v0.5.0","html_url":"","prerelease":false,"draft":false,"assets":[]}
        ]"#;
        let releases = parse_releases_for(REPOSITORY, json).unwrap();
        assert_eq!(newest_update(&releases, &v("0.1.0"), false).unwrap().tag_name, "v0.5.0");

        let json = r#"[
            {"tag_name":"v23.0.0","html_url":"","prerelease":false,"draft":false,"assets":[{"name":"ShareX-23.0.0-windows-x64-setup.exe"}]},
            {"tag_name":"v0.5.0","html_url":"","prerelease":false,"draft":false,"assets":[]}
        ]"#;
        let releases = parse_releases_for(REPOSITORY, json).unwrap();
        assert_eq!(newest_update(&releases, &v("0.1.0"), false).unwrap().tag_name, "v23.0.0");
    }

    #[test]
    fn check_succeeds_if_one_repo_fails_and_fails_only_when_both_fail() {
        let not_found = "HTTP/1.1 404 Not Found\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_string();
        let target_05 = r#"[{"tag_name":"v0.5.0","html_url":"","prerelease":false,"draft":false,"assets":[{"name":"ShareX-0.5.0-windows-x64-setup.exe"}]}]"#;

        let (base, server) = serve(vec![not_found.clone(), ok(target_05)]);
        match check(&base, &Job::default(), "0.1.0", false, T) {
            UpdateStatus::Available(r) => {
                assert_eq!(r.repo, TARGET_REPOSITORY);
                assert_eq!(r.tag_name, "v0.5.0");
            }
            other => panic!("{other:?}"),
        }
        server.join().unwrap();

        let (base, server) = serve(vec![not_found.clone(), ok("[]")]);
        assert_eq!(check(&base, &Job::default(), "0.1.0", false, T), UpdateStatus::UpToDate);
        server.join().unwrap();

        let (base, server) = serve(vec![ok(FIXTURE), not_found.clone()]);
        match check(&base, &Job::default(), "0.1.0", false, T) {
            UpdateStatus::Available(r) => {
                assert_eq!(r.repo, REPOSITORY);
                assert_eq!(r.tag_name, "v0.2.0");
            }
            other => panic!("{other:?}"),
        }
        server.join().unwrap();

        let (base, server) = serve(vec![not_found.clone(), not_found]);
        assert_eq!(check(&base, &Job::default(), "0.1.0", false, T), UpdateStatus::Failed);
        server.join().unwrap();
    }

    #[test]
    fn invalid_repo_is_rejected_by_parse_and_release_base_and_page_url_defaults() {
        assert_eq!(parse_releases_for("Other/Repo", "[]"), None);
        assert!(release_base_for(RELEASE_HOST, "Other/Repo").is_err());
        assert_eq!(
            release_page_url_for("Other/Repo", "v0.5.0"),
            "https://github.com/ShareX/ShareX-GPUI/releases/tag/v0.5.0"
        );
        assert_eq!(
            release_page_url_for(TARGET_REPOSITORY, "v0.5.0"),
            "https://github.com/ShareX/ShareX/releases/tag/v0.5.0"
        );
    }

    #[test]
    fn disable_update_check_stops_the_startup_check() {
        let mut config = sharex_core::settings::ApplicationConfig::default();
        // A machine whose registry sets the `DisableUpdateCheck` policy never allows the check.
        if !sharex_core::sys::disable_update_check_policy() {
            assert!(should_auto_check(&config));
        }
        config.auto_check_update = false;
        assert!(!should_auto_check(&config));
        let disabled: sharex_core::settings::ApplicationConfig =
            serde_json::from_str(r#"{"AutoCheckUpdate":true,"DisableUpdateCheck":true}"#).unwrap();
        assert!(!should_auto_check(&disabled));
    }

    #[test]
    fn disable_update_check_stops_check_request() {
        let config = sharex_core::settings::ApplicationConfig::default();
        // A machine whose registry sets the `DisableUpdateCheck` policy never makes the request.
        if !sharex_core::sys::disable_update_check_policy() {
            assert!(check_request(&config).is_some());
        }
        let disabled: sharex_core::settings::ApplicationConfig =
            serde_json::from_str(r#"{"DisableUpdateCheck":true}"#).unwrap();
        assert!(check_request(&disabled).is_none());
    }

    #[test]
    fn check_reports_up_to_date_and_failures() {
        let (base, server) = serve(vec![ok(FIXTURE), ok("[]")]);
        assert_eq!(check(&base, &Job::default(), "0.2.0", false, T), UpdateStatus::UpToDate);
        server.join().unwrap();

        let rate_limited = "HTTP/1.1 403 Forbidden\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_string();
        let (base, server) = serve(vec![rate_limited.clone(), rate_limited]);
        assert_eq!(check(&base, &Job::default(), "0.1.0", false, T), UpdateStatus::Failed);
        server.join().unwrap();

        let (base, server) = serve(vec![ok("<html>"), ok("<html>")]);
        assert_eq!(check(&base, &Job::default(), "0.1.0", false, T), UpdateStatus::Failed);
        server.join().unwrap();

        // Nothing listening: offline.
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", closed.local_addr().unwrap());
        drop(closed);
        assert_eq!(check(&base, &Job::default(), "0.1.0", false, T), UpdateStatus::Failed);
        assert_eq!(check(&base, &Job::default(), "not a version", false, T), UpdateStatus::Failed);
    }

    #[test]
    fn a_server_that_never_answers_fails_within_the_timeout_and_frees_the_thread() {
        // Accepts and holds the connection without a byte back, until the check is over.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (release, released) = std::sync::mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let _ = released.recv();
            drop(stream);
        });
        let (done, finished) = std::sync::mpsc::channel();
        let started = std::time::Instant::now();
        let worker = std::thread::spawn(move || {
            let status = check(&base, &Job::default(), "0.1.0", false, Duration::from_millis(300));
            let _ = done.send(status);
        });
        let status = finished.recv_timeout(Duration::from_secs(2)).expect("the check did not end");
        assert_eq!(status, UpdateStatus::Failed);
        assert!(started.elapsed() < Duration::from_millis(2000), "{:?}", started.elapsed());
        // The worker thread itself ends, not only the answer.
        worker.join().unwrap();
        drop(release);
        holder.join().unwrap();
    }

    #[test]
    fn the_pre_release_channel_includes_pre_releases() {
        assert!(include_pre_release(UpdateChannel::PreRelease));
        assert!(!include_pre_release(UpdateChannel::Release));
    }

    #[test]
    fn the_version_lines_name_the_pre_release_channel() {
        let releases = parse_releases(FIXTURE).unwrap();
        let (current, latest) = version_lines("0.1.0", &releases[0]);
        assert_eq!(current, "Current version: 0.1.0");
        assert_eq!(latest, "Latest version: 0.3.0-rc.1 (Pre-release)");
        let (_, latest) = version_lines("0.1.0", &releases[2]);
        assert_eq!(latest, "Latest version: 0.2.0");
    }

    #[test]
    fn this_build_has_a_version() {
        assert!(Version::parse(CURRENT_VERSION).is_some());
    }

    // The staging of a release: the file of the release and the install that takes it.

    /// The version the test release is.
    const TEST_VERSION: &str = "0.3.0";
    /// The tag of the test release.
    const TEST_TAG: &str = "v0.3.0";
    /// The version that is running in the tests.
    const TEST_CURRENT: &str = "0.1.0";

    /// The bytes of the program of a slot.
    fn program() -> Vec<u8> {
        b"the program of the slot".to_vec()
    }

    /// The payload of a slot, as this system takes it, with the program of the slot at the top of it.
    fn slot_archive() -> Vec<u8> {
        let name = sharex_updater::sys::slot_executable_name();
        if cfg!(windows) {
            let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
            writer.start_file(name, zip::write::SimpleFileOptions::default()).expect("the entry starts");
            writer.write_all(&program()).expect("the entry is written");
            return writer.finish().expect("the archive is finished").into_inner();
        }
        let mut builder = tar::Builder::new(Vec::new());
        let bytes = program();
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder.append_data(&mut header, name, Cursor::new(bytes)).expect("the entry is written");
        let tarball = builder.into_inner().expect("the tarball is finished");
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&tarball).expect("the tarball is compressed");
        encoder.finish().expect("the compression is finished")
    }

    /// The name of the payload of a slot of this system.
    fn slot_name(version: &str) -> String {
        release::asset_name(&v(version), std::env::consts::OS, std::env::consts::ARCH, AssetKind::Slot).expect("a name")
    }

    /// What the API of GitHub answers with for one release whose slot payload is `archive`.
    fn release_json(version: &str, archive: &[u8]) -> Vec<u8> {
        let asset = format!(r#"{{"name":"{}","size":{},"digest":"sha256:{}"}}"#, slot_name(version), archive.len(), Digest::of(archive));
        release_json_with(version, &asset)
    }

    /// What the API of GitHub answers with for one release with these assets.
    fn release_json_with(version: &str, assets: &str) -> Vec<u8> {
        format!(r#"[{{"tag_name":"v{version}","html_url":"https://github.com.evil.example/fake","body":"notes","prerelease":false,"draft":false,"published_at":"2026-12-11T00:00:00Z","assets":[{assets}]}}]"#)
            .into_bytes()
    }

    /// Stages the test release into the slots of `root`, from a server that answers with `bodies`.
    fn stage_into(root: &Path, current: &str, bodies: Vec<Vec<u8>>) -> (Result<StagedUpdate, String>, Vec<String>) {
        let (base, server) = serve_bytes(bodies);
        let mode = InstallMode::AbSlot {
            root: root.to_path_buf(),
        };
        let json = String::from_utf8(releases_json()).unwrap();
        let staged = stage_update(&Staging {
            base: &base,
            release: &parse_releases(&json).unwrap()[0],
            job: &Job::default(),
            current,
            mode: &mode,
            slot_root: Some(root.to_path_buf()),
        });
        (staged, server.join().unwrap())
    }

    #[test]
    fn a_release_that_is_not_newer_is_not_staged() {
        let root = temp_root("not-newer");
        for current in [TEST_VERSION, "0.4.0"] {
            let (staged, _) = stage_into(&root, current, vec![]);
            let error = staged.err().expect("the release is not newer");
            assert!(error.contains("not newer"), "{error}");
        }
    }

    #[test]
    fn a_version_that_failed_to_start_is_not_staged_again() {
        let root = temp_root("failed-version");
        let store = SlotStore::new(root.clone());
        let mut state = sharex_updater::slots::SlotState::default();
        state.failed_versions.push(TEST_VERSION.to_string());
        store.save(&state).expect("the state is written");

        // No request is answered: the file may not be asked for.
        let (staged, _) = stage_into(&root, TEST_CURRENT, vec![]);
        let error = staged.err().expect("the version is on the skiplist");
        assert!(error.contains("failed to start"), "{error}");
        let state = store.load().expect("the state is read");
        assert!(state.pending.is_none(), "nothing waits to be tried");
    }

    /// A folder of the tests, made fresh.
    fn temp_root(name: &str) -> PathBuf {
        let path = sharex_test_support::temp_dir(format!("app-update-{name}"));
        sharex_updater::test_support::make_private(&path);
        // The path of the folder may go through a link (/tmp on some systems); the slots refuse such a root.
        path.canonicalize().unwrap_or(path)
    }

    /// Serves the given bodies one per connection on a local port; the thread ends after the last.
    ///
    /// A body of None is answered with 404, so that a file of the release that is not there is a file that is
    /// not there.
    fn serve_parts(bodies: Vec<Option<Vec<u8>>>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for body in bodies {
                let Ok((mut stream, _)) = listener.accept() else { break };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                requests.push(String::from_utf8_lossy(&buf[..n]).into_owned());
                let (status, body) = match body {
                    Some(bytes) => ("200 OK", bytes),
                    None => ("404 Not Found", b"not there".to_vec()),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
                let _ = stream.flush();
            }
            requests
        });
        (base, handle)
    }

    /// Serves the given bodies one per connection, all of them with 200.
    fn serve_bytes(bodies: Vec<Vec<u8>>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        serve_parts(bodies.into_iter().map(Some).collect())
    }

    /// The releases the API of GitHub would answer with: one release that is newer than the tests' version.
    fn releases_json() -> Vec<u8> {
        release_json(TEST_VERSION, &slot_archive())
    }

    /// The request of a check and of the download of the release it finds.
    fn request(base_url: String, release_host: String) -> CheckRequest {
        CheckRequest {
            base_url,
            release_host,
            job: Job::default(),
            current: TEST_CURRENT.to_string(),
            include_pre_release: false,
            timeout: T,
        }
    }

    /// What a check found, and what the download the person said yes to staged for it.
    struct Outcome {
        status: UpdateStatus,
        staged: Option<StagedUpdate>,
    }

    /// A check, then the download of the release it found, with an explicit install mode so the
    /// tests do not depend on the host.
    fn check_and_stage_with(request: &CheckRequest, mode: &InstallMode) -> Outcome {
        let status = check(&request.base_url, &request.job, &request.current, request.include_pre_release, request.timeout);
        let staged = match &status {
            UpdateStatus::Available(release) => stage_in_background_with(request, release, mode),
            _ => None,
        };
        Outcome { status, staged }
    }

    #[test]
    fn a_release_is_staged_in_the_slot_that_is_not_running() {
        let root = temp_root("staged");
        let (staged, requests) = stage_into(&root, TEST_CURRENT, vec![slot_archive()]);
        let staged = staged.expect("the release is staged");
        assert_eq!(staged.action, StagedAction::RestartToSlot);
        assert!(staged.bundle.is_none());

        // The program of the new version is in the slot that is not running, and the state says that it waits
        // to be tried.
        let store = SlotStore::new(root.clone());
        let state = store.load().expect("the state is read");
        let pending = state.pending.expect("the new slot waits to be tried");
        assert_eq!(pending.version, TEST_VERSION);
        assert_eq!(pending.exe_sha256, Digest::of(&program()));
        let program_path = root
            .join(pending.slot.directory())
            .join(sharex_updater::sys::slot_executable_name());
        assert_eq!(std::fs::read(&program_path).expect("the program is there"), program());

        // Only the file of this system came from the release.
        assert_eq!(requests.len(), 1);
        assert!(requests[0].contains(&slot_name(TEST_VERSION)), "{}", requests[0]);
    }

    #[test]
    fn a_release_without_a_file_or_a_digest_for_this_system_is_not_staged_and_the_release_page_is_offered() {
        let name = slot_name(TEST_VERSION);
        for assets in [
            String::new(),
            format!(r#"{{"name":"{name}","size":10}}"#),
            format!(r#"{{"name":"{name}","size":10,"digest":null}}"#),
            format!(r#"{{"name":"{name}","size":10,"digest":"md5:00"}}"#),
        ] {
            // The release lists only: the file may not be asked for.
            let (base, server) = serve_bytes(vec![release_json_with(TEST_VERSION, &assets), b"[]".to_vec()]);
            let mode = InstallMode::AbSlot {
                root: temp_root("missing-asset"),
            };
            let outcome = check_and_stage_with(&request(base.clone(), base), &mode);
            match outcome.status {
                UpdateStatus::Available(release) => assert_eq!(release.tag_name, TEST_TAG),
                other => panic!("{other:?}"),
            }
            assert!(outcome.staged.is_none(), "nothing may be staged");
            server.join().unwrap();
        }
    }

    #[test]
    fn a_release_with_a_tampered_file_is_not_staged_and_the_release_page_is_offered() {
        let mut tampered = slot_archive();
        tampered[0] ^= 0xff;
        let (base, server) = serve_bytes(vec![releases_json(), b"[]".to_vec(), tampered]);
        let root = temp_root("tampered-asset");
        let mode = InstallMode::AbSlot { root: root.clone() };
        let outcome = check_and_stage_with(&request(base.clone(), base), &mode);
        match outcome.status {
            UpdateStatus::Available(release) => assert_eq!(release.tag_name, TEST_TAG),
            other => panic!("{other:?}"),
        }
        assert!(outcome.staged.is_none(), "nothing may be staged");
        assert!(SlotStore::new(root).load().expect("the state is read").pending.is_none());
        assert_eq!(server.join().unwrap().len(), 3);
    }

    #[test]
    fn a_notify_only_install_is_not_staged_and_downloads_nothing_past_the_release_list() {
        let (base, server) = serve_bytes(vec![releases_json(), b"[]".to_vec()]);
        let mode = InstallMode::NotifyOnly {
            reason: "Linux installs notify only".to_string(),
        };
        let outcome = check_and_stage_with(&request(base.clone(), base), &mode);
        match outcome.status {
            UpdateStatus::Available(release) => assert_eq!(release.tag_name, TEST_TAG),
            other => panic!("{other:?}"),
        }
        assert!(outcome.staged.is_none(), "nothing may be staged");
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 2, "only the release lists may be asked for");
        assert!(requests.iter().all(|r| r.contains("/releases?per_page=30")));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_user_install_requires_launcher_to_self_update_against_a_local_release_server() {
        // Real host install-mode detection on a user-owned Linux build detects AbSlot, and without a launcher
        // `can_self_update` stays false so the update window offers the release page only.
        let mode = sharex_updater::mode::detect_install_mode();
        assert!(matches!(mode, InstallMode::AbSlot { .. }), "{mode:?}");
        assert!(!can_self_update(&sharex_core::settings::ApplicationConfig::default()));

        // `stage_in_background` refuses to download without a launcher.
        let (base, server) = serve_bytes(vec![releases_json(), b"[]".to_vec()]);
        let req = request(base.clone(), base);
        let status = check(&req.base_url, &req.job, &req.current, req.include_pre_release, req.timeout);
        let release = match status {
            UpdateStatus::Available(release) => {
                assert_eq!(release.tag_name, TEST_TAG);
                assert_eq!(release.page_url(), "https://github.com/ShareX/ShareX-GPUI/releases/tag/v0.3.0");
                release
            }
            other => panic!("{other:?}"),
        };
        assert!(stage_in_background(&req, &release).is_none(), "slot install without launcher must not stage");
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 2, "only the release lists may be asked for");
        assert!(requests.iter().all(|r| r.contains("/releases?per_page=30")));
    }

    #[test]
    fn download_dialog_buttons_match_platform_contract() {
        let (primary_id, primary_label, secondary_id, secondary_label) = download_dialog_buttons();
        #[cfg(target_os = "windows")]
        {
            assert_eq!(primary_id, "yes");
            assert_eq!(primary_label, tr(h::MyMessageBox_MyMessageBox_Yes));
            assert_eq!(secondary_id, "no");
            assert_eq!(secondary_label, tr(h::MyMessageBox_MyMessageBox_No));
        }
        #[cfg(not(target_os = "windows"))]
        {
            assert_eq!(primary_id, "download-and-restart");
            assert_eq!(primary_label, tr(m::UpdateMessageWindow_DownloadAndRestart));
            assert_eq!(secondary_id, "close");
            assert_eq!(secondary_label, tr(h::OutputBoxWindow_Close));
        }
    }

    #[test]
    fn can_self_update_for_mode_rules() {
        let enabled = sharex_core::settings::ApplicationConfig::default();
        let policy_disabled = sharex_core::sys::disable_update_check_policy();
        let slot_mode = InstallMode::AbSlot {
            root: PathBuf::from("/home/user/.local/share/sharex/updater"),
        };
        let appimage_mode = InstallMode::LinuxAppImage {
            path: PathBuf::from("/home/user/Applications/ShareX.AppImage"),
        };
        let macos_mode = InstallMode::MacOsBundle {
            bundle: PathBuf::from("/Applications/ShareX.app"),
        };
        let windows_mode = InstallMode::WindowsInstallerFallback {
            installer_dir: PathBuf::from("C:/Users/user/AppData/Local/ShareX/updates"),
        };
        let notify_mode = InstallMode::NotifyOnly {
            reason: "owned by package manager".to_string(),
        };

        assert!(!can_self_update_for_mode(&enabled, &slot_mode, false));
        assert_eq!(can_self_update_for_mode(&enabled, &slot_mode, true), !policy_disabled);
        assert_eq!(can_self_update_for_mode(&enabled, &appimage_mode, false), !policy_disabled);
        assert_eq!(can_self_update_for_mode(&enabled, &macos_mode, false), !policy_disabled);
        assert_eq!(can_self_update_for_mode(&enabled, &windows_mode, false), !policy_disabled);
        assert!(!can_self_update_for_mode(&enabled, &notify_mode, true));

        let disabled: sharex_core::settings::ApplicationConfig =
            serde_json::from_str(r#"{"DisableSelfUpdate":true}"#).unwrap();
        for mode in [&slot_mode, &appimage_mode, &macos_mode, &windows_mode, &notify_mode] {
            assert!(!can_self_update_for_mode(&disabled, mode, true));
        }
    }

    #[test]
    fn slot_root_env_requires_an_absolute_path() {
        let absolute = temp_root("absolute-slot-root");
        assert_eq!(
            parse_slot_root(Some(absolute.as_os_str().to_os_string())),
            Some(absolute)
        );
        assert_eq!(parse_slot_root(Some(std::ffi::OsString::from("relative/slots"))), None);
        assert_eq!(parse_slot_root(Some(std::ffi::OsString::from(""))), None);
        assert_eq!(parse_slot_root(None), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn appimage_release_staging_verifies_digest_and_rejects_missing_or_tampered() {
        let payload = b"fake-appimage-binary-bytes".to_vec();
        let asset_name = release::asset_name(&v(TEST_VERSION), "linux", std::env::consts::ARCH, AssetKind::AppImage)
            .expect("AppImage asset name");
        let mode = InstallMode::LinuxAppImage {
            path: temp_root("appimage-stage").join("ShareX.AppImage"),
        };

        // Happy path: valid digest downloads and verifies bytes.
        let valid_assets = format!(
            r#"{{"name":"{asset_name}","size":{},"digest":"sha256:{}"}}"#,
            payload.len(),
            Digest::of(&payload)
        );
        let (base, server) = serve_bytes(vec![release_json_with(TEST_VERSION, &valid_assets), b"[]".to_vec(), payload.clone()]);
        let outcome = check_and_stage_with(&request(base.clone(), base), &mode);
        let staged = outcome.staged.expect("AppImage should stage");
        assert_eq!(staged.tag, TEST_TAG);
        assert_eq!(staged.action, StagedAction::SwapAppImageAndRestart);
        assert_eq!(staged.appimage.as_deref(), Some(payload.as_slice()));
        assert!(staged.bundle.is_none());
        assert_eq!(server.join().unwrap().len(), 3);

        // Missing digest: refused before download (only 2 release-list requests).
        let missing_digest = format!(r#"{{"name":"{asset_name}","size":{}}}"#, payload.len());
        let (base, server) = serve_bytes(vec![release_json_with(TEST_VERSION, &missing_digest), b"[]".to_vec()]);
        let outcome = check_and_stage_with(&request(base.clone(), base), &mode);
        assert!(outcome.staged.is_none(), "AppImage without digest must be refused");
        assert_eq!(server.join().unwrap().len(), 2);

        // Tampered payload: digest mismatch rejected.
        let mut tampered = payload.clone();
        tampered[0] ^= 0xff;
        let (base, server) = serve_bytes(vec![release_json_with(TEST_VERSION, &valid_assets), b"[]".to_vec(), tampered]);
        let outcome = check_and_stage_with(&request(base.clone(), base), &mode);
        assert!(outcome.staged.is_none(), "tampered AppImage must be rejected");
        assert_eq!(server.join().unwrap().len(), 3);
    }

    #[test]
    fn stage_macos_bundle_requires_contents_macos_sharex() {
        let zip_with = |entries: &[(&str, &[u8])]| -> Vec<u8> {
            let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
            for (name, bytes) in entries {
                writer.start_file(*name, zip::write::SimpleFileOptions::default()).expect("start file");
                writer.write_all(bytes).expect("write");
            }
            writer.finish().expect("finish zip").into_inner()
        };

        let root = temp_root("macos-stage");
        let target_bundle = root.join("ShareX.app");

        // Valid bundle with Contents/MacOS/sharex succeeds.
        let valid_zip = zip_with(&[("ShareX.app/Contents/MacOS/sharex", b"binary")]);
        let valid_asset = Asset {
            name: "ShareX-0.7.0-macos-arm64.zip".to_string(),
            size: valid_zip.len() as u64,
            sha256: Some(Digest::of(&valid_zip)),
        };
        let staged = stage_macos_bundle(&valid_asset, &valid_zip, &target_bundle).expect("valid bundle stages");
        assert!(staged.join("Contents/MacOS/sharex").is_file());
        cleanup_staged_bundle(Some(staged));

        // Bundle missing Contents/MacOS/sharex is rejected and staging dir cleaned up.
        let incomplete_zip = zip_with(&[("ShareX.app/Contents/Info.plist", b"plist")]);
        let incomplete_asset = Asset {
            name: "ShareX-0.7.0-macos-arm64.zip".to_string(),
            size: incomplete_zip.len() as u64,
            sha256: Some(Digest::of(&incomplete_zip)),
        };
        let err = stage_macos_bundle(&incomplete_asset, &incomplete_zip, &target_bundle)
            .expect_err("bundle without Contents/MacOS/sharex must be rejected");
        assert!(err.contains("Contents/MacOS/sharex"), "{err}");
        assert_eq!(std::fs::read_dir(&root).expect("read root").count(), 0, "failed staging dir cleaned up");
    }

    #[test]
    fn disable_self_update_offers_no_download() {
        let config: sharex_core::settings::ApplicationConfig =
            serde_json::from_str(r#"{"DisableSelfUpdate":true}"#).unwrap();
        assert!(config.disable_self_update_key());
        assert!(config.disable_self_update());
        // The check still runs, but the update window offers the release page only.
        assert!(check_request(&config).is_some() || sharex_core::sys::disable_update_check_policy());
        assert!(!can_self_update(&config));
    }

    #[test]
    fn the_check_downloads_nothing_but_the_list_of_the_releases() {
        // Only the list of the releases is asked for; the files of the release wait for the person's yes.
        let (base, server) = serve_bytes(vec![releases_json(), b"[]".to_vec()]);
        let request = request(base.clone(), base);
        match check(&request.base_url, &request.job, &request.current, request.include_pre_release, request.timeout) {
            UpdateStatus::Available(release) => assert_eq!(release.tag_name, TEST_TAG),
            other => panic!("{other:?}"),
        }
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 2, "only the release lists may be asked for");
        assert!(requests.iter().all(|r| r.contains("/releases?per_page=30")));
    }

    #[test]
    fn disable_update_check_switches_the_self_update_off_as_well() {
        let config: sharex_core::settings::ApplicationConfig =
            serde_json::from_str(r#"{"DisableUpdateCheck":true}"#).unwrap();
        assert!(config.disable_self_update());
        assert!(check_request(&config).is_none(), "the check itself is off");
    }

    #[test]
    fn the_self_update_is_on_when_nothing_switches_it_off() {
        let config = sharex_core::settings::ApplicationConfig::default();
        // A machine whose registry sets the DisableUpdateCheck policy never stages anything.
        assert_eq!(config.disable_self_update(), sharex_core::sys::disable_update_check_policy());
    }

    fn response(status: u16, headers: &[(&str, &str)]) -> http::ResponseInfo {
        http::ResponseInfo {
            status,
            status_text: String::new(),
            url: String::new(),
            headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            text: String::new(),
            bytes: Vec::new(),
        }
    }

    #[test]
    fn rate_limit_reset_reads_github_headers() {
        let now = DateTime::from_timestamp(1_797_990_000, 0).unwrap();
        let after = |seconds| Some(now + chrono::TimeDelta::seconds(seconds));
        let used_up = |reset| {
            response(403, &[("X-RateLimit-Remaining", "0"), ("X-RateLimit-Reset", reset)])
        };

        assert_eq!(rate_limit_reset(&used_up("1797991800"), now), after(1800));
        // A reset in the past or far away (wrong local clock) stays within sane bounds.
        assert_eq!(rate_limit_reset(&used_up("1"), now), after(1));
        assert_eq!(rate_limit_reset(&used_up("1897990000"), now), after(3600));
        assert_eq!(rate_limit_reset(&used_up("soon"), now), after(60));

        assert_eq!(rate_limit_reset(&response(403, &[("Retry-After", "90")]), now), after(90));
        assert_eq!(
            rate_limit_reset(&response(429, &[("Retry-After", "9223372036854775807")]), now),
            after(3600)
        );
        assert_eq!(rate_limit_reset(&response(429, &[]), now), after(60));

        // An ordinary refusal and a success that used the last request are not rate limits.
        let left = [("X-RateLimit-Remaining", "12"), ("X-RateLimit-Reset", "1797991800")];
        assert_eq!(rate_limit_reset(&response(403, &left), now), None);
        assert_eq!(rate_limit_reset(&response(403, &[]), now), None);
        assert_eq!(rate_limit_reset(&response(200, &[("X-RateLimit-Remaining", "0")]), now), None);
    }

    #[test]
    fn active_rate_limit_ends_on_time_and_ignores_clock_jumps() {
        let now = DateTime::from_timestamp(1_797_990_000, 0).unwrap();
        let at = |seconds| Some(now + chrono::TimeDelta::seconds(seconds));
        assert_eq!(active_rate_limit(None, now), None);
        assert_eq!(active_rate_limit(at(10), now), at(10));
        assert_eq!(active_rate_limit(at(0), now), None);
        assert_eq!(active_rate_limit(at(7200), now), None);
    }

    #[test]
    fn rate_limit_message_rounds_up_to_local_minute() {
        let exact = DateTime::from_timestamp(1_797_990_000, 0).unwrap();
        let plus_ms = exact + chrono::TimeDelta::milliseconds(1);
        let expected_exact = exact.with_timezone(&chrono::Local).format("%H:%M").to_string();
        let expected_next = (exact + chrono::TimeDelta::minutes(1)).with_timezone(&chrono::Local).format("%H:%M").to_string();
        assert_eq!(
            rate_limit_message(exact),
            tr(m::AboutWindow_UpdateCheckRateLimited).replace("{0}", &expected_exact)
        );
        assert_eq!(
            rate_limit_message(plus_ms),
            tr(m::AboutWindow_UpdateCheckRateLimited).replace("{0}", &expected_next)
        );
    }

    #[test]
    fn check_reports_rate_limit_and_caches_until_forgotten() {
        let reset = (Utc::now() + chrono::TimeDelta::minutes(15)).timestamp();
        let limited = format!(
            "HTTP/1.1 403 Forbidden\r\nX-RateLimit-Remaining: 0\r\nX-RateLimit-Reset: {reset}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        );
        // Only 3 responses needed: 1st request hits rate limit (2nd repo skipped), 2nd check is cached (0 requests),
        // 3rd check after clearing the cache asks both repos.
        let (base, server) = serve(vec![limited, ok(FIXTURE), ok("[]")]);
        let cache = Mutex::new(None);
        let first = check_with_rate_limit(&base, &Job::default(), "0.1.0", false, T, Some(&cache));
        let until = match first {
            UpdateStatus::RateLimited(until) => until,
            other => panic!("expected RateLimited, got {other:?}"),
        };
        assert_eq!(check_with_rate_limit(&base, &Job::default(), "0.1.0", false, T, Some(&cache)), UpdateStatus::RateLimited(until));

        // Clearing the cached deadline lets the next check talk to the server again.
        *cache.lock().unwrap() = None;
        match check_with_rate_limit(&base, &Job::default(), "0.1.0", false, T, Some(&cache)) {
            UpdateStatus::Available(release) => assert_eq!(release.tag_name, "v0.2.0"),
            other => panic!("expected Available after reset, got {other:?}"),
        }
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 3);

        // `forget_rate_limit` clears the global cache.
        *RATE_LIMITED_UNTIL.lock().unwrap_or_else(|e| e.into_inner()) = Some(Utc::now() + chrono::TimeDelta::minutes(10));
        forget_rate_limit();
        assert_eq!(*RATE_LIMITED_UNTIL.lock().unwrap_or_else(|e| e.into_inner()), None);
    }

    #[test]
    fn check_detects_429_rate_limit_with_and_without_retry_after() {
        let with_retry = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 120\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_string();
        let (base, server) = serve(vec![with_retry]);
        assert!(matches!(check(&base, &Job::default(), "0.1.0", false, T), UpdateStatus::RateLimited(_)));
        assert_eq!(server.join().unwrap().len(), 1);

        let bare_429 = "HTTP/1.1 429 Too Many Requests\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_string();
        let (base, server) = serve(vec![bare_429]);
        assert!(matches!(check(&base, &Job::default(), "0.1.0", false, T), UpdateStatus::RateLimited(_)));
        assert_eq!(server.join().unwrap().len(), 1);
    }
}
