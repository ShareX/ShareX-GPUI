//! Fonts as Skia's DirectWrite font manager sees them (`SkFontMgr_DirectWrite`, which `SKFontManager.Default` is on
//! Windows): the system font collection of `IDWriteFactory::GetSystemFontCollection`, its families named in the user's
//! locale (`sk_get_locale_string`), and a family's face for a weight and slant from `GetFirstMatchingFont`
//! (`onLegacyMakeTypeface`). The collection groups faces into weight-width-slope families, takes in fonts installed by
//! app packages, and lists a variable font's named instances.

use std::mem::ManuallyDrop;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use windows::Win32::Globalization::GetUserDefaultLocaleName;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_COLOR_F, DWRITE_FACTORY_TYPE_ISOLATED, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_AXIS_TAG, DWRITE_FONT_AXIS_VALUE, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_METRICS, DWRITE_FONT_WEIGHT, DWRITE_GLYPH_METRICS, DWRITE_GLYPH_IMAGE_FORMATS_COLR, DWRITE_GLYPH_IMAGE_FORMATS_PNG,
    DWRITE_GLYPH_IMAGE_FORMATS_SVG, DWRITE_GLYPH_OFFSET, DWRITE_GLYPH_RUN,
    DWRITE_GRID_FIT_MODE, DWRITE_GRID_FIT_MODE_DISABLED, DWRITE_GRID_FIT_MODE_ENABLED, DWRITE_MATRIX, DWRITE_MEASURING_MODE, DWRITE_MEASURING_MODE_GDI_CLASSIC,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_RENDERING_MODE, DWRITE_RENDERING_MODE_ALIASED, DWRITE_RENDERING_MODE_NATURAL, DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
    DWRITE_TEXT_ANTIALIAS_MODE, DWRITE_TEXT_ANTIALIAS_MODE_CLEARTYPE, DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE, DWRITE_TEXTURE_ALIASED_1x1,
    DWRITE_TEXTURE_CLEARTYPE_3x1, DWRITE_TEXTURE_TYPE, DWriteCreateFactory, IDWriteFactory, IDWriteFactory2, IDWriteFactory3, IDWriteFactory6, IDWriteFont,
    IDWriteFontCollection, IDWriteFontFace, IDWriteFontFace2, IDWriteFontFace4, IDWriteFontFace5, IDWriteFontFile, IDWriteLocalFontFileLoader,
    IDWriteLocalizedStrings,
};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_BEZIER_SEGMENT, D2D1_FIGURE_BEGIN, D2D1_FIGURE_END, D2D1_FILL_MODE, D2D1_FILL_MODE_ALTERNATE, D2D1_PATH_SEGMENT, ID2D1SimplifiedGeometrySink,
    ID2D1SimplifiedGeometrySink_Impl,
};
use windows::core::{AsImpl, BOOL, Interface, PCWSTR, implement};
use windows_numerics::Vector2;

use super::{ColorLayer, GlyphFace, GlyphImage, OutlineVerb, StrikeSpec, SystemFace, SystemMetrics};

/// The system font collection, made once per call (DirectWrite caches it itself).
fn collection() -> Option<IDWriteFontCollection> {
    unsafe {
        let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
        let mut collection = None;
        factory.GetSystemFontCollection(&mut collection, false).ok()?;
        collection
    }
}

/// The user's default locale name, NUL-terminated, as Skia passes it to `FindLocaleName`.
fn locale() -> Vec<u16> {
    let mut name = [0u16; 85];
    let n = unsafe { GetUserDefaultLocaleName(&mut name) };
    if n > 0 { name[..n as usize].to_vec() } else { vec![0] }
}

/// `sk_get_locale_string`: the name in `locale`, else the first one.
fn localized(names: &IDWriteLocalizedStrings, locale: &[u16]) -> Option<String> {
    unsafe {
        let (mut index, mut exists) = (0u32, BOOL(0));
        if names.FindLocaleName(PCWSTR(locale.as_ptr()), &mut index, &mut exists).is_err() || !exists.as_bool() {
            index = 0;
        }
        let len = names.GetStringLength(index).ok()?;
        let mut buffer = vec![0u16; len as usize + 1];
        names.GetString(index, &mut buffer).ok()?;
        Some(String::from_utf16_lossy(&buffer[..len as usize]))
    }
}

/// Every family's name, in the collection's order (`onCountFamilies`, `onGetFamilyName`).
pub(crate) fn families() -> Option<Vec<String>> {
    let collection = collection()?;
    let locale = locale();
    unsafe {
        let count = collection.GetFontFamilyCount();
        Some((0..count).filter_map(|i| collection.GetFontFamily(i).ok()?.GetFamilyNames().ok().and_then(|n| localized(&n, &locale))).collect())
    }
}

/// The path of a font file, if it is a local file.
fn file_path(file: &IDWriteFontFile) -> Option<PathBuf> {
    unsafe {
        let loader: IDWriteLocalFontFileLoader = file.GetLoader().ok()?.cast().ok()?;
        let (mut key, mut key_size) = (std::ptr::null_mut(), 0u32);
        file.GetReferenceKey(&mut key, &mut key_size).ok()?;
        let len = loader.GetFilePathLengthFromKey(key, key_size).ok()?;
        let mut path = vec![0u16; len as usize + 1];
        loader.GetFilePathFromKey(key, key_size, &mut path).ok()?;
        Some(PathBuf::from(String::from_utf16_lossy(&path[..len as usize])))
    }
}

/// The file behind a font face, if it is a local file.
fn face_file(face: &IDWriteFontFace) -> Option<PathBuf> {
    unsafe {
        let mut count = 0u32;
        face.GetFiles(&mut count, None).ok()?;
        if count == 0 {
            return None;
        }
        let mut files: Vec<Option<IDWriteFontFile>> = vec![None; count as usize];
        face.GetFiles(&mut count, Some(files.as_mut_ptr())).ok()?;
        file_path(&files.into_iter().next()??)
    }
}

/// A font's file, face index and, for a variable font's named instance, its axis values.
fn system_face(font: &IDWriteFont) -> Option<SystemFace> {
    unsafe {
        let face = font.CreateFontFace().ok()?;
        let path = face_file(&face)?;
        let index = face.GetIndex();
        let mut axes = Vec::new();
        if let Ok(face5) = face.cast::<IDWriteFontFace5>()
            && face5.HasVariations().as_bool()
        {
            let mut values = vec![DWRITE_FONT_AXIS_VALUE::default(); face5.GetFontAxisValueCount() as usize];
            if face5.GetFontAxisValues(&mut values).is_ok() {
                axes = values.iter().map(|v| (v.axisTag.0.to_le_bytes(), v.value)).collect();
            }
        }
        let glyphs = register(face, &path, index, &axes);
        Some(SystemFace { path, index, axes, glyphs: Some(glyphs) })
    }
}

/// The font faces glyphs are drawn with, by `GlyphFace` number: the faces `match_face` found, as Skia's typeface keeps
/// the face `CreateFontFace` made from the matched font (with its simulations), each made again in an isolated factory
/// (see [`isolated`]), with what makes it that face: its file, index, simulations and axis values.
/// Each face is kept with whether it was made in the isolated factory, whose glyph run analyses it then needs.
struct Faces(Vec<(FaceKey, IDWriteFontFace, bool)>);

type FaceKey = (PathBuf, u32, i32, Vec<([u8; 4], u32)>);

/// The isolated DirectWrite factory glyphs are measured and drawn with. Measured, the shared factory's masks for a
/// glyph come out a pixel different from one process to the next with what other processes drew (C#'s do too, from run
/// to run); an isolated factory keeps its caches to this process, so the same text draws the same way every time.
fn isolated() -> Option<&'static IDWriteFactory6> {
    struct Factory(Option<IDWriteFactory6>);
    static FACTORY: OnceLock<Factory> = OnceLock::new();
    FACTORY.get_or_init(|| Factory(unsafe { DWriteCreateFactory::<IDWriteFactory6>(DWRITE_FACTORY_TYPE_ISOLATED) }.ok())).0.as_ref()
}

/// A face made again in the isolated factory from its file, index, simulations and axis values; `None` when that
/// fails.
fn isolated_face(face: &IDWriteFontFace, path: &std::path::Path, index: u32, axes: &[([u8; 4], f32)]) -> Option<IDWriteFontFace> {
    let factory = isolated()?;
    let _lock = dw_lock();
    let name: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let file = factory.CreateFontFileReference(PCWSTR(name.as_ptr()), None).ok()?;
        let values: Vec<DWRITE_FONT_AXIS_VALUE> =
            axes.iter().map(|(tag, value)| DWRITE_FONT_AXIS_VALUE { axisTag: DWRITE_FONT_AXIS_TAG(u32::from_le_bytes(*tag)), value: *value }).collect();
        let reference = factory.CreateFontFaceReference(&file, index, face.GetSimulations(), &values).ok()?;
        reference.CreateFontFace().ok()?.cast::<IDWriteFontFace>().ok()
    }
}

fn faces() -> &'static Mutex<Faces> {
    static FACES: OnceLock<Mutex<Faces>> = OnceLock::new();
    FACES.get_or_init(|| Mutex::new(Faces(Vec::new())))
}

/// A character's glyph in a face (`onCharsToGlyphs`: `GetGlyphIndices`, which maps U+0020 to U+00FF onto a symbol
/// font's U+F020 to U+F0FF range); 0 when the face has none.
pub(crate) fn glyph_index(face: GlyphFace, c: char) -> Option<u16> {
    let face = faces().lock().unwrap().0.get(face.0 as usize)?.1.clone();
    let _lock = dw_lock();
    let mut glyph = 0u16;
    unsafe { face.GetGlyphIndices(&(c as u32), 1, &mut glyph) }.ok()?;
    Some(glyph)
}

/// One DirectWrite call on a face at a time. DirectWrite's faces may be used from any thread, but measured, a glyph's
/// mask can come out a pixel different while another thread asks the same face for glyph indices or outlines; C# draws
/// text on one thread.
fn dw_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn register(face: IDWriteFontFace, path: &std::path::Path, index: u32, axes: &[([u8; 4], f32)]) -> GlyphFace {
    let key: FaceKey = (path.to_path_buf(), index, unsafe { face.GetSimulations() }.0, axes.iter().map(|(t, v)| (*t, v.to_bits())).collect());
    let mut faces = faces().lock().unwrap();
    if let Some(i) = faces.0.iter().position(|(k, _, _)| *k == key) {
        return GlyphFace(i as u32);
    }
    let (face, isolated) = match isolated_face(&face, path, index, axes) {
        Some(made) => (made, true),
        None => (face, false),
    };
    faces.0.push((key, face, isolated));
    GlyphFace(faces.0.len() as u32 - 1)
}

/// A font table's bytes (`AutoDWriteTable`), copied.
fn table(face: &IDWriteFontFace, tag: &[u8; 4]) -> Option<Vec<u8>> {
    unsafe {
        let (mut data, mut size, mut context, mut exists) = (std::ptr::null_mut(), 0u32, std::ptr::null_mut(), BOOL(0));
        face.TryGetFontTable(u32::from_le_bytes(*tag), &mut data, &mut size, &mut context, &mut exists).ok()?;
        if !exists.as_bool() {
            return None;
        }
        let bytes = if size == 0 || data.is_null() { Vec::new() } else { std::slice::from_raw_parts(data as *const u8, size as usize).to_vec() };
        face.ReleaseFontTable(context);
        Some(bytes)
    }
}

/// A `gasp` range holding a pixel size: its version and behaviour flags (`get_gasp_range`).
fn gasp_range(face: &IDWriteFontFace, size: i32) -> Option<(u16, u16)> {
    let t = table(face, b"gasp")?;
    let u16_at = |i: usize| Some(u16::from_be_bytes([*t.get(i)?, *t.get(i + 1)?]));
    let version = u16_at(0)?;
    if version > 1 || t.len() < 4 {
        return None;
    }
    let ranges = u16_at(2)? as usize;
    if ranges > 1024 || t.len() < 4 + 4 * ranges {
        return None;
    }
    let mut min = -1i32;
    for r in 0..ranges {
        let max = u16_at(4 + 4 * r)? as i32;
        if min < size && size <= max {
            return Some((version, u16_at(6 + 4 * r)?));
        }
        min = max;
    }
    None
}

/// Whether the font has TrueType hinting instructions (`is_hinted`: `maxp` version 1.0 with instructions).
fn is_hinted(face: &IDWriteFontFace) -> bool {
    table(face, b"maxp").is_some_and(|t| t.len() >= 32 && t[0..4] == [0, 1, 0, 0] && u16::from_be_bytes([t[26], t[27]]) != 0)
}

/// `SkScalarRoundToScalar`: floor(x + 0.5).
fn round(x: f32) -> f32 {
    (x + 0.5).floor()
}

/// Skia's DirectWrite scaler context for a strike (`SkScalerContext_DW`): the rendering and measuring modes, grid fit,
/// anti-aliasing mode, texture type and size it draws glyphs with, chosen as its constructor chooses them for the text
/// layer's fonts (embedded bitmaps off, hinting normal: `onFilterRec` turns slight and full hinting into normal).
pub(crate) struct Strike {
    face: IDWriteFontFace,
    factory: IDWriteFactory,
    factory2: Option<IDWriteFactory2>,
    color: Option<IDWriteFontFace4>,
    /// The colour font's palette 0 (`fPalette`), straight red, green, blue, alpha.
    palette: Vec<[u8; 4]>,
    xform: [f32; 4],
    render_size: f32,
    /// The size advances are measured at (`fTextSizeMeasure`).
    measure_size: f32,
    rendering: DWRITE_RENDERING_MODE,
    measuring: DWRITE_MEASURING_MODE,
    grid_fit: DWRITE_GRID_FIT_MODE,
    antialias: DWRITE_TEXT_ANTIALIAS_MODE,
    texture: DWRITE_TEXTURE_TYPE,
    glyph_count: u16,
}

impl Strike {
    pub(crate) fn new(face: GlyphFace, spec: &StrikeSpec) -> Option<Strike> {
        let (face, in_isolated) = faces().lock().unwrap().0.get(face.0 as usize).map(|(_, f, i)| (f.clone(), *i))?;
        let _lock = dw_lock();
        let factory: IDWriteFactory = match isolated().filter(|_| in_isolated) {
            Some(f) => f.cast().ok()?,
            None => unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()? },
        };
        let factory2 = factory.cast::<IDWriteFactory2>().ok();
        let face2 = face.cast::<IDWriteFontFace2>().ok();
        let real = spec.real_size;
        let mut gdi = round(real * 64.0) / 64.0;
        if gdi == 0.0 {
            gdi = 1.0;
        }
        let (render_size, rendering, mut texture, mut measuring);
        if spec.aliased {
            (render_size, rendering, texture, measuring) = (gdi, DWRITE_RENDERING_MODE_ALIASED, DWRITE_TEXTURE_ALIASED_1x1, DWRITE_MEASURING_MODE_GDI_CLASSIC);
        } else if let Some((version, flags)) = gasp_range(&face, round(gdi) as i32)
            && version >= 1
        {
            const SYMMETRIC_SMOOTHING: u16 = 0x0008;
            let mode = if flags & SYMMETRIC_SMOOTHING != 0 { DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC } else { DWRITE_RENDERING_MODE_NATURAL };
            (render_size, rendering, texture, measuring) = (real, mode, DWRITE_TEXTURE_CLEARTYPE_3x1, DWRITE_MEASURING_MODE_NATURAL);
        } else if real > 20.0 || !is_hinted(&face) {
            (render_size, rendering, texture, measuring) = (real, DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC, DWRITE_TEXTURE_CLEARTYPE_3x1, DWRITE_MEASURING_MODE_NATURAL);
        } else {
            (render_size, rendering, texture, measuring) = (gdi, DWRITE_RENDERING_MODE_NATURAL, DWRITE_TEXTURE_CLEARTYPE_3x1, DWRITE_MEASURING_MODE_NATURAL);
        }
        let mut antialias = DWRITE_TEXT_ANTIALIAS_MODE_CLEARTYPE;
        if factory2.is_some() && face2.is_some() && !spec.aliased {
            texture = DWRITE_TEXTURE_ALIASED_1x1;
            antialias = DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE;
        }
        // The GDI measuring modes don't work well with CBDT fonts, Skia notes.
        if measuring != DWRITE_MEASURING_MODE_NATURAL && table(&face, b"CBDT").is_some() {
            measuring = DWRITE_MEASURING_MODE_NATURAL;
        }
        // `fIsColorFont`: colour glyphs come as ARGB images, not masks.
        let color = (factory2.is_some() && face2.as_ref().is_some_and(|f| unsafe { f.IsColorFont() }.as_bool())).then(|| face.cast::<IDWriteFontFace4>().ok()).flatten();
        let glyph_count = unsafe { face.GetGlyphCount() };
        // `DWriteFontTypeface::initializePalette`: palette 0, each channel `sk_float_round2int(c * 255)`.
        let palette = match (&color, &face2) {
            (Some(_), Some(f2)) => unsafe {
                let mut entries = vec![DWRITE_COLOR_F::default(); f2.GetPaletteEntryCount() as usize];
                if f2.GetColorPaletteCount() > 0 && f2.GetPaletteEntries(0, 0, &mut entries).is_ok() {
                    let c = |v: f32| (v * 255.0 + 0.5).floor().clamp(0.0, 255.0) as u8;
                    entries.iter().map(|e| [c(e.r), c(e.g), c(e.b), c(e.a)]).collect()
                } else {
                    Vec::new()
                }
            },
            _ => Vec::new(),
        };
        Some(Strike {
            face,
            factory,
            factory2,
            color,
            palette,
            xform: spec.xform,
            render_size,
            measure_size: if spec.aliased { gdi } else { real },
            rendering,
            measuring,
            grid_fit: DWRITE_GRID_FIT_MODE_ENABLED,
            antialias,
            texture,
            glyph_count,
        })
    }

    pub(crate) fn render_size(&self) -> f32 {
        self.render_size
    }

    /// The font's metrics (`generateFontMetrics`): DirectWrite's GDI compatible metrics at the render size through the
    /// strike's matrix in the GDI measuring modes, its design metrics otherwise, scaled to the render size.
    pub(crate) fn metrics(&self) -> Option<SystemMetrics> {
        let _lock = dw_lock();
        let mut m = DWRITE_FONT_METRICS::default();
        unsafe {
            if self.measuring == DWRITE_MEASURING_MODE_NATURAL {
                self.face.GetMetrics(&mut m);
            } else {
                let x = &self.xform;
                let xform = DWRITE_MATRIX { m11: x[0], m12: x[1], m21: x[2], m22: x[3], dx: 0.0, dy: 0.0 };
                self.face.GetGdiCompatibleMetrics(self.render_size, 1.0, Some(&xform), &mut m).ok()?;
            }
        }
        let upem = m.designUnitsPerEm as f32;
        let size = self.render_size;
        Some(SystemMetrics { ascent: -size * m.ascent as f32 / upem, descent: size * m.descent as f32 / upem, leading: size * m.lineGap as f32 / upem })
    }

    /// A glyph's advance (`setAdvance`): DirectWrite's GDI compatible advance, rounded to whole pixels, in the GDI
    /// measuring modes, its design advance otherwise, at the measuring size and through the strike's matrix. `None`
    /// for a glyph the font doesn't have.
    pub(crate) fn advance(&self, glyph: u16) -> Option<f32> {
        if glyph >= self.glyph_count {
            return None;
        }
        let _lock = dw_lock();
        let mut gm = DWRITE_GLYPH_METRICS::default();
        let mut m = DWRITE_FONT_METRICS::default();
        unsafe {
            if self.measuring == DWRITE_MEASURING_MODE_NATURAL {
                self.face.GetDesignGlyphMetrics(&glyph, 1, &mut gm, false).ok()?;
            } else {
                self.face.GetGdiCompatibleGlyphMetrics(self.measure_size, 1.0, None, false, &glyph, 1, &mut gm, false).ok()?;
            }
            self.face.GetMetrics(&mut m);
        }
        let mut advance = self.measure_size * gm.advanceWidth as f32 / m.designUnitsPerEm as f32;
        if self.measuring != DWRITE_MEASURING_MODE_NATURAL {
            advance = round(advance);
        }
        // `fSkXform.mapVectors`, of which only the x scale moves a horizontal advance along x.
        Some(self.xform[0] * advance)
    }

    /// A glyph's image (`generateMetrics`, then `generateImage`): DirectWrite's mask in the strike's mode; when
    /// DirectWrite gives no bounds, an aliased mask; when that fails too, the outline.
    pub(crate) fn image(&self, glyph: u16, sub_x: f32, sub_y: f32) -> GlyphImage {
        if glyph >= self.glyph_count {
            return GlyphImage::Empty;
        }
        let _lock = dw_lock();
        if let Some(face4) = &self.color {
            // The colour images Skia draws (`generateColorMetrics`, `generateSVGMetrics`, `generatePngMetrics`).
            const COLOR_FORMATS: i32 = DWRITE_GLYPH_IMAGE_FORMATS_COLR.0 | DWRITE_GLYPH_IMAGE_FORMATS_SVG.0 | DWRITE_GLYPH_IMAGE_FORMATS_PNG.0;
            if unsafe { face4.GetGlyphImageFormats(glyph, 0, u32::MAX) }.is_ok_and(|f| f.0 & COLOR_FORMATS != 0) {
                return GlyphImage::Color;
            }
        }
        if let Some(image) = self.mask(glyph, sub_x, sub_y, self.rendering, self.texture) {
            return image;
        }
        if (self.texture != DWRITE_TEXTURE_ALIASED_1x1 || self.antialias == DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE)
            && let Some(image) = self.mask(glyph, sub_x, sub_y, DWRITE_RENDERING_MODE_ALIASED, DWRITE_TEXTURE_ALIASED_1x1)
        {
            return image;
        }
        GlyphImage::Outline
    }

    /// `generateDWMetrics` and `getDWMaskBits` with one glyph run analysis, and the mask as Skia converts it:
    /// aliased bits to BW, grey levels as they are, ClearType's three values averaged. `None` when the bounds are
    /// empty.
    fn mask(&self, glyph: u16, sub_x: f32, sub_y: f32, rendering: DWRITE_RENDERING_MODE, texture: DWRITE_TEXTURE_TYPE) -> Option<GlyphImage> {
        let x = &self.xform;
        let xform = DWRITE_MATRIX { m11: x[0], m12: x[1], m21: x[2], m22: x[3], dx: sub_x, dy: sub_y };
        let advance = 0f32;
        let offset = DWRITE_GLYPH_OFFSET { advanceOffset: 0.0, ascenderOffset: 0.0 };
        let run = DWRITE_GLYPH_RUN {
            fontFace: ManuallyDrop::new(Some(self.face.clone())),
            fontEmSize: self.render_size,
            glyphCount: 1,
            glyphIndices: &glyph,
            glyphAdvances: &advance,
            glyphOffsets: &offset,
            isSideways: BOOL(0),
            bidiLevel: 0,
        };
        let analysis = unsafe {
            match &self.factory2 {
                // `IDWriteFactory2::CreateGlyphRunAnalysis` is very bad at aliased glyphs, Skia notes, so it is only
                // used for grey levels or without grid fitting.
                Some(f2) if self.grid_fit == DWRITE_GRID_FIT_MODE_DISABLED || self.antialias == DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE => {
                    f2.CreateGlyphRunAnalysis(&run, Some(&xform), rendering, self.measuring, self.grid_fit, self.antialias, 0.0, 0.0)
                }
                _ => self.factory.CreateGlyphRunAnalysis(&run, 1.0, Some(&xform), rendering, self.measuring, 0.0, 0.0),
            }
        };
        drop(ManuallyDrop::into_inner(run.fontFace));
        let analysis = analysis.ok()?;
        let bounds = unsafe { analysis.GetAlphaTextureBounds(texture) }.ok()?;
        if bounds.left >= bounds.right || bounds.top >= bounds.bottom {
            return None;
        }
        let (width, height) = ((bounds.right - bounds.left) as u32, (bounds.bottom - bounds.top) as u32);
        let cleartype = texture == DWRITE_TEXTURE_CLEARTYPE_3x1;
        let mut bits = vec![0u8; (width * height) as usize * if cleartype { 3 } else { 1 }];
        unsafe { analysis.CreateAlphaTexture(texture, &bounds, &mut bits) }.ok()?;
        let bw = rendering == DWRITE_RENDERING_MODE_ALIASED;
        let coverage = if bw {
            // `BilevelToBW` keeps each byte's top bit.
            bits.iter().map(|&b| if b & 0x80 != 0 { 255 } else { 0 }).collect()
        } else if cleartype {
            bits.chunks_exact(3).map(|p| ((p[0] as u32 + p[1] as u32 + p[2] as u32) / 3) as u8).collect()
        } else {
            bits
        };
        Some(GlyphImage::Mask { left: bounds.left, top: bounds.top, width, height, bw, coverage })
    }
}

impl Strike {
    /// A glyph's outline at the render size, y down, as DirectWrite's `GetGlyphRunOutline` gives it to Skia's
    /// geometry sink (`generatePath`, before `fSkXform`); `None` for a glyph the font doesn't have.
    pub(crate) fn outline(&self, glyph: u16) -> Option<(Vec<OutlineVerb>, bool)> {
        if glyph >= self.glyph_count {
            return None;
        }
        let _lock = dw_lock();
        unsafe { outline_of(|sink| self.face.GetGlyphRunOutline(self.render_size, &glyph, None, None, 1, false, false, sink)) }
    }

    /// A colour glyph's COLR layers as Skia draws them (`getColorGlyphRun` and `drawColorImage`): DirectWrite's
    /// `TranslateColorGlyphRun` of the glyph at the render size through `fXform`, each layer's outline from its own
    /// run, and its colour from the font's palette (`None`: the text colour, palette index 0xFFFF; an index past the
    /// palette is black). `None` when the font isn't a colour font or the glyph has no colour layers
    /// (`DWRITE_E_NOCOLOR`).
    pub(crate) fn color_layers(&self, glyph: u16) -> Option<Vec<ColorLayer>> {
        let (_, Some(factory2)) = (self.color.as_ref()?, &self.factory2) else { return None };
        if glyph >= self.glyph_count {
            return None;
        }
        let _lock = dw_lock();
        let x = &self.xform;
        let xform = DWRITE_MATRIX { m11: x[0], m12: x[1], m21: x[2], m22: x[3], dx: 0.0, dy: 0.0 };
        let advance = 0f32;
        let offset = DWRITE_GLYPH_OFFSET { advanceOffset: 0.0, ascenderOffset: 0.0 };
        let run = DWRITE_GLYPH_RUN {
            fontFace: ManuallyDrop::new(Some(self.face.clone())),
            fontEmSize: self.render_size,
            glyphCount: 1,
            glyphIndices: &glyph,
            glyphAdvances: &advance,
            glyphOffsets: &offset,
            isSideways: BOOL(0),
            bidiLevel: 0,
        };
        let layers = unsafe { factory2.TranslateColorGlyphRun(0.0, 0.0, &run, None, self.measuring, Some(&xform), 0) };
        drop(ManuallyDrop::into_inner(run.fontFace));
        let layers = layers.ok()?;
        let mut out = Vec::new();
        unsafe {
            // `generateColorMetrics` decides whether the glyph is a colour glyph: a failed `MoveNext` ends the layers,
            // a failed run or outline (`HRBM`) makes it a plain glyph.
            while layers.MoveNext().is_ok_and(|more| more.as_bool()) {
                let current = layers.GetCurrentRun().ok()?;
                let current = &*current;
                let r = &current.glyphRun;
                // The run lends its face; it stays the enumerator's.
                let Some(face) = r.fontFace.as_ref() else { continue };
                let count = r.glyphCount;
                let indices = std::slice::from_raw_parts(r.glyphIndices, count as usize);
                let advances = (!r.glyphAdvances.is_null()).then_some(r.glyphAdvances);
                let offsets = (!r.glyphOffsets.is_null()).then_some(r.glyphOffsets);
                let outline = outline_of(|sink| {
                    face.GetGlyphRunOutline(r.fontEmSize, indices.as_ptr(), advances, offsets, count, r.isSideways.as_bool(), r.bidiLevel % 2 != 0, sink)
                })?;
                let color = match current.paletteIndex {
                    0xFFFF => None,
                    i => Some(self.palette.get(i as usize).copied().unwrap_or([0, 0, 0, 255])),
                };
                out.push(ColorLayer { color, outline });
            }
        }
        Some(out)
    }
}

/// An outline through Skia's geometry sink, from `draw` handed the sink.
unsafe fn outline_of(draw: impl FnOnce(&ID2D1SimplifiedGeometrySink) -> windows::core::Result<()>) -> Option<(Vec<OutlineVerb>, bool)> {
    let sink: ID2D1SimplifiedGeometrySink = GeometrySink::default().into();
    draw(&sink).ok()?;
    let sink = unsafe { AsImpl::<GeometrySink>::as_impl(&sink) };
    let mut state = sink.state.lock().unwrap_or_else(|e| e.into_inner());
    Some((std::mem::take(&mut state.verbs), state.even_odd))
}

#[derive(Default)]
struct GeometrySinkState {
    verbs: Vec<OutlineVerb>,
    even_odd: bool,
    started: bool,
    current: (f32, f32),
}

impl GeometrySinkState {
    fn current_is_not(&self, p: &Vector2) -> bool {
        self.current.0 != p.x || self.current.1 != p.y
    }

    fn going_to(&mut self, p: &Vector2) {
        if !self.started {
            self.started = true;
            self.verbs.push(OutlineVerb::Move(self.current.0, self.current.1));
        }
        self.current = (p.x, p.y);
    }
}

/// `SkDWriteGeometrySink`: DirectWrite's figures as path verbs, a figure's move only once it draws something, each
/// cubic that is an elevated quadratic (to 10 ULPs) turned back into a quadratic.
#[implement(ID2D1SimplifiedGeometrySink)]
#[derive(Default)]
struct GeometrySink {
    state: std::sync::Mutex<GeometrySinkState>,
}

/// `SkFloatingPoint<float, 10>::AlmostEquals`: within 10 units in the last place, comparing sign and magnitude.
fn almost_equal(a: f32, b: f32) -> bool {
    if a.is_nan() || b.is_nan() {
        return false;
    }
    let biased = |v: f32| {
        let bits = v.to_bits();
        if bits & 0x8000_0000 != 0 { (!bits).wrapping_add(1) } else { bits | 0x8000_0000 }
    };
    biased(a).abs_diff(biased(b)) <= 10
}

/// `check_quadratic`: the quadratic's control point when the cubic is an elevated quadratic.
fn check_quadratic(c: &[(f32, f32); 4]) -> Option<(f32, f32)> {
    let dx10 = c[1].0 - c[0].0;
    let dx23 = c[2].0 - c[3].0;
    let mid_x = c[0].0 + dx10 * 3.0 / 2.0;
    if !almost_equal(mid_x, (dx23 * 3.0 / 2.0) + c[3].0) {
        return None;
    }
    let dy10 = c[1].1 - c[0].1;
    let dy23 = c[2].1 - c[3].1;
    let mid_y = c[0].1 + dy10 * 3.0 / 2.0;
    if !almost_equal(mid_y, (dy23 * 3.0 / 2.0) + c[3].1) {
        return None;
    }
    Some((mid_x, mid_y))
}

impl ID2D1SimplifiedGeometrySink_Impl for GeometrySink_Impl {
    fn SetFillMode(&self, mode: D2D1_FILL_MODE) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.even_odd = mode == D2D1_FILL_MODE_ALTERNATE;
    }

    fn SetSegmentFlags(&self, _: D2D1_PATH_SEGMENT) {}

    fn BeginFigure(&self, start: &Vector2, _: D2D1_FIGURE_BEGIN) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.started = false;
        state.current = (start.x, start.y);
    }

    fn AddLines(&self, points: *const Vector2, count: u32) {
        if count == 0 || points.is_null() {
            return;
        }
        let points = unsafe { std::slice::from_raw_parts(points, count as usize) };
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for p in points {
            if state.current_is_not(p) {
                state.going_to(p);
                state.verbs.push(OutlineVerb::Line(p.x, p.y));
            }
        }
    }

    fn AddBeziers(&self, beziers: *const D2D1_BEZIER_SEGMENT, count: u32) {
        if count == 0 || beziers.is_null() {
            return;
        }
        let beziers = unsafe { std::slice::from_raw_parts(beziers, count as usize) };
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for b in beziers {
            if state.current_is_not(&b.point1) || state.current_is_not(&b.point2) || state.current_is_not(&b.point3) {
                let c = state.current;
                let cubic = [c, (b.point1.x, b.point1.y), (b.point2.x, b.point2.y), (b.point3.x, b.point3.y)];
                state.going_to(&b.point3);
                let verb = match check_quadratic(&cubic) {
                    Some((qx, qy)) => OutlineVerb::Quad(qx, qy, b.point3.x, b.point3.y),
                    None => OutlineVerb::Cubic(b.point1.x, b.point1.y, b.point2.x, b.point2.y, b.point3.x, b.point3.y),
                };
                state.verbs.push(verb);
            }
        }
    }

    fn EndFigure(&self, _: D2D1_FIGURE_END) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.started {
            state.verbs.push(OutlineVerb::Close);
        }
    }

    fn Close(&self) -> windows::core::Result<()> {
        Ok(())
    }
}

/// The files of every system font (fonts installed by app packages too), each once, from the system font set: the
/// same fonts as the collection, without making a face of each.
pub(crate) fn font_files() -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = Vec::new();
    unsafe {
        let Ok(factory) = DWriteCreateFactory::<IDWriteFactory3>(DWRITE_FACTORY_TYPE_SHARED) else { return files };
        let Ok(set) = factory.GetSystemFontSet() else { return files };
        for i in 0..set.GetFontCount() {
            let Some(path) = set.GetFontFaceReference(i).ok().and_then(|r| r.GetFontFile().ok()).and_then(|f| file_path(&f)) else { continue };
            if !files.contains(&path) {
                files.push(path);
            }
        }
    }
    files
}

/// The face Skia's `onLegacyMakeTypeface` takes for a family in a weight and slant: the family found by name (ignoring
/// case, as `FindFamilyName` does), then `GetFirstMatchingFont`. `None` when the collection has no such family.
pub(crate) fn match_face(family: &str, weight: u16, italic: bool) -> Option<SystemFace> {
    let collection = collection()?;
    let name: Vec<u16> = family.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let (mut index, mut exists) = (0u32, BOOL(0));
        collection.FindFamilyName(PCWSTR(name.as_ptr()), &mut index, &mut exists).ok()?;
        if !exists.as_bool() {
            return None;
        }
        // `SkFontStyle`'s weight is DirectWrite's, as `onLegacyMakeTypeface` passes it.
        let weight = DWRITE_FONT_WEIGHT(weight as i32);
        let style = if italic { DWRITE_FONT_STYLE_ITALIC } else { DWRITE_FONT_STYLE_NORMAL };
        let font = collection.GetFontFamily(index).ok()?.GetFirstMatchingFont(weight, DWRITE_FONT_STRETCH_NORMAL, style).ok()?;
        system_face(&font)
    }
}
