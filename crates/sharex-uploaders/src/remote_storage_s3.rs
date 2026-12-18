//! The Remote storage browser's Amazon S3 storage (`AmazonS3RemoteStorageProvider.cs`), on the signed requests of
//! [`crate::s3`].
//!
//! A path is a key prefix: a folder is `a/b/` (the root is empty) and a file is its object key `a/b/c.png`. A folder
//! exists through the objects under it or an empty marker object `a/b/`; renaming copies every object and deletes the
//! old ones.

use crate::UploadData;
use crate::config::AmazonS3Settings;
use crate::http::Job;
use crate::remote_storage::{
    check_cancelled, operation_failed, sort_items, validate_file, validate_folder, validate_name, Capabilities, RemoteStorageError, RemoteStorageItem, RemoteStorageProvider, Result,
};
use crate::s3::{self, S3ObjectInfo};
use std::collections::HashMap;
use std::io::Write;
use sharex_l10n::{tr, uploaders as s};

/// The bucket's storage.
pub struct S3Storage {
    settings: AmazonS3Settings,
    allow_upload: bool,
}

/// `NormalizeDirectoryPath`: `\` as `/`, without a leading `/`, and with one trailing `/` unless it is the root.
pub fn normalize_directory_path(path: &str) -> String {
    let path = path.replace('\\', "/");
    let path = path.trim_matches('/');
    if path.is_empty() { String::new() } else { format!("{path}/") }
}

/// `GetFileParentPath`: the prefix of a file's folder, with its trailing `/`.
fn file_parent_path(path: &str) -> String {
    path.rfind('/').map(|i| path[..=i].to_string()).unwrap_or_default()
}

/// The browsable entries of a `ListObjectsV2` listing of `prefix` with the `/` delimiter (`GetItemsAsync`): each
/// direct child once, a folder from its common prefix or its marker object, a file from its object.
pub fn items_from_listing(prefix: &str, objects: &[S3ObjectInfo]) -> Vec<RemoteStorageItem> {
    let mut items: HashMap<String, RemoteStorageItem> = HashMap::new();
    for object in objects {
        let Some(relative) = object.key.strip_prefix(prefix).filter(|r| !r.is_empty()) else {
            continue;
        };
        let name = relative.trim_end_matches('/');
        if name.is_empty() || name.contains('/') {
            continue;
        }
        let is_folder = object.is_folder || object.key.ends_with('/');
        let path = if is_folder { normalize_directory_path(&object.key) } else { object.key.clone() };
        let modified = if is_folder { None } else { object.last_modified.as_deref().and_then(parse_modified) };
        let item = RemoteStorageItem { name: name.to_string(), path: path.clone(), is_folder, size: if is_folder { None } else { object.size }, modified };
        match items.get(&path) {
            Some(existing) if !(existing.modified.is_none() && item.modified.is_some()) => {}
            _ => {
                items.insert(path, item);
            }
        }
    }
    let mut items: Vec<_> = items.into_values().collect();
    sort_items(&mut items);
    items
}

/// `DateTimeOffset.TryParse(..., AssumeUniversal)` of a `LastModified` (`2026-11-20T10:00:00.000Z`).
fn parse_modified(text: &str) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    let text = text.trim();
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .or_else(|| chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f").ok().map(|t| t.and_utc().fixed_offset()))
}

impl S3Storage {
    pub fn new(settings: AmazonS3Settings, allow_upload: bool) -> Self {
        Self { settings, allow_upload }
    }

    fn bucket(&self) -> &str {
        self.settings.bucket.as_deref().unwrap_or("")
    }

    /// `CreateOperationException`: the request's error report, or `"<action> failed."` without one. A cancelled job
    /// is a cancel.
    fn failure(&self, job: &Job, action: &str, detail: String) -> RemoteStorageError {
        if job.is_cancelled() {
            RemoteStorageError::Cancelled
        } else if detail.trim().is_empty() {
            operation_failed(action)
        } else {
            RemoteStorageError::Failed(detail)
        }
    }

    fn list(&self, job: &Job, prefix: &str, delimiter: &str, max_keys: Option<u32>, action: &str) -> Result<Vec<S3ObjectInfo>> {
        check_cancelled(job)?;
        s3::list_objects_max(job, &self.settings, prefix, delimiter, max_keys).map_err(|e| self.failure(job, action, e))
    }

    fn copy(&self, job: &Job, source: &str, destination: &str, action: &str) -> Result<()> {
        check_cancelled(job)?;
        s3::copy_object(job, &self.settings, source, destination).map_err(|e| self.failure(job, action, e))
    }

    fn delete_object(&self, job: &Job, key: &str, action: &str) -> Result<()> {
        check_cancelled(job)?;
        s3::delete_object(job, &self.settings, key).map_err(|e| self.failure(job, action, e))
    }

    /// Deletes what a failed rename already copied, even when the job was cancelled (`CancellationToken.None`), through
    /// the job's proxy.
    fn undo_copies(&self, job: &Job, keys: &[String]) {
        let job = Job { cancel: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)), ..job.without_progress() };
        for key in keys {
            if let Err(e) = s3::delete_object(&job, &self.settings, key) {
                log::warn!("S3 rename: the copy {key} could not be removed: {}", crate::http::log_line(&e));
            }
        }
    }

    /// `RenameFolderAsync`: every object under the prefix is copied to the new prefix, then the old ones deleted. A
    /// copy that fails removes the copies made so far.
    fn rename_folder(&self, job: &Job, source_prefix: &str, destination_prefix: &str) -> Result<()> {
        let objects: Vec<String> = self.list(job, source_prefix, "", None, tr(s::RemoteStorage_Listing_folder_contents))?.into_iter().filter(|o| !o.is_folder).map(|o| o.key).collect();
        let mut copied = Vec::new();
        for key in &objects {
            let destination = format!("{destination_prefix}{}", &key[source_prefix.len().min(key.len())..]);
            if let Err(e) = self.copy(job, key, &destination, &tr(s::RemoteStorage_Renaming_named).replace("{0}", key)) {
                self.undo_copies(job, &copied);
                return Err(e);
            }
            copied.push(destination);
        }
        for key in &objects {
            self.delete_object(job, key, &tr(s::RemoteStorage_Removing_original_named).replace("{0}", key))?;
        }
        Ok(())
    }
}

impl RemoteStorageProvider for S3Storage {
    fn display_name(&self) -> String {
        "Amazon S3".into()
    }

    fn root_display_name(&self) -> String {
        self.bucket().to_string()
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::all(self.allow_upload)
    }

    fn display_path(&self, path: &str) -> String {
        format!("s3://{}/{}", self.bucket(), normalize_directory_path(path))
    }

    fn parent_path(&self, path: &str) -> Option<String> {
        let path = normalize_directory_path(path);
        if path.is_empty() {
            return None;
        }
        let without_slash = path.trim_end_matches('/');
        Some(without_slash.rfind('/').map(|i| without_slash[..=i].to_string()).unwrap_or_default())
    }

    fn items(&self, job: &Job, path: &str) -> Result<Vec<RemoteStorageItem>> {
        let prefix = normalize_directory_path(path);
        let objects = self.list(job, &prefix, "/", None, tr(s::RemoteStorage_Listing_objects))?;
        check_cancelled(job)?;
        Ok(items_from_listing(&prefix, &objects))
    }

    fn download(&self, job: &Job, item: &RemoteStorageItem, destination: &mut dyn Write) -> Result<()> {
        validate_file(item)?;
        check_cancelled(job)?;
        s3::download_object(job, &self.settings, &item.path, destination).map_err(|e| self.failure(job, tr(s::RemoteStorage_Downloading_object), e))?;
        check_cancelled(job)
    }

    fn upload(&self, job: &Job, directory_path: &str, file_name: &str, data: &UploadData) -> Result<()> {
        if !self.allow_upload {
            return Err(RemoteStorageError::Invalid(tr(s::RemoteStorage_Upload_disabled).into()));
        }
        validate_name(file_name)?;
        check_cancelled(job)?;
        let key = format!("{}{file_name}", normalize_directory_path(directory_path));
        s3::upload_object(job, &self.settings, &key, data.clone()).map_err(|e| self.failure(job, tr(s::RemoteStorage_Uploading_object), e))?;
        check_cancelled(job)
    }

    fn create_folder(&self, job: &Job, directory_path: &str, folder_name: &str) -> Result<()> {
        validate_name(folder_name)?;
        check_cancelled(job)?;
        let key = format!("{}{folder_name}/", normalize_directory_path(directory_path));
        s3::upload_object(job, &self.settings, &key, UploadData::from(Vec::new())).map_err(|e| self.failure(job, tr(s::RemoteStorage_Creating_folder), e))?;
        check_cancelled(job)
    }

    fn rename(&self, job: &Job, item: &RemoteStorageItem, new_name: &str) -> Result<()> {
        validate_name(new_name)?;
        if item.is_folder {
            let parent = self.parent_path(&item.path).unwrap_or_default();
            return self.rename_folder(job, &normalize_directory_path(&item.path), &normalize_directory_path(&format!("{parent}{new_name}")));
        }
        let destination = format!("{}{new_name}", file_parent_path(&item.path));
        self.copy(job, &item.path, &destination, tr(s::RemoteStorage_Renaming_object))?;
        if let Err(e) = self.delete_object(job, &item.path, tr(s::RemoteStorage_Removing_original)) {
            self.undo_copies(job, std::slice::from_ref(&destination));
            return Err(e);
        }
        Ok(())
    }

    fn has_children(&self, job: &Job, folder: &RemoteStorageItem) -> Result<bool> {
        validate_folder(folder)?;
        let prefix = normalize_directory_path(&folder.path);
        let objects = self.list(job, &prefix, "", Some(2), tr(s::RemoteStorage_Checking_folder_contents))?;
        Ok(objects.iter().any(|o| o.key != prefix))
    }

    fn delete(&self, job: &Job, item: &RemoteStorageItem) -> Result<()> {
        if !item.is_folder {
            return self.delete_object(job, &item.path, tr(s::RemoteStorage_Deleting_object));
        }
        let objects = self.list(job, &normalize_directory_path(&item.path), "", None, tr(s::RemoteStorage_Listing_folder_contents))?;
        for object in objects.iter().filter(|o| !o.is_folder) {
            self.delete_object(job, &object.key, &tr(s::RemoteStorage_Deleting_named).replace("{0}", &object.key))?;
        }
        Ok(())
    }

    fn url(&self, item: &RemoteStorageItem) -> Option<String> {
        if item.is_folder {
            return None;
        }
        Some(s3::generate_url(&self.settings, &item.path)).filter(|u| !u.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(key: &str, is_folder: bool, modified: Option<&str>) -> S3ObjectInfo {
        S3ObjectInfo { key: key.into(), is_folder, size: (!is_folder).then_some(7), last_modified: modified.map(str::to_string) }
    }

    fn storage() -> S3Storage {
        S3Storage::new(AmazonS3Settings { endpoint: Some("s3.amazonaws.com".into()), bucket: Some("bkt".into()), ..Default::default() }, true)
    }

    #[test]
    fn prefixes_end_with_a_slash_and_the_parent_is_the_prefix_above() {
        assert_eq!(normalize_directory_path(""), "");
        assert_eq!(normalize_directory_path("/"), "");
        assert_eq!(normalize_directory_path("\\a\\b"), "a/b/");
        assert_eq!(normalize_directory_path("a/b/"), "a/b/");
        let s = storage();
        assert_eq!(s.display_name(), "Amazon S3");
        assert_eq!(s.root_display_name(), "bkt");
        assert_eq!(s.display_path(""), "s3://bkt/");
        assert_eq!(s.display_path("a/b"), "s3://bkt/a/b/");
        assert_eq!(s.parent_path("a/b/"), Some("a/".into()));
        assert_eq!(s.parent_path("a/"), Some(String::new()));
        assert_eq!(s.parent_path(""), None);
        assert_eq!(file_parent_path("a/b/c.png"), "a/b/");
        assert_eq!(file_parent_path("c.png"), "");
    }

    #[test]
    fn a_listing_gives_each_direct_child_once_folders_first() {
        let objects = [
            object("shots/2026/", true, None),
            // The folder's own marker and a marker of a child folder.
            object("shots/", false, Some("2026-01-01T00:00:00Z")),
            object("shots/old/", false, Some("2026-01-01T00:00:00Z")),
            object("shots/b.png", false, Some("2026-11-20T10:00:00.000Z")),
            object("shots/A.png", false, None),
            // Not under the prefix, or deeper: left out.
            object("other/x.png", false, None),
            object("shots/2026/deep.png", false, None),
            object("shots/2026/", false, Some("2026-02-02T00:00:00Z")),
        ];
        let items = items_from_listing("shots/", &objects);
        let names: Vec<_> = items.iter().map(|i| (i.name.as_str(), i.path.as_str(), i.is_folder)).collect();
        assert_eq!(names, [("2026", "shots/2026/", true), ("old", "shots/old/", true), ("A.png", "shots/A.png", false), ("b.png", "shots/b.png", false)]);
        // Folders carry no size or time, files theirs.
        assert!(items[0].size.is_none() && items[0].modified.is_none());
        assert_eq!(items[3].size, Some(7));
        assert_eq!(items[3].modified.unwrap().to_rfc3339(), "2026-11-20T10:00:00+00:00");
        assert_eq!(parse_modified("2026-11-20T10:00:00"), parse_modified("2026-11-20T10:00:00Z"));
    }

    #[test]
    fn only_files_have_a_url() {
        let s = storage();
        let file = RemoteStorageItem { name: "a b.png".into(), path: "x/a b.png".into(), is_folder: false, size: None, modified: None };
        assert_eq!(s.url(&file).as_deref(), Some("https://s3.amazonaws.com/bkt/x/a%20b.png"));
        assert_eq!(s.url(&RemoteStorageItem { is_folder: true, ..file }), None);
    }
}
