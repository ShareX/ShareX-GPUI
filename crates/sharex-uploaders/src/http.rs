//! HTTP requests of the uploaders (`Uploader.SendRequest*`): bodies streamed with progress, multipart forms,
//! cancellation, and the error report ShareX shows when a request fails.

use crate::UploadData;
use crate::proxy_relay::{ProxyRelay, Tunnel, Upstream};
use crate::url;
use sharex_l10n::{tr, uploaders as s};
use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::net::ToSocketAddrs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// Upload progress (`ProgressManager`).
#[derive(Clone, Copy, Debug, Default)]
pub struct Progress {
    pub position: u64,
    pub length: u64,
    /// Bytes per second.
    pub speed: f64,
    pub elapsed: Duration,
}

impl Progress {
    pub fn percentage(&self) -> f64 {
        // `(double)Position / Length * 100`, in that order: 29 of 100 is 28.999999999999996, shown as 28%.
        if self.length == 0 { 0.0 } else { self.position as f64 / self.length as f64 * 100.0 }
    }

    /// The estimated time left; none without a speed, or when it would be too long for a `Duration` (a speed near zero),
    /// which `from_secs_f64` panicked on.
    pub fn remaining(&self) -> Option<Duration> {
        (self.speed > 0.0).then(|| Duration::try_from_secs_f64(self.length.saturating_sub(self.position) as f64 / self.speed).ok()).flatten()
    }
}

pub type ProgressFn = Arc<dyn Fn(Progress) + Send + Sync>;

/// What an uploader calls with the URL a file will have, before it sends it (`EarlyURLCopyRequested`).
pub type EarlyUrlFn = Arc<dyn Fn(&str) + Send + Sync>;

/// What an upload reports to and is controlled by: progress, cancellation and the accumulated errors.
#[derive(Clone)]
pub struct Job {
    pub progress: Option<ProgressFn>,
    pub cancel: Arc<AtomicBool>,
    /// The proxy the job's requests go through (`ProxyInfo`), decided per request.
    pub proxy: Option<ProxySettings>,
    /// The known hosts file SFTP trusts host keys through (`<settings folder>/SftpKnownHosts`), set by the app. None
    /// refuses SFTP, as a key that cannot be remembered is never accepted.
    pub known_hosts: Option<std::path::PathBuf>,
    /// Told the URL as soon as an uploader that knows it beforehand has it (S3, Azure, Google Cloud Storage, FTP and
    /// SFTP), for "Early copy URL".
    pub early_url: Option<EarlyUrlFn>,
}

impl Job {
    /// The job for a request whose progress isn't the upload's (a chunk, the calls before and after): the same cancel
    /// flag and proxy, no progress, no known hosts and no early URL.
    pub fn without_progress(&self) -> Job {
        Job { progress: None, cancel: self.cancel.clone(), proxy: self.proxy.clone(), known_hosts: None, early_url: None }
    }
}

impl Default for Job {
    fn default() -> Self {
        Self { progress: None, cancel: Arc::new(AtomicBool::new(false)), proxy: None, known_hosts: None, early_url: None }
    }
}

impl Job {
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// `OnEarlyURLCopyRequested`: hands a non-empty `url` to [`Job::early_url`].
    pub fn early_url_known(&self, url: &str) {
        if let Some(f) = self.early_url.as_ref().filter(|_| !url.is_empty()) {
            f(url);
        }
    }
}

/// `ResponseInfo`.
#[derive(Clone, Debug, Default)]
pub struct ResponseInfo {
    pub status: u16,
    pub status_text: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub text: String,
    pub bytes: Vec<u8>,
}

impl ResponseInfo {
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// The body parsed as JSON, or `None` when the status is not a success or the body does not parse.
    pub fn json_if_success<T: serde::de::DeserializeOwned>(&self) -> Option<T> {
        if !self.is_success() {
            return None;
        }
        serde_json::from_str(&self.text).ok()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// A request body.
pub enum Body {
    None,
    Bytes(Vec<u8>, Option<String>),
    /// A file or data streamed with progress.
    Stream { data: UploadData, content_type: Option<String> },
    /// One range of a larger upload (`SendRequestFileRangeAsync`): the `len` bytes of `data` from `position`, read
    /// from it as they are sent. Its progress runs on from `position` against the whole data, not from 0 to 100% per
    /// range.
    StreamRange { data: UploadData, content_type: Option<String>, position: u64, len: u64 },
    Multipart(Multipart),
    /// A `multipart/related` body with a JSON metadata part followed by a file part.
    MultipartRelated {
        boundary: String,
        metadata_json: String,
        data: UploadData,
        file_content_type: String,
    },
}

impl Body {
    /// Whether the body gives the header `name` of its request: the length always, the type when it has one.
    fn sets_header(&self, name: &str) -> bool {
        let typed = match self {
            Self::None => false,
            Self::Bytes(_, content_type) | Self::Stream { content_type, .. } | Self::StreamRange { content_type, .. } => content_type.is_some(),
            Self::Multipart(_) | Self::MultipartRelated { .. } => true,
        };
        name.eq_ignore_ascii_case("content-length") || typed && name.eq_ignore_ascii_case("content-type")
    }

    /// A JSON request body (`application/json`).
    pub fn json(bytes: impl Into<Vec<u8>>) -> Self {
        Self::Bytes(bytes.into(), Some("application/json".into()))
    }

    /// An `application/x-www-form-urlencoded` body of `args` (`URLHelpers.CreateQueryString`).
    pub fn form(args: &[(String, String)]) -> Self {
        Self::Bytes(crate::url::query_string(args, false).into_bytes(), Some("application/x-www-form-urlencoded".into()))
    }

    /// Builds a `multipart/related` body (`CreateRelatedMultipartContent`) for JSON metadata + file bytes.
    pub fn multipart_related(metadata_json: impl Into<String>, file_name: &str, data: UploadData) -> Self {
        Self::MultipartRelated {
            boundary: format!("--------------------{:x}", fastrand::u64(..)),
            metadata_json: metadata_json.into(),
            data,
            file_content_type: mime_type(file_name),
        }
    }
}

fn multipart_related_parts(boundary: &str, metadata_json: &str, file_content_type: &str) -> (Vec<u8>, Vec<u8>) {
    let ct = if file_content_type.is_empty() { "application/octet-stream" } else { file_content_type };
    let head = format!(
        "--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{metadata_json}\r\n--{boundary}\r\nContent-Type: {ct}\r\n\r\n"
    );
    let tail = format!("\r\n--{boundary}--\r\n");
    (head.into_bytes(), tail.into_bytes())
}

/// A `multipart/form-data` body: text fields and at most one file.
pub struct Multipart {
    pub boundary: String,
    pub fields: Vec<(String, String)>,
    pub file: Option<(String, String, UploadData)>,
}

impl Multipart {
    pub fn new(fields: Vec<(String, String)>) -> Self {
        Self { boundary: format!("--------------------{:x}", fastrand::u64(..)), fields, file: None }
    }

    pub fn file(mut self, form_name: &str, file_name: &str, data: UploadData) -> Self {
        self.file = Some((form_name.into(), file_name.into(), data));
        self
    }

    /// The parts before and after the file data.
    fn parts(&self) -> (Vec<u8>, Vec<u8>) {
        // Raw UTF-8 names like browsers send, quoted with `"` and `\` escaped.
        let quote = |v: &str| format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"").replace('\r', "%0D").replace('\n', "%0A"));
        let mut head = String::new();
        for (k, v) in self.fields.iter().filter(|(k, _)| !k.is_empty()) {
            head.push_str(&format!("--{}\r\nContent-Disposition: form-data; name={}\r\n\r\n{v}\r\n", self.boundary, quote(k)));
        }
        let mut tail = String::new();
        if let Some((form, name, _)) = &self.file {
            head.push_str(&format!(
                "--{}\r\nContent-Disposition: form-data; name={}; filename={}\r\nContent-Type: {}\r\n\r\n",
                self.boundary,
                quote(form),
                quote(name),
                mime_type(name)
            ));
            tail.push_str("\r\n");
        }
        tail.push_str(&format!("--{}--\r\n", self.boundary));
        (head.into_bytes(), tail.into_bytes())
    }

    pub fn content_type(&self) -> String {
        format!("multipart/form-data; boundary={}", self.boundary)
    }
}

/// The `Authorization: Basic` header for `username` and `password` (`CreateAuthenticationHeader`).
pub(crate) fn basic_auth_header(username: &str, password: &str) -> (String, String) {
    use base64::Engine;
    let token = base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}"));
    ("Authorization".to_string(), format!("Basic {token}"))
}

/// `MimeTypes.GetMimeTypeFromFileName`.
pub fn mime_type(file_name: &str) -> String {
    mime_guess::from_path(file_name).first_raw().unwrap_or("application/octet-stream").to_string()
}

/// `ProgressManager`: the upload position, and a speed that is the average of the last ten samples, each the bytes sent
/// over more than 250 ms. An upload that ends within its first 250 ms has no speed. The time to every update is passed
/// in, so the sampling is tested without a clock.
#[derive(Clone, Debug)]
pub(crate) struct ProgressManager {
    position: u64,
    length: u64,
    speed: f64,
    started: Instant,
    /// `startTimer` stops when the position reaches the length.
    stopped: Option<Duration>,
    /// `smoothTimer` and `speedTest`: when the current sample started and the bytes sent since.
    sample_started: Instant,
    sample_bytes: u64,
    /// `FixedSizedQueue<double>(10)`.
    samples: std::collections::VecDeque<f64>,
}

impl ProgressManager {
    /// `smoothTime`.
    const SAMPLE_TIME: Duration = Duration::from_millis(250);
    const AVERAGED_SAMPLES: usize = 10;

    pub(crate) fn new(length: u64, now: Instant) -> Self {
        Self::starting_at(length, 0, now)
    }

    /// `new ProgressManager(length, position)`: an upload that starts at `position`.
    pub(crate) fn starting_at(length: u64, position: u64, now: Instant) -> Self {
        Self {
            position,
            length,
            speed: 0.0,
            started: now,
            stopped: None,
            sample_started: now,
            sample_bytes: 0,
            samples: std::collections::VecDeque::with_capacity(Self::AVERAGED_SAMPLES),
        }
    }

    /// `UpdateProgress`: whether to report the progress, which is when the upload reaches its length and when a sample
    /// ends (`ElapsedMilliseconds > smoothTime`, in whole milliseconds).
    pub(crate) fn update(&mut self, bytes: u64, now: Instant) -> bool {
        self.position += bytes;
        self.sample_bytes += bytes;
        if self.position >= self.length {
            self.position = self.length;
            self.stopped.get_or_insert(now - self.started);
            return true;
        }
        let sample = now - self.sample_started;
        if sample.as_millis() > Self::SAMPLE_TIME.as_millis() {
            if self.samples.len() == Self::AVERAGED_SAMPLES {
                self.samples.pop_front();
            }
            self.samples.push_back(self.sample_bytes as f64 / sample.as_secs_f64());
            self.speed = self.samples.iter().sum::<f64>() / self.samples.len() as f64;
            self.sample_bytes = 0;
            self.sample_started = now;
            return true;
        }
        false
    }

    /// `if (AllowReportProgress && progress.UpdateProgress(bytes)) OnProgressChanged(progress)`.
    pub(crate) fn report(&mut self, job: &Job, bytes: u64) {
        self.report_at(job, bytes, Instant::now());
    }

    fn report_at(&mut self, job: &Job, bytes: u64, now: Instant) {
        if self.update(bytes, now)
            && let Some(f) = &job.progress
        {
            f(self.progress(now));
        }
    }

    pub(crate) fn progress(&self, now: Instant) -> Progress {
        Progress { position: self.position, length: self.length, speed: self.speed, elapsed: self.stopped.unwrap_or(now - self.started) }
    }
}

/// `Uploader.BufferSize`: how many bytes an upload writes at a time, so how often it reports progress and checks for a
/// cancel. The app sets it from `BufferSizePower` (`2^power` KiB, 32 KiB by default).
static UPLOAD_BUFFER_SIZE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(32 * 1024);

/// `uploader.BufferSize = (int)Math.Pow(2, BufferSizePower) * 1024` (`WorkerTask.UploadData`); the power is kept to
/// the settings page's 0 to 13 (1 KiB to 8 MiB).
pub fn set_buffer_size_power(power: i32) {
    UPLOAD_BUFFER_SIZE.store(buffer_size_for_power(power), std::sync::atomic::Ordering::Relaxed);
}

/// The upload buffer size for `BufferSizePower`.
pub fn buffer_size_for_power(power: i32) -> usize {
    1024usize << power.clamp(0, 13)
}

/// The upload buffer size ([`set_buffer_size_power`]).
pub fn buffer_size() -> usize {
    UPLOAD_BUFFER_SIZE.load(std::sync::atomic::Ordering::Relaxed)
}

/// A reader that reports progress and stops when the job is cancelled. The bytes of a read count when the next read
/// is asked for, ending with the read at the end of the body: the request has written them by then, as `TransferData`
/// counts a chunk after writing it.
struct ProgressReader<R> {
    inner: R,
    job: Job,
    /// Only the file part counts toward progress.
    counted: (u64, u64),
    position: u64,
    /// The counted bytes of the last read, not yet in `progress`.
    pending: u64,
    progress: ProgressManager,
}

impl<R> ProgressReader<R> {
    fn new(inner: R, job: &Job, counted: (u64, u64)) -> Self {
        Self { inner, job: job.clone(), counted, position: 0, pending: 0, progress: ProgressManager::new(counted.1 - counted.0, Instant::now()) }
    }

    /// A range of a larger upload: the progress starts at `position` of `total`.
    fn starting_at(mut self, position: u64, total: u64) -> Self {
        self.progress = ProgressManager::starting_at(total, position, Instant::now());
        self
    }
}

impl<R: Read> Read for ProgressReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.job.is_cancelled() {
            return Err(std::io::Error::other("cancelled"));
        }
        let written = std::mem::take(&mut self.pending);
        if written > 0 {
            let now = Instant::now();
            if self.progress.update(written, now)
                && let Some(f) = &self.job.progress
            {
                f(self.progress.progress(now));
            }
        }
        // At most a buffer's worth, as `ProgressStreamContent` copies `BufferSize` bytes at a time.
        let limit = buf.len().min(buffer_size());
        let n = self.inner.read(&mut buf[..limit])?;
        let start = self.position;
        self.position += n as u64;
        let (from, to) = self.counted;
        self.pending = self.position.min(to).saturating_sub(start.max(from));
        Ok(n)
    }
}

/// HTTP methods (`HttpMethod`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
        }
    }

    pub fn parse(s: &str) -> Method {
        match s.to_ascii_uppercase().as_str() {
            "GET" => Method::Get,
            "PUT" => Method::Put,
            "PATCH" => Method::Patch,
            "DELETE" => Method::Delete,
            _ => Method::Post,
        }
    }
}

/// `ProxyInfo` (`ProxySettings.*` in `ApplicationConfig`): the settings a job resolves its proxy
/// from, request by request. `method` is `ProxyMethod` as it is serialized: "None", "Manual" or
/// "Automatic".
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ProxySettings {
    pub method: String,
    pub host: String,
    pub port: i64,
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for ProxySettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProxySettings")
            .field("method", &self.method)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &crate::oauth::redact_str(&self.password))
            .finish()
    }
}

impl ProxySettings {
    /// `ProxyInfo.GetWebProxy` for one request URL: the proxy it goes through, or `None` to go
    /// direct. Manual needs a host and a port (`IsValidProxy`); automatic takes the proxy the
    /// environment names for the target's scheme and applies the settings' credentials to it; the
    /// none method goes direct. `WebProxy`'s `BypassOnLocal` covers local targets first, whatever
    /// the method.
    pub fn url_for(&self, target: &str) -> Option<String> {
        if bypass_on_local(url_host(target)) {
            return None;
        }
        match self.method.as_str() {
            "None" => None,
            // .NET reads the environment variables first, then the operating system's settings.
            "Automatic" => match system_env_proxy(is_https(target)) {
                Some(from_env) => self.automatic_from(Some(&from_env), no_proxy_env().as_deref().unwrap_or(""), target),
                None => self.automatic_from(crate::sys::system_proxy(target).as_deref(), "", target),
            },
            // A missing method is the legacy default: `ProxyInfo()` starts as Manual, and the
            // settings window shows Manual for anything it does not recognize.
            _ => self.manual_url(),
        }
    }

    /// `IsValidProxy` and `WebProxy("host:port", credentials)`: manual needs both a host and a
    /// port. A host typed with a scheme keeps it (`socks5://proxy.local` is a socks5 proxy, no
    /// scheme is http), and an IPv6 host is bracketed as a proxy URL writes it. A scheme the HTTP
    /// client does not take stays too, so the request fails as `SocketsHttpHandler`'s does. A
    /// username without a password still authenticates (`NetworkCredential`).
    fn manual_url(&self) -> Option<String> {
        if self.host.is_empty() || !(1..=65535).contains(&self.port) {
            return None;
        }
        let (scheme, host) = match self.host.split_once("://") {
            Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest),
            None => ("http".to_string(), self.host.as_str()),
        };
        let credentials = if self.username.is_empty() && self.password.is_empty() {
            None
        } else {
            Some((self.username.as_str(), self.password.as_str()))
        };
        Some(build_proxy_url(&scheme, credentials, host, Some(self.port as u16)))
    }

    /// The automatic method (`GetDefaultWebProxy` then `GetWebProxy`): legacy takes the system
    /// proxy's host and port and applies the settings' Username and Password to them, so the same
    /// happens to the proxy the environment names. The environment's own credentials are kept when
    /// the settings have none, percent-decoded as a URL writes them. `no_proxy` is the NO_PROXY list
    /// for the target, already read. A proxy URL with a scheme the HTTP client does not take is
    /// skipped and the request goes direct, as `HttpEnvironmentProxy` skips it.
    fn automatic_from(&self, from_env: Option<&str>, no_proxy: &str, target: &str) -> Option<String> {
        let from_env = from_env?;
        let (host, port) = url_host_port(target);
        if no_proxy_list_bypasses(no_proxy, host, port) {
            return None;
        }
        let Some((scheme, host, port, credentials)) = parse_proxy_url(from_env) else {
            log::warn!("upload proxy ignored: the automatic proxy's URL is malformed, uploading direct");
            return None;
        };
        if ProxyKind::from_scheme(scheme.as_deref()).is_none() {
            log::warn!("upload proxy ignored: the automatic proxy's URL has a scheme the HTTP client does not take, uploading direct");
            return None;
        }
        let scheme = scheme.map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| "http".to_string());
        let scheme = scheme.as_str();
        let credentials = if !self.username.is_empty() || !self.password.is_empty() {
            Some((self.username.as_str(), self.password.as_str()))
        } else {
            credentials.as_ref().map(|(u, p)| (u.as_str(), p.as_str()))
        };
        Some(build_proxy_url(scheme, credentials, &host, port))
    }
}

/// The automatic method's proxy from the environment, which .NET reads before the operating
/// system's settings (`HttpEnvironmentProxy`): the proxy named for the target's scheme —
/// `HTTPS_PROXY` or `HTTP_PROXY` first, then `ALL_PROXY`, either case. Without one, the system's
/// settings are read ([`crate::sys::system_proxy`]: Internet Options on Windows).
fn system_env_proxy(https: bool) -> Option<String> {
    env_proxy_names(https).into_iter().find_map(|name| std::env::var(name).ok().filter(|p| !p.is_empty()))
}

fn env_proxy_names(https: bool) -> [&'static str; 4] {
    if https {
        ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
    } else {
        ["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
    }
}

/// The first non-empty `NO_PROXY`/`no_proxy` variable: an empty NO_PROXY does not hide a
/// non-empty no_proxy.
fn no_proxy_env() -> Option<String> {
    ["NO_PROXY", "no_proxy"].into_iter().find_map(|name| std::env::var(name).ok().filter(|list| !list.trim().is_empty()))
}

/// A NO_PROXY list: `*` covers everything, an entry covers its host and every domain under it, an
/// entry with a port covers that host and port, and a CIDR range like `10.0.0.0/8` covers the
/// addresses inside it.
fn no_proxy_list_bypasses(list: &str, host: &str, port: Option<u16>) -> bool {
    let host = host.to_ascii_lowercase();
    list.split(',').any(|entry| {
        let entry = entry.trim();
        if entry == "*" {
            return true;
        }
        let entry = entry.trim_start_matches('.');
        if entry.is_empty() {
            return false;
        }
        // An entry may name one port of its host. An IPv6 address, which has colons of its own, names it after its
        // brackets, as it does a range.
        let is_port = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit());
        let (entry, entry_port) = match entry.strip_prefix('[') {
            Some(inner) => match inner.split_once(']') {
                Some((address, rest)) => match rest.strip_prefix(':').filter(|p| is_port(p)) {
                    Some(p) => (address.to_string(), p.parse::<u16>().ok()),
                    None => (format!("{address}{rest}"), None),
                },
                None => (inner.to_string(), None),
            },
            None => match entry.split_once(':').filter(|(_, p)| is_port(p)) {
                Some((e, p)) => (e.to_string(), p.parse::<u16>().ok()),
                None => (entry.to_string(), None),
            },
        };
        let entry = entry.as_str();
        if entry_port.is_some() && entry_port != port {
            return false;
        }
        if let Some((network, prefix)) = entry.split_once('/')
            && let (Ok(network), Ok(address), Ok(prefix)) = (
                network.parse::<std::net::IpAddr>(),
                host.parse::<std::net::IpAddr>(),
                prefix.parse::<u8>(),
            )
        {
            return cidr_contains(network, prefix, address);
        }
        let entry = entry.to_ascii_lowercase();
        host == entry || host.ends_with(&format!(".{entry}"))
    })
}

/// Whether an address is inside a network range like `10.0.0.0/8`; the families must match.
fn cidr_contains(network: std::net::IpAddr, prefix: u8, address: std::net::IpAddr) -> bool {
    match (network, address) {
        (std::net::IpAddr::V4(network), std::net::IpAddr::V4(address)) if prefix <= 32 => {
            let mask = if prefix == 0 { 0 } else { u32::MAX << (32 - prefix) };
            u32::from(network) & mask == u32::from(address) & mask
        }
        (std::net::IpAddr::V6(network), std::net::IpAddr::V6(address)) if prefix <= 128 => {
            let mask = if prefix == 0 { 0 } else { u128::MAX << (128 - prefix) };
            u128::from(network) & mask == u128::from(address) & mask
        }
        _ => false,
    }
}

/// `WebProxy`'s `BypassOnLocal`: loopback addresses and single-label names (no dot, `localhost`
/// included) are reached directly, never through the proxy. A host that happens to start with
/// `127.` is a name, not a loopback address.
fn bypass_on_local(host: &str) -> bool {
    match host.parse::<std::net::IpAddr>() {
        Ok(ip) => ip.is_loopback(),
        Err(_) => !host.contains('.'),
    }
}

/// The authority of a request URL as its parts: the host (no brackets) and the port it names.
fn url_host_port(url: &str) -> (&str, Option<u16>) {
    let rest = match url.split_once("://") {
        Some((_, rest)) => rest,
        None => url,
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = match authority.rsplit_once('@') {
        Some((_, host)) => host,
        None => authority,
    };
    if let Some(inner) = authority.strip_prefix('[') {
        let (host, after) = inner.split_once(']').unwrap_or((inner, ""));
        return (host, after.strip_prefix(':').and_then(|p| p.parse().ok()));
    }
    match authority.rsplit_once(':') {
        Some((host, port)) => (host, port.parse().ok()),
        None => (authority, None),
    }
}

/// The host of a request URL: after the scheme and the userinfo, without port or brackets.
fn url_host(url: &str) -> &str {
    url_host_port(url).0
}

/// An IPv6 host as a proxy URL writes it: `2001:db8::1` becomes `[2001:db8::1]`, brackets already
/// there stay. Only a host that parses as IPv6 is bracketed, never a name that merely has a colon.
fn bracket_ipv6(host: &str) -> String {
    let inner = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
    if inner.parse::<std::net::Ipv6Addr>().is_ok() { format!("[{inner}]") } else { host.to_string() }
}

/// A proxy URL from its parts: the host bracketed when IPv6, the port only when the URL has one
/// (the HTTP client defaults it by scheme) and the credentials when there are any.
fn build_proxy_url(scheme: &str, credentials: Option<(&str, &str)>, host: &str, port: Option<u16>) -> String {
    let host = bracket_ipv6(host);
    let credentials = credentials.map(|(u, p)| format!("{u}:{p}@")).unwrap_or_default();
    match port {
        Some(port) => format!("{scheme}://{credentials}{host}:{port}"),
        None => format!("{scheme}://{credentials}{host}"),
    }
}

/// A proxy URL as its parts: scheme, host, port and percent-decoded credentials. An IPv6 host
/// carries no brackets here, and credentials without a password are dropped (the HTTP client
/// rejects them whole).
type ProxyUrlParts = (Option<String>, String, Option<u16>, Option<(String, String)>);

fn parse_proxy_url(url: &str) -> Option<ProxyUrlParts> {
    let url = url.trim().trim_end_matches('/');
    let (scheme, rest) = match url.split_once("://") {
        Some((scheme, rest)) => (Some(scheme.to_string()), rest),
        None => (None, url),
    };
    let rest = rest.split(['/', '?', '#']).next().unwrap_or("");
    let (credentials, host_part) = match rest.rsplit_once('@') {
        Some((credentials, host_part)) => (credentials.split_once(':').map(|(u, p)| (url::unescape_data_string(u), url::unescape_data_string(p))), host_part),
        None => (None, rest),
    };
    let (host, port) = if let Some(inner) = host_part.strip_prefix('[') {
        let (host, after) = inner.split_once(']')?;
        (host, after.strip_prefix(':').and_then(|p| p.parse().ok()))
    } else if host_part.matches(':').count() > 1 {
        // An IPv6 host without brackets: there is no port to tell apart from the address.
        (host_part, None)
    } else {
        match host_part.rsplit_once(':') {
            Some((host, port)) => (host, port.parse().ok()),
            None => (host_part, None),
        }
    };
    if host.is_empty() {
        return None;
    }
    Some((scheme, host.to_string(), port, credentials))
}

/// A redirect target: `Location` resolved against the URL it came from, as far as real redirect
/// headers go, with the `.` and `..` segments resolved as `Url::join` normalizes them. Absolute
/// URLs pass, `//host` keeps the scheme, `/path` joins the authority, a query joins the path and a
/// fragment is dropped; anything else replaces the last path segment.
fn resolve_location(current: &str, location: &str) -> String {
    normalize_url_path(&resolve_location_raw(current, location))
}

fn resolve_location_raw(current: &str, location: &str) -> String {
    let location = location.trim();
    if let Some((scheme, _)) = location.split_once("://")
        && !scheme.is_empty()
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    {
        return location.to_string();
    }
    let (scheme, rest) = current.split_once("://").unwrap_or(("", current));
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let path = rest.strip_prefix(authority).unwrap_or("").split(['?', '#']).next().unwrap_or("");
    if let Some(host) = location.strip_prefix("//") {
        return format!("{scheme}://{host}");
    }
    if let Some(absolute) = location.strip_prefix('/') {
        return format!("{scheme}://{authority}/{absolute}");
    }
    if let Some(query) = location.strip_prefix('?') {
        return format!("{scheme}://{authority}{path}?{query}");
    }
    if location.is_empty() || location.starts_with('#') {
        return format!("{scheme}://{authority}{path}");
    }
    let directory = match path.rfind('/') {
        Some(i) => &path[..=i],
        None => "/",
    };
    format!("{scheme}://{authority}{directory}{location}")
}

/// A URL with its path's `.` and `..` segments resolved.
fn normalize_url_path(url: &str) -> String {
    let (scheme, rest) = match url.split_once("://") {
        Some((scheme, rest)) => (format!("{scheme}://"), rest),
        None => (String::new(), url),
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let after = rest.strip_prefix(authority).unwrap_or("");
    let tail = after.find(['?', '#']).map(|i| &after[i..]).unwrap_or("");
    let path = &after[..after.len() - tail.len()];
    format!("{scheme}{authority}{}{tail}", normalize_path(path))
}

/// A path with its `.` and `..` segments resolved; a path ending in one keeps a trailing slash, and
/// `..` never climbs out of the root.
fn normalize_path(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut trailing = false;
    for segment in path.split('/') {
        match segment {
            "." => trailing = true,
            ".." => {
                if out.last() != Some(&"") {
                    out.pop();
                }
                trailing = true;
            }
            _ => {
                out.push(segment);
                trailing = false;
            }
        }
    }
    let mut path = out.join("/");
    if trailing {
        path.push('/');
    }
    path
}

/// The proxy kinds .NET's `SocketsHttpHandler` takes: http, https (TLS to the proxy), socks4,
/// socks4a, socks5 and socks5h. The scheme matches in any case, as `Uri` lower-cases it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProxyKind {
    Http,
    Https,
    Socks4,
    Socks4a,
    Socks5,
    Socks5h,
}

/// What `SocketsHttpHandler` says when a proxy has any other scheme (`net_http_invalid_proxy_scheme`).
const UNSUPPORTED_PROXY_SCHEME: &str = "Only the 'http', 'https', 'socks4', 'socks4a', 'socks5', and 'socks5h' schemes are allowed for proxies.";

impl ProxyKind {
    /// The kind a proxy URL's scheme names; no scheme is http, as `WebProxy` reads it.
    fn from_scheme(scheme: Option<&str>) -> Option<Self> {
        let Some(scheme) = scheme else { return Some(Self::Http) };
        Some(match scheme.to_ascii_lowercase().as_str() {
            "http" => Self::Http,
            "https" => Self::Https,
            "socks4" => Self::Socks4,
            "socks4a" => Self::Socks4a,
            "socks5" => Self::Socks5,
            "socks5h" => Self::Socks5h,
            _ => return None,
        })
    }

    /// The scheme ureq is given. ureq speaks plain http to a proxy, so an https proxy is handed to
    /// it as the http proxy [`ProxyRelay`] stands in for. ureq's socks5 sends host names to the
    /// proxy to resolve, which is socks5h, and what .NET does for both schemes.
    fn ureq_scheme(self) -> &'static str {
        match self {
            Self::Http | Self::Https => "http",
            Self::Socks4 => "socks4",
            Self::Socks4a => "socks4a",
            Self::Socks5 | Self::Socks5h => "socks5",
        }
    }

    fn default_port(self) -> u16 {
        match self {
            Self::Http => 80,
            Self::Https => 443,
            Self::Socks4 | Self::Socks4a | Self::Socks5 | Self::Socks5h => 1080,
        }
    }
}

/// The hostname that stands in for an IPv6 proxy inside the URLs ureq is given. It is only ever
/// answered by [`Ipv6ProxyResolver`]: never sent anywhere, never looked up.
const IPV6_PROXY_HOSTNAME: &str = "sharex-ipv6-proxy.invalid";

/// Answers the placeholder hostname with the proxy's address, and resolves anything else as usual.
/// ureq's URL parser splits host and port at the first colon, so an IPv6 address cannot ride in
/// `Proxy::new`; the agent is given the placeholder instead.
struct Ipv6ProxyResolver {
    netloc: String,
    address: std::net::SocketAddr,
}

impl ureq::Resolver for Ipv6ProxyResolver {
    fn resolve(&self, netloc: &str) -> std::io::Result<Vec<std::net::SocketAddr>> {
        if netloc == self.netloc {
            return Ok(vec![self.address]);
        }
        Ok(netloc.to_socket_addrs()?.collect())
    }
}

/// The proxy as ureq takes it: the URL ureq parses, and the resolver an IPv6 proxy needs. `None`
/// when the URL cannot be read, which is logged and goes direct, as `WebProxy`'s constructor
/// throws there and `ProxyInfo.GetWebProxy` gives no proxy. An unsupported scheme is an error, as
/// `SocketsHttpHandler` fails the request. The proxy URL is never logged: it can carry credentials.
///
/// `proxy_url` is what [`ProxySettings::url_for`] built (`scheme://[user:password@]host[:port]`),
/// so its credentials are passed on as they are, never decoded twice.
fn client_proxy(proxy_url: &str) -> anyhow::Result<Option<ClientProxy>> {
    let (scheme, rest) = match proxy_url.split_once("://") {
        Some((scheme, rest)) => (Some(scheme), rest),
        None => (None, proxy_url),
    };
    // The credentials come off first: a password may hold `/`, `?` or `#`, which end a host.
    let (credentials, host_part) = match rest.rsplit_once('@') {
        Some((credentials, host_part)) => (format!("{credentials}@"), host_part),
        None => (String::new(), rest),
    };
    let Some((_, host, port, _)) = parse_proxy_url(host_part) else {
        log::warn!("upload proxy ignored: the proxy URL is malformed, uploading direct");
        return Ok(None);
    };
    let Some(kind) = ProxyKind::from_scheme(scheme) else {
        anyhow::bail!(UNSUPPORTED_PROXY_SCHEME);
    };
    let port = port.unwrap_or(kind.default_port());
    let (url, resolver) = match host.parse::<std::net::Ipv6Addr>() {
        // An https proxy is reached by the relay, which takes the address as it is.
        Ok(address) if kind != ProxyKind::Https => {
            let netloc = format!("{IPV6_PROXY_HOSTNAME}:{port}");
            let url = format!("{}://{credentials}{netloc}", kind.ureq_scheme());
            (url, Some(Ipv6ProxyResolver { netloc, address: std::net::SocketAddr::from((address, port)) }))
        }
        _ => (format!("{}://{credentials}{}:{port}", kind.ureq_scheme(), bracket_ipv6(&host)), None),
    };
    Ok(Some(ClientProxy { kind, url, credentials, host, port, resolver }))
}

/// A proxy as [`client_proxy`] reads it for ureq.
struct ClientProxy {
    kind: ProxyKind,
    /// The URL ureq parses.
    url: String,
    /// `user:password@` as the proxy URL has them, or empty.
    credentials: String,
    /// The proxy's host, without brackets, and its port.
    host: String,
    port: u16,
    resolver: Option<Ipv6ProxyResolver>,
}

/// The crypto provider of every TLS connection the uploaders make (SMTP, FTPS, https proxies).
///
/// rustls 0.23.48 deprecated its *ring* provider for lacking post-quantum key exchange; the default one, aws-lc-rs,
/// needs CMake and NASM to build on Windows. Kept in one place so that move is a one-line change.
pub fn tls_provider() -> Arc<rustls::crypto::CryptoProvider> {
    #[allow(deprecated)]
    Arc::new(rustls::crypto::ring::default_provider())
}

/// The authorities a server's certificate may come from: the web's, and the ones the operating system trusts, as .NET
/// reads them. An antivirus that scans https, a company's proxy and a private server each have an authority only the
/// system knows; the web's are kept because Windows holds only those it has met before.
pub(crate) fn tls_roots() -> rustls::RootCertStore {
    static ROOTS: std::sync::OnceLock<rustls::RootCertStore> = std::sync::OnceLock::new();
    let load = || {
        let system = rustls_native_certs::load_native_certs();
        if !system.errors.is_empty() {
            log::warn!("some of the system's certificate authorities could not be read");
        }
        web_roots_and(system.certs)
    };
    ROOTS.get_or_init(load).clone()
}

/// The web's authorities and `system`, leaving out what is no authority: a system's store may hold anything.
fn web_roots_and(system: Vec<rustls::pki_types::CertificateDer<'static>>) -> rustls::RootCertStore {
    let mut roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    roots.add_parsable_certificates(system);
    roots
}

/// The roots an https proxy's certificate is checked against, as for an upload target's. Tests put their own
/// authority here.
fn proxy_tls_config() -> Arc<rustls::ClientConfig> {
    #[cfg(test)]
    if let Some(config) = tests::PROXY_TLS.with(|c| c.borrow().clone()) {
        return config;
    }
    crate::email::default_tls_config()
}

/// Keeps a [`ProxyRelay`] listening for as long as an agent that uses it lives.
struct KeepRelay(#[allow(dead_code)] Arc<ProxyRelay>);

impl ureq::Middleware for KeepRelay {
    fn handle(&self, request: ureq::Request, next: ureq::MiddlewareNext) -> Result<ureq::Response, ureq::Error> {
        next.handle(request)
    }
}

/// An agent for a request, and the relay its http or https proxy is reached through, if any.
#[derive(Clone)]
struct Client {
    agent: ureq::Agent,
    relay: Option<Arc<ProxyRelay>>,
}

impl Client {
    /// The `Proxy-Authorization` a plain http request carries to the relay: ureq sends it itself only on a CONNECT.
    fn relay_authorization(&self) -> Option<String> {
        self.relay.as_ref().map(|relay| relay.authorization())
    }
}

/// How long an unused connection is kept (`PooledConnectionIdleTimeout`), and how long any is
/// (`PooledConnectionLifetime`, so that a server that moved is found again). A router forgets an unused connection, and
/// so does a computer that slept or changed networks: the next upload would wait on a dead one until the system gives
/// up. The C# app keeps one for two minutes, but .NET opens another when the server reset it meanwhile, which many do
/// after a minute, where ureq fails the request.
const IDLE: Duration = Duration::from_secs(45);
const LIFETIME: Duration = Duration::from_secs(600);

/// A client that is kept for the next request. The times are the clock's, which goes on while the computer sleeps.
struct Kept {
    client: Client,
    made: SystemTime,
    /// When a request was last done with it. Each request under way holds it too.
    used: Arc<Mutex<SystemTime>>,
}

impl Kept {
    fn is_fresh(&self) -> bool {
        // A clock that was set back says nothing about the age.
        let within = |since: SystemTime, most: Duration| since.elapsed().is_ok_and(|age| age < most);
        let used = *self.used.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        within(self.made, LIFETIME) && (Arc::strong_count(&self.used) > 1 || within(used, IDLE))
    }
}

/// A client while a request uses it.
struct InUse {
    client: Client,
    used: Arc<Mutex<SystemTime>>,
}

impl std::ops::Deref for InUse {
    type Target = Client;

    fn deref(&self) -> &Client {
        &self.client
    }
}

impl Drop for InUse {
    fn drop(&mut self) {
        *self.used.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = SystemTime::now();
    }
}

/// What a client is kept for: the proxy, the server and the deadline.
type AgentKey = (Option<String>, String, Option<Duration>);
static AGENTS: LazyLock<Mutex<HashMap<AgentKey, Kept>>> = LazyLock::new(Default::default);

/// The agent for a request to `url`. Agents are kept for a while, one per proxy, server and deadline, so that a
/// connection goes from one request to the next (the chunks of one upload, the calls after it), as `HttpClient` does in
/// the C# app. A relay lives as long as the agents that use it.
fn agent(proxy_url: Option<&str>, url: &str, timeout: Option<Duration>) -> anyhow::Result<InUse> {
    let https = is_https(url);
    let server = url::remove_prefix(url).split(['/', '?', '#']).next().unwrap_or_default();
    let key: AgentKey = (proxy_url.map(str::to_string), format!("{}{server}", if https { "https://" } else { "http://" }).to_ascii_lowercase(), timeout);
    let agents = || AGENTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    {
        let mut agents = agents();
        // Dropping an agent closes the connections no request uses.
        agents.retain(|_, kept| kept.is_fresh());
        if let Some(kept) = agents.get(&key) {
            return Ok(InUse { client: kept.client.clone(), used: kept.used.clone() });
        }
    }
    let client = new_agent(proxy_url, https, timeout)?;
    let now = SystemTime::now();
    let made = InUse { client: client.clone(), used: Arc::new(Mutex::new(now)) };
    #[cfg(test)]
    if client.relay.as_ref().is_some_and(|_| tests::PROXY_TLS.with(|c| c.borrow().is_some())) {
        // A test's own certificate authority is for that test's relay only.
        return Ok(made);
    }
    agents().insert(key, Kept { client, made: now, used: made.used.clone() });
    Ok(made)
}

/// The `User-Agent` every request sends (`ShareX/<version>`).
pub(crate) fn user_agent() -> String {
    format!("ShareX/{}", sharex_core::settings::SHAREX_VERSION)
}

fn new_agent(proxy_url: Option<&str>, https: bool, timeout: Option<Duration>) -> anyhow::Result<Client> {
    let tls = crate::email::default_tls_config();
    // Redirects are followed one request at a time (`redirect_target`).
    let mut builder = ureq::AgentBuilder::new()
        .user_agent(&user_agent())
        .tls_config(tls.clone())
        .redirects(0)
        // One for each part of a file that is uploaded at the same time: ureq keeps a single one by itself.
        .max_idle_connections_per_host(crate::config::AmazonS3Settings::MAX_MULTIPART_CONCURRENCY as usize);
    if let Some(timeout) = timeout {
        // ureq's overall deadline: connecting and reading the body count against it.
        builder = builder.timeout(timeout);
    }
    let Some(ClientProxy { kind, url, credentials, host, port, resolver }) = proxy_url.map(client_proxy).transpose()?.flatten() else {
        return Ok(Client { agent: builder.build(), relay: None });
    };
    // An http or https proxy is reached through the relay, which answers its 407s: whenever there are credentials
    // to sign in with, or the logged-on user's for NTLM and Negotiate, and always for TLS to an https proxy.
    let credentials = credentials.strip_suffix('@').and_then(|c| c.split_once(':')).map(|(u, p)| (u.to_string(), p.to_string()));
    let relayed = match kind {
        ProxyKind::Https => true,
        ProxyKind::Http => credentials.is_some() || crate::sys::NtAuth::AVAILABLE,
        _ => false,
    };
    if relayed {
        let proxy_tls = (kind == ProxyKind::Https).then(proxy_tls_config);
        let relay = ProxyRelay::start(Upstream { host, port, tls: proxy_tls, credentials }, timeout)?;
        if https {
            let tunnel = Tunnel { relay: relay.clone(), tls: Arc::new(tls) };
            let builder = builder.resolver(tunnel.clone()).tls_connector(Arc::new(tunnel));
            let agent = builder.middleware(KeepRelay(relay.clone())).build();
            return Ok(Client { agent, relay: Some(relay) });
        }
        let url = format!("http://sharex:{}@{}", relay.token, relay.address);
        let proxy = ureq::Proxy::new(&url)?;
        return Ok(Client { agent: builder.proxy(proxy).middleware(KeepRelay(relay.clone())).build(), relay: Some(relay) });
    }
    if let Some(resolver) = resolver {
        builder = builder.resolver(resolver);
    }
    match ureq::Proxy::new(&url) {
        Ok(proxy) => Ok(Client { agent: builder.proxy(proxy).build(), relay: None }),
        Err(e) => {
            log::warn!("upload proxy ignored: {e}, uploading direct");
            Ok(Client { agent: builder.build(), relay: None })
        }
    }
}

fn is_http(address: &str) -> bool {
    url::strip_prefix_ignore_ascii_case(address, "http://").is_some()
}

fn is_https(address: &str) -> bool {
    url::strip_prefix_ignore_ascii_case(address, "https://").is_some()
}

/// `RedirectHandler`'s `MaxAutomaticRedirections`.
const MAX_REDIRECTS: usize = 50;

/// Where the answer to a request to `current` sends it on to (`RedirectHandler.GetUriForRedirect`), or `None` when it is
/// the answer.
fn redirect_target(status: u16, current: &str, location: Option<&str>) -> Option<String> {
    if !matches!(status, 300..=303 | 307 | 308) {
        return None;
    }
    let next = resolve_location(current, location?);
    // Only to another web address, and what was sent encrypted is not sent again in the clear.
    (is_https(&next) || is_http(&next) && !is_https(current)).then_some(next)
}

/// Whether a header stays with the host it was meant for: not sent on to where a redirect points.
fn stays_with_host(name: &str) -> bool {
    ["cookie", "authorization", "content-length"].iter().any(|h| name.eq_ignore_ascii_case(h))
}

/// Sends a request. Returns the response, also for non-2xx statuses; `Err` only when no response came.
/// The redirect chain is followed here, one request at a time, by the rules of .NET's `RedirectHandler`. ureq's own
/// redirects never send a body again, so an upload to `http://` failed on a server that answers with a 307 or 308 to
/// `https://`, and they keep one proxy for the chain, when the proxy decision (`BypassOnLocal`, the automatic method's
/// scheme-based variable, `NO_PROXY`) has to be made per request URL.
pub fn send(job: &Job, method: Method, url: &str, headers: &[(String, String)], body: Body) -> anyhow::Result<ResponseInfo> {
    send_with_timeout(job, method, url, headers, body, None)
}

/// [`send`] with an overall deadline per request (`None` waits as long as the server does, which is what uploads
/// want). For short calls that must not hang, such as the update check: a server that accepts and never answers ends
/// in an error after `timeout` instead of holding the thread for ever.
pub fn send_with_timeout(job: &Job, method: Method, url: &str, headers: &[(String, String)], body: Body, timeout: Option<Duration>) -> anyhow::Result<ResponseInfo> {
    // Not on a redirect hop: cookies and credentials go to the host they were meant for, and the next request's
    // length may not be this one's.
    let stripped: Vec<(String, String)> = headers
        .iter()
        .filter(|(k, _)| !stays_with_host(k))
        .cloned()
        .collect();
    let mut current = url.to_string();
    let mut method = method;
    let mut body = Arc::new(body);
    let mut info = send_once(job, method, &current, headers, body.clone(), timeout)?;
    for _ in 0..MAX_REDIRECTS {
        let Some(next) = redirect_target(info.status, &current, info.header("location")) else { break };
        // Between the hops a cancelled upload stops, like everywhere else in a job.
        if job.is_cancelled() {
            anyhow::bail!("cancelled");
        }
        // `RequestRequiresForceGet`: a GET without the body. Every other hop sends the same request again.
        if info.status == 303 || method == Method::Post && info.status < 303 {
            method = Method::Get;
            body = Arc::new(Body::None);
        }
        current = next;
        info = send_once(job, method, &current, &stripped, body.clone(), timeout)?;
    }
    Ok(info)
}

/// The response's header lines in order, each with its own value: `header` gives a repeated header's first value for
/// every line (two `Set-Cookie` lines showed the first cookie twice). The names are lowercase, as ureq gives them.
fn response_headers(response: &ureq::Response) -> Vec<(String, String)> {
    let mut seen = std::collections::HashMap::<String, usize>::new();
    response
        .headers_names()
        .into_iter()
        .filter_map(|name| {
            let index = seen.entry(name.clone()).or_default();
            let value = response.all(&name).get(*index).map(|v| v.to_string());
            *index += 1;
            Some((name, value?))
        })
        .collect()
}

/// Sends one request on a thread of its own, so that a cancelled job ends at once: ureq blocks while a write or the
/// server's answer takes its time, without a way to interrupt it. The thread left behind ends with its connection.
fn send_once(job: &Job, method: Method, url: &str, headers: &[(String, String)], body: Arc<Body>, timeout: Option<Duration>) -> anyhow::Result<ResponseInfo> {
    let proxy_url = job.proxy.as_ref().and_then(|p| p.url_for(url));
    let client = agent(proxy_url.as_deref(), url, timeout)?;
    let (sender, receiver) = std::sync::mpsc::channel();
    let (request_job, url, headers) = (job.clone(), url.to_string(), headers.to_vec());
    std::thread::Builder::new().name("http-request".into()).spawn(move || {
        let result = send_blocking(&client, &request_job, method, &url, &headers, &body);
        // Done with the client before the answer is out, so that the next request finds it as this one left it.
        drop(client);
        let _ = sender.send(result);
    })?;
    loop {
        match receiver.recv_timeout(Duration::from_millis(50)) {
            Ok(result) => return result,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) if job.is_cancelled() => anyhow::bail!("cancelled"),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => anyhow::bail!("the request ended without an answer"),
        }
    }
}

fn send_blocking(client: &Client, job: &Job, method: Method, url: &str, headers: &[(String, String)], body: &Body) -> anyhow::Result<ResponseInfo> {
    if let Some(relay) = &client.relay {
        // An earlier request's failure is not this one's.
        relay.take_failure();
    }
    // ureq refuses such a header too, but its error has the whole value, a password or key, and errors are logged.
    if let Some((name, _)) = headers.iter().find(|(_, v)| !v.bytes().all(|b| b == b'\t' || (0x20..0x7F).contains(&b))) {
        anyhow::bail!(tr(s::Http_Invalid_header_value).replace("{0}", name));
    }
    let mut request = client.agent.request(method.as_str(), &url::escape_address(url));
    let mut cookie_header = None;
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("cookie") {
            cookie_header = Some(v.clone());
        } else if body.sets_header(k) {
            // Set with the body below; `set` replaces a header only when its name is written the same way.
            continue;
        } else {
            request = request.set(k, v);
        }
    }
    if let Some(c) = cookie_header {
        request = request.set("Cookie", &c);
    }
    // ureq sends the relay's token itself only on a CONNECT; a plain http request through the relay carries it on
    // the request. It goes on this hop only: `send` follows the redirect chain, so a later hop never carries it to
    // its target.
    if is_http(url) && let Some(auth) = client.relay_authorization() {
        request = request.set("Proxy-Authorization", &auth);
    }
    let make = |inner: Box<dyn Read + Send>, length: u64, counted: (u64, u64)| ProgressReader::new(inner.take(length), job, counted);
    let result = match body {
        // The length is said to be 0, as .NET says it: IIS and others answer a POST that says nothing with a 411.
        Body::None if matches!(method, Method::Post | Method::Put | Method::Patch) => request.send_bytes(&[]),
        Body::None => request.call(),
        Body::Bytes(bytes, content_type) => {
            if let Some(ct) = content_type {
                request = request.set("Content-Type", ct);
            }
            request.send_bytes(bytes)
        }
        Body::Stream { data, content_type } => {
            if let Some(ct) = content_type {
                request = request.set("Content-Type", ct);
            }
            let len = data.len();
            request = request.set("Content-Length", &len.to_string());
            request.send(make(data.reader()?, len, (0, len)))
        }
        Body::StreamRange { data, content_type, position, len } => {
            if let Some(ct) = content_type {
                request = request.set("Content-Type", ct);
            }
            let total = data.len();
            let position = (*position).min(total);
            let len = (*len).min(total - position);
            request = request.set("Content-Length", &len.to_string());
            request.send(make(data.range_reader(position, len)?, len, (0, len)).starting_at(position, total))
        }
        Body::Multipart(form) => {
            let (head, tail) = form.parts();
            let data = form.file.as_ref().map(|(_, _, d)| d.clone()).unwrap_or_else(|| UploadData::from(Vec::new()));
            let (h, d, t) = (head.len() as u64, data.len(), tail.len() as u64);
            request = request.set("Content-Type", &form.content_type()).set("Content-Length", &(h + d + t).to_string());
            let reader = Cursor::new(head).chain(data.reader()?).chain(Cursor::new(tail));
            request.send(make(Box::new(reader), h + d + t, (h, h + d)))
        }
        Body::MultipartRelated { boundary, metadata_json, data, file_content_type } => {
            let (head, tail) = multipart_related_parts(boundary, metadata_json, file_content_type);
            let (h, d, t) = (head.len() as u64, data.len(), tail.len() as u64);
            request = request
                .set("Content-Type", &format!("multipart/related; boundary={boundary}"))
                .set("Content-Length", &(h + d + t).to_string());
            let reader = Cursor::new(head).chain(data.reader()?).chain(Cursor::new(tail));
            request.send(make(Box::new(reader), h + d + t, (h, h + d)))
        }
    };
    let response = match result {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(e) => {
            if job.is_cancelled() {
                anyhow::bail!("cancelled");
            }
            // ureq only saw the relay close the connection; the relay knows why.
            if let Some(failure) = client.relay.as_ref().and_then(|relay| relay.take_failure()) {
                anyhow::bail!(failure);
            }
            return Err(e.into());
        }
    };
    let info = ResponseInfo {
        status: response.status(),
        status_text: response.status_text().to_string(),
        url: response.get_url().to_string(),
        headers: response_headers(&response),
        text: String::new(),
        bytes: Vec::new(),
    };
    // One byte past the limit tells a longer response from one that fits, which would otherwise be parsed cut short.
    const MAX_RESPONSE: u64 = 64 * 1024 * 1024;
    let mut bytes = Vec::new();
    response.into_reader().take(MAX_RESPONSE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_RESPONSE {
        anyhow::bail!("Response exceeds maximum allowed size of {MAX_RESPONSE} bytes.");
    }
    let text = response_text(&bytes, info.header("content-type"));
    Ok(ResponseInfo { text, bytes, ..info })
}

/// `HttpContent.ReadAsStringAsync`: the body's text without its byte order mark, which a script saved with one puts
/// before a URL or JSON, and as Latin-1 when the type says so and the body is not UTF-8 whatever it says.
fn response_text(bytes: &[u8], content_type: Option<&str>) -> String {
    let latin1 = |t: &str| t.to_ascii_lowercase().replace('"', "").contains("charset=iso-8859-1");
    if content_type.is_some_and(latin1) && std::str::from_utf8(bytes).is_err() {
        return bytes.iter().map(|&b| char::from(b)).collect();
    }
    sharex_core::files::decode_text(bytes)
}

/// A `GET` or `HEAD` of the download helpers, following redirects as [`send`] does, each hop through the job's proxy for
/// its URL. `timeout` is each request's deadline. The response comes back whatever its status.
fn download(job: &Job, method: &str, url: &str, headers: &[(String, String)], timeout: Option<Duration>) -> anyhow::Result<ureq::Response> {
    let mut current = url.to_string();
    for hop in 0.. {
        if job.is_cancelled() {
            anyhow::bail!("cancelled");
        }
        let proxy_url = job.proxy.as_ref().and_then(|p| p.url_for(&current));
        let client = agent(proxy_url.as_deref(), &current, None)?;
        let mut request = client.agent.request(method, &url::escape_address(&current));
        for (k, v) in headers.iter().filter(|(k, _)| hop == 0 || !stays_with_host(k)) {
            request = request.set(k, v);
        }
        // As in `send_blocking`: ureq itself sends the relay's token on no plain http request.
        if is_http(&current) && let Some(auth) = client.relay_authorization() {
            request = request.set("Proxy-Authorization", &auth);
        }
        if let Some(timeout) = timeout {
            request = request.timeout(timeout);
        }
        let response = match request.call() {
            Ok(response) | Err(ureq::Error::Status(_, response)) => response,
            Err(_) if job.is_cancelled() => anyhow::bail!("cancelled"),
            Err(e) => return Err(e.into()),
        };
        match redirect_target(response.status(), &current, response.header("location")) {
            Some(next) if hop < MAX_REDIRECTS => current = next,
            _ => return Ok(response),
        }
    }
    unreachable!("the last hop returns")
}

const HEAD_TIMEOUT: Duration = Duration::from_secs(100);

/// `WebHelpers.GetFileNameFromWebServerAsync`: the `filename="..."` of a HEAD response's `Content-Disposition`.
pub fn file_name_from_server(job: &Job, url: &str) -> Option<String> {
    // `HttpClientFactory.Create` keeps `HttpClient`'s 100 second timeout.
    let response = download(job, "HEAD", url, &[], Some(HEAD_TIMEOUT)).ok()?;
    content_disposition_file_name(response.header("Content-Disposition")?)
}

fn content_disposition_file_name(header: &str) -> Option<String> {
    const MARKER: &str = "filename=\"";
    let start = header.to_ascii_lowercase().find(MARKER)? + MARKER.len();
    let rest = &header[start..];
    let name = &rest[..rest.find('"')?];
    (!name.is_empty()).then(|| name.to_string())
}

fn open_download(job: &Job, url: &str, timeout: Option<Duration>) -> anyhow::Result<(ProgressReader<Box<dyn Read + Send + Sync>>, u64)> {
    // The deadline is so that a server that accepts the connection and never answers does not hold the thread for ever.
    let response = download(job, "GET", url, &[], timeout)?;
    if !(200..300).contains(&response.status()) {
        anyhow::bail!("Response status code does not indicate success: {} ({}).", response.status(), response.status_text());
    }
    let length = response.header("Content-Length").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    // `WebHelpers.DownloadFileAsync` reports no progress: the job's progress is an upload's, so a download that runs
    // before the upload (`TaskJob.DownloadUpload`) never shows in it. No byte is counted, and the reader still stops
    // when the job is cancelled.
    let reader = ProgressReader::new(response.into_reader(), job, (0, 0));
    Ok((reader, length))
}

/// Downloads `url` into memory up to `max_bytes`, stopping when the job is cancelled or the limit is exceeded.
pub fn download_bytes(job: &Job, url: &str, max_bytes: usize) -> anyhow::Result<Vec<u8>> {
    let (reader, length) = open_download(job, url, None)?;
    download_reader_to_end(job, reader, length, max_bytes, &mut |_| {})
}

/// Downloads `url` into memory up to `max_bytes`, with a deadline, stopping when the job is cancelled or the
/// limit is exceeded.
///
/// This is the download of a file that may be big and that must not hold a thread for ever: the deadline covers
/// the whole request, the answer and the bytes that are read.
pub fn download_bytes_with_timeout(job: &Job, url: &str, max_bytes: usize, timeout: Duration) -> anyhow::Result<Vec<u8>> {
    download_bytes_with_progress(job, url, max_bytes, timeout, &mut |_| {})
}

/// [`download_bytes_with_timeout`] that tells `progress` how many bytes are read so far.
pub fn download_bytes_with_progress(job: &Job, url: &str, max_bytes: usize, timeout: Duration, progress: &mut dyn FnMut(usize)) -> anyhow::Result<Vec<u8>> {
    let (reader, length) = open_download(job, url, Some(timeout))?;
    download_reader_to_end(job, reader, length, max_bytes, progress)
}

/// Reads a download into memory, up to `max_bytes`.
fn download_reader_to_end(
    job: &Job,
    mut reader: ProgressReader<Box<dyn Read + Send + Sync>>,
    length: u64,
    max_bytes: usize,
    progress: &mut dyn FnMut(usize),
) -> anyhow::Result<Vec<u8>> {
    if length > max_bytes as u64 {
        anyhow::bail!("Response exceeds maximum allowed size of {max_bytes} bytes ({length} bytes).");
    }
    let mut out = Vec::with_capacity((length as usize).min(max_bytes).min(1024 * 1024));
    let mut buf = [0u8; 8192];
    loop {
        if job.is_cancelled() {
            anyhow::bail!("cancelled");
        }
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if out.len() + n > max_bytes {
                    anyhow::bail!("Response exceeds maximum allowed size of {max_bytes} bytes.");
                }
                out.extend_from_slice(&buf[..n]);
                progress(out.len());
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                if job.is_cancelled() {
                    anyhow::bail!("cancelled");
                }
                return Err(e.into());
            }
        }
    }
    Ok(out)
}

/// `WebHelpers.DownloadFileAsync`: downloads `url` into `path` without reporting progress, stopping when the job is
/// cancelled.
/// A failed download leaves no file behind.
pub fn download_file(job: &Job, url: &str, path: &std::path::Path) -> anyhow::Result<()> {
    let (mut reader, _) = open_download(job, url, None)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let result = std::fs::File::create(path).and_then(|mut file| std::io::copy(&mut reader, &mut file));
    if let Err(e) = result {
        let _ = std::fs::remove_file(path);
        if job.is_cancelled() {
            anyhow::bail!("cancelled");
        }
        return Err(e.into());
    }
    Ok(())
}

/// `SendRequestDownloadAsync`: a GET with `headers` (a signed request) whose body is written to `destination` as it
/// arrives, without reporting progress and without a size limit, stopping when the job is cancelled. A status that is
/// not a success is an error with the server's reply in it.
pub fn download_to_writer(job: &Job, url: &str, headers: &[(String, String)], destination: &mut dyn std::io::Write) -> anyhow::Result<()> {
    let response = download(job, "GET", url, headers, None)?;
    if !(200..300).contains(&response.status()) {
        let (code, status_text) = (response.status(), response.status_text().to_string());
        // Bytes, not text: `read_to_string` keeps nothing of a reply that is not UTF-8 or is cut inside a character.
        let mut body = Vec::new();
        let _ = response.into_reader().take(64 * 1024).read_to_end(&mut body);
        let body = String::from_utf8_lossy(&body);
        anyhow::bail!("Response status code does not indicate success: {code} ({status_text}).{}{}", if body.trim().is_empty() { "" } else { "\n" }, body.trim());
    }
    let mut reader = ProgressReader::new(response.into_reader(), job, (0, 0));
    let mut buffer = vec![0u8; buffer_size()];
    loop {
        if job.is_cancelled() {
            anyhow::bail!("cancelled");
        }
        let n = match reader.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                if job.is_cancelled() {
                    anyhow::bail!("cancelled");
                }
                return Err(e.into());
            }
        };
        destination.write_all(&buffer[..n])?;
    }
}

/// What the Stack trace section of an error report holds: the error and each cause below it, one per line, innermost
/// last. A Rust error carries no .NET stack trace, so the cause chain stands in for it (D044).
pub fn error_chain(error: &anyhow::Error) -> String {
    let mut out = error.to_string();
    for cause in error.chain().skip(1) {
        out.push_str(&format!("\nCaused by: {cause}"));
    }
    out
}

/// The error line of an [`error_report`], without its request URL, headers, response body or trace, or the first
/// line of any other error text. Log [`log_line`] instead: a transport error's text starts with the request URL.
pub fn error_message(report: &str) -> &str {
    let mut lines = report.lines();
    match lines.next() {
        Some(first) if first == tr(s::Uploader_Error_message) => lines.next().unwrap_or(""),
        first => first.unwrap_or(""),
    }
}

/// An error report or error text as one log line: its [`error_message`] with every URL cut to its host. The full
/// report holds the request URL (a key in the query string, a token in the path), response headers and body, and the
/// log file ends up in bug reports.
pub fn log_line(error: &str) -> String {
    url::redact_urls(error_message(error))
}

/// The error report of a failed request (`ProcessError`). `trace` is the Stack trace section, see [`error_chain`].
pub fn error_report(error: &str, request_url: &str, response: Option<&ResponseInfo>, trace: &str) -> String {
    let mut out = format!("{}\n{error}\n", tr(s::Uploader_Error_message));
    if !request_url.is_empty() {
        out.push_str(&format!("\n{}\n{request_url}\n", tr(s::Uploader_Request_URL)));
    }
    if let Some(r) = response {
        out.push_str(&format!("\n{}:\n({}) {}\n", tr(s::ResponseWindow_Status_code), r.status, r.status_text));
        if !r.url.is_empty() && r.url != request_url {
            out.push_str(&format!("\n{}:\n{}\n", tr(s::ResponseWindow_Response_URL), r.url));
        }
        if !r.headers.is_empty() {
            out.push_str(&format!("\n{}:\n", tr(s::ResponseWindow_Headers)));
            for (k, v) in &r.headers {
                out.push_str(&format!("{k}: {v}\n"));
            }
        }
        out.push_str(&format!("\n{}:\n{}\n", tr(s::ResponseWindow_Response_text), r.text));
    }
    out.push_str(&format!("\n{}\n{trace}", tr(s::Uploader_Stack_trace)));
    out
}

/// Sends a request and turns non-2xx responses and failures into an error report in `errors`; the response
/// comes back either way when there was one.
pub fn request(job: &Job, errors: &mut Vec<String>, method: Method, url: &str, headers: &[(String, String)], body: Body) -> Option<ResponseInfo> {
    match send(job, method, url, headers, body) {
        Ok(r) if r.is_success() => Some(r),
        Ok(r) => {
            let message = format!("Response status code does not indicate success: {} ({}).", r.status, r.status_text);
            errors.push(error_report(&message, url, Some(&r), &message));
            log::warn!("upload error: {} {}", r.status, url::redact_url(url));
            Some(r)
        }
        Err(e) => {
            if !job.is_cancelled() {
                errors.push(error_report(&e.to_string(), url, None, &error_chain(&e)));
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// The roots [`proxy_tls_config`] gives on this test's thread instead of the web roots.
        pub(super) static PROXY_TLS: std::cell::RefCell<Option<Arc<rustls::ClientConfig>>> = const { std::cell::RefCell::new(None) };
    }

    #[test]
    fn error_message_leaves_out_the_request_url_headers_and_body() {
        let r = ResponseInfo {
            status: 400,
            status_text: "Bad Request".into(),
            headers: vec![("Set-Cookie".into(), "session=SECRET-COOKIE".into())],
            text: "SECRET-BODY".into(),
            ..Default::default()
        };
        let report = error_report("Response status code does not indicate success: 400 (Bad Request).", "https://x.test/?key=SECRET-KEY", Some(&r), "trace");
        let line = error_message(&report);
        assert_eq!(line, "Response status code does not indicate success: 400 (Bad Request).");
        assert_eq!(error_message("plain error\nsecond line"), "plain error");
        assert_eq!(error_message(""), "");
        let transport = error_report("https://x.test/?key=SECRET-KEY: Connection Failed", "https://x.test/?key=SECRET-KEY", None, "");
        assert_eq!(log_line(&transport), "https://x.test/... Connection Failed");
        assert_eq!(log_line(&report), "Response status code does not indicate success: 400 (Bad Request).");
    }

    #[test]
    fn error_report_ends_with_a_stack_trace_section() {
        let r = ResponseInfo { status: 500, status_text: "Internal Server Error".into(), text: "oops".into(), ..Default::default() };
        let message = "Response status code does not indicate success: 500 (Internal Server Error).";
        let report = error_report(message, "https://example.test/up", Some(&r), message);
        let tail = format!("{}:\noops\n\n{}\n{message}", tr(s::ResponseWindow_Response_text), tr(s::Uploader_Stack_trace));
        assert!(report.ends_with(&tail), "{report}");
    }

    #[test]
    fn error_chain_lists_the_causes() {
        let e = anyhow::anyhow!("connection refused").context("sending the request").context("upload failed");
        assert_eq!(error_chain(&e), "upload failed\nCaused by: sending the request\nCaused by: connection refused");
        let report = error_report(&e.to_string(), "", None, &error_chain(&e));
        assert!(report.ends_with(&format!("{}\nupload failed\nCaused by: sending the request\nCaused by: connection refused", tr(s::Uploader_Stack_trace))), "{report}");
    }

    #[test]
    fn percentage_divides_first_like_progress_manager() {
        let p = |position, length| Progress { position, length, ..Default::default() }.percentage();
        // `(double)29 / 100 * 100` is 28.999999999999996, so `(int)` gives 28, as ShareX's taskbar and tray show.
        assert_eq!(p(29, 100) as i32, 28);
        assert_eq!(p(50, 100), 50.0);
        assert_eq!(p(1, 0), 0.0);
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn progress_manager_samples_over_250_ms() {
        let t0 = Instant::now();
        let mut m = ProgressManager::new(1_000_000, t0);
        // No report and no speed until a sample is more than 250 whole milliseconds long.
        assert!(!m.update(1000, t0 + ms(100)));
        assert!(!m.update(1000, t0 + ms(250)));
        assert!(!m.update(1000, t0 + ms(250) + Duration::from_micros(999)));
        assert_eq!(m.progress(t0 + ms(250)).speed, 0.0);
        assert!(m.update(1000, t0 + ms(251)));
        let p = m.progress(t0 + ms(251));
        assert_eq!(p.position, 4000);
        assert_eq!(p.speed, 4000.0 / 0.251);
        assert_eq!(p.elapsed, ms(251));
        // The next sample starts from the report, with only its own bytes.
        assert!(!m.update(500, t0 + ms(400)));
        assert!(m.update(500, t0 + ms(752)));
        assert_eq!(m.progress(t0 + ms(752)).speed, (4000.0 / 0.251 + 1000.0 / 0.501) / 2.0);
    }

    #[test]
    fn progress_manager_averages_the_last_ten_samples() {
        let t0 = Instant::now();
        let mut m = ProgressManager::new(u64::MAX, t0);
        let mut now = t0;
        // Twelve samples of 1 s, at 1000, 2000 ... 12000 bytes a second: the first two drop out.
        for i in 1..=12u64 {
            now += ms(1000);
            assert!(m.update(i * 1000, now));
        }
        let expected = (3..=12).map(|i| (i * 1000) as f64).sum::<f64>() / 10.0;
        assert_eq!(m.progress(now).speed, expected);
    }

    #[test]
    fn progress_manager_short_upload_has_no_speed_and_stops_the_clock() {
        let t0 = Instant::now();
        let mut m = ProgressManager::new(5000, t0);
        assert!(!m.update(3000, t0 + ms(50)));
        // Reaching the length always reports, and the position never passes it.
        assert!(m.update(4000, t0 + ms(120)));
        let p = m.progress(t0 + ms(900));
        assert_eq!((p.position, p.length), (5000, 5000));
        assert_eq!(p.speed, 0.0);
        assert_eq!(p.remaining(), None);
        // `startTimer` stopped when the upload reached its length.
        assert_eq!(p.elapsed, ms(120));
    }

    #[test]
    fn progress_manager_completion_keeps_the_last_average() {
        let t0 = Instant::now();
        let mut m = ProgressManager::new(10_000, t0);
        assert!(m.update(5000, t0 + ms(500)));
        // The last bytes end the upload without a sample of their own.
        assert!(m.update(5000, t0 + ms(2000)));
        let p = m.progress(t0 + ms(2000));
        assert_eq!(p.speed, 10_000.0);
        assert_eq!(p.remaining(), Some(Duration::ZERO));
        assert_eq!(p.elapsed, ms(2000));
        // A speed near zero gives no estimate instead of a panic.
        let crawling = Progress { position: 0, length: u64::MAX, speed: f64::MIN_POSITIVE, ..p };
        assert_eq!(crawling.remaining(), None);
    }

    #[test]
    fn progress_manager_starting_at_a_range_offset_runs_against_the_full_length() {
        // OneDrive: `new ProgressManager(fileLength, rangeStart)` per range, so a middle range never reads 100%.
        let t0 = Instant::now();
        let mut m = ProgressManager::starting_at(10_000, 4000, t0);
        assert_eq!(m.progress(t0).percentage(), 40.0);
        assert!(m.update(2000, t0 + ms(300)));
        let p = m.progress(t0 + ms(300));
        assert_eq!((p.position, p.length), (6000, 10_000));
        assert_eq!(p.speed, 2000.0 / 0.3);
        // The last range ends at the full length and reports.
        let mut last = ProgressManager::starting_at(10_000, 8000, t0);
        assert!(last.update(2000, t0 + ms(10)));
        assert_eq!(last.progress(t0 + ms(10)).percentage(), 100.0);
    }

    #[test]
    fn progress_manager_report_keeps_one_average_across_chunks() {
        // Mega: one manager for all chunks; a report only when a sample ends or the file is complete.
        let seen = Arc::new(std::sync::Mutex::new(Vec::<(u64, f64)>::new()));
        let sink = seen.clone();
        let job = Job { progress: Some(Arc::new(move |p: Progress| sink.lock().unwrap().push((p.position, p.speed)))), ..Default::default() };
        let t0 = Instant::now();
        let mut m = ProgressManager::new(300, t0);
        m.report_at(&job, 100, t0 + ms(10));
        m.report_at(&job, 100, t0 + ms(20));
        // Fast chunks within one sample report nothing.
        assert!(seen.lock().unwrap().is_empty());
        m.report_at(&job, 100, t0 + ms(30));
        assert_eq!(*seen.lock().unwrap(), vec![(300, 0.0)]);
        // A second manager: a chunk after the sample time reports, with the average from all the bytes so far.
        seen.lock().unwrap().clear();
        let mut m = ProgressManager::new(1000, t0);
        m.report_at(&job, 100, t0 + ms(100));
        m.report_at(&job, 100, t0 + ms(300));
        assert_eq!(*seen.lock().unwrap(), vec![(200, 200.0 / 0.3)]);
    }

    #[test]
    fn progress_reader_range_starts_at_its_offset() {
        let reports = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = reports.clone();
        let job = Job { progress: Some(Arc::new(move |p: Progress| seen.lock().unwrap().push((p.position, p.length)))), ..Default::default() };
        // The last 4 bytes of a 10-byte file.
        let mut reader = ProgressReader::new(Cursor::new(b"DATA".to_vec()).take(4), &job, (0, 4)).starting_at(6, 10);
        let mut buf = [0u8; 8];
        assert_eq!(reader.read(&mut buf).unwrap(), 4);
        assert_eq!(reader.read(&mut buf).unwrap(), 0);
        assert_eq!(*reports.lock().unwrap(), vec![(10, 10)]);
    }

    #[test]
    fn multipart_layout() {
        let form = Multipart::new(vec![("a".into(), "1".into())]).file("files[]", "x \"y\".png", UploadData::from(b"DATA".to_vec()));
        let (head, tail) = form.parts();
        let head = String::from_utf8(head).unwrap();
        assert!(head.contains("name=\"a\"\r\n\r\n1\r\n"));
        assert!(head.contains("name=\"files[]\"; filename=\"x \\\"y\\\".png\"\r\nContent-Type: image/png\r\n\r\n"));
        assert_eq!(String::from_utf8(tail).unwrap(), format!("\r\n--{}--\r\n", form.boundary));
    }

    #[test]
    fn multipart_related_layout() {
        let (head, tail) = multipart_related_parts("b123", r#"{"name":"shot.png"}"#, "image/png");
        assert_eq!(
            String::from_utf8(head).unwrap(),
            "--b123\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{\"name\":\"shot.png\"}\r\n--b123\r\nContent-Type: image/png\r\n\r\n"
        );
        assert_eq!(String::from_utf8(tail).unwrap(), "\r\n--b123--\r\n");
    }

    #[test]
    fn proxy_settings_none_or_invalid_go_direct() {
        let none = ProxySettings { method: "None".into(), host: "proxy.local".into(), port: 8080, ..Default::default() };
        assert_eq!(none.url_for("https://example.com/x"), None);
        // `IsValidProxy`: manual needs both a host and a port.
        for (host, port) in [("", 8080), ("proxy.local", 0), ("proxy.local", -1), ("proxy.local", 65536)] {
            let settings = ProxySettings { method: "Manual".into(), host: host.into(), port, ..Default::default() };
            assert_eq!(settings.url_for("https://example.com/x"), None, "{host}:{port}");
        }
    }

    #[test]
    fn proxy_settings_missing_method_is_manual() {
        // A missing method is the legacy default: `ProxyInfo()` starts as Manual, and the settings
        // window shows Manual for anything it does not recognize.
        for method in ["", "Manual", "Unrecognized"] {
            let settings = ProxySettings { method: method.into(), host: "proxy.local".into(), port: 8080, username: "user".into(), password: "pass".into() };
            assert_eq!(settings.url_for("https://example.com/x").as_deref(), Some("http://user:pass@proxy.local:8080"), "{method}");
        }
    }

    #[test]
    fn proxy_settings_manual() {
        let settings = ProxySettings { method: "Manual".into(), host: "proxy.local".into(), port: 8080, ..Default::default() };
        assert_eq!(settings.url_for("http://example.com/x").as_deref(), Some("http://proxy.local:8080"));
        // A username alone still authenticates, as `NetworkCredential` does.
        let credentials = ProxySettings { method: "Manual".into(), host: "proxy.local".into(), port: 8080, username: "user".into(), ..Default::default() };
        assert_eq!(credentials.url_for("http://example.com/x").as_deref(), Some("http://user:@proxy.local:8080"));
        // IPv6 hosts, brackets or not, are bracketed as a proxy URL writes them.
        for (host, url) in [("::1", "http://[::1]:8080"), ("2001:db8::1", "http://[2001:db8::1]:8080"), ("[2001:db8::1]", "http://[2001:db8::1]:8080")] {
            let settings = ProxySettings { method: "Manual".into(), host: host.into(), port: 8080, ..Default::default() };
            assert_eq!(settings.url_for("http://example.com/x").as_deref(), Some(url), "{host}");
        }
        // Only a host that parses as IPv6 is bracketed, never a name that merely has a colon.
        for (host, url) in [("proxy:local", "http://proxy:local:8080"), ("[not an address]", "http://[not an address]:8080")] {
            let settings = ProxySettings { method: "Manual".into(), host: host.into(), port: 8080, ..Default::default() };
            assert_eq!(settings.url_for("http://example.com/x").as_deref(), Some(url), "{host}");
        }
        // What comes out must be a proxy ureq accepts, credentials included.
        let url = credentials.url_for("http://example.com/x").unwrap();
        ureq::Proxy::new(&url).unwrap();
    }

    #[test]
    fn proxy_settings_host_typed_with_a_scheme() {
        for (host, url) in [
            ("http://proxy.local", "http://proxy.local:8080"),
            ("HTTP://proxy.local", "http://proxy.local:8080"),
            ("https://proxy.local", "https://proxy.local:8080"),
            ("socks4://proxy.local", "socks4://proxy.local:8080"),
            ("socks4a://proxy.local", "socks4a://proxy.local:8080"),
            ("SOCKS5://proxy.local", "socks5://proxy.local:8080"),
            ("socks5h://proxy.local", "socks5h://proxy.local:8080"),
            ("http://[2001:db8::1]", "http://[2001:db8::1]:8080"),
            // Kept, so the request fails as .NET's does.
            ("ftp://proxy.local", "ftp://proxy.local:8080"),
        ] {
            let settings = ProxySettings { method: "Manual".into(), host: host.into(), port: 8080, ..Default::default() };
            assert_eq!(settings.url_for("http://example.com/x").as_deref(), Some(url), "{host}");
        }
    }

    #[test]
    fn proxy_settings_bypass_local_targets() {
        // `WebProxy`'s `BypassOnLocal`: loopback addresses and single-label names go direct.
        let settings = ProxySettings { method: "Manual".into(), host: "proxy.local".into(), port: 8080, ..Default::default() };
        for target in ["http://localhost/x", "http://LOCALHOST:8080/x", "http://127.0.0.1/x", "http://127.55.0.9/x", "http://[::1]/x", "http://intranet/x"] {
            assert_eq!(settings.url_for(target), None, "{target}");
        }
        // Not local: addresses that are not loopback, and names that merely start with 127.
        for target in ["http://10.0.0.1/x", "http://[2001:db8::1]/x", "http://127.foo.example.com/x", "http://api.example.com/x"] {
            assert_eq!(settings.url_for(target).as_deref(), Some("http://proxy.local:8080"), "{target}");
        }
    }

    #[test]
    fn proxy_settings_automatic_applies_the_settings_credentials() {
        // Legacy takes the system proxy's host and port and applies the settings' credentials to it.
        let settings = ProxySettings { method: "Automatic".into(), username: "user".into(), password: "pass".into(), ..Default::default() };
        assert_eq!(settings.automatic_from(Some("http://env:3128"), "", "https://example.com/x").as_deref(), Some("http://user:pass@env:3128"));
        // Without settings credentials the environment's own are kept, percent-decoded.
        let settings = ProxySettings { method: "Automatic".into(), ..Default::default() };
        assert_eq!(settings.automatic_from(Some("http://u%40x:p%40ss@env:3128"), "", "https://example.com/x").as_deref(), Some("http://u@x:p@ss@env:3128"));
        assert_eq!(settings.automatic_from(Some("env:3128"), "", "https://example.com/x").as_deref(), Some("http://env:3128"));
        // The list is the target's NO_PROXY.
        assert_eq!(settings.automatic_from(Some("http://env:3128"), "example.com", "https://example.com/x"), None);
        // No system proxy, and the URL the environment gave can be unusable.
        assert_eq!(settings.automatic_from(None, "", "https://example.com/x"), None);
        assert_eq!(settings.automatic_from(Some("http://[2001:db8::1]:3128"), "", "https://example.com/x").as_deref(), Some("http://[2001:db8::1]:3128"));
    }

    #[test]
    fn proxy_settings_automatic_environment_variables_by_scheme() {
        assert_eq!(env_proxy_names(true), ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]);
        assert_eq!(env_proxy_names(false), ["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]);
    }

    #[test]
    fn no_proxy_takes_the_first_non_empty_variable() {
        // SAFETY: the only reader of these variables is `no_proxy_env`, and no other test calls it
        // (the automatic tests pass their list in), so this test owns them while it runs.
        unsafe {
            std::env::set_var("NO_PROXY", "");
            std::env::set_var("no_proxy", "example.com");
            assert_eq!(no_proxy_env().as_deref(), Some("example.com"));
            std::env::remove_var("NO_PROXY");
            std::env::remove_var("no_proxy");
        }
    }

    #[test]
    fn no_proxy_lists() {
        assert!(no_proxy_list_bypasses("*", "example.com", None));
        assert!(no_proxy_list_bypasses("example.com,other.com", "example.com", None));
        // An entry covers its subdomains, and a leading dot is the same thing.
        assert!(no_proxy_list_bypasses(".example.com", "a.example.com", None));
        assert!(no_proxy_list_bypasses("example.com", "A.Example.Com", None));
        assert!(!no_proxy_list_bypasses("example.com", "notexample.com", None));
        assert!(!no_proxy_list_bypasses("", "example.com", None));
        // An entry with a port covers that port of its host, and no other.
        assert!(no_proxy_list_bypasses("example.com:8080", "example.com", Some(8080)));
        assert!(!no_proxy_list_bypasses("example.com:8080", "example.com", Some(9090)));
        assert!(!no_proxy_list_bypasses("example.com:8080", "example.com", None));
        // CIDR ranges cover the addresses inside them, and only those.
        assert!(no_proxy_list_bypasses("10.0.0.0/8", "10.1.2.3", None));
        assert!(!no_proxy_list_bypasses("10.0.0.0/8", "192.0.2.1", None));
        assert!(no_proxy_list_bypasses("[::1]/128", "::1", None));
        assert!(!no_proxy_list_bypasses("2001:db8::/32", "2001:db9::1", None));
        // The digits after an IPv6 address's last colon are part of it, not a port.
        assert!(no_proxy_list_bypasses("2001:db8::5", "2001:db8::5", Some(443)));
        assert!(no_proxy_list_bypasses("[2001:db8::5]", "2001:db8::5", Some(443)));
        assert!(no_proxy_list_bypasses("[2001:db8::5]:8080", "2001:db8::5", Some(8080)));
        assert!(!no_proxy_list_bypasses("[2001:db8::5]:8080", "2001:db8::5", Some(443)));
    }

    #[test]
    fn proxy_kinds_are_the_schemes_dotnet_takes() {
        for (scheme, kind) in [
            (None, ProxyKind::Http),
            (Some("http"), ProxyKind::Http),
            (Some("HTTPS"), ProxyKind::Https),
            (Some("socks4"), ProxyKind::Socks4),
            (Some("socks4a"), ProxyKind::Socks4a),
            (Some("Socks5"), ProxyKind::Socks5),
            (Some("socks5h"), ProxyKind::Socks5h),
        ] {
            assert_eq!(ProxyKind::from_scheme(scheme), Some(kind), "{scheme:?}");
        }
        // `SocketsHttpHandler` refuses `socks://` (ureq would read it as socks5) and anything else.
        for scheme in ["socks", "ftp", "socks6", ""] {
            assert_eq!(ProxyKind::from_scheme(Some(scheme)), None, "{scheme}");
        }
    }

    fn proxy(url: &str) -> ClientProxy {
        client_proxy(url).unwrap().unwrap()
    }

    #[test]
    fn client_proxy_gives_ureq_a_url_it_takes() {
        for (url, ureq_url) in [
            ("http://proxy.local:8080", "http://proxy.local:8080"),
            ("http://user:pass@proxy.local:8080", "http://user:pass@proxy.local:8080"),
            ("socks4://proxy.local:1080", "socks4://proxy.local:1080"),
            ("socks4a://proxy.local", "socks4a://proxy.local:1080"),
            ("socks5://user:pass@proxy.local:1080", "socks5://user:pass@proxy.local:1080"),
            // ureq's socks5 lets the proxy resolve host names, which is socks5h.
            ("socks5h://user:pass@proxy.local:1080", "socks5://user:pass@proxy.local:1080"),
            ("http://proxy.local", "http://proxy.local:80"),
            // Credentials are passed on as the URL has them, not decoded again, whatever they hold.
            ("http://u%41:p@ss@proxy.local:8080", "http://u%41:p@ss@proxy.local:8080"),
            ("http://alice:p/s?s#@proxy.local:8080", "http://alice:p/s?s#@proxy.local:8080"),
            ("socks5://:/x@proxy.local:1080", "socks5://:/x@proxy.local:1080"),
        ] {
            let proxy = proxy(url);
            assert_eq!(proxy.url, ureq_url, "{url}");
            ureq::Proxy::new(&proxy.url).unwrap();
        }
        let https = proxy("https://user:pass@proxy.local");
        assert_eq!((https.kind, https.host.as_str(), https.port, https.credentials.as_str()), (ProxyKind::Https, "proxy.local", 443, "user:pass@"));
        // A URL that cannot be read goes direct; a scheme the HTTP stack does not take fails.
        assert!(client_proxy("http://[2001:db8::1").unwrap().is_none());
        for url in ["socks://proxy:1080", "ftp://proxy.local:8080"] {
            assert_eq!(client_proxy(url).err().map(|e| e.to_string()).as_deref(), Some(UNSUPPORTED_PROXY_SCHEME), "{url}");
            assert!(agent(Some(url), "https://example.com", None).is_err(), "{url}");
        }
    }

    #[test]
    fn ipv6_proxies_go_through_a_placeholder_the_client_can_parse() {
        for (url, scheme, port) in [("http://user:pass@[2001:db8::1]:3128", "http", 3128), ("socks5h://user:pass@[2001:db8::1]", "socks5", 1080)] {
            let proxy = proxy(url);
            let resolver = proxy.resolver.expect(url);
            assert_eq!(resolver.address, std::net::SocketAddr::from(([0x2001, 0xdb8, 0, 0, 0, 0, 0, 1], port)));
            assert_eq!(resolver.netloc, format!("{IPV6_PROXY_HOSTNAME}:{port}"));
            assert_eq!(proxy.url, format!("{scheme}://user:pass@{IPV6_PROXY_HOSTNAME}:{port}"));
            ureq::Proxy::new(&proxy.url).unwrap();
        }
        assert!(proxy("http://proxy.local:8080").resolver.is_none());
        // The relay connects to an IPv6 https proxy itself.
        let https = proxy("https://[2001:db8::1]:8443");
        assert!(https.resolver.is_none());
        assert_eq!((https.host.as_str(), https.port), ("2001:db8::1", 8443));
    }

    #[test]
    fn automatic_skips_schemes_it_cannot_use() {
        // `HttpEnvironmentProxy` skips a proxy URL whose scheme the handler does not take, so the request goes direct.
        let settings = ProxySettings { method: "Automatic".into(), ..Default::default() };
        assert_eq!(settings.automatic_from(Some("socks://env:1080"), "", "https://example.com/x"), None);
        assert_eq!(settings.automatic_from(Some("ftp://env:21"), "", "https://example.com/x"), None);
        for (from_env, url) in [
            ("https://env:3443", "https://env:3443"),
            ("SOCKS4A://env:1080", "socks4a://env:1080"),
            ("socks5h://u:p@env", "socks5h://u:p@env"),
        ] {
            assert_eq!(settings.automatic_from(Some(from_env), "", "https://example.com/x").as_deref(), Some(url), "{from_env}");
        }
    }

    /// An https proxy on 127.0.0.1 with its own certificate: answers each request it reads with the
    /// request line it got, or with a 407 asking for Basic when `ask` is set and the request has no
    /// credentials. Returns its port, a client config that trusts it (the web roots do not) and what
    /// it received.
    fn tls_proxy(answers: usize, ask: bool) -> (u16, Arc<rustls::ClientConfig>, Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{BufRead, Write};
        let mut params = rcgen::CertificateParams::new(Vec::new()).unwrap();
        params.subject_alt_names = vec![rcgen::SanType::IpAddress("127.0.0.1".parse().unwrap())];
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = params.self_signed(&key).unwrap();
        let provider = super::tls_provider();
        let server = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], rustls::pki_types::PrivateKeyDer::try_from(key.serialize_der()).unwrap())
            .unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert.der().clone()).unwrap();
        let client = rustls::ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions().unwrap().with_root_certificates(roots).with_no_client_auth();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let received = Arc::new(std::sync::Mutex::new(Vec::new()));
        let store = received.clone();
        let server = Arc::new(server);
        std::thread::spawn(move || {
            for _ in 0..answers {
                let Ok((socket, _)) = listener.accept() else { return };
                let connection = rustls::ServerConnection::new(server.clone()).unwrap();
                let mut tls = rustls::StreamOwned::new(connection, socket);
                let mut reader = std::io::BufReader::new(&mut tls);
                let mut head = String::new();
                let mut length = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = v.trim().parse().unwrap();
                    }
                    head.push_str(&line);
                    if line == "\r\n" {
                        break;
                    }
                }
                let mut body = vec![0; length];
                let _ = reader.read_exact(&mut body);
                drop(reader);
                if head.is_empty() {
                    // The handshake failed: nothing reached the proxy.
                    continue;
                }
                let first = head.lines().next().unwrap_or("").to_string();
                store.lock().unwrap().push(format!("{head}{}", String::from_utf8_lossy(&body)));
                if ask && !head.to_ascii_lowercase().contains("proxy-authorization:") {
                    let _ = write!(tls, "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"rig\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    tls.conn.send_close_notify();
                    let _ = tls.flush();
                    continue;
                }
                let _ = write!(tls, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{first}", first.len());
                tls.conn.send_close_notify();
                let _ = tls.flush();
            }
        });
        (port, Arc::new(client), received)
    }

    fn https_proxy_job(port: u16, username: &str, password: &str) -> Job {
        let settings = ProxySettings { method: "Manual".into(), host: "https://127.0.0.1".into(), port: port.into(), username: username.into(), password: password.into() };
        Job { proxy: Some(settings), ..Default::default() }
    }

    #[test]
    fn https_proxy_carries_the_request_inside_tls() {
        let (port, trust, received) = tls_proxy(3, true);
        PROXY_TLS.with(|c| *c.borrow_mut() = Some(trust));
        let job = https_proxy_job(port, "user", "pass");
        // 192.0.2.1 is a documentation address: the proxy answers, so it is never reached.
        let response = send(&job, Method::Post, "http://192.0.2.1:9/upload", &[], Body::Bytes(b"hello".to_vec(), Some("text/plain".into()))).unwrap();
        assert_eq!(response.status, 200);
        // As through an http proxy: the target in absolute form, the body; the proxy's credentials after its 407.
        assert_eq!(response.text, "POST http://192.0.2.1:9/upload HTTP/1.1");
        let requests = received.lock().unwrap().clone();
        assert!(!requests[0].to_ascii_lowercase().contains("proxy-authorization"), "{}", requests[0]);
        assert!(requests[1].contains("Proxy-Authorization: Basic dXNlcjpwYXNz"), "{}", requests[1]);
        assert!(requests.iter().take(2).all(|r| r.ends_with("\r\n\r\nhello")), "{requests:?}");
        // A second request gets its own connection, with Basic up front now that it worked.
        let response = send(&job, Method::Get, "http://192.0.2.1:9/second", &[], Body::None).unwrap();
        assert_eq!(response.text, "GET http://192.0.2.1:9/second HTTP/1.1");
        assert!(received.lock().unwrap()[2].contains("Proxy-Authorization: Basic dXNlcjpwYXNz"));
        PROXY_TLS.with(|c| *c.borrow_mut() = None);
    }

    #[test]
    fn https_proxy_tunnels_https_targets_with_connect() {
        let (port, trust, received) = tls_proxy(2, true);
        PROXY_TLS.with(|c| *c.borrow_mut() = Some(trust));
        let job = https_proxy_job(port, "user", "pass");
        // The fake proxy answers CONNECT with a body instead of a tunnel, so the request fails after it.
        let _ = send(&job, Method::Get, "https://upload.example.com/x", &[], Body::None);
        let requests = received.lock().unwrap().clone();
        assert!(requests.iter().all(|r| r.starts_with("CONNECT upload.example.com:443 HTTP/1.1")), "{requests:?}");
        assert!(requests[1].contains("Proxy-Authorization: Basic dXNlcjpwYXNz"), "{requests:?}");
        PROXY_TLS.with(|c| *c.borrow_mut() = None);
    }

    #[test]
    fn https_proxy_with_an_unknown_certificate_fails_and_says_why() {
        // The web roots do not know the proxy's certificate: the request fails, it never goes direct.
        let (port, _, received) = tls_proxy(1, false);
        let job = https_proxy_job(port, "", "");
        let error = send(&job, Method::Get, "http://192.0.2.1:9/x", &[], Body::None).unwrap_err().to_string();
        assert!(error.starts_with("The https proxy's certificate was refused because"), "{error}");
        assert!(received.lock().unwrap().is_empty());
    }

    #[test]
    fn https_proxy_that_refuses_the_connection_fails() {
        // A port nobody listens on: the relay cannot connect, and the request fails with the reason.
        // Port 9 (discard) is outside the ephemeral range, so no relay or test listener takes it
        // meanwhile, as a port freed by another listener could be.
        let port = 9;
        let error = send(&https_proxy_job(port, "", ""), Method::Get, "http://192.0.2.1:9/x", &[], Body::None).unwrap_err().to_string();
        assert!(error.starts_with("Could not connect to the https proxy"), "{error}");
    }

    #[test]
    fn manual_proxy_with_an_unsupported_scheme_fails_the_request() {
        let settings = ProxySettings { method: "Manual".into(), host: "socks://127.0.0.1".into(), port: 1080, ..Default::default() };
        let job = Job { proxy: Some(settings), ..Default::default() };
        let error = send(&job, Method::Get, "http://192.0.2.1:9/x", &[], Body::None).unwrap_err().to_string();
        assert_eq!(error, UNSUPPORTED_PROXY_SCHEME);
    }

    /// Real proxies (the WSL rig: squid, squid behind a TLS front, a SOCKS server): run with
    /// `--ignored --nocapture` and `SHAREX_RIG_PROXIES` (proxy URLs separated by spaces, each as
    /// `scheme://[user:pass@]host:port`, and `!` before one the upload must fail through),
    /// `SHAREX_RIG_TARGET` (a plain http URL the proxies let through) and, for https proxies,
    /// `SHAREX_RIG_CA` (the PEM of the authority that signed their certificate).
    #[test]
    #[ignore = "needs the WSL proxy rig"]
    fn rig_proxies() {
        use rustls::pki_types::pem::PemObject;
        let (Ok(proxies), Ok(target)) = (std::env::var("SHAREX_RIG_PROXIES"), std::env::var("SHAREX_RIG_TARGET")) else {
            panic!("set SHAREX_RIG_PROXIES and SHAREX_RIG_TARGET");
        };
        if let Ok(ca) = std::env::var("SHAREX_RIG_CA") {
            let mut roots = rustls::RootCertStore::empty();
            for cert in rustls::pki_types::CertificateDer::pem_file_iter(&ca).unwrap() {
                roots.add(cert.unwrap()).unwrap();
            }
            let provider = super::tls_provider();
            let config = rustls::ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions().unwrap().with_root_certificates(roots).with_no_client_auth();
            PROXY_TLS.with(|c| *c.borrow_mut() = Some(Arc::new(config)));
        }
        let mut failures = Vec::new();
        for proxy in proxies.split_whitespace() {
            let (must_fail, proxy) = match proxy.strip_prefix('!') {
                Some(proxy) => (true, proxy),
                None => (false, proxy),
            };
            let (scheme, rest) = proxy.split_once("://").unwrap();
            let (credentials, host_port) = rest.rsplit_once('@').map_or((None, rest), |(c, h)| (Some(c), h));
            let (host, port) = host_port.rsplit_once(':').unwrap();
            let (username, password) = credentials.and_then(|c| c.split_once(':')).unwrap_or(("", ""));
            let settings = ProxySettings { method: "Manual".into(), host: format!("{scheme}://{host}"), port: port.parse().unwrap(), username: username.into(), password: password.into() };
            let job = Job { proxy: Some(settings), ..Default::default() };
            let body = UploadData::from(vec![b'x'; 3 * 1024 * 1024]);
            let result = send(&job, Method::Post, &target, &[], Body::Stream { data: body, content_type: Some("application/octet-stream".into()) });
            let shown = if password.is_empty() { proxy.to_string() } else { proxy.replace(password, "***") };
            match &result {
                Ok(response) => println!("{shown}: {} {}", response.status, response.text.trim()),
                Err(e) => println!("{shown}: error: {e}"),
            }
            let uploaded = result.is_ok_and(|response| response.status == 200 && response.text.contains("len=3145728"));
            if uploaded == must_fail {
                failures.push(shown);
            }
        }
        PROXY_TLS.with(|c| *c.borrow_mut() = None);
        assert!(failures.is_empty(), "{failures:?}");
    }

    #[test]
    fn the_systems_authorities_join_the_webs() {
        let web = webpki_roots::TLS_SERVER_ROOTS.len();
        let mut params = rcgen::CertificateParams::new(Vec::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let authority = params.self_signed(&rcgen::KeyPair::generate().unwrap()).unwrap();
        let roots = web_roots_and(vec![authority.der().clone(), vec![1, 2, 3].into()]);
        assert_eq!(roots.len(), web + 1);
        assert!(tls_roots().len() >= web);
    }

    #[test]
    fn a_reply_is_read_in_its_encoding_without_its_mark() {
        assert_eq!(response_text(b"\xEF\xBB\xBF{\"url\":\"\xC3\xA9\"}", Some("application/json")), "{\"url\":\"\u{e9}\"}");
        assert_eq!(response_text(b"\xE9t\xE9", Some("text/html; charset=\"ISO-8859-1\"")), "\u{e9}t\u{e9}");
        assert_eq!(response_text(b"\xC3\xA9", Some("text/html; charset=iso-8859-1")), "\u{e9}");
        assert_eq!(response_text(b"\xFF\xFEa\0", None), "a");
        assert_eq!(response_text(b"\xE9", None), "\u{fffd}");
    }

    #[test]
    fn redirect_locations() {
        // Absolute, protocol-relative, absolute path, query, fragment and relative segment.
        assert_eq!(resolve_location("http://a.b/x/y?z=1", "https://c.d/e"), "https://c.d/e");
        assert_eq!(resolve_location("http://a.b/x/y", "//c.d/e"), "http://c.d/e");
        assert_eq!(resolve_location("http://a.b/x/y", "/e/f"), "http://a.b/e/f");
        assert_eq!(resolve_location("http://a.b/x/y", "?q=2"), "http://a.b/x/y?q=2");
        assert_eq!(resolve_location("http://a.b/x/y", "#f"), "http://a.b/x/y");
        assert_eq!(resolve_location("http://a.b/x/y", "z"), "http://a.b/x/z");
        assert_eq!(resolve_location("http://a.b", "z"), "http://a.b/z");
    }

    #[test]
    fn redirect_locations_resolve_dot_segments() {
        // `.` and `..` resolve as `Url::join` does, and `..` does not climb out of the root.
        assert_eq!(resolve_location("http://a.b/x/y", "/a/./b"), "http://a.b/a/b");
        assert_eq!(resolve_location("http://a.b/x/y", "/a/b/../c"), "http://a.b/a/c");
        assert_eq!(resolve_location("http://a.b/x/y", "../z"), "http://a.b/z");
        assert_eq!(resolve_location("http://a.b/x/y", "/a/b/.."), "http://a.b/a/");
        assert_eq!(resolve_location("http://a.b/x/y", "/../../z"), "http://a.b/z");
        assert_eq!(resolve_location("http://a.b/x/y", "http://c.d/e/../f"), "http://c.d/f");
    }

    #[test]
    fn content_disposition() {
        assert_eq!(content_disposition_file_name("attachment; filename=\"report.pdf\"").as_deref(), Some("report.pdf"));
        assert_eq!(content_disposition_file_name("attachment; FileName=\"a b.png\"; size=3").as_deref(), Some("a b.png"));
        assert_eq!(content_disposition_file_name("inline"), None);
        assert_eq!(content_disposition_file_name("attachment; filename=\"\""), None);
    }

    fn serve_http(response_bytes: Vec<u8>) -> (String, std::thread::JoinHandle<()>) {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(&response_bytes);
            }
        });
        (format!("http://127.0.0.1:{}/image.png", addr.port()), handle)
    }

    #[test]
    fn a_failed_download_shows_the_reply_even_when_it_is_not_utf_8() {
        let (url, handle) = serve_http(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 12\r\nConnection: close\r\n\r\nAcc\xe8s denied".to_vec());
        let err = download_to_writer(&Job::default(), &url, &[], &mut Vec::new()).unwrap_err().to_string();
        let _ = handle.join();
        assert_eq!(err, "Response status code does not indicate success: 403 (Forbidden).\nAcc\u{fffd}s denied");
    }

    #[test]
    fn a_connection_is_used_again_only_for_a_while() {
        let (port, seen) = crate::proxy_relay::tests::fake_proxy(|_, _: &mut ()| (crate::proxy_relay::tests::ok("done"), false));
        let origin = format!("http://127.0.0.1:{port}");
        let get = || send(&Job::default(), Method::Get, &format!("{origin}/x"), &[], Body::None).unwrap().text;
        let age = |by: Duration, made: bool| {
            let mut agents = AGENTS.lock().unwrap();
            let kept = agents.iter_mut().find(|((_, server, _), _)| *server == origin).unwrap().1;
            if made {
                kept.made -= by;
            } else {
                *kept.used.lock().unwrap() -= by;
            }
        };
        assert_eq!((get(), get()), ("done".into(), "done".into()));
        age(IDLE, false);
        get();
        age(LIFETIME, true);
        get();
        get();
        let connections: Vec<usize> = seen.lock().unwrap().iter().map(|r| r.connection).collect();
        assert_eq!(connections, [0, 0, 1, 2, 2]);
    }

    /// A file that shrank after its length was taken ends the request with an error at once, instead of leaving the
    /// server waiting for the rest of the `Content-Length` it was told.
    #[test]
    fn a_streamed_file_that_shrank_fails_the_request() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        // Reads what the client sends and never answers; the read ends when the client closes the connection.
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                let mut buf = [0u8; 1024];
                while matches!(stream.read(&mut buf), Ok(n) if n > 0) {}
            }
        });
        let path = sharex_test_support::temp_path("http-shrunk.tmp");
        std::fs::write(&path, b"0123456789").unwrap();
        let data = UploadData::from_file(&path).unwrap();
        std::fs::write(&path, b"01234").unwrap();
        let started = Instant::now();
        let url = format!("http://127.0.0.1:{}/upload", addr.port());
        let result = send(&Job::default(), Method::Post, &url, &[], Body::Stream { data, content_type: None });
        let _ = std::fs::remove_file(&path);
        assert!(result.is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
        let _ = handle.join();
    }

    #[test]
    fn download_file_cancels_promptly_during_transfer() {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let job = Job::default();
        let cancel = job.cancel.clone();
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n12345");
                let _ = stream.flush();
                // Stopped mid-transfer: the next read after these bytes sees it, while the connection stays open.
                cancel.store(true, Ordering::SeqCst);
                let _ = stream.write_all(b"67890");
                let _ = stream.flush();
                let _ = rx.recv_timeout(Duration::from_secs(5));
            }
        });

        let path = sharex_test_support::temp_path("http-cancel.tmp");
        let url = format!("http://127.0.0.1:{}/file.bin", addr.port());
        let err = download_file(&job, &url, &path).unwrap_err();
        let _ = tx.send(());
        let _ = handle.join();
        assert!(err.to_string().contains("cancelled"));
        assert!(!path.exists());
    }

    #[test]
    fn download_file_reports_no_progress() {
        // `WebHelpers.DownloadFileAsync` reports no progress, so the job's upload progress never sees the download,
        // not even the end of it.
        let (url, handle) = serve_http(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\n12345".to_vec());
        let reports = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = reports.clone();
        let job = Job { progress: Some(Arc::new(move |_| _ = counted.fetch_add(1, Ordering::SeqCst))), ..Default::default() };
        let path = sharex_test_support::temp_path("http-progress.tmp");
        download_file(&job, &url, &path).unwrap();
        handle.join().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"12345");
        let _ = std::fs::remove_file(&path);
        assert_eq!(reports.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn progress_reader_counts_a_read_when_the_next_one_starts() {
        let reports = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = reports.clone();
        let job = Job { progress: Some(Arc::new(move |p: Progress| seen.lock().unwrap().push(p.position))), ..Default::default() };
        // A 2-byte head, 4 counted bytes and a 2-byte tail; the first read takes the head and the whole file part.
        let mut reader = ProgressReader::new(Cursor::new(b"hhDATAtt".to_vec()).take(8), &job, (2, 6));
        let mut buf = [0u8; 6];
        assert_eq!(reader.read(&mut buf).unwrap(), 6);
        // The file part is read but not written yet: nothing is reported until the next read.
        assert!(reports.lock().unwrap().is_empty());
        assert_eq!(reader.read(&mut buf).unwrap(), 2);
        assert_eq!(*reports.lock().unwrap(), vec![4]);
        assert_eq!(reader.read(&mut buf).unwrap(), 0);
        assert_eq!(*reports.lock().unwrap(), vec![4]);
    }

    #[test]
    fn buffer_size_is_two_to_the_power_kib_within_the_settings_range() {
        assert_eq!(buffer_size_for_power(5), 32 * 1024);
        assert_eq!(buffer_size_for_power(0), 1024);
        assert_eq!(buffer_size_for_power(13), 8 * 1024 * 1024);
        assert_eq!(buffer_size_for_power(-1), 1024);
        assert_eq!(buffer_size_for_power(40), 8 * 1024 * 1024);
    }

    #[test]
    fn progress_reader_reads_a_buffer_at_a_time() {
        let job = Job::default();
        let data = vec![7u8; buffer_size() + 10];
        let mut reader = ProgressReader::new(Cursor::new(data.clone()).take(data.len() as u64), &job, (0, data.len() as u64));
        let mut buf = vec![0u8; data.len() * 2];
        assert_eq!(reader.read(&mut buf).unwrap(), buffer_size());
        assert_eq!(reader.read(&mut buf).unwrap(), 10);
    }

    #[test]
    fn download_bytes_handles_success_cancellation_and_limits() {
        let payload = b"hello-image-bytes";
        let ok_resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", payload.len())
            .into_bytes()
            .into_iter()
            .chain(payload.iter().copied())
            .collect();
        let (url, handle) = serve_http(ok_resp);
        let got = download_bytes(&Job::default(), &url, 64).unwrap();
        assert_eq!(got, payload);
        handle.join().unwrap();

        let cancelled_job = Job { cancel: Arc::new(AtomicBool::new(true)), ..Default::default() };
        let err = download_bytes(&cancelled_job, "http://127.0.0.1:1/x.png", 64).unwrap_err();
        assert!(err.to_string().contains("cancelled"));

        let oversized_len_resp = b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nhello".to_vec();
        let (url, handle) = serve_http(oversized_len_resp);
        let err = download_bytes(&Job::default(), &url, 16).unwrap_err();
        assert!(err.to_string().contains("exceeds maximum allowed size"));
        handle.join().unwrap();

        let chunked_oversized = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n15\r\n0123456789abcdef01234\r\n0\r\n\r\n".to_vec();
        let (url, handle) = serve_http(chunked_oversized);
        let err = download_bytes(&Job::default(), &url, 16).unwrap_err();
        assert!(err.to_string().contains("exceeds maximum allowed size"));
        handle.join().unwrap();
    }

    #[test]
    fn proxy_settings_debug_redacts_password() {
        let proxy = ProxySettings {
            method: "Manual".into(),
            host: "proxy.example.com".into(),
            port: 8080,
            username: "alice".into(),
            password: "PROXY-SECRET-PASSWORD".into(),
        };
        let dbg = format!("{proxy:?}");
        assert!(dbg.contains("proxy.example.com") && dbg.contains("alice"));
        assert!(!dbg.contains("PROXY-SECRET-PASSWORD"), "{dbg}");
    }
}
