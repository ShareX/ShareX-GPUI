//! The image on the Mac's clipboard as the file it was copied as. arboard gives its pixels without the colour profile,
//! and a screenshot copied by macOS has the display's: its colours came out duller.

use objc2_app_kit::{NSPasteboard, NSPasteboardTypePNG, NSPasteboardTypeTIFF};

/// The bytes of the PNG on the clipboard, else of the TIFF, when it is not too large.
pub(super) fn image_bytes() -> Option<Vec<u8>> {
    let pasteboard = NSPasteboard::generalPasteboard();
    // SAFETY: both are constants of AppKit.
    let types = unsafe { [NSPasteboardTypePNG, NSPasteboardTypeTIFF] };
    let data = types.into_iter().find_map(|kind| pasteboard.dataForType(kind).filter(|data| !data.is_empty()))?;
    (data.len() as u64 <= crate::clipboard_read::MAX_BYTES).then(|| data.to_vec())
}
