//! The OCR tool's logic that needs no window (`ShareX.Tools/Tools/OCR`): service links and where the recognized text
//! is saved. Recognition itself is `sharex_ocr`.

use std::path::{Path, PathBuf};

/// `Environment.NewLine`, between the recognized lines.
pub use crate::sys::LINE_ENDING;

/// `OCRServiceLinkOption.GenerateLink`: the service's URL with the text, URL encoded, in place of `{0}`
/// (`string.Format`, so `{{` and `}}` are braces). Nothing for empty text or URL, or a URL `string.Format` rejects.
pub fn generate_link(url: &str, input: &str) -> Option<String> {
    if input.trim().is_empty() || url.trim().is_empty() {
        return None;
    }
    let encoded = url_encode(input);
    let mut out = String::with_capacity(url.len() + encoded.len());
    let mut chars = url.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                out.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                out.push('}');
            }
            '{' => {
                // Only `{0}` has an argument; `{0,n}` and `{0:f}` format the one string the same way.
                let mut closed = false;
                let item: String = chars.by_ref().take_while(|&c| { closed = c == '}'; !closed }).collect();
                let index = item.split([',', ':']).next().unwrap_or_default().trim();
                if index != "0" || !closed {
                    return None;
                }
                out.push_str(&encoded);
            }
            '}' => return None,
            c => out.push(c),
        }
    }
    Some(out)
}

/// `URLHelpers.URLEncode` and `Uri.EscapeDataString`: every UTF-8 byte percent encoded except the unreserved characters.
pub(crate) fn url_encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `Path.ChangeExtension(filePath, "txt")`: where the text read from an image file is saved.
pub fn text_file_path(image_path: &Path) -> PathBuf {
    image_path.with_extension("txt")
}

/// `File.WriteAllText(path, text, Encoding.UTF8)`: UTF-8 with its byte order mark, as .NET writes it.
pub fn save_text(path: &Path, text: &str) -> std::io::Result<()> {
    let mut bytes = Vec::with_capacity(text.len() + 3);
    bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    bytes.extend_from_slice(text.as_bytes());
    std::fs::write(path, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_put_the_encoded_text_in_place_of_0() {
        assert_eq!(generate_link("https://www.google.com/search?q={0}", "Hello world & more").unwrap(), "https://www.google.com/search?q=Hello%20world%20%26%20more");
        assert_eq!(generate_link("https://www.deepl.com/translator#auto/en/{0}", "é").unwrap(), "https://www.deepl.com/translator#auto/en/%C3%A9");
        assert_eq!(generate_link("https://x/{{q}}={0}", "a").unwrap(), "https://x/{q}=a");
        assert_eq!(generate_link("https://x/no-placeholder", "a").unwrap(), "https://x/no-placeholder");
    }

    #[test]
    fn links_need_text_a_url_and_a_valid_format() {
        assert_eq!(generate_link("https://x/{0}", "  "), None);
        assert_eq!(generate_link(" ", "text"), None);
        assert_eq!(generate_link("https://x/{1}", "text"), None);
        assert_eq!(generate_link("https://x/}", "text"), None);
        assert_eq!(generate_link("https://x/{0", "text"), None);
    }

    #[test]
    fn text_is_saved_beside_the_image_with_a_bom() {
        assert_eq!(text_file_path(Path::new("a/b/shot.png")), Path::new("a/b/shot.txt"));
        let path = sharex_test_support::temp_path("ocr-text.txt");
        save_text(&path, "héllo").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"\xEF\xBB\xBFh\xC3\xA9llo");
    }
}
