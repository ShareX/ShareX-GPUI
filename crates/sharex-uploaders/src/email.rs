//! Email (SMTP) file uploader (`FileUploaders/Email.cs`) and Email URL sharing service
//! (`SharingServices/EmailSharingService.cs`).
//!
//! Uses synchronous TCP + `rustls` (STARTTLS on submission ports such as 587 and implicit TLS on
//! port 465) with RFC 5321 SMTP, RFC 4954 `AUTH PLAIN`/`AUTH LOGIN`, RFC 5322 headers, and
//! RFC 2045/2046 MIME attachments.

use crate::UploadData;
use crate::config::UploadersConfig;
use crate::custom::Interaction;
use crate::http::Job;
use crate::result::UploadResult;
use crate::services::invalid_config;
use base64::Engine;
use rustls::pki_types::ServerName;
use sharex_l10n::{tr, uploaders as s};
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REPLY_LINES: usize = 64;
const MAX_REPLY_LINE_LEN: usize = 4096;
const DATA_CHUNK_SIZE: usize = 16 * 1024;

/// Transport security mode for an SMTP connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmtpSecurity {
    /// Port 465 uses implicit TLS (SMTPS); all other ports require STARTTLS (RFC 3207).
    Auto,
    /// Connect in plain text and require STARTTLS upgrade before authentication.
    StartTls,
    /// Establish TLS immediately upon TCP connect (SMTPS, typically port 465).
    ImplicitTls,
    /// Plain TCP without TLS (intended for local testing or explicit plaintext relays).
    Plain,
}

/// Low-level SMTP client configuration.
#[derive(Clone)]
pub struct SmtpConfig {
    pub smtp_server: String,
    pub smtp_port: u16,
    pub from_email: String,
    pub password: String,
    pub security: SmtpSecurity,
    pub timeout: Duration,
    /// Optional custom `rustls::ClientConfig` (defaults to WebPKI root certificates).
    pub tls_config: Option<Arc<rustls::ClientConfig>>,
}

impl SmtpConfig {
    /// Creates an [`SmtpConfig`] from [`UploadersConfig`] using [`SmtpSecurity::Auto`].
    pub fn from_uploaders_config(config: &UploadersConfig) -> Result<Self, String> {
        if !check_config(config) {
            return Err(tr(s::Email_Settings_incomplete).into());
        }
        Ok(Self {
            smtp_server: config.email_smtp_server.trim().to_string(),
            smtp_port: config.email_smtp_port as u16,
            from_email: config.email_from.trim().to_string(),
            password: config.email_password.clone(),
            security: SmtpSecurity::Auto,
            timeout: DEFAULT_TIMEOUT,
            tls_config: None,
        })
    }

    fn effective_security(&self) -> SmtpSecurity {
        match self.security {
            SmtpSecurity::Auto if self.smtp_port == 465 => SmtpSecurity::ImplicitTls,
            SmtpSecurity::Auto => SmtpSecurity::StartTls,
            other => other,
        }
    }
}

/// An email to transmit over SMTP.
#[derive(Clone, Debug)]
pub struct EmailMessage<'a> {
    pub from: &'a str,
    pub to: &'a str,
    pub subject: &'a str,
    pub body: &'a str,
    pub attachment: Option<(&'a str, &'a [u8])>,
}

/// `EmailFileUploaderService.CheckConfig` / `EmailSharingService.CheckConfig`.
pub fn check_config(config: &UploadersConfig) -> bool {
    !config.email_smtp_server.trim().is_empty()
        && config.email_smtp_port > 0
        && config.email_smtp_port <= u16::MAX as i32
        && !config.email_from.trim().is_empty()
        && !config.email_password.is_empty()
}

/// Uploads a file as an email attachment (`EmailFileUploaderService` / `Email.UploadCoreAsync`).
pub fn upload(
    job: &Job,
    config: &UploadersConfig,
    data: UploadData,
    file_name: &str,
    interaction: &Arc<dyn Interaction>,
) -> UploadResult {
    upload_with_security(job, config, data, file_name, interaction, SmtpSecurity::Auto)
}

/// Like [`upload`], with an explicit [`SmtpSecurity`] mode (used by mock-SMTP integration tests).
pub fn upload_with_security(
    job: &Job,
    config: &UploadersConfig,
    data: UploadData,
    file_name: &str,
    interaction: &Arc<dyn Interaction>,
    security: SmtpSecurity,
) -> UploadResult {
    let mut result = UploadResult { is_url_expected: false, ..Default::default() };
    if job.is_cancelled() {
        return result;
    }
    if !check_config(config) {
        let name = sharex_core::destinations::FILE_DESTINATIONS.describe("Email");
        result.errors.push(invalid_config(name));
        return result;
    }

    let (to_email, subject, body) = if config.email_automatic_send && !config.email_automatic_send_to.trim().is_empty() {
        (
            config.email_automatic_send_to.clone(),
            config.email_default_subject.clone(),
            config.email_default_body.clone(),
        )
    } else {
        let initial_to = if config.email_remember_last_to { config.email_last_to.as_str() } else { "" };
        match interaction.email_dialog(initial_to, &config.email_default_subject, &config.email_default_body) {
            Some(prompt) => (prompt.to_email, prompt.subject, prompt.body),
            None => {
                // `EmailFileUploaderService.CreateUploader` sets `taskInfo.StopRequested = true` on cancel.
                job.cancel.store(true, Ordering::Relaxed);
                return result;
            }
        }
    };

    let mut smtp_cfg = match SmtpConfig::from_uploaders_config(config) {
        Ok(c) => c,
        Err(e) => {
            result.errors.push(e);
            return result;
        }
    };
    smtp_cfg.security = security;
    // The MIME message carries the attachment base64-encoded, so it is read whole.
    let attachment = match data.read_all() {
        Ok(bytes) => bytes,
        Err(e) => {
            result.errors.push(e.to_string());
            return result;
        }
    };

    let message = EmailMessage {
        from: &smtp_cfg.from_email,
        to: &to_email,
        subject: &subject,
        body: &body,
        attachment: Some((file_name, &attachment)),
    };

    match send_email(job, &smtp_cfg, &message) {
        Ok(()) => {
            if !job.is_cancelled() {
                result.is_success = true;
            }
        }
        Err(e) => {
            if !job.is_cancelled() {
                result.errors.push(e);
            }
        }
    }
    result
}

/// Shares a URL via email (`EmailSharingService` / `EmailSharer.ShareURLCoreAsync`).
pub fn share_url(
    job: &Job,
    config: &UploadersConfig,
    url: &str,
    interaction: &Arc<dyn Interaction>,
) -> UploadResult {
    share_url_with_security(job, config, url, interaction, SmtpSecurity::Auto)
}

/// Like [`share_url`], with an explicit [`SmtpSecurity`] mode (used by mock-SMTP integration tests).
pub fn share_url_with_security(
    job: &Job,
    config: &UploadersConfig,
    url: &str,
    interaction: &Arc<dyn Interaction>,
    security: SmtpSecurity,
) -> UploadResult {
    let mut result = UploadResult {
        url: url.to_string(),
        is_url_expected: false,
        ..Default::default()
    };
    if job.is_cancelled() {
        return result;
    }
    if !check_config(config) {
        let name = sharex_core::destinations::URL_SHARING_SERVICES.describe("Email");
        result.errors.push(invalid_config(name));
        return result;
    }

    let (to_email, subject, body) = if config.email_automatic_send && !config.email_automatic_send_to.trim().is_empty() {
        (
            config.email_automatic_send_to.clone(),
            config.email_default_subject.clone(),
            url.to_string(),
        )
    } else {
        let initial_to = if config.email_remember_last_to { config.email_last_to.as_str() } else { "" };
        match interaction.email_dialog(initial_to, &config.email_default_subject, url) {
            Some(prompt) => (prompt.to_email, prompt.subject, prompt.body),
            None => {
                // `EmailSharer.ShareURLCoreAsync` returns the URL result quietly when the dialog is cancelled.
                return result;
            }
        }
    };

    let mut smtp_cfg = match SmtpConfig::from_uploaders_config(config) {
        Ok(c) => c,
        Err(e) => {
            result.errors.push(e);
            return result;
        }
    };
    smtp_cfg.security = security;

    let message = EmailMessage {
        from: &smtp_cfg.from_email,
        to: &to_email,
        subject: &subject,
        body: &body,
        attachment: None,
    };

    match send_email(job, &smtp_cfg, &message) {
        Ok(()) => {
            if !job.is_cancelled() {
                result.is_success = true;
            }
        }
        Err(e) => {
            if !job.is_cancelled() {
                result.errors.push(e);
            }
        }
    }
    result
}

/// Sends an [`EmailMessage`] using the given [`SmtpConfig`].
pub fn send_email(job: &Job, config: &SmtpConfig, message: &EmailMessage<'_>) -> Result<(), String> {
    if job.is_cancelled() {
        return Ok(());
    }
    if config.smtp_server.trim().is_empty() {
        return Err(tr(s::Email_Host_empty).into());
    }
    if config.smtp_port == 0 {
        return Err(tr(s::Email_Port_invalid).into());
    }

    let from_addr = parse_single_address(message.from).map_err(|e| tr(s::Email_Invalid_sender).replace("{0}", &e))?;
    let recipients = parse_recipient_addresses(message.to).map_err(|e| tr(s::Email_Invalid_recipient).replace("{0}", &e))?;
    let ehlo_domain = extract_ehlo_domain(&from_addr);
    let raw_message = build_mime_message(message, &ehlo_domain)?;

    let mut stream = connect_tcp(&config.smtp_server, config.smtp_port, config.timeout)?;
    let security = config.effective_security();

    if security == SmtpSecurity::ImplicitTls {
        stream = upgrade_tls(stream, &config.smtp_server, config.tls_config.clone())?;
    }

    let greeting = read_reply(&mut stream)?;
    expect_code(&greeting, &[220], "SMTP greeting")?;

    if job.is_cancelled() {
        return Ok(());
    }

    let mut capabilities = send_ehlo(&mut stream, &ehlo_domain, security == SmtpSecurity::Plain)?;

    if security == SmtpSecurity::StartTls {
        if !capabilities.starttls {
            return Err(tr(s::Email_No_starttls).replace("{0}", &format!("{}:{}", config.smtp_server, config.smtp_port)));
        }
        send_command(&mut stream, "STARTTLS")?;
        let reply = read_reply(&mut stream)?;
        expect_code(&reply, &[220], "STARTTLS")?;

        stream = upgrade_tls(stream, &config.smtp_server, config.tls_config.clone())?;
        capabilities = send_ehlo(&mut stream, &ehlo_domain, false)?;
    }

    if job.is_cancelled() {
        return Ok(());
    }

    if !config.password.is_empty() {
        authenticate(&mut stream, &from_addr, &config.password, &capabilities)?;
    }

    if job.is_cancelled() {
        return Ok(());
    }

    send_command(&mut stream, &format!("MAIL FROM:<{from_addr}>"))?;
    let reply = read_reply(&mut stream)?;
    expect_code(&reply, &[250], "MAIL FROM")?;

    for rcpt in &recipients {
        if job.is_cancelled() {
            return Ok(());
        }
        send_command(&mut stream, &format!("RCPT TO:<{rcpt}>"))?;
        let reply = read_reply(&mut stream)?;
        expect_code(&reply, &[250, 251], "RCPT TO")?;
    }

    send_command(&mut stream, "DATA")?;
    let reply = read_reply(&mut stream)?;
    expect_code(&reply, &[354], "DATA")?;

    let stuffed = dot_stuff(&raw_message);
    write_data(job, &mut stream, &stuffed)?;
    if job.is_cancelled() {
        return Ok(());
    }

    let reply = read_reply(&mut stream)?;
    expect_code(&reply, &[250], "DATA completion")?;

    let _ = send_command(&mut stream, "QUIT");
    let _ = read_reply(&mut stream);
    Ok(())
}

/// Extracts a validated bare email address (`local@domain`) from `"Name <a@b>"` or `"a@b"`.
pub fn parse_single_address(input: &str) -> Result<String, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("address is empty".into());
    }
    if trimmed.chars().any(|c| c == '\r' || c == '\n' || c == '\0') {
        return Err("address contains control characters".into());
    }
    let addr = if let (Some(lt), Some(gt)) = (trimmed.rfind('<'), trimmed.rfind('>')) {
        if gt <= lt {
            return Err(format!("malformed angle brackets in '{trimmed}'"));
        }
        trimmed[lt + 1..gt].trim()
    } else {
        trimmed
    };
    validate_addr_spec(addr)?;
    Ok(addr.to_string())
}

/// The addresses of a list, as they are written, with their names.
fn split_addresses(list: &str) -> Vec<String> {
    let mut entries = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut escaped = false;
    for ch in list.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            current.push(ch);
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            current.push(ch);
            continue;
        }
        if !in_quotes && (ch == ',' || ch == ';') {
            if !current.trim().is_empty() {
                entries.push(current.trim().to_string());
            }
            current.clear();
        } else {
            current.push(ch);
        }
    }
    if !current.trim().is_empty() {
        entries.push(current.trim().to_string());
    }
    entries
}

/// Parses one or more recipient addresses separated by `,` or `;` (matching .NET `MailAddressCollection`).
pub fn parse_recipient_addresses(input: &str) -> Result<Vec<String>, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("recipient list is empty".into());
    }
    if trimmed.chars().any(|c| c == '\r' || c == '\n' || c == '\0') {
        return Err("recipient list contains control characters".into());
    }

    let entries = split_addresses(trimmed);
    if entries.is_empty() {
        return Err("recipient list is empty".into());
    }

    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        out.push(parse_single_address(&entry)?);
    }
    Ok(out)
}

fn validate_addr_spec(addr: &str) -> Result<(), String> {
    if addr.is_empty() {
        return Err("address is empty".into());
    }
    if addr.chars().any(|c| c.is_control() || c.is_whitespace() || c == '<' || c == '>') {
        return Err(format!("invalid characters in '{addr}'"));
    }
    let Some((local, domain)) = addr.split_once('@') else {
        return Err(format!("missing '@' in '{addr}'"));
    };
    if local.is_empty() || domain.is_empty() || domain.contains('@') {
        return Err(format!("invalid email address '{addr}'"));
    }
    Ok(())
}

fn extract_ehlo_domain(addr: &str) -> String {
    let domain = addr.rsplit_once('@').map(|(_, d)| d).unwrap_or("localhost");
    let cleaned: String = domain
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
        .collect();
    if cleaned.is_empty() || cleaned.starts_with('.') || cleaned.ends_with('.') {
        "localhost".into()
    } else {
        cleaned
    }
}

/// Builds an RFC 5322 / MIME message payload (with CRLF line endings).
pub fn build_mime_message(message: &EmailMessage<'_>, domain: &str) -> Result<Vec<u8>, String> {
    let from = encode_address(&sanitize_header_value(message.from));
    let to = split_addresses(&sanitize_header_value(message.to)).iter().map(|address| encode_address(address)).collect::<Vec<_>>().join(", ");
    let subject = encode_header_word(&sanitize_header_value(message.subject));
    let date = chrono::Local::now().to_rfc2822();
    let msg_id = format!("<{}@{}>", uuid::Uuid::new_v4(), domain);

    let mut out = String::new();
    out.push_str(&format!("From: {from}\r\n"));
    out.push_str(&format!("To: {to}\r\n"));
    out.push_str(&format!("Date: {date}\r\n"));
    out.push_str(&format!("Message-ID: {msg_id}\r\n"));
    out.push_str(&format!("Subject: {subject}\r\n"));
    out.push_str("MIME-Version: 1.0\r\n");

    let body_b64 = encode_base64_lines(message.body.as_bytes());

    match message.attachment {
        None => {
            out.push_str("Content-Type: text/plain; charset=\"utf-8\"\r\n");
            out.push_str("Content-Transfer-Encoding: base64\r\n");
            out.push_str("\r\n");
            out.push_str(&body_b64);
        }
        Some((raw_file_name, bytes)) => {
            let boundary = format!("----=_ShareX_{:016x}{:016x}", fastrand::u64(..), fastrand::u64(..));
            out.push_str(&format!("Content-Type: multipart/mixed; boundary=\"{boundary}\"\r\n"));
            out.push_str("\r\n");

            // Text body part
            out.push_str(&format!("--{boundary}\r\n"));
            out.push_str("Content-Type: text/plain; charset=\"utf-8\"\r\n");
            out.push_str("Content-Transfer-Encoding: base64\r\n");
            out.push_str("\r\n");
            out.push_str(&body_b64);

            // Attachment part
            let file_name = sanitize_attachment_name(raw_file_name);
            let mime = mime_guess::from_path(&file_name).first_or_octet_stream();
            let ascii_name = ascii_quoted_filename(&file_name);
            let ext_param = if file_name.is_ascii() && !file_name.contains(['"', '\\']) {
                String::new()
            } else {
                format!("; filename*=UTF-8''{}", rfc2231_percent_encode(&file_name))
            };

            out.push_str(&format!("--{boundary}\r\n"));
            out.push_str(&format!("Content-Type: {}; name=\"{ascii_name}\"\r\n", mime.essence_str()));
            out.push_str(&format!("Content-Disposition: attachment; filename=\"{ascii_name}\"{ext_param}\r\n"));
            out.push_str("Content-Transfer-Encoding: base64\r\n");
            out.push_str("\r\n");
            out.push_str(&encode_base64_lines(bytes));
            out.push_str(&format!("--{boundary}--\r\n"));
        }
    }

    Ok(out.into_bytes())
}

fn sanitize_header_value(value: &str) -> String {
    value
        .chars()
        .map(|c| if c == '\r' || c == '\n' || c == '\0' { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

/// `name <address>` with a name that is not ASCII encoded; the rest as it is written.
fn encode_address(address: &str) -> String {
    match address.rfind('<') {
        Some(at) if !address[..at].is_ascii() => {
            let name = address[..at].trim();
            let quoted = name.strip_prefix('"').and_then(|n| n.strip_suffix('"'));
            let name = quoted.map_or_else(|| name.to_string(), |n| n.replace("\\\"", "\"").replace("\\\\", "\\"));
            format!("{} {}", encode_header_word(&name), &address[at..])
        }
        _ => address.to_string(),
    }
}

/// Encodes non-ASCII header text using RFC 2047 UTF-8 Base64 encoded-words.
fn encode_header_word(value: &str) -> String {
    if value.is_ascii() {
        return value.to_string();
    }
    // Each encoded-word must be <= 75 chars: `=?UTF-8?B?` (10) + base64 (<= 60, i.e. <= 45 raw bytes) + `?=` (2).
    let mut words = Vec::new();
    let mut chunk = String::new();
    for ch in value.chars() {
        if chunk.len() + ch.len_utf8() > 45 && !chunk.is_empty() {
            let b64 = base64::engine::general_purpose::STANDARD.encode(chunk.as_bytes());
            words.push(format!("=?UTF-8?B?{b64}?="));
            chunk.clear();
        }
        chunk.push(ch);
    }
    if !chunk.is_empty() {
        let b64 = base64::engine::general_purpose::STANDARD.encode(chunk.as_bytes());
        words.push(format!("=?UTF-8?B?{b64}?="));
    }
    words.join("\r\n ")
}

fn encode_base64_lines(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    let mut out = String::with_capacity(b64.len() + (b64.len() / 76 + 1) * 2);
    for chunk in b64.as_bytes().chunks(76) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
        out.push_str("\r\n");
    }
    out
}

fn sanitize_attachment_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "attachment.bin".into()
    } else {
        trimmed.to_string()
    }
}

fn ascii_quoted_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_ascii() && !ch.is_ascii_control() {
            if ch == '"' || ch == '\\' {
                out.push('_');
            } else {
                out.push(ch);
            }
        } else {
            out.push('_');
        }
    }
    if out.is_empty() { "attachment.bin".into() } else { out }
}

fn rfc2231_percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &b in value.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Applies RFC 5321 §4.5.2 transparency (dot-stuffing) and appends the `\r\n.\r\n` terminator.
pub fn dot_stuff(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + 16);
    let mut at_line_start = true;
    let mut prev_cr = false;
    for &b in raw {
        if at_line_start && b == b'.' {
            out.push(b'.');
        }
        out.push(b);
        at_line_start = prev_cr && b == b'\n';
        prev_cr = b == b'\r';
    }
    if !out.ends_with(b"\r\n") {
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b".\r\n");
    out
}

/// A TCP connection, plain or wrapped in TLS (SMTP here, the upstream proxy in `proxy_relay`).
pub(crate) enum MaybeTls {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl Read for MaybeTls {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(buf),
            Self::Tls(s) => s.read(buf),
        }
    }
}

impl Write for MaybeTls {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.write(buf),
            Self::Tls(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.flush(),
            Self::Tls(s) => s.flush(),
        }
    }
}

impl MaybeTls {
    /// The underlying socket.
    pub(crate) fn socket(&self) -> &TcpStream {
        match self {
            Self::Plain(s) => s,
            Self::Tls(s) => &s.sock,
        }
    }
}

pub(crate) fn default_tls_config() -> Arc<rustls::ClientConfig> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let roots = rustls::RootCertStore {
                roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
            };
            let provider = crate::http::tls_provider();
            let config = rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("default rustls protocol versions")
                .with_root_certificates(roots)
                .with_no_client_auth();
            Arc::new(config)
        })
        .clone()
}

fn connect_tcp(host: &str, port: u16, timeout: Duration) -> Result<MaybeTls, String> {
    let addrs: Vec<_> = (host, port)
        .to_socket_addrs()
        .map_err(|e| tr(s::Email_Connect_failed).replace("{0}", &format!("{host}:{port}")).replace("{1}", &e.to_string()))?
        .collect();
    if addrs.is_empty() {
        return Err(tr(s::Email_Connect_failed).replace("{0}", &format!("{host}:{port}")).replace("{1}", "no address"));
    }
    let mut last_err = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(tcp) => {
                let _ = tcp.set_read_timeout(Some(timeout));
                let _ = tcp.set_write_timeout(Some(timeout));
                return Ok(MaybeTls::Plain(tcp));
            }
            Err(e) => last_err = Some(e),
        }
    }
    let reason = last_err.map(|e| e.to_string()).unwrap_or_default();
    Err(tr(s::Email_Connect_failed).replace("{0}", &format!("{host}:{port}")).replace("{1}", &reason))
}

fn upgrade_tls(
    stream: MaybeTls,
    server_host: &str,
    custom_tls: Option<Arc<rustls::ClientConfig>>,
) -> Result<MaybeTls, String> {
    let tcp = match stream {
        MaybeTls::Plain(tcp) => tcp,
        MaybeTls::Tls(_) => return Err("SMTP stream is already TLS-encrypted.".into()),
    };
    let tls_cfg = custom_tls.unwrap_or_else(default_tls_config);
    let server_name = ServerName::try_from(server_host.to_string())
        .map_err(|e| tr(s::Email_Tls_failed).replace("{0}", server_host).replace("{1}", &e.to_string()))?;
    let conn = rustls::ClientConnection::new(tls_cfg, server_name)
        .map_err(|e| tr(s::Email_Tls_failed).replace("{0}", server_host).replace("{1}", &e.to_string()))?;
    let mut tls_stream = rustls::StreamOwned::new(conn, tcp);
    // Drive the handshake explicitly so TLS errors are reported clearly before SMTP traffic.
    tls_stream
        .conn
        .complete_io(&mut tls_stream.sock)
        .map_err(|e| tr(s::Email_Tls_failed).replace("{0}", server_host).replace("{1}", &e.to_string()))?;
    Ok(MaybeTls::Tls(Box::new(tls_stream)))
}

#[derive(Debug, Default)]
struct EhloCapabilities {
    starttls: bool,
    auth_plain: bool,
    auth_login: bool,
}

#[derive(Debug)]
struct SmtpReply {
    code: u16,
    lines: Vec<String>,
}

impl SmtpReply {
    fn summary(&self) -> String {
        format!("{} {}", self.code, self.lines.join(" | "))
    }
}

fn send_command(stream: &mut MaybeTls, command: &str) -> Result<(), String> {
    stream
        .write_all(command.as_bytes())
        .and_then(|_| stream.write_all(b"\r\n"))
        .and_then(|_| stream.flush())
        .map_err(|e| tr(s::Email_Server_lost).replace("{0}", &e.to_string()))
}

/// Reads an SMTP single-line or multi-line reply one byte at a time so STARTTLS never over-reads
/// into the upcoming TLS ClientHello/ServerHello bytes.
fn read_reply(stream: &mut MaybeTls) -> Result<SmtpReply, String> {
    let mut code: Option<u16> = None;
    let mut lines = Vec::new();
    let mut byte = [0u8; 1];

    for _ in 0..MAX_REPLY_LINES {
        let mut line = Vec::new();
        loop {
            match stream.read(&mut byte) {
                Ok(0) => return Err(tr(s::Email_Server_closed).into()),
                Ok(_) => {
                    if byte[0] == b'\n' {
                        break;
                    }
                    if line.len() < MAX_REPLY_LINE_LEN {
                        line.push(byte[0]);
                    }
                }
                Err(e) => return Err(tr(s::Email_Server_lost).replace("{0}", &e.to_string())),
            }
        }
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        let text = String::from_utf8_lossy(&line).into_owned();
        if line.len() < 3 {
            return Err(tr(s::Email_Invalid_reply).replace("{0}", &text));
        }
        // From the bytes: the server's text need not be UTF-8, and a replacement character in the lossy text would
        // move every byte position after it.
        let line_code: u16 = std::str::from_utf8(&line[..3])
            .ok()
            .and_then(|c| c.parse().ok())
            .ok_or_else(|| tr(s::Email_Invalid_reply).replace("{0}", &text))?;
        if let Some(prev) = code {
            if prev != line_code {
                return Err(tr(s::Email_Invalid_reply).replace("{0}", &text));
            }
        } else {
            code = Some(line_code);
        }
        let sep = line.get(3).copied();
        let rest = String::from_utf8_lossy(line.get(4..).unwrap_or_default()).into_owned();
        lines.push(rest);
        match sep {
            Some(b'-') => continue,
            Some(b' ') | None => {
                return Ok(SmtpReply {
                    code: line_code,
                    lines,
                });
            }
            Some(_) => {
                return Err(tr(s::Email_Invalid_reply).replace("{0}", &text));
            }
        }
    }

    Err(tr(s::Email_Invalid_reply).replace("{0}", lines.last().map_or("", String::as_str)))
}

fn expect_code(reply: &SmtpReply, expected: &[u16], stage: &str) -> Result<(), String> {
    if expected.contains(&reply.code) {
        Ok(())
    } else {
        Err(if stage.starts_with("SMTP AUTH") { tr(s::Email_Login_refused).replace("{0}", &reply.summary()) } else { tr(s::Email_Server_refused).replace("{0}", &reply.summary()) })
    }
}

fn send_ehlo(stream: &mut MaybeTls, domain: &str, allow_helo_fallback: bool) -> Result<EhloCapabilities, String> {
    send_command(stream, &format!("EHLO {domain}"))?;
    let reply = read_reply(stream)?;
    if reply.code == 250 {
        return Ok(parse_ehlo_capabilities(&reply.lines));
    }
    if allow_helo_fallback && matches!(reply.code, 500 | 502) {
        send_command(stream, &format!("HELO {domain}"))?;
        let helo_reply = read_reply(stream)?;
        expect_code(&helo_reply, &[250], "HELO")?;
        return Ok(EhloCapabilities::default());
    }
    Err(tr(s::Email_Server_refused).replace("{0}", &reply.summary()))
}

fn parse_ehlo_capabilities(lines: &[String]) -> EhloCapabilities {
    let mut caps = EhloCapabilities::default();
    for line in lines.iter().skip(1) {
        let upper = line.trim().to_ascii_uppercase();
        if upper == "STARTTLS" {
            caps.starttls = true;
        } else if let Some(rest) = upper.strip_prefix("AUTH ").or_else(|| upper.strip_prefix("AUTH=")) {
            for mech in rest.split_whitespace() {
                match mech {
                    "PLAIN" => caps.auth_plain = true,
                    "LOGIN" => caps.auth_login = true,
                    _ => {}
                }
            }
        }
    }
    caps
}

fn authenticate(
    stream: &mut MaybeTls,
    username: &str,
    password: &str,
    caps: &EhloCapabilities,
) -> Result<(), String> {
    if caps.auth_plain || !caps.auth_login {
        let mut raw = Vec::with_capacity(username.len() + password.len() + 2);
        raw.push(0);
        raw.extend_from_slice(username.as_bytes());
        raw.push(0);
        raw.extend_from_slice(password.as_bytes());
        let encoded = base64::engine::general_purpose::STANDARD.encode(raw);
        send_command(stream, &format!("AUTH PLAIN {encoded}"))?;
        let reply = read_reply(stream)?;
        if reply.code == 235 {
            return Ok(());
        }
        if reply.code == 334 {
            send_command(stream, &encoded)?;
            let reply2 = read_reply(stream)?;
            return expect_code(&reply2, &[235], "SMTP AUTH PLAIN");
        }
        // If PLAIN wasn't explicitly advertised and server rejected it, fall back to AUTH LOGIN.
        if !caps.auth_plain && matches!(reply.code, 500 | 502 | 504) {
            return authenticate_login(stream, username, password);
        }
        return Err(tr(s::Email_Login_refused).replace("{0}", &reply.summary()));
    }
    authenticate_login(stream, username, password)
}

fn authenticate_login(stream: &mut MaybeTls, username: &str, password: &str) -> Result<(), String> {
    send_command(stream, "AUTH LOGIN")?;
    let r1 = read_reply(stream)?;
    expect_code(&r1, &[334], "SMTP AUTH LOGIN")?;

    let user_b64 = base64::engine::general_purpose::STANDARD.encode(username.as_bytes());
    send_command(stream, &user_b64)?;
    let r2 = read_reply(stream)?;
    expect_code(&r2, &[334], "SMTP AUTH LOGIN username")?;

    let pass_b64 = base64::engine::general_purpose::STANDARD.encode(password.as_bytes());
    send_command(stream, &pass_b64)?;
    let r3 = read_reply(stream)?;
    expect_code(&r3, &[235], "SMTP AUTH LOGIN password")
}

/// `SmtpClient.Send` reports no progress (the C# email sender has no `ProgressManager`), so the message is written in
/// chunks only to stop when the job is cancelled.
fn write_data(job: &Job, stream: &mut MaybeTls, payload: &[u8]) -> Result<(), String> {
    for chunk in payload.chunks(DATA_CHUNK_SIZE) {
        if job.is_cancelled() {
            return Ok(());
        }
        stream
            .write_all(chunk)
            .map_err(|e| tr(s::Email_Server_lost).replace("{0}", &e.to_string()))?;
    }

    stream.flush().map_err(|e| tr(s::Email_Server_lost).replace("{0}", &e.to_string()))
}
