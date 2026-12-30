//! FTP and FTPS against an in-process fake FTP server (a thread on a loopback `TcpListener` speaking the minimal
//! protocol, with TLS from a throwaway self-signed certificate made by `rcgen` for the FTPS cases), and the account's
//! JSON and secrets. No real server or account is ever used.

use sharex_uploaders::UploadData;
use rustls::pki_types::PrivateKeyDer;
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use serde_json::{json, Value};
use sharex_uploaders::ftp::{FtpAccount, FtpProtocol, FtpsEncryption};
use sharex_uploaders::http::Job;
use sharex_uploaders::remote::{test_connection, upload, TransferOptions};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct State {
    files: BTreeMap<String, Vec<u8>>,
    dirs: BTreeSet<String>,
    commands: Vec<String>,
    binary: bool,
    refuse_stor_without_dir: bool,
    read_delay_ms: u64,
    /// Control connections accepted.
    connections: usize,
}

#[derive(Default)]
struct Config {
    refuse_without_dir: bool,
    tls: Option<Arc<ServerConfig>>,
    implicit: bool,
    /// The address the PASV reply names (default 127.0.0.1).
    pasv_ip: Option<&'static str>,
    epsv: bool,
    /// Answers STOR with 150 and never opens the data connection.
    no_data: bool,
    /// Knows `MLSD` (otherwise it answers 502 and the client lists with `LIST`).
    mlsd: bool,
}

struct Fake {
    port: u16,
    state: Arc<Mutex<State>>,
}

const USER: &str = "tester";
const PASSWORD: &str = "s3cret-pass-1234";

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    sharex_uploaders::http::tls_provider()
}

/// A server TLS config for 127.0.0.1 and its certificate as a PEM file the account can name.
fn tls_material(name: &str) -> (Arc<ServerConfig>, CertFile) {
    let mut params = rcgen::CertificateParams::new(Vec::new()).unwrap();
    params.subject_alt_names = vec![rcgen::SanType::IpAddress("127.0.0.1".parse().unwrap())];
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = params.self_signed(&key).unwrap();
    let config = ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.der().clone()], PrivateKeyDer::try_from(key.serialize_der()).unwrap())
        .unwrap();
    let path = sharex_test_support::temp_path(format!("ftps-{name}.pem"));
    std::fs::write(&path, cert.pem()).unwrap();
    (Arc::new(config), CertFile(path.to_string_lossy().into_owned()))
}

/// A certificate file, deleted when it goes.
struct CertFile(String);

impl std::ops::Deref for CertFile {
    type Target = String;
    fn deref(&self) -> &String {
        &self.0
    }
}

impl Drop for CertFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The control connection: plain, or TLS after `AUTH TLS` (or from the start when implicit).
enum Ctrl {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ServerConnection, TcpStream>>),
    Gone,
}

impl Ctrl {
    fn read_line(&mut self) -> Option<String> {
        let mut line = Vec::new();
        let mut b = [0u8; 1];
        loop {
            let n = match self {
                Ctrl::Plain(s) => s.read(&mut b),
                Ctrl::Tls(s) => s.read(&mut b),
                Ctrl::Gone => return None,
            };
            match n {
                Ok(1) => {
                    if b[0] == b'\n' {
                        return Some(String::from_utf8_lossy(&line).trim_end().to_string());
                    }
                    line.push(b[0]);
                }
                _ => return None,
            }
        }
    }

    fn reply(&mut self, text: &str) {
        let data = format!("{text}\r\n");
        let _ = match self {
            Ctrl::Plain(s) => s.write_all(data.as_bytes()),
            Ctrl::Tls(s) => s.write_all(data.as_bytes()).and_then(|_| s.flush()),
            Ctrl::Gone => Ok(()),
        };
    }

    fn upgrade(&mut self, cfg: &Arc<ServerConfig>) {
        if let Ctrl::Plain(tcp) = std::mem::replace(self, Ctrl::Gone) {
            *self = Ctrl::Tls(Box::new(StreamOwned::new(ServerConnection::new(cfg.clone()).unwrap(), tcp)));
        }
    }
}

fn start(cfg: Config) -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let state = Arc::new(Mutex::new(State { refuse_stor_without_dir: cfg.refuse_without_dir, ..Default::default() }));
    let st = state.clone();
    let cfg = Arc::new(cfg);
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(conn) = conn else { break };
            st.lock().unwrap().connections += 1;
            let (st, cfg) = (st.clone(), cfg.clone());
            std::thread::spawn(move || serve(conn, st, cfg));
        }
    });
    Fake { port, state }
}

fn serve(conn: TcpStream, st: Arc<Mutex<State>>, cfg: Arc<Config>) {
    let mut ctrl = Ctrl::Plain(conn);
    if cfg.implicit {
        ctrl.upgrade(cfg.tls.as_ref().unwrap());
    }
    ctrl.reply("220 fake ready");
    let mut pasv: Option<TcpListener> = None;
    let mut active: Option<SocketAddr> = None;
    let mut user_ok = false;
    let mut prot_p = false;
    let mut rename_from: Option<String> = None;
    while let Some(line) = ctrl.read_line() {
        let (cmd, arg) = line.split_once(' ').unwrap_or((line.as_str(), ""));
        let cmd = cmd.to_ascii_uppercase();
        // Never keep the password in the command log.
        st.lock().unwrap().commands.push(if cmd == "PASS" { "PASS ***".into() } else { line.clone() });
        match cmd.as_str() {
            "AUTH" if cfg.tls.is_some() => {
                ctrl.reply("234 go ahead");
                ctrl.upgrade(cfg.tls.as_ref().unwrap());
            }
            "PBSZ" => ctrl.reply("200 pbsz ok"),
            "PROT" => {
                prot_p = arg == "P";
                ctrl.reply("200 prot ok");
            }
            "USER" => {
                user_ok = arg == USER;
                ctrl.reply("331 password please");
            }
            "PASS" => ctrl.reply(if user_ok && arg == PASSWORD { "230 logged in" } else { "530 login incorrect" }),
            "TYPE" => {
                st.lock().unwrap().binary = arg == "I";
                ctrl.reply("200 type set");
            }
            "EPSV" if cfg.epsv => {
                let l = TcpListener::bind("127.0.0.1:0").unwrap();
                let p = l.local_addr().unwrap().port();
                pasv = Some(l);
                ctrl.reply(&format!("229 Entering Extended Passive Mode (|||{p}|)"));
            }
            "PASV" => {
                let l = TcpListener::bind("127.0.0.1:0").unwrap();
                let p = l.local_addr().unwrap().port();
                pasv = Some(l);
                let ip = cfg.pasv_ip.unwrap_or("127.0.0.1").replace('.', ",");
                ctrl.reply(&format!("227 Entering Passive Mode ({ip},{},{})", p / 256, p % 256));
            }
            "PORT" => {
                let n: Vec<u16> = arg.split(',').filter_map(|x| x.parse().ok()).collect();
                active = Some(SocketAddr::from(([n[0] as u8, n[1] as u8, n[2] as u8, n[3] as u8], n[4] * 256 + n[5])));
                ctrl.reply("200 port ok");
            }
            "MKD" => {
                if st.lock().unwrap().dirs.insert(key(arg)) {
                    ctrl.reply("257 created");
                } else {
                    ctrl.reply("550 already exists");
                }
            }
            "CWD" => ctrl.reply("250 ok"),
            "NOOP" => ctrl.reply("200 ok"),
            "MLSD" if !cfg.mlsd => ctrl.reply("502 not implemented"),
            "MLSD" | "LIST" => {
                let dir = key(arg);
                let lines = {
                    let s = st.lock().unwrap();
                    (dir.is_empty() || s.dirs.contains(&dir)).then(|| listing(&s, &dir, cmd == "MLSD"))
                };
                let Some(lines) = lines else {
                    ctrl.reply("550 no such directory");
                    continue;
                };
                ctrl.reply("150 listing");
                match open_data(&mut pasv, &mut active) {
                    Some(data) => {
                        send_data(&cfg, prot_p, data, lines.as_bytes());
                        ctrl.reply("226 done");
                    }
                    None => ctrl.reply("425 no data connection"),
                }
            }
            "RETR" => {
                let Some(body) = st.lock().unwrap().files.get(&key(arg)).cloned() else {
                    ctrl.reply("550 no such file");
                    continue;
                };
                ctrl.reply("150 sending");
                match open_data(&mut pasv, &mut active) {
                    Some(data) => {
                        send_data(&cfg, prot_p, data, &body);
                        ctrl.reply("226 done");
                    }
                    None => ctrl.reply("425 no data connection"),
                }
            }
            "DELE" => {
                let removed = st.lock().unwrap().files.remove(&key(arg)).is_some();
                ctrl.reply(if removed { "250 deleted" } else { "550 no such file" });
            }
            "RMD" => {
                let dir = key(arg);
                let reply = {
                    let mut s = st.lock().unwrap();
                    let inside = format!("{dir}/");
                    let empty = !s.files.keys().chain(s.dirs.iter()).any(|k| k.starts_with(&inside));
                    if !s.dirs.contains(&dir) {
                        "550 no such directory"
                    } else if !empty {
                        "550 directory not empty"
                    } else {
                        s.dirs.remove(&dir);
                        "250 removed"
                    }
                };
                ctrl.reply(reply);
            }
            "RNFR" => {
                let from = key(arg);
                let exists = {
                    let s = st.lock().unwrap();
                    s.files.contains_key(&from) || s.dirs.contains(&from)
                };
                if exists {
                    rename_from = Some(from);
                    ctrl.reply("350 ready");
                } else {
                    ctrl.reply("550 no such file");
                }
            }
            "RNTO" => {
                let Some(from) = rename_from.take() else {
                    ctrl.reply("503 RNFR first");
                    continue;
                };
                let to = key(arg);
                {
                    let mut s = st.lock().unwrap();
                    let inside = format!("{from}/");
                    let moved = |k: &String| if *k == from { Some(to.clone()) } else { k.strip_prefix(&inside).map(|rest| format!("{to}/{rest}")) };
                    s.files = std::mem::take(&mut s.files).into_iter().map(|(k, v)| (moved(&k).unwrap_or(k), v)).collect();
                    s.dirs = std::mem::take(&mut s.dirs).into_iter().map(|k| moved(&k).unwrap_or(k)).collect();
                }
                ctrl.reply("250 renamed");
            }
            "STOR" => {
                let arg = &key(arg);
                let dir = arg.rsplit_once('/').map(|(d, _)| d.to_string());
                let missing = {
                    let s = st.lock().unwrap();
                    s.refuse_stor_without_dir && dir.as_ref().is_some_and(|d| !s.dirs.contains(d))
                };
                if missing {
                    ctrl.reply("550 no such directory");
                    continue;
                }
                ctrl.reply("150 go ahead");
                if cfg.no_data {
                    continue;
                }
                let data = if let Some(l) = pasv.take() {
                    l.accept().ok().map(|(s, _)| s)
                } else {
                    active.take().and_then(|a| TcpStream::connect(a).ok())
                };
                let Some(data) = data else {
                    ctrl.reply("425 no data connection");
                    continue;
                };
                let delay = st.lock().unwrap().read_delay_ms;
                std::thread::sleep(std::time::Duration::from_millis(delay));
                let mut body = Vec::new();
                match (&cfg.tls, prot_p) {
                    (Some(tls), true) => {
                        let mut s = StreamOwned::new(ServerConnection::new(tls.clone()).unwrap(), data);
                        let _ = s.read_to_end(&mut body);
                    }
                    _ => {
                        let mut d = data;
                        let _ = d.read_to_end(&mut body);
                    }
                }
                st.lock().unwrap().files.insert(arg.to_string(), body);
                ctrl.reply("226 stored");
            }
            "QUIT" => {
                ctrl.reply("221 bye");
                return;
            }
            _ => ctrl.reply("502 not implemented"),
        }
    }
}

/// A path as the fake keeps it: without the leading `/` of an absolute path.
fn key(path: &str) -> String {
    path.trim_start_matches('/').trim_end_matches('/').to_string()
}

fn parent_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(p, _)| p)
}

/// The folder's `MLSD` lines (with its own `cdir` entry first) or Unix `LIST` lines (with `total`, `.` and `..`).
fn listing(s: &State, dir: &str, mlsd: bool) -> String {
    let mut out = String::new();
    if mlsd {
        out.push_str(&format!("type=cdir;modify=20260101000000; /{dir}\r\n"));
    } else {
        out.push_str("total 2\r\ndrwxr-xr-x 2 owner group 0 Jan 01 2026 .\r\ndrwxr-xr-x 2 owner group 0 Jan 01 2026 ..\r\n");
    }
    for d in s.dirs.iter().filter(|d| parent_of(d) == dir) {
        let name = d.rsplit('/').next().unwrap();
        out.push_str(&if mlsd { format!("type=dir;modify=20260102030405; {name}\r\n") } else { format!("drwxr-xr-x 2 owner group 0 Jan 02 2026 {name}\r\n") });
    }
    for (f, body) in s.files.iter().filter(|(f, _)| parent_of(f) == dir) {
        let name = f.rsplit('/').next().unwrap();
        let n = body.len();
        out.push_str(&if mlsd { format!("type=file;size={n};modify=20260102030405; {name}\r\n") } else { format!("-rw-r--r-- 1 owner group {n} Jan 02 2026 {name}\r\n") });
    }
    out
}

fn open_data(pasv: &mut Option<TcpListener>, active: &mut Option<SocketAddr>) -> Option<TcpStream> {
    if let Some(l) = pasv.take() { l.accept().ok().map(|(s, _)| s) } else { active.take().and_then(|a| TcpStream::connect(a).ok()) }
}

/// Sends `bytes` on the data connection (in TLS after `PROT P`) and closes it.
fn send_data(cfg: &Config, prot_p: bool, data: TcpStream, bytes: &[u8]) {
    match (&cfg.tls, prot_p) {
        (Some(tls), true) => {
            let mut s = StreamOwned::new(ServerConnection::new(tls.clone()).unwrap(), data);
            let _ = s.write_all(bytes);
            s.conn.send_close_notify();
            let _ = s.flush();
        }
        _ => {
            let mut d = data;
            let _ = d.write_all(bytes);
        }
    }
}

fn account(port: u16) -> FtpAccount {
    FtpAccount {
        name: Some("Fake".into()),
        host: Some("127.0.0.1".into()),
        port: port as i32,
        username: Some(USER.into()),
        password: Some(PASSWORD.into()),
        sub_folder_path: Some("shots/sub".into()),
        http_home_path: Some("files.example.com".into()),
        ..Default::default()
    }
}

fn ftps(port: u16, cert: Option<&str>, implicit: bool) -> FtpAccount {
    FtpAccount {
        protocol: FtpProtocol::FTPS,
        ftps_encryption: if implicit { FtpsEncryption::Implicit } else { FtpsEncryption::Explicit },
        ftps_certificate_location: cert.map(str::to_string),
        ..account(port)
    }
}

fn opts() -> TransferOptions {
    TransferOptions { timeout: std::time::Duration::from_secs(5), ..Default::default() }
}

fn plain() -> Config {
    Config { epsv: false, ..Default::default() }
}

#[test]
fn uploads_binary_bytes_untouched_creates_directories_and_builds_the_url() {
    let fake = start(Config { refuse_without_dir: true, ..plain() });
    let mut data: Vec<u8> = (0..=255u8).cycle().take(100_000).collect();
    data.extend_from_slice(b"\n\n"); // an LF that ASCII mode would turn into CRLF
    let result = upload(&Job::default(), &account(fake.port), &opts(), &UploadData::from(&data[..]), "a b.png");
    assert!(result.is_success, "{:?}", result.errors);
    assert_eq!(result.url, "http://files.example.com/shots/sub/a%20b.png");
    let s = fake.state.lock().unwrap();
    assert!(s.binary, "TYPE I must be sent");
    assert_eq!(s.files.get("shots/sub/a b.png"), Some(&data));
    assert!(s.dirs.contains("shots") && s.dirs.contains("shots/sub"), "{:?}", s.dirs);
    assert!(s.commands.iter().all(|c| !c.contains(PASSWORD)));
}

#[test]
fn active_mode_uploads_through_port() {
    let fake = start(plain());
    let mut a = account(fake.port);
    a.is_active = true;
    let result = upload(&Job::default(), &a, &opts(), &UploadData::from(b"hello"), "x.txt");
    assert!(result.is_success, "{:?}", result.errors);
    let s = fake.state.lock().unwrap();
    assert!(s.commands.iter().any(|c| c.starts_with("PORT ")));
    assert_eq!(s.files.get("shots/sub/x.txt").map(Vec::as_slice), Some(&b"hello"[..]));
}

#[test]
fn a_wrong_password_fails_without_showing_it() {
    let fake = start(plain());
    let mut a = account(fake.port);
    a.password = Some("wrong-password-xyz".into());
    let result = upload(&Job::default(), &a, &opts(), &UploadData::from(b"x"), "x.txt");
    assert!(!result.is_success && result.url.is_empty());
    let text = result.errors_text();
    assert!(text.contains("530"), "{text}");
    assert!(!text.contains("wrong-password-xyz"), "{text}");
    let t = test_connection(&Job::default(), &a, &opts());
    assert!(!t.ok && !t.message.contains("wrong-password-xyz"), "{}", t.message);
}

#[test]
fn test_connection_logs_in_and_changes_nothing() {
    let fake = start(plain());
    let t = test_connection(&Job::default(), &account(fake.port), &opts());
    assert!(t.ok, "{}", t.message);
    let s = fake.state.lock().unwrap();
    assert!(s.files.is_empty() && s.dirs.is_empty());
}

#[test]
fn a_closed_port_is_an_error_not_a_hang() {
    // Bound but not listening, and kept until the end, so no other test can take the port meanwhile (#824).
    let reserved = tokio::net::TcpSocket::new_v4().unwrap();
    reserved.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let port = reserved.local_addr().unwrap().port();
    let t = test_connection(&Job::default(), &account(port), &opts());
    assert!(!t.ok);
    drop(reserved);
}

#[test]
fn a_passive_reply_that_names_another_host_is_ignored() {
    // A hostile server (or a man in the middle) answers PASV with an address on someone else's network: the data
    // connection must still go to the control host, using only the port.
    let fake = start(Config { pasv_ip: Some("10.255.255.1"), epsv: false, ..Default::default() });
    let r = upload(&Job::default(), &account(fake.port), &opts(), &UploadData::from(b"data"), "p.txt");
    assert!(r.is_success, "{:?}", r.errors);
    assert_eq!(fake.state.lock().unwrap().files.get("shots/sub/p.txt").map(Vec::as_slice), Some(&b"data"[..]));
    // And with a loopback name that is not the control host's address.
    let fake = start(Config { pasv_ip: Some("127.0.0.2"), epsv: false, ..Default::default() });
    let r = upload(&Job::default(), &account(fake.port), &opts(), &UploadData::from(b"data"), "p.txt");
    assert!(r.is_success, "{:?}", r.errors);
}

#[test]
fn extended_passive_is_tried_first_and_passive_is_the_fallback() {
    let with = start(Config { epsv: true, ..Default::default() });
    assert!(upload(&Job::default(), &account(with.port), &opts(), &UploadData::from(b"a"), "a.txt").is_success);
    let s = with.state.lock().unwrap();
    assert!(s.commands.iter().any(|c| c == "EPSV") && !s.commands.iter().any(|c| c == "PASV"), "{:?}", s.commands);
    // Asked for before any name is sent; this server does not know it and still gets the file.
    let sent = |c: &str| s.commands.iter().position(|x| x.starts_with(c)).unwrap();
    assert!(sent("PASS") < sent("OPTS UTF8 ON") && sent("OPTS UTF8 ON") < sent("STOR"), "{:?}", s.commands);
    drop(s);
    let without = start(plain());
    assert!(upload(&Job::default(), &account(without.port), &opts(), &UploadData::from(b"a"), "a.txt").is_success);
    let s = without.state.lock().unwrap();
    assert!(s.commands.iter().any(|c| c == "EPSV") && s.commands.iter().any(|c| c == "PASV"), "{:?}", s.commands);
}

fn cancel_after_200ms(job: &Job) {
    let cancel = job.cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(200));
        cancel.store(true, Ordering::SeqCst);
    });
}

#[test]
fn progress_reaches_the_length_and_cancelling_stops_the_upload() {
    let fake = start(plain());
    let data = vec![7u8; 400_000];
    let last = Arc::new(AtomicU64::new(0));
    let l = last.clone();
    let job = Job { progress: Some(Arc::new(move |p| l.store(p.position, Ordering::SeqCst))), ..Default::default() };
    let r = upload(&job, &account(fake.port), &opts(), &UploadData::from(&data[..]), "p.bin");
    assert!(r.is_success);
    assert_eq!(last.load(Ordering::SeqCst), data.len() as u64);

    // A server that is slow to read: the upload blocks on a full socket until the user cancels.
    fake.state.lock().unwrap().read_delay_ms = 1500;
    let job = Job::default();
    cancel_after_200ms(&job);
    let started = std::time::Instant::now();
    let r = upload(&job, &account(fake.port), &opts(), &UploadData::from(vec![1u8; 64_000_000]), "c.bin");
    assert!(!r.is_success && r.url.is_empty() && r.errors.is_empty(), "{:?}", r.errors);
    assert!(started.elapsed() < std::time::Duration::from_secs(4), "cancel took {:?}", started.elapsed());
}

#[test]
fn cancelling_an_active_mode_upload_stops_it() {
    let fake = start(plain());
    fake.state.lock().unwrap().read_delay_ms = 1500;
    let mut a = account(fake.port);
    a.is_active = true;
    let job = Job::default();
    cancel_after_200ms(&job);
    let started = std::time::Instant::now();
    let r = upload(&job, &a, &opts(), &UploadData::from(vec![1u8; 64_000_000]), "c.bin");
    assert!(!r.is_success && r.url.is_empty() && r.errors.is_empty(), "{:?}", r.errors);
    assert!(started.elapsed() < std::time::Duration::from_secs(4), "cancel took {:?}", started.elapsed());
}

#[test]
fn an_active_server_that_never_connects_ends_within_the_accept_timeout_and_a_cancel_is_not_an_error() {
    let fake = start(Config { no_data: true, ..plain() });
    let mut a = account(fake.port);
    a.is_active = true;
    let quick = TransferOptions { timeout: std::time::Duration::from_secs(5), active_accept_timeout: std::time::Duration::from_secs(1), ..Default::default() };
    let started = std::time::Instant::now();
    let r = upload(&Job::default(), &a, &quick, &UploadData::from(b"x"), "x.txt");
    assert!(!r.is_success && !r.errors.is_empty());
    assert!(started.elapsed() < std::time::Duration::from_secs(4), "took {:?}", started.elapsed());
    // A cancel during the wait ends it when the wait does (at most the accept timeout), without an error.
    let job = Job::default();
    cancel_after_200ms(&job);
    let started = std::time::Instant::now();
    let r = upload(&job, &a, &quick, &UploadData::from(b"x"), "x.txt");
    assert!(!r.is_success && r.errors.is_empty(), "{:?}", r.errors);
    assert!(started.elapsed() < std::time::Duration::from_secs(4), "took {:?}", started.elapsed());
    // The default bound is 10 seconds.
    assert_eq!(TransferOptions::default().active_accept_timeout, std::time::Duration::from_secs(10));
}

#[test]
fn explicit_ftps_asks_for_tls_then_a_protected_channel_and_trusts_the_pinned_certificate() {
    let (tls, cert) = tls_material("explicit");
    let fake = start(Config { tls: Some(tls), ..plain() });
    let data: Vec<u8> = (0..=255u8).cycle().take(50_000).collect();
    let r = upload(&Job::default(), &ftps(fake.port, Some(&cert), false), &opts(), &UploadData::from(&data[..]), "t.bin");
    assert!(r.is_success, "{:?}", r.errors);
    let s = fake.state.lock().unwrap();
    let pos = |c: &str| s.commands.iter().position(|x| x == c || x.starts_with(&format!("{c} "))).unwrap_or(usize::MAX);
    assert!(pos("AUTH") < pos("USER") && pos("PBSZ") < pos("PROT") && pos("PROT") < pos("STOR"), "{:?}", s.commands);
    assert!(s.commands.contains(&"PROT P".to_string()) && s.commands.contains(&"PBSZ 0".to_string()));
    assert_eq!(s.files.get("shots/sub/t.bin"), Some(&data));
}

#[test]
fn implicit_ftps_sends_pbsz_and_prot_p_itself_and_has_no_auth_tls() {
    let (tls, cert) = tls_material("implicit");
    let fake = start(Config { tls: Some(tls), implicit: true, ..plain() });
    let r = upload(&Job::default(), &ftps(fake.port, Some(&cert), true), &opts(), &UploadData::from(b"hello implicit"), "i.txt");
    assert!(r.is_success, "{:?}", r.errors);
    let s = fake.state.lock().unwrap();
    assert!(!s.commands.iter().any(|c| c.starts_with("AUTH")), "{:?}", s.commands);
    let pos = |c: &str| s.commands.iter().position(|x| x == c).unwrap_or(usize::MAX);
    assert!(pos("PBSZ 0") < pos("PROT P") && pos("PROT P") < s.commands.iter().position(|x| x.starts_with("STOR")).unwrap());
    assert_eq!(s.files.get("shots/sub/i.txt").map(Vec::as_slice), Some(&b"hello implicit"[..]));
}

#[test]
fn a_certificate_nobody_vouches_for_is_refused_unless_pinned_or_the_account_accepts_it() {
    let (tls, cert) = tls_material("refuse");
    let fake = start(Config { tls: Some(tls), ..plain() });
    // No pin: the web roots do not know it.
    let r = upload(&Job::default(), &ftps(fake.port, None, false), &opts(), &UploadData::from(b"x"), "x.txt");
    assert!(!r.is_success && r.errors_text().contains("TLS error"), "{:?}", r.errors);
    assert!(r.errors_text().contains("certificate"), "the message says what to do: {:?}", r.errors);
    assert!(fake.state.lock().unwrap().files.is_empty());
    // Pinned: accepted.
    assert!(upload(&Job::default(), &ftps(fake.port, Some(&cert), false), &opts(), &UploadData::from(b"x"), "x.txt").is_success);
    // Accepting any certificate is an explicit account setting.
    let mut a = ftps(fake.port, None, false);
    a.ftps_accept_invalid_certificate = true;
    assert!(upload(&Job::default(), &a, &opts(), &UploadData::from(b"y"), "y.txt").is_success);
    // Another certificate than the pinned one is refused.
    let (_, other) = tls_material("other");
    assert!(!upload(&Job::default(), &ftps(fake.port, Some(&other), false), &opts(), &UploadData::from(b"z"), "z.txt").is_success);
}

#[test]
fn an_implicit_server_that_never_answers_ends_with_a_timeout_and_a_cancel_ends_it_sooner() {
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = silent.local_addr().unwrap().port();
    let held = std::thread::spawn(move || {
        let mut keep = Vec::new();
        while let Ok((s, _)) = silent.accept() {
            keep.push(s); // accept and say nothing
        }
    });
    let a = ftps(port, None, true);
    let quick = TransferOptions { timeout: std::time::Duration::from_secs(1), ..Default::default() };
    let started = std::time::Instant::now();
    let t = test_connection(&Job::default(), &a, &quick);
    assert!(!t.ok, "{}", t.message);
    assert!(started.elapsed() < std::time::Duration::from_secs(4), "took {:?}", started.elapsed());
    let job = Job::default();
    cancel_after_200ms(&job);
    let started = std::time::Instant::now();
    let r = upload(&job, &a, &TransferOptions { timeout: std::time::Duration::from_secs(20), ..Default::default() }, &UploadData::from(b"x"), "x.txt");
    assert!(!r.is_success && started.elapsed() < std::time::Duration::from_secs(4), "{:?} {:?}", r.errors, started.elapsed());
    drop(held);
}

#[test]
fn a_password_that_windows_encrypted_is_never_sent() {
    let fake = start(plain());
    let mut a = account(fake.port);
    a.password = Some("$DPAPIEncrypted$AQAAANCMnd8BFdERjHoAwE".into());
    let r = upload(&Job::default(), &a, &opts(), &UploadData::from(b"x"), "x.txt");
    assert!(!r.is_success);
    assert!(r.errors_text().contains("Enter the password again"), "{}", r.errors_text());
    assert!(!r.errors_text().contains("AQAAANCMnd8"), "{}", r.errors_text());
    assert!(fake.state.lock().unwrap().commands.is_empty(), "nothing is sent to the server");
}

#[test]
fn an_empty_user_name_logs_in_as_anonymous() {
    let fake = start(plain());
    let mut a = account(fake.port);
    a.username = None;
    a.password = None;
    let t = test_connection(&Job::default(), &a, &opts());
    assert!(!t.ok, "the fake server only knows one user");
    assert!(fake.state.lock().unwrap().commands.iter().any(|c| c == "USER anonymous"));
}

#[test]
fn a_host_with_a_space_is_refused() {
    let mut a = account(21);
    a.host = Some("example.com evil.example".into());
    let t = test_connection(&Job::default(), &a, &opts());
    assert!(!t.ok && t.message.contains("spaces"), "{}", t.message);
}

#[test]
fn the_account_round_trips_the_csharp_fields_and_keeps_unknown_ones() {
    let legacy = json!({
        "Name": "Home", "Protocol": "FTPS", "Host": "ftp.example.com", "Port": 990, "Username": "u", "Password": null,
        "IsActive": true, "SubFolderPath": "%y/%mo", "BrowserProtocol": "https", "HttpHomePath": "cdn.example.com",
        "HttpHomePathAutoAddSubFolderPath": false, "HttpHomePathNoExtension": true,
        "FTPAddress": "ftps://ftp.example.com:990", "PreviewFtpPath": "ftps://x", "PreviewHttpPath": "https://x",
        "FTPSEncryption": "Implicit", "FTPSCertificateLocation": "", "Keypath": null, "Passphrase": null,
        "FutureField": {"a": 1}
    });
    let a: FtpAccount = serde_json::from_value(legacy.clone()).unwrap();
    assert_eq!(a.protocol, FtpProtocol::FTPS);
    let back: Value = serde_json::to_value(&a).unwrap();
    assert_eq!(back, legacy);
    // The new option is written only when on.
    assert!(back.get("FTPSAcceptInvalidCertificate").is_none());
}

#[test]
fn passwords_and_passphrases_in_a_list_of_accounts_are_sealed_and_come_back_in_place() {
    use sharex_uploaders::instance_secrets::{extract_instance_secrets, has_inline_secrets, seal_instance};
    use sharex_uploaders::instances::DestinationInstance;
    use sharex_uploaders::oauth::secrets::MemorySecretStore;
    // The real shape: `FTPAccountList` is an array of accounts.
    let settings = json!({
        "FTPAccountList": [
            {"Name": "a", "Host": "h1", "Password": "pw-one-1111", "Passphrase": "pp-one-1111", "Keypath": "/k"},
            {"Name": "b", "Host": "h2", "Password": "pw-two-2222", "Passphrase": null}
        ],
        "FTPSelectedFile": 1
    });
    assert!(has_inline_secrets(&settings));
    let mut copy = settings.clone();
    let secrets = extract_instance_secrets(&mut copy);
    assert_eq!(secrets.get("FTPAccountList.0.Password").map(String::as_str), Some("pw-one-1111"));
    assert_eq!(secrets.get("FTPAccountList.0.Passphrase").map(String::as_str), Some("pp-one-1111"));
    assert_eq!(secrets.get("FTPAccountList.1.Password").map(String::as_str), Some("pw-two-2222"));
    assert_eq!(secrets.len(), 3);
    let text = copy.to_string();
    assert!(!text.contains("pw-one") && !text.contains("pp-one") && !text.contains("pw-two"), "{text}");
    assert!(!has_inline_secrets(&copy));

    // Sealed into a store: nothing inline, and the instance applied for an upload has the passwords back in place.
    let store = MemorySecretStore::new();
    let mut inst = DestinationInstance { id: "i1".into(), name: "FTP".into(), uploader: "AccountListTest".into(), settings, accepts: Vec::new(), secret_ref: None };
    seal_instance(&store, &mut inst, None).unwrap();
    assert!(!inst.settings.to_string().contains("pw-one") && !inst.settings.to_string().contains("pw-two") && !inst.settings.to_string().contains("pp-one"));
    assert!(inst.secret_ref.is_some());
    let (cfg, _) = sharex_uploaders::instances::try_apply_instance_to_config_with_secrets(&Default::default(), &inst, Some(&store)).unwrap();
    let list: Vec<FtpAccount> = serde_json::from_value(cfg.other.get("FTPAccountList").cloned().unwrap_or_else(|| serde_json::to_value(&cfg.ftp_account_list).unwrap())).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].password.as_deref(), Some("pw-one-1111"));
    assert_eq!(list[0].passphrase.as_deref(), Some("pp-one-1111"));
    assert_eq!(list[1].password.as_deref(), Some("pw-two-2222"));
}

/// The list sealing is uploader independent: these use a flat-merge uploader that keeps the whole `FTPAccountList`
/// (an `FTP` instance holds exactly one account and never the legacy list, see the `routing` tests).
mod identity {
    use super::*;
    use sharex_uploaders::instance_secrets::{seal_instance, SEALED_MARKER};
    use sharex_uploaders::instances::{try_apply_instance_to_config_with_secrets, DestinationInstance};
    use sharex_uploaders::oauth::secrets::{MemorySecretStore, SecretStore};

    fn instance(settings: Value) -> DestinationInstance {
        DestinationInstance { id: "i1".into(), name: "FTP".into(), uploader: "AccountListTest".into(), settings, accepts: Vec::new(), secret_ref: None }
    }

    fn accounts(a_host: &str) -> Value {
        json!({"FTPAccountList": [
            {"Name": "A", "Protocol": "FTP", "Host": a_host, "Port": 21, "Username": "ua", "Password": "pa-secret-A1"},
            {"Name": "B", "Protocol": "FTP", "Host": "hb", "Port": 21, "Username": "ub", "Password": "pb-secret-B2"}
        ]})
    }

    /// The passwords each account has when the instance is applied for an upload.
    fn applied(store: &MemorySecretStore, inst: &DestinationInstance) -> Vec<(String, Option<String>)> {
        let (cfg, _) = try_apply_instance_to_config_with_secrets(&Default::default(), inst, Some(store)).unwrap();
        cfg.ftp_account_list.iter().map(|a| (a.host().to_string(), a.password.clone().filter(|p| !p.is_empty() && p != SEALED_MARKER))).collect()
    }

    fn sealed() -> (MemorySecretStore, DestinationInstance) {
        let store = MemorySecretStore::new();
        let mut inst = instance(accounts("ha"));
        seal_instance(&store, &mut inst, None).unwrap();
        (store, inst)
    }

    #[test]
    fn an_unchanged_list_gets_its_passwords_back() {
        let (store, mut inst) = sealed();
        assert_eq!(inst.settings["FTPAccountList"][0]["Password"], SEALED_MARKER);
        seal_instance(&store, &mut inst, None).unwrap(); // saved again with the markers
        let got = applied(&store, &inst);
        assert_eq!(got, vec![("ha".into(), Some("pa-secret-A1".into())), ("hb".into(), Some("pb-secret-B2".into()))]);
    }

    #[test]
    fn deleting_the_first_account_never_gives_its_password_to_the_next_one() {
        let (store, mut inst) = sealed();
        inst.settings["FTPAccountList"].as_array_mut().unwrap().remove(0);
        seal_instance(&store, &mut inst, None).unwrap();
        let got = applied(&store, &inst);
        assert_eq!(got, vec![("hb".into(), None)], "B has no password: A's must not follow the index");
        let raw = store.get(inst.secret_ref.as_deref().unwrap()).unwrap().unwrap_or_default();
        assert!(!raw.contains("pa-secret-A1") && !raw.contains("pb-secret-B2"), "dropped from the store: {raw}");
    }

    #[test]
    fn reordering_the_list_clears_the_passwords_instead_of_swapping_them() {
        let (store, mut inst) = sealed();
        inst.settings["FTPAccountList"].as_array_mut().unwrap().reverse();
        seal_instance(&store, &mut inst, None).unwrap();
        let got = applied(&store, &inst);
        assert_eq!(got, vec![("hb".into(), None), ("ha".into(), None)]);
    }

    #[test]
    fn editing_the_host_of_an_account_clears_its_password_only() {
        let (store, mut inst) = sealed();
        inst.settings["FTPAccountList"][0]["Host"] = json!("evil.example");
        seal_instance(&store, &mut inst, None).unwrap();
        let got = applied(&store, &inst);
        assert_eq!(got, vec![("evil.example".into(), None), ("hb".into(), Some("pb-secret-B2".into()))]);
        // Retyping a password for the edited account stores it for its new identity.
        inst.settings["FTPAccountList"][0]["Password"] = json!("new-pass-9999");
        seal_instance(&store, &mut inst, None).unwrap();
        assert_eq!(applied(&store, &inst)[0].1.as_deref(), Some("new-pass-9999"));
    }

    #[test]
    fn a_store_entry_without_a_fingerprint_is_not_used() {
        let (store, inst) = sealed();
        let key = inst.secret_ref.clone().unwrap();
        // The shape an older store had: index-keyed secrets and no `#id` entries.
        store.set(&key, r#"{"FTPAccountList.0.Password":"old-pass-1","FTPAccountList.1.Password":"old-pass-2"}"#).unwrap();
        assert_eq!(applied(&store, &inst), vec![("ha".into(), None), ("hb".into(), None)]);
    }

    #[test]
    fn a_stored_secret_of_a_list_the_settings_no_longer_have_does_not_make_an_object() {
        let (store, mut inst) = sealed();
        inst.settings = json!({});
        let (cfg, _) = try_apply_instance_to_config_with_secrets(&Default::default(), &inst, Some(&store)).unwrap();
        assert!(cfg.ftp_account_list.is_empty());
        assert!(cfg.other.get("FTPAccountList").is_none());
    }

    #[test]
    fn a_list_of_other_things_is_fingerprinted_by_its_plain_settings() {
        let store = MemorySecretStore::new();
        let mut inst = instance(json!({"Items": [{"Name": "x", "Url": "u1", "APIKey": "key-aaaa-1111"}, {"Name": "y", "Url": "u2", "APIKey": "key-bbbb-2222"}]}));
        inst.uploader = "Imaginary".into();
        seal_instance(&store, &mut inst, None).unwrap();
        let text = inst.settings.to_string();
        assert!(!text.contains("key-aaaa") && !text.contains("key-bbbb"));
        inst.settings["Items"][0]["Url"] = json!("u9");
        inst.settings["Items"].as_array_mut().unwrap().swap(0, 1);
        seal_instance(&store, &mut inst, None).unwrap();
        let raw = store.get(inst.secret_ref.as_deref().unwrap()).unwrap().unwrap_or_default();
        assert!(!raw.contains("key-aaaa") && !raw.contains("key-bbbb"), "an element that is not the one stored is dropped: {raw}");
    }
}

/// UP-17 part 2: FTP as a destination (account by data type, instances, migration, hotkey override).
mod routing {
    use super::*;
    use sharex_core::settings::{ApplicationConfig, HotkeySettings, HotkeysConfig};
    use sharex_uploaders::config::UploadersConfig;
    use sharex_uploaders::instances::{migrate_from_legacy_with_secrets, DestinationInstance, FileTypeRef, PremadeFileType};
    use sharex_uploaders::oauth::secrets::{MemorySecretStore, SecretStore};
    use sharex_uploaders::remote::{instance_account, instance_settings};
    use sharex_uploaders::routes::{upload_with_routes_for_task_with_secrets, FileTypeRouteTable};
    use sharex_uploaders::{upload_with_filters, DataKind, Destinations, NoInteraction};

    fn interaction() -> Arc<dyn sharex_uploaders::Interaction> {
        Arc::new(NoInteraction)
    }

    fn dests(image: &str, file: &str) -> Destinations {
        Destinations {
            image: if image == "FTP" { "FileUploader".into() } else { image.into() },
            image_file: image.into(),
            text: "FileUploader".into(),
            text_file: "FTP".into(),
            file: file.into(),
            url_shortener: "Isgd".into(),
        }
    }

    fn named(name: &str, port: u16, home: &str) -> FtpAccount {
        FtpAccount { name: Some(name.into()), http_home_path: Some(home.into()), ..account(port) }
    }

    #[test]
    fn the_legacy_path_picks_the_account_by_the_data_type() {
        let (images, files, texts) = (start(plain()), start(plain()), start(plain()));
        let config = UploadersConfig {
            ftp_account_list: vec![named("img", images.port, "i.example.com"), named("file", files.port, "f.example.com"), named("txt", texts.port, "t.example.com")],
            ftp_selected_image: 0,
            ftp_selected_file: 1,
            ftp_selected_text: 2,
            ..Default::default()
        };
        let d = dests("FTP", "FTP");
        let data: Arc<[u8]> = Arc::from(b"hello".to_vec());
        for (kind, name, home) in [(DataKind::Image, "a.png", "i.example.com"), (DataKind::File, "a.zip", "f.example.com"), (DataKind::Text, "a.txt", "t.example.com")] {
            let r = upload_with_filters(&Job::default(), &config, &d, &[], kind, UploadData::from(data.clone()), name, &interaction());
            assert!(r.is_success, "{kind:?}: {:?}", r.errors);
            assert!(r.url.contains(home), "{kind:?}: {}", r.url);
        }
        assert!(images.state.lock().unwrap().files.keys().any(|k| k.ends_with("a.png")));
        assert!(files.state.lock().unwrap().files.keys().any(|k| k.ends_with("a.zip")));
        assert!(texts.state.lock().unwrap().files.keys().any(|k| k.ends_with("a.txt")));
        assert!(images.state.lock().unwrap().files.len() == 1 && files.state.lock().unwrap().files.len() == 1);
    }

    #[test]
    fn a_missing_account_is_a_configuration_error_without_a_connection() {
        let d = dests("FTP", "FTP");
        let r = upload_with_filters(&Job::default(), &UploadersConfig::default(), &d, &[], DataKind::File, UploadData::from(b"x".to_vec()), "a.bin", &interaction());
        assert!(!r.is_success && !r.errors.is_empty());
    }

    #[test]
    fn an_instance_uploads_with_its_own_account_and_its_sealed_password() {
        let fake = start(plain());
        let store = MemorySecretStore::new();
        let mut inst = DestinationInstance {
            id: "i-ftp".into(),
            name: "My FTP".into(),
            uploader: "FTP".into(),
            settings: instance_settings(&account(fake.port)),
            accepts: PremadeFileType::ALL.to_vec(),
            secret_ref: None,
        };
        sharex_uploaders::instance_secrets::seal_instance(&store, &mut inst, None).unwrap();
        assert!(!inst.settings.to_string().contains(PASSWORD), "the password must not stay in the instance");
        let mut table = FileTypeRouteTable::default();
        table.instances.push(inst);
        table.routes.push(sharex_uploaders::instances::DestinationRoute { file_type: FileTypeRef::Premade(PremadeFileType::OtherFiles), instance_id: "i-ftp".into() });
        // The legacy settings have another account; it must not show through.
        let legacy = UploadersConfig { ftp_account_list: vec![named("other", 1, "x")], ftp_selected_file: 0, ..Default::default() };
        let r = upload_with_routes_for_task_with_secrets(
            &Job::default(), &legacy, &dests("Imgur", "Dropbox"), &table, Some(&store as &dyn SecretStore), &[], &[], None, DataKind::File, UploadData::from(b"bytes".to_vec()), "a.zip", &interaction(),
        );
        assert!(r.is_success, "{:?}", r.errors);
        assert_eq!(r.url, "http://files.example.com/shots/sub/a.zip");
        assert_eq!(fake.state.lock().unwrap().files.get("shots/sub/a.zip"), Some(&b"bytes".to_vec()));
    }

    #[test]
    fn sftp_through_a_job_without_a_known_hosts_file_is_refused() {
        // Port 9 and no listener: the refusal must come before any connection is tried.
        let a = FtpAccount { protocol: FtpProtocol::SFTP, port: 9, ..account(9) };
        let config = UploadersConfig { ftp_account_list: vec![a], ..Default::default() };
        let r = upload_with_filters(&Job::default(), &config, &dests("FTP", "FTP"), &[], DataKind::File, UploadData::from(b"x".to_vec()), "a.bin", &interaction());
        assert!(!r.is_success);
        assert!(r.errors.iter().any(|e| e.contains("known hosts file is missing")), "{:?}", r.errors);
        assert!(r.errors.iter().all(|e| !e.contains(PASSWORD)), "{:?}", r.errors);
    }

    fn legacy_two_accounts() -> (ApplicationConfig, UploadersConfig) {
        let mut app = ApplicationConfig::default();
        app.default_task_settings.file_destination = "FTP".into();
        app.default_task_settings.image_destination = "FileUploader".into();
        app.default_task_settings.image_file_destination = "FTP".into();
        let mut a = FtpAccount { name: Some("Web".into()), host: Some("h1.example.com".into()), username: Some("u1".into()), password: Some("pw-web-1111".into()), ..Default::default() };
        a.other.insert("Unknown".into(), json!(7));
        let b = FtpAccount {
            name: Some("Backups".into()),
            protocol: FtpProtocol::SFTP,
            host: Some("h2.example.com".into()),
            port: 22,
            username: Some("u2".into()),
            passphrase: Some("pp-key-2222".into()),
            keypath: Some("/k".into()),
            ..Default::default()
        };
        let uploaders = UploadersConfig { ftp_account_list: vec![a, b], ftp_selected_image: 0, ftp_selected_text: 0, ftp_selected_file: 1, ..Default::default() };
        (app, uploaders)
    }

    #[test]
    fn migration_makes_one_instance_per_account_and_routes_by_the_selected_account() {
        let (app, uploaders) = legacy_two_accounts();
        let before = serde_json::to_value(&uploaders).unwrap();
        let store = MemorySecretStore::new();
        let m = migrate_from_legacy_with_secrets(&app, &HotkeysConfig::default(), &uploaders, Some(&store));
        let names: Vec<&str> = m.table.instances.iter().filter(|i| i.uploader == "FTP").map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["Web", "Backups"]);
        assert!(m.report.created_instances.iter().any(|l| l.starts_with("Web [FTP] (")));
        for inst in m.table.instances.iter().filter(|i| i.uploader == "FTP") {
            assert_eq!(inst.accepts.len(), PremadeFileType::ALL.len(), "legacy FTP takes any file");
            let text = inst.settings.to_string();
            assert!(!text.contains("pw-web-1111") && !text.contains("pp-key-2222"), "{text}");
            assert!(inst.secret_ref.is_some());
        }
        // Routes: Images -> account 0 (FTPSelectedImage), Other files -> account 1 (FTPSelectedFile).
        let target = |ft: PremadeFileType| {
            let id = &m.table.routes.iter().find(|r| r.file_type == FileTypeRef::Premade(ft)).unwrap().instance_id;
            m.table.instance_by_id(id).unwrap().name.clone()
        };
        assert_eq!(target(PremadeFileType::Images), "Web");
        assert_eq!(target(PremadeFileType::OtherFiles), "Backups");
        // The account, with its unknown field, is the instance's and the sealed secrets come back on apply.
        let web = m.table.instances.iter().find(|i| i.name == "Web").unwrap();
        let acct = instance_account(&web.settings).unwrap();
        assert_eq!(acct.other.get("Unknown"), Some(&json!(7)));
        let (cfg, _) = sharex_uploaders::instances::try_apply_instance_to_config_with_secrets(&uploaders, web, Some(&store)).unwrap();
        assert_eq!(cfg.ftp_account_list.len(), 1);
        assert_eq!(cfg.ftp_account_list[0].password.as_deref(), Some("pw-web-1111"));
        let bk = m.table.instances.iter().find(|i| i.name == "Backups").unwrap();
        let (cfg, _) = sharex_uploaders::instances::try_apply_instance_to_config_with_secrets(&uploaders, bk, Some(&store)).unwrap();
        assert_eq!(cfg.ftp_account_list[0].passphrase.as_deref(), Some("pp-key-2222"));
        assert!(cfg.ftp_account_list[0].password.as_deref().is_none_or(str::is_empty));
        // SC-01: the legacy settings are untouched.
        assert_eq!(serde_json::to_value(&uploaders).unwrap(), before);
    }

    #[test]
    fn a_hotkey_ftp_override_takes_its_account_and_an_index_out_of_range_takes_the_first() {
        let (app, uploaders) = legacy_two_accounts();
        let mut hk = HotkeySettings::default();
        hk.task_settings.use_default_destinations = true;
        hk.task_settings.override_ftp = true;
        hk.task_settings.ftp_index = 0;
        let mut out_of_range = hk.clone();
        out_of_range.task_settings.ftp_index = 9;
        let mut same_as_default = hk.clone();
        same_as_default.task_settings.ftp_index = 1;
        let hotkeys = HotkeysConfig { hotkeys: vec![hk, out_of_range, same_as_default], ..Default::default() };
        let m = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&MemorySecretStore::new()));
        let name = |id: &Option<String>| m.table.instance_by_id(id.as_deref().unwrap()).unwrap().name.clone();
        let by_hotkey = |i: usize| m.hotkey_route_overrides.iter().find(|(h, _)| *h == i).map(|(_, o)| o.clone()).unwrap_or_default();
        // Hotkey 0 and 1 (account 0 and the fallback to 0) send everything to "Web", including Other files.
        for i in [0, 1] {
            let o = by_hotkey(i);
            let file = o.iter().find(|o| o.file_type == FileTypeRef::Premade(PremadeFileType::OtherFiles).to_key()).expect("other files override");
            assert_eq!(name(&file.instance_id), "Web");
        }
        // Hotkey 2 asks for account 1, which already is the default for files: no override of Other files.
        assert!(by_hotkey(2).iter().all(|o| o.file_type != FileTypeRef::Premade(PremadeFileType::OtherFiles).to_key()));
        assert!(m.report.unmapped.iter().all(|l| !l.contains("FTP account override")), "{:?}", m.report.unmapped);
    }

    #[test]
    fn an_ftp_destination_without_that_account_falls_back_and_says_so() {
        let (app, mut uploaders) = legacy_two_accounts();
        uploaders.ftp_selected_file = 5;
        let m = migrate_from_legacy_with_secrets(&app, &HotkeysConfig::default(), &uploaders, Some(&MemorySecretStore::new()));
        assert!(m.report.unmapped.iter().any(|l| l.contains("FTP account index 5 is out of range (2 configured)")), "{:?}", m.report.unmapped);
    }

    #[test]
    fn an_instance_without_its_own_account_never_uses_the_legacy_accounts_or_their_passwords() {
        use sharex_uploaders::instances::{apply_instance_to_config, validate_instance_settings};
        let fake = start(plain());
        let legacy = UploadersConfig { ftp_account_list: vec![named("legacy", fake.port, "l.example.com")], ftp_selected_file: 0, ..Default::default() };
        for settings in [json!({}), json!({"ftpAccountList": [{"Name": "x"}]}), json!({"FTPAccountList": []}), json!({"FTPAccountList": "no"}), json!({"FTPSelectedFile": 0})] {
            assert!(validate_instance_settings("FTP", &settings).is_err(), "{settings}");
            let inst = DestinationInstance { id: "i".into(), name: "Broken".into(), uploader: "FTP".into(), settings, accepts: PremadeFileType::ALL.to_vec(), secret_ref: None };
            let (cfg, _) = apply_instance_to_config(&legacy, &inst);
            assert!(cfg.ftp_account_list.is_empty(), "the legacy account must not show through");
            let mut table = FileTypeRouteTable::default();
            table.instances.push(inst);
            table.routes.push(sharex_uploaders::instances::DestinationRoute { file_type: FileTypeRef::Premade(PremadeFileType::OtherFiles), instance_id: "i".into() });
            let r = upload_with_routes_for_task_with_secrets(
                &Job::default(), &legacy, &dests("Imgur", "Dropbox"), &table, None, &[], &[], None, DataKind::File, UploadData::from(b"x".to_vec()), "a.zip", &interaction(),
            );
            assert!(!r.is_success && !r.errors.is_empty());
        }
        let s = fake.state.lock().unwrap();
        assert!(s.files.is_empty() && s.commands.is_empty(), "the legacy server must receive nothing: {:?}", s.commands);
        drop(s);
        // Two accounts are refused too, and one valid account passes.
        let two = json!({"FTPAccountList": [{"Name": "a"}, {"Name": "b"}]});
        assert!(validate_instance_settings("FTP", &two).is_err());
        assert!(validate_instance_settings("FTP", &instance_settings(&account(1))).is_ok());
    }

    #[test]
    fn repair_does_not_match_an_ftp_instance_whose_host_differs() {
        use sharex_uploaders::instances::repair_hotkey_overrides;
        let (app, uploaders) = legacy_two_accounts();
        let mut hk = HotkeySettings::default();
        hk.task_settings.use_default_destinations = true;
        hk.task_settings.override_ftp = true;
        hk.task_settings.ftp_index = 0;
        let hotkeys = HotkeysConfig { hotkeys: vec![hk], ..Default::default() };
        let first = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, Some(&MemorySecretStore::new()));
        let mut table = FileTypeRouteTable::default();
        sharex_uploaders::instances::install_migrated_table(&mut table, &first).unwrap();
        let preview = migrate_from_legacy_with_secrets(&app, &hotkeys, &uploaders, None);
        let mut h = hotkeys.clone();
        let ok = repair_hotkey_overrides(&mut h, &preview, &table);
        assert!(ok.changed > 0 && ok.unmatched.is_empty(), "{:?}", ok.unmatched);
        // The same name, another host: not the migrated account.
        for inst in table.instances.iter_mut().filter(|i| i.name == "Web") {
            let mut a = instance_account(&inst.settings).unwrap();
            a.host = Some("other.example.com".into());
            inst.settings = instance_settings(&a);
        }
        let mut h = hotkeys.clone();
        let bad = repair_hotkey_overrides(&mut h, &preview, &table);
        assert!(bad.changed == 0 && !bad.unmatched.is_empty(), "{:?}", bad.unmatched);
    }
}

/// The Remote storage browser's FTP and FTPS storage against the fake server.
mod remote_storage {
    use super::*;
    use sharex_uploaders::remote_storage::{ftp_provider, RemoteStorageError, RemoteStorageItem, RemoteStorageProvider};

    fn seeded(cfg: Config) -> Fake {
        let fake = start(cfg);
        {
            let mut s = fake.state.lock().unwrap();
            s.dirs.extend(["pics".to_string(), "pics/old".to_string(), "Docs".to_string()]);
            s.files.insert("pics/a.png".into(), b"\x00\x01png\r\n".to_vec());
            s.files.insert("pics/old/b.png".into(), b"old".to_vec());
            s.files.insert("root.txt".into(), b"hello".to_vec());
        }
        fake
    }

    fn provider(account: FtpAccount, allow_upload: bool) -> Box<dyn RemoteStorageProvider> {
        ftp_provider(account, opts(), allow_upload)
    }

    fn folder(path: &str) -> RemoteStorageItem {
        RemoteStorageItem { name: path.rsplit('/').next().unwrap().into(), path: path.into(), is_folder: true, size: None, modified: None }
    }

    fn file(path: &str) -> RemoteStorageItem {
        RemoteStorageItem { is_folder: false, ..folder(path) }
    }

    fn names(items: &[RemoteStorageItem]) -> Vec<(&str, &str, bool)> {
        items.iter().map(|i| (i.name.as_str(), i.path.as_str(), i.is_folder)).collect()
    }

    /// Everything the browser does, on one provider: the connection is kept between the calls.
    fn browse(fake: &Fake, p: &dyn RemoteStorageProvider) {
        let job = Job::default();
        let root = p.items(&job, "").unwrap();
        assert_eq!(names(&root), [("Docs", "Docs", true), ("pics", "pics", true), ("root.txt", "root.txt", false)]);
        assert_eq!(root[2].size, Some(5));
        assert!(root[0].size.is_none());
        assert_eq!(root[2].modified.map(|m| m.format("%m-%d").to_string()).as_deref(), Some("01-02"));
        let pics = p.items(&job, "/pics/").unwrap();
        assert_eq!(names(&pics), [("old", "pics/old", true), ("a.png", "pics/a.png", false)]);

        assert!(p.has_children(&job, &folder("pics")).unwrap());
        assert!(!p.has_children(&job, &folder("Docs")).unwrap());
        assert!(matches!(p.has_children(&job, &file("root.txt")), Err(RemoteStorageError::Invalid(_))));

        let mut out = Vec::new();
        p.download(&job, &pics[1], &mut out).unwrap();
        assert_eq!(out, b"\x00\x01png\r\n", "binary bytes come back untouched");
        assert!(matches!(p.download(&job, &pics[0], &mut Vec::new()), Err(RemoteStorageError::Invalid(_))));
        assert!(matches!(p.download(&job, &file("missing.png"), &mut Vec::new()), Err(RemoteStorageError::Failed(_))));

        p.upload(&job, "Docs", "new file.bin", &UploadData::from(b"\x00\xffdata")).unwrap();
        assert_eq!(fake.state.lock().unwrap().files.get("Docs/new file.bin").unwrap(), b"\x00\xffdata");
        assert!(matches!(p.upload(&job, "Docs", "../x", &UploadData::from(b"x")), Err(RemoteStorageError::Invalid(_))));

        p.create_folder(&job, "Docs", "Sub").unwrap();
        assert!(fake.state.lock().unwrap().dirs.contains("Docs/Sub"));
        assert_eq!(p.create_folder(&job, "Docs", "Sub"), Err(RemoteStorageError::Failed("Creating the folder failed.".into())));

        p.rename(&job, &file("Docs/new file.bin"), "renamed.bin").unwrap();
        p.rename(&job, &folder("pics"), "photos").unwrap();
        {
            let s = fake.state.lock().unwrap();
            assert!(s.files.contains_key("Docs/renamed.bin") && !s.files.contains_key("Docs/new file.bin"));
            assert!(s.files.contains_key("photos/old/b.png") && s.dirs.contains("photos/old"), "{:?}", s.dirs);
        }

        // A folder goes with everything in it; the server refuses to remove a folder that is not empty.
        p.delete(&job, &folder("photos")).unwrap();
        p.delete(&job, &file("root.txt")).unwrap();
        {
            let s = fake.state.lock().unwrap();
            assert!(!s.dirs.iter().any(|d| d.starts_with("photos")) && !s.files.keys().any(|f| f.starts_with("photos/")), "{:?}", s.dirs);
            assert!(!s.files.contains_key("root.txt"));
        }
        assert_eq!(names(&p.items(&job, "").unwrap()), [("Docs", "Docs", true)]);
        // One login for all of it: the session was kept and checked with NOOP.
        assert_eq!(fake.state.lock().unwrap().connections, 1);
    }

    #[test]
    fn lists_downloads_uploads_renames_and_deletes_with_list() {
        let fake = seeded(plain());
        let p = provider(account(fake.port), true);
        browse(&fake, p.as_ref());
        let s = fake.state.lock().unwrap();
        assert!(s.commands.iter().any(|c| c.starts_with("MLSD")) && s.commands.iter().any(|c| c.starts_with("LIST")), "MLSD is tried once, then LIST");
        assert_eq!(s.commands.iter().filter(|c| c.starts_with("MLSD")).count(), 1, "{:?}", s.commands);
    }

    #[test]
    fn lists_with_mlsd_when_the_server_knows_it() {
        let fake = seeded(Config { mlsd: true, ..plain() });
        let p = provider(account(fake.port), true);
        browse(&fake, p.as_ref());
        assert!(!fake.state.lock().unwrap().commands.iter().any(|c| c.starts_with("LIST")));
    }

    #[test]
    fn explicit_ftps_lists_and_downloads_over_a_protected_channel() {
        let (tls, cert) = tls_material("remote-storage");
        let fake = seeded(Config { tls: Some(tls), epsv: true, mlsd: true, ..Default::default() });
        let p = provider(ftps(fake.port, Some(&cert), false), true);
        assert!(p.display_name().starts_with("FTPS - Fake (127.0.0.1:"), "{}", p.display_name());
        let job = Job::default();
        assert_eq!(names(&p.items(&job, "pics").unwrap()), [("old", "pics/old", true), ("a.png", "pics/a.png", false)]);
        let mut out = Vec::new();
        p.download(&job, &file("pics/old/b.png"), &mut out).unwrap();
        assert_eq!(out, b"old");
        p.upload(&job, "", "up.txt", &UploadData::from(b"tls")).unwrap();
        assert_eq!(fake.state.lock().unwrap().files.get("up.txt").unwrap(), b"tls");
        assert!(fake.state.lock().unwrap().commands.iter().any(|c| c == "PROT P"));
    }

    #[test]
    fn active_mode_lists_and_downloads() {
        let fake = seeded(plain());
        let p = provider(FtpAccount { is_active: true, ..account(fake.port) }, true);
        let job = Job::default();
        assert_eq!(p.items(&job, "").unwrap().len(), 3);
        let mut out = Vec::new();
        p.download(&job, &file("root.txt"), &mut out).unwrap();
        assert_eq!(out, b"hello");
    }

    #[test]
    fn uploads_are_refused_when_uploading_is_off_and_a_cancelled_job_sends_nothing() {
        let fake = seeded(plain());
        let p = provider(account(fake.port), false);
        assert!(!p.capabilities().upload && p.capabilities().download);
        assert_eq!(p.upload(&Job::default(), "", "a.txt", &UploadData::from(b"x")), Err(RemoteStorageError::Invalid("Uploading is disabled.".into())));
        let job = Job::default();
        job.cancel.store(true, Ordering::Relaxed);
        assert_eq!(p.items(&job, ""), Err(RemoteStorageError::Cancelled));
        assert_eq!(p.delete(&job, &file("root.txt")), Err(RemoteStorageError::Cancelled));
        assert_eq!(fake.state.lock().unwrap().connections, 0);
    }

    #[test]
    fn a_wrong_password_fails_without_showing_it() {
        let fake = seeded(plain());
        let p = provider(FtpAccount { password: Some("wrong-password-xyz".into()), ..account(fake.port) }, true);
        match p.items(&Job::default(), "") {
            Err(RemoteStorageError::Failed(m)) => assert!(m.contains("530") && !m.contains("wrong-password"), "{m}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn urls_are_the_accounts_http_urls_of_files() {
        let p = provider(account(21), true);
        assert_eq!(p.url(&file("pics/a b.png")).as_deref(), Some("http://files.example.com/pics/a%20b.png"));
        assert_eq!(p.url(&file("top.png")).as_deref(), Some("http://files.example.com/top.png"));
        assert_eq!(p.url(&folder("pics")), None);
        assert_eq!(p.display_path("pics/old"), "ftp://127.0.0.1:21/pics/old");
        assert_eq!(p.parent_path("pics/old"), Some("pics".into()));
        assert_eq!(p.root_display_name(), "Fake (127.0.0.1:21)");
    }
}
