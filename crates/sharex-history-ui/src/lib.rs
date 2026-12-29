//! ShareX's history windows (`ShareX.HistoryLib/Views`): the History window (a list of every task with filters,
//! a preview and the item actions), the Image history window and the Stats window.

mod columns;
mod dialogs;
mod history_window;
mod image_grid;
mod stats_window;
mod menu;
mod preview;
mod widgets;
#[cfg(test)]
mod window_tests;

pub use menu::copy_image_from_file;
pub use history_window::{open_history_window, open_image_history_window, save_open_settings, HistoryView, WindowSettings};
pub use stats_window::{open_stats_window, ShareImage, StatsView};
/// `BitmapConversionHelpers.CreatePreview`'s resize, which the toast notification's preview uses too.
pub use preview::resize_mitchell as resize_preview;

use gpui::App;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub type FileAction = Rc<dyn Fn(&Path, &mut App)>;
pub type ImageDownloader = Arc<dyn Fn(&str, Arc<AtomicBool>) -> anyhow::Result<Vec<u8>> + Send + Sync>;

/// What the windows can ask the application to do with a file (`HistoryWindowServices`). An action that is
/// `None` hides its menu item.
#[derive(Clone, Default)]
pub struct HistoryServices {
    pub upload_file: Option<FileAction>,
    pub edit_image: Option<FileAction>,
    pub edit_image_in_photo_editor: Option<FileAction>,
    pub edit_video: Option<FileAction>,
    pub edit_audio: Option<FileAction>,
    pub trim_video: Option<FileAction>,
    pub trim_animated_gif: Option<FileAction>,
    pub pin_to_screen: Option<FileAction>,
    pub analyze_image: Option<FileAction>,
    /// Shows images in the image viewer, starting at the index.
    pub show_images: Option<Rc<dyn Fn(Vec<PathBuf>, usize, &mut App)>>,
    /// What downloads a remote image URL on a background thread for the History preview pane (`UpdatePreviewAsync`).
    pub download_image: Option<Rc<dyn Fn(&App) -> ImageDownloader>>,
}

/// Tells background work to stop once this is dropped: the work checks the flag now and then.
pub(crate) struct StopOnDrop(Arc<AtomicBool>);

impl StopOnDrop {
    pub(crate) fn new() -> (Self, Arc<AtomicBool>) {
        let stop = Arc::new(AtomicBool::new(false));
        (Self(stop.clone()), stop)
    }
}

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub(crate) fn is_image(path: &str) -> bool {
    !path.is_empty() && sharex_core::files::is_image_file(Path::new(path))
}

pub(crate) fn is_image_url(url: &str) -> bool {
    let trimmed = url.trim();
    let Some(rest) = trimmed
        .get(..8)
        .filter(|s| s.eq_ignore_ascii_case("https://"))
        .map(|_| &trimmed[8..])
        .or_else(|| trimmed.get(..7).filter(|s| s.eq_ignore_ascii_case("http://")).map(|_| &trimmed[7..]))
    else {
        return false;
    };
    let path = rest.split(['?', '#']).next().unwrap_or("");
    let Some((host, file_part)) = path.split_once('/') else {
        return false;
    };
    !host.is_empty() && !file_part.is_empty() && !file_part.ends_with('/') && is_image(file_part)
}

pub(crate) fn is_text(path: &str) -> bool {
    !path.is_empty() && sharex_core::files::is_text_file(Path::new(path))
}

pub(crate) fn is_audio(path: &str) -> bool {
    !path.is_empty() && sharex_core::files::is_audio_file(Path::new(path))
}

pub(crate) fn is_video(path: &str) -> bool {
    !path.is_empty() && sharex_core::files::is_video_file(Path::new(path))
}

pub(crate) fn file_exists(path: &str) -> bool {
    !path.is_empty() && Path::new(path).is_file()
}

/// Fills `{0}` or `{0:N0}` in a .NET format string with a count.
pub(crate) fn format_count(format: &str, n: usize) -> String {
    let digits = n.to_string();
    let grouped = sharex_core::locale::number(n as i64);
    format.replace("{0:N0}", &grouped).replace("{0}", &digits)
}

#[cfg(test)]
mod tests {
    use super::{format_count, is_image_url};

    #[test]
    fn format_count_uses_regional_grouping() {
        let sep = sharex_core::locale::group_separator();
        assert_eq!(format_count("{0:N0} items", 12345), format!("12{sep}345 items"));
        assert_eq!(format_count("{0} items", 12345), "12345 items");
    }

    #[test]
    fn is_image_url_accepts_http_and_https_image_urls() {
        assert!(is_image_url("https://example.com/photo.png"));
        assert!(is_image_url("http://example.com/dir/photo.jpeg"));
        assert!(is_image_url("HTTPS://EXAMPLE.COM/PHOTO.PNG"));
        assert!(is_image_url("HTTP://example.com/anim.GIF"));
        assert!(is_image_url("  https://example.com/icon.ico  "));
        assert!(is_image_url("https://example.com/pic.bmp"));
        assert!(is_image_url("https://example.com/pic.webp"));
        assert!(is_image_url("https://example.com/photo.jpg?size=large#view"));
        assert!(is_image_url("https://example.com/photo.png#section?x=1"));
    }

    #[test]
    fn is_image_url_rejects_non_image_non_http_and_empty_urls() {
        assert!(!is_image_url(""));
        assert!(!is_image_url("   "));
        assert!(!is_image_url("ftp://example.com/photo.png"));
        assert!(!is_image_url("file:///tmp/photo.png"));
        assert!(!is_image_url("/tmp/photo.png"));
        assert!(!is_image_url("photo.png"));
        assert!(!is_image_url("https://example.com"));
        assert!(!is_image_url("https://example.com/"));
        assert!(!is_image_url("https:///photo.png"));
        assert!(!is_image_url("http:///photo.jpg"));
        assert!(!is_image_url("https://example.com/dir.png/"));
        assert!(!is_image_url("https://example.com/.png"));
        assert!(!is_image_url("https://example.com/noext"));
        assert!(!is_image_url("https://example.com/file.txt"));
        assert!(!is_image_url("https://example.com/page.html?img=photo.png"));
        assert!(!is_image_url("https://example.com/page#photo.jpg"));
    }
}
