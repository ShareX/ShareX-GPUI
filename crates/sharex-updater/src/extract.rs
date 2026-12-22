//! Unpacking a release payload without letting it write where it should not.
//!
//! A payload is an archive: a zip file on Windows, a gzipped tarball on Linux. It is unpacked into a folder that was
//! just created inside the slot root, never into `/tmp`, so the rename that puts the payload in place is atomic and
//! nobody else can write into the folder while it is being filled.
//!
//! The rules are the same for both formats:
//!
//! - A name that could point somewhere else (an absolute path, a `..`, a name with a colon, a name that ends with
//!   a dot or a space, a device name of Windows) refuses the whole archive.
//! - A link (a symbolic link or a hard link) refuses the whole archive: a link is a way out of the slot.
//! - Two names that are the same file on Windows or macOS (they differ only in case) refuse the whole archive.
//! - Only the files the manifest lists are written. Everything else in the archive is ignored, and every file that is
//!   written is hashed again and compared with the manifest.
//! - The number of files and the number of bytes are held to a budget that is made of the files the manifest
//!   lists, and no file may be bigger than the manifest says it is.

use crate::error::{Result, UpdaterError};
use crate::manifest::{Digest, ManifestFile};
use crate::sys;
use sha2::{Digest as _, Sha256};
use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The most files an archive may hold.
pub const MAX_FILES: usize = 4096;
/// The most an archive may unpack to, on top of what the manifest says it holds.
pub const MAX_TOTAL_SLACK: u64 = 1024 * 1024;

/// What an archive may unpack to.
#[derive(Debug, Clone)]
pub struct Budget {
    /// The most bytes in total.
    pub max_total_bytes: u64,
    /// The most files.
    pub max_files: usize,
}

impl Budget {
    /// The budget of the files of a payload: the size the manifest says they have, plus a megabyte of slack.
    ///
    /// The budget is not made of the size of the download: a payload is compressed, so the bytes that came over the
    /// wire are fewer than the bytes that are written, and a payload that is compressed well is still a payload.
    /// What may be written is what the manifest lists, and that is what the budget is made of.
    pub fn for_files(files: &[ManifestFile]) -> Budget {
        let mut total = 0u64;
        for file in files {
            total = total.saturating_add(file.size);
        }
        Budget {
            max_total_bytes: total.saturating_add(MAX_TOTAL_SLACK),
            max_files: MAX_FILES,
        }
    }
}

/// The format of an archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFormat {
    /// A zip file.
    Zip,
    /// A gzipped tarball.
    TarGz,
}

impl ArchiveFormat {
    /// The format of a file, from its name.
    pub fn from_file_name(name: &str) -> Option<ArchiveFormat> {
        let name = name.trim().to_ascii_lowercase();
        if name.ends_with(".zip") {
            Some(ArchiveFormat::Zip)
        } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
            Some(ArchiveFormat::TarGz)
        } else {
            None
        }
    }
}

/// What was unpacked.
#[derive(Debug, Clone, Default)]
pub struct Extracted {
    /// The files that were written, with their paths as the manifest writes them.
    pub files: Vec<String>,
    /// How many bytes were written.
    pub bytes: u64,
}

/// Checks the bytes of a download against what the manifest says, before anything is unpacked.
pub fn verify_download(bytes: &[u8], size: u64, sha256: &Digest) -> Result<()> {
    if bytes.len() as u64 != size {
        return Err(UpdaterError::Digest(format!("the download is {} bytes, the manifest says {size}", bytes.len())));
    }
    let digest = Digest::of(bytes);
    if &digest != sha256 {
        return Err(UpdaterError::Digest(format!("the download hashes to {digest}, the manifest says {sha256}")));
    }
    Ok(())
}

/// Unpacks the files of a payload into `dest`.
///
/// Only the files the manifest lists are written. Everything else in the archive is ignored. Every file that is
/// written is hashed again and compared with the manifest, so a payload that is not the one the manifest lists
/// is refused.
pub fn extract(archive: &[u8], format: ArchiveFormat, files: &[ManifestFile], dest: &Path, budget: &Budget) -> Result<Extracted> {
    let mut wanted: BTreeMap<String, &ManifestFile> = BTreeMap::new();
    for file in files {
        // The paths of the manifest are checked as well: a path the manifest lists is still a path.
        let relative = clean_path(Path::new(&file.path))?;
        check_name(&relative)?;
        let key = relative.to_string_lossy().into_owned();
        if wanted.insert(key.clone(), file).is_some() {
            return Err(UpdaterError::Archive(format!("the manifest lists {key} twice")));
        }
    }
    match format {
        ArchiveFormat::Zip => extract_zip(archive, &wanted, dest, budget),
        ArchiveFormat::TarGz => extract_tar(archive, &wanted, dest, budget),
    }
}

/// Unpacks the files of a payload into a new staging folder of `root`.
///
/// The folder is made fresh, the payload is unpacked into it and the folder is given back to be renamed over the
/// slot. When the unpack fails, the folder is taken away with what was written in it: a half-written payload is not
/// left in the slot root.
pub fn extract_into_staging(
    archive: &[u8],
    format: ArchiveFormat,
    files: &[ManifestFile],
    root: &Path,
    budget: &Budget,
) -> Result<(PathBuf, Extracted)> {
    let staging = create_staging_dir(root)?;
    match extract(archive, format, files, &staging, budget) {
        Ok(extracted) => Ok((staging, extracted)),
        Err(error) => {
            let _ = sys::remove_dir_all(&staging);
            Err(error)
        }
    }
}

/// Unpacks a zip file.
fn extract_zip(archive: &[u8], wanted: &BTreeMap<String, &ManifestFile>, dest: &Path, budget: &Budget) -> Result<Extracted> {
    let mut zip = zip::ZipArchive::new(Cursor::new(archive))
        .map_err(|error| UpdaterError::Archive(format!("the archive is not a zip file: {error}")))?;

    // Every name of the archive is checked before anything is written: one bad name refuses the whole archive.
    let mut entries: BTreeMap<String, usize> = BTreeMap::new();
    let mut folded: BTreeMap<String, String> = BTreeMap::new();
    let mut count = 0usize;
    let mut total = 0u64;
    for index in 0..zip.len() {
        let entry = zip
            .by_index_raw(index)
            .map_err(|error| UpdaterError::Archive(format!("the archive is damaged: {error}")))?;
        // The name of the entry is never taken as it is written: a name that leaves the destination has no name here.
        let Some(name) = entry.enclosed_name() else {
            let name = entry.name().map(|name| name.into_owned()).unwrap_or_else(|_| "?".to_string());
            return Err(UpdaterError::Archive(format!("the archive holds a name that points outside it ({name})")));
        };
        let relative = clean_path(&name)?;
        check_name(&relative)?;
        if entry.is_symlink() {
            return Err(UpdaterError::Archive(format!("the archive holds a link ({relative:?})")));
        }
        // The bits of the mode are read here and not only through the library: a link, a device, a socket or a pipe
        // is a way out of the slot, and the library does not call all of them a link.
        if let Some(mode) = entry.unix_mode()
            && is_not_a_plain_file(mode)
        {
            return Err(UpdaterError::Archive(format!("the archive holds a link or a special file ({relative:?})")));
        }
        let key = relative.to_string_lossy().into_owned();
        if let Some(previous) = folded.insert(key.to_lowercase(), key.clone()) {
            return Err(UpdaterError::Archive(format!("the archive holds {previous} and {key}, which are the same file")));
        }
        if !entry.is_dir() {
            count += 1;
            total = total.saturating_add(entry.size());
            if count > budget.max_files {
                return Err(UpdaterError::Archive(format!("the archive holds more than {} files", budget.max_files)));
            }
            if total > budget.max_total_bytes {
                return Err(UpdaterError::Archive(format!("the archive unpacks to more than {} bytes", budget.max_total_bytes)));
            }
            // The size of an entry is read from its header and may lie. What the manifest says is what may be written,
            // so an entry that says it is bigger than that is refused before a byte of it is written. The size of the
            // download says nothing here: a payload that is compressed well is still a payload.
            if let Some(file) = wanted.get(key.as_str())
                && entry.size() > file.size
            {
                return Err(UpdaterError::Digest(format!(
                    "{key} is bigger than the {size} bytes the manifest says",
                    size = file.size
                )));
            }
        }
        entries.insert(key, index);
    }

    let mut extracted = Extracted::default();
    for (path, file) in wanted {
        let Some(index) = entries.get(path) else {
            return Err(UpdaterError::Archive(format!("the archive does not hold {path}")));
        };
        let mut entry = zip
            .by_index(*index)
            .map_err(|error| UpdaterError::Archive(format!("the archive is damaged: {error}")))?;
        if !entry.is_file() {
            return Err(UpdaterError::Archive(format!("{path} is not a file")));
        }
        write_entry(&mut entry, dest, Path::new(path), file, budget, &mut extracted)?;
    }
    Ok(extracted)
}

/// Unpacks a gzipped tarball.
fn extract_tar(archive: &[u8], wanted: &BTreeMap<String, &ManifestFile>, dest: &Path, budget: &Budget) -> Result<Extracted> {
    let decoder = flate2::read::GzDecoder::new(Cursor::new(archive));
    let mut tar = tar::Archive::new(decoder);
    let entries = tar
        .entries()
        .map_err(|error| UpdaterError::Archive(format!("the archive is not a tarball: {error}")))?;

    let mut folded: BTreeMap<String, String> = BTreeMap::new();
    let mut count = 0usize;
    let mut total = 0u64;
    let mut extracted = Extracted::default();
    for entry in entries {
        let mut entry = entry.map_err(|error| UpdaterError::Archive(format!("the archive is damaged: {error}")))?;
        let path = entry
            .path()
            .map_err(|error| UpdaterError::Archive(format!("the archive holds a name that cannot be read: {error}")))?
            .to_path_buf();
        let relative = clean_path(&path)?;
        check_name(&relative)?;
        match entry.header().entry_type() {
            tar::EntryType::Regular => {}
            tar::EntryType::Directory => continue,
            other => return Err(UpdaterError::Archive(format!("the archive holds a {other:?} entry"))),
        }
        let key = relative.to_string_lossy().into_owned();
        if let Some(previous) = folded.insert(key.to_lowercase(), key.clone()) {
            return Err(UpdaterError::Archive(format!("the archive holds {previous} and {key}, which are the same file")));
        }
        count += 1;
        total = total.saturating_add(entry.size());
        if count > budget.max_files {
            return Err(UpdaterError::Archive(format!("the archive holds more than {} files", budget.max_files)));
        }
        if total > budget.max_total_bytes {
            return Err(UpdaterError::Archive(format!("the archive unpacks to more than {} bytes", budget.max_total_bytes)));
        }
        // Only the files of the manifest are written; the rest of the tarball is read past.
        let Some(file) = wanted.get(key.as_str()) else { continue };
        write_entry(&mut entry, dest, &relative, file, budget, &mut extracted)?;
    }
    for path in wanted.keys() {
        if !extracted.files.iter().any(|written| written == path) {
            return Err(UpdaterError::Archive(format!("the archive does not hold {path}")));
        }
    }
    Ok(extracted)
}

/// Writes one file of the payload and checks it against the manifest.
fn write_entry<R: Read>(
    reader: &mut R,
    dest: &Path,
    relative: &Path,
    expected: &ManifestFile,
    budget: &Budget,
    extracted: &mut Extracted,
) -> Result<()> {
    let path = dest.join(relative);
    if let Some(parent) = path.parent() {
        sys::create_dir_all_with_mode(parent, sys::SLOT_DIR)?;
    }
    let file = sys::create_file(&path)?;
    let mut writer = HashingWriter {
        file,
        hasher: Sha256::new(),
        written: 0,
    };

    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) => return Err(UpdaterError::Archive(format!("the archive is damaged: {error}"))),
        };
        if writer.written + read as u64 > expected.size {
            return Err(UpdaterError::Digest(format!(
                "{} is bigger than the {size} bytes the manifest says",
                expected.path, size = expected.size
            )));
        }
        if extracted.bytes + writer.written + read as u64 > budget.max_total_bytes {
            return Err(UpdaterError::Archive(format!("the archive unpacks to more than {} bytes", budget.max_total_bytes)));
        }
        if let Err(error) = writer.write_all(&buffer[..read]) {
            return Err(UpdaterError::Io(format!("writing {}: {error}", expected.path)));
        }
    }
    writer
        .file
        .sync_all()
        .map_err(|error| UpdaterError::Io(format!("flushing {}: {error}", expected.path)))?;

    if writer.written != expected.size {
        return Err(UpdaterError::Digest(format!(
            "{} is {} bytes, the manifest says {}",
            expected.path, writer.written, expected.size
        )));
    }
    let digest = Digest::from_bytes(writer.hasher.finalize().into());
    if digest != expected.sha256 {
        return Err(UpdaterError::Digest(format!(
            "{} hashes to {digest}, the manifest says {}",
            expected.path, expected.sha256
        )));
    }

    // The file is readable by everybody and runnable by the user when it is a program. There is no setuid bit and
    // no group or other write bit, whatever the archive said about the mode of the entry.
    let name = relative
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_string();
    if sys::is_executable_name(&name) {
        sys::set_executable_permissions(&path)?;
    } else {
        sys::set_data_permissions(&path)?;
    }

    // The file that was written is a file and not a link: the folder is new and empty, so nothing can be there yet.
    let metadata = std::fs::symlink_metadata(&path)
        .map_err(|error| UpdaterError::Io(format!("reading {}: {error}", expected.path)))?;
    if !metadata.is_file() {
        return Err(UpdaterError::Archive(format!("{} is not a file", expected.path)));
    }

    extracted.bytes += writer.written;
    // The name that is written is the clean name and not the name of the manifest: a tarball holds "./sharex" and the
    // manifest may hold "./sharex" as well, and both are the file "sharex".
    extracted.files.push(relative.to_string_lossy().into_owned());
    Ok(())
}

/// Writes a file and hashes it while it writes.
struct HashingWriter {
    file: std::fs::File,
    hasher: Sha256,
    written: u64,
}

impl Write for HashingWriter {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        self.file.write_all(buffer)?;
        self.hasher.update(buffer);
        self.written += buffer.len() as u64;
        Ok(buffer.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

/// The name of an entry as a clean relative path: no `.`, no empty part, and never a `..`.
fn clean_path(path: &Path) -> Result<PathBuf> {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir => return Err(UpdaterError::Archive("an entry holds a ..".into())),
            Component::RootDir | Component::Prefix(_) => return Err(UpdaterError::Archive("an entry is an absolute path".into())),
        }
    }
    if out.as_os_str().is_empty() {
        return Err(UpdaterError::Archive("an entry has no name".into()));
    }
    Ok(out)
}

/// Checks the parts of a name.
///
/// Windows and macOS read a name their own way: `foo.txt` and `foo.txt.` are the same file on Windows, and
/// `A.dll` and `a.dll` are the same file on both. A name that is not the same everywhere points at another file
/// than the one that was hashed.
fn check_name(path: &Path) -> Result<()> {
    for component in path.components() {
        let Component::Normal(part) = component else { continue };
        let Some(part) = part.to_str() else {
            return Err(UpdaterError::Archive("an entry has a name that is not text".into()));
        };
        if part.contains(':') {
            return Err(UpdaterError::Archive(format!("the name {part:?} holds a colon")));
        }
        if part.ends_with('.') || part.ends_with(' ') {
            return Err(UpdaterError::Archive(format!("the name {part:?} ends with a dot or a space")));
        }
        if is_device_name(part) {
            return Err(UpdaterError::Archive(format!("the name {part:?} is a device name of Windows")));
        }
    }
    Ok(())
}

/// Whether a name is one of the device names Windows reserves, with or without an extension.
fn is_device_name(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or(part);
    if stem.eq_ignore_ascii_case("CON")
        || stem.eq_ignore_ascii_case("PRN")
        || stem.eq_ignore_ascii_case("AUX")
        || stem.eq_ignore_ascii_case("NUL")
    {
        return true;
    }
    let upper = stem.to_ascii_uppercase();
    if let Some(number) = upper.strip_prefix("COM").or_else(|| upper.strip_prefix("LPT")) {
        return matches!(number, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9");
    }
    false
}

/// Whether a Unix mode says the entry is something else than a plain file or a folder.
///
/// A link, a device, a socket or a pipe is not a file: it is a way out of the slot. The bits are read from the mode
/// of the entry itself, so the refusal does not depend on the archive library naming the entry the way this code
/// does. A mode without a file type in it (the archives of the tools of Windows) is a plain file.
fn is_not_a_plain_file(mode: u32) -> bool {
    const FILE_TYPE: u32 = 0o170000;
    const PLAIN_FILE: u32 = 0o100000;
    const FOLDER: u32 = 0o040000;
    let kind = mode & FILE_TYPE;
    kind != 0 && kind != PLAIN_FILE && kind != FOLDER
}

/// Creates a fresh, empty folder to unpack into.
///
/// The folder is inside the slot root and not in `/tmp`: the rename that puts the payload in place has to be on the
/// same file system to be atomic, and a folder that everybody may write into is not a place to put a payload.
///
/// The name holds the number of the process, the time and a counter, so that two folders of one process, and two
/// folders of two processes that run at the same time, never share a name.
pub fn create_staging_dir(root: &Path) -> Result<PathBuf> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_nanos())
        .unwrap_or_default();
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = root.join(format!(".staging-{}-{stamp}-{count}", std::process::id()));
    sys::create_dir_with_mode(&path, sys::SLOT_DIR)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file of a payload: its path, its bytes and what the manifest says of it.
    fn file(path: &str, bytes: &[u8]) -> ManifestFile {
        ManifestFile {
            path: path.to_string(),
            sha256: Digest::of(bytes),
            size: bytes.len() as u64,
        }
    }

    /// A zip file with the given entries. An entry is a name and its bytes.
    fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options: zip::write::FileOptions<'_, '_, ()> =
            zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, bytes) in entries {
            writer.start_file(*name, options).expect("the entry starts");
            writer.write_all(bytes).expect("the entry is written");
        }
        writer.finish().expect("the archive is finished").into_inner()
    }

    /// A zip file with one entry of many zeros, compressed well.
    ///
    /// The payload of a release holds models and libraries that compress well: a payload that is much bigger than
    /// its download is normal and not an attack.
    fn zip_of_zeros(name: &str, size: usize) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options: zip::write::FileOptions<'_, '_, ()> =
            zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        writer.start_file(name, options).expect("the entry starts");
        writer.write_all(&vec![0u8; size]).expect("the entry is written");
        writer.finish().expect("the archive is finished").into_inner()
    }

    /// A tarball with the given entries.
    fn tar_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (name, bytes) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header.clone(), name, Cursor::new(bytes.to_vec()))
                .expect("the entry is written");
        }
        let tarball = builder.into_inner().expect("the tarball is finished");
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&tarball).expect("the tarball is compressed");
        encoder.finish().expect("the compression is finished")
    }

    fn temp_dir(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("sharex-updater-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("the folder is made");
        path
    }

    #[test]
    fn the_files_of_the_manifest_are_unpacked() {
        let archive = zip_of(&[("sharex", b"the app"), ("Models/model.onnx", b"the model"), ("readme.txt", b"not wanted")]);
        let files = vec![file("sharex", b"the app"), file("Models/model.onnx", b"the model")];
        let dest = temp_dir("unpacked");
        let budget = Budget::for_files(&files);
        let extracted = extract(&archive, ArchiveFormat::Zip, &files, &dest, &budget).expect("the payload unpacks");
        assert_eq!(extracted.files.len(), 2);
        assert_eq!(std::fs::read(dest.join("sharex")).unwrap(), b"the app");
        assert_eq!(std::fs::read(dest.join("Models/model.onnx")).unwrap(), b"the model");
        // The file that is not in the manifest is not written.
        assert!(!dest.join("readme.txt").exists());
    }

    #[test]
    fn a_name_that_leaves_the_destination_is_refused() {
        for name in ["../escape", "a/../../escape", "/etc/passwd"] {
            let archive = zip_of(&[(name, b"x")]);
            let files = vec![file(name, b"x")];
            let dest = temp_dir("slip");
            let budget = Budget::for_files(&files);
            let error = extract(&archive, ArchiveFormat::Zip, &files, &dest, &budget).expect_err("the name points outside");
            assert!(matches!(error, UpdaterError::Archive(_)), "{name}: {error}");
        }
    }

    #[test]
    fn a_link_is_refused() {
        // A real Unix link: the archive holds the mode of a link and the path it points at as its content.
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options: zip::write::FileOptions<'_, '_, ()> =
            zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        writer.add_symlink("link", "/etc/passwd", options).expect("the link is written");
        let archive = writer.finish().expect("the archive is finished").into_inner();
        let files = vec![file("link", b"/etc/passwd")];
        let dest = temp_dir("symlink");
        let budget = Budget::for_files(&files);
        let error = extract(&archive, ArchiveFormat::Zip, &files, &dest, &budget).expect_err("the archive holds a link");
        assert!(matches!(error, UpdaterError::Archive(_)), "{error}");
    }

    #[test]
    fn a_special_file_is_refused() {
        // The mode of the entry says it is a pipe. The archive library does not call that a link, and a payload must
        // not be able to put a pipe into a slot either.
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options: zip::write::FileOptions<'_, '_, ()> = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .system(zip::System::Unix)
            .external_attributes(0o010777u32 << 16);
        writer.start_file("pipe", options).expect("the entry starts");
        writer.write_all(b"x").expect("the entry is written");
        let archive = writer.finish().expect("the archive is finished").into_inner();
        let files = vec![file("pipe", b"x")];
        let dest = temp_dir("special-file");
        let budget = Budget::for_files(&files);
        let error = extract(&archive, ArchiveFormat::Zip, &files, &dest, &budget).expect_err("the archive holds a pipe");
        assert!(matches!(error, UpdaterError::Archive(_)), "{error}");
    }

    #[test]
    fn a_mode_that_is_not_a_file_is_told_from_a_file() {
        // The bits of the mode are read here, without the archive library in between.
        assert!(!is_not_a_plain_file(0o100644), "a plain file");
        assert!(!is_not_a_plain_file(0o040755), "a folder");
        assert!(!is_not_a_plain_file(0o644), "a mode without a file type in it");
        assert!(is_not_a_plain_file(0o120777), "a link");
        assert!(is_not_a_plain_file(0o010777), "a pipe");
        assert!(is_not_a_plain_file(0o140777), "a socket");
        assert!(is_not_a_plain_file(0o020777), "a device");
        assert!(is_not_a_plain_file(0o060777), "a block device");
    }

    #[test]
    fn the_names_of_windows_are_refused() {
        for name in ["CON", "con.txt", "AUX", "NUL", "COM1", "LPT9", "com1", "lpt9.txt", "sharex.exe.", "sharex.exe ", "a:b"] {
            let archive = zip_of(&[(name, b"x")]);
            let files = vec![file(name, b"x")];
            let dest = temp_dir("windows-names");
            let budget = Budget::for_files(&files);
            let error = extract(&archive, ArchiveFormat::Zip, &files, &dest, &budget).expect_err("the name is not read the same everywhere");
            assert!(matches!(error, UpdaterError::Archive(_)), "{name}: {error}");
        }
    }

    #[test]
    fn two_names_that_are_the_same_file_are_refused() {
        let archive = zip_of(&[("Models/Model.onnx", b"a"), ("models/model.onnx", b"b")]);
        let files = vec![file("Models/Model.onnx", b"a")];
        let dest = temp_dir("case");
        let budget = Budget::for_files(&files);
        let error = extract(&archive, ArchiveFormat::Zip, &files, &dest, &budget).expect_err("the names are the same file");
        assert!(matches!(error, UpdaterError::Archive(_)), "{error}");
    }

    #[test]
    fn a_file_that_does_not_hash_to_what_the_manifest_says_is_refused() {
        let archive = zip_of(&[("sharex", b"the app")]);
        let files = vec![file("sharex", b"something else")];
        let dest = temp_dir("digest");
        let budget = Budget::for_files(&files);
        let error = extract(&archive, ArchiveFormat::Zip, &files, &dest, &budget).expect_err("the file is not what the manifest says");
        assert!(matches!(error, UpdaterError::Digest(_)), "{error}");
    }

    #[test]
    fn a_file_that_is_bigger_than_the_manifest_says_is_refused() {
        let archive = zip_of(&[("sharex", b"the app is longer")]);
        let mut manifest_file = file("sharex", b"the app");
        manifest_file.size = 4;
        let files = vec![manifest_file];
        let dest = temp_dir("size");
        let budget = Budget::for_files(&files);
        let error = extract(&archive, ArchiveFormat::Zip, &files, &dest, &budget).expect_err("the file is too big");
        assert!(matches!(error, UpdaterError::Digest(_)), "{error}");
    }

    #[test]
    fn a_file_the_archive_does_not_hold_is_refused() {
        let archive = zip_of(&[("sharex", b"the app")]);
        let files = vec![file("sharex", b"the app"), file("missing", b"x")];
        let dest = temp_dir("missing");
        let budget = Budget::for_files(&files);
        let error = extract(&archive, ArchiveFormat::Zip, &files, &dest, &budget).expect_err("the archive does not hold the file");
        assert!(matches!(error, UpdaterError::Archive(_)), "{error}");
    }

    #[test]
    fn the_budget_of_the_payload_is_held() {
        let archive = zip_of(&[("sharex", b"the app")]);
        let files = vec![file("sharex", b"the app")];
        let dest = temp_dir("budget");
        let budget = Budget { max_total_bytes: 4, max_files: 1 };
        let error = extract(&archive, ArchiveFormat::Zip, &files, &dest, &budget).expect_err("the payload is too big");
        assert!(matches!(error, UpdaterError::Archive(_)), "{error}");
    }

    #[test]
    fn the_files_of_a_tarball_are_unpacked() {
        let archive = tar_of(&[("./sharex", b"the app"), ("./Models/model.onnx", b"the model")]);
        let files = vec![file("sharex", b"the app"), file("Models/model.onnx", b"the model")];
        let dest = temp_dir("tar");
        let budget = Budget::for_files(&files);
        let extracted = extract(&archive, ArchiveFormat::TarGz, &files, &dest, &budget).expect("the tarball unpacks");
        assert_eq!(extracted.files.len(), 2);
        assert_eq!(std::fs::read(dest.join("sharex")).unwrap(), b"the app");
    }

    #[test]
    fn a_tarball_with_a_link_is_refused() {
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_size(0);
        header.set_mode(0o777);
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_link_name("/etc/passwd").expect("the link name is set");
        header.set_cksum();
        builder
            .append_data(&mut header.clone(), "link", Cursor::new(Vec::new()))
            .expect("the entry is written");
        let tarball = builder.into_inner().expect("the tarball is finished");
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&tarball).expect("the tarball is compressed");
        let archive = encoder.finish().expect("the compression is finished");
        let dest = temp_dir("tar-link");
        let budget = Budget::for_files(&[]);
        let error = extract(&archive, ArchiveFormat::TarGz, &[], &dest, &budget).expect_err("the tarball holds a link");
        assert!(matches!(error, UpdaterError::Archive(_)), "{error}");
    }

    #[test]
    fn a_download_is_checked_before_it_is_unpacked() {
        let bytes = b"the payload";
        let digest = Digest::of(bytes);
        verify_download(bytes, bytes.len() as u64, &digest).expect("the download is what the manifest says");
        let error = verify_download(bytes, 3, &digest).expect_err("the size is not what the manifest says");
        assert!(matches!(error, UpdaterError::Digest(_)), "{error}");
        let error = verify_download(bytes, bytes.len() as u64, &Digest::of(b"other")).expect_err("the digest is not what the manifest says");
        assert!(matches!(error, UpdaterError::Digest(_)), "{error}");
    }

    #[test]
    fn the_format_comes_from_the_name_of_the_file() {
        assert_eq!(ArchiveFormat::from_file_name("ShareX-0.3.0-linux-x64-slot.tar.gz"), Some(ArchiveFormat::TarGz));
        assert_eq!(ArchiveFormat::from_file_name("ShareX-0.3.0-windows-x64-slot.zip"), Some(ArchiveFormat::Zip));
        assert_eq!(ArchiveFormat::from_file_name("setup.exe"), None);
    }

    #[test]
    fn the_staging_folder_is_inside_the_root_and_is_new() {
        let root = temp_dir("staging");
        let first = create_staging_dir(&root).expect("the folder is made");
        assert!(first.starts_with(&root));
        assert!(first.is_dir());
        let second = create_staging_dir(&root).expect("the second folder is made");
        assert_ne!(first, second);
    }

    #[test]
    fn a_payload_that_expands_a_lot_is_unpacked() {
        // The budget is made of the files the manifest lists and not of the size of the download: four megabytes of
        // zeros come in a few kilobytes and are still the payload the manifest lists.
        let bytes = vec![0u8; 4 * 1024 * 1024];
        let archive = zip_of_zeros("sharex", bytes.len());
        assert!(archive.len() < 64 * 1024, "the payload is compressed well");
        let files = vec![file("sharex", &bytes)];
        let dest = temp_dir("compressible");
        let budget = Budget::for_files(&files);
        let extracted = extract(&archive, ArchiveFormat::Zip, &files, &dest, &budget).expect("the payload unpacks");
        assert_eq!(extracted.files, vec!["sharex".to_string()]);
        assert_eq!(std::fs::read(dest.join("sharex")).unwrap().len(), bytes.len());
    }

    #[test]
    fn the_files_of_a_tarball_are_unpacked_with_their_clean_names() {
        // The manifest and the tarball may both write "./sharex": the file that is written is "sharex".
        let archive = tar_of(&[("./sharex", b"the app")]);
        let files = vec![file("./sharex", b"the app")];
        let dest = temp_dir("tar-clean-names");
        let budget = Budget::for_files(&files);
        let extracted = extract(&archive, ArchiveFormat::TarGz, &files, &dest, &budget).expect("the tarball unpacks");
        assert_eq!(extracted.files, vec!["sharex".to_string()]);
        assert_eq!(std::fs::read(dest.join("sharex")).unwrap(), b"the app");
    }

    #[test]
    fn a_payload_is_unpacked_into_a_new_staging_folder() {
        let root = temp_dir("staging-payload");
        let archive = zip_of(&[("sharex", b"the app")]);
        let files = vec![file("sharex", b"the app")];
        let budget = Budget::for_files(&files);
        let (staging, extracted) = extract_into_staging(&archive, ArchiveFormat::Zip, &files, &root, &budget)
            .expect("the payload unpacks");
        assert!(staging.starts_with(&root));
        assert_eq!(extracted.files, vec!["sharex".to_string()]);
        assert_eq!(std::fs::read(staging.join("sharex")).unwrap(), b"the app");
    }

    #[test]
    fn a_failed_unpack_leaves_no_staging_folder_behind() {
        let root = temp_dir("staging-failed");
        let archive = zip_of(&[("sharex", b"the app")]);
        let files = vec![file("sharex", b"something else")];
        let budget = Budget::for_files(&files);
        let error = extract_into_staging(&archive, ArchiveFormat::Zip, &files, &root, &budget)
            .expect_err("the file is not what the manifest says");
        assert!(matches!(error, UpdaterError::Digest(_)), "{error}");
        // The folder of a failed unpack is taken away with what was written in it.
        let leftovers: Vec<_> = std::fs::read_dir(&root)
            .expect("the root is read")
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(".staging-"))
            .collect();
        assert!(leftovers.is_empty(), "the staging folder is still there");
    }
}
