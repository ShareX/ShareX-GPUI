//! SFTP uploads (`SFTP.cs`), on `russh` and `russh-sftp` (pure Rust, no C library). Each call runs on its own
//! single-threaded `tokio` runtime, so the upload API stays blocking like the other uploaders.
//!
//! Host keys: the first key a host presents is remembered in the known hosts file the caller names (trust on first
//! use), a later connection must present the same key, and a changed key is refused. A connection without a known hosts
//! file is refused too, so a key is never accepted without being remembered.

use crate::UploadData;
use crate::ftp::{directory_path, directory_prefixes, FtpAccount};
use crate::http::{Job, ProgressManager};
use crate::remote::{check_account, failure, redact, ConnectionTest, HostKeyInfo, Plan, RemoteTransfer, TransferOptions};
use crate::result::UploadResult;
use sharex_l10n::{tr, uploaders as s};
use russh::client::{self, AuthResult, Handle, KeyboardInteractiveAuthResponse};
use russh::MethodKind;
use russh::keys::{Algorithm, HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::StatusCode;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;

pub struct SftpTransfer {
    account: FtpAccount,
    options: TransferOptions,
}

impl SftpTransfer {
    pub fn new(account: FtpAccount, options: TransferOptions) -> Self {
        Self { account, options }
    }
}

/// What a connection found out about the host key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HostKeyCheck {
    Trusted,
    /// Not known: remembered now.
    New,
    /// The host presents another key than the one remembered.
    Changed { remembered: String },
}

/// The name a host is remembered by: `[host]:port`, the host in lower case.
pub(crate) fn host_id(host: &str, port: u16) -> String {
    format!("[{}]:{port}", host.to_ascii_lowercase())
}

/// The algorithm family of a host key: every RSA signature algorithm is one key.
fn family(algorithm: &str) -> &str {
    if algorithm.contains("rsa") { "rsa" } else { algorithm }
}

/// The remembered `(algorithm, fingerprint)` pairs of a host. A line is `host algorithm fingerprint`; a missing file
/// is an empty list.
pub(crate) fn remembered(path: &Path, id: &str) -> std::io::Result<Vec<(String, String)>> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    Ok(text
        .lines()
        .filter_map(|l| {
            let mut p = l.split_whitespace();
            let (h, a, f) = (p.next()?, p.next()?, p.next()?);
            (h == id).then(|| (a.to_string(), f.to_string()))
        })
        .collect())
}

/// Checks the key a host presented against the file, and remembers it when the host is new.
pub(crate) fn check_host_key(path: &Path, id: &str, algorithm: &str, fingerprint: &str) -> std::io::Result<HostKeyCheck> {
    let known = remembered(path, id)?;
    if known.is_empty() {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.create(true).append(true);
        // Readable by the user only: the file says which servers the user connects to.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut f = options.open(path)?;
        writeln!(f, "{id} {algorithm} {fingerprint}")?;
        return Ok(HostKeyCheck::New);
    }
    match known.iter().find(|(a, _)| family(a) == family(algorithm)) {
        Some((_, f)) if f == fingerprint => Ok(HostKeyCheck::Trusted),
        Some((_, f)) => Ok(HostKeyCheck::Changed { remembered: f.clone() }),
        // The host is known by another key type: refuse, the server must present the remembered kind.
        None => Ok(HostKeyCheck::Changed { remembered: known[0].1.clone() }),
    }
}

/// Shared between the connection and the key check, which runs inside `russh`.
#[derive(Default)]
struct KeyOutcome {
    info: Option<HostKeyInfo>,
    changed: Option<(String, String)>,
    problem: Option<String>,
}

struct Client {
    id: String,
    store: Option<PathBuf>,
    outcome: Arc<Mutex<KeyOutcome>>,
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let mut out = self.outcome.lock().unwrap();
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            out.problem = Some(tr(s::RemoteTransfer_Host_certificate_unsupported).into());
            return Ok(false);
        };
        let algorithm = key.algorithm().to_string();
        let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        let Some(store) = &self.store else {
            out.problem = Some(tr(s::RemoteTransfer_No_host_key_store).into());
            return Ok(false);
        };
        match check_host_key(store, &self.id, &algorithm, &fingerprint) {
            Ok(HostKeyCheck::Trusted) => {
                out.info = Some(HostKeyInfo { algorithm, fingerprint, newly_trusted: false });
                Ok(true)
            }
            Ok(HostKeyCheck::New) => {
                log::info!("SFTP host key of {} remembered: {fingerprint}", self.id);
                out.info = Some(HostKeyInfo { algorithm, fingerprint, newly_trusted: true });
                Ok(true)
            }
            Ok(HostKeyCheck::Changed { remembered }) => {
                out.changed = Some((remembered, fingerprint));
                Ok(false)
            }
            Err(e) => {
                out.problem = Some(tr(s::RemoteTransfer_Known_hosts_unusable).replace("{0}", &e.to_string()));
                Ok(false)
            }
        }
    }
}

/// Runs a future on its own runtime and polls the job's cancel flag, so a cancel ends it. `None` is a cancel.
fn run<T>(job: &Job, fut: impl Future<Output = T>) -> Result<Option<T>, String> {
    // Checked before the runtime is made: a runtime dropped inside another one panics.
    refuse_inside_runtime()?;
    run_on(&runtime()?, job, fut)
}

fn refuse_inside_runtime() -> Result<(), String> {
    if tokio::runtime::Handle::try_current().is_ok() {
        return Err("An SFTP transfer cannot run inside an async runtime: start it on its own thread.".into());
    }
    Ok(())
}

/// The single-threaded runtime an SFTP call runs on.
pub(crate) fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| format!("The SFTP runtime could not start: {e}"))
}

/// Runs a future on `rt` and polls the job's cancel flag, so a cancel ends it (the future is dropped). `None` is a
/// cancel.
pub(crate) fn run_on<T>(rt: &tokio::runtime::Runtime, job: &Job, fut: impl Future<Output = T>) -> Result<Option<T>, String> {
    refuse_inside_runtime()?;
    rt.block_on(async {
        let mut fut = std::pin::pin!(fut);
        loop {
            match tokio::time::timeout(Duration::from_millis(50), fut.as_mut()).await {
                Ok(v) => return Ok(Some(v)),
                Err(_) if job.is_cancelled() => return Ok(None),
                Err(_) => {}
            }
        }
    })
}

struct Connected {
    handle: Handle<Client>,
    host_key: Option<HostKeyInfo>,
}

/// What is offered to a server: russh's own choice, and after it what SSH.NET offers in the C# app too, for servers that
/// have nothing newer (an old NAS, or one set up for ECDH only). The first that the server knows is used, so a newer one
/// always wins. Left out are 1024-bit Diffie-Hellman and 3DES, which OpenSSH doesn't offer either any more.
fn offered() -> russh::Preferred {
    use russh::{cipher, kex, mac};
    fn with<T: Clone>(first: &[T], older: &[T]) -> std::borrow::Cow<'static, [T]> {
        [first, older].concat().into()
    }
    let own = russh::Preferred::DEFAULT;
    // russh 0.67 dropped these groups from its own choice; they go back where they were, ahead of group 14.
    let mut newer = own.kex.to_vec();
    let at = newer.iter().position(|k| *k == kex::DH_G14_SHA256).unwrap_or(newer.len());
    newer.splice(at..at, [kex::DH_G18_SHA512, kex::DH_G17_SHA512, kex::DH_G16_SHA512, kex::DH_G15_SHA512]);
    russh::Preferred {
        kex: with(&newer, &[kex::ECDH_SHA2_NISTP256, kex::ECDH_SHA2_NISTP384, kex::ECDH_SHA2_NISTP521, kex::DH_GEX_SHA1, kex::DH_G14_SHA1]),
        cipher: with(&own.cipher, &[cipher::AES_128_GCM, cipher::AES_256_CBC, cipher::AES_192_CBC, cipher::AES_128_CBC]),
        mac: with(&own.mac, &[mac::HMAC_SHA1_ETM, mac::HMAC_SHA1]),
        ..own
    }
}

/// The Diffie-Hellman groups asked for: russh takes none under 3072 bits by itself, and many servers have 2048.
fn group_sizes() -> client::GexParams {
    client::GexParams::new(2048, 4096, 8192).unwrap_or_default()
}

/// Connects, checks the host key and logs in.
async fn connect(account: &FtpAccount, options: &TransferOptions) -> Result<Connected, String> {
    let port = u16::try_from(account.port).ok().filter(|p| *p > 0).ok_or_else(|| tr(s::RemoteTransfer_Port_invalid).replace("{0}", &account.port.to_string()))?;
    check_account(account)?;
    let user = account.username.as_deref().filter(|u| !u.trim().is_empty()).ok_or(tr(s::RemoteTransfer_No_user_name))?;
    if options.known_hosts.is_none() {
        // Before any connection: a host key is never accepted without being remembered.
        return Err(tr(s::RemoteTransfer_Known_hosts_missing).into());
    }
    let id = host_id(account.host(), port);
    let timeout = options.timeout;

    // A key file is read first so a wrong path or passphrase fails before anything is sent.
    let key = match account.keypath.as_deref().filter(|k| !k.trim().is_empty()) {
        Some(path) => {
            // `~/.ssh/id_ed25519` is how these are written everywhere.
            let path = &sharex_core::paths::expand_folder_variables(path);
            if !Path::new(path).exists() {
                return Err(tr(s::RemoteTransfer_Key_file_not_found).replace("{0}", path));
            }
            let pass = account.passphrase.as_deref().filter(|p| !p.is_empty());
            Some(crate::ssh_key::load(Path::new(path), pass).map_err(|e| key_error(&e))?)
        }
        None => None,
    };
    if key.is_none() && account.password.as_deref().is_none_or(str::is_empty) {
        return Err(tr(s::RemoteTransfer_No_credentials).into());
    }

    // A host that is known must present a key of the kind remembered.
    let mut preferred = offered();
    if let Some(store) = &options.known_hosts
        && let Ok(known) = remembered(store, &id)
        && let Some((algo, _)) = known.first()
    {
        let keep: Vec<Algorithm> = russh::Preferred::DEFAULT.key.iter().filter(|a| family(a.as_str()) == family(algo)).cloned().collect();
        if !keep.is_empty() {
            preferred.key = keep.into();
        }
    }
    let mut config = client::Config::default();
    config.preferred = preferred;
    config.gex = group_sizes();
    config.inactivity_timeout = Some(timeout.max(Duration::from_secs(60)));
    let config = Arc::new(config);
    let outcome = Arc::new(Mutex::new(KeyOutcome::default()));
    let handler = Client { id: id.clone(), store: options.known_hosts.clone(), outcome: outcome.clone() };
    let attempt = tokio::time::timeout(timeout, client::connect(config, (account.host(), port), handler)).await;
    let mut handle = match attempt {
        Err(_) => return Err(tr(s::RemoteTransfer_Connect_timed_out).replace("{0}", &format!("{}:{port}", account.host()))),
        Ok(Ok(h)) => h,
        Ok(Err(e)) => {
            let out = outcome.lock().unwrap();
            if let Some((was, now)) = &out.changed {
                return Err(tr(s::RemoteTransfer_Host_key_changed).replace("{0}", account.host()).replace("{1}", was).replace("{2}", now));
            }
            if let Some(p) = &out.problem {
                return Err(p.clone());
            }
            return Err(tr(s::RemoteTransfer_Connect_failed).replace("{0}", &format!("{}:{port}", account.host())).replace("{1}", &e.to_string()));
        }
    };
    let host_key = outcome.lock().unwrap().info.clone();

    let authenticated = match key {
        Some(key) => {
            let hash = if key.algorithm().is_rsa() { handle.best_supported_rsa_hash().await.ok().flatten().flatten() } else { None };
            let login = handle.authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash));
            tokio::time::timeout(timeout, async { login.await.map(|r| r.success()) }).await
        }
        None => tokio::time::timeout(timeout, login_with_password(&mut handle, user, account.password.as_deref().unwrap_or_default())).await,
    };
    match authenticated {
        Err(_) => Err(tr(s::RemoteTransfer_Login_timed_out).into()),
        Ok(Err(e)) => Err(tr(s::RemoteTransfer_Login_failed).replace("{0}", &e.to_string())),
        Ok(Ok(false)) => Err(tr(s::RemoteTransfer_Login_rejected).into()),
        Ok(Ok(true)) => Ok(Connected { handle, host_key }),
    }
}

/// Logs in with the password, also at a server that takes it only as the answer to a question (`keyboard-interactive`),
/// as FreeBSD's does by itself. False when the server refuses it.
async fn login_with_password(handle: &mut Handle<Client>, user: &str, password: &str) -> Result<bool, russh::Error> {
    let AuthResult::Failure { remaining_methods, partial_success } = handle.authenticate_password(user, password).await? else { return Ok(true) };
    // A server that takes passwords as they are has refused this one, and asking again would count as another wrong try.
    // One that took it and wants more asks for something else.
    if partial_success || remaining_methods.contains(&MethodKind::Password) || !remaining_methods.contains(&MethodKind::KeyboardInteractive) {
        return Ok(false);
    }
    let mut reply = handle.authenticate_keyboard_interactive_start(user, None).await?;
    let mut answered = false;
    loop {
        let answers = match reply {
            KeyboardInteractiveAuthResponse::Success => return Ok(true),
            KeyboardInteractiveAuthResponse::Failure { .. } => return Ok(false),
            // Some servers end with a request that asks nothing.
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } if prompts.is_empty() => Vec::new(),
            // The one question whose answer is not to be seen. Another is for something else, such as a code.
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } if !answered && prompts.len() == 1 && !prompts[0].echo => {
                answered = true;
                vec![password.to_string()]
            }
            KeyboardInteractiveAuthResponse::InfoRequest { .. } => return Ok(false),
        };
        reply = handle.authenticate_keyboard_interactive_respond(answers).await?;
    }
}

/// A logged-in SSH connection with its SFTP session.
pub(crate) struct SftpConnection {
    handle: Handle<Client>,
    pub(crate) sftp: SftpSession,
}

impl SftpConnection {
    /// Connects (the host key checked as [`connect`] does), logs in and starts the SFTP subsystem.
    pub(crate) async fn open(account: &FtpAccount, options: &TransferOptions) -> Result<Self, String> {
        let c = connect(account, options).await?;
        let sftp = open_sftp(&c.handle, options.timeout).await?;
        Ok(Self { handle: c.handle, sftp })
    }

    /// The connection has been closed (by the server, or by an inactivity timeout).
    pub(crate) fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    pub(crate) async fn close(self) {
        let _ = self.sftp.close().await;
        let _ = self.handle.disconnect(russh::Disconnect::ByApplication, "", "en").await;
    }
}

async fn open_sftp(handle: &Handle<Client>, timeout: Duration) -> Result<SftpSession, String> {
    let channel = handle.channel_open_session().await.map_err(|e| tr(s::RemoteTransfer_No_session).replace("{0}", &e.to_string()))?;
    channel.request_subsystem(true, "sftp").await.map_err(|e| tr(s::RemoteTransfer_No_sftp_subsystem).replace("{0}", &e.to_string()))?;
    let cfg = russh_sftp::client::Config { request_timeout_secs: timeout.as_secs().max(1), ..Default::default() };
    SftpSession::new_with_config(channel.into_stream(), cfg).await.map_err(|e| tr(s::RemoteTransfer_Session_not_started).replace("{0}", &e.to_string()))
}

/// What went wrong with a key file, without the key or the passphrase.
fn key_error(e: &russh::keys::Error) -> String {
    use russh::keys::Error as E;
    match e {
        E::UnsupportedKeyType { key_type_string, .. } => tr(s::RemoteTransfer_Key_type_unsupported).replace("{0}", key_type_string),
        E::UnknownAlgorithm(_) => tr(s::RemoteTransfer_Key_algorithm_unsupported).into(),
        E::KeyIsEncrypted => tr(s::RemoteTransfer_Key_encrypted).into(),
        E::IO(_) => tr(s::RemoteTransfer_Key_file_unreadable).into(),
        _ => tr(s::RemoteTransfer_Key_unusable).into(),
    }
}

fn is_missing(e: &SftpError) -> bool {
    matches!(e, SftpError::Status(s) if s.status_code == StatusCode::NoSuchFile)
}

impl SftpTransfer {
    async fn upload_async(&self, job: &Job, data: &UploadData, plan: &Plan) -> Result<(), String> {
        let upload_failed = |e: std::io::Error| tr(s::RemoteTransfer_Upload_failed).replace("{0}", &e.to_string());
        let mut reader = data.reader().map_err(upload_failed)?;
        let c = connect(&self.account, &self.options).await?;
        let sftp = open_sftp(&c.handle, self.options.timeout).await?;
        let mut file = match sftp.create(plan.remote_path.clone()).await {
            Ok(f) => f,
            Err(e) if is_missing(&e) => {
                // The directory is not there: create every directory of the path (those that exist are skipped).
                if plan.remote_path.contains('/') {
                    for dir in directory_prefixes(directory_path(&plan.remote_path)) {
                        if !sftp.try_exists(dir.clone()).await.unwrap_or(false) {
                            match sftp.create_dir(dir.clone()).await {
                                Ok(()) => log::debug!("SFTP directory created: {dir}"),
                                Err(e) => log::debug!("SFTP directory {dir} not created: {e}"),
                            }
                        }
                    }
                }
                sftp.create(plan.remote_path.clone()).await.map_err(|e| tr(s::RemoteTransfer_File_not_created).replace("{0}", &e.to_string()))?
            }
            Err(e) => return Err(tr(s::RemoteTransfer_File_not_created).replace("{0}", &e.to_string())),
        };
        let mut progress = ProgressManager::new(data.len(), Instant::now());
        let mut buf = vec![0u8; crate::http::buffer_size()];
        loop {
            if job.is_cancelled() {
                return Ok(());
            }
            let read = std::io::Read::read(&mut reader, &mut buf).map_err(upload_failed)?;
            if read == 0 {
                break;
            }
            file.write_all(&buf[..read]).await.map_err(upload_failed)?;
            progress.report(job, read as u64);
        }
        file.flush().await.map_err(|e| tr(s::RemoteTransfer_Upload_failed).replace("{0}", &e.to_string()))?;
        file.close().await.map_err(|e| tr(s::RemoteTransfer_Upload_not_completed).replace("{0}", &e.to_string()))?;
        let _ = c.handle.disconnect(russh::Disconnect::ByApplication, "", "en").await;
        Ok(())
    }
}

impl RemoteTransfer for SftpTransfer {
    fn test_connection(&self, job: &Job) -> ConnectionTest {
        let a = &self.account;
        let work = async {
            let c = connect(a, &self.options).await?;
            let sftp = open_sftp(&c.handle, self.options.timeout).await?;
            let _ = sftp.close().await;
            let _ = c.handle.disconnect(russh::Disconnect::ByApplication, "", "en").await;
            Ok::<_, String>(c.host_key)
        };
        match run(job, work) {
            Ok(Some(Ok(host_key))) => ConnectionTest::connected(a.host(), "SFTP", host_key),
            Ok(Some(Err(e))) | Err(e) => ConnectionTest { ok: false, message: redact(a, &e), host_key: None },
            Ok(None) => ConnectionTest::cancelled(),
        }
    }

    fn upload(&self, job: &Job, data: &UploadData, file_name: &str) -> UploadResult {
        let plan = match Plan::new(&self.account, file_name) {
            Ok(p) => p,
            Err(e) => return failure(&self.account, &e),
        };
        job.early_url_known(&plan.url);
        match run(job, self.upload_async(job, data, &plan)) {
            Ok(Some(Ok(()))) if job.is_cancelled() => UploadResult::default(),
            Ok(Some(Ok(()))) => UploadResult { url: plan.url, is_success: true, ..Default::default() },
            Ok(Some(Err(e))) | Err(e) => failure(&self.account, &e),
            Ok(None) => UploadResult::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        sharex_test_support::temp_path(format!("sftp-{name}"))
    }

    #[test]
    fn a_new_host_is_remembered_the_same_key_is_trusted_and_a_changed_key_is_refused() {
        let path = temp("hosts");
        let id = host_id("Example.COM", 22);
        assert_eq!(id, "[example.com]:22");
        assert_eq!(check_host_key(&path, &id, "ssh-ed25519", "SHA256:aaa").unwrap(), HostKeyCheck::New);
        assert_eq!(check_host_key(&path, &id, "ssh-ed25519", "SHA256:aaa").unwrap(), HostKeyCheck::Trusted);
        assert_eq!(check_host_key(&path, &id, "ssh-ed25519", "SHA256:bbb").unwrap(), HostKeyCheck::Changed { remembered: "SHA256:aaa".into() });
        // Another key type for a known host is refused too.
        assert!(matches!(check_host_key(&path, &id, "ecdsa-sha2-nistp256", "SHA256:ccc").unwrap(), HostKeyCheck::Changed { .. }));
        // Another host, and another port, are other hosts.
        assert_eq!(check_host_key(&path, &host_id("example.com", 2222), "ssh-ed25519", "SHA256:bbb").unwrap(), HostKeyCheck::New);
        // The file never held a password: only host, algorithm and fingerprint.
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().next().unwrap(), "[example.com]:22 ssh-ed25519 SHA256:aaa");
    }
}
