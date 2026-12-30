//! The window's open documents (`PhotoEditorWindow.Documents.cs` with `EditorCommands.OpenFile` and `OpenBitmap`):
//! each document with its view and display, opening, activating and closing them, the task document's result and the
//! tabs' text.

use crate::display::{Display, DisplayOptions};
use crate::options_bar::format_number;
use crate::view::ViewState;
use sharex_l10n::{photo_editor as s, tr};
use sharex_photo_editor::geometry::RectI;
use sharex_photo_editor::{image_io, Invalidation, PhotoDocument};
use std::path::Path;

/// An open document with its view (`DocumentView`).
pub struct DocumentEntry {
    /// Unique for the life of the process, so nothing made for a closed document is shown for a new one.
    pub id: u64,
    pub doc: PhotoDocument,
    pub view: ViewState,
    pub display: Display,
    /// The document an after capture task opened (`TaskDocument`): closing it hands its flattened image back, with no
    /// save prompt.
    pub task: bool,
    /// The marching ants' dash phase (`DocumentView.AntsPhase`), stepped every 150ms while they show.
    pub ants_phase: u8,
    /// The Layers panel's thumbnails of this document.
    pub thumbs: crate::thumbnails::ThumbCache,
    /// The Channels and Navigator panels' pictures of this document.
    pub panel_thumbs: crate::side_panels::PanelThumbs,
}

impl DocumentEntry {
    /// Takes every image drawn for the document out of the GPU atlas: it closes.
    pub(crate) fn drop_images(&mut self, window: &mut gpui::Window) {
        for image in self.display.take_all().into_iter().chain(self.thumbs.take_all()).chain(self.panel_thumbs.take_all()) {
            let _ = window.drop_image(image);
        }
    }

    /// `OpenDocument`: the history's limit from the settings and its first state, not dirty.
    pub fn new(mut doc: PhotoDocument, history_states: i32, history_name: Option<&str>) -> Self {
        doc.history_mut().max_states = history_states.clamp(5, 1000) as usize;
        doc.init_history(history_name.unwrap_or(tr(s::EditorCommands_Open)));
        doc.is_dirty = false;
        let view = ViewState::new(doc.width(), doc.height());
        let mut display = Display::default();
        display.mark_dirty(None, doc.bounds());
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        DocumentEntry { id, doc, view, display, task: false, ants_phase: 0, thumbs: Default::default(), panel_thumbs: Default::default() }
    }

    /// Takes the document's pending changes into the display (`Document.Invalidated` → `MarkDirty`, inflated by 2px as
    /// `InvalidateCanvas` does for an area). Returns whether anything changed.
    pub fn take_changes(&mut self) -> bool {
        let changes = self.doc.take_changes();
        let bounds = self.doc.bounds();
        // A document that changed size (a crop or canvas resize) shows at its new size.
        self.view.doc_width = bounds.width() as f64;
        self.view.doc_height = bounds.height() as f64;
        match changes.pixels {
            Some(Invalidation::All) => self.display.mark_dirty(None, bounds),
            Some(Invalidation::Area(mut r)) => {
                r.inflate(2, 2);
                self.display.mark_dirty(Some(r), bounds)
            }
            None => {}
        }
        changes.structure || changes.pixels.is_some()
    }

    /// Marks the whole document as changed on screen (`InvalidateCanvas`).
    pub fn redraw(&mut self) {
        self.display.mark_dirty(None, self.doc.bounds());
    }

    /// `Update(true)`: composites what is dirty.
    pub fn update_display(&mut self) -> Option<RectI> {
        self.display.update(&self.doc)
    }

    /// The display's tiles, for a view that draws them ([`Display::update_tiles`]).
    pub fn update_tiles(&mut self) {
        self.display.update_tiles(&DisplayOptions::of(&self.doc, true));
    }

    /// The flattened document (`Compositor.Flatten`) as a straight RGBA image, for the task's result.
    pub fn flattened(&self) -> image::RgbaImage {
        crate::clipboard_edits::to_image(&sharex_photo_editor::compositor::flatten(&self.doc))
    }
}

/// `RefreshTabs`: `name @ zoom% (layer, mode)` with ` *` when there are unsaved changes.
pub fn tab_text(doc: &PhotoDocument, zoom: f64) -> String {
    tab_text_for(doc, zoom, doc.active_layer, doc.editing_mask)
}

/// [`tab_text`] with `active` as the active layer and `editing_mask` as whether its mask is edited: what the tab
/// showed when it was last refreshed, while a new type layer is edited ([`crate::text_editing::PanelFreeze`]).
pub(crate) fn tab_text_for(doc: &PhotoDocument, zoom: f64, active: Option<sharex_photo_editor::LayerId>, editing_mask: bool) -> String {
    let name = doc.display_name();
    let name = name.trim_end_matches('*');
    let active = active.and_then(|id| doc.find_layer(id));
    let layer = active.map_or_else(|| tr(s::LayerNames_Background).to_string(), |l| l.name.clone());
    let mode = if editing_mask && active.is_some_and(|l| l.mask.is_some()) {
        tr(s::PhotoEditorWindow_ModeLayerMask)
    } else if doc.quick_mask {
        tr(s::PhotoEditorWindow_ModeQuickMask)
    } else {
        "RGB/8"
    };
    format!("{name} @ {}% ({layer}, {mode}){}", format_zoom(zoom * 100.0, 1), if doc.is_dirty { " *" } else { "" })
}

/// A percentage as .NET's `0`, `0.#` or `0.##` formats it: at most `decimals` decimals, no trailing zeros, halves
/// rounded away from zero (the 6.25% zoom step is 6.3%).
pub fn format_zoom(percent: f64, decimals: usize) -> String {
    format_number(percent, ["0", "0.#", "0.##"][decimals.min(2)])
}

/// `RefreshStatus`'s document info: size, resolution and the memory its raster layers take, and the view rotation.
pub fn document_info(doc: &PhotoDocument, rotation: f64) -> String {
    let bytes: f64 = doc.all_layers().iter().filter_map(|l| l.as_raster()).map(|r| r.surface.width() as f64 * r.surface.height() as f64 * 4.0).sum();
    let megabytes = bytes / 1024.0 / 1024.0;
    let info = tr(s::PhotoEditorWindow_DocumentInfo)
        .replace("{0}", &doc.width().to_string())
        .replace("{1}", &doc.height().to_string())
        .replace("{2:0}", &format_number(doc.resolution as f64, "0"))
        .replace("{3:0.0}", &format_number(megabytes, "0.0"));
    if rotation != 0.0 { format!("{info}   {}", tr(s::PhotoEditorWindow_ViewRotation).replace("{0:0}", &format_number(rotation, "0"))) } else { info }
}

/// `UpdateStatusForPointer`: `X: 12  Y: 34`.
pub fn cursor_info((x, y): (f64, f64)) -> String {
    format!("X: {}  Y: {}", format_zoom(x, 0), format_zoom(y, 0))
}

/// `UpdateTitle`'s window title.
pub fn window_title(doc: Option<&PhotoDocument>) -> String {
    match doc {
        Some(doc) => tr(s::PhotoEditorWindow_DocumentWindowTitle).replace("{0}", &doc.display_name()),
        None => tr(s::PhotoEditorWindow_WindowTitle).to_string(),
    }
}

/// `OpenFile`'s first step: a file that is already open is activated instead.
pub fn find_open(entries: &[DocumentEntry], path: &Path) -> Option<usize> {
    let same = |p: &Path| sharex_core::settings::photo_editor::same_file_name(&p.to_string_lossy(), &path.to_string_lossy());
    entries.iter().position(|e| e.doc.file_path.as_deref().is_some_and(same))
}

/// `OpenFile`'s open: the document, or the message to show (`ImageIO_CouldNotOpenReason` for an unexpected failure).
pub fn open_path(path: &Path) -> Result<PhotoDocument, String> {
    image_io::open(path).map_err(|e| e.to_string())
}

/// `OpenBitmap`: an in-memory image as a one-layer document with `title`; `file_path` is kept unless it is a project.
pub fn from_image(image: &image::RgbaImage, title: &str, file_path: Option<&Path>) -> PhotoDocument {
    let pixmap = crate::clipboard_edits::to_pixmap(image).unwrap_or_else(|| tiny_skia::Pixmap::new(1, 1).expect("a pixel"));
    let mut doc = image_io::from_bitmap(pixmap, Some(title));
    doc.file_path = file_path.filter(|p| !image_io::is_project(p)).map(Path::to_path_buf);
    doc
}

/// The view to activate after closing the one at `index` (`_views[Math.Clamp(index, 0, _views.Count - 1)]`), with
/// `count` views left.
pub fn next_after_close(index: usize, count: usize) -> Option<usize> {
    (count > 0).then(|| index.min(count - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_formats_like_dotnet() {
        assert_eq!(format_zoom(100.0, 1), "100");
        assert_eq!(format_zoom(66.67, 1), "66.7");
        assert_eq!(format_zoom(8.33, 2), "8.33");
        assert_eq!(format_zoom(25.0, 2), "25");
        assert_eq!(format_zoom(12.5, 1), "12.5");
        assert_eq!(format_zoom(6.25, 1), "6.3");
        assert_eq!(format_zoom(6.25, 2), "6.25");
        assert_eq!(format_zoom(2.5, 0), "3");
    }

    #[test]
    fn tabs_name_the_document_zoom_layer_and_mode() {
        let image = image::RgbaImage::from_pixel(10, 10, image::Rgba([1, 2, 3, 255]));
        let mut e = DocumentEntry::new(from_image(&image, "Screenshot", None), 50, None);
        let text = tab_text(&e.doc, 0.5);
        assert!(text.starts_with("Screenshot @ 50% ("), "{text}");
        assert!(text.ends_with(", RGB/8)"), "{text}");
        e.doc.is_dirty = true;
        assert!(tab_text(&e.doc, 1.0).ends_with(" *"));
        e.doc.quick_mask = true;
        assert!(tab_text(&e.doc, 1.0).contains(tr(s::PhotoEditorWindow_ModeQuickMask)));
    }

    #[test]
    fn opening_sets_the_history_and_marks_everything_dirty() {
        let image = image::RgbaImage::from_pixel(300, 20, image::Rgba([0, 0, 0, 255]));
        let mut e = DocumentEntry::new(from_image(&image, "x", Some(Path::new("C:/a.sxpe"))), 2000, None);
        assert_eq!(e.doc.history().max_states, 1000);
        assert!(!e.doc.is_dirty);
        assert_eq!(e.doc.file_path, None);
        assert!(e.display.is_dirty());
        assert_eq!(e.update_display(), Some(RectI::new(0, 0, 300, 20)));
        e.update_tiles();
        assert_eq!(e.display.tiles().len(), 2);
        let flat = e.flattened();
        assert_eq!(flat.get_pixel(299, 19).0, [0, 0, 0, 255]);
    }

    #[test]
    fn status_texts() {
        let image = image::RgbaImage::new(1024, 512);
        let doc = from_image(&image, "x", None);
        let info = document_info(&doc, 0.0);
        assert!(info.starts_with("1024 × 512 px (72 ppi)") && info.ends_with("Doc: 2.0M"), "{info}");
        assert!(document_info(&doc, 90.0).ends_with("View: 90°"));
        assert_eq!(cursor_info((12.4, -3.6)), "X: 12  Y: -4");
    }

    #[test]
    fn closing_activates_the_neighbour() {
        assert_eq!(next_after_close(2, 2), Some(1));
        assert_eq!(next_after_close(0, 2), Some(0));
        assert_eq!(next_after_close(0, 0), None);
    }

    #[test]
    fn titles() {
        assert_eq!(window_title(None), tr(s::PhotoEditorWindow_WindowTitle));
        let image = image::RgbaImage::new(2, 2);
        let doc = from_image(&image, "Shot", Some(Path::new("C:/x/Shot.png")));
        assert_eq!(window_title(Some(&doc)), tr(s::PhotoEditorWindow_DocumentWindowTitle).replace("{0}", "Shot.png"));
    }
}
