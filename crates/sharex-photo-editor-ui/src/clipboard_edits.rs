//! Edit > Cut, Copy, Copy Merged, Paste, Paste in Place, Paste Into, Clear and Purge > Clipboard (#122 part 7d1,
//! `EditorCommands.Edit.cs`): the editor keeps its own copy (with where it came from, and the layers it was cut from
//! when they aren't pixels) beside the system clipboard's image, and pastes its own while the system still holds it.

use std::cell::RefCell;

use gpui::{Context, Window};
use sharex_l10n::{photo_editor as s, tr};
use sharex_photo_editor::geometry::{PointI, RectI};
use sharex_photo_editor::imaging::image_ops;
use sharex_photo_editor::layer::{Layer, LayerContent, LayerId};
use sharex_photo_editor::surface::{self, Surface};
use sharex_photo_editor::tiny_skia::Pixmap;
use sharex_photo_editor::{compositor, layer_ops, LayerBlendMode, PhotoDocument};

use sharex_core::clipboard_read::{is_current, own_copy_matches};

use crate::doc_commands::{can_cover, could_not_complete, editable_raster};
use crate::window::PhotoEditorWindow;

/// The editor's own clipboard (`_clipboard`, `_clipboardOrigin`, `_clipboardLayers`, `_clipboardHash`), shared by
/// its windows as C#'s statics are.
#[derive(Default)]
struct Clip {
    image: Option<Pixmap>,
    origin: PointI,
    layers: Option<Vec<Layer>>,
    /// The system clipboard's image signature right after the copy; 0 when it couldn't be read, or isn't yet.
    signature: u64,
    /// Which copy's signature is still being read off the UI thread (`0`: none); a paste waits for it.
    reading: u64,
}

thread_local! {
    static CLIP: RefCell<Clip> = RefCell::new(Clip::default());
    /// The number of the last copy, so a signature read for an earlier one is dropped.
    static COPIES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The longest a paste waits for the signature of the copy before it: the read is of our own clipboard contents, so
/// it takes milliseconds, and a stuck one must not hold the paste for good.
const SIGNATURE_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// `ClipboardSignature`'s parts: the size and the middle pixel.
pub(crate) fn signature(width: u32, height: u32, middle: [u8; 4]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (width, height, middle).hash(&mut h);
    h.finish().max(1)
}

/// The system clipboard's image (straight RGBA), if it holds one (`TryGetClipboardImage`): arboard's, else on Wayland
/// the one in a format arboard can't read. It blocks while the clipboard's owner transfers the data (a Wayland owner
/// that keeps the pipe open stalls it), so it runs only on a reader thread ([`read_system_image`]). A bitmap of no or an
/// absurd size is no image.
fn system_image() -> Option<image::RgbaImage> {
    arboard::Clipboard::new()
        .ok()
        .and_then(|mut c| c.get_image().ok())
        .and_then(|i| sharex_core::clipboard_read::rgba_from_raw(i.width, i.height, i.bytes.into_owned()))
        .or_else(sharex_core::clipboard::read_image_by_mime)
}

/// [`system_image`] on a dedicated, time-bound reader thread (`sharex_core::clipboard_read`), so it neither blocks the
/// UI thread nor holds one of GPUI's shared executor's threads; `None` on a timeout.
pub(crate) async fn read_system_image() -> Option<image::RgbaImage> {
    sharex_core::clipboard_read::read_bounded(system_image).await
}

/// Waits until the signature of copy number `copy` is read (see [`Clip::reading`]), for at most [`SIGNATURE_WAIT`];
/// it stops waiting when another copy was made, which makes `copy` stale.
async fn signature_settled(copy: u64, executor: &gpui::BackgroundExecutor) {
    let started = std::time::Instant::now();
    while CLIP.with(|c| c.borrow().reading != 0) && COPIES.get() == copy && started.elapsed() < SIGNATURE_WAIT {
        executor.timer(std::time::Duration::from_millis(10)).await;
    }
}

fn image_signature(image: &image::RgbaImage) -> u64 {
    let middle = image.get_pixel(image.width() / 2, image.height() / 2).0;
    signature(image.width(), image.height(), middle)
}

/// A straight RGBA image as a premultiplied pixmap (`ImageOps.Convert`).
pub(crate) fn to_pixmap(image: &image::RgbaImage) -> Option<Pixmap> {
    let mut pixmap = Pixmap::new(image.width(), image.height())?;
    for (dst, src) in pixmap.pixels_mut().iter_mut().zip(image.pixels()) {
        let [r, g, b, a] = src.0;
        *dst = sharex_photo_editor::tiny_skia::ColorU8::from_rgba(r, g, b, a).premultiply();
    }
    Some(pixmap)
}

/// A premultiplied pixmap as a straight RGBA image.
pub(crate) fn to_image(pixmap: &Pixmap) -> image::RgbaImage {
    let mut data = Vec::with_capacity(pixmap.data().len());
    for p in pixmap.pixels() {
        let c = p.demultiply();
        data.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    image::RgbaImage::from_raw(pixmap.width(), pixmap.height(), data).expect("the pixmap's size")
}

/// `CopyLayers`: the selected layers, bottom to top, without the background or a layer inside a selected group,
/// duplicated.
fn copy_layers(doc: &PhotoDocument) -> Vec<Layer> {
    let selected = doc.selected_layers();
    let inside_selected = |id: LayerId| {
        let mut parent = doc.parent_of(id);
        while let Some(p) = parent {
            if selected.contains(&p) {
                return true;
            }
            parent = doc.parent_of(p);
        }
        false
    };
    doc.root()
        .descendants()
        .into_iter()
        .filter(|l| selected.contains(&l.id()) && !l.is_background && !inside_selected(l.id()))
        .map(|l| l.duplicate())
        .collect()
}

/// `SKRectI.MidX`/`MidY` less half a size: where an image of `width` by `height` is centred on `target`.
pub(crate) fn centred_on(target: RectI, width: i32, height: i32) -> PointI {
    PointI::new(target.left + target.width() / 2 - width / 2, target.top + target.height() / 2 - height / 2)
}

impl PhotoEditorWindow {
    /// `CopyCore`: the selected pixels of the active layer (or of the image when merged, or of a layer that isn't
    /// pixels as drawn) into the editor's clipboard and the system's; with no selection on a layer that isn't pixels,
    /// the layers themselves too, so pasting gives editable layers. Cut then clears.
    pub(crate) fn copy_core(&mut self, merged: bool, cut: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let doc = &self.docs[i].doc;
        let active = doc.active();
        let active_is_raster = active.is_some_and(|l| l.is_raster());
        let layers = if merged || doc.selection().is_some() || doc.editing_mask || active.is_none() || active_is_raster { None } else { Some(copy_layers(doc)) };
        let bounds = doc.selection_bounds();
        let copy = if merged || !active_is_raster {
            let source = match (merged, active) {
                (false, Some(layer)) => compositor::render_layer(doc, layer, true),
                _ => compositor::flatten(doc),
            };
            match doc.selection() {
                Some(selection) => image_ops::extract_masked(&source, PointI::new(0, 0), selection, bounds),
                None => surface::crop(&source, bounds),
            }
        } else {
            let Some(LayerContent::Raster(raster)) = active.map(|l| &l.content) else { return };
            match doc.selection() {
                Some(selection) => image_ops::extract_masked(raster.surface.pixmap(), raster.offset, selection, bounds),
                None => surface::crop(raster.surface.pixmap(), RectI::from_xywh(bounds.left - raster.offset.x, bounds.top - raster.offset.y, bounds.width(), bounds.height())),
            }
        };
        // `ClipboardHelpers.CopyImage`, then the signature of what the system now holds (0 when that failed), read
        // off the UI thread: a paste waits for it.
        let copied = sharex_core::clipboard::copy_image(&to_image(&copy));
        if let Err(e) = &copied {
            log::warn!("Photo editor: copying to the clipboard failed: {e:#}");
        }
        let number = COPIES.get() + 1;
        COPIES.set(number);
        let reading = if copied.is_ok() { number } else { 0 };
        CLIP.with(|c| *c.borrow_mut() = Clip { image: Some(copy), origin: PointI::new(bounds.left, bounds.top), layers, signature: 0, reading });
        if reading != 0 {
            // Not tied to this window: the copy stands after the window closes, and so does its signature.
            cx.spawn(async move |_, _| {
                let signature = read_system_image().await.map_or(0, |image| image_signature(&image));
                CLIP.with(|c| {
                    let mut c = c.borrow_mut();
                    if c.reading == reading {
                        c.signature = signature;
                        c.reading = 0;
                    }
                });
            })
            .detach();
        }
        if cut {
            self.clear("edit.cut", window, cx);
        }
    }

    /// `Paste`: the editor's copy while the system clipboard still holds it (with its layers then), else the system's
    /// image; as a new document when none is open, as layers, into a frame, or as a new pixel layer centred on the
    /// selection or canvas (or where it was copied from, in place), masked by the selection for Paste Into.
    ///
    /// The clipboard is read on a background thread; the paste then applies on the UI thread, unless the window is gone.
    pub(crate) fn paste(&mut self, in_place: bool, into: bool, window: &mut Window, cx: &mut Context<Self>) {
        // What the paste was for: it lands only if no copy, newer paste or tab change came meanwhile.
        let copy = COPIES.get();
        self.clipboard_request += 1;
        let request = self.clipboard_request;
        let target = self.active_doc_id();
        cx.spawn_in(window, async move |this, cx| {
            // After the signature of the copy before it is read (the paste then makes its own, single, read).
            signature_settled(copy, cx.background_executor()).await;
            if COPIES.get() != copy {
                return;
            }
            let system = read_system_image().await;
            let _ = this.update_in(cx, |this, window, cx| {
                if COPIES.get() == copy && is_current(request, this.clipboard_request, &target, &this.active_doc_id()) {
                    this.paste_image(system, in_place, into, window, cx);
                }
            });
        })
        .detach();
    }

    /// [`paste`](Self::paste) once the system clipboard's image (if any) is read.
    fn paste_image(&mut self, system: Option<image::RgbaImage>, in_place: bool, into: bool, window: &mut Window, cx: &mut Context<Self>) {
        let ours = CLIP.with(|c| {
            let c = c.borrow();
            // The signature read after the copy, or (when that timed out or failed) the copy's own pixels' signature.
            let still_ours = c.image.as_ref().is_some_and(|own| {
                system.as_ref().is_none_or(|s| own_copy_matches((c.signature != 0).then_some(c.signature), || image_signature(&to_image(own)), &image_signature(s)))
            });
            // Layers only while our copy is on the system clipboard, not after something else (text) replaced it.
            still_ours.then(|| (c.image.clone(), c.origin, if system.is_some() { c.layers.clone() } else { None }))
        });
        let (image, origin, layers) = match ours {
            Some((image, origin, layers)) => (image, Some(origin), layers),
            None => (system.as_ref().and_then(to_pixmap), None, None),
        };
        let Some(image) = image else {
            return self.show_message(tr(s::EditorCommands_ClipboardHasNoImage).to_string(), window, cx);
        };
        let Some(i) = self.active else {
            return self.open_image(to_image(&image), Some(tr(s::EditorCommands_Clipboard).to_string()), window, cx);
        };
        if let Some(layers) = layers.filter(|l| !l.is_empty())
            && !into
        {
            return self.paste_layers(layers, cx);
        }
        let doc = &mut self.docs[i].doc;
        if doc.active().is_some_and(|l| matches!(l.content, LayerContent::Frame(_))) && !in_place {
            return self.place_pixmap(image, tr(s::EditorCommands_Pasted).to_string(), cx);
        }
        let position = match origin.filter(|_| in_place) {
            Some(o) => o,
            None => {
                let target = if doc.selection().is_some() { doc.selection_bounds() } else { doc.bounds() };
                centred_on(target, image.width() as i32, image.height() as i32)
            }
        };
        let name = tr(s::EditorCommands_LayerNumber).replacen("{0}", &(doc.all_layers().len() + 1).to_string(), 1);
        let mut layer = Layer::raster(name, Surface::from_pixmap(image), position);
        if into && let Some(selection) = doc.selection() {
            layer.mask = Some(selection.deep_clone());
        }
        doc.add_layer(layer, None);
        if !into {
            doc.set_selection_live(None);
        }
        doc.commit(tr(if into { s::EditorCommands_PasteInto } else { s::EditorCommands_Paste }));
        doc.invalidate(None);
        cx.notify();
    }

    /// `PasteLayers`: copies of the copied layers above the active one, in order, keeping their names and places,
    /// and selected.
    fn paste_layers(&mut self, layers: Vec<Layer>, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let doc = &mut self.docs[i].doc;
        let mut anchor = doc.active().map(|l| l.id());
        let mut pasted = Vec::new();
        for layer in &layers {
            let copy = layer.duplicate();
            let id = copy.id();
            doc.add_layer(copy, anchor);
            pasted.push(id);
            anchor = Some(id);
        }
        doc.selected_layer_ids.clear();
        doc.selected_layer_ids.extend(pasted);
        doc.set_selection_live(None);
        doc.commit(tr(s::EditorCommands_Paste));
        doc.invalidate(None);
        cx.notify();
    }

    /// `Clear` (Delete, Backspace): the selected part of the layer mask being edited; or the selected layers when
    /// the active one isn't pixels and nothing is selected; or the selected pixels erased (filled with the
    /// background colour when the layer's transparency is locked). `id` is the command running it (Clear, or Cut),
    /// which a failure names.
    pub(crate) fn clear(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let doc = &mut self.docs[i].doc;
        if doc.editing_mask && doc.active().is_some_and(|l| l.mask.is_some()) {
            let selection = doc.selection().cloned();
            let (w, h) = (doc.width(), doc.height());
            if let Some(layer) = doc.active_mut() {
                let mask = layer.writable_mask(w, h);
                let width = mask.width() as usize;
                let data = mask.data_mut();
                for (n, p) in data.iter_mut().enumerate() {
                    let (x, y) = ((n % width) as i32, (n / width) as i32);
                    let s = selection.as_ref().map_or(1.0, |m| m.get(x, y) as f32 / 255.0);
                    *p = (*p as f32 * (1.0 - s)) as u8;
                }
            }
            doc.commit(tr(s::EditorCommands_Clear));
            doc.invalidate(None);
            cx.notify();
            return;
        }
        if !doc.active().is_some_and(|l| l.is_raster()) && doc.selection().is_none() {
            return self.execute("layer.delete", window, cx);
        }
        let layer = match editable_raster(doc, tr(s::EditorCommands_ActionClear)) {
            Ok(layer) if !can_cover(doc, layer) => return self.show_message(could_not_complete(id), window, cx),
            Ok(layer) => layer,
            Err(message) => return self.show_message(message, window, cx),
        };
        if doc.find_layer(layer).is_some_and(|l| l.lock_transparency) {
            let background = sharex_photo_editor::color::from_color(self.background);
            layer_ops::composite_masked(doc, layer, |_, _| background, None, 1.0, LayerBlendMode::Normal, None);
        } else {
            layer_ops::erase_masked(doc, layer, None, 1.0);
        }
        doc.commit(tr(s::EditorCommands_Clear));
        doc.invalidate(None);
        cx.notify();
    }

    /// Purge > Clipboard: the editor's copy dropped.
    pub(crate) fn purge_clipboard(&mut self) {
        CLIP.with(|c| *c.borrow_mut() = Clip::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_images_centre_as_skia_rounds() {
        // `MidX` is left + width / 2 in whole pixels, and so is half the image.
        assert_eq!(centred_on(RectI::new(0, 0, 5, 4), 3, 3), PointI::new(1, 1));
        assert_eq!(centred_on(RectI::new(10, 20, 110, 120), 7, 8), PointI::new(57, 66));
    }

    #[test]
    fn pixmaps_round_trip_through_straight_rgba() {
        let image = image::RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 128]).unwrap();
        let pixmap = to_pixmap(&image).unwrap();
        assert_eq!(to_image(&pixmap).get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(pixmap.pixels()[1].alpha(), 128);
        assert_ne!(signature(2, 1, [1, 2, 3, 4]), signature(2, 1, [1, 2, 3, 5]));
    }
}
