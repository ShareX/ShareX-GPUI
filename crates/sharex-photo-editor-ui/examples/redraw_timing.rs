//! Times the canvas's redraw work outside a window: compositing the dirty area and rebuilding the display tiles it
//! touches (`DocumentView.Update` at 100%), after a brush-sized change and after a full invalidation, on a 1920 x 1080 and a
//! 4000 x 3000 document with three layers. Uploading the rebuilt tiles to the GPU happens at paint and isn't counted.
//!
//! `cargo run -p sharex-photo-editor-ui --example redraw_timing --release`

use sharex_photo_editor::geometry::RectI;
use sharex_photo_editor_ui::documents::{from_image, DocumentEntry};
use std::time::Instant;

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn main() {
    for (w, h) in [(1920u32, 1080u32), (4000, 3000)] {
        let image = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8, if (x / 50 + y / 50) % 3 == 0 { 128 } else { 255 }]));
        let mut doc = from_image(&image, "timing", None);
        // Two more layers over the image, so the compositor blends three.
        doc.init_history("Open");
        doc.new_layer();
        doc.new_layer();
        let mut entry = DocumentEntry::new(doc, 50, None);
        entry.update_display();
        entry.update_tiles();
        let bounds = entry.doc.bounds();
        let mut small = Vec::new();
        let mut full = Vec::new();
        for i in 0..15 {
            // A 40px brush dab (C# inflates the dab's area by 2px).
            let (x, y) = (100 + (i * 37) % (w as i32 - 200), 100 + (i * 53) % (h as i32 - 200));
            entry.display.mark_dirty(Some(RectI::new(x - 22, y - 22, x + 22, y + 22)), bounds);
            let t = Instant::now();
            entry.update_display();
            entry.update_tiles();
            small.push(t.elapsed().as_secs_f64() * 1000.0);
            let _ = entry.display.take_stale();
        }
        for _ in 0..5 {
            entry.display.mark_dirty(None, bounds);
            let t = Instant::now();
            entry.update_display();
            entry.update_tiles();
            full.push(t.elapsed().as_secs_f64() * 1000.0);
            let _ = entry.display.take_stale();
        }
        // The compositing part of a full redraw alone (`Compositor.Render` over the whole document).
        let mut composite = Vec::new();
        let mut target = tiny_skia::Pixmap::new(w, h).unwrap();
        for _ in 0..5 {
            let t = Instant::now();
            sharex_photo_editor::compositor::render(&entry.doc, &mut target, bounds);
            composite.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        // The view below 100% (`HighQuality`): the visible document at fit zoom in an 1100 x 780 canvas, made on the CPU.
        let zoom = ((1100.0 - 40.0) / w as f32).min((780.0 - 40.0) / h as f32);
        let (dw, dh) = ((w as f32 * zoom).round() as u32, (h as f32 * zoom).round() as u32);
        let mut first = Vec::new();
        let mut pan = Vec::new();
        for _ in 0..5 {
            // After a change: the mipmaps are built again. Then a pan: only sampled.
            entry.display.mark_dirty(Some(RectI::new(10, 10, 20, 20)), bounds);
            entry.update_display();
            let options = sharex_photo_editor_ui::display::DisplayOptions::of(&entry.doc, true);
            let t = Instant::now();
            let _ = entry.display.resampled_image(&options, [zoom, 0.0, 0.0, 0.0, zoom, 0.0, 0.0, 0.0, 1.0], (0, 0, dw, dh), sharex_photo_editor_ui::display::ViewSampling::Mipmapped);
            first.push(t.elapsed().as_secs_f64() * 1000.0);
            let t = Instant::now();
            let _ = entry.display.resampled_image(&options, [zoom, 0.0, 3.0, 0.0, zoom, 0.0, 0.0, 0.0, 1.0], (0, 0, dw, dh), sharex_photo_editor_ui::display::ViewSampling::Mipmapped);
            pan.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        println!("{w} x {h}: the view at {:.0}% ({dw} x {dh}): {:.1} ms after a change, {:.1} ms to pan (medians of 5)", zoom * 100.0, median(first), median(pan));
        println!(
            "{w} x {h}: brush dab {:.2} ms (median of 15), full redraw {:.1} ms (median of 5), of which compositing {:.1} ms",
            median(small),
            median(full),
            median(composite)
        );
    }
}
