//! `CanvasView.Render` and `RulerControl.Render` as GPUI elements: the pasteboard, the document's shadow, the
//! transparency checker, the display tiles, the pixel grid, the grid and the guides; and the rulers with their ticks,
//! numbers and the pointer marker, with the selection edges and the overlays of the document and the tools.

use crate::ruler;
use crate::view::ViewState;
use gpui::{canvas, fill, point, px, size, Bounds, ContentMask, Corners, Hsla, IntoElement, Pixels, RenderImage, Styled, Window};
use sharex_photo_editor::geometry::RectI;
use sharex_photo_editor::items::Guide;
use sharex_theme::Rgba8;
use sharex_ui::hairline::line;
use sharex_ui::hsla;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

/// The canvas's background (`Color.FromRgb(0x28, 0x28, 0x28)`).
pub const PASTEBOARD: Rgba8 = Rgba8::rgb(0x282828);
/// The document's shadow: black at 90/255, 3px around it.
const SHADOW: Rgba8 = Rgba8 { r: 0, g: 0, b: 0, a: 90 };
const CHECKER_LIGHT: Rgba8 = Rgba8::rgb(0xFFFFFF);
const CHECKER_DARK: Rgba8 = Rgba8::rgb(0xCCCCCC);
/// The rulers' background, ticks and numbers.
const RULER_BACKGROUND: Rgba8 = Rgba8::rgb(0x303030);
const RULER_TICK: Rgba8 = Rgba8::rgb(0x909090);
const RULER_TEXT: Rgba8 = Rgba8::rgb(0xD3D3D3);

/// Where the canvas was last laid out, in window coordinates, and the window's scale: the view zooms and pans
/// against it, and pointer positions are taken relative to it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CanvasGeometry {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub scale: f32,
}

/// What one frame of the canvas draws, taken from the window's state in `render`.
#[derive(Clone)]
pub struct CanvasFrame {
    pub view: ViewState,
    pub tiles: Vec<(RectI, Arc<RenderImage>)>,
    pub checker_size: i32,
    pub show_pixel_grid: bool,
    pub show_grid: bool,
    pub grid_spacing: f32,
    pub grid_subdivisions: i32,
    pub show_guides: bool,
    pub guides: Vec<Guide>,
    pub guide_color: Rgba8,
    /// The guide being dragged out of a ruler (`PendingGuide`), drawn over everything whether or not the guides show.
    pub pending_guide: Option<Guide>,
    /// From 200%: the nearest-neighbour picture of the visible document and where it goes (x, y, width, height in
    /// logical pixels from the canvas's top left), drawn instead of the tiles.
    pub zoomed: Option<((f32, f32, f32, f32), Arc<RenderImage>)>,
    /// The selection's edges to draw (`DrawSelection`), in document pixel corners, when Show Selection Edges is on, a
    /// selection is made and Quick Mask is off.
    pub selection: Option<SelectionEdges>,
    /// The document's artboards, slices, frames, notes, counts, samplers and active path.
    pub items: crate::doc_items::DocItems,
    /// The active tool's overlay (`Tools.Active.DrawOverlay`), and the accent its accent pens use.
    pub overlay: Vec<sharex_photo_editor::tools::OverlayItem>,
    pub accent: Rgba8,
}

/// The marching ants: the traced outline, its bounds, the dash phase (`AntsPhase`, still past
/// [`MAX_ANIMATED_SEGMENTS`]), and the window's cache of the drawn overlay.
#[derive(Clone)]
pub struct SelectionEdges {
    pub segments: Arc<Vec<(sharex_photo_editor::geometry::Point, sharex_photo_editor::geometry::Point)>>,
    /// The edges' bounds in document pixels (left, top, right, bottom).
    pub bounds: (f32, f32, f32, f32),
    pub phase: u8,
    pub cache: Rc<std::cell::RefCell<AntsCache>>,
    /// Unique for every outline traced, for the overlay's cache (an address could be reused).
    pub id: u64,
}

impl SelectionEdges {
    /// The traced edges and their bounds, drawn through `cache`.
    pub fn new(segments: Vec<(sharex_photo_editor::geometry::Point, sharex_photo_editor::geometry::Point)>, cache: Rc<std::cell::RefCell<AntsCache>>) -> Self {
        let bounds = segments.iter().flat_map(|(a, b)| [*a, *b]).fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |(l, t, r, b), p| (l.min(p.x), t.min(p.y), r.max(p.x), b.max(p.y)));
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        SelectionEdges { segments: Arc::new(segments), bounds, phase: 0, cache, id }
    }

    /// Whether any of the outline's ink lands on a canvas `width` x `height` (logical) at `scale` seen through `view`,
    /// by the same test the drawing uses: the timer redraws only then.
    pub fn crosses(&self, view: &ViewState, width: f64, height: f64, scale: f32) -> bool {
        let (l, t, r, b) = self.bounds;
        let (x, y, w, h) = view.doc_to_screen().transform_rect((l as f64, t as f64, (r - l) as f64, (b - t) as f64));
        if self.segments.is_empty() || x > width + 1.0 || y > height + 1.0 || x + w < -1.0 || y + h < -1.0 {
            return false;
        }
        if view.rotation != 0.0 {
            return true;
        }
        let (dw, dh) = ((width as f32 * scale).ceil(), (height as f32 * scale).ceil());
        !strokes(self, view, dw, dh, scale, false).0.is_empty()
    }
}

/// The ants overlay last drawn, as tiles, and what it was drawn for; the tiles it replaced wait in `stale` for the
/// window to take out of the GPU atlas.
#[derive(Default)]
pub struct AntsCache {
    key: Option<[u64; 9]>,
    tiles: Vec<(u32, u32, u32, u32, Arc<RenderImage>)>,
    pub stale: Vec<Arc<RenderImage>>,
}

impl AntsCache {
    /// Forgets the overlay (no selection drawn any more).
    pub fn clear(&mut self) {
        self.key = None;
        let tiles = std::mem::take(&mut self.tiles);
        self.stale.extend(tiles.into_iter().map(|t| t.4));
    }
}

/// `MaxAnimatedSegments`: a selection with more edges than this is drawn without dashes and doesn't animate.
pub const MAX_ANIMATED_SEGMENTS: usize = 5000;

/// The side of an ants tile in device pixels: the overlay is only made where the outline is, and no tile comes near a
/// GPU's texture limit.
const ANTS_TILE: u32 = 128;

/// One stroke of the outline in device pixels: along which axis, the line across, where it starts and ends, and the
/// pen's width.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Ink {
    vertical: bool,
    across: f32,
    from: f32,
    to: f32,
    width: f32,
}

impl Ink {
    /// The device rectangle it covers (left, top, right, bottom).
    fn rect(&self) -> (f32, f32, f32, f32) {
        let (a, b) = (self.across - self.width / 2.0, self.across + self.width / 2.0);
        if self.vertical { (a, self.from, b, self.to) } else { (self.from, a, self.to, b) }
    }
}

/// The outline's black and white strokes whose ink lands on a canvas `width` x `height` device pixels, cut to it.
/// The reference's pens are 1/zoom document pixels wide, dashed in multiples of that width, through the view's
/// transform, which snaps the document to whole device pixels: so a pen is as wide as the transform's scale across
/// the edge, and the dashes as long as its scale along it, each against the zoom. With `dashes` false only the black
/// strokes are made.
fn strokes(edges: &SelectionEdges, view: &ViewState, width: f32, height: f32, scale: f32, dashes: bool) -> (Vec<Ink>, Vec<Ink>) {
    let m = view.doc_to_screen();
    let (o, ux, uy) = (m.transform((0.0, 0.0)), m.transform((1.0, 0.0)), m.transform((0.0, 1.0)));
    let zoom = view.zoom.max(f64::MIN_POSITIVE);
    let (sx, sy) = (((ux.0 - o.0) / zoom) as f32 * scale, ((uy.1 - o.1) / zoom) as f32 * scale);
    let animated = edges.segments.len() <= MAX_ANIMATED_SEGMENTS;
    let (mut black, mut white) = (Vec::new(), Vec::new());
    for (a, b) in edges.segments.iter() {
        let (ax, ay) = m.transform((a.x as f64, a.y as f64));
        let (bx, by) = m.transform((b.x as f64, b.y as f64));
        let (ax, ay, bx, by) = (ax as f32 * scale, ay as f32 * scale, bx as f32 * scale, by as f32 * scale);
        let vertical = a.x == b.x;
        // An edge runs from its start (its smaller end, as traced) along the line `across`.
        let (across, start, end) = if vertical { (ax, ay.min(by), ay.max(by)) } else { (ay, ax.min(bx), ax.max(bx)) };
        let (pen, along) = if vertical { (sx, sy) } else { (sy, sx) };
        let (length, breadth) = if vertical { (height, width) } else { (width, height) };
        // Only ink that lands on the canvas: the pen's band across, and the run along cut to the canvas.
        if end <= 0.0 || start >= length || across + pen / 2.0 <= 0.0 || across - pen / 2.0 >= breadth {
            continue;
        }
        let (from, to) = (start.max(0.0), end.min(length));
        black.push(Ink { vertical, across, from, to, width: pen });
        if !dashes {
            continue;
        }
        if !animated {
            white.push(Ink { vertical, across, from, to, width: pen * 0.5 });
            continue;
        }
        // The dashes still count from the edge's start: the first one reaching the visible part, then on.
        let (dash, period, phase) = (4.0 * along, 8.0 * along, edges.phase as f32 * along);
        if period <= 0.0 {
            continue;
        }
        let skipped = ((from - start + phase) / period).floor().max(0.0);
        let mut on = start - phase + skipped * period;
        while on < to {
            let (p, q) = (on.max(from), (on + dash).min(to));
            if q > p {
                white.push(Ink { vertical, across, from: p, to: q, width: pen });
            }
            on += period;
        }
    }
    (black, white)
}

/// `DrawSelection`: the whole outline as one geometry through the view, a black pen under a white one dashed 4 on 4
/// off from each edge's start (each edge is its own figure), shifted by the phase; past [`MAX_ANIMATED_SEGMENTS`] the
/// white pen is half as wide and solid. Drawn as Skia draws it, into tiles of an overlay of the canvas made only where
/// the outline is, and again only when the phase, the view, the canvas or the selection changes.
fn paint_selection(f: &CanvasFrame, edges: &SelectionEdges, clip: Bounds<Pixels>, window: &mut Window) {
    let scale = window.scale_factor();
    let (width, height) = ((f32::from(clip.size.width) * scale).ceil() as u32, (f32::from(clip.size.height) * scale).ceil() as u32);
    if width == 0 || height == 0 {
        return;
    }
    let m = f.view.doc_to_screen();
    let (o, u) = (m.transform((0.0, 0.0)), m.transform((1.0, 1.0)));
    let key = [
        edges.id,
        edges.phase as u64,
        o.0.to_bits(),
        o.1.to_bits(),
        u.0.to_bits(),
        u.1.to_bits(),
        ((width as u64) << 32) | height as u64,
        scale.to_bits() as u64,
        f.view.zoom.to_bits(),
    ];
    let mut cache = edges.cache.borrow_mut();
    if cache.key != Some(key) {
        cache.clear();
        // The replaced tiles leave the atlas now: no other frame may follow (the ants stand still past the edge limit
        // or off the canvas).
        for image in std::mem::take(&mut cache.stale) {
            let _ = window.drop_image(image);
        }
        cache.tiles = if f.view.rotation == 0.0 {
            ants_tiles(edges, &f.view, width, height, scale)
        } else {
            rotated_ants(edges, &f.view, width, height, scale).into_iter().collect()
        };
        cache.key = Some(key);
    }
    for (x, y, w, h, image) in cache.tiles.clone() {
        let b = Bounds::new(point(clip.origin.x + px(x as f32 / scale), clip.origin.y + px(y as f32 / scale)), size(px(w as f32 / scale), px(h as f32 / scale)));
        let _ = window.paint_image(b, b, Corners::default(), image, 0, false);
    }
}

/// The ants overlay of a view turned by the Rotate View tool, as one image over the part of the canvas the outline
/// crosses: the edges lie at any angle, so they are stroked and dashed as paths.
fn rotated_ants(edges: &SelectionEdges, view: &ViewState, width: u32, height: u32, scale: f32) -> Option<(u32, u32, u32, u32, Arc<RenderImage>)> {
    use tiny_skia::{Color, Paint, PathBuilder, Pixmap, Stroke, StrokeDash, Transform};
    let m = view.doc_to_screen();
    let (l, t, r, b) = edges.bounds;
    let (x, y, w, h) = m.transform_rect((l as f64, t as f64, (r - l) as f64, (b - t) as f64));
    let cut = |v: f64, max: u32| (v as f32 * scale).clamp(0.0, max as f32);
    let (x0, y0) = (cut(x - 1.0, width).floor() as u32, cut(y - 1.0, height).floor() as u32);
    let (x1, y1) = (cut(x + w + 1.0, width).ceil() as u32, cut(y + h + 1.0, height).ceil() as u32);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let mut pixmap = Pixmap::new(x1 - x0, y1 - y0)?;
    let mut path = PathBuilder::new();
    for (a, b) in edges.segments.iter() {
        let (ax, ay) = m.transform((a.x as f64, a.y as f64));
        let (bx, by) = m.transform((b.x as f64, b.y as f64));
        path.move_to(ax as f32 * scale, ay as f32 * scale);
        path.line_to(bx as f32 * scale, by as f32 * scale);
    }
    let path = path.finish()?;
    let to_image = Transform::from_translate(-(x0 as f32), -(y0 as f32));
    let mut paint = Paint { anti_alias: true, ..Paint::default() };
    let black = Stroke { width: scale, ..Stroke::default() };
    paint.set_color(Color::BLACK);
    pixmap.stroke_path(&path, &paint, &black, to_image, None);
    let white = if edges.segments.len() <= MAX_ANIMATED_SEGMENTS {
        Stroke { width: scale, dash: StrokeDash::new(vec![4.0 * scale; 2], edges.phase as f32 * scale), ..Stroke::default() }
    } else {
        Stroke { width: scale * 0.5, ..Stroke::default() }
    };
    paint.set_color(Color::WHITE);
    pixmap.stroke_path(&path, &paint, &white, to_image, None);
    let (w, h) = (pixmap.width(), pixmap.height());
    Some((x0, y0, w, h, to_render_image(&pixmap)?))
}

/// A premultiplied pixmap as the straight BGRA GPUI takes.
fn to_render_image(pixmap: &tiny_skia::Pixmap) -> Option<Arc<RenderImage>> {
    let mut data = Vec::with_capacity(pixmap.data().len());
    for p in pixmap.pixels() {
        let c = p.demultiply();
        data.extend_from_slice(&[c.blue(), c.green(), c.red(), c.alpha()]);
    }
    let buffer = image::RgbaImage::from_raw(pixmap.width(), pixmap.height(), data)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
}

/// The ants overlay's tiles (left, top, width, height in device pixels, and the image) where the outline's ink is.
fn ants_tiles(edges: &SelectionEdges, view: &ViewState, width: u32, height: u32, scale: f32) -> Vec<(u32, u32, u32, u32, Arc<RenderImage>)> {
    use tiny_skia::{Color, LineCap, Paint, PathBuilder, Pixmap, Stroke, Transform};
    let (black, white) = strokes(edges, view, width as f32, height as f32, scale, true);
    // Each stroke goes to every tile its ink touches.
    let mut buckets: HashMap<(u32, u32), (Vec<Ink>, Vec<Ink>)> = HashMap::new();
    let tile = ANTS_TILE as f32;
    for (ink, is_white) in black.iter().map(|i| (i, false)).chain(white.iter().map(|i| (i, true))) {
        let (l, t, r, b) = ink.rect();
        let (c0, c1) = ((l.max(0.0) / tile).floor() as u32, ((r.min(width as f32) - 0.001).max(0.0) / tile).floor() as u32);
        let (r0, r1) = ((t.max(0.0) / tile).floor() as u32, ((b.min(height as f32) - 0.001).max(0.0) / tile).floor() as u32);
        for row in r0..=r1 {
            for col in c0..=c1 {
                let bucket = buckets.entry((col, row)).or_default();
                if is_white { bucket.1.push(*ink) } else { bucket.0.push(*ink) }
            }
        }
    }
    let mut out = Vec::with_capacity(buckets.len());
    for ((col, row), (black, white)) in buckets {
        let (x, y) = (col * ANTS_TILE, row * ANTS_TILE);
        let (w, h) = (ANTS_TILE.min(width - x), ANTS_TILE.min(height - y));
        let Some(mut pixmap) = Pixmap::new(w, h) else { continue };
        let to_tile = Transform::from_translate(-(x as f32), -(y as f32));
        let mut paint = Paint { anti_alias: true, ..Paint::default() };
        // Black under white, as the reference draws the two pens; one path per pen width.
        for (inks, color) in [(&black, Color::BLACK), (&white, Color::WHITE)] {
            paint.set_color(color);
            let mut widths: Vec<f32> = inks.iter().map(|i| i.width).collect();
            widths.sort_by(f32::total_cmp);
            widths.dedup();
            for pen in widths {
                let mut pb = PathBuilder::new();
                for ink in inks.iter().filter(|i| i.width == pen) {
                    if ink.vertical {
                        pb.move_to(ink.across, ink.from);
                        pb.line_to(ink.across, ink.to);
                    } else {
                        pb.move_to(ink.from, ink.across);
                        pb.line_to(ink.to, ink.across);
                    }
                }
                if let Some(path) = pb.finish() {
                    let stroke = Stroke { width: pen, line_cap: LineCap::Butt, ..Stroke::default() };
                    pixmap.stroke_path(&path, &paint, &stroke, to_tile, None);
                }
            }
        }
        if let Some(image) = to_render_image(&pixmap) {
            out.push((x, y, w, h, image));
        }
    }
    out
}

fn rgba(c: Rgba8) -> Hsla {
    hsla(c)
}

/// A screen rectangle from document coordinates through the view: the bounds of what it covers when the view is rotated.
fn screen_rect(view: &ViewState, origin: gpui::Point<Pixels>, (x, y, w, h): (f64, f64, f64, f64)) -> Bounds<Pixels> {
    let (l, t, rw, rh) = view.doc_to_screen().transform_rect((x, y, w, h));
    Bounds::new(point(origin.x + px(l as f32), origin.y + px(t as f32)), size(px(rw as f32), px(rh as f32)))
}

/// The canvas. `geometry` gets the canvas's place each frame, for the window to fit, zoom and pan against.
pub fn element(frame: Option<CanvasFrame>, geometry: Rc<Cell<CanvasGeometry>>) -> impl IntoElement {
    canvas(
        move |_, _, _| (),
        move |bounds, _, window, cx| {
            let scale = window.scale_factor();
            let now = CanvasGeometry {
                x: f32::from(bounds.origin.x),
                y: f32::from(bounds.origin.y),
                width: f32::from(bounds.size.width),
                height: f32::from(bounds.size.height),
                scale,
            };
            if geometry.replace(now) != now {
                // The window's view fits and zooms against this size; it reads it on the next render.
                window.on_next_frame(|window, _| window.refresh());
            }
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                window.paint_quad(fill(bounds, rgba(PASTEBOARD)));
                if let Some(mut frame) = frame.clone() {
                    frame.view.set_viewport(f32::from(bounds.size.width) as f64, f32::from(bounds.size.height) as f64, scale as f64);
                    paint_document(&frame, bounds, window, cx);
                    crate::overlay::paint(&frame.overlay, bounds.origin, frame.accent, window, cx);
                    if let Some(guide) = &frame.pending_guide {
                        paint_guides(&frame, std::slice::from_ref(guide), PENDING_GUIDE_ALPHA, bounds, window);
                    }
                }
            });
        },
    )
    .size_full()
}

fn paint_document(f: &CanvasFrame, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut gpui::App) {
    let v = &f.view;
    let origin = bounds.origin;
    if v.rotation != 0.0 {
        return paint_rotated_document(f, bounds, window, cx);
    }
    let doc = screen_rect(v, origin, (0.0, 0.0, v.doc_width, v.doc_height));
    // `DrawRectangle(shadow, docRect.Inflate(3 / zoom))`.
    window.paint_quad(fill(Bounds::new(point(doc.origin.x - px(3.0), doc.origin.y - px(3.0)), size(doc.size.width + px(6.0), doc.size.height + px(6.0))), rgba(SHADOW)));
    paint_checker(f.checker_size.max(2) as f32, doc, window);
    if let Some(((x, y, w, h), image)) = &f.zoomed {
        let b = Bounds::new(point(origin.x + px(*x), origin.y + px(*y)), size(px(*w), px(*h)));
        let _ = window.paint_image(b, b, Corners::default(), image.clone(), 0, false);
    } else {
        for (rect, image) in &f.tiles {
            let b = screen_rect(v, origin, (rect.left as f64, rect.top as f64, rect.width() as f64, rect.height() as f64));
            if b.intersects(&bounds) {
                let _ = window.paint_image(b, b, Corners::default(), image.clone(), 0, false);
            }
        }
    }
    if f.show_pixel_grid && v.zoom >= 8.0 {
        paint_pixel_grid(v, doc, bounds, window);
    }
    crate::doc_items::paint(&f.items.artboards, origin, f.accent, window, cx);
    if f.show_grid {
        paint_grid(f, origin, window);
    }
    crate::doc_items::paint(&f.items.slices, origin, f.accent, window, cx);
    if f.show_guides {
        paint_guides(f, &f.guides, 255, bounds, window);
    }
    if let Some(edges) = &f.selection {
        paint_selection(f, edges, bounds, window);
    }
    crate::doc_items::paint(&f.items.items, origin, f.accent, window, cx);
}

/// The transparency checker: squares of `CheckerSize` screen pixels, anchored on the document's top left, white and
/// #CCCCCC, only where the document is. The canvas's content mask cuts it.
fn paint_checker(cell: f32, doc: Bounds<Pixels>, window: &mut Window) {
    window.paint_quad(fill(doc, rgba(CHECKER_LIGHT)));
    window.paint_quad(fill(doc, dark_cells(cell, window)));
}

/// The checker's dark squares as a pattern, which the GPU draws in one piece from the filled shape's top left.
fn dark_cells(cell: f32, window: &Window) -> gpui::Background {
    gpui::checkerboard(rgba(CHECKER_DARK), cell * window.scale_factor())
}

/// [`paint_document`] in a view turned by the Rotate View tool: everything the document's edges bound goes through the
/// transform. The checker's squares stay upright.
fn paint_rotated_document(f: &CanvasFrame, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut gpui::App) {
    let v = &f.view;
    let origin = bounds.origin;
    let m = v.doc_to_screen();
    let at = |x: f64, y: f64| {
        let (sx, sy) = m.transform((x, y));
        point(origin.x + px(sx as f32), origin.y + px(sy as f32))
    };
    let (w, h) = (v.doc_width, v.doc_height);
    let outline = |grow: f64| {
        let mut path = gpui::PathBuilder::fill();
        path.add_polygon(&[at(-grow, -grow), at(w + grow, -grow), at(w + grow, h + grow), at(-grow, h + grow)], true);
        path.build().ok()
    };
    if let Some(path) = outline(3.0 / v.zoom) {
        window.paint_path(path, rgba(SHADOW));
    }
    if let Some(path) = outline(0.0) {
        window.paint_path(path.clone(), rgba(CHECKER_LIGHT));
        window.paint_path(path, dark_cells(f.checker_size.max(2) as f32, window));
    }
    if let Some(((x, y, w, h), image)) = &f.zoomed {
        let b = Bounds::new(point(origin.x + px(*x), origin.y + px(*y)), size(px(*w), px(*h)));
        let _ = window.paint_image(b, b, Corners::default(), image.clone(), 0, false);
    }
    let lines = |window: &mut Window, ends: &[((f64, f64), (f64, f64))], color: Rgba8| {
        let mut path = gpui::PathBuilder::stroke(px(1.0));
        for (a, b) in ends {
            path.move_to(at(a.0, a.1));
            path.line_to(at(b.0, b.1));
        }
        if !ends.is_empty() && let Ok(path) = path.build() {
            window.paint_path(path, rgba(color));
        }
    };
    if f.show_pixel_grid && v.zoom >= 8.0 {
        let (left, top, right, bottom) = visible_part(v, bounds);
        let columns = (left as i64..=right as i64).map(|x| ((x as f64, top), (x as f64, bottom)));
        let rows = (top as i64..=bottom as i64).map(|y| ((left, y as f64), (right, y as f64)));
        lines(window, &columns.chain(rows).collect::<Vec<_>>(), PIXEL_GRID);
    }
    crate::doc_items::paint(&f.items.artboards, origin, f.accent, window, cx);
    if f.show_grid {
        let (step, subdivisions) = grid_steps(f);
        let mut kinds = [Vec::new(), Vec::new()];
        for i in 0..=(w / step).floor() as i64 {
            kinds[usize::from(i % subdivisions != 0)].push(((i as f64 * step, 0.0), (i as f64 * step, h)));
        }
        for i in 0..=(h / step).floor() as i64 {
            kinds[usize::from(i % subdivisions != 0)].push(((0.0, i as f64 * step), (w, i as f64 * step)));
        }
        lines(window, &kinds[1], GRID_MINOR);
        lines(window, &kinds[0], GRID_MAJOR);
    }
    crate::doc_items::paint(&f.items.slices, origin, f.accent, window, cx);
    if f.show_guides {
        paint_guides(f, &f.guides, 255, bounds, window);
    }
    if let Some(edges) = &f.selection {
        paint_selection(f, edges, bounds, window);
    }
    crate::doc_items::paint(&f.items.items, origin, f.accent, window, cx);
}

/// The part of the document a rotated view shows (left, top, right, bottom), in whole document pixels.
fn visible_part(v: &ViewState, bounds: Bounds<Pixels>) -> (f64, f64, f64, f64) {
    let Some(inverse) = v.doc_to_screen().invert() else { return (0.0, 0.0, v.doc_width, v.doc_height) };
    let (l, t, w, h) = inverse.transform_rect((0.0, 0.0, f32::from(bounds.size.width) as f64, f32::from(bounds.size.height) as f64));
    (l.floor().clamp(0.0, v.doc_width), t.floor().clamp(0.0, v.doc_height), (l + w).ceil().clamp(0.0, v.doc_width), (t + h).ceil().clamp(0.0, v.doc_height))
}

const PIXEL_GRID: Rgba8 = Rgba8 { r: 128, g: 128, b: 128, a: 40 };
const GRID_MAJOR: Rgba8 = Rgba8 { r: 128, g: 128, b: 128, a: 150 };
const GRID_MINOR: Rgba8 = Rgba8 { r: 128, g: 128, b: 128, a: 60 };

/// The document pixels between two grid lines, and how many of them are between two major ones: the minor lines are left
/// out where they would be under 4px apart.
fn grid_steps(f: &CanvasFrame) -> (f64, i64) {
    let spacing = f.grid_spacing.max(1.0) as f64;
    let subdivisions = f.grid_subdivisions.max(1) as i64;
    let step = spacing / subdivisions as f64;
    (if step * f.view.zoom < 4.0 { spacing } else { step }, subdivisions)
}

/// `DrawPixelGrid`: a 1px line at every document pixel edge from 800%, grey at 40/255.
fn paint_pixel_grid(v: &ViewState, doc: Bounds<Pixels>, clip: Bounds<Pixels>, window: &mut Window) {
    let visible = doc.intersect(&clip);
    let color = PIXEL_GRID;
    let zoom = v.zoom as f32;
    let (dx, dy) = (f32::from(doc.origin.x), f32::from(doc.origin.y));
    let first = ((f32::from(visible.origin.x) - dx) / zoom).floor().max(0.0) as i64;
    let last = ((f32::from(visible.right()) - dx) / zoom).ceil() as i64;
    for x in first..=last {
        let sx = dx + x as f32 * zoom;
        line(window, true, sx, f32::from(visible.origin.y), f32::from(visible.size.height), color);
    }
    let first = ((f32::from(visible.origin.y) - dy) / zoom).floor().max(0.0) as i64;
    let last = ((f32::from(visible.bottom()) - dy) / zoom).ceil() as i64;
    for y in first..=last {
        let sy = dy + y as f32 * zoom;
        line(window, false, sy, f32::from(visible.origin.x), f32::from(visible.size.width), color);
    }
}

/// `DrawGrid`: major lines every `GridSpacing`, minor ones between them unless they would be under 4px apart.
fn paint_grid(f: &CanvasFrame, origin: gpui::Point<Pixels>, window: &mut Window) {
    let v = &f.view;
    let (step, subdivisions) = grid_steps(f);
    let m = v.doc_to_screen();
    let (mut x, mut index) = (0.0, 0i64);
    while x <= v.doc_width {
        let (sx, sy) = m.transform((x, 0.0));
        let (_, ey) = m.transform((x, v.doc_height));
        let c = if index % subdivisions == 0 { GRID_MAJOR } else { GRID_MINOR };
        line(window, true, f32::from(origin.x) + sx as f32, f32::from(origin.y) + sy as f32, (ey - sy) as f32, c);
        x += step;
        index += 1;
    }
    let (mut y, mut index) = (0.0, 0i64);
    while y <= v.doc_height {
        let (sx, sy) = m.transform((0.0, y));
        let (ex, _) = m.transform((v.doc_width, y));
        let c = if index % subdivisions == 0 { GRID_MAJOR } else { GRID_MINOR };
        line(window, false, f32::from(origin.y) + sy as f32, f32::from(origin.x) + sx as f32, (ex - sx) as f32, c);
        y += step;
        index += 1;
    }
}

/// The opacity of a guide being dragged out of a ruler (`DrawGuide(pending: true)`).
const PENDING_GUIDE_ALPHA: u8 = 160;

/// `DrawGuide`: a 1px line for each guide across the canvas in the guide color, whichever way the view is turned.
fn paint_guides(f: &CanvasFrame, guides: &[Guide], alpha: u8, clip: Bounds<Pixels>, window: &mut Window) {
    let v = &f.view;
    let c = Rgba8 { a: alpha, ..f.guide_color };
    let m = v.doc_to_screen();
    let (ox, oy) = (f32::from(clip.origin.x), f32::from(clip.origin.y));
    if v.rotation == 0.0 {
        for g in guides {
            let (x, y) = m.transform((g.position as f64, g.position as f64));
            if g.horizontal {
                line(window, false, oy + y as f32, ox, f32::from(clip.size.width), c);
            } else {
                line(window, true, ox + x as f32, oy, f32::from(clip.size.height), c);
            }
        }
        return;
    }
    let far = (v.viewport.0 + v.viewport.1) / v.zoom + v.doc_width + v.doc_height;
    let mut path = gpui::PathBuilder::stroke(px(1.0));
    for g in guides {
        let p = g.position as f64;
        let (a, b) = if g.horizontal { ((-far, p), (far, p)) } else { ((p, -far), (p, far)) };
        let (a, b) = (m.transform(a), m.transform(b));
        path.move_to(point(px(ox + a.0 as f32), px(oy + a.1 as f32)));
        path.line_to(point(px(ox + b.0 as f32), px(oy + b.1 as f32)));
    }
    if !guides.is_empty() && let Ok(path) = path.build() {
        window.paint_path(path, rgba(c));
    }
}

/// What a ruler draws: the view, the pointer's document position and the marker's color (`PhotoEditorTheme.AccentBorderBrush`).
#[derive(Clone)]
pub struct RulerFrame {
    pub view: ViewState,
    pub horizontal: bool,
    pub pointer: (f64, f64),
    pub marker: Rgba8,
}

/// A ruler: ticks every minor step, numbers at the major ones, and the pointer's position.
pub fn ruler_element(frame: Option<RulerFrame>, geometry: Rc<Cell<CanvasGeometry>>) -> impl IntoElement {
    canvas(
        move |_, _, _| (),
        move |bounds, _, window, _| {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                window.paint_quad(fill(bounds, rgba(RULER_BACKGROUND)));
                let Some(mut f) = frame.clone() else { return };
                let g = geometry.get();
                f.view.set_viewport(g.width as f64, g.height as f64, g.scale as f64);
                paint_ruler(&f, bounds, window);
            });
        },
    )
    .size_full()
}

fn paint_ruler(f: &RulerFrame, bounds: Bounds<Pixels>, window: &mut Window) {
    let (ox, oy) = f.view.doc_to_screen_point((0.0, 0.0));
    let start = if f.horizontal { ox } else { oy };
    let length = f32::from(if f.horizontal { bounds.size.width } else { bounds.size.height }) as f64;
    let (bx, by) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let scale = window.scale_factor();
    for t in ruler::ticks(f.view.zoom, start, length) {
        let len = if t.major { ruler::SIZE } else { ruler::MINOR_TICK };
        let p = t.position as f32;
        if f.horizontal {
            line(window, true, bx + p, by + ruler::SIZE - len, len, RULER_TICK);
        } else {
            line(window, false, by + p, bx + ruler::SIZE - len, len, RULER_TICK);
        }
        if t.major
            && let Some((image, w, h)) = crate::text_image::text_image(&ruler::label(t.value), 9.0, RULER_TEXT, !f.horizontal, scale)
        {
            let (w, h) = (w as f32 / scale, h as f32 / scale);
            // Horizontal: right of the tick at the top. Vertical: turned a quarter left, ending 2px before the tick.
            // Measured against the reference, Avalonia's text box puts the digits 1px lower than ours.
            let at = if f.horizontal { point(bounds.origin.x + px(p + 2.0), bounds.origin.y + px(1.0)) } else { point(bounds.origin.x + px(1.0), bounds.origin.y + px(p - 2.0 - h + 1.0)) };
            let b = Bounds::new(at, size(px(w), px(h)));
            let _ = window.paint_image(b, b, Corners::default(), image, 0, false);
        }
    }
    let marker = start + if f.horizontal { f.pointer.0 } else { f.pointer.1 } * f.view.zoom;
    let m = marker as f32;
    if f.horizontal {
        line(window, true, bx + m, by, ruler::SIZE, f.marker);
    } else {
        line(window, false, by + m, bx, ruler::SIZE, f.marker);
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn edges(segments: Vec<((f32, f32), (f32, f32))>) -> SelectionEdges {
        use sharex_photo_editor::geometry::Point;
        SelectionEdges::new(segments.into_iter().map(|(a, b)| (Point::new(a.0, a.1), Point::new(b.0, b.1))).collect(), Default::default())
    }

    #[test]
    fn strokes_keep_to_the_canvas_and_count_dashes_from_the_edge() {
        let mut view = ViewState::new(100, 100);
        view.set_viewport(50.0, 50.0, 1.0);
        view.actual_pixels();
        let e = edges(vec![((0.0, 30.0), (100.0, 30.0))]);
        let (black, white) = strokes(&e, &view, 50.0, 50.0, 1.0, true);
        assert_eq!(black.len(), 1);
        let ink = black[0];
        assert!(ink.from >= 0.0 && ink.to <= 50.0 && (ink.width - 1.0).abs() < 1e-4);
        assert!(white.iter().all(|w| w.to - w.from <= 4.0 + 1e-4 && w.from >= 0.0 && w.to <= 50.0));
    }

    #[test]
    fn an_edge_whose_ink_is_off_the_canvas_draws_nothing() {
        let mut view = ViewState::new(100, 100);
        view.set_viewport(50.0, 50.0, 1.0);
        view.actual_pixels();
        let off = edges(vec![((0.0, 1000.0), (100.0, 1000.0))]);
        assert!(strokes(&off, &view, 50.0, 50.0, 1.0, true).0.is_empty());
    }
}
