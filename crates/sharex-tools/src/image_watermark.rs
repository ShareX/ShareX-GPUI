//! Image watermark (`legacy/ShareX.Tools/Tools/ImageWatermark`): stamp a text or an image onto a batch of
//! images at one of nine positions, with a margin, opacity and rotation, and write them out as PNG or JPEG
//! with legacy's file name pattern.
//!
//! Port of `ImageWatermarkService` and the file handling of `ImageWatermarkViewModel`, without the window:
//! the text and image watermarks, the rotation, the placement, the preview and the batch save. Loading,
//! JPEG flattening, the preview size cap and the output naming are the image resizer's, which legacy shares
//! through `SkiaImageHelpers` and the same view model code.
//!
//! Legacy draws every bitmap with `SKCanvas.DrawImage` and no sampling options, which in SkiaSharp 3 is
//! nearest-neighbour: the preview downscale, the image watermark's scale and the rotation. This port does the
//! same with tiny-skia's nearest filter, so pixels match in shape; the last bit of a blended pixel follows
//! tiny-skia's arithmetic, not Skia's.
//!
//! Text goes through the editor's text engine (`sharex_render::text`, system fonts with fallback), where
//! legacy picks a fallback font per character itself because Skia does not. Both draw characters the default
//! font lacks (CJK, emoji) with a font that has them. The line height is the engine's (1.33 x the size,
//! Segoe UI's spacing) where legacy takes the fonts' own ascent, descent and leading, so a multi-line text
//! watermark can be a few pixels taller or shorter than legacy's. One line is the same box: its advance width
//! plus a 2 pixel pad each side.

use std::path::{Path, PathBuf};

use anyhow::Result;
use image::{Rgba, RgbaImage};
use sharex_imaging::effects::skia::{from_pixmap, text_path, to_pixmap};
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};

use crate::image_resizer::{self, round_to_even, ImageResizeOutputFormat};

/// The output formats legacy offers (`ImageWatermarkOutputFormat`): the image resizer's PNG and JPEG, with
/// the same encoding.
pub type ImageWatermarkOutputFormat = ImageResizeOutputFormat;

/// The text size `ImageWatermarkViewModel` starts with.
pub const DEFAULT_TEXT_SIZE: f32 = 48.0;

/// The text colour `ImageWatermarkViewModel` starts with: white.
pub const DEFAULT_TEXT_COLOR: Rgba<u8> = Rgba([255, 255, 255, 255]);

/// The image scale `ImageWatermarkViewModel` starts with, in percent of the target image.
pub const DEFAULT_IMAGE_SCALE: i32 = 25;

/// The margin `ImageWatermarkViewModel` starts with, in pixels.
pub const DEFAULT_MARGIN: i32 = 24;

/// The opacity `ImageWatermarkViewModel` starts with, in percent.
pub const DEFAULT_OPACITY: i32 = 70;

/// The JPEG quality `ImageWatermarkViewModel` starts with.
pub const DEFAULT_JPEG_QUALITY: u8 = 90;

/// The output file name `ImageWatermarkViewModel` starts with.
pub const DEFAULT_OUTPUT_FILE_NAME: &str = "$filename_watermarked";

/// What is stamped on the image (`ImageWatermarkType`), in the order of the window's combo box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImageWatermarkType {
    #[default]
    Text,
    Image,
}

impl ImageWatermarkType {
    /// The combo box order, for the window.
    pub const ALL: [Self; 2] = [Self::Text, Self::Image];

    /// The type at a combo box index, clamped like the view model's `Math.Clamp(index, 0, 1)`.
    pub fn from_index(index: usize) -> Self {
        Self::ALL[index.min(Self::ALL.len() - 1)]
    }
}

/// Where the watermark goes (`ImageWatermarkPosition`), in the order of the window's combo box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImageWatermarkPosition {
    TopLeft,
    TopCenter,
    TopRight,
    MiddleLeft,
    Center,
    MiddleRight,
    BottomLeft,
    BottomCenter,
    /// Where `ImageWatermarkViewModel` starts.
    #[default]
    BottomRight,
}

impl ImageWatermarkPosition {
    /// The combo box order, for the window.
    pub const ALL: [Self; 9] = [
        Self::TopLeft,
        Self::TopCenter,
        Self::TopRight,
        Self::MiddleLeft,
        Self::Center,
        Self::MiddleRight,
        Self::BottomLeft,
        Self::BottomCenter,
        Self::BottomRight,
    ];

    /// The position at a combo box index, clamped like the view model's `Math.Clamp(index, 0, 8)`.
    pub fn from_index(index: usize) -> Self {
        Self::ALL[index.min(Self::ALL.len() - 1)]
    }
}

/// `ImageWatermarkOptions`: everything that shapes the watermark. The numbers keep legacy's types and are
/// clamped where legacy clamps them (opacity 0 to 100, image scale 1 to 100, text size at least 1).
#[derive(Clone, Debug, PartialEq)]
pub struct ImageWatermarkOptions {
    pub watermark_type: ImageWatermarkType,
    pub text: String,
    pub position: ImageWatermarkPosition,
    pub margin: i32,
    /// In percent.
    pub opacity: i32,
    pub text_size: f32,
    /// The alpha is ignored: legacy builds the colour from red, green and blue only and applies `opacity`.
    pub text_color: Rgba<u8>,
    /// In percent of the target image, fitted to its width and height.
    pub image_scale: i32,
    /// In degrees, clockwise.
    pub rotation: f32,
}

impl Default for ImageWatermarkOptions {
    /// The view model's starting values. The text is legacy's localized "Watermark", which the window fills
    /// in from its strings, so it starts empty here.
    fn default() -> Self {
        Self {
            watermark_type: ImageWatermarkType::Text,
            text: String::new(),
            position: ImageWatermarkPosition::BottomRight,
            margin: DEFAULT_MARGIN,
            opacity: DEFAULT_OPACITY,
            text_size: DEFAULT_TEXT_SIZE,
            text_color: DEFAULT_TEXT_COLOR,
            image_scale: DEFAULT_IMAGE_SCALE,
            rotation: 0.0,
        }
    }
}

/// `ImageWatermarkPreview`: the encoded preview and the size of the source it was made from (the window
/// shows "width × height" of the source, not of the preview).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImageWatermarkPreview {
    pub data: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// `ImageWatermarkService.CreatePreview`: the watermarked, encoded preview of one image, its size capped at
/// [`MAX_PREVIEW_DIMENSION`](image_resizer::MAX_PREVIEW_DIMENSION), with the margin and text size scaled down with it. A file that cannot be loaded
/// gives an empty preview, like legacy; an encode failure is returned.
pub fn create_preview(
    file_path: &Path,
    watermark_image_path: &Path,
    options: &ImageWatermarkOptions,
    format: ImageWatermarkOutputFormat,
    jpeg_quality: u8,
    background_color: Rgba<u8>,
) -> Result<ImageWatermarkPreview> {
    let Some(source) = image_resizer::load_image(file_path) else {
        return Ok(ImageWatermarkPreview::default());
    };

    let (width, height) = source.dimensions();
    let (preview_width, preview_height) = image_resizer::preview_size(width, height);
    let preview_scale = f64::from(preview_width) / f64::from(width.max(1));
    let preview_source = resize_nearest(&source, preview_width, preview_height);
    let watermark_image = load_watermark_image(options, watermark_image_path);
    let preview_options = ImageWatermarkOptions {
        margin: (round_to_even(f64::from(options.margin) * preview_scale) as i32).max(0),
        text_size: (f64::from(options.text_size) * preview_scale).max(1.0) as f32,
        ..options.clone()
    };
    let output = apply(&preview_source, watermark_image.as_ref(), &preview_options);
    let data = image_resizer::encode_to_vec(&output, format, jpeg_quality, background_color)?;
    Ok(ImageWatermarkPreview { data, width, height })
}

/// `ImageWatermarkService.Apply`: a copy of `source` with the watermark drawn on it. A blank text, or an
/// image watermark without a loadable image, leaves the copy as it is.
pub fn apply(source: &RgbaImage, watermark_image: Option<&RgbaImage>, options: &ImageWatermarkOptions) -> RgbaImage {
    let watermark = match options.watermark_type {
        ImageWatermarkType::Text => create_text_watermark(options),
        ImageWatermarkType::Image => watermark_image.and_then(|image| create_image_watermark(image, source.dimensions(), options)),
    };
    let Some(watermark) = watermark else {
        return source.clone();
    };

    let rotated = rotate(&watermark, options.rotation);
    let (x, y) = location(source.dimensions(), (rotated.width(), rotated.height()), options.position, options.margin);
    let mut output = to_pixmap(source);
    output.draw_pixmap(x, y, rotated.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
    from_pixmap(&output)
}

/// `ImageWatermarkService.Save` with `FileHelpers.CreateDirectoryFromFilePath`: create the output folder if
/// it is missing, then write the image. PNG keeps the alpha; JPEG flattens onto `background_color` first.
pub fn save(
    image: &RgbaImage,
    file_path: &Path,
    format: ImageWatermarkOutputFormat,
    jpeg_quality: u8,
    background_color: Rgba<u8>,
) -> Result<()> {
    image_resizer::save(image, file_path, format, jpeg_quality, background_color)
}

/// The pure part of `ImageWatermarkViewModel.CanApply`: at least one image, a watermark to draw (a text that
/// is not blank, or an existing image file), an existing output folder and a file name that is not blank.
/// The busy flag stays with the window.
pub fn can_apply(
    has_images: bool,
    options: &ImageWatermarkOptions,
    watermark_image_path: &Path,
    output_folder: &Path,
    output_file_name: &str,
) -> bool {
    let has_watermark = match options.watermark_type {
        ImageWatermarkType::Text => !options.text.trim().is_empty(),
        ImageWatermarkType::Image => watermark_image_path.is_file(),
    };
    has_images && has_watermark && output_folder.is_dir() && !output_file_name.trim().is_empty()
}

/// `ImageWatermarkViewModel.WatermarkImages`: watermark every loadable image in `image_files` and save it to
/// `output_folder` under the filled-in `output_file_name` with the format's extension, returning the files
/// written, in order. A file that is missing or cannot be decoded is skipped, like the `File.Exists` and
/// `LoadImage` checks of the legacy loop; the first save failure stops the batch, as the exception that left
/// the legacy loop did.
#[allow(clippy::too_many_arguments)] // The legacy WatermarkImages signature, unchanged.
pub fn watermark_images<I, P>(
    image_files: I,
    watermark_image_path: &Path,
    options: &ImageWatermarkOptions,
    format: ImageWatermarkOutputFormat,
    jpeg_quality: u8,
    background_color: Rgba<u8>,
    output_folder: &Path,
    output_file_name: &str,
) -> Result<Vec<PathBuf>>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    let watermark_image = load_watermark_image(options, watermark_image_path);
    let mut output_files = Vec::new();
    for file_path in image_files {
        let file_path = file_path.as_ref();
        if !file_path.is_file() {
            continue;
        }
        let Some(source) = image_resizer::load_image(file_path) else {
            continue;
        };

        let output = apply(&source, watermark_image.as_ref(), options);
        let output_path =
            image_resizer::build_output_path(output_folder, output_file_name, &image_resizer::source_stem(file_path), format);
        save(&output, &output_path, format, jpeg_quality, background_color)?;
        output_files.push(output_path);
    }
    Ok(output_files)
}

/// The output folder rule of `AddFiles`: when the folder is still empty it becomes the folder of the first
/// added image.
pub fn default_output_folder(first_image: &Path) -> &Path {
    image_resizer::default_output_folder(first_image)
}

/// Legacy loads the watermark image once per preview or batch, and only for the image type.
fn load_watermark_image(options: &ImageWatermarkOptions, path: &Path) -> Option<RgbaImage> {
    (options.watermark_type == ImageWatermarkType::Image).then(|| image_resizer::load_image(path)).flatten()
}

/// The opacity as an alpha byte: `Math.Round(Math.Clamp(opacity, 0, 100) / 100d * 255)`, halves to even.
fn opacity_alpha(opacity: i32) -> u8 {
    round_to_even(f64::from(opacity.clamp(0, 100)) / 100.0 * 255.0) as u8
}

/// `CreateTextWatermark`: the text drawn in its colour at the opacity, on a transparent bitmap with a 2 pixel
/// pad on every side. Carriage returns are dropped and each `\n` starts a line, as in legacy.
fn create_text_watermark(options: &ImageWatermarkOptions) -> Option<Pixmap> {
    if options.text.trim().is_empty() {
        return None;
    }
    let text = options.text.replace('\r', "");
    let laid_out = text_path(&text, "", options.text_size.max(1.0), false, false);
    let width = (laid_out.width.ceil() as u32 + 4).max(1);
    let height = (laid_out.height.ceil() as u32 + 4).max(1);
    let mut watermark = Pixmap::new(width, height)?;
    if let Some(path) = &laid_out.path {
        let Rgba([red, green, blue, _]) = options.text_color;
        let mut paint = tiny_skia::Paint::default();
        paint.set_color_rgba8(red, green, blue, opacity_alpha(options.opacity));
        paint.anti_alias = true;
        watermark.fill_path(path, &paint, tiny_skia::FillRule::Winding, Transform::from_translate(2.0, 2.0), None);
    }
    Some(watermark)
}

/// `CreateImageWatermark`: the image scaled to fit `image_scale` percent of the canvas's width and height,
/// keeping its aspect ratio, at the opacity.
fn create_image_watermark(image: &RgbaImage, canvas: (u32, u32), options: &ImageWatermarkOptions) -> Option<Pixmap> {
    let (image_width, image_height) = image.dimensions();
    if image_width < 1 || image_height < 1 {
        return None;
    }
    let percentage = f64::from(options.image_scale.clamp(1, 100)) / 100.0;
    let scale = (f64::from(canvas.0) * percentage / f64::from(image_width))
        .min(f64::from(canvas.1) * percentage / f64::from(image_height));
    let width = (round_to_even(f64::from(image_width) * scale) as u32).max(1);
    let height = (round_to_even(f64::from(image_height) * scale) as u32).max(1);

    let mut watermark = Pixmap::new(width, height)?;
    let source = to_pixmap(image);
    let paint = PixmapPaint {
        opacity: f32::from(opacity_alpha(options.opacity)) / 255.0,
        quality: FilterQuality::Nearest,
        ..Default::default()
    };
    let transform = Transform::from_scale(width as f32 / image_width as f32, height as f32 / image_height as f32);
    watermark.draw_pixmap(0, 0, source.as_ref(), &paint, transform, None);
    Some(watermark)
}

/// `Rotate`: the watermark turned `angle` degrees clockwise about its centre on a canvas just big enough for
/// it. Angles are taken modulo 360 with the sign kept, like C#'s `%`; under 0.01 degrees is a plain copy.
fn rotate(source: &Pixmap, angle: f32) -> Pixmap {
    let angle = angle % 360.0;
    if angle.abs() < 0.01 {
        return source.clone();
    }
    let radians = f64::from(angle).to_radians();
    let (sin, cos) = (radians.sin().abs(), radians.cos().abs());
    let (source_width, source_height) = (f64::from(source.width()), f64::from(source.height()));
    let width = ((source_width * cos + source_height * sin).ceil() as u32).max(1);
    let height = ((source_width * sin + source_height * cos).ceil() as u32).max(1);
    let Some(mut output) = Pixmap::new(width, height) else {
        return source.clone();
    };
    let transform = Transform::from_translate(width as f32 / 2.0, height as f32 / 2.0)
        .pre_rotate(angle)
        .pre_translate(-(source.width() as f32) / 2.0, -(source.height() as f32) / 2.0);
    let paint = PixmapPaint { quality: FilterQuality::Nearest, ..Default::default() };
    output.draw_pixmap(0, 0, source.as_ref(), &paint, transform, None);
    output
}

/// `GetLocation`: the watermark's top-left for a position. Centres use C#'s integer division, which rounds
/// towards zero, so a watermark bigger than the canvas centres the same way legacy's does.
pub fn location(canvas: (u32, u32), watermark: (u32, u32), position: ImageWatermarkPosition, margin: i32) -> (i32, i32) {
    let (canvas_width, canvas_height) = (canvas.0 as i32, canvas.1 as i32);
    let (watermark_width, watermark_height) = (watermark.0 as i32, watermark.1 as i32);
    let left = margin;
    let center_x = (canvas_width - watermark_width) / 2;
    let right = canvas_width - watermark_width - margin;
    let top = margin;
    let center_y = (canvas_height - watermark_height) / 2;
    let bottom = canvas_height - watermark_height - margin;

    use ImageWatermarkPosition::*;
    match position {
        TopLeft => (left, top),
        TopCenter => (center_x, top),
        TopRight => (right, top),
        MiddleLeft => (left, center_y),
        Center => (center_x, center_y),
        MiddleRight => (right, center_y),
        BottomLeft => (left, bottom),
        BottomCenter => (center_x, bottom),
        BottomRight => (right, bottom),
    }
}

/// `SkiaImageHelpers.Resize`: the whole source drawn over `width` x `height` with `DrawImage`'s default,
/// nearest-neighbour sampling.
fn resize_nearest(source: &RgbaImage, width: u32, height: u32) -> RgbaImage {
    if source.dimensions() == (width, height) {
        return source.clone();
    }
    let Some(mut output) = Pixmap::new(width.max(1), height.max(1)) else {
        return source.clone();
    };
    let pixmap = to_pixmap(source);
    let transform = Transform::from_scale(width as f32 / source.width().max(1) as f32, height as f32 / source.height().max(1) as f32);
    let paint = PixmapPaint { quality: FilterQuality::Nearest, ..Default::default() };
    output.draw_pixmap(0, 0, pixmap.as_ref(), &paint, transform, None);
    from_pixmap(&output)
}



#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{solid, temp_folder};
    use std::fs;

    const RED: Rgba<u8> = Rgba([255, 0, 0, 255]);
    const BLUE: Rgba<u8> = Rgba([0, 0, 255, 255]);
    const WHITE: Rgba<u8> = Rgba([255, 255, 255, 255]);

    fn image_options(position: ImageWatermarkPosition, margin: i32, opacity: i32, scale: i32) -> ImageWatermarkOptions {
        ImageWatermarkOptions { watermark_type: ImageWatermarkType::Image, position, margin, opacity, image_scale: scale, ..Default::default() }
    }

    #[test]
    fn defaults_match_the_view_model() {
        let options = ImageWatermarkOptions::default();
        assert_eq!(options.watermark_type, ImageWatermarkType::Text);
        assert_eq!(options.position, ImageWatermarkPosition::BottomRight);
        assert_eq!((options.margin, options.opacity, options.image_scale), (24, 70, 25));
        assert_eq!(options.text_size, 48.0);
        assert_eq!(options.text_color, WHITE);
        assert_eq!(options.rotation, 0.0);
        assert_eq!(DEFAULT_OUTPUT_FILE_NAME, "$filename_watermarked");
        assert_eq!(DEFAULT_JPEG_QUALITY, 90);
        // The combo box indices clamp like the view model's GetOptions.
        assert_eq!(ImageWatermarkPosition::from_index(0), ImageWatermarkPosition::TopLeft);
        assert_eq!(ImageWatermarkPosition::from_index(4), ImageWatermarkPosition::Center);
        assert_eq!(ImageWatermarkPosition::from_index(99), ImageWatermarkPosition::BottomRight);
        assert_eq!(ImageWatermarkType::from_index(1), ImageWatermarkType::Image);
        assert_eq!(ImageWatermarkType::from_index(5), ImageWatermarkType::Image);
    }

    #[test]
    fn location_matches_get_location() {
        use ImageWatermarkPosition::*;
        let canvas = (200, 100);
        let mark = (50, 20);
        let expected = [
            (TopLeft, (10, 10)),
            (TopCenter, (75, 10)),
            (TopRight, (140, 10)),
            (MiddleLeft, (10, 40)),
            (Center, (75, 40)),
            (MiddleRight, (140, 40)),
            (BottomLeft, (10, 70)),
            (BottomCenter, (75, 70)),
            (BottomRight, (140, 70)),
        ];
        for (position, at) in expected {
            assert_eq!(location(canvas, mark, position, 10), at, "{position:?}");
        }
        // A watermark wider than the canvas: (10 - 15) / 2 is -2 in C#, rounding towards zero.
        assert_eq!(location((10, 10), (15, 15), Center, 0), (-2, -2));
        // A negative margin moves it off the edge, as legacy allows.
        assert_eq!(location(canvas, mark, TopLeft, -5), (-5, -5));
    }

    #[test]
    fn opacity_rounds_like_math_round() {
        assert_eq!(opacity_alpha(0), 0);
        assert_eq!(opacity_alpha(70), 178); // 178.5 rounds to the even 178
        assert_eq!(opacity_alpha(50), 128); // 127.5 rounds to the even 128
        assert_eq!(opacity_alpha(100), 255);
        assert_eq!(opacity_alpha(150), 255);
        assert_eq!(opacity_alpha(-3), 0);
    }

    #[test]
    fn an_image_watermark_is_scaled_placed_and_blended() {
        // 25% of a 200 x 100 canvas fits a square watermark at 25 x 25 (the height limits it).
        let source = solid(200, 100, BLUE);
        let mark = solid(40, 40, RED);
        let output = apply(&source, Some(&mark), &image_options(ImageWatermarkPosition::BottomRight, 10, 100, 25));
        assert_eq!(output.dimensions(), (200, 100));
        // Opaque: the 25 x 25 square ends 10 pixels from the right and bottom.
        assert_eq!(output.get_pixel(200 - 10 - 25, 100 - 10 - 25), &RED);
        assert_eq!(output.get_pixel(200 - 10 - 1, 100 - 10 - 1), &RED);
        assert_eq!(output.get_pixel(200 - 10, 100 - 10 - 1), &BLUE);
        assert_eq!(output.get_pixel(200 - 10 - 26, 100 - 10 - 1), &BLUE);
        assert_eq!(output.get_pixel(0, 0), &BLUE);

        // Half opacity mixes red over blue.
        let output = apply(&source, Some(&mark), &image_options(ImageWatermarkPosition::TopLeft, 0, 50, 25));
        let Rgba([red, green, blue, alpha]) = *output.get_pixel(5, 5);
        assert_eq!(alpha, 255);
        assert_eq!(green, 0);
        assert!((126..=129).contains(&red), "red {red}");
        assert!((126..=129).contains(&blue), "blue {blue}");
    }

    #[test]
    fn no_watermark_leaves_the_image_as_it_is() {
        let source = solid(20, 10, BLUE);
        // A blank text draws nothing.
        let text = ImageWatermarkOptions { text: "  \n ".into(), ..Default::default() };
        assert_eq!(apply(&source, None, &text), source);
        // An image watermark without an image draws nothing.
        assert_eq!(apply(&source, None, &image_options(ImageWatermarkPosition::Center, 0, 100, 50)), source);
    }

    #[test]
    fn rotation_grows_the_canvas_and_keeps_the_watermark() {
        let mark = to_pixmap(&solid(40, 20, RED));
        // A quarter turn swaps the sides, plus the one pixel legacy's formula adds too: cos(pi / 2) is
        // 6.1e-17 in doubles, so 40 cos + 20 sin is just over 20 and Math.Ceiling makes it 21.
        let turned = rotate(&mark, 90.0);
        assert_eq!((turned.width(), turned.height()), (21, 40));
        // 45 degrees: ceil(40 cos 45 + 20 sin 45) = 43 each way, red in the middle, clear in the corners.
        let turned = rotate(&mark, 45.0);
        assert_eq!((turned.width(), turned.height()), (43, 43));
        let image = from_pixmap(&turned);
        assert_eq!(image.get_pixel(21, 21), &RED);
        assert_eq!(image.get_pixel(0, 0)[3], 0);
        // 360 is no turn at all, and 0.005 degrees is under the threshold.
        assert_eq!(rotate(&mark, 360.0).data(), mark.data());
        assert_eq!(rotate(&mark, 0.005).data(), mark.data());
    }

    #[test]
    fn a_text_watermark_draws_its_colour_at_the_opacity() {
        let source = solid(400, 200, BLUE);
        let options = ImageWatermarkOptions {
            text: "ShareX".into(),
            text_color: RED,
            opacity: 100,
            position: ImageWatermarkPosition::TopLeft,
            margin: 0,
            ..Default::default()
        };
        let watermark = create_text_watermark(&options).unwrap();
        // The text box plus the 2 pixel pad: wider than tall, about one line of 48 pixel text high.
        assert!(watermark.width() > watermark.height(), "{} x {}", watermark.width(), watermark.height());
        assert!((48..=80).contains(&watermark.height()), "height {}", watermark.height());

        let output = apply(&source, None, &options);
        // The pixels outside the text box are untouched; inside it, some are the text's red.
        assert_eq!(output.get_pixel(399, 199), &BLUE);
        let reds = (0..watermark.height())
            .flat_map(|y| (0..watermark.width()).map(move |x| (x, y)))
            .filter(|&(x, y)| output.get_pixel(x, y) == &RED)
            .count();
        assert!(reds > 50, "{reds} red pixels");

        // Two lines are taller than one, and "\r\n" counts as one line break.
        let two = create_text_watermark(&ImageWatermarkOptions { text: "Share\r\nX".into(), ..options }).unwrap();
        assert!(two.height() > watermark.height());
    }

    #[test]
    fn can_apply_needs_images_a_watermark_a_folder_and_a_name() {
        let folder = temp_folder("image-watermark", "can-apply");
        let text = ImageWatermarkOptions { text: "x".into(), ..Default::default() };
        assert!(can_apply(true, &text, Path::new(""), &folder, "$filename"));
        assert!(!can_apply(false, &text, Path::new(""), &folder, "$filename"));
        assert!(!can_apply(true, &ImageWatermarkOptions { text: " ".into(), ..Default::default() }, Path::new(""), &folder, "$filename"));
        assert!(!can_apply(true, &text, Path::new(""), &folder.join("missing"), "$filename"));
        assert!(!can_apply(true, &text, Path::new(""), &folder, " "));

        let image = image_options(ImageWatermarkPosition::Center, 0, 100, 25);
        assert!(!can_apply(true, &image, &folder.join("mark.png"), &folder, "$filename"));
        solid(4, 4, RED).save(folder.join("mark.png")).unwrap();
        assert!(can_apply(true, &image, &folder.join("mark.png"), &folder, "$filename"));
        let _ = fs::remove_dir_all(&folder);
    }

    #[test]
    fn watermark_images_writes_each_loadable_image() {
        let folder = temp_folder("image-watermark", "batch");
        solid(60, 40, BLUE).save(folder.join("one.png")).unwrap();
        solid(30, 30, BLUE).save(folder.join("two.png")).unwrap();
        fs::write(folder.join("broken.png"), b"not an image").unwrap();
        solid(10, 10, RED).save(folder.join("mark.png")).unwrap();
        let out = folder.join("out");

        let options = image_options(ImageWatermarkPosition::TopLeft, 0, 100, 50);
        let inputs = [folder.join("one.png"), folder.join("missing.png"), folder.join("broken.png"), folder.join("two.png")];
        let written = watermark_images(
            &inputs,
            &folder.join("mark.png"),
            &options,
            ImageWatermarkOutputFormat::Jpeg,
            DEFAULT_JPEG_QUALITY,
            Rgba([255, 255, 255, 255]),
            &out,
            DEFAULT_OUTPUT_FILE_NAME,
        )
        .unwrap();
        assert_eq!(written, vec![out.join("one_watermarked.jpg"), out.join("two_watermarked.jpg")]);

        let one = image::open(&written[0]).unwrap().to_rgba8();
        assert_eq!(one.dimensions(), (60, 40));
        // 50% of 60 x 40 fits the square mark at 20 x 20, top left: red there (JPEG, so nearly), blue beyond.
        let Rgba([red, _, blue, _]) = *one.get_pixel(5, 5);
        assert!(red > 200 && blue < 60, "{:?}", one.get_pixel(5, 5));
        let Rgba([red, _, blue, _]) = *one.get_pixel(50, 30);
        assert!(red < 60 && blue > 200, "{:?}", one.get_pixel(50, 30));
        let _ = fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_preview_caps_the_size_and_reports_the_source_size() {
        let folder = temp_folder("image-watermark", "preview");
        solid(3200, 100, BLUE).save(folder.join("wide.png")).unwrap();
        let options = ImageWatermarkOptions { text: "x".into(), ..Default::default() };
        let preview =
            create_preview(&folder.join("wide.png"), Path::new(""), &options, ImageWatermarkOutputFormat::Png, 90, WHITE).unwrap();
        assert_eq!((preview.width, preview.height), (3200, 100));
        let decoded = image::load_from_memory(&preview.data).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (1600, 50));

        // A file that does not load gives an empty preview.
        let missing = create_preview(&folder.join("missing.png"), Path::new(""), &options, ImageWatermarkOutputFormat::Png, 90, WHITE).unwrap();
        assert_eq!(missing, ImageWatermarkPreview::default());
        let _ = fs::remove_dir_all(&folder);
    }
}
