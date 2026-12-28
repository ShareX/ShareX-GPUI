//! Short texts drawn into images for the canvases' rulers and labels: GPUI can't turn text, and a vertical ruler's
//! numbers run upwards (Avalonia's `PushTransform(Matrix.CreateRotation(-Math.PI / 2))`).

use sharex_theme::Rgba8;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use gpui::RenderImage;

/// A text image: the image (straight BGRA) and its size in device pixels.
pub type TextImage = (Arc<RenderImage>, u32, u32);

type Key = (String, u32, Rgba8, bool, u32);

/// How many images are kept before the cache starts again: the rulers show some dozens of numbers at once, and others as
/// the canvas moves and zooms.
const MAX_IMAGES: usize = 1024;

/// `text` in Segoe UI at `size` and `color`, turned a quarter to the left when `rotated`, at the display's `scale`;
/// cached per text, size, colour, direction and scale.
pub fn text_image(text: &str, size: f32, color: Rgba8, rotated: bool, scale: f32) -> Option<TextImage> {
    static CACHE: OnceLock<Mutex<HashMap<Key, Option<TextImage>>>> = OnceLock::new();
    let key = (text.to_string(), size.to_bits(), color, rotated, (scale * 100.0).round() as u32);
    let mut cache = CACHE.get_or_init(Default::default).lock().ok()?;
    if let Some(hit) = cache.get(&key) {
        return hit.clone();
    }
    if cache.len() >= MAX_IMAGES {
        cache.clear();
    }
    let made = draw(text, size, color, rotated, scale);
    cache.insert(key, made.clone());
    made
}

fn draw(text: &str, size: f32, color: Rgba8, rotated: bool, scale: f32) -> Option<TextImage> {
    let spec = sharex_render::text::TextSpec { text, family: "Segoe UI", size, bold: false, italic: false };
    let mut engine = sharex_render::text::engine();
    let (w, h) = engine.measure(&spec);
    let (pw, ph) = (((w * scale).ceil() as u32).max(1), ((h * scale).ceil() as u32).max(1));
    let mut pixmap = tiny_skia::Pixmap::new(pw, ph)?;
    engine.draw(&mut pixmap, &spec, color, 0.0, 0.0, scale);
    drop(engine);
    if rotated {
        // A quarter to the left.
        let mut turned = tiny_skia::Pixmap::new(ph, pw)?;
        for (i, pixel) in pixmap.pixels().iter().enumerate() {
            let (x, y) = (i % pw as usize, i / pw as usize);
            turned.pixels_mut()[(pw as usize - 1 - x) * ph as usize + y] = *pixel;
        }
        pixmap = turned;
    }
    Some((crate::thumbnails::to_image(&pixmap), pixmap.width(), pixmap.height()))
}
