//! Helpers shared by the metadata integration tests.

use sharex_tools::metadata::MetadataValue;
use std::path::PathBuf;

/// A new empty folder for one test.
pub fn temp_dir(name: &str) -> PathBuf {
    sharex_test_support::temp_dir(format!("metadata-{name}"))
}

/// The value of `tag` in `group`, if there is one.
pub fn value<'a>(entries: &'a [MetadataValue], group: &str, tag: &str) -> Option<&'a str> {
    entries.iter().find(|e| e.group == group && e.tag == tag).map(|e| e.value.as_str())
}

/// A little-endian TIFF with one IFD entry: Make (0x010F, ASCII).
pub fn tiff_with_make(make: &str) -> Vec<u8> {
    let mut text = make.as_bytes().to_vec();
    text.push(0);
    let mut d = b"II*\0".to_vec();
    d.extend(8u32.to_le_bytes());
    d.extend(1u16.to_le_bytes());
    d.extend(0x010Fu16.to_le_bytes());
    d.extend(2u16.to_le_bytes());
    d.extend((text.len() as u32).to_le_bytes());
    d.extend(26u32.to_le_bytes());
    d.extend(0u32.to_le_bytes());
    d.extend(text);
    d
}

/// A RIFF chunk: its id, its length and its body, padded to an even length.
pub fn riff_chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut d = id.to_vec();
    d.extend((body.len() as u32).to_le_bytes());
    d.extend(body);
    if body.len() % 2 == 1 {
        d.push(0);
    }
    d
}
