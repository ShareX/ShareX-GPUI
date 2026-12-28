//! The `file://` URIs the system names files by: the desktop portal's dialogs on Linux, and what macOS asks ShareX to open.

use std::path::PathBuf;

/// The local path of a `file://` URI (with no host or `localhost`), its `%XX` escapes decoded.
pub fn file_uri_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path = rest.strip_prefix("localhost").unwrap_or(rest);
    if !path.starts_with('/') {
        return None;
    }
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let digit = |at: usize| bytes.get(at).and_then(|b| char::from(*b).to_digit(16));
            out.push((digit(i + 1)? * 16 + digit(i + 2)?) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    #[cfg(unix)]
    return Some(PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(out)));
    #[cfg(not(unix))]
    String::from_utf8(out).ok().map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_uri_is_a_local_path() {
        assert_eq!(file_uri_path("file:///home/me/shot%20one.png"), Some(PathBuf::from("/home/me/shot one.png")));
        assert_eq!(file_uri_path("file://localhost/tmp/a.webp"), Some(PathBuf::from("/tmp/a.webp")));
        assert_eq!(file_uri_path("file:///tmp/%C3%A9t%C3%A9.png"), Some(PathBuf::from("/tmp/été.png")));
        assert_eq!(file_uri_path("file://server/share/a.png"), None);
        assert_eq!(file_uri_path("https://example.com/a.png"), None);
        assert_eq!(file_uri_path("file:///tmp/bad%2"), None);
    }
}
