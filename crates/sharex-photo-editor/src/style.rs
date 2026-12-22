//! Layer styles (`Core/LayerStyle.cs` and `Compositor.ApplyStyle`): drop shadow, stroke, outer glow, color overlay
//! and inner shadow, built from Skia image filters (drop shadow only, dilate, erode, color filter) as C# does.

use tiny_skia::Pixmap;

use crate::color::{Color, round_byte};
use crate::shape::StrokePosition;
use crate::skia::{self, SkBlend};
use crate::surface::{fill_pixmap, new_pixmap};

/// A layer's style (`LayerStyle`).
#[derive(Clone, Debug, PartialEq)]
pub struct LayerStyle {
    pub drop_shadow: bool,
    pub shadow_color: Color,
    pub shadow_opacity: f32,
    pub shadow_angle: f32,
    pub shadow_distance: f32,
    pub shadow_size: f32,
    pub stroke: bool,
    pub stroke_color: Color,
    pub stroke_size: f32,
    pub stroke_opacity: f32,
    pub stroke_position: StrokePosition,
    pub outer_glow: bool,
    pub glow_color: Color,
    pub glow_opacity: f32,
    pub glow_size: f32,
    pub color_overlay: bool,
    pub overlay_color: Color,
    pub overlay_opacity: f32,
    pub inner_shadow: bool,
    pub inner_shadow_color: Color,
    pub inner_shadow_opacity: f32,
    pub inner_shadow_distance: f32,
    pub inner_shadow_size: f32,
}

impl Default for LayerStyle {
    fn default() -> Self {
        Self {
            drop_shadow: false,
            shadow_color: Color::BLACK,
            shadow_opacity: 0.75,
            shadow_angle: 120.0,
            shadow_distance: 5.0,
            shadow_size: 5.0,
            stroke: false,
            stroke_color: Color::BLACK,
            stroke_size: 3.0,
            stroke_opacity: 1.0,
            stroke_position: StrokePosition::Outside,
            outer_glow: false,
            glow_color: Color::rgb(255, 255, 190),
            glow_opacity: 0.75,
            glow_size: 10.0,
            color_overlay: false,
            overlay_color: Color::rgb(255, 0, 0),
            overlay_opacity: 1.0,
            inner_shadow: false,
            inner_shadow_color: Color::BLACK,
            inner_shadow_opacity: 0.75,
            inner_shadow_distance: 5.0,
            inner_shadow_size: 5.0,
        }
    }
}

/// `(byte)(opacity * 255)`: C# truncates style opacities to a byte.
fn alpha_byte(opacity: f32) -> u8 {
    (opacity * 255.0) as i32 as u8
}

impl LayerStyle {
    /// Any effect is on (`HasAny`).
    pub fn has_any(&self) -> bool {
        self.drop_shadow || self.stroke || self.outer_glow || self.color_overlay || self.inner_shadow
    }

    /// How far the effects reach past the content (`Extent`).
    pub fn extent(&self) -> f32 {
        let shadow = if self.drop_shadow { self.shadow_distance + self.shadow_size * 3.0 } else { 0.0 };
        let stroke = if self.stroke { self.stroke_size + 2.0 } else { 0.0 };
        let glow = if self.outer_glow { self.glow_size * 3.0 } else { 0.0 };
        shadow.max(stroke.max(glow))
    }

    /// How far a changed pixel can change others: the effects outside the content, and the inner shadow, which reaches
    /// into it.
    pub fn reach(&self) -> f32 {
        let inner = if self.inner_shadow { self.inner_shadow_distance.abs() + self.inner_shadow_size * 3.0 } else { 0.0 };
        self.extent().max(inner)
    }

    /// The content with its effects (`ApplyStyle`): glow and drop shadow under it, the body with color overlay and
    /// inner shadow at the fill opacity, the stroke on top.
    pub fn apply(&self, content: &Pixmap, fill_opacity: f32) -> Pixmap {
        let (w, h) = (content.width() as i32, content.height() as i32);
        let mut result = new_pixmap(w, h);

        if self.outer_glow && self.glow_size > 0.0 {
            let glow = drop_shadow_only(content, 0.0, 0.0, self.glow_size / 2.0, self.glow_color.with_alpha(alpha_byte(self.glow_opacity)));
            skia::draw(&mut result, &glow, 0, 0, SkBlend::Screen, 255);
        }

        if self.drop_shadow {
            let radians = self.shadow_angle * std::f32::consts::PI / 180.0;
            let dx = -radians.cos() * self.shadow_distance;
            let dy = radians.sin() * self.shadow_distance;
            let shadow = drop_shadow_only(content, dx, dy, self.shadow_size / 2.0, self.shadow_color.with_alpha(alpha_byte(self.shadow_opacity)));
            skia::draw(&mut result, &shadow, 0, 0, SkBlend::SrcOver, 255);
        }

        let mut body = content.clone();
        if self.color_overlay {
            let c = self.overlay_color.with_alpha(alpha_byte(self.overlay_opacity));
            src_atop_color(&mut body, c);
        }
        if self.inner_shadow {
            // The shadow cast by the inverse of the shape, kept inside the shape.
            let mut inverse = new_pixmap(w, h);
            fill_pixmap(&mut inverse, Color::BLACK.premultiplied());
            skia::draw(&mut inverse, content, 0, 0, SkBlend::DstOut, 255);
            let d = self.inner_shadow_distance;
            let shadow = drop_shadow_only(
                &inverse,
                d,
                d,
                self.inner_shadow_size / 2.0,
                self.inner_shadow_color.with_alpha(alpha_byte(self.inner_shadow_opacity)),
            );
            src_atop(&mut body, &shadow);
        }
        skia::draw(&mut result, &body, 0, 0, SkBlend::SrcOver, alpha_byte(fill_opacity));

        if self.stroke && self.stroke_size > 0.0 {
            let size = self.stroke_size;
            let color = self.stroke_color.with_alpha(alpha_byte(self.stroke_opacity));
            let outer = match self.stroke_position {
                StrokePosition::Outside => size,
                StrokePosition::Center => size / 2.0,
                StrokePosition::Inside => 0.0,
            };
            let inner = match self.stroke_position {
                StrokePosition::Inside => size,
                StrokePosition::Center => size / 2.0,
                StrokePosition::Outside => 0.0,
            };
            let grown = if outer > 0.0 { morphology(content, radius(outer), true) } else { content.clone() };
            let mut stroke = tint(&grown, color);
            let cut = if inner > 0.0 { morphology(content, radius(inner), false) } else { content.clone() };
            skia::draw(&mut stroke, &cut, 0, 0, SkBlend::DstOut, 255);
            skia::draw(&mut result, &stroke, 0, 0, SkBlend::SrcOver, 255);
        }
        result
    }
}

/// Skia rounds a morphology radius to whole pixels.
fn radius(r: f32) -> usize {
    (r + 0.5).floor().max(0.0) as usize
}

/// `SKImageFilter.CreateDropShadowOnly(dx, dy, sigma, sigma, color)`: the blurred alpha in `color`, moved by
/// (`dx`, `dy`) with bilinear sampling (a half-pixel move splits a pixel between two), the same size as the source.
fn drop_shadow_only(source: &Pixmap, dx: f32, dy: f32, sigma: f32, color: Color) -> Pixmap {
    // Blur on a canvas padded by the blur's reach, so the halo outside the source can move in; beyond it, transparent.
    let pad = sharex_imaging::effects::skia::blur_reach(sigma) as i32 + 1;
    let (w, h) = (source.width() as i32, source.height() as i32);
    let (pw, ph) = (w + 2 * pad, h + 2 * pad);
    let mut blurred = new_pixmap(pw, ph);
    crate::surface::copy_into(&mut blurred, source, pad, pad);
    sharex_imaging::effects::skia::blur_pixmap(&mut blurred, sigma, sigma);
    let colored = tint(&blurred, color);
    let mut out = new_pixmap(w, h);
    let src = colored.data();
    let at = |x: i32, y: i32, c: usize| {
        let (x, y) = (x + pad, y + pad);
        if x < 0 || y < 0 || x >= pw || y >= ph { 0.0 } else { src[(y as usize * pw as usize + x as usize) * 4 + c] as f32 }
    };
    let (ix, iy) = (dx.floor() as i32, dy.floor() as i32);
    let (fx, fy) = (dx - ix as f32, dy - iy as f32);
    let data = out.data_mut();
    for y in 0..h {
        for x in 0..w {
            let (sx, sy) = (x - ix, y - iy);
            let i = (y as usize * w as usize + x as usize) * 4;
            for c in 0..4 {
                let v = (1.0 - fy) * ((1.0 - fx) * at(sx, sy, c) + fx * at(sx - 1, sy, c))
                    + fy * ((1.0 - fx) * at(sx, sy - 1, c) + fx * at(sx - 1, sy - 1, c));
                data[i + c] = v.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// A color filter blending `color` with Source In: the color at each pixel's alpha.
fn tint(source: &Pixmap, color: Color) -> Pixmap {
    let mut out = new_pixmap(source.width() as i32, source.height() as i32);
    let a = color.a as f32 / 255.0;
    let c = [color.r, color.g, color.b].map(|v| v as f32 / 255.0 * a);
    for (o, s) in out.data_mut().chunks_exact_mut(4).zip(source.data().chunks_exact(4)) {
        let sa = s[3] as f32 / 255.0;
        for i in 0..3 {
            o[i] = round_byte(c[i] * sa * 255.0);
        }
        o[3] = round_byte(a * sa * 255.0);
    }
    out
}

/// A rectangle of `color` drawn over everything with Source Atop.
fn src_atop_color(target: &mut Pixmap, color: Color) {
    let mut layer = new_pixmap(target.width() as i32, target.height() as i32);
    fill_pixmap(&mut layer, color.premultiplied());
    src_atop(target, &layer);
}

/// Source Atop in Skia's 8-bit pipeline: `(s * da + d * (255 - sa)) / 255`, rounded.
fn src_atop(target: &mut Pixmap, source: &Pixmap) {
    for (d, s) in target.data_mut().chunks_exact_mut(4).zip(source.data().chunks_exact(4)) {
        let (sa, da) = (s[3] as u32, d[3] as u32);
        for i in 0..4 {
            d[i] = ((s[i] as u32 * da + d[i] as u32 * (255 - sa) + 255) >> 8).min(255) as u8;
        }
    }
}

/// Dilate (maximum) or erode (minimum) over a square of `r` pixels each way, on premultiplied values, transparent
/// outside (`SKImageFilter.CreateDilate`, `CreateErode`).
fn morphology(source: &Pixmap, r: usize, max: bool) -> Pixmap {
    let (w, h) = (source.width() as usize, source.height() as usize);
    let src: Vec<[u8; 4]> = source.data().chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]).collect();
    let pick = |a: u8, b: u8| if max { a.max(b) } else { a.min(b) };
    let pass = |data: &[[u8; 4]], w: usize, h: usize| -> Vec<[u8; 4]> {
        let mut out = vec![[0u8; 4]; w * h];
        for y in 0..h {
            let row = &data[y * w..(y + 1) * w];
            for x in 0..w {
                if !max && (x < r || x + r >= w) {
                    continue;
                }
                let (lo, hi) = (x.saturating_sub(r), (x + r).min(w - 1));
                let mut v = row[lo];
                for p in &row[lo + 1..=hi] {
                    v = std::array::from_fn(|c| pick(v[c], p[c]));
                }
                out[y * w + x] = v;
            }
        }
        out
    };
    let transpose = |data: &[[u8; 4]], w: usize, h: usize| -> Vec<[u8; 4]> {
        let mut out = vec![[0u8; 4]; w * h];
        for y in 0..h {
            for x in 0..w {
                out[x * h + y] = data[y * w + x];
            }
        }
        out
    };
    let horizontal = pass(&src, w, h);
    let vertical = transpose(&pass(&transpose(&horizontal, w, h), h, w), h, w);
    let mut out = new_pixmap(w as i32, h as i32);
    for (o, p) in out.data_mut().chunks_exact_mut(4).zip(&vertical) {
        o.copy_from_slice(&[p[0].min(p[3]), p[1].min(p[3]), p[2].min(p[3]), p[3]]);
    }
    out
}
