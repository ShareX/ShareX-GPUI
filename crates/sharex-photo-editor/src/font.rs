//! Fonts as the text layer uses Skia's (`SKTypeface.FromFamilyName`, `SKFont`): one typeface, no shaping and no
//! fallback, each character's glyph placed at the previous glyph's advance, metrics from the font's tables.
//!
//! Skia on Windows takes the ascent and descent from DirectWrite, which reads the OS/2 table's Windows ascent and
//! descent; this does the same. Glyph outlines are the font's own, unhinted, as `SKFont.GetTextPath` returns them.
//! Fonts come from the system font database `sharex-render`'s text engine loads (`fontdb`, through `cosmic-text`), so
//! the font files are scanned once for both (#701). Which families there are and which face a family name gives follow C#'s
//! `SKFontManager.Default` where the system's font manager decides it (`crate::sys`): DirectWrite on Windows, and
//! fontconfig on Linux.

use std::collections::{HashMap, VecDeque};
use std::path::Path as FilePath;
use std::sync::{Arc, Mutex, OnceLock};

use cosmic_text::fontdb::{self, Database, Family, Query, Source, Stretch, Style, Weight};
use ttf_parser::{Face, GlyphId, OutlineBuilder, RawFace, Tag};
use tiny_skia::{Path, PathBuilder, Stroke};

use crate::geometry::Point;
use crate::glyphs::{MeasureStrike, PathStrike, insert_bounded};
use crate::sys::{self, GlyphFace, SystemFace};

fn database() -> &'static Database {
    static DB: OnceLock<Database> = OnceLock::new();
    DB.get_or_init(|| {
        // The system fonts `sharex-render`'s text engine already scanned (#701), with the generic families of a new
        // database (cosmic-text picks its own), which the fallback chain in `face_for` was written against.
        let mut db = sharex_render::text::font_database();
        let defaults = Database::new();
        db.set_serif_family(defaults.family_name(&Family::Serif));
        db.set_sans_serif_family(defaults.family_name(&Family::SansSerif));
        db.set_cursive_family(defaults.family_name(&Family::Cursive));
        db.set_fantasy_family(defaults.family_name(&Family::Fantasy));
        db.set_monospace_family(defaults.family_name(&Family::Monospace));
        // Fonts the system font manager uses beyond the font folders the database reads (on Windows, those installed
        // by app packages; on Linux, fontconfig's default faces, which a configuration of its own may take elsewhere).
        let mut loaded: std::collections::HashSet<String> = db.faces().filter_map(|f| source_path(&f.source)).map(sys::path_key).collect();
        for path in sys::font_files() {
            if loaded.insert(sys::path_key(&path)) {
                let _ = db.load_font_file(&path);
            }
        }
        db
    })
}

/// The file a face was loaded from.
fn source_path(source: &Source) -> Option<&FilePath> {
    match source {
        Source::File(path) => Some(path),
        Source::SharedFile(path, _) => Some(path),
        Source::Binary(_) => None,
    }
}

/// The loaded face of a system font manager's face.
fn face_of(system: &SystemFace) -> Option<fontdb::ID> {
    let key = sys::path_key(&system.path);
    database().faces().find(|f| f.index == system.index && source_path(&f.source).is_some_and(|p| sys::path_key(p) == key)).map(|f| f.id)
}

/// A face, the variable font axis values it is drawn at, and the system face Skia draws its glyph masks with.
type Resolved = (fontdb::ID, Vec<([u8; 4], f32)>, Option<GlyphFace>);

/// The face a family gives in a style, as `SKTypeface.FromFamilyName` finds it before any fallback: the system font
/// manager's match where it decides (DirectWrite on Windows: its family names, ignoring case, and
/// `GetFirstMatchingFont`; fontconfig's `FcFontMatch` on Linux, kept when it has the family), the font database's
/// otherwise. `None` when the family isn't there. Remembered per name
/// and style.
fn resolve(family: &str, weight: u16, italic: bool) -> Option<Resolved> {
    static CACHE: OnceLock<Mutex<HashMap<(String, u16, bool), Option<Resolved>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let key = (family.to_string(), weight, italic);
    if let Some(found) = cache.lock().unwrap().get(&key) {
        return found.clone();
    }
    let found = match sys::match_face(family, weight, italic, &|s| face_of(s).is_some()) {
        Some(system) => system.and_then(|s| face_of(&s).map(|id| (id, s.axes, s.glyphs))),
        None => query(family, weight, italic).map(|id| (id, Vec::new(), None)),
    };
    cache.lock().unwrap().insert(key, found.clone());
    found
}

/// The face `Font::new` draws a family with in a style, fallbacks included. Skia's default typeface for a family that
/// isn't there is fontconfig's match for no family on Linux. Without one (Windows, where DirectWrite's fallback gives
/// Segoe UI, macOS, or no fontconfig): Segoe UI, the font database's sans-serif, the usual system families, then any
/// installed face. Remembered per name and style.
fn face_for(family: &str, weight: u16, italic: bool) -> Option<Resolved> {
    static CACHE: OnceLock<Mutex<HashMap<(String, u16, bool), Option<Resolved>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let key = (family.to_string(), weight, italic);
    if let Some(found) = cache.lock().unwrap().get(&key) {
        return found.clone();
    }
    let db = database();
    let found = resolve(family, weight, italic)
        .or_else(|| sys::default_face(weight, italic).and_then(|s| face_of(&s).map(|id| (id, s.axes, s.glyphs))))
        .or_else(|| resolve(DEFAULT_FAMILY, weight, italic))
        .or_else(|| {
            db.query(&Query { families: &[Family::SansSerif], weight: Weight(weight), stretch: Stretch::Normal, style: style(italic) })
                .map(|id| (id, Vec::new(), None))
        })
        .or_else(|| FALLBACK_FAMILIES.iter().find_map(|f| resolve(f, weight, italic)))
        .or_else(|| db.faces().next().map(|f| (f.id, Vec::new(), None)));
    cache.lock().unwrap().insert(key, found.clone());
    found
}

/// The font database's face for a family in a style. DirectWrite finds family names ignoring case; fontdb compares
/// them exactly, so this uses the installed spelling.
fn query(family: &str, weight: u16, italic: bool) -> Option<fontdb::ID> {
    let db = database();
    let canonical = db.faces().flat_map(|f| f.families.iter()).find(|(n, _)| n.eq_ignore_ascii_case(family)).map_or_else(|| family.to_string(), |(n, _)| n.clone());
    db.query(&Query { families: &[Family::Name(&canonical)], weight: Weight(weight), stretch: Stretch::Normal, style: style(italic) })
}

/// `SKFontStyleWeight.Bold` or `Normal`.
fn weight(bold: bool) -> u16 {
    if bold { Weight::BOLD.0 } else { Weight::NORMAL.0 }
}

fn style(italic: bool) -> Style {
    if italic { Style::Italic } else { Style::Normal }
}

/// Whether [`families`] has `family`, ignoring case as fontconfig does.
fn listed(family: &str) -> bool {
    let family = family.to_lowercase();
    families().iter().any(|f| f.to_lowercase() == family)
}

/// The installed families, ordered as .NET's `StringComparer.OrdinalIgnoreCase` orders them
/// (`SKFontManager.Default.FontFamilies`, as the Type tools list them): the system font manager's families where it
/// lists them (DirectWrite on Windows; on Linux every family name of every font fontconfig has, so a font's legacy,
/// typographic and localised names each appear), else each face's first family name in the font database, each once.
/// Loaded once.
pub fn families() -> &'static [String] {
    static FAMILIES: OnceLock<Vec<String>> = OnceLock::new();
    FAMILIES.get_or_init(|| {
        if let Some(mut names) = sys::font_families() {
            // `OrderBy` keeps names that compare equal in the font manager's order.
            if sys::ordinal_ignore_case_by_scalar() {
                names.sort_by_cached_key(|n| upper_scalars(n));
            } else {
                names.sort_by(|a, b| upper_utf16(a).cmp(&upper_utf16(b)));
            }
            return names;
        }
        let mut names: Vec<String> = database()
            .faces()
            .filter_map(|f| f.families.first().map(|(n, _)| n.clone()))
            .filter(|n| user_visible(n, sys::HIDES_DOT_FAMILIES))
            .collect();
        names.sort_by(|a, b| compare_ignore_case(a, b));
        names.dedup();
        names
    })
}

/// Whether a family is one the system lists. On macOS CoreText's family list (`SKFontManager.FontFamilies` there)
/// leaves out the system's private families, whose names start with a dot (`.SF NS`, `.ADT Slab Numeric`) and which
/// can't be asked for by name; the font database finds them in the system folders all the same.
fn user_visible(family: &str, apple: bool) -> bool {
    !(apple && family.starts_with('.'))
}

/// A string upper-cased as `OrdinalIgnoreCase` compares it: UTF-16 code units after a simple upper-casing.
fn upper_utf16(s: &str) -> Vec<u16> {
    s.chars()
        .map(|c| {
            let mut u = c.to_uppercase();
            match (u.next(), u.next()) {
                (Some(single), None) => single,
                _ => c,
            }
        })
        .collect::<String>()
        .encode_utf16()
        .collect()
}

/// A string as .NET's ICU `OrdinalIgnoreCase` (`OrdinalCasing.CompareStringIgnoreCase`, used where .NET doesn't run on
/// NLS) compares it: each character upper-cased as [`icu_ordinal_upper`] does, and a character outside the Basic
/// Multilingual Plane (a surrogate pair) after every character inside it, whatever their values; pairs compare by their
/// upper-cased scalar values.
fn upper_scalars(s: &str) -> Vec<(bool, u32)> {
    s.chars().map(|c| (c as u32 > 0xFFFF, icu_ordinal_upper(c) as u32)).collect()
}

/// .NET's ordinal upper-casing over ICU: in the Basic Multilingual Plane the installed ICU's simple uppercase mapping
/// (`u_toupper`, read from the same library .NET loads, so a character one Unicode version cases and another doesn't
/// sorts as C# sorts it on that machine), except that U+0131 (dotless i) and U+017F (long s) stay as they are
/// (`GlobalizationNative_InitOrdinalCasingPage`); outside it .NET's own tables (`CharUnicodeInfo.ToUpper`), for which
/// Rust's stand in.
fn icu_ordinal_upper(c: char) -> char {
    match c {
        '\u{0131}' | '\u{017F}' => c,
        _ if (c as u32) <= 0xFFFF => sys::icu_simple_upper(c).unwrap_or_else(|| simple_upper(c)),
        _ => simple_upper(c),
    }
}

/// The simple uppercase mapping from Rust's tables: Rust gives the full mapping, which agrees with the simple one
/// wherever that is a single character; that leaves the Greek letters with ypogegrammeni, whose full mapping is two
/// characters and simple mapping the letter with prosgegrammeni.
fn simple_upper(c: char) -> char {
    match c {
        '\u{1F80}'..='\u{1F87}' | '\u{1F90}'..='\u{1F97}' | '\u{1FA0}'..='\u{1FA7}' => char::from_u32(c as u32 + 8).unwrap_or(c),
        '\u{1FB3}' => '\u{1FBC}',
        '\u{1FC3}' => '\u{1FCC}',
        '\u{1FF3}' => '\u{1FFC}',
        _ => {
            let mut upper = c.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(single), None) => single,
                _ => c,
            }
        }
    }
}

/// `StringComparer.OrdinalIgnoreCase`, with an ordinal tie-break so equal names sit together.
fn compare_ignore_case(a: &str, b: &str) -> std::cmp::Ordering {
    upper_utf16(a).cmp(&upper_utf16(b)).then_with(|| a.cmp(b))
}

/// Sans-serif families systems use for their default font, tried in order when neither the family asked for nor
/// Segoe UI is installed.
const FALLBACK_FAMILIES: [&str; 6] = ["DejaVu Sans", "Helvetica", "Liberation Sans", "Noto Sans", "Ubuntu", "Cantarell"];

/// The C# default family.
pub const DEFAULT_FAMILY: &str = "Segoe UI";

/// How much a font's glyphs are hinted (`SKFontHinting`). Only FreeType (Linux) tells them apart: none and slight
/// keep linear advances, slight is FreeType's light autohinter, normal and full the font's own instructions with
/// hinted advances. DirectWrite hints every mode alike.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Hinting {
    None,
    Slight,
    /// SkFont's default.
    #[default]
    Normal,
    Full,
}

/// A typeface at a size with Skia's font options (`SKFont`).
#[derive(Clone, Debug)]
pub struct Font {
    face: Option<fontdb::ID>,
    /// The axis values a variable font's named instance is drawn at (DirectWrite lists named instances as families).
    axes: Vec<([u8; 4], f32)>,
    /// The system face Skia draws this font's glyph masks with (DirectWrite's on Windows).
    pub(crate) glyphs: Option<GlyphFace>,
    pub size: f32,
    /// Fake bold (`SKFont.Embolden`).
    pub embolden: bool,
    /// Fake italic skew (`SKFont.SkewX`).
    pub skew_x: f32,
    /// Aliased text (`SKFontEdging.Alias`): Skia's DirectWrite backend then measures in GDI's classic mode, with
    /// whole-pixel metrics and advances.
    pub aliased: bool,
    /// Glyphs placed at quarter pixels (`SKFont.Subpixel`), as the text layers draw them; off, each glyph's origin is
    /// rounded to a whole pixel, as a plain `new SKFont(typeface, size)` draws them (the Image Editor's effects).
    pub subpixel: bool,
    /// `SKFont.Hinting`: normal unless set, as SkFont's default is.
    pub hinting: Hinting,
}

/// Vertical metrics in pixels (`SKFontMetrics`): `ascent` is negative, above the baseline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontMetrics {
    pub ascent: f32,
    pub descent: f32,
}

type FaceBytes = (Arc<[u8]>, u32);

const MAX_FACE_CACHE_ENTRIES: usize = 64;
const MAX_FACE_CACHE_BYTES: usize = 64 * 1024 * 1024;
const MAX_FACE_CACHE_SINGLE_BYTES: usize = MAX_FACE_CACHE_BYTES / 2;
const MAX_GLYPH_PATHS: usize = 2048;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum FaceSourceKey {
    Path(String),
    Binary { ptr: usize, len: usize },
}

/// Bounded LRU byte cache shared across faces backed by the same font file or memory buffer.
struct FaceByteCache<K> {
    max_entries: usize,
    max_bytes: usize,
    max_single_bytes: usize,
    total_bytes: usize,
    entries: HashMap<K, Arc<[u8]>>,
    order: VecDeque<K>,
}

impl<K: Clone + Eq + std::hash::Hash> FaceByteCache<K> {
    fn new(max_entries: usize, max_bytes: usize, max_single_bytes: usize) -> Self {
        Self {
            max_entries,
            max_bytes,
            max_single_bytes,
            total_bytes: 0,
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn get(&mut self, key: &K) -> Option<Arc<[u8]>> {
        let bytes = self.entries.get(key).cloned()?;
        self.touch(key);
        Some(bytes)
    }

    fn touch(&mut self, key: &K) {
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
            self.order.push_back(key.clone());
        }
    }

    fn insert(&mut self, key: K, bytes: Arc<[u8]>) -> Arc<[u8]> {
        if let Some(existing) = self.entries.get(&key).cloned() {
            self.touch(&key);
            return existing;
        }
        let len = bytes.len();
        if self.max_entries == 0 || len > self.max_single_bytes || len > self.max_bytes {
            return bytes;
        }
        while self.entries.len() >= self.max_entries || self.total_bytes.saturating_add(len) > self.max_bytes {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(removed) = self.entries.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.len());
            }
        }
        self.total_bytes += len;
        self.order.push_back(key.clone());
        self.entries.insert(key, bytes.clone());
        bytes
    }
}

fn face_source_info(id: fontdb::ID) -> Option<(FaceSourceKey, u32)> {
    let info = database().face(id)?;
    let key = match &info.source {
        Source::File(path) | Source::SharedFile(path, _) => FaceSourceKey::Path(sys::path_key(path)),
        Source::Binary(data) => {
            let slice = data.as_ref().as_ref();
            FaceSourceKey::Binary { ptr: slice.as_ptr() as usize, len: slice.len() }
        }
    };
    Some((key, info.index))
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct GlyphPathKey {
    face: fontdb::ID,
    axes: Vec<([u8; 4], u32)>,
    glyph: u16,
    scale_bits: u32,
    skew_bits: u32,
    bold_bits: Option<u32>,
}

fn glyph_path_cache() -> &'static Mutex<HashMap<GlyphPathKey, Option<Arc<Path>>>> {
    static CACHE: OnceLock<Mutex<HashMap<GlyphPathKey, Option<Arc<Path>>>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// The 64-bit FNV-1a hash of a face's tables, each as its tag and length (big-endian) and then its bytes, in the order
/// of their tags, leaving out `FFTM` and `DSIG` and zeroing `checkSumAdjustment`, `created` and `modified` in `head` and
/// `bhed`. A tag the directory lists twice counts once, with its first table. `None` (C#'s "-") where no table is
/// left or one can't be read: empty, or past the end of the file (`TryGetTableData` fails then).
/// The Linux glyph goldens hold it, computed the same way, for the face C# drew with.
fn face_fingerprint(mut tables: Vec<(u32, Option<&[u8]>)>) -> Option<u64> {
    const HASH: u64 = 0xcbf2_9ce4_8422_2325;
    let fnv = |h: u64, bytes: &[u8]| bytes.iter().fold(h, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    tables.retain(|&(tag, _)| !matches!(&tag.to_be_bytes(), b"FFTM" | b"DSIG"));
    // Stable, so the first of a repeated tag stays first.
    tables.sort_by_key(|&(tag, _)| tag);
    tables.dedup_by_key(|&mut (tag, _)| tag);
    if tables.is_empty() {
        return None;
    }
    tables.into_iter().try_fold(HASH, |h, (tag, data)| {
        let data = data.filter(|d| !d.is_empty())?;
        let h = fnv(fnv(h, &tag.to_be_bytes()), &(data.len() as u32).to_be_bytes());
        Some(if matches!(&tag.to_be_bytes(), b"head" | b"bhed") {
            let mut data = data.to_vec();
            for range in [8..12, 20..36] {
                if let Some(bytes) = data.get_mut(range) {
                    bytes.fill(0);
                }
            }
            fnv(h, &data)
        } else {
            fnv(h, data)
        })
    })
}

fn face_bytes(id: fontdb::ID) -> Option<FaceBytes> {
    static CACHE: OnceLock<Mutex<FaceByteCache<FaceSourceKey>>> = OnceLock::new();
    face_bytes_in(CACHE.get_or_init(|| Mutex::new(new_face_byte_cache())), id)
}

fn new_face_byte_cache() -> FaceByteCache<FaceSourceKey> {
    FaceByteCache::new(MAX_FACE_CACHE_ENTRIES, MAX_FACE_CACHE_BYTES, MAX_FACE_CACHE_SINGLE_BYTES)
}

/// [`face_bytes`] through the given cache.
fn face_bytes_in(cache: &Mutex<FaceByteCache<FaceSourceKey>>, id: fontdb::ID) -> Option<FaceBytes> {
    let (source_key, index) = face_source_info(id)?;
    if let Some(bytes) = cache.lock().unwrap().get(&source_key) {
        return Some((bytes, index));
    }
    let (loaded, loaded_index) = database().with_face_data(id, |data, face_index| (Arc::<[u8]>::from(data), face_index))?;
    let cached = cache.lock().unwrap().insert(source_key, loaded);
    Some((cached, loaded_index))
}

impl Font {
    /// The family in a weight and slant, or the default family when it is not installed
    /// (`SKTypeface.FromFamilyName(...) ?? SKTypeface.Default`).
    pub fn new(family: &str, bold: bool, italic: bool, size: f32) -> Font {
        Self::with_weight(family, weight(bold), italic, size)
    }

    /// [`Font::new`] in any weight (`SKFontStyleWeight`, 100 to 900: Medium is 500), which the system font manager
    /// matches as it matches a style (DirectWrite's `GetFirstMatchingFont`).
    pub fn with_weight(family: &str, weight: u16, italic: bool, size: f32) -> Font {
        let (face, axes, glyphs) = face_for(family, weight, italic).map_or((None, Vec::new(), None), |(id, axes, glyphs)| (Some(id), axes, glyphs));
        Font { face, axes, glyphs, size, embolden: false, skew_x: 0.0, aliased: false, subpixel: true, hinting: Hinting::Normal }
    }

    /// Whether a family is installed under that name (for the system font manager where it decides, DirectWrite on
    /// Windows). A family fontconfig only substitutes is not: it matches Arial to Liberation Sans through its metric
    /// aliases, which [`Font::new`] draws with, as Skia does, but Arial isn't installed (#997). So where fontconfig
    /// matches, the family must also be in its list of family names.
    pub fn family_exists(family: &str) -> bool {
        resolve(family, weight(false), false).is_some() && (!sys::matches_through_aliases() || listed(family))
    }

    /// Whether two fonts draw with the same face (the same file, face in it and variable font axis values), whatever
    /// their sizes.
    pub fn same_face(&self, other: &Font) -> bool {
        self.face == other.face && self.axes == other.axes
    }

    /// The version of the FreeType library glyphs are drawn with on Linux (major, minor, patch), whose hinting and
    /// rasterising change a few pixels from one version to the next; `None` on other systems.
    pub fn glyph_engine_version() -> Option<(u32, u32, u32)> {
        sys::glyph_engine_version()
    }

    /// The revision of the font file this font draws with (`head.fontRevision`, 16.16 fixed point), to tell versions of
    /// a font apart; `None` without a face or a readable `head` table.
    pub fn revision(&self) -> Option<u32> {
        self.with_face(|face| {
            let head = face.raw_face().table(Tag::from_bytes(b"head"))?;
            Some(u32::from_be_bytes(head.get(4..8)?.try_into().ok()?))
        })
        .flatten()
    }

    /// A hash of the face this font draws with, to tell faces apart where the family name and `head` revision don't:
    /// a distribution's Bold Italic file and its Bold face slanted by fontconfig are both "DejaVu Serif" 2.37 (#1738).
    /// It covers the face's own tables (not the rest of a collection) and leaves out what only records when the file
    /// was built, so two builds of one font hash alike: `FFTM` (FontForge's timestamps), `DSIG`, and the checksum and
    /// dates in `head` (or `bhed`). `None` without a face, or with a table that can't be read.
    pub fn face_fingerprint(&self) -> Option<u64> {
        let (bytes, index) = face_bytes(self.face?)?;
        let raw = RawFace::parse(&bytes, index).ok()?;
        let tables: Vec<(u32, Option<&[u8]>)> = raw
            .table_records
            .into_iter()
            .map(|r| (u32::from_be_bytes(r.tag.to_bytes()), raw.data.get(r.offset as usize..).and_then(|d| d.get(..r.length as usize))))
            .collect();
        face_fingerprint(tables)
    }

    pub(crate) fn with_face<R>(&self, f: impl FnOnce(&Face) -> R) -> Option<R> {
        let (bytes, index) = face_bytes(self.face?)?;
        let mut face = Face::parse(&bytes, index).ok()?;
        for &(tag, value) in &self.axes {
            face.set_variation(Tag::from_bytes(&tag), value);
        }
        Some(f(&face))
    }

    fn scale(&self, face: &Face) -> f32 {
        self.size / face.units_per_em() as f32
    }

    /// `SKFont.Metrics`: from the system's scaler context where Skia measures through it (DirectWrite on Windows),
    /// otherwise from the font's tables as DirectWrite reads them.
    pub fn metrics(&self) -> FontMetrics {
        if let Some(m) = self.measurer().and_then(|m| m.metrics()) {
            return FontMetrics { ascent: m.ascent, descent: m.descent };
        }
        self.with_face(|face| {
            let s = self.scale(face);
            let (ascent, descent) = match face.tables().os2 {
                Some(os2) => (os2.windows_ascender() as f32, os2.windows_descender() as f32),
                None => (face.ascender() as f32, -(face.descender() as f32)),
            };
            let (design_ascent, design_descent) = (ascent, descent.abs());
            let (ascent, descent) = (ascent * s, descent.abs() * s);
            if self.aliased {
                // GDI classic metrics: whole pixels at the GDI pixel size, from the font's VDMX table when it has
                // one, otherwise the Windows ascent and descent at that size rounded to nearest (measured with
                // Candara, which has no VDMX); held in design units, rounded, and scaled back to the real size.
                let upem = face.units_per_em() as f32;
                let ppem = self.gdi_ppem() as f32;
                let fallback = || ((design_ascent * ppem / upem).round(), (design_descent * ppem / upem).round());
                let (ascent_px, descent_px) = vdmx(face, self.gdi_ppem()).unwrap_or_else(fallback);
                let design = |px: f32| (px * upem / self.size).round() * s;
                return FontMetrics { ascent: -design(ascent_px), descent: design(descent_px) };
            }
            FontMetrics { ascent: -ascent, descent }
        })
        .unwrap_or(FontMetrics { ascent: -self.size, descent: 0.0 })
    }

    /// `SKFontMetrics.Leading` in pixels: DirectWrite's line gap, the font's `hhea` line spacing beyond its Windows
    /// ascent and descent (the `hhea` line gap itself when they agree, as in most fonts), never negative. Aliased text
    /// has it in whole pixels at the GDI pixel size, held in design units and scaled back, as [`Self::metrics`] does.
    pub fn leading(&self) -> f32 {
        if let Some(m) = self.measurer().and_then(|m| m.metrics()) {
            return m.leading;
        }
        self.with_face(|face| {
            let hhea = face.tables().hhea;
            let line = hhea.ascender as f32 - hhea.descender as f32 + hhea.line_gap as f32;
            let windows = match face.tables().os2 {
                Some(os2) => os2.windows_ascender() as f32 + (os2.windows_descender() as f32).abs(),
                None => hhea.ascender as f32 - hhea.descender as f32,
            };
            let gap = (line - windows).max(0.0);
            let s = self.scale(face);
            if self.aliased {
                let upem = face.units_per_em() as f32;
                let px = (gap * self.gdi_ppem() as f32 / upem).round();
                return (px * upem / self.size).round() * s;
            }
            gap * s
        })
        .unwrap_or(0.0)
    }

    fn glyph(face: &Face, c: char) -> GlyphId {
        face.glyph_index(c).unwrap_or(GlyphId(0))
    }

    /// A character's glyph as Skia finds it: through the system font manager where it maps characters (DirectWrite on
    /// Windows, which maps a symbol font's characters onto its symbol range), else from the font's `cmap`.
    #[cfg(test)]
    fn glyph_of(&self, face: &Face, c: char) -> GlyphId {
        match self.glyphs.and_then(|f| crate::glyphs::glyph_index(f, c)) {
            Some(glyph) => GlyphId(glyph),
            None => Self::glyph(face, c),
        }
    }

    fn resolve_glyphs(&self, face: &Face, chars: impl Iterator<Item = char>) -> HashMap<char, GlyphId> {
        match self.glyphs {
            Some(glyph_face) => crate::glyphs::resolve_glyph_indices(glyph_face, chars)
                .into_iter()
                .map(|(c, g)| (c, g.map(GlyphId).unwrap_or_else(|| Self::glyph(face, c))))
                .collect(),
            None => {
                let mut out = HashMap::new();
                for c in chars {
                    out.entry(c).or_insert_with(|| Self::glyph(face, c));
                }
                out
            }
        }
    }

    fn glyph_path_key(&self, face: &Face, glyph: GlyphId, bold_width: f32) -> Option<GlyphPathKey> {
        let id = self.face?;
        Some(GlyphPathKey {
            face: id,
            axes: self.axes.iter().map(|&(t, v)| (t, v.to_bits())).collect(),
            glyph: glyph.0,
            scale_bits: self.scale(face).to_bits(),
            skew_bits: self.skew_x.to_bits(),
            bold_bits: self.embolden.then(|| bold_width.to_bits()),
        })
    }

    fn cached_origin_glyph_paths(
        &self,
        paths: Option<&PathStrike>,
        face: &Face,
        glyphs: impl Iterator<Item = GlyphId>,
        bold_width: f32,
    ) -> HashMap<u16, Option<Arc<Path>>> {
        if let Some(ps) = paths {
            let mut out = HashMap::new();
            for glyph in glyphs {
                if out.contains_key(&glyph.0) {
                    continue;
                }
                let made = ps
                    .glyph_path(glyph.0, self.embolden.then(|| bold_width / ps.scale))
                    .and_then(|p| p.transform(tiny_skia::Transform::from_scale(ps.scale, ps.scale)))
                    .map(Arc::new);
                out.insert(glyph.0, made);
            }
            return out;
        }
        let mut out = HashMap::new();
        let mut misses = Vec::new();
        {
            let cache = glyph_path_cache().lock().unwrap();
            for glyph in glyphs {
                if out.contains_key(&glyph.0) {
                    continue;
                }
                if let Some(key) = self.glyph_path_key(face, glyph, bold_width) {
                    if let Some(found) = cache.get(&key) {
                        out.insert(glyph.0, found.clone());
                    } else {
                        out.insert(glyph.0, None);
                        misses.push((glyph, key));
                    }
                }
            }
        }
        if !misses.is_empty() {
            let scale = self.scale(face);
            let resolved: Vec<(u16, GlyphPathKey, Option<Arc<Path>>)> = misses
                .into_iter()
                .map(|(glyph, key)| {
                    let mut one = PathBuilder::new();
                    let skew = self.skew_x;
                    // Font units (y up) to pixels (y down) around the baseline origin.
                    let p = |x: f32, y: f32| {
                        let (px, py) = (x * scale, -y * scale);
                        (px + skew * py, py)
                    };
                    let mut sink = MapSink { pb: &mut one, p };
                    face.outline_glyph(glyph, &mut sink);
                    let path = one.finish().map(|p| if self.embolden { embolden(&p, bold_width) } else { p }).map(Arc::new);
                    (glyph.0, key, path)
                })
                .collect();
            for (g, _, path) in &resolved {
                out.insert(*g, path.clone());
            }
            let mut cache = glyph_path_cache().lock().unwrap();
            insert_bounded(&mut cache, MAX_GLYPH_PATHS, resolved.len(), resolved.into_iter().map(|(_, key, path)| (key, path)));
        }
        out
    }

    /// The whole pixel size GDI's classic mode works at: the size rounded half up.
    fn gdi_ppem(&self) -> u16 {
        (self.size + 0.5).floor().max(1.0) as u16
    }

    /// A glyph's advance in pixels. Aliased text uses GDI's whole-pixel widths at the GDI pixel size, from the
    /// font's `hdmx` table when it has that size, otherwise the linear advance at that size rounded; C# does not scale
    /// them back to the real size (measured: Segoe UI at 12.5 px).
    fn advance(&self, face: &Face, glyph: GlyphId, scale: f32) -> f32 {
        let design = face.glyph_hor_advance(glyph).unwrap_or(0) as f32;
        if !self.aliased {
            return design * scale;
        }
        let ppem = self.gdi_ppem();
        hdmx(face, ppem, glyph).unwrap_or_else(|| (design * ppem as f32 / face.units_per_em() as f32).round())
    }

    /// The strike Skia measures this font with, where it measures through the system's scaler context.
    pub(crate) fn measurer(&self) -> Option<MeasureStrike> {
        crate::glyphs::measure_strike(self)
    }

    /// A glyph's advance as Skia positions glyphs (`getPos`): the measuring strike's advance times its scale back to
    /// the size, or the font's own as above.
    #[cfg(test)]
    fn advance_in(&self, measurer: Option<&MeasureStrike>, face: &Face, glyph: GlyphId, scale: f32) -> f32 {
        match measurer {
            Some(m) => m.advance(glyph.0) * m.scale,
            None => self.advance(face, glyph, scale),
        }
    }

    /// Resolves unscaled character advances (times `m.scale` only after summing when `measurer` is 64 px).
    pub(crate) fn resolve_char_raw_advances(
        &self,
        face: &Face,
        measurer: Option<&MeasureStrike>,
        chars: impl Iterator<Item = char>,
    ) -> (HashMap<char, f32>, f32) {
        let char_glyphs = self.resolve_glyphs(face, chars);
        match measurer {
            Some(m) => {
                let adv_map = m.resolve_advances(char_glyphs.values().map(|g| g.0));
                let out = char_glyphs.into_iter().map(|(c, g)| (c, adv_map.get(&g.0).copied().unwrap_or(0.0))).collect();
                (out, m.scale)
            }
            None => {
                let s = self.scale(face);
                let out = char_glyphs.into_iter().map(|(c, g)| (c, self.advance(face, g, s))).collect();
                (out, 1.0)
            }
        }
    }

    /// `SKFont.MeasureText`: the sum of the characters' advances, scaled back to the size after the sum when the
    /// measuring strike is a 64 px one.
    pub fn measure_text(&self, text: &str) -> f32 {
        let measurer = self.measurer();
        self.with_face(|face| {
            let (advs, scale) = self.resolve_char_raw_advances(face, measurer.as_ref(), text.chars());
            let width: f32 = text.chars().map(|c| advs.get(&c).copied().unwrap_or(0.0)).sum();
            if scale != 1.0 { width * scale } else { width }
        })
        .unwrap_or(0.0)
    }

    /// Adds the outlines of `text` with its baseline origin at `origin` to `pb`, as `SKFont.GetTextPath` returns them:
    /// with the fake italic skew, and with fake bold each glyph grown on its own (`embolden`). Skia builds text paths
    /// at 64 px and scales them (`setupForAsPaths`), so fake bold grows each glyph by the width for 64 px scaled back:
    /// a 32nd of the size, whatever the size. Drawing goes glyph by glyph through [`Self::for_each_glyph_path`], with
    /// [`Self::embolden_width`].
    pub fn append_text_path_as_path(&self, pb: &mut PathBuilder, text: &str, origin: Point) {
        self.append_glyphs(pb, text, origin, self.path_embolden_width());
    }

    /// The fake bold width of a text path ([`Self::append_text_path_as_path`]): a 32nd of the size.
    pub fn path_embolden_width(&self) -> f32 {
        self.size / 32.0
    }

    /// Each glyph's outline of `text` at `(0, 0)` along with its baseline origin `at`, batched to minimize mutex locks
    /// and repeated font parsing.
    pub(crate) fn for_each_glyph_path_at(&self, text: &str, origin: Point, bold_width: f32, tracking: Option<f32>, mut f: impl FnMut(&Path, Point)) {
        let measurer = self.measurer();
        let paths = crate::glyphs::path_strike(self);
        self.with_face(|face| {
            let s = self.scale(face);
            let glyph_map = self.resolve_glyphs(face, text.chars().filter(|c| tracking.is_none() || c.len_utf16() != 2));
            let m = measurer.as_ref();
            let adv_map = m.map(|m| m.resolve_advances(glyph_map.values().map(|g| g.0)));
            let origin_paths = self.cached_origin_glyph_paths(paths.as_ref(), face, glyph_map.values().copied(), bold_width);
            let mut x = origin.x;
            for c in text.chars() {
                if let Some(extra) = tracking
                    && c.len_utf16() == 2
                {
                    x += extra;
                    x += extra;
                    continue;
                }
                let glyph = glyph_map.get(&c).copied().unwrap_or(GlyphId(0));
                if let Some(Some(path)) = origin_paths.get(&glyph.0) {
                    f(path, Point::new(x, origin.y));
                }
                let adv = match (m, &adv_map) {
                    (Some(m), Some(map)) => map.get(&glyph.0).copied().unwrap_or(0.0) * m.scale,
                    _ => self.advance(face, glyph, s),
                };
                x += adv + tracking.unwrap_or(0.0);
            }
        });
    }

    /// Each glyph's outline of `text` on its own, grown by `bold_width` with fake bold, for drawing glyph by glyph as
    /// Skia blends each glyph. With `tracking`, the extra space comes after each UTF-16 unit, as C#'s
    /// `foreach (char c in text)` draws: each half of a surrogate pair draws nothing and adds the space on its own.
    /// The face is opened once for the whole text.
    pub fn for_each_glyph_path(&self, text: &str, origin: Point, bold_width: f32, tracking: Option<f32>, mut f: impl FnMut(Path)) {
        self.for_each_glyph_path_at(text, origin, bold_width, tracking, |path, at| {
            if let Some(moved) = path.clone().transform(tiny_skia::Transform::from_translate(at.x, at.y)) {
                f(moved);
            }
        });
    }

    /// The glyphs of `text` as Skia places a `DrawText` run: each glyph's run origin and its position from it (the sum
    /// of the advances before it, from (0, 0)). With `tracking`, C# draws a character at a time, so each glyph is a
    /// run of its own at the previous one's origin plus its advance and the tracking; each half of a surrogate pair
    /// draws nothing and adds the tracking on its own.
    pub(crate) fn glyph_run(&self, face: &Face, text: &str, origin: Point, tracking: Option<f32>) -> Vec<(GlyphId, Point, Point)> {
        let s = self.scale(face);
        let measurer = self.measurer();
        let m = measurer.as_ref();
        let glyph_map = self.resolve_glyphs(face, text.chars().filter(|c| tracking.is_none() || c.len_utf16() != 2));
        let adv_map = m.map(|m| m.resolve_advances(glyph_map.values().map(|g| g.0)));
        let mut glyphs = Vec::with_capacity(text.len());
        match tracking {
            None => {
                let mut x = 0f32;
                for c in text.chars() {
                    let glyph = glyph_map.get(&c).copied().unwrap_or(GlyphId(0));
                    glyphs.push((glyph, origin, Point::new(x, 0.0)));
                    x += match (m, &adv_map) {
                        (Some(m), Some(map)) => map.get(&glyph.0).copied().unwrap_or(0.0) * m.scale,
                        _ => self.advance(face, glyph, s),
                    };
                }
            }
            Some(extra) => {
                let mut x = origin.x;
                for c in text.chars() {
                    if c.len_utf16() == 2 {
                        x += extra;
                        x += extra;
                        continue;
                    }
                    let glyph = glyph_map.get(&c).copied().unwrap_or(GlyphId(0));
                    glyphs.push((glyph, Point::new(x, origin.y), Point::new(0.0, 0.0)));
                    let adv = match (m, &adv_map) {
                        (Some(m), Some(map)) => map.get(&glyph.0).copied().unwrap_or(0.0) * m.scale,
                        _ => self.advance(face, glyph, s),
                    };
                    x += adv + extra;
                }
            }
        }
        glyphs
    }

    fn append_glyphs(&self, pb: &mut PathBuilder, text: &str, origin: Point, bold_width: f32) {
        self.for_each_glyph_path_at(text, origin, bold_width, None, |path, at| {
            if let Some(moved) = path.clone().transform(tiny_skia::Transform::from_translate(at.x, at.y)) {
                pb.push_path(&moved);
            }
        });
    }

    /// The outline width Skia's fake bold adds: a fraction of the size between 1/24 at 9 px and 1/32 at 36 px
    /// (`SkScalerContext`'s `kStdFakeBoldInterpKeys` and `Values`).
    pub fn embolden_width(&self) -> f32 {
        let ratio = if self.size <= 9.0 {
            1.0 / 24.0
        } else if self.size >= 36.0 {
            1.0 / 32.0
        } else {
            let t = (self.size - 9.0) / (36.0 - 9.0);
            1.0 / 24.0 + (1.0 / 32.0 - 1.0 / 24.0) * t
        };
        self.size * ratio
    }
}

/// Builds a glyph outline into a path, each point (font units, y up) mapped by `p`.
pub(crate) struct MapSink<'a, F: Fn(f32, f32) -> (f32, f32)> {
    pub pb: &'a mut PathBuilder,
    pub p: F,
}

impl<F: Fn(f32, f32) -> (f32, f32)> MapSink<'_, F> {
    fn p(&self, x: f32, y: f32) -> (f32, f32) {
        (self.p)(x, y)
    }
}

impl<F: Fn(f32, f32) -> (f32, f32)> OutlineBuilder for MapSink<'_, F> {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.p(x, y);
        self.pb.move_to(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.p(x, y);
        self.pb.line_to(x, y);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (ax, ay) = self.p(x1, y1);
        let (x, y) = self.p(x, y);
        self.pb.quad_to(ax, ay, x, y);
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (ax, ay) = self.p(x1, y1);
        let (bx, by) = self.p(x2, y2);
        let (x, y) = self.p(x, y);
        self.pb.cubic_to(ax, ay, bx, by, x, y);
    }

    fn close(&mut self) {
        self.pb.close();
    }
}

/// A glyph's device width at a pixel size from the `hdmx` table; `None` for a missing or malformed table.
fn hdmx(face: &Face, ppem: u16, glyph: GlyphId) -> Option<f32> {
    let t = face.raw_face().table(Tag::from_bytes(b"hdmx"))?;
    let count = u16::from_be_bytes([*t.get(2)?, *t.get(3)?]) as usize;
    let size = usize::try_from(i32::from_be_bytes([*t.get(4)?, *t.get(5)?, *t.get(6)?, *t.get(7)?])).ok()?;
    if size < 2 {
        return None;
    }
    (0..count).find_map(|r| {
        let start = size.checked_mul(r)?.checked_add(8)?;
        let record = t.get(start..start.checked_add(size)?)?;
        (record[0] as u16 == ppem).then(|| record.get(2 + glyph.0 as usize).map(|&w| w as f32)).flatten()
    })
}

/// The whole-pixel ascent and descent at a pixel height from the `VDMX` table, for the 1:1 (or any) aspect ratio.
fn vdmx(face: &Face, ppem: u16) -> Option<(f32, f32)> {
    let t = face.raw_face().table(Tag::from_bytes(b"VDMX"))?;
    let u16_at = |i: usize| Some(u16::from_be_bytes([*t.get(i)?, *t.get(i + 1)?]));
    let i16_at = |i: usize| Some(i16::from_be_bytes([*t.get(i)?, *t.get(i + 1)?]));
    let ratios = u16_at(4)? as usize;
    let group = (0..ratios).find_map(|r| {
        let range = t.get(6 + r * 4..6 + r * 4 + 4)?;
        let (x, start, end) = (range[1], range[2], range[3]);
        let matches = x == 0 || (start <= x && x <= end);
        matches.then(|| u16_at(6 + ratios * 4 + r * 2)).flatten()
    })? as usize;
    let records = u16_at(group)? as usize;
    (0..records).find_map(|i| {
        let at = group + 4 + i * 6;
        (u16_at(at)? == ppem).then(|| Some((i16_at(at + 2)? as f32, -(i16_at(at + 4)? as f32)))).flatten()
    })
}

/// A glyph outline grown by a stroke of `width`, as Skia's stroke-and-fill emboldening builds it (`SkStroke` with
/// `strokeAndFill`): the stroke's outline, then the outline itself, reversed first when its first direction is
/// counter-clockwise (CFF glyphs) so that the two wind the same way and fill as one shape.
pub(crate) fn embolden(path: &Path, width: f32) -> Path {
    let stroke = Stroke { width, ..Stroke::default() };
    let Some(outline) = path.stroke(&stroke, 1.0) else { return path.clone() };
    let mut both = PathBuilder::new();
    both.push_path(&outline);
    match first_direction_clockwise(path) {
        Some(false) => push_reversed(&mut both, path),
        _ => both.push_path(path),
    }
    both.finish().unwrap_or_else(|| path.clone())
}

/// One contour's start, its segments as (controls, end) and whether it closes.
type Contour = (tiny_skia::Point, Vec<(Vec<tiny_skia::Point>, tiny_skia::Point)>, bool);

fn contours(path: &Path) -> Vec<Contour> {
    let mut list: Vec<Contour> = Vec::new();
    for segment in path.segments() {
        match segment {
            tiny_skia::PathSegment::MoveTo(p) => list.push((p, Vec::new(), false)),
            tiny_skia::PathSegment::LineTo(p) => list.last_mut().unwrap().1.push((Vec::new(), p)),
            tiny_skia::PathSegment::QuadTo(c, p) => list.last_mut().unwrap().1.push((vec![c], p)),
            tiny_skia::PathSegment::CubicTo(c1, c2, p) => list.last_mut().unwrap().1.push((vec![c1, c2], p)),
            tiny_skia::PathSegment::Close => list.last_mut().unwrap().2 = true,
        }
    }
    list
}

/// `SkPathPriv::ComputeFirstDirection`: the direction of the contour holding the path's largest y (a hole may come
/// first), from the sign of its area in y-down coordinates; `None` for a flat path.
fn first_direction_clockwise(path: &Path) -> Option<bool> {
    let mut best: Option<(f32, f64)> = None;
    for (start, segments, _) in contours(path) {
        let points: Vec<tiny_skia::Point> = std::iter::once(start).chain(segments.iter().flat_map(|(c, p)| c.iter().copied().chain(std::iter::once(*p)))).collect();
        let max_y = points.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max);
        let area: f64 = (0..points.len())
            .map(|i| {
                let (a, b) = (points[i], points[(i + 1) % points.len()]);
                a.x as f64 * b.y as f64 - b.x as f64 * a.y as f64
            })
            .sum();
        // On a tie the later contour wins, as in Skia.
        if area != 0.0 && best.is_none_or(|(y, _)| max_y >= y) {
            best = Some((max_y, area));
        }
    }
    best.map(|(_, area)| area > 0.0)
}

/// `SkPath::reverseAddPath`: the contours last to first, each traced backwards.
fn push_reversed(pb: &mut PathBuilder, path: &Path) {
    for (start, segments, closed) in contours(path).into_iter().rev() {
        let end = segments.last().map_or(start, |(_, p)| *p);
        pb.move_to(end.x, end.y);
        for i in (0..segments.len()).rev() {
            let to = if i == 0 { start } else { segments[i - 1].1 };
            match segments[i].0.as_slice() {
                [] => pb.line_to(to.x, to.y),
                [c] => pb.quad_to(c.x, c.y, to.x, to.y),
                [c1, c2] => pb.cubic_to(c2.x, c2.y, c1.x, c1.y, to.x, to.y),
                _ => unreachable!(),
            }
        }
        if closed {
            pb.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn face_fingerprint_ignores_build_stamps_only() {
        let head = |stamp: u8| {
            let mut head = vec![0u8; 54];
            head[4..8].copy_from_slice(&0x0002_5eb8u32.to_be_bytes());
            head[8..12].fill(stamp);
            head[20..36].fill(stamp);
            head
        };
        let (glyf, fftm) = (vec![1u8, 2, 3], vec![9u8; 28]);
        let tag = |t: &[u8; 4]| u32::from_be_bytes(*t);
        let built = |stamp: u8, glyf: &[u8]| {
            // The table directory's order doesn't count, nor do FontForge's or the checksum's and dates' bytes.
            let (head, fftm) = (head(stamp), vec![stamp; 28]);
            face_fingerprint(vec![(tag(b"glyf"), Some(glyf)), (tag(b"head"), Some(&head)), (tag(b"FFTM"), Some(&fftm))])
        };
        assert!(built(1, &glyf).is_some());
        assert_eq!(built(1, &glyf), built(2, &glyf));
        assert_eq!(built(1, &glyf), face_fingerprint(vec![(tag(b"head"), Some(&head(3))), (tag(b"glyf"), Some(&glyf))]));
        assert_ne!(built(1, &glyf), built(1, &[1, 2, 4]));
        let mut revised = head(1);
        revised[7] = 0xb9;
        let revised = face_fingerprint(vec![(tag(b"glyf"), Some(&glyf)), (tag(b"head"), Some(&revised)), (tag(b"FFTM"), Some(&fftm))]);
        assert_ne!(built(1, &glyf), revised);
        // A repeated tag counts once, with its first table.
        let repeated = face_fingerprint(vec![(tag(b"glyf"), Some(&glyf)), (tag(b"head"), Some(&head(1))), (tag(b"glyf"), Some(&[5]))]);
        assert_eq!(built(1, &glyf), repeated);
        // Where C# writes "-": no table left, an empty one, or one past the end of the file.
        assert_eq!(face_fingerprint(Vec::new()), None);
        assert_eq!(face_fingerprint(vec![(tag(b"FFTM"), Some(&fftm))]), None);
        assert_eq!(face_fingerprint(vec![(tag(b"glyf"), Some(&glyf)), (tag(b"loca"), Some(&[]))]), None);
        assert_eq!(face_fingerprint(vec![(tag(b"glyf"), Some(&glyf)), (tag(b"loca"), None)]), None);
        // FNV-1a 64 of the bytes "glyf", 0, 0, 0, 1, 7, worked out apart from this code.
        assert_eq!(face_fingerprint(vec![(tag(b"glyf"), Some(&[7]))]), Some(0xbdd6_d5ee_4689_2f43));
    }

    #[test]
    fn macos_private_families_are_not_listed() {
        assert!(!user_visible(".ADT Slab Numeric", true));
        assert!(!user_visible(".SF NS", true));
        assert!(user_visible("Helvetica", true));
        assert!(user_visible(".Odd Name", false));
        if sys::HIDES_DOT_FAMILIES {
            assert!(families().iter().all(|f| !f.starts_with('.')));
        }
    }

    #[test]
    fn a_family_fontconfig_only_substitutes_is_not_installed() {
        // On a Linux machine without Arial, fontconfig's metric aliases match it to Liberation Sans; the tests that
        // compare text with C#'s Arial must then skip (#997). Where no such alias resolves, there is nothing to check.
        for family in ["Arial", "Times New Roman", "Courier New", "Helvetica"] {
            if sys::matches_through_aliases() && resolve(family, weight(false), false).is_some() && !listed(family) {
                assert!(!Font::family_exists(family), "{family} is only fontconfig's substitute here");
            }
        }
    }

    /// Whether a family gives a face of its own, not a fallback, in every style the text layer asks for.
    fn resolves_family(family: &str) -> bool {
        [(false, false), (true, false), (false, true), (true, true)].into_iter().all(|(bold, italic)| resolve(family, weight(bold), italic).is_some())
    }

    /// Whether the system font manager gives no face the font database can read for a listed family in a style: Skia
    /// rejects its match (a configuration rule renamed the font), or every face it could take is in a format the font
    /// database can't read (Type 1 or bitmap only on Linux). The default face draws it then.
    fn system_falls_back(family: &str, bold: bool, italic: bool) -> bool {
        sys::may_list_unmatched_families() && matches!(sys::match_face(family, weight(bold), italic, &|s| face_of(s).is_some()), Some(None))
    }

    #[test]
    fn every_listed_family_draws_with_its_own_face() {
        // Each name the Type tools list resolves to a face of that family in every style the text layer asks for, not
        // to the fallback: on Windows the DirectWrite names too (style words dropped from legacy names, typographic
        // families, packaged fonts, variable fonts' named instances). A family the system font manager itself draws
        // with the default face is left out (the next test checks those).
        let names = families();
        println!("{} families: {}", names.len(), names.join(" | "));
        let styles = [(false, false), (true, false), (false, true), (true, true)];
        let (fall_back, own): (Vec<&String>, Vec<&String>) = names.iter().partition(|n| styles.iter().any(|&(b, i)| system_falls_back(n, b, i)));
        println!("drawn with the default face by the system font manager: {fall_back:?}");
        let missing: Vec<&String> = own.into_iter().filter(|n| !resolves_family(n)).collect();
        assert!(missing.is_empty(), "families that fall back: {missing:?}");
    }

    #[test]
    fn every_listed_family_draws_with_the_system_font_managers_face() {
        // On Linux every family value fontconfig has is listed (#939), and each must draw with the face Skia's
        // `onMatchFamilyStyle` gives for it: the legacy and localised names fontdb doesn't know too. Where that face is
        // in a format the font database can't read, the next readable one fontconfig ranks; where there is none, or
        // Skia takes no face, the default face (D094). On Windows the same holds for DirectWrite's match. Where the
        // system doesn't decide (macOS, or Linux without fontconfig) there's nothing to check. With `SHAREX_FONT_DUMP`
        // set, each Skia face is printed, to compare with `fc-match` outside the test.
        let names = families();
        let dump = std::env::var_os("SHAREX_FONT_DUMP").is_some();
        let (mut checked, mut wrong, mut later, mut fallback) = (0, Vec::new(), Vec::new(), Vec::new());
        for name in names {
            for (bold, italic) in [(false, false), (true, false), (false, true), (true, true)] {
                // Skia's own choice, whatever its format, and the face this takes.
                let Some(first) = sys::match_face(name, weight(bold), italic, &|_| true) else { continue };
                let taken = sys::match_face(name, weight(bold), italic, &|s| face_of(s).is_some()).flatten();
                checked += 1;
                let style = format!("{name} (bold {bold}, italic {italic})");
                let want = match (&first, &taken) {
                    (Some(first), Some(taken)) if face_of(first).is_some() => {
                        if first != taken {
                            wrong.push(format!("{style}: Skia's face {first:?} is readable but {taken:?} was taken"));
                        }
                        face_of(first)
                    }
                    (Some(first), Some(taken)) => {
                        later.push(format!("{style}: {} for {}", taken.path.display(), first.path.display()));
                        face_of(taken)
                    }
                    // DirectWrite matches every family it lists.
                    _ if !sys::may_list_unmatched_families() => {
                        wrong.push(format!("{style}: listed, but the system font manager gives no face"));
                        None
                    }
                    _ => {
                        fallback.push(style.clone());
                        face_for("No Such Family 7f3a", weight(bold), italic).map(|(id, _, _)| id)
                    }
                };
                if dump {
                    // File, face, and whether a variable font's named instance applies (fc-match's index high bits).
                    let face = first.as_ref().map_or(String::new(), |f| format!("{}:{}:{}", f.path.display(), f.index, u8::from(!f.axes.is_empty())));
                    println!("\nmatch\t{name}\t{bold}\t{italic}\t{face}");
                }
                let got = face_for(name, weight(bold), italic).map(|(id, _, _)| id);
                if want.is_none() || got != want {
                    let drawn = got.and_then(|id| database().face(id)).map(|f| (f.source.clone(), f.index));
                    wrong.push(format!("{style}: Skia {first:?}, drawn with {drawn:?}"));
                }
            }
        }
        println!(
            "{} families, {checked} family and style matches checked; {} drawn with a later candidate:\n{}\n{} with the default face: {fallback:?}",
            names.len(),
            later.len(),
            later.join("\n"),
            fallback.len()
        );
        assert!(wrong.is_empty(), "{} names don't draw with the system's face:\n{}", wrong.len(), wrong.join("\n"));
    }

    #[test]
    fn the_sort_key_upper_cases_as_the_installed_icu_does() {
        // Where ICU is installed (Linux), every BMP character but dotless i and long s is upper-cased by it, so a
        // character Rust's newer Unicode tables case and the machine's ICU doesn't (U+0277 in Rust 1.100 against ICU 78)
        // sorts as C# sorts it there.
        println!("ICU's uppercase of U+0277: {:?}, Rust's: {:?}", sys::icu_simple_upper('\u{0277}'), simple_upper('\u{0277}'));
        for c in ['\u{0277}', 'a', '\u{1F80}', '\u{01C5}', '\u{FF41}'] {
            if let Some(icu) = sys::icu_simple_upper(c) {
                assert_eq!(icu_ordinal_upper(c), icu, "{c:?}");
            }
        }
        assert_eq!((icu_ordinal_upper('\u{0131}'), icu_ordinal_upper('\u{017F}')), ('\u{0131}', '\u{017F}'));
    }

    #[test]
    fn names_sort_as_dotnets_icu_ordinal_ignore_case_sorts_them() {
        // `names.OrderBy(f => f, StringComparer.OrdinalIgnoreCase)` printed by .NET 10 in ICU mode for these names in
        // this order: dotless i and long s aren't upper-cased (so they follow Z), the simple mapping makes U+1F80 equal
        // U+1F88 and U+1FB3 equal U+1FBC (so the second letter decides), U+FF21 comes before every surrogate pair
        // (UTF-16 code units order U+10400 first), and equal names keep their order.
        let input = [
            "\u{0131} Family", "\u{017F} Family", "Z Family", "\u{1F80} z", "\u{1F88} a", "\u{1FB3} z", "\u{1FBC} a", "\u{01C5} z", "\u{01C4} a",
            "\u{10428} z", "\u{10400} a", "\u{10400}x", "\u{FF21}x", "abc", "AB", "\u{00DF} z", "SS z",
        ];
        let dotnet = [
            "AB", "abc", "SS z", "Z Family", "\u{00DF} z", "\u{0131} Family", "\u{017F} Family", "\u{01C4} a", "\u{01C5} z", "\u{1F88} a", "\u{1F80} z",
            "\u{1FBC} a", "\u{1FB3} z", "\u{FF21}x", "\u{10400} a", "\u{10428} z", "\u{10400}x",
        ];
        let mut names: Vec<String> = input.iter().map(|s| s.to_string()).collect();
        names.sort_by_cached_key(|n| upper_scalars(n));
        assert_eq!(names, dotnet);
        assert!(upper_utf16("\u{10400}x") < upper_utf16("\u{FF21}x"));
    }

    #[test]
    fn named_instances_draw_at_their_own_axis_values() {
        // Where DirectWrite lists a variable font's named instances as families (Segoe UI Variable on Windows 11),
        // each draws with its instance's axes, so they measure apart, and bold measures apart from regular.
        let names = families();
        let (display, text) = ("Segoe UI Variable Display", "Segoe UI Variable Text");
        if !names.iter().any(|n| n == display) || !names.iter().any(|n| n == text) {
            return;
        }
        let width = |family: &str, bold: bool| Font::new(family, bold, false, 100.0).measure_text("Hamburgefonstiv");
        assert_ne!(width(display, false), width(text, false));
        assert_ne!(width(display, false), width(display, true));
        assert!(!Font::new(display, false, false, 100.0).axes.is_empty());
    }

    #[test]
    fn a_missing_family_falls_back_to_the_system_default() {
        // Skia's default typeface: fontconfig's match for no family on Linux (DejaVu Sans on Ubuntu); Segoe UI and the
        // fixed list elsewhere or without fontconfig.
        let font = Font::new("No Such Family 7f3a", false, false, 12.0);
        let name = font.face.and_then(|id| database().face(id)).map(|f| f.families.first().map(|(n, _)| n.clone()).unwrap_or_default());
        println!("default face: {name:?}, fontconfig: {:?}", sys::default_face(weight(false), false));
        if let Some(system) = sys::default_face(weight(false), false) {
            assert_eq!(font.face, face_of(&system), "the face fontconfig gives");
        }
        if !database().is_empty() {
            assert!(font.face.is_some());
        }
    }

    #[test]
    fn face_cache_and_batched_glyphs_match_direct_lookup() {
        let font = Font::new(DEFAULT_FAMILY, false, false, 24.0);
        let rev1 = font.revision();
        let rev2 = font.revision();
        assert_eq!(rev1, rev2);
        let sample = "The quick brown fox jumps over 12345!";
        let expected_w: f32 = font
            .with_face(|face| {
                let s = font.scale(face);
                let m = font.measurer();
                let w: f32 = sample
                    .chars()
                    .map(|c| {
                        let g = font.glyph_of(face, c);
                        match &m {
                            Some(ms) => ms.advance(g.0),
                            None => font.advance(face, g, s),
                        }
                    })
                    .sum();
                match m {
                    Some(ms) if ms.scale != 1.0 => w * ms.scale,
                    _ => w,
                }
            })
            .unwrap_or(0.0);
        assert_eq!(font.measure_text(sample), expected_w);

        let expected_run = font
            .with_face(|face| {
                let s = font.scale(face);
                let m = font.measurer();
                let mut x = 0.0f32;
                let mut out = Vec::new();
                for c in sample.chars() {
                    let g = font.glyph_of(face, c);
                    out.push((g, Point::new(10.0, 30.0), Point::new(x, 0.0)));
                    x += font.advance_in(m.as_ref(), face, g, s);
                }
                out
            })
            .unwrap_or_default();
        let batched_run = font.with_face(|face| font.glyph_run(face, sample, Point::new(10.0, 30.0), None)).unwrap_or_default();
        assert_eq!(batched_run, expected_run);

        let mut via_at = Vec::new();
        font.for_each_glyph_path_at(sample, Point::new(10.0, 30.0), font.embolden_width(), Some(1.2), |p, pt| {
            if let Some(moved) = p.clone().transform(tiny_skia::Transform::from_translate(pt.x, pt.y)) {
                via_at.push(moved);
            }
        });
        let mut via_direct = Vec::new();
        font.for_each_glyph_path(sample, Point::new(10.0, 30.0), font.embolden_width(), Some(1.2), |p| via_direct.push(p));
        assert_eq!(via_at.len(), via_direct.len());
        for (a, b) in via_at.iter().zip(&via_direct) {
            assert_eq!(a.bounds(), b.bounds());
        }
    }

    #[test]
    fn face_byte_cache_shares_source_and_enforces_lru_and_byte_budget() {
        let mut cache = FaceByteCache::new(4, 16, 10);
        let a1: Arc<[u8]> = Arc::from([1u8; 6].as_slice());
        let cached_a = cache.insert("a.ttc", a1.clone());
        assert!(Arc::ptr_eq(&cached_a, &a1));
        assert_eq!(cache.total_bytes, 6);

        let a2: Arc<[u8]> = Arc::from([9u8; 6].as_slice());
        let reused_a = cache.insert("a.ttc", a2);
        assert!(Arc::ptr_eq(&reused_a, &cached_a));
        assert_eq!(cache.total_bytes, 6);

        let b: Arc<[u8]> = Arc::from([2u8; 6].as_slice());
        cache.insert("b.ttf", b);
        assert_eq!(cache.total_bytes, 12);

        // Touch a.ttc so b.ttf is evicted first when inserting c.ttf pushes total past 16 bytes.
        assert!(cache.get(&"a.ttc").is_some());
        let c: Arc<[u8]> = Arc::from([3u8; 8].as_slice());
        cache.insert("c.ttf", c);
        assert!(cache.total_bytes <= 16);
        assert_eq!(cache.total_bytes, 14);
        assert!(cache.get(&"b.ttf").is_none());
        assert!(cache.get(&"a.ttc").is_some());
        assert!(cache.get(&"c.ttf").is_some());

        // Single font exceeding max_single_bytes bypasses the cache without evicting existing entries.
        let huge: Arc<[u8]> = Arc::from([4u8; 12].as_slice());
        let returned_huge = cache.insert("huge.ttf", huge.clone());
        assert!(Arc::ptr_eq(&returned_huge, &huge));
        assert_eq!(cache.entries.len(), 2);
        assert_eq!(cache.total_bytes, 14);
    }

    #[test]
    fn face_bytes_shares_allocation_across_collection_faces() {
        let mut by_source: HashMap<FaceSourceKey, Vec<(fontdb::ID, u32)>> = HashMap::new();
        for face in database().faces() {
            if let Some((key, index)) = face_source_info(face.id) {
                by_source.entry(key).or_default().push((face.id, index));
            }
        }
        // The smallest collection, so the choice is the same on every run and fits in the cache: one over its
        // single-entry limit (Windows' 37 MB mingliub.ttc) is never cached, so its faces never share bytes (#1804).
        let collection = by_source
            .values()
            .filter(|faces| faces.len() >= 2 && faces[0].1 != faces[1].1)
            .filter_map(|faces| Some((database().with_face_data(faces[0].0, |data, _| data.len())?, faces)))
            .filter(|(len, _)| *len <= MAX_FACE_CACHE_SINGLE_BYTES)
            .min_by_key(|(len, _)| *len)
            .map(|(_, faces)| faces);
        // A cache of its own: other tests share the static one and could evict the file between the two calls (#1800).
        let cache = Mutex::new(new_face_byte_cache());
        if let Some(faces) = collection {
            let (first_bytes, first_index) = face_bytes_in(&cache, faces[0].0).expect("first collection face bytes");
            let (second_bytes, second_index) = face_bytes_in(&cache, faces[1].0).expect("second collection face bytes");
            assert_ne!(first_index, second_index);
            assert!(Arc::ptr_eq(&first_bytes, &second_bytes));
        }
    }

    #[test]
    fn cached_origin_glyph_paths_caps_large_batches_while_returning_all_glyphs() {
        let font = Font::new(DEFAULT_FAMILY, false, false, 24.0);
        let bold_width = font.embolden_width();
        let batch: Vec<GlyphId> = (0..(MAX_GLYPH_PATHS as u16 + 300)).map(GlyphId).collect();
        let resolved = font
            .with_face(|face| font.cached_origin_glyph_paths(None, face, batch.iter().copied(), bold_width))
            .expect("resolved glyph paths");
        assert_eq!(resolved.len(), batch.len());
        assert!(glyph_path_cache().lock().unwrap().len() <= MAX_GLYPH_PATHS);
    }
}
