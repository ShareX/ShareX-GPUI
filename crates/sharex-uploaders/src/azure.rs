//! Azure Blob Storage uploader (`ShareX.UploadersLib/FileUploaders/AzureStorage.cs`).

use crate::UploadData;
use crate::config::UploadersConfig;
use crate::crypto;
use crate::http::{self, Body, Job, Method};
use crate::result::UploadResult;
use crate::url;
use base64::Engine as _;
use sharex_core::name_parser::{NameParser, NameParserType};
use sharex_l10n::{tr, uploaders as s};

/// From 2019-12-12 on a single request takes 5000 MiB; before it, 256.
pub const API_VERSION: &str = "2019-12-12";
pub const DEFAULT_ENVIRONMENT: &str = "blob.core.windows.net";

/// The signed headers and canonical string-to-sign for an Azure Blob Storage `PUT` request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedPutRequest {
    pub string_to_sign: String,
    pub authorization: String,
    pub headers: Vec<(String, String)>,
}

/// Computes the percent-encoded blob path (`AzureStorage.GetUploadPath`).
pub fn get_upload_path(upload_path_template: &str, file_name: &str) -> String {
    let raw = if !upload_path_template.is_empty() {
        let trimmed = upload_path_template.trim_matches('/');
        let parsed = NameParser::parse_with(NameParserType::FilePath, trimmed);
        url::combine(&parsed, file_name)
    } else {
        file_name.to_string()
    };
    url::url_encode(&raw, false)
}

/// Builds the Azure Blob Storage request URL (`is_request = true`) or public result URL (`is_request = false`)
/// matching `AzureStorage.GenerateURL`.
pub fn generate_url(config: &UploadersConfig, upload_path: &str, is_request: bool) -> String {
    let environment = if config.azure_storage_environment.is_empty() {
        DEFAULT_ENVIRONMENT
    } else {
        &config.azure_storage_environment
    };

    if !is_request && !config.azure_storage_custom_domain.is_empty() {
        let combined = url::combine(&config.azure_storage_custom_domain, upload_path);
        url::fix_prefix(&combined)
    } else if !is_request && config.azure_storage_container == "$root" {
        format!("https://{}.{environment}/{upload_path}", config.azure_storage_account_name)
    } else {
        format!("https://{}.{environment}/{}/{upload_path}", config.azure_storage_account_name, config.azure_storage_container)
    }
}

/// Builds the settings preview URL (`AzureStorage.GetPreviewURL`).
pub fn get_preview_url(config: &UploadersConfig) -> String {
    let upload_path = get_upload_path(&config.azure_storage_upload_path, "example.png");
    generate_url(config, &upload_path, false)
}

/// Signs an Azure Blob Storage `Put Blob` (`BlockBlob`) request using SharedKey (`HMAC-SHA256`),
/// matching `AzureStorage.GenerateStringToSign` and `AzureStorage.HashRequest`.
#[allow(clippy::too_many_arguments)]
pub fn sign_put_request(
    account_name: &str,
    access_key_b64: &str,
    container: &str,
    upload_path: &str,
    content_length: u64,
    content_type: &str,
    cache_control: &str,
    date_rfc1123: &str,
) -> Result<SignedPutRequest, String> {
    let cleaned_key: String = access_key_b64.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let key_bytes = base64::engine::general_purpose::STANDARD
        .decode(cleaned_key)
        .map_err(|e| tr(s::AzureStorage_Invalid_access_key).replace("{0}", &e.to_string()))?;

    let mut headers = vec![
        ("x-ms-date".to_string(), date_rfc1123.to_string()),
        ("x-ms-version".to_string(), API_VERSION.to_string()),
        ("x-ms-blob-type".to_string(), "BlockBlob".to_string()),
    ];

    let mut canonicalized_headers = format!("x-ms-blob-type:BlockBlob\nx-ms-date:{date_rfc1123}\nx-ms-version:{API_VERSION}\n");
    if !cache_control.is_empty() {
        headers.push(("x-ms-blob-cache-control".to_string(), cache_control.to_string()));
        canonicalized_headers = format!("x-ms-blob-cache-control:{cache_control}\n{canonicalized_headers}");
    }

    let canonicalized_resource = format!("/{account_name}/{container}/{upload_path}");
    // In Azure Storage API 2015-02-21 and later, zero Content-Length must be signed as an empty string.
    let content_length_str = if content_length == 0 { String::new() } else { content_length.to_string() };

    let string_to_sign = format!(
        "PUT\n\n\n{content_length_str}\n\n{content_type}\n\n\n\n\n\n\n{canonicalized_headers}{canonicalized_resource}"
    );

    let mac = crypto::hmac_sha256(&key_bytes, string_to_sign.as_bytes());
    let signature = base64::engine::general_purpose::STANDARD.encode(mac);
    let authorization = format!("SharedKey {account_name}:{signature}");
    headers.push(("Authorization".to_string(), authorization.clone()));

    Ok(SignedPutRequest { string_to_sign, authorization, headers })
}

/// Uploads `data` as `file_name` to Azure Blob Storage (`AzureStorage.UploadCoreAsync`).
pub fn upload(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    upload_inner(job, config, data, file_name, None, crypto::unix_now_secs())
}

/// Same as [`upload`] with an explicit base request URL and UTC timestamp, for tests and local emulators.
pub fn upload_to(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str, request_base_url: &str, unix_secs: i64) -> UploadResult {
    upload_inner(job, config, data, file_name, Some(request_base_url), unix_secs)
}

fn upload_inner(
    job: &Job,
    config: &UploadersConfig,
    data: UploadData,
    file_name: &str,
    request_base_url: Option<&str>,
    unix_secs: i64,
) -> UploadResult {
    let mut result = UploadResult::default();

    if config.azure_storage_account_name.is_empty() {
        result.errors.push(tr(s::AzureStorage_Account_name_must_not_be_empty).to_string());
    }
    if config.azure_storage_account_access_key.is_empty() {
        result.errors.push(tr(s::AzureStorage_Access_key_must_not_be_empty).to_string());
    }
    if config.azure_storage_container.is_empty() {
        result.errors.push(tr(s::AzureStorage_Container_must_not_be_empty).to_string());
    }
    if !result.errors.is_empty() {
        return result;
    }

    let date = crypto::format_rfc1123(unix_secs);
    let upload_path = get_upload_path(&config.azure_storage_upload_path, file_name);
    let request_url = match request_base_url {
        Some(base) => format!("{}/{}/{upload_path}", base.trim_end_matches('/'), config.azure_storage_container),
        None => generate_url(config, &upload_path, true),
    };
    let result_url = generate_url(config, &upload_path, false);
    job.early_url_known(&result_url);
    let content_type = http::mime_type(file_name);

    let signed = match sign_put_request(
        &config.azure_storage_account_name,
        &config.azure_storage_account_access_key,
        &config.azure_storage_container,
        &upload_path,
        data.len(),
        &content_type,
        &config.azure_storage_cache_control,
        &date,
    ) {
        Ok(s) => s,
        Err(e) => {
            result.errors.push(e);
            return result;
        }
    };

    let response = http::request(
        job,
        &mut result.errors,
        Method::Put,
        &request_url,
        &signed.headers,
        Body::Stream { data, content_type: Some(content_type) },
    );

    if let Some(resp) = response {
        result.set_response(&resp);
        if resp.is_success() {
            result.is_success = true;
            result.url = result_url;
            return result;
        }
    }

    if !job.is_cancelled() {
        result.errors.push(tr(s::UploaderErrors_Upload_failed).to_string());
    }
    result
}
