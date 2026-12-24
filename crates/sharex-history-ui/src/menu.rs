//! The list's context menu and the copy and open actions (`HistoryContextMenuHelpers`, the `OnCopy*` and
//! `OnOpen*` handlers of `HistoryWindow`).

use sharex_core::files::{file_name, file_stem};
use crate::history_window::HistoryView;
use crate::{file_exists, is_audio, is_image, is_text, is_video};
use gpui::{App, Context, WeakEntity, Window};
use sharex_history::HistoryItem;
use sharex_icons::app as i;
use sharex_l10n::{history as s, tr};
use sharex_ui::flyout::FlyoutEntry;
use std::path::Path;

/// Runs `f` on the view with its window.
fn with_view(view: &WeakEntity<HistoryView>, cx: &mut App, f: impl FnOnce(&mut HistoryView, &mut Window, &mut Context<HistoryView>) + 'static) {
    let Some(entity) = view.upgrade() else { return };
    let handle = entity.read(cx).window_handle;
    // Menu actions run while the window handles the click; update it once that is done.
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, cx| entity.update(cx, |v, cx| f(v, window, cx)));
    });
}

pub(crate) fn copy_values(view: &HistoryView, value: impl Fn(&HistoryItem) -> Option<String>, filter: impl Fn(&HistoryItem) -> bool) {
    let values: Vec<String> = view.selected_items().into_iter().filter(|i| filter(i)).filter_map(value).filter(|v| !v.trim().is_empty()).collect();
    if !values.is_empty() {
        let newline = if cfg!(windows) { "\r\n" } else { "\n" };
        if let Err(e) = sharex_core::clipboard::copy_text(&values.join(newline)) {
            log::error!("{e:#}");
        }
    }
}

pub(crate) fn copy_files(view: &HistoryView) {
    let files: Vec<&Path> = view.selected_items().into_iter().filter(|i| file_exists(&i.file_path)).map(|i| Path::new(&i.file_path)).collect();
    if !files.is_empty()
        && let Err(e) = sharex_core::clipboard::copy_files(&files)
    {
        log::error!("{e:#}");
    }
}

pub(crate) fn copy_image(view: &HistoryView, cx: &mut gpui::App) {
    if let Some(item) = view.primary_item()
        && file_exists(&item.file_path)
        && is_image(&item.file_path)
    {
        copy_image_from_file(Path::new(&item.file_path), cx, |copied, _| {
            if let Err(e) = copied {
                log::error!("{e:#}");
            }
        });
    }
}

/// `CopyImageFromFile`: the image is loaded as `SkiaImageHelpers.LoadImage` does (turned by its EXIF orientation when
/// that setting is on), off the UI thread as a large one takes a while, then copied; `done` gets how that went.
pub fn copy_image_from_file(path: &Path, cx: &mut gpui::App, done: impl FnOnce(anyhow::Result<()>, &mut gpui::App) + 'static) {
    let path = path.to_path_buf();
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    let loading = sharex_ui::large_stack::spawn_fallible("copy-image-load", move || sharex_imaging::load_image(&path));
    cx.spawn(async move |cx| {
        let loaded: anyhow::Result<image::RgbaImage> = loading.await;
        let copied = loaded.and_then(|image| sharex_core::clipboard::copy_image_named(&image, name.as_deref()));
        cx.update(|cx| done(copied, cx));
    })
    .detach();
}

fn copy_text_file(view: &HistoryView) {
    if let Some(item) = view.primary_item()
        && file_exists(&item.file_path)
        && is_text(&item.file_path)
        && let Err(e) = sharex_core::clipboard::copy_text_from_file(Path::new(&item.file_path))
    {
        log::error!("{e:#}");
    }
}

pub(crate) fn open_file(view: &HistoryView) {
    if let Some(item) = view.primary_item()
        && file_exists(&item.file_path)
    {
        sharex_core::shell::open_path(Path::new(&item.file_path));
    }
}

pub(crate) fn open_folder(view: &HistoryView) {
    if let Some(item) = view.primary_item()
        && file_exists(&item.file_path)
    {
        sharex_core::shell::show_in_explorer(Path::new(&item.file_path));
    }
}

fn open_url(view: &HistoryView, url: impl Fn(&HistoryItem) -> &str) {
    if let Some(item) = view.primary_item() {
        let u = url(item);
        if !u.trim().is_empty() {
            sharex_core::shell::open_url(u);
        }
    }
}

fn has_url(i: &HistoryItem) -> bool {
    !i.url.trim().is_empty()
}

fn has_image_url(i: &HistoryItem) -> bool {
    has_url(i) && is_image(&i.url)
}

fn has_linked_image(i: &HistoryItem) -> bool {
    has_image_url(i) && !i.thumbnail_url.trim().is_empty()
}

/// The context menu's last group, the entries that hand the item's file to another feature
/// (`HistoryContextMenuHelpers.UpdateVisibility`, `HistoryWindowServices`), in the menu's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Handoff {
    ShowImagePreview,
    UploadFile,
    EditImage,
    EditImageInPhotoEditor,
    EditVideo,
    EditAudio,
    TrimVideo,
    TrimAnimatedGif,
    PinToScreen,
    AnalyzeImage,
}

impl Handoff {
    pub(crate) const ALL: [Handoff; 10] = [
        Handoff::ShowImagePreview,
        Handoff::UploadFile,
        Handoff::EditImage,
        Handoff::EditImageInPhotoEditor,
        Handoff::EditVideo,
        Handoff::EditAudio,
        Handoff::TrimVideo,
        Handoff::TrimAnimatedGif,
        Handoff::PinToScreen,
        Handoff::AnalyzeImage,
    ];

    fn label(self) -> &'static str {
        tr(match self {
            Handoff::ShowImagePreview => s::HistoryWindows_Show_image_preview,
            Handoff::UploadFile => s::HistoryWindows_Upload_file,
            Handoff::EditImage => s::HistoryWindows_Edit_image,
            Handoff::EditImageInPhotoEditor => s::HistoryWindows_EditImageInPhotoEditor,
            Handoff::EditVideo => sharex_l10n::video_editor::EditVideo,
            Handoff::EditAudio => sharex_l10n::audio_editor::EditAudio,
            Handoff::TrimVideo => s::HistoryWindows_TrimVideo,
            Handoff::TrimAnimatedGif => s::HistoryWindows_TrimAnimatedGif,
            Handoff::PinToScreen => s::HistoryWindows_Pin_to_screen,
            Handoff::AnalyzeImage => s::HistoryWindows_Analyze_image,
        })
    }

    pub(crate) fn icon(self) -> &'static str {
        match self {
            Handoff::ShowImagePreview => i::EYE,
            Handoff::UploadFile => i::UPLOAD,
            Handoff::EditImage => i::IMAGE_EDITOR,
            Handoff::EditImageInPhotoEditor => i::LAYERS,
            Handoff::EditVideo => i::FILM,
            Handoff::EditAudio => i::AUDIO,
            Handoff::TrimVideo | Handoff::TrimAnimatedGif => i::SCISSORS,
            Handoff::PinToScreen => i::PIN,
            Handoff::AnalyzeImage => i::INSPECT_WINDOW,
        }
    }

    /// The gesture text the menu shows (`InputGesture`).
    pub(crate) fn gesture(self) -> Option<&'static str> {
        match self {
            Handoff::UploadFile => Some("Ctrl+U"),
            Handoff::EditImage => Some("Ctrl+E"),
            Handoff::PinToScreen => Some("Ctrl+P"),
            _ => None,
        }
    }

    /// The entry a key pressed with Ctrl runs in both windows (`OnHistoryListKeyDown`, `OnWindowKeyDown`).
    pub(crate) fn for_ctrl_key(key: &str) -> Option<Handoff> {
        match key {
            "u" => Some(Handoff::UploadFile),
            "e" => Some(Handoff::EditImage),
            "p" => Some(Handoff::PinToScreen),
            _ => None,
        }
    }

    /// Whether the application gave the window this action.
    fn provided(self, svc: &crate::HistoryServices) -> bool {
        match self {
            Handoff::ShowImagePreview => svc.show_images.is_some(),
            _ => self.action(svc).is_some(),
        }
    }

    pub(crate) fn action(self, svc: &crate::HistoryServices) -> Option<crate::FileAction> {
        match self {
            Handoff::ShowImagePreview => None,
            Handoff::UploadFile => svc.upload_file.clone(),
            Handoff::EditImage => svc.edit_image.clone(),
            Handoff::EditImageInPhotoEditor => svc.edit_image_in_photo_editor.clone(),
            Handoff::EditVideo => svc.edit_video.clone(),
            Handoff::EditAudio => svc.edit_audio.clone(),
            Handoff::TrimVideo => svc.trim_video.clone(),
            Handoff::TrimAnimatedGif => svc.trim_animated_gif.clone(),
            Handoff::PinToScreen => svc.pin_to_screen.clone(),
            Handoff::AnalyzeImage => svc.analyze_image.clone(),
        }
    }

    /// Whether the action takes this file: it exists, and is an image, a video or a GIF where the action needs one
    /// (`InvokeFileService`, `OnTrimVideoClick`, `OnTrimAnimatedGifClick`).
    pub(crate) fn accepts(self, path: &str) -> bool {
        file_exists(path)
            && match self {
                Handoff::UploadFile => true,
                Handoff::EditVideo | Handoff::TrimVideo => is_video(path),
                Handoff::EditAudio => is_audio(path),
                Handoff::TrimAnimatedGif => Path::new(path).extension().is_some_and(|e| e.eq_ignore_ascii_case("gif")),
                _ => is_image(path),
            }
    }
}

/// The hand-off entries the context menu shows for the selection: one item whose file the action takes, when the
/// application gave the window that action. `single_path` is the file path of the only selected item, `None` for
/// no selection or several. The Image history window has no "Show image preview": its first entry, "Open image",
/// shows the image instead.
pub(crate) fn handoffs(single_path: Option<&str>, image_history: bool, svc: &crate::HistoryServices) -> Vec<Handoff> {
    let Some(path) = single_path else { return Vec::new() };
    Handoff::ALL
        .into_iter()
        .filter(|h| !(image_history && *h == Handoff::ShowImagePreview))
        .filter(|h| h.provided(svc) && h.accepts(path))
        .collect()
}

fn folder(path: &str) -> String {
    Path::new(path).parent().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Drops separators that would be first, last or doubled (`UpdateItems`).
fn tidy(entries: Vec<FlyoutEntry>) -> Vec<FlyoutEntry> {
    let mut out: Vec<FlyoutEntry> = Vec::new();
    let mut pending = false;
    for e in entries {
        match e {
            FlyoutEntry::Separator => pending = !out.is_empty(),
            item => {
                if pending {
                    out.push(FlyoutEntry::Separator);
                    pending = false;
                }
                out.push(item);
            }
        }
    }
    out
}

/// The context menu for the selected items, with the items that do not apply to them hidden.
pub(crate) fn context_menu(view: &HistoryView, cx: &mut Context<HistoryView>) -> Vec<FlyoutEntry> {
    let selected = view.selected_items();
    let single = selected.len() == 1;
    let item = single.then(|| selected[0]);
    let file = item.is_some_and(|i| file_exists(&i.file_path));
    let image_file = file && item.is_some_and(|i| is_image(&i.file_path));
    let text_file = file && item.is_some_and(|i| is_text(&i.file_path));
    let has_file = selected.iter().any(|i| file_exists(&i.file_path));
    let has_path = selected.iter().any(|i| !i.file_path.trim().is_empty());
    let has_folder = selected.iter().any(|i| !folder(&i.file_path).trim().is_empty());
    let has_url_ = selected.iter().any(|i| has_url(i));
    let has_short = selected.iter().any(|i| !i.shortened_url.trim().is_empty());
    let has_thumb = selected.iter().any(|i| !i.thumbnail_url.trim().is_empty());
    let has_deletion = selected.iter().any(|i| !i.deletion_url.trim().is_empty());
    let has_image_url_ = selected.iter().any(|i| has_image_url(i));
    let has_linked = selected.iter().any(|i| has_linked_image(i));
    let favorite = selected.first().is_some_and(|i| i.favorite());
    let svc = view.services.clone();

    let weak = cx.entity().downgrade();
    // An item that runs `f` on the view.
    let act = |label: &'static str, icon: &'static str, gesture: Option<&'static str>, f: fn(&mut HistoryView, &mut Window, &mut Context<HistoryView>)| {
        let w = weak.clone();
        let e = FlyoutEntry::item(label, icon, move |cx| with_view(&w, cx, f));
        match gesture {
            Some(g) => e.gesture(g),
            None => e,
        }
    };
    let add = |list: &mut Vec<FlyoutEntry>, show: bool, entry: FlyoutEntry| {
        if show {
            list.push(entry);
        }
    };

    let mut open = Vec::new();
    add(&mut open, single && has_url_, act(tr(s::HistoryWindows_URL), "", Some("Enter"), |v, _, _| open_url(v, |i| &i.url)));
    add(&mut open, single && has_short, act(tr(s::HistoryWindows_Shortened_URL), "", None, |v, _, _| open_url(v, |i| &i.shortened_url)));
    add(&mut open, single && has_thumb, act(tr(s::HistoryWindows_Thumbnail_URL), "", None, |v, _, _| open_url(v, |i| &i.thumbnail_url)));
    add(&mut open, single && has_deletion, act(tr(s::HistoryWindows_Deletion_URL), "", None, |v, _, _| open_url(v, |i| &i.deletion_url)));
    open.push(FlyoutEntry::Separator);
    add(&mut open, file, act(tr(s::HistoryWindows_File), "", Some("Ctrl+Enter"), |v, _, _| open_file(v)));
    add(&mut open, file, act(tr(s::HistoryWindows_Folder), "", Some("Shift+Enter"), |v, _, _| open_folder(v)));
    let open = tidy(open);

    let images = view.grid.is_some();
    let (mut urls, mut files, mut html_link, mut html_img, mut forum, mut md, mut paths) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    add(&mut urls, has_url_, act(tr(s::HistoryWindows_URL), "", Some("Ctrl+C"), |v, _, _| copy_values(v, |i| Some(i.url.clone()), |_| true)));
    add(&mut urls, has_short, act(tr(s::HistoryWindows_Shortened_URL), "", None, |v, _, _| copy_values(v, |i| Some(i.shortened_url.clone()), |_| true)));
    add(&mut urls, has_thumb, act(tr(s::HistoryWindows_Thumbnail_URL), "", None, |v, _, _| copy_values(v, |i| Some(i.thumbnail_url.clone()), |_| true)));
    add(&mut urls, has_deletion, act(tr(s::HistoryWindows_Deletion_URL), "", None, |v, _, _| copy_values(v, |i| Some(i.deletion_url.clone()), |_| true)));
    add(&mut files, has_file, act(tr(s::HistoryWindows_File), "", Some("Shift+C"), |v, _, _| copy_files(v)));
    add(&mut files, image_file, act(tr(s::HistoryWindows_Image), "", Some("Alt+C"), |v, _, cx| copy_image(v, cx)));
    add(&mut files, text_file, act(tr(s::HistoryWindows_Text), "", None, |v, _, _| copy_text_file(v)));
    add(&mut html_link, has_url_, act(tr(s::HistoryWindows_HTML_link), "", None, |v, _, _| copy_values(v, |i| Some(format!("<a href=\"{0}\">{0}</a>", i.url)), has_url)));
    add(&mut html_img, has_image_url_, act(tr(s::HistoryWindows_HTML_image), "", None, |v, _, _| copy_values(v, |i| Some(format!("<img src=\"{}\"/>", i.url)), has_image_url)));
    add(
        &mut html_img,
        has_linked,
        act(tr(s::HistoryWindows_HTML_linked_image), "", None, |v, _, _| {
            copy_values(v, |i| Some(format!("<a href=\"{}\"><img src=\"{}\"/></a>", i.url, i.thumbnail_url)), has_linked_image)
        }),
    );
    add(&mut forum, has_url_, act(tr(if images { s::HistoryWindows_Forum_link } else { s::HistoryWindows_Forum_BBCode_link }), "", None, |v, _, _| copy_values(v, |i| Some(format!("[url]{}[/url]", i.url)), has_url)));
    add(&mut forum, has_image_url_, act(tr(if images { s::HistoryWindows_Forum_image } else { s::HistoryWindows_Forum_BBCode_image }), "", None, |v, _, _| copy_values(v, |i| Some(format!("[img]{}[/img]", i.url)), has_image_url)));
    add(
        &mut forum,
        has_linked,
        act(tr(if images { s::HistoryWindows_Forum_linked_image } else { s::HistoryWindows_Forum_BBCode_linked_image }), "", None, |v, _, _| {
            copy_values(v, |i| Some(format!("[url={}][img]{}[/img][/url]", i.url, i.thumbnail_url)), has_linked_image)
        }),
    );
    add(&mut md, has_url_, act(tr(s::HistoryWindows_Markdown_link), "", None, |v, _, _| copy_values(v, |i| Some(format!("[{}]({})", i.file_name, i.url)), has_url)));
    add(&mut md, has_image_url_, act(tr(s::HistoryWindows_Markdown_image), "", None, |v, _, _| copy_values(v, |i| Some(format!("![{}]({})", i.file_name, i.url)), has_image_url)));
    add(
        &mut md,
        has_linked,
        act(tr(s::HistoryWindows_Markdown_linked_image), "", None, |v, _, _| {
            copy_values(v, |i| Some(format!("[![{}]({})]({})", i.file_name, i.thumbnail_url, i.url)), has_linked_image)
        }),
    );
    add(&mut paths, has_path, act(tr(s::HistoryWindows_File_path), "", Some("Ctrl+Shift+C"), |v, _, _| copy_values(v, |i| Some(i.file_path.clone()), |i| !i.file_path.trim().is_empty())));
    add(&mut paths, has_path, act(tr(s::HistoryWindows_File_name), "", None, |v, _, _| copy_values(v, |i| Some(file_stem(&i.file_path)), |i| !i.file_path.trim().is_empty())));
    add(
        &mut paths,
        has_path,
        act(tr(s::HistoryWindows_File_name_with_extension), "", None, |v, _, _| copy_values(v, |i| Some(file_name(&i.file_path)), |i| !i.file_path.trim().is_empty())),
    );
    add(&mut paths, has_folder, act(tr(s::HistoryWindows_Folder), "", None, |v, _, _| copy_values(v, |i| Some(folder(&i.file_path)), |i| !i.file_path.trim().is_empty())));
    let sep = || vec![FlyoutEntry::Separator];
    let copy = tidy(if images {
        [urls, sep(), files, sep(), html_link, paths, sep(), html_img, forum, md].concat()
    } else {
        [urls, sep(), files, sep(), html_link, html_img, sep(), forum, sep(), md, sep(), paths].concat()
    });

    let mut entries = Vec::new();
    add(&mut entries, images && image_file, act(tr(s::HistoryWindows_Open_image), i::IMAGE, Some("Enter"), |v, w, cx| v.open_selected_item(w, cx)));
    if !open.is_empty() {
        entries.push(FlyoutEntry::parent(tr(s::HistoryWindows_Open), i::EXTERNAL_LINK, move |_| open.clone()));
    }
    if images {
        entries.push(FlyoutEntry::Separator);
    }
    if !copy.is_empty() {
        entries.push(FlyoutEntry::parent(tr(s::HistoryWindows_Copy), i::COPY, move |_| copy.clone()));
    }
    entries.push(FlyoutEntry::Separator);
    let favorite_label = if images {
        tr(s::HistoryWindows_Toggle_favorite)
    } else if favorite { tr(s::HistoryWindow_Unfavorite) } else { tr(s::HistoryWindows_Favorite) };
    entries.push(act(favorite_label, i::STAR, None, |v, _, cx| v.toggle_favorite(cx)));
    add(&mut entries, single, act(tr(s::HistoryWindows_Edit_tag), i::TAG, None, |v, w, cx| v.edit_tag(w, cx)));
    add(&mut entries, single, act(tr(s::HistoryWindows_Edit_item), i::EDIT, None, |v, w, cx| v.edit_item(w, cx)));
    add(&mut entries, file, act(tr(s::HistoryWindows_Rename_file), i::FILE_EDIT, None, |v, w, cx| v.rename_file(w, cx)));
    entries.push(act(tr(s::HistoryWindows_Delete_from_history), i::CLEAR_LIST, Some("Delete"), |v, w, cx| v.confirm_delete(false, w, cx)));
    add(&mut entries, has_file, act(tr(s::HistoryWindows_Delete_file_and_history_item), i::FILE_DELETE, Some("Shift+Delete"), |v, w, cx| v.confirm_delete(true, w, cx)));
    entries.push(FlyoutEntry::Separator);
    for handoff in handoffs(item.map(|i| i.file_path.as_str()), images, &svc) {
        let w = weak.clone();
        let e = FlyoutEntry::item(handoff.label(), handoff.icon(), move |cx| with_view(&w, cx, move |v, _, cx| v.run_handoff(handoff, cx)));
        entries.push(match handoff.gesture() {
            Some(g) => e.gesture(g),
            None => e,
        });
    }
    tidy(entries)
}

#[cfg(test)]
mod tests {
    use super::{handoffs, Handoff};
    use crate::{FileAction, HistoryServices};
    use std::path::PathBuf;
    use std::rc::Rc;
    use Handoff::*;

    fn noop() -> Option<FileAction> {
        Some(Rc::new(|_, _| {}))
    }

    /// Every action the C# app gives the windows (`TaskHelpers.OpenHistory`).
    fn all_services() -> HistoryServices {
        HistoryServices {
            upload_file: noop(),
            edit_image: noop(),
            edit_image_in_photo_editor: noop(),
            edit_video: noop(),
            edit_audio: noop(),
            trim_video: noop(),
            trim_animated_gif: noop(),
            pin_to_screen: noop(),
            analyze_image: noop(),
            show_images: Some(Rc::new(|_, _, _| {})),
            download_image: None,
        }
    }

    /// A throwaway history folder: an image, an animated GIF, a video, a sound and a text file, and a path that is missing.
    struct Files {
        dir: PathBuf,
    }

    impl Files {
        fn new(name: &str) -> Self {
            let dir = sharex_test_support::temp_dir(format!("history-handoff-{name}"));
            for f in ["shot.png", "anim.GIF", "clip.mp4", "song.mp3", "notes.txt"] {
                std::fs::write(dir.join(f), b"x").unwrap();
            }
            Files { dir }
        }

        fn path(&self, name: &str) -> String {
            self.dir.join(name).to_string_lossy().into_owned()
        }
    }

    impl Drop for Files {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn history_window_shows_each_handoff_for_the_files_it_takes() {
        let files = Files::new("history");
        let svc = all_services();
        let shown = |name: &str| handoffs(Some(&files.path(name)), false, &svc);
        assert_eq!(shown("shot.png"), vec![ShowImagePreview, UploadFile, EditImage, EditImageInPhotoEditor, PinToScreen, AnalyzeImage]);
        assert_eq!(shown("anim.GIF"), vec![ShowImagePreview, UploadFile, EditImage, EditImageInPhotoEditor, TrimAnimatedGif, PinToScreen, AnalyzeImage]);
        assert_eq!(shown("clip.mp4"), vec![UploadFile, EditVideo, TrimVideo]);
        assert_eq!(shown("song.mp3"), vec![UploadFile, EditAudio]);
        assert_eq!(shown("notes.txt"), vec![UploadFile]);
        assert_eq!(shown("missing.png"), Vec::<Handoff>::new());
        // A URL-only entry has no file path.
        assert_eq!(handoffs(Some(""), false, &svc), Vec::<Handoff>::new());
        // No selection, or several items.
        assert_eq!(handoffs(None, false, &svc), Vec::<Handoff>::new());
    }

    #[test]
    fn image_history_window_opens_images_from_its_first_entry_instead_of_show_image_preview() {
        let files = Files::new("image-history");
        let svc = all_services();
        assert_eq!(
            handoffs(Some(&files.path("shot.png")), true, &svc),
            vec![UploadFile, EditImage, EditImageInPhotoEditor, PinToScreen, AnalyzeImage]
        );
        assert_eq!(handoffs(Some(&files.path("clip.mp4")), true, &svc), vec![UploadFile, EditVideo, TrimVideo]);
    }

    #[test]
    fn an_action_the_application_did_not_give_is_hidden() {
        let files = Files::new("services");
        let svc = HistoryServices { upload_file: noop(), edit_image: noop(), pin_to_screen: noop(), ..Default::default() };
        assert_eq!(handoffs(Some(&files.path("shot.png")), false, &svc), vec![UploadFile, EditImage, PinToScreen]);
        assert_eq!(handoffs(Some(&files.path("anim.GIF")), false, &svc), vec![UploadFile, EditImage, PinToScreen]);
        assert_eq!(handoffs(Some(&files.path("clip.mp4")), false, &svc), vec![UploadFile]);
        assert_eq!(handoffs(Some(&files.path("shot.png")), false, &HistoryServices::default()), Vec::<Handoff>::new());
    }

    #[test]
    fn running_an_action_checks_the_file_again() {
        let files = Files::new("accepts");
        assert!(UploadFile.accepts(&files.path("notes.txt")));
        assert!(!UploadFile.accepts(&files.path("missing.txt")));
        assert!(!EditImage.accepts(&files.path("clip.mp4")));
        assert!(PinToScreen.accepts(&files.path("anim.GIF")));
        assert!(!TrimVideo.accepts(&files.path("shot.png")));
        assert!(!TrimAnimatedGif.accepts(&files.path("shot.png")));
        assert!(TrimAnimatedGif.accepts(&files.path("anim.GIF")));
    }

    #[test]
    fn shortcuts_and_icons_match_the_reference_menu() {
        let gestures: Vec<_> = Handoff::ALL.iter().map(|h| h.gesture()).collect();
        assert_eq!(gestures, vec![None, Some("Ctrl+U"), Some("Ctrl+E"), None, None, None, None, None, Some("Ctrl+P"), None]);
        assert_eq!(Handoff::for_ctrl_key("u"), Some(UploadFile));
        assert_eq!(Handoff::for_ctrl_key("e"), Some(EditImage));
        assert_eq!(Handoff::for_ctrl_key("p"), Some(PinToScreen));
        assert_eq!(Handoff::for_ctrl_key("t"), None);
        use sharex_icons::app as i;
        let icons: Vec<_> = Handoff::ALL.iter().map(|h| h.icon()).collect();
        assert_eq!(icons, vec![i::EYE, i::UPLOAD, i::IMAGE_EDITOR, i::LAYERS, i::FILM, i::AUDIO, i::SCISSORS, i::SCISSORS, i::PIN, i::INSPECT_WINDOW]);
    }
}
