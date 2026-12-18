//! The update check (AS-11, #37): `GitHubUpdateChecker` and `UpdateMessageWindow` of the C# app, for the Rust app.
//!
//! The Rust app is a different program from the C# releases, so it checks the releases of `ShareX/ShareX-GPUI`
//! (pre-releases too when the update channel is Pre-release) for a version newer than this build's.
//!
//! As in the C# app, the check only looks for a newer release; nothing is downloaded until the person says yes in the
//! update window. When the install may be updated by the app itself, the window asks whether to download and install
//! the update; on yes the release is downloaded, checked against the signed manifest of the release (`sharex-updater`)
//! and put in place (in the slot that is not running, in the installer of Windows, in the AppImage or in the bundle of
//! macOS), and the new version starts. When the install may not be updated (a Flatpak, a Snap, a program of the
//! system), when the setting `DisableSelfUpdate` is on, or when anything about the release is not what it must be,
//! nothing is downloaded and the window offers the release page. "Install dev build" is not built.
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
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::{content_text, hsla, icon, Theme};
use sharex_updater::extract::{self, ArchiveFormat, Budget};
use sharex_updater::keys::ReleaseKey;
use sharex_updater::manifest::{self, Artifact, ArtifactKind, Channel, Digest, VerifiedManifest};
use sharex_updater::mode::InstallMode;
use sharex_updater::slots::SlotStore;
use sharex_updater::swap;
use sharex_uploaders::http::{self, Body, Job, Method};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::migration_report::{close, dialog_button};
use crate::state::AppState;
use sharex_ui::size_to_content::{fit_window, measure, text_block, Fit, Placement};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The version of this build.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// The GitHub API the releases come from.
pub const API_URL: &str = "https://api.github.com";
const REPOSITORY: &str = "ShareX/ShareX-GPUI";
/// Where the files of a release are: the manifest, the signature of the manifest and the artifacts.
pub const RELEASE_BASE: &str = "https://github.com/ShareX/ShareX-GPUI";
/// The file of the signed manifest of a release.
pub const MANIFEST_FILE: &str = "sharex-release.json";
/// The file of the signature of the manifest: 64 raw bytes over the exact bytes of the manifest.
pub const SIGNATURE_FILE: &str = "sharex-release.json.sig";
/// How long a request of the check may take before it counts as failed.
const TIMEOUT: Duration = Duration::from_secs(15);
/// How long the download of a file of a release may take.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
/// The most bytes an artifact of a release may have.
const MAX_ARTIFACT_BYTES: usize = 1024 * 1024 * 1024;
/// The most bytes the manifest of a release and its signature may have.
const MAX_MANIFEST_BYTES: usize = 4 * 1024 * 1024;

/// A version number: `18.0.1`, `v1.2`, `0.2.0-rc.1`. The launcher compares versions with the same type.
pub use sharex_updater::version::Version;

/// Which tags are Rust app releases. The Rust app is on the 0.x line (and will stay below the C# app's 8.x and later
/// tags), so only versions with a major number up to this are ever offered: a C# tag such as `v22.4.0` can never be
/// taken for an update.
pub const MAX_RUST_MAJOR: u64 = 7;

/// The page of a release, built here from the tag and never taken from the response (`html_url` is not trusted).
pub fn release_page_url(tag: &str) -> String {
    format!("https://github.com/{REPOSITORY}/releases/tag/{}", encode_segment(tag))
}

/// A part of a URL, encoded so that nothing but a name is in it.
pub fn encode_segment(text: &str) -> String {
    let mut encoded = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            encoded.push(b as char);
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    encoded
}

/// Where the files of a release are: the manifest, the signature of the manifest and the artifacts.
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

/// The most release notes characters the window shows.
pub const MAX_NOTES_CHARS: usize = 20_000;

/// The release notes as the window shows them: sanitized and cut at [`MAX_NOTES_CHARS`]. The second value is whether
/// they were cut.
pub fn display_notes(body: &str) -> (String, bool) {
    let clean = sanitize(body);
    let clean = clean.trim();
    match clean.char_indices().nth(MAX_NOTES_CHARS) {
        Some((end, _)) => (clean[..end].trim_end().to_string(), true),
        None => (clean.to_string(), false),
    }
}

/// One release of the GitHub API (`GitHubRelease`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub tag_name: String,
    pub html_url: String,
    pub body: String,
    pub prerelease: bool,
    pub draft: bool,
    pub published_at: String,
}

impl Release {
    pub fn version(&self) -> Option<Version> {
        Version::parse(&self.tag_name)
    }

    /// Where the Open release page button goes.
    pub fn page_url(&self) -> String {
        release_page_url(&self.tag_name)
    }
}

/// Parses the releases list of the GitHub API. Entries without a tag are dropped; `None` when the text is not a JSON
/// array.
pub fn parse_releases(json: &str) -> Option<Vec<Release>> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let text = |item: &serde_json::Value, key: &str| item.get(key).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let flag = |item: &serde_json::Value, key: &str| item.get(key).and_then(|v| v.as_bool()).unwrap_or(false);
    let releases = value
        .as_array()?
        .iter()
        .map(|item| Release {
            tag_name: text(item, "tag_name"),
            html_url: text(item, "html_url"),
            body: text(item, "body"),
            prerelease: flag(item, "prerelease"),
            draft: flag(item, "draft"),
            published_at: text(item, "published_at"),
        })
        .filter(|r| !r.tag_name.is_empty())
        .collect();
    Some(releases)
}

/// The newest release that is newer than `current`: drafts and tags that are not versions are skipped, and so are
/// pre-releases unless `include_pre_release`.
pub fn newest_update(releases: &[Release], current: &Version, include_pre_release: bool) -> Option<Release> {
    releases
        .iter()
        .filter(|r| !r.draft)
        .filter_map(|r| r.version().map(|v| (v, r)))
        .filter(|(v, _)| v.major() <= MAX_RUST_MAJOR)
        .filter(|(v, r)| include_pre_release || !(r.prerelease || v.is_pre_release()))
        .filter(|(v, _)| v > current)
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, r)| r.clone())
}

/// The outcome of a check (`UpdateStatus`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateStatus {
    Checking,
    UpToDate,
    Failed,
    Available(Release),
}

/// Asks `base_url` (the GitHub API) for the releases and picks the update. Blocking, for at most about `timeout`: the
/// request carries its own deadline, so a server that never answers ends the call with `Failed` and the thread is free.
pub fn check(base_url: &str, job: &Job, current: &str, include_pre_release: bool, timeout: Duration) -> UpdateStatus {
    let Some(current) = Version::parse(current) else {
        log::warn!("update check: this build's version {current:?} is not a version");
        return UpdateStatus::Failed;
    };
    let url = format!("{}/repos/{REPOSITORY}/releases?per_page=30", base_url.trim_end_matches('/'));
    let headers = [("Accept".to_string(), "application/vnd.github+json".to_string())];
    let response = match http::send_with_timeout(job, Method::Get, &url, &headers, Body::None, Some(timeout)) {
        Ok(response) => response,
        Err(e) => {
            log::info!("update check failed: {e:#}");
            return UpdateStatus::Failed;
        }
    };
    if !response.is_success() {
        log::info!("update check failed: HTTP {}", response.status);
        return UpdateStatus::Failed;
    }
    match parse_releases(&response.text) {
        Some(releases) => match newest_update(&releases, &current, include_pre_release) {
            Some(release) => UpdateStatus::Available(release),
            None => UpdateStatus::UpToDate,
        },
        None => {
            log::info!("update check failed: the releases are not JSON");
            UpdateStatus::Failed
        }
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
    /// The new AppImage is ready: it is put in place when ShareX exits and starts again.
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
    /// The bytes of the new AppImage, when the AppImage is the thing that is swapped.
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
    /// The job the requests go through: the proxy of the app and the flag that cancels them.
    pub job: &'a Job,
    /// The tag of the release.
    pub tag: &'a str,
    /// The version that is running.
    pub current: &'a str,
    /// The install this build runs in.
    pub mode: &'a InstallMode,
    /// The keys the manifest of the release may be signed with.
    pub keyring: &'a [ReleaseKey],
    /// The channel the user follows: a release whose signed manifest says it is a pre-release is staged only for
    /// the people who follow the pre-releases.
    pub channel: Channel,
    /// The time the manifest is read at.
    pub now: DateTime<Utc>,
    /// The root of the slots, when the launcher told the app where they are.
    ///
    /// The launcher knows where the slots are; the detection of the install mode does not always find them. The
    /// root here is the one the launcher gave, and the one of the install mode is the one to fall back to.
    pub slot_root: Option<PathBuf>,
}

/// Downloads the release of the tag and puts it in place, the way the install of this build needs it.
///
/// Everything is checked before anything is written: the manifest has to be signed with a key of this build, has to
/// be the manifest of this release and has to be newer than what is running, and the bytes of the artifact have to
/// be the ones the manifest names. When anything of that is not so, the reason is the error and nothing is
/// downloaded and nothing is written: the version that is running keeps running.
pub fn stage_update(staging: &Staging) -> Result<StagedUpdate, String> {
    let verified = read_manifest(staging)?;
    let release = &verified.manifest;

    // The manifest has to be the one of the release that was found.
    let found = Version::parse(&release.version).ok_or_else(|| format!("the manifest holds the version {:?}", release.version))?;
    let tag = Version::parse(staging.tag).ok_or_else(|| format!("the tag {:?} is not a version", staging.tag))?;
    if found != tag {
        return Err(format!("the manifest is the version {} and not {}", release.version, staging.tag));
    }
    // And it has to be newer than what is running: an old release is never put in place.
    let current = Version::parse(staging.current).ok_or_else(|| format!("the running version {:?} is not a version", staging.current))?;
    if found <= current {
        return Err(format!("{} is not newer than the running {current}", release.version));
    }
    // The release page says whether a release is a pre-release, but the page is not signed: the manifest is.
    manifest::check_channel(release, staging.channel).map_err(|error| error.to_string())?;

    let kind = artifact_kind(staging.mode).ok_or_else(|| "this install takes no artifact of a release".to_string())?;
    let artifact = manifest::select_artifact(release, std::env::consts::OS, std::env::consts::ARCH, kind).map_err(|error| error.to_string())?;
    let bytes = download_artifact(staging, artifact)?;
    // The bytes are what the manifest says they are, before anything is unpacked or written.
    extract::verify_download(&bytes, artifact.size, &artifact.sha256).map_err(|error| error.to_string())?;

    let tag = staging.tag.to_string();
    match staging.mode {
        InstallMode::AbSlot { root } => {
            let root = staging.slot_root.clone().or_else(slot_root).unwrap_or_else(|| root.clone());
            let store = SlotStore::new(root);
            // A manifest that was already taken is never taken again.
            let state = store.load().map_err(|error| error.to_string())?;
            if release.seq <= state.last_seq {
                return Err(format!("the manifest {} is not newer than the last one ({})", release.seq, state.last_seq));
            }
            // A version the launcher put on the skiplist failed to start twice: it is not put in a slot again.
            manifest::check_not_failed(release, &state.failed_versions).map_err(|error| error.to_string())?;
            swap::stage_into_inactive_slot(&store, release, artifact, &bytes).map_err(|error| error.to_string())?;
            Ok(StagedUpdate {
                tag,
                action: StagedAction::RestartToSlot,
                appimage: None,
                bundle: None,
            })
        }
        InstallMode::WindowsInstallerFallback { installer_dir } => {
            let path = swap::prepare_windows_installer(installer_dir, release, artifact, &bytes).map_err(|error| error.to_string())?;
            Ok(StagedUpdate {
                tag,
                action: StagedAction::LaunchInstaller {
                    path,
                    sha256: artifact.sha256,
                },
                appimage: None,
                bundle: None,
            })
        }
        InstallMode::LinuxAppImage { .. } => Ok(StagedUpdate {
            tag,
            action: StagedAction::SwapAppImageAndRestart,
            // The bytes are kept until the app starts again: the swap happens then.
            appimage: Some(bytes),
            bundle: None,
        }),
        InstallMode::MacOsBundle { bundle } => {
            let staged = stage_macos_bundle(artifact, &bytes, bundle)?;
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

/// The kind of the artifact this install needs.
fn artifact_kind(mode: &InstallMode) -> Option<ArtifactKind> {
    match mode {
        InstallMode::AbSlot { .. } => Some(ArtifactKind::Slot),
        InstallMode::WindowsInstallerFallback { .. } => Some(ArtifactKind::Installer),
        InstallMode::LinuxAppImage { .. } => Some(ArtifactKind::AppImage),
        InstallMode::MacOsBundle { .. } => Some(ArtifactKind::MacOsApp),
        InstallMode::NotifyOnly { .. } => None,
    }
}

/// Downloads the manifest of the release and checks the signature over its exact bytes.
fn read_manifest(staging: &Staging) -> Result<VerifiedManifest, String> {
    let bytes = download_file(staging, MANIFEST_FILE, MAX_MANIFEST_BYTES)?;
    let signature = download_file(staging, SIGNATURE_FILE, MAX_MANIFEST_BYTES)?;
    manifest::verify_at(&bytes, &signature, staging.keyring, staging.now, manifest::running_version()).map_err(|error| error.to_string())
}

/// Downloads one file of the release.
fn download_file(staging: &Staging, file: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let url = release_file_url(staging.base, staging.tag, file);
    let response = http::send_with_timeout(staging.job, Method::Get, &url, &[], Body::None, Some(DOWNLOAD_TIMEOUT)).map_err(|error| format!("{error:#}"))?;
    if !response.is_success() {
        return Err(format!("{file}: HTTP {}", response.status));
    }
    if response.bytes.len() > max_bytes {
        return Err(format!("{file} is bigger than {max_bytes} bytes"));
    }
    Ok(response.bytes)
}

/// Downloads the artifact of the release, enforcing the manifest's declared byte limit.
fn download_artifact(staging: &Staging, artifact: &Artifact) -> Result<Vec<u8>, String> {
    if artifact.size > MAX_ARTIFACT_BYTES as u64 {
        return Err(format!(
            "{} is {} bytes, bigger than the {MAX_ARTIFACT_BYTES} byte limit",
            artifact.file, artifact.size
        ));
    }
    let url = release_file_url(staging.base, staging.tag, &artifact.file);
    http::download_bytes_with_timeout(staging.job, &url, artifact.size as usize, DOWNLOAD_TIMEOUT)
        .map_err(|error| format!("{error:#}"))
}

/// Unpacks the new bundle of macOS next to the old one, so that the two may be exchanged in one step.
fn stage_macos_bundle(artifact: &Artifact, bytes: &[u8], bundle: &Path) -> Result<PathBuf, String> {
    let format = ArchiveFormat::from_file_name(&artifact.file).ok_or_else(|| format!("{} is not an archive this build can unpack", artifact.file))?;
    let root = bundle.parent().ok_or_else(|| format!("{} has no folder", bundle.display()))?;
    let budget = Budget::for_files(&artifact.files);
    let (staging, _extracted) = extract::extract_into_staging(bytes, format, &artifact.files, root, &budget).map_err(|error| error.to_string())?;
    // The bundle is the .app folder in the folder that was unpacked.
    let found = std::fs::read_dir(&staging)
        .map_err(|error| error.to_string())
        .and_then(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .find(|path| path.extension().is_some_and(|extension| extension == "app"))
                .ok_or_else(|| "the payload of the release holds no bundle of macOS".to_string())
        });
    if found.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    found
}

/// The root of the slots, when the launcher started this program: the launcher knows where they are.
fn slot_root() -> Option<PathBuf> {
    std::env::var_os(sharex_updater::sys::SLOT_ROOT_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// What a check needs to know: the proxy of the app and the channel. The download of an update goes through it too.
struct CheckRequest {
    /// Where the releases are listed.
    base_url: String,
    /// Where the files of a release are downloaded from.
    release_base: String,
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
        release_base: RELEASE_BASE.to_string(),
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
        let status = on_thread("update-check", move || {
            check(&request.base_url, &request.job, &request.current, request.include_pre_release, request.timeout)
        })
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

/// Whether the update window may offer to download and install the update itself. When it may not (the setting
/// `DisableSelfUpdate`, a Flatpak, a Snap, a program of the system, a build without release keys), the window
/// offers the release page only.
fn can_self_update(config: &sharex_core::settings::ApplicationConfig) -> bool {
    if config.disable_self_update() {
        return false;
    }
    match sharex_updater::mode::detect_install_mode() {
        InstallMode::NotifyOnly { reason } => {
            log::info!("updates are not installed by ShareX: {reason}");
            false
        }
        InstallMode::AbSlot { .. } if sharex_core::paths::launcher_path().is_none() => {
            log::info!("updates are not installed by ShareX: this install has no launcher to restart into the new slot");
            false
        }
        _ => match sharex_updater::keys::keyring() {
            Ok(_) => true,
            Err(error) => {
                log::info!("updates are not installed by ShareX: {error}");
                false
            }
        },
    }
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
    let keyring = match sharex_updater::keys::keyring() {
        Ok(keyring) => keyring,
        Err(error) => {
            log::info!("the update of {} is not staged: {error}", release.tag_name);
            return None;
        }
    };
    stage_in_background_with(request, release, &mode, keyring, Utc::now())
}

fn stage_in_background_with(
    request: &CheckRequest,
    release: &Release,
    mode: &InstallMode,
    keyring: &[ReleaseKey],
    now: DateTime<Utc>,
) -> Option<StagedUpdate> {
    if let InstallMode::NotifyOnly { reason } = mode {
        log::info!("the update of {} is not staged: {reason}", release.tag_name);
        return None;
    }
    let staging = Staging {
        base: &request.release_base,
        job: &request.job,
        tag: &release.tag_name,
        current: &request.current,
        mode,
        keyring,
        now,
        channel: if request.include_pre_release { Channel::Prerelease } else { Channel::Stable },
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
                check_now(cx);
            }
        }
    })
    .detach();
}

/// A check now, with the rules of the timer: nothing when the person declined an update this run or the update
/// window is open.
fn check_now(cx: &mut App) {
    if cx.global::<AutoUpdate>().declined || update_window_open(cx) {
        return;
    }
    check_in_background(cx, |status, cx| {
        if let UpdateStatus::Available(release) = status
            && !cx.global::<AutoUpdate>().declined
        {
            open_window(release, Opener::Timer { activate: false }, cx);
        }
    });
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
    check_in_background(cx, |status, cx| {
        let activate = !cx.global::<AutoUpdate>().checked_once;
        cx.global_mut::<AutoUpdate>().checked_once = true;
        if let UpdateStatus::Available(release) = status
            && !cx.global::<AutoUpdate>().declined
        {
            open_window(release, Opener::Timer { activate }, cx);
        }
    });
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

/// Opens the update window for `release`: the versions, the release notes and the question whether to download and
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
        app_id: Some("ShareX".into()),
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
                height: Rc::new(Cell::new(0.0)),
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
/// The release notes (this app's own addition, D024) scroll past this height, so a long changelog doesn't make the
/// window as tall as the screen.
const NOTES_MAX_HEIGHT: f32 = 240.0;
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
    /// The content's natural height, measured each frame, and the window fitted to it.
    height: Rc<Cell<f32>>,
    fit: Rc<RefCell<Fit>>,
}

impl UpdateWindow {
    /// Yes: downloads the release, checks it against its signed manifest and puts it in place on a thread of its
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
        let notes_scroll = sharex_ui::focus::keyed_scroll("update-notes", window, cx);
        let theme = Theme::get(cx);
        let (p, font_family, lh) = (theme.palette.clone(), theme.font_family, theme.line_height);
        let (current, latest) = version_lines(CURRENT_VERSION, &self.release);
        let url = self.release.page_url();
        let (notes, cut) = display_notes(&self.release.body);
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
        // the versions as the message (15, Normal), then this app's release notes, which scroll when long.
        let notes_part = (!notes.is_empty() || cut).then(|| {
            div()
                .id("update-notes")
                .max_h(px(NOTES_MAX_HEIGHT))
                .overflow_y_scroll()
                .track_scroll(&notes_scroll)
                .flex()
                .flex_col()
                .gap(px(6.0))
                .when(!notes.is_empty(), |d| {
                    d.child(content_text(div()).font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).whitespace_normal().child(notes.clone()))
                })
                .when(cut, |d| d.child(content_text(div()).font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(tr(m::UpdateMessageWindow_NotesCut))))
                .vertical_scroll_bar(&notes_scroll, cx)
        });
        // The question of the message ("Would you like to download and install it?"), and then where the download is.
        let status: Option<gpui::AnyElement> = match &self.download {
            Download::Idle if offer_download => {
                Some(text_block(15.0, lh).font_weight(FontWeight::NORMAL).child(sharex_ui::line_text::wrapping(tr(h::UpdateMessageBox_UpdateMessageBox_))).into_any_element())
            }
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
            .child(text_block(15.0, lh).font_weight(FontWeight::NORMAL).child(format!("{current}\n{latest}")))
            .children(notes_part)
            .children(status);
        // `StackPanel Orientation="Horizontal" Spacing="7" HorizontalAlignment="Right"`: Yes and No when the update may
        // be downloaded here, Cancel while it downloads, and the release page and Close otherwise.
        let mut buttons: Vec<gpui::AnyElement> = Vec::new();
        if matches!(self.download, Download::Downloading { .. }) {
            buttons.push(
                content_text(dialog_button("cancel", tr(h::DownloaderForm_StartDownload_Cancel), 96.0, false, true, &p))
                    .on_click(cx.listener(|_, _, window, cx| close(window, cx)))
                    .into_any_element(),
            );
        } else {
            buttons.push(
                content_text(dialog_button("open-release", tr(m::UpdateMessageWindow_OpenReleasePage), 96.0, !offer_download, true, &p))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.accepted = true;
                        crate::menus::open_url(&url);
                        close(window, cx);
                    }))
                    .into_any_element(),
            );
            if offer_download {
                buttons.push(
                    content_text(dialog_button("yes", tr(h::MyMessageBox_MyMessageBox_Yes), 96.0, true, true, &p))
                        .on_click(cx.listener(|this, _, window, cx| this.start_download(window, cx)))
                        .into_any_element(),
                );
                buttons.push(
                    content_text(dialog_button("no", tr(h::MyMessageBox_MyMessageBox_No), 96.0, false, true, &p))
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
        let height = self.height.clone();
        let fit = self.fit.clone();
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
                    .child(measure(self.height.clone()))
                    .child(header)
                    .child(body)
                    .child(footer)
                    .child(
                        gpui::canvas(
                            move |_, window, _| {
                                let h = height.get();
                                let fit = fit;
                                if h > 0.0 && fit.borrow().needs(h, window) {
                                    window.on_next_frame(move |window, cx| fit_window(&fit, h, Placement::CenterScreen, window, cx));
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    ),
            )
    }
}

/// Puts the downloaded update in place and starts ShareX again. `false` when that failed: the version that is
/// running keeps running.
///
/// The AppImage and the bundle of macOS are put in place first, so that the program that starts again is the new
/// one. The installer of Windows does it itself: it closes ShareX and starts it again when it is done.
fn apply_update(staged: StagedUpdate, cx: &mut App) -> bool {
    match staged.action {
        StagedAction::RestartToSlot => restart_to_update(cx),
        StagedAction::SwapAppImageAndRestart => staged.appimage.is_some_and(|bytes| swap_appimage(&bytes)) && restart_to_update(cx),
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
    let mut arguments: Vec<String> = std::env::args()
        .skip(1)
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

/// Puts the new AppImage in the place of the old one.
fn swap_appimage(bytes: &[u8]) -> bool {
    let Some(path) = sharex_updater::sys::appimage_path() else {
        log::error!("the AppImage is not known, so it was not swapped");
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
    let Some(team) = sharex_updater::sys::macos_team_id() else {
        log::error!("the bundle of macOS is not signed with Developer ID, so it was not swapped");
        return false;
    };
    let Some(bundle) = current_bundle() else {
        log::error!("the bundle of macOS is not known, so it was not swapped");
        return false;
    };
    match swap::swap_macos_bundle(&bundle, staged, &team) {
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

/// The bundle of macOS this program runs from.
fn current_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors()
        .find(|ancestor| {
            ancestor
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".app"))
        })
        .map(Path::to_path_buf)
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
    use ed25519_dalek::Signer;
    use std::io::{Cursor, Read, Write};

    #[test]
    fn only_the_first_hourly_update_window_takes_the_focus() {
        assert!(Opener::Person.takes_focus());
        assert!(Opener::Timer { activate: true }.takes_focus());
        assert!(!Opener::Timer { activate: false }.takes_focus());
        assert_eq!(AUTO_CHECK_INTERVAL, Duration::from_secs(3600));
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
        assert_eq!(releases[1].published_at, "");
        assert_eq!(releases[2].body, "- Added things\n- Fixed things");
        assert_eq!(releases[3].body, "");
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
        let release = Release { tag_name: "x\u{202E}y\u{0001}".into(), html_url: String::new(), body: String::new(), prerelease: false, draft: false, published_at: String::new() };
        assert_eq!(version_lines("0.1.0", &release).1, "Latest version: xy");
    }

    #[test]
    fn long_notes_are_cut() {
        let (notes, cut) = display_notes(" short \u{202E}notes ");
        assert_eq!((notes.as_str(), cut), ("short notes", false));
        let long = "é".repeat(MAX_NOTES_CHARS + 50);
        let (notes, cut) = display_notes(&long);
        assert!(cut);
        assert_eq!(notes.chars().count(), MAX_NOTES_CHARS);
        let exact = "x".repeat(MAX_NOTES_CHARS);
        assert!(!display_notes(&exact).1);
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
    fn serve(responses: Vec<String>, delay: Duration) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for response in responses {
                let Ok((mut stream, _)) = listener.accept() else { break };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                requests.push(String::from_utf8_lossy(&buf[..n]).into_owned());
                std::thread::sleep(delay);
                let _ = stream.write_all(response.as_bytes());
            }
            requests
        });
        (base, handle)
    }

    fn ok(body: &str) -> String {
        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }

    #[test]
    fn check_finds_an_update_on_a_fake_server() {
        let (base, server) = serve(vec![ok(FIXTURE)], Duration::ZERO);
        let status = check(&base, &Job::default(), "0.1.0", false, T);
        match status {
            UpdateStatus::Available(release) => assert_eq!(release.tag_name, "v0.2.0"),
            other => panic!("{other:?}"),
        }
        let requests = server.join().unwrap();
        assert!(requests[0].starts_with("GET /repos/ShareX/ShareX-GPUI/releases"), "{}", requests[0]);
        assert!(requests[0].to_ascii_lowercase().contains("accept: application/vnd.github+json"));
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
        let (base, server) = serve(vec![ok(FIXTURE)], Duration::ZERO);
        assert_eq!(check(&base, &Job::default(), "0.2.0", false, T), UpdateStatus::UpToDate);
        server.join().unwrap();

        let rate_limited = "HTTP/1.1 403 Forbidden\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_string();
        let (base, server) = serve(vec![rate_limited], Duration::ZERO);
        assert_eq!(check(&base, &Job::default(), "0.1.0", false, T), UpdateStatus::Failed);
        server.join().unwrap();

        let (base, server) = serve(vec![ok("<html>")], Duration::ZERO);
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
        // Accepts and holds the connection without a byte back.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let holder = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            std::thread::sleep(Duration::from_secs(3));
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

    // The staging of a release: a signed manifest, the file of the release and the install that takes it.

    /// The seed of the key the tests sign with. It signs nothing outside the tests.
    const TEST_SEED: [u8; 32] = [7; 32];
    /// The id the test keyring gives the test key.
    const TEST_KEY_ID: &str = "sharex-release-2026-01";
    /// The version the test release is.
    const TEST_VERSION: &str = "0.3.0";
    /// The tag of the test release.
    const TEST_TAG: &str = "v0.3.0";
    /// The version that is running in the tests.
    const TEST_CURRENT: &str = "0.1.0";

    /// The signing key of the tests.
    fn test_signing_key() -> ed25519_dalek::SigningKey {
        ed25519_dalek::SigningKey::from_bytes(&TEST_SEED)
    }

    /// The keyring of the tests: the test key under the id the manifests name.
    fn test_keyring() -> Vec<sharex_updater::keys::ReleaseKey> {
        vec![sharex_updater::keys::ReleaseKey {
            id: TEST_KEY_ID,
            key: test_signing_key().verifying_key().to_bytes(),
            valid_until: Some("2028-01-01"),
        }]
    }

    /// The time the tests read a manifest at. It is a fixed moment, so that the tests say the same thing in a
    /// year as they say today.
    fn test_now() -> DateTime<Utc> {
        "2026-12-11T12:00:00Z".parse().expect("a time")
    }

    /// The bytes of the program of a slot.
    fn program() -> Vec<u8> {
        b"the program of the slot".to_vec()
    }

    /// The payload of a slot: a gzipped tarball with the program of the slot at the top of it.
    fn slot_archive() -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        let bytes = program();
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, sharex_updater::sys::slot_executable_name(), Cursor::new(bytes))
            .expect("the entry is written");
        let tarball = builder.into_inner().expect("the tarball is finished");
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&tarball).expect("the tarball is compressed");
        encoder.finish().expect("the compression is finished")
    }

    /// The manifest of the test release, with the artifact of this system.
    fn test_manifest() -> sharex_updater::manifest::ReleaseManifest {
        let archive = slot_archive();
        let bytes = program();
        sharex_updater::manifest::ReleaseManifest {
            schema: sharex_updater::manifest::SCHEMA,
            product: sharex_updater::manifest::PRODUCT.to_string(),
            repo: sharex_updater::manifest::REPO.to_string(),
            key_id: TEST_KEY_ID.to_string(),
            seq: 17,
            version: TEST_VERSION.to_string(),
            channel: sharex_updater::manifest::Channel::Stable,
            issued_at: "2026-12-11T00:00:00Z".to_string(),
            expires_at: Some("2027-06-11T00:00:00Z".to_string()),
            min_updater_version: None,
            artifacts: vec![sharex_updater::manifest::Artifact {
                id: "slot".to_string(),
                kind: sharex_updater::manifest::ArtifactKind::Slot,
                os: std::env::consts::OS.to_string(),
                arch: std::env::consts::ARCH.to_string(),
                file: format!("ShareX-{TEST_VERSION}-slot.tar.gz"),
                size: archive.len() as u64,
                sha256: sharex_updater::manifest::Digest::of(&archive),
                files: vec![sharex_updater::manifest::ManifestFile {
                    path: sharex_updater::sys::slot_executable_name().to_string(),
                    sha256: sharex_updater::manifest::Digest::of(&bytes),
                    size: bytes.len() as u64,
                }],
            }],
        }
    }

    /// The bytes of the test manifest and the signature over them.
    fn signed_manifest() -> (Vec<u8>, Vec<u8>) {
        sign_manifest(&test_manifest())
    }

    /// The bytes of a manifest and the signature over them.
    fn sign_manifest(manifest: &sharex_updater::manifest::ReleaseManifest) -> (Vec<u8>, Vec<u8>) {
        let bytes = serde_json::to_vec(manifest).expect("the manifest is written");
        let signature = test_signing_key().sign(&bytes).to_bytes().to_vec();
        (bytes, signature)
    }

    /// Stages the test release into the slots of `root` for a user of `channel`, from a server that answers
    /// with `bodies`.
    fn stage_into(root: &Path, channel: Channel, bodies: Vec<Vec<u8>>) -> (Result<StagedUpdate, String>, Vec<String>) {
        let (base, server) = serve_bytes(bodies);
        let mode = InstallMode::AbSlot {
            root: root.to_path_buf(),
        };
        let keyring = test_keyring();
        let job = Job::default();
        let staging = Staging {
            base: &base,
            job: &job,
            tag: TEST_TAG,
            current: TEST_CURRENT,
            mode: &mode,
            keyring: &keyring,
            now: test_now(),
            channel,
            slot_root: Some(root.to_path_buf()),
        };
        let staged = stage_update(&staging);
        (staged, server.join().unwrap())
    }

    #[test]
    fn a_signed_pre_release_is_not_staged_for_the_stable_channel() {
        let mut release = test_manifest();
        release.channel = Channel::Prerelease;
        let (manifest, signature) = sign_manifest(&release);

        // The release page may call the release stable; the signed manifest says it is a pre-release.
        let root = temp_root("prerelease-stable");
        let (staged, requests) = stage_into(&root, Channel::Stable, vec![manifest.clone(), signature.clone()]);
        let error = staged.err().expect("a pre-release is not for the stable channel");
        assert!(error.contains("pre-release"), "{error}");
        assert_eq!(requests.len(), 2, "the artifact may not be asked for");
        assert!(SlotStore::new(root).load().expect("the state is read").pending.is_none());

        // The same release is staged for a user who follows the pre-releases.
        let root = temp_root("prerelease-prerelease");
        let (staged, _) = stage_into(&root, Channel::Prerelease, vec![manifest, signature, slot_archive()]);
        assert_eq!(staged.expect("the pre-release is staged").action, StagedAction::RestartToSlot);
    }

    #[test]
    fn a_version_that_failed_to_start_is_not_staged_again() {
        let root = temp_root("failed-version");
        let store = SlotStore::new(root.clone());
        let mut state = sharex_updater::slots::SlotState::default();
        state.failed_versions.push(TEST_VERSION.to_string());
        store.save(&state).expect("the state is written");

        let (manifest, signature) = signed_manifest();
        let (staged, _) = stage_into(&root, Channel::Stable, vec![manifest, signature, slot_archive()]);
        let error = staged.err().expect("the version is on the skiplist");
        assert!(error.contains("failed to start"), "{error}");
        let state = store.load().expect("the state is read");
        assert!(state.pending.is_none(), "nothing waits to be tried");
    }

    /// A folder of the tests, made fresh.
    fn temp_root(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("sharex-app-update-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("the folder is made");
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
        br#"[{"tag_name":"v0.3.0","html_url":"https://github.com/ShareX/ShareX-GPUI/releases/tag/v0.3.0","body":"notes","prerelease":false,"draft":false,"published_at":"2026-12-11T00:00:00Z"}]"#
            .to_vec()
    }

    /// The request of a check and of the download of the release it finds.
    fn request(base_url: String, release_base: String) -> CheckRequest {
        CheckRequest {
            base_url,
            release_base,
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

    /// A check, then the download of the release it found, with an explicit install mode, keyring and clock so the
    /// tests do not depend on the host.
    fn check_and_stage_with(request: &CheckRequest, mode: &InstallMode, keyring: &[ReleaseKey], now: DateTime<Utc>) -> Outcome {
        let status = check(&request.base_url, &request.job, &request.current, request.include_pre_release, request.timeout);
        let staged = match &status {
            UpdateStatus::Available(release) => stage_in_background_with(request, release, mode, keyring, now),
            _ => None,
        };
        Outcome { status, staged }
    }

    #[test]
    fn a_signed_release_is_staged_in_the_slot_that_is_not_running() {
        let (manifest, signature) = signed_manifest();
        let artifact = slot_archive();
        // The staging asks for the manifest, its signature and the artifact: the list of the releases is not
        // asked for here, the check has found the release already.
        let (base, server) = serve_bytes(vec![manifest, signature, artifact]);
        let root = temp_root("signed");
        let mode = InstallMode::AbSlot {
            root: root.clone(),
        };
        let keyring = test_keyring();
        let job = Job::default();
        let staging = Staging {
            base: &base,
            job: &job,
            tag: TEST_TAG,
            current: TEST_CURRENT,
            mode: &mode,
            keyring: &keyring,
            now: test_now(),
            channel: Channel::Stable,
            slot_root: Some(root.clone()),
        };
        let staged = stage_update(&staging).expect("the release is staged");
        assert_eq!(staged.action, StagedAction::RestartToSlot);
        assert!(staged.appimage.is_none());
        assert!(staged.bundle.is_none());

        // The program of the new version is in the slot that is not running, and the state says that it waits
        // to be tried.
        let store = SlotStore::new(root.clone());
        let state = store.load().expect("the state is read");
        let pending = state.pending.expect("the new slot waits to be tried");
        assert_eq!(pending.version, TEST_VERSION);
        let program_path = root
            .join(pending.slot.directory())
            .join(sharex_updater::sys::slot_executable_name());
        assert_eq!(std::fs::read(&program_path).expect("the program is there"), program());

        // The manifest, its signature and the artifact came from the release.
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 3);
        assert!(requests[0].contains(MANIFEST_FILE), "{}", requests[0]);
        assert!(requests[1].contains(SIGNATURE_FILE), "{}", requests[1]);
    }

    #[test]
    fn a_release_without_a_signature_is_not_staged_and_the_release_page_is_offered() {
        let (manifest, _) = signed_manifest();
        // The signature of the manifest is not there.
        let (base, server) = serve_parts(vec![Some(releases_json()), Some(manifest), None]);
        let mode = InstallMode::AbSlot {
            root: temp_root("missing-sig"),
        };
        let keyring = test_keyring();
        let outcome = check_and_stage_with(&request(base.clone(), base), &mode, &keyring, test_now());
        match outcome.status {
            UpdateStatus::Available(release) => assert_eq!(release.tag_name, TEST_TAG),
            other => panic!("{other:?}"),
        }
        assert!(outcome.staged.is_none(), "nothing may be staged");
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 3, "the artifact may not be asked for");
    }

    #[test]
    fn a_release_with_a_tampered_signature_is_not_staged_and_the_release_page_is_offered() {
        let (manifest, signature) = signed_manifest();
        // One byte of the signature is changed: the signature does not verify over the manifest any more.
        let mut tampered = signature;
        tampered[0] ^= 0xff;
        let (base, server) = serve_bytes(vec![releases_json(), manifest, tampered]);
        let mode = InstallMode::AbSlot {
            root: temp_root("tampered-sig"),
        };
        let keyring = test_keyring();
        let outcome = check_and_stage_with(&request(base.clone(), base), &mode, &keyring, test_now());
        match outcome.status {
            UpdateStatus::Available(release) => assert_eq!(release.tag_name, TEST_TAG),
            other => panic!("{other:?}"),
        }
        assert!(outcome.staged.is_none(), "nothing may be staged");
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 3, "the artifact may not be asked for");
    }

    #[test]
    fn a_release_with_an_unsigned_manifest_is_not_staged() {
        let (manifest, _) = signed_manifest();
        // The signature is over other bytes: the manifest was changed after it was signed.
        let other = test_signing_key().sign(b"something else").to_bytes().to_vec();
        let (base, server) = serve_bytes(vec![releases_json(), manifest, other]);
        let mode = InstallMode::AbSlot {
            root: temp_root("unsigned-manifest"),
        };
        let keyring = test_keyring();
        let outcome = check_and_stage_with(&request(base.clone(), base), &mode, &keyring, test_now());
        assert!(matches!(outcome.status, UpdateStatus::Available(_)));
        assert!(outcome.staged.is_none(), "nothing may be staged");
        server.join().unwrap();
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
        let (base, server) = serve_bytes(vec![releases_json()]);
        let request = request(base.clone(), base);
        match check(&request.base_url, &request.job, &request.current, request.include_pre_release, request.timeout) {
            UpdateStatus::Available(release) => assert_eq!(release.tag_name, TEST_TAG),
            other => panic!("{other:?}"),
        }
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 1, "only the releases may be asked for");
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
}
