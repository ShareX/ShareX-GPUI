//! FTP and FTPS uploads (`FTP.cs`), on `suppaftp`: passive or active mode, explicit or implicit TLS, the missing
//! directories created, progress, cancellation and timeouts.
//!
//! TLS checks the server certificate against the web roots, and trusts the exact certificate the account's certificate
//! file holds (a self-signed server is pinned without turning validation off). The account's
//! `FTPSAcceptInvalidCertificate` turns the check off, with a warning in the log.
//!
//! A passive data connection goes to the control connection's address: the address the server writes in its `227` reply
//! is never used, so a hostile server cannot make ShareX connect to another host.

use crate::UploadData;
use crate::ftp::{directory_path, directory_prefixes, FtpAccount, FtpProtocol, FtpsEncryption};
use crate::http::{Job, ProgressManager};
use crate::remote::{check_account, failure, redact, ConnectionTest, Plan, RemoteTransfer, TransferOptions};
use crate::result::UploadResult;
use sharex_l10n::{tr, uploaders as s};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use std::io::Write;
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use suppaftp::types::FileType;
use suppaftp::{FtpError, Mode, RustlsConnector, RustlsFtpStream, Status, TlsConnector};

pub struct FtpTransfer {
    account: FtpAccount,
    options: TransferOptions,
}

impl FtpTransfer {
    pub fn new(account: FtpAccount, options: TransferOptions) -> Self {
        Self { account, options }
    }
}

/// The sockets of a session, kept so a cancel can close them. Clones of the data sockets must be dropped before
/// `finish`, or the data connection is never closed and the server never sends its reply.
#[derive(Default, Debug)]
pub(crate) struct Sockets {
    control: Mutex<Vec<TcpStream>>,
    data: Mutex<Vec<TcpStream>>,
}

impl Sockets {
    fn add_control(&self, s: &TcpStream) {
        if let (Ok(c), Ok(mut l)) = (s.try_clone(), self.control.lock()) {
            l.push(c);
        }
    }

    fn add_data(&self, s: &TcpStream) {
        if let (Ok(c), Ok(mut l)) = (s.try_clone(), self.data.lock()) {
            l.push(c);
        }
    }

    pub(crate) fn shutdown_all(&self) {
        for list in [&self.control, &self.data] {
            if let Ok(l) = list.lock() {
                for s in l.iter() {
                    let _ = s.shutdown(Shutdown::Both);
                }
            }
        }
    }

    pub(crate) fn release_data(&self) {
        if let Ok(mut l) = self.data.lock() {
            l.clear();
        }
    }

    fn control_peer_is_v6(&self) -> bool {
        self.control.lock().ok().and_then(|l| l.first().and_then(|s| s.peer_addr().ok())).is_some_and(|p| p.is_ipv6())
    }
}

/// The TLS connector of the control connection: it sets the timeouts on the socket before the handshake and remembers
/// the first socket (the control connection) for a cancel.
#[derive(Debug)]
struct Tracking {
    inner: RustlsConnector,
    sockets: Arc<Sockets>,
    timeout: Duration,
    first: AtomicBool,
}

impl TlsConnector for Tracking {
    type Stream = <RustlsConnector as TlsConnector>::Stream;

    fn connect(&self, domain: &str, stream: TcpStream) -> suppaftp::FtpResult<Self::Stream> {
        let _ = stream.set_read_timeout(Some(self.timeout));
        let _ = stream.set_write_timeout(Some(self.timeout));
        if !self.first.swap(true, Ordering::SeqCst) {
            self.sockets.add_control(&stream);
        }
        self.inner.connect(domain, stream)
    }
}

/// A logged-in FTP or FTPS connection, with its sockets kept for a cancel.
pub(crate) struct Session {
    pub(crate) ftp: RustlsFtpStream,
    pub(crate) sockets: Arc<Sockets>,
}

/// Why [`Session::store`] did not store the file.
pub(crate) enum StoreError {
    Cancelled,
    /// A message for the user, without a credential.
    Failed(String),
}

impl Session {
    /// Closes the session's sockets as soon as the job is cancelled, so a read or write blocked on a socket ends at
    /// once, until the returned guard is dropped.
    pub(crate) fn watch_cancel(&self, job: &Job) -> StopWatcher {
        let done = Arc::new(AtomicBool::new(false));
        let watcher = {
            let (done, cancel, sockets) = (done.clone(), job.cancel.clone(), self.sockets.clone());
            std::thread::spawn(move || {
                while !done.load(Ordering::Relaxed) {
                    if cancel.load(Ordering::Relaxed) {
                        sockets.shutdown_all();
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
            })
        };
        StopWatcher(done, Some(watcher))
    }

    /// Gives a data socket that suppaftp opened itself (an active-mode one is accepted inside suppaftp) the timeouts and
    /// the cancel.
    pub(crate) fn track_data(&self, tcp: &TcpStream, timeout: Duration) {
        let _ = tcp.set_read_timeout(Some(timeout));
        let _ = tcp.set_write_timeout(Some(timeout));
        self.sockets.add_data(tcp);
    }

    /// `STOR`s `data` at `remote_path` with progress (`UploadData`). A 550 or 553 means the directory is not there:
    /// every directory of the path is created and the `STOR` tried once more.
    pub(crate) fn store(&mut self, job: &Job, account: &FtpAccount, timeout: Duration, remote_path: &str, data: &UploadData) -> Result<(), StoreError> {
        let upload_failed = |e: &dyn std::fmt::Display| StoreError::Failed(tr(s::RemoteTransfer_Upload_failed).replace("{0}", &e.to_string()));
        let mut reader = data.reader().map_err(|e| upload_failed(&e))?;
        let first = self.ftp.put_with_stream(remote_path);
        let opened = match first {
            Err(FtpError::UnexpectedResponse(r)) if matches!(r.status, Status::FileUnavailable | Status::BadFilename) => {
                let dirs = if remote_path.contains('/') { directory_prefixes(directory_path(remote_path)) } else { Vec::new() };
                for dir in dirs {
                    match self.ftp.mkdir(&dir) {
                        Ok(()) => log::debug!("FTP directory created: {dir}"),
                        Err(e) => log::debug!("FTP directory {dir} not created: {e}"),
                    }
                }
                self.ftp.put_with_stream(remote_path)
            }
            other => other,
        };
        let mut stream = match opened {
            Ok(s) => s,
            Err(_) if job.is_cancelled() => return Err(StoreError::Cancelled),
            Err(e) => return Err(StoreError::Failed(describe(account, &e))),
        };
        self.track_data(stream.get_ref().get_ref(), timeout);
        let mut progress = ProgressManager::new(data.len(), Instant::now());
        let mut buf = vec![0u8; crate::http::buffer_size()];
        loop {
            if job.is_cancelled() {
                self.sockets.shutdown_all();
                drop(stream);
                return Err(StoreError::Cancelled);
            }
            let read = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => {
                    self.sockets.shutdown_all();
                    drop(stream);
                    return Err(upload_failed(&e));
                }
            };
            if let Err(e) = stream.write_all(&buf[..read]) {
                self.sockets.shutdown_all();
                drop(stream);
                if job.is_cancelled() {
                    return Err(StoreError::Cancelled);
                }
                return Err(upload_failed(&e));
            }
            progress.report(job, read as u64);
        }
        self.sockets.release_data();
        stream.finish().map_err(|e| StoreError::Failed(describe(account, &e)))
    }
}

fn connect_tcp(addrs: &[SocketAddr], timeout: Duration) -> Result<TcpStream, String> {
    let mut last = String::from("no address");
    for addr in addrs {
        match TcpStream::connect_timeout(addr, timeout) {
            Ok(s) => {
                let _ = s.set_read_timeout(Some(timeout));
                let _ = s.set_write_timeout(Some(timeout));
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
            Err(e) => last = e.to_string(),
        }
    }
    Err(last)
}

impl FtpTransfer {
    fn connect(&self, job: &Job) -> Result<Session, String> {
        connect(&self.account, &self.options, job)
    }
}

/// Connects, logs in, sets binary mode and the data connection mode. A cancel during the connect is an empty error.
pub(crate) fn connect(a: &FtpAccount, options: &TransferOptions, job: &Job) -> Result<Session, String> {
    check_account(a)?;
    let port = u16::try_from(a.port).ok().filter(|p| *p > 0).ok_or_else(|| tr(s::RemoteTransfer_Port_invalid).replace("{0}", &a.port.to_string()))?;
    let timeout = options.timeout;
    let addrs: Vec<SocketAddr> = (a.host(), port).to_socket_addrs().map_err(|e| tr(s::RemoteTransfer_Host_not_found).replace("{0}", a.host()).replace("{1}", &e.to_string()))?.collect();
    if job.is_cancelled() {
        return Err(String::new());
    }
    let sockets: Arc<Sockets> = Arc::default();
    let secure = a.protocol == FtpProtocol::FTPS;
    let implicit = secure && a.ftps_encryption == FtpsEncryption::Implicit;
    let tracking = |tls: &Arc<ClientConfig>| Tracking { inner: RustlsConnector::from(tls.clone()), sockets: sockets.clone(), timeout, first: AtomicBool::new(false) };
    let tls = if secure { Some(tls_config(a)?) } else { None };
    let mut ftp = if implicit {
        // The TCP connect inside suppaftp has no timeout, so it runs on a thread this call can walk away from.
        let (tx, rx) = mpsc::channel();
        let connector = tracking(tls.as_ref().unwrap());
        let (addrs2, host) = (addrs, a.host().to_string());
        std::thread::spawn(move || {
            let _ = tx.send(RustlsFtpStream::connect_secure_implicit(addrs2.as_slice(), connector, &host));
        });
        let deadline = Instant::now() + timeout;
        loop {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(r) => break r.map_err(|e| describe(a, &e))?,
                Err(mpsc::RecvTimeoutError::Timeout) if job.is_cancelled() => {
                    sockets.shutdown_all();
                    return Err(String::new());
                }
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() > deadline => {
                    sockets.shutdown_all();
                    return Err(tr(s::RemoteTransfer_Connect_timed_out).replace("{0}", &format!("{}:{port}", a.host())));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(tr(s::RemoteTransfer_Connection_not_opened).into()),
            }
        }
    } else {
        let tcp = connect_tcp(&addrs, timeout).map_err(|e| tr(s::RemoteTransfer_Connect_failed).replace("{0}", &format!("{}:{port}", a.host())).replace("{1}", &e))?;
        sockets.add_control(&tcp);
        let ftp = RustlsFtpStream::connect_with_stream(tcp).map_err(|e| describe(a, &e))?;
        match &tls {
            Some(tls) => ftp.into_secure(tracking(tls), a.host()).map_err(|e| describe(a, &e))?,
            None => ftp,
        }
    };
    let user = a.username.as_deref().filter(|u| !u.is_empty()).unwrap_or("anonymous");
    let pass = a.password.as_deref().unwrap_or("");
    let pass = if pass.is_empty() && user == "anonymous" { "anonymous@" } else { pass };
    ftp.login(user, pass).map_err(|e| match &e {
        FtpError::UnexpectedResponse(_) => tr(s::RemoteTransfer_Login_rejected_reply).replace("{0}", &describe(a, &e)),
        _ => describe(a, &e),
    })?;
    // As FluentFTP does: IIS reads names in the computer's code page until it is told that they are UTF-8. A server
    // that does not know the command says so and is used as it is.
    if let Err(e) = ftp.custom_command("OPTS UTF8 ON", &[Status::CommandOk, Status::CommandNotImplemented])
        && !matches!(e, FtpError::UnexpectedResponse(_))
    {
        return Err(describe(a, &e));
    }
    if implicit {
        // `into_secure` sends these for explicit TLS; an implicit connection has to say it wants a protected channel.
        ftp.custom_command("PBSZ 0", &[Status::CommandOk]).map_err(|e| describe(a, &e))?;
        ftp.custom_command("PROT P", &[Status::CommandOk]).map_err(|e| describe(a, &e))?;
    }
    ftp.transfer_type(FileType::Binary).map_err(|e| describe(a, &e))?;
    if a.is_active {
        ftp = ftp.active_mode(options.active_accept_timeout.min(timeout));
    } else {
        // EPSV first (the data port is on the control host), PASV as the fallback. A PASV reply names an address the
        // server chose, so only its port is used: the data connection goes to the control host.
        ftp.set_passive_nat_workaround(true);
        if sockets.control_peer_is_v6() || ftp.custom_command("EPSV", &[Status::ExtendedPassiveMode]).is_ok() {
            ftp.set_mode(Mode::ExtendedPassive);
        }
    }
    let registry = sockets.clone();
    ftp = ftp.passive_stream_builder(move |addr| {
        let s = TcpStream::connect_timeout(&addr, timeout).map_err(FtpError::ConnectionError)?;
        let _ = s.set_read_timeout(Some(timeout));
        let _ = s.set_write_timeout(Some(timeout));
        registry.add_data(&s);
        Ok(s)
    });
    Ok(Session { ftp, sockets })
}

impl RemoteTransfer for FtpTransfer {
    fn test_connection(&self, job: &Job) -> ConnectionTest {
        let label = if self.account.protocol == FtpProtocol::FTPS { "FTPS" } else { "FTP" };
        match self.connect(job) {
            Ok(mut s) => {
                let _ = s.ftp.quit();
                ConnectionTest::connected(self.account.host(), label, None)
            }
            Err(e) => ConnectionTest { ok: false, message: redact(&self.account, &e), host_key: None },
        }
    }

    fn upload(&self, job: &Job, data: &UploadData, file_name: &str) -> UploadResult {
        let plan = match Plan::new(&self.account, file_name) {
            Ok(p) => p,
            Err(e) => return failure(&self.account, &e),
        };
        job.early_url_known(&plan.url);
        let mut session = match self.connect(job) {
            Ok(s) => s,
            Err(_) if job.is_cancelled() => return UploadResult::default(),
            Err(e) => return failure(&self.account, &e),
        };
        // A watcher closes the sockets when the job is cancelled, so a write blocked on a full socket ends at once.
        let _stop = session.watch_cancel(job);
        match session.store(job, &self.account, self.options.timeout, &plan.remote_path, data) {
            Ok(()) => {}
            Err(StoreError::Cancelled) => return UploadResult::default(),
            Err(StoreError::Failed(e)) => return failure(&self.account, &e),
        }
        let _ = session.ftp.quit();
        UploadResult { url: plan.url, is_success: true, ..Default::default() }
    }
}

/// Stops the cancel watcher when the call ends, however it ends.
pub(crate) struct StopWatcher(Arc<AtomicBool>, Option<std::thread::JoinHandle<()>>);

impl Drop for StopWatcher {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(h) = self.1.take() {
            let _ = h.join();
        }
    }
}

/// How to trust a server whose certificate was refused.
fn trust_hint() -> &'static str {
    tr(s::RemoteTransfer_Certificate_trust_hint)
}

/// A TLS failure in words. A refused server certificate says why in plain words instead of rustls' debug text
/// (`invalid peer certificate: Other(OtherError(CaUsedAsEndEntity))`), and how to trust the server.
fn tls_message(detail: &str) -> String {
    let lower = detail.to_ascii_lowercase();
    if !lower.contains("cert") {
        return tr(s::RemoteTransfer_TLS_error).replace("{0}", detail);
    }
    match certificate_problem(&lower) {
        Some(reason) => tr(s::RemoteTransfer_Certificate_refused).replace("{0}", reason).replace("{1}", trust_hint()),
        None => tr(s::RemoteTransfer_TLS_error_hint).replace("{0}", detail).replace("{1}", trust_hint()),
    }
}

/// Why rustls refused the server certificate, from its error text (`CertificateError` names, or the wording of the
/// variants that carry context), already lower-cased.
pub(crate) fn certificate_problem(lower: &str) -> Option<&'static str> {
    const PROBLEMS: &[(&[&str], sharex_l10n::Key)] = &[
        (&["causedasendentity"], s::RemoteTransfer_Certificate_authority),
        (&["unknownissuer"], s::RemoteTransfer_Certificate_unknown_issuer),
        (&["notvalidforname", "not valid for name"], s::RemoteTransfer_Certificate_other_host),
        (&["notvalidyet", "not valid yet"], s::RemoteTransfer_Certificate_not_yet_valid),
        (&["expired"], s::RemoteTransfer_Certificate_expired),
        (&["revoked"], s::RemoteTransfer_Certificate_revoked),
        (&["badsignature"], s::RemoteTransfer_Certificate_bad_signature),
    ];
    PROBLEMS.iter().find(|(needles, _)| needles.iter().any(|n| lower.contains(n))).map(|(_, reason)| tr(*reason))
}

/// A short message for an FTP error, with no credential.
pub(crate) fn describe(account: &FtpAccount, e: &FtpError) -> String {
    let text = match e {
        FtpError::ConnectionError(io) if io.to_string().to_ascii_lowercase().contains("peer certificate") => tls_message(&io.to_string()),
        FtpError::ConnectionError(io) => tr(s::RemoteTransfer_Connection_error).replace("{0}", &io.to_string()),
        FtpError::SecureError(s) => tls_message(s),
        FtpError::UnexpectedResponse(r) => {
            let body = String::from_utf8_lossy(&r.body);
            let line = body.lines().next().unwrap_or("").trim();
            tr(s::RemoteTransfer_Server_replied).replace("{0}", format!("{}{}{line}", r.status as u32, if line.is_empty() { "" } else { " " }).trim_end())
        }
        FtpError::BadResponse => tr(s::RemoteTransfer_Reply_unreadable).into(),
        FtpError::InvalidAddress(_) => tr(s::RemoteTransfer_Reply_invalid_address).into(),
        FtpError::DataConnectionAlreadyOpen => tr(s::RemoteTransfer_Transfer_open).into(),
    };
    redact(account, &text)
}

#[derive(Debug)]
struct AcceptAnyCertificate(Arc<CryptoProvider>);

impl ServerCertVerifier for AcceptAnyCertificate {
    fn verify_server_cert(&self, _: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }
    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// The certificates of a PEM or DER file. A file that is not one (a `.pfx` or `.p12` holding a client certificate, for
/// instance) is an error: nothing is pinned silently.
fn read_certificates(path: &str) -> Result<Vec<CertificateDer<'static>>, String> {
    use rustls::pki_types::pem::PemObject;
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".pfx") || lower.ends_with(".p12") {
        return Err(tr(s::RemoteTransfer_Certificate_file_pkcs12).replace("{0}", path));
    }
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(tr(s::RemoteTransfer_Certificate_file_not_found).replace("{0}", path)),
        Err(_) => return Err(tr(s::RemoteTransfer_Certificate_file_unreadable).replace("{0}", path)),
    };
    if bytes.windows(10).any(|w| w == b"-----BEGIN") {
        let certs: Vec<_> = CertificateDer::pem_slice_iter(&bytes).filter_map(Result::ok).collect();
        if certs.is_empty() {
            return Err(tr(s::RemoteTransfer_Certificate_file_empty).replace("{0}", path));
        }
        Ok(certs)
    } else {
        Ok(vec![CertificateDer::from(bytes)])
    }
}

/// The default verifier ([`crate::http::tls_roots`] and any authority the account names), plus an exact pin: a server that presents
/// the very certificate in the account's certificate file is accepted even when webpki would refuse it as a trust anchor
/// (a self-signed leaf, a common-name-only certificate). Signatures are always checked by the default verifier.
#[derive(Debug)]
struct PinnedOrWebPki {
    pins: Vec<CertificateDer<'static>>,
    inner: Arc<WebPkiServerVerifier>,
}

impl ServerCertVerifier for PinnedOrWebPki {
    fn verify_server_cert(&self, end_entity: &CertificateDer<'_>, intermediates: &[CertificateDer<'_>], name: &ServerName<'_>, ocsp: &[u8], now: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        if self.pins.iter().any(|p| p.as_ref() == end_entity.as_ref()) {
            return Ok(ServerCertVerified::assertion());
        }
        self.inner.verify_server_cert(end_entity, intermediates, name, ocsp, now)
    }
    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }
    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

/// The TLS settings of an FTPS account.
pub(crate) fn tls_config(account: &FtpAccount) -> Result<Arc<ClientConfig>, String> {
    let provider = crate::http::tls_provider();
    let builder = ClientConfig::builder_with_provider(provider.clone()).with_safe_default_protocol_versions().map_err(|e| e.to_string())?;
    if account.ftps_accept_invalid_certificate {
        log::warn!("FTPS account '{}' accepts any server certificate: the connection is encrypted but the server is not verified.", account.name());
        let config = builder.dangerous().with_custom_certificate_verifier(Arc::new(AcceptAnyCertificate(provider))).with_no_client_auth();
        return Ok(Arc::new(config));
    }
    let mut roots = crate::http::tls_roots();
    let mut pins = Vec::new();
    let location = account.certificate_location().trim();
    if !location.is_empty() {
        for cert in read_certificates(location)? {
            // A file that is not a certificate (the wrong format) is an error, never a pin of nothing.
            roots.add(cert.clone()).map_err(|_| tr(s::RemoteTransfer_Certificate_file_not_certificate).replace("{0}", location))?;
            pins.push(cert);
        }
    }
    let inner = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider).build().map_err(|e| tr(s::RemoteTransfer_Certificate_settings_unusable).replace("{0}", &e.to_string()))?;
    let config = builder.dangerous().with_custom_certificate_verifier(Arc::new(PinnedOrWebPki { pins, inner })).with_no_client_auth();
    Ok(Arc::new(config))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn certificate_checking_is_on_unless_the_account_turns_it_off() {
        let a = FtpAccount { protocol: FtpProtocol::FTPS, ..Default::default() };
        assert!(!a.ftps_accept_invalid_certificate, "off by default, so validation is on");
        assert!(tls_config(&a).is_ok());
        let off = FtpAccount { ftps_accept_invalid_certificate: true, ..a };
        assert!(tls_config(&off).is_ok());
    }

    #[test]
    fn a_certificate_file_that_is_missing_or_empty_is_an_error_not_a_silent_accept_all() {
        let missing = FtpAccount { ftps_certificate_location: Some("/no/such/cert.pem".into()), ..Default::default() };
        assert!(tls_config(&missing).unwrap_err().contains("was not found"));
        let windows_path = FtpAccount { ftps_certificate_location: Some("C:\\Certs\\server.cer".into()), ..Default::default() };
        assert!(tls_config(&windows_path).unwrap_err().contains("was not found"));
        let pfx = FtpAccount { ftps_certificate_location: Some("/tmp/client.pfx".into()), ..Default::default() };
        assert!(tls_config(&pfx).unwrap_err().contains("PKCS#12"));
        let junk = sharex_test_support::temp_path("ftps-junk.cer");
        std::fs::write(&junk, b"not a certificate at all").unwrap();
        let bad = FtpAccount { ftps_certificate_location: Some(junk.to_string_lossy().into_owned()), ..Default::default() };
        assert!(tls_config(&bad).unwrap_err().contains("not a PEM or DER certificate"));
        let _ = std::fs::remove_file(junk);
        let path = sharex_test_support::temp_path("ftps-empty.pem");
        std::fs::write(&path, "-----BEGIN NOTHING-----\n").unwrap();
        let empty = FtpAccount { ftps_certificate_location: Some(path.to_string_lossy().into_owned()), ..Default::default() };
        assert!(tls_config(&empty).unwrap_err().contains("no certificate"));
    }

    #[test]
    fn errors_hide_the_password_even_when_a_server_echoes_it() {
        let a = FtpAccount { password: Some("hunter2-secret".into()), ..Default::default() };
        let e = FtpError::UnexpectedResponse(suppaftp::types::Response { status: Status::NotLoggedIn, body: b"530 bad password hunter2-secret".to_vec() });
        assert!(!describe(&a, &e).contains("hunter2"));
    }

    #[test]
    fn refused_certificates_say_why_in_words() {
        // The texts rustls gives for the usual refusals, as seen against a local self-signed vsftpd.
        let cases = [
            ("invalid peer certificate: Other(OtherError(CaUsedAsEndEntity))", "certificate authority's own certificate"),
            ("invalid peer certificate: UnknownIssuer", "not signed by a trusted authority"),
            ("invalid peer certificate: NotValidForName", "another host name"),
            ("certificate not valid for name \"a.test\"; certificate is only valid for DnsName(\"b.test\")", "another host name"),
            ("invalid peer certificate: Expired", "has expired"),
            ("certificate expired: verification time 2 (UNIX), but certificate is not valid after 1 (1 seconds ago)", "has expired"),
            ("certificate not valid yet: verification time 1 (UNIX), but certificate is not valid before 2 (1 seconds from now)", "not valid yet"),
            ("invalid peer certificate: Revoked", "revoked"),
            ("invalid peer certificate: BadSignature", "signature is not valid"),
        ];
        for (detail, reason) in cases {
            let m = tls_message(detail);
            assert!(m.starts_with("TLS error: the server's certificate was refused because "), "{m}");
            assert!(m.contains(reason) && m.ends_with(trust_hint()) && !m.contains("OtherError"), "{detail}: {m}");
        }
        // An unknown certificate problem keeps rustls' text, with the hint; anything else is passed on as it is.
        assert_eq!(tls_message("invalid peer certificate: Something"), format!("TLS error: invalid peer certificate: Something. {}", trust_hint()));
        assert_eq!(tls_message("handshake failure"), "TLS error: handshake failure");
    }
}
