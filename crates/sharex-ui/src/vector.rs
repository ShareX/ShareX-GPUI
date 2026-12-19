//! Small vector drawings (picker previews) rendered from SVG markup with resvg, cached per markup and size.

use gpui::{canvas, div, px, App, Corners, IntoElement, ParentElement, RenderImage, RenderOnce, Styled, Window};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// The drawings by markup, then by size: looked up by `&str`, so a paint that finds its drawing copies nothing.
type Drawings = HashMap<String, HashMap<(u32, u32), Option<Arc<RenderImage>>>>;

/// How many markups are kept before the cache starts again: the markups are a few picker previews and glyphs.
const MAX_MARKUPS: usize = 256;

/// The drawing of `svg` at `w` x `h` pixels, from the cache or drawn now.
fn drawing(svg: &str, w: u32, h: u32) -> Option<Arc<RenderImage>> {
    let mut map = cache().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(found) = map.get(svg).and_then(|sizes| sizes.get(&(w, h))) {
        return found.clone();
    }
    if map.len() >= MAX_MARKUPS && !map.contains_key(svg) {
        map.clear();
    }
    let image = rasterize(svg, w, h);
    map.entry(svg.to_string()).or_default().insert((w, h), image.clone());
    image
}

fn cache() -> &'static Mutex<Drawings> {
    static CACHE: OnceLock<Mutex<Drawings>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn rasterize(svg: &str, w: u32, h: u32) -> Option<Arc<RenderImage>> {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w.max(1), h.max(1))?;
    let size = tree.size();
    let transform = resvg::tiny_skia::Transform::from_scale(w as f32 / size.width(), h as f32 / size.height());
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let mut data = Vec::with_capacity(pixmap.data().len());
    for p in pixmap.pixels() {
        let c = p.demultiply();
        data.extend_from_slice(&[c.blue(), c.green(), c.red(), c.alpha()]);
    }
    let buffer = image::RgbaImage::from_raw(w.max(1), h.max(1), data)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
}

/// An element drawing `svg` (whose viewBox matches `width` x `height` logical pixels).
#[derive(IntoElement)]
pub struct Vector {
    svg: String,
    width: f32,
    height: f32,
}

pub fn vector(svg: String, width: f32, height: f32) -> Vector {
    Vector { svg, width, height }
}

impl RenderOnce for Vector {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let Vector { svg, width, height } = self;
        div().w(px(width)).h(px(height)).flex_none().child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let s = window.scale_factor();
                    let w = (f32::from(bounds.size.width) * s).round() as u32;
                    let h = (f32::from(bounds.size.height) * s).round() as u32;
                    let image = drawing(&svg, w, h);
                    if let Some(image) = image {
                        let _ = window.paint_image(bounds, bounds, Corners::default(), image, 0, false);
                    }
                },
            )
            .size_full(),
        )
    }
}

/// `#RRGGBB` for SVG attributes.
pub fn svg_hex(c: sharex_theme::Rgba8) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
}
