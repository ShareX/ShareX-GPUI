//! The Drawings effects of the effect browser (`Core/ImageEffects/Drawings`, and the Border, Candy cane border and
//! Fake hair effects whose C# files are with the filters): their definitions, sorted by name, then each effect's code
//! in the same order.

use super::helpers::*;
use super::skia::*;
use super::{effect, params, EffectCategory::*, EffectDefinition, Param, Values};
use image::RgbaImage;
use tiny_skia::{FillRule, IntSize, LineCap, LineJoin, Path, PathBuilder, Pixmap, Rect, Stroke, Transform};

pub(super) fn definitions() -> Vec<EffectDefinition> {
    vec![
        effect(
            "draw_background",
            "Background",
            "Draws a solid color background behind the image.",
            "image-effect/paint-bucket",
            Drawings,
            params![Param::color("color", "Color", [0, 0, 0, 255])],
            draw_background,
        ),
        effect(
            "draw_background_image",
            "Background image",
            "Draws a background image behind the source image.",
            "app/image",
            Drawings,
            params![
                Param::file_path("image_file_path", "Image file path"),
                Param::toggle("center", "Center", true),
                Param::toggle("tile", "Tile", false),
            ],
            draw_background_image,
        ),
        effect(
            "border",
            "Border",
            "Adds a border to the image.",
            "image-effect/frame",
            Drawings,
            params![
                Param::choice("type", "Type", &["Outside", "Inside"], 0),
                Param::int_slider("size", "Size", 1, 100, 5),
                Param::choice("dash_style", "Dash style", &["Solid", "Dash", "Dot", "Dash Dot"], 0),
                Param::color("color", "Color", [0, 0, 0, 255]),
            ],
            border,
        ),
        effect(
            "candy_cane_border",
            "Candy Cane Border",
            "Adds a candy cane striped border around the image.",
            "image-effect/candy-cane",
            Drawings,
            params![
                Param::int_slider("border_width", "Border Width", 1, 200, 10),
                Param::slider("stripe_width", "Stripe Width", 2.0, 60.0, 12.0),
                Param::color("color_a", "Color A", [220, 20, 20, 255]),
                Param::color("color_b", "Color B", [255, 255, 255, 255]),
                Param::slider("gloss", "Gloss", 0.0, 100.0, 50.0),
                Param::toggle("rounded_corners", "Rounded Corners", true),
            ],
            candy_cane_border,
        ),
        effect(
            "draw_checkerboard",
            "Checkerboard",
            "Draws a checkerboard pattern behind the image.",
            "image-effect/checkerboard",
            Drawings,
            params![
                Param::int_number("size", "Size", 1, 100, 10),
                Param::color("color", "Color", [211, 211, 211, 255]),
                Param::color("color2", "Color 2", [255, 255, 255, 255]),
            ],
            draw_checkerboard,
        ),
        effect(
            "confetti",
            "Confetti",
            "Scatters colorful confetti pieces over the image.",
            "image-effect/party-popper",
            Drawings,
            params![
                Param::int_slider("count", "Count", 10, 1000, 150),
                Param::int_slider("min_size", "Min size", 2, 40, 4),
                Param::int_slider("max_size", "Max size", 4, 80, 12),
                Param::slider("opacity", "Opacity", 0.0, 100.0, 90.0),
                Param::toggle("background", "Background", false),
            ],
            confetti,
        ),
        effect(
            "fake_cursor",
            "Fake cursor",
            "Draws fake mouse cursors at random positions on the image.",
            "image-editor/cursor",
            Drawings,
            params![
                Param::int_slider("count", "Count", 1, 200, 1),
                Param::slider("scale", "Scale", 0.5, 5.0, 1.0).ticks(0.5, true),
                Param::toggle("random_size", "Random size", false),
                Param::slider("random_size_min", "Random size min", 0.5, 5.0, 0.5).ticks(0.5, true),
                Param::slider("random_size_max", "Random size max", 0.5, 5.0, 2.0).ticks(0.5, true),
                Param::toggle("random_angle", "Random angle", false),
                Param::int_number("random_angle_min", "Random angle min", 0, 360, 0),
                Param::int_number("random_angle_max", "Random angle max", 0, 360, 360),
                Param::color("fill_color", "Fill color", [255, 255, 255, 255]),
                Param::color("border_color", "Border color", [0, 0, 0, 255]),
            ],
            fake_cursor,
        ),
        effect(
            "fake_hair",
            "Fake Hair",
            "Scatters realistic hair strands over the image to annoy your friends.",
            "app/scissors",
            Drawings,
            params![
                Param::int_slider("count", "Hair Count", 1, 100, 1),
                Param::slider("length", "Length", 20.0, 600.0, 180.0),
                Param::slider("thickness", "Thickness", 0.5, 4.0, 1.0).ticks(0.1, false).format("{0:0.0}"),
                Param::slider("curliness", "Curliness", 0.0, 100.0, 30.0),
                Param::color("hair_color", "Hair Color", [20, 15, 10, 220]),
            ],
            fake_hair,
        ),
        effect(
            "gradient_overlay",
            "Gradient overlay",
            "Blends a two-color gradient overlay on the image.",
            "image-effect/paint-brush",
            Drawings,
            params![
                Param::color("color1", "Start color", [255, 0, 128, 255]),
                Param::color("color2", "End color", [0, 128, 255, 255]),
                Param::int_slider("angle", "Angle", 0, 360, 0),
                Param::slider("opacity", "Opacity", 0.0, 100.0, 50.0),
            ],
            gradient_overlay,
        ),
        effect(
            "draw_image",
            "Image",
            "Draws an image overlay on the source image.",
            "app/image-add",
            Drawings,
            params![
                Param::file_path("image_location", "Image location"),
                Param::choice("placement", "Placement", PLACEMENTS, 0),
                Param::int_number("offset_x", "Offset X", -10000, 10000, 0),
                Param::int_number("offset_y", "Offset Y", -10000, 10000, 0),
                Param::choice("size_mode", "Size mode", &["Don't resize", "Absolute size", "Percentage of watermark", "Percentage of canvas"], 0),
                Param::int_number("size_width", "Size width", -1, 10000, 0),
                Param::int_number("size_height", "Size height", -1, 10000, 0),
                Param::choice(
                    "rotate_flip",
                    "Rotate / flip",
                    &["None", "Rotate 90", "Rotate 180", "Rotate 270", "Flip X", "Rotate 90 Flip X", "Flip Y", "Rotate 90 Flip Y"],
                    0
                ),
                Param::toggle("tile", "Tile", false),
                Param::toggle("auto_hide", "Auto hide", false),
                Param::choice(
                    "interpolation_mode",
                    "Interpolation mode",
                    &["High quality bicubic", "Bicubic", "High quality bilinear", "Bilinear", "Nearest neighbor"],
                    0
                ),
                Param::choice("compositing_mode", "Compositing mode", &["Source over", "Source copy"], 0),
                Param::int_slider("opacity", "Opacity", 0, 100, 100),
            ],
            draw_image,
        ),
        effect(
            "draw_line",
            "Line",
            "Draws a line on the image.",
            "image-editor/line",
            Drawings,
            params![
                Param::int_number("start_x", "Start X", -10000, 10000, 0),
                Param::int_number("start_y", "Start Y", -10000, 10000, 0),
                Param::int_number("end_x", "End X", -10000, 10000, 200),
                Param::int_number("end_y", "End Y", -10000, 10000, 0),
                Param::color("color", "Color", [255, 255, 255, 255]),
                Param::slider("thickness", "Thickness", 0.5, 100.0, 4.0),
            ],
            draw_line,
        ),
        effect(
            "draw_particles",
            "Particles",
            "Draws particle images on the source image.",
            "app/sparkles",
            Drawings,
            params![
                Param::file_path("image_folder", "Image folder"),
                Param::int_number("image_count", "Image count", 1, 1000, 1),
                Param::toggle("background", "Background", false),
                Param::toggle("random_size", "Random size", false),
                Param::int_number("random_size_min", "Random size min", 1, 10000, 64),
                Param::int_number("random_size_max", "Random size max", 1, 10000, 128),
                Param::toggle("random_angle", "Random angle", false),
                Param::int_number("random_angle_min", "Random angle min", 0, 360, 0),
                Param::int_number("random_angle_max", "Random angle max", 0, 360, 360),
                Param::toggle("random_opacity", "Random opacity", false),
                Param::int_number("random_opacity_min", "Random opacity min", 0, 100, 0),
                Param::int_number("random_opacity_max", "Random opacity max", 0, 100, 100),
                Param::toggle("no_overlap", "No overlap", false),
                Param::int_number("no_overlap_offset", "No overlap offset", 0, 1000, 0),
                Param::toggle("edge_overlap", "Edge overlap", false),
            ],
            draw_particles,
        ),
        effect(
            "draw_shape",
            "Shape",
            "Draws a shape on the image.",
            "image-effect/shapes",
            Drawings,
            params![
                Param::choice("shape", "Shape", &["Rectangle", "Rounded rectangle", "Ellipse", "Triangle", "Diamond"], 0),
                Param::choice("placement", "Placement", PLACEMENTS, 0),
                Param::int_number("offset_x", "Offset X", -10000, 10000, 0),
                Param::int_number("offset_y", "Offset Y", -10000, 10000, 0),
                Param::int_number("size_width", "Size width", -1, 10000, 100),
                Param::int_number("size_height", "Size height", -1, 10000, 100),
                Param::color("color", "Color", [255, 255, 255, 255]),
            ],
            draw_shape,
        ),
        effect(
            "snowflakes",
            "Snowflakes",
            "Scatters snowflakes over the image.",
            "image-effect/snowflake",
            Drawings,
            params![
                Param::int_slider("count", "Count", 10, 500, 80),
                Param::int_slider("min_size", "Min size", 2, 20, 3),
                Param::int_slider("max_size", "Max size", 4, 60, 14),
                Param::slider("opacity", "Opacity", 0.0, 100.0, 85.0),
                Param::toggle("random_angle", "Random angle", true),
                Param::toggle("background", "Background", false),
            ],
            snowflakes,
        ),
        effect(
            "draw_text",
            "Text",
            "Draws text on the image.",
            "image-editor/text",
            Drawings,
            params![
                Param::text("text", "Text", "Text"),
                Param::choice("placement", "Placement", PLACEMENTS, 0),
                Param::int_number("offset_x", "Offset X", -10000, 10000, 0),
                Param::int_number("offset_y", "Offset Y", -10000, 10000, 0),
                Param::int_number("angle", "Angle", -360, 360, 0),
                Param::toggle("auto_hide", "Auto hide", false),
                Param::text("font_family", "Font family", "Arial"),
                Param::slider("font_size", "Font size", 1.0, 500.0, 36.0),
                Param::toggle("bold", "Bold", false),
                Param::toggle("italic", "Italic", false),
                Param::color("color", "Color", [235, 235, 235, 255]),
                Param::toggle("outline", "Outline", false),
                Param::int_number("outline_size", "Outline size", 1, 100, 5),
                Param::color("outline_color", "Outline color", [235, 0, 0, 255]),
                Param::toggle("shadow", "Shadow", false),
                Param::int_number("shadow_offset_x", "Shadow offset X", -1000, 1000, 0),
                Param::int_number("shadow_offset_y", "Shadow offset Y", -1000, 1000, 5),
                Param::color("shadow_color", "Shadow color", [0, 0, 0, 125]),
            ],
            draw_text_effect,
        ),
        effect(
            "text_watermark",
            "Text watermark",
            "Draws a text watermark with background on the image.",
            "image-effect/text-cursor",
            Drawings,
            params![
                Param::text("text", "Text", "Text watermark"),
                Param::choice("placement", "Placement", PLACEMENTS, 8),
                Param::int_number("offset_x", "Offset X", -10000, 10000, 5),
                Param::int_number("offset_y", "Offset Y", -10000, 10000, 5),
                Param::toggle("auto_hide", "Auto hide", false),
                Param::text("font_family", "Font family", "Arial"),
                Param::slider("font_size", "Font size", 1.0, 500.0, 15.0),
                Param::toggle("bold", "Bold", false),
                Param::toggle("italic", "Italic", false),
                Param::color("text_color", "Text color", [235, 235, 235, 255]),
                Param::toggle("draw_text_shadow", "Draw text shadow", false),
                Param::color("text_shadow_color", "Text shadow color", [0, 0, 0, 255]),
                Param::int_number("text_shadow_offset_x", "Text shadow offset X", -1000, 1000, -1),
                Param::int_number("text_shadow_offset_y", "Text shadow offset Y", -1000, 1000, -1),
                Param::int_number("corner_radius", "Corner radius", 0, 100, 4),
                Param::int_number("padding_left", "Padding left", 0, 100, 5),
                Param::int_number("padding_top", "Padding top", 0, 100, 5),
                Param::int_number("padding_right", "Padding right", 0, 100, 5),
                Param::int_number("padding_bottom", "Padding bottom", 0, 100, 5),
                Param::toggle("draw_border", "Draw border", true),
                Param::color("border_color", "Border color", [0, 0, 0, 255]),
                Param::int_number("border_size", "Border size", 0, 50, 1),
                Param::toggle("draw_background", "Draw background", true),
                Param::color("background_color", "Background color", [42, 47, 56, 255]),
            ],
            text_watermark,
        ),
    ]
}

// ---------------------------------------------------------------------------------------------------------------------
// Background

/// `DrawBackgroundEffect`: the color drawn first, the image over it.
fn draw_background(source: &RgbaImage, v: &Values) -> RgbaImage {
    let (w, h) = (source.width(), source.height());
    let mut out = Pixmap::new(w, h).expect("non-empty size");
    if let Some(rect) = Rect::from_xywh(0.0, 0.0, w as f32, h as f32) {
        out.fill_rect(rect, &solid(v.color("color"), true), Transform::identity(), None);
    }
    draw_layer(&mut out, &to_pixmap(source), 0, 0, Blend::SrcOver, 1.0);
    from_pixmap(&out)
}

// ---------------------------------------------------------------------------------------------------------------------
// Background image

/// Loads an image file (`SKBitmap.Decode`), premultiplied; `None` when it is missing or cannot be read.
fn load(path: &str) -> Option<Pixmap> {
    if path.trim().is_empty() || !std::path::Path::new(path).is_file() {
        return None;
    }
    decode(path).map(|image| to_pixmap(&image))
}

/// The image file at `path`, read by its content whatever its extension says, as `SKBitmap.Decode` does.
fn decode(path: &str) -> Option<RgbaImage> {
    let image = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok()?.to_rgba8();
    (image.width() > 0 && image.height() > 0).then_some(image)
}

/// `DrawBackgroundImageEffect`: an image behind the source, filling it (keeping its aspect ratio) or tiled.
fn draw_background_image(source: &RgbaImage, v: &Values) -> RgbaImage {
    let Some(background) = load(&expand_variables(v.text("image_file_path"))) else {
        return source.clone();
    };
    let (w, h) = (source.width() as i32, source.height() as i32);
    let (bw, bh) = (background.width() as i32, background.height() as i32);
    let center = v.bool("center");
    let mut canvas = Pixmap::new(w as u32, h as u32).expect("non-empty size");
    if v.bool("tile") {
        let (tile_x, tile_y) = if center { ((w - bw) / 2 % bw, (h - bh) / 2 % bh) } else { (0, 0) };
        let sampler = Sampler::new(&background, CATMULL_ROM, true);
        let (ox, oy) = (tile_x as f32, tile_y as f32);
        draw_sampled(&mut canvas, &sampler, RectI::new(0, 0, w, h), |px, py| (px - ox, py - oy), 255, Blend::SrcOver);
    } else {
        let aspect = bw as f32 / bh as f32;
        let mut width = w;
        let mut height = (width as f32 / aspect) as i32;
        if height < h {
            height = h;
            width = (height as f32 * aspect) as i32;
        }
        let x = if center { (w - width) / 2 } else { 0 };
        let y = if center { (h - height) / 2 } else { 0 };
        draw_image_rect(&mut canvas, &background, RectI::new(x, y, x + width, y + height), CATMULL_ROM, 255, Blend::SrcOver);
    }
    draw_layer(&mut canvas, &to_pixmap(source), 0, 0, Blend::SrcOver, 1.0);
    from_pixmap(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Border

fn border(source: &RgbaImage, v: &Values) -> RgbaImage {
    let size = v.int("size");
    if size <= 0 {
        return source.clone();
    }
    let outside = v.choice("type") == 0;
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let grow = if outside { size as i64 * 2 } else { 0 };
    super::helpers::check_size(sw as i64 + grow, sh as i64 + grow);
    let (nw, nh) = if outside { (sw + size * 2, sh + size * 2) } else { (sw, sh) };
    let mut canvas = Pixmap::new(nw as u32, nh as u32).expect("non-empty size");
    let offset = if outside { size } else { 0 };
    draw_bitmap(&mut canvas, source, offset, offset);
    let s = size as f32;
    let intervals: Option<Vec<f32>> = match v.choice("dash_style") {
        1 => Some(vec![s * 3.0, s]),
        2 => Some(vec![s, s]),
        3 => Some(vec![s * 3.0, s, s, s]),
        _ => None,
    };
    let half = s / 2.0;
    let (right, bottom) = if outside { (nw as f32 - half, nh as f32 - half) } else { (sw as f32 - half, sh as f32 - half) };
    // A first dash as long as the whole rectangle leaves it closed, joined at its first corner as an undashed one is
    // (measured against SkiaSharp; tiny-skia's dash would open it there).
    let perimeter = 2.0 * ((right - half).abs() + (bottom - half).abs());
    let intervals = intervals.filter(|i| i[0] < perimeter);
    // An inside border wider than half the image inverts the rectangle. `DrawRect` sorts it, but a dashed one is
    // stroked as the path of the rectangle as given (`SkPath::Rect`, from its left top corner clockwise), which puts
    // the dash's open ends at the unsorted corner.
    let path = if intervals.is_some() {
        let mut pb = PathBuilder::new();
        pb.move_to(half, half);
        pb.line_to(right, half);
        pb.line_to(right, bottom);
        pb.line_to(half, bottom);
        pb.close();
        pb.finish()
    } else {
        tiny_skia::Rect::from_ltrb(half.min(right), half.min(bottom), half.max(right), half.max(bottom)).map(PathBuilder::from_rect)
    };
    if let Some(path) = path {
        let stroke = tiny_skia::Stroke { width: s, dash: intervals.and_then(|i| tiny_skia::StrokeDash::new(i, 0.0)), ..Default::default() };
        canvas.stroke_path(&path, &paint(v.color("color")), &stroke, tiny_skia::Transform::identity(), None);
    }
    from_pixmap(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Candy Cane Border

fn candy_cane_border(source: &RgbaImage, v: &Values) -> RgbaImage {
    let bw = clamp_i(v.int("border_width"), 1, 500);
    let sw = v.f32("stripe_width").clamp(1.0, 200.0);
    let gloss = v.f32("gloss").clamp(0.0, 100.0) / 100.0;
    let rounded = v.bool("rounded_corners");
    let (ca, cb) = (v.color("color_a"), v.color("color_b"));
    let (iw, ih) = (source.width() as i32, source.height() as i32);
    let (nw, nh) = (iw + bw * 2, ih + bw * 2);
    let f = |c: u8| c as f32 / 255.0;
    let corner = if rounded { bw as f32 * 0.4 } else { 0.0 };
    let fbw = bw as f32;
    let (inner_l, inner_t) = (fbw, fbw);
    let inner_r = (bw + iw - 1) as f32;
    let inner_b = (bw + ih - 1) as f32;
    let (img_w, img_h) = (iw as f32, ih as f32);
    let px = par_rows(nw as usize, nh as usize, |y, row| {
        let y = y as i32;
        let in_top = y < bw;
        let in_bottom = y >= bw + ih;
        for (x, d) in row.iter_mut().enumerate() {
            let x = x as i32;
            if !in_top && !in_bottom && x >= bw && x < bw + iw {
                continue;
            }
            let (fx, fy) = (x as f32, y as f32);
            let cx = fx.clamp(inner_l, inner_r);
            let cy = fy.clamp(inner_t, inner_b);
            let dist = ((fx - cx) * (fx - cx) + (fy - cy) * (fy - cy)).sqrt();
            let cross = (dist / fbw).clamp(0.0, 1.0);
            let along = if cy == inner_t && cx > inner_l {
                cx - inner_l
            } else if cx == inner_r && cy > inner_t {
                img_w + (cy - inner_t)
            } else if cy == inner_b && cx < inner_r {
                img_w + img_h + (inner_r - cx)
            } else if cx == inner_l && cy < inner_b {
                img_w * 2.0 + img_h + (inner_b - cy)
            } else if cx == inner_r && cy == inner_t {
                img_w
            } else if cx == inner_r && cy == inner_b {
                img_w + img_h
            } else if cx == inner_l && cy == inner_b {
                img_w * 2.0 + img_h
            } else {
                0.0
            };
            if rounded && corner > 0.0 {
                let in_cx = fx < corner || fx > (nw - 1) as f32 - corner;
                let in_cy = fy < corner || fy > (nh - 1) as f32 - corner;
                if in_cx && in_cy {
                    let ocx = if fx < corner { corner } else { (nw - 1) as f32 - corner };
                    let ocy = if fy < corner { corner } else { (nh - 1) as f32 - corner };
                    if ((fx - ocx) * (fx - ocx) + (fy - ocy) * (fy - ocy)).sqrt() > corner {
                        *d = TRANSPARENT;
                        continue;
                    }
                }
            }
            let phase = (along + cross * fbw) / sw;
            let mut t = ((phase * std::f32::consts::PI * 2.0).sin() + 1.0) * 0.5;
            t = if t < 0.5 { smooth_step(0.15, 0.45, t) } else { 1.0 - smooth_step(0.55, 0.85, 1.0 - t) };
            let mut r = lerp(f(ca[0]), f(cb[0]), t);
            let mut g = lerp(f(ca[1]), f(cb[1]), t);
            let mut b = lerp(f(ca[2]), f(cb[2]), t);
            if gloss > 0.001 {
                let centered = (cross - 0.5) * 2.0;
                let highlight = (-3.0 * centered * centered).exp();
                let dark_edge = 1.0 - 0.15 * (1.0 - highlight);
                let combined = dark_edge + highlight * 0.25 * gloss;
                r = (r * combined).clamp(0.0, 1.0);
                g = (g * combined).clamp(0.0, 1.0);
                b = (b * combined).clamp(0.0, 1.0);
            }
            *d = [round_half_even(r * 255.0) as u8, round_half_even(g * 255.0) as u8, round_half_even(b * 255.0) as u8, 255];
        }
    });
    let mut canvas = to_pixmap(&px);
    draw_bitmap(&mut canvas, source, bw, bw);
    from_pixmap(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Checkerboard

/// `DrawCheckerboardEffect`: a repeating 2 x 2 pattern of `size` squares at the origin, the image over it.
fn draw_checkerboard(source: &RgbaImage, v: &Values) -> RgbaImage {
    let size = v.int("size").max(1) as usize;
    let premul = |c: Px| tiny_skia::ColorU8::from_rgba(c[0], c[1], c[2], c[3]).premultiply();
    let (c1, c2) = (premul(v.color("color")), premul(v.color("color2")));
    let (w, h) = (source.width(), source.height());
    let mut out = Pixmap::new(w, h).expect("non-empty size");
    for (i, p) in out.pixels_mut().iter_mut().enumerate() {
        let (x, y) = (i % w as usize, i / w as usize);
        *p = if (x / size + y / size).is_multiple_of(2) { c1 } else { c2 };
    }
    draw_layer(&mut out, &to_pixmap(source), 0, 0, Blend::SrcOver, 1.0);
    from_pixmap(&out)
}

// ---------------------------------------------------------------------------------------------------------------------
// Confetti

const CONFETTI_COLORS: [Px; 10] = [
    [255, 56, 96, 255],
    [255, 165, 0, 255],
    [255, 215, 0, 255],
    [0, 200, 83, 255],
    [0, 176, 255, 255],
    [156, 39, 176, 255],
    [255, 64, 129, 255],
    [0, 230, 118, 255],
    [255, 234, 0, 255],
    [29, 233, 182, 255],
];

/// `ConfettiImageEffect`: rotated rectangles, ovals and triangles in party colors.
fn confetti(source: &RgbaImage, v: &Values) -> RgbaImage {
    let count = v.int("count");
    if count <= 0 {
        return source.clone();
    }
    let alpha = (v.f32("opacity") / 100.0).clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return source.clone();
    }
    let (min_setting, max_setting) = (v.int("min_size"), v.int("max_size"));
    let min_size = 2.max(min_setting.min(max_setting));
    let max_size = min_size.max(max_setting);
    let background = v.bool("background");
    let mut canvas = start(source, background);
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let mut random = DotNetRandom::shared();
    for _ in 0..count {
        let x = random.next_range(0, sw) as f32;
        let y = random.next_range(0, sh) as f32;
        let w = random.next_range(min_size, max_size + 1) as f32;
        let h = random.next_range(min_size, max_size + 1) as f32;
        let angle = random.next_range(0, 360) as f32;
        let c = CONFETTI_COLORS[random.next_max(CONFETTI_COLORS.len() as i32) as usize];
        let p = solid(with_alpha(c, (c[3] as f32 * alpha) as u8), true);
        let ts = Transform::from_translate(x, y).pre_concat(Transform::from_rotate(angle));
        let path = match random.next_max(3) {
            0 => Rect::from_xywh(-w / 2.0, -h / 2.0, w, h).map(PathBuilder::from_rect),
            1 => Rect::from_ltrb(-w / 2.0, -h / 2.0, w / 2.0, h / 2.0).and_then(PathBuilder::from_oval),
            _ => {
                let mut pb = PathBuilder::new();
                pb.move_to(0.0, -h / 2.0);
                pb.line_to(w / 2.0, h / 2.0);
                pb.line_to(-w / 2.0, h / 2.0);
                pb.close();
                pb.finish()
            }
        };
        if let Some(path) = path {
            canvas.fill_path(&path, &p, FillRule::Winding, ts, None);
        }
    }
    finish(canvas, source, background)
}

// ---------------------------------------------------------------------------------------------------------------------
// Fake cursor

/// The arrow of `FakeCursorImageEffect`: a standard pointer about 15 x 23 pixels at a scale of one.
const CURSOR_OUTLINE: [(f32, f32); 7] = [(0.0, 0.0), (0.0, 20.4), (5.7, 15.6), (9.6, 23.4), (12.6, 22.2), (8.7, 14.4), (15.3, 14.4)];

/// `FakeCursorImageEffect`: arrow pointers at random places, of random sizes and angles when asked.
fn fake_cursor(source: &RgbaImage, v: &Values) -> RgbaImage {
    let count = v.int("count").clamp(1, 200);
    let (scale_setting, random_size) = (v.f32("scale"), v.bool("random_size"));
    let (size_min, size_max) = (v.f32("random_size_min"), v.f32("random_size_max"));
    let random_angle = v.bool("random_angle");
    let (angle_min, angle_max) = (v.int("random_angle_min"), v.int("random_angle_max"));
    let (fill, border) = (v.color("fill_color"), v.color("border_color"));
    let mut canvas = to_pixmap(source);
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let mut pb = PathBuilder::new();
    pb.move_to(CURSOR_OUTLINE[0].0, CURSOR_OUTLINE[0].1);
    for &(x, y) in &CURSOR_OUTLINE[1..] {
        pb.line_to(x, y);
    }
    pb.close();
    let Some(path) = pb.finish() else { return source.clone() };
    let border_stroke = stroke(1.5, LineCap::Butt, LineJoin::Round);
    let mut random = DotNetRandom::shared();
    for _ in 0..count {
        let scale = if random_size { size_min + random.next_single() * (size_min.max(size_max) - size_min) } else { scale_setting };
        let scale = scale.clamp(0.5, 5.0);
        let (cursor_width, cursor_height) = (15.3 * scale, 23.4 * scale);
        let x = random.next_range(0, 1.max(sw - cursor_width as i32)) as f32;
        let y = random.next_range(0, 1.max(sh - cursor_height as i32)) as f32;
        let mut ts = Transform::from_translate(x, y);
        if random_angle {
            let (min_a, max_a) = (angle_min.min(angle_max), angle_min.max(angle_max));
            let angle = if min_a == max_a { min_a } else { random.next_range(min_a, max_a) };
            ts = ts.pre_concat(Transform::from_rotate_at(angle as f32, cursor_width / 2.0, cursor_height / 2.0));
        }
        ts = ts.pre_scale(scale, scale);
        canvas.stroke_path(&path, &solid(border, true), &border_stroke, ts, None);
        canvas.fill_path(&path, &solid(fill, true), FillRule::Winding, ts, None);
    }
    from_pixmap(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Fake Hair

/// The xorshift `FakeHairImageEffect.NextFloat` draws from.
fn next_float(state: &mut i32) -> f32 {
    *state ^= *state << 13;
    *state ^= *state >> 17;
    *state ^= *state << 5;
    (*state & 0x7FFF_FFFF) as f32 / i32::MAX as f32
}

fn fake_hair(s: &RgbaImage, v: &Values) -> RgbaImage {
    // Seeded from `Environment.TickCount` in C#: a new pattern every time.
    let ticks = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_millis() as i32);
    fake_hair_seeded(s, v, if ticks == 0 { 1 } else { ticks })
}

fn fake_hair_seeded(s: &RgbaImage, v: &Values, mut rng: i32) -> RgbaImage {
    let count = v.int("count").clamp(0, 1000);
    if count == 0 {
        return s.clone();
    }
    let length = v.f32("length").clamp(5.0, 2000.0);
    let thickness = v.f32("thickness").clamp(0.2, 20.0);
    let curliness = v.f32("curliness").clamp(0.0, 100.0) / 100.0;
    let (w, h) = (s.width() as f32, s.height() as f32);
    let hair = v.color("hair_color");
    let mut pm = to_pixmap(s);
    for _ in 0..count {
        let start_x = next_float(&mut rng) * w;
        let start_y = next_float(&mut rng) * h;
        let base_angle = next_float(&mut rng) * std::f32::consts::PI * 2.0;
        let variation = (next_float(&mut rng) - 0.5) * 0.3;
        let vary = |c: u8| to_byte(c as f32 + c as f32 * variation);
        let (hr, hg, hb) = (vary(hair[0]), vary(hair[1]), vary(hair[2]));
        let ha = to_byte(180.0 + next_float(&mut rng) * 75.0);
        let hair_thickness = thickness * (0.6 + next_float(&mut rng) * 0.8);
        let hair_length = length * (0.5 + next_float(&mut rng) * 0.7);
        let segments = 8.max((hair_length / 6.0) as i32);
        let seg_len = hair_length / segments as f32;
        let max_turn = curliness * 0.35;
        let mut pb = PathBuilder::new();
        let (mut px, mut py) = (start_x, start_y);
        pb.move_to(px, py);
        let mut angle = base_angle;
        for _ in 1..=segments {
            angle += (next_float(&mut rng) - 0.5) * 2.0 * max_turn;
            px += angle.cos() * seg_len;
            py += angle.sin() * seg_len;
            pb.line_to(px, py);
        }
        let Some(path) = pb.finish() else { continue };
        let stroke = Stroke { width: hair_thickness, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() };
        pm.stroke_path(&path, &paint([hr, hg, hb, ha]), &stroke, Transform::identity(), None);
        if hair_thickness > 0.8 {
            let sheen = [to_byte(hr as f32 + 60.0), to_byte(hg as f32 + 50.0), to_byte(hb as f32 + 40.0), ha / 4];
            let stroke = Stroke { width: hair_thickness * 0.3, ..stroke };
            pm.stroke_path(&path, &paint(sheen), &stroke, Transform::from_translate(0.3, -0.3), None);
        }
    }
    from_pixmap(&pm)
}

// ---------------------------------------------------------------------------------------------------------------------
// Gradient overlay

/// `GradientOverlayImageEffect`: a two-color linear gradient across the diagonal at `angle`, blended with Overlay.
fn gradient_overlay(source: &RgbaImage, v: &Values) -> RgbaImage {
    let alpha = (v.f32("opacity") / 100.0).clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return source.clone();
    }
    let (w, h) = (source.width() as f32, source.height() as f32);
    let (cx, cy) = (w / 2.0, h / 2.0);
    let rad = v.int("angle") as f32 * std::f32::consts::PI / 180.0;
    let diagonal = diagonal_of(source) / 2.0;
    let start = (cx - rad.cos() * diagonal, cy - rad.sin() * diagonal);
    let end = (cx + rad.cos() * diagonal, cy + rad.sin() * diagonal);
    let fade = |c: Px| with_alpha(c, (c[3] as f32 * alpha) as u8);
    let colors = [fade(v.color("color1")), fade(v.color("color2"))];
    let mut canvas = canvas_from_image(source);
    if let Some(shader) = sharex_render::sk_shader::Shader::linear(start, end, &colors, Some(&[0.0, 1.0]), sharex_render::sk_shader::TileMode::Clamp) {
        canvas.fill_rect_shader(0.0, 0.0, w, h, &shader, sharex_render::sk_canvas::BlendMode::Overlay, false);
    }
    from_canvas(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Image

/// `DrawingEffectHelpers.GetSamplingOptions` of a `DrawingInterpolationMode` index.
fn sampling_of(mode: usize) -> Sampling {
    match mode {
        1 | 2 => MITCHELL,
        3 => Sampling::Linear,
        4 => Sampling::Nearest,
        _ => CATMULL_ROM,
    }
}

/// `DrawingEffectHelpers.RotateFlip` of a `DrawingImageRotateFlipType` index (in its option order).
fn rotate_flip(image: &RgbaImage, kind: usize) -> RgbaImage {
    use image::imageops;
    match kind {
        1 => imageops::rotate90(image),
        2 => imageops::rotate180(image),
        3 => imageops::rotate270(image),
        4 => imageops::flip_horizontal(image),
        5 => imageops::flip_horizontal(&imageops::rotate90(image)),
        6 => imageops::flip_vertical(image),
        7 => imageops::flip_vertical(&imageops::rotate90(image)),
        _ => image.clone(),
    }
}

/// `DrawingEffectHelpers.ApplyAspectRatio`: a zero width or height follows the image's aspect ratio.
fn apply_aspect_ratio(width: i32, height: i32, image: (i32, i32)) -> (i32, i32) {
    if width == 0 {
        (round_half_even(height as f32 / image.1 as f32 * image.0 as f32) as i32, height)
    } else if height == 0 {
        (width, round_half_even(width as f32 / image.0 as f32 * image.1 as f32) as i32)
    } else {
        (width, height)
    }
}

/// `DrawImageEffect`: a watermark image at a placement, resized, rotated or tiled.
fn draw_image(source: &RgbaImage, v: &Values) -> RgbaImage {
    let opacity = v.int("opacity").clamp(0, 100);
    let size_mode = v.choice("size_mode");
    let (size_w, size_h) = (v.int("size_width"), v.int("size_height"));
    if opacity < 1 || (size_mode != 0 && size_w <= 0 && size_h <= 0) {
        return source.clone();
    }
    let path = expand_variables(v.text("image_location"));
    if path.trim().is_empty() || !std::path::Path::new(&path).is_file() {
        return source.clone();
    }
    let Some(decoded) = decode(&path) else {
        return source.clone();
    };
    let watermark = rotate_flip(&decoded, v.choice("rotate_flip"));
    let (ww, wh) = (watermark.width() as i32, watermark.height() as i32);
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let image_size = match size_mode {
        1 => apply_aspect_ratio(if size_w == -1 { sw } else { size_w }, if size_h == -1 { sh } else { size_h }, (ww, wh)),
        2 => apply_aspect_ratio(
            round_half_even(size_w as f32 / 100.0 * ww as f32) as i32,
            round_half_even(size_h as f32 / 100.0 * wh as f32) as i32,
            (ww, wh),
        ),
        3 => apply_aspect_ratio(
            round_half_even(size_w as f32 / 100.0 * sw as f32) as i32,
            round_half_even(size_h as f32 / 100.0 * sh as f32) as i32,
            (ww, wh),
        ),
        _ => (ww, wh),
    };
    if image_size.0 <= 0 || image_size.1 <= 0 {
        return source.clone();
    }
    let (x, y) = get_position(v.choice("placement"), (v.int("offset_x"), v.int("offset_y")), (sw, sh), image_size);
    let rect = RectI::new(x, y, x + image_size.0, y + image_size.1);
    if v.bool("auto_hide") && !RectI::new(0, 0, sw, sh).contains(&rect) {
        return source.clone();
    }
    let sampling = sampling_of(v.choice("interpolation_mode"));
    let mode = if v.choice("compositing_mode") == 1 { Blend::Src } else { Blend::SrcOver };
    let alpha = if opacity < 100 { round_half_even(255.0 * (opacity as f32 / 100.0)) as u8 } else { 255 };
    let watermark = to_pixmap(&watermark);
    let mut canvas = to_pixmap(source);
    if v.bool("tile") {
        // An image shader repeating the watermark at its own size from the rectangle's corner, filling the rectangle.
        let sampler = Sampler::new(&watermark, sampling, true);
        let (left, top) = (rect.left as f32, rect.top as f32);
        draw_sampled(&mut canvas, &sampler, rect, |px, py| (px - left, py - top), alpha, mode);
    } else {
        draw_image_rect(&mut canvas, &watermark, rect, sampling, alpha, mode);
    }
    from_pixmap(&canvas)
}

// ---------------------------------------------------------------------------------------------------------------------
// Line

/// `DrawLineEffect`: a round-capped line.
fn draw_line(source: &RgbaImage, v: &Values) -> RgbaImage {
    let thickness = v.f32("thickness");
    let color = v.color("color");
    if thickness <= 0.0 || color[3] == 0 {
        return source.clone();
    }
    let mut out = canvas(source);
    let from = (v.int("start_x") as f32, v.int("start_y") as f32);
    let to = (v.int("end_x") as f32, v.int("end_y") as f32);
    draw_line_px(&mut out, from, to, color, &stroke(thickness, LineCap::Round, LineJoin::Round), Transform::identity());
    from_pixmap(&out)
}

// ---------------------------------------------------------------------------------------------------------------------
// Particles

/// `DrawParticlesEffect.NextInt`: `Random.Shared.Next(min, max)` with the bounds in either order.
fn next_int(random: &mut DotNetRandom, min: i32, max: i32) -> i32 {
    if min == max {
        return min;
    }
    let (min, max) = if min > max { (max, min) } else { (min, max) };
    random.next_range(min, max)
}

/// `DrawParticlesEffect`: random images from a folder scattered over (or behind) the image.
fn draw_particles(source: &RgbaImage, v: &Values) -> RgbaImage {
    let folder = expand_variables(v.text("image_folder"));
    if folder.trim().is_empty() || !std::path::Path::new(&folder).is_dir() {
        return source.clone();
    }
    let Ok(entries) = std::fs::read_dir(&folder) else { return source.clone() };
    let files: Vec<std::path::PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .filter(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| ["png", "jpg", "jpeg"].iter().any(|x| x.eq_ignore_ascii_case(e))))
        .collect();
    if files.is_empty() {
        return source.clone();
    }
    let background = v.bool("background");
    let mut canvas = if background { Pixmap::new(source.width(), source.height()).expect("non-empty size") } else { to_pixmap(source) };
    let options = ParticleOptions {
        random_size: v.bool("random_size").then(|| (v.int("random_size_min"), v.int("random_size_max"))),
        random_angle: v.bool("random_angle").then(|| (v.int("random_angle_min"), v.int("random_angle_max"))),
        random_opacity: v.bool("random_opacity").then(|| (v.int("random_opacity_min"), v.int("random_opacity_max"))),
        no_overlap: v.bool("no_overlap").then(|| v.int("no_overlap_offset")),
        edge_overlap: v.bool("edge_overlap"),
    };
    // Each file loaded once, while the cache stays under 1 GiB; past that a file is loaded for each particle it draws,
    // so a folder of large photos can't use up the memory.
    const CACHE_BYTES: usize = 1 << 30;
    let mut cache: Vec<Option<Option<Pixmap>>> = vec![None; files.len()];
    let mut cached = 0;
    let mut rects: Vec<RectI> = Vec::new();
    let mut random = DotNetRandom::shared();
    for _ in 0..v.int("image_count").clamp(1, 1000) {
        let index = random.next_range(0, files.len() as i32) as usize;
        if cache[index].is_none() {
            let loaded = files[index].to_str().and_then(load);
            let size = loaded.as_ref().map_or(0, |p| p.data().len());
            if cached + size > CACHE_BYTES {
                if let Some(particle) = &loaded {
                    draw_particle(&mut canvas, particle, &options, &mut rects, &mut random);
                }
                continue;
            }
            cached += size;
            cache[index] = Some(loaded);
        }
        if let Some(Some(particle)) = &cache[index] {
            draw_particle(&mut canvas, particle, &options, &mut rects, &mut random);
        }
    }
    if background {
        draw_layer(&mut canvas, &to_pixmap(source), 0, 0, Blend::SrcOver, 1.0);
    }
    from_pixmap(&canvas)
}

struct ParticleOptions {
    random_size: Option<(i32, i32)>,
    random_angle: Option<(i32, i32)>,
    random_opacity: Option<(i32, i32)>,
    no_overlap: Option<i32>,
    edge_overlap: bool,
}

/// `DrawParticlesEffect.DrawParticle`.
fn draw_particle(canvas: &mut Pixmap, particle: &Pixmap, o: &ParticleOptions, rects: &mut Vec<RectI>, random: &mut DotNetRandom) {
    let (pw, ph) = (particle.width() as i32, particle.height() as i32);
    let (width, height) = match o.random_size {
        Some((min, max)) => {
            let size = next_int(random, min.min(max), min.max(max));
            if pw > ph {
                (size, round_half_even_f64(size as f64 * (ph as f64 / pw as f64)) as i32)
            } else if pw < ph {
                (round_half_even_f64(size as f64 * (pw as f64 / ph as f64)) as i32, size)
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
        let x = next_int(random, min_x.min(max_x), min_x.max(max_x));
        let y = next_int(random, min_y.min(max_y), min_y.max(max_y));
        let rect = RectI::new(x, y, x + width, y + height);
        match o.no_overlap {
            Some(offset) if rects.iter().any(|r| r.intersects(&rect.inflate(offset))) => continue,
            _ => break rect,
        }
    };
    rects.push(rect);
    let alpha = match o.random_opacity {
        Some((min, max)) => {
            let opacity = next_int(random, min.min(max), min.max(max)).clamp(0, 100);
            round_half_even(opacity as f32 / 100.0 * 255.0) as i32
        }
        None => 255,
    };
    let alpha = alpha.clamp(0, 255) as u8;
    let angle = o.random_angle.map(|(min, max)| next_int(random, min.min(max), min.max(max)));
    match angle {
        Some(angle) if angle % 360 != 0 => {
            // Rotated: the particle is resampled to its size, then drawn rotated about its center with bilinear
            // filtering (Skia samples the source once through the rotation; the result differs only in softness).
            let Some(mut sized) = Pixmap::new(width as u32, height as u32) else { return };
            draw_image_rect(&mut sized, particle, RectI::new(0, 0, width, height), CATMULL_ROM, alpha, Blend::Src);
            let (mx, my) = (rect.left as f32 + rect.width() as f32 / 2.0, rect.top as f32 + rect.height() as f32 / 2.0);
            let ts = Transform::from_rotate_at(angle as f32, mx, my).pre_translate(rect.left as f32, rect.top as f32);
            let paint = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() };
            canvas.draw_pixmap(0, 0, sized.as_ref(), &paint, ts, None);
        }
        _ => draw_image_rect(canvas, particle, rect, CATMULL_ROM, alpha, Blend::SrcOver),
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Shape

/// `DrawShapeEffect`: a filled shape of a size (-1: the image's) at a placement.
fn draw_shape(source: &RgbaImage, v: &Values) -> RgbaImage {
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let resolve = |value: i32, full: i32| if value == -1 { full } else { value };
    let width = resolve(v.int("size_width"), sw);
    let height = resolve(v.int("size_height"), sh);
    let color = v.color("color");
    if width <= 0 || height <= 0 || color[3] == 0 {
        return source.clone();
    }
    let (x, y) = get_position(v.choice("placement"), (v.int("offset_x"), v.int("offset_y")), (sw, sh), (width, height));
    let Some(rect) = Rect::from_ltrb(x as f32, y as f32, (x + width) as f32, (y + height) as f32) else {
        return source.clone();
    };
    let (mid_x, mid_y) = ((rect.left() + rect.right()) / 2.0, (rect.top() + rect.bottom()) / 2.0);
    let path = match v.choice("shape") {
        1 => {
            let radius = 1f32.max(rect.width().min(rect.height()) * 0.2);
            round_rect_path(rect, radius, radius)
        }
        2 => PathBuilder::from_oval(rect),
        3 => {
            let mut pb = PathBuilder::new();
            pb.move_to(mid_x, rect.top());
            pb.line_to(rect.right(), rect.bottom());
            pb.line_to(rect.left(), rect.bottom());
            pb.close();
            pb.finish()
        }
        4 => {
            let mut pb = PathBuilder::new();
            pb.move_to(mid_x, rect.top());
            pb.line_to(rect.right(), mid_y);
            pb.line_to(mid_x, rect.bottom());
            pb.line_to(rect.left(), mid_y);
            pb.close();
            pb.finish()
        }
        _ => Some(PathBuilder::from_rect(rect)),
    };
    let mut out = canvas(source);
    if let Some(path) = path {
        out.fill_path(&path, &solid(color, true), FillRule::Winding, Transform::identity(), None);
    }
    from_pixmap(&out)
}

// ---------------------------------------------------------------------------------------------------------------------
// Snowflakes

/// `SnowflakesImageEffect`: six-branched flakes with a soft glow.
fn snowflakes(source: &RgbaImage, v: &Values) -> RgbaImage {
    let count = v.int("count");
    if count <= 0 {
        return source.clone();
    }
    let alpha = (v.f32("opacity") / 100.0).clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return source.clone();
    }
    let (min_setting, max_setting) = (v.int("min_size"), v.int("max_size"));
    let min_size = 2.max(min_setting.min(max_setting));
    let max_size = min_size.max(max_setting);
    let background = v.bool("background");
    let random_angle = v.bool("random_angle");
    let mut canvas = start(source, background);
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let mut random = DotNetRandom::shared();
    for _ in 0..count {
        let x = random.next_range(0, sw) as f32;
        let y = random.next_range(0, sh) as f32;
        let size = random.next_range(min_size, max_size + 1) as f32;
        let flake_alpha = alpha * (0.5 + random.next_single() * 0.5);
        let angle = if random_angle { random.next_single() * 360.0 } else { 0.0 };
        draw_snowflake(&mut canvas, x, y, size, flake_alpha, angle);
    }
    finish(canvas, source, background)
}

/// `SnowflakesImageEffect.DrawSnowflake`.
fn draw_snowflake(canvas: &mut Pixmap, cx: f32, cy: f32, size: f32, alpha: f32, rotation: f32) {
    let a = (255.0 * alpha) as u8;
    let ts = Transform::from_rotate_at(rotation, cx, cy);

    // The glow: a circle drawn with SKMaskFilter.CreateBlur(Normal, size * 0.4). Rotating a circle about its center
    // changes nothing, so it is drawn without the rotation.
    draw_blurred_circle(canvas, cx, cy, size * 0.6, size * 0.4, [200, 220, 255, (a as f32 * 0.3) as u8]);

    let line = stroke(1f32.max(size * 0.1), LineCap::Round, LineJoin::Miter);
    let line_color = [240, 248, 255, a];
    let half_size = size / 2.0;
    for b in 0..6 {
        let angle = b as f32 * 60.0 * std::f32::consts::PI / 180.0;
        let (sin, cos) = angle.sin_cos();
        let (ex, ey) = (cx + cos * half_size, cy + sin * half_size);
        draw_line_px(canvas, (cx, cy), (ex, ey), line_color, &line, ts);
        if size >= 6.0 {
            let branch_len = half_size * 0.35;
            let (mid_x, mid_y) = (cx + cos * half_size * 0.55, cy + sin * half_size * 0.55);
            for side in [-1.0f32, 1.0] {
                let side_angle = angle + side * std::f32::consts::PI / 3.0;
                let (bex, bey) = (mid_x + side_angle.cos() * branch_len, mid_y + side_angle.sin() * branch_len);
                draw_line_px(canvas, (mid_x, mid_y), (bex, bey), line_color, &line, ts);
            }
        }
    }

    if let Some(dot) = circle_path(cx, cy, 1f32.max(size * 0.08)) {
        canvas.fill_path(&dot, &solid([255, 255, 255, a], true), FillRule::Winding, ts, None);
    }
}

/// A filled circle drawn with a Gaussian mask blur of `sigma` (`SKMaskFilter.CreateBlur(SKBlurStyle.Normal, sigma)`):
/// its coverage is blurred, then filled with `color`.
fn draw_blurred_circle(canvas: &mut Pixmap, cx: f32, cy: f32, radius: f32, sigma: f32, color: Px) {
    if color[3] == 0 || radius <= 0.0 {
        return;
    }
    let half = radius.ceil() as i32 + blur_reach(sigma) as i32 + 2;
    let (ox, oy) = (cx.floor() as i32 - half, cy.floor() as i32 - half);
    let side = (half * 2 + 1) as u32;
    let Some(mut mask_pixmap) = Pixmap::new(side, side) else { return };
    let Some(circle) = circle_path(cx - ox as f32, cy - oy as f32, radius) else { return };
    mask_pixmap.fill_path(&circle, &solid([255, 255, 255, 255], true), FillRule::Winding, Transform::identity(), None);
    let mut mask: Vec<u8> = mask_pixmap.pixels().iter().map(|p| p.alpha()).collect();
    blur_alpha(&mut mask, side as usize, side as usize, sigma, sigma);
    let mut layer = mask_pixmap;
    for (p, m) in layer.pixels_mut().iter_mut().zip(&mask) {
        let a = ((*m as u32 * color[3] as u32 + 127) / 255) as u8;
        *p = tiny_skia::ColorU8::from_rgba(color[0], color[1], color[2], a).premultiply();
    }
    draw_layer(canvas, &layer, ox, oy, Blend::SrcOver, 1.0);
}

// ---------------------------------------------------------------------------------------------------------------------
// Text

/// `DrawTextEffect`: text as outlines, rotated, placed, with an optional outline and shadow.
fn draw_text_effect(source: &RgbaImage, v: &Values) -> RgbaImage {
    let text = v.text("text");
    let font = Font { family: v.text("font_family"), size: v.f32("font_size"), bold: v.bool("bold"), italic: v.bool("italic") };
    if text.trim().is_empty() || font.size < 1.0 {
        return source.clone();
    }
    // CreateTextPath: one path for every line, each line's baseline a line height below the last.
    let metrics = font.metrics();
    let line_height = (metrics.descent - metrics.ascent + metrics.leading).max(font.size);
    let baseline_offset = -metrics.ascent;
    let mut pb = PathBuilder::new();
    for (i, line) in split_lines(text).iter().enumerate() {
        if line.is_empty() {
            continue;
        }
        let y = baseline_offset + i as f32 * line_height;
        if let Some(path) = font.line(line).0.and_then(|p| p.transform(Transform::from_translate(0.0, y))) {
            pb.push_path(&path);
        }
    }
    let Some(mut path) = pb.finish() else { return source.clone() };
    let angle = v.int("angle");
    if angle != 0 {
        let Some(rotated) = path.transform(Transform::from_rotate(angle as f32)) else { return source.clone() };
        path = rotated;
    }
    let bounds = path.bounds();
    if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
        return source.clone();
    }
    let text_size = (bounds.width().ceil() as i32 + 1, bounds.height().ceil() as i32 + 1);
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let (x, y) = get_position(v.choice("placement"), (v.int("offset_x"), v.int("offset_y")), (sw, sh), text_size);
    let rect = RectI::new(x, y, x + text_size.0, y + text_size.1);
    if v.bool("auto_hide") && !RectI::new(0, 0, sw, sh).contains(&rect) {
        return source.clone();
    }
    let Some(path) = path.transform(Transform::from_translate(rect.left as f32 - bounds.left(), rect.top as f32 - bounds.top())) else {
        return source.clone();
    };
    let mut canvas = to_pixmap(source);
    let outline_size = v.int("outline_size");
    let outline = v.bool("outline") && outline_size > 0;
    let shadow_color = v.color("shadow_color");
    if v.bool("shadow") && shadow_color[3] > 0 {
        let offset = Transform::from_translate(v.int("shadow_offset_x") as f32, v.int("shadow_offset_y") as f32);
        if outline {
            stroke_text(&mut canvas, &path, outline_size, shadow_color, offset);
        } else {
            fill_text(&mut canvas, &path, shadow_color, offset);
        }
    }
    if outline {
        stroke_text(&mut canvas, &path, outline_size, v.color("outline_color"), Transform::identity());
    }
    fill_text(&mut canvas, &path, v.color("color"), Transform::identity());
    from_pixmap(&canvas)
}

/// `DrawTextEffect.DrawStroke`: a round-joined outline of at least one pixel.
fn stroke_text(canvas: &mut Pixmap, path: &Path, size: i32, color: Px, ts: Transform) {
    if color[3] == 0 {
        return;
    }
    canvas.stroke_path(path, &solid(color, true), &stroke(size.max(1) as f32, LineCap::Butt, LineJoin::Round), ts, None);
}

/// `DrawTextEffect.DrawFill`.
fn fill_text(canvas: &mut Pixmap, path: &Path, color: Px, ts: Transform) {
    if color[3] == 0 {
        return;
    }
    canvas.fill_path(path, &solid(color, true), FillRule::Winding, ts, None);
}

// ---------------------------------------------------------------------------------------------------------------------
// Text watermark

/// `TextWatermarkEffect`: text on a rounded, bordered box at a placement; `%width`, `%y`, ... and environment
/// variables in the text are expanded.
fn text_watermark(source: &RgbaImage, v: &Values) -> RgbaImage {
    let font = Font { family: v.text("font_family"), size: v.f32("font_size"), bold: v.bool("bold"), italic: v.bool("italic") };
    if font.size < 1.0 {
        return source.clone();
    }
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let text = expand_text_variables(v.text("text"), (sw, sh));
    if text.trim().is_empty() {
        return source.clone();
    }
    let padding_left = v.int("padding_left").max(0);
    let padding_top = v.int("padding_top").max(0);
    let padding_right = v.int("padding_right").max(0);
    let padding_bottom = v.int("padding_bottom").max(0);
    let lines = split_lines(&text);
    let metrics = font.metrics();
    let raw_text_height = (metrics.descent - metrics.ascent).max(font.size);
    let line_height = (raw_text_height + metrics.leading).max(font.size);
    let baseline_offset = -metrics.ascent;
    let laid_out: Vec<(Option<Path>, f32)> = lines.iter().map(|l| font.line(l)).collect();
    let max_text_width = laid_out.iter().fold(0f32, |m, l| m.max(l.1));
    let total_text_height = raw_text_height + 0.max(lines.len() as i32 - 1) as f32 * line_height;
    if max_text_width <= 0.0 && total_text_height <= 0.0 {
        return source.clone();
    }
    let size = (
        (max_text_width + padding_left as f32 + padding_right as f32).ceil() as i32,
        (total_text_height + padding_top as f32 + padding_bottom as f32).ceil() as i32,
    );
    if size.0 <= 0 || size.1 <= 0 {
        return source.clone();
    }
    let (x, y) = get_position(v.choice("placement"), (v.int("offset_x"), v.int("offset_y")), (sw, sh), size);
    let rect = RectI::new(x, y, x + size.0, y + size.1);
    if v.bool("auto_hide") && !RectI::new(0, 0, sw, sh).contains(&rect) {
        return source.clone();
    }
    // Premultiplied, as before, so the text can be blitted onto it (`canvas_pixmap`).
    let pixmap = to_pixmap(source);
    let mut canvas = sharex_render::sk_canvas::Canvas::from_pixels(pixmap.width(), pixmap.height(), pixmap.data().as_chunks::<4>().0.to_vec());
    let radius = (v.int("corner_radius").max(0) as f32).min(rect.width().min(rect.height()) as f32 / 2.0);
    let (l, t, r, b) = (rect.left as f32, rect.top as f32, rect.right as f32, rect.bottom as f32);
    // `canvas.DrawRoundRect(rect, radius, radius, paint)`: a rectangle when there is no radius (`SkCanvas::drawRRect`).
    let mut box_path = sharex_render::sk_path::SkPath::new();
    box_path.add_round_rect(l, t, r, b, radius, radius);
    let background = v.color("background_color");
    if v.bool("draw_background") && background[3] > 0 {
        if radius > 0.0 {
            canvas.fill_path(&box_path, FillRule::Winding, background, true);
        } else {
            canvas.fill_rect(l, t, r, b, background, true);
        }
    }
    let border = v.color("border_color");
    if v.bool("draw_border") && border[3] > 0 {
        let width = v.int("border_size").max(1) as f32;
        if radius > 0.0 {
            canvas.stroke_path(&box_path, &stroke(width, LineCap::Butt, LineJoin::Miter), border, true);
        } else {
            canvas.frame_rect(l, t, r, b, width, border);
        }
    }
    let text_x = (rect.left + padding_left) as f32;
    let text_y = (rect.top + padding_top) as f32 + baseline_offset;
    let spec = font.spec();
    let draw_lines = |canvas: &mut sharex_render::sk_canvas::Canvas, x: f32, y: f32, color: Px| {
        let mut target = canvas_pixmap(canvas);
        if text_backend().is_some() {
            // `canvas.DrawText(line, x, baselineY + i * lineHeight, font, paint)`, empty lines skipped.
            for (i, line) in lines.iter().enumerate().filter(|(_, l)| !l.is_empty()) {
                draw_text(&mut target, &spec, line, x, y + i as f32 * line_height, color, Transform::identity(), None);
            }
            return;
        }
        for (i, (path, _)) in laid_out.iter().enumerate() {
            if let Some(path) = path {
                let ts = Transform::from_translate(x, y + i as f32 * line_height);
                target.fill_path(path, &solid(color, true), FillRule::Winding, ts, None);
            }
        }
    };
    let shadow = v.color("text_shadow_color");
    if v.bool("draw_text_shadow") && shadow[3] > 0 {
        draw_lines(&mut canvas, text_x + v.int("text_shadow_offset_x") as f32, text_y + v.int("text_shadow_offset_y") as f32, shadow);
    }
    draw_lines(&mut canvas, text_x, text_y, v.color("text_color"));
    from_canvas(&canvas)
}

/// A date and time broken into its fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DateTime {
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
    millisecond: u32,
    /// 0 is Sunday (`DayOfWeek`).
    day_of_week: u32,
}

impl DateTime {
    /// The date and time `unix_ms` milliseconds after 1970-01-01 (Howard Hinnant's `civil_from_days`).
    fn from_unix_ms(unix_ms: i64) -> Self {
        let days = unix_ms.div_euclid(86_400_000);
        let ms_of_day = unix_ms.rem_euclid(86_400_000);
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
        Self {
            year,
            month,
            day,
            hour: (ms_of_day / 3_600_000) as u32,
            minute: (ms_of_day / 60_000 % 60) as u32,
            second: (ms_of_day / 1000 % 60) as u32,
            millisecond: (ms_of_day % 1000) as u32,
            day_of_week: (days + 4).rem_euclid(7) as u32,
        }
    }
}

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/// `DrawingEffectHelpers.ExpandTextVariables`: environment variables, then the `%width`, `%height`, date and time,
/// user and computer name tokens, matched ignoring case. The time is local (`DateTime.Now`), `%unix` the UTC instant;
/// month and day names are English in both the current-culture and invariant tokens.
fn expand_text_variables(text: &str, image_size: (i32, i32)) -> String {
    if text.is_empty() {
        return String::new();
    }
    let now = chrono::Local::now();
    // The wall clock as milliseconds after the epoch: the UTC instant moved by the local offset.
    let local_ms = now.timestamp_millis() + i64::from(chrono::Offset::fix(now.offset()).local_minus_utc()) * 1000;
    let env = |names: &[&str]| names.iter().find_map(|n| std::env::var(n).ok().filter(|v| !v.is_empty()));
    let user = env(&["USERNAME", "USER", "LOGNAME"]).unwrap_or_default();
    let machine = crate::machine_name();
    let domain = env(&["USERDOMAIN"]).unwrap_or_else(|| machine.clone());
    expand_tokens(&expand_environment(text), image_size, DateTime::from_unix_ms(local_ms), now.timestamp(), &user, &domain, &machine)
}

/// The token replacements of [`expand_text_variables`], in their order.
fn expand_tokens(text: &str, image_size: (i32, i32), now: DateTime, unix_seconds: i64, user: &str, domain: &str, machine: &str) -> String {
    let twelve_hour = find_ignore_case(text, "%pm", 0).is_some();
    let hour12 = match now.hour % 12 {
        0 => 12,
        h => h,
    };
    let month = MONTHS[(now.month - 1) as usize];
    let day = DAYS[now.day_of_week as usize];
    let replacements: [(&str, String); 20] = [
        ("%width", image_size.0.to_string()),
        ("%height", image_size.1.to_string()),
        ("%unix", unix_seconds.to_string()),
        ("%mon2", month.to_string()),
        ("%mon", month.to_string()),
        ("%yy", format!("{:02}", now.year.rem_euclid(100))),
        ("%y", now.year.to_string()),
        ("%mo", format!("{:02}", now.month)),
        ("%mi", format!("{:02}", now.minute)),
        ("%ms", format!("{:03}", now.millisecond)),
        ("%pm", if now.hour >= 12 { "PM" } else { "AM" }.to_string()),
        ("%w2", day.to_string()),
        ("%w", day.to_string()),
        ("%d", format!("{:02}", now.day)),
        ("%h", format!("{:02}", if twelve_hour { hour12 } else { now.hour })),
        ("%s", format!("{:02}", now.second)),
        ("%un", user.to_string()),
        ("%uln", domain.to_string()),
        ("%cn", machine.to_string()),
        // Environment.NewLine; the effect splits lines on "\n" after turning "\r\n" into "\n", so one form serves.
        ("%n", "\n".to_string()),
    ];
    let mut expanded = text.to_string();
    for (token, value) in &replacements {
        expanded = replace_ignore_case(&expanded, token, value);
    }
    expanded
}

/// The byte index of the first `needle` (ASCII) in `haystack` at or after `from`, ignoring ASCII case.
fn find_ignore_case(haystack: &str, needle: &str, from: usize) -> Option<usize> {
    let (h, n) = (haystack.as_bytes(), needle.as_bytes());
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    (from..=h.len() - n.len()).find(|&i| h[i..i + n.len()].eq_ignore_ascii_case(n))
}

/// `string.Replace(token, value, StringComparison.OrdinalIgnoreCase)` for an ASCII token.
fn replace_ignore_case(text: &str, token: &str, value: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    while let Some(i) = find_ignore_case(text, token, last) {
        out.push_str(&text[last..i]);
        out.push_str(value);
        last = i + token.len();
    }
    out.push_str(&text[last..]);
    out
}

// ---------------------------------------------------------------------------------------------------------------------
// Shared by several of these effects

/// `DrawingPlacement`, in its order (the option labels every placement parameter shows).
const PLACEMENTS: &[&str] = &[
    "Top left",
    "Top center",
    "Top right",
    "Middle left",
    "Middle center",
    "Middle right",
    "Bottom left",
    "Bottom center",
    "Bottom right",
];

/// `DrawingEffectHelpers.GetPosition`: where an object of `object` size goes on a `background` with `placement`
/// (a `DrawingPlacement` index) and `offset`, which pushes it in from the edge it is placed against.
fn get_position(placement: usize, offset: (i32, i32), background: (i32, i32), object: (i32, i32)) -> (i32, i32) {
    let mid_x = round_half_even(background.0 as f32 / 2.0 - object.0 as f32 / 2.0) as i32;
    let mid_y = round_half_even(background.1 as f32 / 2.0 - object.1 as f32 / 2.0) as i32;
    let right = background.0 - object.0;
    let bottom = background.1 - object.1;
    match placement {
        1 => (mid_x, offset.1),
        2 => (right - offset.0, offset.1),
        3 => (offset.0, mid_y),
        4 => (mid_x, mid_y),
        5 => (right - offset.0, mid_y),
        6 => (offset.0, bottom - offset.1),
        7 => (mid_x, bottom - offset.1),
        8 => (right - offset.0, bottom - offset.1),
        _ => offset,
    }
}

/// `DrawingEffectHelpers.ExpandVariables`: a path trimmed, its environment variables expanded.
fn expand_variables(path: &str) -> String {
    if path.trim().is_empty() {
        return String::new();
    }
    expand_environment(path.trim())
}

/// An integer rectangle as left, top, right, bottom (`SKRectI`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RectI {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RectI {
    fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self { left, top, right, bottom }
    }

    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }

    /// `DrawingEffectHelpers.Contains(this, inner)`.
    pub fn contains(&self, inner: &RectI) -> bool {
        inner.left >= self.left && inner.top >= self.top && inner.right <= self.right && inner.bottom <= self.bottom
    }

    /// `DrawingEffectHelpers.Intersects`.
    pub fn intersects(&self, other: &RectI) -> bool {
        self.left < other.right && self.right > other.left && self.top < other.bottom && self.bottom > other.top
    }

    /// `DrawingEffectHelpers.Inflate`.
    pub fn inflate(&self, amount: i32) -> RectI {
        RectI::new(self.left - amount, self.top - amount, self.right + amount, self.bottom + amount)
    }
}

/// The source as a canvas to draw on (`source.Copy()` and `new SKCanvas(result)`).
fn canvas(source: &RgbaImage) -> Pixmap {
    to_pixmap(source)
}

/// A stroke of `width` with `cap` and `join` (Skia's defaults: butt caps, miter joins with a limit of 4).
fn stroke(width: f32, cap: LineCap, join: LineJoin) -> Stroke {
    Stroke { width, line_cap: cap, line_join: join, ..Stroke::default() }
}

/// `SKCanvas.DrawLine` with a stroking paint. A zero-length line with round caps is a dot, as in Skia.
fn draw_line_px(canvas: &mut Pixmap, from: (f32, f32), to: (f32, f32), color: Px, s: &Stroke, ts: Transform) {
    let p = solid(color, true);
    if from == to {
        if s.line_cap == LineCap::Round {
            if let Some(dot) = circle_path(from.0, from.1, s.width / 2.0) {
                canvas.fill_path(&dot, &p, FillRule::Winding, ts, None);
            }
        } else if s.line_cap == LineCap::Square {
            let h = s.width / 2.0;
            if let Some(r) = Rect::from_ltrb(from.0 - h, from.1 - h, from.0 + h, from.1 + h) {
                canvas.fill_path(&PathBuilder::from_rect(r), &p, FillRule::Winding, ts, None);
            }
        }
        return;
    }
    let mut pb = PathBuilder::new();
    pb.move_to(from.0, from.1);
    pb.line_to(to.0, to.1);
    if let Some(path) = pb.finish() {
        canvas.stroke_path(&path, &p, s, ts, None);
    }
}

/// `SKPath.AddRoundRect(rect, rx, ry)` (and `SKCanvas.DrawRoundRect`): radii scaled down to fit as `SKRRect` does,
/// a plain rectangle when either radius is zero. Corners are cubic quarter-ellipses (Skia uses conics; the two
/// differ by under 0.03% of the radius).
fn round_rect_path(rect: Rect, rx: f32, ry: f32) -> Option<tiny_skia::Path> {
    let (w, h) = (rect.width(), rect.height());
    let (mut rx, mut ry) = (rx.max(0.0), ry.max(0.0));
    if w < rx + rx || h < ry + ry {
        let scale = (w / (rx + rx)).min(h / (ry + ry));
        rx *= scale;
        ry *= scale;
    }
    if rx <= 0.0 || ry <= 0.0 || !rx.is_finite() || !ry.is_finite() {
        return Some(PathBuilder::from_rect(rect));
    }
    const K: f32 = 0.552_284_8;
    let (l, t, r, b) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    let (kx, ky) = (rx * K, ry * K);
    let mut pb = PathBuilder::new();
    pb.move_to(l + rx, t);
    pb.line_to(r - rx, t);
    pb.cubic_to(r - rx + kx, t, r, t + ry - ky, r, t + ry);
    pb.line_to(r, b - ry);
    pb.cubic_to(r, b - ry + ky, r - rx + kx, b, r - rx, b);
    pb.line_to(l + rx, b);
    pb.cubic_to(l + rx - kx, b, l, b - ry + ky, l, b - ry);
    pb.line_to(l, t + ry);
    pb.cubic_to(l, t + ry - ky, l + rx - kx, t, l + rx, t);
    pb.close();
    pb.finish()
}

/// `SKCubicResampler.CatmullRom`.
const CATMULL_ROM: Sampling = Sampling::Cubic { b: 0.0, c: 0.5 };

/// Draws an image over `region` of `canvas` (clipped to it): each pixel samples the image at `to_image` of its center,
/// is scaled by `alpha` / 255 (`SKColorFilter.CreateBlendMode(white with alpha, Modulate)`) and blended with `mode`
/// (`Src` or `SrcOver`). Rows are sampled in parallel.
fn draw_sampled(canvas: &mut Pixmap, sampler: &Sampler, region: RectI, to_image: impl Fn(f32, f32) -> (f32, f32) + Sync, alpha: u8, mode: Blend) {
    let clip = RectI::new(region.left.max(0), region.top.max(0), region.right.min(canvas.width() as i32), region.bottom.min(canvas.height() as i32));
    if clip.width() <= 0 || clip.height() <= 0 {
        return;
    }
    let (w, h) = (clip.width() as usize, clip.height() as usize);
    let scale = alpha as f32 / 255.0;
    let layer = par_rows(w, h, |y, row| {
        let py = (clip.top + y as i32) as f32 + 0.5;
        for (x, out) in row.iter_mut().enumerate() {
            let px = (clip.left + x as i32) as f32 + 0.5;
            let (u, v) = to_image(px, py);
            let s = sampler.sample(u, v);
            let a = (s[3] * scale).round().clamp(0.0, 255.0);
            *out = std::array::from_fn(|i| if i == 3 { a as u8 } else { (s[i] * scale).round().clamp(0.0, a) as u8 });
        }
    });
    // The layer holds premultiplied values already.
    let Some(size) = IntSize::from_wh(w as u32, h as u32) else { return };
    let Some(layer) = Pixmap::from_vec(layer.into_raw(), size) else { return };
    draw_layer(canvas, &layer, clip.left, clip.top, mode, 1.0);
}

/// `SKCanvas.DrawImage(image, dst, sampling, paint)`: the whole image stretched over the integer rectangle `dst`.
fn draw_image_rect(canvas: &mut Pixmap, image: &Pixmap, dst: RectI, sampling: Sampling, alpha: u8, mode: Blend) {
    if dst.width() <= 0 || dst.height() <= 0 {
        return;
    }
    let sx = image.width() as f32 / dst.width() as f32;
    let sy = image.height() as f32 / dst.height() as f32;
    let sampler = Sampler::new(image, sampling, false);
    let (left, top) = (dst.left as f32, dst.top as f32);
    draw_sampled(canvas, &sampler, dst, |x, y| ((x - left) * sx, (y - top) * sy), alpha, mode);
}

/// The result canvas: the source, or a cleared one when the effect draws behind the image (`Background`).
fn start(source: &RgbaImage, background: bool) -> Pixmap {
    if background { Pixmap::new(source.width(), source.height()).expect("non-empty size") } else { to_pixmap(source) }
}

/// Draws the source over the drawings when they go behind it, and returns the image.
fn finish(mut canvas: Pixmap, source: &RgbaImage, background: bool) -> RgbaImage {
    if background {
        draw_layer(&mut canvas, &to_pixmap(source), 0, 0, Blend::SrcOver, 1.0);
    }
    from_pixmap(&canvas)
}

/// A font as the effects make one: `SKTypeface.FromFamilyName(family, bold, italic)` at `size` pixels.
struct Font<'a> {
    family: &'a str,
    size: f32,
    bold: bool,
    italic: bool,
}

impl Font<'_> {
    fn spec(&self) -> FontSpec<'_> {
        FontSpec::new(self.family, self.size, self.bold, self.italic)
    }

    /// The font's metrics: the text backend's, else the shared text engine's ([`engine_metrics`]).
    fn metrics(&self) -> FontMetrics {
        if let Some(backend) = text_backend() {
            return backend.metrics(&self.spec());
        }
        engine_metrics(self.family, self.size, self.bold, self.italic)
    }

    /// `SKFont.GetTextPath(line, (0, 0))` and `SKFont.MeasureText(line)`: the glyph outlines with the baseline at
    /// y = 0, and the advance width. Glyphs are placed one by one at their advances, as Skia does (no kerning or
    /// shaping).
    fn line(&self, line: &str) -> (Option<Path>, f32) {
        if let Some(backend) = text_backend() {
            let spec = self.spec();
            return (backend.path(&spec, line, 0.0, 0.0), backend.measure(&spec, line));
        }
        let mut pb = PathBuilder::new();
        let mut x = 0.0;
        for (i, c) in line.char_indices() {
            let glyph = &line[i..i + c.len_utf8()];
            let t = text_path(glyph, self.family, self.size, self.bold, self.italic);
            if let Some(path) = t.path.and_then(|p| p.transform(Transform::from_translate(x, -t.baseline))) {
                pb.push_path(&path);
            }
            x += measure_text(glyph, self.family, self.size, self.bold, self.italic);
        }
        (pb.finish(), x)
    }
}

/// The lines of a text (`text.Replace("\r\n", "\n").Split('\n')`).
fn split_lines(text: &str) -> Vec<String> {
    text.replace("\r\n", "\n").split('\n').map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_file_is_read_by_its_content() {
        let path = std::env::temp_dir().join(format!("sharex-decode-{}.png", std::process::id()));
        image::RgbImage::from_pixel(8, 6, image::Rgb([200, 10, 10])).save_with_format(&path, image::ImageFormat::Jpeg).unwrap();
        let size = decode(path.to_str().unwrap()).map(|i| i.dimensions());
        let _ = std::fs::remove_file(&path);
        assert_eq!(size, Some((8, 6)));
    }

    use crate::effects::test_util::run;
    use crate::effects::Value;

    /// The effects that add a border, a frame, a shadow or a reflection around the image: they make it bigger.
    const GROWS: &[&str] = &["border", "candy_cane_border"];

    #[test]
    fn every_effect_runs_at_its_defaults_and_keeps_the_size_unless_it_adds_around_the_image() {
        for d in definitions() {
            for (w, h) in [(1, 1), (2, 3), (40, 30)] {
                let src = RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x * 37 % 256) as u8, (y * 53 % 256) as u8, 90, if x + y == 1 { 128 } else { 255 }]));
                let out = d.apply(&src, &d.defaults());
                if GROWS.contains(&d.id) {
                    assert!(out.width() >= w && out.height() >= h, "{} on {w}x{h}", d.id);
                } else {
                    assert_eq!(out.dimensions(), (w, h), "{} on {w}x{h}", d.id);
                }
            }
        }
    }

    /// An opaque 16 x 12 gradient.
    pub(super) fn sample() -> RgbaImage {
        RgbaImage::from_fn(16, 12, |x, y| image::Rgba([(x * 15) as u8, (y * 20) as u8, 90, 255]))
    }

    #[test]
    fn drawing_effects_change_the_image_and_file_effects_without_a_file_do_not() {
        let src = RgbaImage::from_fn(64, 48, |x, y| image::Rgba([(x * 3) as u8, (y * 4) as u8, 60, if x < 8 { 0 } else { 255 }]));
        for id in ["draw_background", "draw_checkerboard", "draw_line", "draw_shape", "gradient_overlay", "confetti", "snowflakes", "fake_cursor", "draw_text", "text_watermark"] {
            assert_ne!(run(id, &src, &[]), src, "{id} draws something");
        }
        for id in ["draw_image", "draw_background_image", "draw_particles"] {
            assert_eq!(run(id, &src, &[]), src, "{id} without a file keeps the image");
        }
    }

    #[test]
    fn background_and_checkerboard_go_behind_the_image() {
        let mut src = RgbaImage::from_pixel(4, 4, image::Rgba([200, 100, 50, 255]));
        src.put_pixel(0, 0, image::Rgba([0, 0, 0, 0]));
        let out = run("draw_background", &src, &[("color", Value::Color([0, 0, 255, 255]))]);
        assert_eq!(out.get_pixel(0, 0).0, [0, 0, 255, 255]);
        assert_eq!(out.get_pixel(1, 0).0, [200, 100, 50, 255]);

        let clear = RgbaImage::new(5, 3);
        let out = run("draw_checkerboard", &clear, &[("size", Value::Number(2.0))]);
        let (c1, c2) = ([211, 211, 211, 255], [255, 255, 255, 255]);
        assert_eq!([out.get_pixel(0, 0).0, out.get_pixel(1, 1).0, out.get_pixel(2, 0).0, out.get_pixel(2, 2).0, out.get_pixel(4, 1).0], [c1, c1, c2, c1, c1]);
    }

    #[test]
    fn shapes_and_lines_fill_where_the_csharp_draws_them() {
        let src = RgbaImage::from_pixel(40, 30, image::Rgba([0, 0, 0, 255]));
        let white = [255, 255, 255, 255];
        // A 10 x 6 rectangle at the bottom right, pushed in by (2, 3).
        let out = run(
            "draw_shape",
            &src,
            &[("placement", Value::Choice(8)), ("offset_x", Value::Number(2.0)), ("offset_y", Value::Number(3.0)), ("size_width", Value::Number(10.0)), ("size_height", Value::Number(6.0))],
        );
        assert_eq!(out.get_pixel(28, 21).0, white);
        assert_eq!(out.get_pixel(37, 26).0, white);
        assert_eq!(out.get_pixel(38, 26).0, [0, 0, 0, 255]);
        assert_eq!(out.get_pixel(27, 21).0, [0, 0, 0, 255]);
        // Width -1 is the image width.
        let out = run("draw_shape", &src, &[("size_width", Value::Number(-1.0)), ("size_height", Value::Number(2.0))]);
        assert_eq!(out.get_pixel(39, 1).0, white);
        assert_eq!(out.get_pixel(39, 2).0, [0, 0, 0, 255]);
        // A 4 px line along y = 10 covers rows 8 and 11 and not 12.
        let out = run("draw_line", &src, &[("start_x", Value::Number(5.0)), ("start_y", Value::Number(10.0)), ("end_x", Value::Number(30.0)), ("end_y", Value::Number(10.0))]);
        assert_eq!(out.get_pixel(15, 8).0, white);
        assert_eq!(out.get_pixel(15, 11).0, white);
        assert_eq!(out.get_pixel(15, 12).0, [0, 0, 0, 255]);
    }

    #[test]
    fn gradient_overlay_at_zero_opacity_keeps_the_image() {
        let src = sample();
        assert_eq!(run("gradient_overlay", &src, &[("opacity", Value::Number(0.0))]), src);
        // Overlay of a color onto black keeps black.
        let black = RgbaImage::from_pixel(8, 8, image::Rgba([0, 0, 0, 255]));
        assert_eq!(run("gradient_overlay", &black, &[("opacity", Value::Number(100.0))]), black);
    }

    #[test]
    fn placement_matches_get_position() {
        let bg = (100, 50);
        let obj = (21, 10);
        let off = (3, 4);
        let expected = [(3, 4), (40, 4), (76, 4), (3, 20), (40, 20), (76, 20), (3, 36), (40, 36), (76, 36)];
        for (placement, want) in expected.iter().enumerate() {
            assert_eq!(get_position(placement, off, bg, obj), *want, "placement {placement}");
        }
        // Math.Round halves to even: 50 / 2 - 15 / 2 = 17.5 -> 18, 51 / 2 - 16 / 2 = 17.5 -> 18, 3 / 2 - 0 = 1.5 -> 2.
        assert_eq!(get_position(4, (0, 0), (50, 51), (15, 16)), (18, 18));
        assert_eq!(get_position(4, (0, 0), (5, 3), (0, 2)), (2, 0));
    }

    #[test]
    fn rectangles_follow_the_csharp_helpers() {
        let a = RectI::new(0, 0, 10, 10);
        assert!(a.contains(&RectI::new(0, 0, 10, 10)));
        assert!(!a.contains(&RectI::new(-1, 0, 9, 10)));
        assert!(a.intersects(&RectI::new(9, 9, 12, 12)));
        assert!(!a.intersects(&RectI::new(10, 0, 12, 10)));
        assert_eq!(a.inflate(2), RectI::new(-2, -2, 12, 12));
    }

    #[test]
    fn expand_variables_trims_the_path() {
        assert_eq!(expand_variables("   "), "");
        assert_eq!(expand_variables("  a.png "), "a.png");
    }

    #[test]
    fn round_rect_radii_are_scaled_to_fit() {
        let rect = Rect::from_xywh(0.0, 0.0, 10.0, 4.0).unwrap();
        let path = round_rect_path(rect, 5.0, 5.0).unwrap();
        let b = path.bounds();
        assert_eq!((b.left(), b.top(), b.right(), b.bottom()), (0.0, 0.0, 10.0, 4.0));
        assert_eq!(round_rect_path(rect, 0.0, 0.0).unwrap().len(), PathBuilder::from_rect(rect).len());
    }

    #[test]
    fn border_outside_grows_and_inside_keeps_the_size() {
        let d = crate::effects::find("border").expect("effect");
        let src = RgbaImage::from_pixel(10, 8, image::Rgba([200, 0, 0, 255]));
        let out = d.apply(&src, &d.defaults());
        assert_eq!((out.width(), out.height()), (20, 18));
        assert_eq!(out.get_pixel(0, 0).0, [0, 0, 0, 255]);
        assert_eq!(out.get_pixel(10, 9).0, [200, 0, 0, 255]);
        let mut v = d.defaults();
        v.set_key("type", Value::Choice(1));
        let inside = d.apply(&src, &v);
        assert_eq!((inside.width(), inside.height()), (10, 8));
        assert_eq!(inside.get_pixel(0, 0).0, [0, 0, 0, 255]);
        // A 5px inside border covers all of a 10 x 8 image, as in the C# editor.
        assert_eq!(inside.get_pixel(5, 4).0, [0, 0, 0, 255]);
    }

    #[test]
    fn hair_is_drawn_from_its_seed() {
        let d = crate::effects::find("fake_hair").expect("effect");
        let src = RgbaImage::from_pixel(64, 64, image::Rgba([255, 255, 255, 255]));
        let a = fake_hair_seeded(&src, &d.defaults(), 1234);
        assert_eq!(a, fake_hair_seeded(&src, &d.defaults(), 1234));
        assert!(a.pixels().any(|p| p.0[0] < 200), "a dark strand is drawn");
    }

    #[test]
    fn xorshift_matches_the_csharp_sequence() {
        // state = 1: 1 ^ (1 << 13) = 8193; ^ (8193 >> 17) = 8193; ^ (8193 << 5) = 270369.
        let mut s = 1;
        let f = next_float(&mut s);
        assert_eq!(s, 270_369);
        assert_eq!(f, 270_369.0 / i32::MAX as f32);
    }
}
