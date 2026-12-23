//! Destination instances, premade & custom file types, multi-instance settings overlay,
//! and lossless migration from legacy ShareX `UploadersConfig.json` / `ApplicationConfig.json` / `HotkeysConfig.json`
//! (ShareX/ShareX#8868, R008 §3.1–§3.4, §3.7–§3.9).
//!
//! All data lives in `FileTypeRoutes.json` (sidecar to `UploadersConfig.json`), guaranteeing strict
//! backward compatibility with legacy C# Avalonia `UploadersConfig.json`.

use crate::config::{
    AmazonS3Settings, FlickrSettings, ImageShackOptions, ImgFishSettings, LambdaSettings, LobFileSettings,
    LocalhostAccount, PastebinSettings, PlikSettings, PomfUploader, PrivateBinSettings, PushbulletSettings,
    UploadersConfig,
};
use crate::custom::{CustomUploaderDestinationType, CustomUploaderItem};
use crate::oauth::secrets::{SecretError, SecretStore};
use crate::routes::{FileTypeRouteTable, is_override_image_ext, is_override_text_ext, normalize_extension};
pub use crate::instance_secrets::{
    apply_instance_to_config_with_secrets, extract_instance_secrets, instance_secret_key, load_instance_secrets,
    oauth_keys_for, save_instance_secrets, snapshot_with_secrets_from_config, store_settings_secrets,
    try_apply_instance_to_config_with_secrets, has_inline_secrets, seal_instance, SEALED_MARKER,
};
pub use crate::instance_validate::{validate_target_config, validate_uploader_config};
use crate::UploaderService;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sharex_core::settings::{ApplicationConfig, HotkeysConfig, TaskRouteOverride, TaskSettings};
use std::collections::BTreeSet;
use std::path::Path;

/// Premade file type categories (ShareX#8868 §2, R008 §3.2). Non-overlapping; `OtherFiles` always sorts last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum PremadeFileType {
    Images,
    Videos,
    Audio,
    Text,
    Documents,
    Archives,
    OtherFiles,
}

/// The premade Images list the run-time routing follows (`FileHelpers.ImageFileExtensions` of ShareX 22.4.0, which is
/// also the default of `AdvancedSettings.ImageExtensions`). Migration compares the user's saved list with it.
pub const PREMADE_IMAGE_EXTENSIONS: &[&str] = sharex_core::files::IMAGE_EXTENSIONS;
/// The premade Text list (`FileHelpers.TextFileExtensions` of ShareX 22.4.0, the default of
/// `AdvancedSettings.TextExtensions`).
pub const PREMADE_TEXT_EXTENSIONS: &[&str] = sharex_core::files::TEXT_EXTENSIONS;

/// Video extensions (note R008 §8 Q2: `ogv` is here, `ogg` is in Audio so premade types never overlap).
pub const PREMADE_VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "webm", "mkv", "avi", "vob", "ogv", "mov", "qt", "wmv", "m4p", "m4v", "mpg", "mp2", "mpeg", "mpe", "mpv",
    "m2v", "flv", "f4v", "gifv",
];

pub const PREMADE_AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "wav", "flac", "ogg", "oga", "opus", "aac", "m4a", "wma", "aiff", "mid", "midi",
];

pub const PREMADE_DOCUMENT_EXTENSIONS: &[&str] = &[
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp", "rtf", "epub",
];

pub const PREMADE_ARCHIVE_EXTENSIONS: &[&str] = &[
    "zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "xz", "zst", "tar.gz", "tar.xz", "tar.bz2", "tar.zst", "iso", "dmg",
];

impl PremadeFileType {
    pub const ALL: [Self; 7] = [
        Self::Images,
        Self::Videos,
        Self::Audio,
        Self::Text,
        Self::Documents,
        Self::Archives,
        Self::OtherFiles,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Images => "Images",
            Self::Videos => "Videos",
            Self::Audio => "Audio",
            Self::Text => "Text",
            Self::Documents => "Documents",
            Self::Archives => "Archives",
            Self::OtherFiles => "Other files",
        }
    }

    pub fn key_name(self) -> &'static str {
        match self {
            Self::Images => "Images",
            Self::Videos => "Videos",
            Self::Audio => "Audio",
            Self::Text => "Text",
            Self::Documents => "Documents",
            Self::Archives => "Archives",
            Self::OtherFiles => "OtherFiles",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let norm: String = raw.trim().chars().filter(|c| !c.is_whitespace() && *c != '_' && *c != '-').collect();
        match norm.to_ascii_lowercase().as_str() {
            "image" | "images" => Some(Self::Images),
            "video" | "videos" => Some(Self::Videos),
            "audio" => Some(Self::Audio),
            "text" => Some(Self::Text),
            "document" | "documents" => Some(Self::Documents),
            "archive" | "archives" => Some(Self::Archives),
            "other" | "otherfile" | "otherfiles" | "default" => Some(Self::OtherFiles),
            _ => None,
        }
    }

    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Images => PREMADE_IMAGE_EXTENSIONS,
            Self::Videos => PREMADE_VIDEO_EXTENSIONS,
            Self::Audio => PREMADE_AUDIO_EXTENSIONS,
            Self::Text => PREMADE_TEXT_EXTENSIONS,
            Self::Documents => PREMADE_DOCUMENT_EXTENSIONS,
            Self::Archives => PREMADE_ARCHIVE_EXTENSIONS,
            Self::OtherFiles => &[],
        }
    }

    /// Maps a normalized (or raw) file extension to its premade file type (`OtherFiles` if unknown).
    pub fn from_extension(ext: &str) -> Self {
        let Some(norm) = normalize_extension(ext) else {
            return Self::OtherFiles;
        };
        for kind in [Self::Images, Self::Videos, Self::Audio, Self::Text, Self::Documents, Self::Archives] {
            if kind.extensions().iter().any(|e| e.eq_ignore_ascii_case(&norm)) {
                return kind;
            }
        }
        // Check last segment for multi-part extensions like `notes.bak.txt` -> `txt`.
        // ShareX keeps `tar.<ext>` whole (`FileHelpers.GetFileNameExtension`), so `archive.tar.txt` is not text.
        if let Some((head, last)) = norm.rsplit_once('.')
            && !head.eq_ignore_ascii_case("tar")
        {
            for kind in [Self::Images, Self::Videos, Self::Audio, Self::Text, Self::Documents, Self::Archives] {
                if kind.extensions().iter().any(|e| e.eq_ignore_ascii_case(last)) {
                    return kind;
                }
            }
        }
        Self::OtherFiles
    }
}

/// The premade type an extension's *uploader compatibility* follows: the premade lists first, then the extra image
/// and text formats an Image or Text uploader can take (`svg`, `md`, ...), so a custom type such as
/// `"Markdown" = md` can still be routed to a Text uploader although `md` is not in a premade list.
pub fn extension_compatibility_kind(ext: &str) -> PremadeFileType {
    let kind = PremadeFileType::from_extension(ext);
    if kind != PremadeFileType::OtherFiles {
        return kind;
    }
    let Some(norm) = normalize_extension(ext) else { return kind };
    let last = norm.rsplit('.').next().unwrap_or(&norm);
    // `tar.<ext>` stays whole, as in `from_extension`.
    if norm.split_once('.').is_some_and(|(head, _)| head == "tar") {
        kind
    } else if is_override_image_ext(last) {
        PremadeFileType::Images
    } else if is_override_text_ext(last) {
        PremadeFileType::Text
    } else {
        kind
    }
}

/// Identifies a premade or user-defined custom file type in routes and task overrides.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "Kind", content = "Value")]
pub enum FileTypeRef {
    Premade(PremadeFileType),
    Custom(String),
}

impl FileTypeRef {
    pub fn to_key(&self) -> String {
        match self {
            Self::Premade(p) => format!("Premade:{}", p.key_name()),
            Self::Custom(id) => format!("Custom:{id}"),
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        if let Some(rest) = key.strip_prefix("Premade:") {
            PremadeFileType::parse(rest).map(Self::Premade)
        } else if let Some(rest) = key.strip_prefix("Custom:") {
            (!rest.is_empty()).then(|| Self::Custom(rest.to_string()))
        } else {
            PremadeFileType::parse(key).map(Self::Premade)
        }
    }
}

/// User-defined file type grouping one or more extensions (e.g. `"PNG" = ["png"]`, `"JPG" = ["jpg", "jpeg"]`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct CustomFileType {
    pub id: String,
    pub name: String,
    pub extensions: Vec<String>,
}

impl CustomFileType {
    /// Returns the deduplicated set of premade types that this custom type's extensions fall into (R008 §3.2).
    pub fn kind(&self) -> Vec<PremadeFileType> {
        let mut set = BTreeSet::new();
        for ext in &self.extensions {
            set.insert(extension_compatibility_kind(ext));
        }
        if set.is_empty() {
            set.insert(PremadeFileType::OtherFiles);
        }
        set.into_iter().collect()
    }
}

/// A named, independently configurable destination instance (ShareX#8868 §1, R008 §3.1).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct DestinationInstance {
    /// Stable UUID v4, created once and never changed.
    pub id: String,
    /// User-visible unique name, e.g. `"S3 Media"`, `"S3 Backups"`, `"R2 Videos"`.
    pub name: String,
    /// Stable uploader type ID (`"AmazonS3"`, `"BackblazeB2"`, `"Dropbox"`, `"Imgur"`, `"Gist"`, `"CustomUploader"`, etc.).
    pub uploader: String,
    /// Independent per-instance settings JSON (e.g. `AmazonS3Settings`, `CustomUploaderItem`, etc.).
    #[serde(default)]
    pub settings: Value,
    /// Premade file types this instance can accept (may be narrowed by the user, never widened past uploader max).
    #[serde(default)]
    pub accepts: Vec<PremadeFileType>,
    /// Optional secret key in [`SecretStore`] holding this instance's credentials (R008 §3.9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_ref: Option<String>,
}

/// Maps one premade or custom file type to one destination instance (ShareX#8868 §3, R008 §3.3).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct DestinationRoute {
    pub file_type: FileTypeRef,
    pub instance_id: String,
}

/// Maximum premade file types an uploader type can accept (R008 §3.1).
pub fn max_accepts_for_uploader(uploader: &str, settings: &Value) -> Vec<PremadeFileType> {
    if uploader.eq_ignore_ascii_case("CustomUploader") {
        let dest = serde_json::from_value::<CustomUploaderItem>(settings.clone())
            .map(|c| c.destination_type)
            .unwrap_or(CustomUploaderDestinationType::FileUploader);
        if dest.is_empty() || dest.contains(CustomUploaderDestinationType::FileUploader) {
            return PremadeFileType::ALL.to_vec();
        }
        let mut out = BTreeSet::new();
        if dest.contains(CustomUploaderDestinationType::ImageUploader) {
            out.insert(PremadeFileType::Images);
        }
        if dest.contains(CustomUploaderDestinationType::TextUploader) {
            out.insert(PremadeFileType::Text);
        }
        if out.is_empty() {
            return PremadeFileType::ALL.to_vec();
        }
        return out.into_iter().collect();
    }

    match UploaderService::from_identifier(uploader) {
        Some(UploaderService::Image(_)) => vec![PremadeFileType::Images],
        Some(UploaderService::Text(_)) => vec![PremadeFileType::Text],
        Some(UploaderService::File(_)) | None => PremadeFileType::ALL.to_vec(),
    }
}

/// Validates that `requested` does not widen `accepts` beyond what `uploader` supports.
pub fn validate_accepts(uploader: &str, settings: &Value, requested: &[PremadeFileType]) -> Result<Vec<PremadeFileType>, String> {
    let max: BTreeSet<PremadeFileType> = max_accepts_for_uploader(uploader, settings).into_iter().collect();
    let mut normalized = BTreeSet::new();
    for &ft in requested {
        if !max.contains(&ft) {
            return Err(format!(
                "Uploader '{uploader}' does not support '{}' and cannot widen its accepted file types.",
                ft.display_name()
            ));
        }
        normalized.insert(ft);
    }
    if normalized.is_empty() {
        return Err("An instance must accept at least one file type.".into());
    }
    Ok(normalized.into_iter().collect())
}

/// Returns `true` if `instance` accepts every premade file type required by `file_type`.
pub fn instance_compatible_with(
    instance: &DestinationInstance,
    file_type: &FileTypeRef,
    custom_types: &[CustomFileType],
) -> Result<(), String> {
    let required: Vec<PremadeFileType> = match file_type {
        FileTypeRef::Premade(p) => vec![*p],
        FileTypeRef::Custom(id) => custom_types
            .iter()
            .find(|c| c.id == *id || c.name.eq_ignore_ascii_case(id))
            .map(CustomFileType::kind)
            .ok_or_else(|| format!("Unknown custom file type '{id}'."))?,
    };
    for req in required {
        if !instance.accepts.contains(&req) {
            return Err(format!(
                "Instance '{}' ({}) does not accept '{}' files.",
                instance.name,
                instance.uploader,
                req.display_name()
            ));
        }
    }
    Ok(())
}

/// Clones `base` and applies `instance.settings` onto it so multiple instances of the same uploader
/// (e.g. `"S3 Media"`, `"S3 Backups"`, `"R2 Videos"`, or multiple custom uploaders) run independently.
/// Credentials kept in a [`SecretStore`] are not hydrated here; see [`apply_instance_to_config_with_secrets`].
pub fn apply_instance_to_config(base: &UploadersConfig, instance: &DestinationInstance) -> (UploadersConfig, Option<usize>) {
    apply_instance_to_config_with_secrets(base, instance, None)
}

pub(crate) fn apply_instance_settings(base: &UploadersConfig, instance: &DestinationInstance) -> (UploadersConfig, Option<usize>) {
    let mut cfg = base.clone();
    if instance.uploader.eq_ignore_ascii_case("CustomUploader") {
        if let Ok(item) = serde_json::from_value::<CustomUploaderItem>(instance.settings.clone()) {
            let idx = cfg.custom_uploaders_list.len();
            cfg.custom_uploaders_list.push(item);
            return (cfg, Some(idx));
        }
        return (cfg, None);
    }

    if instance.uploader.eq_ignore_ascii_case("AmazonS3") {
        if let Ok(s3) = serde_json::from_value::<AmazonS3Settings>(instance.settings.clone()) {
            cfg.amazon_s3_settings = s3;
        }
        return (cfg, None);
    }
    if instance.uploader.eq_ignore_ascii_case("Lambda") {
        if let Ok(lam) = serde_json::from_value::<LambdaSettings>(instance.settings.clone()) {
            cfg.lambda_settings = lam;
        }
        return (cfg, None);
    }
    if instance.uploader.eq_ignore_ascii_case("Pomf") {
        if let Ok(pomf) = serde_json::from_value::<PomfUploader>(instance.settings.clone()) {
            cfg.pomf_uploader = pomf;
        }
        return (cfg, None);
    }
    if instance.uploader.eq_ignore_ascii_case("Pastebin") {
        if let Ok(pb) = serde_json::from_value::<PastebinSettings>(instance.settings.clone()) {
            cfg.pastebin_settings = pb;
        }
        return (cfg, None);
    }
    if instance.uploader.eq_ignore_ascii_case("PrivateBin") {
        if let Ok(pbin) = serde_json::from_value::<PrivateBinSettings>(instance.settings.clone()) {
            cfg.private_bin_settings = pbin;
        }
        return (cfg, None);
    }
    if instance.uploader.eq_ignore_ascii_case("ImageShack") {
        if let Ok(opts) = serde_json::from_value::<ImageShackOptions>(instance.settings.clone()) {
            cfg.image_shack_settings = opts;
        }
        return (cfg, None);
    }
    if instance.uploader.eq_ignore_ascii_case("Flickr") {
        if let Ok(settings) = serde_json::from_value::<FlickrSettings>(instance.settings.clone()) {
            cfg.flickr_settings = settings;
        }
        return (cfg, None);
    }
    if instance.uploader.eq_ignore_ascii_case("ImgFish") {
        if let Ok(settings) = serde_json::from_value::<ImgFishSettings>(instance.settings.clone()) {
            cfg.img_fish_settings = settings;
        }
        return (cfg, None);
    }
    if instance.uploader.eq_ignore_ascii_case("Lithiio") {
        if let Ok(settings) = serde_json::from_value::<LobFileSettings>(instance.settings.clone()) {
            cfg.lithiio_settings = settings;
        }
        return (cfg, None);
    }
    if instance.uploader.eq_ignore_ascii_case("Plik") {
        if let Ok(settings) = serde_json::from_value::<PlikSettings>(instance.settings.clone()) {
            cfg.plik_settings = settings;
        }
        return (cfg, None);
    }
    if instance.uploader.eq_ignore_ascii_case("Pushbullet") {
        if let Ok(settings) = serde_json::from_value::<PushbulletSettings>(instance.settings.clone()) {
            cfg.pushbullet_settings = settings;
        }
        return (cfg, None);
    }
    if instance.uploader.eq_ignore_ascii_case("FTP") {
        // The instance's own account and nothing else: never the legacy list (its accounts hold their own passwords).
        cfg.ftp_account_list = crate::remote::instance_account(&instance.settings).into_iter().collect();
        cfg.ftp_selected_image = 0;
        cfg.ftp_selected_text = 0;
        cfg.ftp_selected_file = 0;
        return (cfg, None);
    }
    if instance.uploader.eq_ignore_ascii_case("SharedFolder") {
        if let Ok(acct) = serde_json::from_value::<LocalhostAccount>(instance.settings.clone()) {
            let idx = cfg.localhost_account_list.len() as i32;
            cfg.localhost_account_list.push(acct);
            cfg.localhost_selected_images = idx;
            cfg.localhost_selected_text = idx;
            cfg.localhost_selected_files = idx;
        }
        return (cfg, None);
    }

    // For flat-field uploaders (B2, Azure, OwnCloud, Seafile, Immich, Dropbox, Imgur, Gist, Hastebin),
    // merge any PascalCase settings keys from `instance.settings` onto the serialized config object.
    if let Value::Object(patch) = &instance.settings
        && !patch.is_empty()
        && let Ok(Value::Object(mut base_map)) = serde_json::to_value(&cfg)
    {
        for (k, v) in patch {
            base_map.insert(k.clone(), v.clone());
        }
        if let Ok(mut merged) = serde_json::from_value::<UploadersConfig>(Value::Object(base_map)) {
            // OAuth accounts (their secrets never serialize) are restored by the caller. The task's text format
            // never serializes either: keep the one this upload was given.
            merged.task_text_format = std::mem::take(&mut cfg.task_text_format);
            // Nor does what uploads share so that each refresh token is used only once.
            merged.refresh_coordinator = cfg.refresh_coordinator.clone();
            cfg = merged;
        }
    }
    (cfg, None)
}

/// Checks that `settings` deserialize into what the upload path ([`apply_instance_settings`]) reads for `uploader`:
/// the uploader's own settings type for the ones that have one, otherwise a flat merge into [`UploadersConfig`].
/// The upload path silently ignores settings that do not fit; Apply uses this to refuse them instead. The error
/// names the offending members only, never a value (serde's own messages echo the input).
pub fn validate_instance_settings(uploader: &str, settings: &Value) -> Result<(), String> {
    fn check<T: Default + Serialize + serde::de::DeserializeOwned>(settings: &Value) -> Result<(), String> {
        if serde_json::from_value::<T>(settings.clone()).is_ok() {
            return Ok(());
        }
        // Find the members that fail on their own, on top of the defaults.
        let mut bad = Vec::new();
        if let (Value::Object(patch), Ok(Value::Object(base))) = (settings, serde_json::to_value(T::default())) {
            for (k, v) in patch {
                let mut one = base.clone();
                one.insert(k.clone(), v.clone());
                if serde_json::from_value::<T>(Value::Object(one)).is_err() {
                    bad.push(k.as_str());
                }
            }
        }
        if bad.is_empty() {
            Err("The settings do not match what this uploader expects.".to_string())
        } else {
            Err(format!("Invalid value for: {}.", bad.join(", ")))
        }
    }

    if !settings.is_object() {
        return Err("Instance settings must be a JSON object.".to_string());
    }
    let is = |name: &str| uploader.eq_ignore_ascii_case(name);
    if is("CustomUploader") {
        check::<CustomUploaderItem>(settings)
    } else if is("AmazonS3") {
        check::<AmazonS3Settings>(settings)
    } else if is("Lambda") {
        check::<LambdaSettings>(settings)
    } else if is("Pomf") {
        check::<PomfUploader>(settings)
    } else if is("Pastebin") {
        check::<PastebinSettings>(settings)
    } else if is("PrivateBin") {
        check::<PrivateBinSettings>(settings)
    } else if is("ImageShack") {
        check::<ImageShackOptions>(settings)
    } else if is("Flickr") {
        check::<FlickrSettings>(settings)
    } else if is("ImgFish") {
        check::<ImgFishSettings>(settings)
    } else if is("Lithiio") {
        check::<LobFileSettings>(settings)
    } else if is("Plik") {
        check::<PlikSettings>(settings)
    } else if is("Pushbullet") {
        check::<PushbulletSettings>(settings)
    } else if is("SharedFolder") {
        check::<LocalhostAccount>(settings)
    } else if is("FTP") {
        // Exactly one account in `FTPAccountList`, and it must be a valid account object.
        match settings.get("FTPAccountList") {
            Some(Value::Array(a)) if a.len() == 1 && serde_json::from_value::<crate::ftp::FtpAccount>(a[0].clone()).is_ok() => Ok(()),
            _ => Err("Invalid value for: FTPAccountList (it must hold exactly one account).".to_string()),
        }
    } else {
        check::<UploadersConfig>(settings)
    }
}

/// Extracts the current legacy settings snapshot for a built-in uploader from `UploadersConfig`, with every
/// credential inline. Use [`snapshot_with_secrets_from_config`] to keep credentials out of the snapshot.
pub fn snapshot_settings_from_config(uploader: &str, config: &UploadersConfig) -> Value {
    let mut value = snapshot_core(uploader, config);
    // The OAuth accounts (without their secrets) and signed-in user infos the uploader uses.
    if let Value::Object(map) = &mut value {
        for key in oauth_keys_for(uploader) {
            let v = match *key {
                "ImgurOAuth2Info" => serde_json::to_value(&config.imgur_oauth2_info),
                "GistOAuth2Info" => serde_json::to_value(&config.gist_oauth2_info),
                "DropboxOAuth2Info" => serde_json::to_value(&config.dropbox_oauth2_info),
                "OneDriveV2OAuth2Info" => serde_json::to_value(&config.onedrive_v2_oauth2_info),
                "GoogleDriveOAuth2Info" => serde_json::to_value(&config.google_drive_oauth2_info),
                "BoxOAuth2Info" => serde_json::to_value(&config.box_oauth2_info),
                "YouTubeOAuth2Info" => serde_json::to_value(&config.youtube_oauth2_info),
                "GoogleCloudStorageOAuth2Info" => serde_json::to_value(&config.google_cloud_storage_oauth2_info),
                "FlickrOAuthInfo" => serde_json::to_value(&config.flickr_oauth_info),
                _ => continue,
            };
            if let Ok(v) = v {
                map.insert((*key).to_string(), v);
            }
        }
        let user_info = match uploader {
            "GoogleDrive" => Some(("GoogleDriveUserInfo", serde_json::to_value(&config.google_drive_user_info))),
            "YouTube" => Some(("YouTubeUserInfo", serde_json::to_value(&config.youtube_user_info))),
            "GoogleCloudStorage" => Some(("GoogleCloudStorageUserInfo", serde_json::to_value(&config.google_cloud_storage_user_info))),
            _ => None,
        };
        if let Some((key, Ok(v))) = user_info {
            map.insert(key.to_string(), v);
        }
    }
    value
}

fn snapshot_core(uploader: &str, config: &UploadersConfig) -> Value {
    match uploader {
        "OneDrive" => serde_json::json!({
            "OneDriveV2SelectedFolder": config.onedrive_v2_selected_folder,
            "OneDriveAutoCreateShareableLink": config.onedrive_auto_create_shareable_link,
            "OneDriveUseDirectLink": config.onedrive_use_direct_link,
        }),
        "Box" => serde_json::json!({
            "BoxSelectedFolder": config.box_selected_folder,
            "BoxShare": config.box_share,
            "BoxShareAccessLevel": config.box_share_access_level,
        }),
        "YouTube" => serde_json::json!({
            "YouTubePrivacyType": config.youtube_privacy_type,
            "YouTubeUseShortenedLink": config.youtube_use_shortened_link,
            "YouTubeShowDialog": config.youtube_show_dialog,
        }),
        _ => snapshot_legacy(uploader, config),
    }
}

fn snapshot_legacy(uploader: &str, config: &UploadersConfig) -> Value {
    match uploader {
        "AmazonS3" => serde_json::to_value(&config.amazon_s3_settings).unwrap_or(Value::Object(Map::new())),
        "Lambda" => serde_json::to_value(&config.lambda_settings).unwrap_or(Value::Object(Map::new())),
        "Pomf" => serde_json::to_value(&config.pomf_uploader).unwrap_or(Value::Object(Map::new())),
        "BackblazeB2" => serde_json::json!({
            "B2ApplicationKeyId": config.b2_application_key_id,
            "B2ApplicationKey": config.b2_application_key,
            "B2BucketName": config.b2_bucket_name,
            "B2UploadPath": config.b2_upload_path,
            "B2UseCustomUrl": config.b2_use_custom_url,
            "B2CustomUrl": config.b2_custom_url,
        }),
        "AzureStorage" => serde_json::json!({
            "AzureStorageAccountName": config.azure_storage_account_name,
            "AzureStorageAccountAccessKey": config.azure_storage_account_access_key,
            "AzureStorageContainer": config.azure_storage_container,
            "AzureStorageEnvironment": config.azure_storage_environment,
            "AzureStorageCustomDomain": config.azure_storage_custom_domain,
            "AzureStorageUploadPath": config.azure_storage_upload_path,
            "AzureStorageCacheControl": config.azure_storage_cache_control,
        }),
        "OwnCloud" => serde_json::json!({
            "OwnCloudHost": config.own_cloud_host,
            "OwnCloudUsername": config.own_cloud_username,
            "OwnCloudPassword": config.own_cloud_password,
            "OwnCloudPath": config.own_cloud_path,
            "OwnCloudExpiryTime": config.own_cloud_expiry_time,
            "OwnCloudCreateShare": config.own_cloud_create_share,
            "OwnCloudDirectLink": config.own_cloud_direct_link,
            "OwnCloud81Compatibility": config.own_cloud_81_compatibility,
            "OwnCloudUsePreviewLinks": config.own_cloud_use_preview_links,
            "OwnCloudAppendFileNameToURL": config.own_cloud_append_file_name_to_url,
            "OwnCloudAutoExpire": config.own_cloud_auto_expire,
        }),
        "Seafile" => serde_json::json!({
            "SeafileAPIURL": config.seafile_api_url,
            "SeafileAuthToken": config.seafile_auth_token,
            "SeafileRepoID": config.seafile_repo_id,
            "SeafilePath": config.seafile_path,
            "SeafileIsLibraryEncrypted": config.seafile_is_library_encrypted,
            "SeafileEncryptedLibraryPassword": config.seafile_encrypted_library_password,
            "SeafileCreateShareableURL": config.seafile_create_shareable_url,
            "SeafileCreateShareableURLRaw": config.seafile_create_shareable_url_raw,
            "SeafileShareDaysToExpire": config.seafile_share_days_to_expire,
            "SeafileSharePassword": config.seafile_share_password,
        }),
        "Immich" => serde_json::json!({
            "ImmichURL": config.immich_url,
            "ImmichAPIKey": config.immich_api_key,
            "ImmichAutoCreateShareableLink": config.immich_auto_create_shareable_link,
            "ImmichShowMetadata": config.immich_show_metadata,
        }),
        "Dropbox" => serde_json::json!({
            "DropboxUploadPath": config.dropbox_upload_path,
            "DropboxAutoCreateShareableLink": config.dropbox_auto_create_shareable_link,
            "DropboxUseDirectLink": config.dropbox_use_direct_link,
        }),
        "GoogleDrive" => serde_json::json!({
            "GoogleDriveIsPublic": config.google_drive_is_public,
            "GoogleDriveDirectLink": config.google_drive_direct_link,
            "GoogleDriveUseFolder": config.google_drive_use_folder,
            "GoogleDriveFolderID": config.google_drive_folder_id,
            "GoogleDriveSelectedDrive": config.google_drive_selected_drive,
        }),
        "GoogleCloudStorage" => serde_json::json!({
            "GoogleCloudStorageBucket": config.google_cloud_storage_bucket,
            "GoogleCloudStorageDomain": config.google_cloud_storage_domain,
            "GoogleCloudStorageObjectPrefix": config.google_cloud_storage_object_prefix,
            "GoogleCloudStorageRemoveExtensionImage": config.google_cloud_storage_remove_extension_image,
            "GoogleCloudStorageRemoveExtensionVideo": config.google_cloud_storage_remove_extension_video,
            "GoogleCloudStorageRemoveExtensionText": config.google_cloud_storage_remove_extension_text,
            "GoogleCloudStorageSetPublicACL": config.google_cloud_storage_set_public_acl,
        }),
        "Imgur" => serde_json::json!({
            "ImgurAccountType": config.imgur_account_type,
            "ImgurDirectLink": config.imgur_direct_link,
            "ImgurThumbnailType": config.imgur_thumbnail_type,
            "ImgurUseGIFV": config.imgur_use_gifv,
            "ImgurUploadSelectedAlbum": config.imgur_upload_selected_album,
            "ImgurSelectedAlbum": config.imgur_selected_album,
        }),
        "ImageShack" => serde_json::to_value(&config.image_shack_settings).unwrap_or(Value::Object(Map::new())),
        "Flickr" => serde_json::to_value(&config.flickr_settings).unwrap_or(Value::Object(Map::new())),
        "Chevereto" => serde_json::json!({
            "CheveretoUploader": config.chevereto_uploader,
            "CheveretoDirectURL": config.chevereto_direct_url,
        }),
        "Vgyme" => serde_json::json!({
            "VgymeUserKey": config.vgyme_user_key,
        }),
        "Gist" => serde_json::json!({
            "GistPublishPublic": config.gist_publish_public,
            "GistRawURL": config.gist_raw_url,
            "GistCustomURL": config.gist_custom_url,
        }),
        "Hastebin" => serde_json::json!({
            "HastebinCustomDomain": config.hastebin_custom_domain,
            "HastebinSyntaxHighlighting": config.hastebin_syntax_highlighting,
            "HastebinUseFileExtension": config.hastebin_use_file_extension,
        }),
        "Pastebin" => serde_json::to_value(&config.pastebin_settings).unwrap_or(Value::Object(Map::new())),
        "Paste_ee" => serde_json::json!({
            "Paste_eeUserKey": config.paste_ee_user_key,
            "Paste_eeEncryptPaste": config.paste_ee_encrypt_paste,
        }),
        "Upaste" => serde_json::json!({
            "UpasteUserKey": config.upaste_user_key,
            "UpasteIsPublic": config.upaste_is_public,
        }),
        "OneTimeSecret" => serde_json::json!({
            "OneTimeSecretAPIUsername": config.one_time_secret_api_username,
            "OneTimeSecretAPIKey": config.one_time_secret_api_key,
        }),
        "Pastie" => serde_json::json!({
            "PastieIsPublic": config.pastie_is_public,
        }),
        "PrivateBin" => serde_json::to_value(&config.private_bin_settings).unwrap_or(Value::Object(Map::new())),
        "Puush" => serde_json::json!({
            "PuushAPIKey": config.puush_api_key,
        }),
        "Mega" => serde_json::json!({
            "MegaEmail": config.mega_email,
            "MegaSessionID": config.mega_session_id,
            "MegaMasterKey": config.mega_master_key,
            "MegaSelectedFolder": config.mega_selected_folder,
        }),
        "MediaFire" => serde_json::json!({
            "MediaFireUsername": config.media_fire_username,
            "MediaFirePassword": config.media_fire_password,
            "MediaFirePath": config.media_fire_path,
            "MediaFireUseLongLink": config.media_fire_use_long_link,
        }),
        "SendSpace" => serde_json::json!({
            "SendSpaceAccountType": config.send_space_account_type,
            "SendSpaceUsername": config.send_space_username,
            "SendSpacePassword": config.send_space_password,
        }),
        "ImgFish" => serde_json::to_value(&config.img_fish_settings).unwrap_or(Value::Object(Map::new())),
        "Streamable" => serde_json::json!({
            "StreamableUsername": config.streamable_username,
            "StreamablePassword": config.streamable_password,
            "StreamableUseDirectURL": config.streamable_use_direct_url,
        }),
        "Sul" => serde_json::json!({
            "SulAPIKey": config.sul_api_key,
        }),
        // The account a new FTP instance starts from: the one chosen for files, else a new account.
        "FTP" => crate::remote::instance_settings(&crate::remote::selected_account(config).cloned().unwrap_or_default()),
        "Lithiio" => serde_json::to_value(&config.lithiio_settings).unwrap_or(Value::Object(Map::new())),
        "Plik" => serde_json::to_value(&config.plik_settings).unwrap_or(Value::Object(Map::new())),
        "Pushbullet" => serde_json::to_value(&config.pushbullet_settings).unwrap_or(Value::Object(Map::new())),
        "Email" => serde_json::json!({
            "EmailSmtpServer": config.email_smtp_server,
            "EmailSmtpPort": config.email_smtp_port,
            "EmailFrom": config.email_from,
            "EmailPassword": config.email_password,
            "EmailRememberLastTo": config.email_remember_last_to,
            "EmailLastTo": config.email_last_to,
            "EmailDefaultSubject": config.email_default_subject,
            "EmailDefaultBody": config.email_default_body,
            "EmailAutomaticSend": config.email_automatic_send,
            "EmailAutomaticSendTo": config.email_automatic_send_to,
        }),
        "Localhostr" => serde_json::json!({
            "LocalhostrEmail": config.localhostr_email,
            "LocalhostrPassword": config.localhostr_password,
            "LocalhostrDirectURL": config.localhostr_direct_url,
        }),
        _ => Value::Object(Map::new()),
    }
}

/// Structured report produced by [`migrate_from_legacy`] (ShareX#8868 §9, R008 §3.7).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MigrationReport {
    pub created_instances: Vec<String>,
    pub created_routes: Vec<String>,
    pub hotkey_overrides: Vec<String>,
    pub unmapped: Vec<String>,
}

impl MigrationReport {
    pub fn format_summary(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("Instances created ({}):\n", self.created_instances.len()));
        for i in &self.created_instances {
            out.push_str(&format!("  - {i}\n"));
        }
        out.push_str(&format!("Routes created ({}):\n", self.created_routes.len()));
        for r in &self.created_routes {
            out.push_str(&format!("  - {r}\n"));
        }
        if !self.hotkey_overrides.is_empty() {
            out.push_str(&format!("Hotkey route overrides ({}):\n", self.hotkey_overrides.len()));
            for h in &self.hotkey_overrides {
                out.push_str(&format!("  - {h}\n"));
            }
        }
        if !self.unmapped.is_empty() {
            out.push_str(&format!("Needs attention ({}):\n", self.unmapped.len()));
            for u in &self.unmapped {
                out.push_str(&format!("  ! {u}\n"));
            }
        }
        out
    }
}

/// Output of migrating legacy ShareX settings into destination instances and routes.
#[derive(Clone, Debug)]
pub struct MigrationResult {
    pub table: FileTypeRouteTable,
    pub hotkey_route_overrides: Vec<(usize, Vec<TaskRouteOverride>)>,
    pub report: MigrationReport,
}

/// Migrates legacy ShareX / Avalonia settings (`ApplicationConfig`, `HotkeysConfig`, `UploadersConfig`)
/// into destination instances and routes (ShareX#8868 §9, R008 §3.7) without modifying `UploadersConfig.json`.
///
/// ShareX decides Image, Text or File from the user's saved `AdvancedSettings.ImageExtensions` and `TextExtensions`
/// (`TaskHelpers.FindDataType`), not from a list tied to a version. Run-time routing of a premade type follows the
/// 22.4.0 lists, so every extension the saved lists send somewhere else gets a custom file type, with its own route to
/// that destination (and a `tar.<ext>` entry in the Other files type, as ShareX keeps `tar.<ext>` whole). A saved list
/// that is missing counts as the premade list; an explicit empty list stays empty, as in C#. This function only builds the
/// result and changes nothing; [`install_migrated_table`] and [`apply_hotkey_overrides`] write it, and the former refuses
/// a table that already holds instances or routes.
///
/// Guarantees:
/// - Existing configurations route every image, text, and file upload identically to before.
/// - No `Videos` route is created, so videos continue going to `Other files`.
/// - List indexes (`Custom*Selected`, `LocalhostSelected*`) are turned into stable instance UUIDs once.
/// - Out-of-bounds indexes or unknown destinations fall back to `Other files` and are explicitly listed in `report.unmapped`.
///   That list ("Needs attention") also holds hotkey override notes (shortener, sharing service, screenshots folder) that are not destination routes.
pub fn migrate_from_legacy(
    app: &ApplicationConfig,
    hotkeys: &HotkeysConfig,
    uploaders: &UploadersConfig,
) -> MigrationResult {
    migrate_from_legacy_with_secrets(app, hotkeys, uploaders, None)
}

/// Fails when `table` already holds instances or routes. Check it before running a migration that moves credentials
/// into the secret store, so a refused apply leaves no orphaned secrets.
pub fn check_table_is_unmigrated(table: &FileTypeRouteTable) -> Result<(), String> {
    if !table.instances.is_empty() || !table.routes.is_empty() {
        return Err("Destinations or routes already exist, so the migration was not applied. Remove them first to migrate again.".into());
    }
    Ok(())
}

/// Installs a migration's instances and routes into `table`. Instances and routes carry fresh ids on every run, so a
/// table that already holds any would end up with duplicates or lose what the user added: it is refused and left as it
/// was. The table's direct extension overrides and its custom file types are kept (a migrated type of the same id or
/// name wins).
pub fn install_migrated_table(table: &mut FileTypeRouteTable, migrated: &MigrationResult) -> Result<(), String> {
    check_table_is_unmigrated(table)?;
    let existing_overrides = std::mem::take(&mut table.file_type_overrides);
    let existing_custom_types = std::mem::take(&mut table.custom_file_types);
    *table = migrated.table.clone();
    table.file_type_overrides = existing_overrides;
    for ct in existing_custom_types {
        if !table.custom_file_types.iter().any(|c| c.id == ct.id || c.name.eq_ignore_ascii_case(&ct.name)) {
            table.custom_file_types.push(ct);
        }
    }
    Ok(())
}

/// Writes a migration's per-hotkey route overrides into the matching hotkeys (`hotkey_route_overrides` holds indexes
/// into `HotkeysConfig.hotkeys`, the same ones the report names). Only `route_overrides` of those hotkeys change: an
/// override for a file type the hotkey already has replaces it, any other entry stays, and applying twice gives the same
/// result. Returns how many hotkeys were changed.
pub fn apply_hotkey_overrides(hotkeys: &mut HotkeysConfig, migrated: &MigrationResult) -> usize {
    let mut changed = 0;
    for (idx, overrides) in &migrated.hotkey_route_overrides {
        let Some(hk) = hotkeys.hotkeys.get_mut(*idx) else { continue };
        let before = hk.task_settings.route_overrides.clone();
        for o in overrides {
            let list = &mut hk.task_settings.route_overrides;
            match list.iter_mut().find(|e| e.file_type.eq_ignore_ascii_case(&o.file_type)) {
                Some(existing) => *existing = o.clone(),
                None => list.push(o.clone()),
            }
        }
        if hk.task_settings.route_overrides != before {
            changed += 1;
        }
    }
    changed
}

impl MigrationResult {
    /// The secret-store keys this migration stored (one per instance whose credentials were sealed). A failed apply
    /// deletes them again.
    pub fn secret_refs(&self) -> Vec<String> {
        self.table.instances.iter().filter_map(|i| i.secret_ref.clone()).collect()
    }
}

/// Reads `HotkeysConfig.json` for a write: a missing file gives `HotkeysConfig::default()` (the default hotkeys, which
/// carry no overrides, so nothing is written back), but a file that exists and cannot be read or parsed is an error, so
/// defaults are never written over it.
pub fn read_hotkeys_strict(path: &Path) -> Result<HotkeysConfig, String> {
    if !path.exists() {
        return Ok(HotkeysConfig::default());
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    serde_json::from_str(sharex_core::settings::strip_bom(&text)).map_err(|e| format!("could not parse {}: {e}", path.display()))
}

/// Saved owner-only, as `AppState::save` saves this file (its task settings can hold API keys), and like every settings
/// save does: re-serialised (2-space pretty JSON, no BOM), the previous file copied to Backup.
/// Only `route_overrides` of the hotkeys differ from what was read.
fn save_hotkeys(path: &Path, backup: Option<&Path>, hotkeys: &HotkeysConfig) -> Result<(), String> {
    sharex_core::settings::save_private(hotkeys, path, backup).map_err(|e| format!("could not save {}: {e:#}", path.display()))
}

/// Applies a migration: the table into `store` and the hotkeys' route overrides into `hotkeys` (and
/// `HotkeysConfig.json` at `hotkeys_path`). Only `route_overrides` of hotkeys change, and the file is written only when
/// one did. The hotkeys file is written first, inside the table update, so a failure at either step puts the table, the
/// hotkeys file and the secrets the migration stored back as they were. `hotkeys` is updated only on success.
/// Refused in sandbox mode (nothing is written there). `hotkeys` is the caller's copy: the GUI's may be stale if
/// another process saved the file meanwhile, the CLI re-reads it. Returns how many hotkeys changed.
pub fn apply_migration(
    store: &crate::routes::RouteStore,
    sandbox: bool,
    hotkeys_path: &Path,
    backup: Option<&Path>,
    hotkeys: &mut HotkeysConfig,
    migrated: &MigrationResult,
    secrets: &dyn SecretStore,
) -> Result<usize, String> {
    let refs = migrated.secret_refs();
    let delete_secrets = || {
        for key in &refs {
            let _ = secrets.delete(key);
        }
    };
    if sandbox {
        // The migration may already have stored credentials: take them out again.
        delete_secrets();
        return Err("Sandbox mode does not save settings, so the migration was not applied.".into());
    }
    let mut updated = hotkeys.clone();
    let changed = apply_hotkey_overrides(&mut updated, migrated);
    let write_hotkeys = changed > 0;
    // The file as it is now, byte for byte (None: it does not exist), for a rollback that is not a re-serialisation.
    let original_bytes = if write_hotkeys { std::fs::read(hotkeys_path).ok() } else { None };
    let restore_failure = std::cell::RefCell::new(None::<String>);
    let result = store.update_or_undo(
        |table| {
            install_migrated_table(table, migrated)?;
            if write_hotkeys {
                save_hotkeys(hotkeys_path, backup, &updated)?;
            }
            Ok(())
        },
        || {
            delete_secrets();
            if write_hotkeys && let Err(e) = restore_file(hotkeys_path, original_bytes.as_deref()) {
                *restore_failure.borrow_mut() = Some(e);
            }
        },
    );
    if let Err(e) = result {
        // The undo does not run when the store cannot even be locked: delete the secrets again (idempotent).
        delete_secrets();
        return Err(match restore_failure.into_inner() {
            Some(r) => format!("{e}. The hotkeys file could not be put back as it was: {r}"),
            None => e,
        });
    }
    *hotkeys = updated;
    Ok(changed)
}

/// Puts a file back as the bytes it had (a temp file, then a rename), or removes it when it did not exist. The Backup
/// copy made by the first save is left alone, so the original survives.
fn restore_file(path: &Path, bytes: Option<&[u8]>) -> Result<(), String> {
    match bytes {
        Some(b) => {
            let temp = path.with_extension("json.restore");
            sharex_core::sys::write_owner_only(&temp, b).map_err(|e| e.to_string())?;
            std::fs::rename(&temp, path).map_err(|e| e.to_string())
        }
        None => match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        },
    }
}

/// What [`repair_hotkey_overrides`] did.
#[derive(Clone, Debug, Default)]
pub struct RepairOutcome {
    pub changed: usize,
    /// Overrides that could not be placed on an existing instance or custom file type, one line each.
    pub unmatched: Vec<String>,
    /// Overrides the hotkey already had, left as they were.
    pub kept: Vec<String>,
}

/// For a table migrated before the hotkeys' overrides were written: runs the overrides of `migrated` (made without a
/// secret store, like the preview) against the `existing` instances, matching each by uploader and name (custom file
/// types by name), and writes only `route_overrides` of the hotkeys. Nothing else is touched; an override that finds
/// no instance is reported in `unmatched`.
pub fn repair_hotkey_overrides(hotkeys: &mut HotkeysConfig, migrated: &MigrationResult, existing: &FileTypeRouteTable) -> RepairOutcome {
    let mut out = RepairOutcome::default();
    let mut mapped = MigrationResult { table: FileTypeRouteTable::default(), hotkey_route_overrides: Vec::new(), report: MigrationReport::default() };
    for (idx, overrides) in &migrated.hotkey_route_overrides {
        let mut list = Vec::new();
        for o in overrides {
            let inst = o.instance_id.as_deref().and_then(|id| migrated.table.instances.iter().find(|i| i.id == id));
            let target = inst.and_then(|m| unique_existing_match(m, &existing.instances));
            let key = match o.file_type.strip_prefix("Custom:") {
                Some(id) => migrated
                    .table
                    .custom_file_types
                    .iter()
                    .find(|c| c.id == id)
                    .and_then(|c| existing.custom_file_types.iter().find(|e| e.name.eq_ignore_ascii_case(&c.name)))
                    .map(|e| FileTypeRef::Custom(e.id.clone()).to_key()),
                None => Some(o.file_type.clone()),
            };
            let has_own = |key: &str| hotkeys.hotkeys.get(*idx).is_some_and(|h| h.task_settings.route_overrides.iter().any(|e| e.file_type.eq_ignore_ascii_case(key)));
            match (target, key) {
                (Some(_), Some(key)) if has_own(&key) => out.kept.push(format!("Hotkey #{idx}: {key} already has its own destination; kept.")),
                (Some(t), Some(key)) => list.push(TaskRouteOverride { file_type: key, instance_id: Some(t.id.clone()) }),
                _ => out.unmatched.push(format!(
                    "Hotkey #{idx}: {} -> {} has no matching destination in the table.",
                    o.file_type,
                    inst.map(|i| i.name.as_str()).unwrap_or("?")
                )),
            }
        }
        if !list.is_empty() {
            mapped.hotkey_route_overrides.push((*idx, list));
        }
    }
    out.changed = apply_hotkey_overrides(hotkeys, &mapped);
    out
}

/// The one existing instance that is the migrated `m`: same uploader and name, and (for uploaders whose accounts are
/// positional list entries) the same non-secret identifying settings. None when no instance or more than one matches.
fn unique_existing_match<'a>(m: &DestinationInstance, existing: &'a [DestinationInstance]) -> Option<&'a DestinationInstance> {
    let identity_keys: &[&str] = match m.uploader.as_str() {
        "CustomUploader" => &["RequestURL", "RequestUrl", "DestinationType"],
        "SharedFolder" => &["LocalhostRoot", "SubFolderPath", "HttpHomePath", "Port"],
        "FTP" => &["Protocol", "Host", "Port", "Username", "SubFolderPath"],
        _ => &[],
    };
    // An FTP instance keeps its account nested in `FTPAccountList[0]`.
    let identity = |v: &Value| match m.uploader.as_str() {
        "FTP" => crate::remote::instance_account(v).and_then(|a| serde_json::to_value(a).ok()).unwrap_or(Value::Null),
        _ => v.clone(),
    };
    let field = |v: &Value, key: &str| identity(v).as_object().and_then(|o| o.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.clone()));
    let mut found = existing.iter().filter(|e| {
        e.uploader == m.uploader
            && e.name.eq_ignore_ascii_case(&m.name)
            && identity_keys.iter().all(|k| field(&e.settings, k) == field(&m.settings, k))
    });
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// [`repair_hotkey_overrides`] on `HotkeysConfig.json`, written only when a hotkey changed. Refused in sandbox mode.
pub fn repair_hotkeys_file(
    sandbox: bool,
    hotkeys_path: &Path,
    backup: Option<&Path>,
    hotkeys: &mut HotkeysConfig,
    migrated: &MigrationResult,
    existing: &FileTypeRouteTable,
) -> Result<RepairOutcome, String> {
    if sandbox {
        return Err("Sandbox mode does not save settings, so nothing was repaired.".into());
    }
    let mut updated = hotkeys.clone();
    let out = repair_hotkey_overrides(&mut updated, migrated, existing);
    if out.changed > 0 {
        save_hotkeys(hotkeys_path, backup, &updated)?;
        *hotkeys = updated;
    }
    Ok(out)
}

/// [`migrate_from_legacy`], moving every credential into `secrets` (R008 §3.9). The instances never hold a credential
/// inline. With no store (a preview, which is never saved) they are only dropped from the instance: some uploaders'
/// settings then merge over the legacy account, so the preview is not an instance to upload with. `UploadersConfig.json`
/// itself is never modified.
pub fn migrate_from_legacy_with_secrets(
    app: &ApplicationConfig,
    hotkeys: &HotkeysConfig,
    uploaders: &UploadersConfig,
    secrets: Option<&dyn SecretStore>,
) -> MigrationResult {
    let mut table = FileTypeRouteTable::default();
    let mut report = MigrationReport::default();

    // A value legacy ShareX stored encrypted that cannot be read here goes into the instance as it is in the file: the
    // instance then refuses to upload until it is entered again, instead of sending it empty.
    let with_blobs;
    let uploaders = if uploaders.legacy_secrets.counts().1 > 0 {
        report.unmapped.extend(crate::legacy_secrets::unreadable_report(uploaders));
        match crate::legacy_secrets::with_unreadable_blobs(uploaders) {
            Ok(c) => {
                with_blobs = c;
                &with_blobs
            }
            Err(_) => uploaders,
        }
    } else {
        uploaders
    };

    // Helper: get or create a default instance for a built-in uploader.
    let ensure_builtin = |table: &mut FileTypeRouteTable, report: &mut MigrationReport, uploader_id: &str| -> String {
        if let Some(existing) = table
            .instances
            .iter()
            .find(|i| i.uploader.eq_ignore_ascii_case(uploader_id))
        {
            return existing.id.clone();
        }
        let display = UploaderService::from_identifier(uploader_id)
            .map(|s| s.service_name().to_string())
            .unwrap_or_else(|| uploader_id.to_string());
        let (settings, extra) = snapshot_with_secrets_from_config(uploader_id, uploaders);
        let accepts = max_accepts_for_uploader(uploader_id, &settings);
        let name = unique_instance_name(&table.instances, &display);
        let mut inst = DestinationInstance {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.clone(),
            uploader: uploader_id.to_string(),
            settings,
            accepts,
            secret_ref: None,
        };
        match secrets {
            Some(store) => {
                if let Err(e) = crate::instance_secrets::seal_instance(store, &mut inst, Some(&extra)) {
                    // Never leave a credential in the instance when it could not be stored.
                    crate::instance_secrets::strip_secrets(&mut inst.settings);
                    report.unmapped.push(format!("Credentials of '{name}' could not be stored securely: {e}"));
                }
            }
            None => crate::instance_secrets::strip_secrets(&mut inst.settings),
        }
        let id = inst.id.clone();
        table.instances.push(inst);
        report.created_instances.push(format!("{name} [{uploader_id}] ({id})"));
        id
    };

    // 1. Create an instance per custom uploader (preserving exact index mapping during migration).
    let mut custom_ids: Vec<String> = Vec::with_capacity(uploaders.custom_uploaders_list.len());
    for (idx, item) in uploaders.custom_uploaders_list.iter().enumerate() {
        let base_name = if !item.name.trim().is_empty() {
            item.name.trim().to_string()
        } else {
            format!("Custom uploader {}", idx + 1)
        };
        let name = unique_instance_name(&table.instances, &base_name);
        let settings = serde_json::to_value(item).unwrap_or(Value::Object(Map::new()));
        let accepts = max_accepts_for_uploader("CustomUploader", &settings);
        let mut inst = DestinationInstance {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.clone(),
            uploader: "CustomUploader".into(),
            settings,
            accepts,
            secret_ref: None,
        };
        match secrets {
            Some(store) => {
                if let Err(e) = crate::instance_secrets::seal_instance(store, &mut inst, None) {
                    // Never leave a credential in the instance when it could not be stored.
                    crate::instance_secrets::strip_secrets(&mut inst.settings);
                    report.unmapped.push(format!("Credentials of '{name}' could not be stored securely: {e}"));
                }
            }
            None => crate::instance_secrets::strip_secrets(&mut inst.settings),
        }
        let id = inst.id.clone();
        table.instances.push(inst);
        report.created_instances.push(format!("{name} [CustomUploader] ({id})"));
        custom_ids.push(id);
    }

    // 2. Create an instance per Shared Folder (LocalhostAccount).
    let mut localhost_ids: Vec<String> = Vec::with_capacity(uploaders.localhost_account_list.len());
    for (idx, acct) in uploaders.localhost_account_list.iter().enumerate() {
        let base_name = acct
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("Shared folder {}", idx + 1));
        let name = unique_instance_name(&table.instances, &base_name);
        let settings = serde_json::to_value(acct).unwrap_or(Value::Object(Map::new()));
        let mut inst = DestinationInstance {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.clone(),
            uploader: "SharedFolder".into(),
            settings,
            accepts: PremadeFileType::ALL.to_vec(),
            secret_ref: None,
        };
        match secrets {
            Some(store) => {
                if let Err(e) = crate::instance_secrets::seal_instance(store, &mut inst, None) {
                    // Never leave a credential in the instance when it could not be stored.
                    crate::instance_secrets::strip_secrets(&mut inst.settings);
                    report.unmapped.push(format!("Credentials of '{name}' could not be stored securely: {e}"));
                }
            }
            None => crate::instance_secrets::strip_secrets(&mut inst.settings),
        }
        let id = inst.id.clone();
        table.instances.push(inst);
        report.created_instances.push(format!("{name} [SharedFolder] ({id})"));
        localhost_ids.push(id);
    }

    // 2b. One instance per FTP, FTPS or SFTP account (`FTPAccountList`, which stays untouched in `UploadersConfig.json`).
    // The instance's settings hold that one account as a `FTPAccountList` of one (merged over the legacy settings, so
    // the other accounts never show through). Its password and key passphrase go to the secret store sealed per list
    // element with an identity fingerprint (`instance_secrets`), like the legacy list.
    let mut ftp_ids: Vec<String> = Vec::with_capacity(uploaders.ftp_account_list.len());
    for (idx, acct) in uploaders.ftp_account_list.iter().enumerate() {
        let base_name = Some(acct.name().trim()).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| format!("FTP account {}", idx + 1));
        let name = unique_instance_name(&table.instances, &base_name);
        let settings = crate::remote::instance_settings(acct);
        let mut inst = DestinationInstance {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.clone(),
            uploader: "FTP".into(),
            settings,
            // Legacy FTP takes any file.
            accepts: PremadeFileType::ALL.to_vec(),
            secret_ref: None,
        };
        match secrets {
            Some(store) => {
                if let Err(e) = crate::instance_secrets::seal_instance(store, &mut inst, None) {
                    // Never leave a credential in the instance when it could not be stored.
                    crate::instance_secrets::strip_secrets(&mut inst.settings);
                    report.unmapped.push(format!("Credentials of '{name}' could not be stored securely: {e}"));
                }
            }
            None => crate::instance_secrets::strip_secrets(&mut inst.settings),
        }
        let id = inst.id.clone();
        table.instances.push(inst);
        report.created_instances.push(format!("{name} [FTP] ({id})"));
        ftp_ids.push(id);
    }

    // 3. Always seed the default built-in instances that have non-empty configs so they appear in Instances.
    for uploader_id in [
        "Imgur",
        "ImageShack",
        "Flickr",
        "Chevereto",
        "Vgyme",
        "Hastebin",
        "Gist",
        "Pastebin",
        "Paste_ee",
        "Upaste",
        "OneTimeSecret",
        "PrivateBin",
        "Dropbox",
        "OneDrive",
        "Box",
        "YouTube",
        "GoogleDrive",
        "GoogleCloudStorage",
        "AmazonS3",
        "Lambda",
        "BackblazeB2",
        "AzureStorage",
        "OwnCloud",
        "Seafile",
        "Immich",
        "Puush",
        "Mega",
        "MediaFire",
        "SendSpace",
        "ImgFish",
        "Streamable",
        "Sul",
        "Lithiio",
        "Plik",
        "Pushbullet",
        "Localhostr",
        "Pomf",
        "Email",
    ] {
        let has_config = match uploader_id {
            "Imgur" | "Dropbox" => true,
            "ImageShack" => uploaders.image_shack_settings.auth_token.as_deref().is_some_and(|t| !t.is_empty()),
            "Flickr" => uploaders.flickr_oauth_info.is_some(),
            "Chevereto" => uploaders.chevereto_uploader.upload_url.as_deref().is_some_and(|u| !u.is_empty()),
            "Vgyme" => !uploaders.vgyme_user_key.is_empty(),
            "Pastebin" => {
                uploaders.pastebin_settings.username.as_deref().is_some_and(|s| !s.is_empty())
                    || uploaders.pastebin_settings.user_key.as_deref().is_some_and(|s| !s.is_empty())
                    || uploaders.pastebin_settings.raw_url
            }
            "Paste_ee" => !uploaders.paste_ee_user_key.is_empty(),
            "Upaste" => !uploaders.upaste_user_key.is_empty(),
            "OneTimeSecret" => !uploaders.one_time_secret_api_username.is_empty() || !uploaders.one_time_secret_api_key.is_empty(),
            "PrivateBin" => {
                (!uploaders.private_bin_settings.custom_url.is_empty()
                    && uploaders.private_bin_settings.custom_url != "https://privatebin.net/")
                    || !uploaders.private_bin_settings.paste_password.is_empty()
            }
            "OneDrive" => uploaders.onedrive_v2_oauth2_info.is_some(),
            "Box" => uploaders.box_oauth2_info.is_some(),
            "YouTube" => uploaders.youtube_oauth2_info.is_some(),
            "GoogleDrive" => uploaders.google_drive_oauth2_info.is_some(),
            "GoogleCloudStorage" => uploaders.google_cloud_storage_oauth2_info.is_some() || !uploaders.google_cloud_storage_bucket.is_empty(),
            "AmazonS3" => uploaders.amazon_s3_settings.bucket.as_deref().is_some_and(|b| !b.is_empty()),
            "Lambda" => !uploaders.lambda_settings.user_api_key.is_empty(),
            "BackblazeB2" => !uploaders.b2_application_key_id.is_empty(),
            "AzureStorage" => !uploaders.azure_storage_account_name.is_empty(),
            "OwnCloud" => !uploaders.own_cloud_host.is_empty(),
            "Seafile" => !uploaders.seafile_api_url.is_empty(),
            "Immich" => !uploaders.immich_url.is_empty(),
            "Puush" => !uploaders.puush_api_key.is_empty(),
            "Mega" => !uploaders.mega_session_id.is_empty() && !uploaders.mega_master_key.is_empty(),
            "MediaFire" => !uploaders.media_fire_username.is_empty() && !uploaders.media_fire_password.is_empty(),
            "SendSpace" => !uploaders.send_space_username.is_empty() && !uploaders.send_space_password.is_empty(),
            "ImgFish" => !uploaders.img_fish_settings.api_key.is_empty(),
            "Streamable" => !uploaders.streamable_username.is_empty() && !uploaders.streamable_password.is_empty(),
            "Sul" => !uploaders.sul_api_key.is_empty(),
            "Lithiio" => !uploaders.lithiio_settings.user_api_key.is_empty(),
            "Plik" => !uploaders.plik_settings.url.is_empty() && !uploaders.plik_settings.api_key.is_empty(),
            "Pushbullet" => !uploaders.pushbullet_settings.user_api_key.is_empty(),
            "Localhostr" => !uploaders.localhostr_email.is_empty() && !uploaders.localhostr_password.is_empty(),
            "Pomf" => uploaders.pomf_uploader.upload_url.as_deref().is_some_and(|u| !u.is_empty()),
            "Email" => crate::email::check_config(uploaders),
            "Gist" => uploaders.gist_oauth2_info.is_some(),
            _ => false,
        };
        if has_config {
            let _ = ensure_builtin(&mut table, &mut report, uploader_id);
        }
    }

    // Helper: resolve a legacy destination enum value + category selection index into an instance ID.
    let resolve_legacy_dest = |table: &mut FileTypeRouteTable,
                               report: &mut MigrationReport,
                               dest_name: &str,
                               custom_idx: i32,
                               localhost_idx: i32,
                               ftp_idx: i32,
                               context: &str,
                               fallback_other_id: Option<&str>|
     -> String {
        match dest_name {
            "CustomImageUploader" | "CustomTextUploader" | "CustomFileUploader" => {
                if let Ok(idx) = usize::try_from(custom_idx)
                    && let Some(id) = custom_ids.get(idx)
                {
                    return id.clone();
                }
                report.unmapped.push(format!(
                    "{context}: custom uploader index {custom_idx} is out of range ({} configured); routed to Other files.",
                    custom_ids.len()
                ));
                fallback_other_id.map(str::to_string).unwrap_or_else(|| ensure_builtin(table, report, "Dropbox"))
            }
            "SharedFolder" => {
                if let Ok(idx) = usize::try_from(localhost_idx)
                    && let Some(id) = localhost_ids.get(idx)
                {
                    return id.clone();
                }
                report.unmapped.push(format!(
                    "{context}: Shared folder index {localhost_idx} is out of range ({} configured); routed to Other files.",
                    localhost_ids.len()
                ));
                fallback_other_id.map(str::to_string).unwrap_or_else(|| ensure_builtin(table, report, "Dropbox"))
            }
            "FTP" => {
                if let Ok(idx) = usize::try_from(ftp_idx)
                    && let Some(id) = ftp_ids.get(idx)
                {
                    return id.clone();
                }
                report.unmapped.push(format!(
                    "{context}: FTP account index {ftp_idx} is out of range ({} configured); routed to Other files.",
                    ftp_ids.len()
                ));
                fallback_other_id.map(str::to_string).unwrap_or_else(|| ensure_builtin(table, report, "Dropbox"))
            }
            other => {
                if let Some(svc) = UploaderService::from_identifier(other) {
                    ensure_builtin(table, report, svc.identifier())
                } else {
                    report.unmapped.push(format!("{context}: unknown destination '{other}'; routed to Other files."));
                    fallback_other_id.map(str::to_string).unwrap_or_else(|| ensure_builtin(table, report, "Dropbox"))
                }
            }
        }
    };

    // 4. Default routes from DefaultTaskSettings (OtherFiles first so fallback always exists).
    let def = &app.default_task_settings;
    let other_id = resolve_legacy_dest(
        &mut table,
        &mut report,
        &def.file_destination,
        uploaders.custom_file_uploader_selected,
        uploaders.localhost_selected_files,
        uploaders.ftp_selected_file,
        "Default Other files",
        None,
    );
    let img_dest = if def.image_destination == "FileUploader" { &def.image_file_destination } else { &def.image_destination };
    let images_id = resolve_legacy_dest(
        &mut table,
        &mut report,
        img_dest,
        uploaders.custom_image_uploader_selected,
        uploaders.localhost_selected_images,
        uploaders.ftp_selected_image,
        "Default Images",
        Some(&other_id),
    );
    let txt_dest = if def.text_destination == "FileUploader" { &def.text_file_destination } else { &def.text_destination };
    let text_id = resolve_legacy_dest(
        &mut table,
        &mut report,
        txt_dest,
        uploaders.custom_text_uploader_selected,
        uploaders.localhost_selected_text,
        uploaders.ftp_selected_text,
        "Default Text",
        Some(&other_id),
    );

    // 4b. Extensions the saved lists send elsewhere than the premade types do (see the function docs). Each group is a
    // custom file type (matched before premade types) routed to the destination ShareX used.
    let adv = def.advanced();
    // A missing key is already the premade list (`TaskSettingsAdvanced` defaults); an explicit empty list stays empty,
    // as in C#, where FindDataType then classes every file as a plain file.
    let (saved_images, ignored_images) = matchable_entries(&adv.image_extensions);
    let (saved_text, ignored_text) = matchable_entries(&adv.text_extensions);
    if ignored_images + ignored_text > 0 {
        report.unmapped.push(format!(
            "{} entries of your extension lists can never match and were ignored.",
            ignored_images + ignored_text
        ));
    }
    // The default (premade) category of an extension at run time: images, text, or anything else (Other files).
    let runtime_category = |e: &str| match PremadeFileType::from_extension(e) {
        PremadeFileType::Images => 0u8,
        PremadeFileType::Text => 1,
        _ => 2,
    };
    let saved_category = |e: &str| {
        if saved_images.iter().any(|x| x == e) {
            0u8
        } else if saved_text.iter().any(|x| x == e) {
            1
        } else {
            2
        }
    };
    let mut moved: [Vec<String>; 3] = Default::default();
    let mut all: BTreeSet<String> = saved_images.iter().chain(saved_text.iter()).cloned().collect();
    all.extend(PREMADE_IMAGE_EXTENSIONS.iter().chain(PREMADE_TEXT_EXTENSIONS.iter()).map(|e| e.to_string()));
    for e in &all {
        let (want, have) = (saved_category(e), runtime_category(e));
        if want != have {
            moved[want as usize].push(e.clone());
        }
    }
    // ShareX keeps `tar.<ext>` whole, so `archive.tar.tif` is not an image whatever the lists say: it is a plain file.
    // A custom type matches by suffix, so the moved image and text extensions need that `tar.<ext>` pinned to Other
    // files (the longest extension wins).
    // Known gap: a hidden file that is only an extension (`.tif`) is an image in ShareX, but a custom type needs a
    // name before the dot (`match_custom_file_type`), so it falls to the premade route (Other files).
    let tar_pins: Vec<String> = moved[0].iter().chain(moved[1].iter()).map(|e| format!("tar.{e}")).collect();
    moved[2].extend(tar_pins);
    let mut custom_routes: Vec<DestinationRoute> = Vec::new();
    // (custom type id, 0 = image / 1 = text / 2 = other destination)
    let mut version_types: Vec<(String, u8)> = Vec::new();
    for (group, label) in [(0usize, "Images"), (1, "Text"), (2, "Other files")] {
        if moved[group].is_empty() {
            continue;
        }
        let exts = std::mem::take(&mut moved[group]);
        let shown: Vec<&str> = exts.iter().filter(|e| !e.starts_with("tar.")).map(String::as_str).collect();
        let name = unique_custom_type_name(&table.custom_file_types, &format!("{label} in your ShareX settings ({})", shown.join(", ")));
        let id = uuid::Uuid::new_v4().to_string();
        table.custom_file_types.push(CustomFileType { id: id.clone(), name, extensions: exts });
        let instance_id = [&images_id, &text_id, &other_id][group].clone();
        custom_routes.push(DestinationRoute { file_type: FileTypeRef::Custom(id.clone()), instance_id });
        version_types.push((id, group as u8));
    }

    // Extensions the destination cannot take by the compatibility check: routing still works, but Destination
    // settings may show another instance for that type.
    for (ct, (route, label)) in table.custom_file_types.iter().zip(custom_routes.iter().zip(version_types.iter().map(|(_, g)| ["Images", "Text", "Other files"][*g as usize]))) {
        let Some(inst) = table.instances.iter().find(|i| i.id == route.instance_id) else { continue };
        let bad: Vec<&str> = ct
            .extensions
            .iter()
            .filter(|e| !e.starts_with("tar."))
            .filter(|e| !inst.accepts.contains(&extension_compatibility_kind(e)))
            .map(String::as_str)
            .collect();
        if !bad.is_empty() {
            report.unmapped.push(format!(
                "Extensions ({}) from your {label} list do not fit the destination; routing works, but Destination settings may show another instance there.",
                bad.join(", ")
            ));
        }
    }

    // Custom types first, then the premade types, Other files last (the order `set_destination_route` keeps).
    table.routes = custom_routes;
    table.routes.extend([
        DestinationRoute { file_type: FileTypeRef::Premade(PremadeFileType::Images), instance_id: images_id.clone() },
        DestinationRoute { file_type: FileTypeRef::Premade(PremadeFileType::Text), instance_id: text_id.clone() },
        DestinationRoute { file_type: FileTypeRef::Premade(PremadeFileType::OtherFiles), instance_id: other_id.clone() },
    ]);
    for route in &table.routes {
        let inst_name = table.instances.iter().find(|i| i.id == route.instance_id).map(|i| i.name.as_str()).unwrap_or("?");
        let ft_name = match &route.file_type {
            FileTypeRef::Premade(p) => p.display_name(),
            FileTypeRef::Custom(c) => table.custom_file_types.iter().find(|t| &t.id == c).map(|t| t.name.as_str()).unwrap_or(c.as_str()),
        };
        report.created_routes.push(format!("{ft_name} -> {inst_name}"));
    }

    // 5. Migrate per-hotkey overrides (R008 §3.7 rule 4).
    let mut hotkey_route_overrides = Vec::new();
    for (hk_idx, hk) in hotkeys.hotkeys.iter().enumerate() {
        let ts: &TaskSettings = &hk.task_settings;
        // R008 does not say what these overrides become, so report them instead of guessing.
        // Shortener, sharing service and folder stay in the hotkey task settings, which the app reads at run time.
        if !ts.use_default_destinations {
            // TaskSettings.cs:204-212: the shortener and sharing service only apply when UseDefaultDestinations is false.
            if ts.url_shortener_destination != def.url_shortener_destination {
                report.unmapped.push(format!(
                    "Hotkey #{hk_idx}: URL shortener override ({}) is not a destination route; it stays in the hotkey's task settings.",
                    ts.url_shortener_destination
                ));
            }
            if ts.url_sharing_service_destination != def.url_sharing_service_destination {
                report.unmapped.push(format!(
                    "Hotkey #{hk_idx}: URL sharing service override ({}) is not a destination route; it stays in the hotkey's task settings.",
                    ts.url_sharing_service_destination
                ));
            }
        }
        if !ts.use_default_advanced_settings
            && ts.advanced_settings.as_ref().is_some_and(|a| {
                matchable_entries(&a.image_extensions).0.into_iter().collect::<BTreeSet<_>>()
                    != saved_images.iter().cloned().collect()
                    || matchable_entries(&a.text_extensions).0.into_iter().collect::<BTreeSet<_>>()
                        != saved_text.iter().cloned().collect()
            })
        {
            report.unmapped.push(format!(
                "Hotkey #{hk_idx}: its own image and text extension lists are not migrated; it uses the default lists."
            ));
        }
        if ts.override_screenshots_folder && !ts.screenshots_folder.is_empty() {
            // TaskHelpers.cs:664: the folder applies only with OverrideScreenshotsFolder and a non-empty path.
            report.unmapped.push(format!(
                "Hotkey #{hk_idx}: screenshots folder override is not a destination route; it stays in the hotkey's task settings."
            ));
        }
        if ts.use_default_destinations && !ts.override_custom_uploader && !ts.override_ftp {
            continue;
        }
        // `FTPFileUploaderService.CreateUploader`: OverrideFTP takes the account at FTPIndex for every kind of data,
        // account 0 when the index is out of range (`BetweenOrDefault`).
        let ftp_idx = |selected: i32| {
            if !ts.override_ftp {
                selected
            } else if (0..ftp_ids.len() as i32).contains(&ts.ftp_index) {
                ts.ftp_index
            } else {
                0
            }
        };
        let mut overrides = Vec::new();
        let eff = ts.resolved(def);
        let custom_idx_img = if ts.override_custom_uploader { ts.custom_uploader_index } else { uploaders.custom_image_uploader_selected };
        let custom_idx_txt = if ts.override_custom_uploader { ts.custom_uploader_index } else { uploaders.custom_text_uploader_selected };
        let custom_idx_file = if ts.override_custom_uploader { ts.custom_uploader_index } else { uploaders.custom_file_uploader_selected };

        let hk_img_dest = if eff.image_destination == "FileUploader" { &eff.image_file_destination } else { &eff.image_destination };
        let hk_img_id = resolve_legacy_dest(&mut table, &mut report, hk_img_dest, custom_idx_img, uploaders.localhost_selected_images, ftp_idx(uploaders.ftp_selected_image), &format!("Hotkey #{hk_idx} Images"), Some(&other_id));
        if hk_img_id != images_id {
            overrides.push(TaskRouteOverride {
                file_type: FileTypeRef::Premade(PremadeFileType::Images).to_key(),
                instance_id: Some(hk_img_id.clone()),
            });
        }

        let hk_txt_dest = if eff.text_destination == "FileUploader" { &eff.text_file_destination } else { &eff.text_destination };
        let hk_txt_id = resolve_legacy_dest(&mut table, &mut report, hk_txt_dest, custom_idx_txt, uploaders.localhost_selected_text, ftp_idx(uploaders.ftp_selected_text), &format!("Hotkey #{hk_idx} Text"), Some(&other_id));
        if hk_txt_id != text_id {
            overrides.push(TaskRouteOverride {
                file_type: FileTypeRef::Premade(PremadeFileType::Text).to_key(),
                instance_id: Some(hk_txt_id.clone()),
            });
        }

        let hk_file_id = resolve_legacy_dest(&mut table, &mut report, &eff.file_destination, custom_idx_file, uploaders.localhost_selected_files, ftp_idx(uploaders.ftp_selected_file), &format!("Hotkey #{hk_idx} Other files"), Some(&other_id));
        if hk_file_id != other_id {
            overrides.push(TaskRouteOverride {
                file_type: FileTypeRef::Premade(PremadeFileType::OtherFiles).to_key(),
                instance_id: Some(hk_file_id.clone()),
            });
        }

        if !overrides.is_empty() {
            // A hotkey's Images / Text / Other files override must not capture an extension the saved lists moved:
            // custom types are matched first, so point them at this hotkey's own destination for that category.
            for (id, group) in &version_types {
                overrides.push(TaskRouteOverride {
                    file_type: FileTypeRef::Custom(id.clone()).to_key(),
                    instance_id: Some(match group {
                        0 => hk_img_id.clone(),
                        1 => hk_txt_id.clone(),
                        _ => hk_file_id.clone(),
                    }),
                });
            }
            report.hotkey_overrides.push(format!("Hotkey #{hk_idx} ({:?}): {} override(s)", ts.job, overrides.len()));
            hotkey_route_overrides.push((hk_idx, overrides));
        }
    }

    MigrationResult { table, hotkey_route_overrides, report }
}

/// The entries of a saved `ImageExtensions` / `TextExtensions` list that can ever match, lower-cased, and how many
/// cannot. C# `CheckExtension` compares `GetFileNameExtension` (no dot, not trimmed, `tar.<ext>` kept whole) with each
/// entry exactly, ignoring case, so an entry that is empty, starts with a dot, has surrounding whitespace, or has a
/// dot that is not in a `tar.` prefix (`v2.txt`) is dead.
fn matchable_entries(saved: &[String]) -> (Vec<String>, usize) {
    let mut out = Vec::new();
    let mut ignored = 0;
    for e in saved {
        let dotted_ok = !e.contains('.') || (e.starts_with("tar.") && e.len() > 4 && !e[4..].contains('.'));
        if e.is_empty() || e.trim() != e || e.starts_with('.') || !dotted_ok {
            ignored += 1;
        } else {
            out.push(e.to_ascii_lowercase());
        }
    }
    (out, ignored)
}

fn unique_custom_type_name(existing: &[CustomFileType], desired: &str) -> String {
    if !existing.iter().any(|t| t.name.eq_ignore_ascii_case(desired)) {
        return desired.to_string();
    }
    format!("{desired} (copy)")
}

pub(crate) fn unique_instance_name(existing: &[DestinationInstance], desired: &str) -> String {
    let base = desired.trim();
    if !existing.iter().any(|i| i.name.eq_ignore_ascii_case(base)) {
        return base.to_string();
    }
    let copy_name = format!("{base} (copy)");
    if !existing.iter().any(|i| i.name.eq_ignore_ascii_case(&copy_name)) {
        return copy_name;
    }
    for n in 2.. {
        let candidate = format!("{base} (copy {n})");
        if !existing.iter().any(|i| i.name.eq_ignore_ascii_case(&candidate)) {
            return candidate;
        }
    }
    unreachable!()
}

/// Copies secrets from `src_ref` to a newly minted secret key in `store`, returning the new `secret_ref`.
pub(crate) fn clone_instance_secret(
    store: Option<&dyn SecretStore>,
    src_ref: Option<&str>,
    uploader: &str,
    new_instance_id: &str,
) -> Result<Option<String>, SecretError> {
    let (Some(store), Some(src_key)) = (store, src_ref) else {
        return Ok(None);
    };
    let Some(secret_val) = store.get(src_key)? else {
        return Ok(None);
    };
    let new_key = instance_secret_key(uploader, new_instance_id);
    store.set(&new_key, &secret_val)?;
    Ok(Some(new_key))
}

#[cfg(test)]
mod validate_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_applied_instance_shares_the_token_refreshes() {
        let base = UploadersConfig::default();
        for secret_ref in [None, Some("instance/box".to_string())] {
            let instance = DestinationInstance {
                id: "box".into(),
                name: "Box".into(),
                uploader: "Box".into(),
                settings: json!({ "BoxShare": false }),
                accepts: Vec::new(),
                secret_ref,
            };
            let store = crate::oauth::secrets::MemorySecretStore::default();
            store.set("instance/box", "{}").unwrap();
            let (applied, _) = crate::instance_secrets::apply_instance_to_config_with_secrets(&base, &instance, Some(&store));
            assert!(!applied.box_share, "the settings must be merged");
            assert!(applied.refresh_coordinator.shares_state_with(&base.refresh_coordinator));
        }
    }

    #[test]
    fn s3_enum_and_range_are_checked() {
        assert!(validate_instance_settings("AmazonS3", &json!({"StorageClass": "STANDARD_IA"})).is_ok());
        // Enum members deserialize by name ignoring case, and an unknown name falls back to the default (the
        // shared `named_enum!` rule), so "Standard" is accepted; it is not an error the uploader can report.
        assert!(validate_instance_settings("AmazonS3", &json!({"StorageClass": "Standard"})).is_ok());
        assert!(validate_instance_settings("AmazonS3", &json!({"StorageClass": 5})).is_ok());
        let err = validate_instance_settings("AmazonS3", &json!({"MultipartConcurrency": 3000000000u64})).unwrap_err();
        assert!(err.contains("MultipartConcurrency") && !err.contains("3000000000"), "{err}");
    }

    #[test]
    fn flat_uploader_member_types_are_checked_without_echoing_values() {
        let err = validate_instance_settings("GoogleDrive", &json!({"GoogleDriveUserInfo": "hunter2-secret"})).unwrap_err();
        assert!(err.contains("GoogleDriveUserInfo") && !err.contains("hunter2"), "{err}");
        assert!(validate_instance_settings("Dropbox", &json!([1])).is_err());
    }

    #[test]
    fn default_settings_of_every_uploader_validate() {
        let config = UploadersConfig::default();
        let mut ids: Vec<&str> = crate::UploaderService::all().into_iter().map(|s| s.identifier()).collect();
        ids.extend(["AmazonS3", "Lambda", "Pomf", "Pastebin", "PrivateBin", "ImageShack", "Flickr", "ImgFish", "Lithiio", "Plik", "Pushbullet", "SharedFolder", "FTP", "CustomUploader"]);
        for id in ids {
            let settings = snapshot_settings_from_config(id, &config);
            assert!(validate_instance_settings(id, &settings).is_ok(), "{id}: {:?}", validate_instance_settings(id, &settings));
        }
    }
}
