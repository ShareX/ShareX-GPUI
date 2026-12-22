//! Helpers shared by the tools' unit tests.

use image::{Rgba, RgbaImage};
use std::path::PathBuf;

/// A `width` x `height` image of one colour.
pub(crate) fn solid(width: u32, height: u32, color: Rgba<u8>) -> RgbaImage {
    RgbaImage::from_pixel(width, height, color)
}

/// A fresh, empty folder under the system temp dir for test `name` of `tool`, unique to this process.
pub(crate) fn temp_folder(tool: &str, name: &str) -> PathBuf {
    sharex_test_support::temp_dir(format!("tools-{tool}-{name}"))
}
