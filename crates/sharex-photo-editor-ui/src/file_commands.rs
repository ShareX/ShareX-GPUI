//! Saving (`EditorCommands.File.cs`: `SaveAsync`, `SaveCopyAsync`, `Revert`, `QuickExportAsync`, `QualityDialogAsync`,
//! and the window's `PickSaveFileAsync`). Each step that asks (the layers question, the file, the quality) goes on
//! when its answer comes back, for the document it started with; a document closed meanwhile ends the save.

use sharex_core::files::file_name;
use crate::dialogs;
use crate::form::FormView;
use crate::window::PhotoEditorWindow;
use gpui::{Context, Window, WindowHandle};
use sharex_l10n::{photo_editor as s, tr};
use sharex_photo_editor::{image_io, PhotoDocument};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use sharex_photo_editor::string_format as format;

/// What a save calls when it's done: whether the document was saved.
pub type Then = Box<dyn FnOnce(&mut PhotoEditorWindow, bool, &mut Window, &mut Context<PhotoEditorWindow>)>;

/// Whether saving the document to a flat image would lose something: more than one layer, a layer that isn't pixels,
/// alpha channels or paths.
pub fn is_layered(doc: &PhotoDocument) -> bool {
    let layers = doc.all_layers();
    layers.len() > 1 || layers.iter().any(|l| !l.is_raster()) || !doc.channels.is_empty() || !doc.paths.is_empty()
}

/// Whether the file at `path` takes a quality (`.jpg`, `.jpeg`, `.webp`).
pub fn asks_quality(path: &Path) -> bool {
    matches!(path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(), Some("jpg" | "jpeg" | "webp"))
}

/// A picked name without an extension gets the default type's (the dialog's first file type: the project format for a
/// layered document, else PNG), as the system's save dialog adds the selected type's.
pub fn with_extension(path: PathBuf, project_first: bool) -> PathBuf {
    if path.extension().is_some() {
        return path;
    }
    let ext = if project_first { sharex_photo_editor::project::PROJECT_EXTENSION.trim_start_matches('.') } else { "png" };
    path.with_extension(ext)
}

/// The save dialog's file types (`PickSaveFileAsync`'s `FileTypeChoices`): every format the editor saves, in
/// `ImageIO.Formats` order, the project format first for a layered document and last otherwise.
pub fn save_types(project_first: bool) -> Vec<sharex_ui::save_dialog::FileType> {
    let mut formats: Vec<_> = image_io::formats().into_iter().filter(|f| f.can_save).collect();
    if !project_first {
        // A stable sort, as `OrderBy` is: only the project format moves.
        formats.sort_by_key(|f| f.extensions.first() == Some(&sharex_photo_editor::project::PROJECT_EXTENSION));
    }
    formats
        .into_iter()
        .map(|f| sharex_ui::save_dialog::FileType {
            name: f.name,
            extensions: f.extensions.iter().map(|e| e.trim_start_matches('.').to_string()).collect(),
        })
        .collect()
}

/// Re-enters the window for a step that comes back later.
fn resume(handle: WindowHandle<PhotoEditorWindow>, cx: &mut gpui::App, f: impl FnOnce(&mut PhotoEditorWindow, &mut Window, &mut Context<PhotoEditorWindow>)) {
    let _ = handle.update(cx, |v, window, cx| f(v, window, cx));
}

impl PhotoEditorWindow {
    /// The editor window `window` is, when it is one.
    pub(crate) fn handle(window: &Window) -> Option<WindowHandle<PhotoEditorWindow>> {
        window.window_handle().downcast::<PhotoEditorWindow>()
    }

    /// The index of the document `id`, if it's still open.
    pub(crate) fn doc_index(&self, id: u64) -> Option<usize> {
        crate::select_dialogs::document_index(self.docs.iter().map(|e| e.id), id)
    }

    /// `SaveAsync` for the active document.
    pub(crate) fn save_document(&mut self, save_as: bool, then: Then, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_doc_id() {
            Some(id) => self.save_document_id(id, save_as, then, window, cx),
            None => then(self, false, window, cx),
        }
    }

    /// `SaveAsync`: the document `id` to its file, or to one picked (`save_as`, or no file yet). A layered document
    /// saved over a flat image asks first whether to flatten it or save it as a project.
    pub(crate) fn save_document_id(&mut self, id: u64, save_as: bool, then: Then, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.doc_index(id) else { return then(self, false, window, cx) };
        let entry = &self.docs[i];
        let (id, path, layered) = (entry.id, entry.doc.file_path.clone(), is_layered(&entry.doc));
        let Some(handle) = Self::handle(window) else { return then(self, false, window, cx) };
        if let Some(path) = path.as_ref().filter(|p| !save_as && !image_io::is_project(p) && layered) {
            let name = file_name(path);
            let text = format(tr(s::EditorCommands_FormatDoesNotSupportLayers), &[&name]);
            dialogs::confirm(
                handle.into(),
                tr(s::EditorCommands_Save).to_string(),
                text,
                Some(tr(s::EditorCommands_Flatten).to_string()),
                Some(tr(s::EditorCommands_SaveAsProject).to_string()),
                true,
                move |answer, cx| {
                    resume(handle, cx, move |v, window, cx| match answer {
                        None => then(v, false, window, cx),
                        Some(keep) => v.save_pick(id, !keep, layered, then, window, cx),
                    })
                },
                cx,
            );
            return;
        }
        self.save_pick(id, save_as, layered, then, window, cx);
    }

    /// The file to save to: the document's, or one picked.
    fn save_pick(&mut self, id: u64, save_as: bool, layered: bool, then: Then, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.doc_index(id) else { return then(self, false, window, cx) };
        let doc = &self.docs[i].doc;
        if !save_as
            && let Some(path) = doc.file_path.clone()
        {
            return self.save_quality(id, path, then, window, cx);
        }
        let stem = doc.file_path.as_deref().and_then(|p| p.file_stem()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| file_stem(&doc.title));
        let name = format!("{stem}{}", if layered { sharex_photo_editor::project::PROJECT_EXTENSION } else { ".png" });
        self.pick_save_path(Some(id), tr(s::EditorCommands_SaveAs), name, layered, window, cx, move |v, path, window, cx| match path {
            Some(path) => v.save_quality(id, path, then, window, cx),
            None => then(v, false, window, cx),
        });
    }

    /// `PickSaveFileAsync`: the system's save dialog titled `title`, in the folder of the document `id`, else the host's
    /// default folder, listing the formats the editor saves ([`save_types`]) and starting on the suggested name's. It opens
    /// once the editor is the active window again (the system gives it to the active window, which a dialog just
    /// answered may still be). A name typed without an extension gets the default type's; when that file exists, the
    /// dialog opens again on it, so the system asks before it's replaced.
    pub(crate) fn pick_save_path(
        &mut self,
        id: Option<u64>,
        title: &'static str,
        name: String,
        project_first: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Option<PathBuf>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let doc = id.and_then(|id| self.doc_index(id)).map(|i| &self.docs[i].doc);
        let folder = doc.and_then(|d| d.file_path.as_deref()).and_then(Path::parent).map(Path::to_path_buf).or_else(|| self.services.default_folder.clone()).unwrap_or_default();
        let types = save_types(project_first);
        cx.spawn_in(window, async move |this, cx| {
            for _ in 0..40 {
                if this.update_in(cx, |_, window, _| window.is_window_active()).unwrap_or(true) {
                    break;
                }
                cx.background_executor().timer(std::time::Duration::from_millis(25)).await;
            }
            let (mut folder, mut name) = (folder, name);
            let picked = loop {
                crate::dialogs::system_dialog_opened();
                let Ok(receiver) = this.update(cx, |_, cx| {
                    // A frame, in which `menu_keys::sync` closes a main menu still open (Ctrl+Shift+S pressed in it).
                    cx.notify();
                    sharex_ui::save_dialog::prompt_for_new_path_titled(&folder, Some(&name), &types, Some(title), cx)
                }) else {
                    return;
                };
                let Some(path) = receiver.await.ok().and_then(|r| r.ok()).flatten() else { break None };
                let with = with_extension(path.clone(), project_first);
                if with == path || !with.exists() {
                    break Some(with);
                }
                folder = with.parent().map(Path::to_path_buf).unwrap_or_default();
                name = file_name(&with);
            };
            let _ = this.update_in(cx, move |v, window, cx| done(v, picked, window, cx));
        })
        .detach();
    }

    /// `QualityDialogAsync` for a JPEG or WebP file, then the save.
    fn save_quality(&mut self, id: u64, path: PathBuf, then: Then, window: &mut Window, cx: &mut Context<Self>) {
        if !asks_quality(&path) {
            return self.save_to(id, path, 90, then, window, cx);
        }
        let Some(handle) = Self::handle(window) else { return then(self, false, window, cx) };
        let quality = Rc::new(Cell::new(90));
        let for_form = quality.clone();
        dialogs::show(
            handle.into(),
            tr(s::EditorCommands_ImageOptions).to_string(),
            move |window, cx| {
                FormView::build(window, cx, move |form, window, cx| {
                    form.slider_truncating(tr(s::EditorCommands_QualityColon), 1, 100, for_form, window, cx);
                })
                .into()
            },
            380.0,
            None,
            move |ok, cx| {
                resume(handle, cx, move |v, window, cx| {
                    if ok {
                        v.save_to(id, path, quality.get() as u8, then, window, cx);
                    } else {
                        then(v, false, window, cx);
                    }
                })
            },
            cx,
        );
    }

    /// The save itself: the file written, the document now that file, not dirty, in the recent files, and the status
    /// says where; or a message saying why not.
    fn save_to(&mut self, id: u64, path: PathBuf, quality: u8, then: Then, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.doc_index(id) else { return then(self, false, window, cx) };
        let name = file_name(&path);
        match image_io::save(&self.docs[i].doc, &path, quality) {
            Ok(()) => {
                let doc = &mut self.docs[i].doc;
                doc.file_path = Some(path.clone());
                doc.title = name;
                doc.is_dirty = false;
                self.settings.add_recent_file(&path.to_string_lossy());
                self.panels_refreshed(crate::text_editing::Refresh::All);
                self.refresh_start_screen();
                self.set_status(Some(format(tr(s::EditorCommands_SavedPath), &[&path.to_string_lossy()])), cx);
                then(self, true, window, cx);
            }
            Err(e) => {
                self.show_message(format(tr(s::EditorCommands_CouldNotSaveFile), &[&name, &e.to_string()]), window, cx);
                then(self, false, window, cx);
            }
        }
    }

    /// `SaveCopyAsync`: the document to a picked file, staying as it is.
    pub(crate) fn save_copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let (id, title) = (self.docs[i].id, self.docs[i].doc.title.clone());
        let name = format!("{}.png", format(tr(s::LayerNames_Copy), &[&file_stem(&title)]));
        self.pick_save_path(Some(id), tr(s::EditorCommands_SaveACopy), name, false, window, cx, move |v, path, window, cx| {
            let (Some(path), Some(i)) = (path, v.doc_index(id)) else { return };
            match image_io::save(&v.docs[i].doc, &path, 90) {
                Ok(()) => v.set_status(Some(format(tr(s::EditorCommands_SavedCopyTo), &[&path.to_string_lossy()])), cx),
                Err(e) => v.show_message(format(tr(s::EditorCommands_CouldNotSave), &[&e.to_string()]), window, cx),
            }
        });
    }

    /// `QuickExportAsync`: the flattened document as a PNG to a picked file.
    pub(crate) fn quick_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let (id, title) = (self.docs[i].id, self.docs[i].doc.title.clone());
        let name = format!("{}.png", file_stem(&title));
        self.pick_save_path(Some(id), tr(s::EditorCommands_QuickExportAsPng), name, false, window, cx, move |v, path, window, cx| {
            let (Some(path), Some(i)) = (path, v.doc_index(id)) else { return };
            let flat = sharex_photo_editor::compositor::flatten(&v.docs[i].doc);
            v.export_bitmap(&flat, &path, 90, false, window, cx);
        });
    }

    /// Writes an exported image; the status says where, or a message why not.
    pub(crate) fn export_bitmap(&mut self, image: &sharex_photo_editor::tiny_skia::Pixmap, path: &Path, quality: u8, lossless: bool, window: &mut Window, cx: &mut Context<Self>) {
        match image_io::save_bitmap(image, path, quality, lossless) {
            Ok(()) => self.set_status(Some(format(tr(s::EditorCommands_ExportedPath), &[&path.to_string_lossy()])), cx),
            Err(e) => self.show_message(format(tr(s::EditorCommands_CouldNotExport), &[&e.to_string()]), window, cx),
        }
    }

    /// `Revert`: the document's file opened again in its place, as a history state, not dirty.
    pub(crate) fn revert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let Some(path) = self.docs[i].doc.file_path.clone() else { return };
        match image_io::open(&path) {
            Ok(reverted) => {
                let entry = &mut self.docs[i];
                entry.doc.restore_state(&reverted.capture_state());
                entry.doc.commit(tr(s::EditorCommands_Revert));
                entry.doc.is_dirty = false;
                self.after_history_change(window, cx);
            }
            Err(e) => self.show_message(format(tr(s::EditorCommands_CouldNotRevert), &[&e.to_string()]), window, cx),
        }
    }
}

impl PhotoEditorWindow {
    /// `CloseViewAsync`: a changed document (not the task's, which goes back to ShareX) asks whether to save it first;
    /// Cancel, or a save that didn't happen, keeps it open. `then` hears whether it closed.
    pub(crate) fn request_close(&mut self, index: usize, then: Then, window: &mut Window, cx: &mut Context<Self>) {
        // Nothing closes while a tool's slow work runs (the busy overlay is modal).
        if self.tools.busy {
            return then(self, false, window, cx);
        }
        self.flush_property_change();
        // A text being typed changes the document only once it is done.
        if self.active == Some(index) {
            self.end_text_editing_now(true, window, cx);
        }
        let Some(entry) = self.docs.get(index) else { return then(self, true, window, cx) };
        if !entry.doc.is_dirty || entry.task {
            self.close_view(index, window, cx);
            return then(self, true, window, cx);
        }
        let (id, name) = (entry.id, entry.doc.display_name().trim_end_matches('*').to_string());
        let Some(handle) = Self::handle(window) else { return then(self, false, window, cx) };
        self.activate(index, cx);
        dialogs::confirm(
            handle.into(),
            tr(s::PhotoEditorWindow_PhotoEditor).to_string(),
            format(tr(s::PhotoEditorWindow_SaveChangesPrompt), &[&name]),
            Some(tr(s::EditorCommands_Save).to_string()),
            Some(tr(s::PhotoEditorWindow_DontSave).to_string()),
            true,
            move |answer, cx| {
                resume(handle, cx, move |v, window, cx| match answer {
                    None => then(v, false, window, cx),
                    Some(false) => {
                        if let Some(i) = v.doc_index(id) {
                            v.close_view(i, window, cx);
                        }
                        then(v, true, window, cx)
                    }
                    Some(true) => v.save_document_id(
                        id,
                        false,
                        Box::new(move |v, saved, window, cx| {
                            if saved
                                && let Some(i) = v.doc_index(id)
                            {
                                v.close_view(i, window, cx);
                            }
                            then(v, saved, window, cx)
                        }),
                        window,
                        cx,
                    ),
                })
            },
            cx,
        );
    }

    /// `CloseAllAsync`: the documents from the first, each as [`Self::request_close`] does, stopping at one that
    /// stays open. `then` hears whether they all closed.
    pub(crate) fn close_all(&mut self, then: Then, window: &mut Window, cx: &mut Context<Self>) {
        if self.docs.is_empty() {
            return then(self, true, window, cx);
        }
        self.request_close(
            0,
            Box::new(move |v, closed, window, cx| if closed { v.close_all(then, window, cx) } else { then(v, false, window, cx) }),
            window,
            cx,
        );
    }
}

/// `Path.GetFileNameWithoutExtension` of a title.
fn file_stem(title: &str) -> String {
    Path::new(title).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| title.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jpeg_and_webp_ask_for_quality() {
        assert!(asks_quality(Path::new("a.JPG")));
        assert!(asks_quality(Path::new("a.webp")));
        assert!(!asks_quality(Path::new("a.png")));
    }

    #[test]
    fn a_name_without_an_extension_gets_the_default_type() {
        assert_eq!(with_extension(PathBuf::from("pic"), false), PathBuf::from("pic.png"));
        assert_eq!(with_extension(PathBuf::from("pic.jpg"), true), PathBuf::from("pic.jpg"));
    }

    #[test]
    fn the_save_dialog_lists_the_formats_the_editor_saves() {
        let names = |types: &[sharex_ui::save_dialog::FileType]| types.iter().map(|t| t.extensions[0].clone()).collect::<Vec<_>>();
        assert_eq!(names(&save_types(true)), ["sxpe", "png", "jpg", "webp", "bmp", "gif", "tif"]);
        assert_eq!(names(&save_types(false)), ["png", "jpg", "webp", "bmp", "gif", "tif", "sxpe"]);
        let flat = save_types(false);
        assert_eq!((flat[0].name.as_str(), flat[1].extensions.join(" ")), ("PNG", "jpg jpeg jpe jfif".to_owned()));
        assert_eq!(sharex_ui::save_dialog::initial_type(&flat, Some("shot.webp")), 2);
    }

    #[test]
    fn a_single_pixel_layer_is_not_layered() {
        let doc = PhotoDocument::new(4, 4);
        assert!(!is_layered(&doc));
    }
}
