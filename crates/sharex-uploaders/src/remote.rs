//! What the FTP, FTPS and SFTP transfers share: the options, the small trait the UI calls, the plan of an upload (its
//! remote path and URL) and the result of a connection test.
//!
//! Nothing here opens a window or a real server on its own; the transfers live in `ftp_client` and `sftp`.

use crate::UploadData;
use crate::ftp::{FtpAccount, FtpProtocol};
use crate::http::Job;
use crate::result::UploadResult;
use sharex_core::name_parser::NameParserType;
use sharex_l10n::{tr, uploaders as s};
use std::path::PathBuf;
use std::time::Duration;

/// How a transfer connects.
#[derive(Clone, Debug)]
pub struct TransferOptions {
    /// Where SFTP keeps the host keys it trusted (trust on first use). Without it an SFTP connection is refused: a host
    /// key is never accepted without being remembered.
    pub known_hosts: Option<PathBuf>,
    /// Connect, login and each read or write of the data.
    pub timeout: Duration,
    /// How long active-mode FTP waits for the server to open the data connection. A cancel cannot end this wait (the
    /// accept loop is inside the FTP library), so it is also the longest a cancel can take in active mode.
    pub active_accept_timeout: Duration,
}

impl Default for TransferOptions {
    fn default() -> Self {
        Self { known_hosts: None, timeout: Duration::from_secs(30), active_accept_timeout: Duration::from_secs(10) }
    }
}

/// The SSH host key a connection test saw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostKeyInfo {
    pub algorithm: String,
    /// `SHA256:...`, as `ssh-keygen -l` prints it.
    pub fingerprint: String,
    /// The key was not known before and is now remembered.
    pub newly_trusted: bool,
}

/// The result of [`RemoteTransfer::test_connection`]: a short message for the user, never with a credential.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionTest {
    pub ok: bool,
    pub message: String,
    pub host_key: Option<HostKeyInfo>,
}

impl ConnectionTest {
    /// A test that connected and logged in: "Connected to {host} over {protocol}." The settings page adds the SSH host
    /// key's status, translated, from `host_key`.
    pub(crate) fn connected(host: &str, protocol: &str, host_key: Option<HostKeyInfo>) -> Self {
        ConnectionTest { ok: true, message: tr(s::RemoteTransfer_Connected).replace("{0}", host).replace("{1}", protocol), host_key }
    }

    /// A test the user cancelled.
    pub(crate) fn cancelled() -> Self {
        ConnectionTest { ok: false, message: tr(sharex_l10n::tools::VideoTrimmer_Cancelled).to_string(), host_key: None }
    }
}

/// An FTP, FTPS or SFTP account that can upload a file and be tested. The settings UI and the upload task call this
/// and nothing protocol specific.
pub trait RemoteTransfer: Send + Sync {
    /// Connects and logs in, and says what happened. It creates nothing and uploads nothing.
    fn test_connection(&self, job: &Job) -> ConnectionTest;
    /// Uploads `data` as `file_name` into the account's sub folder (created when missing) and returns the URL.
    fn upload(&self, job: &Job, data: &UploadData, file_name: &str) -> UploadResult;
}

/// The transfer for an account's protocol.
pub fn transfer_for(account: &FtpAccount, options: &TransferOptions) -> Box<dyn RemoteTransfer> {
    match account.protocol {
        FtpProtocol::FTP | FtpProtocol::FTPS => Box::new(crate::ftp_client::FtpTransfer::new(account.clone(), options.clone())),
        FtpProtocol::SFTP => Box::new(crate::sftp::SftpTransfer::new(account.clone(), options.clone())),
    }
}

/// Uploads with the account's own protocol.
pub fn upload(job: &Job, account: &FtpAccount, options: &TransferOptions, data: &UploadData, file_name: &str) -> UploadResult {
    transfer_for(account, options).upload(job, data, file_name)
}

/// Tests the account's connection.
pub fn test_connection(job: &Job, account: &FtpAccount, options: &TransferOptions) -> ConnectionTest {
    transfer_for(account, options).test_connection(job)
}

/// Where a file goes and the URL it gets, decided before anything is sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Plan {
    pub remote_path: String,
    pub url: String,
}

impl Plan {
    /// FTP and FTPS build the sub folder with the file path name parser. SFTP takes it as it is: with the URL parser of
    /// `SFTP.cs` a file for `a b` went to `a%20b`, where its link doesn't lead.
    pub(crate) fn new(account: &FtpAccount, file_name: &str) -> Result<Self, String> {
        let kind = if account.protocol == FtpProtocol::SFTP { NameParserType::Default } else { NameParserType::FilePath };
        let sub = account.sub_folder_path(None, kind);
        let remote_path = crate::url::combine(&sub, file_name);
        // Escaped whole: a `#`, `?` or `%` in the folder's name is part of it.
        let url = account.uri_path(file_name, Some(&crate::url::url_encode(&sub, true)))?;
        Ok(Self { remote_path, url })
    }
}

/// Removes the account's secrets from a message before it is shown or logged.
pub(crate) fn redact(account: &FtpAccount, text: &str) -> String {
    let mut out = text.to_string();
    for secret in [&account.password, &account.passphrase].into_iter().flatten() {
        if secret.len() >= 3 {
            out = out.replace(secret.as_str(), "***");
        }
    }
    out
}

/// A failure result: no URL and one error.
pub(crate) fn failure(account: &FtpAccount, message: &str) -> UploadResult {
    UploadResult::error(redact(account, message))
}

/// Checks what every connection needs before it opens a socket: a host without spaces, and credentials that are not
/// still encrypted by legacy ShareX ([`crate::legacy_secrets`]: they cannot be read here and must never be sent).
pub(crate) fn check_account(account: &FtpAccount) -> Result<(), String> {
    let host = account.host();
    if host.trim().is_empty() {
        return Err(tr(s::RemoteTransfer_Host_empty).into());
    }
    if host.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(tr(s::RemoteTransfer_Host_spaces).into());
    }
    for (message, value) in [(s::RemoteTransfer_Saved_password_encrypted, &account.password), (s::RemoteTransfer_Saved_passphrase_encrypted, &account.passphrase)] {
        if value.as_deref().is_some_and(crate::legacy_secrets::is_protected) {
            return Err(tr(message).into());
        }
    }
    Ok(())
}

/// The options a job connects with: the known hosts file the app set on the job.
pub fn options_for(job: &Job) -> TransferOptions {
    TransferOptions { known_hosts: job.known_hosts.clone(), ..TransferOptions::default() }
}

/// The account an upload uses (`FTPFileUploaderService.CreateUploader`): the one `FTPSelectedFile` names. The caller
/// has already put the choice for the data kind there ([`config_for_kind`]).
pub fn selected_account(config: &crate::UploadersConfig) -> Option<&FtpAccount> {
    usize::try_from(config.ftp_selected_file).ok().and_then(|i| config.ftp_account_list.get(i))
}

/// `UploadersConfig` with `FTPSelectedFile` and `LocalhostSelectedFiles` set to the accounts for `kind`
/// (`FTPSelectedImage`, `FTPSelectedText` or `FTPSelectedFile`, and the shared folder's `LocalhostSelectedImages`,
/// `LocalhostSelectedText` or `LocalhostSelectedFiles`), as `CreateUploader` chooses by the data type. Borrowed when
/// nothing changes.
pub fn config_for_kind(config: &crate::UploadersConfig, kind: crate::DataKind) -> std::borrow::Cow<'_, crate::UploadersConfig> {
    let (ftp, localhost) = match kind {
        crate::DataKind::Image => (config.ftp_selected_image, config.localhost_selected_images),
        crate::DataKind::Text => (config.ftp_selected_text, config.localhost_selected_text),
        crate::DataKind::File => (config.ftp_selected_file, config.localhost_selected_files),
    };
    if ftp == config.ftp_selected_file && localhost == config.localhost_selected_files {
        return std::borrow::Cow::Borrowed(config);
    }
    let mut c = config.clone();
    c.ftp_selected_file = ftp;
    // The shared folder picks its account by the data type too (`SharedFolderFileUploaderService.CreateUploader`:
    // `LocalhostSelectedImages`, `LocalhostSelectedText`, `LocalhostSelectedFiles`).
    c.localhost_selected_files = localhost;
    std::borrow::Cow::Owned(c)
}

/// Uploads with the selected account and the protocol it names. Errors carry no credential.
pub fn upload_selected(job: &Job, config: &crate::UploadersConfig, data: &UploadData, file_name: &str) -> UploadResult {
    match selected_account(config) {
        Some(account) => upload(job, account, &options_for(job), data, file_name),
        None => UploadResult::error(crate::services::invalid_config("FTP")),
    }
}

/// The settings of an FTP destination instance: the one account as an `FTPAccountList` of one, selected for every kind
/// of data. They merge over the legacy settings (a flat uploader), so the legacy list's other accounts never show
/// through, and the password and passphrase are sealed per list element with an identity fingerprint. The C#-derived
/// `FTPAddress`, `PreviewFtpPath` and `PreviewHttpPath` are dropped: C# never reads them back.
pub fn instance_settings(account: &FtpAccount) -> serde_json::Value {
    let mut a = account.clone();
    for k in ["FTPAddress", "PreviewFtpPath", "PreviewHttpPath"] {
        a.other.remove(k);
    }
    serde_json::json!({
        "FTPAccountList": [a],
        "FTPSelectedImage": 0,
        "FTPSelectedText": 0,
        "FTPSelectedFile": 0,
    })
}

/// The account of an FTP instance's settings ([`instance_settings`]), as stored (credentials sealed or inline).
pub fn instance_account(settings: &serde_json::Value) -> Option<FtpAccount> {
    let first = settings.get("FTPAccountList")?.as_array()?.first()?;
    serde_json::from_value(first.clone()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_link_leads_to_the_folder_the_file_goes_to() {
        for protocol in [FtpProtocol::FTP, FtpProtocol::SFTP] {
            let account = FtpAccount {
                protocol,
                host: Some("example.com".into()),
                sub_folder_path: Some("my shots/é #1".into()),
                http_home_path: Some("cdn.example.com".into()),
                http_home_path_auto_add_sub_folder_path: true,
                ..Default::default()
            };
            let plan = Plan::new(&account, "a b.png").unwrap();
            assert_eq!(plan.remote_path, "my shots/é #1/a b.png");
            assert_eq!(plan.url.to_lowercase(), "http://cdn.example.com/my%20shots/%c3%a9%20%231/a%20b.png", "{protocol:?}");
        }
    }
}
