//! The Remote storage browser's storage (`IRemoteStorageProvider`, `RemoteStorageContracts.cs`): what an Amazon S3
//! bucket or an FTP, FTPS or SFTP account lets the browser do, and the path rules the providers share.
//!
//! Every call blocks until the server answers, so the window runs them off the UI thread. A call made after the
//! job's cancel was set, or that sees it while it works, fails with [`RemoteStorageError::Cancelled`].

use crate::config::AmazonS3Settings;
use crate::ftp::{FtpAccount, FtpProtocol};
use crate::http::Job;
use crate::remote::TransferOptions;
use std::cmp::Ordering;
use sharex_l10n::{tr, uploaders as s};

/// `RemoteStorageProviderCapabilities`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub download: bool,
    pub upload: bool,
    pub rename: bool,
    pub delete: bool,
    pub url: bool,
    pub create_folder: bool,
}

impl Capabilities {
    /// What the S3, FTP and SFTP providers can all do: everything, with upload only while uploads are allowed
    /// (`!SystemOptions.DisableUpload`).
    pub fn all(allow_upload: bool) -> Self {
        Self { download: true, upload: allow_upload, rename: true, delete: true, url: true, create_folder: true }
    }
}

/// `RemoteStorageItem`: a file or folder in a listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteStorageItem {
    pub name: String,
    /// The provider's path of the item, which the provider's other calls take.
    pub path: String,
    pub is_folder: bool,
    /// Bytes, for a file whose size the server told.
    pub size: Option<u64>,
    /// When it last changed, as the server told it.
    pub modified: Option<chrono::DateTime<chrono::FixedOffset>>,
}

/// Why a call failed. The message is for the user and never holds a credential.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteStorageError {
    Cancelled,
    /// `ArgumentException("The name is not valid.")` and the like: refused before anything was sent.
    Invalid(String),
    /// The server refused or the connection failed (`"Listing objects failed."`, `"Connecting to the server failed."`).
    Failed(String),
}

impl std::fmt::Display for RemoteStorageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str(tr(sharex_l10n::tools::VideoTrimmer_Cancelled)),
            Self::Invalid(m) | Self::Failed(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for RemoteStorageError {}

pub type Result<T> = std::result::Result<T, RemoteStorageError>;

/// `IRemoteStorageProvider`.
pub trait RemoteStorageProvider: Send + Sync {
    /// The name in the provider list (`"FTP - name (host:port)"`, `"Amazon S3"`).
    fn display_name(&self) -> String;
    /// The root's name in the folder tree (the account, or the bucket).
    fn root_display_name(&self) -> String;
    /// The root's path (empty for every provider).
    fn root_path(&self) -> String {
        String::new()
    }
    fn capabilities(&self) -> Capabilities;
    /// The path shown in the address box (`ftp://host/folder`, `s3://bucket/prefix/`).
    fn display_path(&self, path: &str) -> String;
    /// The folder above `path`, `None` at the root.
    fn parent_path(&self, path: &str) -> Option<String>;
    /// The folder's files and folders, folders first, each group by name ignoring case.
    fn items(&self, job: &Job, path: &str) -> Result<Vec<RemoteStorageItem>>;
    /// Writes the file's contents to `destination`.
    fn download(&self, job: &Job, item: &RemoteStorageItem, destination: &mut dyn std::io::Write) -> Result<()>;
    /// Uploads `data` as `file_name` into the folder at `directory_path`.
    fn upload(&self, job: &Job, directory_path: &str, file_name: &str, data: &crate::UploadData) -> Result<()>;
    fn create_folder(&self, job: &Job, directory_path: &str, folder_name: &str) -> Result<()>;
    /// Renames the item within its folder.
    fn rename(&self, job: &Job, item: &RemoteStorageItem, new_name: &str) -> Result<()>;
    /// Whether the folder holds anything (the tree shows an expander only then).
    fn has_children(&self, job: &Job, folder: &RemoteStorageItem) -> Result<bool>;
    /// Deletes a file, or a folder with everything in it.
    fn delete(&self, job: &Job, item: &RemoteStorageItem) -> Result<()>;
    /// The item's public URL, for a file whose URL can be built.
    fn url(&self, item: &RemoteStorageItem) -> Option<String>;
}

/// The storage of an FTP, FTPS or SFTP account, by its protocol (`FTPRemoteStorageProvider` or
/// `SFTPRemoteStorageProvider`). `options` carries the timeouts and, for SFTP, the known hosts file.
pub fn ftp_provider(account: FtpAccount, options: TransferOptions, allow_upload: bool) -> Box<dyn RemoteStorageProvider> {
    match account.protocol {
        FtpProtocol::FTP | FtpProtocol::FTPS => Box::new(crate::remote_storage_ftp::FtpStorage::new(account, options, allow_upload)),
        FtpProtocol::SFTP => Box::new(crate::remote_storage_sftp::SftpStorage::new(account, options, allow_upload)),
    }
}

/// The storage of the Amazon S3 bucket (`AmazonS3RemoteStorageProvider`).
pub fn s3_provider(settings: AmazonS3Settings, allow_upload: bool) -> Box<dyn RemoteStorageProvider> {
    Box::new(crate::remote_storage_s3::S3Storage::new(settings, allow_upload))
}

/// `NormalizePath`: `\` as `/`, without a leading or trailing `/`.
pub fn normalize_path(path: &str) -> String {
    path.replace('\\', "/").trim_matches('/').to_string()
}

/// `CombinePath`: `name` in the folder at `directory_path`.
pub fn combine_path(directory_path: &str, name: &str) -> String {
    let directory = normalize_path(directory_path);
    if directory.is_empty() { name.to_string() } else { format!("{directory}/{name}") }
}

/// `GetParentPath` of the FTP and SFTP providers: `None` at the root.
pub fn parent_path(path: &str) -> Option<String> {
    let path = normalize_path(path);
    if path.is_empty() {
        return None;
    }
    Some(path.rfind('/').map(|i| path[..i].to_string()).unwrap_or_default())
}

/// `ToRemotePath`: the absolute server path, `/` for the root.
pub fn to_remote_path(path: &str) -> String {
    format!("/{}", normalize_path(path))
}

/// `ValidateName`: a name for a new file or folder, or a rename. Refused when it is blank, `.`, `..`, or holds a
/// slash.
pub fn validate_name(name: &str) -> Result<()> {
    if name.trim().is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\\') {
        return Err(RemoteStorageError::Invalid(tr(s::RemoteStorage_Name_invalid).into()));
    }
    Ok(())
}

/// `ValidateFile`: the call needs a file, not a folder.
pub fn validate_file(item: &RemoteStorageItem) -> Result<()> {
    if item.is_folder {
        return Err(RemoteStorageError::Invalid(tr(s::RemoteStorage_Requires_file).into()));
    }
    Ok(())
}

/// `ValidateFolder`: the call needs a folder.
pub fn validate_folder(item: &RemoteStorageItem) -> Result<()> {
    if !item.is_folder {
        return Err(RemoteStorageError::Invalid(tr(s::RemoteStorage_Requires_folder).into()));
    }
    Ok(())
}

/// Fails with [`RemoteStorageError::Cancelled`] once the job is cancelled (`ThrowIfCancellationRequested`).
pub fn check_cancelled(job: &Job) -> Result<()> {
    if job.is_cancelled() { Err(RemoteStorageError::Cancelled) } else { Ok(()) }
}

/// `CreateOperationException(action)`: `"<action> failed."`.
pub fn operation_failed(action: &str) -> RemoteStorageError {
    RemoteStorageError::Failed(tr(s::RemoteStorage_Action_failed).replace("{0}", action))
}

/// `OrderByDescending(IsFolder).ThenBy(Name, StringComparer.CurrentCultureIgnoreCase)`.
pub fn sort_items(items: &mut [RemoteStorageItem]) {
    items.sort_by(|a, b| b.is_folder.cmp(&a.is_folder).then_with(|| compare_names(&a.name, &b.name)));
}

/// Names compared ignoring case, then as they are, so the order is stable.
fn compare_names(a: &str, b: &str) -> Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b))
}

/// `name` is not `.` or `..`: an FTP or SFTP listing's own entries are left out (`IsBrowsableItem`).
pub fn is_browsable_name(name: &str) -> bool {
    name != "." && name != ".."
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, is_folder: bool) -> RemoteStorageItem {
        RemoteStorageItem { name: name.into(), path: name.into(), is_folder, size: None, modified: None }
    }

    #[test]
    fn paths_are_normalized_combined_and_split_as_csharp_does() {
        assert_eq!(normalize_path("\\a\\b/"), "a/b");
        assert_eq!(combine_path("", "x"), "x");
        assert_eq!(combine_path("/a/b/", "x"), "a/b/x");
        assert_eq!(parent_path("a/b/c"), Some("a/b".into()));
        assert_eq!(parent_path("a"), Some(String::new()));
        assert_eq!(parent_path("/"), None);
        assert_eq!(to_remote_path(""), "/");
        assert_eq!(to_remote_path("a/b/"), "/a/b");
    }

    #[test]
    fn names_with_slashes_or_dots_are_refused() {
        for bad in ["", "  ", ".", "..", "a/b", "a\\b"] {
            assert!(validate_name(bad).is_err(), "{bad:?}");
        }
        for good in ["a", "a.png", "...", " a "] {
            assert!(validate_name(good).is_ok(), "{good:?}");
        }
    }

    #[test]
    fn folders_come_first_then_names_ignoring_case() {
        let mut items = vec![item("b.png", false), item("Zed", true), item("A.png", false), item("alpha", true)];
        sort_items(&mut items);
        let names: Vec<_> = items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["alpha", "Zed", "A.png", "b.png"]);
    }
}
