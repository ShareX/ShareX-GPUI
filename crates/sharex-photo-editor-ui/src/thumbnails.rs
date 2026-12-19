//! The Layers panel's thumbnails (`BitmapHelper.LayerThumbnail`, `MaskThumbnail` and `DrawChecker` in
//! `UI/Panels/PanelBase.cs`) and the cache that keeps them between frames.
//!
//! The panel in C# draws its thumbnails again each time it refreshes (after a change is recorded), except a pixel
//! layer's or a mask's whose pixels are frozen, which it keeps. Here a thumbnail is drawn again when the history or
//! the document's state changes, and a pixel layer's or mask's is kept while it shows the pixels the current history
//! state holds (which can't change in place while the history holds them).

use gpui::RenderImage;
use sharex_photo_editor::document::PhotoDocument;
use sharex_photo_editor::geometry::{Matrix, PointI};
use sharex_photo_editor::imaging::image_ops;
use sharex_photo_editor::layer::{Layer, LayerContent, LayerId};
use sharex_photo_editor::resample::{self, ResampleMethod, Sampling};
use sharex_photo_editor::surface::{Mask, MaskData};
use sharex_photo_editor::transforms;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};
use tiny_skia::{Pixmap, Transform};

/// The size a layer thumbnail is drawn at (`LayerThumbnail(doc, layer, 34)`), shown fitted in 30.
pub const LAYER_SIZE: i32 = 34;
/// The size a mask thumbnail is drawn at (`MaskThumbnail(mask, 30)`).
pub const MASK_SIZE: i32 = 30;

/// The scale that fits `width` by `height` in `size`, and the size it gives (at least 1 each way).
pub fn fitted(width: i32, height: i32, size: i32) -> (f32, i32, i32) {
    let scale = (size as f32 / width.max(1) as f32).min(size as f32 / height.max(1) as f32);
    (scale, ((width as f32 * scale) as i32).max(1), ((height as f32 * scale) as i32).max(1))
}

/// `DrawChecker`: white with 4px squares of #CCCCCC, every other one.
pub fn draw_checker(target: &mut Pixmap) {
    let w = target.width() as usize;
    for (i, px) in target.data_mut().chunks_exact_mut(4).enumerate() {
        let (x, y) = (i % w, i / w);
        let v = if (x / 4) % 2 == (y / 4) % 2 { 0xCC } else { 0xFF };
        px.copy_from_slice(&[v, v, v, 0xFF]);
    }
}

/// `LayerThumbnail`: the layer at `size` (the document fitted) on the checkerboard. A group shows its visible
/// descendants' content, an adjustment layer a grey square with its left half white.
pub fn layer_thumbnail(doc: &PhotoDocument, layer: &Layer, size: i32) -> Pixmap {
    let (scale, w, h) = fitted(doc.width(), doc.height(), size);
    let mut out = Pixmap::new(w as u32, h as u32).expect("a thumbnail has a size");
    draw_checker(&mut out);
    match &layer.content {
        LayerContent::Group(_) => {
            for child in layer.descendants().into_iter().filter(|c| c.visible && !c.is_group() && !c.is_adjustment()) {
                render_content(doc, child, &mut out, scale);
            }
        }
        LayerContent::Adjustment(_) => {
            // `DrawRect(0, 0, w, h)` in #606060, then `DrawRect(0, 0, w / 2f, h)` in white: without antialiasing
            // Skia rounds the half edge up.
            out.data_mut().chunks_exact_mut(4).for_each(|px| px.copy_from_slice(&[0x60, 0x60, 0x60, 0xFF]));
            let half = ((w as f32 / 2.0) + 0.5).floor() as usize;
            for row in out.data_mut().chunks_exact_mut(w as usize * 4) {
                row[..half * 4].fill(0xFF);
            }
        }
        // `DrawImage` with linear sampling and linear mipmaps.
        LayerContent::Raster(raster) => {
            let matrix = Matrix::concat(&Matrix::scale(scale, scale), &Matrix::translation(raster.offset.x as f32, raster.offset.y as f32));
            resample::draw_image(&mut out, raster.surface.pixmap(), &matrix, Sampling::LinearMipmap, false);
        }
        _ => render_content(doc, layer, &mut out, scale),
    }
    out
}

/// A layer's `RenderContent` on the thumbnail, through its scale: a pixel layer drawn as `DrawBitmap` draws it (the
/// default sampling, nearest neighbour), the vector kinds through the scale. Text draws at document pixels only, so
/// it is drawn at the document's size and scaled down after.
fn render_content(doc: &PhotoDocument, layer: &Layer, out: &mut Pixmap, scale: f32) {
    let t = Transform::from_scale(scale, scale);
    match &layer.content {
        LayerContent::Raster(raster) => {
            let matrix = Matrix::concat(&Matrix::scale(scale, scale), &Matrix::translation(raster.offset.x as f32, raster.offset.y as f32));
            resample::draw_image(out, raster.surface.pixmap(), &matrix, Sampling::Nearest, false);
        }
        LayerContent::Shape(shape) => shape.render(out, t),
        LayerContent::Fill(fill) => fill.render(out, doc.width(), doc.height(), t),
        LayerContent::Frame(frame) => frame.render(out, t),
        LayerContent::SmartObject(smart) => smart.render(out, t),
        LayerContent::Text(text) => {
            if let Some(mut full) = Pixmap::new(doc.width().max(1) as u32, doc.height().max(1) as u32) {
                text.render(&mut full, 0, 0);
                resample::draw_image(out, &full, &Matrix::scale(scale, scale), Sampling::LinearMipmap, false);
            }
        }
        LayerContent::Group(_) | LayerContent::Adjustment(_) => {}
    }
}

/// `MaskThumbnail`: the mask in grey, fitted in `size` with bilinear resampling.
pub fn mask_thumbnail(mask: &Mask, size: i32) -> Pixmap {
    let (_, w, h) = fitted(mask.width(), mask.height(), size);
    transforms::resize_image_pixels(&image_ops::mask_to_gray(mask), w, h, ResampleMethod::Bilinear)
}

/// The thumbnail as the panel's `Image` (`Stretch.Uniform`) shows it in its `size` box: fitted at a uniform scale, its
/// place in the box rounded to whole pixels (layout rounding, halves to even) but not its size, drawn with linear
/// sampling and mipmaps (Avalonia's default bitmap interpolation) and antialiased edges. Measured on the reference: a
/// 34 by 21 thumbnail fills rows 6 to 24 of the box, the last one partly. Drawn here, it is shown pixel for pixel.
pub fn fit_in_box(thumb: &Pixmap, size: i32) -> Pixmap {
    let (tw, th) = (thumb.width() as f32, thumb.height() as f32);
    let scale = (size as f32 / tw).min(size as f32 / th);
    let (x, y) = (((size as f32 - tw * scale) / 2.0).round_ties_even(), ((size as f32 - th * scale) / 2.0).round_ties_even());
    let matrix = Matrix::concat(&Matrix::translation(x, y), &Matrix::scale(scale, scale));
    let mut out = Pixmap::new(size as u32, size as u32).expect("a box has a size");
    resample::draw_image(&mut out, thumb, &matrix, Sampling::LinearMipmap, true);
    out
}

/// A thumbnail as an image GPUI draws: straight BGRA.
pub fn to_image(pixmap: &Pixmap) -> Arc<RenderImage> {
    let mut out = Vec::with_capacity(pixmap.data().len());
    for p in pixmap.pixels() {
        let c = p.demultiply();
        out.extend_from_slice(&[c.blue(), c.green(), c.red(), c.alpha()]);
    }
    let buffer = image::RgbaImage::from_raw(pixmap.width(), pixmap.height(), out).expect("the buffer has the thumbnail's size");
    Arc::new(RenderImage::new([image::Frame::new(buffer)]))
}

/// What a thumbnail was drawn from: the history and the document state then, and for pixels the current history
/// state held, those pixels (and a layer's offset).
struct Cached<T> {
    revision: (u64, u64, i32, i32),
    frozen: Option<(Weak<T>, PointI)>,
    image: Arc<RenderImage>,
}

/// The thumbnails of one document's layers and masks.
#[derive(Default)]
pub struct ThumbCache {
    layers: HashMap<LayerId, Cached<Pixmap>>,
    masks: HashMap<LayerId, Cached<MaskData>>,
    /// Thumbnails replaced or no longer shown, for the window to take out of the GPU atlas.
    stale: Vec<Arc<RenderImage>>,
}

/// The layer `id` in the current history state, when there is one: borrowed, as a group's copy would be its whole tree.
fn committed(doc: &PhotoDocument, id: LayerId) -> Option<&Layer> {
    let entry = doc.history().current()?;
    entry.state().root().descendants().into_iter().find(|l| l.id() == id)
}

fn revision(doc: &PhotoDocument) -> (u64, u64, i32, i32) {
    (doc.history().revision(), doc.state_generation(), doc.width(), doc.height())
}

impl ThumbCache {
    /// The thumbnail of `layer` in `doc`.
    pub fn layer(&mut self, doc: &PhotoDocument, layer: &Layer) -> Arc<RenderImage> {
        let now = revision(doc);
        let raster = layer.as_raster();
        if let Some(c) = self.layers.get_mut(&layer.id()) {
            let same_pixels = match (&c.frozen, raster) {
                (Some((weak, offset)), Some(r)) => r.surface.is(weak) && *offset == r.offset && (c.revision.2, c.revision.3) == (now.2, now.3),
                _ => false,
            };
            // Pixels the thumbnail was drawn from that the layer no longer shows (a stroke started on a copy of them)
            // draw it again, as a panel refresh in the reference does; drawn without a frozen surface, it waits for
            // the next recorded change, as there.
            let replaced = match (&c.frozen, raster) {
                (Some((weak, offset)), Some(r)) => !r.surface.is(weak) || *offset != r.offset,
                _ => false,
            };
            if (c.revision == now && !replaced) || same_pixels {
                c.revision = now;
                return c.image.clone();
            }
        }
        let image = to_image(&fit_in_box(&layer_thumbnail(doc, layer, LAYER_SIZE), MASK_SIZE));
        // Pixels the current history state holds can't change in place: the thumbnail lasts while the layer shows them.
        let frozen = raster.filter(|r| committed(doc, layer.id()).is_some_and(|l| l.as_raster().is_some_and(|c| c.surface.ptr_eq(&r.surface)))).map(|r| (r.surface.downgrade(), r.offset));
        if let Some(old) = self.layers.insert(layer.id(), Cached { revision: now, frozen, image: image.clone() }) {
            self.stale.push(old.image);
        }
        image
    }

    /// The thumbnail of `layer`'s `mask`.
    pub fn mask(&mut self, doc: &PhotoDocument, layer: &Layer, mask: &Mask) -> Arc<RenderImage> {
        let now = revision(doc);
        if let Some(c) = self.masks.get_mut(&layer.id()) {
            let same = c.frozen.as_ref().is_some_and(|(weak, _)| mask.is(weak));
            let replaced = c.frozen.is_some() && !same;
            if (c.revision == now && !replaced) || same {
                c.revision = now;
                return c.image.clone();
            }
        }
        let image = to_image(&fit_in_box(&mask_thumbnail(mask, MASK_SIZE), MASK_SIZE));
        let frozen = committed(doc, layer.id()).and_then(|l| l.mask.as_ref()).filter(|m| m.ptr_eq(mask)).map(|_| (mask.downgrade(), PointI::default()));
        if let Some(old) = self.masks.insert(layer.id(), Cached { revision: now, frozen, image: image.clone() }) {
            self.stale.push(old.image);
        }
        image
    }

    /// Forgets the thumbnails of layers not in `shown` (deleted, or in a collapsed group) and of masks deleted.
    pub fn retain(&mut self, shown: &HashSet<LayerId>, masked: &HashSet<LayerId>) {
        let stale = &mut self.stale;
        self.layers.retain(|id, c| shown.contains(id) || {
            stale.push(c.image.clone());
            false
        });
        self.masks.retain(|id, c| masked.contains(id) || {
            stale.push(c.image.clone());
            false
        });
    }

    /// The thumbnails replaced or forgotten since the last call.
    pub fn take_stale(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.stale)
    }

    /// Every thumbnail, for the window to drop when the document closes.
    pub fn take_all(&mut self) -> Vec<Arc<RenderImage>> {
        let mut all = self.take_stale();
        all.extend(self.layers.drain().map(|(_, c)| c.image));
        all.extend(self.masks.drain().map(|(_, c)| c.image));
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_photo_editor::color::Color;
    use sharex_photo_editor::surface::Surface;

    fn rgba(p: &Pixmap, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * p.width() + x) * 4) as usize;
        p.data()[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn the_document_is_fitted_in_the_thumbnail() {
        let size = |w, h| {
            let (_, w, h) = fitted(w, h, 34);
            (w, h)
        };
        assert_eq!(size(400, 300), (34, 25));
        assert_eq!(size(100, 1000), (3, 34));
        assert_eq!(size(1, 100_000), (1, 34));
    }

    #[test]
    fn the_checkerboard_has_4px_squares() {
        let mut p = Pixmap::new(12, 8).unwrap();
        draw_checker(&mut p);
        assert_eq!(rgba(&p, 0, 0), [0xCC, 0xCC, 0xCC, 0xFF]);
        assert_eq!(rgba(&p, 4, 0), [0xFF; 4]);
        assert_eq!(rgba(&p, 0, 4), [0xFF; 4]);
        assert_eq!(rgba(&p, 5, 6), [0xCC, 0xCC, 0xCC, 0xFF]);
    }

    #[test]
    fn a_pixel_layer_and_an_adjustment_layer() {
        let mut doc = PhotoDocument::new(68, 34);
        let red = Layer::raster("Red", Surface::filled(68, 34, Color::rgb(255, 0, 0)), PointI::default());
        let thumb = layer_thumbnail(&doc, &red, LAYER_SIZE);
        assert_eq!((thumb.width(), thumb.height()), (34, 17));
        assert_eq!(rgba(&thumb, 10, 10), [255, 0, 0, 255]);
        // A transparent layer shows the checkerboard.
        let clear = Layer::raster("Clear", Surface::new(68, 34), PointI::default());
        assert_eq!(rgba(&layer_thumbnail(&doc, &clear, LAYER_SIZE), 0, 0), [0xCC, 0xCC, 0xCC, 0xFF]);
        doc.new_adjustment_layer(sharex_photo_editor::adjustment::AdjustmentKind::ALL[0], Color::BLACK, Color::WHITE);
        let adjustment = doc.active().unwrap().clone();
        let thumb = layer_thumbnail(&doc, &adjustment, LAYER_SIZE);
        assert_eq!(rgba(&thumb, 16, 5), [0xFF; 4]);
        assert_eq!(rgba(&thumb, 17, 5), [0x60, 0x60, 0x60, 0xFF]);
    }

    #[test]
    fn a_mask_in_grey() {
        let mask = Mask::new(60, 30, 128);
        let thumb = mask_thumbnail(&mask, MASK_SIZE);
        assert_eq!((thumb.width(), thumb.height()), (30, 15));
        assert_eq!(rgba(&thumb, 3, 3), [128, 128, 128, 255]);
    }

    #[test]
    fn a_committed_layer_keeps_its_thumbnail_until_its_pixels_change() {
        let mut doc = PhotoDocument::new(20, 10);
        doc.commit("Open");
        let mut cache = ThumbCache::default();
        let background = doc.active().unwrap().clone();
        let first = cache.layer(&doc, &background);
        // Another change: the background's pixels are the history's still, so the thumbnail stays.
        doc.new_layer();
        let background = doc.find_layer(background.id()).unwrap().clone();
        assert!(Arc::ptr_eq(&first, &cache.layer(&doc, &background)));
        assert!(cache.take_stale().is_empty());
        // Painted and recorded: drawn again, and the old one goes.
        let id = background.id();
        doc.find_layer_mut(id).unwrap().as_raster_mut().unwrap().surface.make_mut().fill(tiny_skia::Color::BLACK);
        doc.commit("Paint");
        let painted = doc.find_layer(id).unwrap().clone();
        let second = cache.layer(&doc, &painted);
        assert!(!Arc::ptr_eq(&first, &second));
        assert_eq!(cache.take_stale().len(), 1);
        // A stroke starts on a copy of the history's pixels: drawn again before it is recorded.
        doc.find_layer_mut(id).unwrap().as_raster_mut().unwrap().surface.make_mut().fill(tiny_skia::Color::WHITE);
        let stroked = doc.find_layer(id).unwrap().clone();
        let third = cache.layer(&doc, &stroked);
        assert!(!Arc::ptr_eq(&second, &third));
        // Drawn from pixels the history doesn't hold, it stays until the next recorded change.
        assert!(Arc::ptr_eq(&third, &cache.layer(&doc, &stroked)));
        assert_eq!(cache.take_stale().len(), 1);
        // A layer no longer shown is forgotten.
        cache.retain(&HashSet::new(), &HashSet::new());
        assert_eq!(cache.take_stale().len(), 1);
    }
}
