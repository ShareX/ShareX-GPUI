//! Skia's FreeType scaler context (`SkScalerContext_FreeType`, `SkFontHost_FreeType.cpp` and
//! `SkFontHost_FreeType_common.cpp` in the Skia SkiaSharp 3.119 builds), which draws C#'s text on Linux, for the faces
//! fontconfig matches (`SkTypeface_fontconfig`):
//! - the face opened at fontconfig's index (a variable font's named instance in its high bits), with a variable font's
//!   default coordinates set otherwise (`setupAxes`), and the symbol charmap when it has no Unicode one;
//! - fontconfig's synthetic oblique (`FC_MATRIX`, put in front of the device matrix) and bold (`FC_EMBOLDEN`:
//!   `FT_Outline_Embolden` by a 24th of the size), as its `onFilterRec` applies them;
//! - the hinting the text layer's mode asks for, full hinting turned into normal and none at all through a rotated or
//!   skewed matrix (`onFilterRec`), as load flags: the mono target for BW masks, `FT_LOAD_TARGET_LIGHT` (FreeType's
//!   light autohinter) for slight hinting, `FT_LOAD_TARGET_NORMAL` (the font's own instructions) for normal;
//! - linear advances for slight and no hinting, FreeType's hinted ones otherwise, which move the glyphs too;
//! - the size from `computeMatrices(kFull)` with the rest of the matrix through `FT_Set_Transform`, in 16.16;
//! - masks from `FT_Outline_Get_Bitmap` over the outline moved by the subpixel step, pre-blended afterwards as
//!   DirectWrite's are (SkiaSharp defines `SK_GAMMA_APPLY_TO_A8`, so `onFilterRec` keeps the pre-blend);
//! - font metrics from the face's ascender and descender, or the OS/2 typographic ones with `USE_TYPO_METRICS`;
//! - a bitmap-only font (colour emoji in CBDT) at the bitmap strike `chooseBitmapStrike` picks, its matrix scaled by
//!   the size over the strike's, with the strike's line metrics; a colour (BGRA) glyph is scaled into an ARGB image
//!   as `generateGlyphImage` draws it (bilinear, nearest mipmap level).
//!
//! FreeType is the system's `libfreetype`, through `freetype-sys` (which GPUI's font-kit already links); SkiaSharp
//! bundles its own build of FreeType 2.13.2, so hinting can differ where FreeType changed since. COLR colour layers,
//! and grey or mono bitmap fonts, aren't drawn this way yet: the core fills outlines for the first and draws nothing
//! for the second.

use std::ffi::{c_int, c_long, c_short, c_uchar, c_uint, c_ulong, c_ushort, c_void};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use freetype_sys::{
    FT_BBox, FT_Bitmap, FT_Done_Face, FT_Face, FT_Fixed, FT_Get_Char_Index, FT_Get_Sfnt_Table, FT_Init_FreeType,
    FT_Library, FT_Load_Glyph, FT_Matrix, FT_MulFix, FT_New_Face, FT_Outline, FT_Outline_Decompose, FT_Outline_Embolden, FT_Outline_Funcs,
    FT_Outline_Get_Bitmap, FT_Outline_Get_CBox, FT_Outline_Translate, FT_Select_Charmap, FT_Set_Char_Size, FT_Set_Transform, FT_Set_Var_Design_Coordinates,
    FT_Select_Size, FT_Size, FT_Vector, FT_ENCODING_MS_SYMBOL, FT_FACE_FLAG_FIXED_SIZES, FT_FACE_FLAG_MULTIPLE_MASTERS, FT_FACE_FLAG_SCALABLE,
    FT_GLYPH_FORMAT_BITMAP, FT_GLYPH_FORMAT_OUTLINE, FT_LOAD_COLOR, FT_LOAD_IGNORE_GLOBAL_ADVANCE_WIDTH, FT_LOAD_NO_BITMAP, FT_LOAD_NO_HINTING,
    FT_LOAD_TARGET_LIGHT, FT_LOAD_TARGET_MONO, FT_LOAD_TARGET_NORMAL, FT_PIXEL_MODE_BGRA, FT_PIXEL_MODE_GRAY, FT_PIXEL_MODE_MONO,
};

use super::{ColorLayer, GlyphFace, GlyphImage, OutlineVerb, StrikeSpec, SystemMetrics};
use crate::font::Hinting;
use crate::glyphs::glyph_image_fits;

unsafe extern "C" {
    // Sizes are in FreeType since 2.1, but the binding doesn't declare them.
    fn FT_New_Size(face: FT_Face, size: *mut FT_Size) -> c_int;
    fn FT_Activate_Size(size: FT_Size) -> c_int;
    fn FT_Done_Size(size: FT_Size) -> c_int;
}

/// `FT_LOAD_BITMAP_METRICS_ONLY` (2.7.1), which the binding doesn't declare.
const LOAD_BITMAP_METRICS_ONLY: i32 = 1 << 22;
/// `ft_sfnt_os2`.
const SFNT_OS2: c_uint = 2;

/// The start of FreeType's `TT_OS2`, as far as Skia reads it.
#[repr(C)]
struct Os2 {
    version: c_ushort,
    x_avg_char_width: c_short,
    us_weight_class: c_ushort,
    us_width_class: c_ushort,
    fs_type: c_ushort,
    y_subscript: [c_short; 4],
    y_superscript: [c_short; 4],
    y_strikeout_size: c_short,
    y_strikeout_position: c_short,
    s_family_class: c_short,
    panose: [c_uchar; 10],
    ul_unicode_range: [c_ulong; 4],
    ach_vend_id: [c_uchar; 4],
    fs_selection: c_ushort,
    us_first_char_index: c_ushort,
    us_last_char_index: c_ushort,
    s_typo_ascender: c_short,
    s_typo_descender: c_short,
    s_typo_line_gap: c_short,
}

/// The FreeType library and the faces opened in it. Every FreeType call holds the lock, as Skia's `f_t_mutex` makes
/// every call wait for the one before.
struct State {
    library: FT_Library,
    faces: Vec<Face>,
}

// SAFETY: the library and its faces are only used while the state's lock is held.
unsafe impl Send for State {}

/// A face as Skia's fontconfig typeface opens it, and what fontconfig synthesises for it.
struct Face {
    key: FaceKey,
    face: FT_Face,
    /// `FC_MATRIX` as `onFilterRec` puts it in front of the device matrix (scale x, skew x, skew y, scale y).
    matrix: Option<[f32; 4]>,
    /// `FC_EMBOLDEN`.
    embolden: bool,
}

/// The file, fontconfig's index, the synthetic matrix's bits and the synthetic bold.
type FaceKey = (PathBuf, i64, Option<[u64; 4]>, bool);

fn state() -> Option<MutexGuard<'static, State>> {
    static STATE: OnceLock<Option<Mutex<State>>> = OnceLock::new();
    let state = STATE.get_or_init(|| {
        let mut library = std::ptr::null_mut();
        // `FT_Init_FreeType` is `FT_New_Library`, `FT_Add_Default_Modules` and `FT_Set_Default_Properties`, as Skia's
        // `FreeTypeLibrary` makes its library; the LCD filter it sets changes no grey or BW mask.
        (unsafe { FT_Init_FreeType(&mut library) } == 0).then(|| Mutex::new(State { library, faces: Vec::new() }))
    });
    state.as_ref().map(|s| s.lock().unwrap_or_else(|e| e.into_inner()))
}

/// The face of a fontconfig match for drawing glyphs: the file opened at fontconfig's index (`FC_INDEX`, a variable
/// font's named instance in its high 16 bits), with fontconfig's synthetic oblique matrix (`xx`, `xy`, `yx`, `yy`, y
/// up) and bold. `None` when FreeType can't open it, or it has neither outlines nor bitmap strikes.
pub(crate) fn register(path: &Path, index: i64, matrix: Option<[f64; 4]>, embolden: bool) -> Option<GlyphFace> {
    let mut state = state()?;
    let key: FaceKey = (path.to_path_buf(), index, matrix.map(|m| m.map(f64::to_bits)), embolden);
    if let Some(i) = state.faces.iter().position(|f| f.key == key) {
        return Some(GlyphFace(i as u32));
    }
    let name = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    let mut face = std::ptr::null_mut();
    if unsafe { FT_New_Face(state.library, name.as_ptr(), index as c_long, &mut face) } != 0 || face.is_null() {
        return None;
    }
    unsafe {
        if (*face).face_flags & (FT_FACE_FLAG_SCALABLE | FT_FACE_FLAG_FIXED_SIZES) == 0 {
            FT_Done_Face(face);
            return None;
        }
        // `setupAxes`: without a named instance, the axis values Skia's font data has, which for fontconfig's typeface
        // are none, so FreeType sets each axis to its default.
        if (*face).face_flags & FT_FACE_FLAG_MULTIPLE_MASTERS != 0 && index <= 0xFFFF {
            FT_Set_Var_Design_Coordinates(face, 0, std::ptr::null());
        }
        if (*face).charmap.is_null() {
            FT_Select_Charmap(face, FT_ENCODING_MS_SYMBOL);
        }
    }
    // `fm.setAll(xx, -xy, 0, -yx, yy, 0, ...)`: y up to y down.
    let matrix = matrix.map(|m| [m[0] as f32, -(m[1] as f32), -(m[2] as f32), m[3] as f32]);
    state.faces.push(Face { key, face, matrix, embolden });
    Some(GlyphFace(state.faces.len() as u32 - 1))
}

/// A character's glyph (`onCharsToGlyphs`: `FT_Get_Char_Index` in the face's charmap); 0 when the face has none.
pub(crate) fn glyph_index(face: GlyphFace, c: char) -> Option<u16> {
    let state = state()?;
    let face = state.faces.get(face.0 as usize)?.face;
    Some(unsafe { FT_Get_Char_Index(face, c as c_ulong) } as u16)
}

/// `SkScalarToFDot6`: `(int)(x * 64)`.
fn to_fdot6(x: f32) -> c_long {
    (x * 64.0) as c_long
}

/// `SkFDot6ToScalar`.
fn from_fdot6(x: c_long) -> f32 {
    x as f32 * 0.015625
}

/// `SkScalarToFixed`: `sk_float_saturate2int(x * 65536)`.
fn to_fixed(x: f32) -> FT_Fixed {
    let v = x * 65536.0;
    (if v.is_nan() { 0.0 } else { v.clamp(-2147483520.0, 2147483520.0) }) as i32 as FT_Fixed
}

/// `SkFixedToScalar`.
fn from_fixed(x: FT_Fixed) -> f32 {
    x as f32 * (1.0 / 65536.0)
}

/// `SkMatrix::setConcat` of two 2x2 matrices (scale x, skew x, skew y, scale y), each sum of products in doubles.
fn concat(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let mad = |p: f32, q: f32, r: f32, s: f32| (p as f64 * q as f64 + r as f64 * s as f64) as f32;
    [mad(a[0], b[0], a[1], b[2]), mad(a[0], b[1], a[1], b[3]), mad(a[2], b[0], a[3], b[2]), mad(a[2], b[1], a[3], b[3])]
}

/// `computeMatrices` with `kFull`, as FreeType's scaler context decomposes the total matrix `a`: the scale on each axis
/// of the matrix with its baseline rotation removed, and the rest of the matrix with that scale taken out (scale x,
/// skew x, skew y, scale y, as `SkMatrix` holds them). `None` when the matrix is degenerate.
fn compute_matrices_full(a: &[f32; 9]) -> Option<((f32, f32), [f32; 4])> {
    let (sx, kx, ky, sy) = (a[0], a[1], a[3], a[4]);
    let skewed_or_flipped = kx != 0.0 || ky != 0.0 || sx < 0.0 || sy < 0.0;
    let (ga_sx, ga_sy) = if skewed_or_flipped { crate::glyphs::givens_scales(a) } else { (sx, sy) };
    const NEARLY_ZERO: f32 = 1.0 / 4096.0;
    if ga_sx.abs() <= NEARLY_ZERO || ga_sy.abs() <= NEARLY_ZERO || !a.iter().all(|v| v.is_finite()) {
        return None;
    }
    let s = (ga_sx.abs(), ga_sy.abs());
    if !skewed_or_flipped {
        return Some((s, [1.0, 0.0, 0.0, 1.0]));
    }
    // `sA = A; sA.preScale(1 / s.x, 1 / s.y)`: the columns scaled.
    let (ix, iy) = (1.0 / s.0, 1.0 / s.1);
    Some((s, [sx * ix, kx * iy, ky * ix, sy * iy]))
}

/// `chooseBitmapStrike`: the strike of the size asked for (`y_ppem`, 26.6), else the smallest larger one, else the
/// largest.
unsafe fn choose_bitmap_strike(face: FT_Face, requested: c_long) -> Option<c_int> {
    let (count, sizes) = unsafe { ((*face).num_fixed_sizes, (*face).available_sizes) };
    if sizes.is_null() {
        return None;
    }
    let (mut chosen, mut chosen_ppem): (Option<c_int>, c_long) = (None, 0);
    for index in 0..count {
        let ppem = unsafe { (*sizes.add(index as usize)).y_ppem };
        if ppem == requested {
            return Some(index);
        }
        let better = if chosen_ppem < requested { chosen_ppem < ppem } else { requested < ppem && ppem < chosen_ppem };
        if better {
            chosen = Some(index);
            chosen_ppem = ppem;
        }
    }
    chosen
}

/// A strike of Skia's FreeType scaler context: its own `FT_Size` of the face, the load flags, the size and the rest
/// of the matrix.
pub(crate) struct Strike {
    face: u32,
    size: FT_Size,
    load_flags: i32,
    linear_metrics: bool,
    subpixel: bool,
    bw: bool,
    embolden: bool,
    /// fontconfig's synthetic oblique (`FC_MATRIX`), which `onFilterRec` puts in front of the device matrix.
    synthetic: Option<[f32; 4]>,
    /// `fScale`.
    scale: (f32, f32),
    /// `fMatrix22Scalar` (scale x, skew x, skew y, scale y).
    matrix_scalar: [f32; 4],
    matrix: FT_Matrix,
    glyph_count: u32,
    /// A bitmap-only face at one of its bitmap strikes (`fStrikeIndex`).
    bitmaps: bool,
}

// SAFETY: the size is only used while the state's lock is held.
unsafe impl Send for Strike {}
unsafe impl Sync for Strike {}

impl Drop for Strike {
    fn drop(&mut self) {
        if let Some(_state) = state() {
            unsafe { FT_Done_Size(self.size) };
        }
    }
}

impl Strike {
    pub(crate) fn new(face: GlyphFace, spec: &StrikeSpec) -> Option<Strike> {
        let state = state()?;
        let entry = state.faces.get(face.0 as usize)?;
        let ft = entry.face;
        // `SkTypeface_fontconfig::onFilterRec`: the synthetic matrix in front of the device matrix.
        let post = match entry.matrix {
            Some(m) => concat(spec.post, m),
            None => spec.post,
        };
        // `SkTypeface_FreeType::onFilterRec`: the size capped, full hinting made normal (no LCD), none when rotated or
        // skewed.
        let size = spec.size.min(16384.0);
        let axis_aligned = spec.skew_x == 0.0 && ((post[1] == 0.0 && post[2] == 0.0) || (post[0] == 0.0 && post[3] == 0.0));
        let hinting = match spec.hinting {
            _ if !axis_aligned => Hinting::None,
            Hinting::Full => Hinting::Normal,
            h => h,
        };
        // The load flags (the constructor).
        let mut linear_metrics = false;
        let mut load_flags;
        if spec.aliased {
            load_flags = FT_LOAD_TARGET_MONO;
            if hinting == Hinting::None {
                load_flags |= FT_LOAD_NO_HINTING;
                linear_metrics = true;
            }
        } else {
            load_flags = match hinting {
                Hinting::None => {
                    linear_metrics = true;
                    FT_LOAD_NO_HINTING
                }
                Hinting::Slight => {
                    linear_metrics = true;
                    FT_LOAD_TARGET_LIGHT
                }
                Hinting::Normal | Hinting::Full => FT_LOAD_TARGET_NORMAL,
            };
        }
        // Embedded bitmaps are off (SkFont's default), and advances ignore `hdmx` as fontconfig and cairo do.
        load_flags |= FT_LOAD_NO_BITMAP | FT_LOAD_IGNORE_GLOBAL_ADVANCE_WIDTH;
        // `getSingleMatrix`: the text matrix, then the device matrix; `computeMatrices(kFull)`.
        let text = crate::glyphs::text_matrix_of(size, spec.skew_x);
        let a = crate::geometry::Matrix::concat(&crate::geometry::Matrix::new([post[0], post[1], 0.0, post[2], post[3], 0.0, 0.0, 0.0, 1.0]), &text).values;
        let ((sx, sy), mut remaining) = compute_matrices_full(&a)?;
        let mut ft_size = std::ptr::null_mut();
        let bitmaps = unsafe { (*ft).face_flags } & FT_FACE_FLAG_SCALABLE == 0;
        unsafe {
            if FT_New_Size(ft, &mut ft_size) != 0 || ft_size.is_null() {
                return None;
            }
            if FT_Activate_Size(ft_size) != 0 {
                FT_Done_Size(ft_size);
                return None;
            }
            if bitmaps {
                // A bitmap-only face: the strike nearest the size, the matrix scaled by the size over the strike's
                // (`preScale`), no linear metrics, and its bitmaps loaded (with their colour).
                let Some(index) = choose_bitmap_strike(ft, to_fdot6(sy)) else {
                    FT_Done_Size(ft_size);
                    return None;
                };
                if FT_Select_Size(ft, index) != 0 {
                    FT_Done_Size(ft_size);
                    return None;
                }
                let size = (*ft).size;
                let (kx, ky) = (sx / (*size).metrics.x_ppem as f32, sy / (*size).metrics.y_ppem as f32);
                remaining = [remaining[0] * kx, remaining[1] * ky, remaining[2] * kx, remaining[3] * ky];
                linear_metrics = false;
                load_flags = (load_flags & !FT_LOAD_NO_BITMAP) | FT_LOAD_COLOR;
            } else if FT_Set_Char_Size(ft, to_fdot6(sx), to_fdot6(sy), 72, 72) != 0 {
                FT_Done_Size(ft_size);
                return None;
            } else if sx < 1.0 || sy < 1.0 {
                // FreeType can't take sizes below 1: the matrix makes up for the size it chose.
                let upem = (*ft).units_per_EM as f32;
                let size = (*ft).size;
                let x_ppem = upem * from_fixed((*size).metrics.x_scale) / 64.0;
                let y_ppem = upem * from_fixed((*size).metrics.y_scale) / 64.0;
                // `preScale`: columns scaled.
                let (kx, ky) = (sx / x_ppem, sy / y_ppem);
                remaining = [remaining[0] * kx, remaining[1] * ky, remaining[2] * kx, remaining[3] * ky];
            }
        }
        let matrix = FT_Matrix { xx: to_fixed(remaining[0]), xy: to_fixed(-remaining[1]), yx: to_fixed(-remaining[2]), yy: to_fixed(remaining[3]) };
        let glyph_count = unsafe { (*ft).num_glyphs } as u32;
        Some(Strike {
            face: face.0,
            size: ft_size,
            load_flags,
            linear_metrics,
            subpixel: spec.subpixel && !spec.aliased,
            bw: spec.aliased,
            embolden: entry.embolden,
            synthetic: entry.matrix,
            scale: (sx, sy),
            matrix_scalar: remaining,
            matrix,
            glyph_count,
            bitmaps,
        })
    }

    /// Whether the strike's glyphs are a bitmap-only face's bitmaps, which [`Self::image`] gives as colour images.
    pub(crate) fn bitmap_glyphs(&self) -> bool {
        self.bitmaps
    }

    /// `setupSize`: the strike's size made the face's and its matrix the face's transform, under the lock.
    fn setup(&self) -> Option<(MutexGuard<'static, State>, FT_Face)> {
        let state = state()?;
        let face = state.faces.get(self.face as usize)?.face;
        let mut matrix = self.matrix;
        unsafe {
            if FT_Activate_Size(self.size) != 0 {
                return None;
            }
            FT_Set_Transform(face, &mut matrix, std::ptr::null_mut());
        }
        Some((state, face))
    }

    /// `fPost2x2` as `onFilterRec` leaves it: fontconfig's synthetic oblique in front of `post`.
    pub(crate) fn filtered_post(&self, post: [f32; 4]) -> [f32; 4] {
        match self.synthetic {
            Some(m) => concat(post, m),
            None => post,
        }
    }

    /// `emboldenIfNeeded` for an outline: `FT_Outline_Embolden` by the size over 24.
    fn embolden_if_needed(&self, face: FT_Face) {
        if self.embolden {
            unsafe {
                let strength = FT_MulFix((*face).units_per_EM as c_long, (*(*face).size).metrics.y_scale) / 24;
                FT_Outline_Embolden(std::ptr::addr_of_mut!((*(*face).glyph).outline), strength);
            }
        }
    }

    pub(crate) fn render_size(&self) -> f32 {
        self.scale.1
    }

    /// `generateFontMetrics`: from the face's units for a scalable font, from the bitmap strike's line metrics for a
    /// bitmap-only one.
    pub(crate) fn metrics(&self) -> Option<SystemMetrics> {
        let (_state, face) = self.setup()?;
        if self.bitmaps {
            let size = unsafe { (*face).size };
            let (ppem, ascender, descender, height) = unsafe { ((*size).metrics.y_ppem as f32, (*size).metrics.ascender, (*size).metrics.descender, (*size).metrics.height) };
            if ppem == 0.0 {
                return None;
            }
            let ascent = -(ascender as f32) / (ppem * 64.0);
            let descent = -(descender as f32) / (ppem * 64.0);
            let leading = (height as f32) / (ppem * 64.0) + ascent - descent;
            let leading = if leading < 0.0 { 0.0 } else { leading };
            let s = self.scale.1;
            return Some(SystemMetrics { ascent: ascent * s, descent: descent * s, leading: leading * s });
        }
        // Fields read through the pointer: a reference to the record would claim its null `generic.finalizer` valid.
        let (upem, face_ascender, face_descender, face_height) = unsafe { ((*face).units_per_EM as f32, (*face).ascender, (*face).descender, (*face).height) };
        if upem == 0.0 {
            return None;
        }
        let os2 = unsafe { FT_Get_Sfnt_Table(face, SFNT_OS2) } as *const Os2;
        const USE_TYPO_METRICS: c_ushort = 1 << 7;
        let (ascent, descent, leading) = match unsafe { os2.as_ref() } {
            Some(o) if o.version != 0xFFFF && o.fs_selection & USE_TYPO_METRICS != 0 => {
                (-(o.s_typo_ascender as f32) / upem, -(o.s_typo_descender as f32) / upem, o.s_typo_line_gap as f32 / upem)
            }
            _ => (-(face_ascender as f32) / upem, -(face_descender as f32) / upem, (face_height as i32 + (face_descender as i32 - face_ascender as i32)) as f32 / upem),
        };
        let leading = if leading < 0.0 { 0.0 } else { leading };
        let s = self.scale.1;
        Some(SystemMetrics { ascent: ascent * s, descent: descent * s, leading: leading * s })
    }

    /// The advance `generateMetrics` gives: the linear advance through the matrix's x scale with slight or no hinting,
    /// FreeType's hinted advance otherwise.
    pub(crate) fn advance(&self, glyph: u16) -> Option<f32> {
        if glyph as u32 >= self.glyph_count {
            return None;
        }
        let (_state, face) = self.setup()?;
        unsafe {
            if FT_Load_Glyph(face, glyph as c_uint, self.load_flags | LOAD_BITMAP_METRICS_ONLY) != 0 {
                return Some(0.0);
            }
            let slot = (*face).glyph;
            Some(if self.linear_metrics { self.matrix_scalar[0] * from_fixed((*slot).linearHoriAdvance) } else { from_fdot6((*slot).advance.x) })
        }
    }

    /// `generatePath`: the glyph's outline loaded with the strike's flags (so hinted, and through the matrix), y down;
    /// winding (Skia's paths are). `None` for a glyph without an outline.
    pub(crate) fn outline(&self, glyph: u16) -> Option<(Vec<OutlineVerb>, bool)> {
        if glyph as u32 >= self.glyph_count {
            return None;
        }
        let (_state, face) = self.setup()?;
        unsafe {
            if FT_Load_Glyph(face, glyph as c_uint, self.load_flags | FT_LOAD_NO_BITMAP) != 0 || (*(*face).glyph).format != FT_GLYPH_FORMAT_OUTLINE {
                return None;
            }
            self.embolden_if_needed(face);
            decompose(std::ptr::addr_of_mut!((*(*face).glyph).outline)).map(|verbs| (verbs, false))
        }
    }

    /// No colour layers yet (#943).
    pub(crate) fn color_layers(&self, _glyph: u16) -> Option<Vec<ColorLayer>> {
        None
    }

    /// `generateMetrics` and `generateImage` for an outline glyph: the control box moved by the subpixel step and
    /// rounded out, and the outline moved so that box's corner lands on a whole pixel, then `FT_Outline_Get_Bitmap`
    /// into a grey or mono bitmap of that size.
    pub(crate) fn image(&self, glyph: u16, sub_x: f32, sub_y: f32) -> GlyphImage {
        if glyph as u32 >= self.glyph_count {
            return GlyphImage::Empty;
        }
        let Some((state, face)) = self.setup() else { return GlyphImage::Empty };
        unsafe {
            if FT_Load_Glyph(face, glyph as c_uint, self.load_flags) != 0 {
                return GlyphImage::Empty;
            }
            let slot = (*face).glyph;
            if (*slot).format == FT_GLYPH_FORMAT_BITMAP && (*slot).bitmap.pixel_mode as u8 == FT_PIXEL_MODE_BGRA as u8 {
                return self.color_bitmap(slot, sub_x, sub_y);
            }
            if (*slot).format != FT_GLYPH_FORMAT_OUTLINE {
                return GlyphImage::Empty;
            }
            self.embolden_if_needed(face);
            let outline: *mut FT_Outline = std::ptr::addr_of_mut!((*slot).outline);
            if (*outline).n_contours == 0 {
                return GlyphImage::Empty;
            }
            let mut bbox = FT_BBox { xMin: 0, yMin: 0, xMax: 0, yMax: 0 };
            FT_Outline_Get_CBox(outline, &mut bbox);
            let (sx, sy) = if self.subpixel { (sub_x, sub_y) } else { (0.0, 0.0) };
            // `computeGlyphBounds`: the bounds offset by the step, then `roundOut`.
            let (l, t, r, b) = (from_fdot6(bbox.xMin) + sx, -from_fdot6(bbox.yMax) + sy, from_fdot6(bbox.xMax) + sx, -from_fdot6(bbox.yMin) + sy);
            if !(l < r && t < b) {
                return GlyphImage::Empty;
            }
            let (left, top, right, bottom) = (l.floor() as i32, t.floor() as i32, r.ceil() as i32, b.ceil() as i32);
            if !glyph_image_fits(left, top, right, bottom) {
                return GlyphImage::Empty;
            }
            let (width, height) = ((right - left) as u32, (bottom - top) as u32);
            // `SkFixedToFDot6` of the step, y negated (FreeType's y goes up).
            let dx = ((sx * 65536.0) as c_long) >> 10;
            let dy = -(((sy * 65536.0) as c_long) >> 10);
            FT_Outline_Translate(outline, dx - ((bbox.xMin + dx) & !63), dy - ((bbox.yMin + dy) & !63));
            let pitch = if self.bw { width.div_ceil(8) } else { width };
            let mut buffer = vec![0u8; (pitch * height) as usize];
            let target = FT_Bitmap {
                rows: height as c_int,
                width: width as c_int,
                pitch: pitch as c_int,
                buffer: buffer.as_mut_ptr(),
                num_grays: 256,
                pixel_mode: if self.bw { FT_PIXEL_MODE_MONO } else { FT_PIXEL_MODE_GRAY } as _,
                palette_mode: 0,
                palette: std::ptr::null_mut(),
            };
            FT_Outline_Get_Bitmap(state.library, outline, &target);
            let coverage = if self.bw {
                (0..height)
                    .flat_map(|row| {
                        let line = &buffer[(row * pitch) as usize..];
                        (0..width).map(move |col| if line[(col / 8) as usize] & (0x80 >> (col % 8)) != 0 { 255 } else { 0 })
                    })
                    .collect()
            } else {
                buffer
            };
            GlyphImage::Mask { left, top, width, height, bw: self.bw, coverage }
        }
    }

    /// `generateMetrics` and `generateGlyphImage` for a colour bitmap glyph: the bitmap's rectangle through
    /// `fMatrix22Scalar`, moved by the subpixel step (`shouldSubpixelBitmap`, always for a bitmap-only face), rounded
    /// out; then the premultiplied BGRA bitmap drawn on a transparent canvas translated to those bounds, through the
    /// matrix and the step and moved to the bitmap's origin, bilinear with the nearest mipmap level.
    unsafe fn color_bitmap(&self, slot: freetype_sys::FT_GlyphSlot, sub_x: f32, sub_y: f32) -> GlyphImage {
        let (bw, bh, pitch, buffer, bl, bt) = unsafe {
            let b = std::ptr::addr_of!((*slot).bitmap);
            ((*b).width, (*b).rows, (*b).pitch, (*b).buffer, (*slot).bitmap_left, (*slot).bitmap_top)
        };
        if bw <= 0 || bh <= 0 || buffer.is_null() || (pitch.unsigned_abs() as usize) < bw as usize * 4 {
            return GlyphImage::Empty;
        }
        let m = self.matrix_scalar;
        let (dx, dy) = if self.subpixel && (sub_x != 0.0 || sub_y != 0.0) { (sub_x, sub_y) } else { (0.0, 0.0) };
        // `mapRect` of the bitmap's rectangle (y down), then `offset` by the step and `roundOut`.
        let (x0, y0, x1, y1) = (bl as f32, -bt as f32, (bl + bw) as f32, (bh - bt) as f32);
        let corners = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].map(|(x, y)| (m[0] * x + m[1] * y, m[2] * x + m[3] * y));
        let (mut l, mut t, mut r, mut b) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
        for (x, y) in corners {
            (l, t, r, b) = (l.min(x), t.min(y), r.max(x), b.max(y));
        }
        let (l, t, r, b) = (l + dx, t + dy, r + dx, b + dy);
        if !(l < r && t < b) {
            return GlyphImage::Empty;
        }
        let (left, top, right, bottom) = (l.floor() as i32, t.floor() as i32, r.ceil() as i32, b.ceil() as i32);
        if !glyph_image_fits(left, top, right, bottom) {
            return GlyphImage::Empty;
        }
        let (width, height) = ((right - left) as u32, (bottom - top) as u32);
        // The bitmap as an N32 premultiplied image (FreeType's BGRA is premultiplied already).
        let Some(mut source) = tiny_skia::Pixmap::new(bw as u32, bh as u32) else { return GlyphImage::Empty };
        // `copyFTBitmap`: with a negative pitch the rows run up from the end of the buffer.
        let first = if pitch < 0 { unsafe { buffer.offset(-(pitch as isize) * (bh as isize - 1)) } } else { buffer };
        for (row, out) in source.data_mut().chunks_exact_mut(bw as usize * 4).enumerate() {
            let line = unsafe { std::slice::from_raw_parts(first.offset(row as isize * pitch as isize), bw as usize * 4) };
            for (px, bgra) in out.as_chunks_mut::<4>().0.iter_mut().zip(line.as_chunks::<4>().0) {
                *px = [bgra[2], bgra[1], bgra[0], bgra[3]];
            }
        }
        let Some(mut target) = tiny_skia::Pixmap::new(width, height) else { return GlyphImage::Empty };
        // `canvas.translate(-left, -top)`, `concat(bitmapMatrix)` (the matrix with the step after it), then
        // `translate(bitmap_left, -bitmap_top)`, as `SkMatrix` concatenates them.
        let bitmap_matrix = crate::geometry::Matrix::new([m[0], m[1], dx, m[2], m[3], dy, 0.0, 0.0, 1.0]);
        let matrix = if m[1] == 0.0 && m[2] == 0.0 {
            let tx = 1.0 * dx + -left as f32;
            let ty = 1.0 * dy + -top as f32;
            crate::geometry::Matrix::new([m[0], 0.0, tx + m[0] * bl as f32, 0.0, m[3], ty + m[3] * -bt as f32, 0.0, 0.0, 1.0])
        } else {
            let to_bounds = crate::geometry::Matrix::translation(-left as f32, -top as f32);
            let to_origin = crate::geometry::Matrix::translation(bl as f32, -bt as f32);
            crate::geometry::Matrix::concat(&crate::geometry::Matrix::concat(&to_bounds, &bitmap_matrix), &to_origin)
        };
        crate::resample::draw_image(&mut target, &source, &matrix, crate::resample::Sampling::LinearMipmapNearest, false);
        let pixels = target.data().as_chunks::<4>().0.to_vec();
        GlyphImage::Bitmap { left, top, width, height, pixels }
    }
}

/// `SkFTGeometrySink` over `FT_Outline_Decompose`: a contour's move only once it draws something, each contour closed,
/// conics as quadratics; points from 26.6, y negated.
unsafe fn decompose(outline: *mut FT_Outline) -> Option<Vec<OutlineVerb>> {
    struct Sink {
        verbs: Vec<OutlineVerb>,
        started: bool,
        current: (c_long, c_long),
    }
    impl Sink {
        fn going_to(&mut self, p: &FT_Vector) {
            if !self.started {
                self.started = true;
                self.verbs.push(OutlineVerb::Move(from_fdot6(self.current.0), -from_fdot6(self.current.1)));
            }
            self.current = (p.x, p.y);
        }
        fn is_not(&self, p: &FT_Vector) -> bool {
            self.current != (p.x, p.y)
        }
    }
    extern "C" fn move_to(to: *const FT_Vector, user: *mut c_void) -> c_int {
        let (sink, to) = unsafe { (&mut *(user as *mut Sink), &*to) };
        if sink.started {
            sink.verbs.push(OutlineVerb::Close);
            sink.started = false;
        }
        sink.current = (to.x, to.y);
        0
    }
    extern "C" fn line_to(to: *const FT_Vector, user: *mut c_void) -> c_int {
        let (sink, to) = unsafe { (&mut *(user as *mut Sink), &*to) };
        if sink.is_not(to) {
            sink.going_to(to);
            sink.verbs.push(OutlineVerb::Line(from_fdot6(to.x), -from_fdot6(to.y)));
        }
        0
    }
    extern "C" fn conic_to(control: *const FT_Vector, to: *const FT_Vector, user: *mut c_void) -> c_int {
        let (sink, c, to) = unsafe { (&mut *(user as *mut Sink), &*control, &*to) };
        if sink.is_not(c) || sink.is_not(to) {
            sink.going_to(to);
            sink.verbs.push(OutlineVerb::Quad(from_fdot6(c.x), -from_fdot6(c.y), from_fdot6(to.x), -from_fdot6(to.y)));
        }
        0
    }
    extern "C" fn cubic_to(c1: *const FT_Vector, c2: *const FT_Vector, to: *const FT_Vector, user: *mut c_void) -> c_int {
        let (sink, c1, c2, to) = unsafe { (&mut *(user as *mut Sink), &*c1, &*c2, &*to) };
        if sink.is_not(c1) || sink.is_not(c2) || sink.is_not(to) {
            sink.going_to(to);
            sink.verbs.push(OutlineVerb::Cubic(from_fdot6(c1.x), -from_fdot6(c1.y), from_fdot6(c2.x), -from_fdot6(c2.y), from_fdot6(to.x), -from_fdot6(to.y)));
        }
        0
    }
    let funcs = FT_Outline_Funcs { move_to, line_to, conic_to, cubic_to, shift: 0, delta: 0 };
    let mut sink = Sink { verbs: Vec::new(), started: false, current: (0, 0) };
    if unsafe { FT_Outline_Decompose(outline, &funcs, &mut sink as *mut Sink as *mut c_void) } != 0 {
        return None;
    }
    if sink.started {
        sink.verbs.push(OutlineVerb::Close);
    }
    Some(sink.verbs)
}
