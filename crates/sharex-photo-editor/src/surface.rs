//! Pixel surfaces shared between the live document and history states (`PixelSurface`).
//!
//! The C# core freezes the surfaces a history state captures and copies a frozen surface before writing to it. Here
//! a surface is reference counted: cloning one shares the pixels, and [`Surface::make_mut`] and [`Mask::make_mut`]
//! copy them first when anything else holds them, which is the same copy-on-write without the freeze flag.

use std::sync::Arc;

use tiny_skia::Pixmap;

use crate::color::{self, Color};
use crate::geometry::RectI;

/// Premultiplied RGBA pixels (`PixelSurface` over a `Bgra8888` premultiplied bitmap).
#[derive(Clone)]
pub struct Surface(Arc<Pixmap>);

impl std::fmt::Debug for Surface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Surface({}x{})", self.width(), self.height())
    }
}

impl Surface {
    /// A transparent surface (`PixelSurface.CreateColor`); sizes below 1 become 1.
    pub fn new(width: i32, height: i32) -> Self {
        Self(Arc::new(new_pixmap(width, height)))
    }

    /// A surface filled with a color, premultiplied as Skia's `Erase` does.
    pub fn filled(width: i32, height: i32, fill: Color) -> Self {
        let mut pixmap = new_pixmap(width, height);
        fill_pixmap(&mut pixmap, fill.premultiplied());
        Self(Arc::new(pixmap))
    }

    pub fn from_pixmap(pixmap: Pixmap) -> Self {
        Self(Arc::new(pixmap))
    }

    /// A surface over pixels someone else holds too: nothing is copied until it is written ([`Self::make_mut`]).
    pub fn from_shared(pixmap: Arc<Pixmap>) -> Self {
        Self(pixmap)
    }

    pub fn width(&self) -> i32 {
        self.0.width() as i32
    }

    pub fn height(&self) -> i32 {
        self.0.height() as i32
    }

    pub fn bounds(&self) -> RectI {
        RectI::new(0, 0, self.width(), self.height())
    }

    pub fn pixmap(&self) -> &Pixmap {
        &self.0
    }

    /// The pixels for writing, copied first when they are shared (`GetWritableSurface`).
    pub fn make_mut(&mut self) -> &mut Pixmap {
        Arc::make_mut(&mut self.0)
    }

    /// A copy that shares nothing (`PixelSurface.Clone`).
    pub fn deep_clone(&self) -> Self {
        Self(Arc::new((*self.0).clone()))
    }

    pub fn ptr_eq(&self, other: &Surface) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub(crate) fn addr(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }

    /// A weak reference to the pixels, which tells this surface apart from any later one without keeping it alive.
    pub fn downgrade(&self) -> std::sync::Weak<Pixmap> {
        Arc::downgrade(&self.0)
    }

    /// Whether these are the pixels `weak` was taken from.
    pub fn is(&self, weak: &std::sync::Weak<Pixmap>) -> bool {
        std::ptr::eq(Arc::as_ptr(&self.0), weak.as_ptr())
    }

    /// Bytes the pixels take (`RowBytes * Height`).
    pub fn byte_size(&self) -> u64 {
        self.0.data().len() as u64
    }

    /// The pixel at a position as `0xAARRGGBB`, or transparent outside.
    pub fn get(&self, x: i32, y: i32) -> u32 {
        if x < 0 || y < 0 || x >= self.width() || y >= self.height() { 0 } else { pixel(&self.0, x, y) }
    }

    /// Bounds of the pixels with non-zero alpha, or empty (`GetOpaqueBounds`).
    pub fn opaque_bounds(&self) -> RectI {
        opaque_bounds(self.pixmap())
    }
}

/// An 8-bit mask, 255 selected or revealed and 0 not (`PixelSurface` over an `Alpha8` bitmap).
#[derive(Clone)]
pub struct Mask(Arc<MaskData>);

#[derive(Clone, PartialEq, Eq)]
pub struct MaskData {
    width: i32,
    height: i32,
    data: Vec<u8>,
}

impl std::fmt::Debug for Mask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Mask({}x{})", self.width(), self.height())
    }
}

impl MaskData {
    pub fn width(&self) -> i32 {
        self.width
    }

    pub fn height(&self) -> i32 {
        self.height
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    pub fn data_mut(&mut self) -> &mut [u8] {
        &mut self.data
    }

    /// `MaskOps.Get`: the value at a position, 0 outside.
    #[inline]
    pub fn get(&self, x: i32, y: i32) -> u8 {
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return 0;
        }
        self.data[y as usize * self.width as usize + x as usize]
    }

    #[inline]
    pub fn set(&mut self, x: i32, y: i32, value: u8) {
        if x >= 0 && y >= 0 && x < self.width && y < self.height {
            self.data[y as usize * self.width as usize + x as usize] = value;
        }
    }

    /// `MaskOps.Invert`.
    pub fn invert(&mut self) {
        for v in &mut self.data {
            *v = 255 - *v;
        }
    }
}

impl Mask {
    /// A mask filled with one value (`PixelSurface.CreateMask`); sizes below 1 become 1.
    pub fn new(width: i32, height: i32, fill: u8) -> Self {
        let (width, height) = (width.max(1), height.max(1));
        Self(Arc::new(MaskData { width, height, data: vec![fill; width as usize * height as usize] }))
    }

    /// A mask from row-major values. Panics when `data` is not `width * height` long.
    pub fn from_data(width: i32, height: i32, data: Vec<u8>) -> Self {
        assert!(width >= 0 && height >= 0, "mask size");
        assert_eq!(data.len(), width as usize * height as usize, "mask data size");
        Self(Arc::new(MaskData { width, height, data }))
    }

    pub fn width(&self) -> i32 {
        self.0.width
    }

    pub fn height(&self) -> i32 {
        self.0.height
    }

    pub fn data(&self) -> &[u8] {
        &self.0.data
    }

    pub fn get(&self, x: i32, y: i32) -> u8 {
        self.0.get(x, y)
    }

    /// The mask's data, read only.
    pub fn as_data(&self) -> &MaskData {
        &self.0
    }

    /// The values for writing, copied first when they are shared.
    pub fn make_mut(&mut self) -> &mut MaskData {
        Arc::make_mut(&mut self.0)
    }

    pub fn deep_clone(&self) -> Self {
        Self(Arc::new((*self.0).clone()))
    }

    pub fn ptr_eq(&self, other: &Mask) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// A weak reference to the mask, which tells it apart from any later one without keeping it alive.
    pub fn downgrade(&self) -> std::sync::Weak<MaskData> {
        Arc::downgrade(&self.0)
    }

    /// Whether this is the mask `weak` was taken from.
    pub fn is(&self, weak: &std::sync::Weak<MaskData>) -> bool {
        std::ptr::eq(Arc::as_ptr(&self.0), weak.as_ptr())
    }

    pub(crate) fn addr(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }

    pub fn byte_size(&self) -> u64 {
        self.0.data.len() as u64
    }

    /// `MaskOps.IsEmpty`: every value is 0.
    pub fn is_empty(&self) -> bool {
        self.0.data.iter().all(|&v| v == 0)
    }

    /// `MaskOps.GetBounds`: bounds of the non-zero values, or empty.
    pub fn bounds(&self) -> RectI {
        slice_bounds(self.0.width, self.0.height, &self.0.data)
    }

    /// The whole mask as [`Mask::to_alpha_pixmap_in`] makes it.
    #[cfg(test)]
    pub(crate) fn to_alpha_pixmap(&self) -> Pixmap {
        let mut pixmap = new_pixmap(self.width(), self.height());
        for (px, &v) in pixmap.data_mut().chunks_exact_mut(4).zip(self.0.data.iter()) {
            px[3] = v;
        }
        pixmap
    }

    /// The part of the mask inside `area` as an alpha-only pixmap (`(0, 0, 0, value)`), which is how Skia draws an
    /// `Alpha8` bitmap with a default paint, and where it lands in an `area`-sized pixmap: drawing it there is
    /// drawing the whole mask at `(-area.left, -area.top)`, without making a document-sized pixmap for it.
    pub(crate) fn to_alpha_pixmap_in(&self, area: RectI) -> Option<(Pixmap, i32, i32)> {
        let mut r = area;
        r.intersect(RectI::new(0, 0, self.width(), self.height()));
        if r.width() <= 0 || r.height() <= 0 {
            return None;
        }
        let mut pixmap = new_pixmap(r.width(), r.height());
        let (w, row_len) = (self.width() as usize, r.width() as usize);
        for (y, dst) in pixmap.data_mut().chunks_exact_mut(row_len * 4).enumerate() {
            let start = (r.top as usize + y) * w + r.left as usize;
            for (px, &v) in dst.chunks_exact_mut(4).zip(&self.0.data[start..start + row_len]) {
                px[3] = v;
            }
        }
        Some((pixmap, r.left - area.left, r.top - area.top))
    }

    /// `ImageOps.ToMask`: alpha, or straight luminance times alpha, of every pixel. An opaque grey keeps its value: C#
    /// cuts the product off, which makes many of them one darker each time a project's masks are read.
    pub fn from_pixmap(pixmap: &Pixmap, use_alpha: bool) -> Mask {
        let data = pixmap
            .data()
            .chunks_exact(4)
            .map(|px| {
                let p = color::load(px);
                if use_alpha {
                    (p >> 24) as u8
                } else {
                    let [v, g, b, a] = [px[0], px[1], px[2], px[3]];
                    if a == 255 && v == g && v == b {
                        return v;
                    }
                    let (r, g, b, a) = color::unpack(p);
                    (color::luminance(r, g, b) * a * 255.0).clamp(0.0, 255.0) as u8
                }
            })
            .collect();
        Mask::from_data(pixmap.width() as i32, pixmap.height() as i32, data)
    }
}

/// A pixmap's pixel as `0xAARRGGBB`.
#[inline]
pub(crate) fn pixel(p: &Pixmap, x: i32, y: i32) -> u32 {
    let i = (y as usize * p.width() as usize + x as usize) * 4;
    color::load(&p.data()[i..i + 4])
}

/// Writes a `0xAARRGGBB` pixel into a pixmap.
#[inline]
pub(crate) fn set_pixel(p: &mut Pixmap, x: i32, y: i32, v: u32) {
    let i = (y as usize * p.width() as usize + x as usize) * 4;
    color::store(&mut p.data_mut()[i..i + 4], v);
}

/// A transparent pixmap of at least 1 x 1 (`ImageOps.CreateBitmap` and `Erase(Transparent)`). One too big to make
/// panics with the text the editor shows for it, as C#'s allocation throws.
pub(crate) fn new_pixmap(width: i32, height: i32) -> Pixmap {
    Pixmap::new(width.max(1) as u32, height.max(1) as u32).unwrap_or_else(|| panic!("{}", sharex_l10n::tr(sharex_l10n::photo_editor::PhotoEditorWindow_BitmapAllocationFailed)))
}

pub(crate) fn fill_pixmap(pixmap: &mut Pixmap, p: u32) {
    for px in pixmap.data_mut().chunks_exact_mut(4) {
        color::store(px, p);
    }
}

/// Bounds of the non-zero values in a row-major `width` x `height` byte buffer, or empty.
pub(crate) fn slice_bounds(width: i32, height: i32, data: &[u8]) -> RectI {
    bounds_where(width, height, data, |&v| v != 0)
}

/// Bounds of the values in a row-major `width` x `height` buffer that `hit` says yes to, or empty.
pub(crate) fn bounds_where<T>(width: i32, height: i32, data: &[T], hit: impl Fn(&T) -> bool) -> RectI {
    if width <= 0 || height <= 0 {
        return RectI::EMPTY;
    }
    let uw = width as usize;
    let uh = height as usize;
    let Some(top) = (0..uh).find(|&y| data[y * uw..(y + 1) * uw].iter().any(&hit)) else {
        return RectI::EMPTY;
    };
    let bottom = (top..uh).rfind(|&y| data[y * uw..(y + 1) * uw].iter().any(&hit)).unwrap_or(top);
    let first_row = &data[top * uw..(top + 1) * uw];
    let mut left = first_row.iter().position(&hit).unwrap();
    let mut right = first_row.iter().rposition(&hit).unwrap();
    for y in (top + 1)..=bottom {
        let row = &data[y * uw..(y + 1) * uw];
        if left > 0
            && let Some(x) = row[..left].iter().position(&hit)
        {
            left = x;
        }
        if right + 1 < uw
            && let Some(dx) = row[right + 1..].iter().rposition(&hit)
        {
            right = right + 1 + dx;
        }
        if left == 0 && right + 1 == uw {
            break;
        }
    }
    RectI::new(left as i32, top as i32, right as i32 + 1, bottom as i32 + 1)
}

/// Bounds of the pixels with non-zero alpha, or empty (`ImageOps.GetOpaqueBounds`).
pub fn opaque_bounds(pixmap: &Pixmap) -> RectI {
    bounds_where(pixmap.width() as i32, pixmap.height() as i32, pixmap.data().as_chunks::<4>().0, |px| px[3] > 0)
}

/// Copies a rectangle of `source` into a new transparent pixmap (`ImageOps.Crop`); parts outside the source stay
/// transparent.
pub fn crop(source: &Pixmap, rect: RectI) -> Pixmap {
    let mut result = new_pixmap(rect.width(), rect.height());
    copy_into(&mut result, source, -rect.left, -rect.top);
    result
}

/// Copies `source` over `target` at an offset, replacing the pixels it covers (Skia's `Src` blend).
pub(crate) fn copy_into(target: &mut Pixmap, source: &Pixmap, dx: i32, dy: i32) {
    let (tw, th) = (target.width() as i32, target.height() as i32);
    let (sw, sh) = (source.width() as i32, source.height() as i32);
    let x0 = dx.max(0);
    let x1 = (dx + sw).min(tw);
    if x0 >= x1 {
        return;
    }
    for ty in dy.max(0)..(dy + sh).min(th) {
        let sy = ty - dy;
        let t = (ty * tw + x0) as usize * 4;
        let s = (sy * sw + (x0 - dx)) as usize * 4;
        let n = (x1 - x0) as usize * 4;
        target.data_mut()[t..t + n].copy_from_slice(&source.data()[s..s + n]);
    }
}

#[cfg(test)]
mod alpha_tests {
    use super::*;
    use crate::skia::{draw, SkBlend};

    #[test]
    fn masking_an_area_matches_masking_with_the_whole_mask() {
        let mask = Mask::from_data(6, 5, (0..30).map(|i| (i * 37 % 256) as u8).collect());
        let fill = |w: i32, h: i32| {
            let mut p = new_pixmap(w, h);
            p.data_mut().fill(200);
            p
        };
        for area in [RectI::new(1, 1, 4, 3), RectI::new(-2, 3, 3, 8), RectI::new(0, 0, 6, 5)] {
            let mut whole = fill(area.width(), area.height());
            draw(&mut whole, &mask.to_alpha_pixmap(), -area.left, -area.top, SkBlend::DstIn, 255);
            let mut part = fill(area.width(), area.height());
            if let Some((alpha, x, y)) = mask.to_alpha_pixmap_in(area) {
                draw(&mut part, &alpha, x, y, SkBlend::DstIn, 255);
            }
            assert_eq!(whole.data(), part.data(), "{area:?}");
        }
    }
}
