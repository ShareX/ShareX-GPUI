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
//! - The number of files and the number of bytes are held to a budget.
//!
//! The archive itself is checked against the digest of the release before it comes here ([`crate::release::Asset::verify`]).
//! Every file is hashed while it is written, so that the state of the slots can name the digest of the program.

use crate::error::{Result, UpdaterError};
use crate::release::Digest;
use crate::sys;
use sha2::{Digest as _, Sha256};
use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};
use std::path::{Component, Path, PathBuf};

/// The most files an archive may hold.
pub const MAX_FILES: usize = 4096;
/// The most bytes an archive may unpack to: many times what a release holds, and too few to fill a disk.
pub const MAX_TOTAL_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// What an archive may unpack to.
#[derive(Debug, Clone)]
pub struct Budget {
    /// The most bytes in total.
    pub max_total_bytes: u64,
    /// The most files.
    pub max_files: usize,
}

impl Default for Budget {
    fn default() -> Budget {
        Budget {
            max_total_bytes: MAX_TOTAL_BYTES,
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

/// One file that was unpacked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedFile {
    /// The path in the archive, clean and with `/` between the folders.
    pub path: String,
    /// The digest of the bytes that were written.
    pub sha256: Digest,
}

/// What was unpacked.
#[derive(Debug, Clone, Default)]
pub struct Extracted {
    /// The files that were written.
    pub files: Vec<ExtractedFile>,
    /// How many bytes were written.
    pub bytes: u64,
}

/// Unpacks a payload into `dest`.
pub fn extract(archive: &[u8], format: ArchiveFormat, dest: &Path, budget: &Budget) -> Result<Extracted> {
    match format {
        ArchiveFormat::Zip => extract_zip(archive, dest, budget),
        ArchiveFormat::TarGz => extract_tar(archive, dest, budget),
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
    root: &Path,
    budget: &Budget,
) -> Result<(PathBuf, Extracted)> {
    let staging = create_staging_dir(root)?;
    match extract(archive, format, &staging, budget) {
        Ok(extracted) => Ok((staging, extracted)),
        Err(error) => {
            let _ = sys::remove_dir_all(&staging);
            Err(error)
        }
    }
}

/// Unpacks a zip file.
fn extract_zip(archive: &[u8], dest: &Path, budget: &Budget) -> Result<Extracted> {
    let mut zip = zip::ZipArchive::new(Cursor::new(archive))
        .map_err(|error| UpdaterError::Archive(format!("the archive is not a zip file: {error}")))?;

    // Every name of the archive is checked before anything is written: one bad name refuses the whole archive.
    let mut entries: Vec<(PathBuf, usize)> = Vec::new();
    let mut folded: BTreeMap<String, String> = BTreeMap::new();
    let mut count = 0usize;
    let mut total = 0u64;
    for index in 0..zip.len() {
        let entry = zip
            .by_index_raw(index)
            .map_err(|error| UpdaterError::Archive(format!("the archive is damaged: {error}")))?;
        let raw = entry.name().map(|name| name.into_owned()).unwrap_or_else(|_| "?".to_string());
        // The library makes an absolute name relative and drops a drive, so those are refused by the name as it is
        // written. A name that leaves the destination has no enclosed name.
        let absolute = raw.starts_with(['/', '\\']) || raw.contains(':');
        let Some(name) = entry.enclosed_name().filter(|_| !absolute) else {
            return Err(UpdaterError::Archive(format!("the archive holds a name that points outside it ({raw})")));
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
            entries.push((relative, index));
        }
    }

    let mut extracted = Extracted::default();
    for (relative, index) in entries {
        let mut entry = zip
            .by_index(index)
            .map_err(|error| UpdaterError::Archive(format!("the archive is damaged: {error}")))?;
        write_entry(&mut entry, dest, &relative, budget, &mut extracted)?;
    }
    Ok(extracted)
}

/// Unpacks a gzipped tarball.
fn extract_tar(archive: &[u8], dest: &Path, budget: &Budget) -> Result<Extracted> {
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
        write_entry(&mut entry, dest, &relative, budget, &mut extracted)?;
    }
    Ok(extracted)
}

/// Writes one file of the payload and hashes it.
fn write_entry<R: Read>(
    reader: &mut R,
    dest: &Path,
    relative: &Path,
    budget: &Budget,
    extracted: &mut Extracted,
) -> Result<()> {
    let path = dest.join(relative);
    let name = slash_path(relative);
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
        // The size in the header of an entry may lie, so the bytes that are written are counted as well.
        if extracted.bytes + writer.written + read as u64 > budget.max_total_bytes {
            return Err(UpdaterError::Archive(format!("the archive unpacks to more than {} bytes", budget.max_total_bytes)));
        }
        if let Err(error) = writer.write_all(&buffer[..read]) {
            return Err(UpdaterError::Io(format!("writing {name}: {error}")));
        }
    }
    writer
        .file
        .sync_all()
        .map_err(|error| UpdaterError::Io(format!("flushing {name}: {error}")))?;

    // The file is readable by everybody and runnable by the user when it is a program. There is no setuid bit and
    // no group or other write bit, whatever the archive said about the mode of the entry.
    let file_name = relative.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    if sys::is_executable_name(file_name) {
        sys::set_executable_permissions(&path)?;
    } else {
        sys::set_data_permissions(&path)?;
    }

    // The file that was written is a file and not a link: the folder is new and empty, so nothing can be there yet.
    let metadata = std::fs::symlink_metadata(&path)
        .map_err(|error| UpdaterError::Io(format!("reading {name}: {error}")))?;
    if !metadata.is_file() {
        return Err(UpdaterError::Archive(format!("{name} is not a file")));
    }

    extracted.bytes += writer.written;
    extracted.files.push(ExtractedFile {
        path: name,
        sha256: Digest::from_bytes(writer.hasher.finalize().into()),
    });
    Ok(())
}

/// A clean relative path with `/` between the folders, on every system.
fn slash_path(path: &Path) -> String {
    let parts: Vec<_> = path.components().map(|part| part.as_os_str().to_string_lossy()).collect();
    parts.join("/")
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
pub fn create_staging_dir(root: &Path) -> Result<PathBuf> {
    let path = root.join(format!(".staging-{}", sys::unique_suffix()));
    sys::create_dir_with_mode(&path, sys::SLOT_DIR)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The paths of the files that were unpacked.
    fn paths(extracted: &Extracted) -> Vec<&str> {
        extracted.files.iter().map(|file| file.path.as_str()).collect()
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
        sharex_test_support::temp_dir(format!("updater-{name}"))
    }

    #[test]
    fn a_name_that_leaves_the_destination_is_refused() {
        for name in ["../escape", "a/../../escape", "/etc/passwd"] {
            let archive = zip_of(&[(name, b"x")]);
                let dest = temp_dir("slip");
            let budget = Budget::default();
            let error = extract(&archive, ArchiveFormat::Zip, &dest, &budget).expect_err("the name points outside");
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
        let dest = temp_dir("symlink");
        let budget = Budget::default();
        let error = extract(&archive, ArchiveFormat::Zip, &dest, &budget).expect_err("the archive holds a link");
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
        let dest = temp_dir("special-file");
        let budget = Budget::default();
        let error = extract(&archive, ArchiveFormat::Zip, &dest, &budget).expect_err("the archive holds a pipe");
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
                let dest = temp_dir("windows-names");
            let budget = Budget::default();
            let error = extract(&archive, ArchiveFormat::Zip, &dest, &budget).expect_err("the name is not read the same everywhere");
            assert!(matches!(error, UpdaterError::Archive(_)), "{name}: {error}");
        }
    }

    #[test]
    fn two_names_that_are_the_same_file_are_refused() {
        let archive = zip_of(&[("Models/Model.onnx", b"a"), ("models/model.onnx", b"b")]);
        let dest = temp_dir("case");
        let budget = Budget::default();
        let error = extract(&archive, ArchiveFormat::Zip, &dest, &budget).expect_err("the names are the same file");
        assert!(matches!(error, UpdaterError::Archive(_)), "{error}");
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
        let budget = Budget::default();
        let error = extract(&archive, ArchiveFormat::TarGz, &dest, &budget).expect_err("the tarball holds a link");
        assert!(matches!(error, UpdaterError::Archive(_)), "{error}");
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
    fn the_files_of_an_archive_are_unpacked_and_hashed() {
        let entries: [(&str, &[u8]); 2] = [("./sharex", b"the app"), ("./Models/model.onnx", b"the model")];
        for (format, archive) in [(ArchiveFormat::Zip, zip_of(&entries)), (ArchiveFormat::TarGz, tar_of(&entries))] {
            let dest = temp_dir(&format!("unpacked-{format:?}"));
            let extracted = extract(&archive, format, &dest, &Budget::default()).expect("the payload unpacks");
            assert_eq!(paths(&extracted), ["sharex", "Models/model.onnx"], "the names are clean and use a slash");
            assert_eq!(extracted.files[0].sha256, Digest::of(b"the app"));
            assert_eq!(extracted.files[1].sha256, Digest::of(b"the model"));
            assert_eq!(extracted.bytes, 16);
            assert_eq!(std::fs::read(dest.join("sharex")).unwrap(), b"the app");
            assert_eq!(std::fs::read(dest.join("Models/model.onnx")).unwrap(), b"the model");
        }
    }

    #[test]
    fn the_budget_of_the_payload_is_held() {
        let entries: [(&str, &[u8]); 2] = [("sharex", b"the app"), ("model", b"the model")];
        for (format, archive) in [(ArchiveFormat::Zip, zip_of(&entries)), (ArchiveFormat::TarGz, tar_of(&entries))] {
            for budget in [Budget { max_total_bytes: 15, max_files: 2 }, Budget { max_total_bytes: 16, max_files: 1 }] {
                let dest = temp_dir(&format!("budget-{format:?}"));
                let error = extract(&archive, format, &dest, &budget).expect_err("the payload is too big");
                assert!(matches!(error, UpdaterError::Archive(_)), "{error}");
            }
            let dest = temp_dir(&format!("budget-{format:?}"));
            extract(&archive, format, &dest, &Budget { max_total_bytes: 16, max_files: 2 }).expect("the payload fits");
        }
    }

    #[test]
    fn a_failed_unpack_leaves_no_staging_folder_behind() {
        let root = temp_dir("staging-failed");
        // The tarball is written as it is read, so the first file is on the disk when the second one is refused.
        let archive = tar_of(&[("sharex", b"the app"), ("CON", b"x")]);
        extract_into_staging(&archive, ArchiveFormat::TarGz, &root, &Budget::default()).expect_err("a name is refused");
        assert_eq!(std::fs::read_dir(&root).expect("the root is read").count(), 0, "the staging folder is still there");
    }
}
