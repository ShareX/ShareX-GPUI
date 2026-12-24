//! The task context menu of the thumbnail and list views (`MainWindow.BuildTaskContextMenu`, with `BuildOpenTaskMenu`
//! and `BuildCopyTaskMenu`), the menu of the area beside the tasks, the window's keys (`OnWindowKeyDown`: Escape, the
//! task shortcuts and Ctrl+V) and what they run (`UploadInfoManager`, `UploadInfoStatus`).
//!
//! The menu is built from the selection each time it opens. An entry the C# app hides is left out.

use sharex_core::files::{file_name, file_stem};
use super::MainWindow;
use crate::message_box::{Buttons, DialogResult, MessageBox};
use crate::state::AppState;
use crate::tasks::TaskItem;
use gpui::{App, AppContext, Bounds, Context, IntoElement, Pixels, Point, Styled, Window, canvas, px};
use sharex_core::destinations::{FILE_DESTINATIONS, URL_SHARING_SERVICES, URL_SHORTENERS};
use sharex_core::external_program::ExternalProgram;
use crate::upload_info::{is_image_url, pattern};
use sharex_core::files::{is_audio_file, is_image_file, is_text_file, is_video_file};
use sharex_core::name_parser::NameParser;
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr};
use sharex_ui::flyout::{FlyoutEntry, FlyoutMenu};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// `UploadInfoStatus`: what a selected task has, worked out when the menu opens or a shortcut runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Status {
    pub url: bool,
    pub shortened_url: bool,
    pub thumbnail_url: bool,
    pub deletion_url: bool,
    /// The URL's last part has a dot (`URLHelpers.IsFileURL`).
    pub file_url: bool,
    pub image_url: bool,
    /// The file path has an extension (`Path.HasExtension`).
    pub file_path_valid: bool,
    pub file_exists: bool,
    pub thumbnail_file_exists: bool,
    pub image_file: bool,
    pub video_file: bool,
    pub audio_file: bool,
    pub text_file: bool,
    /// The file exists and ends in `.gif` (`TrimAnimatedGif`).
    pub gif_file: bool,
    /// `WorkerTask.IsWorking`.
    pub working: bool,
    /// `Info.Result.IsError`.
    pub error: bool,
    /// `Info.Result.Response` is not empty.
    pub response: bool,
}

fn non_empty(s: &Option<String>) -> Option<&str> {
    s.as_deref().filter(|s| !s.is_empty())
}

fn has_extension(p: &Path) -> bool {
    p.extension().is_some_and(|e| !e.is_empty())
}

/// `URLHelpers.IsFileURL`: the part after the last `/` has a dot.
fn is_file_url(url: &str) -> bool {
    url.rfind('/').is_some_and(|i| url[i + 1..].contains('.'))
}

impl Status {
    /// The status of `task`; `exists` checks a file on disk (`File.Exists`).
    pub(super) fn of(task: &TaskItem, exists: &dyn Fn(&Path) -> bool) -> Self {
        let url = non_empty(&task.url);
        let file_url = url.is_some_and(is_file_url);
        let path = task.file_path.as_deref().filter(|p| has_extension(p));
        let existing = path.filter(|p| exists(p));
        let thumbnail = task.thumbnail_file.as_deref().filter(|p| has_extension(p));
        Status {
            url: url.is_some(),
            shortened_url: non_empty(&task.shortened_url).is_some(),
            thumbnail_url: non_empty(&task.thumbnail_url).is_some(),
            deletion_url: non_empty(&task.deletion_url).is_some(),
            file_url,
            image_url: file_url && url.is_some_and(is_image_url),
            file_path_valid: path.is_some(),
            file_exists: existing.is_some(),
            thumbnail_file_exists: thumbnail.is_some_and(exists),
            image_file: existing.is_some_and(is_image_file),
            video_file: existing.is_some_and(is_video_file),
            audio_file: existing.is_some_and(is_audio_file),
            text_file: existing.is_some_and(is_text_file),
            gif_file: existing.is_some_and(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("gif"))),
            working: crate::tasks::is_working(task.status),
            error: match &task.upload_result {
                Some(r) => r.is_error(),
                None => task.error.is_some(),
            },
            response: task.upload_result.as_ref().is_some_and(|r| !r.response.is_empty()),
        }
    }
}

/// What the Open submenu opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OpenItem {
    Url,
    ShortenedUrl,
    ThumbnailUrl,
    DeletionUrl,
    File,
    Folder,
    ThumbnailFile,
}

/// What the Copy submenu copies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CopyItem {
    Url,
    ShortenedUrl,
    ThumbnailUrl,
    DeletionUrl,
    File,
    Image,
    ImageDimensions,
    Text,
    ThumbnailFile,
    ThumbnailImage,
    HtmlLink,
    HtmlImage,
    HtmlLinkedImage,
    ForumLink,
    ForumImage,
    ForumLinkedImage,
    MarkdownLink,
    MarkdownImage,
    MarkdownLinkedImage,
    FilePath,
    FileName,
    FileNameWithExtension,
    Folder,
    /// The clipboard content format at this index of `ClipboardContentFormats`.
    Custom(usize),
}

/// What a menu entry or a task shortcut runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    ShowErrors,
    StopUpload,
    Open(OpenItem),
    Copy(CopyItem),
    /// Enter (`TryOpen`).
    TryOpen,
    /// Ctrl+C (`TryCopy`).
    TryCopy,
    Upload,
    Download,
    EditImage,
    PhotoEditor,
    ResizeImage,
    EditVideo,
    EditAudio,
    TrimVideo,
    TrimGif,
    BeautifyImage,
    ImageEffects,
    PinToScreen,
    DeleteItem,
    DeleteFile,
    DeleteRemotely,
    /// Shortens the URL with this `UrlShortenerType`.
    Shorten(&'static str),
    /// Shares the URL with this `URLSharingServices`.
    Share(&'static str),
    AnalyzeImage,
    GoogleLens,
    BingVisualSearch,
    QrCode,
    Ocr,
    /// `UploadInfoManager.CombineImages(orientation)`: combines the selected images with this orientation.
    CombineImages(sharex_core::settings::ImageCombinerOrientation),
    ShowResponse,
    ClearTasks,
    SwitchView,
    /// Ctrl+V (`UploadManager.ClipboardUploadMainWindow`): not a menu entry.
    ClipboardUpload,
    /// Runs the default task settings' action at this index on the first selected task's file.
    RunAction(usize),
}

/// The submenus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Submenu {
    Open,
    Copy,
    /// The external programs (`BuildExternalActionsMenu`).
    RunAction,
    ShortenUrl,
    ShareUrl,
    /// Combine images horizontally or vertically (`BuildCombineImagesMenu`).
    CombineImages,
}

/// An entry of the menu, before it becomes a `FlyoutEntry`.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Node {
    Item { command: Command, label: String, icon: &'static str, gesture: Option<&'static str>, enabled: bool },
    Menu { submenu: Submenu, label: String, icon: &'static str, enabled: bool, children: Vec<Node> },
    Separator,
}

fn item(command: Command, label: impl Into<String>, icon: &'static str) -> Node {
    Node::Item { command, label: label.into(), icon, gesture: None, enabled: true }
}

fn keyed(command: Command, label: impl Into<String>, icon: &'static str, gesture: &'static str) -> Node {
    Node::Item { command, label: label.into(), icon, gesture: Some(gesture), enabled: true }
}

fn menu(submenu: Submenu, label: &str, icon: &'static str, children: Vec<Node>) -> Node {
    Node::Menu { submenu, label: label.to_string(), icon, enabled: true, children }
}

/// Leaves out the separators that would come first, last or right after another one, as the reference's menus do.
fn tidy(nodes: Vec<Node>) -> Vec<Node> {
    let mut out: Vec<Node> = Vec::new();
    let mut pending = false;
    for node in nodes {
        match node {
            Node::Separator => pending = !out.is_empty(),
            node => {
                if std::mem::take(&mut pending) {
                    out.push(Node::Separator);
                }
                out.push(node);
            }
        }
    }
    out
}

/// What the menu is built from.
pub(super) struct MenuInput<'a> {
    /// The selected tasks, in selection order (`UploadInfoManager.SelectedItems`).
    pub selected: &'a [Status],
    pub list_view: bool,
    /// `ThumbnailItems.Count`.
    pub task_count: usize,
    /// `SystemOptions.DisableUpload`, or the Disable upload setting ([`crate::upload::uploads_disabled`]).
    pub disable_upload: bool,
    /// The descriptions of `ClipboardContentFormats`.
    pub clipboard_formats: &'a [String],
    /// The actions for the first selected task's file (`HasExternalActions`, `BuildExternalActionsMenu`): each one's
    /// index in the default task settings' list and its menu text.
    pub external_actions: &'a [(usize, String)],
    /// `CanDeleteAmazonS3Object` for the first selected task.
    pub remote_delete: bool,
}

/// `ClearTasksText` and `CreateSwitchTaskViewModeItem`: the two entries the menu beside the tasks also has. Clear is
/// only there while there are tasks.
fn view_entries(list_view: bool, task_count: usize) -> Vec<Node> {
    let mut entries = Vec::new();
    if task_count > 0 {
        let clear = if list_view { m::MainWindow_ClearTaskList } else { m::MainWindow_ClearThumbnailView };
        entries.push(item(Command::ClearTasks, tr(clear), i::CLEAR_LIST));
    }
    entries.push(if list_view {
        item(Command::SwitchView, tr(m::MainWindow_SwitchToThumbnailView), i::GRID)
    } else {
        item(Command::SwitchView, tr(m::MainWindow_SwitchToListView), i::LIST_VIEW)
    });
    entries
}

/// The menu of the area beside the tasks (`OnMainContentPointerReleased`).
pub(super) fn area_menu(list_view: bool, task_count: usize) -> Vec<Node> {
    view_entries(list_view, task_count)
}

/// `BuildTaskContextMenu`: the entries the selection shows, in the reference's order.
pub(super) fn task_menu(input: &MenuInput) -> Vec<Node> {
    let all = input.selected;
    let Some(&s) = all.first() else {
        // Nothing selected (a right release on a task after a press beside the tasks): only the view entries.
        return view_entries(input.list_view, input.task_count);
    };
    let working = all.iter().any(|x| x.working);
    let idle = !working;
    let uploads = !input.disable_upload;
    let any_image = all.iter().any(|x| x.image_file);
    let mut v = Vec::new();
    let mut add = |show: bool, node: Node| {
        if show {
            v.push(node);
        }
    };
    add(idle && s.error, item(Command::ShowErrors, tr(m::MainWindow_ShowErrors), i::WARNING));
    add(working, item(Command::StopUpload, tr(m::MainWindow_StopUpload), i::CIRCLE_STOP));
    add(true, menu(Submenu::Open, tr(m::MainWindow_Open), i::EXTERNAL_LINK, open_menu(s)));
    add(idle, menu(Submenu::Copy, tr(m::MainWindow_Copy), i::COPY, copy_menu(s, all, input.clipboard_formats)));
    add(uploads && idle && s.file_exists, keyed(Command::Upload, tr(m::MainWindow_UploadSelectedFile), i::FILE_UPLOAD, "Ctrl+U"));
    add(idle && s.file_url, keyed(Command::Download, tr(m::MainWindow_DownloadSelectedUrl), i::DOWNLOAD, "Ctrl+D"));
    add(idle && s.image_file, keyed(Command::EditImage, tr(m::MainWindow_EditImage), i::IMAGE_EDITOR, "Ctrl+E"));
    add(idle && any_image, item(Command::PhotoEditor, tr(m::MainWindow_EditImageInPhotoEditor), i::LAYERS));
    add(idle && any_image, item(Command::ResizeImage, tr(m::MainWindow_ResizeImage), i::RESIZE));
    add(idle && s.video_file, item(Command::EditVideo, tr(sharex_l10n::video_editor::EditVideo), i::FILM));
    add(idle && s.audio_file, item(Command::EditAudio, tr(sharex_l10n::audio_editor::EditAudio), i::AUDIO));
    add(idle && s.video_file, item(Command::TrimVideo, tr(m::MainWindow_TrimVideo), i::SCISSORS));
    add(idle && s.gif_file, item(Command::TrimGif, tr(m::MainWindow_TrimAnimatedGif), i::SCISSORS));
    add(idle && s.image_file, item(Command::BeautifyImage, tr(m::MainWindow_BeautifyImage), i::IMAGE_BEAUTIFIER));
    add(idle && s.image_file, item(Command::ImageEffects, tr(m::MainWindow_AddImageEffects), i::MAGIC_WAND));
    add(idle && s.image_file, keyed(Command::PinToScreen, tr(m::MainWindow_PinToScreen), i::PIN, "Ctrl+P"));
    add(
        idle && !input.external_actions.is_empty(),
        menu(Submenu::RunAction, tr(m::MainWindow_RunAction), i::PLAY, input.external_actions.iter().map(|(index, name)| item(Command::RunAction(*index), name.clone(), i::PLAY)).collect()),
    );
    add(idle, keyed(Command::DeleteItem, tr(m::MainWindow_DeleteSelectedItem), i::TRASH, "Delete"));
    add(idle && s.file_exists, keyed(Command::DeleteFile, tr(m::MainWindow_DeleteSelectedFile), i::FILE_DELETE, "Shift+Delete"));
    add(all.len() == 1 && idle && input.remote_delete, item(Command::DeleteRemotely, tr(m::MainWindow_DeleteItemRemotely), i::CLOUD_OFF));
    add(uploads && idle && s.url, menu(Submenu::ShortenUrl, tr(m::MainWindow_ShortenSelectedUrl), i::SHORT_LINK, shortener_menu()));
    add(uploads && idle && s.url, menu(Submenu::ShareUrl, tr(m::MainWindow_ShareSelectedUrl), i::SHARE, sharing_menu()));
    add(idle && s.image_file, item(Command::AnalyzeImage, tr(m::MainWindow_AnalyzeImage), i::ROBOT));
    add(idle && s.url, item(Command::GoogleLens, tr(m::MainWindow_SearchWithGoogleLens), i::SEARCH));
    add(idle && s.url, item(Command::BingVisualSearch, tr(m::MainWindow_SearchWithBingVisualSearch), i::INSPECT_WINDOW));
    add(idle && s.url, item(Command::QrCode, tr(m::MainWindow_ShowQRCode), i::QR_CODE));
    add(idle && s.image_file, item(Command::Ocr, tr(m::MainWindow_OCRImage), i::TEXT_RECOGNITION));
    add(idle && all.iter().filter(|x| x.image_file).count() > 1, menu(Submenu::CombineImages, tr(m::MainWindow_CombineImagesDialog), i::COMBINE, combine_images_menu()));
    add(idle && s.response, item(Command::ShowResponse, tr(m::MainWindow_ShowResponse), i::FILE_TEXT));
    v.push(Node::Separator);
    v.extend(view_entries(input.list_view, input.task_count));
    tidy(v)
}

/// `BuildOpenTaskMenu`: the first selected task's URLs and files.
fn open_menu(s: Status) -> Vec<Node> {
    let mut v = Vec::new();
    let mut add = |show: bool, node: Node| {
        if show {
            v.push(node);
        }
    };
    add(s.url, keyed(Command::Open(OpenItem::Url), tr(m::MainWindow_Url), i::LINK, "Return"));
    add(s.shortened_url, item(Command::Open(OpenItem::ShortenedUrl), tr(m::MainWindow_ShortenedUrl), i::SHORT_LINK));
    add(s.thumbnail_url, item(Command::Open(OpenItem::ThumbnailUrl), tr(m::MainWindow_ThumbnailUrl), i::IMAGE));
    add(s.deletion_url, item(Command::Open(OpenItem::DeletionUrl), tr(m::MainWindow_DeletionUrl), i::TRASH));
    v.push(Node::Separator);
    let mut add = |show: bool, node: Node| {
        if show {
            v.push(node);
        }
    };
    add(s.file_exists, keyed(Command::Open(OpenItem::File), tr(m::MainWindow_File), i::FILE, "Ctrl+Return"));
    add(s.file_exists, keyed(Command::Open(OpenItem::Folder), tr(m::MainWindow_Folder), i::FOLDER_OPEN, "Shift+Return"));
    add(s.thumbnail_file_exists, item(Command::Open(OpenItem::ThumbnailFile), tr(m::MainWindow_ThumbnailFile), i::FILE_IMAGE));
    tidy(v)
}

/// `BuildCopyTaskMenu`: the URLs of every selected task, the first one's file, the formatted links, the paths, and the
/// clipboard content formats.
fn copy_menu(s: Status, all: &[Status], formats: &[String]) -> Vec<Node> {
    let any = |f: fn(&Status) -> bool| all.iter().any(f);
    let c = |item_: CopyItem| Command::Copy(item_);
    let mut v = Vec::new();
    let mut add = |show: bool, node: Node| {
        if show {
            v.push(node);
        }
    };
    add(any(|x| x.url), keyed(c(CopyItem::Url), tr(m::MainWindow_Url), i::LINK, "Ctrl+C"));
    add(any(|x| x.shortened_url), item(c(CopyItem::ShortenedUrl), tr(m::MainWindow_ShortenedUrl), i::SHORT_LINK));
    add(any(|x| x.thumbnail_url), item(c(CopyItem::ThumbnailUrl), tr(m::MainWindow_ThumbnailUrl), i::IMAGE));
    add(any(|x| x.deletion_url), item(c(CopyItem::DeletionUrl), tr(m::MainWindow_DeletionUrl), i::TRASH));
    add(true, Node::Separator);
    add(s.file_exists, keyed(c(CopyItem::File), tr(m::MainWindow_File), i::FILE, "Shift+C"));
    add(s.image_file, keyed(c(CopyItem::Image), tr(m::MainWindow_Image), i::IMAGE, "Alt+C"));
    add(s.image_file, item(c(CopyItem::ImageDimensions), tr(m::MainWindow_ImageDimensions), i::RULER));
    add(s.text_file, item(c(CopyItem::Text), tr(m::MainWindow_Text), i::FILE_TEXT));
    add(s.thumbnail_file_exists, item(c(CopyItem::ThumbnailFile), tr(m::MainWindow_ThumbnailFile), i::FILE_IMAGE));
    add(s.thumbnail_file_exists, item(c(CopyItem::ThumbnailImage), tr(m::MainWindow_ThumbnailImage), i::IMAGES));
    add(true, Node::Separator);
    add(any(|x| x.url), item(c(CopyItem::HtmlLink), tr(m::MainWindow_HtmlLink), i::CODE));
    add(any(|x| x.image_url), item(c(CopyItem::HtmlImage), tr(m::MainWindow_HtmlImage), i::FILE_CODE));
    add(any(|x| x.image_url && x.thumbnail_url), item(c(CopyItem::HtmlLinkedImage), tr(m::MainWindow_HtmlLinkedImage), i::BRACES));
    add(any(|x| x.url), item(c(CopyItem::ForumLink), tr(m::MainWindow_ForumLink), i::MESSAGE));
    add(any(|x| x.image_url && x.url), item(c(CopyItem::ForumImage), tr(m::MainWindow_ForumImage), i::MESSAGES));
    add(any(|x| x.image_url && x.thumbnail_url), item(c(CopyItem::ForumLinkedImage), tr(m::MainWindow_ForumLinkedImage), i::MESSAGE_SHARE));
    add(any(|x| x.url), item(c(CopyItem::MarkdownLink), tr(m::MainWindow_MarkdownLink), i::LINK));
    add(any(|x| x.image_url), item(c(CopyItem::MarkdownImage), tr(m::MainWindow_MarkdownImage), i::IMAGE));
    add(any(|x| x.image_url && x.thumbnail_url), item(c(CopyItem::MarkdownLinkedImage), tr(m::MainWindow_MarkdownLinkedImage), i::IMAGES));
    add(true, Node::Separator);
    add(any(|x| x.file_path_valid), keyed(c(CopyItem::FilePath), tr(m::MainWindow_FilePath), i::FILE_PATH, "Ctrl+Shift+C"));
    add(any(|x| x.file_path_valid), item(c(CopyItem::FileName), tr(m::MainWindow_FileName), i::FILE));
    add(any(|x| x.file_path_valid), item(c(CopyItem::FileNameWithExtension), tr(m::MainWindow_FileNameWithExtension), i::FILES));
    add(any(|x| x.file_path_valid), item(c(CopyItem::Folder), tr(m::MainWindow_Folder), i::FOLDER));
    if !formats.is_empty() {
        v.push(Node::Separator);
        for (index, description) in formats.iter().enumerate() {
            v.push(item(c(CopyItem::Custom(index)), description.clone(), i::CLIPBOARD_COPY));
        }
    }
    tidy(v)
}

/// `BuildUrlShortenerMenu`: every `UrlShortenerType`.
fn shortener_menu() -> Vec<Node> {
    URL_SHORTENERS.names().map(|n| item(Command::Shorten(n), URL_SHORTENERS.describe(n), i::SHORT_LINK)).collect()
}

/// `BuildCombineImagesMenu`: Horizontally and Vertically.
fn combine_images_menu() -> Vec<Node> {
    use sharex_core::settings::ImageCombinerOrientation as O;
    vec![
        item(Command::CombineImages(O::Horizontal), tr(m::MainWindow_Horizontally), i::COLUMNS),
        item(Command::CombineImages(O::Vertical), tr(m::MainWindow_Vertically), i::ROWS),
    ]
}

/// `BuildUrlSharingMenu`: every `URLSharingServices`.
fn sharing_menu() -> Vec<Node> {
    URL_SHARING_SERVICES.names().map(|n| item(Command::Share(n), URL_SHARING_SERVICES.describe(n), i::SHARE)).collect()
}

/// `HasExternalActions` and `BuildExternalActionsMenu`: the default task settings' actions with a name that take this
/// existing file, by their index, named `action.Name.Truncate(50, "...")`.
fn external_actions(path: Option<&Path>, programs: Option<&[ExternalProgram]>) -> Vec<(usize, String)> {
    let Some(path) = path.filter(|p| p.is_file()) else { return Vec::new() };
    let path = path.to_string_lossy();
    programs
        .unwrap_or_default()
        .iter()
        .enumerate()
        .filter(|(_, p)| !p.name.is_empty() && p.check_extension(&path))
        .map(|(index, p)| (index, truncate_with_ending(&p.name, 50, "...")))
        .collect()
}

/// `StringExtensions.Truncate(maxLength, endings)`: a longer text cut to `max` characters with the ending in them.
pub(crate) fn truncate_with_ending(text: &str, max: usize, ending: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let keep = max.saturating_sub(ending.chars().count());
    if chars.len() <= max || keep == 0 {
        return text.to_string();
    }
    chars[..keep].iter().collect::<String>() + ending
}

/// `CanDeleteAmazonS3Object`, as far as a task records it: a URL uploaded to Amazon S3. The task does not keep its job
/// and destination, so the host name stands in for them.
fn can_delete_remotely(task: &TaskItem) -> bool {
    non_empty(&task.url).is_some() && task.host == FILE_DESTINATIONS.describe("AmazonS3")
}

/// The rest of `CanDeleteAmazonS3Object`: the Amazon S3 settings are complete (`UploadersConfigValidator.Validate`).
fn s3_configured(uploaders: &sharex_uploaders::UploadersConfig) -> bool {
    sharex_uploaders::instance_validate::validate_uploader_config("AmazonS3", uploaders).is_ok()
}

/// The window's task shortcuts (`OnWindowKeyDown`), checked in its order. Ctrl is Cmd on macOS too.
pub(super) fn shortcut(key: &str, ctrl: bool, shift: bool, alt: bool) -> Option<Command> {
    Some(match key {
        "enter" if ctrl => Command::Open(OpenItem::File),
        "enter" if shift => Command::Open(OpenItem::Folder),
        "enter" => Command::TryOpen,
        "c" if ctrl && shift => Command::Copy(CopyItem::FilePath),
        "c" if shift => Command::Copy(CopyItem::File),
        "c" if alt => Command::Copy(CopyItem::Image),
        "c" if ctrl => Command::TryCopy,
        "v" if ctrl => Command::ClipboardUpload,
        "u" if ctrl => Command::Upload,
        "d" if ctrl => Command::Download,
        "e" if ctrl => Command::EditImage,
        "p" if ctrl => Command::PinToScreen,
        "delete" if shift => Command::DeleteFile,
        "delete" => Command::DeleteItem,
        _ => return None,
    })
}

/// Where a key the main window gets goes (`OnWindowKeyDown`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum KeyRoute {
    /// Nothing happens.
    Ignore,
    /// Escape closes the open menu, which takes the keyboard while it is open.
    CloseMenu,
    /// Escape closes the window (`Close()`), whatever the modifiers.
    CloseWindow,
    Run(Command),
}

/// `OnWindowKeyDown`: an open menu takes the keys, then Escape closes the window, then the shortcuts. A window with a
/// dialog open over it takes no keys at all (`ShowDialog` disables its owner).
pub(super) fn route_key(key: &str, ctrl: bool, shift: bool, alt: bool, menu_open: bool, dialog_open: bool) -> KeyRoute {
    if dialog_open {
        KeyRoute::Ignore
    } else if menu_open {
        if key == "escape" { KeyRoute::CloseMenu } else { KeyRoute::Ignore }
    } else if key == "escape" {
        KeyRoute::CloseWindow
    } else {
        shortcut(key, ctrl, shift, alt).map_or(KeyRoute::Ignore, KeyRoute::Run)
    }
}

/// `TaskHelpers.ConfirmFileDelete` after its message box: whether to delete, and whether "Don't remind me again" turns
/// `ShowFileDeleteConfirmation` off, which only Yes does.
pub(crate) fn file_delete_answer(result: DialogResult, dont_remind: bool) -> (bool, bool) {
    let delete = result == DialogResult::Yes;
    (delete, delete && dont_remind)
}

/// The message box of `ConfirmFileDelete`.
pub(crate) fn file_delete_confirmation() -> MessageBox {
    MessageBox::new(
        tr(m::MainForm_tsmiDeleteSelectedFile_Click_Do_you_really_want_to_delete_this_file_),
        format!("ShareX - {}", tr(m::MainForm_tsmiDeleteSelectedFile_Click_File_delete_confirmation)),
        Buttons::YesNo,
    )
    .check_box(tr(m::FileDeleteConfirmation_DontRemindAgain))
}

/// The tasks `DeleteSelectedFiles` removes. The reference removes every selected task, whether or not its file could be
/// recycled. On Linux and macOS a task whose file stayed is kept, so the file is not left with no task to show it (D046).
pub(super) fn ids_to_remove(ids: &[u64], failed: &[u64], remove_failed: bool) -> Vec<u64> {
    ids.iter().copied().filter(|id| remove_failed || !failed.contains(id)).collect()
}

/// The error box listing the files the trash would not take.
pub(crate) fn delete_failed_message(files: &[PathBuf]) -> MessageBox {
    let list: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
    MessageBox::new(
        format!("{}\n{}", tr(m::MainWindow_DeleteFilesNotTrashed), list.join("\n")),
        "ShareX",
        Buttons::Ok,
    )
    .icon(crate::message_box::Icon::Error)
}

/// `UploadInfoParser.Parse` for a task in the main window: tasks keep no upload time, so `$uploadtime` stays as it is,
/// as for a task without one in the reference.
pub(super) fn upload_info(parser: &mut NameParser, format: &str, task: &TaskItem) -> String {
    crate::upload_info::parse(parser, format, task, None)
}

/// `CopyTexts`: the texts on separate lines (`\r\n` on every system, as the reference joins them).
pub(super) fn join_texts(texts: &[String]) -> Option<String> {
    let text = texts.join("\r\n");
    (!text.is_empty()).then_some(text)
}

/// Whether a key opens the task menu from the keyboard: the context menu key (Shift too) or Shift+F10, the system's
/// keys for a context menu. The C# app opens no menu from the keyboard (#444). The caller
/// leaves out Ctrl, Alt and Cmd.
pub(super) fn is_menu_key(key: &str, shift: bool) -> bool {
    key == "menu" || (key == "f10" && shift)
}

/// The task the keyboard's menu opens at: the focused task while it is selected, else the last one selected. None when
/// nothing is selected: the menu of the area beside the tasks opens then, as a right-click beside them opens it.
pub(super) fn key_menu_task(selected: &[u64], keyboard_focus: Option<u64>) -> Option<u64> {
    keyboard_focus.filter(|id| selected.contains(id)).or_else(|| selected.last().copied())
}

/// The part of `bounds` inside `mask` (the clip of the list it is drawn in), if any of it is on screen.
pub(super) fn visible_part(bounds: Bounds<Pixels>, mask: Bounds<Pixels>) -> Option<Bounds<Pixels>> {
    let part = bounds.intersect(&mask);
    (part.size.width > px(0.0) && part.size.height > px(0.0)).then_some(part)
}

/// Where a task menu opens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum MenuPlace {
    /// Its top-left at this point (`PlacementMode.Pointer`).
    At(Point<Pixels>),
    /// Its top-left at the lower-left corner of these bounds, or its bottom-left at their top-left when it fits better
    /// above them; a menu that fits on neither side is then moved into the window, over them.
    Below(Bounds<Pixels>),
}

impl MenuPlace {
    /// `anchored` placed here.
    pub(super) fn apply(self, anchored: gpui::Anchored) -> gpui::Anchored {
        match self {
            MenuPlace::At(point) => anchored.position(point),
            MenuPlace::Below(bounds) => anchored.attach(bounds, gpui::Anchor::BottomLeft),
        }
    }
}

/// Where the keyboard's menu opens: below the part of the focused task that is on screen (`visible`), dropping from
/// its lower-left corner as a menu from the keyboard does on Windows, and above it where it fits better, as Avalonia's
/// keyboard placement (`PlacementMode.Bottom`) flips; that one centres the menu, which for a list row is the middle of
/// the window. With no task on screen, at the task area's top-left corner.
pub(super) fn key_menu_place(visible: Option<Bounds<Pixels>>, panel: Option<Bounds<Pixels>>) -> MenuPlace {
    match visible {
        Some(visible) => MenuPlace::Below(visible),
        None => MenuPlace::At(panel.map(|p| p.origin).unwrap_or_default()),
    }
}

/// The state the menu keeps while the window is open: `UploadInfoManager`'s one `UploadInfoParser`, so `%i` keeps
/// counting across copies, and where the tasks and the task area were drawn last, for the keyboard's menu.
pub(super) struct TaskMenuState {
    parser: NameParser,
    /// The part of each task on screen in the last frame, by task id.
    visible: Rc<RefCell<HashMap<u64, Bounds<Pixels>>>>,
    /// The task area in the last frame.
    panel: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl Default for TaskMenuState {
    fn default() -> Self {
        Self { parser: crate::upload_info::new_parser(), visible: Rc::default(), panel: Rc::default() }
    }
}

impl TaskMenuState {
    /// Forgets the tasks drawn before; each one on screen records itself again as it is drawn.
    pub(super) fn start_frame(&self) {
        self.visible.borrow_mut().clear();
    }

    /// An element that records where task `id` is on screen this frame, clipped by the list it is in. It sits inside
    /// the task's `border` (logical pixels, scaled as `scaled_border` scales it), which it adds back.
    pub(super) fn task_recorder(&self, id: u64, border: f32) -> impl IntoElement + use<> {
        let visible = self.visible.clone();
        canvas(
            move |bounds, window, _| {
                let bounds = bounds.dilate(px(sharex_ui::border::width_at(border, window.scale_factor())));
                if let Some(part) = visible_part(bounds, window.content_mask().bounds) {
                    visible.borrow_mut().insert(id, part);
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// An element that records where the task area is this frame.
    pub(super) fn panel_recorder(&self) -> impl IntoElement + use<> {
        let panel = self.panel.clone();
        canvas(move |bounds, _, _| panel.set(Some(bounds)), |_, _, _, _| {}).absolute().inset_0()
    }
}

fn file_exists(p: &Path) -> bool {
    p.is_file()
}

/// Plays the ActionCompleted sound after a copy that worked, as every Copy command of `UploadInfoManager` does.
fn copied(r: anyhow::Result<()>, cx: &mut App) {
    match r {
        Ok(()) => crate::sound::play_default(sharex_core::NotificationSound::ActionCompleted, cx),
        Err(e) => log::error!("{e:#}"),
    }
}

/// A file path as text.
fn text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// `TaskManager.Remove` for each task: stops it and takes it off the list.
fn remove_tasks(ids: &[u64], cx: &mut App) {
    // `RemoveSelectedTasks`: their recent tasks go too.
    let removed: Vec<_> = AppState::get(cx).tasks.iter().filter(|t| ids.contains(&t.id)).cloned().collect();
    crate::recent_tasks::remove(&removed, cx);
    crate::upload::stop(ids, cx);
    AppState::get_mut(cx).tasks.retain(|t| !ids.contains(&t.id));
    cx.defer(super::refresh);
    // A task waiting in a dialog (File exists, Save with dialog, actions, OCR) has no upload to stop, and its
    // continuation finds it gone: its slot is freed here, as `Stop` raises `TaskCompleted` in C#.
    if removed.iter().any(|t| crate::tasks::is_busy(t.status)) {
        cx.defer(crate::tasks::task_completed);
    }
}

impl MainWindow {
    /// The selected tasks, in selection order.
    fn selected_tasks(&self, cx: &App) -> Vec<TaskItem> {
        let tasks = &AppState::get(cx).tasks;
        self.selection.selection.selected().iter().filter_map(|id| tasks.iter().find(|t| t.id == *id).cloned()).collect()
    }

    /// Opens a menu of `nodes` at `place`, for the selection as it is now.
    fn show_menu(&mut self, id: &'static str, nodes: Vec<Node>, place: MenuPlace, window: &mut Window, cx: &mut Context<Self>) {
        let tasks = Rc::new(self.selected_tasks(cx));
        let handle = window.window_handle();
        let run: Runner = Rc::new(move |command, cx| {
            let tasks = tasks.clone();
            // After the menu's click: the command may open a prompt in this window, which GPUI cannot do while it
            // dispatches the window's event.
            cx.defer(move |cx| {
                let _ = handle.update(cx, |view, window, cx| {
                    if let Ok(view) = view.downcast::<MainWindow>() {
                        view.update(cx, |v, cx| v.run_command(command, &tasks, window, cx));
                    }
                });
            });
        });
        let entries = flyout_entries(nodes, &run);
        let view = cx.entity().downgrade();
        let menu = cx.new(|_| {
            FlyoutMenu::new(id, move |_| entries.clone(), move |_, cx| {
                let _ = view.update(cx, |v, cx| {
                    v.task_area_menu = None;
                    cx.notify();
                });
            })
        });
        self.task_area_menu = Some((place, menu));
        cx.notify();
    }

    /// The menu of the area beside the tasks (`OnMainContentPointerReleased`): clear the tasks, or switch the view.
    pub(super) fn open_task_area_menu(&mut self, place: MenuPlace, window: &mut Window, cx: &mut Context<Self>) {
        let nodes = area_menu(super::is_list_view(cx), AppState::get(cx).tasks.len());
        self.show_menu("task-area-menu", nodes, place, window, cx);
    }

    /// The menu of the selected tasks (`BuildTaskContextMenu`).
    pub(super) fn open_task_menu(&mut self, place: MenuPlace, window: &mut Window, cx: &mut Context<Self>) {
        let tasks = self.selected_tasks(cx);
        let statuses: Vec<Status> = tasks.iter().map(|t| Status::of(t, &file_exists)).collect();
        let state = AppState::get(cx);
        let formats: Vec<String> = state.config.clipboard_content_formats.iter().map(|f| f.description.clone()).collect();
        let first = tasks.first();
        let actions = external_actions(first.and_then(|t| t.file_path.as_deref()), state.default_task_settings().external_programs.as_deref());
        let input = MenuInput {
            selected: &statuses,
            list_view: super::is_list_view(cx),
            task_count: state.tasks.len(),
            disable_upload: crate::upload::uploads_disabled(cx),
            clipboard_formats: &formats,
            external_actions: &actions,
            remote_delete: first.is_some_and(can_delete_remotely) && s3_configured(&state.uploaders),
        };
        let nodes = task_menu(&input);
        self.show_menu("task-menu", nodes, place, window, cx);
    }

    /// A right release on a task (`HandleTaskPointerReleased`): the menu of the selection opens at the pointer.
    pub(super) fn release_task_right(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.task_area_right_press = false;
        if std::mem::take(&mut self.task_right_press) && self.task_area_menu.is_none() {
            self.open_task_menu(MenuPlace::At(position), window, cx);
        }
        cx.stop_propagation();
    }

    /// The context menu key or Shift+F10 in the task area ([`is_menu_key`]): the menu a right-click opens, at the
    /// focused task ([`key_menu_task`], [`key_menu_place`]), or the area's menu at its corner with no task selected. The
    /// menu takes the keyboard focus when it is drawn, as after a right-click.
    pub(super) fn open_menu_from_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Not over the Tools grid, which leaves the keyboard focus where it was, nor under a prompt.
        if self.flyout.is_some() || window.has_active_prompt() {
            return;
        }
        let Some(id) = key_menu_task(self.selection.selection.selected(), self.selection.keyboard_focus) else {
            self.open_task_area_menu(key_menu_place(None, self.task_menu.panel.get()), window, cx);
            return;
        };
        let drawn = self.task_menu.visible.borrow().get(&id).copied();
        if drawn.is_some() {
            self.open_task_menu(key_menu_place(drawn, None), window, cx);
            return;
        }
        // Scrolled out of view: bring it in, and open the menu once a frame has drawn it there. A next-frame callback
        // runs before that frame is drawn, so the second one runs after it.
        let ids = self.ordered_ids(cx);
        if let Some(index) = ids.iter().position(|&x| x == id) {
            if super::is_list_view(cx) {
                self.reveal_list_task(index);
            } else {
                self.reveal_thumbnail_task(index);
            }
        }
        cx.notify();
        let view = cx.entity().downgrade();
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |window, cx| {
                let _ = view.update(cx, |v, cx| v.open_revealed_menu(id, window, cx));
            });
        });
    }

    /// The second half of [`Self::open_menu_from_key`] for a task that had to be scrolled into view: unless something
    /// else happened meanwhile (a menu opened, the selection or the focus moved), the menu opens at the task, or at
    /// the area's corner if the task is still not on screen.
    fn open_revealed_menu(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let still = key_menu_task(self.selection.selection.selected(), self.selection.keyboard_focus) == Some(id);
        let blocked = window.has_active_prompt() || crate::message_box::blocks(window.window_handle(), cx);
        if !still || blocked || self.task_area_menu.is_some() || self.flyout.is_some() || !self.focus.is_focused(window) {
            return;
        }
        let drawn = self.task_menu.visible.borrow().get(&id).copied();
        self.open_task_menu(key_menu_place(drawn, self.task_menu.panel.get()), window, cx);
    }

    /// A key the window gets (`OnWindowKeyDown`), as [`route_key`] sends it.
    pub(super) fn window_key_down(&mut self, e: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        // The tray and Actions toolbar menu opens in a window of its own, which may leave the keyboard focus here (an
        // XWayland session, #1280): Escape closes that menu, not this window. Closing it clears the flag, so a menu
        // window that went away some other way costs one Escape at most.
        if k.key == "escape" && crate::tray_menu::is_open(cx) {
            crate::tray_menu::close(cx);
            cx.stop_propagation();
            return;
        }
        let menu_open = self.task_area_menu.is_some() || self.flyout.is_some();
        let dialog_open = window.has_active_prompt() || crate::message_box::blocks(window.window_handle(), cx);
        // Typing in the search box: its keys are text, not the window's shortcuts (it takes Escape itself).
        if self.search_focused(window, cx) {
            return;
        }
        // Ctrl+F (Cmd+F on macOS): to the search box above the tasks, while the bar shows.
        if k.key == "f" && (k.modifiers.control || k.modifiers.platform) && !k.modifiers.shift && !k.modifiers.alt && !menu_open && !dialog_open && super::task_bar::is_shown(cx) {
            self.focus_search(window, cx);
            cx.stop_propagation();
            return;
        }
        match route_key(&k.key, k.modifiers.control || k.modifiers.platform, k.modifiers.shift, k.modifiers.alt, menu_open, dialog_open) {
            KeyRoute::Ignore => return,
            KeyRoute::CloseMenu => {
                self.task_area_menu = None;
                self.flyout = None;
                cx.notify();
            }
            KeyRoute::CloseWindow => super::close(window, cx),
            KeyRoute::Run(command) => {
                let tasks = self.selected_tasks(cx);
                self.run_command(command, &tasks, window, cx);
            }
        }
        cx.stop_propagation();
    }

    /// Runs `command` for `tasks`, the selection when the menu opened or the key was pressed. Each check is the one
    /// `UploadInfoManager` makes, so a shortcut does nothing where the menu would hide the entry.
    fn run_command(&mut self, command: Command, tasks: &[TaskItem], window: &mut Window, cx: &mut Context<Self>) {
        let statuses: Vec<Status> = tasks.iter().map(|t| Status::of(t, &file_exists)).collect();
        let first = tasks.first().zip(statuses.first().copied());
        let ids: Vec<u64> = tasks.iter().map(|t| t.id).collect();
        let file = |t: &TaskItem| t.file_path.clone().unwrap_or_default();
        match command {
            Command::StopUpload => crate::upload::stop(&ids, cx),
            Command::Open(what) => {
                let Some((t, s)) = first else { return };
                match what {
                    OpenItem::Url if s.url => sharex_core::shell::open_url(t.url.as_deref().unwrap_or_default()),
                    OpenItem::ShortenedUrl if s.shortened_url => sharex_core::shell::open_url(t.shortened_url.as_deref().unwrap_or_default()),
                    OpenItem::ThumbnailUrl if s.thumbnail_url => sharex_core::shell::open_url(t.thumbnail_url.as_deref().unwrap_or_default()),
                    OpenItem::DeletionUrl if s.deletion_url => sharex_core::shell::open_url(t.deletion_url.as_deref().unwrap_or_default()),
                    OpenItem::File if s.file_exists => sharex_core::shell::open_path(&file(t)),
                    OpenItem::Folder if s.file_exists => sharex_core::shell::show_in_explorer(&file(t)),
                    OpenItem::ThumbnailFile if s.thumbnail_file_exists => sharex_core::shell::open_path(t.thumbnail_file.as_deref().unwrap_or(Path::new(""))),
                    _ => {}
                }
            }
            Command::TryOpen => {
                // `TryOpen`: the shortened URL, else the URL, else the file.
                if let Some((t, s)) = first {
                    if s.shortened_url {
                        sharex_core::shell::open_url(t.shortened_url.as_deref().unwrap_or_default());
                    } else if s.url {
                        sharex_core::shell::open_url(t.url.as_deref().unwrap_or_default());
                    } else if s.file_path_valid {
                        sharex_core::shell::open_path(&file(t));
                    }
                }
            }
            Command::Copy(what) => self.copy(what, tasks, &statuses, cx),
            Command::TryCopy => {
                // `TryCopy`: the shortened URLs, else the URLs, else the file paths, as the first task has them.
                if let Some((_, s)) = first {
                    if s.shortened_url {
                        self.copy(CopyItem::ShortenedUrl, tasks, &statuses, cx);
                    } else if s.url {
                        self.copy(CopyItem::Url, tasks, &statuses, cx);
                    } else if s.file_path_valid {
                        self.copy(CopyItem::FilePath, tasks, &statuses, cx);
                    }
                }
            }
            Command::Upload => {
                if let Some((t, _)) = first.filter(|(_, s)| s.file_exists) {
                    let task = AppState::get(cx).default_task_settings();
                    crate::upload_jobs::upload_file(file(t), task, cx);
                }
            }
            Command::Download => {
                // `UploadInfoManager.Download`: the first selected task's URL (`Result.URL`), as a download-only task.
                if let Some((t, _)) = first.filter(|(_, s)| s.file_url) {
                    let task = AppState::get(cx).default_task_settings();
                    crate::upload_jobs::download_file(t.url.clone().unwrap_or_default(), task, cx);
                }
            }
            Command::EditImage => {
                if let Some((t, _)) = first.filter(|(_, s)| s.image_file) {
                    crate::jobs::annotate_image_from_file(&file(t), cx);
                }
            }
            Command::ResizeImage => {
                let files: Vec<PathBuf> = tasks.iter().zip(&statuses).filter(|(_, s)| s.image_file).map(|(t, _)| file(t)).collect();
                if !files.is_empty() {
                    crate::image_resizer_window::show(files, cx);
                }
            }
            Command::CombineImages(orientation) => {
                let files: Vec<PathBuf> = tasks.iter().zip(&statuses).filter(|(_, s)| s.image_file).map(|(t, _)| file(t)).collect();
                if files.len() > 1 {
                    let task = AppState::get(cx).default_task_settings();
                    crate::image_combiner_window::combine_files(files, orientation, task, cx);
                }
            }
            Command::BeautifyImage => {
                // `UploadInfoManager.BeautifyImage`: `OpenImageBeautifier(filePath)` with the default task settings.
                if let Some((t, _)) = first.filter(|(_, s)| s.image_file) {
                    let task = AppState::get(cx).default_task_settings();
                    crate::jobs::open_image_beautifier(Some(file(t)), task, cx);
                }
            }
            Command::ImageEffects => {
                if let Some((t, _)) = first.filter(|(_, s)| s.image_file) {
                    crate::image_effects_window::show_tool(Some(file(t)), None, cx);
                }
            }
            Command::PinToScreen => {
                if let Some((t, _)) = first.filter(|(_, s)| s.image_file) {
                    let task = AppState::get(cx).default_task_settings();
                    crate::pin_to_screen::pin_file(&file(t), &task, cx);
                }
            }
            Command::DeleteItem => remove_tasks(&ids, cx),
            Command::DeleteFile => self.delete_files(tasks, window, cx),
            Command::Shorten(name) | Command::Share(name) => {
                // `UploadManager.ShortenURL` and `ShareURL` with `Result.ToString()`: the shortened URL, else the URL.
                let Some((t, _)) = first.filter(|(_, s)| s.url) else { return };
                let url = super::thumbnails::result_url(t).unwrap_or_default().to_string();
                let mut task = AppState::get(cx).default_task_settings();
                if let Command::Shorten(_) = command {
                    task.url_shortener_destination = name.to_string();
                    crate::upload_jobs::shorten_url(url, task, cx);
                } else {
                    task.url_sharing_service_destination = name.to_string();
                    crate::upload_jobs::share_url(url, task, cx);
                }
            }
            Command::GoogleLens | Command::BingVisualSearch => {
                // `GoogleLensSharingService` and `BingVisualSearchSharingService` with `Result.URL`.
                let Some((t, _)) = first.filter(|(_, s)| s.url) else { return };
                let service = if command == Command::GoogleLens { "GoogleImageSearch" } else { "BingVisualSearch" };
                if let Some(link) = sharex_uploaders::services::simple_share_url(service, t.url.as_deref().unwrap_or_default()) {
                    sharex_core::shell::open_url(&link);
                }
            }
            Command::ShowResponse => {
                if let Some(result) = tasks.first().and_then(|t| t.upload_result.clone()) {
                    crate::response_window::show(result, cx);
                }
            }
            Command::ClearTasks => super::clear_tasks(cx),
            Command::SwitchView => super::switch_task_view_mode(cx),
            // `ExternalProgram.RunAsync(filePath)` on the first selected task's file, on a thread of its own (the
            // program may stay open until the user closes it).
            Command::RunAction(index) => {
                let action = AppState::get(cx).default_task_settings().external_programs.and_then(|a| a.get(index).cloned());
                if let (Some(action), Some(path)) = (action, tasks.first().and_then(|t| t.file_path.clone())) {
                    std::thread::spawn(move || {
                        action.run(&path.to_string_lossy());
                    });
                }
            }
            // After the key's event: the content viewer may open, or the upload may ask first in the active window.
            Command::ClipboardUpload => cx.defer(|cx| {
                let task = AppState::get(cx).default_task_settings();
                crate::upload_dialogs::clipboard_upload_main_window(task, cx);
            }),
            Command::ShowErrors => {
                // `UploadInfoManager.ShowErrors`: the first selected task's errors.
                if let Some(t) = tasks.first() {
                    crate::error_window::show_task_errors(t, cx);
                }
            }
            // `UploadInfoManager.AnalyzeImage`: the first selected task's image file.
            Command::AnalyzeImage => {
                if let Some((t, _)) = first.filter(|(_, s)| s.image_file) {
                    let task = AppState::get(cx).default_task_settings();
                    crate::analyze_image_window::show(Some(file(t)), &task, cx);
                }
            }
            // `UploadInfoManager.ShowQRCode`: `OpenQRCode` with the first selected task's URL.
            Command::QrCode => {
                if let Some((t, _)) = first.filter(|(_, s)| s.url) {
                    crate::qr_code_window::show(crate::qr_code_window::Start::Text(t.url.clone().unwrap_or_default()), cx);
                }
            }
            // `UploadInfoManager.OCRImage`: `TaskHelpers.OCRImage(filePath)` with the default task settings.
            Command::Ocr => {
                if let Some((t, _)) = first.filter(|(_, s)| s.image_file) {
                    let task = AppState::get(cx).default_task_settings();
                    crate::ocr_window::ocr_file(file(t), task, cx);
                }
            }
            // Every selected video file, on one timeline.
            Command::EditVideo => {
                let files: Vec<PathBuf> = tasks.iter().zip(&statuses).filter(|(_, s)| s.video_file).map(|(t, _)| file(t)).collect();
                if !files.is_empty() {
                    crate::video_editor::open(files, None, cx);
                }
            }
            // Every selected sound file, each on a track.
            Command::EditAudio => {
                let files: Vec<PathBuf> = tasks.iter().zip(&statuses).filter(|(_, s)| s.audio_file).map(|(t, _)| file(t)).collect();
                if !files.is_empty() {
                    crate::audio_editor::open(files, None, cx);
                }
            }
            // `UploadInfoManager.TrimVideo`: `OpenVideoTrimmer` with the first selected task's video file. The tasks
            // keep no settings of their own here, so the default task settings are used, as for the other commands.
            Command::TrimVideo => {
                if let Some((t, _)) = first.filter(|(_, s)| s.video_file) {
                    crate::video_trimmer::open(Some(file(t)), None, cx);
                }
            }
            // `UploadInfoManager.EditImageInPhotoEditor`: every selected image file, in one editor.
            Command::PhotoEditor => {
                let files: Vec<PathBuf> = tasks.iter().zip(&statuses).filter(|(_, s)| s.image_file).map(|(t, _)| file(t)).collect();
                if !files.is_empty() {
                    crate::photo_editor::open(files, None, None, cx);
                }
            }
            // `UploadInfoManager.TrimAnimatedGif`: `OpenAnimatedGifTrimmer` with the first selected task's GIF.
            Command::TrimGif => {
                if let Some((t, _)) = first.filter(|(_, s)| s.gif_file) {
                    let task = AppState::get(cx).default_task_settings();
                    crate::animated_gif_trimmer_window::show(Some(file(t)), task, cx);
                }
            }
            Command::DeleteRemotely => {
                let uploaders = &AppState::get(cx).uploaders;
                if let Some((t, _)) = first.filter(|(t, _)| can_delete_remotely(t) && s3_configured(uploaders)) {
                    let url = t.url.clone().unwrap_or_default();
                    self.delete_remotely(url, window, cx);
                }
            }
        }
    }

    /// `DeleteSelectedItemRemotelyAsync`: after a Yes to its question, the task's object is deleted from Amazon S3
    /// (its key from the URL, `TryGetObjectKey`), off the UI thread, and a tip says whether it went.
    fn delete_remotely(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        let title = format!("ShareX - {}", tr(m::MainWindow_RemoteDeletion));
        let question = MessageBox::new(tr(m::MainWindow_DeleteItemRemotelyConfirmation), title.clone(), Buttons::YesNo);
        crate::message_box::show(
            question,
            Some(window),
            move |result, _, cx| {
                if result != DialogResult::Yes {
                    return;
                }
                let state = AppState::get(cx);
                let settings = state.uploaders.amazon_s3_settings.clone();
                let job = sharex_uploaders::Job { proxy: crate::upload::job_proxy(&state.config), ..Default::default() };
                let url = url.clone();
                let deleting = sharex_ui::large_stack::spawn_opt("s3-remote-delete", move || {
                    let key = sharex_uploaders::s3::try_get_object_key(&settings, &url)?;
                    match sharex_uploaders::s3::delete_object(&job, &settings, &key) {
                        Ok(()) => Some(()),
                        Err(e) => {
                            log::error!("deleting {key} from Amazon S3 failed: {}", sharex_uploaders::http::log_line(&e));
                            None
                        }
                    }
                });
                cx.spawn(async move |cx| {
                    let deleted = deleting.await.is_some();
                    let text = if deleted { tr(m::MainWindow_RemoteDeleteSucceeded) } else { tr(m::MainWindow_RemoteDeleteFailed) };
                    cx.update(|cx| crate::notification::show_tip(text, &title, None, cx));
                })
                .detach();
            },
            cx,
        );
    }

    /// The Copy submenu's entries (`UploadInfoManager.Copy*`).
    fn copy(&mut self, what: CopyItem, tasks: &[TaskItem], statuses: &[Status], cx: &mut Context<Self>) {
        let first = tasks.first().zip(statuses.first().copied());
        let path = |t: &TaskItem| t.file_path.clone().unwrap_or_default();
        // Every selected task for which `show` holds, as `value` makes it.
        let texts = |show: fn(&Status) -> bool, value: &mut dyn FnMut(&TaskItem) -> String| -> Vec<String> {
            tasks.iter().zip(statuses).filter(|(_, s)| show(s)).map(|(t, _)| value(t)).collect()
        };
        let parser = &mut self.task_menu.parser;
        let mut parsed = |show: fn(&Status) -> bool, format: &str| texts(show, &mut |t| upload_info(parser, format, t));
        let lines = match what {
            CopyItem::Url => texts(|s| s.url, &mut |t| t.url.clone().unwrap_or_default()),
            CopyItem::ShortenedUrl => texts(|s| s.shortened_url, &mut |t| t.shortened_url.clone().unwrap_or_default()),
            CopyItem::ThumbnailUrl => texts(|s| s.thumbnail_url, &mut |t| t.thumbnail_url.clone().unwrap_or_default()),
            CopyItem::DeletionUrl => texts(|s| s.deletion_url, &mut |t| t.deletion_url.clone().unwrap_or_default()),
            CopyItem::HtmlLink => parsed(|s| s.url, pattern::HTML_LINK),
            CopyItem::HtmlImage => parsed(|s| s.image_url, pattern::HTML_IMAGE),
            CopyItem::HtmlLinkedImage => parsed(|s| s.image_url && s.thumbnail_url, pattern::HTML_LINKED_IMAGE),
            CopyItem::ForumLink => parsed(|s| s.url, pattern::FORUM_LINK),
            CopyItem::ForumImage => parsed(|s| s.image_url, pattern::FORUM_IMAGE),
            CopyItem::ForumLinkedImage => parsed(|s| s.image_url && s.thumbnail_url, pattern::FORUM_LINKED_IMAGE),
            CopyItem::MarkdownLink => parsed(|s| s.url, pattern::MARKDOWN_LINK),
            CopyItem::MarkdownImage => parsed(|s| s.image_url, pattern::MARKDOWN_IMAGE),
            CopyItem::MarkdownLinkedImage => parsed(|s| s.image_url && s.thumbnail_url, pattern::MARKDOWN_LINKED_IMAGE),
            CopyItem::FilePath => texts(|s| s.file_path_valid, &mut |t| text(&path(t))),
            CopyItem::FileName => texts(|s| s.file_path_valid, &mut |t| file_stem(path(t))),
            CopyItem::FileNameWithExtension => texts(|s| s.file_path_valid, &mut |t| file_name(path(t))),
            CopyItem::Folder => texts(|s| s.file_path_valid, &mut |t| path(t).parent().map(text).unwrap_or_default()),
            CopyItem::Custom(index) => {
                // `CopyCustomFormat`: the tasks with a URL, when the format is not empty.
                let format = AppState::get(cx).config.clipboard_content_formats.get(index).map(|f| f.format.clone()).unwrap_or_default();
                if format.is_empty() {
                    return;
                }
                parsed(|s| s.url, &format)
            }
            // The first task's file, image, text or thumbnail.
            CopyItem::File => {
                if let Some((t, _)) = first.filter(|(_, s)| s.file_exists) {
                    copied(sharex_core::clipboard::copy_file(&path(t)), cx);
                }
                return;
            }
            CopyItem::Image => {
                if let Some((t, _)) = first.filter(|(_, s)| s.image_file) {
                    sharex_history_ui::copy_image_from_file(&path(t), cx, copied);
                }
                return;
            }
            CopyItem::ImageDimensions => {
                if let Some((t, _)) = first.filter(|(_, s)| s.image_file) {
                    match sharex_imaging::image_size(&path(t)) {
                        Ok((w, h)) if w > 0 && h > 0 => copied(sharex_core::clipboard::copy_text(&format!("{w} x {h}")), cx),
                        Ok(_) => {}
                        Err(e) => log::warn!("cannot read the size of {}: {e:#}", path(t).display()),
                    }
                }
                return;
            }
            CopyItem::Text => {
                if let Some((t, _)) = first.filter(|(_, s)| s.text_file) {
                    copied(sharex_core::clipboard::copy_text_from_file(&path(t)), cx);
                }
                return;
            }
            CopyItem::ThumbnailFile | CopyItem::ThumbnailImage => {
                if let Some((t, _)) = first.filter(|(_, s)| s.thumbnail_file_exists) {
                    let thumbnail = t.thumbnail_file.clone().unwrap_or_default();
                    if what == CopyItem::ThumbnailFile {
                        copied(sharex_core::clipboard::copy_file(&thumbnail), cx);
                    } else {
                        sharex_history_ui::copy_image_from_file(&thumbnail, cx, copied);
                    }
                }
                return;
            }
        };
        if let Some(text) = join_texts(&lines) {
            copied(sharex_core::clipboard::copy_text(&text), cx);
        }
    }

    /// `DeleteSelectedFiles`: after `ConfirmFileDelete`, each selected task's file goes to the Recycle Bin or the trash
    /// and the tasks are removed. The confirmation is ShareX's message box with "Don't remind me again"; answering Yes
    /// with it ticked turns `ShowFileDeleteConfirmation` off and saves the settings.
    fn delete_files(&mut self, tasks: &[TaskItem], window: &mut Window, cx: &mut Context<Self>) {
        // Shift+Delete with nothing selected: there is nothing to ask about.
        if tasks.is_empty() {
            return;
        }
        let ids: Vec<u64> = tasks.iter().map(|t| t.id).collect();
        let files: Vec<(u64, PathBuf)> = tasks.iter().filter_map(|t| t.file_path.clone().map(|f| (t.id, f))).collect();
        let delete = move |cx: &mut App| {
            let paths = files.iter().map(|(_, f)| f.clone()).collect();
            recycle_files(paths, cx, move |failed, cx| {
                let failed_ids: Vec<u64> = files.iter().filter(|(_, f)| failed.contains(f)).map(|(id, _)| *id).collect();
                remove_tasks(&ids_to_remove(&ids, &failed_ids, cfg!(windows)), cx);
                // Windows shows the shell's own dialog, so the reference needs no second box there.
                if !cfg!(windows) && !failed.is_empty() {
                    crate::message_box::show(delete_failed_message(&failed), None, |_, _, _| {}, cx);
                }
            });
        };
        if !AppState::get(cx).config.show_file_delete_confirmation {
            delete(cx);
            return;
        }
        crate::message_box::show(
            file_delete_confirmation(),
            Some(window),
            move |result, dont_remind, cx| {
                let (delete_files, turn_off) = file_delete_answer(result, dont_remind);
                if turn_off {
                    let state = AppState::get_mut(cx);
                    state.config.show_file_delete_confirmation = false;
                    state.save();
                }
                if delete_files {
                    delete(cx);
                }
            },
            cx,
        );
    }
}

/// `FileHelpers.DeleteFile(path, sendToRecycleBin: true)` for each of `files` that is there; `done` gets the ones that
/// could not be deleted. On Windows it runs at once, as the shell shows its own dialogs; elsewhere, where each file
/// starts a tool and waits for it, off the UI thread.
pub(crate) fn recycle_files(files: Vec<PathBuf>, cx: &mut App, done: impl FnOnce(Vec<PathBuf>, &mut App) + 'static) {
    let recycle = move || -> Vec<PathBuf> {
        let mut failed = Vec::new();
        for file in files.into_iter().filter(|f| f.is_file()) {
            match crate::sys::recycle::send_to_recycle_bin(&file) {
                Ok(()) => log::info!("File sent to the trash: {}", file.display()),
                Err(e) => {
                    log::warn!("{} was not deleted: {e}", file.display());
                    failed.push(file);
                }
            }
        }
        failed
    };
    if cfg!(windows) {
        let failed = recycle();
        return done(failed, cx);
    }
    let work = cx.background_executor().spawn(async move { recycle() });
    cx.spawn(async move |cx| {
        let failed = work.await;
        cx.update(|cx| done(failed, cx));
    })
    .detach();
}

/// What a menu entry runs: a command, for the selection when the menu opened.
type Runner = Rc<dyn Fn(Command, &mut App)>;

/// The menu's entries as flyout entries that run `run`.
fn flyout_entries(nodes: Vec<Node>, run: &Runner) -> Vec<FlyoutEntry> {
    nodes
        .into_iter()
        .map(|node| match node {
            Node::Separator => FlyoutEntry::Separator,
            Node::Item { command, label, icon, gesture, enabled } => {
                let run = run.clone();
                let entry = FlyoutEntry::item(label, icon, move |cx| run(command, cx)).enabled(enabled);
                match gesture {
                    Some(g) => entry.gesture(g),
                    None => entry,
                }
            }
            Node::Menu { label, icon, enabled, children, .. } => {
                let children = flyout_entries(children, run);
                FlyoutEntry::parent(label, icon, move |_| children.clone()).enabled(enabled)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_core::TaskStatus;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(gpui::point(px(x), px(y)), gpui::size(px(w), px(h)))
    }

    #[test]
    fn the_context_menu_key_and_shift_f10_open_the_menu() {
        assert!(is_menu_key("menu", false));
        assert!(is_menu_key("menu", true));
        assert!(is_menu_key("f10", true));
        assert!(!is_menu_key("f10", false));
        assert!(!is_menu_key("f9", true));
        assert!(!is_menu_key("m", false));
    }

    #[test]
    fn the_keyboard_menu_opens_at_the_focused_task_or_beside_the_tasks() {
        // The focused task while it is selected.
        assert_eq!(key_menu_task(&[3, 5, 7], Some(5)), Some(5));
        // A focus that is not selected (a press beside the tasks drops it) gives way to the last task selected.
        assert_eq!(key_menu_task(&[3, 7], Some(5)), Some(7));
        assert_eq!(key_menu_task(&[3, 7], None), Some(7));
        // No task selected: the area's menu, as a right-click beside the tasks.
        assert_eq!(key_menu_task(&[], Some(5)), None);
        assert_eq!(key_menu_task(&[], None), None);
        let nodes = area_menu(false, 3);
        assert!(nodes.iter().any(|n| matches!(n, Node::Item { command: Command::SwitchView, .. })));
    }

    #[test]
    fn the_keyboard_menu_drops_from_the_part_of_the_task_on_screen() {
        let list = rect(200.0, 100.0, 600.0, 400.0);
        // A row that is wholly in view: below it, from its lower-left corner.
        let row = rect(200.0, 150.0, 900.0, 22.0);
        let part = visible_part(row, list).unwrap();
        assert_eq!(part, rect(200.0, 150.0, 600.0, 22.0));
        assert_eq!(key_menu_place(Some(part), Some(list)), MenuPlace::Below(part));
        assert_eq!(part.corner(gpui::Anchor::BottomLeft), gpui::point(px(200.0), px(172.0)));
        // A card cut by the list's bottom edge: the part that shows, so the menu stays by the task.
        let card = rect(220.0, 480.0, 180.0, 160.0);
        assert_eq!(key_menu_place(visible_part(card, list), Some(list)), MenuPlace::Below(rect(220.0, 480.0, 180.0, 20.0)));
        // A task scrolled out of view has no part on screen; one that only touches the edge neither.
        assert_eq!(visible_part(rect(220.0, 520.0, 180.0, 160.0), list), None);
        assert_eq!(visible_part(rect(220.0, 500.0, 180.0, 160.0), list), None);
        // With no task on screen, at the area's top-left corner.
        assert_eq!(key_menu_place(None, Some(list)), MenuPlace::At(gpui::point(px(200.0), px(100.0))));
    }

    #[test]
    fn a_task_whose_file_could_not_be_moved_stays() {
        assert_eq!(ids_to_remove(&[1, 2, 3], &[2], false), vec![1, 3]);
        assert_eq!(ids_to_remove(&[1, 2, 3], &[2], true), vec![1, 2, 3]);
        assert_eq!(ids_to_remove(&[1, 2], &[], false), vec![1, 2]);
    }

    #[test]
    fn the_error_box_lists_every_file() {
        let mb = delete_failed_message(&[PathBuf::from("/a/b.png"), PathBuf::from("/c.png")]);
        assert!(mb.text.contains("/a/b.png") && mb.text.contains("/c.png"));
        assert_eq!(mb.buttons, Buttons::Ok);
    }

    fn task(id: u64) -> TaskItem {
        TaskItem::new(id, String::new(), None, sharex_uploaders::DataKind::File, TaskStatus::Completed, None)
    }

    fn input(selected: &[Status]) -> MenuInput<'_> {
        MenuInput { selected, list_view: false, task_count: 3, disable_upload: false, clipboard_formats: &[], external_actions: &[], remote_delete: false }
    }

    /// What a menu shows: commands, submenus by name and separators as `-`, with a `!` for disabled entries.
    fn shape(nodes: &[Node]) -> Vec<String> {
        nodes
            .iter()
            .map(|n| match n {
                Node::Separator => "-".to_string(),
                Node::Item { command, enabled, .. } => format!("{}{command:?}", if *enabled { "" } else { "!" }),
                Node::Menu { submenu, enabled, .. } => format!("{}{submenu:?}>", if *enabled { "" } else { "!" }),
            })
            .collect()
    }

    fn children(nodes: &[Node], which: Submenu) -> Vec<Node> {
        nodes.iter().find_map(|n| matches!(n, Node::Menu { submenu, .. } if *submenu == which).then(|| match n {
            Node::Menu { children, .. } => children.clone(),
            _ => unreachable!(),
        }))
        .unwrap_or_default()
    }

    fn gesture(nodes: &[Node], which: Command) -> Option<&'static str> {
        nodes.iter().find_map(|n| match n {
            Node::Item { command, gesture, .. } if *command == which => *gesture,
            _ => None,
        })
    }

    #[test]
    fn status_reads_the_task_and_its_files() {
        let mut t = task(1);
        t.url = Some("https://i.example.com/a/b.PNG".into());
        t.thumbnail_url = Some(String::new());
        t.file_path = Some(PathBuf::from("C:/shots/b.gif"));
        t.thumbnail_file = Some(PathBuf::from("C:/shots/b-thumbnail.jpg"));
        let s = Status::of(&t, &|p| p.ends_with("b.gif"));
        assert!(s.url && s.file_url && s.image_url && !s.thumbnail_url && !s.shortened_url);
        assert!(s.file_path_valid && s.file_exists && s.image_file && s.gif_file && !s.video_file && !s.text_file);
        assert!(!s.thumbnail_file_exists && !s.working && !s.error && !s.response);

        // A file that is gone is only a valid path; a URL whose last part has no dot is no file URL.
        t.url = Some("https://example.com/view/abc".into());
        let s = Status::of(&t, &|_| false);
        assert!(s.url && !s.file_url && !s.image_url);
        assert!(s.file_path_valid && !s.file_exists && !s.image_file && !s.gif_file);

        // No extension is no valid path (`Path.HasExtension`).
        t.file_path = Some(PathBuf::from("C:/shots/noext"));
        assert!(!Status::of(&t, &|_| true).file_path_valid);

        // Working while preparing, uploading or stopping; an error from the upload result, else from the task.
        for (status, working) in [(TaskStatus::Preparing, true), (TaskStatus::Working, true), (TaskStatus::Stopping, true), (TaskStatus::InQueue, false), (TaskStatus::Failed, false)] {
            t.status = status;
            assert_eq!(Status::of(&t, &|_| false).working, working, "{status:?}");
        }
        t.error = Some("x".into());
        assert!(Status::of(&t, &|_| false).error);
        t.upload_result = Some(sharex_uploaders::UploadResult { url: "https://u".into(), response: "{}".into(), ..Default::default() });
        let s = Status::of(&t, &|_| false);
        assert!(!s.error && s.response);
    }

    #[test]
    fn a_finished_image_upload_shows_the_reference_entries() {
        let s = Status { url: true, file_url: true, image_url: true, file_path_valid: true, file_exists: true, image_file: true, response: true, ..Default::default() };
        let nodes = task_menu(&input(&[s]));
        assert_eq!(
            shape(&nodes),
            [
                "Open>", "Copy>", "Upload", "Download", "EditImage", "PhotoEditor", "ResizeImage", "BeautifyImage", "ImageEffects", "PinToScreen", "DeleteItem",
                "DeleteFile", "ShortenUrl>", "ShareUrl>", "AnalyzeImage", "GoogleLens", "BingVisualSearch", "QrCode", "Ocr", "ShowResponse", "-", "ClearTasks", "SwitchView",
            ]
        );
        assert_eq!(gesture(&nodes, Command::Upload), Some("Ctrl+U"));
        assert_eq!(gesture(&nodes, Command::DeleteFile), Some("Shift+Delete"));
        assert_eq!(
            shape(&children(&nodes, Submenu::Open)),
            ["Open(Url)", "-", "Open(File)", "Open(Folder)"]
        );
        assert_eq!(
            shape(&children(&nodes, Submenu::Copy)),
            [
                "Copy(Url)", "-", "Copy(File)", "Copy(Image)", "Copy(ImageDimensions)", "-", "Copy(HtmlLink)", "Copy(HtmlImage)", "Copy(ForumLink)", "Copy(ForumImage)",
                "Copy(MarkdownLink)", "Copy(MarkdownImage)", "-", "Copy(FilePath)", "Copy(FileName)", "Copy(FileNameWithExtension)", "Copy(Folder)",
            ]
        );
        assert_eq!(children(&nodes, Submenu::ShortenUrl).len(), URL_SHORTENERS.names().count());
        assert_eq!(children(&nodes, Submenu::ShareUrl).len(), URL_SHARING_SERVICES.names().count());
    }

    #[test]
    fn a_running_task_offers_stop_and_open_only() {
        let s = Status { working: true, file_path_valid: true, file_exists: true, image_file: true, ..Default::default() };
        let idle = Status { url: true, error: true, ..Default::default() };
        // Any working task in the selection hides the rest, even when the first one is idle.
        for selected in [vec![s], vec![idle, s]] {
            assert_eq!(shape(&task_menu(&input(&selected))), ["StopUpload", "Open>", "-", "ClearTasks", "SwitchView"]);
        }
    }

    #[test]
    fn a_failed_task_offers_its_errors() {
        let s = Status { error: true, file_path_valid: true, file_exists: true, text_file: true, ..Default::default() };
        let nodes = task_menu(&input(&[s]));
        assert_eq!(shape(&nodes), ["ShowErrors", "Open>", "Copy>", "Upload", "DeleteItem", "DeleteFile", "-", "ClearTasks", "SwitchView"]);
        // The separators of the empty URL and link groups go, as in the reference.
        assert_eq!(shape(&children(&nodes, Submenu::Copy)), ["Copy(File)", "Copy(Text)", "-", "Copy(FilePath)", "Copy(FileName)", "Copy(FileNameWithExtension)", "Copy(Folder)"]);
        assert_eq!(shape(&children(&nodes, Submenu::Open)), ["Open(File)", "Open(Folder)"]);
    }

    #[test]
    fn several_selected_tasks() {
        let image = Status { file_path_valid: true, file_exists: true, image_file: true, ..Default::default() };
        let url = Status { url: true, file_url: true, image_url: true, thumbnail_url: true, ..Default::default() };
        // The first task decides most entries; the copy entries and the image tools take any of them.
        let nodes = task_menu(&input(&[url, image, image]));
        assert_eq!(
            shape(&nodes),
            ["Open>", "Copy>", "Download", "PhotoEditor", "ResizeImage", "DeleteItem", "ShortenUrl>", "ShareUrl>", "GoogleLens", "BingVisualSearch", "QrCode", "CombineImages>", "-", "ClearTasks", "SwitchView"]
        );
        assert_eq!(shape(&children(&nodes, Submenu::CombineImages)), ["CombineImages(Horizontal)", "CombineImages(Vertical)"]);
        let copy = children(&nodes, Submenu::Copy);
        assert!(shape(&copy).contains(&"Copy(HtmlLinkedImage)".to_string()));
        assert!(!shape(&copy).contains(&"Copy(File)".to_string()));
        assert!(shape(&copy).contains(&"Copy(FilePath)".to_string()));
        // Remote deletion needs one task.
        let one = [url];
        let mut i = input(&one);
        i.remote_delete = true;
        assert!(shape(&task_menu(&i)).contains(&"DeleteRemotely".to_string()));
        let both = [url, url];
        let mut i = input(&both);
        i.remote_delete = true;
        assert!(!shape(&task_menu(&i)).contains(&"DeleteRemotely".to_string()));
    }

    #[test]
    fn disabled_uploads_hide_upload_shorten_and_share() {
        let s = Status { url: true, file_path_valid: true, file_exists: true, ..Default::default() };
        let mut i = input(std::slice::from_ref(&s));
        i.disable_upload = true;
        let shown = shape(&task_menu(&i));
        for hidden in ["Upload", "ShortenUrl>", "ShareUrl>"] {
            assert!(!shown.contains(&hidden.to_string()), "{hidden}");
        }
        assert!(shown.contains(&"GoogleLens".to_string()));
    }

    #[test]
    fn clipboard_formats_and_external_actions() {
        let s = Status { url: true, file_path_valid: true, file_exists: true, ..Default::default() };
        let formats = ["One".to_string(), "Two".to_string()];
        let mut i = input(std::slice::from_ref(&s));
        i.clipboard_formats = &formats;
        let actions = [(2, "Optimize".to_string())];
        i.external_actions = &actions;
        let nodes = task_menu(&i);
        assert!(shape(&nodes).contains(&"RunAction>".to_string()));
        assert_eq!(shape(&children(&nodes, Submenu::RunAction)), ["RunAction(2)"]);
        let copy = shape(&children(&nodes, Submenu::Copy));
        assert_eq!(&copy[copy.len() - 3..], ["-", "Copy(Custom(0))", "Copy(Custom(1))"]);
    }

    #[test]
    fn view_entries_follow_the_view_and_the_task_count() {
        assert_eq!(shape(&area_menu(true, 0)), ["SwitchView"]);
        assert_eq!(shape(&area_menu(false, 2)), ["ClearTasks", "SwitchView"]);
        let Node::Item { label, icon, .. } = &area_menu(true, 2)[1] else { panic!() };
        assert_eq!((label.as_str(), *icon), (tr(m::MainWindow_SwitchToThumbnailView), i::GRID));
        let Node::Item { label, .. } = &area_menu(true, 2)[0] else { panic!() };
        assert_eq!(label, tr(m::MainWindow_ClearTaskList));
        // A right release on a task with nothing selected.
        assert_eq!(shape(&task_menu(&input(&[]))), ["ClearTasks", "SwitchView"]);
    }

    #[test]
    fn shortcuts_in_the_reference_order() {
        assert_eq!(shortcut("enter", false, false, false), Some(Command::TryOpen));
        assert_eq!(tidy(vec![Node::Separator, Node::Separator]), vec![]);
        assert_eq!(shortcut("enter", true, true, false), Some(Command::Open(OpenItem::File)));
        assert_eq!(shortcut("enter", false, true, false), Some(Command::Open(OpenItem::Folder)));
        assert_eq!(shortcut("c", true, true, false), Some(Command::Copy(CopyItem::FilePath)));
        assert_eq!(shortcut("c", false, true, true), Some(Command::Copy(CopyItem::File)));
        assert_eq!(shortcut("c", true, false, true), Some(Command::Copy(CopyItem::Image)));
        assert_eq!(shortcut("c", true, false, false), Some(Command::TryCopy));
        assert_eq!(shortcut("c", false, false, false), None);
        assert_eq!(shortcut("u", true, false, false), Some(Command::Upload));
        assert_eq!(shortcut("d", true, false, false), Some(Command::Download));
        assert_eq!(shortcut("e", true, false, false), Some(Command::EditImage));
        assert_eq!(shortcut("p", true, false, false), Some(Command::PinToScreen));
        assert_eq!(shortcut("delete", false, true, false), Some(Command::DeleteFile));
        assert_eq!(shortcut("delete", false, false, false), Some(Command::DeleteItem));
        // Ctrl+V with any other modifier too, as the reference checks only Ctrl; V alone does nothing.
        assert_eq!(shortcut("v", true, false, false), Some(Command::ClipboardUpload));
        assert_eq!(shortcut("v", true, true, false), Some(Command::ClipboardUpload));
        assert_eq!(shortcut("v", false, false, false), None);
        assert_eq!(shortcut("v", false, true, false), None);
    }

    #[test]
    fn keys_go_to_the_menu_then_escape_closes_the_window() {
        // An open menu takes Escape, and the other keys do nothing.
        assert_eq!(route_key("escape", false, false, false, true, false), KeyRoute::CloseMenu);
        assert_eq!(route_key("v", true, false, false, true, false), KeyRoute::Ignore);
        assert_eq!(route_key("delete", false, false, false, true, false), KeyRoute::Ignore);
        // Without one, Escape closes the window whatever the modifiers, before any shortcut.
        assert_eq!(route_key("escape", false, false, false, false, false), KeyRoute::CloseWindow);
        assert_eq!(route_key("escape", true, true, false, false, false), KeyRoute::CloseWindow);
        assert_eq!(route_key("v", true, false, false, false, false), KeyRoute::Run(Command::ClipboardUpload));
        assert_eq!(route_key("delete", false, true, false, false, false), KeyRoute::Run(Command::DeleteFile));
        assert_eq!(route_key("x", false, false, false, false, false), KeyRoute::Ignore);
        // A dialog over the window (the delete confirmation, a prompt) takes every key.
        assert_eq!(route_key("escape", false, false, false, false, true), KeyRoute::Ignore);
        assert_eq!(route_key("escape", false, false, false, true, true), KeyRoute::Ignore);
        assert_eq!(route_key("v", true, false, false, false, true), KeyRoute::Ignore);
    }

    #[test]
    fn only_yes_deletes_and_only_yes_turns_the_confirmation_off() {
        assert_eq!(file_delete_answer(DialogResult::Yes, false), (true, false));
        assert_eq!(file_delete_answer(DialogResult::Yes, true), (true, true));
        // No with the box ticked: nothing is deleted and the confirmation stays on (`if (result != Yes) return false`).
        assert_eq!(file_delete_answer(DialogResult::No, true), (false, false));
        assert_eq!(file_delete_answer(DialogResult::No, false), (false, false));
        assert_eq!(file_delete_answer(DialogResult::None, true), (false, false));
    }

    #[test]
    fn the_delete_confirmation_is_the_reference_message_box() {
        let mb = file_delete_confirmation();
        assert_eq!(mb.text, "Do you really want to delete this file?");
        assert_eq!(mb.caption, "ShareX - File delete confirmation");
        assert_eq!(mb.buttons, Buttons::YesNo);
        assert_eq!(mb.icon, crate::message_box::Icon::None);
        assert_eq!(mb.default_index(), 0);
        assert_eq!(mb.check_box.as_deref(), Some("Don't remind me again"));
    }

    #[test]
    fn external_program_extensions() {
        let programs = [ExternalProgram::new("", ""), ExternalProgram { extensions: "png".into(), ..ExternalProgram::new("Optimize", "") }];
        let dir = sharex_test_support::temp_dir("task-menu");
        let png = dir.join("a.png");
        std::fs::write(&png, b"x").unwrap();
        assert_eq!(external_actions(Some(&png), Some(&programs)), vec![(1, "Optimize".to_string())]);
        assert!(external_actions(Some(&dir.join("b.png")), Some(&programs)).is_empty());
        assert_eq!(truncate_with_ending(&"x".repeat(60), 50, "..."), format!("{}...", "x".repeat(47)));
        assert_eq!(truncate_with_ending("short", 50, "..."), "short");
        let gif = dir.join("a.gif");
        std::fs::write(&gif, b"x").unwrap();
        assert!(external_actions(Some(&gif), Some(&programs)).is_empty());
    }

    #[test]
    fn upload_info_formats_and_counts() {
        let mut t = task(1);
        t.url = Some("https://h/x.png".into());
        t.thumbnail_url = Some("https://h/t.png".into());
        t.file_name = "x.png".into();
        t.file_path = Some(PathBuf::from("/shots/2026/x.png"));
        let mut parser = crate::upload_info::new_parser();
        assert_eq!(upload_info(&mut parser, pattern::HTML_LINKED_IMAGE, &t), "<a href=\"https://h/x.png\"><img src=\"https://h/t.png\"></a>");
        assert_eq!(upload_info(&mut parser, pattern::FORUM_LINKED_IMAGE, &t), "[url=https://h/x.png][img]https://h/t.png[/img][/url]");
        assert_eq!(upload_info(&mut parser, pattern::MARKDOWN_LINKED_IMAGE, &t), "[![](https://h/t.png)](https://h/x.png)");
        assert_eq!(upload_info(&mut parser, "$filenamenoext $foldername $uploadtime", &t), "x 2026 $uploadtime");
        // One parser for the window: `%i` keeps counting.
        let first = upload_info(&mut parser, "%i", &t);
        let second = upload_info(&mut parser, "%i", &t);
        assert_ne!(first, second);
        assert_eq!(upload_info(&mut parser, "", &t), "");
        assert_eq!(join_texts(&["a".into(), "b".into()]).as_deref(), Some("a\r\nb"));
        assert_eq!(join_texts(&[]), None);
    }
}
