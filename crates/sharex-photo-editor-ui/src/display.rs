//! `DocumentView`'s bitmaps: the flattened composite of every visible layer at document size (`Composite`), the dirty
//! area waiting to be composited (`MarkDirty`, `Update`), and what the canvas shows (`Display`, `CopyToDisplay`: the
//! channel view and the red quick mask and alpha channel tints). At one document pixel to a device pixel the canvas
//! draws the display cut into tiles, so a small change (a brush dab) re-uploads only the tiles it touches; at any other
//! zoom it draws a picture made for the view, and there are no tiles.

use gpui::RenderImage;
use sharex_photo_editor::geometry::RectI;
use sharex_photo_editor::items::ChannelView;
use sharex_photo_editor::{blend, color, compositor, LayerBlendMode, Mask, PhotoDocument};
use std::sync::Arc;
use tiny_skia::Pixmap;

/// The display's tile size in document pixels.
pub const TILE: i32 = 256;

/// One display tile: its document pixels and the GPU image of them.
pub struct Tile {
    pub rect: RectI,
    pub image: Arc<RenderImage>,
}

#[derive(Default)]
pub struct Display {
    composite: Option<Pixmap>,
    dirty: Option<RectI>,
    tiles: Vec<Tile>,
    /// The area composited since the tiles were made.
    tiles_dirty: Option<RectI>,
    /// Images replaced since the last paint, for the window to drop from the GPU atlas.
    stale: Vec<Arc<RenderImage>>,
    /// Counts the changes to what the display shows, for pictures made from it (the zoomed views).
    revision: u64,
    /// The display with its overlays when it isn't the plain composite, for the views made on the CPU, with the
    /// revision it was made at.
    overlaid: Option<(u64, Option<Pixmap>)>,
    /// The display's mipmap levels for the view below 100%, with the revision they were built at. Built once per
    /// change, so panning only samples them.
    mipmaps: Option<(u64, sharex_photo_editor::resample::Mipmaps)>,
}

/// How a view made on the CPU samples the display (Avalonia's `BitmapInterpolationMode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewSampling {
    /// `LowQuality`: Skia's linear sampling.
    Linear,
    /// `HighQuality`: Skia's linear sampling between mipmap levels.
    Mipmapped,
}

/// What `CopyToDisplay` overlays on the composite.
pub struct DisplayOptions<'a> {
    pub channel: ChannelView,
    /// The selection shown as the quick mask, and whether the quick mask is on with nothing selected.
    pub quick_mask: Option<&'a Mask>,
    pub quick_mask_empty: bool,
    /// The first visible alpha channel.
    pub visible_channel: Option<&'a Mask>,
}

impl<'a> DisplayOptions<'a> {
    /// The composite as it is: no channel view, quick mask or alpha channel drawn over it.
    pub fn is_plain(&self) -> bool {
        self.channel == ChannelView::Composite && self.quick_mask.is_none() && !self.quick_mask_empty && self.visible_channel.is_none()
    }

    /// The options for `doc`, with `show_quick_mask` as `Update(true)` passes it from the canvas.
    pub fn of(doc: &'a PhotoDocument, show_quick_mask: bool) -> Self {
        let on = show_quick_mask && doc.quick_mask;
        DisplayOptions {
            channel: doc.channel_view,
            quick_mask: if on { doc.selection() } else { None },
            quick_mask_empty: on && doc.selection().is_none(),
            visible_channel: doc.channels.iter().find(|c| c.visible).map(|c| &c.mask),
        }
    }
}

impl Display {
    /// `MarkDirty`: adds `area` (the whole document for `None`, or when the composite has another size).
    pub fn mark_dirty(&mut self, area: Option<RectI>, doc_bounds: RectI) {
        let sized = self.composite.as_ref().is_some_and(|c| c.width() as i32 == doc_bounds.width() && c.height() as i32 == doc_bounds.height());
        let rect = if sized { area.unwrap_or(doc_bounds) } else { doc_bounds };
        self.dirty = Some(match self.dirty {
            Some(existing) => RectI::union(existing, rect),
            None => rect,
        });
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty.is_some()
    }

    /// The flattened document, once it has been composited.
    pub fn composite(&self) -> Option<&Pixmap> {
        self.composite.as_ref()
    }

    /// `Update`: composites the dirty area. Returns the area it updated.
    pub fn update(&mut self, doc: &PhotoDocument) -> Option<RectI> {
        let mut dirty = self.dirty.take()?;
        let bounds = doc.bounds();
        let size_changed = self.composite.as_ref().is_none_or(|c| c.width() as i32 != bounds.width() || c.height() as i32 != bounds.height());
        if size_changed {
            self.composite = Pixmap::new(bounds.width().max(1) as u32, bounds.height().max(1) as u32);
            self.drop_tiles();
            dirty = bounds;
        }
        dirty.intersect(bounds);
        if dirty.is_empty() {
            return None;
        }
        let composite = self.composite.as_mut()?;
        compositor::render(doc, composite, dirty);
        self.revision += 1;
        self.tiles_dirty = Some(self.tiles_dirty.map_or(dirty, |d| RectI::union(d, dirty)));
        Some(dirty)
    }

    /// Makes the tiles, or those the areas composited since touch.
    pub fn update_tiles(&mut self, options: &DisplayOptions) {
        let Some(composite) = self.composite.as_ref() else { return };
        let dirty = self.tiles_dirty.take();
        if self.tiles.is_empty() {
            let rects = tile_rects(RectI::new(0, 0, composite.width() as i32, composite.height() as i32));
            let images = tile_images(composite, &rects, options);
            self.tiles = rects.into_iter().zip(images).map(|(rect, image)| Tile { rect, image }).collect();
            return;
        }
        let Some(dirty) = dirty else { return };
        let touched: Vec<usize> = (0..self.tiles.len()).filter(|&i| self.tiles[i].rect.intersects_with(dirty)).collect();
        let rects: Vec<RectI> = touched.iter().map(|&i| self.tiles[i].rect).collect();
        for (i, image) in touched.into_iter().zip(tile_images(composite, &rects, options)) {
            self.stale.push(std::mem::replace(&mut self.tiles[i].image, image));
        }
    }

    /// Lets go of the tiles, for a view that doesn't draw them.
    pub fn drop_tiles(&mut self) {
        self.stale.extend(self.tiles.drain(..).map(|t| t.image));
    }

    pub fn tiles(&self) -> &[Tile] {
        &self.tiles
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The display as Avalonia draws it below 100% (`HighQuality`) or between 100% and 200% at a scale that isn't one
    /// document pixel to one device pixel (`LowQuality`), through `doc_to_device` (document to canvas device pixels,
    /// in Skia's matrix layout), for `rect` (x, y, width, height in canvas device pixels). The core's resampler draws it
    /// as Skia does; GPUI's own sampling of separate tiles would show their seams.
    pub fn resampled_image(&mut self, options: &DisplayOptions, doc_to_device: [f32; 9], rect: (i32, i32, u32, u32), sampling: ViewSampling) -> Option<Arc<RenderImage>> {
        let (x0, y0, w, h) = rect;
        if w == 0 || h == 0 {
            return None;
        }
        if self.overlaid.as_ref().is_none_or(|(revision, _)| *revision != self.revision) {
            let composite = self.composite.as_ref()?;
            let plain = options.is_plain();
            let overlaid = (!plain).then(|| {
                let mut copy = composite.clone();
                let width = copy.width() as i32;
                for (i, px) in copy.data_mut().chunks_exact_mut(4).enumerate() {
                    let (x, y) = (i as i32 % width, i as i32 / width);
                    color::store(px, display_pixel(color::load(px), x, y, options));
                }
                copy
            });
            self.overlaid = Some((self.revision, overlaid));
        }
        let source = self.overlaid.as_ref().and_then(|(_, o)| o.as_ref()).or(self.composite.as_ref())?;
        if sampling == ViewSampling::Mipmapped && self.mipmaps.as_ref().is_none_or(|(revision, _)| *revision != self.revision) {
            self.mipmaps = Some((self.revision, sharex_photo_editor::resample::Mipmaps::build(source)));
        }
        let mipmaps = match sampling {
            ViewSampling::Mipmapped => self.mipmaps.as_ref().map(|(_, m)| m),
            ViewSampling::Linear => None,
        };
        // Each device pixel is sampled on its own, so bands of rows drawn on separate threads give the same picture.
        let threads = sharex_photo_editor::imaging::cpu_threads().clamp(1, 16) as u32;
        let band = h.div_ceil(threads).max(16);
        let mut out = vec![0u8; (w * h * 4) as usize];
        std::thread::scope(|scope| {
            for (i, chunk) in out.chunks_mut((w * band * 4) as usize).enumerate() {
                let top = i as u32 * band;
                let rows = (chunk.len() / (w as usize * 4)) as u32;
                scope.spawn(move || {
                    let Some(mut target) = Pixmap::new(w, rows) else { return };
                    let mut m = doc_to_device;
                    m[2] -= x0 as f32;
                    m[5] -= (y0 + top as i32) as f32;
                    let m = sharex_photo_editor::Matrix::new(m);
                    match mipmaps {
                        Some(mipmaps) => sharex_photo_editor::resample::draw_image_with_mipmaps(&mut target, source, mipmaps, &m, true),
                        None => sharex_photo_editor::resample::draw_image(&mut target, source, &m, sharex_photo_editor::Sampling::Linear, true),
                    }
                    for (src, dst) in target.data().chunks_exact(4).zip(chunk.chunks_exact_mut(4)) {
                        dst.copy_from_slice(&straight_bgra(color::load(src)));
                    }
                });
            }
        });
        let buffer = image::RgbaImage::from_raw(w, h, out)?;
        Some(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
    }

    /// The display as Avalonia draws it from 200% (`BitmapInterpolationMode.None`): each device pixel of `rect`
    /// (x, y, width, height in device pixels of the canvas) takes the document pixel under its centre, through
    /// `screen_to_doc` (canvas device pixels to document coordinates). GPUI's images are always sampled linearly, so this
    /// one is made at device size and drawn one to one.
    pub fn nearest_image(&self, options: &DisplayOptions, screen_to_doc: impl Fn(f64, f64) -> (f64, f64) + Sync, rect: (i32, i32, u32, u32)) -> Option<Arc<RenderImage>> {
        let composite = self.composite.as_ref()?;
        let (x0, y0, w, h) = rect;
        if w == 0 || h == 0 {
            return None;
        }
        let (cw, ch) = (composite.width() as i32, composite.height() as i32);
        let stride = composite.width() as usize * 4;
        let data = composite.data();
        let plain = options.is_plain();
        let line_len = w as usize * 4;
        let draw = |first: usize, lines: &mut [u8]| {
            for (row, line) in lines.chunks_exact_mut(line_len).enumerate() {
                let sy = (y0 + (first + row) as i32) as f64 + 0.5;
                for (col, dst) in line.chunks_exact_mut(4).enumerate() {
                    let (dx, dy) = screen_to_doc((x0 + col as i32) as f64 + 0.5, sy);
                    let (x, y) = (dx.floor() as i32, dy.floor() as i32);
                    if x < 0 || y < 0 || x >= cw || y >= ch {
                        continue;
                    }
                    let i = y as usize * stride + x as usize * 4;
                    let p = color::load(&data[i..i + 4]);
                    let p = if plain { p } else { display_pixel(p, x, y, options) };
                    dst.copy_from_slice(&straight_bgra(p));
                }
            }
        };
        // Each pixel is on its own, so bands of rows on separate threads give the same picture.
        let threads = sharex_photo_editor::imaging::cpu_threads().clamp(1, 16);
        let band = (h as usize).div_ceil(threads).max(64);
        let mut out = vec![0u8; line_len * h as usize];
        std::thread::scope(|scope| {
            for (i, lines) in out.chunks_mut(line_len * band).enumerate() {
                let draw = &draw;
                scope.spawn(move || draw(i * band, lines));
            }
        });
        let buffer = image::RgbaImage::from_raw(w, h, out)?;
        Some(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
    }

    /// The images replaced since the last call, to drop from the GPU atlas.
    pub fn take_stale(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.stale)
    }

    /// Every image, for dropping them all when the view closes.
    pub fn take_all(&mut self) -> Vec<Arc<RenderImage>> {
        let mut all = self.take_stale();
        all.extend(self.tiles.drain(..).map(|t| t.image));
        self.composite = None;
        self.overlaid = None;
        self.mipmaps = None;
        all
    }
}

/// The tiles covering `bounds`, row by row.
pub fn tile_rects(bounds: RectI) -> Vec<RectI> {
    let mut out = Vec::new();
    let mut y = bounds.top;
    while y < bounds.bottom {
        let mut x = bounds.left;
        while x < bounds.right {
            out.push(RectI::new(x, y, (x + TILE).min(bounds.right), (y + TILE).min(bounds.bottom)));
            x += TILE;
        }
        y += TILE;
    }
    out
}

/// `CopyToDisplay` for one pixel of the composite (premultiplied `0xAARRGGBB`).
pub fn display_pixel(p: u32, x: i32, y: i32, o: &DisplayOptions) -> u32 {
    let mut p = p;
    if o.channel != ChannelView::Composite {
        let (r, g, b, a) = color::unpack(p);
        let v = match o.channel {
            ChannelView::Red => r,
            ChannelView::Green => g,
            _ => b,
        } * a;
        let c = (v * 255.0) as u32;
        p = 0xFF00_0000 | (c << 16) | (c << 8) | c;
    }
    // What a mask leaves out is tinted red at 50%.
    let tint = |p: u32, coverage: f32| {
        let tint = (1.0 - coverage) * 0.5;
        if tint > 0.0 { blend::composite_pixel(p, 1.0, 0.0, 0.0, tint, LayerBlendMode::Normal, false) } else { p }
    };
    let coverage = |mask: &Mask| mask.get(x, y) as f32 / 255.0;
    if o.quick_mask.is_some() || o.quick_mask_empty {
        p = tint(p, o.quick_mask.map_or(1.0, coverage));
    }
    if let Some(channel) = o.visible_channel {
        p = tint(p, coverage(channel));
    }
    p
}

/// A premultiplied `0xAARRGGBB` pixel as the straight BGRA bytes GPUI takes.
fn straight_bgra(p: u32) -> [u8; 4] {
    let a = (p >> 24) as u8;
    let (r, g, b) = ((p >> 16) as u8, (p >> 8) as u8, p as u8);
    let (r, g, b) = match a {
        0 => (0, 0, 0),
        255 => (r, g, b),
        _ => {
            let un = |c: u8| ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8;
            (un(r), un(g), un(b))
        }
    };
    [b, g, r, a]
}

/// [`tile_image`] for each of `rects`, in order. A full redraw makes hundreds of tiles, each on its own, so they are
/// spread over the CPU's threads; a brush dab's one or two stay on this thread.
fn tile_images(composite: &Pixmap, rects: &[RectI], o: &DisplayOptions) -> Vec<Arc<RenderImage>> {
    let threads = sharex_photo_editor::imaging::cpu_threads().min(rects.len());
    if threads <= 1 || rects.len() < 4 {
        return rects.iter().map(|&r| tile_image(composite, r, o)).collect();
    }
    let per = rects.len().div_ceil(threads);
    std::thread::scope(|scope| {
        let parts: Vec<_> = rects.chunks(per).map(|part| scope.spawn(move || part.iter().map(|&r| tile_image(composite, r, o)).collect::<Vec<_>>())).collect();
        parts.into_iter().flat_map(|p| p.join().expect("a tile thread panicked")).collect()
    })
}

/// One tile of the display as a GPU image: GPUI takes straight BGRA, so the premultiplied pixels are divided back.
fn tile_image(composite: &Pixmap, rect: RectI, o: &DisplayOptions) -> Arc<RenderImage> {
    let (w, h) = (rect.width() as u32, rect.height() as u32);
    let stride = composite.width() as usize * 4;
    let data = composite.data();
    let plain = o.is_plain();
    let mut out = vec![0u8; (w * h * 4) as usize];
    for (row, line) in out.chunks_exact_mut(w as usize * 4).enumerate() {
        let y = rect.top + row as i32;
        let start = y as usize * stride + rect.left as usize * 4;
        for (col, (src, dst)) in data[start..start + w as usize * 4].chunks_exact(4).zip(line.chunks_exact_mut(4)).enumerate() {
            let p = if plain { color::load(src) } else { display_pixel(color::load(src), rect.left + col as i32, y, o) };
            dst.copy_from_slice(&straight_bgra(p));
        }
    }
    let buffer = image::RgbaImage::from_raw(w, h, out).expect("the tile buffer has the tile's size");
    Arc::new(RenderImage::new([image::Frame::new(buffer)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_cover_the_document_without_overlap() {
        let rects = tile_rects(RectI::new(0, 0, 600, 300));
        assert_eq!(rects.len(), 6);
        assert_eq!(rects[0], RectI::new(0, 0, 256, 256));
        assert_eq!(rects[2], RectI::new(512, 0, 600, 256));
        assert_eq!(rects[5], RectI::new(512, 256, 600, 300));
        let area: i64 = rects.iter().map(|r| r.width() as i64 * r.height() as i64).sum();
        assert_eq!(area, 600 * 300);
    }

    #[test]
    fn dirty_areas_join_and_a_new_size_redraws_everything() {
        let mut d = Display::default();
        let bounds = RectI::new(0, 0, 100, 100);
        d.mark_dirty(Some(RectI::new(10, 10, 20, 20)), bounds);
        // No composite yet: the whole document.
        assert_eq!(d.dirty, Some(bounds));
        d.composite = Pixmap::new(100, 100);
        d.dirty = None;
        d.mark_dirty(Some(RectI::new(10, 10, 20, 20)), bounds);
        d.mark_dirty(Some(RectI::new(50, 5, 60, 15)), bounds);
        assert_eq!(d.dirty, Some(RectI::new(10, 5, 60, 20)));
        d.mark_dirty(Some(RectI::new(0, 0, 1, 1)), RectI::new(0, 0, 200, 100));
        assert_eq!(d.dirty, Some(RectI::new(0, 0, 200, 100)));
    }

    #[test]
    fn only_the_touched_tiles_are_rebuilt() {
        let mut doc = PhotoDocument::new(600, 300);
        doc.init_history("Open");
        let mut d = Display::default();
        d.mark_dirty(None, doc.bounds());
        let options = DisplayOptions::of(&doc, true);
        d.update(&doc);
        assert!(d.tiles().is_empty());
        d.update_tiles(&options);
        assert_eq!(d.tiles().len(), 6);
        assert!(d.take_stale().is_empty());
        let before: Vec<_> = d.tiles().iter().map(|t| Arc::as_ptr(&t.image)).collect();
        d.mark_dirty(Some(RectI::new(250, 10, 251, 20)), doc.bounds());
        d.update(&doc);
        d.mark_dirty(Some(RectI::new(259, 10, 260, 20)), doc.bounds());
        assert_eq!(d.update(&doc), Some(RectI::new(259, 10, 260, 20)));
        d.update_tiles(&options);
        let after: Vec<_> = d.tiles().iter().map(|t| Arc::as_ptr(&t.image)).collect();
        let changed: Vec<usize> = (0..6).filter(|&i| before[i] != after[i]).collect();
        assert_eq!(changed, vec![0, 1]);
        assert_eq!(d.take_stale().len(), 2);
        d.drop_tiles();
        assert!(d.tiles().is_empty());
        assert_eq!(d.take_stale().len(), 6);
    }

    #[test]
    fn nearest_picture_takes_the_pixel_under_each_centre() {
        let mut doc = PhotoDocument::new(4, 4);
        doc.init_history("Open");
        let mut d = Display::default();
        d.mark_dirty(None, doc.bounds());
        let options = DisplayOptions::of(&doc, true);
        d.update(&doc);
        let before = d.revision();
        // 3x zoom, document at the canvas origin: device pixels 0..2 show document pixel 0.
        let image = d.nearest_image(&options, |x, y| (x / 3.0, y / 3.0), (0, 0, 12, 12)).unwrap();
        assert_eq!(image.size(0).width.0, 12);
        d.mark_dirty(Some(RectI::new(0, 0, 1, 1)), doc.bounds());
        d.update(&doc);
        assert_eq!(d.revision(), before + 1);
        // Outside the document stays transparent; nothing to draw for an empty rectangle.
        assert!(d.nearest_image(&options, |x, y| (x - 100.0, y), (0, 0, 0, 5)).is_none());
    }

    #[test]
    fn the_downscaled_view_is_skias_mipmapped_draw() {
        let (w, h) = (97u32, 61u32);
        let image = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x * 7 % 256) as u8, (y * 11 % 256) as u8, ((x ^ y) % 256) as u8, if (x + y) % 5 == 0 { 100 } else { 255 }]));
        let doc = crate::documents::from_image(&image, "t", None);
        let mut d = Display::default();
        d.mark_dirty(None, doc.bounds());
        let options = DisplayOptions::of(&doc, true);
        d.update(&doc);
        let m = [0.37, 0.0, 1.25, 0.0, 0.37, 0.5, 0.0, 0.0, 1.0];
        let rect = (0, 0, 37, 24);
        let banded = d.resampled_image(&options, m, rect, ViewSampling::Mipmapped).unwrap();
        let mut direct = Pixmap::new(37, 24).unwrap();
        sharex_photo_editor::resample::draw_image(&mut direct, d.composite().unwrap(), &sharex_photo_editor::Matrix::new(m), sharex_photo_editor::Sampling::LinearMipmap, true);
        let expected: Vec<u8> = direct.data().chunks_exact(4).flat_map(|p| straight_bgra(color::load(p))).collect();
        assert_eq!(banded.as_bytes(0).unwrap(), expected.as_slice());
    }

    #[test]
    fn channel_view_and_tints() {
        let none = DisplayOptions { channel: ChannelView::Composite, quick_mask: None, quick_mask_empty: false, visible_channel: None };
        assert_eq!(display_pixel(0x8040_2010, 0, 0, &none), 0x8040_2010);
        // The red channel of half-transparent pure red: straight red 1.0 times alpha 128/255, 128 grey, opaque.
        let red = DisplayOptions { channel: ChannelView::Red, ..none };
        assert_eq!(display_pixel(0x8080_0000, 0, 0, &red), 0xFF80_8080);
        // Quick mask on with nothing selected: coverage 1 everywhere, so nothing is tinted (as in C#).
        let empty = DisplayOptions { quick_mask_empty: true, ..none };
        assert_eq!(display_pixel(0xFF00_0000, 0, 0, &empty), 0xFF00_0000);
        // An unselected pixel under the quick mask is tinted red at 50%.
        let mask = Mask::new(4, 4, 0);
        let masked = DisplayOptions { quick_mask: Some(&mask), ..none };
        let tinted = display_pixel(0xFF00_0000, 1, 1, &masked);
        assert_eq!(tinted >> 24, 0xFF);
        assert!((0x7F..=0x80).contains(&((tinted >> 16) & 0xFF)), "{tinted:08X}");
    }
}
