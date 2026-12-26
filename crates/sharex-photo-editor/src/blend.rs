//! Blend modes (`Core/BlendModes.cs`): the modes, their menu groups and names, the Skia equivalents the compositor
//! draws with, and the CPU blend maths for the modes Skia does not have (and for painting).

use std::cell::Cell;

use sharex_l10n::{Key, photo_editor as s};
use tiny_skia::Pixmap;

use crate::color::{self, pack};
use crate::geometry::{PointI, RectI};
use crate::skia::SkBlend;

/// A layer or paint blend mode (`LayerBlendMode`), in the C# declaration order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LayerBlendMode {
    #[default]
    Normal,
    Dissolve,
    Darken,
    Multiply,
    ColorBurn,
    LinearBurn,
    DarkerColor,
    Lighten,
    Screen,
    ColorDodge,
    LinearDodge,
    LighterColor,
    Overlay,
    SoftLight,
    HardLight,
    VividLight,
    LinearLight,
    PinLight,
    HardMix,
    Difference,
    Exclusion,
    Subtract,
    Divide,
    Hue,
    Saturation,
    Color,
    Luminosity,
    PassThrough,
    Behind,
    Clear,
}

use LayerBlendMode as M;

impl LayerBlendMode {
    /// Every mode, in declaration order.
    pub const ALL: [LayerBlendMode; 30] = [
        M::Normal,
        M::Dissolve,
        M::Darken,
        M::Multiply,
        M::ColorBurn,
        M::LinearBurn,
        M::DarkerColor,
        M::Lighten,
        M::Screen,
        M::ColorDodge,
        M::LinearDodge,
        M::LighterColor,
        M::Overlay,
        M::SoftLight,
        M::HardLight,
        M::VividLight,
        M::LinearLight,
        M::PinLight,
        M::HardMix,
        M::Difference,
        M::Exclusion,
        M::Subtract,
        M::Divide,
        M::Hue,
        M::Saturation,
        M::Color,
        M::Luminosity,
        M::PassThrough,
        M::Behind,
        M::Clear,
    ];

    /// The C# enum member name, which the project file stores.
    pub fn id(self) -> &'static str {
        match self {
            M::Normal => "Normal",
            M::Dissolve => "Dissolve",
            M::Darken => "Darken",
            M::Multiply => "Multiply",
            M::ColorBurn => "ColorBurn",
            M::LinearBurn => "LinearBurn",
            M::DarkerColor => "DarkerColor",
            M::Lighten => "Lighten",
            M::Screen => "Screen",
            M::ColorDodge => "ColorDodge",
            M::LinearDodge => "LinearDodge",
            M::LighterColor => "LighterColor",
            M::Overlay => "Overlay",
            M::SoftLight => "SoftLight",
            M::HardLight => "HardLight",
            M::VividLight => "VividLight",
            M::LinearLight => "LinearLight",
            M::PinLight => "PinLight",
            M::HardMix => "HardMix",
            M::Difference => "Difference",
            M::Exclusion => "Exclusion",
            M::Subtract => "Subtract",
            M::Divide => "Divide",
            M::Hue => "Hue",
            M::Saturation => "Saturation",
            M::Color => "Color",
            M::Luminosity => "Luminosity",
            M::PassThrough => "PassThrough",
            M::Behind => "Behind",
            M::Clear => "Clear",
        }
    }

    pub fn from_id(id: &str) -> Option<LayerBlendMode> {
        Self::ALL.into_iter().find(|m| m.id() == id)
    }

    /// The name shown in the blend mode menus (`BlendModes.GetName`).
    pub fn name_key(self) -> Key {
        match self {
            M::Normal => s::BlendModes_Normal,
            M::Dissolve => s::BlendModes_Dissolve,
            M::Darken => s::BlendModes_Darken,
            M::Multiply => s::BlendModes_Multiply,
            M::ColorBurn => s::BlendModes_ColorBurn,
            M::LinearBurn => s::BlendModes_LinearBurn,
            M::DarkerColor => s::BlendModes_DarkerColor,
            M::Lighten => s::BlendModes_Lighten,
            M::Screen => s::BlendModes_Screen,
            M::ColorDodge => s::BlendModes_ColorDodge,
            M::LinearDodge => s::BlendModes_LinearDodge,
            M::LighterColor => s::BlendModes_LighterColor,
            M::Overlay => s::BlendModes_Overlay,
            M::SoftLight => s::BlendModes_SoftLight,
            M::HardLight => s::BlendModes_HardLight,
            M::VividLight => s::BlendModes_VividLight,
            M::LinearLight => s::BlendModes_LinearLight,
            M::PinLight => s::BlendModes_PinLight,
            M::HardMix => s::BlendModes_HardMix,
            M::Difference => s::BlendModes_Difference,
            M::Exclusion => s::BlendModes_Exclusion,
            M::Subtract => s::BlendModes_Subtract,
            M::Divide => s::BlendModes_Divide,
            M::Hue => s::BlendModes_Hue,
            M::Saturation => s::BlendModes_Saturation,
            M::Color => s::BlendModes_Color,
            M::Luminosity => s::BlendModes_Luminosity,
            M::PassThrough => s::BlendModes_PassThrough,
            M::Behind => s::BlendModes_Behind,
            M::Clear => s::BlendModes_Clear,
        }
    }

    pub fn name(self) -> &'static str {
        sharex_l10n::tr(self.name_key())
    }

    /// The Skia blend mode the compositor draws with, or `None` for the modes computed on the CPU
    /// (`BlendModes.ToSkia`). Linear Dodge is on the CPU because Skia's Plus adds the source weighted by its alpha,
    /// which differs from blending and then mixing at partial opacity.
    pub fn to_skia(self) -> Option<SkBlend> {
        Some(match self {
            M::Normal | M::PassThrough => SkBlend::SrcOver,
            M::Darken => SkBlend::Darken,
            M::Multiply => SkBlend::Multiply,
            M::ColorBurn => SkBlend::ColorBurn,
            M::Lighten => SkBlend::Lighten,
            M::Screen => SkBlend::Screen,
            M::ColorDodge => SkBlend::ColorDodge,
            M::Overlay => SkBlend::Overlay,
            M::SoftLight => SkBlend::SoftLight,
            M::HardLight => SkBlend::HardLight,
            M::Difference => SkBlend::Difference,
            M::Exclusion => SkBlend::Exclusion,
            M::Hue => SkBlend::Hue,
            M::Saturation => SkBlend::Saturation,
            M::Color => SkBlend::Color,
            M::Luminosity => SkBlend::Luminosity,
            M::Behind => SkBlend::DstOver,
            M::Clear => SkBlend::DstOut,
            _ => return None,
        })
    }
}

/// The blend mode menu's groups, separated in the menu (`BlendModes.MenuGroups`).
pub const MENU_GROUPS: [&[LayerBlendMode]; 6] = [
    &[M::Normal, M::Dissolve],
    &[M::Darken, M::Multiply, M::ColorBurn, M::LinearBurn, M::DarkerColor],
    &[M::Lighten, M::Screen, M::ColorDodge, M::LinearDodge, M::LighterColor],
    &[M::Overlay, M::SoftLight, M::HardLight, M::VividLight, M::LinearLight, M::PinLight, M::HardMix],
    &[M::Difference, M::Exclusion, M::Subtract, M::Divide],
    &[M::Hue, M::Saturation, M::Color, M::Luminosity],
];

/// The modes a layer can have, in menu order (`BlendModes.LayerModes`).
pub fn layer_modes() -> Vec<LayerBlendMode> {
    MENU_GROUPS.iter().flat_map(|g| g.iter().copied()).collect()
}

/// The modes painting tools offer, which add Behind and Clear (`BlendModes.PaintModes`).
pub fn paint_modes() -> Vec<LayerBlendMode> {
    [M::Normal, M::Dissolve, M::Behind, M::Clear].into_iter().chain(MENU_GROUPS[1..].iter().flat_map(|g| g.iter().copied())).collect()
}

fn lum(r: f32, g: f32, b: f32) -> f32 {
    0.3 * r + 0.59 * g + 0.11 * b
}

fn clip_color(r: &mut f32, g: &mut f32, b: &mut f32) {
    let l = lum(*r, *g, *b);
    let n = r.min(g.min(*b));
    let x = r.max(g.max(*b));
    if n < 0.0 {
        let d = l - n;
        if d > 1e-6 {
            *r = l + (*r - l) * l / d;
            *g = l + (*g - l) * l / d;
            *b = l + (*b - l) * l / d;
        }
    }
    if x > 1.0 {
        let d = x - l;
        if d > 1e-6 {
            *r = l + (*r - l) * (1.0 - l) / d;
            *g = l + (*g - l) * (1.0 - l) / d;
            *b = l + (*b - l) * (1.0 - l) / d;
        }
    }
}

fn set_lum(r: &mut f32, g: &mut f32, b: &mut f32, l: f32) {
    let d = l - lum(*r, *g, *b);
    *r += d;
    *g += d;
    *b += d;
    clip_color(r, g, b);
}

fn sat(r: f32, g: f32, b: f32) -> f32 {
    r.max(g.max(b)) - r.min(g.min(b))
}

fn set_sat(r: &mut f32, g: &mut f32, b: &mut f32, s: f32) {
    let max = r.max(g.max(*b));
    let min = r.min(g.min(*b));
    let range = max - min;
    let f = |c: f32| if range > 1e-6 { (c - min) * s / range } else { 0.0 };
    (*r, *g, *b) = (f(*r), f(*g), f(*b));
}

/// The separable blend function B(Cb, Cs) for one channel (`BlendModes.Separable`).
pub fn separable(mode: LayerBlendMode, cb: f32, cs: f32) -> f32 {
    match mode {
        M::Multiply => cb * cs,
        M::Screen => cb + cs - cb * cs,
        M::Overlay => separable(M::HardLight, cs, cb),
        M::Darken => cb.min(cs),
        M::Lighten => cb.max(cs),
        M::ColorDodge => {
            if cb <= 0.0 {
                0.0
            } else if cs >= 1.0 {
                1.0
            } else {
                (cb / (1.0 - cs)).min(1.0)
            }
        }
        M::ColorBurn => {
            if cb >= 1.0 {
                1.0
            } else if cs <= 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - cb) / cs).min(1.0)
            }
        }
        M::HardLight => {
            if cs <= 0.5 {
                cb * 2.0 * cs
            } else {
                separable(M::Screen, cb, 2.0 * cs - 1.0)
            }
        }
        M::SoftLight => {
            if cs <= 0.5 {
                return cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb);
            }
            let d = if cb <= 0.25 { ((16.0 * cb - 12.0) * cb + 4.0) * cb } else { cb.sqrt() };
            cb + (2.0 * cs - 1.0) * (d - cb)
        }
        M::Difference => (cb - cs).abs(),
        M::Exclusion => cb + cs - 2.0 * cb * cs,
        M::LinearBurn => (cb + cs - 1.0).max(0.0),
        M::LinearDodge => (cb + cs).min(1.0),
        M::VividLight => {
            if cs <= 0.5 {
                separable(M::ColorBurn, cb, 2.0 * cs)
            } else {
                separable(M::ColorDodge, cb, 2.0 * cs - 1.0)
            }
        }
        M::LinearLight => (cb + 2.0 * cs - 1.0).clamp(0.0, 1.0),
        M::PinLight => {
            if cs <= 0.5 {
                cb.min(2.0 * cs)
            } else {
                cb.max(2.0 * cs - 1.0)
            }
        }
        M::HardMix => {
            if cb + cs >= 1.0 {
                1.0
            } else {
                0.0
            }
        }
        M::Subtract => (cb - cs).max(0.0),
        M::Divide => {
            if cs <= 0.0 {
                if cb > 0.0 { 1.0 } else { 0.0 }
            } else {
                (cb / cs).min(1.0)
            }
        }
        _ => cs,
    }
}

/// B(Cb, Cs) for straight 0..1 colors; the result replaces the source color (`BlendModes.Blend`).
pub fn blend(mode: LayerBlendMode, br: f32, bg: f32, bb: f32, sr: &mut f32, sg: &mut f32, sb: &mut f32) {
    match mode {
        M::Normal | M::Dissolve | M::PassThrough | M::Behind | M::Clear => {}
        M::DarkerColor => {
            if lum(br, bg, bb) < lum(*sr, *sg, *sb) {
                (*sr, *sg, *sb) = (br, bg, bb);
            }
        }
        M::LighterColor => {
            if lum(br, bg, bb) > lum(*sr, *sg, *sb) {
                (*sr, *sg, *sb) = (br, bg, bb);
            }
        }
        M::Hue => {
            let (mut r, mut g, mut b) = (*sr, *sg, *sb);
            set_sat(&mut r, &mut g, &mut b, sat(br, bg, bb));
            set_lum(&mut r, &mut g, &mut b, lum(br, bg, bb));
            (*sr, *sg, *sb) = (r, g, b);
        }
        M::Saturation => {
            let (mut r, mut g, mut b) = (br, bg, bb);
            set_sat(&mut r, &mut g, &mut b, sat(*sr, *sg, *sb));
            set_lum(&mut r, &mut g, &mut b, lum(br, bg, bb));
            (*sr, *sg, *sb) = (r, g, b);
        }
        M::Color => {
            let (mut r, mut g, mut b) = (*sr, *sg, *sb);
            set_lum(&mut r, &mut g, &mut b, lum(br, bg, bb));
            (*sr, *sg, *sb) = (r, g, b);
        }
        M::Luminosity => {
            let (mut r, mut g, mut b) = (br, bg, bb);
            set_lum(&mut r, &mut g, &mut b, lum(*sr, *sg, *sb));
            (*sr, *sg, *sb) = (r, g, b);
        }
        _ => {
            *sr = separable(mode, br, *sr);
            *sg = separable(mode, bg, *sg);
            *sb = separable(mode, bb, *sb);
        }
    }
}

thread_local! {
    static RANDOM: Cell<u64> = Cell::new(seed());
}

fn seed() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(0x9E37_79B9_7F4A_7C15);
    h.finish() | 1
}

/// A uniform float in 0..1 (`Random.Shared.NextSingle`), for Dissolve when painting.
fn next_single() -> f32 {
    RANDOM.with(|r| {
        let mut x = r.get();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        r.set(x);
        (x >> 40) as f32 / (1u64 << 24) as f32
    })
}

/// Composites a straight source color with alpha `sa` onto a premultiplied destination pixel
/// (`BlendModes.CompositePixel`). With `preserve_alpha` the destination keeps its alpha (locked transparency).
#[inline]
pub fn composite_pixel(dst: u32, sr: f32, sg: f32, sb: f32, mut sa: f32, mut mode: LayerBlendMode, preserve_alpha: bool) -> u32 {
    if sa <= 0.0 {
        return dst;
    }
    if sa > 1.0 {
        sa = 1.0;
    }

    let da = (dst >> 24) as f32 / 255.0;

    if mode == M::Clear {
        if preserve_alpha {
            return dst;
        }
        let keep = 1.0 - sa;
        return pack(
            ((dst >> 16) & 0xFF) as f32 / 255.0 * keep,
            ((dst >> 8) & 0xFF) as f32 / 255.0 * keep,
            (dst & 0xFF) as f32 / 255.0 * keep,
            da * keep,
        );
    }

    let (mut dr, mut dg, mut db) = (0.0f32, 0.0f32, 0.0f32);
    if da > 0.0 {
        dr = (((dst >> 16) & 0xFF) as f32 / 255.0 / da).min(1.0);
        dg = (((dst >> 8) & 0xFF) as f32 / 255.0 / da).min(1.0);
        db = ((dst & 0xFF) as f32 / 255.0 / da).min(1.0);
    }

    if mode == M::Behind {
        if preserve_alpha {
            return dst;
        }
        // Paint only where the destination is transparent: destination-over.
        let oa2 = da + sa * (1.0 - da);
        return pack(dr * da + sr * sa * (1.0 - da), dg * da + sg * sa * (1.0 - da), db * da + sb * sa * (1.0 - da), oa2);
    }

    if mode == M::Dissolve {
        mode = M::Normal;
        sa = if next_single() < sa { 1.0 } else { 0.0 };
        if sa <= 0.0 {
            return dst;
        }
    }

    let (mut br, mut bg, mut bb) = (sr, sg, sb);
    if mode != M::Normal && da > 0.0 {
        blend(mode, dr, dg, db, &mut br, &mut bg, &mut bb);
    }

    // W3C compositing: Cs' = (1 - ab) * Cs + ab * B(Cb, Cs), then source-over.
    let mr = (1.0 - da) * sr + da * br;
    let mg = (1.0 - da) * sg + da * bg;
    let mb = (1.0 - da) * sb + da * bb;

    let mut oa = sa + da * (1.0 - sa);
    let mut pr = mr * sa + dr * da * (1.0 - sa);
    let mut pg = mg * sa + dg * da * (1.0 - sa);
    let mut pb = mb * sa + db * da * (1.0 - sa);

    if preserve_alpha {
        if da <= 0.0 {
            return dst;
        }
        let k = if oa > 0.0 { da / oa } else { 0.0 };
        pr *= k;
        pg *= k;
        pb *= k;
        oa = da;
    }

    pack(pr, pg, pb, oa)
}

/// The deterministic per-pixel noise Dissolve uses in the compositor, so partial re-renders do not flicker.
#[inline]
fn dissolve_noise(x: i32, y: i32) -> f32 {
    let mut h = (x.wrapping_mul(73856093) as u32) ^ (y.wrapping_mul(19349663) as u32);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1e995);
    (h & 0xFFFF) as f32 / 65535.0
}

/// Blends a premultiplied source onto a premultiplied destination with the CPU maths (`BlendModes.BlendBitmaps`).
/// `origin` is where their top left pixel is in a full render, for the noise of Dissolve: C# counts from the pixel
/// itself, so there drawing a part again changes the noise in it.
pub fn blend_bitmaps(destination: &mut Pixmap, source: &Pixmap, mode: LayerBlendMode, opacity: f32, origin: PointI, preserve_alpha: bool) {
    let mut area = RectI::new(0, 0, destination.width() as i32, destination.height() as i32);
    area.intersect(RectI::new(0, 0, source.width() as i32, source.height() as i32));
    if area.is_empty() || opacity <= 0.0 {
        return;
    }
    let dst_stride = destination.width() as usize;
    let src_stride = source.width() as usize;
    let src = source.data();
    let rows = &mut destination.data_mut()[area.top as usize * dst_stride * 4..area.bottom as usize * dst_stride * 4];
    let work = area.width() as usize * area.height() as usize;
    crate::imaging::par_chunks_mut_with_work(rows, dst_stride * 4 * 16, work, |start, dst| {
        let top = area.top as usize + start / (dst_stride * 4);
        for (row, x) in (0..dst.len() / (dst_stride * 4)).flat_map(|row| (area.left..area.right).map(move |x| (row, x))) {
            let y = (top + row) as i32;
            let si = (y as usize * src_stride + x as usize) * 4;
            let sp = color::load(&src[si..si + 4]);
            let s_alpha = sp >> 24;
            if s_alpha == 0 {
                continue;
            }
            let a = s_alpha as f32 / 255.0;
            let r = (((sp >> 16) & 0xFF) as f32 / 255.0 / a).min(1.0);
            let g = (((sp >> 8) & 0xFF) as f32 / 255.0 / a).min(1.0);
            let b = ((sp & 0xFF) as f32 / 255.0 / a).min(1.0);
            let mut sa = a * opacity;
            let mut pixel_mode = mode;
            if mode == M::Dissolve {
                sa = if dissolve_noise(x + origin.x, y + origin.y) < sa { 1.0 } else { 0.0 };
                pixel_mode = M::Normal;
            }
            let di = (row * dst_stride + x as usize) * 4;
            let d = color::load(&dst[di..di + 4]);
            color::store(&mut dst[di..di + 4], composite_pixel(d, r, g, b, sa, pixel_mode, preserve_alpha));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menus_hold_every_layer_mode_once() {
        assert_eq!(layer_modes().len(), 27);
        assert_eq!(paint_modes().len(), 29);
        assert_eq!(paint_modes()[..4], [M::Normal, M::Dissolve, M::Behind, M::Clear]);
        for mode in LayerBlendMode::ALL {
            assert_eq!(LayerBlendMode::from_id(mode.id()), Some(mode));
            assert!(!mode.name().is_empty());
        }
        assert_eq!(M::LinearDodge.name(), "Linear Dodge (Add)");
    }

    #[test]
    fn dissolve_in_paint_is_all_or_nothing() {
        for _ in 0..64 {
            let p = composite_pixel(0xFF000000, 1.0, 1.0, 1.0, 0.5, M::Dissolve, false);
            assert!(p == 0xFF000000 || p == 0xFFFFFFFF);
        }
    }
}
