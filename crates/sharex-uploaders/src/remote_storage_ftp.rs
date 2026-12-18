//! The Remote storage browser's FTP and FTPS storage (`FTPRemoteStorageProvider.cs`), on the connection code of
//! [`crate::ftp_client`]: the same TLS checks, timeouts and cancel.
//!
//! One connection is kept between calls and checked with a `NOOP` before it is used again; a connection that does not
//! answer is replaced. Paths are absolute on the server (`/folder/file`).

use crate::UploadData;
use crate::ftp::{FtpAccount, FtpProtocol};
use crate::ftp_client::{self, describe, Session, StoreError};
use crate::http::Job;
use crate::remote::{redact, TransferOptions};
use crate::remote_storage::{
    check_cancelled, combine_path, is_browsable_name, normalize_path, operation_failed, parent_path, sort_items, to_remote_path, validate_file, validate_folder,
    validate_name, Capabilities, RemoteStorageError, RemoteStorageItem, RemoteStorageProvider, Result,
};
use std::io::{Read, Write};
use std::sync::Mutex;
use std::time::SystemTime;
use suppaftp::list::{File as ListEntry, ListParser};
use suppaftp::FtpError;
use sharex_l10n::{tr, uploaders as s};

/// The FTP or FTPS account's storage.
pub struct FtpStorage {
    account: FtpAccount,
    options: TransferOptions,
    allow_upload: bool,
    display_name: String,
    root_display_name: String,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    session: Option<Session>,
    /// The server refused `MLSD`: list with `LIST` from now on.
    no_mlsd: bool,
}

/// `"name (host:port)"`, or `"host:port"` for an account without a name: the root's name in the tree.
pub(crate) fn account_label(account: &FtpAccount) -> String {
    let address = format!("{}:{}", account.host(), account.port);
    if account.name().trim().is_empty() { address } else { format!("{} ({address})", account.name()) }
}

/// `GetDisplayPath` of the FTP and SFTP providers: the account's `FTPAddress` and the path.
pub(crate) fn address_path(account: &FtpAccount, normalized: &str) -> String {
    let address = account.ftp_address();
    let address = address.trim_end_matches('/');
    if normalized.is_empty() { format!("{address}/") } else { format!("{address}/{normalized}") }
}

/// `GetUrl` of the FTP and SFTP providers: the account's `GetUriPath` for the file in its folder.
pub(crate) fn file_url(account: &FtpAccount, item: &RemoteStorageItem, parent: &str) -> Option<String> {
    if item.is_folder {
        return None;
    }
    account.uri_path(&item.name, Some(parent)).ok().filter(|u| !u.is_empty())
}

/// What a listing line says, `.` and `..` already left out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub name: String,
    pub kind: EntryKind,
    pub size: u64,
    pub modified: Option<chrono::DateTime<chrono::FixedOffset>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EntryKind {
    File,
    Directory,
    Link,
}

fn entry_from(file: ListEntry) -> Option<Entry> {
    let name = file.name().to_string();
    if !is_browsable_name(&name) || name.is_empty() {
        return None;
    }
    let kind = if file.is_directory() {
        EntryKind::Directory
    } else if file.is_symlink() {
        EntryKind::Link
    } else {
        EntryKind::File
    };
    let modified = file.modified();
    let modified = (modified != SystemTime::UNIX_EPOCH).then(|| chrono::DateTime::<chrono::Utc>::from(modified).fixed_offset());
    Some(Entry { name, kind, size: file.size() as u64, modified })
}

/// An `MLSD` line: the folder's own (`cdir`) and parent (`pdir`) entries are left out.
pub(crate) fn parse_mlsd_line(line: &str) -> Option<Entry> {
    let facts = line.split_once("; ").map_or("", |(f, _)| f);
    let kind = facts.split(';').find_map(|f| f.split_once('=').filter(|(k, _)| k.eq_ignore_ascii_case("type")).map(|(_, v)| v.to_ascii_lowercase()));
    if matches!(kind.as_deref(), Some("cdir" | "pdir")) {
        return None;
    }
    ListParser::parse_mlsd(line).ok().and_then(entry_from)
}

/// A `LIST` line, in the Unix or the DOS format. Lines that are neither (`total 12`) are left out.
pub(crate) fn parse_list_line(line: &str) -> Option<ListEntry> {
    ListParser::parse_posix(line).or_else(|_| ListParser::parse_dos(line)).ok()
}

/// A reply that says the server does not know the command (500 to 504).
fn is_unknown_command(e: &FtpError) -> bool {
    matches!(e, FtpError::UnexpectedResponse(r) if (500..=504).contains(&(r.status as u32)))
}

impl FtpStorage {
    pub fn new(account: FtpAccount, options: TransferOptions, allow_upload: bool) -> Self {
        let protocol = if account.protocol == FtpProtocol::FTPS { "FTPS" } else { "FTP" };
        let root_display_name = account_label(&account);
        Self { display_name: format!("{protocol} - {root_display_name}"), root_display_name, account, options, allow_upload, state: Mutex::default() }
    }

    fn fail(&self, e: &FtpError) -> RemoteStorageError {
        RemoteStorageError::Failed(describe(&self.account, e))
    }

    /// Runs `op` on a logged-in session (the kept one when it still answers), with the job's cancel closing the
    /// sockets. A cancelled session is not kept.
    fn with_session<T>(&self, job: &Job, op: impl FnOnce(&Self, &mut Session, &mut bool) -> Result<T>) -> Result<T> {
        check_cancelled(job)?;
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        // A kept session is used again only when it still answers.
        let kept = state.session.take().and_then(|mut s| s.ftp.noop().is_ok().then_some(s));
        let mut session = match kept {
            Some(s) => s,
            None => match ftp_client::connect(&self.account, &self.options, job) {
                Ok(s) => s,
                Err(_) if job.is_cancelled() => return Err(RemoteStorageError::Cancelled),
                Err(e) => return Err(RemoteStorageError::Failed(redact(&self.account, &e))),
            },
        };
        let result = {
            let _watch = session.watch_cancel(job);
            op(self, &mut session, &mut state.no_mlsd)
        };
        session.sockets.release_data();
        if job.is_cancelled() {
            // The cancel closed the sockets: the session is gone.
            return Err(RemoteStorageError::Cancelled);
        }
        // Kept after a refusal too (a missing file): the next call checks it with NOOP first.
        state.session = Some(session);
        result
    }

    /// The folder's entries (`GetListing`): `MLSD`, or `LIST` on a server without it.
    fn list(&self, session: &mut Session, no_mlsd: &mut bool, remote_path: &str) -> Result<Vec<Entry>> {
        if !*no_mlsd {
            match session.ftp.mlsd(Some(remote_path)) {
                Ok(lines) => return Ok(lines.iter().filter_map(|l| parse_mlsd_line(l)).collect()),
                Err(e) if is_unknown_command(&e) => *no_mlsd = true,
                Err(e) => return Err(self.fail(&e)),
            }
        }
        let lines = session.ftp.list(Some(remote_path)).map_err(|e| self.fail(&e))?;
        Ok(lines.iter().filter_map(|l| parse_list_line(l)).filter_map(entry_from).collect())
    }

    /// `DeleteDirectory`: everything in the folder, then the folder.
    fn delete_folder(&self, job: &Job, session: &mut Session, no_mlsd: &mut bool, remote_path: &str) -> Result<()> {
        let name = remote_path.rsplit('/').next().unwrap_or("");
        if !is_browsable_name(name) {
            return Ok(());
        }
        for entry in self.list(session, no_mlsd, remote_path)? {
            check_cancelled(job)?;
            let child = format!("{}/{}", remote_path.trim_end_matches('/'), entry.name);
            if entry.kind == EntryKind::Directory {
                self.delete_folder(job, session, no_mlsd, &child)?;
            } else {
                session.ftp.rm(&child).map_err(|e| self.fail(&e))?;
            }
        }
        session.ftp.rmdir(remote_path).map_err(|e| self.fail(&e))
    }
}

impl RemoteStorageProvider for FtpStorage {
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
        address_path(&self.account, &normalize_path(path))
    }

    fn parent_path(&self, path: &str) -> Option<String> {
        parent_path(path)
    }

    fn items(&self, job: &Job, path: &str) -> Result<Vec<RemoteStorageItem>> {
        let directory = normalize_path(path);
        self.with_session(job, |this, session, no_mlsd| {
            let mut items: Vec<RemoteStorageItem> = this
                .list(session, no_mlsd, &to_remote_path(&directory))?
                .into_iter()
                // `IsBrowsableItem`: files and folders, not links.
                .filter(|e| e.kind != EntryKind::Link)
                .map(|e| RemoteStorageItem {
                    path: combine_path(&directory, &e.name),
                    is_folder: e.kind == EntryKind::Directory,
                    size: (e.kind == EntryKind::File).then_some(e.size),
                    modified: e.modified,
                    name: e.name,
                })
                .collect();
            sort_items(&mut items);
            Ok(items)
        })
    }

    fn download(&self, job: &Job, item: &RemoteStorageItem, destination: &mut dyn Write) -> Result<()> {
        validate_file(item)?;
        let remote = to_remote_path(&item.path);
        self.with_session(job, |this, session, _| {
            let mut stream = session.ftp.retr_as_stream(&remote).map_err(|e| this.fail(&e))?;
            session.track_data(stream.get_ref().get_ref(), this.options.timeout);
            let mut buffer = vec![0u8; crate::http::buffer_size()];
            loop {
                check_cancelled(job)?;
                let n = match stream.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        check_cancelled(job)?;
                        return Err(RemoteStorageError::Failed(tr(s::RemoteStorage_Download_failed).replace("{0}", &e.to_string())));
                    }
                };
                destination.write_all(&buffer[..n]).map_err(|e| RemoteStorageError::Failed(tr(s::RemoteStorage_File_not_written).replace("{0}", &e.to_string())))?;
            }
            session.sockets.release_data();
            stream.finish().map_err(|e| this.fail(&e))
        })
    }

    fn upload(&self, job: &Job, directory_path: &str, file_name: &str, data: &UploadData) -> Result<()> {
        if !self.allow_upload {
            return Err(RemoteStorageError::Invalid(tr(s::RemoteStorage_Upload_disabled).into()));
        }
        validate_name(file_name)?;
        let remote = to_remote_path(&combine_path(&normalize_path(directory_path), file_name));
        self.with_session(job, |this, session, _| match session.store(job, &this.account, this.options.timeout, &remote, data) {
            Ok(()) => Ok(()),
            Err(StoreError::Cancelled) => Err(RemoteStorageError::Cancelled),
            Err(StoreError::Failed(e)) => Err(RemoteStorageError::Failed(e)),
        })
    }

    fn create_folder(&self, job: &Job, directory_path: &str, folder_name: &str) -> Result<()> {
        validate_name(folder_name)?;
        let remote = to_remote_path(&combine_path(&normalize_path(directory_path), folder_name));
        self.with_session(job, |this, session, _| {
            session.ftp.mkdir(&remote).map_err(|e| {
                // `FTP.CreateDirectory` logs the reason and says only that it failed.
                log::debug!("FTP folder {remote} not created: {}", describe(&this.account, &e));
                operation_failed(tr(s::RemoteStorage_Creating_folder))
            })
        })
    }

    fn rename(&self, job: &Job, item: &RemoteStorageItem, new_name: &str) -> Result<()> {
        validate_name(new_name)?;
        let parent = parent_path(&item.path).unwrap_or_default();
        let (from, to) = (to_remote_path(&item.path), to_remote_path(&combine_path(&parent, new_name)));
        self.with_session(job, |this, session, _| session.ftp.rename(&from, &to).map_err(|e| this.fail(&e)))
    }

    fn has_children(&self, job: &Job, folder: &RemoteStorageItem) -> Result<bool> {
        validate_folder(folder)?;
        let remote = to_remote_path(&folder.path);
        // `GetListing(...).Any(IsBrowsableItem)`: a link alone does not count.
        self.with_session(job, |this, session, no_mlsd| Ok(this.list(session, no_mlsd, &remote)?.iter().any(|e| e.kind != EntryKind::Link)))
    }

    fn delete(&self, job: &Job, item: &RemoteStorageItem) -> Result<()> {
        let remote = to_remote_path(&item.path);
        self.with_session(job, |this, session, no_mlsd| {
            if item.is_folder {
                this.delete_folder(job, session, no_mlsd, &remote)
            } else {
                session.ftp.rm(&remote).map_err(|e| this.fail(&e))
            }
        })
    }

    fn url(&self, item: &RemoteStorageItem) -> Option<String> {
        file_url(&self.account, item, &parent_path(&item.path).unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(name: &str) -> FtpAccount {
        FtpAccount { name: Some(name.into()), host: Some("example.com".into()), port: 2121, ..Default::default() }
    }

    #[test]
    fn names_and_paths_are_the_csharp_ones() {
        let s = FtpStorage::new(account("Home"), TransferOptions::default(), true);
        assert_eq!(s.display_name(), "FTP - Home (example.com:2121)");
        assert_eq!(s.root_display_name(), "Home (example.com:2121)");
        assert_eq!(s.display_path(""), "ftp://example.com:2121/");
        assert_eq!(s.display_path("\\a\\b/"), "ftp://example.com:2121/a/b");
        assert_eq!(s.parent_path("a/b"), Some("a".into()));
        assert_eq!(s.parent_path("a"), Some(String::new()));
        assert_eq!(s.parent_path(""), None);
        assert_eq!(s.capabilities(), Capabilities::all(true));
        let ftps = FtpStorage::new(FtpAccount { protocol: FtpProtocol::FTPS, ..account("  ") }, TransferOptions::default(), false);
        assert_eq!(ftps.display_name(), "FTPS - example.com:2121");
        assert!(!ftps.capabilities().upload);
    }

    #[test]
    fn mlsd_lines_leave_out_the_folder_itself_and_its_parent() {
        assert_eq!(parse_mlsd_line("type=cdir;modify=20260101000000; /pub"), None);
        assert_eq!(parse_mlsd_line("type=pdir;modify=20260101000000; /"), None);
        let dir = parse_mlsd_line("type=dir;modify=20260102030405; pics").unwrap();
        assert_eq!((dir.name.as_str(), dir.kind), ("pics", EntryKind::Directory));
        assert_eq!(dir.modified.unwrap().to_rfc3339(), "2026-01-02T03:04:05+00:00");
        let file = parse_mlsd_line("type=file;size=42;modify=20260102030405; a b.png").unwrap();
        assert_eq!((file.name.as_str(), file.kind, file.size), ("a b.png", EntryKind::File, 42));
        assert_eq!(parse_mlsd_line("type=link; ln").unwrap().kind, EntryKind::Link);
        assert_eq!(parse_mlsd_line("type=dir; ..").map(|e| e.name), None);
    }

    #[test]
    fn list_lines_in_unix_and_dos_formats_are_read() {
        let f = entry_from(parse_list_line("-rw-r--r-- 1 user group 1234 Nov 5 13:46 example.txt").unwrap()).unwrap();
        assert_eq!((f.name.as_str(), f.kind, f.size), ("example.txt", EntryKind::File, 1234));
        let d = entry_from(parse_list_line("drwxr-xr-x 2 user group 4096 Nov 5 2020 folder").unwrap()).unwrap();
        assert_eq!(d.kind, EntryKind::Directory);
        let l = entry_from(parse_list_line("lrwxrwxrwx 1 user group 4 Nov 5 2020 link -> folder").unwrap()).unwrap();
        assert_eq!(l.kind, EntryKind::Link);
        let dos = entry_from(parse_list_line("10-19-20  03:19PM       <DIR>          pub").unwrap()).unwrap();
        assert_eq!((dos.name.as_str(), dos.kind), ("pub", EntryKind::Directory));
        assert!(parse_list_line("total 12").is_none());
        assert!(entry_from(parse_list_line("drwxr-xr-x 2 user group 4096 Nov 5 2020 ..").unwrap()).is_none());
    }
}
