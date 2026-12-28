//! The Manipulations effects (`ShareX.ImageEffectsLib/Manipulations`): crops, canvases, resizes and transforms from
//! `SkiaImageHelpers`, drawn as SkiaSharp draws them (`SkiaDrawing.DrawImage` picks a plain copy for a same-size,
//! whole-pixel draw and Mitchell cubic sampling for anything else).

use crate::{Px, apply_aspect_ratio, round_f32};
use image::{Rgba, RgbaImage};
use sharex_core::image_effects::{Margins, PresetEffect};
use sharex_imaging::effects::skia::{filled_pixmap, from_pixmap, to_pixmap};
use tiny_skia::{FilterQuality, Paint, PathBuilder, Pattern, Pixmap, SpreadMode, Transform};

/// `ImageSides` (the `AnchorStyles` flags `AutoCrop.Sides` stores).
const SIDE_TOP: i64 = 1;
const SIDE_BOTTOM: i64 = 2;
const SIDE_LEFT: i64 = 4;
const SIDE_RIGHT: i64 = 8;

// ---------------------------------------------------------------------------------------------------------------------
// Skia drawing

/// The `w` x `h` image rectangle mapped through `matrix`, as a path.
fn image_quad(w: f32, h: f32, matrix: Transform) -> Option<tiny_skia::Path> {
    let mut pb = PathBuilder::new();
    for (i, &(x, y)) in [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)].iter().enumerate() {
        let mut p = tiny_skia::Point::from_xy(x, y);
        matrix.map_point(&mut p);
        if i == 0 {
            pb.move_to(p.x, p.y);
        } else {
            pb.line_to(p.x, p.y);
        }
    }
    pb.close();
    pb.finish()
}

/// Draws all of `src` through `matrix` (image space to the target) with `SKCubicResampler.Mitchell`
/// (`SkiaImageHelpers.HighQualitySampling`), source over, without antialiasing (SkiaSharp's `DrawImage` with no
/// paint): a pixel is covered when its center is inside the transformed rectangle, and samples outside the image
/// repeat its edge pixels. Skia keeps cubic sampling under a translate-only matrix, where it still blends
/// neighbours, but tiny-skia switches to the nearest pixel then, so a translate gets a scale one float step below
/// 1, which moves no sample by a measurable amount.
fn draw_image(target: &mut Pixmap, src: &Pixmap, matrix: Transform) {
    let Some(path) = image_quad(src.width() as f32, src.height() as f32, matrix) else { return };
    let mut shader_matrix = matrix;
    if matrix.is_identity() || matrix.is_translate() {
        shader_matrix.sx = 1.0 - f32::EPSILON / 2.0;
    }
    let paint = Paint {
        shader: Pattern::new(src.as_ref(), SpreadMode::Pad, FilterQuality::Bicubic, 1.0, shader_matrix),
        anti_alias: false,
        ..Default::default()
    };
    target.fill_path(&path, &paint, tiny_skia::FillRule::Winding, Transform::identity(), None);
}

/// `SkiaDrawing.DrawImage(canvas, bitmap, x, y, width, height)` on a canvas with no transform: a same-size draw at
/// a whole-pixel offset is a plain copy (`DrawBitmap`), anything else Mitchell cubic sampling.
fn draw_image_rect(target: &mut Pixmap, src: &Pixmap, x: f32, y: f32, width: f32, height: f32) {
    let (sw, sh) = (src.width() as f32, src.height() as f32);
    if sw == width && sh == height && x == x.trunc() && y == y.trunc() {
        target.draw_pixmap(x as i32, y as i32, src.as_ref(), &tiny_skia::PixmapPaint::default(), Transform::identity(), None);
        return;
    }
    draw_image(target, src, Transform::from_row(width / sw, 0.0, 0.0, height / sh, x, y));
}

/// `SkiaImageHelpers.CropBitmap`: `None` for an empty rectangle or one not inside the image.
fn crop_bitmap(src: &RgbaImage, x: i32, y: i32, w: i32, h: i32) -> Option<RgbaImage> {
    let (iw, ih) = (src.width() as i64, src.height() as i64);
    let (x, y, w, h) = (x as i64, y as i64, w as i64, h as i64);
    if w <= 0 || h <= 0 || x < 0 || y < 0 || x + w > iw || y + h > ih {
        return None;
    }
    Some(image::imageops::crop_imm(src, x as u32, y as u32, w as u32, h as u32).to_image())
}

/// `ResizeImage(source, width, height)` with `HighQualityBicubic`: the source itself at its own size or below
/// 1 x 1, else drawn onto the new size with Mitchell cubic sampling.
fn resize_image(src: RgbaImage, width: i32, height: i32) -> RgbaImage {
    if width < 1 || height < 1 || (src.width() as i32 == width && src.height() as i32 == height) {
        return src;
    }
    let mut out = filled_pixmap(width as u32, height as u32, [0; 4]);
    let pm = to_pixmap(&src);
    let m = Transform::from_scale(width as f32 / src.width() as f32, height as f32 / src.height() as f32);
    draw_image(&mut out, &pm, m);
    from_pixmap(&out)
}

/// `ResizeImage(source, width, height, allowEnlarge, centerImage, backColor)`: the source fitted into the new
/// size (never enlarged unless `allow_enlarge`), centered on `back_color`.
fn resize_image_fit(src: &RgbaImage, width: i32, height: i32, allow_enlarge: bool, center: bool, back_color: Px) -> RgbaImage {
    let (sw, sh) = (src.width() as f64, src.height() as f64);
    let mut scale = (width as f64 / sw).min(height as f64 / sh);
    if !allow_enlarge {
        scale = scale.min(1.0);
    }
    let rw = ((sw * scale) as i32).max(1);
    let rh = ((sh * scale) as i32).max(1);
    let x = if center { (width - rw) / 2 } else { 0 };
    let y = if center { (height - rh) / 2 } else { 0 };
    let mut out = filled_pixmap(width.max(1) as u32, height.max(1) as u32, back_color);
    draw_image_rect(&mut out, &to_pixmap(src), x as f32, y as f32, rw as f32, rh as f32);
    from_pixmap(&out)
}

/// `SkiaImageHelpers.AddCanvas(img, margin, canvasColor)`: `None` for a zero margin or an empty result. The image
/// is copied at (`left`, `top`) and each positive margin filled with the color (`SKBlendMode.Src`).
fn add_canvas(img: &RgbaImage, m: Margins, color: Px) -> Option<RgbaImage> {
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    let (horizontal, vertical) = (m.left + m.right, m.top + m.bottom);
    if m.uniform() == 0 || iw + horizontal < 1 || ih + vertical < 1 {
        return None;
    }
    crate::check_size(iw as i64 + horizontal as i64, ih as i64 + vertical as i64);
    let (w, h) = (iw + horizontal, ih + vertical);
    let mut out = RgbaImage::new(w as u32, h as u32);
    image::imageops::replace(&mut out, img, m.left as i64, m.top as i64);
    if color[3] > 0 {
        let mut fill = |x: i32, y: i32, fw: i32, fh: i32| {
            for yy in y.max(0)..(y + fh).min(h) {
                for xx in x.max(0)..(x + fw).min(w) {
                    out.put_pixel(xx as u32, yy as u32, Rgba(color));
                }
            }
        };
        if m.left > 0 {
            fill(0, 0, m.left, h);
        }
        if m.top > 0 {
            fill(0, 0, w, m.top);
        }
        if m.right > 0 {
            fill(w - m.right, 0, m.right, h);
        }
        if m.bottom > 0 {
            fill(0, h - m.bottom, w, m.bottom);
        }
    }
    Some(out)
}

/// The unpremultiplied pixels `SkiaPixelBuffer` reads from a premultiplied bitmap: each color premultiplied
/// (rounded) and divided back by alpha, and no color under zero alpha.
fn skia_unpremul(c: Px) -> Px {
    match c[3] {
        0 => [0; 4],
        255 => c,
        a => {
            let af = a as f32 / 255.0;
            let scale = 1.0 / af;
            let ch = |v: u8| {
                let p = (((v as u32 * a as u32 + 128) * 257) >> 16) as f32 / 255.0;
                ((p * scale).clamp(0.0, 1.0) * 255.0 + 0.5) as u8
            };
            [ch(c[0]), ch(c[1]), ch(c[2]), a]
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The effects

/// `SkiaImageHelpers.FindAutoCropRectangle`: the rectangle (x, y, w, h) inside the border of the top-left pixel's
/// color (only its alpha when that is transparent), on the given `sides`.
fn find_auto_crop_rectangle(src: &RgbaImage, same_color_crop: bool, sides: i64) -> (i32, i32, i32, i32) {
    let (w, h) = (src.width() as i32, src.height() as i32);
    let mut crop = (0, 0, w, h);
    if sides == 0 {
        return crop;
    }
    let px: Vec<u32> = src
        .pixels()
        .map(|p| {
            let [r, g, b, a] = skia_unpremul(p.0);
            u32::from_le_bytes([b, g, r, a])
        })
        .collect();
    let at = |x: i32, y: i32| px[(y * w + x) as usize];
    let mask_of = |c: u32| if c >> 24 == 0 { 0xFF00_0000 } else { 0xFFFF_FFFF };
    let mut mask = mask_of(at(0, 0));
    let mut check = at(0, 0) & mask;

    if sides & SIDE_LEFT != 0 {
        // All pixels the same color: nothing to crop.
        let mut found = false;
        'x: for x in 0..w {
            for y in 0..h {
                if at(x, y) & mask != check {
                    crop.0 = x;
                    crop.2 -= x;
                    found = true;
                    break 'x;
                }
            }
        }
        if !found {
            return crop;
        }
    }
    if sides & SIDE_TOP != 0 {
        'y: for y in 0..h {
            for x in 0..w {
                if at(x, y) & mask != check {
                    crop.1 = y;
                    crop.3 -= y;
                    break 'y;
                }
            }
        }
    }
    if !same_color_crop {
        let c = at(w - 1, h - 1);
        mask = mask_of(c);
        check = c & mask;
    }
    if sides & SIDE_RIGHT != 0 {
        'x: for x in (0..w).rev() {
            for y in 0..h {
                if at(x, y) & mask != check {
                    crop.2 = x - crop.0 + 1;
                    break 'x;
                }
            }
        }
    }
    if sides & SIDE_BOTTOM != 0 {
        'y: for y in (0..h).rev() {
            for x in 0..w {
                if at(x, y) & mask != check {
                    crop.3 = y - crop.1 + 1;
                    break 'y;
                }
            }
        }
    }
    crop
}

/// `AutoCrop.Apply` (`SkiaImageHelpers.AutoCropImage(bmp, true, sides, padding)`): cropped to the content, with
/// `padding` pixels of the top-left pixel's color around it.
fn auto_crop(src: RgbaImage, sides: i64, padding: i32) -> RgbaImage {
    let (w, h) = (src.width() as i32, src.height() as i32);
    let rect = find_auto_crop_rectangle(&src, true, sides);
    if rect == (0, 0, w, h) {
        return src;
    }
    let Some(cropped) = crop_bitmap(&src, rect.0, rect.1, rect.2, rect.3) else { return src };
    if padding > 0 {
        let color = skia_unpremul(src.get_pixel(0, 0).0);
        return add_canvas(&cropped, Margins::all(padding), color).unwrap_or(cropped);
    }
    cropped
}

/// `Canvas.Apply`: margins (absolute or a percentage of the image's size) added around the image in a color.
fn canvas(effect: &PresetEffect, src: RgbaImage) -> RgbaImage {
    let margin = effect.margins("Margin");
    let margin = if effect.enum_name("MarginMode") == "PercentageOfCanvas" {
        let (w, h) = (src.width() as f32, src.height() as f32);
        Margins {
            left: round_f32(margin.left as f32 / 100.0 * w),
            right: round_f32(margin.right as f32 / 100.0 * w),
            top: round_f32(margin.top as f32 / 100.0 * h),
            bottom: round_f32(margin.bottom as f32 / 100.0 * h),
        }
    } else {
        margin
    };
    let c = effect.color("Color");
    add_canvas(&src, margin, c.to_array()).unwrap_or(src)
}

/// `Crop.Apply`: the margins cut off; `None` when nothing is left.
fn crop(effect: &PresetEffect, src: RgbaImage) -> Option<RgbaImage> {
    let m = effect.margins("Margin");
    if m.uniform() == 0 {
        return Some(src);
    }
    let (w, h) = (src.width() as i32, src.height() as i32);
    crop_bitmap(&src, m.left, m.top, w - (m.left + m.right), h - (m.top + m.bottom))
}

/// `Flip.Apply` (`FlipInPlace`): mirrored exactly.
fn flip(src: RgbaImage, horizontally: bool, vertically: bool) -> RgbaImage {
    let mut out = src;
    if horizontally {
        image::imageops::flip_horizontal_in_place(&mut out);
    }
    if vertically {
        image::imageops::flip_vertical_in_place(&mut out);
    }
    out
}

/// `ForceProportions.Apply`: the image cropped to, or grown with a fill color to, the proportions.
fn force_proportions(effect: &PresetEffect, src: RgbaImage) -> Option<RgbaImage> {
    let (w, h) = (src.width() as i32, src.height() as i32);
    let current_ratio = w as f32 / h as f32;
    let target_ratio = effect.int("ProportionalWidth").max(1) as f32 / effect.int("ProportionalHeight").max(1) as f32;
    let is_target_wider = target_ratio > current_ratio;
    let (mut target_w, mut target_h) = (w, h);
    match effect.enum_name("Method") {
        "Crop" => {
            let (mut left, mut top) = (0, 0);
            if is_target_wider {
                target_h = round_f32(w as f32 / target_ratio);
                top = (h - target_h) / 2;
            } else {
                target_w = round_f32(h as f32 * target_ratio);
                left = (w - target_w) / 2;
            }
            crop_bitmap(&src, left, top, target_w, target_h)
        }
        "Grow" => {
            if is_target_wider {
                target_w = round_f32(h as f32 * target_ratio);
            } else {
                target_h = round_f32(w as f32 / target_ratio);
            }
            let c = effect.color("GrowFillColor");
            Some(resize_image_fit(&src, target_w, target_h, false, true, c.to_array()))
        }
        _ => Some(src),
    }
}

/// `Resize.Apply`: to a size (a side of 0 keeps the aspect ratio), maybe only when larger or smaller.
fn resize(effect: &PresetEffect, src: RgbaImage) -> RgbaImage {
    let (width, height) = (effect.int("Width"), effect.int("Height"));
    if width <= 0 && height <= 0 {
        return src;
    }
    let (nw, nh) = apply_aspect_ratio(width, height, (src.width() as i32, src.height() as i32));
    let (w, h) = (src.width() as i32, src.height() as i32);
    match effect.enum_name("Mode") {
        "ResizeIfBigger" if w <= nw && h <= nh => return src,
        "ResizeIfSmaller" if w >= nw && h >= nh => return src,
        _ => {}
    }
    resize_image(src, nw, nh)
}

/// `SKMatrix.CreateRotationDegrees` as `SKCanvas.RotateDegrees` builds it: sine and cosine in single precision,
/// snapped to 0 within 1/4096.
fn skia_rotation(degrees: f32) -> Transform {
    let rad = degrees * (std::f32::consts::PI / 180.0);
    let snap = |v: f32| if v.abs() <= 1.0 / 4096.0 { 0.0 } else { v };
    let (s, c) = (snap(rad.sin()), snap(rad.cos()));
    Transform::from_row(c, s, -s, c, 0.0, 0.0)
}

/// `SkiaImageHelpers.RotateImage(bmp, angle, upsize, clip)`: turned about its center with Mitchell sampling, on a
/// canvas grown to hold it (`upsize`), or the input's size with the image shrunk to fit (neither) or clipped.
fn rotate_image(src: &RgbaImage, angle: f32, upsize: bool, clip: bool) -> RgbaImage {
    // An infinite angle (a huge value in the JSON) has no rotation; fail the effect rather than return 1 x 1.
    assert!(angle.is_finite(), "rotation angle {angle}");
    if angle == 0.0 {
        return src.clone();
    }
    let (ow, oh) = (src.width() as i32, src.height() as i32);
    let (mut nw, mut nh) = (ow, oh);
    let mut scale = 1.0f32;
    if upsize || !clip {
        let rad = angle as f64 * std::f64::consts::PI / 180.0;
        let (cos, sin) = (rad.cos().abs(), rad.sin().abs());
        nw = (ow as f64 * cos + oh as f64 * sin).round_ties_even() as i32;
        nh = (ow as f64 * sin + oh as f64 * cos).round_ties_even() as i32;
    }
    if !upsize && !clip {
        scale = (ow as f32 / nw as f32).min(oh as f32 / nh as f32);
        nw = ow;
        nh = oh;
    }
    let mut m = Transform::from_translate(nw as f32 / 2.0, nh as f32 / 2.0);
    if scale != 1.0 {
        m = m.pre_scale(scale, scale);
    }
    m = m.pre_concat(skia_rotation(angle)).pre_translate(-ow as f32 / 2.0, -oh as f32 / 2.0);
    if m.is_identity() {
        // `SkiaDrawing.DrawImage` copies a same-size image when the canvas has no transform (a whole turn).
        return src.clone();
    }
    let mut out = filled_pixmap(nw.max(1) as u32, nh.max(1) as u32, [0; 4]);
    draw_image(&mut out, &to_pixmap(src), m);
    from_pixmap(&out)
}

/// `SkiaImageHelpers.RoundedCorners`: the image filled into an antialiased rounded rectangle of its size (a
/// bitmap shader with the nearest pixel, so the pixels stay as they are and the corners fade).
fn rounded_corners(src: &RgbaImage, radius: i32) -> RgbaImage {
    let (iw, ih) = (src.width(), src.height());
    let (edges, rx, ry) = round_rect_edges(iw as f32, ih as f32, radius.max(0) as f32);
    let mut out = src.clone();
    if rx <= 0.0 || ry <= 0.0 {
        return out;
    }
    // Only the corner boxes have partly covered pixels: the straight sides lie on pixel edges.
    let box_of = |len: u32, r: f32| {
        let r = (r.ceil() as u32).min(len);
        (0..r).chain(len.saturating_sub(r).max(r)..len).collect::<Vec<u32>>()
    };
    let (xs, ys) = (box_of(iw, rx), box_of(ih, ry));
    for &y in &ys {
        let strips = aaa_row_strips(&edges, y as i64);
        for &x in &xs {
            let alpha = aaa_pixel_alpha(&strips, x as f64);
            let p = out.get_pixel_mut(x, y);
            *p = Rgba(blend_coverage(p.0, alpha));
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------------
// Skia's analytic antialiasing (`SkScan_AAAPath`), for the rounded rectangle's corners

/// One straight piece of an analytic edge (`SkAnalyticEdge`), in 16.16 fixed point: from (`x0`, `y0`) down to `y1`,
/// moving `slope` in x per pixel of y.
#[derive(Clone, Copy)]
struct AaaLine {
    x0: i64,
    y0: i64,
    y1: i64,
    slope: i64,
}

impl AaaLine {
    fn x_at(&self, y: i64) -> f64 {
        (self.x0 as f64 + self.slope as f64 * (y - self.y0) as f64 / 65536.0) / 65536.0
    }
}

const FIXED_ONE: i64 = 1 << 16;
const MAX_S32: i64 = i32::MAX as i64;

/// `SnapY` with the default accuracy of 2: a y rounded to a quarter pixel.
fn snap_y(y: i64) -> i64 {
    ((y + (1 << 13)) >> 14) << 14
}

/// `SkFDot6Div` (what `quick_div` approximates).
fn fdot6_div(a: i64, b: i64) -> i64 {
    (a << 16) / b
}

/// `SkAnalyticEdge::updateLine`: a piece of no height is dropped.
fn aaa_push_line(out: &mut Vec<AaaLine>, x0: i64, y0: i64, y1: i64, slope: i64) -> bool {
    if (y1 - y0) >> 10 == 0 {
        return false;
    }
    out.push(AaaLine { x0, y0, y1, slope });
    true
}

/// `SkAnalyticEdge::setLine`: the ends rounded to 1/256 pixel and y snapped to a quarter pixel.
fn aaa_line(p0: Pt, p1: Pt, out: &mut Vec<AaaLine>) {
    let fixed = |v: f32| ((v as f64 * 256.0).round_ties_even() as i64) << 8;
    let (mut x0, mut y0, mut x1, mut y1) = (fixed(p0.0), snap_y(fixed(p0.1)), fixed(p1.0), snap_y(fixed(p1.1)));
    if y0 > y1 {
        std::mem::swap(&mut x0, &mut x1);
        std::mem::swap(&mut y0, &mut y1);
    }
    let dy = (y1 - y0) >> 10;
    if dy == 0 {
        return;
    }
    aaa_push_line(out, x0, y0, y1, fdot6_div((x1 - x0) >> 10, dy));
}

/// `SkAnalyticQuadraticEdge`: the quad's points in 1/256 pixel, forward-differenced in 2^n steps (n from
/// `diff_to_shift`, at least 1), each step's end snapped to a quarter pixel in y (to a whole pixel, along the
/// step's slope, when the step is 2 pixels or more tall); a step that snaps to no height joins the next.
fn aaa_quad(q: [Pt; 3], out: &mut Vec<AaaLine>) {
    let s = |v: f32| (v * 256.0) as i64;
    let (mut x0, mut y0, x1, y1, mut x2, mut y2) = (s(q[0].0), s(q[0].1), s(q[1].0), s(q[1].1), s(q[2].0), s(q[2].1));
    if y0 > y2 {
        std::mem::swap(&mut x0, &mut x2);
        std::mem::swap(&mut y0, &mut y2);
    }
    if (y0 + 32) >> 6 == (y2 + 32) >> 6 {
        return;
    }
    let dx = ((x1 << 1) - x0 - x2) >> 2;
    let dy = ((y1 << 1) - y0 - y2) >> 2;
    let (adx, ady) = (dx.abs(), dy.abs());
    let dist = if adx > ady { adx + (ady >> 1) } else { ady + (adx >> 1) };
    let dist = ((dist + (1 << 4)) >> 5) as u32;
    let shift = (((32 - dist.leading_zeros()) >> 1) as i64).clamp(1, 6);
    let mut count = 1i64 << shift;
    let cshift = shift - 1;
    let (ax, bx) = ((x0 - x1 - x1 + x2) << 9, (x1 - x0) << 10);
    let (ay, by) = ((y0 - y1 - y1 + y2) << 9, (y1 - y0) << 10);
    let (mut qx, mut qdx, qddx) = ((x0 << 10) >> 2, (bx + (ax >> shift)) >> 2, (ax >> (shift - 1)) >> 2);
    let (mut qy, mut qdy, qddy) = ((y0 << 10) >> 2, (by + (ay >> shift)) >> 2, (ay >> (shift - 1)) >> 2);
    let last_x = (x2 << 10) >> 2;
    let last_y = snap_y((y2 << 10) >> 2);
    qy = snap_y(qy);
    let (mut snapped_x, mut snapped_y) = (qx, qy);
    while count > 0 {
        // `updateQuadratic`
        let (mut oldx, mut oldy, mut dx, mut dy) = (qx, qy, qdx, qdy);
        let (mut new_sx, mut new_sy);
        loop {
            let (newx, newy, slope);
            count -= 1;
            if count > 0 {
                newx = oldx + (dx >> cshift);
                newy = oldy + (dy >> cshift);
                if (dy >> cshift).abs() >= 2 * FIXED_ONE {
                    let diff_y = (newy - snapped_y) >> 10;
                    slope = if diff_y != 0 { fdot6_div((newx - snapped_x) >> 10, diff_y) } else { MAX_S32 };
                    new_sy = last_y.min((newy + 0x8000) & !0xFFFF);
                    new_sx = newx - ((slope * (newy - new_sy)) >> 16);
                } else {
                    new_sy = last_y.min(snap_y(newy));
                    new_sx = newx;
                    let diff_y = (new_sy - snapped_y) >> 10;
                    slope = if diff_y != 0 { fdot6_div((newx - snapped_x) >> 10, diff_y) } else { MAX_S32 };
                }
                dx += qddx;
                dy += qddy;
            } else {
                newx = last_x;
                newy = last_y;
                new_sy = newy;
                new_sx = newx;
                let diff_y = (newy - snapped_y) >> 10;
                slope = if diff_y != 0 { fdot6_div((newx - snapped_x) >> 10, diff_y) } else { MAX_S32 };
            }
            let success = slope < MAX_S32 && aaa_push_line(out, snapped_x, snapped_y, new_sy, slope);
            oldx = newx;
            oldy = newy;
            if !(count > 0 && !success) {
                break;
            }
        }
        qx = oldx;
        qy = oldy;
        qdx = dx;
        qdy = dy;
        snapped_x = new_sx;
        snapped_y = new_sy;
    }
}

/// The analytic edges Skia fills for `SKPath.AddRoundRect(new SKRect(0, 0, w, h), r, r)`, with the corner radii:
/// none for no radius (a rectangle on pixel edges needs no antialiasing); else `SkRRect` scales a radius too large
/// for the sides down (one factor for both, so the corners stay circular) and radii that fill the rectangle make an
/// oval. Each corner is a conic of weight sqrt(2)/2, split into quads as `SkAutoConicToQuads` splits it (tolerance
/// 1/4 pixel); the top and bottom sides have no height and add no edge.
fn round_rect_edges(w: f32, h: f32, r: f32) -> (Vec<AaaLine>, f32, f32) {
    if !(r > 0.0) {
        return (Vec::new(), 0.0, 0.0);
    }
    let (mut rx, mut ry) = (r, r);
    let scale = (w as f64 / (rx as f64 + rx as f64)).min(h as f64 / (ry as f64 + ry as f64));
    if scale < 1.0 {
        rx = (rx as f64 * scale) as f32;
        ry = (ry as f64 * scale) as f32;
    }
    let (rx, ry) = if rx >= w / 2.0 && ry >= h / 2.0 { (w / 2.0, h / 2.0) } else { (rx, ry) };
    // Corners clockwise from the top right: start, conic control (the box corner), end.
    let corners = [
        ((w - rx, 0.0), (w, 0.0), (w, ry)),
        ((w, h - ry), (w, h), (w - rx, h)),
        ((rx, h), (0.0, h), (0.0, h - ry)),
        ((0.0, ry), (0.0, 0.0), (rx, 0.0)),
    ];
    let mut edges = Vec::new();
    for (p0, p1, p2) in corners {
        for q in conic_to_quads([p0, p1, p2], std::f32::consts::FRAC_1_SQRT_2) {
            aaa_quad(q, &mut edges);
        }
    }
    aaa_line((w, ry), (w, h - ry), &mut edges);
    aaa_line((0.0, h - ry), (0.0, ry), &mut edges);
    (edges, rx, ry)
}

/// A horizontal strip of a pixel row between two edge pieces (`aaa_walk_edges` steps from one piece's end to the
/// next): its top and bottom in fixed point, and the left and right edges' x at both.
struct AaaStrip {
    y0: i64,
    y1: i64,
    left: (f64, f64),
    right: (f64, f64),
}

/// The strips of pixel row `row`: it is cut wherever an edge piece starts or ends inside it.
fn aaa_row_strips(edges: &[AaaLine], row: i64) -> Vec<AaaStrip> {
    let (top, bot) = (row << 16, (row + 1) << 16);
    let mut ys = vec![top, bot];
    for e in edges {
        for y in [e.y0, e.y1] {
            if y > top && y < bot {
                ys.push(y);
            }
        }
    }
    ys.sort_unstable();
    ys.dedup();
    let mut strips = Vec::new();
    for pair in ys.windows(2) {
        let (y0, y1) = (pair[0], pair[1]);
        let mut active: Vec<(f64, f64)> =
            edges.iter().filter(|e| e.y0 <= y0 && e.y1 >= y1).map(|e| (e.x_at(y0), e.x_at(y1))).collect();
        if active.len() < 2 {
            continue;
        }
        active.sort_by(|a, b| (a.0 + a.1).total_cmp(&(b.0 + b.1)));
        strips.push(AaaStrip { y0, y1, left: active[0], right: active[active.len() - 1] });
    }
    strips
}

/// A pixel's coverage in its row's strips: each strip's alpha is its height times 255, rounded (`fixed_to_alpha`),
/// times the part of the strip's pixel inside the edges; the strips' alphas add up, saturating at 255.
fn aaa_pixel_alpha(strips: &[AaaStrip], x: f64) -> u32 {
    let mut sum = 0u32;
    for s in strips {
        let (ya, yb) = (s.y0 as f64 / 65536.0, s.y1 as f64 / 65536.0);
        let quad = [(s.left.0, ya), (s.right.0, ya), (s.right.1, yb), (s.left.1, yb)];
        let area = pixel_coverage(&quad, x, ya.floor());
        let full = ((255 * (s.y1 - s.y0) + 0x8000) >> 16) as u32;
        let frac = area / (yb - ya);
        let alpha = if frac >= 1.0 - 1e-9 { full } else { (full as f64 * frac).round() as u32 };
        sum = (sum + alpha).min(255);
    }
    sum
}

/// A straight pixel drawn with `coverage` onto a transparent pixel by Skia's legacy shader blitter
/// (`SkBlendARGB32`): each premultiplied channel times `coverage + 1`, shifted down by 8.
fn blend_coverage(c: Px, coverage: u32) -> Px {
    if coverage >= 255 {
        return c;
    }
    let pm = tiny_skia::ColorU8::from_rgba(c[0], c[1], c[2], c[3]).premultiply();
    let scale = coverage + 1;
    let ch = |v: u8| ((v as u32 * scale) >> 8) as u8;
    match tiny_skia::PremultipliedColorU8::from_rgba(ch(pm.red()), ch(pm.green()), ch(pm.blue()), ch(pm.alpha())) {
        Some(p) => {
            let d = p.demultiply();
            [d.red(), d.green(), d.blue(), d.alpha()]
        }
        None => [0; 4],
    }
}

type Pt = (f32, f32);

/// `SkAutoConicToQuads::computeQuads(pts, w, 0.25)`: `SkConic::computeQuadPOW2` and `chopIntoQuadsPOW2`.
fn conic_to_quads(pts: [Pt; 3], w: f32) -> Vec<[Pt; 3]> {
    let a = w - 1.0;
    let k = a / (4.0 * (2.0 + a));
    let x = k * (pts[0].0 - 2.0 * pts[1].0 + pts[2].0);
    let y = k * (pts[0].1 - 2.0 * pts[1].1 + pts[2].1);
    let mut error = (x * x + y * y).sqrt();
    let mut pow2 = 0;
    while pow2 < 5 && error > 0.25 {
        error *= 0.25;
        pow2 += 1;
    }
    let mut quads = Vec::new();
    subdivide_conic(pts, w, pow2, &mut quads);
    quads
}

/// `SkConic::chop` at the middle, `level` times; each final conic's points are the quad.
fn subdivide_conic(p: [Pt; 3], w: f32, level: u32, out: &mut Vec<[Pt; 3]>) {
    if level == 0 {
        out.push(p);
        return;
    }
    let scale = 1.0 / (1.0 + w);
    let wp1 = (w * p[1].0, w * p[1].1);
    let m = ((p[0].0 + (wp1.0 + wp1.0) + p[2].0) * scale * 0.5, (p[0].1 + (wp1.1 + wp1.1) + p[2].1) * scale * 0.5);
    let a = ((p[0].0 + wp1.0) * scale, (p[0].1 + wp1.1) * scale);
    let b = ((wp1.0 + p[2].0) * scale, (wp1.1 + p[2].1) * scale);
    let new_w = (0.5 + w * 0.5).sqrt();
    subdivide_conic([p[0], a, m], new_w, level - 1, out);
    subdivide_conic([m, b, p[2]], new_w, level - 1, out);
}

/// The area of the pixel at (`x`, `y`) inside the polygon (Sutherland-Hodgman clipping to the pixel square).
fn pixel_coverage(poly: &[(f64, f64)], x: f64, y: f64) -> f64 {
    let mut pts: Vec<(f64, f64)> = poly.to_vec();
    let edges: [(usize, f64, bool); 4] = [(0, x, true), (0, x + 1.0, false), (1, y, true), (1, y + 1.0, false)];
    for (axis, bound, keep_greater) in edges {
        if pts.is_empty() {
            return 0.0;
        }
        let get = |p: (f64, f64)| if axis == 0 { p.0 } else { p.1 };
        let inside = |p: (f64, f64)| if keep_greater { get(p) >= bound } else { get(p) <= bound };
        let mut next = Vec::with_capacity(pts.len() + 4);
        for i in 0..pts.len() {
            let cur = pts[i];
            let prev = pts[(i + pts.len() - 1) % pts.len()];
            let (ci, pi) = (inside(cur), inside(prev));
            if ci != pi {
                let t = (bound - get(prev)) / (get(cur) - get(prev));
                next.push((prev.0 + (cur.0 - prev.0) * t, prev.1 + (cur.1 - prev.1) * t));
            }
            if ci {
                next.push(cur);
            }
        }
        pts = next;
    }
    let mut area = 0.0;
    for i in 0..pts.len() {
        let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
        area += a.0 * b.1 - b.0 * a.1;
    }
    (area / 2.0).abs().min(1.0)
}

/// `Scale.Apply`: by percentages of the size (0 keeps the aspect ratio).
fn scale(effect: &PresetEffect, src: RgbaImage) -> RgbaImage {
    let (wp, hp) = (effect.float("WidthPercentage"), effect.float("HeightPercentage"));
    if wp <= 0.0 && hp <= 0.0 {
        return src;
    }
    let width = round_f32(wp / 100.0 * src.width() as f32);
    let height = round_f32(hp / 100.0 * src.height() as f32);
    let (nw, nh) = apply_aspect_ratio(width, height, (src.width() as i32, src.height() as i32));
    resize_image(src, nw, nh)
}

/// `SkiaImageHelpers.AddSkew`: the image drawn into a parallelogram `x` and `y` pixels wider and taller
/// (`SkiaDrawing.DrawImage(canvas, bitmap, points)`: the three points' matrix, then `DrawBitmap` with the nearest
/// pixel).
pub(crate) fn add_skew(src: &RgbaImage, x: i32, y: i32) -> RgbaImage {
    let (w, h) = (src.width() as i32, src.height() as i32);
    // In i64: `w + x.abs()` wraps for a skew near `i32::MAX`, which `.max(1)` would hide.
    crate::check_size(w as i64 + (x as i64).abs(), h as i64 + (y as i64).abs());
    let mut out = filled_pixmap((w + x.abs()).max(1) as u32, (h + y.abs()).max(1) as u32, [0; 4]);
    let (start_x, start_y) = (-x.min(0), -y.min(0));
    let (end_x, end_y) = (x.max(0), y.max(0));
    let p = [(start_x, start_y), (start_x + w - 1, end_y), (end_x, start_y + h - 1)];
    let m = Transform::from_row(
        (p[1].0 - p[0].0) as f32 / w as f32,
        (p[1].1 - p[0].1) as f32 / w as f32,
        (p[2].0 - p[0].0) as f32 / h as f32,
        (p[2].1 - p[0].1) as f32 / h as f32,
        p[0].0 as f32,
        p[0].1 as f32,
    );
    draw_bitmap_nearest(&mut out, &to_pixmap(src), m);
    from_pixmap(&out)
}

/// `SkMatrix::invert` of an affine matrix: the determinant and products in double, the entries stored as float.
/// `[sx, kx, tx, ky, sy, ty]` in Skia's order.
fn skia_invert(m: Transform) -> Option<[f32; 6]> {
    let (sx, kx, tx, ky, sy, ty) = (m.sx as f64, m.kx as f64, m.tx as f64, m.ky as f64, m.sy as f64, m.ty as f64);
    let det = sx * sy - kx * ky;
    if ((det as f32).abs() as f64) <= (1.0f64 / 4096.0).powi(3) {
        return None;
    }
    let inv = 1.0 / det;
    Some([
        (sy * inv) as f32,
        (-kx * inv) as f32,
        ((kx * ty - sy * tx) * inv) as f32,
        (-ky * inv) as f32,
        (sx * inv) as f32,
        ((ky * tx - sx * ty) * inv) as f32,
    ])
}

/// `canvas.DrawBitmap(bitmap, 0, 0)` under an affine canvas matrix, with Skia's default (nearest) sampling, as its
/// legacy bitmap shader (`SkBitmapProcState`, `nofilter_affine`) samples: each covered span's first pixel center
/// mapped back in single precision, then stepped in 32.32 fixed point, with a bias of 1/65536 so a sample exactly
/// on a pixel edge takes the pixel before it; edges clamped. Coverage is that of the rectangle without
/// antialiasing.
fn draw_bitmap_nearest(target: &mut Pixmap, src: &Pixmap, matrix: Transform) {
    let Some(inv) = skia_invert(matrix) else { return };
    let Some(path) = image_quad(src.width() as f32, src.height() as f32, matrix) else { return };
    let (tw, th) = (target.width(), target.height());
    let Some(mut mask) = tiny_skia::Mask::new(tw, th) else { return };
    mask.fill_path(&path, tiny_skia::FillRule::Winding, false, Transform::identity());
    let to_frac = |v: f32| (v as f64 * 4_294_967_296.0) as i64;
    let bias = 1i64 << 16;
    let (max_x, max_y) = (src.width() as i64 - 1, src.height() as i64 - 1);
    let (dx, dy) = (to_frac(inv[0]), to_frac(inv[3]));
    let src_px = src.pixels();
    let coverage = mask.data();
    let stride = src.width() as usize;
    let dst = target.pixels_mut();
    for y in 0..th as usize {
        let row = &coverage[y * tw as usize..(y + 1) * tw as usize];
        let mut x = 0usize;
        while x < tw as usize {
            if row[x] == 0 {
                x += 1;
                continue;
            }
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let mut fx = to_frac(px * inv[0] + py * inv[1] + inv[2]).wrapping_sub(bias);
            let mut fy = to_frac(px * inv[3] + py * inv[4] + inv[5]).wrapping_sub(bias);
            while x < tw as usize && row[x] != 0 {
                let sx = ((fx >> 32).clamp(0, max_x)) as usize;
                let sy = ((fy >> 32).clamp(0, max_y)) as usize;
                let s = src_px[sy * stride + sx];
                let d = &mut dst[y * tw as usize + x];
                *d = source_over(s, *d);
                fx = fx.wrapping_add(dx);
                fy = fy.wrapping_add(dy);
                x += 1;
            }
        }
    }
}

/// Premultiplied source over (`S32A_Opaque_BlitRow32`: the destination scaled by `256 - source alpha`).
fn source_over(s: tiny_skia::PremultipliedColorU8, d: tiny_skia::PremultipliedColorU8) -> tiny_skia::PremultipliedColorU8 {
    if s.alpha() == 255 || d.alpha() == 0 {
        return s;
    }
    let scale = 256 - s.alpha() as u32;
    let ch = |a: u8, b: u8| (a as u32 + ((b as u32 * scale) >> 8)).min(255) as u8;
    tiny_skia::PremultipliedColorU8::from_rgba(ch(s.red(), d.red()), ch(s.green(), d.green()), ch(s.blue(), d.blue()), ch(s.alpha(), d.alpha()))
        .unwrap_or(s)
}

/// The new image, or `None` when the C# effect returns null.
pub(crate) fn apply(effect: &PresetEffect, image: RgbaImage) -> Option<RgbaImage> {
    let out = match effect.type_name() {
        "AutoCrop" => auto_crop(image, effect.enum_value("Sides"), effect.int("Padding")),
        "Canvas" => canvas(effect, image),
        "Crop" => return crop(effect, image),
        "Flip" => flip(image, effect.bool("Horizontally"), effect.bool("Vertically")),
        "ForceProportions" => return force_proportions(effect, image),
        "Resize" => resize(effect, image),
        "Rotate" => {
            let angle = effect.float("Angle");
            if angle == 0.0 {
                image
            } else {
                rotate_image(&image, angle, effect.bool("Upsize"), effect.bool("Clip"))
            }
        }
        "RoundedCorners" => rounded_corners(&image, effect.int("CornerRadius")),
        "Scale" => scale(effect, image),
        "Skew" => {
            let (x, y) = (effect.int("Horizontally"), effect.int("Vertically"));
            if x == 0 && y == 0 {
                image
            } else {
                add_skew(&image, x, y)
            }
        }
        other => unreachable!("{other} is no manipulation"),
    };
    Some(out)
}
