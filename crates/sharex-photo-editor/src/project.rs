//! The layered project file, `.sxpe` (`ProjectSerializer`): a zip archive holding `document.json` and PNG files for
//! layer pixels, masks, smart object sources, frame contents, patterns, alpha channels and the selection.
//!
//! Projects the C# app saves open here to the same document, and projects saved here open in the C# app: the JSON has
//! the same members in the same order, with `System.Text.Json`'s conventions (enums by name, colours as `#RRGGBBAA`,
//! points, sizes, rectangles and matrices as float arrays, null members left out), and the PNGs hold the same pixels
//! (`codec`). Opening rounds translucent colours through premultiplication as SkiaSharp does.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::{Read, Seek, Write};
use std::path::Path;
use std::sync::Arc;

use sharex_l10n::photo_editor as s;
use tiny_skia::Pixmap;
use zip::write::SimpleFileOptions;

use crate::adjustment::{AdjustmentKind, AdjustmentSettings, ColorLut};
use crate::codec;
use crate::color::Color;
use crate::document::PhotoDocument;
use crate::geometry::{Matrix, Point, PointI, Rect, RectI, Size};
use crate::imaging::par_map;
use crate::items::{AlphaChannel, ColorSamplerPoint, CountGroup, CountItem, Guide, NoteItem, SliceItem};
use crate::json::{self, Json};
use crate::kinds::{FillContent, FillKind, FrameContent, SmartFilterRecipe, SmartObjectContent};
use crate::layer::{Layer, LayerContent, LayerKind};
use crate::resources::{GradientDefinition, GradientStop, GradientType, PatternDefinition};
use crate::shape::{ShapeContent, StrokePosition};
use crate::style::LayerStyle;
use crate::surface::{Mask, Surface};
use crate::text::{TextAlignment, TextAntiAlias, TextContent};
use crate::vector::{FillType, NamedPath, PathAnchor, SubPath, VectorPath};
use crate::LayerBlendMode;

/// The project format's version (`ProjectSerializer.FormatVersion`); newer files do not open.
pub const FORMAT_VERSION: i32 = 1;

/// The project file's extension (`ImageIO.ProjectExtension`).
pub const PROJECT_EXTENSION: &str = ".sxpe";

/// How many images are encoded or decoded at once, each on a thread of its own: more would take a lot of memory.
const IMAGES_AT_ONCE: usize = 8;

/// Why a project could not be saved or opened.
#[derive(Debug)]
pub enum ProjectError {
    Io(std::io::Error),
    /// The file is not a project this version can read (C#'s `InvalidDataException`, `JsonException` and the like).
    Invalid(String),
    /// The project was saved by a newer version (`ProjectSerializer_NewerVersion`).
    NewerVersion,
}

impl fmt::Display for ProjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProjectError::Io(e) => write!(f, "{e}"),
            ProjectError::Invalid(message) => f.write_str(message),
            ProjectError::NewerVersion => f.write_str(sharex_l10n::tr(s::ProjectSerializer_NewerVersion)),
        }
    }
}

impl std::error::Error for ProjectError {}

impl From<std::io::Error> for ProjectError {
    fn from(e: std::io::Error) -> Self {
        ProjectError::Io(e)
    }
}

/// A failed read of an entry: damaged data (bad deflate stream or checksum, cut short) is a damaged project, as
/// `DeflateStream`'s `InvalidDataException` is in C#; anything else is the I/O error it is.
fn entry_error(e: std::io::Error, name: &str) -> ProjectError {
    match e.kind() {
        std::io::ErrorKind::InvalidData | std::io::ErrorKind::InvalidInput | std::io::ErrorKind::UnexpectedEof => invalid(format!("The project file's {name} is damaged.")),
        _ => ProjectError::Io(e),
    }
}

/// An archive entry's bytes, refusing one larger than an image may decode to ([`codec::MAX_DECODE_BYTES`]) so that a
/// damaged or crafted entry that inflates without end cannot take all the memory.
fn read_entry(entry: impl Read, size: u64, name: &str) -> Result<Vec<u8>, ProjectError> {
    let limit = crate::codec::MAX_DECODE_BYTES;
    if size > limit {
        return Err(invalid(format!("The project file's {name} is damaged.")));
    }
    let mut bytes = Vec::new();
    entry.take(limit + 1).read_to_end(&mut bytes).map_err(|e| entry_error(e, name))?;
    if bytes.len() as u64 > limit {
        return Err(invalid(format!("The project file's {name} is damaged.")));
    }
    Ok(bytes)
}

fn invalid(message: impl Into<String>) -> ProjectError {
    ProjectError::Invalid(message.into())
}

// --- Writing -------------------------------------------------------------------------------------------------------

/// Saves a document as a project (`ProjectSerializer.Save`): written to `<path>.tmp` first, then moved over `path`.
pub fn save(doc: &PhotoDocument, path: &Path) -> Result<(), ProjectError> {
    crate::image_io::through_temp(path, |temp| write_to(doc, std::fs::File::create(temp)?))
}

/// Writes a document as a project archive.
pub fn write_to<W: Write + Seek>(doc: &PhotoDocument, writer: W) -> Result<(), ProjectError> {
    let mut images = Images::default();
    let layers: Vec<Json> = doc.root().children().iter().map(|l| images.layer(l)).collect();
    let selection = doc.selection().map(|mask| images.mask(mask, "selection"));
    let channels = doc.channels.iter().map(|c| Json::Obj(vec![("Name".into(), Json::str(&c.name)), ("File".into(), Json::str(images.mask(&c.mask, "channels")))])).collect();
    let all = doc.all_layers();
    let active = doc.active_layer.and_then(|id| all.iter().position(|l| l.id() == id)).map_or(-1, |i| i as i64);
    let mut d: Vec<(String, Json)> = vec![
        ("Version".into(), Json::int(FORMAT_VERSION as i64)),
        ("Application".into(), Json::str("ShareX Photo editor")),
        ("Width".into(), Json::int(doc.width() as i64)),
        ("Height".into(), Json::int(doc.height() as i64)),
        ("Resolution".into(), Json::float(doc.resolution)),
        ("ActiveLayerIndex".into(), Json::int(active)),
        ("Layers".into(), Json::Arr(layers)),
    ];
    if let Some(sel) = selection {
        d.push(("Selection".into(), Json::str(sel)));
    }
    d.push(("Channels".into(), Json::Arr(channels)));
    d.push(("Guides".into(), Json::Arr(doc.guides.iter().map(|g| obj(vec![("Horizontal", Json::Bool(g.horizontal)), ("Position", Json::float(g.position))])).collect())));
    d.push(("Notes".into(), Json::Arr(doc.notes.iter().map(note).collect())));
    d.push((
        "Counts".into(),
        Json::Arr(doc.counts.iter().map(|c| obj(vec![("Position", point(c.position)), ("Group", Json::int(c.group as i64))])).collect()),
    ));
    d.push(("CountGroups".into(), Json::Arr(doc.count_groups.iter().map(count_group).collect())));
    d.push(("Samplers".into(), Json::Arr(doc.samplers.iter().map(|s| obj(vec![("Position", point(s.position))])).collect())));
    d.push(("Slices".into(), Json::Arr(doc.slices.iter().map(slice).collect())));
    d.push((
        "Paths".into(),
        Json::Arr(doc.paths.iter().map(|p| obj(vec![("Name", Json::str(&p.name)), ("Path", path_json(&p.path))])).collect()),
    ));
    if let Some(work) = &doc.work_path {
        d.push(("WorkPath".into(), path_json(work)));
    }
    let document = Json::Obj(d);
    // `System.Text.Json` refuses to write these, so C# fails to save such a document.
    if document.has_non_finite() {
        return Err(invalid(sharex_l10n::tr(s::ProjectSerializer_NumberNotFinite)));
    }
    if document.depth() > json::MAX_DEPTH {
        return Err(invalid(sharex_l10n::tr(s::ProjectSerializer_NestedTooDeeply)));
    }
    let mut zip = zip::ZipWriter::new(writer);
    images.write(&mut zip)?;
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).compression_level(Some(6));
    zip.start_file("document.json", options).map_err(zip_error)?;
    zip.write_all(document.to_indented().as_bytes())?;
    zip.finish().map_err(zip_error)?;
    Ok(())
}

fn zip_error(e: zip::result::ZipError) -> ProjectError {
    match e {
        zip::result::ZipError::Io(io) => ProjectError::Io(io),
        other => invalid(other.to_string()),
    }
}

/// An image of the project, written as a PNG.
enum Image<'a> {
    Pixels(&'a Pixmap),
    /// Written as an opaque grey image (`ImageOps.MaskToGray`).
    Mask(&'a Mask),
}

impl Image<'_> {
    fn encode(&self) -> Result<Vec<u8>, String> {
        match self {
            Image::Pixels(pixmap) => codec::encode_png(pixmap),
            Image::Mask(mask) => codec::encode_png(&crate::imaging::image_ops::mask_to_gray(mask)),
        }
    }

    fn pixel_count(&self) -> usize {
        match self {
            Image::Pixels(pixmap) => pixmap.pixels().len(),
            Image::Mask(mask) => mask.data().len(),
        }
    }
}

/// The project's images with their names in the archive, in the order they are written.
#[derive(Default)]
struct Images<'a>(Vec<(String, Image<'a>)>);

impl<'a> Images<'a> {
    /// `WritePng`: the next numbered PNG in a folder (`layers/0000.png`).
    fn add(&mut self, image: Image<'a>, folder: &str) -> String {
        let name = format!("{folder}/{:04}.png", self.0.len());
        self.0.push((name.clone(), image));
        name
    }

    fn png(&mut self, pixmap: &'a Pixmap, folder: &str) -> String {
        self.add(Image::Pixels(pixmap), folder)
    }

    fn mask(&mut self, mask: &'a Mask, folder: &str) -> String {
        self.add(Image::Mask(mask), folder)
    }

    /// Writes the images, compressed fast.
    fn write<W: Write + Seek>(&self, zip: &mut zip::ZipWriter<W>) -> Result<(), ProjectError> {
        let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).compression_level(Some(1));
        for images in self.0.chunks(IMAGES_AT_ONCE) {
            let pixels = images.iter().map(|(_, image)| image.pixel_count()).max().unwrap_or(0);
            for ((name, _), bytes) in images.iter().zip(par_map(images.len(), pixels, |i| images[i].1.encode())) {
                zip.start_file(name, options).map_err(zip_error)?;
                zip.write_all(&bytes.map_err(invalid)?)?;
            }
        }
        Ok(())
    }

    /// `ToDto`: a layer's members in `LayerDto`'s order, its files added as they come up.
    fn layer(&mut self, layer: &'a Layer) -> Json {
        let mask = layer.mask.as_ref().map(|m| self.mask(m, "masks"));
        let mut dto = LayerDto::new(layer, mask);
        match &layer.content {
            LayerContent::Raster(r) => {
                dto.pixels = Some(self.png(r.surface.pixmap(), "layers"));
                dto.offset = r.offset;
            }
            LayerContent::Text(t) => dto.text = Some(t),
            LayerContent::Shape(sh) => dto.shape = Some(sh),
            LayerContent::Group(g) => {
                dto.children = Some(g.children.iter().map(|c| self.layer(c)).collect());
                dto.expanded = g.expanded;
                dto.artboard = g.artboard_bounds;
                dto.artboard_background = Some(g.artboard_background);
            }
            LayerContent::Adjustment(a) => dto.adjustment = Some(adjustment_json(&a.settings)),
            LayerContent::Fill(f) => {
                dto.fill_kind = f.fill_kind;
                dto.color = Some(f.color);
                dto.gradient = Some(gradient_json(&f.gradient));
                dto.pattern_scale = f.pattern_scale;
                if let Some(p) = &f.pattern {
                    dto.pattern_name = Some(p.name.clone());
                    dto.pattern = Some(self.png(&p.tile, "patterns"));
                }
            }
            LayerContent::SmartObject(so) => {
                dto.source = Some(self.png(so.source.pixmap(), "smart"));
                dto.transform = Some(so.transform);
                dto.smart_filters = Some(
                    so.filters
                        .iter()
                        .filter_map(|f| {
                            f.recipe.as_ref().map(|r| {
                                obj(vec![("Name", Json::str(&f.name)), ("Key", Json::str(&f.key)), ("Enabled", Json::Bool(f.enabled)), ("Recipe", recipe_json(r))])
                            })
                        })
                        .collect(),
                );
            }
            LayerContent::Frame(fr) => {
                dto.frame = fr.frame;
                dto.ellipse = fr.ellipse;
                dto.content_rect = fr.content_rect;
                dto.stroke_color = Some(fr.stroke_color);
                dto.stroke_width = fr.stroke_width;
                if let Some(c) = &fr.content {
                    dto.content = Some(self.png(c.pixmap(), "frames"));
                }
            }
        }
        dto.into_json()
    }
}

/// The members of `LayerDto` a layer sets, in its declaration order; everything else keeps the DTO's defaults.
struct LayerDto<'a> {
    layer: &'a Layer,
    mask: Option<String>,
    pixels: Option<String>,
    offset: PointI,
    text: Option<&'a TextContent>,
    shape: Option<&'a ShapeContent>,
    color: Option<Color>,
    transform: Option<Matrix>,
    stroke_color: Option<Color>,
    stroke_width: f32,
    children: Option<Vec<Json>>,
    expanded: bool,
    artboard: Option<RectI>,
    artboard_background: Option<Color>,
    adjustment: Option<Json>,
    fill_kind: FillKind,
    gradient: Option<Json>,
    pattern_name: Option<String>,
    pattern: Option<String>,
    pattern_scale: f32,
    source: Option<String>,
    smart_filters: Option<Vec<Json>>,
    frame: Rect,
    ellipse: bool,
    content: Option<String>,
    content_rect: Rect,
}

impl<'a> LayerDto<'a> {
    fn new(layer: &'a Layer, mask: Option<String>) -> Self {
        LayerDto {
            layer,
            mask,
            pixels: None,
            offset: PointI::new(0, 0),
            text: None,
            shape: None,
            color: None,
            transform: None,
            stroke_color: None,
            stroke_width: 0.0,
            children: None,
            expanded: false,
            artboard: None,
            artboard_background: None,
            adjustment: None,
            fill_kind: FillKind::SolidColor,
            gradient: None,
            pattern_name: None,
            pattern: None,
            pattern_scale: 1.0,
            source: None,
            smart_filters: None,
            frame: Rect::EMPTY,
            ellipse: false,
            content: None,
            content_rect: Rect::EMPTY,
        }
    }

    fn into_json(self) -> Json {
        let l = self.layer;
        let mut m: Vec<(&str, Json)> = vec![
            ("Kind", Json::str(l.kind().id())),
            ("Name", Json::str(&l.name)),
            ("Visible", Json::Bool(l.visible)),
            ("Opacity", Json::float(l.opacity)),
            ("FillOpacity", Json::float(l.fill_opacity)),
            ("BlendMode", Json::str(l.blend_mode.id())),
            ("Clipped", Json::Bool(l.is_clipped)),
            ("LockTransparency", Json::Bool(l.lock_transparency)),
            ("LockPixels", Json::Bool(l.lock_pixels)),
            ("LockPosition", Json::Bool(l.lock_position)),
            ("LockAll", Json::Bool(l.lock_all)),
            ("LinkId", Json::int(l.link_id as i64)),
            ("Background", Json::Bool(l.is_background)),
        ];
        let opt = |m: &mut Vec<(&str, Json)>, key: &'static str, v: Option<Json>| {
            if let Some(v) = v {
                m.push((key, v));
            }
        };
        opt(&mut m, "Mask", self.mask.map(Json::str));
        m.push(("MaskEnabled", Json::Bool(l.mask_enabled)));
        opt(&mut m, "Style", l.style.as_ref().map(style_json));
        opt(&mut m, "LabelColor", l.label_color.map(color));
        opt(&mut m, "Pixels", self.pixels.map(Json::str));
        m.push(("OffsetX", Json::int(self.offset.x as i64)));
        m.push(("OffsetY", Json::int(self.offset.y as i64)));
        let t = self.text;
        opt(&mut m, "Text", t.map(|t| Json::str(&t.text)));
        opt(&mut m, "FontFamily", t.map(|t| Json::str(&t.font_family)));
        let flag = |f: fn(&TextContent) -> bool| Json::Bool(t.is_some_and(f));
        m.push(("Bold", flag(|t| t.bold)));
        m.push(("Italic", flag(|t| t.italic)));
        m.push(("FauxBold", flag(|t| t.faux_bold)));
        m.push(("FauxItalic", flag(|t| t.faux_italic)));
        m.push(("Underline", flag(|t| t.underline)));
        m.push(("Strikethrough", flag(|t| t.strikethrough)));
        m.push(("AllCaps", flag(|t| t.all_caps)));
        m.push(("FontSize", Json::float(t.map_or(0.0, |t| t.font_size))));
        opt(&mut m, "Color", t.map(|t| t.color).or(self.color).map(color));
        m.push(("Alignment", Json::str(t.map_or(TextAlignment::Left, |t| t.alignment).id())));
        m.push(("Vertical", flag(|t| t.vertical)));
        m.push(("Position", point(t.map_or(Point::default(), |t| t.position))));
        m.push(("BoxSize", size(t.map_or(Size::new(0.0, 0.0), |t| t.box_size))));
        m.push(("Tracking", Json::float(t.map_or(0.0, |t| t.tracking))));
        m.push(("Leading", Json::float(t.map_or(0.0, |t| t.leading))));
        // `LayerDto.AntiAlias` defaults to the enum's first member, `None`.
        m.push(("AntiAlias", Json::str(t.map_or(TextAntiAlias::None, |t| t.anti_alias).id())));
        opt(&mut m, "Transform", t.map(|t| t.transform).or(self.transform).map(matrix));
        let sh = self.shape;
        opt(&mut m, "Path", sh.map(|s| path_json(&s.path)));
        opt(&mut m, "FillColor", sh.and_then(|s| s.fill_color).map(color));
        opt(&mut m, "StrokeColor", sh.and_then(|s| s.stroke_color).or(self.stroke_color).map(color));
        m.push(("StrokeWidth", Json::float(sh.map_or(self.stroke_width, |s| s.stroke_width))));
        m.push(("StrokeAlignment", Json::str(sh.map_or(StrokePosition::Outside, |s| s.stroke_alignment).id())));
        m.push(("Dashed", Json::Bool(sh.is_some_and(|s| s.dashed))));
        opt(&mut m, "Children", self.children.map(Json::Arr));
        m.push(("Expanded", Json::Bool(self.expanded)));
        opt(&mut m, "Artboard", self.artboard.map(rect_i));
        opt(&mut m, "ArtboardBackground", self.artboard_background.map(color));
        opt(&mut m, "Adjustment", self.adjustment);
        m.push(("FillKind", Json::str(self.fill_kind.id())));
        opt(&mut m, "Gradient", self.gradient);
        opt(&mut m, "PatternName", self.pattern_name.map(Json::str));
        opt(&mut m, "Pattern", self.pattern.map(Json::str));
        m.push(("PatternScale", Json::float(self.pattern_scale)));
        opt(&mut m, "Source", self.source.map(Json::str));
        opt(&mut m, "SmartFilters", self.smart_filters.map(Json::Arr));
        m.push(("Frame", rect(self.frame)));
        m.push(("Ellipse", Json::Bool(self.ellipse)));
        opt(&mut m, "Content", self.content.map(Json::str));
        m.push(("ContentRect", rect(self.content_rect)));
        obj(m)
    }
}

fn obj(members: Vec<(&str, Json)>) -> Json {
    Json::Obj(members.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// `#RRGGBBAA` (`ColorMath.ToHex(c, true)`).
fn color(c: Color) -> Json {
    Json::Str(format!("#{}", c.to_hex(true)))
}

fn floats(values: &[f32]) -> Json {
    Json::Arr(values.iter().map(|&v| Json::float(v)).collect())
}

fn point(p: Point) -> Json {
    floats(&[p.x, p.y])
}

fn size(s: Size) -> Json {
    floats(&[s.width, s.height])
}

fn rect(r: Rect) -> Json {
    floats(&[r.left, r.top, r.right, r.bottom])
}

fn rect_i(r: RectI) -> Json {
    floats(&[r.left as f32, r.top as f32, r.right as f32, r.bottom as f32])
}

fn matrix(m: Matrix) -> Json {
    floats(&m.values)
}

fn note(n: &NoteItem) -> Json {
    obj(vec![("Position", point(n.position)), ("Author", Json::str(&n.author)), ("Text", Json::str(&n.text)), ("Color", color(n.color))])
}

fn count_group(g: &CountGroup) -> Json {
    obj(vec![
        ("Name", Json::str(&g.name)),
        ("Color", color(g.color)),
        ("MarkerSize", Json::float(g.marker_size)),
        ("LabelSize", Json::float(g.label_size)),
        ("Visible", Json::Bool(g.visible)),
    ])
}

fn slice(s: &SliceItem) -> Json {
    obj(vec![("Bounds", rect_i(s.bounds)), ("Name", Json::str(&s.name)), ("UserSlice", Json::Bool(s.user_slice)), ("Url", Json::str(&s.url))])
}

/// `PathDto.From`: the fill type, and each sub-path's anchors as `[x, y, inX, inY, outX, outY, smooth]`.
fn path_json(path: &VectorPath) -> Json {
    let subs = path
        .sub_paths
        .iter()
        .map(|sp| {
            let anchors = sp
                .anchors
                .iter()
                .map(|a| floats(&[a.point.x, a.point.y, a.r#in.x, a.r#in.y, a.out.x, a.out.y, if a.smooth { 1.0 } else { 0.0 }]))
                .collect();
            obj(vec![("Closed", Json::Bool(sp.closed)), ("Anchors", Json::Arr(anchors))])
        })
        .collect();
    obj(vec![("FillType", Json::str(path.fill_type.id())), ("SubPaths", Json::Arr(subs))])
}

/// `LayerStyle`, its two computed properties included as `System.Text.Json` writes them.
fn style_json(st: &LayerStyle) -> Json {
    obj(vec![
        ("DropShadow", Json::Bool(st.drop_shadow)),
        ("ShadowColor", color(st.shadow_color)),
        ("ShadowOpacity", Json::float(st.shadow_opacity)),
        ("ShadowAngle", Json::float(st.shadow_angle)),
        ("ShadowDistance", Json::float(st.shadow_distance)),
        ("ShadowSize", Json::float(st.shadow_size)),
        ("Stroke", Json::Bool(st.stroke)),
        ("StrokeColor", color(st.stroke_color)),
        ("StrokeSize", Json::float(st.stroke_size)),
        ("StrokeOpacity", Json::float(st.stroke_opacity)),
        ("StrokePosition", Json::str(st.stroke_position.id())),
        ("OuterGlow", Json::Bool(st.outer_glow)),
        ("GlowColor", color(st.glow_color)),
        ("GlowOpacity", Json::float(st.glow_opacity)),
        ("GlowSize", Json::float(st.glow_size)),
        ("ColorOverlay", Json::Bool(st.color_overlay)),
        ("OverlayColor", color(st.overlay_color)),
        ("OverlayOpacity", Json::float(st.overlay_opacity)),
        ("InnerShadow", Json::Bool(st.inner_shadow)),
        ("InnerShadowColor", color(st.inner_shadow_color)),
        ("InnerShadowOpacity", Json::float(st.inner_shadow_opacity)),
        ("InnerShadowDistance", Json::float(st.inner_shadow_distance)),
        ("InnerShadowSize", Json::float(st.inner_shadow_size)),
        ("HasAny", Json::Bool(st.has_any())),
        ("Extent", Json::float(st.extent())),
    ])
}

/// `GradientDefinition`, with `DisplayName` and `IsDynamic` as written.
fn gradient_json(g: &GradientDefinition) -> Json {
    let stops = g.stops.iter().map(|st| obj(vec![("Position", Json::float(st.position)), ("Color", color(st.color))])).collect();
    obj(vec![
        ("Name", Json::str(&g.name)),
        ("Stops", Json::Arr(stops)),
        ("Type", Json::str(g.gradient_type.id())),
        ("Angle", Json::float(g.angle)),
        ("Reverse", Json::Bool(g.reverse)),
        ("Dither", Json::Bool(g.dither)),
        ("DisplayName", Json::str(g.display_name())),
        ("IsDynamic", Json::Bool(g.is_dynamic())),
    ])
}

fn values_json(values: &[(String, f32)]) -> Json {
    Json::Obj(values.iter().map(|(k, v)| (k.clone(), Json::float(*v))).collect())
}

fn adjustment_json(a: &AdjustmentSettings) -> Json {
    let curves = a.curves.iter().map(|c| c.as_ref().map_or(Json::Null, |pts| Json::Arr(pts.iter().map(|&p| point(p)).collect()))).collect();
    let mut m = vec![("Kind", Json::str(a.kind.id())), ("Values", values_json(&a.values)), ("Curves", Json::Arr(curves)), ("Color", color(a.color))];
    if let Some(g) = &a.gradient {
        m.push(("Gradient", gradient_json(g)));
    }
    if let Some(lut) = &a.lut {
        m.push((
            "Lut",
            obj(vec![
                ("Name", Json::str(&lut.name)),
                ("Size", Json::int(lut.size as i64)),
                ("Data", Json::str(json::base64_encode(&lut.data))),
                ("DomainMin", floats(&lut.domain_min)),
                ("DomainMax", floats(&lut.domain_max)),
            ]),
        ));
    }
    m.push(("SampleColors", Json::Arr(a.sample_colors.iter().map(|&c| color(c)).collect())));
    m.push(("ExcludedColors", Json::Arr(a.excluded_colors.iter().map(|&c| color(c)).collect())));
    obj(m)
}

fn recipe_json(r: &SmartFilterRecipe) -> Json {
    let mut m = vec![("Kind", Json::str(&r.kind)), ("Id", Json::str(&r.id))];
    if let Some(v) = &r.values {
        m.push(("Values", values_json(v)));
    }
    m.push(("Seed", Json::int(r.seed as i64)));
    m.push(("Foreground", color(r.foreground)));
    m.push(("Background", color(r.background)));
    if let Some(a) = &r.adjustment {
        m.push(("Adjustment", adjustment_json(a)));
    }
    if let Some(lib) = &r.library {
        m.push(("Library", Json::Obj(lib.iter().map(|(k, v)| (k.clone(), Json::str(v))).collect())));
    }
    obj(m)
}

// --- Reading -------------------------------------------------------------------------------------------------------

/// Opens a project (`ProjectSerializer.Load`); the document's title is the file name.
pub fn load(path: &Path) -> Result<PhotoDocument, ProjectError> {
    let file = std::fs::File::open(path)?;
    let mut doc = read_from(file)?;
    doc.title = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(doc)
}

/// Reads a project archive.
pub fn read_from<R: Read + Seek>(reader: R) -> Result<PhotoDocument, ProjectError> {
    let mut zip = zip::ZipArchive::new(reader).map_err(zip_error)?;
    let text = {
        let entry = zip.by_name("document.json").map_err(|_| invalid("The project file is missing document.json."))?;
        let size = entry.size();
        // A damaged entry (bad deflate data or checksum) is a damaged project, as `DeflateStream`'s
        // `InvalidDataException` is in C#.
        let bytes = read_entry(entry, size, "document.json")?;
        String::from_utf8(bytes).map_err(|_| invalid("The project file is damaged."))?
    };
    let dto = json::parse(&text).map_err(|e| invalid(format!("The project file is damaged: {e}")))?;
    if dto.as_object().is_none() {
        return Err(invalid("The project file is damaged."));
    }
    let mut r = Reader::new(zip, &dto);
    if int(&dto, "Version", 0)? > FORMAT_VERSION {
        return Err(ProjectError::NewerVersion);
    }
    let (width, height) = (int(&dto, "Width", 0)?, int(&dto, "Height", 0)?);
    // A size no image could have (the decoders' limit) fails here, before every document-sized pixmap: allocating
    // one would abort the app.
    if width > i32::MAX / 4 || (width.max(1) as u64).saturating_mul(height.max(1) as u64).saturating_mul(4) > crate::codec::MAX_DECODE_BYTES {
        return Err(invalid("The project file is damaged."));
    }
    let resolution = num(&dto, "Resolution", 0.0)?;
    let mut doc = PhotoDocument::with_options(width, height, resolution, false, None);
    r.size = (doc.width(), doc.height());
    let root = doc.root().id();
    for layer in objects(&dto, "Layers")? {
        let layer = r.layer(layer)?;
        doc.add_to_group(root, layer, None);
    }
    let active = int(&dto, "ActiveLayerIndex", 0)?;
    let all: Vec<_> = doc.all_layers().iter().map(|l| l.id()).collect();
    doc.active_layer = if active >= 0 && (active as usize) < all.len() { Some(all[active as usize]) } else { all.last().copied() };
    if let Some(name) = text_value(&dto, "Selection")? {
        let mask = r.mask(&name)?;
        doc.set_selection_live(Some(mask));
    }
    for c in objects(&dto, "Channels")? {
        let name = text_value(c, "Name")?.unwrap_or_default();
        let file = text_value(c, "File")?.unwrap_or_default();
        doc.channels.push(AlphaChannel { name, mask: r.mask(&file)?, visible: false });
    }
    for g in objects(&dto, "Guides")? {
        doc.guides.push(Guide { horizontal: boolean(g, "Horizontal", false)?, position: length(g, "Position", 0.0)? });
    }
    for n in objects(&dto, "Notes")? {
        let d = NoteItem::default();
        doc.notes.push(NoteItem {
            position: point_value(n, "Position")?.unwrap_or_default(),
            author: text_value(n, "Author")?.unwrap_or(d.author),
            text: text_value(n, "Text")?.unwrap_or(d.text),
            color: color_member(n, "Color", d.color)?,
        });
    }
    for c in objects(&dto, "Counts")? {
        doc.counts.push(CountItem { position: point_value(c, "Position")?.unwrap_or_default(), group: int(c, "Group", 0)? });
    }
    let groups = objects(&dto, "CountGroups")?;
    if !groups.is_empty() {
        doc.count_groups.clear();
        for g in groups {
            let d = CountGroup::default();
            doc.count_groups.push(CountGroup {
                name: text_value(g, "Name")?.unwrap_or(d.name),
                color: color_member(g, "Color", d.color)?,
                marker_size: length(g, "MarkerSize", d.marker_size)?,
                label_size: length(g, "LabelSize", d.label_size)?,
                visible: boolean(g, "Visible", d.visible)?,
            });
        }
    }
    for p in objects(&dto, "Samplers")? {
        doc.samplers.push(ColorSamplerPoint { position: point_value(p, "Position")?.unwrap_or_default() });
    }
    for sl in objects(&dto, "Slices")? {
        let d = SliceItem::default();
        doc.slices.push(SliceItem {
            bounds: rect_i_value(sl, "Bounds")?.unwrap_or(RectI::EMPTY),
            name: text_value(sl, "Name")?.unwrap_or(d.name),
            user_slice: boolean(sl, "UserSlice", d.user_slice)?,
            url: text_value(sl, "Url")?.unwrap_or(d.url),
        });
    }
    for p in objects(&dto, "Paths")? {
        let path = p.value("Path").map(path_value).transpose()?.unwrap_or_default();
        doc.paths.push(NamedPath { name: text_value(p, "Name")?.unwrap_or_default(), path });
    }
    doc.work_path = dto.value("WorkPath").map(path_value).transpose()?;
    Ok(doc)
}

struct Reader<R: Read + Seek> {
    zip: zip::ZipArchive<R>,
    /// The document's size, which every mask has.
    size: (i32, i32),
    /// The images `document.json` names and that were not decoded yet, in the order it names them.
    names: Vec<String>,
    /// Images decoded before they were asked for.
    decoded: HashMap<String, Result<Pixmap, ProjectError>>,
}

impl<R: Read + Seek> Reader<R> {
    fn new(zip: zip::ZipArchive<R>, document: &Json) -> Self {
        fn collect(json: &Json, files: &mut HashSet<String>, names: &mut Vec<String>) {
            match json {
                // Each file once: one that several layers name is decoded again for the others.
                Json::Str(text) if files.remove(text.as_str()) => names.push(text.clone()),
                Json::Arr(items) => items.iter().for_each(|item| collect(item, files, names)),
                Json::Obj(members) => members.iter().for_each(|(_, value)| collect(value, files, names)),
                _ => {}
            }
        }
        let mut files = zip.file_names().flatten().filter(|name| name.ends_with(".png")).map(|name| name.into_owned()).collect();
        let mut names = Vec::new();
        collect(document, &mut files, &mut names);
        Self { zip, size: (0, 0), names, decoded: HashMap::new() }
    }

    /// `ReadPng`: a PNG from the archive, premultiplied as `SKBitmap.Decode` does. The next ones the document names are
    /// decoded along with it.
    fn png(&mut self, name: &str) -> Result<Pixmap, ProjectError> {
        if let Some(decoded) = self.decoded.remove(name) {
            return decoded;
        }
        let mut names = vec![name.to_owned()];
        if let Some(at) = self.names.iter().position(|n| n == name) {
            let end = (at + IMAGES_AT_ONCE).min(self.names.len());
            names = self.names.drain(at..end).collect();
        }
        let files: Vec<_> = names.iter().map(|name| self.file(name)).collect();
        let bytes = files.iter().flatten().map(Vec::len).max().unwrap_or(0);
        // A compressed image has many more pixels than bytes.
        let images = par_map(files.len(), bytes.saturating_mul(16), |i| {
            let bytes = files[i].as_ref().ok()?;
            Some(codec::decode_premultiplied(bytes).map_err(|_| invalid(format!("Could not decode {}.", names[i]))))
        });
        for ((name, file), image) in names.into_iter().zip(files).zip(images) {
            let image = file.and_then(|_| image.expect("a file that was read is decoded"));
            self.decoded.insert(name, image);
        }
        self.decoded.remove(name).expect("the image asked for is one of them")
    }

    /// The bytes of a file in the archive.
    fn file(&mut self, name: &str) -> Result<Vec<u8>, ProjectError> {
        let entry = self.zip.by_name(name).map_err(|_| invalid(format!("The project file is missing {name}.")))?;
        let size = entry.size();
        read_entry(entry, size, name)
    }

    /// `ReadMask`: a grey PNG back to a mask by luminance (`ImageOps.ToMask(gray, false)`).
    fn mask(&mut self, name: &str) -> Result<Mask, ProjectError> {
        let mask = Mask::from_pixmap(&self.png(name)?, false);
        let (w, h) = self.size;
        // One of another size (a damaged file) would be read past its end.
        Ok(if (mask.width(), mask.height()) == (w, h) { mask } else { crate::imaging::mask_ops::reframe(&mask, w, h, 0, 0, 0) })
    }

    /// `FromDto`: a layer and its children; the common properties are always restored, so a group keeps its
    /// stored blend mode.
    fn layer(&mut self, d: &Json) -> Result<Layer, ProjectError> {
        if d.as_object().is_none() {
            return Err(invalid("A layer is not an object."));
        }
        let name = text_value(d, "Name")?.unwrap_or_default();
        // `Kind` as a number C# has no member for still reads there, and its switch makes a pixel layer.
        let kind = match d.get("Kind") {
            Some(Json::Num(n)) if n.parse::<i32>().is_ok() => n.parse::<usize>().ok().and_then(|i| LayerKind::ALL.get(i).copied()).unwrap_or(LayerKind::Raster),
            _ => enum_value(d, "Kind", &LayerKind::ALL[..], LayerKind::id)?.unwrap_or(LayerKind::Raster),
        };
        let mut layer = match kind {
            LayerKind::Text => {
                let font_size = length(d, "FontSize", 0.0)?;
                let leading = length(d, "Leading", 0.0)?;
                let text = TextContent {
                    text: text_value(d, "Text")?.unwrap_or_default(),
                    font_family: text_value(d, "FontFamily")?.unwrap_or_else(|| "Segoe UI".into()),
                    bold: boolean(d, "Bold", false)?,
                    italic: boolean(d, "Italic", false)?,
                    faux_bold: boolean(d, "FauxBold", false)?,
                    faux_italic: boolean(d, "FauxItalic", false)?,
                    underline: boolean(d, "Underline", false)?,
                    strikethrough: boolean(d, "Strikethrough", false)?,
                    all_caps: boolean(d, "AllCaps", false)?,
                    font_size: if font_size > 0.0 { font_size } else { 12.0 },
                    color: color_value(d, "Color")?.unwrap_or(Color::BLACK),
                    alignment: enum_value(d, "Alignment", &TextAlignment::ALL[..], TextAlignment::id)?.unwrap_or(TextAlignment::Left),
                    vertical: boolean(d, "Vertical", false)?,
                    position: point_value(d, "Position")?.unwrap_or_default(),
                    box_size: size_value(d, "BoxSize")?.unwrap_or(Size::new(0.0, 0.0)),
                    tracking: length(d, "Tracking", 0.0)?,
                    leading: if leading > 0.0 { leading } else { 1.2 },
                    anti_alias: enum_value(d, "AntiAlias", &TextAntiAlias::ALL[..], TextAntiAlias::id)?.unwrap_or(TextAntiAlias::None),
                    transform: matrix_value(d, "Transform")?.unwrap_or(Matrix::IDENTITY),
                };
                Layer::text(name, text)
            }
            LayerKind::Shape => {
                let path = d.value("Path").map(path_value).transpose()?.unwrap_or_default();
                let mut shape = ShapeContent::new(path);
                shape.fill_color = color_value(d, "FillColor")?;
                shape.stroke_color = color_value(d, "StrokeColor")?;
                shape.stroke_width = length(d, "StrokeWidth", 0.0)?;
                shape.stroke_alignment = enum_value(d, "StrokeAlignment", &StrokePosition::ALL[..], StrokePosition::id)?.unwrap_or(StrokePosition::Outside);
                shape.dashed = boolean(d, "Dashed", false)?;
                Layer::shape(name, shape)
            }
            LayerKind::Group => {
                let mut group = Layer::group(name);
                let mut children = Vec::new();
                for child in nullable_objects(d, "Children")? {
                    children.push(self.layer(child)?);
                }
                if let LayerContent::Group(g) = &mut group.content {
                    g.expanded = boolean(d, "Expanded", false)?;
                    g.artboard_bounds = rect_i_value(d, "Artboard")?;
                    g.artboard_background = color_value(d, "ArtboardBackground")?.unwrap_or(Color::WHITE);
                    g.children = children;
                }
                group
            }
            LayerKind::Adjustment => {
                let settings = d.value("Adjustment").map(adjustment_value).transpose()?.unwrap_or_else(|| AdjustmentSettings::new(AdjustmentKind::BrightnessContrast));
                Layer::adjustment(name, settings)
            }
            LayerKind::Fill => {
                let mut fill = FillContent { fill_kind: enum_value(d, "FillKind", &FillKind::ALL[..], FillKind::id)?.unwrap_or(FillKind::SolidColor), ..FillContent::default() };
                fill.color = color_value(d, "Color")?.unwrap_or(Color::rgb(0x80, 0x80, 0x80));
                if let Some(g) = d.value("Gradient") {
                    fill.gradient = gradient_value(g)?;
                }
                if let Some(file) = text_value(d, "Pattern")? {
                    let pattern_name = text_value(d, "PatternName")?.unwrap_or_else(|| sharex_l10n::tr(s::EditorCommands_Pattern).to_string());
                    fill.pattern = Some(PatternDefinition { name: pattern_name, tile: Arc::new(self.png(&file)?) });
                }
                fill.pattern_scale = length(d, "PatternScale", 1.0)?;
                Layer::fill(name, fill)
            }
            LayerKind::SmartObject => {
                let file = text_value(d, "Source")?.ok_or_else(|| invalid("Smart object source is missing."))?;
                let mut smart = SmartObjectContent::new(Surface::from_pixmap(self.png(&file)?));
                smart.transform = matrix_value(d, "Transform")?.unwrap_or(Matrix::IDENTITY);
                for f in nullable_objects(d, "SmartFilters")? {
                    // Each recipe is rebuilt through the filters (`SmartFilterFactory.Restore`); one whose filter no
                    // longer exists is left out, as in C#.
                    let recipe = f.value("Recipe").map(recipe_value).transpose()?;
                    let name = text_value(f, "Name")?.unwrap_or_default();
                    let key = text_value(f, "Key")?.unwrap_or_default();
                    let enabled = boolean(f, "Enabled", true)?;
                    smart.filters.extend(crate::imaging::smart_filters::restore(&name, &key, enabled, recipe.as_ref()));
                }
                Layer::smart_object(name, smart)
            }
            LayerKind::Frame => {
                let mut frame = FrameContent::new(rect_value(d, "Frame")?.unwrap_or(Rect::EMPTY), boolean(d, "Ellipse", false)?);
                frame.content_rect = rect_value(d, "ContentRect")?.unwrap_or(Rect::EMPTY);
                frame.content = match text_value(d, "Content")? {
                    Some(file) => Some(Surface::from_pixmap(self.png(&file)?)),
                    None => None,
                };
                frame.stroke_color = color_value(d, "StrokeColor")?.unwrap_or(Color::TRANSPARENT);
                frame.stroke_width = length(d, "StrokeWidth", 0.0)?;
                Layer::frame(name, frame)
            }
            LayerKind::Raster => {
                let file = text_value(d, "Pixels")?.ok_or_else(|| invalid("Layer pixels are missing."))?;
                let pixels = self.png(&file)?;
                Layer::raster(name, Surface::from_pixmap(pixels), PointI::new(coordinate(d, "OffsetX")?, coordinate(d, "OffsetY")?))
            }
        };
        layer.visible = boolean(d, "Visible", true)?;
        layer.opacity = num(d, "Opacity", 1.0)?;
        layer.fill_opacity = num(d, "FillOpacity", 1.0)?;
        layer.blend_mode = enum_value(d, "BlendMode", &LayerBlendMode::ALL[..], LayerBlendMode::id)?.unwrap_or(LayerBlendMode::Normal);
        layer.is_clipped = boolean(d, "Clipped", false)?;
        layer.lock_transparency = boolean(d, "LockTransparency", false)?;
        layer.lock_pixels = boolean(d, "LockPixels", false)?;
        layer.lock_position = boolean(d, "LockPosition", false)?;
        layer.lock_all = boolean(d, "LockAll", false)?;
        layer.link_id = int(d, "LinkId", 0)?;
        layer.is_background = boolean(d, "Background", false)?;
        layer.mask_enabled = boolean(d, "MaskEnabled", true)?;
        layer.style = d.value("Style").map(style_value).transpose()?;
        layer.label_color = color_value(d, "LabelColor")?;
        if let Some(file) = text_value(d, "Mask")? {
            layer.mask = Some(self.mask(&file)?);
        }
        Ok(layer)
    }
}

/// Fails unless the value is an object, as `System.Text.Json` does for a class.
fn object(v: &Json, what: &str) -> Result<(), ProjectError> {
    v.as_object().map(|_| ()).ok_or_else(|| invalid(format!("{what} is not an object")))
}

/// The objects of an array member, empty when missing.
fn objects<'a>(o: &'a Json, key: &str) -> Result<&'a [Json], ProjectError> {
    let items = list(o, key)?;
    for item in items {
        object(item, key)?;
    }
    Ok(items)
}

/// An array member, empty when missing. Null fails: C# sets the list to null and the load then fails on it.
fn list<'a>(o: &'a Json, key: &str) -> Result<&'a [Json], ProjectError> {
    match o.get(key) {
        None => Ok(&[]),
        Some(Json::Null) => Err(invalid(format!("{key} is null"))),
        Some(v) => v.as_array().ok_or_else(|| invalid(format!("{key} is not a list"))),
    }
}

/// The objects of an array member C# declares nullable (`Children`, `SmartFilters`): null reads as none.
fn nullable_objects<'a>(o: &'a Json, key: &str) -> Result<&'a [Json], ProjectError> {
    if o.get(key) == Some(&Json::Null) {
        return Ok(&[]);
    }
    objects(o, key)
}

/// A colour member C# declares as a plain `SKColor`: the default when missing, and black for null, which the
/// converter cannot parse (`ColorMath.TryParseHex`).
fn color_member(o: &Json, key: &str, default: Color) -> Result<Color, ProjectError> {
    match o.get(key) {
        None => Ok(default),
        Some(Json::Null) => Ok(Color::BLACK),
        Some(Json::Str(s)) => Ok(parse_color(s)),
        Some(_) => Err(invalid(format!("{key} is not a colour"))),
    }
}

fn int(o: &Json, key: &str, default: i32) -> Result<i32, ProjectError> {
    match o.get(key) {
        None => Ok(default),
        Some(v) => v.as_i32().ok_or_else(|| invalid(format!("{key} is not a whole number"))),
    }
}

fn num(o: &Json, key: &str, default: f32) -> Result<f32, ProjectError> {
    match o.get(key) {
        None => Ok(default),
        Some(v) => v.as_f32().ok_or_else(|| invalid(format!("{key} is not a number"))),
    }
}

fn boolean(o: &Json, key: &str, default: bool) -> Result<bool, ProjectError> {
    match o.get(key) {
        None => Ok(default),
        Some(v) => v.as_bool().ok_or_else(|| invalid(format!("{key} is not true or false"))),
    }
}

/// The farthest a stored coordinate may be from the origin. No document reaches it, and the sums made of coordinates
/// this far out stay inside an `i32`.
const MAX_COORDINATE: i32 = 1 << 26;

/// A pixel coordinate, held to [`MAX_COORDINATE`].
fn coordinate(o: &Json, key: &str) -> Result<i32, ProjectError> {
    Ok(int(o, key, 0)?.clamp(-MAX_COORDINATE, MAX_COORDINATE))
}

/// A coordinate that is drawn with, held to [`MAX_COORDINATE`].
fn held(v: f32) -> f32 {
    v.clamp(-MAX_COORDINATE as f32, MAX_COORDINATE as f32)
}

/// A number that is a length or a position, held to [`MAX_COORDINATE`].
fn length(o: &Json, key: &str, default: f32) -> Result<f32, ProjectError> {
    Ok(held(num(o, key, default)?))
}

/// The largest layer style size or distance that is read. The Layer style dialog stops at 300; a document-sized pixmap
/// is grown by three times this, so a damaged value would ask for more memory than there is and abort the app.
const MAX_STYLE_REACH: f32 = 1000.0;

/// A layer style's size or distance, held to [`MAX_STYLE_REACH`].
fn style_reach(o: &Json, key: &str, default: f32) -> Result<f32, ProjectError> {
    Ok(num(o, key, default)?.clamp(-MAX_STYLE_REACH, MAX_STYLE_REACH))
}

/// A string member; null and missing are `None`, as for a C# string property.
fn text_value(o: &Json, key: &str) -> Result<Option<String>, ProjectError> {
    match o.value(key) {
        None => Ok(None),
        Some(v) => v.as_str().map(|s| Some(s.to_string())).ok_or_else(|| invalid(format!("{key} is not text"))),
    }
}

/// An enum by name, as `JsonStringEnumConverter` reads it (names in any case, or the member's number).
fn enum_value<T: Copy>(o: &Json, key: &str, all: &[T], id: fn(T) -> &'static str) -> Result<Option<T>, ProjectError> {
    match o.get(key) {
        None => Ok(None),
        Some(Json::Null) => Err(invalid(format!("{key} is null"))),
        // `JsonStringEnumConverter` also reads a number written as text and ignores surrounding spaces. It takes any
        // number, member or not; a number with no member cannot be held here, so it fails (C# would carry the
        // undefined value on).
        Some(Json::Str(s)) => {
            let s = s.trim();
            match s.parse::<i32>() {
                Ok(i) => all.get(i as usize).copied().map(Some).ok_or_else(|| invalid(format!("{key} has an unknown value"))),
                Err(_) => all.iter().copied().find(|&v| id(v).eq_ignore_ascii_case(s)).map(Some).ok_or_else(|| invalid(format!("{key} has an unknown value"))),
            }
        }
        Some(v) => v.as_i32().and_then(|i| all.get(i as usize).copied()).map(Some).ok_or_else(|| invalid(format!("{key} has an unknown value"))),
    }
}

/// `ColorConverter.Read`: a hex colour, black when it does not parse (`ColorMath.TryParseHex`).
fn parse_color(text: &str) -> Color {
    Color::parse_hex(text).unwrap_or(Color::BLACK)
}

fn color_value(o: &Json, key: &str) -> Result<Option<Color>, ProjectError> {
    match o.value(key) {
        None => Ok(None),
        Some(Json::Str(s)) => Ok(Some(parse_color(s))),
        Some(_) => Err(invalid(format!("{key} is not a colour"))),
    }
}

/// `FloatArrayConverter`: the floats of an array member, held to [`MAX_COORDINATE`].
fn floats_value(o: &Json, key: &str) -> Result<Option<Vec<f32>>, ProjectError> {
    match o.value(key) {
        None => Ok(None),
        Some(v) => float_list(v).map(Some).ok_or_else(|| invalid(format!("{key} is not a list of numbers"))),
    }
}

fn float_list(v: &Json) -> Option<Vec<f32>> {
    v.as_array()?.iter().map(|n| n.as_f32().map(held)).collect()
}

fn point_value(o: &Json, key: &str) -> Result<Option<Point>, ProjectError> {
    Ok(floats_value(o, key)?.map(|v| if v.len() >= 2 { Point::new(v[0], v[1]) } else { Point::default() }))
}

fn size_value(o: &Json, key: &str) -> Result<Option<Size>, ProjectError> {
    Ok(floats_value(o, key)?.map(|v| if v.len() >= 2 { Size::new(v[0], v[1]) } else { Size::new(0.0, 0.0) }))
}

fn rect_value(o: &Json, key: &str) -> Result<Option<Rect>, ProjectError> {
    Ok(floats_value(o, key)?.map(|v| if v.len() >= 4 { Rect::new(v[0], v[1], v[2], v[3]) } else { Rect::EMPTY }))
}

/// `RectIConverter.Read`: the floats truncated.
fn rect_i_value(o: &Json, key: &str) -> Result<Option<RectI>, ProjectError> {
    Ok(floats_value(o, key)?.map(|v| if v.len() >= 4 { RectI::new(v[0] as i32, v[1] as i32, v[2] as i32, v[3] as i32) } else { RectI::EMPTY }))

}

fn matrix_value(o: &Json, key: &str) -> Result<Option<Matrix>, ProjectError> {
    Ok(floats_value(o, key)?.map(|v| if v.len() >= 9 { Matrix::new([v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7], v[8]]) } else { Matrix::IDENTITY }))
}

/// `PathDto.ToPath`: anchors with fewer than seven numbers are skipped.
fn path_value(p: &Json) -> Result<VectorPath, ProjectError> {
    object(p, "A path")?;
    let fill_type = enum_value(p, "FillType", &FillType::ALL[..], FillType::id)?.unwrap_or(FillType::Winding);
    let mut sub_paths = Vec::new();
    for sp in list(p, "SubPaths")? {
        object(sp, "A sub-path")?;
        let mut anchors = Vec::new();
        for a in list(sp, "Anchors")? {
            let v = float_list(a).ok_or_else(|| invalid("An anchor is not a list of numbers"))?;
            if v.len() >= 7 {
                anchors.push(PathAnchor::new(Point::new(v[0], v[1]), Point::new(v[2], v[3]), Point::new(v[4], v[5]), v[6] > 0.0));
            }
        }
        sub_paths.push(SubPath::new(anchors, boolean(sp, "Closed", false)?));
    }
    Ok(VectorPath { sub_paths, fill_type })
}

fn style_value(o: &Json) -> Result<LayerStyle, ProjectError> {
    object(o, "Style")?;
    let d = LayerStyle::default();
    let c = |key: &str, dflt: Color| color_member(o, key, dflt);
    Ok(LayerStyle {
        drop_shadow: boolean(o, "DropShadow", d.drop_shadow)?,
        shadow_color: c("ShadowColor", d.shadow_color)?,
        shadow_opacity: num(o, "ShadowOpacity", d.shadow_opacity)?,
        shadow_angle: num(o, "ShadowAngle", d.shadow_angle)?,
        shadow_distance: style_reach(o, "ShadowDistance", d.shadow_distance)?,
        shadow_size: style_reach(o, "ShadowSize", d.shadow_size)?,
        stroke: boolean(o, "Stroke", d.stroke)?,
        stroke_color: c("StrokeColor", d.stroke_color)?,
        stroke_size: style_reach(o, "StrokeSize", d.stroke_size)?,
        stroke_opacity: num(o, "StrokeOpacity", d.stroke_opacity)?,
        stroke_position: enum_value(o, "StrokePosition", &StrokePosition::ALL[..], StrokePosition::id)?.unwrap_or(d.stroke_position),
        outer_glow: boolean(o, "OuterGlow", d.outer_glow)?,
        glow_color: c("GlowColor", d.glow_color)?,
        glow_opacity: num(o, "GlowOpacity", d.glow_opacity)?,
        glow_size: style_reach(o, "GlowSize", d.glow_size)?,
        color_overlay: boolean(o, "ColorOverlay", d.color_overlay)?,
        overlay_color: c("OverlayColor", d.overlay_color)?,
        overlay_opacity: num(o, "OverlayOpacity", d.overlay_opacity)?,
        inner_shadow: boolean(o, "InnerShadow", d.inner_shadow)?,
        inner_shadow_color: c("InnerShadowColor", d.inner_shadow_color)?,
        inner_shadow_opacity: num(o, "InnerShadowOpacity", d.inner_shadow_opacity)?,
        inner_shadow_distance: style_reach(o, "InnerShadowDistance", d.inner_shadow_distance)?,
        inner_shadow_size: style_reach(o, "InnerShadowSize", d.inner_shadow_size)?,

    })
}

/// A `GradientDefinition`; its members default as the C# class does (`DisplayName` and `IsDynamic` are computed).
fn gradient_value(o: &Json) -> Result<GradientDefinition, ProjectError> {
    object(o, "Gradient")?;
    let mut stops = Vec::new();
    for st in list(o, "Stops")? {
        object(st, "A gradient stop")?;
        // The record's constructor gets `default(SKColor)`, transparent black, for a missing colour.
        stops.push(GradientStop { position: num(st, "Position", 0.0)?, color: color_member(st, "Color", Color::rgba(0, 0, 0, 0))? });
    }
    Ok(GradientDefinition {
        name: text_value(o, "Name")?.unwrap_or_else(|| sharex_l10n::tr(s::GradientEditorDialog_Custom).to_string()),
        stops,
        gradient_type: enum_value(o, "Type", &GradientType::ALL[..], GradientType::id)?.unwrap_or(GradientType::Linear),
        angle: num(o, "Angle", 90.0)?,
        reverse: boolean(o, "Reverse", false)?,
        dither: boolean(o, "Dither", true)?,
    })
}

/// Ordered `Dictionary<string, float>` members.
fn values_value(v: &Json, key: &str) -> Result<Vec<(String, f32)>, ProjectError> {
    let members = v.as_object().ok_or_else(|| invalid(format!("{key} is not an object")))?;
    let mut out: Vec<(String, f32)> = Vec::with_capacity(members.len());
    for (k, n) in members {
        let f = n.as_f32().ok_or_else(|| invalid(format!("{key}.{k} is not a number")))?;
        // A key written twice keeps its first place and its last value, as a `Dictionary` reads it.
        match out.iter_mut().find(|(e, _)| e == k) {
            Some(entry) => entry.1 = f,
            None => out.push((k.clone(), f)),
        }
    }
    Ok(out)
}

/// `AdjustmentSettings`: built for its kind (`new AdjustmentSettings(kind)`), then the stored members over it.
fn adjustment_value(o: &Json) -> Result<AdjustmentSettings, ProjectError> {
    object(o, "Adjustment")?;
    let kind = enum_value(o, "Kind", AdjustmentKind::ALL, AdjustmentKind::id)?.unwrap_or(AdjustmentKind::BrightnessContrast);
    let mut a = AdjustmentSettings::new(kind);
    if o.get("Values") == Some(&Json::Null) || o.get("Curves") == Some(&Json::Null) {
        return Err(invalid("Values or Curves is null"));
    }
    if let Some(v) = o.value("Values") {
        a.values = values_value(v, "Values")?;
    }
    if let Some(curves) = o.value("Curves") {
        let items = curves.as_array().ok_or_else(|| invalid("Curves is not a list"))?;
        let mut out: [Option<Vec<Point>>; 4] = Default::default();
        // `List<SKPoint>[]` takes the stored array as it is; this model has four slots.
        for (slot, item) in out.iter_mut().zip(items) {
            *slot = match item {
                Json::Null => None,
                v => Some(
                    v.as_array()
                        .ok_or_else(|| invalid("A curve is not a list"))?
                        .iter()
                        .map(|p| float_list(p).map(|f| if f.len() >= 2 { Point::new(f[0], f[1]) } else { Point::default() }))
                        .collect::<Option<Vec<_>>>()
                        .ok_or_else(|| invalid("A curve point is not a list of numbers"))?,
                ),
            };
        }
        a.curves = out;
    }
    a.color = color_member(o, "Color", a.color)?;
    a.gradient = o.value("Gradient").map(gradient_value).transpose()?;
    a.lut = match o.value("Lut") {
        None => None,
        Some(l) => {
            object(l, "Lut")?;
            let d = ColorLut::default();
            let data = match text_value(l, "Data")? {
                Some(b64) => json::base64_decode(&b64).ok_or_else(|| invalid("Lut.Data is not base64"))?.into(),
                None => d.data.clone(),
            };
            let three = |key: &str, dflt: [f32; 3]| -> Result<[f32; 3], ProjectError> {
                Ok(match floats_value(l, key)? {
                    Some(v) if v.len() == 3 => [v[0], v[1], v[2]],
                    Some(_) => return Err(invalid(format!("Lut.{key} needs three numbers"))),
                    None => dflt,
                })
            };
            Some(ColorLut {
                name: text_value(l, "Name")?.unwrap_or_default(),
                size: int(l, "Size", 0)?,
                data,
                domain_min: three("DomainMin", d.domain_min)?,
                domain_max: three("DomainMax", d.domain_max)?,
            })
        }
    };
    let colors = |key: &str| -> Result<Option<Vec<Color>>, ProjectError> {
        match o.get(key) {
            None => Ok(None),
            Some(Json::Null) => Err(invalid(format!("{key} is null"))),
            Some(v) => v
                .as_array()
                .ok_or_else(|| invalid(format!("{key} is not a list")))?
                .iter()
                .map(|c| match c {
                    // A null in a `List<SKColor>` goes through the converter too, and reads as black.
                    Json::Null => Ok(Color::BLACK),
                    c => c.as_str().map(parse_color).ok_or_else(|| invalid(format!("{key} holds something not a colour"))),
                })
                .collect::<Result<Vec<_>, _>>()
                .map(Some),
        }
    };
    if let Some(c) = colors("SampleColors")? {
        a.sample_colors = c;
    }
    if let Some(c) = colors("ExcludedColors")? {
        a.excluded_colors = c;
    }
    Ok(a)
}

fn recipe_value(o: &Json) -> Result<SmartFilterRecipe, ProjectError> {
    object(o, "Recipe")?;
    let d = SmartFilterRecipe::default();
    Ok(SmartFilterRecipe {
        kind: text_value(o, "Kind")?.unwrap_or_default(),
        id: text_value(o, "Id")?.unwrap_or_default(),
        values: o.value("Values").map(|v| values_value(v, "Values")).transpose()?,
        seed: int(o, "Seed", 0)?,
        foreground: color_member(o, "Foreground", d.foreground)?,
        background: color_member(o, "Background", d.background)?,
        adjustment: o.value("Adjustment").map(adjustment_value).transpose()?,
        library: match o.value("Library") {
            None => None,
            Some(v) => Some(
                v.as_object()
                    .ok_or_else(|| invalid("Library is not an object"))?
                    .iter()
                    .try_fold(Vec::<(String, String)>::new(), |mut out, (k, s)| {
                        let s = s.as_str().ok_or_else(|| invalid("A library value is not text"))?.to_string();
                        match out.iter_mut().find(|(e, _)| e == k) {
                            Some(entry) => entry.1 = s,
                            None => out.push((k.clone(), s)),
                        }
                        Ok::<_, ProjectError>(out)
                    })?,
            ),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_parse_like_try_parse_hex() {
        assert_eq!(parse_color("#11223344"), Color::rgba(0x11, 0x22, 0x33, 0x44));
        assert_eq!(parse_color("abc"), Color::rgb(0xAA, 0xBB, 0xCC));
        assert_eq!(parse_color("#12345"), Color::BLACK);
        assert_eq!(parse_color("zzzzzz"), Color::BLACK);
    }

    #[test]
    fn a_soft_mask_reads_back_as_it_was() {
        let mask = Mask::from_data(16, 16, (0..=255).collect());
        let mut doc = PhotoDocument::new(16, 16);
        doc.set_selection_live(Some(mask.clone()));
        let layer = doc.active_layer.unwrap();
        doc.find_layer_mut(layer).unwrap().mask = Some(mask.clone());
        let mut buf = std::io::Cursor::new(Vec::new());
        write_to(&doc, &mut buf).unwrap();
        let read = read_from(buf).unwrap();
        assert_eq!(read.selection().unwrap().data(), mask.data());
        assert_eq!(read.active().unwrap().mask.as_ref().unwrap().data(), mask.data());
    }

    /// More images than are encoded and decoded at once, of layers, masks, a selection and channels.
    #[test]
    fn many_images_read_back_where_they_were() {
        let picture = |i: u8| {
            let mut pixmap = Pixmap::new(300, 200).unwrap();
            pixmap.fill(tiny_skia::Color::from_rgba8(i * 10, 255 - i * 10, 7, 255));
            pixmap
        };
        let mask = |i: u8| Mask::from_data(300, 200, vec![i; 300 * 200]);
        let mut doc = PhotoDocument::new(300, 200);
        for i in 0..20u8 {
            let mut layer = Layer::raster(i.to_string(), Surface::from_pixmap(picture(i)), PointI::new(0, 0));
            layer.mask = (i % 3 == 0).then(|| mask(i + 100));
            doc.add_layer(layer, None);
        }
        doc.set_selection_live(Some(mask(50)));
        doc.channels.push(AlphaChannel { name: "channel".into(), mask: mask(60), visible: false });
        let mut buf = std::io::Cursor::new(Vec::new());
        write_to(&doc, &mut buf).unwrap();
        let read = read_from(&mut buf).unwrap();
        for i in 0..20u8 {
            let layer = read.all_layers().into_iter().find(|l| l.name == i.to_string()).unwrap();
            assert_eq!(layer.as_raster().unwrap().surface.pixmap().data(), picture(i).data(), "layer {i}");
            assert_eq!(layer.mask.as_ref().map(|m| m.data().to_vec()), (i % 3 == 0).then(|| mask(i + 100).data().to_vec()), "mask {i}");
        }
        assert_eq!(read.selection().unwrap().data(), mask(50).data());
        assert_eq!(read.channels[0].mask.data(), mask(60).data());
    }

    /// Several layers may name the same file, and one the archive lacks is an error that says which.
    #[test]
    fn a_shared_image_opens_for_every_layer_and_a_missing_one_is_named() {
        let layer = |file: &str| format!("{{\"Kind\": \"Raster\", \"Name\": \"layers/a.png\", \"Pixels\": \"{file}\"}}");
        let open = |files: &[&str]| {
            let json = format!("{{\"Version\": 1, \"Width\": 4, \"Height\": 4, \"Layers\": [{}]}}", files.iter().map(|f| layer(f)).collect::<Vec<_>>().join(", "));
            let mut zip = zip::ZipWriter::new_append(archive(&json)).unwrap();
            zip.start_file("layers/a.png", SimpleFileOptions::default()).unwrap();
            zip.write_all(&codec::encode_png(&Pixmap::new(4, 4).unwrap()).unwrap()).unwrap();
            zip.start_file("layers/bad.png", SimpleFileOptions::default()).unwrap();
            zip.write_all(b"bad").unwrap();
            read_from(zip.finish().unwrap())
        };
        assert_eq!(open(&["layers/a.png"; 12]).unwrap().all_layers().len(), 12);
        for bad in ["layers/bad.png", "layers/none.png"] {
            assert!(matches!(open(&["layers/a.png", bad]), Err(ProjectError::Invalid(m)) if m.contains(bad)), "{bad}");
        }
    }

    fn archive(json: &str) -> std::io::Cursor<Vec<u8>> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            zip.start_file("document.json", SimpleFileOptions::default()).unwrap();
            zip.write_all(json.as_bytes()).unwrap();
            zip.finish().unwrap();
        }
        buf.set_position(0);
        buf
    }

    #[test]
    fn what_system_text_json_refuses_does_not_open() {
        let layer = |extra: &str| format!("{{\"Version\": 1, \"Width\": 4, \"Height\": 4, \"Layers\": [{{\"Kind\": \"Shape\", \"Name\": \"S\"{extra}}}]}}");
        assert!(read_from(archive(&layer(""))).is_ok());
        for bad in [", \"Style\": 5", ", \"BlendMode\": null", ", \"Path\": []", ", \"Opacity\": \"1\"", ", \"LinkId\": 1.5"] {
            assert!(matches!(read_from(archive(&layer(bad))), Err(ProjectError::Invalid(_))), "{bad}");
        }
        // A kind C# has no member for reads there and becomes a pixel layer, which then needs its pixels.
        let unknown = "{\"Version\": 1, \"Width\": 4, \"Height\": 4, \"Layers\": [{\"Kind\": 99, \"Name\": \"X\"}]}";
        assert!(matches!(read_from(archive(unknown)), Err(ProjectError::Invalid(m)) if m.contains("pixels")));
    }

    #[test]
    fn what_system_text_json_cannot_write_does_not_save() {
        let mut doc = PhotoDocument::with_options(4, 4, f32::NAN, false, None);
        assert!(matches!(write_to(&doc, std::io::Cursor::new(Vec::new())), Err(ProjectError::Invalid(_))));
        doc.resolution = 72.0;
        let mut layer = Layer::raster("Deep", Surface::new(1, 1), PointI::new(0, 0));
        for _ in 0..40 {
            let mut group = Layer::group("G");
            if let LayerContent::Group(g) = &mut group.content {
                g.children.push(layer);
            }
            layer = group;
        }
        let root = doc.root().id();
        doc.add_to_group(root, layer, None);
        assert!(matches!(write_to(&doc, std::io::Cursor::new(Vec::new())), Err(ProjectError::Invalid(m)) if m.contains("nested")));
    }

    /// A size past what any image decodes to fails to open, instead of aborting on the first document-sized pixmap.
    #[test]
    fn a_project_too_large_to_hold_does_not_open() {
        let huge = "{\"Version\": 1, \"Width\": 2000000000, \"Height\": 1, \"Layers\": []}";
        assert!(matches!(read_from(archive(huge)), Err(ProjectError::Invalid(_))));
        let square = "{\"Version\": 1, \"Width\": 40000, \"Height\": 40000, \"Layers\": []}";
        assert!(matches!(read_from(archive(square)), Err(ProjectError::Invalid(_))));
    }

    /// Numbers no document has (a damaged file) still draw: a style asked for more memory than there is, and a shape
    /// that far out made tiny-skia panic, both of which closed the app.
    #[test]
    fn a_project_with_absurd_numbers_still_draws() {
        let shape = "\"Kind\": \"Shape\", \"FillColor\": \"#FF0000FF\", \"StrokeColor\": \"#00FF00FF\", \"Dashed\": true";
        let path = |far: &str| format!("\"Path\": {{\"SubPaths\": [{{\"Closed\": true, \"Anchors\": [[2,2,2,2,2,2,0],[20,{far},20,3,20,3,0],[12,20,12,20,12,20,0]]}}]}}");
        let text = "\"Kind\": \"Text\", \"Text\": \"Hi\", \"FontFamily\": \"Arial\", \"FontSize\": 12, \"Color\": \"#FF0000FF\"";
        for layer in [
            format!("{shape}, {}, \"StrokeWidth\": 3, \"Style\": {{\"Stroke\": true, \"StrokeSize\": 9999999999999}}", path("3")),
            format!("{shape}, {}, \"StrokeWidth\": 3, \"Style\": {{\"DropShadow\": true, \"ShadowDistance\": 1e30, \"ShadowSize\": 1e30}}", path("3")),
            format!("{shape}, {}, \"StrokeWidth\": 3", path("-21474836483")),
            format!("{shape}, {}, \"StrokeWidth\": 9999999999999, \"StrokeAlignment\": \"Inside\"", path("1e38")),
            format!("{text}, \"Position\": [1e30, 6]"),
            format!("{text}, \"Position\": [5, 6], \"Transform\": [2147483647, 0.1, 3, 0, 2147483647, 4, 0, 0, 1]"),
            format!("{text}, \"Position\": [5, 6], \"Transform\": [1, 0, 0, 0, 1, 0, 0, 0, 1e-30]"),
        ] {
            let json = format!("{{\"Version\": 1, \"Width\": 28, \"Height\": 22, \"Layers\": [{{\"Name\": \"L\", {layer}}}]}}");
            let doc = read_from(archive(&json)).unwrap_or_else(|e| panic!("{layer}: {e}"));
            let flat = crate::compositor::flatten(&doc);
            assert_eq!((flat.width(), flat.height()), (28, 22), "{layer}");
        }
    }

    #[test]
    fn a_newer_project_does_not_open() {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            zip.start_file("document.json", SimpleFileOptions::default()).unwrap();
            zip.write_all(b"{\"Version\": 2, \"Width\": 4, \"Height\": 4}").unwrap();
            zip.finish().unwrap();
        }
        buf.set_position(0);
        assert!(matches!(read_from(buf), Err(ProjectError::NewerVersion)));
    }
}
