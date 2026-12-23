//! Painting one Region Capture window (`RegionSelectionOverlay.Render`): the frozen screenshot, the annotations, the
//! dim outside the selection, the ant outlines, the crosshairs and the resize nodes. Everything here is in the
//! window's logical pixels, prepared by `RegionCapture::frame` so painting does not borrow the state.

use crate::selection::{CaptureRegion, RectD, RegionShape};
use gpui::{fill, point, px, size, Bounds, Corners, CursorStyle, Hitbox, PathBuilder, Pixels, Point, RenderImage, Window};

use sharex_editor::annotation_canvas::add_ellipse;
use sharex_theme::Rgba8;
use sharex_ui::hsla;
use std::sync::Arc;

/// An outline in window pixels, already moved half a pixel so its 1px lines cover whole pixels.
pub enum Outline {
    Rect(Bounds<Pixels>),
    Ellipse(Bounds<Pixels>),
    Polygon(Vec<Point<Pixels>>),
}

/// Maps image pixels to one window's logical pixels.
#[derive(Clone, Copy)]
pub struct Mapping {
    /// The monitor's left and top in image pixels.
    pub origin: (f64, f64),
    pub scale: f32,
}

impl Mapping {
    pub fn point(&self, (x, y): (f64, f64)) -> Point<Pixels> {
        point(px(((x - self.origin.0) / self.scale as f64) as f32), px(((y - self.origin.1) / self.scale as f64) as f32))
    }

    pub fn rect(&self, r: &RectD) -> Bounds<Pixels> {
        Bounds::new(self.point((r.x, r.y)), size(px((r.width / self.scale as f64) as f32), px((r.height / self.scale as f64) as f32)))
    }

    /// `DrawAntRegion`: the outline of a region.
    pub fn outline(&self, region: &CaptureRegion) -> Option<Outline> {
        match region.shape {
            RegionShape::Rectangle => Some(Outline::Rect(self.rect(&region.bounds))),
            RegionShape::Ellipse => {
                let b = region.bounds;
                let r = RectD::new(b.x + 0.5, b.y + 0.5, (b.width - 1.0).max(0.0), (b.height - 1.0).max(0.0));
                Some(Outline::Ellipse(self.rect(&r)))
            }
            RegionShape::Freehand => {
                (region.points.len() >= 2).then(|| Outline::Polygon(region.points.iter().map(|&(x, y)| self.point((x + 0.5, y + 0.5))).collect()))
            }
        }
    }
}

/// What a window paints.
pub struct Frame {
    pub tiles: Vec<(Bounds<Pixels>, Arc<RenderImage>)>,
    pub layers: sharex_editor::annotation_layers::LayersFrame,
    /// Image pixels to this window's pixels.
    pub map: Mapping,
    pub monitor_size: gpui::Size<Pixels>,
    pub scale: f32,
    pub accent: Rgba8,
    pub overlay: Option<Overlay>,
    /// The Clone or Cut out rectangle being dragged, with its tool.
    pub tool_region: Option<(sharex_annotate::EditorTool, Bounds<Pixels>)>,
    /// The outline of the annotation under the pointer.
    pub hover: Option<sharex_editor::annotation_canvas::HoverOutline>,
    /// Selection handles of annotations.
    pub handles: Vec<Point<Pixels>>,
    pub cursor: CursorStyle,
}

/// A shape cut out of the dim, in window pixels.
pub enum Hole {
    Rect(Bounds<Pixels>),
    Ellipse(Bounds<Pixels>),
    Polygon(Vec<Point<Pixels>>),
}

/// The dim over `area` with `holes` cut out, filled by the GPU as one even-odd path: each hole flips the dim off, so
/// the holes must not overlap one another.
pub struct DimPath {
    pub area: Bounds<Pixels>,
    pub holes: Vec<Hole>,
}

/// The region chrome over the screenshot.
pub struct Overlay {
    pub dim_color: Rgba8,
    /// Dimmed rectangles, and for the part of the screen with ellipse or freehand regions a GPU path, or a dim image
    /// when those regions overlap.
    pub dim_rects: Vec<Bounds<Pixels>>,
    pub dim_path: Option<DimPath>,
    pub dim_image: Option<(Bounds<Pixels>, Arc<RenderImage>)>,
    pub outlines: Vec<Outline>,
    /// The classic ruler's ticks along the selection's edges.
    pub ticks: Vec<Bounds<Pixels>>,
    pub center_crosshair: Option<Bounds<Pixels>>,
    /// The pointer for the screen crosshair, which spans the whole surface.
    pub screen_crosshair: Option<Point<Pixels>>,
    pub nodes: Vec<Point<Pixels>>,
}

impl Frame {
    pub fn paint(&self, hitbox: &Hitbox, window: &mut Window) {
        for (b, image) in &self.tiles {
            let _ = window.paint_image(*b, *b, Corners::default(), image.clone(), 0, false);
        }
        let map = self.map;
        self.layers.paint(window, |p| map.point((p.x as f64, p.y as f64)), &self.tiles);

        if let Some(o) = &self.overlay {
            let dim = hsla(o.dim_color);
            for b in &o.dim_rects {
                window.paint_quad(fill(*b, dim));
            }
            if let Some(path) = o.dim_path.as_ref().and_then(dim_path) {
                window.paint_path(path, dim);
            }
            if let Some((b, image)) = &o.dim_image {
                let _ = window.paint_image(*b, *b, Corners::default(), image.clone(), 0, false);
            }
            for outline in &o.outlines {
                self.paint_outline(outline, window);
            }
            for b in &o.ticks {
                window.paint_quad(fill(*b, hsla(self.accent)));
            }
            if let Some(sel) = o.center_crosshair {
                self.paint_center_crosshair(sel, window);
            }
            if let Some(c) = o.screen_crosshair {
                self.paint_screen_crosshair(c, window);
            }
            for c in &o.nodes {
                sharex_editor::annotation_canvas::paint_handle(*c, window);
            }
        }

        if let Some((tool, b)) = self.tool_region {
            sharex_editor::annotation_canvas::paint_tool_region(tool, b, (1.0 / self.scale).max(1.0), window);
        }
        if let Some(h) = &self.hover {
            h.paint(window);
        }

        for c in &self.handles {
            sharex_editor::annotation_canvas::paint_handle(*c, window);
        }

        window.set_cursor_style(self.cursor, hitbox);
    }

    fn one(&self) -> Pixels {
        px(1.0 / self.scale)
    }

    fn halo(&self) -> Rgba8 {
        halo_color(self.accent).with_alpha(230)
    }

    fn paint_outline(&self, outline: &Outline, window: &mut Window) {
        match outline {
            // `DrawAntRectangle`: an accent outline with dashes of the halo color over it.
            Outline::Rect(b) => paint_dashed_rect(*b, self.scale, hsla(self.accent), hsla(self.halo()), window),
            Outline::Ellipse(b) => {
                let build = |mut pb: PathBuilder| {
                    add_ellipse(&mut pb, *b);
                    pb.build().ok()
                };
                self.stroke_ant(build, window);
            }
            Outline::Polygon(points) => {
                let build = |mut pb: PathBuilder| {
                    pb.add_polygon(points, true);
                    pb.build().ok()
                };
                self.stroke_ant(build, window);
            }
        }
    }

    /// A 1px accent outline with 5/5 dashes of the halo color over it.
    fn stroke_ant(&self, build: impl Fn(PathBuilder) -> Option<gpui::Path>, window: &mut Window) {
        let one = self.one();
        if let Some(path) = build(PathBuilder::stroke(one)) {
            window.paint_path(path, hsla(self.accent));
        }
        let dash = px(5.0 / self.scale);
        if let Some(path) = build(PathBuilder::stroke(one).dash_array(&[dash, dash])) {
            window.paint_path(path, hsla(self.halo()));
        }
    }

    /// `DrawCenterCrosshair`: a 21px cross in the halo color, then one in the accent offset by one pixel.
    fn paint_center_crosshair(&self, sel: Bounds<Pixels>, window: &mut Window) {
        let s = self.scale;
        let cx = ((f32::from(sel.origin.x) + f32::from(sel.size.width) / 2.0) * s).floor();
        let cy = ((f32::from(sel.origin.y) + f32::from(sel.size.height) / 2.0) * s).floor();
        let mut cross = |x: f32, y: f32, c: Rgba8| {
            window.paint_quad(fill(Bounds::new(point(px((x - 10.0) / s), px(y / s)), size(px(21.0 / s), px(1.0 / s))), hsla(c)));
            window.paint_quad(fill(Bounds::new(point(px(x / s), px((y - 10.0) / s)), size(px(1.0 / s), px(21.0 / s))), hsla(c)));
        };
        cross(cx - 1.0, cy - 1.0, halo_color(self.accent));
        cross(cx, cy, self.accent);
    }

    /// `DrawCursorCrosshair`: ant lines across the screen through the pointer, with a 5px gap around it.
    fn paint_screen_crosshair(&self, c: Point<Pixels>, window: &mut Window) {
        let s = self.scale;
        let (w, h) = (f32::from(self.monitor_size.width) * s, f32::from(self.monitor_size.height) * s);
        let x = (f32::from(c.x) * s).floor().clamp(0.0, (w - 1.0).max(0.0));
        let y = (f32::from(c.y) * s).floor().clamp(0.0, (h - 1.0).max(0.0));
        let gap = 5.0;
        let accent = hsla(self.accent);
        let halo = hsla(self.halo());
        let mut line = |horizontal: bool, from: f32, to: f32| {
            if to <= from {
                return;
            }
            let (start, len) = (from, to - from);
            let b = if horizontal {
                Bounds::new(point(px(start / s), px(y / s)), size(px(len / s), self.one()))
            } else {
                Bounds::new(point(px(x / s), px(start / s)), size(self.one(), px(len / s)))
            };
            window.paint_quad(fill(b, accent));
            paint_dashes(horizontal, b.origin, len, s, halo, window);
        };
        line(true, 0.0, x - gap);
        line(true, x + gap + 1.0, w);
        line(false, 0.0, y - gap);
        line(false, y + gap + 1.0, h);
    }
}

/// A 1px outline on pixel centers in `line`, with 5/5 dashes of `dashes` over it; `scale` is the device pixels per logical
/// one.
pub fn paint_dashed_rect(a: Bounds<Pixels>, scale: f32, line: gpui::Hsla, dashes: gpui::Hsla, window: &mut Window) {
    let one = px(1.0 / scale);
    let (l, t) = (a.origin.x, a.origin.y);
    let (r, b) = (a.origin.x + a.size.width - one, a.origin.y + a.size.height - one);
    let (w, h) = (a.size.width, a.size.height);
    window.paint_quad(fill(Bounds::new(point(l, t), size(w, one)), line));
    window.paint_quad(fill(Bounds::new(point(l, b), size(w, one)), line));
    window.paint_quad(fill(Bounds::new(point(l, t), size(one, h)), line));
    window.paint_quad(fill(Bounds::new(point(r, t), size(one, h)), line));
    // Dashes, each line starting its own pattern at its start point.
    let (across, down) = (f32::from(w) * scale, f32::from(h) * scale);
    paint_dashes(true, point(l, t), across, scale, dashes, window);
    paint_dashes(false, point(l, t), down, scale, dashes, window);
    paint_dashes(false, point(r, t), down, scale, dashes, window);
    paint_dashes(true, point(l, b), across, scale, dashes, window);
}

/// 5/5 dashes along a 1px line of `length` device pixels.
fn paint_dashes(horizontal: bool, start: Point<Pixels>, length: f32, scale: f32, color: gpui::Hsla, window: &mut Window) {
    const DASH: f32 = 5.0;
    let one = px(1.0 / scale);
    let mut d = 0.0;
    while d < length {
        let (at, len) = (px(d / scale), px(DASH.min(length - d) / scale));
        let b = if horizontal {
            Bounds::new(point(start.x + at, start.y), size(len, one))
        } else {
            Bounds::new(point(start.x, start.y + at), size(one, len))
        };
        window.paint_quad(fill(b, color));
        d += DASH * 2.0;
    }
}

/// `AccentPalette.GetHaloColor`: black for light accents, white for dark ones.
pub fn halo_color(accent: Rgba8) -> Rgba8 {
    if accent.luminance() > 0.5 {
        Rgba8::BLACK
    } else {
        Rgba8::WHITE
    }
}

/// The even-odd path of `dim`: its area, and each hole as a contour inside it.
fn dim_path(dim: &DimPath) -> Option<gpui::Path> {
    let corners = |b: &Bounds<Pixels>| [b.origin, b.top_right(), b.bottom_right(), b.bottom_left()];
    let mut pb = PathBuilder::fill();
    pb.add_polygon(&corners(&dim.area), true);
    for hole in &dim.holes {
        match hole {
            Hole::Rect(b) => pb.add_polygon(&corners(b), true),
            Hole::Ellipse(b) => add_ellipse(&mut pb, *b),
            Hole::Polygon(points) => pb.add_polygon(points, true),
        }
    }
    pb.build().ok()
}

/// Renders the dim over `area` (image pixels) with every region in `clear` cut out, antialiased like Avalonia's
/// geometry, at the window's device resolution (`DrawDimmedOutside` with regions that are not all rectangles).
pub fn dim_pixmap(area: RectD, clear: &[CaptureRegion], dim: Rgba8) -> Option<tiny_skia::Pixmap> {
    let w = area.width.ceil().max(1.0) as u32;
    let h = area.height.ceil().max(1.0) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(w, h)?;
    pixmap.fill(tiny_skia::Color::from_rgba8(dim.r, dim.g, dim.b, dim.a));
    let mut paint = tiny_skia::Paint::default();
    paint.blend_mode = tiny_skia::BlendMode::Clear;
    paint.anti_alias = true;
    let t = tiny_skia::Transform::from_translate(-area.x as f32, -area.y as f32);
    for region in clear {
        if let Some(path) = region_path(region) {
            pixmap.fill_path(&path, &paint, tiny_skia::FillRule::EvenOdd, t, None);
        }
    }
    Some(pixmap)
}

/// `CaptureRegion.CreatePath`: the region's outline for clipping.
pub fn region_path(region: &CaptureRegion) -> Option<tiny_skia::Path> {
    let b = region.bounds;
    let rect = tiny_skia::Rect::from_xywh(b.x as f32, b.y as f32, b.width as f32, b.height as f32)?;
    match region.shape {
        RegionShape::Ellipse => tiny_skia::PathBuilder::from_oval(rect),
        RegionShape::Freehand if region.points.len() >= 3 => {
            let mut pb = tiny_skia::PathBuilder::new();
            pb.move_to(region.points[0].0 as f32, region.points[0].1 as f32);
            for &(x, y) in &region.points[1..] {
                pb.line_to(x as f32, y as f32);
            }
            pb.close();
            pb.finish()
        }
        _ => Some(tiny_skia::PathBuilder::from_rect(rect)),
    }
}

/// `RegionCaptureTasks.ApplyRegionMask`: keeps the pixels inside the regions (offset by `origin`) and makes the rest
/// transparent. Ellipse and freehand edges are antialiased; rectangles are not.
pub fn apply_region_mask(image: &image::RgbaImage, regions: &[CaptureRegion], origin: (f64, f64)) -> image::RgbaImage {
    let (w, h) = image.dimensions();
    let Some(mut mask) = tiny_skia::Mask::new(w, h) else { return image.clone() };
    let t = tiny_skia::Transform::from_translate(-origin.0 as f32, -origin.1 as f32);
    for region in regions {
        if let Some(path) = region_path(region) {
            mask.fill_path(&path, tiny_skia::FillRule::EvenOdd, !region.is_rectangle(), t);
        }
    }
    let mut out = image.clone();
    for (i, px) in out.pixels_mut().enumerate() {
        let m = mask.data()[i] as u32;
        px.0[3] = ((px.0[3] as u32 * m + 127) / 255) as u8;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_keep_only_the_regions() {
        let image = image::RgbaImage::from_pixel(20, 10, image::Rgba([10, 20, 30, 255]));
        let regions = [CaptureRegion::rectangle(RectD::new(100.0, 50.0, 5.0, 5.0)), CaptureRegion::rectangle(RectD::new(110.0, 52.0, 5.0, 5.0))];
        let out = apply_region_mask(&image, &regions, (100.0, 50.0));
        assert_eq!(out.get_pixel(2, 2).0[3], 255);
        assert_eq!(out.get_pixel(7, 2).0[3], 0);
        assert_eq!(out.get_pixel(12, 4).0[3], 255);
        let ellipse = [CaptureRegion::new(RegionShape::Ellipse, RectD::new(0.0, 0.0, 20.0, 10.0))];
        let out = apply_region_mask(&image, &ellipse, (0.0, 0.0));
        assert_eq!(out.get_pixel(10, 5).0[3], 255);
        assert_eq!(out.get_pixel(0, 0).0[3], 0);
    }
}
