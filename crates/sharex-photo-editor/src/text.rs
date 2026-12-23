//! Text layers: point and paragraph text, horizontal and vertical, with a transform around the block
//! (`Core/TextLayer.cs`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use tiny_skia::{LineCap, Path, PathBuilder, Pixmap, Stroke, Transform};

use crate::color::Color;
use crate::font::{DEFAULT_FAMILY, Font, Hinting};
use crate::geometry::{Matrix, Point, Rect, RectI, Size};
use crate::shape::paint;
use crate::surface::{copy_into, new_pixmap};

#[derive(Clone, Debug, PartialEq, Eq)]
struct TextRenderKey {
    text: String,
    font_family: String,
    bold: bool,
    italic: bool,
    faux_bold: bool,
    faux_italic: bool,
    underline: bool,
    strikethrough: bool,
    all_caps: bool,
    font_size: u32,
    color: Color,
    alignment: TextAlignment,
    vertical: bool,
    position_x: u32,
    position_y: u32,
    box_width: u32,
    box_height: u32,
    tracking: u32,
    leading: u32,
    anti_alias: TextAntiAlias,
    transform: [u32; 9],
}

impl TextRenderKey {
    fn from_content(t: &TextContent) -> Self {
        Self {
            text: t.text.clone(),
            font_family: t.font_family.clone(),
            bold: t.bold,
            italic: t.italic,
            faux_bold: t.faux_bold,
            faux_italic: t.faux_italic,
            underline: t.underline,
            strikethrough: t.strikethrough,
            all_caps: t.all_caps,
            font_size: t.font_size.to_bits(),
            color: t.color,
            alignment: t.alignment,
            vertical: t.vertical,
            position_x: t.position.x.to_bits(),
            position_y: t.position.y.to_bits(),
            box_width: t.box_size.width.to_bits(),
            box_height: t.box_size.height.to_bits(),
            tracking: t.tracking.to_bits(),
            leading: t.leading.to_bits(),
            anti_alias: t.anti_alias,
            transform: t.transform.values.map(f32::to_bits),
        }
    }
}

struct CachedText {
    key: TextRenderKey,
    bounds: RectI,
    pixmap: Arc<Pixmap>,
    bytes: usize,
}

#[derive(Default)]
struct TextCacheState {
    entries: Vec<CachedText>,
    total_bytes: usize,
}

impl TextCacheState {
    /// The cached render for `key`, moved to the back as the most recently used; `None` on a miss.
    fn hit(&mut self, key: &TextRenderKey) -> Option<(RectI, Arc<Pixmap>)> {
        let idx = self.entries.iter().position(|e| e.key == *key)?;
        let entry = self.entries.remove(idx);
        let result = (entry.bounds, entry.pixmap.clone());
        self.entries.push(entry);
        Some(result)
    }
}

const MAX_TEXT_CACHE_ENTRIES: usize = 16;
const MAX_TEXT_CACHE_BYTES: usize = 256 * 1024 * 1024;

fn text_cache() -> &'static Mutex<TextCacheState> {
    static CACHE: OnceLock<Mutex<TextCacheState>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

struct CharAdvanceTable {
    ascii: [f32; 128],
    extra: HashMap<char, f32>,
    scale: f32,
}

impl CharAdvanceTable {
    fn new(font: &Font, text: &str) -> Self {
        let measurer = font.measurer();
        let (map, scale) = font
            .with_face(|face| font.resolve_char_raw_advances(face, measurer.as_ref(), text.chars()))
            .unwrap_or_default();
        let mut ascii = [0.0f32; 128];
        let mut extra = HashMap::new();
        for (c, adv) in map {
            if (c as u32) < 128 {
                ascii[c as usize] = adv;
            } else {
                extra.insert(c, adv);
            }
        }
        Self { ascii, extra, scale }
    }

    #[inline]
    fn get(&self, c: char) -> f32 {
        if (c as u32) < 128 {
            self.ascii[c as usize]
        } else {
            self.extra.get(&c).copied().unwrap_or(0.0)
        }
    }
}

/// Paragraph alignment (`TextAlignment`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextAlignment {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

impl TextAlignment {
    /// Every member, in the C# enum's order (its numbers).
    pub const ALL: [TextAlignment; 4] = [TextAlignment::Left, TextAlignment::Center, TextAlignment::Right, TextAlignment::Justify];

    pub fn id(self) -> &'static str {
        match self {
            TextAlignment::Left => "Left",
            TextAlignment::Center => "Center",
            TextAlignment::Right => "Right",
            TextAlignment::Justify => "Justify",
        }
    }

    pub fn from_id(id: &str) -> Option<TextAlignment> {
        Self::ALL.into_iter().find(|a| a.id() == id)
    }
}

/// Text antialiasing (`TextAntiAlias`); only None draws aliased, Sharp and Crisp hint fully in C#.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextAntiAlias {
    None,
    Sharp,
    Crisp,
    Strong,
    #[default]
    Smooth,
}

impl TextAntiAlias {
    /// Every member, in the C# enum's order (its numbers).
    pub const ALL: [TextAntiAlias; 5] = [TextAntiAlias::None, TextAntiAlias::Sharp, TextAntiAlias::Crisp, TextAntiAlias::Strong, TextAntiAlias::Smooth];

    pub fn id(self) -> &'static str {
        match self {
            TextAntiAlias::None => "None",
            TextAntiAlias::Sharp => "Sharp",
            TextAntiAlias::Crisp => "Crisp",
            TextAntiAlias::Strong => "Strong",
            TextAntiAlias::Smooth => "Smooth",
        }
    }

    pub fn from_id(id: &str) -> Option<TextAntiAlias> {
        Self::ALL.into_iter().find(|a| a.id() == id)
    }
}

/// One laid-out line, or one character of vertical text: its text, baseline origin and width.
#[derive(Clone, Debug, PartialEq)]
pub struct TextRun {
    pub text: String,
    pub origin: Point,
    pub width: f32,
}

/// The text a character at a time as C#'s `foreach (char c in text)` goes: one item per UTF-16 unit. Each half of a
/// surrogate pair is a lone surrogate, which Skia's UTF-16 decoding measures as nothing and does not draw, so it is an
/// empty string here.
fn utf16_units(text: &str) -> impl Iterator<Item = String> + '_ {
    text.chars().flat_map(|c| if c.len_utf16() == 2 { vec![String::new(), String::new()] } else { vec![c.to_string()] })
}

/// A text layer's content (`TextLayer`).
#[derive(Clone, Debug, PartialEq)]
pub struct TextContent {
    pub text: String,
    pub font_family: String,
    pub bold: bool,
    pub italic: bool,
    pub faux_bold: bool,
    pub faux_italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub all_caps: bool,
    pub font_size: f32,
    pub color: Color,
    pub alignment: TextAlignment,
    pub vertical: bool,
    /// Top-left of the text block (point text) or of the paragraph box.
    pub position: Point,
    /// Paragraph box size; zero means point text.
    pub box_size: Size,
    /// Character tracking in thousandths of an em.
    pub tracking: f32,
    /// Line spacing as a multiple of the font size.
    pub leading: f32,
    pub anti_alias: TextAntiAlias,
    /// A transform around the text block's center.
    pub transform: Matrix,
}

impl Default for TextContent {
    fn default() -> Self {
        Self {
            text: String::new(),
            font_family: DEFAULT_FAMILY.into(),
            bold: false,
            italic: false,
            faux_bold: false,
            faux_italic: false,
            underline: false,
            strikethrough: false,
            all_caps: false,
            font_size: 48.0,
            color: Color::BLACK,
            alignment: TextAlignment::Left,
            vertical: false,
            position: Point::default(),
            box_size: Size::default(),
            tracking: 0.0,
            leading: 1.2,
            anti_alias: TextAntiAlias::Smooth,
            transform: Matrix::IDENTITY,
        }
    }
}

impl TextContent {
    pub fn is_paragraph(&self) -> bool {
        self.box_size.width > 0.0 && self.box_size.height > 0.0
    }

    /// The font the layer draws with (`CreateFont`).
    pub fn font(&self) -> Font {
        let mut font = Font::new(&self.font_family, self.bold, self.italic, self.font_size);
        font.embolden = self.faux_bold;
        font.skew_x = if self.faux_italic { -0.25 } else { 0.0 };
        font.aliased = self.anti_alias == TextAntiAlias::None;
        font.hinting = if matches!(self.anti_alias, TextAntiAlias::Sharp | TextAntiAlias::Crisp) { Hinting::Full } else { Hinting::Slight };
        font
    }

    /// The text as drawn: upper case with All Caps, a character at a time as .NET's `ToUpperInvariant` maps them.
    fn display_text(&self) -> String {
        if !self.all_caps {
            return self.text.clone();
        }
        self.text
            .chars()
            .map(|c| {
                let mut upper = c.to_uppercase();
                match (upper.next(), upper.next()) {
                    (Some(u), None) => u,
                    _ => c,
                }
            })
            .collect()
    }

    /// Lays the text out as runs in untransformed document coordinates (`Layout`): lines of point text, lines of
    /// paragraph text wrapped at spaces, or one run per character in columns for vertical text.
    pub fn layout(&self, font: &Font) -> Vec<TextRun> {
        let mut runs = Vec::new();
        let line_height = self.font_size * self.leading;
        let ascent = -font.metrics().ascent;
        let text = self.display_text().replace("\r\n", "\n");
        let paragraphs: Vec<&str> = text.split('\n').collect();
        let p = self.position;
        let adv = CharAdvanceTable::new(font, &text);
        let tracking_space = self.tracking_space();
        let measure_raw = |raw: f32, utf16_len: usize| -> f32 {
            if utf16_len == 0 {
                return 0.0;
            }
            let mut width = if adv.scale != 1.0 { raw * adv.scale } else { raw };
            if self.tracking != 0.0 {
                width += tracking_space * (utf16_len as f32 - 1.0);
            }
            width
        };

        if self.vertical {
            let mut column_x = p.x + if self.is_paragraph() { self.box_size.width - line_height } else { 0.0 };
            for paragraph in &paragraphs {
                let mut y = p.y + ascent;
                for s in utf16_units(paragraph) {
                    let raw: f32 = s.chars().map(|c| adv.get(c)).sum();
                    let w = if adv.scale != 1.0 { raw * adv.scale } else { raw };
                    if self.is_paragraph() && y - ascent + line_height > p.y + self.box_size.height && y > p.y + ascent {
                        column_x -= line_height;
                        y = p.y + ascent;
                    }
                    runs.push(TextRun { text: s, origin: Point::new(column_x + (line_height - w) / 2.0, y), width: w });
                    y += self.font_size * (1.0 + self.tracking / 1000.0);
                }
                column_x -= line_height;
            }
            return runs;
        }

        let mut lines: Vec<(String, f32)> = Vec::new();
        if !self.is_paragraph() {
            for paragraph in &paragraphs {
                let mut raw = 0.0f32;
                let mut utf16 = 0usize;
                for c in paragraph.chars() {
                    raw += adv.get(c);
                    utf16 += c.len_utf16();
                }
                lines.push((paragraph.to_string(), measure_raw(raw, utf16)));
            }
        } else {
            let space_adv = adv.get(' ');
            for paragraph in &paragraphs {
                let mut current = String::new();
                let mut current_raw = 0.0f32;
                let mut current_utf16 = 0usize;
                let mut current_width = 0.0f32;
                for word in paragraph.split(' ') {
                    let mut word_raw = 0.0f32;
                    let mut word_utf16 = 0usize;
                    if current.is_empty() {
                        for c in word.chars() {
                            word_raw += adv.get(c);
                            word_utf16 += c.len_utf16();
                        }
                        current.push_str(word);
                        current_raw = word_raw;
                        current_utf16 = word_utf16;
                        current_width = measure_raw(current_raw, current_utf16);
                    } else {
                        let mut cand_raw = current_raw + space_adv;
                        let mut cand_utf16 = current_utf16 + 1;
                        for c in word.chars() {
                            let ca = adv.get(c);
                            let cu = c.len_utf16();
                            word_raw += ca;
                            word_utf16 += cu;
                            cand_raw += ca;
                            cand_utf16 += cu;
                        }
                        let cand_width = measure_raw(cand_raw, cand_utf16);
                        if cand_width > self.box_size.width {
                            lines.push((std::mem::replace(&mut current, word.to_string()), current_width));
                            current_raw = word_raw;
                            current_utf16 = word_utf16;
                            current_width = measure_raw(current_raw, current_utf16);
                        } else {
                            current.push(' ');
                            current.push_str(word);
                            current_raw = cand_raw;
                            current_utf16 = cand_utf16;
                            current_width = cand_width;
                        }
                    }
                }
                lines.push((current, current_width));
            }
        }

        let block_width = if self.is_paragraph() { self.box_size.width } else { 0.0 };
        let mut baseline = p.y + ascent;
        for (line, width) in lines {
            let x = match self.alignment {
                TextAlignment::Center if self.is_paragraph() => p.x + (block_width - width) / 2.0,
                TextAlignment::Center => p.x - width / 2.0,
                TextAlignment::Right if self.is_paragraph() => p.x + block_width - width,
                TextAlignment::Right => p.x - width,
                _ => p.x,
            };
            runs.push(TextRun { text: line, origin: Point::new(x, baseline), width });
            baseline += line_height;
        }
        runs
    }

    /// Adds a run's outlines as `GetTextPath` builds them, a character at a time with tracking.
    fn append_run(&self, pb: &mut PathBuilder, font: &Font, text: &str, origin: Point) {
        if self.tracking == 0.0 {
            font.append_text_path_as_path(pb, text, origin);
            return;
        }
        font.for_each_glyph_path(text, origin, font.path_embolden_width(), Some(self.tracking_space()), |path| pb.push_path(&path));
    }

    /// The space tracking adds after each character.
    fn tracking_space(&self) -> f32 {
        self.font_size * self.tracking / 1000.0
    }

    /// The text's outline in document coordinates with the layer transform (`GetTextPath`); with fake bold, each
    /// glyph's stroke-and-fill outline, as Skia's ([`Font::append_text_path_as_path`]). Affine transforms only: a
    /// perspective transform gives `None`.
    pub fn text_path(&self) -> Option<Path> {
        let font = self.font();
        let mut pb = PathBuilder::new();
        for run in self.layout(&font) {
            if !run.text.is_empty() {
                self.append_run(&mut pb, &font, &run.text, run.origin);
            }
        }
        let path = pb.finish()?;
        if self.transform.is_identity() { Some(path) } else { path.transform(self.transform_around_block().to_transform()?) }
    }

    /// The untransformed bounds of the text block (`GetBlockBounds`).
    pub fn block_bounds(&self) -> Rect {
        if self.is_paragraph() {
            return Rect::from_xywh(self.position.x, self.position.y, self.box_size.width, self.box_size.height);
        }
        let font = self.font();
        let runs = self.layout(&font);
        let metrics = font.metrics();
        if runs.is_empty() {
            return Rect::from_xywh(self.position.x, self.position.y, 1.0, self.font_size);
        }
        let left = runs.iter().map(|r| r.origin.x).fold(f32::INFINITY, f32::min);
        let right = runs.iter().map(|r| r.origin.x + r.width.max(1.0)).fold(f32::NEG_INFINITY, f32::max);
        let top = runs.iter().map(|r| r.origin.y).fold(f32::INFINITY, f32::min) + metrics.ascent;
        let bottom = runs.iter().map(|r| r.origin.y).fold(f32::NEG_INFINITY, f32::max) + metrics.descent;
        Rect::new(left, top, right, bottom)
    }

    /// The layer transform applied around the block's center (`GetTransformAroundBlock`).
    pub fn transform_around_block(&self) -> Matrix {
        if self.transform.is_identity() {
            return Matrix::IDENTITY;
        }
        let block = self.block_bounds();
        let (cx, cy) = (block.mid_x(), block.mid_y());
        Matrix::translation(-cx, -cy).post_concat(&self.transform).post_concat(&Matrix::translation(cx, cy))
    }

    /// The block grown by a quarter of the font size, transformed (`GetContentBounds`).
    pub fn content_bounds(&self) -> Rect {
        let mut bounds = self.block_bounds();
        bounds.inflate(self.font_size * 0.25, self.font_size * 0.25);
        if self.transform.is_identity() { bounds } else { self.transform_around_block().map_rect(bounds) }
    }

    /// The document area [`Self::rendered_bitmap`] covers.
    pub(crate) fn bitmap_bounds(&self) -> RectI {
        let bounds = self.content_bounds().ceiling();
        if bounds.width() <= 0 || bounds.height() <= 0 {
            return RectI::from_xywh(self.position.x as i32, self.position.y as i32, 1, 1);
        }
        bounds
    }

    /// Renders the text content into its own tightly bounded bitmap without touching [`text_cache`].
    #[cfg(test)]
    pub(crate) fn render_uncached(&self) -> (RectI, Pixmap) {
        self.render_part(self.bitmap_bounds())
    }

    /// Renders the part of the text content inside `bounds`.
    fn render_part(&self, bounds: RectI) -> (RectI, Pixmap) {
        let mut cache = new_pixmap(bounds.width(), bounds.height());
        let transform = Matrix::concat(&Matrix::translation(-bounds.left as f32, -bounds.top as f32), &self.transform_around_block());
        self.draw_text(&mut cache, &transform);
        (bounds, cache)
    }

    /// The rendered bitmap and the document area it covers: all of the text from the cache ([`Self::rendered_bitmap`]), or
    /// only its part in `area` when a bitmap of all of it would be too large to make or to keep. `None` when none of it
    /// is in `area`.
    pub(crate) fn rendered_in(&self, area: RectI) -> Option<(RectI, Arc<Pixmap>)> {
        let bounds = self.bitmap_bounds();
        if !bounds.intersects_with(area) {
            return None;
        }
        let bytes = (i64::from(bounds.right) - i64::from(bounds.left)) * (i64::from(bounds.bottom) - i64::from(bounds.top)) * 4;
        if bytes <= MAX_TEXT_CACHE_BYTES as i64 {
            return Some(self.rendered_bitmap());
        }
        let (part, pixmap) = self.render_part(RectI::intersection(bounds, area));
        Some((part, Arc::new(pixmap)))
    }

    /// Returns the cached bounds and rendered bitmap, rasterizing and caching on a miss (mirrors C#'s `TextLayer._cache`).
    fn rendered_bitmap(&self) -> (RectI, Arc<Pixmap>) {
        let key = TextRenderKey::from_content(self);
        if let Some(result) = text_cache().lock().unwrap().hit(&key) {
            return result;
        }
        let (bounds, bitmap) = self.render_part(self.bitmap_bounds());
        let bytes = bitmap.data().len();
        let pixmap = Arc::new(bitmap);
        if bytes <= MAX_TEXT_CACHE_BYTES {
            let mut guard = text_cache().lock().unwrap();
            if let Some(result) = guard.hit(&key) {
                return result;
            }
            guard.total_bytes += bytes;
            guard.entries.push(CachedText { key, bounds, pixmap: pixmap.clone(), bytes });
            while guard.entries.len() > MAX_TEXT_CACHE_ENTRIES || (guard.entries.len() > 1 && guard.total_bytes > MAX_TEXT_CACHE_BYTES) {
                let evicted = guard.entries.remove(0);
                guard.total_bytes -= evicted.bytes;
            }
        }
        (bounds, pixmap)
    }

    /// Draws the text in document coordinates moved by (`dx`, `dy`) whole pixels (`RenderContent`). C# draws it into
    /// a cached bitmap the size of the rounded-up content bounds first, so anything outside those bounds is cut off.
    /// A perspective transform (from Perspective Crop) maps the glyph outlines' points, curves split into short lines
    /// first, as Skia subdivides curves it draws through perspective.
    pub fn render(&self, target: &mut Pixmap, dx: i32, dy: i32) {
        let area = RectI::from_xywh(-dx, -dy, target.width() as i32, target.height() as i32);
        let Some((bounds, cache)) = self.rendered_in(area) else { return };
        // The cached bitmap is drawn with Source Over onto transparent content, which is a copy.
        copy_into(target, &cache, bounds.left + dx, bounds.top + dy);
    }

    fn draw_text(&self, target: &mut Pixmap, transform: &Matrix) {
        let font = self.font();
        for run in self.layout(&font) {
            // Each glyph blends on its own, so overlapping characters build up, as in C#.
            let tracking = (self.tracking != 0.0).then(|| self.tracking_space());
            crate::glyphs::draw_run(&mut target.as_mut(), &font, &run.text, run.origin, tracking, self.color, transform);
            if !self.vertical && (self.underline || self.strikethrough) && run.width > 0.0 {
                let thickness = (self.font_size / 15.0).max(1.0);
                let line = Stroke { width: thickness, line_cap: LineCap::Butt, ..Stroke::default() };
                let mut line_paint = paint(self.color);
                line_paint.anti_alias = true;
                let mut draw_line = |y: f32| {
                    let mut pb = PathBuilder::new();
                    pb.move_to(run.origin.x, y);
                    pb.line_to(run.origin.x + run.width, y);
                    if let Some(path) = pb.finish() {
                        stroke_through(target, &path, &line_paint, &line, transform);
                    }
                };
                if self.underline {
                    draw_line(run.origin.y + thickness * 2.0);
                }
                if self.strikethrough {
                    draw_line(run.origin.y - self.font_size * 0.3);
                }
            }
        }
    }

    /// Moves the text (`Translate`).
    pub fn translate(&mut self, dx: f32, dy: f32) {
        self.position = Point::new(self.position.x + dx, self.position.y + dy);
    }
}

/// Fills a path drawn through a matrix: tiny-skia's transform for an affine matrix; with perspective, the path's points
/// mapped (`map_perspective`).
pub(crate) fn fill_through(target: &mut Pixmap, path: &Path, paint: &tiny_skia::Paint, matrix: &Matrix) {
    match matrix.to_transform() {
        Some(t) => target.fill_path(path, paint, tiny_skia::FillRule::Winding, t, None),
        None => {
            if let Some(mapped) = map_perspective(path, matrix) {
                target.fill_path(&mapped, paint, tiny_skia::FillRule::Winding, Transform::identity(), None);
            }
        }
    }
}

/// [`fill_through`] with `path` already centered at `(0, 0)` and positioned at baseline `at`.
pub(crate) fn fill_through_at(target: &mut tiny_skia::PixmapMut<'_>, path: &Path, at: Point, paint: &tiny_skia::Paint, matrix: &Matrix) {
    match matrix.to_transform() {
        Some(t) => target.fill_path(path, paint, tiny_skia::FillRule::Winding, t.pre_translate(at.x, at.y), None),
        None => {
            if let Some(shifted) = path.clone().transform(Transform::from_translate(at.x, at.y))
                && let Some(mapped) = map_perspective(&shifted, matrix)
            {
                target.fill_path(&mapped, paint, tiny_skia::FillRule::Winding, Transform::identity(), None);
            }
        }
    }
}

/// Strokes a path drawn through a matrix; with perspective the stroke's outline is built first and then mapped, as
/// Skia strokes before it transforms.
fn stroke_through(target: &mut Pixmap, path: &Path, paint: &tiny_skia::Paint, stroke: &Stroke, matrix: &Matrix) {
    match matrix.to_transform() {
        Some(t) => target.stroke_path(path, paint, stroke, t, None),
        None => {
            if let Some(outline) = path.stroke(stroke, 1.0) {
                fill_through(target, &outline, paint, matrix);
            }
        }
    }
}

/// A path's points through a perspective matrix: each contour flattened (curves split into short lines), clipped in
/// front of the horizon as `SkPath::transform` clips, then mapped.
fn map_perspective(path: &Path, matrix: &Matrix) -> Option<Path> {
    const PIECES: usize = 8;
    let mut contours: Vec<Vec<Point>> = Vec::new();
    let mut last = tiny_skia::Point::zero();
    for segment in path.segments() {
        match segment {
            tiny_skia::PathSegment::MoveTo(p) => {
                contours.push(vec![Point::new(p.x, p.y)]);
                last = p;
            }
            tiny_skia::PathSegment::LineTo(p) => {
                if let Some(c) = contours.last_mut() {
                    c.push(Point::new(p.x, p.y));
                }
                last = p;
            }
            tiny_skia::PathSegment::QuadTo(c1, p) => {
                if let Some(c) = contours.last_mut() {
                    for i in 1..=PIECES {
                        let t = i as f32 / PIECES as f32;
                        let u = 1.0 - t;
                        c.push(Point::new(
                            u * u * last.x + 2.0 * u * t * c1.x + t * t * p.x,
                            u * u * last.y + 2.0 * u * t * c1.y + t * t * p.y,
                        ));
                    }
                }
                last = p;
            }
            tiny_skia::PathSegment::CubicTo(c1, c2, p) => {
                if let Some(c) = contours.last_mut() {
                    for i in 1..=PIECES {
                        let t = i as f32 / PIECES as f32;
                        let u = 1.0 - t;
                        let (a, b, cc, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                        c.push(Point::new(
                            a * last.x + b * c1.x + cc * c2.x + d * p.x,
                            a * last.y + b * c1.y + cc * c2.y + d * p.y,
                        ));
                    }
                }
                last = p;
            }
            tiny_skia::PathSegment::Close => {}
        }
    }
    let mut pb = PathBuilder::new();
    for contour in contours {
        let visible = matrix.perspective_clip(&contour);
        let mut points = visible.into_iter().map(|p| matrix.map_point(p));
        let Some(first) = points.next() else { continue };
        pb.move_to(first.x, first.y);
        for p in points {
            pb.line_to(p.x, p.y);
        }
        pb.close();
    }
    pb.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor;
    use crate::document::PhotoDocument;
    use crate::layer::Layer;

    fn assert_render_matches_uncached(label: &str, t: &TextContent) {
        let (uncached_bounds, uncached_pm) = t.render_uncached();
        let (cached_bounds, cached_pm) = t.rendered_bitmap();
        assert_eq!(cached_bounds, uncached_bounds, "{label}: bounds");
        assert_eq!(cached_pm.data(), uncached_pm.data(), "{label}: rendered bitmap");
        let (hit_bounds, hit_pm) = t.rendered_bitmap();
        assert_eq!(hit_bounds, cached_bounds, "{label}: cache hit bounds");
        assert!(Arc::ptr_eq(&cached_pm, &hit_pm), "{label}: expected cache hit");

        let mut target_uncached = new_pixmap(400, 360);
        copy_into(&mut target_uncached, &uncached_pm, uncached_bounds.left, uncached_bounds.top);
        let mut doc = PhotoDocument::with_options(400, 360, 72.0, false, None);
        let root = doc.root().id();
        doc.add_to_group(root, Layer::text("Text", t.clone()), None);
        let flattened = compositor::flatten(&doc);
        assert_eq!(flattened.data(), target_uncached.data(), "{label}: compositor direct draw vs uncached");
    }

    #[test]
    fn cached_text_render_hits_and_matches_uncached() {
        let base = TextContent {
            text: "The quick brown fox jumps over the lazy dog.\nSecond line! 12345".into(),
            font_size: 24.0,
            position: Point::new(20.0, 20.0),
            box_size: Size::new(260.0, 200.0),
            ..TextContent::default()
        };
        assert_render_matches_uncached("tracking_0", &base);
        assert_render_matches_uncached("tracking_50", &TextContent { tracking: 50.0, ..base.clone() });
        assert_render_matches_uncached(
            "aligned_styled",
            &TextContent {
                alignment: TextAlignment::Center,
                bold: true,
                italic: true,
                faux_bold: true,
                faux_italic: true,
                underline: true,
                strikethrough: true,
                all_caps: true,
                color: Color::rgba(200, 40, 90, 200),
                ..base.clone()
            },
        );
        assert_render_matches_uncached("vertical", &TextContent { vertical: true, box_size: Size::default(), ..base.clone() });
        assert_render_matches_uncached("rotated", &TextContent { transform: Matrix::rotation_degrees(15.0), ..base.clone() });
        assert_render_matches_uncached(
            "perspective",
            &TextContent { transform: Matrix::new([1.0, 0.08, 0.0, -0.05, 1.0, 0.0, 0.0008, 0.0, 1.0]), ..base.clone() },
        );
        assert_render_matches_uncached(
            "large_glyphs",
            &TextContent { text: "Ag".into(), font_size: 280.0, box_size: Size::default(), ..base },
        );
    }

    #[test]
    fn text_cache_invalidates_on_every_render_field() {
        let base = TextContent {
            text: "Hello Cache Key".into(),
            font_size: 22.0,
            position: Point::new(15.0, 15.0),
            box_size: Size::new(220.0, 120.0),
            ..TextContent::default()
        };
        let (_, base_pm) = base.rendered_bitmap();
        let (_, repeat_pm) = base.rendered_bitmap();
        assert!(Arc::ptr_eq(&base_pm, &repeat_pm));

        let mut variants: Vec<(&str, TextContent)> = vec![
            ("text", TextContent { text: "Hello Cache Key!".into(), ..base.clone() }),
            ("bold", TextContent { bold: true, ..base.clone() }),
            ("italic", TextContent { italic: true, ..base.clone() }),
            ("faux_bold", TextContent { faux_bold: true, ..base.clone() }),
            ("faux_italic", TextContent { faux_italic: true, ..base.clone() }),
            ("underline", TextContent { underline: true, ..base.clone() }),
            ("strikethrough", TextContent { strikethrough: true, ..base.clone() }),
            ("all_caps", TextContent { all_caps: true, ..base.clone() }),
            ("font_size", TextContent { font_size: 26.0, ..base.clone() }),
            ("color", TextContent { color: Color::rgb(12, 90, 210), ..base.clone() }),
            ("alignment", TextContent { alignment: TextAlignment::Right, ..base.clone() }),
            ("vertical", TextContent { vertical: true, ..base.clone() }),
            ("position", TextContent { position: Point::new(16.5, 15.0), ..base.clone() }),
            ("box_size", TextContent { box_size: Size::new(140.0, 120.0), ..base.clone() }),
            ("tracking", TextContent { tracking: 40.0, ..base.clone() }),
            ("leading", TextContent { leading: 1.5, ..base.clone() }),
            ("anti_alias", TextContent { anti_alias: TextAntiAlias::None, ..base.clone() }),
            ("transform", TextContent { transform: Matrix::rotation_degrees(5.0), ..base.clone() }),
        ];
        if let Some(other_family) = crate::font::families().iter().find(|f| f.as_str() != base.font_family).cloned() {
            variants.push(("font_family", TextContent { font_family: other_family, ..base.clone() }));
        }

        for (field, variant) in variants {
            let (bounds, cached) = variant.rendered_bitmap();
            assert!(!Arc::ptr_eq(&base_pm, &cached), "cache did not invalidate when {field} changed");
            let (ubounds, uncached) = variant.render_uncached();
            assert_eq!(bounds, ubounds, "{field}: bounds mismatch");
            assert_eq!(cached.data(), uncached.data(), "{field}: pixel mismatch");
        }
    }
}
