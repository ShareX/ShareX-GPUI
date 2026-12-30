//! File type helpers (`FileHelpers`).

use std::path::{Path, PathBuf};

pub const IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "gif", "bmp", "ico", "webp"];
pub const TEXT_EXTENSIONS: &[&str] = &[
    "txt", "log", "nfo", "c", "cpp", "cc", "cxx", "h", "hpp", "hxx", "cs", "vb", "html", "htm",
    "xhtml", "xht", "xml", "css", "js", "php", "bat", "java", "lua", "py", "pl", "cfg", "ini",
    "dart", "go", "gohtml",
];
pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "webm", "mkv", "avi", "vob", "ogv", "ogg", "mov", "qt", "wmv", "m4p", "m4v", "mpg",
    "mp2", "mpeg", "mpe", "mpv", "m2v", "flv", "f4v",
];
/// Files with only sound. Not in ShareX's `FileHelpers`; the Audio editor also takes the sound of videos.
pub const AUDIO_EXTENSIONS: &[&str] = &["mp3", "wav", "m4a", "aac", "ogg", "opus", "flac", "wma"];

fn has_extension(path: &Path, list: &[&str]) -> bool {
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .is_some_and(|e| list.contains(&e.as_str()))
}

/// `File.ReadAllText`: the file's text, UTF-8 or what its byte order mark says (UTF-16 in either order), without the
/// mark. Bytes that are no text in that encoding become replacement characters.
pub fn read_text(path: &Path) -> std::io::Result<String> {
    Ok(decode_text(&std::fs::read(path)?))
}

/// The text of `bytes`, as [`read_text`] reads a file's.
pub fn decode_text(bytes: &[u8]) -> String {
    let utf16 = |bytes: &[u8], unit: fn([u8; 2]) -> u16| {
        String::from_utf16_lossy(&bytes.chunks_exact(2).map(|b| unit([b[0], b[1]])).collect::<Vec<_>>())
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        text => String::from_utf8_lossy(text).into_owned(),
    }
}

/// `path` with `suffix` added to the end of its last part (`settings.json` + `.temp` is `settings.json.temp`).
pub fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

pub fn is_image_file(path: &Path) -> bool {
    has_extension(path, IMAGE_EXTENSIONS)
}

pub fn is_text_file(path: &Path) -> bool {
    has_extension(path, TEXT_EXTENSIONS)
}

pub fn is_video_file(path: &Path) -> bool {
    has_extension(path, VIDEO_EXTENSIONS)
}

pub fn is_audio_file(path: &Path) -> bool {
    has_extension(path, AUDIO_EXTENSIONS)
}

/// `Path.GetFileName`, as text: the last part of the path, or empty when it has none. A name that is not Unicode keeps
/// replacement characters.
pub fn file_name(path: impl AsRef<Path>) -> String {
    path.as_ref().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `path` for comparing it with others: in lower case where file names ignore case, which they don't on Linux.
pub fn comparable_path(path: &str) -> std::borrow::Cow<'_, str> {
    if crate::sys::FILE_NAMES_IGNORE_CASE { path.to_lowercase().into() } else { path.into() }
}

/// `Path.GetFileNameWithoutExtension`, as text: the file name without its last extension, or empty when the path has
/// no file name.
pub fn file_stem(path: impl AsRef<Path>) -> String {
    path.as_ref().file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `FileHelpers.GetFileNameExtension(filePath, includeDot: false, checkSecondExtension: true)`:
/// returns the extension without the leading dot, keeping compound `.tar.<ext>` extensions intact
/// (e.g. `"archive.tar.gz"` -> `"tar.gz"`), or empty when the file name has no extension.
pub fn file_name_extension(file_path: &str) -> String {
    let name = file_path.rsplit(['/', '\\']).next().unwrap_or(file_path);
    let Some((stem, ext)) = name.rsplit_once('.').filter(|(_, ext)| !ext.is_empty()) else {
        return String::new();
    };
    match stem.rsplit_once('.') {
        Some((_, tar)) if tar.eq_ignore_ascii_case("tar") => format!("{tar}.{ext}"),
        _ => ext.to_string(),
    }
}

/// Marks a file that was downloaded from `url` as coming from the internet, as browsers do, so Windows (SmartScreen,
/// Office's Protected View) treats it with the care it gives any other downloaded file. On Windows this writes the
/// file's `Zone.Identifier` stream; elsewhere it does nothing. A drive that has no alternate data streams (FAT32,
/// exFAT, some network shares) refuses the stream: that is logged and the file is kept as it is.
pub fn mark_downloaded(path: &Path, url: Option<&str>) {
    #[cfg(windows)]
    if let Err(e) = std::fs::write(with_suffix(path, ":Zone.Identifier"), zone_identifier(url)) {
        log::warn!("could not mark {} as downloaded: {e}", path.display());
    }
    #[cfg(not(windows))]
    let _ = (path, url);
}

/// The `Zone.Identifier` stream of a file downloaded from `url`: the Internet zone (3) and, when known, the URL it came
/// from without its user name and password, which the stream keeps in plain text and Windows shows in the file's
/// properties. Line breaks and other control characters are dropped so the URL stays on its own line.
pub fn zone_identifier(url: Option<&str>) -> String {
    let mut text = String::from("[ZoneTransfer]\r\nZoneId=3\r\n");
    let url: String = url.map(without_userinfo).unwrap_or_default().chars().filter(|c| !c.is_control()).collect();
    let url = url.trim();
    if !url.is_empty() {
        text.push_str("HostUrl=");
        text.push_str(url);
        text.push_str("\r\n");
    }
    text
}

/// `url` without the `user:password@` part of its authority, if it has one.
fn without_userinfo(url: &str) -> String {
    let url = url.trim();
    let Some(scheme_end) = url.find("://") else {
        return url.to_string();
    };
    let authority_start = scheme_end + 3;
    let rest = &url[authority_start..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    match rest[..authority_end].rfind('@') {
        Some(at) => format!("{}{}", &url[..authority_start], &rest[at + 1..]),
        None => url.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_read_in_the_encoding_of_its_byte_order_mark() {
        let dir = crate::test_support::temp_dir("read-text");
        let file = dir.join("lines.txt");
        let utf16 = |unit: fn(u16) -> [u8; 2]| "\u{feff}é\nb".encode_utf16().flat_map(unit).collect::<Vec<u8>>();
        for bytes in ["é\nb".as_bytes().to_vec(), "\u{feff}é\nb".as_bytes().to_vec(), utf16(u16::to_le_bytes), utf16(u16::to_be_bytes)] {
            std::fs::write(&file, &bytes).unwrap();
            assert_eq!(read_text(&file).unwrap(), "é\nb", "{bytes:?}");
        }
        // A file in an old single-byte encoding still reads.
        std::fs::write(&file, b"caf\xE9").unwrap();
        assert_eq!(read_text(&file).unwrap(), "caf\u{fffd}");
        assert!(read_text(&dir.join("missing.txt")).is_err());
    }

    #[test]
    fn file_name_is_the_last_part_of_the_path() {
        assert_eq!(file_name("dir/shot.png"), "shot.png");
        assert_eq!(file_name(Path::new("shot")), "shot");
        assert_eq!(file_name(""), "");
        assert_eq!(file_name("/"), "");
    }

    #[test]
    fn file_stem_drops_the_last_extension() {
        assert_eq!(file_stem("dir/shot.png"), "shot");
        assert_eq!(file_stem("archive.tar.gz"), "archive.tar");
        assert_eq!(file_stem(".hidden"), ".hidden");
        assert_eq!(file_stem(""), "");
    }

    #[test]
    fn file_name_extension_matches_legacy() {
        assert_eq!(file_name_extension("shot.png"), "png");
        assert_eq!(file_name_extension("SHOT.PNG"), "PNG");
        assert_eq!(file_name_extension("archive.tar.gz"), "tar.gz");
        assert_eq!(file_name_extension("archive.TAR.XZ"), "TAR.XZ");
        assert_eq!(file_name_extension("dir.with.dots/noext"), "");
        assert_eq!(file_name_extension("C:\\dir.with.dots\\file.webp"), "webp");
        assert_eq!(file_name_extension("trailing."), "");
        assert_eq!(file_name_extension("noext"), "");
        assert_eq!(file_name_extension(""), "");
    }

    #[test]
    fn a_downloaded_file_is_marked_as_from_the_internet_without_credentials() {
        assert_eq!(
            zone_identifier(Some("https://example.com/files/a.exe?x=1#top")),
            "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://example.com/files/a.exe?x=1#top\r\n"
        );
        assert_eq!(zone_identifier(Some(" https://user:secret@example.com:8080/a.zip ")), "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://example.com:8080/a.zip\r\n");
        // An `@` after the authority is part of the path or query, not a user name.
        assert_eq!(zone_identifier(Some("https://example.com/@me/a.png?to=a@b")), "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://example.com/@me/a.png?to=a@b\r\n");
        // A line break can't add a key of its own.
        assert_eq!(zone_identifier(Some("https://example.com/a\r\nZoneId=0")), "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://example.com/aZoneId=0\r\n");
        assert_eq!(zone_identifier(None), "[ZoneTransfer]\r\nZoneId=3\r\n");
        assert_eq!(zone_identifier(Some("  ")), "[ZoneTransfer]\r\nZoneId=3\r\n");
    }

    #[cfg(windows)]
    #[test]
    fn mark_downloaded_writes_the_zone_identifier_stream() {
        let dir = sharex_test_support::temp_dir("motw");
        let file = dir.join("download.bin");
        std::fs::write(&file, b"data").unwrap();
        mark_downloaded(&file, Some("https://user:pw@example.com/download.bin"));
        let stream = std::fs::read_to_string(with_suffix(&file, ":Zone.Identifier"));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(stream.unwrap(), "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://example.com/download.bin\r\n");
    }
}
