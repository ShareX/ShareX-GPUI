//! A save dialog that lists the file types it saves under "Save as type", as the C# app's `SaveFilePickerAsync` with
//! `FileTypeChoices` does. GPUI's own save prompt offers only "All files" (D083, #852). On Windows this is the system's
//! `IFileSaveDialog` with the types, on Linux the XDG desktop portal's FileChooser with a filter for each, and on macOS
//! AppKit's `NSSavePanel` limited to the types (with a Format menu of them from macOS 15).

use gpui::App;
use std::path::{Path, PathBuf};

/// The result of a save dialog, as GPUI's `App::prompt_for_new_path` gives it: the chosen path, or `None` when the
/// dialog was cancelled.
pub type SaveReceiver = futures_channel::oneshot::Receiver<anyhow::Result<Option<PathBuf>>>;

/// One entry of "Save as type" (`FilePickerFileType`): its name and its extensions without the dot; `*` is every file
/// (`FilePickerFileTypes.All`, `*.*`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileType {
    pub name: String,
    pub extensions: Vec<String>,
}

impl FileType {
    pub fn new(name: impl Into<String>, extensions: &[&str]) -> Self {
        Self { name: name.into(), extensions: extensions.iter().map(|e| e.to_string()).collect() }
    }

    /// Every file (`FilePickerFileTypes.All`, or a filter's `*.*`).
    pub fn all(name: impl Into<String>) -> Self {
        Self::new(name, &["*"])
    }

    /// The dialog's pattern for the type (`*.png;*.webp`, or `*.*`).
    pub fn pattern(&self) -> String {
        self.extensions.iter().map(|e| if e == "*" { "*.*".to_owned() } else { format!("*.{e}") }).collect::<Vec<_>>().join(";")
    }

    /// The extension a name typed without one gets with this type: its first, unless that is every file.
    pub fn default_extension(&self) -> Option<&str> {
        self.extensions.first().map(String::as_str).filter(|e| *e != "*")
    }
}

/// `path` with the extension `extension` added when it was typed without one (`DefaultExtension`). A name with points in it,
/// such as a date or a version ("Screen 03.12.2026", "v1.2"), has none and keeps all of it.
pub fn with_default_extension(path: PathBuf, extension: &str) -> PathBuf {
    if has_extension(&path) {
        return path;
    }
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return path };
    path.with_file_name(format!("{}.{}", name.trim_end_matches('.'), extension.trim_start_matches('.')))
}

/// Whether the end of the name is a file extension: up to ten letters and digits, not only digits.
fn has_extension(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        (1..=10).contains(&e.len()) && e.bytes().all(|b| b.is_ascii_alphanumeric()) && e.bytes().any(|b| b.is_ascii_alphabetic())
    })
}

/// `SkiaImageHelpers.SaveImageFilter`: the image formats ShareX saves, PNG first.
pub fn image_types() -> Vec<FileType> {
    vec![
        FileType::new("PNG (*.png)", &["png"]),
        FileType::new("JPEG (*.jpg, *.jpeg, *.jpe, *.jfif)", &["jpg", "jpeg", "jpe", "jfif"]),
        FileType::new("WebP (*.webp)", &["webp"]),
        FileType::new("GIF (*.gif)", &["gif"]),
        FileType::new("BMP (*.bmp)", &["bmp"]),
    ]
}

/// The type the dialog starts on for `suggested_name`: the first type that has the name's extension, else the first
/// type (0-based). Every-file types are skipped, as `GetSaveImageFilterIndex` picks the format's own.
pub fn initial_type(types: &[FileType], suggested_name: Option<&str>) -> usize {
    let ext = suggested_name.and_then(|n| Path::new(n).extension()).map(|e| e.to_string_lossy().to_lowercase());
    ext.and_then(|ext| types.iter().position(|t| t.extensions.iter().any(|e| e != "*" && e.eq_ignore_ascii_case(&ext)))).unwrap_or(0)
}

/// Asks where to save, starting in `directory` with `suggested_name`, listing `types` under "Save as type"; a name
/// typed without an extension gets the chosen type's. Without types it is GPUI's prompt.
pub fn prompt_for_new_path(directory: &Path, suggested_name: Option<&str>, types: &[FileType], cx: &App) -> SaveReceiver {
    prompt_for_new_path_titled(directory, suggested_name, types, None, cx)
}

/// [`prompt_for_new_path`] with the dialog's own title (Avalonia's `FilePickerSaveOptions.Title`), or the system's
/// without one. GPUI's prompt, used without types, has no title.
pub fn prompt_for_new_path_titled(directory: &Path, suggested_name: Option<&str>, types: &[FileType], title: Option<&str>, cx: &App) -> SaveReceiver {
    if types.is_empty() {
        return cx.prompt_for_new_path(directory, suggested_name);
    }
    crate::sys::prompt_for_new_path(directory, suggested_name, types, title, cx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dialog_starts_on_the_suggested_names_type() {
        let image = [FileType::new("PNG", &["png"]), FileType::new("WebP", &["webp"]), FileType::all("All files")];
        assert_eq!(initial_type(&image, Some("photo-output.png")), 0);
        assert_eq!(initial_type(&image, Some("photo.WEBP")), 1);
        assert_eq!(initial_type(&image, Some("photo.jpg")), 0);
        assert_eq!(initial_type(&image, None), 0);
        assert_eq!(initial_type(&image_types(), Some("shot.jfif")), 1);
        assert_eq!(FileType::new("Images", &["png", "jpg"]).pattern(), "*.png;*.jpg");
        assert_eq!(FileType::all("All").pattern(), "*.*");
        assert_eq!((FileType::all("All").default_extension(), image[1].default_extension()), (None, Some("webp")));
    }
}
