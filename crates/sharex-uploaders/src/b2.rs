//! Backblaze B2 Cloud Storage uploader (`ShareX.UploadersLib/FileUploaders/BackblazeB2.cs`).

use crate::UploadData;
use crate::config::UploadersConfig;
use crate::http::{self, Body, Job, Method, ResponseInfo};
use crate::result::UploadResult;
use crate::services::invalid_config;
use crate::url;
use serde::Deserialize;
use sharex_core::name_parser::{NameParser, NameParserType};
use sharex_l10n::{tr, uploaders as s};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const B2_AUTHORIZE_URL: &str = "https://api.backblazeb2.com/b2api/v1/b2_authorize_account";
const B2_LIST_BUCKETS_PATH: &str = "/b2api/v1/b2_list_buckets";
const B2_GET_UPLOAD_URL_PATH: &str = "/b2api/v1/b2_get_upload_url";
const APPLICATION_JSON: &str = "application/json; charset=utf-8";
const MAX_TRIES: u32 = 5;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct B2Allowed {
    capabilities: Option<Vec<String>>,
    bucket_id: Option<String>,
    name_prefix: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct B2Authorization {
    account_id: String,
    api_url: String,
    authorization_token: String,
    download_url: String,
    allowed: Option<B2Allowed>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct B2UploadUrl {
    upload_url: String,
    authorization_token: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct B2UploadResponse {
    file_name: String,
}

#[derive(Debug, Deserialize)]
struct B2Error {
    status: i32,
    code: Option<String>,
    message: Option<String>,
}

#[derive(Debug, Deserialize)]
struct B2ListBucketsResponse {
    buckets: Option<Vec<B2Bucket>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct B2Bucket {
    bucket_id: String,
    bucket_name: String,
}

/// Uploads `data` as `file_name` to Backblaze B2 (`BackblazeB2.UploadCoreAsync`).
pub fn upload(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    upload_with_endpoint(job, config, data, file_name, B2_AUTHORIZE_URL, true)
}

/// Same as [`upload`] with a configurable authorize endpoint and backoff toggle, for tests.
pub fn upload_with_endpoint(
    job: &Job,
    config: &UploadersConfig,
    data: UploadData,
    file_name: &str,
    authorize_url: &str,
    backoff: bool,
) -> UploadResult {
    let mut result = UploadResult::default();
    if config.b2_application_key_id.trim().is_empty() || config.b2_application_key.trim().is_empty() {
        result.errors.push(invalid_config(sharex_core::destinations::FILE_DESTINATIONS.describe("BackblazeB2")));
        return result;
    }

    let parsed_upload_path = NameParser::parse_with(NameParserType::FilePath, &config.b2_upload_path);
    let destination_path = url::combine(&parsed_upload_path, file_name);
    let meta_job = job.without_progress();

    // Step 1: authorize account / application key.
    let auth = match authorize(&meta_job, authorize_url, &config.b2_application_key_id, &config.b2_application_key) {
        Ok(auth) => auth,
        Err(err) => {
            if !job.is_cancelled() {
                result.errors.push(tr(s::BackblazeB2_Could_not_authenticate).replace("{0}", &err));
            }
            return result;
        }
    };

    // Step 1.25: determine bucket ID (present on bucket-scoped application keys; otherwise look up by name).
    let bucket_id = match auth.allowed.as_ref().and_then(|a| a.bucket_id.clone()) {
        Some(id) => id,
        None => match get_bucket_id(&meta_job, &auth, &config.b2_bucket_name) {
            Ok(id) => id,
            Err(err) => {
                if !job.is_cancelled() {
                    result.errors.push(tr(s::BackblazeB2_Upload_failed_with_error).replace("{0}", &err));
                }
                return result;
            }
        },
    };

    // Step 1.5: client-side capability / prefix / bucket check.
    if let Err(err) = check_authorized(&auth, &bucket_id, &destination_path) {
        result.errors.push(tr(s::BackblazeB2_Upload_failed_with_error).replace("{0}", &err));
        return result;
    }

    let sha1_hex = match crate::crypto::sha1_hex_of(&data) {
        Ok(hash) => hash,
        Err(err) => {
            result.errors.push(tr(s::BackblazeB2_Upload_failed_with_error).replace("{0}", &err.to_string()));
            return result;
        }
    };
    let mut upload_url: Option<B2UploadUrl> = None;

    for tries in 1..=MAX_TRIES {
        if job.is_cancelled() {
            return result;
        }
        if tries > 1 && backoff {
            let delay = Duration::from_millis((1u64 << (tries - 1)) * 1000);
            if !crate::file_hosts::sleep_cancellable(job, delay) {
                return result;
            }
        }

        // Step 2: obtain an upload URL when needed.
        if upload_url.is_none() {
            match get_upload_url(&meta_job, &auth, &bucket_id) {
                Ok(u) => upload_url = Some(u),
                Err(err) => {
                    if !job.is_cancelled() {
                        result.errors.push(tr(s::BackblazeB2_Could_not_get_upload_URL).replace("{0}", &err));
                    }
                    return result;
                }
            }
        }

        // Step 3: upload file.
        let active_url = upload_url.as_ref().unwrap();
        match upload_file(job, active_url, &destination_path, data.clone(), &sha1_hex) {
            UploadAttempt::Ok(uploaded, resp) => {
                let encoded_file_name = url::url_encode(&uploaded.file_name, true);
                let remote_location = if config.b2_use_custom_url {
                    url::fix_prefix(&url::combine(&config.b2_custom_url, &encoded_file_name))
                } else {
                    url::combine(
                        &url::combine(&auth.download_url, "file"),
                        &url::combine(&url::url_encode(&config.b2_bucket_name, false), &encoded_file_name),
                    )
                };
                result.is_success = true;
                result.url = remote_location;
                result.record_response(resp);
                return result;
            }
            UploadAttempt::RetryNewUrl => {
                upload_url = None;
            }
            UploadAttempt::RetrySameUrl => {}
            UploadAttempt::Fatal => {
                if !job.is_cancelled() {
                    result.errors.push(tr(s::BackblazeB2_Unknown_upload_error).into());
                }
                return result;
            }
        }
    }

    if !job.is_cancelled() {
        result.errors.push(tr(s::BackblazeB2_Upload_failed_after_attempts).replace("{0}", &MAX_TRIES.to_string()));
    }
    result
}

enum UploadAttempt {
    Ok(B2UploadResponse, ResponseInfo),
    RetryNewUrl,
    RetrySameUrl,
    Fatal,
}

fn authorize(job: &Job, authorize_url: &str, key_id: &str, key: &str) -> Result<B2Authorization, String> {
    let headers = vec![http::basic_auth_header(key_id, key)];
    let mut ignored = Vec::new();
    let Some(res) = http::request(job, &mut ignored, Method::Get, authorize_url, &headers, Body::None) else {
        return Err(tr(s::BackblazeB2_Connection_failed).into());
    };
    if res.status != 200 {
        return Err(stringify_b2_error(&res));
    }
    serde_json::from_str(&res.text).map_err(|e| tr(s::BackblazeB2_Could_not_parse_response).replace("{0}", "b2_authorize_account").replace("{1}", &e.to_string()))
}

fn get_bucket_id(job: &Job, auth: &B2Authorization, bucket_name: &str) -> Result<String, String> {
    let headers = vec![("Authorization".to_string(), auth.authorization_token.clone())];
    let body = serde_json::json!({ "accountId": auth.account_id, "bucketName": bucket_name }).to_string();
    let endpoint = format!("{}{B2_LIST_BUCKETS_PATH}", auth.api_url.trim_end_matches('/'));
    let mut ignored = Vec::new();
    let Some(res) = http::request(
        job,
        &mut ignored,
        Method::Post,
        &endpoint,
        &headers,
        Body::Bytes(body.into_bytes(), Some(APPLICATION_JSON.into())),
    ) else {
        return Err(tr(s::BackblazeB2_Connection_failed).into());
    };
    if res.status != 200 {
        return Err(stringify_b2_error(&res));
    }
    let parsed: B2ListBucketsResponse =
        serde_json::from_str(&res.text).map_err(|e| tr(s::BackblazeB2_Could_not_parse_response).replace("{0}", "b2_list_buckets").replace("{1}", &e.to_string()))?;
    parsed
        .buckets
        .unwrap_or_default()
        .into_iter()
        .find(|b| b.bucket_name == bucket_name)
        .map(|b| b.bucket_id)
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| tr(s::BackblazeB2_Bucket_not_found).replace("{0}", bucket_name))
}

fn check_authorized(auth: &B2Authorization, bucket_id: &str, destination_path: &str) -> Result<(), String> {
    let Some(allowed) = &auth.allowed else {
        return Ok(());
    };
    if let Some(allowed_bucket) = &allowed.bucket_id
        && bucket_id != allowed_bucket
    {
        return Err(tr(s::BackblazeB2_No_permission).into());
    }
    if let Some(prefix) = &allowed.name_prefix
        && !destination_path.starts_with(prefix)
    {
        return Err(tr(s::BackblazeB2_Name_prefix_conflict).into());
    }
    if let Some(caps) = &allowed.capabilities
        && !caps.iter().any(|c| c == "writeFiles")
    {
        return Err(tr(s::BackblazeB2_Key_not_allowed).into());
    }
    Ok(())
}

fn get_upload_url(job: &Job, auth: &B2Authorization, bucket_id: &str) -> Result<B2UploadUrl, String> {
    let headers = vec![("Authorization".to_string(), auth.authorization_token.clone())];
    let body = serde_json::json!({ "bucketId": bucket_id }).to_string();
    let endpoint = format!("{}{B2_GET_UPLOAD_URL_PATH}", auth.api_url.trim_end_matches('/'));
    let mut ignored = Vec::new();
    let Some(res) = http::request(
        job,
        &mut ignored,
        Method::Post,
        &endpoint,
        &headers,
        Body::Bytes(body.into_bytes(), Some(APPLICATION_JSON.into())),
    ) else {
        return Err(tr(s::BackblazeB2_Connection_failed).into());
    };
    if res.status != 200 {
        return Err(stringify_b2_error(&res));
    }
    serde_json::from_str(&res.text).map_err(|e| tr(s::BackblazeB2_Could_not_parse_response).replace("{0}", "b2_get_upload_url").replace("{1}", &e.to_string()))
}

fn upload_file(job: &Job, upload_url: &B2UploadUrl, destination_path: &str, data: UploadData, sha1_hex: &str) -> UploadAttempt {
    let base_name = destination_path.rsplit('/').next().unwrap_or(destination_path);
    let safe_name = base_name.replace(['\\', '"', '\r', '\n'], "_");
    let content_disposition = format!("inline; filename=\"{safe_name}\"");
    let now_millis = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let headers = vec![
        ("Authorization".to_string(), upload_url.authorization_token.clone()),
        ("X-Bz-File-Name".to_string(), url::url_encode(destination_path, false)),
        ("X-Bz-Content-Sha1".to_string(), sha1_hex.to_string()),
        ("X-Bz-Info-src_last_modified_millis".to_string(), now_millis.to_string()),
        ("X-Bz-Info-b2-content-disposition".to_string(), url::url_encode(&content_disposition, false)),
    ];
    let body = Body::Stream { data, content_type: Some(http::mime_type(destination_path)) };
    let mut ignored = Vec::new();
    let Some(res) = http::request(job, &mut ignored, Method::Post, &upload_url.upload_url, &headers, body) else {
        return UploadAttempt::RetryNewUrl;
    };
    match res.status {
        200 => match serde_json::from_str::<B2UploadResponse>(&res.text) {
            Ok(uploaded) => UploadAttempt::Ok(uploaded, res),
            Err(_) => UploadAttempt::Fatal,
        },
        401 => {
            let expired = serde_json::from_str::<B2Error>(&res.text)
                .ok()
                .and_then(|e| e.code)
                .is_some_and(|c| c == "expired_auth_token" || c == "bad_auth_token");
            if expired { UploadAttempt::RetryNewUrl } else { UploadAttempt::Fatal }
        }
        408 | 429 => UploadAttempt::RetrySameUrl,
        // B2 asks for a new URL after any of these: the storage behind the old one is busy or broken.
        500..=599 => UploadAttempt::RetryNewUrl,
        _ => UploadAttempt::Fatal,
    }
}

fn stringify_b2_error(res: &ResponseInfo) -> String {
    let Ok(err) = serde_json::from_str::<B2Error>(&res.text) else {
        return tr(s::BackblazeB2_Unknown_status).replace("{0}", &res.status.to_string());
    };
    let code = err.code.as_deref().unwrap_or("");
    let message = err.message.as_deref().unwrap_or("");
    if message.trim().is_empty() {
        tr(s::BackblazeB2_Got_status).replace("{0}", &err.status.to_string()).replace("{1}", code)
    } else {
        tr(s::BackblazeB2_Got_status_message).replace("{0}", &err.status.to_string()).replace("{1}", code).replace("{2}", message)
    }
}

