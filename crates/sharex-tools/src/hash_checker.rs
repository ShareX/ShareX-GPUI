//! Hash checker (`legacy/ShareX.Tools/Tools/HashChecker`): the CRC-32, MD5, SHA-1, SHA-256,
//! SHA-384 and SHA-512 of a file, a piece of text or raw bytes, plus the hash comparison the
//! window runs. This is the tool's logic only, no window:
//!
//! - [`HashType`] is legacy's `ShareX.HelpersLib.HashType` and `ShareX.Tools.HashCheckerAlgorithm`
//!   (the two enums have the same members in the same order, so one Rust enum covers both).
//! - [`hash_file`] is `ShareX.HelpersLib.HashChecker.Start` as the tool calls it through
//!   `ShareX.TaskHelpers.CalculateFileHashAsync`: the file is streamed in 8 KiB chunks, progress is
//!   reported at most every 200 ms, and cancelling between chunks abandons the hash. It returns the
//!   lowercase hex that `HashChecker.Start` returns; the window shows that uppercased, which is
//!   what [`display_hash`] produces.
//! - [`hash_text`] is `TranslatorHelper.TextToHash` (UTF-8 bytes, lowercase hex unless uppercase is
//!   asked for) and [`hash_bytes`] is the same for raw bytes.
//! - [`has_comparison`], [`hashes_match`] and [`hashes_differ`] are the view model's
//!   `HasComparison`, `HashesMatch` and `HashesDiffer`, which drive the window's result states.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};

use crc32fast::Hasher as Crc32Hasher;
use md5::{Digest as _, Md5};
use sha1::Sha1;
use sha2::{Sha256, Sha384, Sha512};

/// A hash algorithm the tool offers. Legacy spells these `HashType` in `ShareX.HelpersLib` and
/// `HashCheckerAlgorithm` in `ShareX.Tools`; the two enums mirror each other by value, so one Rust
/// enum covers both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HashType {
    Crc32,
    Md5,
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

impl HashType {
    /// The algorithms the window lists, in legacy order (`HashCheckerViewModel.Algorithms`).
    pub const ALL: [HashType; 6] = [
        HashType::Crc32,
        HashType::Md5,
        HashType::Sha1,
        HashType::Sha256,
        HashType::Sha384,
        HashType::Sha512,
    ];

    /// The name the window shows for the algorithm.
    pub fn display_name(self) -> &'static str {
        match self {
            HashType::Crc32 => "CRC-32",
            HashType::Md5 => "MD5",
            HashType::Sha1 => "SHA-1",
            HashType::Sha256 => "SHA-256",
            HashType::Sha384 => "SHA-384",
            HashType::Sha512 => "SHA-512",
        }
    }
}

impl Default for HashType {
    /// The window opens with SHA-256 selected (`HashCheckerViewModel`'s `Algorithms[3]`).
    fn default() -> Self {
        HashType::Sha256
    }
}

/// Legacy reads the file through an 8 KiB buffer and never holds the whole file in memory
/// (`HashChecker.HashCheckThread`: `byte[] buffer = new byte[8192]`).
const CHUNK_SIZE: usize = 8192;

/// Legacy reports progress only when more than this much time has passed since the last report
/// (`HashChecker.HashCheckThread`: `timer.ElapsedMilliseconds > 200`).
const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);

/// Hash the file at `path` with `hash_type`, streaming it in 8 KiB chunks: the file is never loaded
/// whole (`ShareX.HelpersLib.HashChecker.Start`, called through
/// `ShareX.TaskHelpers.CalculateFileHashAsync`).
///
/// `progress` receives the percentage of the file hashed, in 0..=100 exactly as the legacy pipeline
/// delivers it: one report per 200 ms at most during the read, then `100.0` after the last chunk.
/// On cancellation between chunks it receives `0.0`, like legacy's `progress.Report(0)` there. When
/// the token is already cancelled on entry nothing is reported, because no work started and the
/// caller's progress value is still the `0` it began with.
///
/// `is_cancel_requested` is polled once before the file is opened (legacy's
/// `CalculateFileHashAsync` throws on entry when the token is already cancelled) and after every
/// chunk read, like the read loop's `!ct.IsCancellationRequested` check.
///
/// Returns `Ok(Some(hex))` with the lowercase hex digest on success and `Ok(None)` when cancelled.
/// An unreadable or missing file surfaces as `Err`, which the window reports as legacy's "Unable to
/// calculate file hash" / "Hash failed: {message}" statuses.
pub fn hash_file(
    path: &Path,
    hash_type: HashType,
    progress: &mut dyn FnMut(f64),
    is_cancel_requested: &dyn Fn() -> bool,
) -> anyhow::Result<Option<String>> {
    if is_cancel_requested() {
        return Ok(None);
    }

    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();

    let mut hasher = Hasher::new(hash_type);
    let mut chunk = [0u8; CHUNK_SIZE];
    let mut total_read = 0u64;
    let mut last_report = Instant::now();

    loop {
        let bytes_read = match file.read(&mut chunk) {
            Ok(n) => n,
            // A signal during the read is not a failure; legacy's stream read does not fail on it either.
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        };
        if bytes_read == 0 {
            break;
        }

        if is_cancel_requested() {
            progress(0.0);
            return Ok(None);
        }

        hasher.update(&chunk[..bytes_read]);
        total_read += bytes_read as u64;

        if last_report.elapsed() > PROGRESS_INTERVAL {
            progress(percentage(total_read, file_len));
            last_report = Instant::now();
        }
    }

    // Legacy checks for cancellation once more after the loop, so a cancel during the last read returns nothing.
    if is_cancel_requested() {
        progress(0.0);
        return Ok(None);
    }
    progress(100.0);

    Ok(Some(bytes_to_hex(&hasher.finalize())))
}

/// The percentage legacy computes: `(float)totalRead / stream.Length * 100`, widened to double and
/// clamped into 0..=100 by the view model (`Math.Clamp(value, 0, 100)`) before it reaches the
/// progress bar.
fn percentage(total_read: u64, file_len: u64) -> f64 {
    if file_len == 0 {
        return 100.0;
    }
    let raw = (total_read as f32 / file_len as f32) * 100.0;
    (raw as f64).clamp(0.0, 100.0)
}

/// Hash raw bytes and return the hex digest, as legacy's `HashAlgorithm.ComputeHash` followed by
/// `TranslatorHelper.BytesToHexadecimal` does: lowercase, two digits per byte, no separators.
pub fn hash_bytes(bytes: &[u8], hash_type: HashType) -> String {
    let mut hasher = Hasher::new(hash_type);
    hasher.update(bytes);
    bytes_to_hex(&hasher.finalize())
}

/// `TranslatorHelper.TextToHash`: hash the UTF-8 encoding of `text` and return the hex digest, lowercase by default
/// (legacy's `uppercase = false`) and uppercase when `uppercase` is set. No tool of this app hashes text yet.
#[cfg(test)]
pub fn hash_text(text: &str, hash_type: HashType, uppercase: bool) -> String {
    let mut result = hash_bytes(text.as_bytes(), hash_type);
    if uppercase {
        result.make_ascii_uppercase();
    }
    result
}

/// The format the window shows for a computed hash: `HashCheckerViewModel` stores
/// `result.ToUpperInvariant()`, so the HashChecker window displays hashes in uppercase.
pub fn display_hash(hash: &str) -> String {
    hash.to_uppercase()
}

/// `HashCheckerViewModel.HasComparison`: there is something to compare only when both the computed
/// hash and the pasted one contain more than whitespace.
pub fn has_comparison(result_hash: &str, target_hash: &str) -> bool {
    !result_hash.trim().is_empty() && !target_hash.trim().is_empty()
}

/// `HashCheckerViewModel.HashesMatch`: both hashes present, and the computed one equals the pasted
/// one with the pasted one trimmed, ignoring case. Legacy compares with
/// `StringComparison.OrdinalIgnoreCase`; hashes are hex, so ASCII case folding is exactly it. The
/// window underlines the pasted hash in green when this is true.
pub fn hashes_match(result_hash: &str, target_hash: &str) -> bool {
    has_comparison(result_hash, target_hash) && result_hash.eq_ignore_ascii_case(target_hash.trim())
}

/// `HashCheckerViewModel.HashesDiffer`: both hashes present and they do not match. The window
/// underlines the pasted hash in red when this is true; with nothing pasted it shows neither.
pub fn hashes_differ(result_hash: &str, target_hash: &str) -> bool {
    has_comparison(result_hash, target_hash) && !hashes_match(result_hash, target_hash)
}

/// `TranslatorHelper.BytesToHexadecimal`: two lowercase hex digits per byte.
fn bytes_to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `HashChecker.GetHashAlgorithm`: one running state per algorithm. `md5`/`sha1` re-export
/// `digest` 0.10's `Digest` while `sha2` re-exports `digest` 0.11's `Digest`.
enum Hasher {
    Crc32(Crc32Hasher),
    Md5(Md5),
    Sha1(Sha1),
    Sha256(Sha256),
    Sha384(Sha384),
    Sha512(Sha512),
}

impl Hasher {
    fn new(hash_type: HashType) -> Self {
        match hash_type {
            HashType::Crc32 => Self::Crc32(Crc32Hasher::new()),
            HashType::Md5 => Self::Md5(Md5::new()),
            HashType::Sha1 => Self::Sha1(Sha1::new()),
            HashType::Sha256 => Self::Sha256(Sha256::new()),
            HashType::Sha384 => Self::Sha384(Sha384::new()),
            HashType::Sha512 => Self::Sha512(Sha512::new()),
        }
    }

    fn update(&mut self, bytes: &[u8]) {
        match self {
            Self::Crc32(hasher) => hasher.update(bytes),
            Self::Md5(hasher) => hasher.update(bytes),
            Self::Sha1(hasher) => hasher.update(bytes),
            Self::Sha256(hasher) => hasher.update(bytes),
            Self::Sha384(hasher) => hasher.update(bytes),
            Self::Sha512(hasher) => hasher.update(bytes),
        }
    }

    fn finalize(self) -> Vec<u8> {
        match self {
            // Legacy's `Crc32.HashFinal` writes the checksum as big-endian bytes.
            Self::Crc32(hasher) => hasher.finalize().to_be_bytes().to_vec(),
            Self::Md5(hasher) => hasher.finalize().to_vec(),
            Self::Sha1(hasher) => hasher.finalize().to_vec(),
            Self::Sha256(hasher) => hasher.finalize().to_vec(),
            Self::Sha384(hasher) => hasher.finalize().to_vec(),
            Self::Sha512(hasher) => hasher.finalize().to_vec(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// The window's algorithm list, with the names it shows, in order, and its default.
    #[test]
    fn hash_type_set_matches_legacy() {
        let names: Vec<&str> = HashType::ALL.iter().map(|t| t.display_name()).collect();
        assert_eq!(
            names,
            ["CRC-32", "MD5", "SHA-1", "SHA-256", "SHA-384", "SHA-512"]
        );
        assert_eq!(HashType::default(), HashType::Sha256);
    }

    /// Known digests of "abc" for every algorithm (RFC 3171-style vectors, plus the CRC-32
    /// check value of "123456789").
    #[test]
    fn known_text_hashes() {
        assert_eq!(hash_text("abc", HashType::Crc32, false), "352441c2");
        assert_eq!(
            hash_text("abc", HashType::Md5, false),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        assert_eq!(
            hash_text("abc", HashType::Sha1, false),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hash_text("abc", HashType::Sha256, false),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hash_text("abc", HashType::Sha384, false),
            "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed\
             8086072ba1e7cc2358baeca134c825a7"
        );
        assert_eq!(
            hash_text("abc", HashType::Sha512, false),
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a\
             2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
        assert_eq!(hash_text("123456789", HashType::Crc32, false), "cbf43926");
    }

    /// Digests of the empty input, which the file path also has to handle for empty files.
    #[test]
    fn empty_input_hashes() {
        assert_eq!(hash_bytes(&[], HashType::Crc32), "00000000");
        assert_eq!(
            hash_bytes(&[], HashType::Md5),
            "d41d8cd98f00b204e9800998ecf8427e"
        );
        assert_eq!(
            hash_bytes(&[], HashType::Sha1),
            "da39a3ee5e6b4b0d3255bfef95601890afd80709"
        );
        assert_eq!(
            hash_bytes(&[], HashType::Sha256),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    /// `TextToHash` uppercases only when asked to, and text is hashed as UTF-8.
    #[test]
    fn hash_text_uppercase_and_utf8() {
        assert_eq!(
            hash_text("abc", HashType::Md5, true),
            "900150983CD24FB0D6963F7D28E17F72"
        );
        assert_eq!(hash_text("abc", HashType::Crc32, true), "352441C2");
        assert_eq!(
            hash_text("abc", HashType::Sha1, true),
            "A9993E364706816ABA3E25717850C26C9CD0D89D"
        );

        // "é" is UTF-8 C3 A9; MD5 of those two bytes.
        assert_eq!(
            hash_text("é", HashType::Md5, false),
            hash_bytes(&[0xc3, 0xa9], HashType::Md5)
        );
    }

    /// The window shows the computed hash uppercased.
    #[test]
    fn display_hash_uppercases_like_the_view_model() {
        assert_eq!(display_hash("cbf43926"), "CBF43926");
        assert_eq!(
            display_hash("900150983cd24fb0d6963f7d28e17f72"),
            "900150983CD24FB0D6963F7D28E17F72"
        );
    }

    /// 24 KiB plus a tail: more than the 8 KiB chunk, with a short final chunk.
    fn multichunk_pattern() -> Vec<u8> {
        (0..CHUNK_SIZE * 3 + 17).map(|i| (i % 251) as u8).collect()
    }

    fn temp_file(name: &str, bytes: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "sharex-tools-hash-checker-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// Hashing a file gives the same digest as hashing its bytes, for a small file.
    #[test]
    fn hash_file_small() {
        let path = temp_file("small.txt", b"abc");
        let mut progress: Vec<f64> = Vec::new();

        let result = hash_file(
            &path,
            HashType::Md5,
            &mut |value| progress.push(value),
            &|| false,
        );

        assert_eq!(
            result.unwrap().as_deref(),
            Some("900150983cd24fb0d6963f7d28e17f72")
        );
        assert!(!progress.is_empty());
        assert!(progress.iter().all(|&value| (0.0..=100.0).contains(&value)));
        assert_eq!(*progress.last().unwrap(), 100.0);

        let result = hash_file(&path, HashType::Crc32, &mut |_| {}, &|| false);
        assert_eq!(result.unwrap().as_deref(), Some("352441c2"));

        let _ = std::fs::remove_file(&path);
    }

    /// An empty file hashes to the empty-input digest and still reports completion.
    #[test]
    fn hash_file_empty() {
        let path = temp_file("empty.txt", b"");
        let mut progress: Vec<f64> = Vec::new();

        let result = hash_file(
            &path,
            HashType::Sha256,
            &mut |value| progress.push(value),
            &|| false,
        );

        assert_eq!(
            result.unwrap().as_deref(),
            Some("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
        );
        assert_eq!(*progress.last().unwrap(), 100.0);

        let _ = std::fs::remove_file(&path);
    }

    /// A file larger than one chunk hashes chunk by chunk to the same digest as its bytes
    /// (values checked against coreutils sha256sum and md5sum, and zlib's crc32, of this pattern).
    #[test]
    fn hash_file_multichunk() {
        let bytes = multichunk_pattern();
        let path = temp_file("multichunk.bin", &bytes);
        let mut progress: Vec<f64> = Vec::new();

        let result = hash_file(
            &path,
            HashType::Sha256,
            &mut |value| progress.push(value),
            &|| false,
        );

        assert_eq!(
            result.unwrap().as_deref(),
            Some("599167761e973a3425ea84712157c410186d9f90850b10e57d672af836dd547f")
        );
        assert_eq!(
            hash_bytes(&bytes, HashType::Sha256),
            "599167761e973a3425ea84712157c410186d9f90850b10e57d672af836dd547f"
        );

        let result = hash_file(&path, HashType::Md5, &mut |_| {}, &|| false);
        assert_eq!(
            result.unwrap().as_deref(),
            Some("c5e9749303a08d8065ce1b27b486b36e")
        );

        let result = hash_file(&path, HashType::Crc32, &mut |_| {}, &|| false);
        assert_eq!(result.unwrap().as_deref(), Some("f7b1efb8"));

        assert!(progress.iter().all(|&value| (0.0..=100.0).contains(&value)));
        assert_eq!(*progress.last().unwrap(), 100.0);

        let _ = std::fs::remove_file(&path);
    }

    /// A file that was already cancelled produces no hash, without opening the file.
    #[test]
    fn hash_file_cancelled_before_start() {
        let mut progress: Vec<f64> = Vec::new();

        let result = hash_file(
            Path::new("does-not-exist.bin"),
            HashType::Sha256,
            &mut |value| progress.push(value),
            &|| true,
        );

        assert_eq!(result.unwrap(), None);
        assert!(progress.is_empty());
    }

    /// Cancelling between chunks resets progress to 0 and abandons the hash, like legacy's
    /// `progress.Report(0)` followed by the cancelled token.
    #[test]
    fn hash_file_cancelled_between_chunks() {
        let bytes = multichunk_pattern();
        let path = temp_file("cancelled.bin", &bytes);
        let mut progress: Vec<f64> = Vec::new();

        // First poll is the entry check; every later poll cancels after the first chunk read.
        let polls = AtomicUsize::new(0);
        let is_cancel_requested = || polls.fetch_add(1, Ordering::SeqCst) > 0;

        let result = hash_file(
            &path,
            HashType::Sha256,
            &mut |value| progress.push(value),
            &is_cancel_requested,
        );

        assert_eq!(result.unwrap(), None);
        assert!(!progress.is_empty());
        assert!(progress.iter().all(|&value| value == 0.0));

        let _ = std::fs::remove_file(&path);
    }

    /// A file that cannot be read is an error the window turns into the failure status.
    #[test]
    fn hash_file_missing_is_an_error() {
        let missing = std::env::temp_dir().join(format!(
            "sharex-tools-hash-checker-test-{}-missing.bin",
            std::process::id()
        ));

        let result = hash_file(&missing, HashType::Sha256, &mut |_| {}, &|| false);

        assert!(result.is_err());
    }

    /// The comparison the window runs between the computed hash and the pasted one.
    #[test]
    fn comparison_matches_legacy() {
        let md5_abc = "900150983cd24fb0d6963f7d28e17f72";

        // Nothing pasted: neither match nor differ, whatever the computed hash is.
        assert!(!has_comparison(md5_abc, ""));
        assert!(!hashes_match(md5_abc, ""));
        assert!(!hashes_differ(md5_abc, ""));
        assert!(!has_comparison("", "  "));
        assert!(!has_comparison("  ", md5_abc));
        assert!(!hashes_match(md5_abc, "   "));

        // Case and surrounding whitespace in the pasted hash do not matter.
        assert!(hashes_match(md5_abc, md5_abc));
        assert!(hashes_match(md5_abc, "900150983CD24FB0D6963F7D28E17F72"));
        assert!(hashes_match(
            md5_abc,
            "  900150983CD24FB0D6963F7D28E17F72  "
        ));
        assert!(!hashes_differ(md5_abc, md5_abc));

        // A different hash underlines the pasted one in red, not in green.
        assert!(!hashes_match(md5_abc, "d41d8cd98f00b204e9800998ecf8427e"));
        assert!(hashes_differ(md5_abc, "d41d8cd98f00b204e9800998ecf8427e"));

        // A shorter pasted string is just a different string, as in legacy.
        assert!(!hashes_match(md5_abc, "90015098"));
        assert!(hashes_differ(md5_abc, "90015098"));
    }

    /// The whole window flow over a file: compute, uppercase for display, compare with what the
    /// user pasted.
    #[test]
    fn file_hash_compared_with_pasted_hash() {
        let path = temp_file("compare.txt", b"abc");
        let result = hash_file(&path, HashType::Md5, &mut |_| {}, &|| false)
            .unwrap()
            .unwrap();

        let shown = display_hash(&result);
        assert_eq!(shown, "900150983CD24FB0D6963F7D28E17F72");
        assert!(hashes_match(&shown, " 900150983cd24fb0d6963f7d28e17f72 "));
        assert!(hashes_differ(&shown, "d41d8cd98f00b204e9800998ecf8427e"));

        let _ = std::fs::remove_file(&path);
    }
}
