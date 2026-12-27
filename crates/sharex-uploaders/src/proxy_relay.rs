//! The loopback relay an http or https proxy is reached through, which signs in to it the way .NET's
//! `SocketsHttpHandler` does. ureq 2 speaks plain http to a proxy, sends Basic with the first request if it sends
//! anything, and never answers a 407; .NET reaches https proxies over TLS and answers a 407 with Negotiate, NTLM,
//! Digest or Basic, whichever is strongest of what the proxy offers (`AuthenticationHelper`).
//!
//! For plain http targets ureq is given the relay as its http proxy, with a random token as its credentials, so no
//! other program on the computer can use the relay; for https ones [`Tunnel`] opens the tunnel, with the same token.
//! For each connection ureq opens, the relay reads the request (a `CONNECT` for an https target, an absolute-form
//! request for a plain http one), connects to the real proxy (inside TLS for an https proxy, with its certificate
//! checked), and sends the request on without credentials. When the proxy answers 407, the relay answers the challenge
//! on the same connection, or a new one when the proxy closed it, and sends the request again, with its body, as .NET
//! does. Its last answer goes back to ureq, and from then on bytes pass both ways untouched: the tunnel for `CONNECT`,
//! the response for a plain request (with `Connection: close`, so ureq opens a new connection for the next request and
//! each one is signed in).
//!
//! Once Basic has worked with a proxy, later requests to it send Basic with the request, as ShareX did before it
//! answered 407s (D190), saving a round trip.

use crate::email::MaybeTls;
use crate::proxy_auth::{self, Scheme};
use base64::Engine;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The proxy behind a relay: where it is, whether it is reached over TLS, and what to sign in with.
pub(crate) struct Upstream {
    pub(crate) host: String,
    pub(crate) port: u16,
    /// For an https proxy: the TLS settings its certificate is checked with.
    pub(crate) tls: Option<Arc<rustls::ClientConfig>>,
    /// The user name and password; none to sign in with NTLM or Negotiate as the logged-on user only.
    pub(crate) credentials: Option<(String, String)>,
}

/// A relay listening on a loopback port.
pub(crate) struct ProxyRelay {
    pub(crate) address: SocketAddr,
    /// The token ureq is given as the relay's user name and password (`sharex:<token>`).
    pub(crate) token: String,
    closed: Arc<AtomicBool>,
    /// Why the last connection to the proxy failed, for the error ureq reports without a reason (it only sees the
    /// relay close the connection).
    failure: Arc<Mutex<Option<String>>>,
}

/// What a relay connection needs from its relay.
struct Shared {
    upstream: Upstream,
    name: Option<rustls::pki_types::ServerName<'static>>,
    /// The `Proxy-Authorization` value ureq sends, which the relay checks and takes off.
    expected: String,
    timeout: Option<Duration>,
    failure: Arc<Mutex<Option<String>>>,
}

/// The proxies Basic has worked with, as `host:port` and the user name: these get Basic with the first request.
static BASIC_WORKS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl ProxyRelay {
    pub(crate) fn start(upstream: Upstream, timeout: Option<Duration>) -> anyhow::Result<Arc<Self>> {
        let name = match upstream.tls {
            Some(_) => Some(
                rustls::pki_types::ServerName::try_from(upstream.host.clone())
                    .map_err(|_| anyhow::anyhow!("The https proxy's host name is not valid: {}", upstream.host))?,
            ),
            None => None,
        };
        let token = format!("{}{}", proxy_auth::cnonce(), proxy_auth::cnonce());
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let address = listener.local_addr()?;
        let closed = Arc::new(AtomicBool::new(false));
        let failure = Arc::new(Mutex::new(None));
        let shared = Arc::new(Shared { upstream, name, expected: token.clone(), timeout, failure: failure.clone() });
        let stop = closed.clone();
        std::thread::Builder::new().name("upload-proxy-relay".into()).spawn(move || {
            for local in listener.incoming() {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let local = match local {
                    Ok(local) => local,
                    Err(e) if matches!(e.kind(), std::io::ErrorKind::ConnectionAborted | std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::Interrupted) => continue,
                    Err(_) => break,
                };
                let shared = shared.clone();
                let _ = std::thread::Builder::new().name("upload-proxy-relay-conn".into()).spawn(move || {
                    if let Err(e) = serve(&local, &shared) {
                        // Stored before `local` closes, so ureq's error finds it.
                        *lock(&shared.failure) = Some(e.clone());
                        log::warn!("upload proxy: {e}");
                    }
                    drop(local);
                });
            }
        })?;
        Ok(Arc::new(Self { address, token, closed, failure }))
    }

    /// The `Proxy-Authorization` value a request to the relay carries.
    pub(crate) fn authorization(&self) -> String {
        format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("sharex:{}", self.token)))
    }

    /// Why the last connection to the proxy failed, taken: a relay serves many requests, and each reports only its own.
    /// Two uploads running at once through the same proxy share this slot, so one may show the other's reason, or
    /// ureq's bare error. Only the message can be wrong, never whether the request worked.
    pub(crate) fn take_failure(&self) -> Option<String> {
        lock(&self.failure).take()
    }
}

impl Drop for ProxyRelay {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        // Wakes the listener so it sees the flag and stops.
        let _ = TcpStream::connect_timeout(&self.address, Duration::from_secs(1));
    }
}

/// The way of an https request through the relay: ureq connects to it as if it were the server, and the tunnel is opened
/// here before the TLS handshake. Given the relay as its proxy, ureq writes the whole URL in the request line of a
/// request inside the tunnel too, which is only for the proxy (RFC 9112 3.2.2): some servers do not find such a path.
#[derive(Clone)]
pub(crate) struct Tunnel {
    pub(crate) relay: Arc<ProxyRelay>,
    pub(crate) tls: Arc<dyn ureq::TlsConnector>,
}

thread_local! {
    /// The `host:port` ureq resolved last: it connects to it next, on the same thread.
    static TUNNEL_TARGET: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

impl ureq::Resolver for Tunnel {
    fn resolve(&self, target: &str) -> std::io::Result<Vec<SocketAddr>> {
        TUNNEL_TARGET.set(target.to_string());
        Ok(vec![self.relay.address])
    }
}

impl ureq::TlsConnector for Tunnel {
    fn connect(&self, host: &str, mut io: Box<dyn ureq::ReadWrite>) -> Result<Box<dyn ureq::ReadWrite>, ureq::Error> {
        let target = TUNNEL_TARGET.take();
        let request = format!(
            "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\nUser-Agent: {}\r\nProxy-Authorization: {}\r\n\r\n",
            crate::http::user_agent(),
            self.relay.authorization()
        );
        io.write_all(request.as_bytes())?;
        io.flush()?;
        // A byte at a time, so that nothing after the answer is taken from the handshake.
        let mut answer = Vec::new();
        let mut byte = [0];
        while !answer.ends_with(b"\r\n\r\n") {
            if answer.len() > MAX_HEAD {
                return Err(std::io::Error::other("the proxy's answer is too long").into());
            }
            io.read_exact(&mut byte)?;
            answer.push(byte[0]);
        }
        let answer = String::from_utf8_lossy(&answer);
        let status = answer.lines().next().unwrap_or_default();
        if !status.split(' ').nth(1).is_some_and(|code| code.starts_with('2')) {
            return Err(std::io::Error::other(format!("the proxy did not open a tunnel: {status}")).into());
        }
        self.tls.connect(host, io)
    }
}

/// The longest request or response head read, and the most of a 407's body read to keep its connection.
const MAX_HEAD: usize = 64 * 1024;
const MAX_DRAIN: usize = 1024 * 1024;
/// How many times one request is sent: a sign-in takes at most three (NTLM), and a stale Digest nonce one more.
const MAX_SENDS: usize = 6;

/// A request or response head: its first line and its headers, and the bytes read after it.
struct Head {
    first: String,
    headers: Vec<(String, String)>,
    after: Vec<u8>,
}

impl Head {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    fn values<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.headers.iter().filter(move |(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    /// Whether a header holds `token` in its comma-separated list, in any case.
    fn has_token(&self, name: &str, token: &str) -> bool {
        self.values(name).any(|v| v.split(',').any(|t| t.trim().eq_ignore_ascii_case(token)))
    }
}

/// Reads up to the end of a head (an empty line). `None` when the stream ends before any byte.
fn read_head(stream: &mut impl Read) -> std::io::Result<Option<Head>> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    let end = loop {
        if let Some(at) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        if buffer.len() > MAX_HEAD {
            return Err(std::io::Error::other("the head is too long"));
        }
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            if buffer.is_empty() {
                return Ok(None);
            }
            return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof));
        }
        buffer.extend_from_slice(&chunk[..n]);
    };
    let text = String::from_utf8_lossy(&buffer[..end]).into_owned();
    let mut lines = text.split("\r\n");
    let first = lines.next().unwrap_or_default().to_string();
    let headers = lines.filter_map(|line| line.split_once(':').map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))).collect();
    Ok(Some(Head { first, headers, after: buffer[end + 4..].to_vec() }))
}

/// What the proxy is called in errors.
fn proxy_word(shared: &Shared) -> &'static str {
    if shared.upstream.tls.is_some() { "the https proxy" } else { "the proxy" }
}

/// Connects to the proxy, and finishes the TLS handshake with an https one.
fn connect(shared: &Shared) -> Result<MaybeTls, String> {
    let Upstream { host, port, .. } = &shared.upstream;
    let word = proxy_word(shared);
    let addresses: Vec<_> = (host.as_str(), *port).to_socket_addrs().map_err(|e| format!("Could not resolve {word} {host}: {e}"))?.collect();
    let mut remote = Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no address"));
    for address in addresses {
        remote = match shared.timeout {
            Some(timeout) => TcpStream::connect_timeout(&address, timeout),
            None => TcpStream::connect(address),
        };
        if remote.is_ok() {
            break;
        }
    }
    let mut remote = remote.map_err(|e| format!("Could not connect to {word}: {e}"))?;
    let _ = remote.set_nodelay(true);
    // A proxy that accepts and never answers does not hold the request past its deadline.
    let _ = remote.set_read_timeout(shared.timeout);
    let (Some(tls), Some(name)) = (&shared.upstream.tls, &shared.name) else {
        return Ok(MaybeTls::Plain(remote));
    };
    let mut connection = rustls::ClientConnection::new(tls.clone(), name.clone()).map_err(|e| proxy_tls_message(&e.to_string()))?;
    while connection.is_handshaking() {
        connection.complete_io(&mut remote).map_err(|e| proxy_tls_message(&e.to_string()))?;
    }
    Ok(MaybeTls::Tls(Box::new(rustls::StreamOwned::new(connection, remote))))
}

/// A TLS failure with the https proxy in words, a refused certificate with the reason
/// ([`crate::ftp_client::certificate_problem`]).
fn proxy_tls_message(detail: &str) -> String {
    let lower = detail.to_ascii_lowercase();
    match crate::ftp_client::certificate_problem(&lower) {
        Some(reason) if lower.contains("cert") => sharex_l10n::tr(sharex_l10n::uploaders::RemoteTransfer_Proxy_certificate_refused).replace("{0}", reason),
        _ => sharex_l10n::tr(sharex_l10n::uploaders::RemoteTransfer_Proxy_tls_failed).replace("{0}", detail),
    }
}

/// The sign-in to the proxy over one request's sends (`SendWithAuthAsync`, `SendWithNtAuthAsync`).
struct SignIn<'a> {
    upstream: &'a Upstream,
    scheme: Option<Scheme>,
    /// Basic went with the first send, because it worked with this proxy before.
    basic_up_front: bool,
    digest_stale_retried: bool,
    nt: Option<crate::sys::NtAuth>,
}

/// The answer to a 407: the header for the next send, and whether it must go on the same connection (the second
/// and later legs of NTLM and Negotiate).
struct Answer {
    header: String,
    same_connection: bool,
}

impl<'a> SignIn<'a> {
    fn new(upstream: &'a Upstream) -> Self {
        let basic_up_front = upstream.credentials.as_ref().is_some_and(|(user, _)| lock(&BASIC_WORKS).contains(&basic_key(upstream, user)));
        Self { upstream, scheme: basic_up_front.then_some(Scheme::Basic), basic_up_front, digest_stale_retried: false, nt: None }
    }

    /// The header the first send carries: Basic when it worked with this proxy before, else none, as .NET sends
    /// the first request to a proxy without credentials.
    fn first_header(&self) -> Option<String> {
        let (user, password) = self.upstream.credentials.as_ref().filter(|_| self.basic_up_front)?;
        Some(proxy_auth::basic(user, password))
    }

    fn usable(&self, scheme: Scheme) -> bool {
        match scheme {
            Scheme::Negotiate | Scheme::Ntlm => crate::sys::NtAuth::AVAILABLE,
            Scheme::Digest | Scheme::Basic => self.upstream.credentials.is_some(),
        }
    }

    /// The answer to a 407 (`challenges` are its `Proxy-Authenticate` values), or `None` to give it to ureq.
    /// `method` and `uri` are what a Digest answer hashes.
    fn answer(&mut self, challenges: &[proxy_auth::Challenge], method: &str, uri: &str) -> Option<Answer> {
        let credentials = self.upstream.credentials.as_ref().map(|(u, p)| (u.as_str(), p.as_str()));
        let header = |header: String| Some(Answer { header, same_connection: false });
        match self.scheme {
            Some(Scheme::Basic) if self.basic_up_front => {
                // Basic up front was refused: the password changed, or the proxy wants another scheme now.
                self.basic_up_front = false;
                if let Some((user, _)) = credentials {
                    lock(&BASIC_WORKS).retain(|k| *k != basic_key(self.upstream, user));
                }
                self.scheme = None;
                if proxy_auth::pick(challenges, |s| self.usable(s)) == Some(Scheme::Basic) {
                    return None;
                }
                self.answer(challenges, method, uri)
            }
            None => {
                let scheme = proxy_auth::pick(challenges, |s| self.usable(s))?;
                self.scheme = Some(scheme);
                let data = proxy_auth::challenge_for(challenges, scheme).unwrap_or_default();
                match scheme {
                    Scheme::Basic => header(proxy_auth::basic(credentials?.0, credentials?.1)),
                    Scheme::Digest => {
                        let (user, password) = credentials?;
                        header(proxy_auth::digest(user, password, method, uri, &proxy_auth::DigestChallenge::parse(data), &proxy_auth::cnonce())?)
                    }
                    Scheme::Ntlm | Scheme::Negotiate => {
                        match crate::sys::NtAuth::new(scheme.name(), &self.upstream.host, credentials) {
                            Ok(nt) => self.nt = Some(nt),
                            Err(e) => {
                                log::warn!("upload proxy: {} sign-in could not start: {e}", scheme.name());
                                return None;
                            }
                        }
                        self.nt_leg(scheme, data, false)
                    }
                }
            }
            Some(Scheme::Basic) => None,
            Some(Scheme::Digest) => {
                // A second 407 is a refusal, unless the nonce ran out (`IsServerNonceStale`), which gets one more go.
                let challenge = proxy_auth::DigestChallenge::parse(proxy_auth::challenge_for(challenges, Scheme::Digest)?);
                if !challenge.is_stale() || self.digest_stale_retried {
                    return None;
                }
                self.digest_stale_retried = true;
                let (user, password) = credentials?;
                header(proxy_auth::digest(user, password, method, uri, &challenge, &proxy_auth::cnonce())?)
            }
            Some(scheme @ (Scheme::Ntlm | Scheme::Negotiate)) => {
                let data = proxy_auth::challenge_for(challenges, scheme)?;
                if data.is_empty() || self.nt.as_ref().is_none_or(|nt| nt.is_complete()) {
                    return None;
                }
                self.nt_leg(scheme, data, true)
            }
        }
    }

    /// The next NTLM or Negotiate token for the challenge token `data` (base64, empty to start).
    fn nt_leg(&mut self, scheme: Scheme, data: &str, same_connection: bool) -> Option<Answer> {
        let challenge = base64::engine::general_purpose::STANDARD.decode(data.trim()).ok()?;
        match self.nt.as_mut()?.step(&challenge) {
            Ok(Some(token)) => Some(Answer {
                header: format!("{} {}", scheme.name(), base64::engine::general_purpose::STANDARD.encode(token)),
                same_connection,
            }),
            Ok(None) => None,
            Err(e) => {
                log::warn!("upload proxy: {} sign-in failed: {e}", scheme.name());
                None
            }
        }
    }

    /// The proxy took the request: Basic is sent up front from now on.
    fn accepted(&self) {
        if self.scheme == Some(Scheme::Basic)
            && !self.basic_up_front
            && let Some((user, _)) = &self.upstream.credentials
        {
            let key = basic_key(self.upstream, user);
            let mut known = lock(&BASIC_WORKS);
            if !known.contains(&key) {
                known.push(key);
            }
        }
    }
}

fn basic_key(upstream: &Upstream, user: &str) -> String {
    format!("{}:{}\0{user}", upstream.host, upstream.port)
}

/// The method and URI a Digest answer hashes, as .NET takes them from the request it sends: the target's path and
/// query for a plain request; for a tunnel, `CONNECT` and the path of the proxy's own URI, which is `/`.
fn digest_uri(method: &str, target: &str) -> String {
    if method.eq_ignore_ascii_case("CONNECT") {
        return "/".into();
    }
    let rest = target.split_once("://").map_or(target, |(_, rest)| rest);
    match rest.find('/') {
        Some(at) => rest[at..].split('#').next().unwrap_or("/").to_string(),
        None => "/".into(),
    }
}

/// Whether the proxy keeps the connection open after this response.
fn keeps_alive(response: &Head) -> bool {
    if response.has_token("Connection", "close") || response.has_token("Proxy-Connection", "close") {
        return false;
    }
    if response.first.starts_with("HTTP/1.0") {
        return response.has_token("Connection", "keep-alive") || response.has_token("Proxy-Connection", "keep-alive");
    }
    true
}

/// Reads the rest of a response's body so the next request can go on the same connection
/// (`DrainResponseAsync`): `false` when that cannot be done (no length, too long, or the connection broke).
fn drain(conn: &mut MaybeTls, response: &Head, head_request: bool) -> bool {
    if head_request {
        // A response to HEAD has no body, whatever its length says.
        return true;
    }
    let mut body = response.after.clone();
    let mut chunk = [0u8; 8192];
    if response.has_token("Transfer-Encoding", "chunked") {
        // Enough of chunked encoding to find its end: sizes, data, and the empty last chunk and trailers.
        let mut at = 0;
        loop {
            let Some(line_end) = body[at..].windows(2).position(|w| w == b"\r\n") else {
                if body.len() > MAX_DRAIN {
                    return false;
                }
                match conn.read(&mut chunk) {
                    Ok(0) | Err(_) => return false,
                    Ok(n) => body.extend_from_slice(&chunk[..n]),
                }
                continue;
            };
            let size_text = String::from_utf8_lossy(&body[at..at + line_end]).into_owned();
            let Ok(size) = usize::from_str_radix(size_text.split(';').next().unwrap_or("").trim(), 16) else { return false };
            if size == 0 {
                // The trailers end with an empty line.
                let rest_start = at + line_end + 2;
                loop {
                    if body[rest_start..].starts_with(b"\r\n") || body[rest_start..].windows(4).any(|w| w == b"\r\n\r\n") {
                        return true;
                    }
                    if body.len() > MAX_DRAIN {
                        return false;
                    }
                    match conn.read(&mut chunk) {
                        Ok(0) | Err(_) => return false,
                        Ok(n) => body.extend_from_slice(&chunk[..n]),
                    }
                }
            }
            // The size is what the proxy wrote: checked before it is added to anything.
            if size > MAX_DRAIN {
                return false;
            }
            let need = at + line_end + 2 + size + 2;
            if need > MAX_DRAIN {
                return false;
            }
            while body.len() < need {
                match conn.read(&mut chunk) {
                    Ok(0) | Err(_) => return false,
                    Ok(n) => body.extend_from_slice(&chunk[..n]),
                }
            }
            at = need;
        }
    }
    let Some(length) = response.header("Content-Length").and_then(|v| v.trim().parse::<usize>().ok()) else {
        return false;
    };
    if length > MAX_DRAIN {
        return false;
    }
    while body.len() < length {
        match conn.read(&mut chunk) {
            Ok(0) | Err(_) => return false,
            Ok(n) => body.extend_from_slice(&chunk[..n]),
        }
    }
    true
}

/// One connection ureq opened to the relay: one request, signed in, then its answer.
fn serve(local: &TcpStream, shared: &Shared) -> Result<(), String> {
    let _ = local.set_nodelay(true);
    let Some(request) = read_head(&mut &*local).map_err(|e| format!("reading the request: {e}"))? else { return Ok(()) };
    // Only ureq, with the relay's token, may use it.
    let given = request.header("Proxy-Authorization").unwrap_or_default();
    let token_ok = given.split_once(' ').is_some_and(|(scheme, value)| {
        scheme.eq_ignore_ascii_case("basic")
            && base64::engine::general_purpose::STANDARD.decode(value.trim()).ok().is_some_and(|v| v == format!("sharex:{}", shared.expected).as_bytes())
    });
    if !token_ok {
        let mut local = local;
        let _ = local.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return Ok(());
    }
    let mut parts = request.first.splitn(3, ' ');
    let (method, target) = (parts.next().unwrap_or_default().to_string(), parts.next().unwrap_or_default().to_string());
    let connect_tunnel = method.eq_ignore_ascii_case("CONNECT");
    let headers: Vec<&(String, String)> = request.headers.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("Proxy-Authorization")).collect();
    let head_with = |authorization: Option<&str>| {
        let mut head = format!("{}\r\n", request.first);
        for (k, v) in &headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        if let Some(authorization) = authorization {
            head.push_str(&format!("Proxy-Authorization: {authorization}\r\n"));
        }
        head.push_str("\r\n");
        head.into_bytes()
    };
    let mut sign_in = SignIn::new(&shared.upstream);
    let mut authorization = sign_in.first_header();

    // A body of unknown length (chunked) could not be sent again after a 407. ShareX never sends one: every body has
    // its length.
    if !connect_tunnel && request.header("Transfer-Encoding").is_some() {
        let mut local = local;
        let _ = local.write_all(b"HTTP/1.1 501 Not Implemented\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return Err("a request body without a length cannot go through the proxy sign-in".into());
    }
    let length = if connect_tunnel { 0 } else { request.header("Content-Length").and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0) };
    // The body is kept to send again after a 407; the first send streams it from ureq as it arrives.
    let mut body = request.after;
    body.truncate(length);
    let uri = digest_uri(&method, &target);
    let mut conn = connect(shared)?;
    for send in 0..MAX_SENDS {
        let mut sent = conn.write_all(&head_with(authorization.as_deref())).and_then(|_| conn.write_all(&body));
        if body.len() < length {
            let mut chunk = vec![0u8; 64 * 1024];
            let mut local_reader = local;
            while body.len() < length {
                let want = (length - body.len()).min(chunk.len());
                let n = local_reader.read(&mut chunk[..want]).map_err(|e| format!("reading the request: {e}"))?;
                if n == 0 {
                    return Err("the request ended before its body".into());
                }
                // A proxy that answered early stops reading; the rest of the body is still kept for the next send.
                if sent.is_ok() {
                    sent = conn.write_all(&chunk[..n]);
                }
                body.extend_from_slice(&chunk[..n]);
            }
        }
        let _ = conn.flush();
        let response = match read_head(&mut conn) {
            Ok(Some(response)) => response,
            Ok(None) | Err(_) if send > 0 || sent.is_err() => {
                // The proxy closed the connection on us (after a refusal it did not wait to send, or between sends).
                return Err(format!("{} closed the connection: {}", proxy_word(shared), sent.err().map_or("no answer".into(), |e| e.to_string())));
            }
            Ok(None) => return Err(format!("{} closed the connection without answering", proxy_word(shared))),
            Err(e) => return Err(format!("reading the answer of {}: {e}", proxy_word(shared))),
        };
        let status = response.first.split(' ').nth(1).and_then(|s| s.parse::<u16>().ok()).unwrap_or(0);
        if status == 407 {
            let challenges = proxy_auth::challenges(response.values("Proxy-Authenticate"));
            if let Some(answer) = sign_in.answer(&challenges, &method, &uri) {
                // A connection the request could not be written to whole is done, whatever the proxy says.
                if !(sent.is_ok() && keeps_alive(&response) && drain(&mut conn, &response, method.eq_ignore_ascii_case("HEAD"))) {
                    if answer.same_connection {
                        // The handshake belongs to the connection the proxy just closed.
                        return forward(conn, local, response, connect_tunnel);
                    }
                    conn = connect(shared)?;
                }
                authorization = Some(answer.header);
                continue;
            }
        } else {
            sign_in.accepted();
        }
        return forward(conn, local, response, connect_tunnel);
    }
    Err(format!("{} kept asking to sign in", proxy_word(shared)))
}

/// Gives the proxy's last answer to ureq, then passes bytes both ways. A plain request's answer says
/// `Connection: close`, so ureq does not send another request on a connection that was signed in for this one.
fn forward(conn: MaybeTls, local: &TcpStream, response: Head, connect_tunnel: bool) -> Result<(), String> {
    let mut head = format!("{}\r\n", response.first);
    for (k, v) in &response.headers {
        if !connect_tunnel && ["Connection", "Proxy-Connection", "Keep-Alive"].iter().any(|h| k.eq_ignore_ascii_case(h)) {
            continue;
        }
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    if !connect_tunnel {
        head.push_str("Connection: close\r\n");
    }
    head.push_str("\r\n");
    let mut local_writer = local;
    local_writer.write_all(head.as_bytes()).map_err(|e| format!("answering the request: {e}"))?;
    tunnel(conn, local, response.after)
}

/// Passes bytes between ureq and the proxy until either side closes, starting with `first` to ureq.
fn tunnel(conn: MaybeTls, local: &TcpStream, first: Vec<u8>) -> Result<(), String> {
    let mut local_writer = local;
    if !first.is_empty() {
        local_writer.write_all(&first).map_err(|e| format!("answering the request: {e}"))?;
    }
    let _ = conn.socket().set_read_timeout(None);
    match conn {
        MaybeTls::Plain(remote) => {
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    let _ = std::io::copy(&mut &*local, &mut &remote);
                    // ureq never half-closes: once it is done, the proxy's side ends too.
                    let _ = remote.shutdown(std::net::Shutdown::Both);
                });
                let _ = std::io::copy(&mut &remote, &mut &*local);
                let _ = local.shutdown(std::net::Shutdown::Both);
                let _ = remote.shutdown(std::net::Shutdown::Both);
            });
        }
        MaybeTls::Tls(stream) => {
            let rustls::StreamOwned { mut conn, sock } = *stream;
            // Plaintext the TLS connection already decrypted goes first.
            let mut chunk = [0u8; 16 * 1024];
            loop {
                match conn.reader().read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => local_writer.write_all(&chunk[..n]).map_err(|e| format!("answering the request: {e}"))?,
                    Err(_) => break,
                }
            }
            let connection = Mutex::new(conn);
            let writing = Mutex::new(());
            std::thread::scope(|scope| {
                scope.spawn(|| relay_up(local, &sock, &connection, &writing));
                relay_down(local, &sock, &connection, &writing);
            });
        }
    }
    Ok(())
}

/// Hands plaintext to the TLS connection and writes the records it makes. The writing lock is held
/// from encrypting to the last byte written, so records leave in order; the connection's lock only
/// while encrypting, so the other direction keeps reading while a write waits on the proxy.
fn send_tls(
    remote: &TcpStream,
    connection: &Mutex<rustls::ClientConnection>,
    writing: &Mutex<()>,
    give: impl FnOnce(&mut rustls::ClientConnection) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let _in_order = lock(writing);
    let mut records = Vec::new();
    {
        let mut connection = lock(connection);
        give(&mut connection)?;
        while connection.wants_write() {
            connection.write_tls(&mut records)?;
        }
    }
    let mut remote = remote;
    remote.write_all(&records)
}

/// ureq to the proxy: plaintext from ureq goes out encrypted. When ureq closes its side, the proxy
/// hears `close_notify` and the end of the stream.
fn relay_up(local: &TcpStream, remote: &TcpStream, connection: &Mutex<rustls::ClientConnection>, writing: &Mutex<()>) {
    let mut local = local;
    let mut buffer = vec![0u8; 16 * 1024];
    loop {
        let n = match local.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        if send_tls(remote, connection, writing, |c| c.writer().write_all(&buffer[..n])).is_err() {
            // The proxy stopped reading, often after answering early (a 407 to a large body): its
            // answer is still for the other direction to read, so its side stays open.
            return;
        }
    }
    let _ = send_tls(remote, connection, writing, |c| {
        c.send_close_notify();
        Ok(())
    });
    // ureq is done with the connection (it never half-closes), so the proxy's side ends too, even
    // when the proxy does not close after `close_notify`.
    let _ = remote.shutdown(std::net::Shutdown::Both);
}

/// The proxy to ureq: records from the proxy are decrypted and the plaintext written to ureq,
/// outside the connection's lock. When the proxy closes, ureq's connection closes too.
fn relay_down(local: &TcpStream, remote: &TcpStream, connection: &Mutex<rustls::ClientConnection>, writing: &Mutex<()>) {
    let (mut local_writer, mut remote_reader) = (local, remote);
    let mut buffer = vec![0u8; 32 * 1024];
    let mut plaintext = Vec::new();
    loop {
        let n = match remote_reader.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        // `closed`: the proxy sent `close_notify`; `failed`: the TLS stream broke. Either way the
        // plaintext already decrypted still goes to ureq.
        let (mut closed, mut failed) = (false, false);
        let wants_write = {
            let mut connection = lock(connection);
            let mut incoming = &buffer[..n];
            while !incoming.is_empty() && !closed && !failed {
                if !matches!(connection.read_tls(&mut incoming), Ok(1..)) || connection.process_new_packets().is_err() {
                    failed = true;
                    break;
                }
                let mut chunk = [0u8; 16 * 1024];
                loop {
                    match connection.reader().read(&mut chunk) {
                        Ok(0) => {
                            closed = true;
                            break;
                        }
                        Ok(k) => plaintext.extend_from_slice(&chunk[..k]),
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                        Err(_) => {
                            failed = true;
                            break;
                        }
                    }
                }
            }
            connection.wants_write()
        };
        if !plaintext.is_empty() {
            if local_writer.write_all(&plaintext).is_err() {
                break;
            }
            plaintext.clear();
        }
        if closed || failed {
            break;
        }
        if wants_write && send_tls(remote, connection, writing, |_| Ok(())).is_err() {
            break;
        }
    }
    let _ = local.shutdown(std::net::Shutdown::Both);
    let _ = remote.shutdown(std::net::Shutdown::Both);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::http::{send, Body, Job, Method, ProxySettings};

    /// A request a fake proxy received, and which of its connections it came on (from 0).
    #[derive(Clone, Debug)]
    pub(crate) struct Seen {
        pub(crate) head: String,
        pub(crate) body: Vec<u8>,
        pub(crate) connection: usize,
    }

    impl Seen {
        pub(crate) fn authorization(&self) -> Option<String> {
            self.head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("Proxy-Authorization")).map(|(_, v)| v.trim().to_string()))
        }

        fn first_line(&self) -> &str {
            self.head.lines().next().unwrap_or_default()
        }
    }

    /// A plain http proxy that reads requests one after another on each connection and answers each with what
    /// `answer` gives: the response and whether to close the connection after it. `S` is the state each
    /// connection keeps (an NTLM server, say).
    pub(crate) fn fake_proxy<S: Default + 'static>(answer: impl Fn(&Seen, &mut S) -> (String, bool) + Send + Sync + 'static) -> (u16, Arc<Mutex<Vec<Seen>>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let store = seen.clone();
        let answer = Arc::new(answer);
        std::thread::spawn(move || {
            for (connection, stream) in listener.incoming().enumerate() {
                let Ok(mut stream) = stream else { return };
                let (answer, store) = (answer.clone(), store.clone());
                std::thread::spawn(move || {
                    let mut state = S::default();
                    let mut pending = Vec::new();
                    loop {
                        let mut reader = pending.as_slice().chain(&stream);
                        let Ok(Some(head)) = read_head(&mut reader) else { return };
                        let length = head.header("Content-Length").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
                        let mut body = head.after.clone();
                        while body.len() < length {
                            let mut chunk = [0u8; 65536];
                            match (&stream).read(&mut chunk) {
                                Ok(0) | Err(_) => return,
                                Ok(n) => body.extend_from_slice(&chunk[..n]),
                            }
                        }
                        pending = body.split_off(length);
                        let mut text = format!("{}\r\n", head.first);
                        for (k, v) in &head.headers {
                            text.push_str(&format!("{k}: {v}\r\n"));
                        }
                        let seen = Seen { head: text, body, connection };
                        lock(&store).push(seen.clone());
                        let (response, close) = answer(&seen, &mut state);
                        if stream.write_all(response.as_bytes()).is_err() || close {
                            let _ = stream.shutdown(std::net::Shutdown::Both);
                            return;
                        }
                    }
                });
            }
        });
        (port, seen)
    }

    pub(crate) fn ok(body: &str) -> String {
        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len())
    }

    pub(crate) fn challenge(values: &[&str], close: bool) -> String {
        let mut head = String::from("HTTP/1.1 407 Proxy Authentication Required\r\n");
        for v in values {
            head.push_str(&format!("Proxy-Authenticate: {v}\r\n"));
        }
        let body = "sign in first";
        head.push_str(&format!("Content-Length: {}\r\n{}\r\n{body}", body.len(), if close { "Connection: close\r\n" } else { "" }));
        head
    }

    pub(crate) fn job(port: u16, user: &str, password: &str) -> Job {
        let settings = ProxySettings { method: "Manual".into(), host: "127.0.0.1".into(), port: port.into(), username: user.into(), password: password.into() };
        Job { proxy: Some(settings), ..Default::default() }
    }

    /// What the proxy checks a Digest answer against: the response worked out from the answer's own nonce, cnonce
    /// and uri with the password the proxy knows.
    fn digest_ok(authorization: &str, method: &str, password: &str) -> bool {
        let Some(data) = authorization.strip_prefix("Digest ") else { return false };
        // The challenge reader wants `qop` quoted, as a challenge writes it; an answer writes it bare.
        let c = proxy_auth::DigestChallenge::parse(&data.replace("qop=auth,", "qop=\"auth\","));
        let algorithm = c.get("algorithm").unwrap_or("MD5").to_string();
        let h = |s: &str| {
            if algorithm.starts_with("SHA-256") {
                sha2::Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect::<String>()
            } else {
                md5::Md5::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect::<String>()
            }
        };
        let (user, realm, nonce, uri, cnonce, nc) = (c.get("username").unwrap(), c.get("realm").unwrap(), c.get("nonce").unwrap(), c.get("uri").unwrap(), c.get("cnonce").unwrap(), c.get("nc").unwrap());
        let expected = h(&format!("{}:{nonce}:{nc}:{cnonce}:auth:{}", h(&format!("{user}:{realm}:{password}")), h(&format!("{method}:{uri}"))));
        c.get("response") == Some(expected.as_str())
    }
    use md5::Digest as _;

    #[test]
    fn digest_signs_in_for_a_plain_http_target_and_sends_the_body_again() {
        let (port, seen) = fake_proxy(|seen: &Seen, _: &mut ()| match seen.authorization() {
            None => (challenge(&["Basic realm=\"rig\"", "Digest realm=\"rig\", nonce=\"n1\", qop=\"auth\", algorithm=MD5"], false), false),
            Some(auth) if digest_ok(&auth, "POST", "secret") => (ok(&format!("len={}", seen.body.len())), false),
            Some(_) => (challenge(&["Digest realm=\"rig\", nonce=\"n1\", qop=\"auth\""], false), false),
        });
        let response = send(&job(port, "rig", "secret"), Method::Post, "http://192.0.2.1:9/up?x=1", &[], Body::Bytes(vec![b'x'; 300_000], None)).unwrap();
        assert_eq!((response.status, response.text.as_str()), (200, "len=300000"));
        let seen = lock(&seen).clone();
        assert_eq!(seen.len(), 2, "{seen:?}");
        // The first send carries no credentials; the second Digest (Digest beats Basic), on the same connection,
        // over the target's path and query as .NET hashes it, with the whole body again.
        assert_eq!(seen[0].authorization(), None);
        assert_eq!(seen[0].first_line(), "POST http://192.0.2.1:9/up?x=1 HTTP/1.1");
        let auth = seen[1].authorization().unwrap();
        assert!(auth.starts_with("Digest username=\"rig\", realm=\"rig\", nonce=\"n1\", uri=\"/up?x=1\", response=\""), "{auth}");
        assert!(auth.contains(", algorithm=MD5, qop=auth, nc=00000001, cnonce=\""), "{auth}");
        assert_eq!((seen[1].connection, seen[1].body.len()), (0, 300_000));
        // The relay's own token never reaches the proxy.
        assert!(seen.iter().all(|s| s.head.matches("Proxy-Authorization").count() <= 1));
    }

    #[test]
    fn digest_signs_in_a_tunnel_and_retries_a_stale_nonce() {
        let (port, seen) = fake_proxy(|seen: &Seen, _: &mut ()| match seen.authorization() {
            None => (challenge(&["Digest realm=\"rig\", nonce=\"n1\", qop=\"auth\", algorithm=SHA-256"], true), true),
            Some(auth) if auth.contains("nonce=\"n1\"") => (challenge(&["Digest realm=\"rig\", nonce=\"n2\", qop=\"auth\", algorithm=SHA-256, stale=true"], false), false),
            Some(auth) if digest_ok(&auth, "CONNECT", "secret") => ("HTTP/1.1 200 Connection established\r\n\r\n".to_string(), true),
            Some(_) => (challenge(&[], true), true),
        });
        // The tunnel opens, then closes: the request fails after it, which is all this proxy can do.
        let _ = send(&job(port, "rig", "secret"), Method::Get, "https://upload.example.com/x", &[], Body::None);
        let seen = lock(&seen).clone();
        assert_eq!(seen.len(), 3, "{seen:?}");
        assert!(seen.iter().all(|s| s.first_line() == "CONNECT upload.example.com:443 HTTP/1.1"), "{seen:?}");
        assert_eq!(seen[0].authorization(), None);
        // The proxy closed the connection after its first 407, so the answer went on a new one; a stale nonce got
        // one more answer with the new nonce. A tunnel's Digest hashes `CONNECT:/`, as .NET's does.
        assert_eq!((seen[1].connection, seen[2].connection), (1, 1));
        assert!(seen[2].authorization().unwrap().contains("nonce=\"n2\", uri=\"/\""), "{seen:?}");
        assert!(digest_ok(&seen[2].authorization().unwrap(), "CONNECT", "secret"));
    }

    #[test]
    fn basic_answers_the_first_407_then_goes_with_the_request() {
        let (port, seen) = fake_proxy(|seen: &Seen, _: &mut ()| match seen.authorization().as_deref() {
            Some("Basic cmlnOnNlY3JldA==") => (ok("in"), true),
            _ => (challenge(&["Basic realm=\"rig\""], true), true),
        });
        let job = job(port, "rig", "secret");
        for _ in 0..2 {
            let response = send(&job, Method::Get, "http://192.0.2.1:9/x", &[], Body::None).unwrap();
            assert_eq!(response.text, "in");
        }
        let seen = lock(&seen).clone();
        // 407 first, as .NET; once Basic has worked, it goes with the request.
        let auth: Vec<_> = seen.iter().map(Seen::authorization).collect();
        assert_eq!(auth, [None, Some("Basic cmlnOnNlY3JldA==".to_string()), Some("Basic cmlnOnNlY3JldA==".to_string())]);
    }

    #[test]
    fn refused_credentials_give_the_407() {
        let (port, seen) = fake_proxy(|_: &Seen, _: &mut ()| (challenge(&["Basic realm=\"rig\"", "Digest realm=\"rig\", nonce=\"n\", qop=\"auth\""], false), false));
        let response = send(&job(port, "rig", "wrong"), Method::Get, "http://192.0.2.1:9/x", &[], Body::None).unwrap();
        assert_eq!(response.status, 407);
        assert_eq!(response.text, "sign in first");
        // One send without, one with Digest; no other scheme is tried after a refusal.
        assert_eq!(lock(&seen).len(), 2);
    }

    #[test]
    fn without_credentials_the_407_goes_to_the_caller() {
        let (port, seen) = fake_proxy(|_: &Seen, _: &mut ()| (challenge(&["Basic realm=\"rig\"", "Digest realm=\"rig\", nonce=\"n\""], false), false));
        let response = send(&job(port, "", ""), Method::Get, "http://192.0.2.1:9/x", &[], Body::None).unwrap();
        assert_eq!(response.status, 407);
        assert_eq!(lock(&seen).len(), 1);
    }

    #[test]
    fn a_request_inside_the_tunnel_has_only_the_path() {
        /// Leaves the tunnel as it is, so that the fake proxy can read what goes through it.
        struct Plain;
        impl ureq::TlsConnector for Plain {
            fn connect(&self, _: &str, io: Box<dyn ureq::ReadWrite>) -> Result<Box<dyn ureq::ReadWrite>, ureq::Error> {
                Ok(io)
            }
        }
        let (port, seen) = fake_proxy(|request, _: &mut ()| match request.first_line().starts_with("CONNECT ") {
            true => ("HTTP/1.1 200 Connection established\r\n\r\n".into(), false),
            false => (ok("done"), false),
        });
        let relay = ProxyRelay::start(Upstream { host: "127.0.0.1".into(), port, tls: None, credentials: None }, None).unwrap();
        let tunnel = Tunnel { relay, tls: Arc::new(Plain) };
        let agent = ureq::AgentBuilder::new().resolver(tunnel.clone()).tls_connector(Arc::new(tunnel)).build();
        for path in ["/a?b=1", "/c"] {
            assert_eq!(agent.get(&format!("https://192.0.2.1{path}")).call().unwrap().into_string().unwrap(), "done");
        }
        let lines: Vec<String> = lock(&seen).iter().map(|r| r.first_line().to_string()).collect();
        // The second request goes through the same tunnel.
        assert_eq!(lines, ["CONNECT 192.0.2.1:443 HTTP/1.1", "GET /a?b=1 HTTP/1.1", "GET /c HTTP/1.1"]);
    }

    #[test]
    fn the_relay_serves_only_its_own_client() {
        let (port, seen) = fake_proxy(|_: &Seen, _: &mut ()| (ok("open"), true));
        let relay = ProxyRelay::start(Upstream { host: "127.0.0.1".into(), port, tls: None, credentials: Some(("rig".into(), "secret".into())) }, None).unwrap();
        for authorization in ["", "Proxy-Authorization: Basic c2hhcmV4Ondyb25n\r\n"] {
            let mut stream = TcpStream::connect(relay.address).unwrap();
            write!(stream, "GET http://192.0.2.1:9/x HTTP/1.1\r\nHost: 192.0.2.1:9\r\n{authorization}\r\n").unwrap();
            let mut answer = String::new();
            stream.read_to_string(&mut answer).unwrap();
            assert!(answer.starts_with("HTTP/1.1 407"), "{answer}");
        }
        assert!(lock(&seen).is_empty());
        let mut stream = TcpStream::connect(relay.address).unwrap();
        write!(stream, "GET http://192.0.2.1:9/x HTTP/1.1\r\nHost: 192.0.2.1:9\r\nProxy-Authorization: {}\r\n\r\n", relay.authorization()).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 200 OK") && answer.contains("Connection: close\r\n") && answer.ends_with("open"), "{answer}");
    }

    #[test]
    fn digest_uris_as_dotnet_hashes_them() {
        assert_eq!(digest_uri("CONNECT", "upload.example.com:443"), "/");
        assert_eq!(digest_uri("POST", "http://host:8080/a/b?c=d"), "/a/b?c=d");
        assert_eq!(digest_uri("GET", "http://host"), "/");
    }

    #[test]
    fn a_chunked_407_body_is_drained_to_keep_the_connection() {
        let (port, seen) = fake_proxy(|seen: &Seen, _: &mut ()| match seen.authorization() {
            None => (
                "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"rig\"\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nsign\r\n3\r\n in\r\n0\r\n\r\n".to_string(),
                false,
            ),
            Some(_) => (ok("in"), false),
        });
        assert_eq!(send(&job(port, "chunk", "p"), Method::Get, "http://192.0.2.1:9/x", &[], Body::None).unwrap().text, "in");
        assert_eq!(lock(&seen).iter().map(|s| s.connection).collect::<Vec<_>>(), [0, 0]);
    }

    #[test]
    fn a_407_with_an_impossible_chunk_size_is_answered_on_a_new_connection() {
        let (port, seen) = fake_proxy(|seen: &Seen, _: &mut ()| match seen.authorization() {
            None => (
                "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"rig\"\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffff\r\nx".to_string(),
                false,
            ),
            Some(_) => (ok("in"), false),
        });
        assert_eq!(send(&job(port, "huge", "p"), Method::Get, "http://192.0.2.1:9/x", &[], Body::None).unwrap().text, "in");
        assert_eq!(lock(&seen).iter().map(|s| s.connection).collect::<Vec<_>>(), [0, 1]);
    }

    #[test]
    fn a_407_to_head_has_no_body_to_wait_for() {
        // The 407 says how long its page is, but a response to HEAD carries none: the relay must not wait for it.
        let (port, seen) = fake_proxy(|seen: &Seen, _: &mut ()| match seen.authorization() {
            None => ("HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"rig\"\r\nContent-Length: 13\r\n\r\n".to_string(), false),
            Some(_) => ("HTTP/1.1 200 OK\r\nContent-Disposition: attachment; filename=\"a.png\"\r\nContent-Length: 5\r\n\r\n".to_string(), false),
        });
        let started = std::time::Instant::now();
        let name = crate::http::file_name_from_server(&job(port, "head", "p"), "http://192.0.2.1:9/a");
        assert_eq!(name.as_deref(), Some("a.png"));
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
        assert_eq!(lock(&seen).iter().map(|s| s.connection).collect::<Vec<_>>(), [0, 0]);
    }
}
