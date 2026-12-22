//! Whole-document geometry, the Image menu's transforms (`DocumentTransforms`): crop, crop rotated, perspective crop,
//! resize image, canvas size, rotate and flip, and the bounds for Reveal All and Trim. Also the `ImageOps` and
//! `MaskOps` helpers they use (resize, transform, quad mapping).
//!
//! Pixels are resampled through [`crate::resample`], which follows Skia's paths, so the results match the C# app's.

use sharex_l10n::{Key, photo_editor as s};
use tiny_skia::Pixmap;

use crate::color::{self, Color};
use crate::document::PhotoDocument;
use crate::geometry::{Matrix, Point, PointI, Rect, RectI, Size, round_i};
use crate::imaging::image_ops::create_bitmap;
use crate::items::Guide;
use crate::layer::{Layer, LayerContent, RasterContent, LayerId};
use crate::resample::{self, ResampleMethod, Sampling};
use crate::surface::{Mask, Surface};

/// Where the old canvas sits in a resized one (`CanvasAnchor`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CanvasAnchor {
    TopLeft,
    Top,
    TopRight,
    Left,
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl CanvasAnchor {
    pub const ALL: [CanvasAnchor; 9] = [
        Self::TopLeft,
        Self::Top,
        Self::TopRight,
        Self::Left,
        Self::Center,
        Self::Right,
        Self::BottomLeft,
        Self::Bottom,
        Self::BottomRight,
    ];

    /// The C# enum member name.
    pub fn id(self) -> &'static str {
        match self {
            Self::TopLeft => "TopLeft",
            Self::Top => "Top",
            Self::TopRight => "TopRight",
            Self::Left => "Left",
            Self::Center => "Center",
            Self::Right => "Right",
            Self::BottomLeft => "BottomLeft",
            Self::Bottom => "Bottom",
            Self::BottomRight => "BottomRight",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id() == id)
    }

    pub fn name_key(self) -> Key {
        match self {
            Self::TopLeft => s::Enum_CanvasAnchor_TopLeft,
            Self::Top => s::Enum_CanvasAnchor_Top,
            Self::TopRight => s::Enum_CanvasAnchor_TopRight,
            Self::Left => s::Enum_CanvasAnchor_Left,
            Self::Center => s::Enum_CanvasAnchor_Center,
            Self::Right => s::Enum_CanvasAnchor_Right,
            Self::BottomLeft => s::Enum_CanvasAnchor_BottomLeft,
            Self::Bottom => s::Enum_CanvasAnchor_Bottom,
            Self::BottomRight => s::Enum_CanvasAnchor_BottomRight,
        }
    }

    pub fn name(self) -> &'static str {
        sharex_l10n::tr(self.name_key())
    }

    fn index(self) -> i32 {
        Self::ALL.iter().position(|&a| a == self).unwrap_or(0) as i32
    }
}

/// Largest raster layer (in pixels) a transform may create when it keeps content outside the canvas.
const MAX_EXPANDED_PIXELS: i64 = 64_000_000;

/// `SKCanvas.SetMatrix(matrix)` and `DrawImage` with a resample method's sampling, antialiased unless it is nearest
/// neighbour.
fn draw_through(target: &mut Pixmap, source: &Pixmap, matrix: &Matrix, resample: ResampleMethod) {
    resample::draw_image(target, source, matrix, resample.sampling(), resample != ResampleMethod::NearestNeighbor);
}

/// `ImageOps.Resize`: the image scaled to a size. Shrinking below half the width with anything but nearest
/// neighbour uses bilinear with mipmaps.
pub fn resize_image_pixels(source: &Pixmap, width: i32, height: i32, method: ResampleMethod) -> Pixmap {
    let mut result = create_bitmap(width, height);
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let mut sampling = method.sampling();
    if width < sw / 2 && method != ResampleMethod::NearestNeighbor {
        sampling = Sampling::LinearMipmap;
    }
    let matrix = Matrix::scale(width as f32 / sw as f32, height as f32 / sh as f32);
    resample::draw_image(&mut result, source, &matrix, sampling, false);
    result
}

/// `ImageOps.Transform`: the image drawn through a matrix into a new bitmap of the given size.
pub fn transform_image(source: &Pixmap, matrix: &Matrix, width: i32, height: i32, method: ResampleMethod) -> Pixmap {
    let mut result = create_bitmap(width, height);
    draw_through(&mut result, source, matrix, method);
    result
}

/// `MaskOps.Transform`: a mask drawn bilinearly through a matrix into a new, empty mask of the given size.
pub fn transform_mask(mask: &Mask, matrix: &Matrix, width: i32, height: i32, anti_alias: bool) -> Mask {
    let mut result = Mask::new(width, height, 0);
    resample::draw_mask(result.make_mut(), mask.as_data(), matrix, Sampling::Linear, anti_alias);
    result
}

/// `ImageOps.RectToQuad`: the projective matrix mapping a rectangle onto a quad (top-left, top-right, bottom-right,
/// bottom-left).
pub fn rect_to_quad(source: Rect, quad: &[Point; 4]) -> Matrix {
    let unit_to_quad = unit_square_to_quad(quad[0], quad[1], quad[2], quad[3]);
    let rect_to_unit = Matrix::concat(
        &Matrix::scale(1.0 / source.width().max(1e-6), 1.0 / source.height().max(1e-6)),
        &Matrix::translation(-source.left, -source.top),
    );
    Matrix::concat(&unit_to_quad, &rect_to_unit)
}

/// `ImageOps.QuadToRect`: the inverse of [`rect_to_quad`], or the identity when it has none.
pub fn quad_to_rect(quad: &[Point; 4], destination: Rect) -> Matrix {
    rect_to_quad(destination, quad).try_invert().unwrap_or(Matrix::IDENTITY)
}

/// Heckbert's projective mapping from the unit square onto a quad.
fn unit_square_to_quad(p0: Point, p1: Point, p2: Point, p3: Point) -> Matrix {
    let (x0, y0, x1, y1, x2, y2, x3, y3) = (p0.x, p0.y, p1.x, p1.y, p2.x, p2.y, p3.x, p3.y);
    let sx = x0 - x1 + x2 - x3;
    let sy = y0 - y1 + y2 - y3;
    if sx.abs() < 1e-6 && sy.abs() < 1e-6 {
        // Affine: the columns are the basis vectors to p1 and p3.
        return Matrix::new([x1 - x0, x3 - x0, x0, y1 - y0, y3 - y0, y0, 0.0, 0.0, 1.0]);
    }
    let (dx1, dx2, dy1, dy2) = (x1 - x2, x3 - x2, y1 - y2, y3 - y2);
    let mut det = dx1 * dy2 - dx2 * dy1;
    if det.abs() < 1e-9 {
        det = 1e-9;
    }
    let g = (sx * dy2 - dx2 * sy) / det;
    let h = (dx1 * sy - sx * dy1) / det;
    Matrix::new([x1 - x0 + g * x1, x3 - x0 + h * x3, x0, y1 - y0 + g * y1, y3 - y0 + h * y3, y0, g, h, 1.0])
}

/// Calls `f` on every layer below `layer`, each before its own children (`Descendants`).
fn for_each_descendant(layer: &mut Layer, f: &mut dyn FnMut(&mut Layer)) {
    if let LayerContent::Group(g) = &mut layer.content {
        for child in &mut g.children {
            f(child);
            for_each_descendant(child, f);
        }
    }
}

/// Maps every layer, mask and overlay item through a matrix into a canvas of a new size (`ApplyMatrix`). Raster
/// content outside the new canvas is discarded unless `keep_raster_offsets` is set and the matrix is a move by whole
/// pixels; then layers keep their pixels and only move, and the background is cropped onto `background_fill`.
pub fn apply_matrix(
    doc: &mut PhotoDocument,
    matrix: &Matrix,
    width: i32,
    height: i32,
    resample: ResampleMethod,
    background_fill: Option<Color>,
    keep_raster_offsets: bool,
) {
    let v = &matrix.values;
    let translation_only = v[0] == 1.0
        && v[4] == 1.0
        && v[1] == 0.0
        && v[3] == 0.0
        && v[6] == 0.0
        && v[7] == 0.0
        && v[2] == v[2].round_ties_even()
        && v[5] == v[5].round_ties_even();
    let keep = translation_only && keep_raster_offsets;
    for_each_descendant(doc.root_mut(), &mut |layer| transform_layer(layer, matrix, width, height, resample, keep, background_fill));
    if let Some(selection) = doc.selection() {
        let moved = transform_mask(selection, matrix, width, height, true);
        doc.set_selection_live(Some(moved));
    }
    map_items(doc, matrix, width, height);
    if translation_only {
        for guide in &mut doc.guides {
            guide.position += if guide.horizontal { v[5] } else { v[2] };
        }
        for slice in &mut doc.slices {
            slice.bounds.offset(v[2] as i32, v[5] as i32);
        }
    } else {
        doc.guides.clear();
        doc.slices.clear();
    }
    doc.resize_canvas(width, height);
}

/// Channels, notes, counts, samplers and paths through a matrix.
fn map_items(doc: &mut PhotoDocument, matrix: &Matrix, width: i32, height: i32) {
    for channel in &mut doc.channels {
        channel.mask = transform_mask(&channel.mask, matrix, width, height, true);
    }
    for note in &mut doc.notes {
        note.position = matrix.map_point(note.position);
    }
    for count in &mut doc.counts {
        count.position = matrix.map_point(count.position);
    }
    for sampler in &mut doc.samplers {
        sampler.position = matrix.map_point(sampler.position);
    }
    for path in &mut doc.paths {
        path.path.transform(matrix);
    }
    if let Some(path) = &mut doc.work_path {
        path.transform(matrix);
    }
}

/// Transforms one layer, and every layer below it, in place within the current canvas (`TransformLayerInPlace`).
/// Pixel layers other than the background keep what lands outside the canvas, within a margin, so a later transform
/// can bring it back. `known_opaque_bounds` spares finding the layer's opaque pixels again.
pub fn transform_layer_in_place(
    layer: &mut Layer,
    matrix: &Matrix,
    width: i32,
    height: i32,
    resample: ResampleMethod,
    known_opaque_bounds: Option<RectI>,
) {
    transform_layer_content(layer, matrix, width, height, resample, known_opaque_bounds);
    for_each_descendant(layer, &mut |child| transform_layer_content(child, matrix, width, height, resample, None));
}

fn transform_layer_content(layer: &mut Layer, matrix: &Matrix, width: i32, height: i32, resample: ResampleMethod, known: Option<RectI>) {
    if !layer.is_background
        && let LayerContent::Raster(raster) = &mut layer.content
    {
        transform_raster_keeping_overflow(raster, matrix, width, height, resample, known);
        transform_layer_mask(layer, matrix, width, height);
        return;
    }
    transform_layer(layer, matrix, width, height, resample, false, None);
}

fn transform_raster_keeping_overflow(
    raster: &mut RasterContent,
    matrix: &Matrix,
    width: i32,
    height: i32,
    resample: ResampleMethod,
    known: Option<RectI>,
) {
    let opaque = known.unwrap_or_else(|| raster.opaque_bounds());
    let full = Matrix::translation(raster.offset.x as f32, raster.offset.y as f32).post_concat(matrix);
    let mapped = matrix.map_rect(opaque.to_rect());
    let mut target = if opaque.is_empty() {
        RectI::new(0, 0, width, height)
    } else {
        // C# converts saturating and adds unchecked.
        RectI::new(
            (mapped.left.floor() as i32).wrapping_sub(1),
            (mapped.top.floor() as i32).wrapping_sub(1),
            (mapped.right.ceil() as i32).wrapping_add(1),
            (mapped.bottom.ceil() as i32).wrapping_add(1),
        )
    };
    // Keep a bounded margin around the canvas so huge scale factors cannot exhaust memory.
    target.intersect(RectI::new(-width, -height, width * 2, height * 2));
    if target.is_empty() || target.width() as i64 * target.height() as i64 > MAX_EXPANDED_PIXELS {
        target = RectI::new(0, 0, width, height);
    }
    let mut result = create_bitmap(target.width(), target.height());
    let total = Matrix::concat(&Matrix::translation(-target.left as f32, -target.top as f32), &full);
    draw_through(&mut result, raster.surface.pixmap(), &total, resample);
    raster.surface = Surface::from_pixmap(result);
    raster.offset = PointI::new(target.left, target.top);
}

fn transform_layer(
    layer: &mut Layer,
    matrix: &Matrix,
    width: i32,
    height: i32,
    resample: ResampleMethod,
    keep_offsets: bool,
    background_fill: Option<Color>,
) {
    let is_background = layer.is_background;
    match &mut layer.content {
        LayerContent::Raster(raster) => {
            if keep_offsets {
                raster.offset = PointI::new(raster.offset.x + matrix.values[2] as i32, raster.offset.y + matrix.values[5] as i32);
                if is_background {
                    crop_raster_to_canvas(raster, width, height, background_fill);
                }
            } else {
                let full = Matrix::translation(raster.offset.x as f32, raster.offset.y as f32).post_concat(matrix);
                let mut result = create_bitmap(width, height);
                if let (true, Some(fill)) = (is_background, background_fill) {
                    resample::clear(&mut result, fill);
                }
                draw_through(&mut result, raster.surface.pixmap(), &full, resample);
                raster.surface = Surface::from_pixmap(result);
                raster.offset = PointI::new(0, 0);
            }
        }
        LayerContent::Text(text) => {
            // The block's own center, which the layer transform is applied around.
            let block = text.block_bounds();
            let (cx, cy) = (block.mid_x(), block.mid_y());
            text.transform = text
                .transform
                .post_concat(&Matrix::translation(cx, cy))
                .post_concat(matrix)
                .post_concat(&Matrix::translation(-cx, -cy));
        }
        LayerContent::Shape(shape) => shape.path.transform(matrix),
        LayerContent::SmartObject(smart) => smart.transform = smart.transform.post_concat(matrix),
        LayerContent::Frame(frame) => {
            frame.frame = matrix.map_rect(frame.frame);
            frame.content_rect = matrix.map_rect(frame.content_rect);
        }
        LayerContent::Group(group) => {
            if let Some(artboard) = group.artboard_bounds {
                group.artboard_bounds = Some(matrix.map_rect(artboard.to_rect()).round());
            }
        }
        LayerContent::Fill(_) | LayerContent::Adjustment(_) => {}
    }
    transform_layer_mask(layer, matrix, width, height);
}

/// A layer mask through a matrix: the area outside the mapped mask keeps the mask's top-left value; inside, the mask
/// is drawn bilinearly without antialiasing.
fn transform_layer_mask(layer: &mut Layer, matrix: &Matrix, width: i32, height: i32) {
    let Some(mask) = &layer.mask else { return };
    let fill = mask.get(0, 0);
    let mut transformed = Mask::new(width, height, fill);
    let data = transformed.make_mut();
    resample::clear_footprint(data, matrix, mask.width(), mask.height());
    resample::draw_mask(data, mask.as_data(), matrix, Sampling::Linear, false);
    layer.mask = Some(transformed);
}

/// The background cropped to the canvas over a fill (`CropRasterToCanvas`).
fn crop_raster_to_canvas(raster: &mut RasterContent, width: i32, height: i32, fill: Option<Color>) {
    let mut result = create_bitmap(width, height);
    if let Some(fill) = fill {
        resample::clear(&mut result, fill);
    }
    crate::skia::draw(&mut result, raster.surface.pixmap(), raster.offset.x, raster.offset.y, crate::skia::SkBlend::SrcOver, 255);
    raster.surface = Surface::from_pixmap(result);
    raster.offset = PointI::new(0, 0);
}

/// Crops the document to a rectangle (`Crop`). Without `delete_cropped_pixels`, layers keep the pixels outside it.
pub fn crop(doc: &mut PhotoDocument, rect: RectI, delete_cropped_pixels: bool, background: Color) {
    apply_matrix(
        doc,
        &Matrix::translation(-rect.left as f32, -rect.top as f32),
        rect.width(),
        rect.height(),
        ResampleMethod::NearestNeighbor,
        Some(background),
        !delete_cropped_pixels,
    );
}

/// Crops a rotated rectangle given its center, size and angle in degrees (`CropRotated`).
pub fn crop_rotated(
    doc: &mut PhotoDocument,
    center: Point,
    size: Size,
    angle: f32,
    delete_cropped_pixels: bool,
    background: Color,
    resample: ResampleMethod,
) {
    let (width, height) = (round_i(size.width).max(1), round_i(size.height).max(1));
    if angle.abs() < 0.01 {
        let rect = RectI::from_xywh(round_i(center.x - size.width / 2.0), round_i(center.y - size.height / 2.0), width, height);
        return crop(doc, rect, delete_cropped_pixels, background);
    }
    let matrix = Matrix::translation(-center.x, -center.y)
        .post_concat(&Matrix::rotation_degrees(-angle))
        .post_concat(&Matrix::translation(width as f32 / 2.0, height as f32 / 2.0));
    apply_matrix(doc, &matrix, width, height, resample, Some(background), false);
}

/// Whether a bitmap of `width` x `height` can be made (tiny-skia's limits: a row and the whole image within `i32::MAX`
/// bytes). Past them C#'s allocation fails and the edit says so; here it would end the program.
pub fn fits_bitmap(width: i32, height: i32) -> bool {
    width > 0 && height > 0 && (width as u64) * 4 <= i32::MAX as u64 && (width as u64) * (height as u64) * 4 <= i32::MAX as u64
}

/// Whether a bitmap covering both rectangles (left, top, width, height, in wide arithmetic: a layer's offset can be
/// anywhere an `i32` goes) can be made.
pub fn union_fits(a: (i64, i64, i64, i64), b: (i64, i64, i64, i64)) -> bool {
    let (left, top) = (a.0.min(b.0), a.1.min(b.1));
    let (right, bottom) = ((a.0 + a.2).max(b.0 + b.2), (a.1 + a.3).max(b.1 + b.3));
    let (width, height) = (right - left, bottom - top);
    width > 0 && height > 0 && width * 4 <= i32::MAX as i64 && width * height * 4 <= i32::MAX as i64
}

/// Whether the raster `layer` can grow to cover the document (`EnsureCovers`).
pub fn can_cover(doc: &PhotoDocument, layer: LayerId) -> bool {
    match doc.find_layer(layer).map(|l| &l.content) {
        Some(LayerContent::Raster(r)) => {
            let surface = (r.offset.x as i64, r.offset.y as i64, r.surface.width() as i64, r.surface.height() as i64);
            union_fits(surface, (0, 0, doc.width() as i64, doc.height() as i64))
        }
        _ => true,
    }
}

/// Warps a quad (top-left, top-right, bottom-right, bottom-left) to a `width` x `height` canvas (`PerspectiveCrop`).
pub fn perspective_crop(doc: &mut PhotoDocument, quad: &[Point; 4], width: i32, height: i32, resample: ResampleMethod) {
    let matrix = quad_to_rect(quad, Rect::from_xywh(0.0, 0.0, width as f32, height as f32));
    apply_matrix(doc, &matrix, width, height, resample, None, false);
}

/// Scales the whole document to a new size (`ResizeImage`), optionally setting its resolution. Text layers without
/// a transform scaled the same both ways get a bigger font instead, so they stay editable and crisp.
pub fn resize_image(doc: &mut PhotoDocument, width: i32, height: i32, resample: ResampleMethod, resolution: Option<f32>) {
    let (sx, sy) = (width as f32 / doc.width() as f32, height as f32 / doc.height() as f32);
    let matrix = Matrix::scale(sx, sy);
    for_each_descendant(doc.root_mut(), &mut |layer| {
        let scale_mask = |layer: &mut Layer| {
            if let Some(mask) = &layer.mask {
                layer.mask = Some(transform_mask(mask, &matrix, width, height, true));
            }
        };
        match &mut layer.content {
            LayerContent::Raster(raster) => {
                let w = round_i(raster.surface.width() as f32 * sx).max(1);
                let h = round_i(raster.surface.height() as f32 * sy).max(1);
                raster.surface = Surface::from_pixmap(resize_image_pixels(raster.surface.pixmap(), w, h, resample));
                raster.offset = PointI::new(round_i(raster.offset.x as f32 * sx), round_i(raster.offset.y as f32 * sy));
                scale_mask(layer);
            }
            LayerContent::Text(text) if text.transform.is_identity() && (sx - sy).abs() < 0.001 => {
                text.font_size *= sx;
                text.position = Point::new(text.position.x * sx, text.position.y * sy);
                text.box_size = Size::new(text.box_size.width * sx, text.box_size.height * sy);
                scale_mask(layer);
            }
            _ => transform_layer(layer, &matrix, width, height, resample, false, None),
        }
    });
    if let Some(selection) = doc.selection() {
        let scaled = transform_mask(selection, &matrix, width, height, true);
        doc.set_selection_live(Some(scaled));
    }
    map_items(doc, &matrix, width, height);
    let guides: Vec<Guide> =
        doc.guides.iter().map(|g| Guide { position: g.position * if g.horizontal { sy } else { sx }, ..*g }).collect();
    doc.guides = guides;
    doc.slices.clear();
    doc.resize_canvas(width, height);
    if let Some(dpi) = resolution {
        doc.resolution = dpi;
    }
}

/// Where the old canvas goes in a new one for an anchor (`AnchorOffset`).
pub fn anchor_offset(anchor: CanvasAnchor, old_width: i32, old_height: i32, new_width: i32, new_height: i32) -> PointI {
    let (col, row) = (anchor.index() % 3, anchor.index() / 3);
    let dx = match col {
        0 => 0,
        1 => (new_width - old_width) / 2,
        _ => new_width - old_width,
    };
    let dy = match row {
        0 => 0,
        1 => (new_height - old_height) / 2,
        _ => new_height - old_height,
    };
    PointI::new(dx, dy)
}

/// Changes the canvas size without scaling content (`CanvasSize`); new background area gets the extension colour.
pub fn canvas_size(doc: &mut PhotoDocument, width: i32, height: i32, anchor: CanvasAnchor, extension: Color) {
    let offset = anchor_offset(anchor, doc.width(), doc.height(), width, height);
    apply_matrix(
        doc,
        &Matrix::translation(offset.x as f32, offset.y as f32),
        width,
        height,
        ResampleMethod::NearestNeighbor,
        Some(extension),
        true,
    );
}

/// Rotates the document by any angle, growing the canvas to fit (`Rotate`). Right angles move pixels exactly; other
/// angles resample with bicubic.
pub fn rotate(doc: &mut PhotoDocument, degrees: f32, background: Color) {
    let radians = degrees * std::f32::consts::PI / 180.0;
    let (cos, sin) = (radians.cos().abs(), radians.sin().abs());
    let (w, h) = (doc.width() as f32, doc.height() as f32);
    let width = round_i(w * cos + h * sin);
    let height = round_i(w * sin + h * cos);
    let matrix = Matrix::translation(-w / 2.0, -h / 2.0)
        .post_concat(&Matrix::rotation_degrees(degrees))
        .post_concat(&Matrix::translation(width as f32 / 2.0, height as f32 / 2.0));
    let right_angle = (degrees % 90.0).abs() < 0.001;
    let resample = if right_angle { ResampleMethod::NearestNeighbor } else { ResampleMethod::Bicubic };
    apply_matrix(doc, &matrix, width, height, resample, Some(background), false);
}

/// Mirrors the document left to right or top to bottom (`Flip`).
pub fn flip(doc: &mut PhotoDocument, horizontal: bool) {
    let (w, h) = (doc.width() as f32, doc.height() as f32);
    let matrix = if horizontal {
        Matrix::new([-1.0, 0.0, w, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0])
    } else {
        Matrix::new([1.0, 0.0, 0.0, 0.0, -1.0, h, 0.0, 0.0, 1.0])
    };
    let (width, height) = (doc.width(), doc.height());
    apply_matrix(doc, &matrix, width, height, ResampleMethod::NearestNeighbor, None, false);
}

/// The canvas joined with the bounds of all layer content (`ContentBounds`, for Image > Reveal All).
pub fn content_bounds(doc: &PhotoDocument) -> RectI {
    let mut bounds = doc.bounds();
    for layer in doc.root().descendants() {
        let b = match &layer.content {
            LayerContent::Raster(raster) => raster.opaque_bounds().to_rect(),
            _ => layer.content_bounds(),
        };
        if !b.is_empty() {
            bounds = RectI::union(bounds, b.round());
        }
    }
    bounds
}

/// The bounds Image > Trim keeps (`TrimBounds`): the non-transparent pixels, or the pixels that differ by more than 2
/// in a channel from the top-left or bottom-right pixel.
pub fn trim_bounds(composite: &Pixmap, transparent: bool, top_left: bool) -> RectI {
    if transparent {
        return crate::surface::opaque_bounds(composite);
    }
    let (w, h) = (composite.width() as i32, composite.height() as i32);
    let data = composite.data();
    let at = |x: i32, y: i32| color::load(&data[(y as usize * w as usize + x as usize) * 4..((y as usize * w as usize + x as usize) * 4 + 4)]);
    let reference = if top_left { at(0, 0) } else { at(w - 1, h - 1) };
    let hits = data.chunks_exact(4).map(|px| color::distance(color::load(px), reference) > 2);
    crate::surface::bounds_where(w, h, hits)
}
