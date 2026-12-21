//! Short texts drawn into images for the canvases' rulers and labels: GPUI can't turn text, and a vertical ruler's
//! numbers run upwards (Avalonia's `PushTransform(Matrix.CreateRotation(-Math.PI / 2))`).

use sharex_theme::Rgba8;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use gpui::RenderImage;

/// A text image: the image (straight BGRA) and its size in device pixels.
pub type TextImage = (Arc<RenderImage>, u32, u32);

type Key = (String, u32, Rgba8, bool, u32);

/// `text` in Segoe UI at `size` and `color`, turned a quarter to the left when `rotated`, at the display's `scale`;
/// cached per text, size, colour, direction and scale.
pub fn text_image(text: &str, size: f32, color: Rgba8, rotated: bool, scale: f32) -> Option<TextImage> {
    static CACHE: OnceLock<Mutex<HashMap<Key, Option<TextImage>>>> = OnceLock::new();
    let key = (text.to_string(), size.to_bits(), color, rotated, (scale * 100.0).round() as u32);
    let mut cache = CACHE.get_or_init(Default::default).lock().ok()?;
    if let Some(hit) = cache.get(&key) {
        return hit.clone();
    }
    let made = draw(text, size, color, rotated, scale);
    cache.insert(key, made.clone());
    made
}

fn draw(text: &str, size: f32, color: Rgba8, rotated: bool, scale: f32) -> Option<TextImage> {
    let spec = sharex_render::text::TextSpec { text, family: "Segoe UI", size, bold: false, italic: false };
    let mut engine = sharex_render::text::engine().lock().ok()?;
    let (w, h) = engine.measure(&spec);
    let (pw, ph) = (((w * scale).ceil() as u32).max(1), ((h * scale).ceil() as u32).max(1));
    let mut pixmap = tiny_skia::Pixmap::new(pw, ph)?;
    engine.draw(&mut pixmap, &spec, color, 0.0, 0.0, scale);
    drop(engine);
    // Straight BGRA for GPUI, turned a quarter to the left when rotated.
    let (ow, oh) = if rotated { (ph, pw) } else { (pw, ph) };
    let mut out = vec![0u8; (ow * oh * 4) as usize];
    for y in 0..ph {
        for x in 0..pw {
            let c = pixmap.pixel(x, y)?.demultiply();
            let (tx, ty) = if rotated { (y, pw - 1 - x) } else { (x, y) };
            let i = (ty as usize * ow as usize + tx as usize) * 4;
            out[i..i + 4].copy_from_slice(&[c.blue(), c.green(), c.red(), c.alpha()]);
        }
    }
    let buffer = image::RgbaImage::from_raw(ow, oh, out)?;
    Some((Arc::new(RenderImage::new([image::Frame::new(buffer)])), ow, oh))
}
