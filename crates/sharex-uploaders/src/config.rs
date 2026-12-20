//! `UploadersConfig.json`: the uploader settings. Settings of uploaders this port does not have yet are kept in
#![allow(non_camel_case_types)]
//! `other` so saving does not drop them.

use crate::custom::CustomUploaderItem;
use crate::oauth::{OAuth2Info, OAuthInfo, OAuthUserInfo};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sharex_core::named_enum;

named_enum! {
    pub enum AccountType { Anonymous, User }
}

named_enum! {
    pub enum ImgurThumbnailType { Small_Square, Big_Square, Small_Thumbnail, Medium_Thumbnail, Large_Thumbnail, Huge_Thumbnail }
}

/// `ImgurImageData` (`Imgur.cs`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImgurImageData {
    pub id: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub datetime: i64,
    #[serde(rename = "type")]
    pub mime_type: Option<String>,
    pub animated: bool,
    pub width: i32,
    pub height: i32,
    pub size: i64,
    pub views: i64,
    pub bandwidth: i64,
    pub deletehash: Option<String>,
    pub name: Option<String>,
    pub section: Option<String>,
    pub link: Option<String>,
    pub gifv: Option<String>,
    pub mp4: Option<String>,
    pub webm: Option<String>,
    pub looping: bool,
    pub favorite: bool,
    pub nsfw: Option<bool>,
    pub vote: Option<String>,
    pub comment_preview: Option<String>,
}

/// `ImgurAlbumData` (`Imgur.cs`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImgurAlbumData {
    pub id: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub datetime: i64,
    pub cover: Option<String>,
    pub cover_width: Option<Value>,
    pub cover_height: Option<Value>,
    pub account_url: Option<String>,
    pub account_id: Option<i64>,
    pub privacy: Option<String>,
    pub layout: Option<String>,
    pub views: i64,
    pub link: Option<String>,
    pub favorite: bool,
    pub nsfw: Option<bool>,
    pub section: Option<String>,
    pub order: i32,
    pub deletehash: Option<String>,
    pub images_count: i32,
    pub images: Option<Vec<ImgurImageData>>,
}

fn redact_opt(s: &Option<String>) -> Option<&'static str> {
    s.as_deref().map(crate::oauth::redact_str)
}

/// `ImageShackOptions` (`ImageShackUploader.cs`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ImageShackOptions {
    pub username: Option<String>,
    pub password: Option<String>,
    pub is_public: bool,
    #[serde(rename = "Auth_token")]
    pub auth_token: Option<String>,
    pub thumbnail_width: i32,
    pub thumbnail_height: i32,
}

impl std::fmt::Debug for ImageShackOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageShackOptions")
            .field("username", &self.username)
            .field("password", &redact_opt(&self.password))
            .field("is_public", &self.is_public)
            .field("auth_token", &redact_opt(&self.auth_token))
            .field("thumbnail_width", &self.thumbnail_width)
            .field("thumbnail_height", &self.thumbnail_height)
            .finish()
    }
}

impl Default for ImageShackOptions {
    fn default() -> Self {
        Self {
            username: None,
            password: None,
            is_public: false,
            auth_token: None,
            thumbnail_width: 256,
            thumbnail_height: 0,
        }
    }
}

/// `FlickrSettings` (`FlickrUploader.cs`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct FlickrSettings {
    pub direct_link: bool,
    pub title: Option<String>,
    pub description: Option<String>,
    pub tags: Option<String>,
    pub is_public: Option<String>,
    pub is_friend: Option<String>,
    pub is_family: Option<String>,
    pub safety_level: Option<String>,
    pub content_type: Option<String>,
    pub hidden: Option<String>,
}

impl Default for FlickrSettings {
    fn default() -> Self {
        Self {
            direct_link: true,
            title: None,
            description: None,
            tags: None,
            is_public: None,
            is_friend: None,
            is_family: None,
            safety_level: None,
            content_type: None,
            hidden: None,
        }
    }
}

/// `CheveretoUploader` (`CheveretoUploader.cs`).
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct CheveretoUploader {
    #[serde(rename = "UploadURL")]
    pub upload_url: Option<String>,
    #[serde(rename = "APIKey")]
    pub api_key: Option<String>,
}

impl std::fmt::Debug for CheveretoUploader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CheveretoUploader")
            .field("upload_url", &self.upload_url)
            .field("api_key", &redact_opt(&self.api_key))
            .finish()
    }
}

named_enum! {
    pub enum AmazonS3StorageClass { STANDARD, STANDARD_IA, ONEZONE_IA, INTELLIGENT_TIERING }
}

/// `AmazonS3Settings`.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AmazonS3Settings {
    #[serde(rename = "AccessKeyID")]
    pub access_key_id: Option<String>,
    pub secret_access_key: Option<String>,
    pub endpoint: Option<String>,
    pub region: Option<String>,
    pub use_path_style: bool,
    pub bucket: Option<String>,
    pub object_prefix: Option<String>,
    #[serde(rename = "UseCustomCNAME")]
    pub use_custom_cname: bool,
    pub custom_domain: Option<String>,
    pub storage_class: AmazonS3StorageClass,
    #[serde(rename = "SetPublicACL")]
    pub set_public_acl: bool,
    pub signed_payload: bool,
    pub use_multipart_upload: bool,
    pub multipart_concurrency: i32,
    pub remove_extension_image: bool,
    pub remove_extension_video: bool,
    pub remove_extension_text: bool,
}

impl std::fmt::Debug for AmazonS3Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AmazonS3Settings")
            .field("access_key_id", &self.access_key_id)
            .field("secret_access_key", &redact_opt(&self.secret_access_key))
            .field("endpoint", &self.endpoint)
            .field("region", &self.region)
            .field("use_path_style", &self.use_path_style)
            .field("bucket", &self.bucket)
            .field("object_prefix", &self.object_prefix)
            .field("use_custom_cname", &self.use_custom_cname)
            .field("custom_domain", &self.custom_domain)
            .field("storage_class", &self.storage_class)
            .field("set_public_acl", &self.set_public_acl)
            .field("signed_payload", &self.signed_payload)
            .field("use_multipart_upload", &self.use_multipart_upload)
            .field("multipart_concurrency", &self.multipart_concurrency)
            .field("remove_extension_image", &self.remove_extension_image)
            .field("remove_extension_video", &self.remove_extension_video)
            .field("remove_extension_text", &self.remove_extension_text)
            .finish()
    }
}

impl Default for AmazonS3Settings {
    fn default() -> Self {
        Self {
            access_key_id: None,
            secret_access_key: None,
            endpoint: None,
            region: None,
            use_path_style: false,
            bucket: None,
            object_prefix: Some("ShareX/%y/%mo".into()),
            use_custom_cname: false,
            custom_domain: None,
            storage_class: AmazonS3StorageClass::STANDARD,
            set_public_acl: true,
            signed_payload: false,
            use_multipart_upload: false,
            multipart_concurrency: 4,
            remove_extension_image: false,
            remove_extension_video: false,
            remove_extension_text: false,
        }
    }
}

/// `LambdaSettings`.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct LambdaSettings {
    #[serde(rename = "UserAPIKey")]
    pub user_api_key: String,
    #[serde(rename = "UploadURL")]
    pub upload_url: String,
}

impl std::fmt::Debug for LambdaSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LambdaSettings")
            .field("user_api_key", &crate::oauth::redact_str(&self.user_api_key))
            .field("upload_url", &self.upload_url)
            .finish()
    }
}

impl Default for LambdaSettings {
    fn default() -> Self {
        Self { user_api_key: String::new(), upload_url: "https://lbda.net/".into() }
    }
}

/// A Pomf-compatible host (`PomfUploader`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct PomfUploader {
    #[serde(rename = "UploadURL")]
    pub upload_url: Option<String>,
    #[serde(rename = "ResultURL")]
    pub result_url: Option<String>,
}

/// A shared folder (`LocalhostAccount`): files are copied to a folder that a web server publishes.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct LocalhostAccount {
    pub name: Option<String>,
    pub localhost_root: Option<String>,
    pub port: i32,
    pub user_name: Option<String>,
    pub password: Option<String>,
    pub sub_folder_path: Option<String>,
    pub http_home_path: Option<String>,
    pub http_home_path_auto_add_sub_folder_path: bool,
    pub http_home_path_no_extension: bool,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

impl std::fmt::Debug for LocalhostAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalhostAccount")
            .field("name", &self.name)
            .field("localhost_root", &self.localhost_root)
            .field("port", &self.port)
            .field("user_name", &self.user_name)
            .field("password", &redact_opt(&self.password))
            .field("sub_folder_path", &self.sub_folder_path)
            .field("http_home_path", &self.http_home_path)
            .field("http_home_path_auto_add_sub_folder_path", &self.http_home_path_auto_add_sub_folder_path)
            .field("http_home_path_no_extension", &self.http_home_path_no_extension)
            .field("other_len", &self.other.len())
            .finish()
    }
}

/// `KuttSettings`.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct KuttSettings {
    pub host: Option<String>,
    #[serde(rename = "APIKey")]
    pub api_key: Option<String>,
    pub password: Option<String>,
    pub reuse: bool,
    pub domain: Option<String>,
}

impl std::fmt::Debug for KuttSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KuttSettings")
            .field("host", &self.host)
            .field("api_key", &redact_opt(&self.api_key))
            .field("password", &redact_opt(&self.password))
            .field("reuse", &self.reuse)
            .field("domain", &self.domain)
            .finish()
    }
}

impl Default for KuttSettings {
    fn default() -> Self {
        Self { host: Some("https://kutt.it".into()), api_key: None, password: None, reuse: false, domain: None }
    }
}

/// `PushbulletDevice`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct PushbulletDevice {
    pub key: Option<String>,
    pub name: Option<String>,
}

/// `PushbulletSettings`.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct PushbulletSettings {
    #[serde(rename = "UserAPIKey")]
    pub user_api_key: String,
    pub device_list: Vec<PushbulletDevice>,
    pub selected_device: i32,
}

impl std::fmt::Debug for PushbulletSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PushbulletSettings")
            .field("user_api_key", &crate::oauth::redact_str(&self.user_api_key))
            .field("device_list", &self.device_list)
            .field("selected_device", &self.selected_device)
            .finish()
    }
}

impl PushbulletSettings {
    pub fn current_device(&self) -> Option<&PushbulletDevice> {
        usize::try_from(self.selected_device).ok().and_then(|i| self.device_list.get(i))
    }
}

/// `GoogleDriveSharedDrive` (`GoogleDrive.cs`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GoogleDriveSharedDrive {
    pub id: String,
    pub name: String,
}

impl Default for GoogleDriveSharedDrive {
    fn default() -> Self {
        // `GoogleDrive.MyDrive`: named from the resources, as the OneDrive root folder is.
        Self { id: String::new(), name: sharex_l10n::tr(sharex_l10n::uploaders::GoogleDrive_My_drive).into() }
    }
}

named_enum! {
    pub enum PastebinPrivacy { Public, Unlisted, Private }
}

named_enum! {
    pub enum PastebinExpiration { N, M10, H1, D1, W1, W2, M1 }
}

/// `PastebinSettings` (`Pastebin.cs`).
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct PastebinSettings {
    pub username: Option<String>,
    pub password: Option<String>,
    pub exposure: PastebinPrivacy,
    pub expiration: PastebinExpiration,
    pub title: Option<String>,
    pub text_format: Option<String>,
    pub user_key: Option<String>,
    #[serde(rename = "RawURL")]
    pub raw_url: bool,
}

impl std::fmt::Debug for PastebinSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PastebinSettings")
            .field("username", &self.username)
            .field("password", &redact_opt(&self.password))
            .field("exposure", &self.exposure)
            .field("expiration", &self.expiration)
            .field("title", &self.title)
            .field("text_format", &self.text_format)
            .field("user_key", &redact_opt(&self.user_key))
            .field("raw_url", &self.raw_url)
            .finish()
    }
}

impl Default for PastebinSettings {
    fn default() -> Self {
        Self {
            username: None,
            password: None,
            exposure: PastebinPrivacy::Unlisted,
            expiration: PastebinExpiration::N,
            title: None,
            text_format: Some("text".into()),
            user_key: None,
            raw_url: false,
        }
    }
}

named_enum! {
    pub enum PrivateBinExpiration { M5, M10, H1, D1, W1, M1, Y1, N }
}

impl PrivateBinExpiration {
    pub fn description(self) -> &'static str {
        match self {
            Self::M5 => "5min",
            Self::M10 => "10min",
            Self::H1 => "1hour",
            Self::D1 => "1day",
            Self::W1 => "1week",
            Self::M1 => "1month",
            Self::Y1 => "1year",
            Self::N => "never",
        }
    }
}

named_enum! {
    pub enum PrivateBinFormat { PlainText, SyntaxHighlighting, Markdown }
}

impl PrivateBinFormat {
    pub fn description(self) -> &'static str {
        match self {
            Self::PlainText => "plaintext",
            Self::SyntaxHighlighting => "syntaxhighlighting",
            Self::Markdown => "markdown",
        }
    }
}

/// `PrivateBinSettings` (`PrivateBin.cs`).
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct PrivateBinSettings {
    pub username: Option<String>,
    pub password: Option<String>,
    pub burn_after_reading: bool,
    pub expiration: PrivateBinExpiration,
    pub format: PrivateBinFormat,
    pub custom_url: String,
    pub paste_password: String,
}

impl std::fmt::Debug for PrivateBinSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrivateBinSettings")
            .field("username", &self.username)
            .field("password", &redact_opt(&self.password))
            .field("burn_after_reading", &self.burn_after_reading)
            .field("expiration", &self.expiration)
            .field("format", &self.format)
            .field("custom_url", &self.custom_url)
            .field("paste_password", &crate::oauth::redact_str(&self.paste_password))
            .finish()
    }
}

impl Default for PrivateBinSettings {
    fn default() -> Self {
        Self {
            username: None,
            password: None,
            burn_after_reading: false,
            expiration: PrivateBinExpiration::W1,
            format: PrivateBinFormat::PlainText,
            custom_url: "https://privatebin.net/".into(),
            paste_password: String::new(),
        }
    }
}

/// A `null` read as the type's default, as Newtonsoft.Json leaves the member's default value: for
/// `#[serde(deserialize_with = "de_null_default")]` across the crate.
pub(crate) fn de_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + serde::Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// `OneDriveFileInfo` (`OneDrive.cs`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OneDriveFileInfo {
    #[serde(deserialize_with = "de_null_default")]
    pub id: String,
    #[serde(deserialize_with = "de_null_default")]
    pub name: String,
    #[serde(rename = "webUrl")]
    pub web_url: Option<String>,
}

impl Default for OneDriveFileInfo {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: sharex_l10n::tr(sharex_l10n::uploaders::OneDrive_Root_folder).into(),
            web_url: None,
        }
    }
}

/// `BoxFileSharedLink` (`Box.cs`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BoxFileSharedLink {
    pub url: Option<String>,
}

/// `BoxFileEntry` (`Box.cs`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BoxFileEntry {
    #[serde(rename = "type")]
    pub entry_type: String,
    pub id: String,
    pub sequence_id: Option<String>,
    pub etag: Option<String>,
    pub name: String,
    pub shared_link: Option<BoxFileSharedLink>,
    pub parent: Option<Box<BoxFileEntry>>,
}

impl Default for BoxFileEntry {
    fn default() -> Self {
        Self {
            entry_type: "folder".into(),
            id: "0".into(),
            sequence_id: None,
            etag: None,
            name: sharex_l10n::tr(sharex_l10n::uploaders::DestinationSettings_Root_folder).into(),
            shared_link: None,
            parent: None,
        }
    }
}

named_enum! {
    pub enum BoxShareAccessLevel { Open, Company, Collaborators }
}

named_enum! {
    pub enum YouTubeVideoPrivacy { Public, Unlisted, Private }
}

/// `MegaFolderInfo` (`Mega.cs`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct MegaFolderInfo {
    #[serde(rename = "ID", deserialize_with = "de_null_default")]
    pub id: String,
    #[serde(deserialize_with = "de_null_default")]
    pub name: String,
}

/// `ImgFishSettings` (`ImgFish.cs`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ImgFishSettings {
    #[serde(rename = "APIKey", deserialize_with = "de_null_default")]
    pub api_key: String,
    #[serde(rename = "FileIDLength")]
    pub file_id_length: i32,
}

impl std::fmt::Debug for ImgFishSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImgFishSettings")
            .field("api_key", &crate::oauth::redact_str(&self.api_key))
            .field("file_id_length", &self.file_id_length)
            .finish()
    }
}

impl ImgFishSettings {
    pub const MIN_FILE_ID_LENGTH: i32 = 8;
    pub const MAX_FILE_ID_LENGTH: i32 = 32;
}

impl Default for ImgFishSettings {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            file_id_length: Self::MIN_FILE_ID_LENGTH,
        }
    }
}

/// `LobFileSettings` (`LobFile.cs`).
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct LobFileSettings {
    #[serde(rename = "UserAPIKey", deserialize_with = "de_null_default")]
    pub user_api_key: String,
}

impl std::fmt::Debug for LobFileSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LobFileSettings")
            .field("user_api_key", &crate::oauth::redact_str(&self.user_api_key))
            .finish()
    }
}

/// `PlikSettings` (`PlikSettings.cs`).
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct PlikSettings {
    #[serde(rename = "URL", deserialize_with = "de_null_default")]
    pub url: String,
    #[serde(rename = "APIKey", deserialize_with = "de_null_default")]
    pub api_key: String,
    pub is_secured: bool,
    #[serde(deserialize_with = "de_null_default")]
    pub login: String,
    #[serde(deserialize_with = "de_null_default")]
    pub password: String,
    pub removable: bool,
    pub one_shot: bool,
    #[serde(rename = "TTLUnit")]
    pub ttl_unit: i32,
    #[serde(rename = "TTL")]
    pub ttl: f64,
    pub has_comment: bool,
    #[serde(deserialize_with = "de_null_default")]
    pub comment: String,
}

impl std::fmt::Debug for PlikSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlikSettings")
            .field("url", &self.url)
            .field("api_key", &crate::oauth::redact_str(&self.api_key))
            .field("is_secured", &self.is_secured)
            .field("login", &self.login)
            .field("password", &crate::oauth::redact_str(&self.password))
            .field("removable", &self.removable)
            .field("one_shot", &self.one_shot)
            .field("ttl_unit", &self.ttl_unit)
            .field("ttl", &self.ttl)
            .field("has_comment", &self.has_comment)
            .field("comment", &self.comment)
            .finish()
    }
}

impl Default for PlikSettings {
    fn default() -> Self {
        Self {
            url: String::new(),
            api_key: String::new(),
            is_secured: false,
            login: String::new(),
            password: String::new(),
            removable: false,
            one_shot: false,
            ttl_unit: 2,
            ttl: 30.0,
            has_comment: false,
            comment: String::new(),
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct UploadersConfig {
    // Imgur
    pub imgur_account_type: AccountType,
    pub imgur_direct_link: bool,
    pub imgur_thumbnail_type: ImgurThumbnailType,
    #[serde(rename = "ImgurUseGIFV")]
    pub imgur_use_gifv: bool,
    #[serde(rename = "ImgurOAuth2Info")]
    pub imgur_oauth2_info: Option<OAuth2Info>,
    pub imgur_upload_selected_album: bool,
    pub imgur_selected_album: Option<ImgurAlbumData>,
    pub imgur_album_list: Option<Vec<ImgurAlbumData>>,

    // ImageShack
    pub image_shack_settings: ImageShackOptions,

    // OAuth accounts (secrets stay out of settings JSON via SecretStore; R008 §3.9)
    #[serde(rename = "FlickrOAuthInfo")]
    pub flickr_oauth_info: Option<OAuthInfo>,
    pub flickr_settings: FlickrSettings,

    // Chevereto & vgy.me
    pub chevereto_uploader: CheveretoUploader,
    #[serde(rename = "CheveretoDirectURL")]
    pub chevereto_direct_url: bool,
    #[serde(deserialize_with = "de_null_default")]
    pub vgyme_user_key: String,
    #[serde(rename = "GistOAuth2Info")]
    pub gist_oauth2_info: Option<OAuth2Info>,
    pub gist_publish_public: bool,
    #[serde(rename = "GistRawURL")]
    pub gist_raw_url: bool,
    #[serde(rename = "GistCustomURL")]
    pub gist_custom_url: String,
    #[serde(rename = "DropboxOAuth2Info")]
    pub dropbox_oauth2_info: Option<OAuth2Info>,
    pub dropbox_upload_path: String,
    pub dropbox_auto_create_shareable_link: bool,
    pub dropbox_use_direct_link: bool,
    #[serde(rename = "FTPAccountList")]
    pub ftp_account_list: Vec<crate::ftp::FtpAccount>,
    #[serde(rename = "FTPSelectedImage")]
    pub ftp_selected_image: i32,
    #[serde(rename = "FTPSelectedText")]
    pub ftp_selected_text: i32,
    #[serde(rename = "FTPSelectedFile")]
    pub ftp_selected_file: i32,
    #[serde(rename = "OneDriveV2OAuth2Info")]
    pub onedrive_v2_oauth2_info: Option<OAuth2Info>,
    #[serde(rename = "OneDriveV2SelectedFolder")]
    pub onedrive_v2_selected_folder: OneDriveFileInfo,
    #[serde(rename = "OneDriveAutoCreateShareableLink")]
    pub onedrive_auto_create_shareable_link: bool,
    #[serde(rename = "OneDriveUseDirectLink")]
    pub onedrive_use_direct_link: bool,
    #[serde(rename = "GoogleDriveOAuth2Info")]
    pub google_drive_oauth2_info: Option<OAuth2Info>,
    pub google_drive_user_info: Option<OAuthUserInfo>,
    pub google_drive_is_public: bool,
    pub google_drive_direct_link: bool,
    pub google_drive_use_folder: bool,
    #[serde(rename = "GoogleDriveFolderID")]
    pub google_drive_folder_id: String,
    pub google_drive_selected_drive: GoogleDriveSharedDrive,
    #[serde(rename = "BoxOAuth2Info")]
    pub box_oauth2_info: Option<OAuth2Info>,
    pub box_selected_folder: BoxFileEntry,
    pub box_share: bool,
    pub box_share_access_level: BoxShareAccessLevel,
    #[serde(rename = "YouTubeOAuth2Info")]
    pub youtube_oauth2_info: Option<OAuth2Info>,
    #[serde(rename = "YouTubeUserInfo")]
    pub youtube_user_info: Option<OAuthUserInfo>,
    #[serde(rename = "YouTubePrivacyType")]
    pub youtube_privacy_type: YouTubeVideoPrivacy,
    #[serde(rename = "YouTubeUseShortenedLink")]
    pub youtube_use_shortened_link: bool,
    #[serde(rename = "YouTubeShowDialog")]
    pub youtube_show_dialog: bool,
    #[serde(rename = "GoogleCloudStorageOAuth2Info")]
    pub google_cloud_storage_oauth2_info: Option<OAuth2Info>,
    pub google_cloud_storage_user_info: Option<OAuthUserInfo>,
    pub google_cloud_storage_bucket: String,
    pub google_cloud_storage_domain: String,
    pub google_cloud_storage_object_prefix: String,
    pub google_cloud_storage_remove_extension_image: bool,
    pub google_cloud_storage_remove_extension_video: bool,
    pub google_cloud_storage_remove_extension_text: bool,
    #[serde(rename = "GoogleCloudStorageSetPublicACL")]
    pub google_cloud_storage_set_public_acl: bool,
    #[serde(rename = "BitlyOAuth2Info")]
    pub bitly_oauth2_info: Option<OAuth2Info>,
    pub bitly_domain: String,

    // Firebase Dynamic Links
    #[serde(rename = "FirebaseWebAPIKey")]
    pub firebase_web_api_key: String,
    pub firebase_dynamic_link_domain: String,
    pub firebase_is_short: bool,

    // Hastebin & text hosts
    pub hastebin_custom_domain: String,
    pub hastebin_syntax_highlighting: String,
    pub hastebin_use_file_extension: bool,
    pub pastebin_settings: PastebinSettings,
    #[serde(rename = "Paste_eeUserKey")]
    pub paste_ee_user_key: String,
    #[serde(rename = "Paste_eeEncryptPaste")]
    pub paste_ee_encrypt_paste: bool,
    pub upaste_user_key: String,
    pub upaste_is_public: bool,
    #[serde(rename = "OneTimeSecretAPIUsername")]
    pub one_time_secret_api_username: String,
    #[serde(rename = "OneTimeSecretAPIKey")]
    pub one_time_secret_api_key: String,
    pub pastie_is_public: bool,
    pub private_bin_settings: PrivateBinSettings,

    // Shared folder
    pub localhost_account_list: Vec<LocalhostAccount>,
    pub localhost_selected_images: i32,
    pub localhost_selected_text: i32,
    pub localhost_selected_files: i32,

    // Pomf
    pub pomf_uploader: PomfUploader,

    // Pushbullet
    pub pushbullet_settings: PushbulletSettings,

    // Email (SMTP)
    #[serde(deserialize_with = "de_null_default")]
    pub email_smtp_server: String,
    pub email_smtp_port: i32,
    #[serde(deserialize_with = "de_null_default")]
    pub email_from: String,
    #[serde(deserialize_with = "de_null_default")]
    pub email_password: String,
    pub email_remember_last_to: bool,
    #[serde(deserialize_with = "de_null_default")]
    pub email_last_to: String,
    #[serde(deserialize_with = "de_null_default")]
    pub email_default_subject: String,
    #[serde(deserialize_with = "de_null_default")]
    pub email_default_body: String,
    pub email_automatic_send: bool,
    #[serde(deserialize_with = "de_null_default")]
    pub email_automatic_send_to: String,

    // Other file hosts (UP-26)
    #[serde(rename = "PuushAPIKey", deserialize_with = "de_null_default")]
    pub puush_api_key: String,
    pub send_space_account_type: AccountType,
    #[serde(deserialize_with = "de_null_default")]
    pub send_space_username: String,
    #[serde(deserialize_with = "de_null_default")]
    pub send_space_password: String,
    #[serde(deserialize_with = "de_null_default")]
    pub mega_email: String,
    #[serde(deserialize_with = "de_null_default")]
    pub mega_password: String,
    #[serde(rename = "MegaSessionID", deserialize_with = "de_null_default")]
    pub mega_session_id: String,
    #[serde(deserialize_with = "de_null_default")]
    pub mega_master_key: String,
    pub mega_selected_folder: MegaFolderInfo,
    #[serde(deserialize_with = "de_null_default")]
    pub localhostr_email: String,
    #[serde(deserialize_with = "de_null_default")]
    pub localhostr_password: String,
    #[serde(rename = "LocalhostrDirectURL")]
    pub localhostr_direct_url: bool,
    #[serde(deserialize_with = "de_null_default")]
    pub media_fire_username: String,
    #[serde(deserialize_with = "de_null_default")]
    pub media_fire_password: String,
    #[serde(deserialize_with = "de_null_default")]
    pub media_fire_path: String,
    pub media_fire_use_long_link: bool,
    pub img_fish_settings: ImgFishSettings,
    pub lithiio_settings: LobFileSettings,
    #[serde(rename = "SulAPIKey", deserialize_with = "de_null_default")]
    pub sul_api_key: String,
    #[serde(deserialize_with = "de_null_default")]
    pub streamable_username: String,
    #[serde(deserialize_with = "de_null_default")]
    pub streamable_password: String,
    #[serde(rename = "StreamableUseDirectURL")]
    pub streamable_use_direct_url: bool,
    pub plik_settings: PlikSettings,

    // Amazon S3 & Lambda
    #[serde(rename = "AmazonS3Settings")]
    pub amazon_s3_settings: AmazonS3Settings,
    pub lambda_settings: LambdaSettings,

    // Azure Storage
    pub azure_storage_account_name: String,
    pub azure_storage_account_access_key: String,
    pub azure_storage_container: String,
    pub azure_storage_environment: String,
    pub azure_storage_custom_domain: String,
    pub azure_storage_upload_path: String,
    pub azure_storage_cache_control: String,

    // ownCloud / Nextcloud
    pub own_cloud_host: String,
    pub own_cloud_username: String,
    pub own_cloud_password: String,
    pub own_cloud_path: String,
    pub own_cloud_expiry_time: i32,
    pub own_cloud_create_share: bool,
    pub own_cloud_direct_link: bool,
    #[serde(rename = "OwnCloud81Compatibility")]
    pub own_cloud_81_compatibility: bool,
    pub own_cloud_use_preview_links: bool,
    #[serde(rename = "OwnCloudAppendFileNameToURL")]
    pub own_cloud_append_file_name_to_url: bool,
    pub own_cloud_auto_expire: bool,

    // Seafile
    #[serde(rename = "SeafileAPIURL")]
    pub seafile_api_url: String,
    pub seafile_auth_token: String,
    #[serde(rename = "SeafileRepoID")]
    pub seafile_repo_id: String,
    pub seafile_path: String,
    pub seafile_is_library_encrypted: bool,
    pub seafile_encrypted_library_password: String,
    #[serde(rename = "SeafileCreateShareableURL")]
    pub seafile_create_shareable_url: bool,
    #[serde(rename = "SeafileCreateShareableURLRaw")]
    pub seafile_create_shareable_url_raw: bool,
    pub seafile_share_days_to_expire: i32,
    pub seafile_share_password: String,
    pub seafile_acc_info_email: String,
    pub seafile_acc_info_usage: String,

    // Immich
    #[serde(rename = "ImmichURL")]
    pub immich_url: String,
    #[serde(rename = "ImmichAPIKey")]
    pub immich_api_key: String,
    pub immich_auto_create_shareable_link: bool,
    pub immich_show_metadata: bool,

    // Backblaze B2
    pub b2_application_key_id: String,
    pub b2_application_key: String,
    pub b2_bucket_name: String,
    pub b2_upload_path: String,
    pub b2_use_custom_url: bool,
    pub b2_custom_url: String,

    // URL shorteners
    #[serde(rename = "YourlsAPIURL")]
    pub yourls_api_url: String,
    pub yourls_signature: String,
    pub yourls_username: String,
    pub yourls_password: String,
    #[serde(rename = "PolrAPIHostname")]
    pub polr_api_hostname: String,
    #[serde(rename = "PolrAPIKey")]
    pub polr_api_key: String,
    pub polr_is_secret: bool,
    #[serde(rename = "PolrUseAPIv1")]
    pub polr_use_api_v1: bool,
    pub kutt_settings: KuttSettings,
    #[serde(rename = "ZeroWidthShortenerURL")]
    pub zero_width_shortener_url: String,
    pub zero_width_shortener_token: String,

    // Custom uploaders
    pub custom_uploaders_list: Vec<CustomUploaderItem>,
    pub custom_image_uploader_selected: i32,
    pub custom_text_uploader_selected: i32,
    pub custom_file_uploader_selected: i32,
    #[serde(rename = "CustomURLShortenerSelected")]
    pub custom_url_shortener_selected: i32,
    #[serde(rename = "CustomURLSharingServiceSelected")]
    pub custom_url_sharing_service_selected: i32,

    /// `SettingsBase.ApplicationVersion`.
    pub application_version: String,

    #[serde(flatten)]
    pub other: Map<String, Value>,

    /// The values the file held encrypted by legacy ShareX (`$DPAPIEncrypted$`), written back by `save` where the
    /// user did not change them. Not a setting: never serialized.
    #[serde(skip)]
    pub legacy_secrets: crate::legacy_secrets::LegacySecrets,

    /// The text format of the task that uploads (`TaskReferenceHelper.TextFormat`, from the task's
    /// `AdvancedSettings.TextFormat`), which Paste2 and Slexy send and Pastebin falls back to when its own is empty.
    /// Set per upload by the app; `"text"` otherwise, the task setting's default. Not a setting: never serialized.
    #[serde(skip)]
    pub task_text_format: String,

    /// The refreshes the uploads that run at the same time share, so that a rotating refresh token (Box) is
    /// refreshed once for a batch of uploads and the uploads that waited take the token it got (#1810). Every
    /// upload task copies the settings, and the copies share this one. Not a setting: never serialized.
    #[serde(skip)]
    pub refresh_coordinator: crate::oauth::coordinator::RefreshCoordinator,
}

impl std::fmt::Debug for UploadersConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use crate::oauth::redact_str;
        f.debug_struct("UploadersConfig")
            .field("imgur_account_type", &self.imgur_account_type)
            .field("imgur_oauth2_info", &self.imgur_oauth2_info)
            .field("image_shack_settings", &self.image_shack_settings)
            .field("flickr_oauth_info", &self.flickr_oauth_info)
            .field("flickr_settings", &self.flickr_settings)
            .field("chevereto_uploader", &self.chevereto_uploader)
            .field("vgyme_user_key", &redact_str(&self.vgyme_user_key))
            .field("gist_oauth2_info", &self.gist_oauth2_info)
            .field("dropbox_oauth2_info", &self.dropbox_oauth2_info)
            .field("ftp_account_list", &self.ftp_account_list)
            .field("onedrive_v2_oauth2_info", &self.onedrive_v2_oauth2_info)
            .field("google_drive_oauth2_info", &self.google_drive_oauth2_info)
            .field("box_oauth2_info", &self.box_oauth2_info)
            .field("youtube_oauth2_info", &self.youtube_oauth2_info)
            .field("google_cloud_storage_oauth2_info", &self.google_cloud_storage_oauth2_info)
            .field("bitly_oauth2_info", &self.bitly_oauth2_info)
            .field("firebase_web_api_key", &redact_str(&self.firebase_web_api_key))
            .field("pastebin_settings", &self.pastebin_settings)
            .field("paste_ee_user_key", &redact_str(&self.paste_ee_user_key))
            .field("upaste_user_key", &redact_str(&self.upaste_user_key))
            .field("one_time_secret_api_username", &self.one_time_secret_api_username)
            .field("one_time_secret_api_key", &redact_str(&self.one_time_secret_api_key))
            .field("private_bin_settings", &self.private_bin_settings)
            .field("localhost_account_list", &self.localhost_account_list)
            .field("pomf_uploader", &self.pomf_uploader)
            .field("pushbullet_settings", &self.pushbullet_settings)
            .field("email_smtp_server", &self.email_smtp_server)
            .field("email_from", &self.email_from)
            .field("email_password", &redact_str(&self.email_password))
            .field("puush_api_key", &redact_str(&self.puush_api_key))
            .field("send_space_username", &self.send_space_username)
            .field("send_space_password", &redact_str(&self.send_space_password))
            .field("mega_email", &self.mega_email)
            .field("mega_password", &redact_str(&self.mega_password))
            .field("mega_session_id", &redact_str(&self.mega_session_id))
            .field("mega_master_key", &redact_str(&self.mega_master_key))
            .field("localhostr_email", &self.localhostr_email)
            .field("localhostr_password", &redact_str(&self.localhostr_password))
            .field("media_fire_username", &self.media_fire_username)
            .field("media_fire_password", &redact_str(&self.media_fire_password))
            .field("img_fish_settings", &self.img_fish_settings)
            .field("lithiio_settings", &self.lithiio_settings)
            .field("sul_api_key", &redact_str(&self.sul_api_key))
            .field("streamable_username", &self.streamable_username)
            .field("streamable_password", &redact_str(&self.streamable_password))
            .field("plik_settings", &self.plik_settings)
            .field("amazon_s3_settings", &self.amazon_s3_settings)
            .field("lambda_settings", &self.lambda_settings)
            .field("azure_storage_account_name", &self.azure_storage_account_name)
            .field("azure_storage_account_access_key", &redact_str(&self.azure_storage_account_access_key))
            .field("own_cloud_host", &self.own_cloud_host)
            .field("own_cloud_username", &self.own_cloud_username)
            .field("own_cloud_password", &redact_str(&self.own_cloud_password))
            .field("seafile_api_url", &self.seafile_api_url)
            .field("seafile_auth_token", &redact_str(&self.seafile_auth_token))
            .field("seafile_encrypted_library_password", &redact_str(&self.seafile_encrypted_library_password))
            .field("seafile_share_password", &redact_str(&self.seafile_share_password))
            .field("immich_url", &self.immich_url)
            .field("immich_api_key", &redact_str(&self.immich_api_key))
            .field("b2_application_key_id", &self.b2_application_key_id)
            .field("b2_application_key", &redact_str(&self.b2_application_key))
            .field("yourls_api_url", &self.yourls_api_url)
            .field("yourls_signature", &redact_str(&self.yourls_signature))
            .field("yourls_password", &redact_str(&self.yourls_password))
            .field("polr_api_hostname", &self.polr_api_hostname)
            .field("polr_api_key", &redact_str(&self.polr_api_key))
            .field("kutt_settings", &self.kutt_settings)
            .field("zero_width_shortener_url", &self.zero_width_shortener_url)
            .field("zero_width_shortener_token", &redact_str(&self.zero_width_shortener_token))
            .field("custom_uploaders_count", &self.custom_uploaders_list.len())
            .field("application_version", &self.application_version)
            .field("other_len", &self.other.len())
            .field("legacy_secrets", &self.legacy_secrets)
            .finish_non_exhaustive()
    }
}

impl Default for UploadersConfig {
    fn default() -> Self {
        Self {
            imgur_account_type: AccountType::Anonymous,
            imgur_direct_link: true,
            imgur_thumbnail_type: ImgurThumbnailType::Medium_Thumbnail,
            imgur_use_gifv: true,
            imgur_oauth2_info: None,
            imgur_upload_selected_album: false,
            imgur_selected_album: None,
            imgur_album_list: None,
            image_shack_settings: ImageShackOptions::default(),
            flickr_oauth_info: None,
            flickr_settings: FlickrSettings::default(),
            chevereto_uploader: CheveretoUploader::default(),
            chevereto_direct_url: true,
            vgyme_user_key: String::new(),
            gist_oauth2_info: None,
            gist_publish_public: false,
            gist_raw_url: false,
            gist_custom_url: String::new(),
            dropbox_oauth2_info: None,
            dropbox_upload_path: "ShareX/%y/%mo".into(),
            dropbox_auto_create_shareable_link: true,
            dropbox_use_direct_link: false,
            ftp_account_list: Vec::new(),
            ftp_selected_image: 0,
            ftp_selected_text: 0,
            ftp_selected_file: 0,
            onedrive_v2_oauth2_info: None,
            onedrive_v2_selected_folder: OneDriveFileInfo::default(),
            onedrive_auto_create_shareable_link: true,
            onedrive_use_direct_link: false,
            google_drive_oauth2_info: None,
            google_drive_user_info: None,
            google_drive_is_public: true,
            google_drive_direct_link: false,
            google_drive_use_folder: false,
            google_drive_folder_id: String::new(),
            google_drive_selected_drive: GoogleDriveSharedDrive::default(),
            box_oauth2_info: None,
            box_selected_folder: BoxFileEntry::default(),
            box_share: true,
            box_share_access_level: BoxShareAccessLevel::Open,
            youtube_oauth2_info: None,
            youtube_user_info: None,
            youtube_privacy_type: YouTubeVideoPrivacy::Public,
            youtube_use_shortened_link: false,
            youtube_show_dialog: false,
            google_cloud_storage_oauth2_info: None,
            google_cloud_storage_user_info: None,
            google_cloud_storage_bucket: String::new(),
            google_cloud_storage_domain: String::new(),
            google_cloud_storage_object_prefix: "ShareX/%y/%mo".into(),
            google_cloud_storage_remove_extension_image: false,
            google_cloud_storage_remove_extension_video: false,
            google_cloud_storage_remove_extension_text: false,
            google_cloud_storage_set_public_acl: true,
            bitly_oauth2_info: None,
            bitly_domain: String::new(),
            firebase_web_api_key: String::new(),
            firebase_dynamic_link_domain: String::new(),
            firebase_is_short: false,
            hastebin_custom_domain: "https://hastebin.com".into(),
            hastebin_syntax_highlighting: "hs".into(),
            hastebin_use_file_extension: true,
            pastebin_settings: PastebinSettings::default(),
            paste_ee_user_key: String::new(),
            paste_ee_encrypt_paste: false,
            upaste_user_key: String::new(),
            upaste_is_public: false,
            one_time_secret_api_username: String::new(),
            one_time_secret_api_key: String::new(),
            pastie_is_public: false,
            private_bin_settings: PrivateBinSettings::default(),
            localhost_account_list: Vec::new(),
            localhost_selected_images: 0,
            localhost_selected_text: 0,
            localhost_selected_files: 0,
            pomf_uploader: PomfUploader::default(),
            pushbullet_settings: PushbulletSettings::default(),
            email_smtp_server: "smtp.gmail.com".into(),
            email_smtp_port: 587,
            email_from: "...@gmail.com".into(),
            email_password: String::new(),
            email_remember_last_to: true,
            email_last_to: String::new(),
            email_default_subject: "Sending email from ShareX".into(),
            email_default_body: "Screenshot is attached.".into(),
            email_automatic_send: false,
            email_automatic_send_to: String::new(),
            puush_api_key: String::new(),
            send_space_account_type: AccountType::Anonymous,
            send_space_username: String::new(),
            send_space_password: String::new(),
            mega_email: String::new(),
            mega_password: String::new(),
            mega_session_id: String::new(),
            mega_master_key: String::new(),
            mega_selected_folder: MegaFolderInfo::default(),
            localhostr_email: String::new(),
            localhostr_password: String::new(),
            localhostr_direct_url: true,
            media_fire_username: String::new(),
            media_fire_password: String::new(),
            media_fire_path: String::new(),
            media_fire_use_long_link: false,
            img_fish_settings: ImgFishSettings::default(),
            lithiio_settings: LobFileSettings::default(),
            sul_api_key: String::new(),
            streamable_username: String::new(),
            streamable_password: String::new(),
            streamable_use_direct_url: false,
            plik_settings: PlikSettings::default(),
            amazon_s3_settings: AmazonS3Settings::default(),
            lambda_settings: LambdaSettings::default(),
            azure_storage_account_name: String::new(),
            azure_storage_account_access_key: String::new(),
            azure_storage_container: String::new(),
            azure_storage_environment: "blob.core.windows.net".into(),
            azure_storage_custom_domain: String::new(),
            azure_storage_upload_path: String::new(),
            azure_storage_cache_control: String::new(),
            own_cloud_host: String::new(),
            own_cloud_username: String::new(),
            own_cloud_password: String::new(),
            own_cloud_path: "/".into(),
            own_cloud_expiry_time: 7,
            own_cloud_create_share: true,
            own_cloud_direct_link: false,
            own_cloud_81_compatibility: true,
            own_cloud_use_preview_links: false,
            own_cloud_append_file_name_to_url: false,
            own_cloud_auto_expire: false,
            seafile_api_url: String::new(),
            seafile_auth_token: String::new(),
            seafile_repo_id: String::new(),
            seafile_path: "/".into(),
            seafile_is_library_encrypted: false,
            seafile_encrypted_library_password: String::new(),
            seafile_create_shareable_url: true,
            seafile_create_shareable_url_raw: false,
            seafile_share_days_to_expire: 0,
            seafile_share_password: String::new(),
            seafile_acc_info_email: String::new(),
            seafile_acc_info_usage: String::new(),
            immich_url: String::new(),
            immich_api_key: String::new(),
            immich_auto_create_shareable_link: true,
            immich_show_metadata: false,
            b2_application_key_id: String::new(),
            b2_application_key: String::new(),
            b2_bucket_name: String::new(),
            b2_upload_path: "ShareX/%y/%mo".into(),
            b2_use_custom_url: false,
            b2_custom_url: "https://example.com".into(),
            yourls_api_url: "http://yoursite.com/yourls-api.php".into(),
            yourls_signature: String::new(),
            yourls_username: String::new(),
            yourls_password: String::new(),
            polr_api_hostname: String::new(),
            polr_api_key: String::new(),
            polr_is_secret: false,
            polr_use_api_v1: false,
            kutt_settings: KuttSettings::default(),
            zero_width_shortener_url: "https://api.zws.im".into(),
            zero_width_shortener_token: String::new(),
            custom_uploaders_list: Vec::new(),
            custom_image_uploader_selected: 0,
            custom_text_uploader_selected: 0,
            custom_file_uploader_selected: 0,
            custom_url_shortener_selected: 0,
            custom_url_sharing_service_selected: 0,
            application_version: String::new(),
            other: Map::new(),
            legacy_secrets: Default::default(),
            task_text_format: "text".into(),
            refresh_coordinator: Default::default(),
        }
    }
}

impl UploadersConfig {
    /// `UploadersConfigBackwardCompatibilityTasks`: the custom uploaders an older ShareX saved move to the current
    /// syntax ([`CustomUploaderItem::check_backward_compatibility`]). One too old to read, or with no version, is left
    /// as it is; ShareX ignores it silently, so it is only a debug line here, not a warning at every start.
    pub fn backward_compatibility(&mut self) {
        for item in &mut self.custom_uploaders_list {
            if let Err(e) = item.check_backward_compatibility() {
                log::debug!("{e}");
            }
        }
    }

    /// Loads `UploadersConfig.json` (with the fallbacks of `SettingsBase`), reading the values legacy ShareX saved
    /// encrypted ([`crate::legacy_secrets`]).
    pub fn load(path: &std::path::Path, backup_folder: Option<&std::path::Path>) -> Self {
        Self::load_reported(path, backup_folder).0
    }

    /// [`Self::load`], also saying whether the file itself could be read
    /// ([`sharex_core::settings::LoadReport`]).
    pub fn load_reported(
        path: &std::path::Path,
        backup_folder: Option<&std::path::Path>,
    ) -> (Self, sharex_core::settings::LoadReport) {
        sharex_core::settings::load_with_reported(path, backup_folder, |raw| Ok(Self::from_legacy_value(raw)?))
    }

    /// The settings of an `UploadersConfig.json` value: every `$DPAPIEncrypted$` value at an
    /// [`crate::legacy_secrets::ENCRYPTED_MEMBERS`] (`[JsonEncrypt]`) path is decrypted (Windows, the user that
    /// saved it) or emptied, and remembered so that [`Self::save`] writes it back unchanged.
    pub fn from_legacy_value(mut raw: Value) -> serde_json::Result<Self> {
        let found = crate::legacy_secrets::unprotect_tree(&mut raw, &crate::legacy_secrets::unprotect);
        let mut config: Self = serde_json::from_value(raw)?;
        if !found.is_empty() {
            let normalized = crate::legacy_secrets::legacy_value(&config)?;
            config.legacy_secrets = crate::legacy_secrets::LegacySecrets::build(&normalized, found);
            let (total, unreadable) = config.legacy_secrets.counts();
            log::info!("uploaders settings: {total} encrypted value(s), {unreadable} cannot be read here and must be entered again");
            for pointer in config.legacy_secrets.unreadable() {
                log::warn!("uploaders settings: the encrypted value at {pointer} cannot be read here");
            }
        }
        Ok(config)
    }

    /// Saves the settings to `path`.
    ///
    /// The file is locked while it is written, so that the command line and the app do not write it at the same time,
    /// and what another process wrote meanwhile is merged in: a save never writes back the id of a secret store entry
    /// that is gone (#1817).
    pub fn save(&mut self, path: &std::path::Path, backup_folder: Option<&std::path::Path>) -> anyhow::Result<()> {
        self.application_version = sharex_core::settings::SHAREX_VERSION.into();
        // The app holds its settings in memory for as long as it runs, so the lock is taken for the write and what
        // another process wrote meanwhile is merged in below.
        let _lock = crate::legacy_secrets::lock_settings(path);
        let merge = match crate::legacy_secrets::read_disk_value(path) {
            Some(disk) => crate::legacy_secrets::merge_disk_values(self, &disk),
            None => Default::default(),
        };
        if self.legacy_secrets.is_empty() && !crate::legacy_secrets::protects() {
            // The legacy file keeps its OAuth secrets and tokens, as C# ShareX writes them (SC-01).
            let _legacy = crate::oauth::legacy_file_guard();
            return sharex_core::settings::save_private(self, path, backup_folder);
        }
        let (file, refreshed) = crate::legacy_secrets::prepare_save(self)?;
        let _legacy = crate::oauth::legacy_file_guard();
        sharex_core::settings::save_private(&file, path, backup_folder)?;
        // A value kept in the secret store that changed was stored under a new id: the old entry goes.
        crate::legacy_secrets::forget_replaced(&self.legacy_secrets, &refreshed);
        // The ids the file on disk held at the values this copy replaced are gone with them.
        crate::legacy_secrets::forget_store_ids(&merge.replaced, &refreshed);
        self.legacy_secrets = refreshed;
        Ok(())
    }

    /// The settings as `UploadersConfig.json` holds them: the values the file held encrypted by legacy ShareX are
    /// the encrypted values again, unless the user changed them. On Windows the values C# saves encrypted are
    /// encrypted again, so a password or a token that was entered is never written in plain text. Serialize it with
    /// [`crate::oauth::legacy_file_guard`] held, as [`Self::save`] and the settings export do.
    pub fn as_saved(&self) -> serde_json::Result<Self> {
        if self.legacy_secrets.is_empty() && !crate::legacy_secrets::protects() {
            // Nothing to write back and nothing to encrypt: the settings as they are.
            return Ok(self.clone());
        }
        crate::legacy_secrets::as_saved(self)
    }

    /// The selected custom uploader of a kind, if the index is valid.
    pub fn custom_uploader(&self, selected: i32) -> Option<&CustomUploaderItem> {
        usize::try_from(selected).ok().and_then(|i| self.custom_uploaders_list.get(i))
    }
}

/// Reads the settings file, changes it with `edit` and writes it back, with the file locked the whole time (#1817):
/// the app cannot write it in between, and what another process wrote is merged in.
///
/// `edit` says whether the settings are to be written. It is given the report of the load, so that settings that came
/// from a backup or the defaults are not written over a file that could not be read.
pub fn edit_uploaders_config(
    path: &std::path::Path,
    backup_folder: Option<&std::path::Path>,
    edit: impl FnOnce(&mut UploadersConfig, &sharex_core::settings::LoadReport) -> bool,
) -> anyhow::Result<()> {
    let _lock = crate::legacy_secrets::lock_settings(path);
    let (mut config, report) = UploadersConfig::load_reported(path, backup_folder);
    if !edit(&mut config, &report) {
        return Ok(());
    }
    config.save(path, backup_folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_with_encrypted_values_loads_without_them_and_saves_them_back() {
        let dir = std::env::temp_dir().join(format!("sharex-uploaders-dpapi-{}-{}", std::process::id(), fastrand::u64(..)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("UploadersConfig.json");
        let blob = "$DPAPIEncrypted$AQAAANCMnd8BFdERjHoAwE/Cl+sBAAAA";
        let text = format!(
            r#"{{"MegaEmail":"a@b.c","MegaPassword":"{blob}","FTPAccountList":[{{"Name":"a","Host":"h","Password":"{blob}"}}],"EmailPassword":"{blob}"}}"#
        );
        std::fs::write(&path, &text).unwrap();
        let mut cfg = UploadersConfig::load(&path, None);
        if !cfg!(windows) {
            // Nothing encrypted is kept in memory, where it could be sent.
            assert_eq!(cfg.mega_password, "");
            assert_eq!(cfg.ftp_account_list[0].password.as_deref(), Some(""));
            assert_eq!(cfg.legacy_secrets.counts(), (3, 3));
            assert!(!format!("{cfg:?}").contains("AQAAANCM"));
        }
        assert_eq!(UploadersConfig::from_legacy_value(serde_json::from_str(sharex_core::settings::strip_bom(&text)).unwrap()).unwrap(), cfg);
        cfg.email_password = "entered again".into();
        cfg.save(&path, None).unwrap();
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["MegaPassword"], blob);
        assert_eq!(saved["FTPAccountList"][0]["Password"], blob);
        if cfg!(windows) {
            // The value that was entered is encrypted, as C# writes it.
            let written = saved["EmailPassword"].as_str().unwrap();
            assert!(written.starts_with("$DPAPIEncrypted$"), "{written}");
            assert!(!written.contains("entered again"), "{written}");
        } else {
            assert_eq!(saved["EmailPassword"], "entered again");
        }
        assert_eq!(saved["MegaEmail"], "a@b.c");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The file that holds the passwords and tokens is readable by its owner only.
    #[cfg(unix)]
    #[test]
    fn the_uploaders_config_file_is_readable_by_its_owner_only() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = std::env::temp_dir().join(format!("sharex-uploaders-mode-{}-{}", std::process::id(), fastrand::u64(..)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("UploadersConfig.json");
        let backup = dir.join("Backup");
        let mut cfg = UploadersConfig {
            mega_password: "secret".into(),
            ..Default::default()
        };
        cfg.save(&path, Some(&backup)).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "the file another user can read");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// On Windows the values C# saves encrypted are encrypted again, so the file holds no password in plain text and
    /// C# ShareX can read it.
    #[cfg(windows)]
    #[test]
    fn the_saved_file_holds_no_password_in_plain_text() {
        let dir = std::env::temp_dir().join(format!("sharex-uploaders-plain-{}-{}", std::process::id(), fastrand::u64(..)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("UploadersConfig.json");
        let mut cfg = UploadersConfig::default();
        cfg.mega_password = "the password".into();
        cfg.ftp_account_list.push(crate::ftp::FtpAccount::default());
        cfg.ftp_account_list[0].password = Some("the ftp password".into());
        cfg.save(&path, None).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("the password"), "the password is in plain text");
        assert!(!text.contains("the ftp password"), "the ftp password is in plain text");
        assert!(text.contains("$DPAPIEncrypted$"), "no value is encrypted");
        // The file reads back: the values are decrypted again.
        let loaded = UploadersConfig::load(&path, None);
        assert_eq!(loaded.mega_password, "the password");
        assert_eq!(loaded.ftp_account_list[0].password.as_deref(), Some("the ftp password"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn image_host_settings_defaults_and_serde_roundtrip() {
        let mut cfg = UploadersConfig::default();
        assert_eq!(cfg.image_shack_settings.thumbnail_width, 256);
        assert_eq!(cfg.image_shack_settings.thumbnail_height, 0);
        assert!(!cfg.image_shack_settings.is_public);
        assert!(cfg.flickr_settings.direct_link);
        assert!(cfg.chevereto_direct_url);
        assert!(cfg.vgyme_user_key.is_empty());

        cfg.image_shack_settings = ImageShackOptions {
            username: Some("alice".into()),
            password: Some("pw".into()),
            is_public: true,
            auth_token: Some("tok123".into()),
            thumbnail_width: 320,
            thumbnail_height: 240,
        };
        cfg.flickr_settings = FlickrSettings {
            direct_link: false,
            title: Some("Shot".into()),
            description: Some("Desc".into()),
            tags: Some("sharex rust".into()),
            is_public: Some("1".into()),
            is_friend: Some("0".into()),
            is_family: Some("0".into()),
            safety_level: Some("1".into()),
            content_type: Some("2".into()),
            hidden: Some("1".into()),
        };
        cfg.chevereto_uploader = CheveretoUploader {
            upload_url: Some("https://img.example.com/api/1/upload".into()),
            api_key: Some("chev-key".into()),
        };
        cfg.chevereto_direct_url = false;
        cfg.vgyme_user_key = "vgy-key".into();

        let json = serde_json::to_value(&cfg).unwrap();
        assert_eq!(json["ImageShackSettings"]["Auth_token"], "tok123");
        assert_eq!(json["CheveretoUploader"]["UploadURL"], "https://img.example.com/api/1/upload");
        assert_eq!(json["CheveretoUploader"]["APIKey"], "chev-key");
        assert_eq!(json["CheveretoDirectURL"], false);
        assert_eq!(json["VgymeUserKey"], "vgy-key");

        let decoded: UploadersConfig = serde_json::from_value(json).unwrap();
        assert_eq!(decoded, cfg);
    }

    #[test]
    fn image_host_settings_handle_null_strings() {
        let raw = serde_json::json!({
            "CheveretoUploader": { "UploadURL": null, "APIKey": null },
            "VgymeUserKey": null
        });
        let cfg: UploadersConfig = serde_json::from_value(raw).unwrap();
        assert_eq!(cfg.chevereto_uploader.upload_url, None);
        assert_eq!(cfg.chevereto_uploader.api_key, None);
        assert_eq!(cfg.vgyme_user_key, "");
    }

    #[test]
    fn uploaders_config_debug_redacts_plaintext_credentials_and_tokens() {
        let canary = "SUPER_SECRET_CANARY_98765";
        let mut raw = crate::legacy_secrets::legacy_value(&UploadersConfig::default()).unwrap();
        for path in crate::legacy_secrets::ENCRYPTED_MEMBERS {
            let mut cur = &mut raw;
            for (i, &seg) in path.iter().enumerate() {
                let last = i + 1 == path.len();
                if last {
                    cur[seg] = Value::String(canary.into());
                } else if path[i + 1] == "*" {
                    cur = cur.as_object_mut().unwrap().entry(seg).or_insert_with(|| serde_json::json!([{}]));
                    if cur.as_array().is_none_or(Vec::is_empty) {
                        *cur = serde_json::json!([{}]);
                    }
                    cur = &mut cur[0];
                } else if seg != "*" {
                    cur = cur.as_object_mut().unwrap().entry(seg).or_insert_with(|| serde_json::json!({}));
                    if cur.is_null() {
                        *cur = serde_json::json!({});
                    }
                }
            }
        }
        let mut cfg: UploadersConfig = serde_json::from_value(raw).unwrap();
        cfg.image_shack_settings.auth_token = Some(canary.into());
        cfg.zero_width_shortener_token = canary.into();
        cfg.dropbox_oauth2_info.get_or_insert_with(OAuth2Info::default).client_secret = canary.into();
        if let Some(flickr) = &mut cfg.flickr_oauth_info {
            flickr.consumer_secret = canary.into();
            flickr.consumer_private_key = canary.into();
        }
        cfg.other.insert("UnknownSecret".into(), Value::String(canary.into()));

        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains(canary), "UploadersConfig Debug leaked secret: {dbg}");
        assert!(dbg.contains("<redacted>"));
    }
}
