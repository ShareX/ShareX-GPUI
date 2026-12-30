//! Localhost loopback HTTP redirect listener for browser-based OAuth sign-in
//! (`ShareX.UploadersLib/OAuth/OAuthListener.cs` + `Resources/OAuthCallbackPage.html`).

use crate::crypto;
use crate::http::Job;
use crate::oauth::oauth2::{self, OAuth2ClientConfig};
use crate::oauth::OAuth2Info;
use crate::url;
use sharex_l10n::{tr, uploaders as s};
use std::io::{Read as _, Write as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const CALLBACK_PAGE_HTML: &str = r#"<!DOCTYPE html>
<html lang="{lang}">

<head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <title>{title}</title>
    <style>
        body {
            background-color: #242424;
            color: #fafafa;
            font-family: Arial, sans-serif;
            text-align: center;
        }

        .container {
            position: absolute;
            top: 50%;
            left: 50%;
            transform: translate(-50%, -50%);
        }

        .container h1 {
            margin: 0px 0px 30px 0px;
            font-size: 80px;
        }

        .container p {
            font-size: 20px;
        }
    </style>
</head>

<body>
    <div class="container">
        <h1>ShareX</h1>
        <p>{0}</p>
        <p>{1}</p>
    </div>
</body>

</html>"#;

/// Result received from the OAuth provider's loopback redirect.
#[derive(Clone, PartialEq, Eq)]
pub struct OAuthCallback {
    pub code: String,
    pub state: String,
}

impl std::fmt::Debug for OAuthCallback {
    // The code is a one-time credential: keep it out of logs and panics.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthCallback").finish_non_exhaustive()
    }
}

/// Errors that can occur while waiting for an OAuth browser callback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OAuthListenerError {
    Bind(String),
    Cancelled,
    Timeout,
    AuthorizationFailed(String),
    Io(String),
}

impl std::fmt::Display for OAuthListenerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bind(m) => write!(f, "cannot bind loopback OAuth listener: {m}"),
            Self::Cancelled => write!(f, "authorization was cancelled"),
            Self::Timeout => write!(f, "timed out waiting for browser authorization"),
            Self::AuthorizationFailed(m) => write!(f, "{m}"),
            Self::Io(m) => write!(f, "OAuth loopback I/O error: {m}"),
        }
    }
}

impl std::error::Error for OAuthListenerError {}

/// Largest request head (request line and headers) read from the browser. Cookies don't know ports, so it can hold those
/// of every web server the user runs on 127.0.0.1 (`HttpListener` takes 16 KB).
pub const MAX_REQUEST_HEAD: usize = 32 * 1024;
/// Longest request line (method, target and version) that is looked at.
pub const MAX_REQUEST_LINE: usize = 16 * 1024;
/// Longest `code` accepted from a callback.
const MAX_CODE_LEN: usize = 8 * 1024;
/// Longest provider text kept from `error_description` for the user-facing error.
const MAX_PROVIDER_TEXT: usize = 200;
/// How long one connection may take to send its request head.
const CONNECTION_DEADLINE: Duration = Duration::from_secs(5);
/// A connection that sends nothing for this long is cut, so a silent pre-connect does not delay the real callback.
const CONNECTION_IDLE: Duration = Duration::from_millis(1500);

/// What a request to the loopback listener means. Only a [`Callback`](Self::Callback) ends the wait.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestOutcome {
    /// Not an authorization callback (wrong method, host or path, no parameters, wrong state, oversized): answered with this status
    /// and ignored, so a stray request cannot end the sign-in.
    Ignore(u16),
    /// A callback with the right state and a code or an error. The first one closes the listener. A callback with a
    /// missing or wrong state is [`Ignore`](Self::Ignore)d, so a forged request cannot cancel the sign-in.
    Callback(Result<OAuthCallback, OAuthListenerError>),
}

/// Removes control characters and cuts provider-supplied text, which ends up in a status line.
pub fn sanitize_provider_text(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(MAX_PROVIDER_TEXT).collect()
}

/// Decides what one request means (pure: no socket). `head` is the request line and headers; `allowed_hosts` are the
/// exact `Host` values the listener answers to (`127.0.0.1:<port>` or `[::1]:<port>`), which defeats DNS rebinding.
pub fn evaluate_request(head: &str, expected_state: &str, allowed_hosts: &[String]) -> RequestOutcome {
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    if request_line.len() > MAX_REQUEST_LINE {
        return RequestOutcome::Ignore(414);
    }
    let mut parts = request_line.split(' ');
    let (Some(method), Some(target), Some(version), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return RequestOutcome::Ignore(400);
    };
    if !version.starts_with("HTTP/1.") {
        return RequestOutcome::Ignore(400);
    }
    if method != "GET" {
        return RequestOutcome::Ignore(405);
    }
    let host = lines
        .take_while(|l| !l.is_empty())
        .find_map(|l| l.split_once(':').filter(|(n, _)| n.trim().eq_ignore_ascii_case("host")).map(|(_, v)| v.trim().to_ascii_lowercase()));
    match host {
        Some(h) if allowed_hosts.contains(&h) => {}
        _ => return RequestOutcome::Ignore(400),
    }
    // Browsers request /favicon.ico right after loading a localhost URL.
    if url::remove_query(target) != "/" {
        return RequestOutcome::Ignore(404);
    }

    let query = url::parse_query(target);
    let mut seen: Option<[Option<&str>; 4]> = None;
    let names = ["code", "state", "error", "error_description"];
    let mut malformed = false;
    for (k, v) in &query {
        if let Some(i) = names.iter().position(|n| n == k) {
            let slots = seen.get_or_insert([None; 4]);
            if slots[i].is_some() {
                malformed = true;
            }
            slots[i] = Some(v.as_str());
        }
    }
    let Some([code, state, error, error_description]) = seen else {
        // Nothing of an authorization response: a pre-connect, a refresh of an old tab or a probe.
        return RequestOutcome::Ignore(400);
    };
    let not_succeeded = tr(s::OAuthListener_Authorization_did_not_succeed);
    let fail = |m: &str| RequestOutcome::Callback(Err(OAuthListenerError::AuthorizationFailed(m.to_string())));
    let state = state.unwrap_or("");
    if !crypto::constant_time_eq(state.as_bytes(), expected_state.as_bytes()) {
        // Any web page can reach 127.0.0.1:<port>, so a forged or missing state must not end the sign-in. The
        // 190-bit state cannot be guessed and the overall timeout bounds the wait.
        return RequestOutcome::Ignore(400);
    }
    if malformed {
        return fail(not_succeeded);
    }
    if let Some(e) = error.filter(|e| !e.is_empty()) {
        let detail = sanitize_provider_text(error_description.filter(|d| !d.is_empty()).unwrap_or(e));
        return fail(&detail);
    }
    match code.filter(|c| !c.is_empty()) {
        Some(c) if c.len() > MAX_CODE_LEN => fail(not_succeeded),
        Some(c) => RequestOutcome::Callback(Ok(OAuthCallback { code: c.to_string(), state: state.to_string() })),
        None => fail(not_succeeded),
    }
}

/// One-shot loopback HTTP listener (`http://127.0.0.1:<port>/`) for OAuth 2.0 browser redirects (RFC 8252 section 7.3).
///
/// Bound to the loopback address only (never `0.0.0.0`), on an ephemeral port. [`wait_for_callback`](Self::wait_for_callback)
/// consumes it, so the socket closes after the first callback, valid or not.
// Windows could additionally take SO_EXCLUSIVEADDRUSE so another process cannot bind the same port; that needs
// socket2, which this crate does not use, and the risk is low because the code is useless without the PKCE verifier.
pub struct LoopbackListener {
    listener: TcpListener,
    redirect_uri: String,
    state: String,
    allowed_hosts: Vec<String>,
}

impl LoopbackListener {
    /// Binds an unused ephemeral port on `127.0.0.1`, or on `[::1]` where IPv4 loopback is not available, and
    /// generates a 32-character CSPRNG `state`.
    pub fn bind() -> Result<Self, OAuthListenerError> {
        Self::bind_on(&[IpAddr::V4(Ipv4Addr::LOCALHOST), IpAddr::V6(Ipv6Addr::LOCALHOST)])
    }

    /// Binds the first of `addrs` that works. Each must be a loopback address.
    pub fn bind_on(addrs: &[IpAddr]) -> Result<Self, OAuthListenerError> {
        let mut last = "no loopback address".to_string();
        for ip in addrs.iter().filter(|ip| ip.is_loopback()) {
            match TcpListener::bind(SocketAddr::new(*ip, 0)) {
                Ok(listener) => {
                    let addr = listener.local_addr().map_err(|e| OAuthListenerError::Bind(e.to_string()))?;
                    listener.set_nonblocking(true).map_err(|e| OAuthListenerError::Bind(e.to_string()))?;
                    let authority = match ip {
                        IpAddr::V4(_) => format!("{ip}:{}", addr.port()),
                        IpAddr::V6(_) => format!("[{ip}]:{}", addr.port()),
                    };
                    return Ok(Self {
                        listener,
                        redirect_uri: format!("http://{authority}/"),
                        state: crypto::random_alphanumeric(32),
                        allowed_hosts: vec![authority],
                    });
                }
                Err(e) => last = e.to_string(),
            }
        }
        Err(OAuthListenerError::Bind(last))
    }

    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }

    pub fn state(&self) -> &str {
        &self.state
    }

    /// Blocks until the browser delivers an authorization callback, `cancel` is set, or `timeout` elapses, then
    /// closes the listener. Requests that are not a callback (`/favicon.ico`, a wrong method or host, an oversized
    /// request) are answered with an error status and do not end the wait.
    pub fn wait_for_callback(self, cancel: &AtomicBool, timeout: Duration) -> Result<OAuthCallback, OAuthListenerError> {
        let deadline = Instant::now() + timeout;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(OAuthListenerError::Cancelled);
            }
            if Instant::now() >= deadline {
                return Err(OAuthListenerError::Timeout);
            }
            match self.listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                    if let Some(outcome) = self.handle_connection(&mut stream, cancel, deadline) {
                        return outcome;
                    }
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(e) => return Err(OAuthListenerError::Io(e.to_string())),
            }
        }
    }

    fn handle_connection(&self, stream: &mut TcpStream, cancel: &AtomicBool, outer_deadline: Instant) -> Option<Result<OAuthCallback, OAuthListenerError>> {
        let mut buf = vec![0u8; MAX_REQUEST_HEAD];
        let mut total = 0usize;
        let started = Instant::now();
        let mut last_data = started;
        let complete = loop {
            if buf[..total].windows(4).any(|w| w == b"\r\n\r\n") {
                break true;
            }
            if total == buf.len() {
                respond(stream, 431, None);
                return None;
            }
            if started.elapsed() >= CONNECTION_DEADLINE
                || last_data.elapsed() >= CONNECTION_IDLE
                || Instant::now() >= outer_deadline
                || cancel.load(Ordering::Relaxed)
            {
                break false;
            }
            match stream.read(&mut buf[total..]) {
                Ok(0) => break false,
                Ok(n) => {
                    total += n;
                    last_data = Instant::now();
                }
                Err(ref e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(_) => return None,
            }
        };
        if !complete {
            respond(stream, 408, None);
            return None;
        }
        let head = String::from_utf8_lossy(&buf[..total]);
        match evaluate_request(&head, &self.state, &self.allowed_hosts) {
            RequestOutcome::Ignore(status) => {
                respond(stream, status, None);
                None
            }
            RequestOutcome::Callback(result) => {
                let status_text = match &result {
                    Ok(_) => tr(s::OAuthListener_Authorization_completed_successfully),
                    Err(_) => tr(s::OAuthListener_Authorization_did_not_succeed),
                };
                respond(stream, 200, Some(status_text));
                Some(result)
            }
        }
    }
}

/// Writes a response and closes. A page (`Some`) shows only the fixed status text, never anything from the request.
fn respond(stream: &mut TcpStream, status: u16, page: Option<&str>) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        414 => "URI Too Long",
        431 => "Request Header Fields Too Large",
        _ => "Error",
    };
    let body = page.map(callback_page).unwrap_or_default();
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

/// The page the browser shows once the sign-in ended, with `text` saying how, in ShareX's language.
fn callback_page(text: &str) -> String {
    CALLBACK_PAGE_HTML
        .replace("{lang}", sharex_l10n::language())
        .replace("{title}", &escape_html(tr(s::OAuthListenerWindow_ShareX_Authorization)))
        .replace("{0}", &escape_html(text))
        .replace("{1}", &escape_html(tr(s::OAuthListener_You_can_close_this_tab)))
}

/// Runs a complete browser-based OAuth 2.0 loopback authorization flow (`OAuthListener.ConnectAsync`):
/// binds a loopback listener, builds the authorization URL (including PKCE if configured), opens it via
/// `open_browser` (normally `sharex_core::shell::open_url`), waits for the callback, and exchanges the code
/// for a token.
pub fn authorize_in_browser<F>(
    job: &Job,
    errors: &mut Vec<String>,
    info: &mut OAuth2Info,
    config: &OAuth2ClientConfig,
    open_browser: F,
    timeout: Duration,
) -> Result<(), OAuthListenerError>
where
    F: FnOnce(&str),
{
    let listener = LoopbackListener::bind()?;
    let redirect_uri = listener.redirect_uri().to_string();
    let state = listener.state().to_string();
    let auth_url = oauth2::build_authorization_url(info, config, Some(&redirect_uri), Some(&state));
    open_browser(&auth_url);

    let callback = listener.wait_for_callback(&job.cancel, timeout)?;
    if oauth2::exchange_code(job, errors, info, config, &callback.code, Some(&redirect_uri)) {
        Ok(())
    } else {
        Err(OAuthListenerError::AuthorizationFailed(tr(s::OAuthListener_Authorization_did_not_succeed).into()))
    }
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
