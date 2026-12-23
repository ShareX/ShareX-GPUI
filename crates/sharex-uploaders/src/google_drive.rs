//! Google Drive API v3 OAuth 2.0 file uploader (`ShareX.UploadersLib/FileUploaders/GoogleDrive.cs`).

use crate::UploadData;
use crate::config::UploadersConfig;
use crate::http::{self, Body, Job, Method};
use crate::oauth::oauth2::{self, OAuth2ClientConfig};
use crate::oauth::{OAuth2Info, google_oauth2_config};
use crate::result::UploadResult;
use crate::url;
use serde::{Deserialize, Serialize};

pub const API_BASE: &str = "https://www.googleapis.com";
pub const SCOPE: &str = "https://www.googleapis.com/auth/drive.file https://www.googleapis.com/auth/userinfo.profile";

/// Returns the standard Google OAuth 2.0 client configuration for Google Drive.
pub fn oauth2_config() -> OAuth2ClientConfig {
    google_oauth2_config(SCOPE)
}

/// `GoogleDrivePermissionRole`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoogleDrivePermissionRole {
    Owner,
    Reader,
    Writer,
    Organizer,
    Commenter,
}

impl GoogleDrivePermissionRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Reader => "reader",
            Self::Writer => "writer",
            Self::Organizer => "organizer",
            Self::Commenter => "commenter",
        }
    }
}

/// `GoogleDrivePermissionType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoogleDrivePermissionType {
    User,
    Group,
    Domain,
    Anyone,
}

impl GoogleDrivePermissionType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Group => "group",
            Self::Domain => "domain",
            Self::Anyone => "anyone",
        }
    }
}

/// `GoogleDriveFile`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GoogleDriveFile {
    pub id: String,
    #[serde(rename = "webViewLink")]
    pub web_view_link: String,
    #[serde(rename = "webContentLink")]
    pub web_content_link: String,
    pub name: String,
    pub description: String,
}

/// Builds the JSON metadata payload for a Google Drive multipart upload (`GoogleDrive.GetMetadata`).
pub fn get_metadata(name: &str, parent_id: &str, drive_id: &str) -> String {
    let effective_parent = if parent_id.is_empty() { drive_id } else { parent_id };
    if !effective_parent.is_empty() {
        serde_json::json!({
            "name": name,
            "driveId": drive_id,
            "parents": [effective_parent],
        })
        .to_string()
    } else {
        serde_json::json!({
            "name": name,
        })
        .to_string()
    }
}

/// Strips the `export` query parameter from `webContentLink` for direct links (`GoogleDrive.UploadCoreAsync`).
pub fn direct_link_url(web_content_link: &str) -> String {
    if web_content_link.is_empty() {
        return String::new();
    }
    let left_part = url::remove_query(web_content_link);
    let kept: Vec<(String, String)> = url::parse_query(web_content_link)
        .into_iter()
        .filter(|(k, _)| !k.eq_ignore_ascii_case("export"))
        .collect();
    url::with_query(left_part, &kept)
}

/// Grants permissions on a Google Drive file against a configurable API base URL, for tests.
#[allow(clippy::too_many_arguments)]
pub fn set_permissions_at(
    job: &Job,
    errors: &mut Vec<String>,
    auth: &mut OAuth2Info,
    file_id: &str,
    role: GoogleDrivePermissionRole,
    perm_type: GoogleDrivePermissionType,
    allow_file_discovery: bool,
    api_base: &str,
) -> bool {
    let oauth_cfg = oauth2::google_oauth2_config_at(SCOPE, api_base);
    let Some(bearer) = oauth2::authorized_bearer(job, errors, Some(auth), &oauth_cfg, "Google Drive") else {
        return false;
    };
    let endpoint = format!(
        "{}/drive/v3/files/{}/permissions?supportsAllDrives=true",
        api_base.trim_end_matches('/'),
        url::url_encode(file_id, false)
    );
    let body = serde_json::json!({
        "role": role.as_str(),
        "type": perm_type.as_str(),
        "allowFileDiscovery": allow_file_discovery,
    })
    .to_string()
    .into_bytes();
    http::request(job, errors, Method::Post, &endpoint, &[bearer], Body::json(body))
        .is_some_and(|r| r.is_success())
}

/// Uploads `data` as `file_name` to Google Drive (`GoogleDrive.UploadCoreAsync`).
pub fn upload(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    // The refreshed token goes back to the caller to store (#1799).
    crate::oauth::refreshed::upload_refreshing(crate::oauth::OAuthAccount::GoogleDrive, config, |auth| upload_with_auth(job, config, auth, data, file_name))
}

/// Uploads to Google Drive with an explicit mutable [`OAuth2Info`] so refreshed tokens can be persisted.
pub fn upload_with_auth(
    job: &Job,
    config: &UploadersConfig,
    auth: Option<&mut OAuth2Info>,
    data: UploadData,
    file_name: &str,
) -> UploadResult {
    upload_at(job, config, auth, data, file_name, API_BASE)
}

/// Uploads to Google Drive against a configurable API base URL, for tests.
pub fn upload_at(
    job: &Job,
    config: &UploadersConfig,
    auth: Option<&mut OAuth2Info>,
    data: UploadData,
    file_name: &str,
    api_base: &str,
) -> UploadResult {
    let oauth_cfg = oauth2::google_oauth2_config_at(SCOPE, api_base);
    upload_with_oauth_at(job, config, auth, &oauth_cfg, data, file_name, api_base)
}

/// Uploads to Google Drive with explicit [`OAuth2ClientConfig`] and API base URL, for tests.
pub fn upload_with_oauth_at(
    job: &Job,
    config: &UploadersConfig,
    mut auth: Option<&mut OAuth2Info>,
    oauth_cfg: &OAuth2ClientConfig,
    data: UploadData,
    file_name: &str,
    api_base: &str,
) -> UploadResult {
    let mut result = UploadResult::default();
    let Some(bearer) = oauth2::authorized_bearer(job, &mut result.errors, auth.as_deref_mut(), oauth_cfg, "Google Drive") else {
        return result;
    };

    let folder_id = if config.google_drive_use_folder {
        config.google_drive_folder_id.as_str()
    } else {
        ""
    };
    let drive_id = config.google_drive_selected_drive.id.as_str();
    let metadata = get_metadata(file_name, folder_id, drive_id);

    let upload_url = format!(
        "{}/upload/drive/v3/files?uploadType=multipart&fields=id,webViewLink,webContentLink&supportsAllDrives=true",
        api_base.trim_end_matches('/')
    );
    let body = Body::multipart_related(metadata, file_name, data);
    let Some(resp) = http::request(job, &mut result.errors, Method::Post, &upload_url, &[bearer], body) else {
        return result;
    };

    result.set_response(&resp);
    if !resp.is_success() {
        result.response_info = Some(resp);
        return result;
    }
    result.response_info = Some(resp);

    let Ok(upload) = serde_json::from_str::<GoogleDriveFile>(&result.response) else {
        return result;
    };
    result.is_success = true;

    if config.google_drive_is_public
        && !upload.id.is_empty()
        && let Some(oauth) = auth
    {
        let meta_job = job.without_progress();
        let _ = set_permissions_at(
            &meta_job,
            &mut result.errors,
            oauth,
            &upload.id,
            GoogleDrivePermissionRole::Reader,
            GoogleDrivePermissionType::Anyone,
            false,
            api_base,
        );
    }

    result.url = if config.google_drive_direct_link {
        direct_link_url(&upload.web_content_link)
    } else {
        upload.web_view_link
    };

    result
}
