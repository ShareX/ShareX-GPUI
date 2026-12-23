//! The Drawings effects (`ShareX.ImageEffectsLib/Drawings`): backgrounds, borders, checkers, image and text
//! watermarks and particles, ported from each `Apply` and the HelpersLib helpers it calls (`SkiaImageHelpers`,
//! `SkiaDrawing`, `GradientInfo`, `ImageFont`, `Helpers.GetPosition`) and `ImageEffectPathHelpers`.
//!
//! Skia draws a bitmap at a whole-pixel offset with its sprite blitter (8-bit math, `(v + 255) >> 8`), and a resized
//! or transformed image with Mitchell sampling (`SkiaImageHelpers.HighQualitySampling`) in floats; both are matched
//! here. Text is laid out glyph by glyph at the font's advances as Skia lays it out, with the outlines of the shared
//! text engine, so only the antialiased glyph edges differ from Skia's rasterizer.

use crate::{Px, apply_aspect_ratio, color, next_inclusive, round_f32, stop_px, Applied};
use image::RgbaImage;
use sharex_core::image_effects::values::font_style;
use sharex_core::image_effects::{Font, Gradient, GradientMode, PresetEffect};
use sharex_core::name_parser::{NameParser, NameParserType};
use sharex_imaging::effects::skia::{self, from_pixmap, solid, to_pixmap, DotNetRandom, Sampler, Sampling, MITCHELL};
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Mutex, OnceLock};
use tiny_skia::{FillRule, LineJoin, Path, PathBuilder, PathSegment, Pixmap, PremultipliedColorU8, Rect, Shader, Stroke, Transform};

pub(crate) fn apply(effect: &PresetEffect, image: RgbaImage) -> Applied {
    let result = match effect.type_name() {
        "DrawBackground" => draw_background(effect, image),
        "DrawBackgroundImage" => draw_background_image(effect, image),
        "DrawBorder" => draw_border(effect, image),
        "DrawCheckerboard" => draw_checkerboard(effect, image),
        "DrawImage" => draw_image(effect, image),
        "DrawParticles" => draw_particles(effect, image),
        "DrawText" => draw_text(effect, image),
        "DrawTextEx" => draw_text_ex(effect, image),
        _ => return Applied::NotPorted(image),
    };
    Applied::Done(Some(result))
}

// ---------------------------------------------------------------------------------------------------------------------
// Background

/// `DrawBackground.Apply`: `SkiaImageHelpers.FillBackground` with the gradient, or with the color.
fn draw_background(e: &PresetEffect, image: RgbaImage) -> RgbaImage {
    let (w, h) = (image.width(), image.height());
    let gradient = e.gradient("Gradient");
    let mut result = empty(w, h);
    if e.bool("UseGradient") && is_valid(&gradient) {
        // `FillBackground(img, GradientInfo)`: the gradient over the whole bitmap, then the image.
        fill_rect(&mut result, (0, 0, w as i32, h as i32), &gradient_paint(&gradient, (0, 0, w as i32, h as i32)));
    } else {
        // `FillBackground(source, Color)`: `canvas.Clear(color)`, then the image.
        result.fill(skia::color(color(e, "Color")));
    }
    blit(&mut result, &to_pixmap(&image), 0, 0);
    from_pixmap(&result)
}

// ---------------------------------------------------------------------------------------------------------------------
// Background image

/// `DrawBackgroundImage.Apply`: `SkiaImageHelpers.DrawBackgroundImage(bmp, path, center, tile)` for a safe local path.
fn draw_background_image(e: &PresetEffect, image: RgbaImage) -> RgbaImage {
    let Some(path) = safe_local_file_path(&e.text("ImageFilePath")) else { return image };
    let Some(background) = load_image(&path) else { return image };
    let background = to_pixmap(&background);
    let (w, h) = (image.width() as i32, image.height() as i32);
    let (bw, bh) = (background.width() as i32, background.height() as i32);
    let center = e.bool("Center");
    let mut result = empty(w as u32, h as u32);
    if e.bool("Tile") {
        // `SkiaDrawing.Texture(background, Tile)` (nearest, repeated), moved to center a tile, over the whole bitmap.
        let (tile_x, tile_y) = if center { ((w - bw) / 2 % bw, (h - bh) / 2 % bh) } else { (0, 0) };
        let sampler = Sampler::new(&background, Sampling::Nearest, true);
        let (tx, ty) = (tile_x as f32, tile_y as f32);
        draw_sampled(&mut result, &sampler, rect_i(0, 0, w, h), Transform::identity(), |x, y| (x - tx, y - ty), 1.0, Mode::SrcOver);
    } else {
        // Fills the bitmap keeping the aspect ratio, cut at the right or bottom (or centered).
        let aspect = bw as f32 / bh as f32;
        let mut width = w;
        let mut height = (width as f32 / aspect) as i32;
        if height < h {
            height = h;
            width = (height as f32 * aspect) as i32;
        }
        let (x, y) = if center { ((w - width) / 2, (h - height) / 2) } else { (0, 0) };
        draw_bitmap_rect(&mut result, &background, (x, y, width, height), Transform::identity(), 1.0);
    }
    blit(&mut result, &to_pixmap(&image), 0, 0);
    from_pixmap(&result)
}

// ---------------------------------------------------------------------------------------------------------------------
// Border

/// `DrawBorder.Apply`: `SkiaImageHelpers.DrawBorder` with a gradient or a color pen (round joins, dashed by
/// `SkiaDrawing.DashEffect`), inside the image or around it.
fn draw_border(e: &PresetEffect, image: RgbaImage) -> RgbaImage {
    let size = e.int("Size").max(1);
    let outside = e.enum_value("Type") == 0;
    let (w, h) = (image.width() as i32, image.height() as i32);
    let gradient = e.gradient("Gradient");
    let paint = if e.bool("UseGradient") && is_valid(&gradient) {
        let (gw, gh) = if outside { (w + size * 2, h + size * 2) } else { (w, h) };
        gradient_paint(&gradient, (0, 0, gw, gh))
    } else {
        solid(color(e, "Color"), true)
    };
    let s = size as f32;
    let dash = dash_intervals(e.enum_value("DashStyle"), s).and_then(|i| tiny_skia::StrokeDash::new(i, 0.0));
    let stroke = Stroke { width: s, line_join: LineJoin::Round, dash, ..Stroke::default() };
    if outside {
        let mut result = empty((w + size * 2) as u32, (h + size * 2) as u32);
        draw_rectangle_proper(&mut result, &paint, &stroke, (0, 0, w + size * 2, h + size * 2));
        blit(&mut result, &to_pixmap(&image), size, size);
        from_pixmap(&result)
    } else {
        let mut result = to_pixmap(&image);
        draw_rectangle_proper(&mut result, &paint, &stroke, (0, 0, w, h));
        from_pixmap(&result)
    }
}

/// `SkiaDrawing.DashEffect(style, width)`: the dash intervals of an `ImageDashStyle` (none for solid and custom).
fn dash_intervals(style: i64, width: f32) -> Option<Vec<f32>> {
    match style {
        1 => Some(vec![3.0 * width, width]),
        2 => Some(vec![width, width]),
        3 => Some(vec![3.0 * width, width, width, width]),
        4 => Some(vec![3.0 * width, width, width, width, width, width]),
        _ => None,
    }
}

/// `SkiaDrawing.DrawRectangleProper`: a stroke drawn inside the rectangle, its outer edge on the rectangle's.
fn draw_rectangle_proper(canvas: &mut Pixmap, paint: &tiny_skia::Paint, stroke: &Stroke, (x, y, w, h): (i32, i32, i32, i32)) {
    let inset = stroke.width / 2.0;
    let (l, t) = (x as f32 + inset, y as f32 + inset);
    let (r, b) = (l + (w as f32 - stroke.width).max(0.0), t + (h as f32 - stroke.width).max(0.0));
    // `SkPath::Rect`: clockwise from the top-left corner, which is where dashes start. Built by hand so a rectangle
    // of no width still strokes, as Skia's does.
    let mut pb = PathBuilder::new();
    pb.move_to(l, t);
    pb.line_to(r, t);
    pb.line_to(r, b);
    pb.line_to(l, b);
    pb.close();
    if let Some(path) = pb.finish() {
        canvas.stroke_path(&path, paint, stroke, Transform::identity(), None);
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Checkerboard

/// `DrawCheckerboard.Apply`: `SkiaImageHelpers.DrawCheckers`, a 2 x 2 checker pattern of `Size` squares tiled from the
/// origin (`CreateCheckerPattern`, nearest sampling), the image over it.
fn draw_checkerboard(e: &PresetEffect, image: RgbaImage) -> RgbaImage {
    let size = e.int("Size").max(1) as usize;
    let premul = |c: Px| tiny_skia::ColorU8::from_rgba(c[0], c[1], c[2], c[3]).premultiply();
    let (c1, c2) = (premul(color(e, "Color")), premul(color(e, "Color2")));
    let (w, h) = (image.width(), image.height());
    let mut result = empty(w, h);
    for (i, p) in result.pixels_mut().iter_mut().enumerate() {
        let (x, y) = (i % w as usize, i / w as usize);
        *p = if (x / size + y / size).is_multiple_of(2) { c1 } else { c2 };
    }
    blit(&mut result, &to_pixmap(&image), 0, 0);
    from_pixmap(&result)
}

// ---------------------------------------------------------------------------------------------------------------------
// Image

/// `DrawImage.Apply`: an image file as a watermark, rotated or flipped, resized, placed, tiled, with an opacity.
fn draw_image(e: &PresetEffect, image: RgbaImage) -> RgbaImage {
    let opacity = e.int("Opacity").clamp(0, 100);
    let size_mode = e.enum_value("SizeMode");
    let (size_w, size_h) = e.pair("Size");
    if opacity < 1 || (size_mode != 0 && size_w <= 0 && size_h <= 0) {
        return image;
    }
    let Some(path) = safe_local_file_path(&e.text("ImageLocation")).filter(|p| p.is_file()) else { return image };
    let Some(watermark) = load_image(&path) else { return image };
    let watermark = rotate_flip(&watermark, e.enum_value("RotateFlip"));
    let (ww, wh) = (watermark.width() as i32, watermark.height() as i32);
    let (w, h) = (image.width() as i32, image.height() as i32);
    let image_size = match size_mode {
        1 => apply_aspect_ratio(if size_w == -1 { w } else { size_w }, if size_h == -1 { h } else { size_h }, (ww, wh)),
        2 => apply_aspect_ratio(round_f32(size_w as f32 / 100.0 * ww as f32), round_f32(size_h as f32 / 100.0 * wh as f32), (ww, wh)),
        3 => apply_aspect_ratio(round_f32(size_w as f32 / 100.0 * w as f32), round_f32(size_h as f32 / 100.0 * h as f32), (ww, wh)),
        _ => (ww, wh),
    };
    let (x, y) = get_position(e.enum_value("Placement"), e.pair("Offset"), (w, h), image_size);
    let rect = (x, y, image_size.0, image_size.1);
    if e.bool("AutoHide") && !contains((0, 0, w, h), rect) {
        return image;
    }
    let mode = if e.enum_value("CompositingMode") == 1 { Mode::Src } else { Mode::SrcOver };
    let watermark = to_pixmap(&watermark);
    let mut canvas = to_pixmap(&image);
    if e.bool("Tile") {
        // `SkiaDrawing.Texture(watermark, Tile)` from the rectangle's corner, filling the rectangle: nearest sampling,
        // and neither the opacity nor the interpolation mode applies.
        let sampler = Sampler::new(&watermark, Sampling::Nearest, true);
        let (left, top) = (x as f32, y as f32);
        draw_sampled(&mut canvas, &sampler, rect_i(x, y, rect.2, rect.3), Transform::identity(), |px, py| (px - left, py - top), 1.0, mode);
    } else {
        // `canvas.DrawImage(image, rect, GetSampling(mode), paint)`, the paint white with the opacity's alpha.
        let alpha = if opacity < 100 { (opacity as f64 * 2.55).round_ties_even() as u8 } else { 255 };
        let sampling = match e.enum_value("InterpolationMode") {
            4 => Sampling::Nearest,
            2 | 3 => Sampling::Linear,
            _ => MITCHELL,
        };
        let sampler = Sampler::new(&watermark, sampling, false);
        let (sx, sy) = (ww as f32 / rect.2 as f32, wh as f32 / rect.3 as f32);
        let (left, top) = (x as f32, y as f32);
        if rect.2 > 0 && rect.3 > 0 {
            draw_sampled(&mut canvas, &sampler, rect_i(x, y, rect.2, rect.3), Transform::identity(), |px, py| ((px - left) * sx, (py - top) * sy), alpha as f32 / 255.0, mode);
        }
    }
    from_pixmap(&canvas)
}

/// `SkiaImageHelpers.RotateFlipInPlace((int)ImageRotateFlipType)`: a quarter-turn rotation (bits 0 and 1), then a
/// horizontal flip (bit 2).
fn rotate_flip(image: &RgbaImage, rotate_flip: i64) -> RgbaImage {
    use image::imageops;
    let rotated = match rotate_flip & 3 {
        1 => imageops::rotate90(image),
        2 => imageops::rotate180(image),
        3 => imageops::rotate270(image),
        _ => image.clone(),
    };
    if rotate_flip & 4 != 0 {
        imageops::flip_horizontal(&rotated)
    } else {
        rotated
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Particles

/// `RandomFast`: one `System.Random` for the whole app.
fn random_fast() -> std::sync::MutexGuard<'static, DotNetRandom> {
    static RANDOM: OnceLock<Mutex<DotNetRandom>> = OnceLock::new();
    RANDOM.get_or_init(|| Mutex::new(DotNetRandom::shared())).lock().unwrap_or_else(|e| e.into_inner())
}

/// `DrawParticles.Apply`: images picked at random from a folder's PNG and JPG files, drawn at random places over the
/// image (or behind it), at random sizes, angles and opacities when asked.
fn draw_particles(e: &PresetEffect, image: RgbaImage) -> RgbaImage {
    let background = e.bool("Background");
    let mut canvas = if background { empty(image.width(), image.height()) } else { to_pixmap(&image) };
    draw_particles_from_folder(e, &mut canvas);
    if background {
        blit(&mut canvas, &to_pixmap(&image), 0, 0);
    }
    from_pixmap(&canvas)
}

/// `DrawParticles.DrawParticlesFromFolder`.
fn draw_particles_from_folder(e: &PresetEffect, canvas: &mut Pixmap) {
    let Some(folder) = safe_local_folder_path(&e.text("ImageFolder")).filter(|p| p.is_dir()) else { return };
    // `FileHelpers.GetFilesByExtensions(folder, ".png", ".jpg")`: the folder's own files, in directory order.
    let Ok(entries) = std::fs::read_dir(&folder) else { return };
    let files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| !t.is_dir()))
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("png") || x.eq_ignore_ascii_case("jpg")))
        .collect();
    if files.is_empty() {
        return;
    }
    let options = ParticleOptions {
        random_size: e.bool("RandomSize").then(|| (e.int("RandomSizeMin"), e.int("RandomSizeMax"))),
        random_angle: e.bool("RandomAngle").then(|| (e.int("RandomAngleMin"), e.int("RandomAngleMax"))),
        random_opacity: e.bool("RandomOpacity").then(|| (e.int("RandomOpacityMin"), e.int("RandomOpacityMax"))),
        no_overlap: e.bool("NoOverlap"),
        no_overlap_offset: e.int("NoOverlapOffset"),
        edge_overlap: e.bool("EdgeOverlap"),
    };
    // `ImageFilesCache`: each file loaded once, while the cache stays under 1 GiB; past that a file is loaded for
    // each particle it draws, so a folder of large photos can't use up the memory.
    const CACHE_BYTES: usize = 1 << 30;
    let mut cache: Vec<Option<Option<Pixmap>>> = vec![None; files.len()];
    let mut cached = 0usize;
    let mut rects: Vec<(i32, i32, i32, i32)> = Vec::new();
    for _ in 0..e.int("ImageCount").clamp(1, 1000) {
        let index = random_fast().next_max(files.len() as i32) as usize;
        if cache[index].is_none() {
            let loaded = load_image(&files[index]).map(|i| to_pixmap(&i));
            let size = loaded.as_ref().map_or(0, |p| p.data().len());
            if cached + size > CACHE_BYTES {
                if let Some(particle) = &loaded {
                    draw_particle(canvas, particle, &options, &mut rects);
                }
                continue;
            }
            cached += size;
            cache[index] = Some(loaded);
        }
        if let Some(Some(particle)) = &cache[index] {
            draw_particle(canvas, particle, &options, &mut rects);
        }
    }
}

struct ParticleOptions {
    random_size: Option<(i32, i32)>,
    random_angle: Option<(i32, i32)>,
    random_opacity: Option<(i32, i32)>,
    no_overlap: bool,
    no_overlap_offset: i32,
    edge_overlap: bool,
}

/// `DrawParticles.DrawImage`: one particle.
fn draw_particle(canvas: &mut Pixmap, particle: &Pixmap, o: &ParticleOptions, rects: &mut Vec<(i32, i32, i32, i32)>) {
    let (pw, ph) = (particle.width() as i32, particle.height() as i32);
    let (width, height) = match o.random_size {
        Some((min, max)) => {
            let size = next_inclusive(&mut random_fast(), min.min(max), min.max(max));
            if pw > ph {
                (size, (size as f64 * (ph as f64 / pw as f64)).round_ties_even() as i32)
            } else if pw < ph {
                ((size as f64 * (pw as f64 / ph as f64)).round_ties_even() as i32, size)
            } else {
                (size, size)
            }
        }
        None => (pw, ph),
    };
    if width < 1 || height < 1 {
        return;
    }
    let (cw, ch) = (canvas.width() as i32, canvas.height() as i32);
    let min_x = if o.edge_overlap { -width + 1 } else { 0 };
    let min_y = if o.edge_overlap { -height + 1 } else { 0 };
    let max_x = cw - if o.edge_overlap { 0 } else { width } - 1;
    let max_y = ch - if o.edge_overlap { 0 } else { height } - 1;
    let mut attempts = 0;
    let rect = loop {
        attempts += 1;
        if attempts > 1000 {
            return;
        }
        let mut random = random_fast();
        let x = next_inclusive(&mut random, min_x.min(max_x), min_x.max(max_x));
        let y = next_inclusive(&mut random, min_y.min(max_y), min_y.max(max_y));
        drop(random);
        let rect = (x, y, width, height);
        let n = o.no_overlap_offset;
        // `Rectangle.Offset(n)` grows the rectangle by `n` on every side.
        let overlap = (x - n, y - n, width + n * 2, height + n * 2);
        if !(o.no_overlap && rects.iter().any(|r| intersects(*r, overlap))) {
            break rect;
        }
    };
    rects.push(rect);
    let mut ctm = Transform::identity();
    if let Some((min, max)) = o.random_angle {
        let (mx, my) = (rect.0 as f32 + rect.2 as f32 / 2.0, rect.1 as f32 + rect.3 as f32 / 2.0);
        let rotate = next_inclusive(&mut random_fast(), min.min(max), min.max(max));
        ctm = Transform::from_rotate_at(rotate as f32, mx, my);
    }
    // `ImageColorMatrix` with `Matrix33 = opacity`: the alpha scaled.
    let opacity = match o.random_opacity {
        Some((min, max)) => next_inclusive(&mut random_fast(), min.min(max), min.max(max)).clamp(0, 100) as f32 / 100.0,
        None => 1.0,
    };
    draw_bitmap_rect(canvas, particle, rect, ctm, opacity);
}

// ---------------------------------------------------------------------------------------------------------------------
// Text watermark

/// `DrawText.Apply`: the text (its name pattern expanded) on a rounded, bordered box at a placement, with a shadow.
fn draw_text(e: &PresetEffect, image: RgbaImage) -> RgbaImage {
    let font_value = e.font("TextFont");
    let text = e.text("Text");
    if text.is_empty() || font_value.size < 1.0 {
        return image;
    }
    let (w, h) = (image.width() as i32, image.height() as i32);
    let text = parse_text(&text, &image);
    let font = TextFont::new(&font_value);
    let metrics = font.metrics();
    let spacing = metrics.spacing();
    let lines = split_lines(&text);
    let laid_out: Vec<(Vec<(Path, f32)>, f32)> = lines.iter().map(|l| font.glyphs(l)).collect();
    // `SkiaDrawing.MeasureText`.
    let text_w = laid_out.iter().fold(0f32, |m, l| m.max(l.1)).ceil() as i32;
    let text_h = (lines.len() as f32 * spacing).ceil() as i32;
    let padding = e.margins("Padding");
    let size = (padding.left + padding.right + text_w, padding.top + padding.bottom + text_h);
    let position = get_position(e.enum_value("Placement"), e.pair("Offset"), (w, h), size);
    let rect = (position.0, position.1, size.0, size.1);
    if e.bool("AutoHide") && !contains((0, 0, w, h), rect) {
        return image;
    }
    let mut canvas = to_pixmap(&image);
    // `AddRoundedRectangleProper(rect, CornerRadius)`: the rectangle shrunk by half a pixel on every side.
    let mut pb = PathBuilder::new();
    skia::push_round_rect(&mut pb, rect.0 as f32 + 0.5, rect.1 as f32 + 0.5, rect.2 as f32 - 1.0, rect.3 as f32 - 1.0, e.int("CornerRadius").max(0) as f32);
    if let Some(path) = pb.finish() {
        if e.bool("DrawBackground") {
            let gradient = e.gradient("Gradient");
            let paint = if e.bool("UseGradient") && is_valid(&gradient) { gradient_paint(&gradient, rect) } else { solid(color(e, "BackgroundColor"), true) };
            canvas.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
        }
        if e.bool("DrawBorder") {
            let stroke = Stroke { width: e.int("BorderSize").max(1) as f32, line_join: LineJoin::Round, ..Stroke::default() };
            canvas.stroke_path(&path, &solid(color(e, "BorderColor"), true), &stroke, Transform::identity(), None);
        }
    }
    // `ImageTextRenderingMode`: the single bit per pixel modes draw aliased glyphs (`SKFontEdging.Alias`).
    let aliased = matches!(e.enum_value("TextRenderingMode"), 1 | 2);
    let (tx, ty) = ((position.0 + padding.left) as f32, (position.1 + padding.top) as f32);
    let decorations: Vec<Option<Path>> = laid_out.iter().map(|(_, width)| font.decorations(*width)).collect();
    // `SkiaDrawing.DrawText`: each line at its baseline, the first one the ascent below the top. Skia draws glyphs
    // without subpixel positioning (`SKFont.Subpixel` is off), so each glyph's origin is rounded to a whole pixel.
    let draw = |canvas: &mut Pixmap, x: f32, y: f32, c: Px, decoration_aa: bool| {
        let mut baseline = y - metrics.ascent;
        for ((glyphs, _), deco) in laid_out.iter().zip(&decorations) {
            for (path, gx) in glyphs {
                let ts = Transform::from_translate((x + gx + 0.5).floor(), (baseline + 0.5).floor());
                canvas.fill_path(path, &solid(c, !aliased), FillRule::Winding, ts, None);
            }
            if let Some(deco) = deco {
                canvas.fill_path(deco, &solid(c, decoration_aa), FillRule::Winding, Transform::from_translate(x, baseline), None);
            }
            baseline += spacing;
        }
    };
    if e.bool("DrawTextShadow") {
        let (ox, oy) = e.pair("TextShadowOffset");
        draw(&mut canvas, tx + ox as f32, ty + oy as f32, color(e, "TextShadowColor"), true);
    }
    draw(&mut canvas, tx, ty, color(e, "TextColor"), !aliased);
    from_pixmap(&canvas)
}

/// `NameParser(NameParserType.Text) { ImageWidth, ImageHeight }.Parse(text)`.
fn parse_text(text: &str, image: &RgbaImage) -> String {
    let mut parser = NameParser::new(NameParserType::Text);
    parser.image_width = image.width();
    parser.image_height = image.height();
    parser.parse(text)
}

/// `text.Replace("\r", "").Split('\n')`.
fn split_lines(text: &str) -> Vec<String> {
    text.replace('\r', "").split('\n').map(str::to_string).collect()
}

// ---------------------------------------------------------------------------------------------------------------------
// Text

/// `DrawTextEx.Apply`: the text (its name pattern expanded) as outlines, rotated, placed, filled with a color or a
/// gradient, with an optional outline and shadow.
fn draw_text_ex(e: &PresetEffect, image: RgbaImage) -> RgbaImage {
    let font_value = e.font("Font");
    let text = e.text("Text");
    if text.is_empty() || font_value.size < 1.0 {
        return image;
    }
    let text = parse_text(&text, &image);
    let font = TextFont::new(&font_value);
    // `SkiaDrawing.TextPath`: every line's outlines and decorations, the first baseline the ascent below 0.
    let metrics = font.metrics();
    let mut pb = PathBuilder::new();
    let mut baseline = -metrics.ascent;
    for line in split_lines(&text) {
        let (path, width) = font.line(&line);
        let ts = Transform::from_translate(0.0, baseline);
        for p in [path, font.decorations(width)].into_iter().flatten() {
            if let Some(p) = p.transform(ts) {
                pb.push_path(&p);
            }
        }
        baseline += metrics.spacing();
    }
    let Some(mut path) = pb.finish() else { return image };
    let angle = e.int("Angle");
    if angle != 0 {
        let Some(rotated) = path.transform(Transform::from_rotate(angle as f32)) else { return image };
        path = rotated;
    }
    let Some(bounds) = skia_bounds(&path) else { return image };
    let (w, h) = (image.width() as i32, image.height() as i32);
    let size = (bounds.width().ceil() as i32 + 1, bounds.height().ceil() as i32 + 1);
    let position = get_position(e.enum_value("Placement"), e.pair("Offset"), (w, h), size);
    let rect = (position.0, position.1, size.0, size.1);
    if e.bool("AutoHide") && !contains((0, 0, w, h), rect) {
        return image;
    }
    let Some(path) = path.transform(Transform::from_translate(position.0 as f32 - bounds.left(), position.1 as f32 - bounds.top())) else {
        return image;
    };
    let mut canvas = to_pixmap(&image);
    let outline = e.bool("Outline");
    let outline_size = e.int("OutlineSize");
    let outline_stroke = Stroke { width: outline_size as f32, line_join: LineJoin::Round, ..Stroke::default() };
    // `Rectangle.Offset(n)`: the rectangle grown by `n` on every side.
    let grow = |n: i32| (rect.0 - n, rect.1 - n, rect.2 + n * 2, rect.3 + n * 2);
    let shadow_gradient = e.gradient("ShadowGradient");
    let shadow_use_gradient = e.bool("ShadowUseGradient");
    let shadow_color = color(e, "ShadowColor");
    if e.bool("Shadow") && (if shadow_use_gradient { is_visible(&shadow_gradient) } else { shadow_color[3] > 0 }) {
        let (ox, oy) = e.pair("ShadowOffset");
        let paint = if shadow_use_gradient {
            let r = grow(if outline { outline_size + 1 } else { 1 });
            gradient_paint(&shadow_gradient, (r.0 + ox, r.1 + oy, r.2, r.3))
        } else {
            solid(shadow_color, true)
        };
        let ts = Transform::from_translate(ox as f32, oy as f32);
        if let Some(shadow) = path.clone().transform(ts) {
            if outline && outline_size > 0 {
                canvas.stroke_path(&shadow, &paint, &outline_stroke, Transform::identity(), None);
            } else {
                canvas.fill_path(&shadow, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }
    }
    let outline_gradient = e.gradient("OutlineGradient");
    let outline_use_gradient = e.bool("OutlineUseGradient");
    let outline_color = color(e, "OutlineColor");
    if outline && outline_size > 0 && (if outline_use_gradient { is_visible(&outline_gradient) } else { outline_color[3] > 0 }) {
        let paint = if outline_use_gradient { gradient_paint(&outline_gradient, grow(outline_size + 1)) } else { solid(outline_color, true) };
        canvas.stroke_path(&path, &paint, &outline_stroke, Transform::identity(), None);
    }
    let gradient = e.gradient("Gradient");
    let use_gradient = e.bool("UseGradient");
    let fill_color = color(e, "Color");
    if if use_gradient { is_visible(&gradient) } else { fill_color[3] > 0 } {
        let paint = if use_gradient { gradient_paint(&gradient, grow(1)) } else { solid(fill_color, true) };
        canvas.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
    from_pixmap(&canvas)
}

/// `SKPath.Bounds`: the bounds of every point of the path, control points included. Skia gets glyph outlines from
/// the system as cubics, so a quadratic segment counts with the control points of its cubic form. `None` when the
/// bounds are empty (`SKRect.IsEmpty`).
fn skia_bounds(path: &Path) -> Option<Rect> {
    let (mut l, mut t, mut r, mut b) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    let mut add = |p: tiny_skia::Point| {
        l = l.min(p.x);
        t = t.min(p.y);
        r = r.max(p.x);
        b = b.max(p.y);
    };
    let mut last = tiny_skia::Point::zero();
    for segment in path.segments() {
        match segment {
            PathSegment::MoveTo(p) | PathSegment::LineTo(p) => {
                add(p);
                last = p;
            }
            PathSegment::QuadTo(c, p) => {
                add(tiny_skia::Point::from_xy(last.x + (c.x - last.x) * 2.0 / 3.0, last.y + (c.y - last.y) * 2.0 / 3.0));
                add(tiny_skia::Point::from_xy(p.x + (c.x - p.x) * 2.0 / 3.0, p.y + (c.y - p.y) * 2.0 / 3.0));
                add(p);
                last = p;
            }
            PathSegment::CubicTo(c1, c2, p) => {
                add(c1);
                add(c2);
                add(p);
                last = p;
            }
            PathSegment::Close => {}
        }
    }
    (l < r && t < b).then(|| Rect::from_ltrb(l, t, r, b)).flatten()
}

/// An `ImageFont` made into an `SKFont` (`ImageFont.CreateFont`): the family, bold and italic, at its pixel size.
struct TextFont {
    family: String,
    size: f32,
    bold: bool,
    italic: bool,
    underline: bool,
    strikeout: bool,
}

/// Arial's underline (`post`) and strikeout (`OS/2`) positions below the baseline and thicknesses, per pixel of size
/// (`SKFontMetrics.UnderlinePosition`, ...).
const UNDERLINE_POSITION: f32 = 217.0 / 2048.0;
const UNDERLINE_THICKNESS: f32 = 150.0 / 2048.0;
const STRIKEOUT_POSITION: f32 = -530.0 / 2048.0;
const STRIKEOUT_THICKNESS: f32 = 102.0 / 2048.0;
/// The size in pixels glyph outlines are taken at (see [`TextFont::glyphs`]).
const OUTLINE_SIZE: f32 = 1024.0;

impl TextFont {
    fn new(font: &Font) -> Self {
        Self {
            family: font.name.clone(),
            size: font.pixel_size(),
            bold: font.style & font_style::BOLD != 0,
            italic: font.style & font_style::ITALIC != 0,
            underline: font.style & font_style::UNDERLINE != 0,
            strikeout: font.style & font_style::STRIKEOUT != 0,
        }
    }

    /// The font's metrics ([`skia::engine_metrics`]).
    fn metrics(&self) -> skia::FontMetrics {
        skia::engine_metrics(&self.family, self.size, self.bold, self.italic)
    }

    /// `SKFont.GetTextPath(line, (0, 0))` and `SKFont.MeasureText(line)`: the glyph outlines with the baseline at
    /// y = 0, and the advance width. Glyphs are placed one by one at their advances, as Skia does (no kerning or
    /// shaping).
    fn line(&self, line: &str) -> (Option<Path>, f32) {
        let (glyphs, width) = self.glyphs(line);
        let mut pb = PathBuilder::new();
        for (path, x) in glyphs {
            if let Some(path) = path.transform(Transform::from_translate(x, 0.0)) {
                pb.push_path(&path);
            }
        }
        (pb.finish(), width)
    }

    /// The glyphs of a line, each with its origin at (0, 0) on the baseline and its x position, and the line's
    /// advance width.
    fn glyphs(&self, line: &str) -> (Vec<(Path, f32)>, f32) {
        // The text engine hints outlines to the pixel grid, which Skia's glyph paths are not: the outlines are taken
        // at a size where hinting moves nothing visible, then scaled down.
        let scale = (OUTLINE_SIZE / self.size).max(1.0);
        let mut glyphs = Vec::new();
        let mut x = 0.0;
        for (i, c) in line.char_indices() {
            let glyph = &line[i..i + c.len_utf8()];
            let t = skia::text_path(glyph, &self.family, self.size * scale, self.bold, self.italic);
            let ts = Transform::from_scale(1.0 / scale, 1.0 / scale).pre_translate(0.0, -t.baseline);
            if let Some(path) = t.path.and_then(|p| p.transform(ts)) {
                glyphs.push((path, x));
            }
            x += skia::measure_text(glyph, &self.family, self.size, self.bold, self.italic);
        }
        (glyphs, x)
    }

    /// `SkiaDrawing.TextDecorations`: the underline and strikeout rectangles of a line of `width`, baseline at y = 0.
    fn decorations(&self, width: f32) -> Option<Path> {
        let mut pb = PathBuilder::new();
        let s = self.size;
        if self.underline {
            if let Some(r) = Rect::from_xywh(0.0, UNDERLINE_POSITION * s, width, UNDERLINE_THICKNESS * s) {
                pb.push_rect(r);
            }
        }
        if self.strikeout {
            if let Some(r) = Rect::from_xywh(0.0, STRIKEOUT_POSITION * s, width, STRIKEOUT_THICKNESS * s) {
                pb.push_rect(r);
            }
        }
        pb.finish()
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Gradients (`GradientInfo`, `SkiaDrawing.Gradient`)

/// `GradientInfo.IsValid`: it has a stop.
fn is_valid(g: &Gradient) -> bool {
    !g.stops.is_empty()
}

/// `GradientInfo.IsVisible`: a stop is not fully transparent.
fn is_visible(g: &Gradient) -> bool {
    g.stops.iter().any(|s| s.color.a > 0)
}

/// `GradientInfo.GetSkiaPaint(rectangle)`: a linear gradient of the stops in location order across the rectangle
/// (x, y, width, height) in the gradient's direction, clamped outside it; a solid paint for one stop. Antialiased.
pub(crate) fn gradient_paint(g: &Gradient, (x, y, w, h): (i32, i32, i32, i32)) -> tiny_skia::Paint<'static> {
    let mut sorted = g.clone();
    sorted.sort();
    match sorted.stops.as_slice() {
        [] => return solid([0, 0, 0, 0], true),
        [one] => return solid(stop_px(one), true),
        _ => {}
    }
    let (l, t, r, b) = (x as f32, y as f32, (x + w) as f32, (y + h) as f32);
    let (start, end) = match sorted.mode {
        GradientMode::Horizontal => ((l, t), (r, t)),
        GradientMode::Vertical => ((l, t), (l, b)),
        GradientMode::BackwardDiagonal => ((r, t), (l, b)),
        GradientMode::ForwardDiagonal => ((l, t), (r, b)),
    };
    let stops = sorted.stops.iter().map(|s| tiny_skia::GradientStop::new(s.location / 100.0, skia::color(stop_px(s)))).collect();
    let shader = tiny_skia::LinearGradient::new(
        tiny_skia::Point::from_xy(start.0, start.1),
        tiny_skia::Point::from_xy(end.0, end.1),
        stops,
        tiny_skia::SpreadMode::Pad,
        Transform::identity(),
    )
    .unwrap_or(Shader::SolidColor(tiny_skia::Color::TRANSPARENT));
    tiny_skia::Paint { shader, anti_alias: true, ..tiny_skia::Paint::default() }
}

// ---------------------------------------------------------------------------------------------------------------------
// Placement (`Helpers.GetPosition`) and rectangles

/// `Helpers.GetPosition(placement, offset, backgroundSize, objectSize)`: where an object goes for an
/// `ImageContentAlignment`; the offset pushes it in from the edges it is placed against.
fn get_position(placement: i64, offset: (i32, i32), background: (i32, i32), object: (i32, i32)) -> (i32, i32) {
    let mid_x = ((background.0 as f32 / 2.0) - (object.0 as f32 / 2.0)).round_ties_even() as i32;
    let mid_y = ((background.1 as f32 / 2.0) - (object.1 as f32 / 2.0)).round_ties_even() as i32;
    let right = background.0 - object.0;
    let bottom = background.1 - object.1;
    match placement {
        2 => (mid_x, offset.1),
        4 => (right - offset.0, offset.1),
        16 => (offset.0, mid_y),
        32 => (mid_x, mid_y),
        64 => (right - offset.0, mid_y),
        256 => (offset.0, bottom - offset.1),
        512 => (mid_x, bottom - offset.1),
        1024 => (right - offset.0, bottom - offset.1),
        _ => (offset.0, offset.1),
    }
}

/// `Rectangle.Contains(Rectangle)` of (x, y, width, height) rectangles.
fn contains(outer: (i32, i32, i32, i32), inner: (i32, i32, i32, i32)) -> bool {
    outer.0 <= inner.0 && inner.0 + inner.2 <= outer.0 + outer.2 && outer.1 <= inner.1 && inner.1 + inner.3 <= outer.1 + outer.3
}

/// `Rectangle.IntersectsWith`.
fn intersects(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> bool {
    b.0 < a.0 + a.2 && a.0 < b.0 + b.2 && b.1 < a.1 + a.3 && a.1 < b.1 + b.3
}

// ---------------------------------------------------------------------------------------------------------------------
// Files (`ImageEffectPathHelpers`, `SkiaImageHelpers.LoadImage`)

fn safe_local_file_path(path: &str) -> Option<PathBuf> {
    safe_local_path(path, false)
}

fn safe_local_folder_path(path: &str) -> Option<PathBuf> {
    safe_local_path(path, true)
}

/// `ImageEffectPathHelpers.IsPathInFolder`: whether `path` is `folder` or inside it, both made safe local paths first
/// and compared ignoring case.
pub(crate) fn is_path_in_folder(path: &str, folder: &str) -> bool {
    let (Some(full), Some(folder)) = (safe_local_path(path, false), safe_local_path(folder, true)) else {
        return false;
    };
    let trim = |p: &FsPath| p.to_string_lossy().trim_end_matches(['/', '\\']).to_lowercase();
    let (full, folder) = (trim(&full), trim(&folder));
    full == folder || full.starts_with(&format!("{folder}{}", std::path::MAIN_SEPARATOR))
}

/// `ImageEffectPathHelpers.TryGetSafeLocalPath`: the path with its folder variables expanded, a `file:` URI made a
/// local path, relative to the app's folder when it is not rooted, made full; `None` for any other URI, a network
/// (UNC) or device path, or a path through a link (a reparse point in C#).
fn safe_local_path(path: &str, is_folder: bool) -> Option<PathBuf> {
    if path.trim().is_empty() {
        return None;
    }
    let mut path = sharex_core::paths::expand_folder_variables_with_sharex(path);
    if let Some(local) = uri_local_path(&path)? {
        path = local;
    }
    if is_remote_or_device_path(&path) {
        return None;
    }
    let mut full = PathBuf::from(&path);
    if !full.has_root() {
        let base = std::env::current_exe().ok().and_then(|p| p.parent().map(FsPath::to_path_buf))?;
        full = base.join(full);
    }
    let full = normalize(&std::path::absolute(&full).ok()?);
    if is_remote_or_device_path(&full.to_string_lossy()) || has_link(&full, is_folder) {
        return None;
    }
    Some(full)
}

/// `Uri.TryCreate(path, UriKind.Absolute)` for a path with a URI scheme: `Some(Some(local))` for a local `file:`
/// URI, `None` (refused) for any other URI, `Some(None)` when the path is not a URI. A drive letter is not a scheme.
fn uri_local_path(path: &str) -> Option<Option<String>> {
    let Some((scheme, rest)) = path.split_once(':') else { return Some(None) };
    let is_scheme = scheme.len() > 1
        && scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    if !is_scheme {
        return Some(None);
    }
    if !scheme.eq_ignore_ascii_case("file") {
        return None;
    }
    let rest = rest.replace('\\', "/");
    let local = match rest.strip_prefix("//") {
        Some(after) => {
            let (host, path) = after.split_once('/').map_or((after, ""), |(h, p)| (h, p));
            if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
                // A UNC file URI.
                return None;
            }
            format!("/{path}")
        }
        None => rest,
    };
    let decoded = percent_decode(&local);
    // `file:///C:/x` is `C:\x`.
    let bytes = decoded.as_bytes();
    let local = if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' { decoded[1..].to_string() } else { decoded };
    Some(Some(local))
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        // On bytes: a character after `%` may be more than one byte.
        let digit = |at: usize| bytes.get(at).and_then(|b| char::from(*b).to_digit(16));
        if bytes[i] == b'%'
            && let (Some(high), Some(low)) = (digit(i + 1), digit(i + 2))
        {
            out.push((high * 16 + low) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `ImageEffectPathHelpers.IsRemoteOrDevicePath`: a UNC (`\\server`, `//server`) or device (`\\?\`, `\\.\`) path.
fn is_remote_or_device_path(path: &str) -> bool {
    let path = path.trim();
    path.is_empty() || path.starts_with("\\\\") || path.starts_with("//")
}

/// `Path.GetFullPath`'s removal of `.` and `..` components.
fn normalize(path: &FsPath) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `ImageEffectPathHelpers.HasReparsePoint`: a folder on the way to the path (the path itself for a folder, its
/// folder for a file), or the file, is a link.
fn has_link(path: &FsPath, is_folder: bool) -> bool {
    let is_link = |p: &FsPath| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink());
    let start = if is_folder { Some(path) } else { path.parent() };
    if start.is_some_and(|dir| dir.ancestors().any(|a| a.is_dir() && is_link(a))) {
        return true;
    }
    !is_folder && path.is_file() && is_link(path)
}

/// `SkiaImageHelpers.LoadImage`: the decoded image, turned as its EXIF orientation says when
/// `HelpersOptions.RotateImageByExifOrientationData` is on (the default); `None` when it cannot be read.
fn load_image(path: &FsPath) -> Option<RgbaImage> {
    use image::ImageDecoder;
    let reader = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut decoder = reader.into_decoder().ok()?;
    // `from_decoder` skips the image crate's allocation limit, so a tiny file claiming a huge size would abort the
    // process; such a file reads as unreadable, as the C# `LoadImage` returns null when decoding fails.
    let (w, h) = decoder.dimensions();
    if !crate::fits(w as i64, h as i64) || decoder.total_bytes() > (1u64 << 31) {
        return None;
    }
    let orientation = if sharex_imaging::rotate_by_exif_orientation() {
        decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms)
    } else {
        image::metadata::Orientation::NoTransforms
    };
    let icc_profile = decoder.icc_profile().ok().flatten();
    let mut decoded = image::DynamicImage::from_decoder(decoder).ok()?;
    decoded.apply_orientation(orientation);
    let mut rgba = decoded.into_rgba8();
    if let Some(icc) = icc_profile {
        sharex_imaging::convert_icc_to_srgb(&mut rgba, &icc);
    }
    (rgba.width() > 0 && rgba.height() > 0).then_some(rgba)
}

// ---------------------------------------------------------------------------------------------------------------------
// Canvas operations

/// `SkiaImageHelpers.CreateBitmap`: a transparent bitmap (at least 1 x 1).
fn empty(w: u32, h: u32) -> Pixmap {
    crate::check_size(w as i64, h as i64);
    Pixmap::new(w.max(1), h.max(1)).expect("non-empty size")
}



/// `canvas.DrawRect` of an integer rectangle (x, y, width, height) with `paint`.
fn fill_rect(canvas: &mut Pixmap, (x, y, w, h): (i32, i32, i32, i32), paint: &tiny_skia::Paint) {
    if let Some(rect) = Rect::from_xywh(x as f32, y as f32, w as f32, h as f32) {
        canvas.fill_rect(rect, paint, Transform::identity(), None);
    }
}

/// An integer rectangle as a float one, `None` when empty.
fn rect_i(x: i32, y: i32, w: i32, h: i32) -> Option<Rect> {
    if w <= 0 || h <= 0 {
        return None;
    }
    Rect::from_xywh(x as f32, y as f32, w as f32, h as f32)
}

/// `SKCanvas.DrawBitmap(src, x, y)`: source over at a whole-pixel offset, with Skia's sprite blitter math
/// (`d * (255 - sa)` divided by `(v + 255) >> 8`).
fn blit(canvas: &mut Pixmap, src: &Pixmap, x: i32, y: i32) {
    let (cw, ch) = (canvas.width() as i32, canvas.height() as i32);
    let (sw, sh) = (src.width() as i32, src.height() as i32);
    let src_px = src.pixels();
    let dst_px = canvas.pixels_mut();
    for sy in 0..sh {
        let dy = y + sy;
        if dy < 0 || dy >= ch {
            continue;
        }
        for sx in 0..sw {
            let dx = x + sx;
            if dx < 0 || dx >= cw {
                continue;
            }
            let s = src_px[(sy * sw + sx) as usize];
            let d = &mut dst_px[(dy * cw + dx) as usize];
            *d = src_over_lowp(s, *d);
        }
    }
}

fn src_over_lowp(s: PremultipliedColorU8, d: PremultipliedColorU8) -> PremultipliedColorU8 {
    let inv = 255 - s.alpha() as u32;
    let f = |s: u8, d: u8| (s as u32 + ((d as u32 * inv + 255) >> 8)).min(255) as u8;
    let a = f(s.alpha(), d.alpha());
    PremultipliedColorU8::from_rgba(f(s.red(), d.red()).min(a), f(s.green(), d.green()).min(a), f(s.blue(), d.blue()).min(a), a).unwrap_or(d)
}

/// `SkiaImageHelpers.DrawImage(canvas, bitmap, source, destination, paint)` of the whole bitmap onto the integer
/// rectangle (x, y, width, height) under the canvas matrix `ctm`, its alpha scaled by `alpha`: a plain copy
/// (`DrawBitmap`) at the bitmap's own size, a whole-pixel position and no transform, else Mitchell sampling.
fn draw_bitmap_rect(canvas: &mut Pixmap, bitmap: &Pixmap, (x, y, w, h): (i32, i32, i32, i32), ctm: Transform, alpha: f32) {
    let (bw, bh) = (bitmap.width() as i32, bitmap.height() as i32);
    if w == bw && h == bh && ctm.is_identity() && alpha >= 1.0 {
        blit(canvas, bitmap, x, y);
        return;
    }
    let sampling = if w == bw && h == bh && ctm.is_identity() { Sampling::Nearest } else { MITCHELL };
    let sampler = Sampler::new(bitmap, sampling, false);
    let (sx, sy) = (bw as f32 / w as f32, bh as f32 / h as f32);
    let (left, top) = (x as f32, y as f32);
    draw_sampled(canvas, &sampler, rect_i(x, y, w, h), ctm, |px, py| ((px - left) * sx, (py - top) * sy), alpha, Mode::SrcOver);
}

/// The blend modes the drawings use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Src,
    SrcOver,
}

/// Draws an image over `rect` (in local coordinates) under the canvas matrix `ctm`, without antialiasing: each
/// device pixel whose center maps inside `rect` samples the image at `to_image` of that local point, scaled by
/// `alpha`, blended with `mode` in floats and rounded once, as Skia's float pipeline does. A nearest, unscaled
/// copy blends with the sprite blitter's 8-bit math instead. Rows run in parallel.
fn draw_sampled(canvas: &mut Pixmap, sampler: &Sampler, rect: Option<Rect>, ctm: Transform, to_image: impl Fn(f32, f32) -> (f32, f32) + Sync, alpha: f32, mode: Mode) {
    let Some(rect) = rect else { return };
    let Some(inverse) = ctm.invert() else { return };
    let mut corners = [
        tiny_skia::Point::from_xy(rect.left(), rect.top()),
        tiny_skia::Point::from_xy(rect.right(), rect.top()),
        tiny_skia::Point::from_xy(rect.right(), rect.bottom()),
        tiny_skia::Point::from_xy(rect.left(), rect.bottom()),
    ];
    ctm.map_points(&mut corners);
    let (cw, ch) = (canvas.width() as i32, canvas.height() as i32);
    let x0 = (corners.iter().map(|p| p.x).fold(f32::MAX, f32::min).floor() as i32).max(0);
    let y0 = (corners.iter().map(|p| p.y).fold(f32::MAX, f32::min).floor() as i32).max(0);
    let x1 = (corners.iter().map(|p| p.x).fold(f32::MIN, f32::max).ceil() as i32).min(cw);
    let y1 = (corners.iter().map(|p| p.y).fold(f32::MIN, f32::max).ceil() as i32).min(ch);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let lowp = sampler.sampling == Sampling::Nearest && alpha >= 1.0 && ctm.is_identity();
    let width = cw as usize;
    let rows = &mut canvas.pixels_mut()[y0 as usize * width..y1 as usize * width];
    let draw_row = |y: i32, row: &mut [PremultipliedColorU8]| {
        for x in x0..x1 {
            let mut p = tiny_skia::Point::from_xy(x as f32 + 0.5, y as f32 + 0.5);
            inverse.map_point(&mut p);
            if p.x < rect.left() || p.x >= rect.right() || p.y < rect.top() || p.y >= rect.bottom() {
                continue;
            }
            let (u, v) = to_image(p.x, p.y);
            let s = sampler.sample(u, v);
            let d = &mut row[x as usize];
            if lowp {
                let s = PremultipliedColorU8::from_rgba(s[0] as u8, s[1] as u8, s[2] as u8, s[3] as u8).unwrap_or(PremultipliedColorU8::TRANSPARENT);
                *d = if mode == Mode::Src { s } else { src_over_lowp(s, *d) };
                continue;
            }
            let s = s.map(|c| c * alpha.clamp(0.0, 1.0));
            let inv = if mode == Mode::Src { 0.0 } else { 1.0 - s[3] / 255.0 };
            let dv = [d.red() as f32, d.green() as f32, d.blue() as f32, d.alpha() as f32];
            let o: [f32; 4] = std::array::from_fn(|i| (s[i] + dv[i] * inv).round().clamp(0.0, 255.0));
            let a = o[3] as u8;
            *d = PremultipliedColorU8::from_rgba((o[0] as u8).min(a), (o[1] as u8).min(a), (o[2] as u8).min(a), a).unwrap_or(*d);
        }
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min((y1 - y0) as usize).max(1);
    // Below about 64k pixels the threads cost more than they save: a particle is drawn this way, up to 1000 a preset.
    if threads <= 1 || i64::from(x1 - x0) * i64::from(y1 - y0) < 65_536 {
        for (j, row) in rows.chunks_mut(width).enumerate() {
            draw_row(y0 + j as i32, row);
        }
        return;
    }
    let rows_per_chunk = ((y1 - y0) as usize).div_ceil(threads);
    std::thread::scope(|scope| {
        for (i, chunk) in rows.chunks_mut(rows_per_chunk * width).enumerate() {
            let draw_row = &draw_row;
            scope.spawn(move || {
                for (j, row) in chunk.chunks_mut(width).enumerate() {
                    draw_row(y0 + (i * rows_per_chunk + j) as i32, row);
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_core::image_effects::effect_def;

    fn effect(type_name: &str, props: &[(&str, serde_json::Value)]) -> PresetEffect {
        let mut e = PresetEffect::new(effect_def(type_name).unwrap());
        for (k, v) in props {
            e.set_raw(k, v.clone());
        }
        e
    }

    fn run(e: &PresetEffect, image: RgbaImage) -> RgbaImage {
        match apply(e, image) {
            Applied::Done(Some(i)) => i,
            _ => panic!("not applied"),
        }
    }

    #[test]
    fn outside_border_grows_the_image_and_rounds_its_corners() {
        let image = RgbaImage::from_pixel(10, 8, image::Rgba([0, 255, 0, 255]));
        let out = run(&effect("DrawBorder", &[("Size", 3.into()), ("Color", "255, 0, 0".into())]), image);
        assert_eq!(out.dimensions(), (16, 14));
        assert_eq!(out.get_pixel(1, 7).0, [255, 0, 0, 255]);
        assert_eq!(out.get_pixel(3, 3).0, [0, 255, 0, 255]);
        assert!(out.get_pixel(0, 0)[3] < 255, "round joins leave the outer corner partly transparent");
    }

    #[test]
    fn checkerboard_alternates_squares_behind_the_image() {
        let image = RgbaImage::new(8, 8);
        let out = run(&effect("DrawCheckerboard", &[("Size", 2.into()), ("Color", "0, 0, 0".into()), ("Color2", "255, 255, 255".into())]), image);
        assert_eq!(out.get_pixel(0, 0).0, [0, 0, 0, 255]);
        assert_eq!(out.get_pixel(2, 0).0, [255, 255, 255, 255]);
        assert_eq!(out.get_pixel(2, 2).0, [0, 0, 0, 255]);
    }

    #[test]
    fn background_fills_under_transparent_pixels() {
        let mut image = RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 255, 255]));
        image.put_pixel(0, 0, image::Rgba([0, 0, 0, 0]));
        let out = run(&effect("DrawBackground", &[("Color", "255, 0, 0".into())]), image);
        assert_eq!(out.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(out.get_pixel(1, 1).0, [0, 0, 255, 255]);
    }

    #[test]
    fn positions_follow_the_placement() {
        assert_eq!(get_position(1, (5, 5), (100, 50), (20, 10)), (5, 5));
        assert_eq!(get_position(1024, (5, 5), (100, 50), (20, 10)), (75, 35));
        assert_eq!(get_position(32, (5, 5), (100, 50), (21, 11)), (40, 20));
    }

    #[test]
    fn unsafe_paths_are_refused() {
        assert!(safe_local_file_path("").is_none());
        assert!(safe_local_file_path("\\\\server\\share\\a.png").is_none());
        assert!(safe_local_file_path("//server/share/a.png").is_none());
        assert!(safe_local_file_path("http://example.com/a.png").is_none());
        assert!(safe_local_file_path("file://server/share/a.png").is_none());
        assert!(safe_local_file_path("a.png").is_some_and(|p| p.is_absolute()));
    }

    #[test]
    fn missing_files_leave_the_image() {
        let image = RgbaImage::from_pixel(4, 4, image::Rgba([1, 2, 3, 255]));
        for (t, p) in [("DrawImage", "ImageLocation"), ("DrawBackgroundImage", "ImageFilePath"), ("DrawParticles", "ImageFolder")] {
            let out = run(&effect(t, &[(p, "no-such-file-here.png".into())]), image.clone());
            assert_eq!(out, image, "{t}");
        }
    }
}
