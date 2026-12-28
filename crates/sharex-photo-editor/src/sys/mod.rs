//! The system's image decoders where C# has none (HEIF and AVIF through WIC on Windows, #1022), and the system's own
//! font manager, where C#'s `SKFontManager.Default` uses one the font database (`fontdb`) can't stand
//! in for: DirectWrite on Windows and fontconfig on Linux (the family list, the face a family name and style give, and
//! the default face for a family that isn't installed). Elsewhere, and when these aren't there, `crate::font` uses
//! the font database alone. macOS, where C# uses CoreText's names, keeps the font database's (#878).
//!
//! Glyph masks, outlines, advances and font metrics come from the scaler context Skia draws text with there:
//! DirectWrite on Windows (#700), FreeType on Linux (#943). macOS (CoreText) still fills outlines (#1178).

use std::path::PathBuf;

/// Whether the family list leaves out the families whose names start with a dot: CoreText's list on Apple systems
/// does, as those are the system's private families (`.SF NS`), which can't be asked for by name.
pub(crate) const HIDES_DOT_FAMILIES: bool = cfg!(target_vendor = "apple");

#[cfg(windows)]
mod directwrite;
#[cfg(windows)]
mod wic;
#[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
mod fontconfig;
#[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
mod freetype;
#[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
mod icu;

/// A face as the system font manager names it: its file, the face in a collection, a variable font's axis values
/// for a named instance (OpenType tag bytes, value), and the system's own face where Skia draws glyphs through it
/// (DirectWrite on Windows).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SystemFace {
    pub path: PathBuf,
    pub index: u32,
    pub axes: Vec<([u8; 4], f32)>,
    pub glyphs: Option<GlyphFace>,
}

/// A system font face Skia's scaler context draws glyph masks with (an `IDWriteFontFace` on Windows, an `FT_Face` on
/// Linux), by number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct GlyphFace(pub(crate) u32);

/// What the system scaler context needs to know about a strike (`SkScalerContextRec`): the text size on the device
/// and the rest of the matrix with that size taken out, as `computeMatrices` with `kVertical` gives them (`fSkXform`:
/// scale x, skew y, skew x, scale y, as `DWRITE_MATRIX` holds them); whether the mask is BW (aliased) or A8; and the
/// rec's own parts, which FreeType's scaler context decomposes with `kFull` after its typeface filters the rec: the
/// font size and fake italic skew, the device matrix's linear part (`fPost2x2`: scale x, skew x, skew y, scale y),
/// the hinting the font asks for and whether glyphs are positioned in subpixels.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct StrikeSpec {
    pub real_size: f32,
    pub xform: [f32; 4],
    pub aliased: bool,
    pub size: f32,
    pub skew_x: f32,
    pub post: [f32; 4],
    pub hinting: crate::font::Hinting,
    pub subpixel: bool,
}

/// A glyph's image from the system scaler context, with its bounds relative to the glyph's whole-pixel origin.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) enum GlyphImage {
    /// Coverage, one byte a pixel, row by row; `bw` masks hold only 0 and 255 and get no pre-blend.
    Mask { left: i32, top: i32, width: u32, height: u32, bw: bool, coverage: Vec<u8> },
    /// Skia makes this glyph's image from its outline (`ScalerContextBits::PATH`).
    Outline,
    /// A colour glyph (COLR, SVG or bitmap), which Skia draws in colour; drawn from the outline here.
    Color,
    /// A colour bitmap glyph's ARGB image (premultiplied red, green, blue, alpha), drawn as a sprite.
    #[cfg_attr(not(all(unix, not(target_vendor = "apple"), not(target_os = "android"))), allow(dead_code))]
    Bitmap { left: i32, top: i32, width: u32, height: u32, pixels: Vec<[u8; 4]> },
    /// Nothing to draw.
    Empty,
}

/// A character's glyph as the system font manager maps it (`GetGlyphIndices` on Windows, which maps a symbol font's
/// characters onto its symbol range; `FT_Get_Char_Index` on Linux); `None` where the core reads the font's own `cmap`.
pub(crate) fn glyph_index(face: GlyphFace, c: char) -> Option<u16> {
    #[cfg(windows)]
    return directwrite::glyph_index(face, c);
    #[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
    return freetype::glyph_index(face, c);
    #[cfg(not(any(windows, all(unix, not(target_vendor = "apple"), not(target_os = "android")))))]
    {
        let _ = (face, c);
        None
    }
}

/// The system scaler context for a strike, where Skia draws glyph masks through the system (`SkScalerContext_DW` on
/// Windows, `SkScalerContext_FreeType` on Linux); `None` elsewhere, where the core fills the outlines.
pub(crate) fn strike(face: GlyphFace, spec: &StrikeSpec) -> Option<SystemStrike> {
    #[cfg(windows)]
    return directwrite::Strike::new(face, spec).map(SystemStrike);
    #[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
    return freetype::Strike::new(face, spec).map(SystemStrike);
    #[cfg(not(any(windows, all(unix, not(target_vendor = "apple"), not(target_os = "android")))))]
    {
        let _ = (face, spec);
        None
    }
}

/// A path verb of a glyph outline from the system scaler context, in pixels, y down.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) enum OutlineVerb {
    Move(f32, f32),
    Line(f32, f32),
    Quad(f32, f32, f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
    Close,
}

/// A layer of a colour glyph from the system scaler context: its outline at the render size (as
/// [`SystemStrike::outline`]) and its colour, straight red, green, blue, alpha, or `None` for the text colour.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct ColorLayer {
    pub color: Option<[u8; 4]>,
    pub outline: (Vec<OutlineVerb>, bool),
}

/// Font metrics from the system scaler context, in pixels (`SkFontMetrics`: the ascent is negative).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SystemMetrics {
    pub ascent: f32,
    pub descent: f32,
    pub leading: f32,
}

/// A strike of the system scaler context.
pub(crate) struct SystemStrike(
    #[cfg(windows)] directwrite::Strike,
    #[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))] freetype::Strike,
    #[cfg(not(any(windows, all(unix, not(target_vendor = "apple"), not(target_os = "android")))))] (),
);

/// Calls a method of the platform's strike, or gives `$none` where there is none.
macro_rules! on_strike {
    ($self:ident, $none:expr, $call:ident($($arg:expr),*)) => {{
        #[cfg(any(windows, all(unix, not(target_vendor = "apple"), not(target_os = "android"))))]
        return $self.0.$call($($arg),*);
        #[cfg(not(any(windows, all(unix, not(target_vendor = "apple"), not(target_os = "android")))))]
        {
            let _ = ($($arg,)*);
            $none
        }
    }};
}

impl SystemStrike {
    /// The size the glyphs are drawn at (`fTextSizeRender`), which their outlines are built at too.
    pub(crate) fn render_size(&self) -> f32 {
        on_strike!(self, 0.0, render_size())
    }

    /// The font's metrics in this strike (`generateFontMetrics`).
    pub(crate) fn metrics(&self) -> Option<SystemMetrics> {
        on_strike!(self, None, metrics())
    }

    /// A glyph's advance in this strike (`setAdvance`); `None` for a glyph the font doesn't have.
    pub(crate) fn advance(&self, glyph: u16) -> Option<f32> {
        on_strike!(self, None, advance(glyph))
    }

    /// A glyph's outline as the system scaler context builds it (`generatePath`), y down, and whether it fills
    /// even-odd: at the render size before `fSkXform` with DirectWrite, through the whole matrix with FreeType (see
    /// [`Self::outlines_transformed`]); `None` for a glyph the font doesn't have, or where the core reads outlines from
    /// the font.
    pub(crate) fn outline(&self, glyph: u16) -> Option<(Vec<OutlineVerb>, bool)> {
        on_strike!(self, None, outline(glyph))
    }

    /// The device matrix's linear part (`fPost2x2`: scale x, skew x, skew y, scale y) as the typeface's `onFilterRec`
    /// leaves it: with fontconfig's synthetic oblique in front on Linux, `post` itself elsewhere.
    pub(crate) fn filtered_post(&self, post: [f32; 4]) -> [f32; 4] {
        #[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
        return self.0.filtered_post(post);
        #[cfg(not(all(unix, not(target_vendor = "apple"), not(target_os = "android"))))]
        post
    }

    /// Whether the strike draws a bitmap-only face's bitmaps, which [`Self::image`] gives as colour images
    /// ([`GlyphImage::Bitmap`]) rather than masks.
    pub(crate) fn bitmap_glyphs(&self) -> bool {
        #[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
        return self.0.bitmap_glyphs();
        #[cfg(not(all(unix, not(target_vendor = "apple"), not(target_os = "android"))))]
        false
    }

    /// Whether [`Self::outline`] gives outlines already through the strike's matrix (FreeType loads them through
    /// `FT_Set_Transform`), so they aren't transformed by `fSkXform` again.
    pub(crate) fn outlines_transformed(&self) -> bool {
        cfg!(all(unix, not(target_vendor = "apple"), not(target_os = "android")))
    }

    /// A colour glyph's COLR layers (`TranslateColorGlyphRun`), or `None` when it has none.
    pub(crate) fn color_layers(&self, glyph: u16) -> Option<Vec<ColorLayer>> {
        on_strike!(self, None, color_layers(glyph))
    }

    /// A glyph's image at a subpixel offset (quarters of a pixel).
    pub(crate) fn image(&self, glyph: u16, sub_x: f32, sub_y: f32) -> GlyphImage {
        on_strike!(self, GlyphImage::Outline, image(glyph, sub_x, sub_y))
    }
}

/// The families `SKFontManager.Default.FontFamilies` lists, in the font manager's order; `None` where the font
/// database's list stands in.
pub(crate) fn font_families() -> Option<Vec<String>> {
    #[cfg(windows)]
    return directwrite::families();
    #[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
    return fontconfig::families();
    #[cfg(not(any(windows, all(unix, not(target_vendor = "apple"), not(target_os = "android")))))]
    None
}

/// Whether .NET's `StringComparer.OrdinalIgnoreCase` there compares by Unicode scalar with surrogate pairs last (ICU,
/// as on Linux) rather than by UTF-16 code unit (NLS, which the ShareX host turns on for Windows).
pub(crate) fn ordinal_ignore_case_by_scalar() -> bool {
    cfg!(not(windows))
}

/// Whether the system font manager can list a family it then gives no face for: fontconfig can (a configuration rule
/// renames the font, or the family is only in formats the font database can't read); DirectWrite matches every family
/// it lists.
#[cfg(test)]
pub(crate) fn may_list_unmatched_families() -> bool {
    cfg!(all(unix, not(target_vendor = "apple"), not(target_os = "android")))
}

/// The installed ICU's simple uppercase of a character, which .NET's ordinal casing uses where it runs on ICU (Linux);
/// `None` elsewhere or without ICU.
pub(crate) fn icu_simple_upper(c: char) -> Option<char> {
    #[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
    return icu::to_upper(c);
    #[cfg(not(all(unix, not(target_vendor = "apple"), not(target_os = "android"))))]
    {
        let _ = c;
        None
    }
}

/// Font files the system font manager uses that the font folders the font database reads may not hold: fonts installed
/// by app packages on Windows, and every readable font in fontconfig's sets on Linux (its configuration can point
/// anywhere).
pub(crate) fn font_files() -> Vec<PathBuf> {
    #[cfg(windows)]
    return directwrite::font_files();
    #[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
    return fontconfig::font_files();
    #[cfg(not(any(windows, all(unix, not(target_vendor = "apple"), not(target_os = "android")))))]
    Vec::new()
}

/// A font file's path as the system compares paths: ignoring case on Windows.
pub(crate) fn path_key(path: &std::path::Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) { text.to_lowercase() } else { text.into_owned() }
}

/// The face the system font manager takes for a family in a style (`SKTypeface.FromFamilyName`): `Some(None)` when it
/// has no such family, `None` where the font database matches families instead (macOS, or Linux without fontconfig's
/// fonts). `usable` says whether the core can draw a face (fontconfig can give formats the font database can't read).
pub(crate) fn match_face(family: &str, weight: u16, italic: bool, usable: &dyn Fn(&SystemFace) -> bool) -> Option<Option<SystemFace>> {
    #[cfg(windows)]
    let _ = usable;
    #[cfg(windows)]
    return Some(directwrite::match_face(family, weight, italic));
    #[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
    return fontconfig::available().then(|| fontconfig::match_face(family, weight, italic, usable));
    #[cfg(not(any(windows, all(unix, not(target_vendor = "apple"), not(target_os = "android")))))]
    {
        let _ = (family, weight, italic, usable);
        None
    }
}

/// The face Skia falls back to for a family that isn't installed, where the system decides it (fontconfig's match for
/// no family on Linux); `None` elsewhere or without fontconfig.
pub(crate) fn default_face(weight: u16, italic: bool) -> Option<SystemFace> {
    #[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
    return fontconfig::default_face(weight, italic);
    #[cfg(not(all(unix, not(target_vendor = "apple"), not(target_os = "android"))))]
    {
        let _ = (weight, italic);
        None
    }
}

/// An image a system decoder returned: straight BGRA, row by row, `width * 4` bytes a row.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct SystemImage {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    /// Its ICC colour profile, when it has one.
    pub profile: Option<Vec<u8>>,
}

/// Decodes a HEIF file (HEIC, AVIF) through the system's codecs: WIC's HEIF decoder on Windows (#1022). C# can open
/// neither anywhere (#1028), so Linux and macOS have no decoder, as C# has none there. `None` where the system has
/// no decoder or codec for the file, or the file is damaged; `max_bytes` caps the decoded pixels.
pub(crate) fn decode_heif(bytes: &[u8], max_bytes: u64) -> Option<SystemImage> {
    #[cfg(windows)]
    return wic::decode_heif(bytes, max_bytes);
    #[cfg(not(windows))]
    {
        let _ = (bytes, max_bytes);
        None
    }
}
