//! Amazon S3 (and S3-compatible services) and Lambda file uploaders
//! (`ShareX.UploadersLib/FileUploaders/AmazonS3.cs`, `Lambda.cs`).

use crate::UploadData;
use crate::config::{AmazonS3Settings, LambdaSettings, UploadersConfig};
use crate::crypto::{hex_lower, hmac_sha256, sha256_hex, unix_now_secs, utc_parts};
use crate::http::{self, Body, Job, Method, Multipart};
use crate::result::UploadResult;
use crate::services::invalid_config;
use crate::url;
use sharex_core::name_parser::{NameParser, NameParserType};
use sharex_l10n::{tr, uploaders as s};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const DEFAULT_REGION: &str = "us-east-1";
const SIGNATURE_ALGORITHM: &str = "AWS4-HMAC-SHA256";
const UNSIGNED_PAYLOAD: &str = "UNSIGNED-PAYLOAD";
const DEFAULT_PART_SIZE: usize = 100 * 1024 * 1024;
const MAXIMUM_PART_COUNT: usize = 10_000;
const LAMBDA_UPLOAD_ENDPOINT: &str = "https://lbda.net/api/upload";

/// One entry of the settings page's endpoint combo (`AmazonS3Endpoint`): the display name the combo shows
/// (`ToString` returns `Name`), the endpoint it fills in and the region it fills in. C#'s two-argument
/// constructor leaves `Region` null, so `DreamObjects` and `Wasabi` carry an empty `region`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct S3Endpoint {
    pub name: &'static str,
    pub endpoint: &'static str,
    pub region: &'static str,
}

/// The endpoints the settings page offers (`AmazonS3.Endpoints`): same entries, order and display names.
pub const S3_ENDPOINTS: &[S3Endpoint] = &[
    S3Endpoint { name: "Asia Pacific (Hong Kong)", endpoint: "s3.ap-east-1.amazonaws.com", region: "ap-east-1" },
    S3Endpoint { name: "Asia Pacific (Mumbai)", endpoint: "s3.ap-south-1.amazonaws.com", region: "ap-south-1" },
    S3Endpoint { name: "Asia Pacific (Seoul)", endpoint: "s3.ap-northeast-2.amazonaws.com", region: "ap-northeast-2" },
    S3Endpoint { name: "Asia Pacific (Singapore)", endpoint: "s3.ap-southeast-1.amazonaws.com", region: "ap-southeast-1" },
    S3Endpoint { name: "Asia Pacific (Sydney)", endpoint: "s3.ap-southeast-2.amazonaws.com", region: "ap-southeast-2" },
    S3Endpoint { name: "Asia Pacific (Tokyo)", endpoint: "s3.ap-northeast-1.amazonaws.com", region: "ap-northeast-1" },
    S3Endpoint { name: "Canada (Central)", endpoint: "s3.ca-central-1.amazonaws.com", region: "ca-central-1" },
    S3Endpoint { name: "China (Beijing)", endpoint: "s3.cn-north-1.amazonaws.com.cn", region: "cn-north-1" },
    S3Endpoint { name: "China (Ningxia)", endpoint: "s3.cn-northwest-1.amazonaws.com.cn", region: "cn-northwest-1" },
    S3Endpoint { name: "EU (Frankfurt)", endpoint: "s3.eu-central-1.amazonaws.com", region: "eu-central-1" },
    S3Endpoint { name: "EU (Ireland)", endpoint: "s3.eu-west-1.amazonaws.com", region: "eu-west-1" },
    S3Endpoint { name: "EU (London)", endpoint: "s3.eu-west-2.amazonaws.com", region: "eu-west-2" },
    S3Endpoint { name: "EU (Paris)", endpoint: "s3.eu-west-3.amazonaws.com", region: "eu-west-3" },
    S3Endpoint { name: "EU (Stockholm)", endpoint: "s3.eu-north-1.amazonaws.com", region: "eu-north-1" },
    S3Endpoint { name: "Middle East (Bahrain)", endpoint: "s3.me-south-1.amazonaws.com", region: "me-south-1" },
    S3Endpoint { name: "South America (São Paulo)", endpoint: "s3.sa-east-1.amazonaws.com", region: "sa-east-1" },
    S3Endpoint { name: "US East (N. Virginia)", endpoint: "s3.amazonaws.com", region: "us-east-1" },
    S3Endpoint { name: "US East (Ohio)", endpoint: "s3.us-east-2.amazonaws.com", region: "us-east-2" },
    S3Endpoint { name: "US West (N. California)", endpoint: "s3.us-west-1.amazonaws.com", region: "us-west-1" },
    S3Endpoint { name: "US West (Oregon)", endpoint: "s3.us-west-2.amazonaws.com", region: "us-west-2" },
    S3Endpoint { name: "DreamObjects", endpoint: "objects-us-east-1.dream.io", region: "" },
    S3Endpoint { name: "DigitalOcean (Amsterdam)", endpoint: "ams3.digitaloceanspaces.com", region: "ams3" },
    S3Endpoint { name: "DigitalOcean (New York)", endpoint: "nyc3.digitaloceanspaces.com", region: "nyc3" },
    S3Endpoint { name: "DigitalOcean (San Francisco)", endpoint: "sfo2.digitaloceanspaces.com", region: "sfo2" },
    S3Endpoint { name: "DigitalOcean (Singapore)", endpoint: "sgp1.digitaloceanspaces.com", region: "sgp1" },
    S3Endpoint { name: "Wasabi", endpoint: "s3.wasabisys.com", region: "" },
];

/// Finds the combo entry for a stored endpoint (`DestinationSettingsPageBuilder.BuildAmazonS3Cards`: the
/// combo preselects the entry whose `Endpoint` equals the setting, ignoring case). The match is on the
/// endpoint host, so a scheme prefix or a trailing slash still selects the entry.
pub fn s3_endpoint_for(endpoint: &str) -> Option<&'static S3Endpoint> {
    let (_, host) = endpoint_scheme_and_host(endpoint);
    S3_ENDPOINTS.iter().find(|e| e.endpoint.eq_ignore_ascii_case(host))
}

/// Request host/URI decomposition (`AmazonS3RequestData`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestData {
    pub scheme: String,
    pub host: String,
    pub canonical_uri: String,
}

/// An entry returned by S3 `ListObjectsV2` (`AmazonS3ObjectInfo`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct S3ObjectInfo {
    pub key: String,
    pub is_folder: bool,
    pub size: Option<u64>,
    pub last_modified: Option<String>,
}

/// Extracts the scheme prefix (`"http://"` or `"https://"`) if present.
fn endpoint_scheme_and_host(endpoint: &str) -> (&str, &str) {
    let trimmed = endpoint.trim().trim_end_matches('/');
    match url::split_prefix(trimmed) {
        Some((scheme @ ("https://" | "http://"), rest)) => (scheme, rest),
        _ => ("", trimmed),
    }
}

/// Resolves the AWS region from explicit `settings.region` or an `*.amazonaws.com` endpoint (`AmazonS3.GetRegion`).
pub fn resolve_region(settings: &AmazonS3Settings) -> String {
    if let Some(region) = settings.region.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
        return region.to_string();
    }
    let endpoint = settings.endpoint.as_deref().unwrap_or("");
    let (_, without_scheme) = endpoint_scheme_and_host(endpoint);
    let Some(aws_idx) = without_scheme.find(".amazonaws.com") else {
        return DEFAULT_REGION.into();
    };
    let mut service_and_region = without_scheme[..aws_idx].to_string();
    if let Some(rest) = service_and_region.strip_prefix("s3-") {
        service_and_region = format!("s3.{rest}");
    }
    match service_and_region.rfind('.') {
        Some(sep) => service_and_region[sep + 1..].to_string(),
        None => DEFAULT_REGION.into(),
    }
}

/// Builds virtual-hosted or path-style S3 request data (`AmazonS3.CreateRequestData`).
pub fn create_request_data(settings: &AmazonS3Settings, upload_path: &str) -> RequestData {
    let bucket = settings.bucket.as_deref().unwrap_or("");
    let endpoint_raw = settings.endpoint.as_deref().unwrap_or("");
    let is_path_style = settings.use_path_style || bucket.contains('.');
    let (scheme, endpoint) = endpoint_scheme_and_host(endpoint_raw);
    let host = if is_path_style { endpoint.to_string() } else { format!("{bucket}.{endpoint}") };
    // As the HTTP client sends it, which is what the server checks the signature against: in lower case, and without the
    // scheme's own port.
    let host = host.to_ascii_lowercase();
    let own_port = if scheme == "http://" { ":80" } else { ":443" };
    let host = host.strip_suffix(own_port).unwrap_or(&host).to_string();
    let path = if is_path_style { url::combine(bucket, upload_path) } else { upload_path.to_string() };
    let path_with_slash = if path.starts_with('/') { path } else { format!("/{path}") };
    let canonical_uri = url::url_encode(&path_with_slash, true);
    RequestData { scheme: scheme.to_string(), host, canonical_uri }
}

fn request_url(data: &RequestData, canonical_query: &str) -> String {
    let base = url::fix_prefix(&url::combine(&format!("{}{}", data.scheme, data.host), &data.canonical_uri));
    if canonical_query.is_empty() { base } else { format!("{base}?{canonical_query}") }
}

/// Builds the object key for `file_name` with the prefix's naming entries at `instant`
/// (`AmazonS3.GetUploadPath`), so the preview can be pinned to a date.
pub fn get_upload_path_at(settings: &AmazonS3Settings, file_name: &str, instant: chrono::DateTime<chrono::Local>) -> String {
    let prefix = settings.object_prefix.as_deref().unwrap_or("").trim_matches('/');
    let mut parser = NameParser::new(NameParserType::FilePath);
    let parsed_prefix = parser.parse_at(prefix, instant);
    let p = Path::new(file_name);
    let strip_ext = (settings.remove_extension_image && sharex_core::files::is_image_file(p))
        || (settings.remove_extension_text && sharex_core::files::is_text_file(p))
        || (settings.remove_extension_video && sharex_core::files::is_video_file(p));
    let final_name = if strip_ext {
        p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| file_name.to_string())
    } else {
        file_name.to_string()
    };
    url::combine(&parsed_prefix, &final_name)
}

/// Builds the object key for `file_name` at the current time (`AmazonS3.GetUploadPath`).
pub fn get_upload_path(settings: &AmazonS3Settings, file_name: &str) -> String {
    get_upload_path_at(settings, file_name, chrono::Local::now())
}

/// Builds the public URL for `upload_path` (`AmazonS3.GenerateURL`).
pub fn generate_url(settings: &AmazonS3Settings, upload_path: &str) -> String {
    let endpoint = settings.endpoint.as_deref().unwrap_or("");
    let bucket = settings.bucket.as_deref().unwrap_or("");
    if endpoint.is_empty() || bucket.is_empty() {
        return String::new();
    }
    url::combine(&object_base_url(settings), &url::url_encode_path(upload_path))
}

/// `AmazonS3.GetObjectBaseURL`: the custom domain with a custom CNAME, with its custom uploader syntax
/// (`{random:cdn1.example.com|cdn2.example.com}`), else the endpoint and bucket, with a scheme.
fn object_base_url(settings: &AmazonS3Settings) -> String {
    let domain = settings.custom_domain.as_deref().filter(|d| settings.use_custom_cname && !d.is_empty());
    let url = match domain {
        Some(domain) => crate::custom::syntax::Parser::default().parse(domain).unwrap_or_else(|_| domain.to_string()),
        None => url::combine(settings.endpoint.as_deref().unwrap_or(""), settings.bucket.as_deref().unwrap_or("")),
    };
    url::fix_prefix(&url)
}

/// An absolute URL's scheme and host (lower case), port (the scheme's default when none is given) and path, as
/// `Uri` gives `Scheme`, `IdnHost`, `Port` and `AbsolutePath`.
fn url_parts(url: &str) -> Option<(String, String, Option<u16>, String)> {
    let (scheme, rest) = url.trim().split_once("://")?;
    if scheme.is_empty() || !scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        return None;
    }
    let scheme = scheme.to_ascii_lowercase();
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    // `[v6 address]:port`, else `host:port`.
    let (host, port) = match host_port.strip_prefix('[') {
        Some(v6) => {
            let (host, after) = v6.split_once(']')?;
            (host, after.strip_prefix(':'))
        }
        None => match host_port.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (host_port, None),
        },
    };
    let port = match port {
        None | Some("") => None,
        Some(port) => Some(port.parse::<u16>().ok()?),
    };
    if host.is_empty() {
        return None;
    }
    let port = port.or(match scheme.as_str() {
        "http" => Some(80),
        "https" => Some(443),
        _ => None,
    });
    let after = &rest[end..];
    let path = &after[..after.find(['?', '#']).unwrap_or(after.len())];
    let path = if path.is_empty() { "/" } else { path };
    Some((scheme, host.to_ascii_lowercase(), port, path.to_string()))
}

/// `AmazonS3.TryGetObjectKey`: the object key of an uploaded file's `url`, when the URL is under the object base URL
/// these settings make (same scheme, host and port, and a path below the base path). `None` otherwise.
pub fn try_get_object_key(settings: &AmazonS3Settings, url: &str) -> Option<String> {
    let (scheme, host, port, object_path) = url_parts(url)?;
    let (base_scheme, base_host, base_port, base_path) = url_parts(&object_base_url(settings))?;
    if scheme != base_scheme || host != base_host || port != base_port {
        return None;
    }
    let base_path = base_path.trim_end_matches('/');
    let escaped = object_path.strip_prefix(base_path)?.strip_prefix('/')?;
    let key = url::unescape_data_string(escaped);
    (!key.is_empty()).then_some(key)
}

/// Builds the settings page preview URL at `instant` (`AmazonS3.GetPreviewURL`): [`get_upload_path_at`] for
/// the sample name `example.png`, through [`generate_url`]. `instant` pins the prefix's naming entries so
/// the preview does not depend on today's date.
pub fn s3_preview_url_at(settings: &AmazonS3Settings, instant: chrono::DateTime<chrono::Local>) -> String {
    let upload_path = get_upload_path_at(settings, "example.png", instant);
    generate_url(settings, &upload_path)
}

/// Builds the settings page preview URL (`AmazonS3.GetPreviewURL`) at the current time.
pub fn s3_preview_url(settings: &AmazonS3Settings) -> String {
    s3_preview_url_at(settings, chrono::Local::now())
}

/// Whether the Amazon S3 configuration has the credentials and target needed by
/// `AmazonS3NewFileUploaderService.CheckConfig` and the remote storage browser.
pub fn is_valid_s3_remote_storage(settings: &AmazonS3Settings) -> bool {
    check_s3_config(settings).is_ok()
}

/// Computes AWS Signature Version 4 headers at `utc_secs` (`AmazonS3.CreateSignedRequestHeaders`).
/// Returns headers ready for `http::request` (`Host` and `Content-Type` are signed, then omitted
/// because `http::send` sets them from the URL and `Body`).
#[allow(clippy::too_many_arguments)]
pub fn create_signed_headers(
    method: Method,
    data: &RequestData,
    canonical_query: &str,
    hashed_payload: &str,
    content_type: Option<&str>,
    extra_headers: &[(String, String)],
    access_key: &str,
    secret_key: &str,
    region: &str,
    utc_secs: i64,
) -> Vec<(String, String)> {
    let (y, m, d, h, mi, sec, _) = utc_parts(utc_secs);
    let credential_date = format!("{y:04}{m:02}{d:02}");
    let timestamp = format!("{credential_date}T{h:02}{mi:02}{sec:02}Z");
    let scope = format!("{credential_date}/{region}/s3/aws4_request");
    let credential = format!("{access_key}/{scope}");

    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in extra_headers {
        headers.insert(k.to_ascii_lowercase(), v.trim().to_string());
    }
    headers.insert("host".into(), data.host.clone());
    if let Some(ct) = content_type.filter(|c| !c.is_empty()) {
        headers.insert("content-type".into(), ct.trim().to_string());
    }
    headers.insert("x-amz-date".into(), timestamp.clone());
    headers.insert("x-amz-content-sha256".into(), hashed_payload.to_string());

    let mut canonical_headers = String::new();
    let mut signed_headers = String::new();
    for (i, (k, v)) in headers.iter().enumerate() {
        canonical_headers.push_str(k);
        canonical_headers.push(':');
        canonical_headers.push_str(v);
        canonical_headers.push('\n');
        if i > 0 {
            signed_headers.push(';');
        }
        signed_headers.push_str(k);
    }

    let canonical_request = format!(
        "{}\n{}\n{}\n{}\n{}\n{}",
        method.as_str(),
        data.canonical_uri,
        canonical_query,
        canonical_headers,
        signed_headers,
        hashed_payload
    );
    let string_to_sign = format!("{SIGNATURE_ALGORITHM}\n{timestamp}\n{scope}\n{}", sha256_hex(canonical_request.as_bytes()));

    let date_key = hmac_sha256(format!("AWS4{secret_key}").as_bytes(), credential_date.as_bytes());
    let date_region_key = hmac_sha256(&date_key, region.as_bytes());
    let date_region_service_key = hmac_sha256(&date_region_key, b"s3");
    let signing_key = hmac_sha256(&date_region_service_key, b"aws4_request");
    let signature = hex_lower(&hmac_sha256(&signing_key, string_to_sign.as_bytes()));

    let authorization = format!("{SIGNATURE_ALGORITHM} Credential={credential},SignedHeaders={signed_headers},Signature={signature}");

    let mut out = Vec::with_capacity(headers.len());
    for (k, v) in headers {
        if k != "host" && k != "content-type" {
            out.push((k, v));
        }
    }
    out.push(("Authorization".into(), authorization));
    out
}

fn object_headers(settings: &AmazonS3Settings) -> Vec<(String, String)> {
    let mut headers = vec![("x-amz-storage-class".into(), settings.storage_class.name().to_string())];
    if settings.set_public_acl {
        headers.push(("x-amz-acl".into(), "public-read".into()));
    }
    headers
}

fn payload_hash(settings: &AmazonS3Settings, bytes: &[u8]) -> String {
    if settings.signed_payload { sha256_hex(bytes) } else { UNSIGNED_PAYLOAD.into() }
}

/// [`payload_hash`] of `len` bytes of `data` from `position`, read only when the payload is signed.
fn payload_hash_of(settings: &AmazonS3Settings, data: &UploadData, position: u64, len: u64) -> std::io::Result<String> {
    if settings.signed_payload { crate::crypto::sha256_hex_of_range(data, position, len) } else { Ok(UNSIGNED_PAYLOAD.into()) }
}

fn check_s3_config(settings: &AmazonS3Settings) -> Result<(&str, &str, &str, &str), String> {
    let access_key = settings.access_key_id.as_deref().unwrap_or("");
    let secret_key = settings.secret_access_key.as_deref().unwrap_or("");
    let endpoint = settings.endpoint.as_deref().unwrap_or("");
    let bucket = settings.bucket.as_deref().unwrap_or("");
    if access_key.is_empty() || secret_key.is_empty() || endpoint.is_empty() || bucket.is_empty() {
        return Err(invalid_config(sharex_core::destinations::FILE_DESTINATIONS.describe("AmazonS3")));
    }
    Ok((access_key, secret_key, endpoint, bucket))
}

/// Uploads `data` as `file_name` to Amazon S3 or an S3-compatible service (`AmazonS3.UploadCoreAsync`).
pub fn upload(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    upload_with_part_size(job, &config.amazon_s3_settings, data, file_name, DEFAULT_PART_SIZE)
}

/// Same as [`upload`] with a configurable multipart part size (for testing multipart uploads on small payloads).
pub fn upload_with_part_size(
    job: &Job,
    settings: &AmazonS3Settings,
    data: UploadData,
    file_name: &str,
    default_part_size: usize,
) -> UploadResult {
    let mut result = UploadResult::default();
    let (access_key, secret_key, _, _) = match check_s3_config(settings) {
        Ok(v) => v,
        Err(e) => {
            result.errors.push(e);
            return result;
        }
    };
    let content_type = http::mime_type(file_name);
    let upload_path = get_upload_path(settings, file_name);
    let result_url = generate_url(settings, &upload_path);
    job.early_url_known(&result_url);
    let req_data = create_request_data(settings, &upload_path);
    let region = resolve_region(settings);

    let ok = if settings.use_multipart_upload && !data.is_empty() {
        upload_multipart(job, settings, &req_data, &region, access_key, secret_key, &content_type, data, default_part_size, &mut result)
    } else {
        upload_single(job, settings, &req_data, &region, access_key, secret_key, &content_type, data, &mut result)
    };
    if ok {
        result.is_success = true;
        result.url = result_url;
    } else if !job.is_cancelled() && result.errors.is_empty() {
        result.errors.push(tr(s::AmazonS3_Upload_failed).into());
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn upload_single(
    job: &Job,
    settings: &AmazonS3Settings,
    req_data: &RequestData,
    region: &str,
    access_key: &str,
    secret_key: &str,
    content_type: &str,
    data: UploadData,
    result: &mut UploadResult,
) -> bool {
    let hashed = match payload_hash_of(settings, &data, 0, data.len()) {
        Ok(hash) => hash,
        Err(e) => {
            result.errors.push(e.to_string());
            return false;
        }
    };
    let extra = object_headers(settings);
    let headers = create_signed_headers(
        Method::Put,
        req_data,
        "",
        &hashed,
        Some(content_type),
        &extra,
        access_key,
        secret_key,
        region,
        unix_now_secs(),
    );
    let url = request_url(req_data, "");
    let body = Body::Stream { data, content_type: Some(content_type.into()) };
    match http::request(job, &mut result.errors, Method::Put, &url, &headers, body) {
        Some(r) => {
            result.record_response(r)
        }
        None => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn upload_multipart(
    job: &Job,
    settings: &AmazonS3Settings,
    req_data: &RequestData,
    region: &str,
    access_key: &str,
    secret_key: &str,
    content_type: &str,
    data: UploadData,
    default_part_size: usize,
    result: &mut UploadResult,
) -> bool {
    let min_for_count = data.len().div_ceil(MAXIMUM_PART_COUNT as u64);
    let part_size = (default_part_size as u64).max(min_for_count).max(1);
    let meta_job = job.without_progress();

    // 1. Initiate multipart upload (`POST ?uploads=`).
    let empty_hash = payload_hash(settings, b"");
    let init_headers = create_signed_headers(
        Method::Post,
        req_data,
        "uploads=",
        &empty_hash,
        Some(content_type),
        &object_headers(settings),
        access_key,
        secret_key,
        region,
        unix_now_secs(),
    );
    let init_url = request_url(req_data, "uploads=");
    let Some(init_resp) = http::request(
        &meta_job,
        &mut result.errors,
        Method::Post,
        &init_url,
        &init_headers,
        Body::Bytes(Vec::new(), Some(content_type.into())),
    ) else {
        return false;
    };
    if !init_resp.is_success() {
        return false;
    }
    let Some(upload_id) = xml_element_text(&init_resp.text, "UploadId").filter(|id| !id.is_empty()) else {
        return false;
    };

    // 2. Upload the parts, `MultipartConcurrency` at a time (`UploadPartsAsync`).
    let part_count = data.len().div_ceil(part_size) as usize;
    let concurrency = settings.multipart_concurrency.clamp(AmazonS3Settings::MIN_MULTIPART_CONCURRENCY, AmazonS3Settings::MAX_MULTIPART_CONCURRENCY);
    let workers = (concurrency as usize).min(part_count);
    // The progress is of the whole file, the parts together.
    let progress = Arc::new(Mutex::new(http::ProgressManager::new(data.len(), Instant::now())));
    let next_part = AtomicUsize::new(0);
    let stopped = AtomicBool::new(false);
    let upload_part = |index: usize, errors: &mut Vec<String>| -> Option<String> {
        let position = index as u64 * part_size;
        let query = format!("partNumber={}&uploadId={}", index + 1, url::url_encode(&upload_id, false));
        let part_hash = match payload_hash_of(settings, &data, position, part_size) {
            Ok(hash) => hash,
            Err(e) => {
                errors.push(e.to_string());
                return None;
            }
        };
        let headers = create_signed_headers(
            Method::Put,
            req_data,
            &query,
            &part_hash,
            Some(content_type),
            &[],
            access_key,
            secret_key,
            region,
            unix_now_secs(),
        );
        let sent = Arc::new(AtomicU64::new(position));
        // Reports what the part sent since it last did, as part of the whole.
        let report = {
            let (progress, sent, job) = (progress.clone(), sent.clone(), job.clone());
            move |now_at: u64| {
                let before = sent.fetch_max(now_at, Ordering::Relaxed);
                progress.lock().unwrap_or_else(|e| e.into_inner()).report(&job, now_at.saturating_sub(before));
            }
        };
        let part_progress = report.clone();
        let part_job = Job { progress: Some(Arc::new(move |p: http::Progress| part_progress(p.position))), ..job.without_progress() };
        let body = Body::StreamRange { data: data.clone(), content_type: Some(content_type.into()), position, len: part_size };
        let response = http::request(&part_job, errors, Method::Put, &request_url(req_data, &query), &headers, body).filter(|r| r.is_success())?;
        report((position + part_size).min(data.len()));
        response.header("ETag").map(str::trim).filter(|etag| !etag.is_empty()).map(str::to_string)
    };
    let (mut parts, mut errors) = (Vec::new(), Vec::new());
    std::thread::scope(|scope| {
        let work = || {
            let (mut parts, mut errors) = (Vec::new(), Vec::new());
            while !job.is_cancelled() && !stopped.load(Ordering::Relaxed) {
                let index = next_part.fetch_add(1, Ordering::Relaxed);
                if index >= part_count {
                    break;
                }
                match upload_part(index, &mut errors) {
                    Some(etag) => parts.push((index + 1, etag)),
                    None => stopped.store(true, Ordering::Relaxed),
                }
            }
            (parts, errors)
        };
        let handles: Vec<_> = (0..workers).map(|_| scope.spawn(work)).collect();
        for handle in handles {
            match handle.join() {
                Ok((p, e)) => {
                    parts.extend(p);
                    errors.extend(e);
                }
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
    });
    result.errors.extend(errors);
    parts.sort_by_key(|(number, _)| *number);
    let failed = job.is_cancelled() || parts.len() != part_count;

    if !failed {
        // 3. Complete multipart upload (`POST ?uploadId=...`).
        let mut xml = String::from("<CompleteMultipartUpload>");
        for (num, etag) in &parts {
            xml.push_str(&format!("<Part><PartNumber>{num}</PartNumber><ETag>{}</ETag></Part>", url::xml_encode(etag)));
        }
        xml.push_str("</CompleteMultipartUpload>");
        let complete_bytes = xml.into_bytes();
        let complete_hash = payload_hash(settings, &complete_bytes);
        let query = format!("uploadId={}", url::url_encode(&upload_id, false));
        let headers = create_signed_headers(
            Method::Post,
            req_data,
            &query,
            &complete_hash,
            Some("application/xml"),
            &[],
            access_key,
            secret_key,
            region,
            unix_now_secs(),
        );
        let complete_url = request_url(req_data, &query);
        if let Some(r) = http::request(
            &meta_job,
            &mut result.errors,
            Method::Post,
            &complete_url,
            &headers,
            Body::Bytes(complete_bytes, Some("application/xml".into())),
        ) && r.is_success()
            && !is_s3_error_xml(&r.text)
        {
            result.record_response(r);
            return true;
        }
    }

    // Abort the incomplete multipart upload (`DELETE ?uploadId=...`).
    let abort_query = format!("uploadId={}", url::url_encode(&upload_id, false));
    let abort_headers = create_signed_headers(
        Method::Delete,
        req_data,
        &abort_query,
        &empty_hash,
        None,
        &[],
        access_key,
        secret_key,
        region,
        unix_now_secs(),
    );
    let abort_url = request_url(req_data, &abort_query);
    // Through the upload's proxy, not cancelled with it, and given 30 s (`AbortMultipartUploadAsync`): an abort that
    // can't reach S3 leaves the parts stored, and billed.
    let abort_job = Job { cancel: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)), ..job.without_progress() };
    let _ = http::send_with_timeout(&abort_job, Method::Delete, &abort_url, &abort_headers, Body::None, Some(std::time::Duration::from_secs(30)));
    false
}

/// Deletes an object from S3 (`AmazonS3.DeleteObjectAsync`).
pub fn delete_object(job: &Job, settings: &AmazonS3Settings, object_key: &str) -> Result<(), String> {
    let (access_key, secret_key, _, _) = check_s3_config(settings)?;
    let req_data = create_request_data(settings, object_key.trim_start_matches('/'));
    let region = resolve_region(settings);
    let empty_hash = payload_hash(settings, b"");
    let headers = create_signed_headers(Method::Delete, &req_data, "", &empty_hash, None, &[], access_key, secret_key, &region, unix_now_secs());
    let mut errors = Vec::new();
    match http::request(job, &mut errors, Method::Delete, &request_url(&req_data, ""), &headers, Body::None) {
        Some(r) if r.is_success() => Ok(()),
        _ => Err(errors.join("\n")),
    }
}

/// `NormalizeObjectKey`: `\` as `/`, without a leading `/`.
pub fn normalize_object_key(key: &str) -> String {
    key.replace('\\', "/").trim_start_matches('/').to_string()
}

/// One page of a `ListObjectsV2` reply (`AmazonS3ListPage`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct S3ListPage {
    /// The common prefixes (folders) first, then the objects, keys URL-decoded.
    pub objects: Vec<S3ObjectInfo>,
    pub is_truncated: bool,
    pub next_continuation_token: Option<String>,
}

/// `ParseListObjectsResponse`: `None` when the reply is not a `ListBucketResult`.
pub fn parse_list_objects_response(xml: &str) -> Option<S3ListPage> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    let root = doc.root_element();
    if root.tag_name().name() != "ListBucketResult" {
        return None;
    }
    let mut page = S3ListPage {
        is_truncated: child_text(root, "IsTruncated").is_some_and(|v| v.trim().eq_ignore_ascii_case("true")),
        next_continuation_token: child_text(root, "NextContinuationToken").filter(|s| !s.is_empty()).map(str::to_string),
        objects: Vec::new(),
    };
    let elements = || root.children().filter(|n| n.is_element());
    for node in elements().filter(|n| n.tag_name().name() == "CommonPrefixes") {
        let key = child_text(node, "Prefix").map(url::url_decode).unwrap_or_default();
        if !key.is_empty() {
            page.objects.push(S3ObjectInfo { key, is_folder: true, size: None, last_modified: None });
        }
    }
    for node in elements().filter(|n| n.tag_name().name() == "Contents") {
        let key = child_text(node, "Key").map(url::url_decode).unwrap_or_default();
        if key.is_empty() {
            continue;
        }
        let size = child_text(node, "Size").and_then(|s| s.trim().parse::<u64>().ok());
        let last_modified = child_text(node, "LastModified").map(str::to_string);
        page.objects.push(S3ObjectInfo { key, is_folder: false, size, last_modified });
    }
    Some(page)
}

/// Lists objects with `ListObjectsV2` (`AmazonS3.ListObjectsAsync`): every page, or until `max_keys` (`maxKeys`, which
/// is also asked of the server) were listed. An empty `delimiter` lists everything under the prefix. A cancelled job
/// ends it with an empty error, and so does a reply that can't be used, where C# returns null: the caller says what failed.
pub fn list_objects_max(job: &Job, settings: &AmazonS3Settings, prefix: &str, delimiter: &str, max_keys: Option<u32>) -> Result<Vec<S3ObjectInfo>, String> {
    let (access_key, secret_key, _, _) = check_s3_config(settings)?;
    let prefix = normalize_object_key(prefix);
    let req_data = create_request_data(settings, "");
    let region = resolve_region(settings);
    let empty_hash = payload_hash(settings, b"");
    let max_keys = max_keys.filter(|m| *m > 0);
    let mut objects = Vec::new();
    let mut continuation: Option<String> = None;

    loop {
        let mut params: BTreeMap<&str, String> = BTreeMap::new();
        params.insert("encoding-type", "url".into());
        params.insert("list-type", "2".into());
        if !prefix.is_empty() {
            params.insert("prefix", prefix.clone());
        }
        if !delimiter.is_empty() {
            params.insert("delimiter", delimiter.into());
        }
        if let Some(max) = max_keys {
            params.insert("max-keys", max.to_string());
        }
        if let Some(tok) = &continuation {
            params.insert("continuation-token", tok.clone());
        }
        let query = params
            .iter()
            .map(|(k, v)| format!("{}={}", url::url_encode(k, false), url::url_encode(v, false)))
            .collect::<Vec<_>>()
            .join("&");
        let headers = create_signed_headers(Method::Get, &req_data, &query, &empty_hash, None, &[], access_key, secret_key, &region, unix_now_secs());
        let mut errors = Vec::new();
        let Some(resp) = http::request(job, &mut errors, Method::Get, &request_url(&req_data, &query), &headers, Body::None) else {
            return Err(errors.join("\n"));
        };
        if !resp.is_success() {
            return Err(errors.join("\n"));
        }
        let Some(page) = parse_list_objects_response(&resp.text) else {
            log::warn!("S3 listing: the server's ListBucketResult could not be read");
            return Err(String::new());
        };
        objects.extend(page.objects);
        if max_keys.is_some_and(|m| objects.len() >= m as usize) || !page.is_truncated {
            break;
        }
        match page.next_continuation_token {
            Some(next) => continuation = Some(next),
            // The rest of the listing cannot be asked for.
            None => {
                log::warn!("S3 listing: the server cut it short without a continuation token");
                return Err(String::new());
            }
        }
    }
    Ok(objects)
}

/// `DownloadObjectAsync`: writes the object's bytes to `destination` as they arrive. A cancelled job ends it with an
/// empty error.
pub fn download_object(job: &Job, settings: &AmazonS3Settings, object_key: &str, destination: &mut dyn std::io::Write) -> Result<(), String> {
    let (access_key, secret_key, _, _) = check_s3_config(settings)?;
    let req_data = create_request_data(settings, &normalize_object_key(object_key));
    let region = resolve_region(settings);
    let headers = create_signed_headers(Method::Get, &req_data, "", &payload_hash(settings, b""), None, &[], access_key, secret_key, &region, unix_now_secs());
    http::download_to_writer(job, &request_url(&req_data, ""), &headers, destination).map_err(|e| if job.is_cancelled() { String::new() } else { http::error_chain(&e) })
}

/// `UploadObjectAsync`: puts `data` at `object_key` (multipart when the settings ask for it), with the settings'
/// storage class and ACL. An empty object whose key ends with `/` is a folder marker. A cancelled job ends it with an
/// empty error.
pub fn upload_object(job: &Job, settings: &AmazonS3Settings, object_key: &str, data: UploadData) -> Result<(), String> {
    let (access_key, secret_key, _, _) = check_s3_config(settings)?;
    let object_key = normalize_object_key(object_key);
    let content_type = http::mime_type(&object_key);
    let req_data = create_request_data(settings, &object_key);
    let region = resolve_region(settings);
    let mut result = UploadResult::default();
    let ok = if settings.use_multipart_upload && !data.is_empty() {
        upload_multipart(job, settings, &req_data, &region, access_key, secret_key, &content_type, data, DEFAULT_PART_SIZE, &mut result)
    } else {
        upload_single(job, settings, &req_data, &region, access_key, secret_key, &content_type, data, &mut result)
    };
    if ok { Ok(()) } else { Err(result.errors.join("\n")) }
}

/// `CopyObjectAsync`: a server-side copy of `source_key` to `destination_key` in the bucket, with the settings'
/// storage class and ACL. A `200` whose body is an `<Error>` is a failure.
pub fn copy_object(job: &Job, settings: &AmazonS3Settings, source_key: &str, destination_key: &str) -> Result<(), String> {
    let (access_key, secret_key, _, bucket) = check_s3_config(settings)?;
    let (source_key, destination_key) = (normalize_object_key(source_key), normalize_object_key(destination_key));
    let req_data = create_request_data(settings, &destination_key);
    let region = resolve_region(settings);
    let mut extra = object_headers(settings);
    extra.push(("x-amz-copy-source".into(), format!("/{}", url::url_encode(&url::combine(bucket, &source_key), true))));
    let headers = create_signed_headers(Method::Put, &req_data, "", &payload_hash(settings, b""), None, &extra, access_key, secret_key, &region, unix_now_secs());
    let mut errors = Vec::new();
    match http::request(job, &mut errors, Method::Put, &request_url(&req_data, ""), &headers, Body::Bytes(Vec::new(), None)) {
        Some(r) if r.is_success() && !is_s3_error_xml(&r.text) => Ok(()),
        Some(r) if r.is_success() => Err(r.text),
        _ => Err(errors.join("\n")),
    }
}

fn child_text<'a>(node: roxmltree::Node<'a, 'a>, local_name: &str) -> Option<&'a str> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == local_name)
        .and_then(|n| n.text())
}

fn xml_element_text(xml: &str, local_name: &str) -> Option<String> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    doc.descendants()
        .find(|n| n.is_element() && n.tag_name().name() == local_name)
        .and_then(|n| n.text())
        .map(|t| t.trim().to_string())
}

fn is_s3_error_xml(xml: &str) -> bool {
    if xml.trim().is_empty() {
        return false;
    }
    match roxmltree::Document::parse(xml) {
        Ok(doc) => doc.descendants().any(|n| n.is_element() && n.tag_name().name() == "Error"),
        Err(_) => true,
    }
}

/// Uploads to Lambda (`Lambda.cs`).
pub fn lambda_upload(job: &Job, config: &UploadersConfig, data: UploadData, file_name: &str) -> UploadResult {
    lambda_upload_to(job, &config.lambda_settings, data, file_name, LAMBDA_UPLOAD_ENDPOINT)
}

/// Same as [`lambda_upload`] with a configurable endpoint for tests.
pub fn lambda_upload_to(job: &Job, settings: &LambdaSettings, data: UploadData, file_name: &str, endpoint: &str) -> UploadResult {
    let mut result = UploadResult::default();
    if settings.user_api_key.is_empty() {
        result.errors.push(invalid_config(sharex_core::destinations::FILE_DESTINATIONS.describe("Lambda")));
        return result;
    }
    let base_url = if settings.upload_url == "https://λ.pw/" || settings.upload_url.is_empty() {
        "https://lbda.net/"
    } else {
        settings.upload_url.as_str()
    };
    let body = Body::Multipart(Multipart::new(vec![("api_key".into(), settings.user_api_key.clone())]).file("file", file_name, data));
    let Some(r) = http::request(job, &mut result.errors, Method::Put, endpoint, &[], body) else {
        result.errors.push(tr(s::Lambda_Upload_failed_check_API_key).into());
        return result;
    };
    result.set_response(&r);
    result.is_success = r.is_success();
    // The body is read on a failed status too, for the errors Lambda lists.
    let parsed = serde_json::from_str::<serde_json::Value>(&r.text);
    result.response_info = Some(r);
    if let Ok(v) = parsed {
        if result.is_success {
            if let Some(path) = v.get("url").and_then(serde_json::Value::as_str) {
                result.url = format!("{base_url}{path}");
            }
        } else if let Some(errs) = v.get("errors").and_then(serde_json::Value::as_array) {
            for e in errs.iter().filter_map(serde_json::Value::as_str) {
                result.errors.push(e.to_string());
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_signed_host_is_the_one_that_is_sent() {
        let host = |endpoint: &str, path_style| {
            let settings = AmazonS3Settings { endpoint: Some(endpoint.into()), bucket: Some("Shots".into()), use_path_style: path_style, ..Default::default() };
            create_request_data(&settings, "a.png").host
        };
        assert_eq!(host("https://Minio.example.com:443/", true), "minio.example.com");
        assert_eq!(host("minio.example.com:443", false), "shots.minio.example.com");
        assert_eq!(host("http://localhost:80", true), "localhost");
        assert_eq!(host("http://localhost:443", true), "localhost:443");
        assert_eq!(host("https://localhost:9000", true), "localhost:9000");
        assert_eq!(host("http://[::1]:9000", true), "[::1]:9000");
    }
    use chrono::TimeZone as _;

    /// Endpoint and bucket filled in, no object prefix, everything else default: the preview row before the
    /// user personalises anything.
    fn settings() -> AmazonS3Settings {
        AmazonS3Settings {
            endpoint: Some("s3.amazonaws.com".into()),
            bucket: Some("mybucket".into()),
            object_prefix: None,
            ..Default::default()
        }
    }

    #[test]
    fn a_list_page_gives_prefixes_then_objects_with_decoded_keys() {
        // `ParseListObjectsResponse`: the root is matched by local name, so the S3 namespace does not matter.
        let xml = r#"<?xml version="1.0"?><ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/">
            <IsTruncated>true</IsTruncated><NextContinuationToken>tok/1</NextContinuationToken>
            <Contents><Key>a%2Fb+c.png</Key><Size>12</Size><LastModified>2026-11-20T10:00:00.000Z</LastModified></Contents>
            <Contents><Key></Key></Contents>
            <CommonPrefixes><Prefix>a%2Fd%2F</Prefix></CommonPrefixes>
        </ListBucketResult>"#;
        let page = parse_list_objects_response(xml).unwrap();
        assert!(page.is_truncated);
        assert_eq!(page.next_continuation_token.as_deref(), Some("tok/1"));
        assert_eq!(page.objects.len(), 2);
        assert_eq!((page.objects[0].key.as_str(), page.objects[0].is_folder), ("a/d/", true));
        assert_eq!((page.objects[1].key.as_str(), page.objects[1].is_folder, page.objects[1].size), ("a/b c.png", false, Some(12)));
        assert_eq!(page.objects[1].last_modified.as_deref(), Some("2026-11-20T10:00:00.000Z"));
        // Not a listing, or not XML: no page.
        assert!(parse_list_objects_response("<Error><Code>AccessDenied</Code></Error>").is_none());
        assert!(parse_list_objects_response("not xml").is_none());
        let last = parse_list_objects_response("<ListBucketResult><IsTruncated>false</IsTruncated></ListBucketResult>").unwrap();
        assert!(!last.is_truncated && last.next_continuation_token.is_none() && last.objects.is_empty());
        assert_eq!(normalize_object_key("\\a\\b/"), "a/b/");
        assert_eq!(normalize_object_key("//a"), "a");
    }

    #[test]
    fn endpoints_match_the_legacy_list() {
        // AmazonS3.cs:112-140: 26 entries, in the same order; the combo shows `ToString()` = Name
        // (AmazonS3Endpoint.cs:47-50), which the page never rebuilds from parts.
        assert_eq!(S3_ENDPOINTS.len(), 26);
        assert_eq!(S3_ENDPOINTS[0].name, "Asia Pacific (Hong Kong)");
        assert_eq!(S3_ENDPOINTS[0].endpoint, "s3.ap-east-1.amazonaws.com");
        assert_eq!(S3_ENDPOINTS[0].region, "ap-east-1");
        assert_eq!(S3_ENDPOINTS[16].name, "US East (N. Virginia)");
        assert_eq!(S3_ENDPOINTS[16].endpoint, "s3.amazonaws.com");
        assert_eq!(S3_ENDPOINTS[16].region, "us-east-1");
        assert_eq!(S3_ENDPOINTS[15].name, "South America (São Paulo)");
        // Every entry has a name and endpoint. DreamObjects and Wasabi are built with the two-argument
        // constructor, which leaves Region null (AmazonS3Endpoint.cs:34-38): exactly these two carry an
        // empty region, every other entry fills one.
        for e in S3_ENDPOINTS {
            assert!(!e.name.is_empty());
            assert!(!e.endpoint.is_empty());
        }
        let regionless: Vec<&str> = S3_ENDPOINTS.iter().filter(|e| e.region.is_empty()).map(|e| e.name).collect();
        assert_eq!(regionless, ["DreamObjects", "Wasabi"]);
    }

    #[test]
    fn endpoint_lookup_is_case_insensitive() {
        // DestinationSettingsPageBuilder.cs:232-233: the combo preselects the entry whose Endpoint equals
        // the setting with StringComparison.OrdinalIgnoreCase.
        assert_eq!(s3_endpoint_for("s3.ap-east-1.amazonaws.com").map(|e| e.name), Some("Asia Pacific (Hong Kong)"));
        assert_eq!(s3_endpoint_for("S3.AP-EAST-1.AMAZONAWS.COM").map(|e| e.name), Some("Asia Pacific (Hong Kong)"));
        // Matching on the endpoint host also finds the entry for a stored endpoint that carries a scheme.
        assert_eq!(s3_endpoint_for("https://s3.ap-east-1.amazonaws.com").map(|e| e.name), Some("Asia Pacific (Hong Kong)"));
    }

    #[test]
    fn endpoint_lookup_returns_none_for_unknown_host() {
        // DestinationSettingsPageBuilder.cs:232: FirstOrDefault finds nothing for an endpoint that is not
        // in the list, and the combo opens without a selection.
        assert!(s3_endpoint_for("minio.example.com").is_none());
        assert!(s3_endpoint_for("").is_none());
    }

    #[test]
    fn preview_url_default_amazon() {
        // AmazonS3.cs:993 `GetUploadPath("example.png")` with an empty prefix (URLHelpers.cs:242-245:
        // CombineURL with an empty first part returns the second), then GenerateURL 935-936 URLEncodes the
        // path, a no-op for `example.png` (all URLPathCharacters), and combines it with GetObjectBaseURL,
        // whose non-CNAME branch (985) is `CombineURL(Endpoint, Bucket)` with FixPrefix adding `https://`.
        assert_eq!(s3_preview_url(&settings()), "https://s3.amazonaws.com/mybucket/example.png");
    }

    #[test]
    fn the_object_key_comes_from_a_url_under_the_base_url() {
        // `TryGetObjectKey`: the path below the base URL's path, unescaped; scheme and host in any case, and the
        // default port written or not.
        let s = settings();
        assert_eq!(try_get_object_key(&s, "https://s3.amazonaws.com/mybucket/2026/12/a%20b+c.png"), Some("2026/12/a b+c.png".into()));
        assert_eq!(try_get_object_key(&s, "HTTPS://S3.AmazonAWS.com:443/mybucket/x.png?v=1#top"), Some("x.png".into()));
        // Another bucket, host, scheme or port, the base itself, or no URL at all: no key.
        assert_eq!(try_get_object_key(&s, "https://s3.amazonaws.com/otherbucket/x.png"), None);
        assert_eq!(try_get_object_key(&s, "https://s3.amazonaws.com/mybucketx/x.png"), None);
        assert_eq!(try_get_object_key(&s, "https://example.com/mybucket/x.png"), None);
        assert_eq!(try_get_object_key(&s, "http://s3.amazonaws.com/mybucket/x.png"), None);
        assert_eq!(try_get_object_key(&s, "https://s3.amazonaws.com:8443/mybucket/x.png"), None);
        assert_eq!(try_get_object_key(&s, "https://s3.amazonaws.com/mybucket/"), None);
        assert_eq!(try_get_object_key(&s, "not a url"), None);
        // A custom CNAME: the key is the whole path, without the bucket.
        let mut cname = settings();
        cname.use_custom_cname = true;
        cname.custom_domain = Some("cdn.example.com".into());
        assert_eq!(try_get_object_key(&cname, "https://cdn.example.com/shots/x.png"), Some("shots/x.png".into()));
        // An IPv6 endpoint with a port.
        let mut local = settings();
        local.endpoint = Some("http://[::1]:9000".into());
        assert_eq!(try_get_object_key(&local, "http://[::1]:9000/mybucket/x.png"), Some("x.png".into()));
        assert_eq!(try_get_object_key(&local, "http://[::1]/mybucket/x.png"), None);
    }

    #[test]
    fn preview_url_ignores_path_style() {
        // AmazonS3.cs:974-989: GetObjectBaseURL never reads UsePathStyle (only CreateRequestData:628
        // does, for the request host), and the page's UsePathStyle checkbox has no UpdatePreview callback
        // (DestinationSettingsPageBuilder.cs:269-270), so toggling it leaves the preview unchanged.
        let mut s = settings();
        s.use_path_style = true;
        assert_eq!(s3_preview_url(&s), "https://s3.amazonaws.com/mybucket/example.png");
    }

    #[test]
    fn preview_url_custom_cname_domain() {
        // AmazonS3.cs:978-982: with UseCustomCNAME and a non-empty CustomDomain the base URL is the domain
        // parsed by ShareXCustomUploaderSyntaxParser, which returns a token-free domain unchanged
        // (ShareXSyntaxParser.cs:39-47), and FixPrefix adds the scheme; the bucket is not in the URL.
        let mut s = settings();
        s.use_custom_cname = true;
        s.custom_domain = Some("cdn.example.com".into());
        assert_eq!(s3_preview_url(&s), "https://cdn.example.com/example.png");
    }

    #[test]
    fn preview_url_custom_cname_empty_domain() {
        // AmazonS3.cs:978: the CNAME branch needs a non-empty CustomDomain; an empty one falls through to
        // the else branch (985), `CombineURL(Endpoint, Bucket)`, like the non-CNAME case.
        let mut s = settings();
        s.use_custom_cname = true;
        s.custom_domain = None;
        assert_eq!(s3_preview_url(&s), "https://s3.amazonaws.com/mybucket/example.png");
        // IsNullOrEmpty treats an empty-string domain the same way.
        s.custom_domain = Some(String::new());
        assert_eq!(s3_preview_url(&s), "https://s3.amazonaws.com/mybucket/example.png");
    }

    #[test]
    fn preview_url_empty_bucket_or_endpoint() {
        // AmazonS3.cs:933: GenerateURL returns "" (939) when Endpoint or Bucket is empty, so the preview
        // row stays blank until both are filled in.
        let mut s = settings();
        s.bucket = None;
        assert_eq!(s3_preview_url(&s), "");
        s.bucket = Some(String::new());
        assert_eq!(s3_preview_url(&s), "");
        let mut s = settings();
        s.endpoint = None;
        assert_eq!(s3_preview_url(&s), "");
    }

    #[test]
    fn preview_url_non_amazon_endpoint() {
        // AmazonS3.cs:985: GetObjectBaseURL combines whatever endpoint is set (no `.amazonaws.com`
        // special case), so a MinIO-style endpoint with scheme and port goes in verbatim, and FixPrefix
        // (URLHelpers.cs:434-442) keeps the existing `http://` prefix instead of adding `https://`.
        let mut s = settings();
        s.endpoint = Some("http://minio.example.com:9000".into());
        assert_eq!(s3_preview_url(&s), "http://minio.example.com:9000/mybucket/example.png");
    }

    #[test]
    fn preview_url_object_prefix_name_parser_tokens() {
        // AmazonS3.cs:919: the prefix is parsed through NameParser (FilePath); %y is the year
        // (NameParser.cs:130) and %mo the zero-padded month (131), so `ShareX/%y/%mo` at a pinned instant
        // becomes `ShareX/2026/11`, and URLEncode (AmazonS3.cs:935) keeps the `/` separators (isPath).
        let mut s = settings();
        s.object_prefix = Some("ShareX/%y/%mo".into());
        let instant = chrono::Local.with_ymd_and_hms(2026, 11, 25, 10, 30, 0).unwrap();
        assert_eq!(
            s3_preview_url_at(&s, instant),
            "https://s3.amazonaws.com/mybucket/ShareX/2026/11/example.png"
        );
    }

    #[test]
    fn preview_url_remove_extension_image() {
        // AmazonS3.cs:921-925: `example.png` is an image file, so RemoveExtensionImage strips the extension
        // (Path.GetFileNameWithoutExtension) and the preview ends in `example`.
        let mut s = settings();
        s.remove_extension_image = true;
        assert_eq!(s3_preview_url(&s), "https://s3.amazonaws.com/mybucket/example");
        // RemoveExtensionText and RemoveExtensionVideo leave the image name alone (922-923: png is
        // neither a text nor a video file).
        let mut s = settings();
        s.remove_extension_text = true;
        s.remove_extension_video = true;
        assert_eq!(s3_preview_url(&s), "https://s3.amazonaws.com/mybucket/example.png");
    }

    #[test]
    fn preview_url_helper_and_remote_storage_validation() {
        let mut s = AmazonS3Settings::default();
        assert!(!is_valid_s3_remote_storage(&s));

        s.access_key_id = Some("AKIAEXAMPLE".into());
        s.secret_access_key = Some("secret".into());
        s.endpoint = Some("s3.amazonaws.com".into());
        assert!(!is_valid_s3_remote_storage(&s));

        s.bucket = Some("mybucket".into());
        assert!(is_valid_s3_remote_storage(&s));

        s.endpoint = Some(String::new());
        assert!(!is_valid_s3_remote_storage(&s));
    }
}
