//! `PreviewSession` (#122 part 8a, `Commands/PreviewSession.cs`): a live preview of a pixel operation on the active
//! pixel layer, within the selection. The work runs off the window's thread; Cancel puts the original pixels back.

use std::sync::Arc;
use std::time::Duration;

use gpui::{Context, Window};
use sharex_photo_editor::color;
use sharex_photo_editor::geometry::RectI;
use sharex_photo_editor::layer::{LayerContent, LayerId};
use tiny_skia::Pixmap;

use crate::window::PhotoEditorWindow;

/// What a preview runs: the region's pixels in, new pixels of the same size out.
pub(crate) type Filter = Arc<dyn Fn(&Pixmap) -> Pixmap + Send + Sync>;

/// How long changes settle before the preview runs (`_debounce`).
const DEBOUNCE_MS: u64 = 120;

thread_local! {
    /// The sessions made so far: each has its own number, so a late result of an ended one finds no match.
    static SESSIONS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// A preview under way on one layer of one document.
pub(crate) struct PreviewSession {
    /// This session's number ([`SESSIONS`]).
    id: u64,
    doc: u64,
    layer: LayerId,
    /// The layer's pixels when the session began (`_backup`).
    backup: Arc<Pixmap>,
    /// The selection bounds, grown by the margin and kept on the layer, in layer pixels (`_region`).
    region: RectI,
    /// The selection bounds in layer pixels (`Target`).
    target: RectI,
    version: u64,
    debounce: u64,
    pending: Option<Filter>,
    pub(crate) preview_enabled: bool,
    finished: bool,
}

/// `Compute`: the region of `backup` through `filter`. A result of another size is drawn over the whole region.
fn compute(backup: &Pixmap, region: RectI, filter: &Filter) -> Pixmap {
    let input = sharex_photo_editor::surface::crop(backup, region);
    let output = filter(&input);
    let (w, h) = (input.width(), input.height());
    if (output.width(), output.height()) == (w, h) {
        return output;
    }
    sharex_photo_editor::transforms::resize_image_pixels(&output, w as i32, h as i32, sharex_photo_editor::ResampleMethod::NearestNeighbor)
}

/// `WriteBack`'s blend of one pixel: the filtered value weighted by the selection, its alpha the original's under a
/// transparency lock.
pub(crate) fn blend(original: u32, value: u32, weight: f32, lock_alpha: bool) -> u32 {
    let value = if lock_alpha {
        let (r, g, b, _) = color::unpack(value);
        color::pack_unpremul(r, g, b, (original >> 24) as f32 / 255.0)
    } else {
        value
    };
    if weight >= 1.0 { value } else { color::lerp_premul(original, value, weight) }
}

fn pixel(p: &Pixmap, x: i32, y: i32) -> u32 {
    let i = (y as usize * p.width() as usize + x as usize) * 4;
    color::load(&p.data()[i..i + 4])
}

impl PhotoEditorWindow {
    /// `new PreviewSession(editor, layer, margin)`: the layer made to cover the document and backed up. False, with a
    /// message, when no bitmap can hold both.
    pub(crate) fn begin_preview(&mut self, layer: LayerId, margin: i32, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(i) = self.active else { return false };
        let doc_id = self.docs[i].id;
        if !crate::doc_commands::can_cover(&self.docs[i].doc, layer) {
            self.show_message(crate::doc_commands::alloc_failed().to_string(), window, cx);
            return false;
        }
        let doc = &mut self.docs[i].doc;
        let bounds = doc.bounds();
        let selection = doc.selection_bounds();
        let Some(LayerContent::Raster(raster)) = doc.find_layer_mut(layer).map(|l| &mut l.content) else { return false };
        raster.ensure_covers(bounds);
        let backup = Arc::new(raster.surface.pixmap().clone());
        let offset = raster.offset;
        let (w, h) = (backup.width() as i32, backup.height() as i32);
        let mut target = selection;
        target.offset(-offset.x, -offset.y);
        let grown = RectI::new(target.left - margin, target.top - margin, target.right + margin, target.bottom + margin);
        let region = RectI::intersection(grown, RectI::from_xywh(0, 0, w, h));
        let id = SESSIONS.with(|n| {
            n.set(n.get() + 1);
            n.get()
        });
        self.preview_session = Some(PreviewSession { id, doc: doc_id, layer, backup, region, target, version: 0, debounce: 0, pending: None, preview_enabled: true, finished: false });
        true
    }

    /// `Preview(filter)`: run once the changes settle, or the original pixels back while the preview is off.
    pub(crate) fn preview(&mut self, filter: Filter, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.preview_session.as_mut() else { return };
        session.pending = Some(filter);
        if !session.preview_enabled {
            self.restore_preview(cx);
            return;
        }
        session.debounce += 1;
        let debounce = session.debounce;
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(DEBOUNCE_MS)).await;
            let _ = this.update_in(cx, |v, window, cx| {
                let Some(session) = v.preview_session.as_ref().filter(|s| s.debounce == debounce) else { return };
                if let Some(filter) = session.pending.clone() {
                    v.run_preview(filter, window, cx);
                }
            });
        })
        .detach();
    }

    /// `RunAsync`: the filter off the window's thread; its result shown unless a newer one came or the session ended.
    fn run_preview(&mut self, filter: Filter, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.preview_session.as_mut() else { return };
        session.version += 1;
        let (id, version, backup, region) = (session.id, session.version, session.backup.clone(), session.region);
        let task = sharex_ui::large_stack::spawn_opt("photo-editor-filter-preview", move || Some(compute(&backup, region, &filter)));
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |v, cx| {
                // This session's newest result, and the session still open.
                let current = v.preview_session.as_ref().is_some_and(|s| s.id == id && s.version == version && !s.finished);
                if let (true, Some(result)) = (current, result) {
                    v.write_back(&result);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// `WriteBack`: the filtered region blended into the layer by the selection and the transparency lock.
    fn write_back(&mut self, filtered: &Pixmap) {
        let Some(session) = self.preview_session.as_ref() else { return };
        let (backup, region, target, layer_id) = (session.backup.clone(), session.region, session.target, session.layer);
        // A result of the region's size only.
        if filtered.width() as i32 != region.width() || filtered.height() as i32 != region.height() {
            return;
        }
        let Some(entry) = self.docs.iter_mut().find(|e| e.id == session.doc) else { return };
        let doc = &mut entry.doc;
        let selection = doc.selection().cloned();
        let Some(layer) = doc.find_layer_mut(layer_id) else { return };
        let lock_alpha = layer.lock_transparency;
        let LayerContent::Raster(raster) = &mut layer.content else { return };
        let offset = raster.offset;
        let pixmap = raster.surface.make_mut();
        if pixmap.width() != backup.width() || pixmap.height() != backup.height() {
            return;
        }
        let area = RectI::intersection(target, region);
        let width = pixmap.width() as i32;
        let data = pixmap.data_mut();
        for y in area.top..area.bottom {
            for x in area.left..area.right {
                let weight = selection.as_ref().map_or(1.0, |m| m.get(x + offset.x, y + offset.y) as f32 / 255.0);
                let original = pixel(&backup, x, y);
                let value = pixel(filtered, x - region.left, y - region.top);
                let i = (y as usize * width as usize + x as usize) * 4;
                color::store(&mut data[i..i + 4], blend(original, value, weight, lock_alpha));
            }
        }
        let mut dirty = area;
        dirty.offset(offset.x, offset.y);
        doc.invalidate(Some(dirty));
    }

    /// `Restore`: the original pixels back.
    fn restore_preview(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.preview_session.as_ref() else { return };
        let (backup, region, layer_id) = (session.backup.clone(), session.region, session.layer);
        let Some(entry) = self.docs.iter_mut().find(|e| e.id == session.doc) else { return };
        let doc = &mut entry.doc;
        let Some(LayerContent::Raster(raster)) = doc.find_layer_mut(layer_id).map(|l| &mut l.content) else { return };
        let offset = raster.offset;
        if raster.surface.width() != backup.width() as i32 || raster.surface.height() != backup.height() as i32 {
            return;
        }
        // The backup's pixels, shared: writing into the old surface first copied it, only to overwrite the copy.
        raster.surface = sharex_photo_editor::surface::Surface::from_shared(backup);
        let mut dirty = region;
        dirty.offset(offset.x, offset.y);
        doc.invalidate(Some(dirty));
        cx.notify();
    }

    /// `CommitAsync`: the final result under the busy layer, then the history step. A filter that fails puts the original
    /// pixels back and is reported, with no step.
    pub(crate) fn commit_preview(&mut self, filter: Filter, history: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.preview_session.as_mut() else { return };
        session.debounce += 1;
        session.version += 1;
        let (backup, region, doc_id) = (session.backup.clone(), session.region, session.doc);
        let _ = self.begin_busy(&format!("{history}..."), window, cx);
        let task = sharex_ui::large_stack::spawn("photo-editor-filter-apply", move || compute(&backup, region, &filter));
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |v, window, cx| {
                v.end_busy(cx);
                if let Some(session) = v.preview_session.as_mut() {
                    session.finished = true;
                }
                match result {
                    Ok(result) => v.write_back(&result),
                    Err(e) => {
                        v.restore_preview(cx);
                        v.preview_session = None;
                        let text = sharex_photo_editor::string_format(sharex_l10n::tr(sharex_l10n::photo_editor::PhotoEditorWindow_OperationFailed), &[&history, &e.to_string()]);
                        return v.show_message(text, window, cx);
                    }
                }
                v.preview_session = None;
                // `Commit(historyName)`: on the document the session began on.
                if let Some(entry) = v.docs.iter_mut().find(|e| e.id == doc_id) {
                    entry.doc.commit(&history);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `Cancel`: the original pixels back and the session over.
    pub(crate) fn cancel_preview(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.preview_session.as_mut() else { return };
        session.debounce += 1;
        session.version += 1;
        session.finished = true;
        self.restore_preview(cx);
        self.preview_session = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_back_blends_by_weight_and_the_lock() {
        let (original, value) = (0xFF00_0000u32, 0xFFFF_FFFFu32);
        assert_eq!(blend(original, value, 1.0, false), value);
        assert_eq!(blend(original, value, 0.0, false), original);
        // Under a transparency lock the result keeps the original's alpha.
        let transparent = 0x0000_0000u32;
        assert_eq!(blend(transparent, value, 1.0, true) >> 24, 0);
    }
}
