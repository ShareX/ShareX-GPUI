//! The Remote storage browser's SFTP storage (`SFTPRemoteStorageProvider.cs`), on the connection code of
//! [`crate::sftp`]: the same host key trust (the known hosts file of [`TransferOptions`]), timeouts and cancel.
//!
//! One connection is kept between calls, on the provider's own single-threaded runtime, and checked before it is used
//! again; a connection that does not answer is replaced. Paths are relative to the login folder, as in C#: the root is
//! `.`, a folder `a/b`.

use crate::ftp::FtpAccount;
use crate::http::Job;
use crate::remote::{redact, TransferOptions};
use crate::remote_storage_ftp::{account_label, address_path, file_url};
use crate::remote_storage::{
    check_cancelled, sort_items, validate_file, validate_folder, validate_name, Capabilities, RemoteStorageError, RemoteStorageItem, RemoteStorageProvider, Result,
};
use crate::sftp::{run_on, runtime, SftpConnection};
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::SftpSession;
use std::io::Write;
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use sharex_l10n::{tr, uploaders as s};

/// The SFTP account's storage.
pub struct SftpStorage {
    account: FtpAccount,
    options: TransferOptions,
    allow_upload: bool,
    display_name: String,
    root_display_name: String,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    runtime: Option<tokio::runtime::Runtime>,
    connection: Option<SftpConnection>,
}

/// Why an operation stopped.
enum OpError {
    Cancelled,
    Failed(String),
}

/// `NormalizePath` of the SFTP provider: without a leading or trailing `/`.
pub(crate) fn normalize(path: &str) -> String {
    path.trim_matches('/').to_string()
}

/// `CombinePath`.
pub(crate) fn combine(directory_path: &str, name: &str) -> String {
    let directory = normalize(directory_path);
    if directory.is_empty() { name.to_string() } else { format!("{directory}/{name}") }
}

/// `ToRemotePath`: the path relative to the login folder, `.` for the root.
pub(crate) fn to_remote(path: &str) -> String {
    let path = normalize(path);
    if path.is_empty() { ".".into() } else { path }
}

fn text(s: &russh_sftp::protocol::SftpString) -> String {
    String::from_utf8_lossy(s.as_bytes()).into_owned()
}

fn failed(action: &str, e: &SftpError) -> OpError {
    OpError::Failed(tr(s::RemoteStorage_Action_failed_detail).replace("{0}", action).replace("{1}", &e.to_string()))
}

fn stop_if_cancelled(job: &Job) -> std::result::Result<(), OpError> {
    if job.is_cancelled() { Err(OpError::Cancelled) } else { Ok(()) }
}

impl SftpStorage {
    pub fn new(account: FtpAccount, options: TransferOptions, allow_upload: bool) -> Self {
        let root_display_name = account_label(&account);
        Self { display_name: format!("SFTP - {root_display_name}"), root_display_name, account, options, allow_upload, state: Mutex::default() }
    }

    /// Runs `op` on a connected SFTP session (the kept one when it still answers). A cancel drops the work at once,
    /// and the connection with it.
    fn call<T>(&self, job: &Job, op: impl AsyncFnOnce(&SftpSession) -> std::result::Result<T, OpError>) -> Result<T> {
        check_cancelled(job)?;
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.runtime.is_none() {
            state.runtime = Some(runtime().map_err(RemoteStorageError::Failed)?);
        }
        let kept = state.connection.take();
        let State { runtime, connection } = &mut *state;
        let rt = runtime.as_ref().expect("the runtime was just made");
        let (account, options) = (&self.account, &self.options);
        let work = async move {
            let conn = match kept {
                Some(c) if !c.is_closed() && Self::answers(&c, options.timeout).await => c,
                other => {
                    if let Some(c) = other {
                        c.close().await;
                    }
                    match SftpConnection::open(account, options).await {
                        Ok(c) => c,
                        Err(e) => return (Err(OpError::Failed(e)), None),
                    }
                }
            };
            // The connection is kept after a refusal too (a missing file): the next call checks it first.
            (op(&conn.sftp).await, Some(conn))
        };
        let (result, conn) = match run_on(rt, job, work).map_err(RemoteStorageError::Failed)? {
            Some(done) => done,
            None => return Err(RemoteStorageError::Cancelled),
        };
        if !job.is_cancelled() {
            *connection = conn;
        }
        match result {
            _ if job.is_cancelled() => Err(RemoteStorageError::Cancelled),
            Err(OpError::Cancelled) => Err(RemoteStorageError::Cancelled),
            Err(OpError::Failed(m)) => Err(RemoteStorageError::Failed(redact(&self.account, &m))),
            Ok(value) => Ok(value),
        }
    }

    /// Whether a kept connection still answers, within a few seconds.
    async fn answers(conn: &SftpConnection, timeout: Duration) -> bool {
        matches!(tokio::time::timeout(timeout.min(Duration::from_secs(5)), conn.sftp.canonicalize(".")).await, Ok(Ok(_)))
    }
}

impl Drop for SftpStorage {
    fn drop(&mut self) {
        let state = self.state.get_mut().unwrap_or_else(|e| e.into_inner());
        if let Some(rt) = state.runtime.take() {
            // The connection's tasks live on this runtime: drop it inside the runtime, then stop the runtime without
            // waiting, so the provider can be dropped anywhere, an async context included.
            {
                let _inside = rt.enter();
                drop(state.connection.take());
            }
            rt.shutdown_background();
        }
    }
}

impl RemoteStorageProvider for SftpStorage {
    fn display_name(&self) -> String {
        self.display_name.clone()
    }

    fn root_display_name(&self) -> String {
        self.root_display_name.clone()
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::all(self.allow_upload)
    }

    fn display_path(&self, path: &str) -> String {
        address_path(&self.account, &normalize(path))
    }

    fn parent_path(&self, path: &str) -> Option<String> {
        let path = normalize(path);
        if path.is_empty() {
            return None;
        }
        Some(path.rfind('/').map(|i| path[..i].to_string()).unwrap_or_default())
    }

    fn items(&self, job: &Job, path: &str) -> Result<Vec<RemoteStorageItem>> {
        let directory = normalize(path);
        let remote = to_remote(&directory);
        self.call(job, async |sftp| {
            let entries = sftp.read_dir(remote.clone()).await.map_err(|e| failed(tr(s::RemoteStorage_Listing_folder), &e))?;
            let mut items: Vec<RemoteStorageItem> = entries
                .map(|entry| {
                    let name = text(&entry.file_name());
                    let meta = entry.metadata();
                    // Read from the listing, as `lstat` sees it: a link is never a folder.
                    let is_folder = meta.is_dir();
                    RemoteStorageItem {
                        path: combine(&directory, &name),
                        is_folder,
                        size: (!is_folder).then(|| meta.len()),
                        modified: meta.mtime.and_then(|t| chrono::DateTime::from_timestamp(i64::from(t), 0)).map(|t| t.fixed_offset()),
                        name,
                    }
                })
                .collect();
            sort_items(&mut items);
            Ok(items)
        })
    }

    fn download(&self, job: &Job, item: &RemoteStorageItem, destination: &mut dyn Write) -> Result<()> {
        validate_file(item)?;
        let remote = to_remote(&item.path);
        self.call(job, async |sftp| {
            let mut file = sftp.open(remote.clone()).await.map_err(|e| failed(tr(s::RemoteStorage_Opening_file), &e))?;
            let mut buffer = vec![0u8; crate::http::buffer_size()];
            loop {
                stop_if_cancelled(job)?;
                let n = file.read(&mut buffer).await.map_err(|e| OpError::Failed(tr(s::RemoteStorage_Download_failed).replace("{0}", &e.to_string())))?;
                if n == 0 {
                    break;
                }
                destination.write_all(&buffer[..n]).map_err(|e| OpError::Failed(tr(s::RemoteStorage_File_not_written).replace("{0}", &e.to_string())))?;
            }
            let _ = file.close().await;
            Ok(())
        })
    }

    fn upload(&self, job: &Job, directory_path: &str, file_name: &str, data: &crate::UploadData) -> Result<()> {
        if !self.allow_upload {
            return Err(RemoteStorageError::Invalid(tr(s::RemoteStorage_Upload_disabled).into()));
        }
        validate_name(file_name)?;
        let remote = to_remote(&combine(&normalize(directory_path), file_name));
        self.call(job, async |sftp| {
            use tokio::io::AsyncWriteExt;
            // `canOverride: true`: an existing file is replaced.
            let upload_failed = |e: std::io::Error| OpError::Failed(tr(s::RemoteTransfer_Upload_failed).replace("{0}", &e.to_string()));
            let mut reader = data.reader().map_err(upload_failed)?;
            let mut file = sftp.create(remote.clone()).await.map_err(|e| failed(tr(s::RemoteStorage_Creating_file), &e))?;
            let mut buffer = vec![0u8; crate::http::buffer_size()];
            loop {
                stop_if_cancelled(job)?;
                let n = std::io::Read::read(&mut reader, &mut buffer).map_err(upload_failed)?;
                if n == 0 {
                    break;
                }
                file.write_all(&buffer[..n]).await.map_err(upload_failed)?;
            }
            file.flush().await.map_err(|e| OpError::Failed(tr(s::RemoteTransfer_Upload_failed).replace("{0}", &e.to_string())))?;
            file.close().await.map_err(|e| OpError::Failed(tr(s::RemoteTransfer_Upload_not_completed).replace("{0}", &e.to_string())))?;
            Ok(())
        })
    }

    fn create_folder(&self, job: &Job, directory_path: &str, folder_name: &str) -> Result<()> {
        validate_name(folder_name)?;
        let remote = to_remote(&combine(&normalize(directory_path), folder_name));
        self.call(job, async |sftp| sftp.create_dir(remote.clone()).await.map_err(|e| failed(tr(s::RemoteStorage_Creating_folder), &e)))
    }

    fn rename(&self, job: &Job, item: &RemoteStorageItem, new_name: &str) -> Result<()> {
        validate_name(new_name)?;
        let parent = self.parent_path(&item.path).unwrap_or_default();
        let (from, to) = (to_remote(&item.path), to_remote(&combine(&parent, new_name)));
        self.call(job, async |sftp| sftp.rename(from.clone(), to.clone()).await.map_err(|e| failed(&tr(s::RemoteStorage_Renaming_named).replace("{0}", &item.name), &e)))
    }

    fn has_children(&self, job: &Job, folder: &RemoteStorageItem) -> Result<bool> {
        validate_folder(folder)?;
        let remote = to_remote(&folder.path);
        // `read_dir` leaves out `.` and `..` (`DirectoryHasItemsAsync`).
        self.call(job, async |sftp| Ok(sftp.read_dir(remote.clone()).await.map_err(|e| failed(tr(s::RemoteStorage_Listing_folder), &e))?.next().is_some()))
    }

    fn delete(&self, job: &Job, item: &RemoteStorageItem) -> Result<()> {
        if !item.is_folder {
            let remote = to_remote(&item.path);
            return self.call(job, async |sftp| sftp.remove_file(remote.clone()).await.map_err(|e| failed(tr(s::RemoteStorage_Deleting_file), &e)));
        }
        let root = normalize(&item.path);
        // `DeleteDirectoryAsync`, without recursion: a folder's files go first, then its folders, then the folder.
        self.call(job, async |sftp| {
            let mut stack = vec![(root.clone(), false)];
            while let Some((dir, emptied)) = stack.pop() {
                stop_if_cancelled(job)?;
                if emptied {
                    sftp.remove_dir(to_remote(&dir)).await.map_err(|e| failed(tr(s::RemoteStorage_Deleting_folder), &e))?;
                    continue;
                }
                stack.push((dir.clone(), true));
                for entry in sftp.read_dir(to_remote(&dir)).await.map_err(|e| failed(tr(s::RemoteStorage_Listing_folder), &e))? {
                    stop_if_cancelled(job)?;
                    let child = combine(&dir, &text(&entry.file_name()));
                    if entry.metadata().is_dir() {
                        stack.push((child, false));
                    } else {
                        sftp.remove_file(to_remote(&child)).await.map_err(|e| failed(tr(s::RemoteStorage_Deleting_file), &e))?;
                    }
                }
            }
            Ok(())
        })
    }

    fn url(&self, item: &RemoteStorageItem) -> Option<String> {
        file_url(&self.account, item, &self.parent_path(&item.path).unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ftp::FtpProtocol;

    #[test]
    fn names_and_paths_are_the_csharp_ones() {
        let account = FtpAccount { protocol: FtpProtocol::SFTP, name: Some("Box".into()), host: Some("example.com".into()), port: 22, ..Default::default() };
        let s = SftpStorage::new(account, TransferOptions::default(), true);
        assert_eq!(s.display_name(), "SFTP - Box (example.com:22)");
        assert_eq!(s.root_display_name(), "Box (example.com:22)");
        assert_eq!(s.display_path("/"), "sftp://example.com:22/");
        assert_eq!(s.display_path("/a/b/"), "sftp://example.com:22/a/b");
        assert_eq!(s.parent_path("a/b"), Some("a".into()));
        assert_eq!(s.parent_path("a"), Some(String::new()));
        assert_eq!(s.parent_path("/"), None);
        assert_eq!(to_remote(""), ".");
        assert_eq!(to_remote("/a/b/"), "a/b");
        assert_eq!(combine("", "x"), "x");
        assert_eq!(combine("a/", "x"), "a/x");
    }
}
