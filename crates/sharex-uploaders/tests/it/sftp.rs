//! SFTP against an in-process fake SSH server (russh's server API with a small in-memory SFTP filesystem on a loopback
//! port). No real server, account or key is used: the host keys are made from fixed seeds and the passwords are test
//! values.

use sharex_uploaders::UploadData;
use russh::keys::ssh_key::private::Ed25519Keypair;
use russh::keys::PrivateKey;
use russh::server::{Auth, ChannelOpenHandle, Msg, Response, Server as _, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId};
use russh_sftp::protocol::{Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString, Status, StatusCode};
use sharex_uploaders::ftp::{FtpAccount, FtpProtocol};
use sharex_uploaders::http::Job;
use sharex_uploaders::remote::{test_connection, upload, TransferOptions};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const USER: &str = "tester";
const PASSWORD: &str = "sftp-secret-4321";

#[derive(Default)]
struct Fs {
    files: BTreeMap<String, Vec<u8>>,
    dirs: BTreeSet<String>,
    /// SSH connections accepted.
    connections: usize,
    /// Takes the password only as the answer to a question.
    asks: bool,
    /// What was answered to the server's questions.
    answers: Vec<String>,
}

#[derive(Clone)]
struct Fake {
    fs: Arc<Mutex<Fs>>,
}

struct Ssh {
    fs: Arc<Mutex<Fs>>,
    channels: Arc<tokio::sync::Mutex<std::collections::HashMap<ChannelId, Channel<Msg>>>>,
}

impl russh::server::Server for Fake {
    type Handler = Ssh;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Ssh {
        self.fs.lock().unwrap().connections += 1;
        Ssh { fs: self.fs.clone(), channels: Default::default() }
    }
}

impl russh::server::Handler for Ssh {
    type Error = anyhow::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        if self.fs.lock().unwrap().asks {
            let mut others = russh::MethodSet::empty();
            others.push(russh::MethodKind::KeyboardInteractive);
            return Ok(Auth::Reject { proceed_with_methods: Some(others), partial_success: false });
        }
        Ok(if user == USER && password == PASSWORD { Auth::Accept } else { Auth::reject() })
    }

    /// Asks for the password, then ends with a request that asks nothing. The user `coded` is asked for a code after it.
    async fn auth_keyboard_interactive<'a>(&'a mut self, user: &str, _: &str, response: Option<Response<'a>>) -> Result<Auth, Self::Error> {
        let ask = |prompts: &'static [(Cow<'static, str>, bool)]| Auth::Partial { name: "".into(), instructions: "".into(), prompts: prompts.into() };
        let Some(answers) = response else { return Ok(ask(const { &[(Cow::Borrowed("Password: "), false)] })) };
        let answers: Vec<_> = answers.collect();
        self.fs.lock().unwrap().answers.extend(answers.iter().map(|a| String::from_utf8_lossy(a).into_owned()));
        Ok(match answers.as_slice() {
            [] => Auth::Accept,
            [password] if password[..] == *PASSWORD.as_bytes() && user == USER => ask(&[]),
            [password] if password[..] == *PASSWORD.as_bytes() => ask(const { &[(Cow::Borrowed("Code: "), false)] }),
            _ => Auth::reject(),
        })
    }

    async fn auth_publickey(&mut self, user: &str, _key: VerifiedPublicKey<'_>) -> Result<Auth, Self::Error> {
        Ok(if user == USER { Auth::Accept } else { Auth::reject() })
    }

    async fn channel_open_session(&mut self, channel: Channel<Msg>, reply: ChannelOpenHandle, _: &mut Session) -> Result<(), Self::Error> {
        self.channels.lock().await.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn subsystem_request(&mut self, id: ChannelId, name: &str, session: &mut Session) -> Result<(), Self::Error> {
        if name == "sftp" {
            let channel = self.channels.lock().await.remove(&id).unwrap();
            session.channel_success(id)?;
            russh_sftp::server::run(channel.into_stream(), Files { fs: self.fs.clone(), listed: Default::default() }).await;
        } else {
            session.channel_failure(id)?;
        }
        Ok(())
    }
}

struct Files {
    fs: Arc<Mutex<Fs>>,
    /// Directory handles whose entries were sent.
    listed: BTreeSet<String>,
}

fn ok(id: u32) -> Status {
    Status { id, status_code: StatusCode::Ok, error_message: "Ok".into(), language_tag: "en-US".into() }
}

fn text(p: &SftpString) -> String {
    String::from_utf8_lossy(p.as_bytes()).into_owned()
}

impl russh_sftp::server::Handler for Files {
    type Error = StatusCode;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported
    }

    async fn open(&mut self, id: u32, filename: SftpString, flags: OpenFlags, _: FileAttributes) -> Result<Handle, Self::Error> {
        let path = text(&filename);
        let mut fs = self.fs.lock().unwrap();
        if !flags.intersects(OpenFlags::CREATE | OpenFlags::TRUNCATE) {
            // Opened to read: the file must be there.
            return if fs.files.contains_key(&path) { Ok(Handle { id, handle: filename.into() }) } else { Err(StatusCode::NoSuchFile) };
        }
        if let Some((dir, _)) = path.rsplit_once('/')
            && !dir.is_empty()
            && !fs.dirs.contains(dir)
        {
            return Err(StatusCode::NoSuchFile);
        }
        fs.files.insert(path, Vec::new());
        Ok(Handle { id, handle: filename.into() })
    }

    async fn write(&mut self, id: u32, handle: SftpHandle, offset: u64, data: Vec<u8>) -> Result<Status, Self::Error> {
        let path = String::from_utf8_lossy(handle.as_bytes()).into_owned();
        let mut fs = self.fs.lock().unwrap();
        let file = fs.files.get_mut(&path).ok_or(StatusCode::NoSuchFile)?;
        let end = offset as usize + data.len();
        if file.len() < end {
            file.resize(end, 0);
        }
        file[offset as usize..end].copy_from_slice(&data);
        Ok(ok(id))
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, Self::Error> {
        self.listed.remove(&String::from_utf8_lossy(handle.as_bytes()).into_owned());
        Ok(ok(id))
    }

    async fn mkdir(&mut self, id: u32, path: SftpString, _: FileAttributes) -> Result<Status, Self::Error> {
        if self.fs.lock().unwrap().dirs.insert(fs_key(&text(&path))) { Ok(ok(id)) } else { Err(StatusCode::Failure) }
    }

    async fn read(&mut self, id: u32, handle: SftpHandle, offset: u64, len: u32) -> Result<Data, Self::Error> {
        let path = String::from_utf8_lossy(handle.as_bytes()).into_owned();
        let fs = self.fs.lock().unwrap();
        let file = fs.files.get(&path).ok_or(StatusCode::NoSuchFile)?;
        let start = offset as usize;
        if start >= file.len() {
            return Err(StatusCode::Eof);
        }
        let end = (start + len as usize).min(file.len());
        Ok(Data { id, data: file[start..end].to_vec() })
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, Self::Error> {
        let dir = fs_key(&text(&path));
        if !dir.is_empty() && !self.fs.lock().unwrap().dirs.contains(&dir) {
            return Err(StatusCode::NoSuchFile);
        }
        Ok(Handle { id, handle: format!("dir:{dir}").into() })
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, Self::Error> {
        let handle = String::from_utf8_lossy(handle.as_bytes()).into_owned();
        if !self.listed.insert(handle.clone()) {
            return Err(StatusCode::Eof);
        }
        let dir = handle.strip_prefix("dir:").unwrap_or("");
        let fs = self.fs.lock().unwrap();
        let attrs = |is_dir: bool, size: u64| {
            let mut a = FileAttributes { size: Some(size), mtime: Some(1_767_225_600), permissions: Some(0o644), ..Default::default() };
            if is_dir { a.set_dir(true) } else { a.set_regular(true) }
            a
        };
        let mut files = vec![File::new(".", attrs(true, 0)), File::new("..", attrs(true, 0))];
        for d in fs.dirs.iter().filter(|d| fs_parent(d) == dir) {
            files.push(File::new(d.rsplit('/').next().unwrap(), attrs(true, 4096)));
        }
        for (f, body) in fs.files.iter().filter(|(f, _)| fs_parent(f) == dir) {
            files.push(File::new(f.rsplit('/').next().unwrap(), attrs(false, body.len() as u64)));
        }
        Ok(Name { id, files })
    }

    async fn remove(&mut self, id: u32, filename: SftpString) -> Result<Status, Self::Error> {
        match self.fs.lock().unwrap().files.remove(&fs_key(&text(&filename))) {
            Some(_) => Ok(ok(id)),
            None => Err(StatusCode::NoSuchFile),
        }
    }

    async fn rmdir(&mut self, id: u32, path: SftpString) -> Result<Status, Self::Error> {
        let dir = fs_key(&text(&path));
        let mut fs = self.fs.lock().unwrap();
        let inside = format!("{dir}/");
        if !fs.dirs.contains(&dir) {
            return Err(StatusCode::NoSuchFile);
        }
        if fs.files.keys().chain(fs.dirs.iter()).any(|k| k.starts_with(&inside)) {
            return Err(StatusCode::Failure);
        }
        fs.dirs.remove(&dir);
        Ok(ok(id))
    }

    async fn rename(&mut self, id: u32, oldpath: SftpString, newpath: SftpString) -> Result<Status, Self::Error> {
        let (from, to) = (fs_key(&text(&oldpath)), fs_key(&text(&newpath)));
        let mut fs = self.fs.lock().unwrap();
        if !fs.files.contains_key(&from) && !fs.dirs.contains(&from) {
            return Err(StatusCode::NoSuchFile);
        }
        let inside = format!("{from}/");
        let moved = |k: &String| if *k == from { Some(to.clone()) } else { k.strip_prefix(&inside).map(|rest| format!("{to}/{rest}")) };
        fs.files = std::mem::take(&mut fs.files).into_iter().map(|(k, v)| (moved(&k).unwrap_or(k), v)).collect();
        fs.dirs = std::mem::take(&mut fs.dirs).into_iter().map(|k| moved(&k).unwrap_or(k)).collect();
        Ok(ok(id))
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, Self::Error> {
        let p = text(&path);
        let fs = self.fs.lock().unwrap();
        if fs.dirs.contains(&p) || fs.files.contains_key(&p) {
            Ok(Attrs { id, attrs: FileAttributes::default() })
        } else {
            Err(StatusCode::NoSuchFile)
        }
    }

    async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, Self::Error> {
        Ok(Name { id, files: vec![File::dummy(path)] })
    }
}

struct Server {
    port: u16,
    fs: Arc<Mutex<Fs>>,
}

fn host_key(seed: u8) -> PrivateKey {
    PrivateKey::from(Ed25519Keypair::from_seed(&[seed; 32]))
}

fn start(seed: u8) -> Server {
    start_with(seed, russh::Preferred::DEFAULT)
}

fn start_with(seed: u8, preferred: russh::Preferred) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let fs: Arc<Mutex<Fs>> = Arc::default();
    let mut server = Fake { fs: fs.clone() };
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            let mut config = russh::server::Config::default();
            config.keys = vec![host_key(seed)];
            config.preferred = preferred;
            let config = Arc::new(config);
            let _ = server.run_on_socket(config, &listener).await;
        });
    });
    Server { port, fs }
}

fn account(port: u16) -> FtpAccount {
    FtpAccount {
        name: Some("Fake".into()),
        protocol: FtpProtocol::SFTP,
        host: Some("127.0.0.1".into()),
        port: port as i32,
        username: Some(USER.into()),
        password: Some(PASSWORD.into()),
        sub_folder_path: Some("up/sub".into()),
        http_home_path: Some("files.example.com".into()),
        ..Default::default()
    }
}

fn known_hosts(name: &str) -> PathBuf {
    sharex_test_support::temp_path(format!("sftp-it-{name}"))
}

fn opts(path: &std::path::Path) -> TransferOptions {
    TransferOptions { known_hosts: Some(path.to_path_buf()), timeout: std::time::Duration::from_secs(10), ..Default::default() }
}

#[test]
fn the_first_key_is_remembered_the_same_key_is_trusted_and_a_changed_key_is_refused() {
    let hosts = known_hosts("tofu");
    let a = start(1);
    let first = test_connection(&Job::default(), &account(a.port), &opts(&hosts));
    assert!(first.ok, "{}", first.message);
    let info = first.host_key.expect("the key is reported");
    assert!(info.newly_trusted && info.fingerprint.starts_with("SHA256:"));
    let again = test_connection(&Job::default(), &account(a.port), &opts(&hosts));
    assert!(again.ok && !again.host_key.unwrap().newly_trusted, "{}", again.message);

    // Another server answers on the same name and port: swap the remembered fingerprint to simulate it.
    let text = std::fs::read_to_string(&hosts).unwrap();
    let forged = text.replace(&info.fingerprint, "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA");
    std::fs::write(&hosts, forged).unwrap();
    let changed = test_connection(&Job::default(), &account(a.port), &opts(&hosts));
    assert!(!changed.ok && changed.message.contains("has changed"), "{}", changed.message);
    assert!(std::fs::read_to_string(&hosts).unwrap().contains("AAAAAAAA"), "a changed key must not overwrite the remembered one");
}

/// Servers that know only what SSH.NET offers and russh leaves out by itself.
#[test]
fn an_older_server_is_connected_to() {
    use russh::{cipher, kex, mac};
    let servers = [
        (kex::ECDH_SHA2_NISTP256, cipher::AES_128_GCM, mac::HMAC_SHA256),
        (kex::ECDH_SHA2_NISTP384, cipher::AES_128_CBC, mac::HMAC_SHA1),
        (kex::ECDH_SHA2_NISTP521, cipher::AES_192_CBC, mac::HMAC_SHA1_ETM),
        (kex::DH_G14_SHA1, cipher::AES_256_CBC, mac::HMAC_SHA1),
    ];
    for (n, (kex, cipher, mac)) in servers.into_iter().enumerate() {
        let preferred = russh::Preferred { kex: vec![kex].into(), cipher: vec![cipher].into(), mac: vec![mac].into(), ..russh::Preferred::DEFAULT };
        let server = start_with(40 + n as u8, preferred);
        let hosts = known_hosts(&format!("older-{n}"));
        let result = test_connection(&Job::default(), &account(server.port), &opts(&hosts));
        assert!(result.ok, "{kex:?} {cipher:?} {mac:?}: {}", result.message);
    }
}

/// russh 0.67 offers no Diffie-Hellman group above 14 by itself.
#[test]
fn a_server_that_offers_only_a_sha512_dh_group_still_takes_uploads() {
    let hosts = known_hosts("dh16");
    let kex = vec![russh::kex::DH_G16_SHA512];
    let s = start_with(8, russh::Preferred { kex: kex.into(), ..russh::Preferred::DEFAULT });
    let r = upload(&Job::default(), &account(s.port), &opts(&hosts), &UploadData::from(b"dh16"), "a.txt");
    assert!(r.is_success, "{:?}", r.errors);
    assert_eq!(s.fs.lock().unwrap().files.get("up/sub/a.txt"), Some(&b"dh16".to_vec()));
    let _ = std::fs::remove_file(hosts);
}

#[test]
fn without_a_known_hosts_file_the_connection_is_refused() {
    let a = start(2);
    let t = test_connection(&Job::default(), &account(a.port), &TransferOptions::default());
    assert!(!t.ok && t.message.contains("remember"), "{}", t.message);
}

#[test]
fn a_wrong_password_is_refused_and_never_shown() {
    let hosts = known_hosts("pw");
    let a = start(3);
    let mut acct = account(a.port);
    acct.password = Some("not-the-password-1".into());
    let t = test_connection(&Job::default(), &acct, &opts(&hosts));
    assert!(!t.ok && !t.message.contains("not-the-password-1"), "{}", t.message);
}

#[test]
fn a_server_that_asks_for_the_password_gets_it_once() {
    let a = start(9);
    a.fs.lock().unwrap().asks = true;
    let hosts = known_hosts("asks");
    let answers = || std::mem::take(&mut a.fs.lock().unwrap().answers);
    let t = test_connection(&Job::default(), &account(a.port), &opts(&hosts));
    assert!(t.ok, "{}", t.message);
    assert_eq!(answers(), [PASSWORD]);

    let wrong = FtpAccount { password: Some("not-the-password-1".into()), ..account(a.port) };
    assert!(!test_connection(&Job::default(), &wrong, &opts(&hosts)).ok);
    assert_eq!(answers(), ["not-the-password-1"]);

    let coded = FtpAccount { username: Some("coded".into()), ..account(a.port) };
    assert!(!test_connection(&Job::default(), &coded, &opts(&hosts)).ok);
    assert_eq!(answers(), [PASSWORD], "the password is not the answer to the second question");
}

#[test]
fn uploads_a_file_creating_directories_and_builds_the_url() {
    let hosts = known_hosts("up");
    let s = start(4);
    let data: Vec<u8> = (0..=255u8).cycle().take(200_000).collect();
    let seen = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let s2 = seen.clone();
    let job = Job { progress: Some(Arc::new(move |p| s2.store(p.position, std::sync::atomic::Ordering::SeqCst))), ..Default::default() };
    let r = upload(&job, &account(s.port), &opts(&hosts), &UploadData::from(&data[..]), "a.png");
    assert!(r.is_success, "{:?}", r.errors);
    assert_eq!(r.url, "http://files.example.com/up/sub/a.png");
    let fs = s.fs.lock().unwrap();
    assert_eq!(fs.files.get("up/sub/a.png"), Some(&data));
    assert!(fs.dirs.contains("up") && fs.dirs.contains("up/sub"));
    assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), data.len() as u64);
}

#[test]
fn an_account_without_credentials_or_with_a_missing_key_file_is_refused_before_connecting() {
    let hosts = known_hosts("cred");
    let mut a = account(1);
    a.password = None;
    let t = test_connection(&Job::default(), &a, &opts(&hosts));
    assert!(!t.ok && t.message.contains("credentials"), "{}", t.message);
    a.keypath = Some("/no/such/key".into());
    let t = test_connection(&Job::default(), &a, &opts(&hosts));
    assert!(!t.ok && t.message.contains("not found"), "{}", t.message);
    // The folder variables other paths have work here too.
    a.keypath = Some("%UserProfile%/no such key".into());
    let t = test_connection(&Job::default(), &a, &opts(&hosts));
    assert!(!t.ok && t.message.contains("no such key") && !t.message.contains("%UserProfile%"), "{}", t.message);
}

fn temp_file(name: &str) -> PathBuf {
    sharex_test_support::temp_dir("sftp-key").join(name)
}

fn key_account(port: u16, key: &std::path::Path, passphrase: Option<&str>) -> FtpAccount {
    FtpAccount { password: None, keypath: Some(key.to_string_lossy().into_owned()), passphrase: passphrase.map(str::to_string), ..account(port) }
}

/// Makes a throwaway key with `ssh-keygen` (the test is skipped on a machine without it).
fn keygen(kind: &str, bits: &str, passphrase: &str, name: &str) -> Option<PathBuf> {
    let path = temp_file(name);
    let ok = std::process::Command::new("ssh-keygen").args(["-q", "-t", kind, "-b", bits, "-N", passphrase, "-C", "sharex-test", "-f"]).arg(&path).status().ok()?.success();
    ok.then_some(path)
}

#[test]
fn a_key_file_logs_in_ed25519_rsa_and_with_a_passphrase() {
    let hosts = known_hosts("keys");
    let s = start(5);
    // An Ed25519 key written by the library itself, no ssh-keygen needed.
    let ed = temp_file("ed25519");
    let pem = host_key(9).to_openssh(russh::keys::ssh_key::LineEnding::LF).unwrap();
    std::fs::write(&ed, pem.as_bytes()).unwrap();
    let t = test_connection(&Job::default(), &key_account(s.port, &ed, None), &opts(&hosts));
    assert!(t.ok, "{}", t.message);
    let _ = std::fs::remove_file(&ed);

    // RSA (needs the `rsa` feature of russh) and an encrypted key, when ssh-keygen is there.
    if let Some(rsa) = keygen("rsa", "2048", "", "rsa") {
        let t = test_connection(&Job::default(), &key_account(s.port, &rsa, None), &opts(&hosts));
        assert!(t.ok, "RSA key: {}", t.message);
        let _ = std::fs::remove_file(&rsa);
    } else {
        eprintln!("ssh-keygen is not available: the RSA key case was skipped");
    }
    if let Some(enc) = keygen("ed25519", "256", "test-passphrase-77", "enc") {
        let ok = test_connection(&Job::default(), &key_account(s.port, &enc, Some("test-passphrase-77")), &opts(&hosts));
        assert!(ok.ok, "{}", ok.message);
        let missing = test_connection(&Job::default(), &key_account(s.port, &enc, None), &opts(&hosts));
        assert!(!missing.ok && missing.message.contains("passphrase"), "{}", missing.message);
        let wrong = test_connection(&Job::default(), &key_account(s.port, &enc, Some("wrong-pass-123")), &opts(&hosts));
        assert!(!wrong.ok && !wrong.message.contains("wrong-pass-123"), "{}", wrong.message);
        let _ = std::fs::remove_file(&enc);
    }
}

#[test]
fn a_file_that_is_not_a_key_says_so_without_echoing_it() {
    let hosts = known_hosts("notkey");
    let junk = temp_file("junk");
    std::fs::write(&junk, "this is not a private key, secret-looking-text").unwrap();
    let t = test_connection(&Job::default(), &key_account(1, &junk, None), &opts(&hosts));
    assert!(!t.ok && t.message.contains("key") && !t.message.contains("secret-looking-text"), "{}", t.message);
}

#[test]
fn a_host_with_a_space_is_refused() {
    let mut a = account(22);
    a.host = Some("example.com evil".into());
    let t = test_connection(&Job::default(), &a, &TransferOptions::default());
    assert!(!t.ok && t.message.contains("spaces"), "{}", t.message);
}

#[test]
fn a_windows_encrypted_passphrase_is_never_used() {
    let mut a = account(22);
    a.password = None;
    a.keypath = Some("/tmp/whatever".into());
    a.passphrase = Some("$DPAPIEncrypted$AQAAA".into());
    let t = test_connection(&Job::default(), &a, &TransferOptions::default());
    assert!(!t.ok && t.message.contains("again"), "{}", t.message);
}

#[test]
fn an_sftp_transfer_inside_an_async_runtime_is_an_error_not_a_panic() {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let t = rt.block_on(async { test_connection(&Job::default(), &account(1), &TransferOptions { known_hosts: Some(known_hosts("rt")), ..Default::default() }) });
    assert!(!t.ok && t.message.contains("async runtime"), "{}", t.message);
}

/// A path as the fake keeps it: relative to the login folder, `.` (the root) as empty.
fn fs_key(path: &str) -> String {
    let p = path.trim_matches('/');
    if p == "." { String::new() } else { p.to_string() }
}

fn fs_parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(p, _)| p)
}

/// The Remote storage browser's SFTP storage against the fake server.
mod remote_storage {
    use super::*;
    use sharex_uploaders::remote_storage::{ftp_provider, RemoteStorageError, RemoteStorageItem};

    fn folder(path: &str) -> RemoteStorageItem {
        RemoteStorageItem { name: path.rsplit('/').next().unwrap().into(), path: path.into(), is_folder: true, size: None, modified: None }
    }

    fn file(path: &str) -> RemoteStorageItem {
        RemoteStorageItem { is_folder: false, ..folder(path) }
    }

    fn names(items: &[RemoteStorageItem]) -> Vec<(&str, &str, bool)> {
        items.iter().map(|i| (i.name.as_str(), i.path.as_str(), i.is_folder)).collect()
    }

    fn seeded(seed: u8) -> Server {
        let s = start(seed);
        {
            let mut fs = s.fs.lock().unwrap();
            fs.dirs.extend(["pics".to_string(), "pics/old".to_string(), "Docs".to_string()]);
            fs.files.insert("pics/a.png".into(), (0..=255u8).cycle().take(100_000).collect());
            fs.files.insert("pics/old/b.png".into(), b"old".to_vec());
            fs.files.insert("root.txt".into(), b"hello".to_vec());
        }
        s
    }

    #[test]
    fn lists_downloads_uploads_renames_and_deletes_on_one_connection() {
        let hosts = known_hosts("storage");
        let s = seeded(11);
        let p = ftp_provider(account(s.port), opts(&hosts), true);
        assert_eq!(p.display_name(), format!("SFTP - Fake (127.0.0.1:{})", s.port));
        let job = Job::default();

        let root = p.items(&job, "").unwrap();
        assert_eq!(names(&root), [("Docs", "Docs", true), ("pics", "pics", true), ("root.txt", "root.txt", false)]);
        assert_eq!(root[2].size, Some(5));
        assert!(root[0].size.is_none());
        assert_eq!(root[2].modified.unwrap().to_rfc3339(), "2026-01-01T00:00:00+00:00");
        let pics = p.items(&job, "/pics/").unwrap();
        assert_eq!(names(&pics), [("old", "pics/old", true), ("a.png", "pics/a.png", false)]);

        assert!(p.has_children(&job, &folder("pics")).unwrap());
        assert!(!p.has_children(&job, &folder("Docs")).unwrap());

        let mut out = Vec::new();
        p.download(&job, &pics[1], &mut out).unwrap();
        assert_eq!(&out, s.fs.lock().unwrap().files.get("pics/a.png").unwrap());
        assert!(matches!(p.download(&job, &file("missing.png"), &mut Vec::new()), Err(RemoteStorageError::Failed(_))));

        p.upload(&job, "Docs", "new.bin", &UploadData::from(b"\x00\xffdata")).unwrap();
        p.upload(&job, "Docs", "new.bin", &UploadData::from(b"over")).unwrap();
        assert_eq!(s.fs.lock().unwrap().files.get("Docs/new.bin").unwrap(), b"over", "an existing file is replaced");

        p.create_folder(&job, "Docs", "Sub").unwrap();
        assert!(s.fs.lock().unwrap().dirs.contains("Docs/Sub"));
        assert!(matches!(p.create_folder(&job, "Docs", "Sub"), Err(RemoteStorageError::Failed(_))));

        p.rename(&job, &file("Docs/new.bin"), "renamed.bin").unwrap();
        p.rename(&job, &folder("pics"), "photos").unwrap();
        {
            let fs = s.fs.lock().unwrap();
            assert!(fs.files.contains_key("Docs/renamed.bin") && fs.files.contains_key("photos/old/b.png"), "{:?}", fs.files.keys());
        }

        p.delete(&job, &folder("photos")).unwrap();
        p.delete(&job, &file("root.txt")).unwrap();
        {
            let fs = s.fs.lock().unwrap();
            assert!(!fs.dirs.iter().any(|d| d.starts_with("photos")) && !fs.files.keys().any(|f| f.starts_with("photos/")), "{:?}", fs.dirs);
            assert!(!fs.files.contains_key("root.txt"));
        }
        assert_eq!(names(&p.items(&job, "").unwrap()), [("Docs", "Docs", true)]);
        assert_eq!(s.fs.lock().unwrap().connections, 1, "the connection is kept between calls");

        assert_eq!(p.url(&file("Docs/renamed.bin")).as_deref(), Some("http://files.example.com/Docs/renamed.bin"));
        assert_eq!(p.url(&folder("Docs")), None);
        assert_eq!(p.display_path("Docs/Sub"), format!("sftp://127.0.0.1:{}/Docs/Sub", s.port));
    }

    /// Larger than the SSH channel window (2 MiB), so the window has to be refilled on the way.
    #[test]
    fn a_file_larger_than_the_channel_window_downloads_whole() {
        let hosts = known_hosts("storage-large");
        let s = start(14);
        let data: Vec<u8> = (0..=250u8).cycle().take(5 * 1024 * 1024).collect();
        s.fs.lock().unwrap().files.insert("large.bin".into(), data.clone());
        let p = ftp_provider(account(s.port), opts(&hosts), false);
        let mut out = Vec::new();
        p.download(&Job::default(), &file("large.bin"), &mut out).unwrap();
        assert_eq!(out.len(), data.len());
        assert!(out == data, "the downloaded bytes differ");
    }

    #[test]
    fn a_cancelled_job_connects_to_nothing_and_uploads_can_be_turned_off() {
        let hosts = known_hosts("storage-off");
        let s = seeded(12);
        let p = ftp_provider(account(s.port), opts(&hosts), false);
        assert!(!p.capabilities().upload);
        assert_eq!(p.upload(&Job::default(), "", "a.txt", &UploadData::from(b"x")), Err(RemoteStorageError::Invalid("Uploading is disabled.".into())));
        let job = Job::default();
        job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(p.items(&job, ""), Err(RemoteStorageError::Cancelled));
        assert_eq!(s.fs.lock().unwrap().connections, 0);
    }

    #[test]
    fn without_a_known_hosts_file_the_storage_refuses_to_connect() {
        let s = seeded(13);
        let p = ftp_provider(account(s.port), TransferOptions::default(), true);
        match p.items(&Job::default(), "") {
            Err(RemoteStorageError::Failed(m)) => assert!(m.contains("known hosts"), "{m}"),
            other => panic!("{other:?}"),
        }
    }
}
