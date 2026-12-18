//! Google Cloud Storage JSON API v1 OAuth 2.0 uploader (`ShareX.UploadersLib/FileUploaders/GoogleCloudStorage.cs`).

use crate::UploadData;
use crate::config::UploadersConfig;
use crate::http::{self, Body, Job, Method};
use crate::oauth::oauth2::{self, OAuth2ClientConfig};
use crate::oauth::{OAuth2Info, google_oauth2_config};
use crate::result::UploadResult;
use crate::services::invalid_config;
use crate::url;
use serde::{Deserialize, Serialize};
use sharex_core::name_parser::{NameParser, NameParserType};
use std::path::Path;

pub const API_BASE: &str = "https://www.googleapis.com";
pub const SCOPE: &str = "https://www.googleapis.com/auth/devstorage.read_write https://www.googleapis.com/auth/userinfo.profile";

/// Returns the standard Google OAuth 2.0 client configuration for Google Cloud Storage.
pub fn oauth2_config() -> OAuth2ClientConfig {
    google_oauth2_config(SCOPE)
}

#[derive(Debug, Deserialize)]
#[serde(default)]
#[derive(Default)]
struct GoogleCloudStorageResponse {
    name: String,
}

#[derive(Debug, Serialize)]
struct GoogleCloudStorageAcl<'a> {
    entity: &'a str,
    role: &'a str,
}

#[derive(Debug, Serialize)]
struct GoogleCloudStorageMetadata<'a> {
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    acl: Option<Vec<GoogleCloudStorageAcl<'a>>>,
}

/// Computes the GCS object name from `ObjectPrefix` and extension-removal settings (`GoogleCloudStorage.GetUploadPath`).
pub fn get_upload_path(config: &UploadersConfig, file_name: &str) -> String {
    let prefix = config.google_cloud_storage_object_prefix.trim_matches('/');
    let parsed_prefix = NameParser::parse_with(NameParserType::FilePath, prefix);
    let p = Path::new(file_name);
    let strip_ext = (config.google_cloud_storage_remove_extension_image && sharex_core::files::is_image_file(p))
        || (config.google_cloud_storage_remove_extension_text && sharex_core::files::is_text_file(p))
        || (config.google_cloud_storage_remove_extension_video && sharex_core::files::is_video_file(p));
    let final_name = if strip_ext {
        p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| file_name.to_string())
    } else {
        file_name.to_string()
    };
    url::combine(&parsed_prefix, &final_name)
}

/// Builds the public URL for `upload_path` (`GoogleCloudStorage.GenerateURL`).
pub fn generate_url(bucket: &str, domain: &str, upload_path: &str) -> String {
    if bucket.is_empty() {
        return String::new();
    }
    let base = if domain.is_empty() {
        url::combine("storage.googleapis.com", bucket)
    } else {
        domain.to_string()
    };
    let encoded_path = url::url_encode_path(upload_path);
    let combined = url::combine(&base, &encoded_path);
    url::fix_prefix(&combined)
}

/// Builds the settings preview URL for `"example.png"` (`GoogleCloudStorage.GetPreviewURL`).
pub fn get_preview_url(config: &UploadersConfig) -> String {
    let upload_path = get_upload_path(config, "example.png");
    generate_url(&config.google_cloud_storage_bucket, &config.google_cloud_storage_domain, &upload_path)
}

/// Builds the serialized JSON metadata payload for a GCS multipart upload.
pub fn build_metadata(upload_path: &str, set_public_acl: bool) -> String {
    let metadata = GoogleCloudStorageMetadata {
        name: upload_path,
        acl: set_public_acl.then(|| {
            vec![GoogleCloudStorageAcl {
                entity: "allUsers",
                role: "READER",
            }]
        }),
    };
    serde_json::to_string(&metadata).unwrap_or_default()
}

/// Uploads `data` as `file_name` to Google Cloud Storage (`GoogleCloudStorage.UploadCoreAsync`).
pub fn upload(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    // The refreshed token goes back to the caller to store (#1799).
    crate::oauth::refreshed::upload_refreshing(crate::oauth::OAuthAccount::GoogleCloudStorage, config, |auth| upload_with_auth(job, config, auth, data, file_name))
}

/// Uploads to Google Cloud Storage with an explicit mutable [`OAuth2Info`] so refreshed tokens can be persisted.
pub fn upload_with_auth(
    job: &Job,
    config: &UploadersConfig,
    auth: Option<&mut OAuth2Info>,
    data: UploadData,
    file_name: &str,
) -> UploadResult {
    upload_at(job, config, auth, data, file_name, API_BASE)
}

/// Uploads to Google Cloud Storage against a configurable API base URL, for tests.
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

/// Uploads to Google Cloud Storage with explicit [`OAuth2ClientConfig`] and API base URL, for tests.
pub fn upload_with_oauth_at(
    job: &Job,
    config: &UploadersConfig,
    auth: Option<&mut OAuth2Info>,
    oauth_cfg: &OAuth2ClientConfig,
    data: UploadData,
    file_name: &str,
    api_base: &str,
) -> UploadResult {
    let mut result = UploadResult::default();
    let Some(info) = auth else {
        result.errors.push(crate::services::login_required("Google Cloud Storage"));
        return result;
    };
    if !oauth2::ensure_authorized(job, &mut result.errors, info, oauth_cfg, Some("Google Cloud Storage")) {
        return result;
    }
    if config.google_cloud_storage_bucket.trim().is_empty() {
        result.errors.push(invalid_config(sharex_core::destinations::FILE_DESTINATIONS.describe("GoogleCloudStorage")));
        return result;
    }
    let Some(bearer) = info.bearer_header() else {
        result.errors.push(crate::services::login_required("Google Cloud Storage"));
        return result;
    };

    let upload_path = get_upload_path(config, file_name);
    job.early_url_known(&generate_url(&config.google_cloud_storage_bucket, &config.google_cloud_storage_domain, &upload_path));
    let metadata = build_metadata(&upload_path, config.google_cloud_storage_set_public_acl);

    let upload_url = format!(
        "{}/upload/storage/v1/b/{}/o?uploadType=multipart&fields=name",
        api_base.trim_end_matches('/'),
        url::url_encode(&config.google_cloud_storage_bucket, false)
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

    let Ok(parsed) = serde_json::from_str::<GoogleCloudStorageResponse>(&result.response) else {
        return result;
    };
    result.is_success = true;
    let object_name = if parsed.name.is_empty() { upload_path.as_str() } else { parsed.name.as_str() };
    result.url = generate_url(&config.google_cloud_storage_bucket, &config.google_cloud_storage_domain, object_name);
    result
}
