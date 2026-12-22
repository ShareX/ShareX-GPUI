//! Flattens a layer tree into pixels (`Core/Compositor.cs`): blend modes, opacity and fill opacity, masks, clipping
//! masks, groups (isolated and pass-through), artboards and adjustment layers.
//!
//! The C# compositor draws with Skia where Skia has the blend mode and with the CPU maths of [`crate::blend`]
//! otherwise; this one makes the same draws with [`crate::skia`], Skia's formulas for them. Measured against the C#
//! output, the pixels were the same, except Color Burn and Color Dodge drawn by Skia, which can be 1 level off.

use tiny_skia::{Pixmap, Rect as SkRect, Transform};

use crate::adjustment::AdjustmentSettings;
use crate::blend::{self, LayerBlendMode};
use crate::imaging::adjustments;
use crate::color::{self, round_byte};
use crate::skia::{self, SkBlend};
use crate::document::PhotoDocument;
use crate::geometry::RectI;
use crate::layer::{GroupContent, Layer, LayerContent};
use crate::surface::{Mask, copy_into, new_pixmap};

/// What is being rendered: the document size and the document area the target covers (`RenderContext`).
#[derive(Clone, Copy, Debug)]
pub struct RenderContext {
    pub document_width: i32,
    pub document_height: i32,
    pub area: RectI,
    /// The area a full render covers, which `area` is a part of when only that part is drawn again.
    pub full: RectI,
}

/// Renders the document into a document-sized target, touching only `area` (`Compositor.Render`).
pub fn render(document: &PhotoDocument, target: &mut Pixmap, mut area: RectI) {
    area.intersect(document.bounds());
    area.intersect(RectI::new(0, 0, target.width() as i32, target.height() as i32));
    // C# goes on for a zero-width area but its clip then draws nothing.
    if area.width() <= 0 || area.height() <= 0 {
        return;
    }
    let context = RenderContext { document_width: document.width(), document_height: document.height(), area, full: document.bounds() };
    let mut accumulator = new_pixmap(area.width(), area.height());
    let children: Vec<&Layer> = document.root().children().iter().collect();
    render_children(&children, &mut accumulator, &context);
    // Clip, Clear, then draw with Src: the accumulator is the area's size, so copying it in replaces every pixel the
    // clear would have.
    copy_into(target, &accumulator, area.left, area.top);
}

/// The whole document flattened (`Compositor.Flatten`).
pub fn flatten(document: &PhotoDocument) -> Pixmap {
    let mut result = new_pixmap(document.width(), document.height());
    render(document, &mut result, document.bounds());
    result
}

/// A set of layers, bottom to top, rendered as if they were the only content of the document
/// (`Compositor.RenderLayers`).
pub fn render_layers(document: &PhotoDocument, layers: &[&Layer]) -> Pixmap {
    let mut result = new_pixmap(document.width(), document.height());
    let context = RenderContext { document_width: document.width(), document_height: document.height(), area: document.bounds(), full: document.bounds() };
    render_children(layers, &mut result, &context);
    result
}

/// One layer with its mask, at document size, ignoring the layer's own visibility (`Compositor.RenderLayer`).
pub fn render_layer(document: &PhotoDocument, layer: &Layer, apply_mask: bool) -> Pixmap {
    let context = RenderContext { document_width: document.width(), document_height: document.height(), area: document.bounds(), full: document.bounds() };
    render_layer_content(layer, &context, apply_mask)
}

/// The paint alpha byte C# draws with: `(byte)Math.Round(alpha * 255)`.
fn paint_alpha(alpha: f32) -> u8 {
    round_byte(alpha * 255.0)
}

fn draw(target: &mut Pixmap, source: &Pixmap, x: i32, y: i32, mode: SkBlend, alpha: u8) {
    skia::draw(target, source, x, y, mode, alpha);
}

fn render_children(children: &[&Layer], accumulator: &mut Pixmap, context: &RenderContext) {
    let mut i = 0;
    while i < children.len() {
        let layer = children[i];

        let mut clipped: Vec<&Layer> = Vec::new();
        let mut j = i + 1;
        while j < children.len() && children[j].is_clipped && !layer.is_clipped {
            clipped.push(children[j]);
            j += 1;
        }

        if !layer.visible {
            i = j;
            continue;
        }

        if let LayerContent::Adjustment(adjustment) = &layer.content {
            apply_adjustment(layer, &adjustment.settings, accumulator, context);
            // Layers clipped to an adjustment layer render normally.
            render_clipped_to_adjustment(&clipped, accumulator, context);
            i = j;
            continue;
        }

        if let LayerContent::Group(group) = &layer.content
            && layer.blend_mode == LayerBlendMode::PassThrough
            && !group.is_artboard()
            && clipped.is_empty()
        {
            render_pass_through(layer, group, accumulator, context);
            i += 1;
            continue;
        }

        if clipped.is_empty() && try_draw_raster_direct(layer, accumulator, context) {
            i += 1;
            continue;
        }

        let mut content = render_layer_content(layer, context, true);
        if !clipped.is_empty() {
            render_clipped_run(&clipped, &mut content, context);
            i = j - 1;
        }
        let mode = if layer.blend_mode == LayerBlendMode::PassThrough { LayerBlendMode::Normal } else { layer.blend_mode };
        composite(accumulator, &content, mode, layer.opacity);
        i += 1;
    }
}

/// Plain pixel layers and unmasked/unstyled text layers (no mask, no fill opacity scaling, and a mode Skia has)
/// are drawn straight onto the accumulator, saving a document-sized bitmap per layer (`TryDrawRasterDirect`).
fn try_draw_raster_direct(layer: &Layer, accumulator: &mut Pixmap, context: &RenderContext) -> bool {
    if layer.active_style().is_some() || layer.mask.is_some() && layer.mask_enabled {
        return false;
    }
    if layer.blend_mode == LayerBlendMode::Dissolve {
        return false;
    }
    let Some(blend) = layer.blend_mode.to_skia() else { return false };
    let area = context.area;
    match &layer.content {
        LayerContent::Raster(raster) => {
            let alpha = layer.opacity * layer.fill_opacity;
            if alpha <= 0.0 || !raster.surface_bounds().intersects_with(area) {
                return true;
            }
            draw(accumulator, raster.surface.pixmap(), raster.offset.x - area.left, raster.offset.y - area.top, blend, paint_alpha(alpha.clamp(0.0, 1.0)));
            true
        }
        LayerContent::Text(text) if layer.fill_opacity >= 1.0 => {
            if layer.opacity <= 0.0 {
                return true;
            }
            // Text away from the area isn't drawn just to be left out.
            if !text.bitmap_bounds().intersects_with(area) {
                return true;
            }
            let (bounds, bitmap) = text.rendered_bitmap();
            draw(accumulator, &bitmap, bounds.left - area.left, bounds.top - area.top, blend, paint_alpha(layer.opacity.clamp(0.0, 1.0)));
            true
        }
        _ => false,
    }
}

/// Layers clipped to the layer below them: each is cut to that layer's alpha and blended keeping the base's alpha
/// (`RenderClippedRun`).
fn render_clipped_run(clipped: &[&Layer], base_content: &mut Pixmap, context: &RenderContext) {
    let clip_alpha = base_content.clone();
    let full = RectI::new(0, 0, base_content.width() as i32, base_content.height() as i32);
    for layer in clipped.iter().filter(|l| l.visible) {
        if let LayerContent::Adjustment(adjustment) = &layer.content {
            // An adjustment clipped to a layer applies to the base content.
            apply_adjustment(layer, &adjustment.settings, base_content, context);
            continue;
        }
        let mut content = render_layer_content(layer, context, true);
        draw(&mut content, &clip_alpha, 0, 0, SkBlend::DstIn, 255);
        blend::blend_bitmaps(base_content, &content, layer.blend_mode, layer.opacity, full, true);
    }
}

/// Layers clipped to an adjustment layer render normally (`RenderClippedRun` without a clip source).
fn render_clipped_to_adjustment(clipped: &[&Layer], target: &mut Pixmap, context: &RenderContext) {
    for layer in clipped.iter().filter(|l| l.visible) {
        let content = render_layer_content(layer, context, true);
        composite(target, &content, layer.blend_mode, layer.opacity);
    }
}

/// A pass-through group renders its children into what is below it; with partial opacity or a mask the result is
/// mixed back by that weight (`RenderPassThrough`).
fn render_pass_through(layer: &Layer, group: &GroupContent, accumulator: &mut Pixmap, context: &RenderContext) {
    let children: Vec<&Layer> = group.children.iter().collect();
    let mask = layer.mask.as_ref().filter(|_| layer.mask_enabled);
    if layer.opacity >= 1.0 && mask.is_none() {
        render_children(&children, accumulator, context);
        return;
    }
    let mut result = accumulator.clone();
    render_children(&children, &mut result, context);
    lerp_into(accumulator, &result, |x, y| layer.opacity * mask_weight(mask, context, x, y));
}

/// An adjustment layer applied to what is below it (`ApplyAdjustment`), weighted by its opacity, fill opacity and
/// mask. In Normal mode the adjustment is applied in place; in any other mode the adjusted copy is blended back with
/// the layer's blend mode, keeping the alpha below.
fn apply_adjustment(layer: &Layer, settings: &AdjustmentSettings, target: &mut Pixmap, context: &RenderContext) {
    let opacity = layer.opacity * layer.fill_opacity;
    let mask = layer.mask.as_ref().filter(|_| layer.mask_enabled);
    let weight = |x: i32, y: i32| opacity * mask_weight(mask, context, x, y);
    let weight: Option<adjustments::Weight> = if opacity >= 1.0 && mask.is_none() { None } else { Some(&weight) };
    let full = RectI::new(0, 0, target.width() as i32, target.height() as i32);
    if layer.blend_mode == LayerBlendMode::Normal {
        adjustments::apply(settings, target, full, weight);
        return;
    }
    let mut adjusted = target.clone();
    adjustments::apply(settings, &mut adjusted, full, None);
    if let Some(weight) = weight {
        scale_alpha(&mut adjusted, weight);
    }
    blend::blend_bitmaps(target, &adjusted, layer.blend_mode, 1.0, full, true);
}

fn mask_weight(mask: Option<&Mask>, context: &RenderContext, x: i32, y: i32) -> f32 {
    match mask {
        None => 1.0,
        Some(m) => m.get(x + context.area.left, y + context.area.top) as f32 / 255.0,
    }
}

fn lerp_into(destination: &mut Pixmap, source: &Pixmap, weight: impl Fn(i32, i32) -> f32 + Sync) {
    let src = source.data();
    each_pixel(destination, |i, x, y, px| {
        let w = weight(x, y);
        if w > 0.0 {
            let s = color::load(&src[i * 4..i * 4 + 4]);
            color::store(px, color::lerp_premul(color::load(px), s, w));
        }
    });
}

/// Runs `f(index, x, y, pixel)` on every pixel, the rows split over the CPU's threads.
fn each_pixel(pixmap: &mut Pixmap, f: impl Fn(usize, i32, i32, &mut [u8]) + Sync) {
    let (width, pixels) = (pixmap.width() as usize, pixmap.width() as usize * pixmap.height() as usize);
    crate::imaging::par_chunks_mut_with_work(pixmap.data_mut(), width * 4 * 16, pixels, |start, rows| {
        for (k, px) in rows.chunks_exact_mut(4).enumerate() {
            let i = start / 4 + k;
            f(i, (i % width) as i32, (i / width) as i32, px);
        }
    });
}

/// Every pixel scaled by a weight below 1 (`ScaleAlpha`).
fn scale_alpha(pixmap: &mut Pixmap, weight: impl Fn(i32, i32) -> f32 + Sync) {
    each_pixel(pixmap, |_, x, y, px| {
        let w = weight(x, y);
        if w < 1.0 {
            color::store(px, color::scale_pixel(color::load(px), (w.clamp(0.0, 1.0) * 255.0) as i32));
        }
    });
}

/// Draws rendered layer content onto what is below, with Skia where it has the mode (`Composite`).
fn composite(destination: &mut Pixmap, source: &Pixmap, mode: LayerBlendMode, opacity: f32) {
    if opacity <= 0.0 {
        return;
    }
    match mode.to_skia().filter(|_| mode != LayerBlendMode::Dissolve) {
        Some(blend) => draw(destination, source, 0, 0, blend, paint_alpha(opacity)),
        None => {
            let full = RectI::new(0, 0, destination.width() as i32, destination.height() as i32);
            blend::blend_bitmaps(destination, source, mode, opacity, full, false);
        }
    }
}

/// A layer's content as an area-sized bitmap, with fill opacity, its style and its mask (`RenderLayerContent`).
/// With a style the content is rendered over an area grown by the style's reach, then cut back.
fn render_layer_content(layer: &Layer, context: &RenderContext, apply_mask: bool) -> Pixmap {
    let area = context.area;
    let style = layer.active_style();
    let extent = style.map_or(0, |s| s.extent().ceil() as i32);
    let mut render_area = area;
    render_area.inflate(reach, reach);
    render_area.intersect(full);
    let mut content = new_pixmap(render_area.width(), render_area.height());
    let offset = Transform::from_translate(-render_area.left as f32, -render_area.top as f32);
    match &layer.content {
        LayerContent::Group(group) => render_group_isolated(group, &mut content, &RenderContext { area: render_area, full, ..*context }),
        // Source-over onto transparent pixels is a copy.
        LayerContent::Raster(raster) => {
    // An inner shadow comes from around a pixel, so drawing a part again takes more than the part, but nothing a full
    // render doesn't have.
    let mut full = context.full;
    full.inflate(extent, extent);
    let reach = style.map_or(0, |s| s.reach().ceil() as i32);
            copy_into(&mut content, raster.surface.pixmap(), raster.offset.x - render_area.left, raster.offset.y - render_area.top)
        }
        LayerContent::Shape(shape) => shape.render(&mut content, offset),
        LayerContent::Text(text) => text.render(&mut content, -render_area.left, -render_area.top),
        LayerContent::Fill(fill) => fill.render(&mut content, context.document_width, context.document_height, offset),
        LayerContent::Frame(frame) => frame.render(&mut content, offset),
        LayerContent::SmartObject(smart) => smart.render(&mut content, offset),
        LayerContent::Adjustment(_) => {}
    }

    let mut result = match style {
        Some(style) => {
            let styled = style.apply(&content, layer.fill_opacity);
            if render_area == area {
                styled
            } else {
                crate::surface::crop(&styled, RectI::from_xywh(area.left - render_area.left, area.top - render_area.top, area.width(), area.height()))
            }
        }
        None => content,
    };
    if style.is_none() && layer.fill_opacity < 1.0 && !layer.is_group() {
        scale_alpha(&mut result, |_, _| layer.fill_opacity);
    }

    if apply_mask
        && layer.mask_enabled
        && let Some(mask) = &layer.mask
    {
        // Only the mask under `area`: this runs for each dirty rectangle, every brush frame included.
        if let Some((alpha, x, y)) = mask.to_alpha_pixmap_in(area) {
            draw(&mut result, &alpha, x, y, SkBlend::DstIn, 255);
        }
    }
    result
}

fn render_group_isolated(group: &GroupContent, target: &mut Pixmap, context: &RenderContext) {
    let render_area = context.area;
    let children: Vec<&Layer> = group.children.iter().collect();
    if let Some(artboard) = group.artboard_bounds {
        let mut content = new_pixmap(target.width() as i32, target.height() as i32);
        if let Some(rect) = SkRect::from_xywh(
            (artboard.left - render_area.left) as f32,
            (artboard.top - render_area.top) as f32,
            artboard.width() as f32,
            artboard.height() as f32,
        ) {
            let c = group.artboard_background;
            let mut paint = tiny_skia::Paint::default();
            paint.set_color_rgba8(c.r, c.g, c.b, c.a);
            paint.anti_alias = false;
            content.fill_rect(rect, &paint, Transform::identity(), None);
        }
        render_children(&children, &mut content, context);
        // Draw clipped to the artboard rectangle.
        let clip = RectI::intersection(
            RectI::from_xywh(artboard.left - render_area.left, artboard.top - render_area.top, artboard.width(), artboard.height()),
            RectI::new(0, 0, target.width() as i32, target.height() as i32),
        );
        if clip.width() > 0 && clip.height() > 0 {
            let part = crate::surface::crop(&content, clip);
            draw(target, &part, clip.left, clip.top, SkBlend::SrcOver, 255);
        }
        return;
    }
    render_children(&children, target, context);
}
