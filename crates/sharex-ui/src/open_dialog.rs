//! The open-file and folder pickers, as the C# app's `OpenFilePickerAsync` and `OpenFolderPickerAsync` show them: with
//! the picker's own title (`PickerOptions.Title`), the system's OK button text, its file types and its start folder.
//! GPUI's `prompt_for_paths` has no title: on Windows it puts its `prompt` on the OK button and keeps the system's
//! title (#829). On Windows this is the system's `IFileOpenDialog` set up as Avalonia's `Win32StorageProvider` sets it
//! up; on Linux it is the desktop portal's FileChooser and on macOS `NSOpenPanel`, with the same title, types and folder.

use crate::save_dialog::FileType;
use gpui::{App, PathPromptOptions, SharedString};
use std::path::{Path, PathBuf};

/// The result of a picker, as GPUI's `App::prompt_for_paths` gives it: the chosen paths, or `None` when the picker was
/// cancelled. Keep it until it resolves: dropping it closes the picker.
pub type OpenReceiver = futures_channel::oneshot::Receiver<anyhow::Result<Option<Vec<PathBuf>>>>;

/// What a picker asks for (`FilePickerOpenOptions`, `FolderPickerOpenOptions`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OpenOptions {
    /// The dialog's title (`Title`); without one the system's.
    pub title: Option<SharedString>,
    /// A folder picker (`OpenFolderPickerAsync`) rather than a file picker.
    pub folders: bool,
    /// More than one may be chosen (`AllowMultiple`).
    pub multiple: bool,
    /// The file types (`FileTypeFilter`), the first one chosen; without any, every file ([`all_files`]). A folder
    /// picker has none.
    pub file_types: Vec<FileType>,
    /// The folder it opens on (`SuggestedStartLocation`) when that exists; otherwise the system's choice, the folder
    /// last used.
    pub start_folder: Option<PathBuf>,
}

impl OpenOptions {
    /// A file picker for one file.
    pub fn file() -> Self {
        Self::default()
    }

    /// A folder picker for one folder.
    pub fn folder() -> Self {
        Self { folders: true, ..Self::default() }
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn multiple(mut self, multiple: bool) -> Self {
        self.multiple = multiple;
        self
    }

    pub fn file_types(mut self, file_types: Vec<FileType>) -> Self {
        self.file_types = file_types;
        self
    }

    pub fn start_folder(mut self, folder: impl Into<PathBuf>) -> Self {
        self.start_folder = Some(folder.into());
        self
    }

    /// The folder it opens on when there is one: a caller that works one out ([`existing_folder`], [`folder_of`])
    /// passes it as it is.
    pub fn start_folder_opt(mut self, folder: Option<PathBuf>) -> Self {
        self.start_folder = folder;
        self
    }

    /// The types the dialog lists: none for a folder picker, every file ([`all_files`]) when none are given, as
    /// `Win32StorageProvider.FiltersToPointer` does for an empty `FileTypeFilter`.
    pub fn dialog_types(&self) -> Vec<FileType> {
        if self.folders {
            Vec::new()
        } else if self.file_types.is_empty() {
            vec![all_files()]
        } else {
            self.file_types.clone()
        }
    }

    /// The folder to open on: the start folder when it is an existing folder (C# callers pass one only then).
    pub fn existing_start_folder(&self) -> Option<&std::path::Path> {
        self.start_folder.as_deref().filter(|f| f.is_dir())
    }

    /// GPUI's options for the same picker, for GPUI's prompt, the fallback where the system's own dialog fails. GPUI
    /// shows `prompt` as the OK button's text on Linux (the portal's accept label) and macOS (`NSOpenPanel.prompt`), as
    /// it did before.
    pub fn to_gpui(&self) -> PathPromptOptions {
        PathPromptOptions { files: !self.folders, directories: self.folders, multiple: self.multiple, prompt: self.title.clone() }
    }
}

/// Every file (`FilePickerFileTypes.All`: "All", `*.*`).
pub fn all_files() -> FileType {
    FileType::all(sharex_l10n::tr(sharex_l10n::ui::FileDialog_All))
}

/// `FilePickerFileTypes.ImageAll`: "All Images", the formats Avalonia lists for an image picker.
pub fn image_all() -> FileType {
    FileType::new(sharex_l10n::tr(sharex_l10n::ui::FileDialog_All_images), &["png", "jpg", "jpeg", "gif", "bmp", "webp"])
}

/// `FileTypeFilter = [FilePickerFileTypes.ImageAll]`, the file types of most image pickers.
pub fn image_all_types() -> Vec<FileType> {
    vec![image_all()]
}

/// The five types of `SkiaImageHelpers.OpenImageFileDialog`: Image files, PNG, JPEG, GIF and BMP.
pub fn image_file_types() -> Vec<FileType> {
    let image_files = sharex_l10n::tr(sharex_l10n::helpers::ImageHelpers_Image_files);
    vec![
        FileType::new(format!("{image_files} (*.png, *.jpg, *.jpeg, *.jpe, *.jfif, *.gif, *.bmp)"), &["png", "jpg", "jpeg", "jpe", "jfif", "gif", "bmp"]),
        FileType::new("PNG (*.png)", &["png"]),
        FileType::new("JPEG (*.jpg, *.jpeg, *.jpe, *.jfif)", &["jpg", "jpeg", "jpe", "jfif"]),
        FileType::new("GIF (*.gif)", &["gif"]),
        FileType::new("BMP (*.bmp)", &["bmp"]),
    ]
}

/// A type that reads `extensions` (without the dot, any case) followed by every file (`FilePickerFileTypes.All`), as
/// the custom pickers list them.
pub fn type_and_all(name: impl Into<String>, extensions: &[&str]) -> Vec<FileType> {
    vec![FileType::new(name, extensions), all_files()]
}

/// A folder as a picker's `SuggestedStartLocation` has it: `path` when it is a non-blank existing folder (C# passes
/// one only after `Directory.Exists`); otherwise none, and the system chooses.
pub fn existing_folder(path: impl AsRef<Path>) -> Option<PathBuf> {
    let path = path.as_ref();
    (!path.as_os_str().is_empty() && path.is_dir()).then(|| path.to_path_buf())
}

/// The folder a file is in, when it exists (`Path.GetDirectoryName(file)` then `Directory.Exists`); none for a blank
/// path or a file with no folder part.
pub fn folder_of(file: impl AsRef<Path>) -> Option<PathBuf> {
    file.as_ref().parent().and_then(existing_folder)
}

/// Asks for files or a folder and says why it couldn't. The picker is owned by the active window, which it blocks until
/// it closes, and the UI thread keeps running meanwhile.
pub fn prompt(options: OpenOptions, cx: &App) -> OpenReceiver {
    crate::sys::prompt_for_paths(options, cx)
}

/// [`prompt`] for files: the chosen paths, or none when the picker was cancelled or couldn't be shown, which is logged. It
/// opens at once; dropping the future closes it.
pub fn prompt_for_paths(options: OpenOptions, cx: &App) -> impl Future<Output = Option<Vec<PathBuf>>> + use<> {
    let receiver = prompt(options, cx);
    async move {
        receiver.await.ok()?.unwrap_or_else(|e| {
            log::warn!("the open dialog failed: {e:#}");
            None
        })
    }
}

/// [`prompt_for_paths`] for one file or folder.
pub fn prompt_for_path(options: OpenOptions, cx: &App) -> impl Future<Output = Option<PathBuf>> + use<> {
    let paths = prompt_for_paths(options, cx);
    async move { picked_file(paths.await) }
}

/// The file a picker for one gives: the first path, or none when it was cancelled.
fn picked_file(paths: Option<Vec<PathBuf>>) -> Option<PathBuf> {
    paths?.into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_picker_without_types_lists_every_file() {
        let picker = OpenOptions::file().title("Select image");
        assert_eq!(picker.dialog_types(), vec![FileType::all("All")]);
        assert_eq!(picker.dialog_types()[0].pattern(), "*.*");
        let images = OpenOptions::file().file_types(vec![FileType::new("Images", &["png", "jpg"]), all_files()]);
        assert_eq!(images.dialog_types().len(), 2);
        assert_eq!(images.dialog_types()[0].pattern(), "*.png;*.jpg");
    }

    #[test]
    fn a_picker_for_one_file_gives_the_first_path_or_none() {
        assert_eq!(picked_file(None), None);
        assert_eq!(picked_file(Some(Vec::new())), None);
        assert_eq!(picked_file(Some(vec!["a.png".into(), "b.png".into()])), Some(PathBuf::from("a.png")));
    }

    #[test]
    fn a_folder_picker_lists_no_types() {
        assert!(OpenOptions::folder().dialog_types().is_empty());
        assert!(OpenOptions::folder().file_types(vec![all_files()]).dialog_types().is_empty());
    }

    #[test]
    fn the_title_is_not_the_ok_buttons_text_outside_gpui() {
        let picker = OpenOptions::folder().title("Choose output folder");
        assert_eq!(picker.title.as_deref(), Some("Choose output folder"));
        let gpui = picker.to_gpui();
        assert!(gpui.directories && !gpui.files && !gpui.multiple);
        assert_eq!(gpui.prompt.as_deref(), Some("Choose output folder"));
        let files = OpenOptions::file().multiple(true).to_gpui();
        assert!(files.files && !files.directories && files.multiple && files.prompt.is_none());
    }

    #[test]
    fn only_an_existing_start_folder_is_used() {
        let here = std::env::temp_dir();
        assert_eq!(OpenOptions::folder().start_folder(&here).existing_start_folder(), Some(here.as_path()));
        let missing = here.join("sharex-ui-no-such-start-folder");
        assert_eq!(OpenOptions::folder().start_folder(missing).existing_start_folder(), None);
        assert_eq!(OpenOptions::file().existing_start_folder(), None);
    }

    #[test]
    fn the_image_presets_are_the_c_sharp_ones() {
        let all = image_all();
        assert_eq!(all.name, "All Images");
        assert_eq!(all.pattern(), "*.png;*.jpg;*.jpeg;*.gif;*.bmp;*.webp");
        assert_eq!(image_all_types(), vec![all]);
        let five = image_file_types();
        assert_eq!(five.len(), 5);
        assert_eq!(five[0].pattern(), "*.png;*.jpg;*.jpeg;*.jpe;*.jfif;*.gif;*.bmp");
        assert!(five[0].name.ends_with(" (*.png, *.jpg, *.jpeg, *.jpe, *.jfif, *.gif, *.bmp)"));
        assert_eq!(five[2].name, "JPEG (*.jpg, *.jpeg, *.jpe, *.jfif)");
        assert_eq!(five[4].pattern(), "*.bmp");
        let custom = type_and_all("CSS files", &["css"]);
        assert_eq!(custom, vec![FileType::new("CSS files", &["css"]), all_files()]);
    }

    #[test]
    fn a_start_folder_is_the_folder_when_it_exists() {
        let here = std::env::temp_dir();
        assert_eq!(existing_folder(&here), Some(here.clone()));
        assert_eq!(existing_folder(""), None);
        assert_eq!(existing_folder(here.join("sharex-ui-no-such-start-folder")), None);
        // A file is not a folder.
        let file = here.join(format!("sharex-ui-start-folder-{}.txt", std::process::id()));
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(existing_folder(&file), None);
        assert_eq!(folder_of(&file), Some(here));
        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn the_folder_of_a_file_needs_a_folder_that_exists() {
        let here = std::env::temp_dir();
        assert_eq!(folder_of(here.join("sharex-ui-no-such-file.mp4")), Some(here.clone()));
        assert_eq!(folder_of(here.join("sharex-ui-no-such-folder").join("clip.mp4")), None);
        assert_eq!(folder_of(""), None);
        assert_eq!(folder_of("clip.mp4"), None);
        let picker = OpenOptions::file().start_folder_opt(folder_of(here.join("clip.mp4")));
        assert_eq!(picker.existing_start_folder(), Some(here.as_path()));
        assert_eq!(OpenOptions::file().start_folder_opt(None).existing_start_folder(), None);
    }
}
