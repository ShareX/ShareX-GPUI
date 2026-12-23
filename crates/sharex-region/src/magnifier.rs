//! The magnifier: the pixels around the pointer, enlarged with a grid, drawn at device resolution so every line
//! falls on a physical pixel (`MagnifierPixelGrid`).
//!
//! Everything but the enlarged pixels (the white ring, the content mask, the grid, the centre tint and outlines and
//! the black ring) depends only on the size, pixel count, shape, accent and scale, so it is drawn once into
//! [`Layers`]. A pointer move then only composes the new pixels between those layers in one pass straight into the
//! BGRA image GPUI uploads. Measured with `timing` (release, one Windows desktop), 500 px at 200%: 7.3 ms a move
//! drawing it all with tiny-skia and converting it, 1.0 ms composing it.

use crate::RegionOptions;
use gpui::{px, size, Pixels, RenderImage, Size};
use image::RgbaImage;
use sharex_annotate::EditorTool;
use sharex_theme::Rgba8;
use std::sync::Arc;
use tiny_skia::{Color, FillRule, Mask, Paint, PathBuilder, Pixmap, Rect, Transform};

/// Whether the magnifier and pointer info follow the pointer: with the region tool, and, as in ShareX 21, with the
/// annotation tools placed on exact pixels (Blur, Pixelate, Smart eraser). The other annotation tools hide them
/// (ShareX/ShareX#9329). The Show magnifier and Show position and size info settings still apply on top.
pub fn shown_for_tool(region_tool: bool, tool: EditorTool) -> bool {
    region_tool || matches!(tool, EditorTool::Blur | EditorTool::Pixelate | EditorTool::SmartEraser)
}

#[derive(Default)]
pub struct Magnifier {
    layers: Option<(LayerKey, Layers)>,
    cache: Option<(Key, Arc<RenderImage>, Size<Pixels>)>,
}

#[derive(Clone, Copy, PartialEq)]
struct LayerKey {
    size: u32,
    count: u32,
    square: bool,
    scale_bits: u32,
    accent: [u8; 4],
}

#[derive(Clone, PartialEq)]
struct Key {
    center: (i32, i32),
    layers: LayerKey,
    image: sharex_render::ImageKey,
}

impl Magnifier {
    /// The magnifier image for `center` (image pixels) and its logical size. The image it replaces goes to `stale`,
    /// to be dropped from the window that painted it.
    pub fn render(
        &mut self,
        image: &Arc<RgbaImage>,
        center: (i32, i32),
        options: &RegionOptions,
        accent: Rgba8,
        scale: f32,
        stale: &mut Vec<Arc<RenderImage>>,
    ) -> Option<(Arc<RenderImage>, Size<Pixels>)> {
        // The count the mouse wheel steps from (`selection`), so a zoom step always shows.
        let count = crate::selection::normalize_magnifier_pixel_count(options.magnifier_pixel_count as i32, options.magnifier_size, scale);
        let layer_key = LayerKey {
            size: options.magnifier_size,
            count,
            square: options.use_square_magnifier,
            scale_bits: scale.to_bits(),
            accent: accent.to_array(),
        };
        let key = Key { center, layers: layer_key, image: sharex_render::ImageKey::of(image) };
        if let Some((k, img, sz)) = &self.cache
            && *k == key
        {
            return Some((img.clone(), *sz));
        }
        if self.layers.as_ref().is_none_or(|(k, _)| *k != layer_key) {
            let layers = Layers::new(options.magnifier_size as f32, count, options.use_square_magnifier, accent, scale)?;
            self.layers = Some((layer_key, layers));
        }
        let layers = &self.layers.as_ref()?.1;
        let rendered = layers.compose(&cells(image, center, count));
        let logical = size(px(layers.side as f32 / scale), px(layers.side as f32 / scale));
        if let Some((_, old, _)) = self.cache.replace((key, rendered.clone(), logical)) {
            stale.push(old);
        }
        Some((rendered, logical))
    }
}

/// The `count` x `count` source pixels around `center`, clamped at the image edges, premultiplied RGBA.
fn cells(image: &RgbaImage, center: (i32, i32), count: u32) -> Vec<[u8; 4]> {
    let radius = (count / 2) as i32;
    let (w, h) = (image.width() as i32, image.height() as i32);
    let mut out = Vec::with_capacity((count * count) as usize);
    for j in 0..count as i32 {
        let y = (center.1 + j - radius).clamp(0, h - 1) as u32;
        for i in 0..count as i32 {
            let x = (center.0 + i - radius).clamp(0, w - 1) as u32;
            let p = image.get_pixel(x, y).0;
            out.push([mul(p[0], p[3]), mul(p[1], p[3]), mul(p[2], p[3]), p[3]]);
        }
    }
    out
}

/// `a * b / 255`, rounded.
#[inline]
fn mul(a: u8, b: u8) -> u8 {
    let t = a as u32 * b as u32 + 128;
    ((t + (t >> 8)) >> 8) as u8
}

fn snap(v: f32) -> i32 {
    v.round() as i32
}

fn fill_rect(pixmap: &mut Pixmap, l: i32, t: i32, r: i32, b: i32, color: Color, mask: Option<&Mask>) {
    if r <= l || b <= t {
        return;
    }
    if let Some(rect) = Rect::from_ltrb(l as f32, t as f32, r as f32, b as f32) {
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = false;
        pixmap.fill_rect(rect, &paint, Transform::identity(), mask);
    }
}

fn outline(pixmap: &mut Pixmap, l: i32, t: i32, r: i32, b: i32, color: Color, mask: Option<&Mask>) {
    if r <= l || b <= t {
        return;
    }
    fill_rect(pixmap, l, t, r, t + 1, color, mask);
    fill_rect(pixmap, l, b - 1, r, b, color, mask);
    fill_rect(pixmap, l, t + 1, l + 1, b - 1, color, mask);
    fill_rect(pixmap, r - 1, t + 1, r, b - 1, color, mask);
}

/// The parts of the magnifier that do not move with the pointer. A pixel is `over` on top of (the content at
/// `coverage`) on top of `under`, all premultiplied.
struct Layers {
    /// Width and height in device pixels.
    side: u32,
    count: u32,
    /// The cell of each device column, and of each row (the magnifier is square).
    index: Vec<u32>,
    /// The white outer ring.
    under: Pixmap,
    /// How much of each pixel the enlarged pixels cover: the content circle or square.
    coverage: Vec<u8>,
    /// The grid, centre tint and outlines (clipped to the content) and the black inner ring.
    over: Pixmap,
}

impl Layers {
    fn new(magnifier_size: f32, count: u32, square: bool, accent: Rgba8, scale: f32) -> Option<Self> {
        let outer = snap((magnifier_size + 2.0) * scale).max(3) as u32;
        let inner = snap(magnifier_size * scale);
        let offset = snap(scale);

        // White outer ring (the 1px gap around the content) and the content's coverage.
        let mut under = Pixmap::new(outer, outer)?;
        let mut white = Paint::default();
        white.set_color(Color::WHITE);
        white.anti_alias = true;
        let content = Rect::from_xywh(offset as f32, offset as f32, inner as f32, inner as f32)?;
        let inside = |i: u32| (offset..offset + inner).contains(&(i as i32));
        let mask = if square {
            under.fill_rect(Rect::from_xywh(0.0, 0.0, outer as f32, outer as f32)?, &white, Transform::identity(), None);
            None
        } else {
            let ring = PathBuilder::from_oval(Rect::from_xywh(0.0, 0.0, outer as f32, outer as f32)?)?;
            under.fill_path(&ring, &white, FillRule::Winding, Transform::identity(), None);
            let mut mask = Mask::new(outer, outer)?;
            mask.fill_path(&PathBuilder::from_oval(content)?, FillRule::Winding, true, Transform::identity());
            Some(mask)
        };
        let coverage = (0..outer * outer)
            .map(|i| {
                let (x, y) = (i % outer, i / outer);
                if !inside(x) || !inside(y) {
                    0
                } else {
                    mask.as_ref().map_or(255, |m| m.data()[i as usize])
                }
            })
            .collect();

        // The cell under each device pixel's centre, as nearest-neighbour sampling of the scaled pixels finds it.
        let cell = inner as f32 / count as f32;
        let index = (0..outer).map(|i| (((i as f32 + 0.5 - offset as f32) / cell).floor().max(0.0) as u32).min(count - 1)).collect();

        // Grid, center row/column tint and center outlines, on whole device pixels.
        let mut over = Pixmap::new(outer, outer)?;
        let (o, size_px) = (offset, inner);
        let left = o;
        let top = o;
        let right = o + size_px;
        let bottom = o + size_px;
        let ci = (count / 2) as i32;
        let at = |i: i32| snap(o as f32 + i as f32 * size_px as f32 / count as f32);
        let (center_left, center_top, center_right, center_bottom) = (at(ci), at(ci), at(ci + 1), at(ci + 1));
        let tint = Color::from_rgba8(accent.r, accent.g, accent.b, 75);
        let m = mask.as_ref();
        fill_rect(&mut over, left, center_top, center_left, center_bottom - 1, tint, m);
        fill_rect(&mut over, center_right, center_top, right, center_bottom - 1, tint, m);
        fill_rect(&mut over, center_left, top, center_right - 1, center_top, tint, m);
        fill_rect(&mut over, center_left, center_bottom, center_right - 1, bottom, tint, m);
        let grid = Color::from_rgba8(0, 0, 0, 75);
        for index in 1..count as i32 {
            let x = at(index);
            let y = at(index);
            fill_rect(&mut over, x - 1, top, x, bottom, grid, m);
            fill_rect(&mut over, left, y - 1, right, y, grid, m);
        }
        outline(&mut over, center_left - 1, center_top - 1, center_right, center_bottom, Color::BLACK, m);
        outline(&mut over, center_left, center_top, center_right - 1, center_bottom - 1, Color::WHITE, m);

        // Black inner ring: a 1px stroke inside the content bounds.
        let mut black = Paint::default();
        black.set_color(Color::BLACK);
        black.anti_alias = true;
        let stroke = tiny_skia::Stroke { width: scale.max(1.0), ..Default::default() };
        let half = stroke.width / 2.0;
        let ring_rect = Rect::from_xywh(offset as f32 + half, offset as f32 + half, inner as f32 - stroke.width, inner as f32 - stroke.width)?;
        let path = if square { PathBuilder::from_rect(ring_rect) } else { PathBuilder::from_oval(ring_rect)? };
        over.stroke_path(&path, &black, &stroke, Transform::identity(), None);

        Some(Self { side: outer, count, index, under, coverage, over })
    }

    /// The magnifier with `cells` (premultiplied, `count` x `count`) as straight BGRA, composed in bands of rows on
    /// the render thread pool.
    fn compose(&self, cells: &[[u8; 4]]) -> Arc<RenderImage> {
        let side = self.side as usize;
        let mut data = vec![0u8; side * side * 4];
        let (under, over) = (self.under.data(), self.over.data());
        let table = sharex_editor::surface::unpremultiply_table();
        sharex_render::effects::par_bands(&mut data, side * 4, side, side * side, |first, rows| {
            for (y, out) in (first..).zip(rows.chunks_exact_mut(side * 4)) {
                let row = &cells[(self.index[y] * self.count) as usize..][..self.count as usize];
                let span = y * side..(y + 1) * side;
                let bytes = span.start * 4..span.end * 4;
                let pixels = out
                    .chunks_exact_mut(4)
                    .zip(under[bytes.clone()].chunks_exact(4))
                    .zip(over[bytes].chunks_exact(4))
                    .zip(&self.coverage[span])
                    .zip(&self.index);
                for ((((d, u), o), &m), &cx) in pixels {
                    let c = row[cx as usize];
                    // Most of it: an opaque source pixel fully inside the content, with nothing drawn over it.
                    if m == 255 && c[3] == 255 && o[3] == 0 {
                        d.copy_from_slice(&[c[2], c[1], c[0], 255]);
                        continue;
                    }
                    // The content over the white ring at its coverage, then the grid and the black ring over that.
                    let keep = 255 - mul(c[3], m);
                    let mut p = [0u8; 4];
                    for k in 0..4 {
                        let below = mul(u[k], keep).saturating_add(mul(c[k], m));
                        p[k] = mul(below, 255 - o[3]).saturating_add(o[k]);
                    }
                    match p[3] {
                        0 => {}
                        255 => d.copy_from_slice(&[p[2], p[1], p[0], 255]),
                        a => {
                            let un = &table[a as usize];
                            d.copy_from_slice(&[un[p[2] as usize], un[p[1] as usize], un[p[0] as usize], a]);
                        }
                    }
                }
            }
        });
        sharex_editor::surface::bgra_image(self.side, self.side, data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_skia::{FilterQuality, PixmapPaint};

    fn bgra(image: &RenderImage) -> Vec<u8> {
        image.as_bytes(0).unwrap().to_vec()
    }

    fn gradient() -> RgbaImage {
        RgbaImage::from_fn(300, 300, |x, y| image::Rgba([x as u8, y as u8, (x ^ y) as u8, if (x + y) % 7 == 0 { 128 } else { 255 }]))
    }

    /// The same magnifier drawn with tiny-skia alone: the enlarged pixels scaled into `under` through the coverage,
    /// then `over` on top, unpremultiplied.
    fn reference(layers: &Layers, cells: &[[u8; 4]], magnifier_size: f32, scale: f32) -> Vec<u8> {
        let (inner, offset) = (snap(magnifier_size * scale), snap(scale));
        let mut source = Pixmap::new(layers.count, layers.count).unwrap();
        for (p, c) in source.pixels_mut().iter_mut().zip(cells) {
            *p = tiny_skia::PremultipliedColorU8::from_rgba(c[0], c[1], c[2], c[3]).unwrap();
        }
        let mut mask = Mask::new(layers.side, layers.side).unwrap();
        mask.data_mut().copy_from_slice(&layers.coverage);
        let mut pixmap = layers.under.clone();
        let cell = inner as f32 / layers.count as f32;
        let nearest = PixmapPaint { quality: FilterQuality::Nearest, ..Default::default() };
        pixmap.draw_pixmap(0, 0, source.as_ref(), &nearest, Transform::from_row(cell, 0.0, 0.0, cell, offset as f32, offset as f32), Some(&mask));
        pixmap.draw_pixmap(0, 0, layers.over.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        pixmap
            .pixels()
            .iter()
            .flat_map(|p| {
                let c = p.demultiply();
                [c.blue(), c.green(), c.red(), c.alpha()]
            })
            .collect()
    }

    #[test]
    fn matches_tiny_skia_compositing() {
        let image = gradient();
        for &(size, count, square, scale) in &[(150.0, 15, false, 1.0), (150.0, 15, true, 1.0), (200.0, 21, false, 1.5), (100.0, 9, true, 2.0)] {
            let layers = Layers::new(size, count, square, Rgba8::rgb(0x09AAFF), scale).unwrap();
            let cells = cells(&image, (120, 80), count);
            let ours = bgra(&layers.compose(&cells));
            let theirs = reference(&layers, &cells, size, scale);
            assert_eq!(ours.len(), theirs.len());
            let worst = ours.iter().zip(&theirs).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(worst <= 3, "size {size} square {square} scale {scale}: off by {worst}");
        }
    }

    #[test]
    fn replaced_images_go_stale() {
        let image = Arc::new(gradient());
        let options = RegionOptions::default();
        let mut magnifier = Magnifier::default();
        let mut stale = Vec::new();
        let (first, _) = magnifier.render(&image, (10, 10), &options, Rgba8::rgb(0x09AAFF), 1.0, &mut stale).unwrap();
        magnifier.render(&image, (10, 10), &options, Rgba8::rgb(0x09AAFF), 1.0, &mut stale).unwrap();
        assert!(stale.is_empty(), "the same pointer pixel reuses the image");
        magnifier.render(&image, (11, 10), &options, Rgba8::rgb(0x09AAFF), 1.0, &mut stale).unwrap();
        assert_eq!(stale.len(), 1);
        assert!(Arc::ptr_eq(&stale[0], &first));
    }

    #[test]
    #[ignore]
    fn timing() {
        let image = RgbaImage::from_fn(1000, 1000, |x, y| image::Rgba([x as u8, y as u8, (x ^ y) as u8, 255]));
        for &(size, scale) in &[(150u32, 1.0f32), (500, 1.0), (500, 2.0)] {
            for square in [false, true] {
                let layers = Layers::new(size as f32, 15, square, Rgba8::rgb(0x09AAFF), scale).unwrap();
                let n = 200;
                let t = std::time::Instant::now();
                for i in 0..n {
                    std::hint::black_box(layers.compose(&cells(&image, (300 + i, 300), 15)));
                }
                println!("size {size} scale {scale} square {square}: {:?} a move", t.elapsed() / n as u32);
            }
        }
    }

    #[test]
    fn draws_expected_size() {
        let image = RgbaImage::from_pixel(50, 50, image::Rgba([10, 20, 30, 255]));
        let layers = Layers::new(150.0, 15, false, Rgba8::rgb(0x09AAFF), 1.0).unwrap();
        assert_eq!(layers.side, 152);
        let p = bgra(&layers.compose(&cells(&image, (25, 25), 15)));
        let at = |x: usize, y: usize| &p[(y * 152 + x) * 4..][..3];
        // The center cell (content offset 1, 10px cells, index 7) has a white outline inside a black one.
        assert_eq!(at(71, 75), [255, 255, 255]);
        assert_eq!(at(70, 75), [0, 0, 0]);
        // An ordinary cell shows the source pixel (BGRA).
        assert_eq!(at(35, 35), [30, 20, 10]);
    }

    #[test]
    fn shown_for_region_tool_and_exact_pixel_tools() {
        assert!(shown_for_tool(true, EditorTool::Rectangle));
        for tool in [EditorTool::Blur, EditorTool::Pixelate, EditorTool::SmartEraser] {
            assert!(shown_for_tool(false, tool));
        }
        for tool in [EditorTool::Rectangle, EditorTool::Arrow, EditorTool::Text, EditorTool::Select, EditorTool::Highlight, EditorTool::Magnify] {
            assert!(!shown_for_tool(false, tool));
        }
    }
}
