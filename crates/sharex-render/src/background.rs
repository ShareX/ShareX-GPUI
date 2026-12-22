//! The editor's background frame (`BackgroundSettingsPanel`, the `PreviewFrame` of `EditorView`): the image placed on a
//! color, gradient or picture, inside a rounded box with a drop shadow, optional padding in the image's corner color
//! and smart padding, which crops a uniform border off the image.
//!
//! [`compose`] draws the whole frame on the CPU for export. The editor draws it on the GPU instead (quads for the fill
//! and the box, the GPU's box shadow for the shadow) and only the few small [`corner_patches`] where the rounded box
//! covers the image on the CPU, so moving a slider does not redraw and upload the whole output.

use crate::color;
use crate::effects::{gaussian_blur, par_bands, radius_to_sigma};
use image::RgbaImage;
use sharex_annotate::{Rect, Rgba8};
use std::sync::Arc;
use tiny_skia::{FillRule, FilterQuality, GradientStop, IntSize, LinearGradient, Mask, Paint, PathBuilder, Pattern, Pixmap, PixmapMut, PixmapPaint, PixmapRef, SpreadMode, Transform};

/// How far the shadow falls (`CanvasShadowOffsetY`).
const SHADOW_OFFSET_Y: f32 = 10.0;
/// The shadow's alpha for the default shadow color (`CanvasShadowDefaultAlpha`).
const SHADOW_ALPHA: f32 = 80.0;
/// The default shadow color's alpha (`ImageEditorOptions.DefaultShadowColor`).
const DEFAULT_SHADOW_ALPHA: f32 = 128.0;
/// How far a pixel may differ from the corner color and still count as border (smart padding).
const SMART_TOLERANCE: i32 = 30;

/// What fills the frame (`CanvasBackgroundMode`).
#[derive(Clone, Debug, PartialEq)]
pub enum Fill {
    Transparent,
    Color(Rgba8),
    /// From the top-left corner to the bottom-right corner.
    Gradient(Rgba8, Rgba8),
    /// A picture laid out over the frame: an image covers it, the desktop wallpaper follows the desktop's layout.
    Image(Arc<RgbaImage>, PictureLayout),
}

/// How a background picture is laid out over the frame: the `ImageBrush` that `CreateImageBrush` makes for each
/// `DesktopWallpaperLayout`. The brush fills the whole output, and where the picture does not reach stays clear.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PictureLayout {
    /// Scaled to cover, centered (`Stretch.UniformToFill`); a chosen image and `Fill`.
    #[default]
    Fill,
    /// Scaled to fit inside, centered (`Stretch.Uniform`).
    Fit,
    /// Scaled to the output's width and height (`Stretch.Fill`); `Stretch` and `Span`.
    Stretch,
    /// At its own size, centered (`Stretch.None`, centered).
    Center,
    /// At its own size, repeated from the output's top-left corner (`TileMode.Tile` with a destination of the
    /// picture's size at 0, 0).
    Tile,
}

/// Where a background picture goes in the output.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PicturePlacement {
    /// Where the picture's top-left corner lands, in output pixels.
    pub x: f32,
    pub y: f32,
    /// Output pixels per picture pixel, across and down.
    pub scale_x: f32,
    pub scale_y: f32,
    /// Repeated across the whole output.
    pub tiled: bool,
}

impl PicturePlacement {
    /// The part of the output the picture covers, as left, top, right, bottom: all of it when it is tiled or scaled
    /// to cover, else the placed picture clipped to the output. `None` when it covers nothing.
    pub fn covered(&self, layout: &Layout, picture_width: u32, picture_height: u32) -> Option<(f32, f32, f32, f32)> {
        let (w, h) = (layout.width as f32, layout.height as f32);
        let r = (self.x.max(0.0), self.y.max(0.0), (self.x + picture_width as f32 * self.scale_x).min(w), (self.y + picture_height as f32 * self.scale_y).min(h));
        if self.tiled || (r.0 <= 0.0 && r.1 <= 0.0 && r.2 >= w && r.3 >= h) {
            return Some((0.0, 0.0, w, h));
        }
        (r.2 > r.0 && r.3 > r.1).then_some(r)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub margin: f32,
    pub padding: f32,
    pub smart_padding: bool,
    pub corner_radius: f32,
    pub shadow_radius: f32,
    pub shadow_color: Rgba8,
    /// Width over height of the output, or `None` for the image's own (`Auto`).
    pub ratio: Option<f32>,
    pub fill: Fill,
}

/// Where everything goes in the output, in output pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub width: u32,
    pub height: u32,
    /// The rounded box: the viewport plus the padding.
    pub frame_box: Rect,
    /// The part of the image that shows.
    pub viewport: Rect,
    /// Where the image's (0, 0) lands.
    pub image_origin: (f32, f32),
}

/// The border of `image` to crop for smart padding: rows and columns at the edges that all match the top-left pixel
/// within a tolerance of 30 per channel, as left, top, right, bottom (`EnsureSmartPaddingCache`). All zero when the
/// image is one color.
pub fn smart_insets(image: &RgbaImage) -> (u32, u32, u32, u32) {
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 {
        return (0, 0, 0, 0);
    }
    let t = image.get_pixel(0, 0).0;
    let differs = |p: &image::Rgba<u8>| p.0.iter().zip(t.iter()).any(|(a, b)| (*a as i32 - *b as i32).abs() > SMART_TOLERANCE);
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (w, h, 0u32, 0u32);
    let mut found = false;
    for y in 0..h {
        let Some(first) = (0..w).find(|&x| differs(image.get_pixel(x, y))) else { continue };
        let last = (0..w).rev().find(|&x| differs(image.get_pixel(x, y))).unwrap_or(first);
        found = true;
        min_x = min_x.min(first);
        max_x = max_x.max(last);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    if !found {
        return (0, 0, 0, 0);
    }
    (min_x, min_y, w - max_x - 1, h - max_y - 1)
}

/// The output layout for an image of `width` x `height` with smart padding `insets` (all zero when off)
/// (`CalculateOutputPadding`, `GetSnapshot`).
pub fn layout(width: u32, height: u32, insets: (u32, u32, u32, u32), s: &Settings) -> Layout {
    let (il, it, ir, ib) = insets;
    let vw = (width as f32 - (il + ir) as f32).max(0.0);
    let vh = (height as f32 - (it + ib) as f32).max(0.0);
    // Extra room on two sides to reach the ratio, measured on the viewport and the margin (not the padding).
    let (mut extra_x, mut extra_y) = (0.0, 0.0);
    if let Some(target) = s.ratio.filter(|r| *r > 0.0) {
        if vw > 0.0 && vh > 0.0 {
            let (tw, th) = (vw + s.margin * 2.0, vh + s.margin * 2.0);
            let current = tw / th;
            if current > target + 0.0001 {
                extra_y = ((tw / target) - th).max(0.0) / 2.0;
            } else if current + 0.0001 < target {
                extra_x = ((th * target) - tw).max(0.0) / 2.0;
            }
        }
    }
    let (mx, my) = (s.margin + extra_x, s.margin + extra_y);
    let out_w = (vw + s.padding * 2.0 + mx * 2.0).round().max(1.0);
    let out_h = (vh + s.padding * 2.0 + my * 2.0).round().max(1.0);
    let frame_box = Rect::new(mx, my, mx + vw + s.padding * 2.0, my + vh + s.padding * 2.0);
    let viewport = Rect::new(mx + s.padding, my + s.padding, mx + s.padding + vw, my + s.padding + vh);
    Layout { width: out_w as u32, height: out_h as u32, frame_box, viewport, image_origin: (viewport.left - il as f32, viewport.top - it as f32) }
}

fn rounded(r: Rect, radius: f32) -> Option<tiny_skia::Path> {
    let radius = radius.min(r.width() / 2.0).min(r.height() / 2.0).max(0.0);
    if radius <= 0.0 {
        return tiny_skia::Rect::from_ltrb(r.left, r.top, r.right, r.bottom).map(PathBuilder::from_rect);
    }
    crate::shapes::rounded_rect(r, radius)
}

/// The rounded box's corner radius, no more than half its shorter side.
pub fn box_radius(layout: &Layout, s: &Settings) -> f32 {
    s.corner_radius.min(layout.frame_box.width() / 2.0).min(layout.frame_box.height() / 2.0).max(0.0)
}

/// Where a background picture goes in the whole output, laid out as `mode` says (`CreateImageBrush`). Centered
/// layouts center it on the output without rounding, as the brush's alignment does.
pub fn picture_placement(layout: &Layout, picture_width: u32, picture_height: u32, mode: PictureLayout) -> PicturePlacement {
    let (w, h) = (layout.width as f32, layout.height as f32);
    let (pw, ph) = (picture_width.max(1) as f32, picture_height.max(1) as f32);
    let centered = |sx: f32, sy: f32| PicturePlacement { x: (w - pw * sx) / 2.0, y: (h - ph * sy) / 2.0, scale_x: sx, scale_y: sy, tiled: false };
    match mode {
        PictureLayout::Fill => {
            let s = (w / pw).max(h / ph);
            centered(s, s)
        }
        PictureLayout::Fit => {
            let s = (w / pw).min(h / ph);
            centered(s, s)
        }
        PictureLayout::Stretch => PicturePlacement { x: 0.0, y: 0.0, scale_x: w / pw, scale_y: h / ph, tiled: false },
        PictureLayout::Center => centered(1.0, 1.0),
        PictureLayout::Tile => PicturePlacement { x: 0.0, y: 0.0, scale_x: 1.0, scale_y: 1.0, tiled: true },
    }
}

/// The rounded box's drop shadow (`CreateCanvasShadow`): the box moved down, in the shadow color with its alpha
/// scaled from 80, blurred by a Gaussian. C# draws it as an Avalonia `BoxShadow` of blur `shadow_radius`, on screen and
/// in the export (`RenderTargetBitmap`), whose sigma is Skia's for half the blur ([`box_shadow_sigma`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub rect: Rect,
    pub corner_radius: f32,
    pub sigma: f32,
    pub color: Rgba8,
}

/// The frame's shadow, or `None` when it has none.
pub fn shadow(layout: &Layout, s: &Settings) -> Option<Shadow> {
    if s.shadow_radius <= 0.0 {
        return None;
    }
    let alpha = (s.shadow_color.a as f32 * SHADOW_ALPHA / DEFAULT_SHADOW_ALPHA).round().clamp(0.0, 255.0) as u8;
    let b = layout.frame_box;
    Some(Shadow {
        rect: Rect::new(b.left, b.top + SHADOW_OFFSET_Y, b.right, b.bottom + SHADOW_OFFSET_Y),
        corner_radius: box_radius(layout, s),
        sigma: box_shadow_sigma(s.shadow_radius),
        color: s.shadow_color.with_alpha(alpha),
    })
}

/// The Gaussian sigma Avalonia's Skia backend blurs a `BoxShadow` of blur `blur` with (`SkBlurRadiusToSigma`:
/// `0.288675 x blur + 0.5`), the same as `sharex_ui::shadow::blur_to_sigma` for the GPU's shadows (#1751).
pub fn box_shadow_sigma(blur: f32) -> f32 {
    radius_to_sigma(blur / 2.0)
}

impl Shadow {
    /// The shadow's coverage (0 to 1) at a point: the rounded rectangle convolved with the Gaussian, integrated in
    /// closed form along x and sampled four times along y. This is the formula the GPU draws box shadows with, so a
    /// piece drawn here lines up with the GPU's shadow around it.
    pub fn coverage(&self, x: f32, y: f32) -> f32 {
        let (hw, hh) = (self.rect.width() / 2.0, self.rect.height() / 2.0);
        if hw <= 0.0 || hh <= 0.0 {
            return 0.0;
        }
        let (px, py) = (x - (self.rect.left + hw), y - (self.rect.top + hh));
        let sigma = self.sigma.max(f32::EPSILON);
        let corner = self.corner_radius.min(hw).min(hh).max(0.0);
        let (low, high) = (py - hh, py + hh);
        let start = (-3.0 * sigma).clamp(low, high);
        let end = (3.0 * sigma).clamp(low, high);
        let step = (end - start) / 4.0;
        let mut sample = start + step * 0.5;
        let mut alpha = 0.0;
        for _ in 0..4 {
            alpha += blur_along_x(px, py - sample, sigma, corner, hw, hh) * gaussian(sample, sigma) * step;
            sample += step;
        }
        alpha.clamp(0.0, 1.0)
    }
}

/// The GPU shader's approximation of the error function.
fn erf(x: f32) -> f32 {
    let (s, a) = (x.signum(), x.abs());
    let mut v = 1.0 + (0.278393 + (0.230389 + 0.078108 * (a * a)) * a) * a;
    v *= v;
    s - s / (v * v)
}

fn blur_along_x(x: f32, y: f32, sigma: f32, corner: f32, hw: f32, hh: f32) -> f32 {
    let delta = (hh - corner - y.abs()).min(0.0);
    let curved = hw - corner + (corner * corner - delta * delta).max(0.0).sqrt();
    let k = std::f32::consts::FRAC_1_SQRT_2 / sigma;
    (0.5 + 0.5 * erf((x + curved) * k)) - (0.5 + 0.5 * erf((x - curved) * k))
}

fn gaussian(x: f32, sigma: f32) -> f32 {
    (-(x * x) / (2.0 * sigma * sigma)).exp() / ((2.0 * std::f32::consts::PI).sqrt() * sigma)
}

/// The editor's checkerboard behind a see-through frame (15px squares) when `backdrop` is set, then the fill, into
/// `pixmap`, which sees the output through `t`.
fn paint_fill(pixmap: &mut Pixmap, layout: &Layout, s: &Settings, picture: Option<&Pixmap>, backdrop: Option<(Rgba8, Rgba8)>, t: Transform) {
    let (w, h) = (layout.width, layout.height);
    let Some(full) = tiny_skia::Rect::from_xywh(0.0, 0.0, w as f32, h as f32) else { return };
    if let Some((base, alt)) = backdrop {
        let mut paint = Paint::default();
        paint.set_color(color(base));
        pixmap.fill_rect(full, &paint, t, None);
        paint.set_color(color(alt));
        // Only the squares the pixmap shows.
        let inv = t.invert().unwrap_or_default();
        let mut seen = [tiny_skia::Point::from_xy(0.0, 0.0), tiny_skia::Point::from_xy(pixmap.width() as f32, pixmap.height() as f32)];
        inv.map_points(&mut seen);
        let cell = |v: f32, n: u32, up: bool| ((if up { (v / 15.0).ceil() } else { (v / 15.0).floor() }).max(0.0) as u32).min(n);
        let (cols, rows) = (w.div_ceil(15), h.div_ceil(15));
        for cy in cell(seen[0].y, rows, false)..cell(seen[1].y, rows, true) {
            for cx in cell(seen[0].x, cols, false)..cell(seen[1].x, cols, true) {
                if (cx + cy) % 2 == 0 {
                    if let Some(r) = tiny_skia::Rect::from_xywh(cx as f32 * 15.0, cy as f32 * 15.0, 15.0, 15.0) {
                        pixmap.fill_rect(r, &paint, t, None);
                    }
                }
            }
        }
    }
    match &s.fill {
        Fill::Transparent => {}
        Fill::Color(c) => {
            let mut paint = Paint::default();
            paint.set_color(color(*c));
            pixmap.fill_rect(full, &paint, t, None);
        }
        Fill::Gradient(a, b) => {
            let shader = LinearGradient::new(
                tiny_skia::Point::from_xy(0.0, 0.0),
                tiny_skia::Point::from_xy(w as f32, h as f32),
                vec![GradientStop::new(0.0, color(*a)), GradientStop::new(1.0, color(*b))],
                SpreadMode::Pad,
                Transform::identity(),
            );
            if let Some(shader) = shader {
                pixmap.fill_rect(full, &Paint { shader, anti_alias: true, ..Default::default() }, t, None);
            }
        }
        Fill::Image(_, mode) => {
            if let Some(src) = picture {
                let p = picture_placement(layout, src.width(), src.height(), *mode);
                let pt = Transform::from_row(p.scale_x, 0.0, 0.0, p.scale_y, p.x, p.y);
                let spread = if p.tiled { SpreadMode::Repeat } else { SpreadMode::Pad };
                let paint = Paint { shader: Pattern::new(src.as_ref(), spread, FilterQuality::Bicubic, 1.0, pt), anti_alias: true, ..Default::default() };
                // Only where the picture reaches: around a fitted or centered picture the frame stays clear.
                if let Some(area) = p.covered(layout, src.width(), src.height()).and_then(|(l, t, r, b)| tiny_skia::Rect::from_ltrb(l, t, r, b)) {
                    pixmap.fill_rect(area, &paint, t, None);
                }
            }
        }
    }
}

/// The background picture as a pixmap for [`paint_fill`], or `None` when the fill is something else.
fn picture(s: &Settings) -> Option<Pixmap> {
    match &s.fill {
        Fill::Image(img, _) => crate::effects::pixmap_from_rgba(img.width().max(1), img.height().max(1), img.as_raw()),
        _ => None,
    }
}

/// The frame's shadow, blurred, on a pixmap the size of the output, or `None` when it has none.
fn shadow_layer(layout: &Layout, s: &Settings) -> Option<Pixmap> {
    let sh = shadow(layout, s)?;
    let path = rounded(layout.frame_box, s.corner_radius)?;
    let mut shadow = Pixmap::new(layout.width, layout.height)?;
    let mut paint = Paint::default();
    paint.set_color(color(sh.color));
    paint.anti_alias = true;
    shadow.fill_path(&path, &paint, FillRule::Winding, Transform::from_translate(0.0, SHADOW_OFFSET_Y), None);
    Some(gaussian_blur(&shadow, sh.sigma))
}

/// Everything below the image: the fill, the `shadow` ([`shadow_layer`]) and the rounded box in `corner_color`, the
/// image's top-left pixel, which fills the padding (`SmartPaddingColor`). The shadow is waited for only once the fill
/// is drawn, so it can be made on another thread meanwhile.
fn under(layout: &Layout, s: &Settings, corner_color: Rgba8, shadow: impl FnOnce() -> Option<Pixmap>) -> Option<Pixmap> {
    let (w, h) = (layout.width, layout.height);
    let mut under = Pixmap::new(w, h)?;
    paint_fill(&mut under, layout, s, picture(s).as_ref(), None, Transform::identity());
    if let Some(blurred) = shadow() {
        let blurred = blurred.data();
        in_bands(&mut under, |band, top, rows| {
            if let Some(part) = PixmapRef::from_bytes(&blurred[(top * w * 4) as usize..][..(rows * w * 4) as usize], w, rows) {
                band.draw_pixmap(0, 0, part, &PixmapPaint::default(), Transform::identity(), None);
            }
        });
    }
    if let Some(path) = rounded(layout.frame_box, s.corner_radius) {
        let mut paint = Paint::default();
        paint.set_color(color(corner_color));
        paint.anti_alias = true;
        under.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
    Some(under)
}

/// A piece of the frame drawn over the image, with its top-left corner at `(x, y)` in output pixels.
pub struct CornerPatch {
    pub x: i32,
    pub y: i32,
    pub pixmap: Pixmap,
}

/// The pieces of the frame that cover the image where the rounded box cuts its corners off: the checkerboard, the
/// fill and the shadow, outside the box and inside the viewport. There are none when the padding is at least the
/// corner radius. The editor draws the rest of the frame on the GPU and these over the image, so a change to the
/// frame redraws only these few small pieces on the CPU.
pub fn corner_patches(layout: &Layout, s: &Settings, backdrop: Option<(Rgba8, Rgba8)>) -> Vec<CornerPatch> {
    let r = box_radius(layout, s);
    let (b, vp) = (layout.frame_box, layout.viewport);
    if r <= 0.0 {
        return Vec::new();
    }
    let Some(path) = rounded(b, s.corner_radius) else { return Vec::new() };
    let shadow = shadow(layout, s);
    let squares = [
        Rect::new(b.left, b.top, b.left + r, b.top + r),
        Rect::new(b.right - r, b.top, b.right, b.top + r),
        Rect::new(b.left, b.bottom - r, b.left + r, b.bottom),
        Rect::new(b.right - r, b.bottom - r, b.right, b.bottom),
    ];
    let mut out = Vec::new();
    let mut fill_picture = None;
    for sq in squares {
        let (l, t, rt, bt) = (sq.left.max(vp.left), sq.top.max(vp.top), sq.right.min(vp.right), sq.bottom.min(vp.bottom));
        if rt <= l || bt <= t {
            continue;
        }
        let (x0, y0) = (l.floor() as i32, t.floor() as i32);
        let (pw, ph) = ((rt.ceil() as i32 - x0).max(1) as u32, (bt.ceil() as i32 - y0).max(1) as u32);
        let Some(mut patch) = Pixmap::new(pw, ph) else { continue };
        let to_patch = Transform::from_translate(-x0 as f32, -y0 as f32);
        // The whole picture, made ready once for all the pieces.
        let picture = fill_picture.get_or_insert_with(|| picture(s));
        paint_fill(&mut patch, layout, s, picture.as_ref(), backdrop, to_patch);
        if let Some(sh) = shadow {
            let c = sh.color;
            for (i, p) in patch.pixels_mut().iter_mut().enumerate() {
                let (px, py) = ((i as u32 % pw) as f32, (i as u32 / pw) as f32);
                let a = sh.coverage(x0 as f32 + px + 0.5, y0 as f32 + py + 0.5) * c.a as f32 / 255.0;
                let keep = 1.0 - a;
                let alpha = (255.0 * a + p.alpha() as f32 * keep).round().clamp(0.0, 255.0) as u8;
                let mix = |src: u8, dst: u8| ((src as f32 * a + dst as f32 * keep).round().clamp(0.0, 255.0) as u8).min(alpha);
                *p = tiny_skia::PremultipliedColorU8::from_rgba(mix(c.r, p.red()), mix(c.g, p.green()), mix(c.b, p.blue()), alpha).unwrap_or(*p);
            }
        }
        // Keep what lies outside the box and inside the viewport.
        let (Some(mut inside), Some(mut in_vp)) = (tiny_skia::Mask::new(pw, ph), tiny_skia::Mask::new(pw, ph)) else { continue };
        inside.fill_path(&path, FillRule::Winding, true, to_patch);
        if let Some(v) = tiny_skia::Rect::from_ltrb(vp.left, vp.top, vp.right, vp.bottom) {
            in_vp.fill_path(&PathBuilder::from_rect(v), FillRule::Winding, false, to_patch);
        }
        for ((p, a), v) in patch.pixels_mut().iter_mut().zip(inside.data()).zip(in_vp.data()) {
            let k = (255 - *a as u32) * *v as u32;
            let f = |c: u8| ((c as u32 * k + 32512) / 65025) as u8;
            *p = tiny_skia::PremultipliedColorU8::from_rgba(f(p.red()), f(p.green()), f(p.blue()), f(p.alpha())).unwrap_or(tiny_skia::PremultipliedColorU8::TRANSPARENT);
        }
        out.push(CornerPatch { x: x0, y: y0, pixmap: patch });
    }
    out
}


/// The result of a scoped thread, with its panic passed on.
fn join<T>(handle: std::thread::ScopedJoinHandle<'_, T>) -> T {
    handle.join().unwrap_or_else(|e| std::panic::resume_unwind(e))
}

/// Runs `f(band, first_row, rows)` over bands of rows of `target` on the render pool. Each band is drawn as one
/// draw of the whole pixmap would draw those rows when nothing in it is cut at a band's edge: whole-pixel offsets and
/// rectangles that span the pixmap. A pixmap that tiny-skia tiles (over 8191 pixels a side) is one band.
fn in_bands(target: &mut Pixmap, f: impl Fn(&mut PixmapMut, u32, u32) + Sync) {
    let (w, h) = (target.width(), target.height());
    let pixels = if w > 8191 || h > 8191 { 0 } else { w as usize * h as usize };
    par_bands(target.data_mut(), w as usize * 4, h as usize, pixels, |top, rows| {
        let n = (rows.len() / (w as usize * 4)) as u32;
        if let Some(mut band) = PixmapMut::from_bytes(rows, w, n) {
            f(&mut band, top as u32, n);
        }
    });
}

/// Where the image shows: the viewport inside the rounded box.
fn hole_mask(layout: &Layout, s: &Settings) -> Option<tiny_skia::Mask> {
    let (w, h) = (layout.width, layout.height);
    let path = rounded(layout.frame_box, s.corner_radius)?;
    let vp = tiny_skia::Rect::from_ltrb(layout.viewport.left, layout.viewport.top, layout.viewport.right, layout.viewport.bottom)?;
    let mut hole = tiny_skia::Mask::new(w, h)?;
    hole.fill_path(&path, FillRule::Winding, true, Transform::identity());
    let mut vmask = tiny_skia::Mask::new(w, h)?;
    vmask.fill_path(&PathBuilder::from_rect(vp), FillRule::Winding, false, Transform::identity());
    for (a, b) in hole.data_mut().iter_mut().zip(vmask.data().iter()) {
        *a = ((*a as u16 * *b as u16 + 127) / 255) as u8;
    }
    Some(hole)
}
/// The flattened `image` in its background frame, as exported (`GetSnapshot` with the background on). `source` is
/// the image without annotations, for the smart padding border and the corner color.
pub fn compose(image: &RgbaImage, source: &RgbaImage, s: &Settings) -> RgbaImage {
    let insets = if s.smart_padding { smart_insets(source) } else { (0, 0, 0, 0) };
    let layout = layout(image.width(), image.height(), insets, s);
    let corner = source.get_pixel_checked(0, 0).map(|p| Rgba8 { r: p.0[0], g: p.0[1], b: p.0[2], a: p.0[3] }).unwrap_or(Rgba8::TRANSPARENT);
    // The shadow, and the image with where it shows, are made on threads of their own while the fill is drawn: none
    // depends on another, so the result is the same as making them one after another.
    let parts = std::thread::scope(|scope| {
        let shadow = scope.spawn(|| shadow_layer(&layout, s));
        let picture = scope.spawn(|| (crate::effects::pixmap_from_rgba(image.width().max(1), image.height().max(1), image.as_raw()), hole_mask(&layout, s)));
        let under = under(&layout, s, corner, || join(shadow));
        under.map(|under| (under, join(picture)))
    });
    let Some((mut under, (img, clip))) = parts else { return image.clone() };
    if let Some(img) = img {
        let (x, y) = layout.image_origin;
        let paint = PixmapPaint { quality: FilterQuality::Nearest, ..Default::default() };
        if x.fract() == 0.0 && y.fract() == 0.0 {
            // At a whole-pixel offset, every band samples the same image pixels one draw would.
            let (w, h) = (under.width(), under.height());
            in_bands(&mut under, |band, top, rows| {
                let part;
                let mask = match &clip {
                    Some(m) if rows < h => {
                        part = Mask::from_vec(m.data()[(top * w) as usize..][..(rows * w) as usize].to_vec(), IntSize::from_wh(w, rows).unwrap());
                        part.as_ref()
                    }
                    whole => whole.as_ref(),
                };
                if clip.is_none() || mask.is_some() {
                    band.draw_pixmap(0, 0, img.as_ref(), &paint, Transform::from_translate(x, y - top as f32), mask);
                }
            });
        } else {
            under.draw_pixmap(0, 0, img.as_ref(), &paint, Transform::from_translate(x, y), clip.as_ref());
        }
    }
    RgbaImage::from_raw(under.width(), under.height(), crate::effects::rgba_from_pixmap(&under)).unwrap_or_else(|| image.clone())
}

/// The gradient presets (`BuildGradientPresets`): name and the two colors.
pub const GRADIENT_PRESETS: &[(&str, u32, u32)] = &[
    ("Sunset Glow", 0xFF7E5F, 0xFEB47B),
    ("Ocean Breeze", 0x2193B0, 0x6DD5ED),
    ("Skyline", 0x00C6FF, 0x0072FF),
    ("Peach Bloom", 0xED4264, 0xFFEDBC),
    ("Mint Fresh", 0x11998E, 0x38EF7D),
    ("Royal Blue", 0x396AFC, 0x2948FF),
    ("Warm Flame", 0xFF9A9E, 0xFAD0C4),
    ("Coral Candy", 0xFF9966, 0xFF5E62),
    ("Mango", 0xFFE259, 0xFFA751),
    ("Violet Dream", 0x4776E6, 0x8E54E9),
    ("Ruby Fire", 0xDD2476, 0xFF512F),
    ("Aqua Marine", 0x1A2980, 0x26D0CE),
    ("Instagram", 0x833AB4, 0xFD1D1D),
    ("Aurora Green", 0x00F260, 0x0575E6),
    ("Citrus Pop", 0xF7971E, 0xFFD200),
    ("Arctic Sky", 0x74EBD5, 0x9FACE6),
    ("Cherry Rush", 0xEB3349, 0xF45C43),
    ("Lavender Sky", 0xE0C3FC, 0x8EC5FC),
    ("Midnight City", 0x232526, 0x414345),
    ("Deep Space", 0x000428, 0x004E92),
    ("Lagoon", 0x43C6AC, 0x191654),
    ("Rose Gold", 0xEECDA3, 0xEF629F),
    ("Emerald Water", 0x348F50, 0x56B4D3),
    ("Lemon Lime", 0x56AB2F, 0xA8E063),
    ("Pink Haze", 0xEC008C, 0xFC6767),
    ("Slate", 0xBDC3C7, 0x2C3E50),
    ("Carbon Steel", 0x485563, 0x29323C),
    ("Purple Bliss", 0x8E2DE2, 0x4A00E0),
    ("Ember", 0xCB2D3E, 0xEF473A),
    ("Soft Lilac", 0xC471F5, 0xFA71CD),
    ("Blue Hour", 0x355C7D, 0x6C5B7B),
    ("Golden Hour", 0xF3904F, 0xFFD194),
    ("Watermelon", 0xFF5F6D, 0xFFC371),
    ("Sea Foam", 0x4CB8C4, 0x3CD3AD),
    ("Twilight Plum", 0x41295A, 0x2F0743),
    ("Candy Grape", 0xB24592, 0xF15F79),
    ("Fresh Mint", 0x76B852, 0x8DC26F),
    ("Polar Night", 0x283048, 0x859398),
    ("Tropical Sun", 0xF6D365, 0xFDA085),
    ("Blue Raspberry", 0x00B4DB, 0x0083B0),
    ("Rosewater", 0xE55D87, 0x5FC3E4),
    ("Copper Glow", 0xB79891, 0x94716B),
    ("Aurora Violet", 0x654EA3, 0xEAAFC8),
    ("Apple Mint", 0x5A3F37, 0x2C7744),
    ("Sunrise Peach", 0xF857A6, 0xFF5858),
    ("Iceberg", 0xC9FFBF, 0xFFAFBD),
    ("Nightfall", 0x141E30, 0x243B55),
    ("Electric Cyan", 0x0575E6, 0x00F260),
    ("Velvet Rose", 0xDA4453, 0x89216B),
    ("Desert Sand", 0xBA8B02, 0x181818),
    ("Cosmic Fusion", 0xFF00CC, 0x333399),
    ("Deep Ocean", 0x360033, 0x0B8793),
    ("Northern Lights", 0x43E97B, 0x38F9D7),
    ("Neon Glow", 0x4FACFE, 0x00F2FE),
    ("Burning Orange", 0xFF416C, 0xFF4B2B),
    ("Mystic Purple", 0x9D50BB, 0x6E48AA),
    ("Golden Sunset", 0xF12711, 0xF5AF19),
    ("Midnight Dark", 0x2C3E50, 0x3498DB),
    ("Cool Sky", 0x2980B9, 0x6DD5FA),
    ("Purple Love", 0xCC2B5E, 0x753A88),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        Settings { margin: 80.0, padding: 40.0, smart_padding: true, corner_radius: 20.0, shadow_radius: 30.0, shadow_color: Rgba8::argb(0x80000000), ratio: None, fill: Fill::Color(Rgba8::rgb(0x222222)) }
    }

    #[test]
    fn the_shadow_is_blurred_as_avalonia_blurs_a_box_shadow() {
        // `CreateCanvasShadow` with the default radius 30: `SkBlurRadiusToSigma(30)` = 0.288675 x 30 + 0.5.
        let s = settings();
        let sh = shadow(&layout(100, 50, (0, 0, 0, 0), &s), &s).unwrap();
        assert!((sh.sigma - 9.160_25).abs() < 1e-3, "{}", sh.sigma);
        assert_eq!(box_shadow_sigma(0.0), 0.0);
    }

    #[test]
    fn the_shadow_falls_ten_image_pixels() {
        // `CanvasShadowOffsetY`, in the output's pixels as C#'s export draws it; the editor draws the same geometry
        // scaled with the zoom (D259).
        let s = settings();
        let l = layout(100, 50, (0, 0, 0, 0), &s);
        let sh = shadow(&l, &s).unwrap();
        let b = l.frame_box;
        assert_eq!(sh.rect, Rect::new(b.left, b.top + 10.0, b.right, b.bottom + 10.0));
    }

    #[test]
    fn smart_insets_find_the_uniform_border() {
        let mut img = RgbaImage::from_pixel(100, 80, image::Rgba([250, 250, 250, 255]));
        for y in 10..60 {
            for x in 20..70 {
                img.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
            }
        }
        assert_eq!(smart_insets(&img), (20, 10, 30, 20));
        // Close to the corner color is still border.
        img.put_pixel(5, 5, image::Rgba([230, 230, 230, 255]));
        assert_eq!(smart_insets(&img), (20, 10, 30, 20));
        assert_eq!(smart_insets(&RgbaImage::from_pixel(10, 10, image::Rgba([1, 2, 3, 255]))), (0, 0, 0, 0));
    }

    #[test]
    fn layout_adds_padding_margin_and_ratio() {
        let s = settings();
        let l = layout(100, 50, (0, 0, 0, 0), &s);
        assert_eq!((l.width, l.height), (100 + 80 + 160, 50 + 80 + 160));
        assert_eq!(l.viewport, Rect::new(120.0, 120.0, 220.0, 170.0));
        assert_eq!(l.image_origin, (120.0, 120.0));
        // Smart padding crops the viewport and moves the image.
        let l = layout(100, 50, (10, 5, 20, 0), &s);
        assert_eq!(l.viewport, Rect::new(120.0, 120.0, 190.0, 165.0));
        assert_eq!(l.image_origin, (110.0, 115.0));
        // 1:1 adds height to a wide image: (100 + 160) x (50 + 160) needs 25 more on top and bottom.
        let l = layout(100, 50, (0, 0, 0, 0), &Settings { ratio: Some(1.0), ..s });
        assert_eq!((l.width, l.height), (340, 340));
        assert_eq!(l.viewport.top, 145.0);
    }

    #[test]
    fn compose_puts_the_image_in_its_frame() {
        let s = Settings { shadow_radius: 0.0, padding: 10.0, margin: 20.0, smart_padding: false, ..settings() };
        let img = RgbaImage::from_pixel(40, 30, image::Rgba([0, 200, 0, 255]));
        let out = compose(&img, &img, &s);
        assert_eq!(out.dimensions(), (40 + 20 + 40, 30 + 20 + 40));
        // The fill, the padding in the corner color, the image.
        assert_eq!(out.get_pixel(2, 2).0, [0x22, 0x22, 0x22, 255]);
        assert_eq!(out.get_pixel(25, 50).0, [0, 200, 0, 255]);
        assert_eq!(out.get_pixel(50, 45).0, [0, 200, 0, 255]);
        // A rounded corner of the box shows the fill.
        assert_eq!(out.get_pixel(20, 20).0, [0x22, 0x22, 0x22, 255]);
    }

    #[test]
    fn analytic_shadow_matches_the_blurred_shadow() {
        // The GPU's closed-form shadow against the exported one (the box filled and blurred on the CPU).
        let s = Settings { padding: 0.0, margin: 60.0, smart_padding: false, corner_radius: 20.0, shadow_radius: 30.0, fill: Fill::Transparent, ..settings() };
        let l = layout(200, 120, (0, 0, 0, 0), &s);
        let sh = shadow(&l, &s).unwrap();
        let mut mask = Pixmap::new(l.width, l.height).unwrap();
        let mut paint = Paint::default();
        paint.set_color(tiny_skia::Color::BLACK);
        paint.anti_alias = true;
        mask.fill_path(&rounded(sh.rect, sh.corner_radius).unwrap(), &paint, FillRule::Winding, Transform::identity(), None);
        let blurred = gaussian_blur(&mask, sh.sigma);
        let w = l.width;
        for (x, y) in [(40, 40), (60, 200), (150, 30), (300, 150), (20, 230), (160, 120), (310, 60)] {
            let cpu = blurred.pixels()[(y * w + x) as usize].alpha() as f32 / 255.0;
            let gpu = sh.coverage(x as f32 + 0.5, y as f32 + 0.5);
            assert!((cpu - gpu).abs() < 0.06, "at ({x}, {y}): blurred {cpu}, analytic {gpu}");
        }
    }

    #[test]
    fn corner_patches_cover_the_cut_corners_of_the_image() {
        let s = Settings { padding: 0.0, margin: 20.0, smart_padding: false, corner_radius: 16.0, shadow_radius: 0.0, ..settings() };
        let l = layout(100, 80, (0, 0, 0, 0), &s);
        let patches = corner_patches(&l, &s, None);
        assert_eq!(patches.len(), 4);
        let tl = &patches[0];
        assert_eq!((tl.x, tl.y, tl.pixmap.width(), tl.pixmap.height()), (20, 20, 16, 16));
        // The very corner shows the fill, the inside of the arc is left to the image.
        let px = |x: u32, y: u32| tl.pixmap.pixel(x, y).unwrap();
        assert_eq!((px(0, 0).red(), px(0, 0).alpha()), (0x22, 255));
        assert_eq!(px(15, 15).alpha(), 0);
        // The padding covers the arc: nothing to patch.
        let padded = Settings { padding: 16.0, ..s.clone() };
        assert!(corner_patches(&layout(100, 80, (0, 0, 0, 0), &padded), &padded, None).is_empty());
        assert!(corner_patches(&l, &Settings { corner_radius: 0.0, ..s }, None).is_empty());
    }

    #[test]
    fn rounded_corners_clip_the_image_without_padding() {
        let s = Settings { shadow_radius: 0.0, padding: 0.0, margin: 10.0, smart_padding: false, corner_radius: 10.0, fill: Fill::Transparent, ..settings() };
        let img = RgbaImage::from_pixel(40, 40, image::Rgba([255, 0, 0, 255]));
        let out = compose(&img, &img, &s);
        assert_eq!(out.get_pixel(10, 10).0[3], 0, "the image's corner is cut");
        assert_eq!(out.get_pixel(30, 30).0, [255, 0, 0, 255]);
    }

    #[test]
    fn each_picture_layout_places_the_picture_as_its_image_brush_does() {
        let s = Settings { margin: 40.0, padding: 0.0, smart_padding: false, corner_radius: 0.0, shadow_radius: 0.0, ..settings() };
        // A 20 x 20 image in a 40px margin: a 100 x 100 output.
        let l = layout(20, 20, (0, 0, 0, 0), &s);
        assert_eq!((l.width, l.height), (100, 100));
        let place = |w, h, m| picture_placement(&l, w, h, m);
        let p = |x: f32, y: f32, sx: f32, sy: f32, tiled: bool| PicturePlacement { x, y, scale_x: sx, scale_y: sy, tiled };
        assert_eq!(place(50, 25, PictureLayout::Fill), p(-50.0, 0.0, 4.0, 4.0, false));
        assert_eq!(place(50, 25, PictureLayout::Fit), p(0.0, 25.0, 2.0, 2.0, false));
        assert_eq!(place(50, 25, PictureLayout::Stretch), p(0.0, 0.0, 2.0, 4.0, false));
        assert_eq!(place(50, 25, PictureLayout::Center), p(25.0, 37.5, 1.0, 1.0, false));
        assert_eq!(place(50, 25, PictureLayout::Tile), p(0.0, 0.0, 1.0, 1.0, true));
        assert_eq!(place(50, 25, PictureLayout::Fit).covered(&l, 50, 25), Some((0.0, 25.0, 100.0, 75.0)));
        assert_eq!(place(500, 250, PictureLayout::Center).covered(&l, 500, 250), Some((0.0, 0.0, 100.0, 100.0)));

        // Left half blue, right half green, so where each picture pixel lands shows.
        let halves = |w: u32, h: u32| Arc::new(RgbaImage::from_fn(w, h, |x, _| if x < w / 2 { image::Rgba([0, 0, 255, 255]) } else { image::Rgba([0, 255, 0, 255]) }));
        let (blue, green, clear) = ([0, 0, 255, 255], [0, 255, 0, 255], [0, 0, 0, 0]);
        let img = RgbaImage::from_pixel(20, 20, image::Rgba([255, 0, 0, 255]));
        let draw = |picture: Arc<RgbaImage>, mode| compose(&img, &img, &Settings { fill: Fill::Image(picture, mode), ..s.clone() });

        // Fit: 2:1 at twice its size, 25px clear above and below.
        let out = draw(halves(50, 25), PictureLayout::Fit);
        assert_eq!(out.get_pixel(5, 10).0, clear);
        assert_eq!(out.get_pixel(5, 30).0, blue);
        assert_eq!(out.get_pixel(95, 70).0, green);
        assert_eq!(out.get_pixel(95, 90).0, clear);
        // Center: at its own size in the middle, clear around it.
        let out = draw(halves(80, 80), PictureLayout::Center);
        assert_eq!(out.get_pixel(5, 5).0, clear);
        assert_eq!(out.get_pixel(15, 15).0, blue);
        assert_eq!(out.get_pixel(85, 85).0, green);
        assert_eq!(out.get_pixel(95, 50).0, clear);
        // Tile: repeated from the top-left corner at its own size.
        let out = draw(halves(30, 30), PictureLayout::Tile);
        for (x, c) in [(1, blue), (16, green), (31, blue), (46, green), (61, blue), (91, blue), (99, blue)] {
            assert_eq!(out.get_pixel(x, 95).0, c, "x {x}");
        }
        // Stretch: across the whole output whatever its shape.
        let out = draw(halves(10, 40), PictureLayout::Stretch);
        assert_eq!(out.get_pixel(5, 5).0, blue);
        assert_eq!(out.get_pixel(95, 95).0, green);
        // The image stays on top in every layout.
        assert_eq!(out.get_pixel(50, 50).0, [255, 0, 0, 255]);
    }

    /// `compose` as it was before it drew on several threads: the fill, then the shadow, then the image, each drawn in
    /// one piece, and the colors converted one pixel after another.
    fn compose_in_one_piece(image: &RgbaImage, source: &RgbaImage, s: &Settings) -> RgbaImage {
        let insets = if s.smart_padding { smart_insets(source) } else { (0, 0, 0, 0) };
        let layout = layout(image.width(), image.height(), insets, s);
        let corner = source.get_pixel_checked(0, 0).map(|p| Rgba8 { r: p.0[0], g: p.0[1], b: p.0[2], a: p.0[3] }).unwrap_or(Rgba8::TRANSPARENT);
        let (w, h) = (layout.width, layout.height);
        let mut under = Pixmap::new(w, h).unwrap();
        paint_fill(&mut under, &layout, s, picture(s).as_ref(), None, Transform::identity());
        let box_path = rounded(layout.frame_box, s.corner_radius);
        if let (Some(sh), Some(path)) = (shadow(&layout, s), &box_path) {
            let mut shadow = Pixmap::new(w, h).unwrap();
            let mut paint = Paint::default();
            paint.set_color(color(sh.color));
            paint.anti_alias = true;
            shadow.fill_path(path, &paint, FillRule::Winding, Transform::from_translate(0.0, SHADOW_OFFSET_Y), None);
            let blurred = gaussian_blur(&shadow, sh.sigma);
            under.draw_pixmap(0, 0, blurred.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        }
        if let Some(path) = &box_path {
            let mut paint = Paint::default();
            paint.set_color(color(corner));
            paint.anti_alias = true;
            under.fill_path(path, &paint, FillRule::Winding, Transform::identity(), None);
        }
        let mut img = Pixmap::new(image.width(), image.height()).unwrap();
        for (dst, p) in img.pixels_mut().iter_mut().zip(image.pixels()) {
            *dst = tiny_skia::ColorU8::from_rgba(p.0[0], p.0[1], p.0[2], p.0[3]).premultiply();
        }
        let clip = hole_mask(&layout, s);
        let t = Transform::from_translate(layout.image_origin.0, layout.image_origin.1);
        under.draw_pixmap(0, 0, img.as_ref(), &PixmapPaint { quality: FilterQuality::Nearest, ..Default::default() }, t, clip.as_ref());
        let mut out = Vec::new();
        for p in under.pixels() {
            let c = p.demultiply();
            out.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
        }
        RgbaImage::from_raw(w, h, out).unwrap()
    }

    #[test]
    fn compose_is_what_drawing_in_one_piece_gives() {
        // A screenshot with a uniform border (for smart padding) and see-through pixels, large enough that the frame
        // is drawn in bands on the pool.
        let (w, h) = (620u32, 430u32);
        let image = RgbaImage::from_fn(w, h, |x, y| {
            if x < 23 || y < 17 || x >= w - 31 || y >= h - 9 {
                image::Rgba([240, 240, 240, 255])
            } else {
                let a = if (x / 7 + y / 5) % 6 == 0 { ((x * 3 + y) % 256) as u8 } else { 255 };
                image::Rgba([(x * 7 % 256) as u8, (y * 13 % 256) as u8, ((x ^ y) % 256) as u8, a])
            }
        });
        let see_through_corner = RgbaImage::from_fn(w, h, |x, y| image::Rgba([90, (x % 256) as u8, (y % 256) as u8, if x < 5 && y < 5 { 100 } else { 255 }]));
        let picture = Arc::new(RgbaImage::from_fn(37, 23, |x, y| image::Rgba([(x * 6) as u8, (y * 11) as u8, 128, 255])));
        let fills = [
            Fill::Transparent,
            Fill::Color(Rgba8::rgb(0x222222)),
            Fill::Color(Rgba8::argb(0x80336699)),
            Fill::Gradient(Rgba8::rgb(0xFF7E5F), Rgba8::argb(0xC0FEB47B)),
            Fill::Image(picture.clone(), PictureLayout::Fill),
            Fill::Image(picture.clone(), PictureLayout::Fit),
            Fill::Image(picture, PictureLayout::Tile),
        ];
        let shadows = [Rgba8::argb(0x80000000), Rgba8::argb(0xC0336699), Rgba8::argb(0xFF777777)];
        let base = Settings { margin: 0.0, padding: 0.0, smart_padding: false, corner_radius: 0.0, shadow_radius: 0.0, shadow_color: shadows[0], ratio: None, fill: Fill::Transparent };
        let mut cases = vec![
            // Nothing around the image: it lands at (0, 0).
            base.clone(),
            Settings { shadow_radius: 20.0, ..base.clone() },
            // Boxes too wide for 16-bit blur sums.
            Settings { margin: 40.0, padding: 10.0, corner_radius: 30.0, shadow_radius: 300.0, fill: fills[3].clone(), ..base.clone() },
            // A shadow larger than the margin, cut by the output's edge.
            Settings { margin: 8.0, corner_radius: 400.0, shadow_radius: 60.0, shadow_color: shadows[1], ..base },
        ];
        // Settings picked from the lists below by a fixed sequence, so every value meets several others.
        let mut seed = 12345u32;
        let mut pick = |n: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) as usize % n
        };
        for _ in 0..28 {
            cases.push(Settings {
                margin: [0.0, 30.0, 17.5, 80.0][pick(4)],
                padding: [0.0, 12.0, 3.25][pick(3)],
                smart_padding: pick(2) == 0,
                corner_radius: [0.0, 25.0, 400.0][pick(3)],
                shadow_radius: [0.0, 20.0, 45.0][pick(3)],
                shadow_color: shadows[pick(3)],
                ratio: [None, Some(1.0), Some(16.0 / 9.0), Some(0.6)][pick(4)],
                fill: fills[pick(fills.len())].clone(),
            });
        }
        for (i, s) in cases.iter().enumerate() {
            for source in [&image, &see_through_corner] {
                let expected = compose_in_one_piece(source, source, s);
                let got = compose(source, source, s);
                assert_eq!(got.dimensions(), expected.dimensions(), "case {i}: {s:?}");
                let differ = got.pixels().zip(expected.pixels()).filter(|(a, b)| a != b).count();
                assert_eq!(differ, 0, "case {i}: {differ} pixels differ, {s:?}");
            }
        }
    }
}
