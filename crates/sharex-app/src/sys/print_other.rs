//! Printing on Linux: not yet, as in the reference, whose `PrintHelper.Print` throws
//! `PlatformNotSupportedException` there.

use super::PrintOutcome;

/// Whether this system prints.
pub const AVAILABLE: bool = false;

/// No printer here: the preview uses 8.5 x 11 inches.
pub fn default_page_size() -> Option<(u32, u32)> {
    None
}

/// Prints nothing.
pub fn print_page(_owner: isize, _show_dialog: bool, _printer_override: &str, _render: &dyn Fn((u32, u32)) -> image::RgbaImage) -> Result<PrintOutcome, String> {
    Err("printing is not available on this platform".into())
}
