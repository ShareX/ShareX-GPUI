//! The annotation layers of the Image Editor and Region Capture canvases.
//!
//! When nothing is dragged, all annotations are one CPU-rendered layer. While an annotation is drawn, moved or
//! resized, or a text is typed, the annotations below and above it stay as they were (two cached layers), and only the
//! dragged (or typed) one is drawn each frame:
//!
//! - A rectangular blur, pixelate or highlight, and spotlights, are painted by the GPU from a texture of the whole
//!   image with the effect applied, cut to the shape (`CreateInteractionCacheBitmap`). The texture is made once per
//!   effect setting, so moving and resizing cost no CPU work. It is made on a background thread from the moment the
//!   effect is pressed, so it is usually ready when the drag starts; until it is, the effect is drawn exactly by the
//!   CPU in its own area, and no frame waits for it. A rectangular spotlight shows the image through a hole
//!   the GPU cuts; an ellipse or rotated one, which the GPU can't cut, is drawn by the CPU in its own box only, kept
//!   while that box doesn't change.
//! - Anything else is drawn by the CPU into a layer of its own size; effects fill it from the same whole-image copy.
//!   While a shape is only moved, that layer is drawn once and then moved on the GPU, so a shadow is not blurred
//!   again each frame. Effects show the image under them, so they are drawn again.
//!
//! On release the effect is drawn exactly again, as ShareX does.
//!
//! At rest, a scroll that moves the view by whole device pixels moves the layer instead of drawing every annotation
//! again, when the layer holds all of them (none cut by the target's edge).

use crate::annotation_canvas::{layer_device_area, render_annotations, render_annotations_in};
use crate::surface::{self, Layer, PixelRect, TILE};
use gpui::{point, px, size, Bounds, Corners, Pixels, Point, RenderImage, Window};
use sharex_annotate::{Annotation, Editor, Kind, Point as ImagePoint, Rect};
use sharex_render::{EffectKey, ImageKey, Renderer, View};
use std::sync::Arc;
use uuid::Uuid;

/// Where a canvas draws its layers: a `width` x `height` device pixel target, `view` mapping image pixels to target
/// pixels, and target pixel (0, 0) at window point `origin`, `scale` device pixels per window pixel.
pub struct LayerTarget {
    pub width: u32,
    pub height: u32,
    pub view: View,
    pub origin: Point<Pixels>,
    pub scale: f32,
}

impl LayerTarget {
    fn bounds(&self, r: PixelRect) -> Bounds<Pixels> {
        Bounds::new(
            point(self.origin.x + px(r.x as f32 / self.scale), self.origin.y + px(r.y as f32 / self.scale)),
            size(px(r.width as f32 / self.scale), px(r.height as f32 / self.scale)),
        )
    }
}

/// A whole-image effect texture, in GPU tiles with their image pixel rectangles.
type EffectTiles = Arc<Vec<(Rect, Arc<RenderImage>)>>;

/// The whole-image effect textures, shared by all windows of a canvas. A few are kept, so dragging the same effect
/// again starts at once.
#[derive(Default)]
pub struct EffectTextures {
    entries: Vec<((ImageKey, EffectKey), EffectTiles)>,
    pending: Vec<PendingTexture>,
    evicted: Vec<Arc<RenderImage>>,
    /// Made on the calling thread, for tests that check what is painted once the texture is ready.
    #[cfg(test)]
    blocking: bool,
}

/// A whole-image effect copy and its texture being made on a background thread, from the image pixmap `source`.
struct PendingTexture {
    key: (ImageKey, EffectKey),
    source: Arc<tiny_skia::Pixmap>,
    job: std::thread::JoinHandle<(Arc<tiny_skia::Pixmap>, EffectTiles)>,
}

/// The whole image with the effect applied, and its texture in GPU tiles.
fn make_texture(source: &tiny_skia::Pixmap, key: EffectKey, blurred: Option<&tiny_skia::Pixmap>) -> (Arc<tiny_skia::Pixmap>, EffectTiles) {
    let copy = sharex_render::effect_copy(source, key, blurred);
    let mut tiles = Vec::new();
    let (w, h) = (copy.width(), copy.height());
    for y in (0..h).step_by(TILE as usize) {
        for x in (0..w).step_by(TILE as usize) {
            let r = PixelRect { x, y, width: TILE.min(w - x), height: TILE.min(h - y) };
            let rect = Rect::from_xywh(x as f32, y as f32, r.width as f32, r.height as f32);
            tiles.push((rect, surface::pixmap_region_image(&copy, r)));
        }
    }
    (Arc::new(copy), Arc::new(tiles))
}

impl EffectTextures {
    fn key(editor: &Editor, key: EffectKey) -> (ImageKey, EffectKey) {
        (ImageKey::of(&editor.document.image), key)
    }

    /// Starts making the copy and texture for `key` on a background thread, unless they are made or being made.
    fn prepare(&mut self, renderer: &mut Renderer, editor: &Editor, key: EffectKey) {
        let k = Self::key(editor, key);
        if self.entries.iter().any(|(e, _)| *e == k) || self.pending.iter().any(|p| p.key == k) {
            return;
        }
        let source = renderer.source(&editor.document.image);
        // A spotlight drawn at rest has blurred the image already.
        let blurred = match key {
            EffectKey::SpotlightOutside { blur, .. } if blur > 0 => renderer.cached_spotlight_blur(blur),
            _ => None,
        };
        #[cfg(test)]
        if self.blocking {
            let (copy, tiles) = make_texture(&source, key, blurred.as_deref());
            renderer.add_effect_copy(&source, key, copy);
            self.insert(k, tiles);
            return;
        }
        let image = source.clone();
        let job = std::thread::Builder::new()
            .name("effect texture".into())
            .stack_size(sharex_ui::large_stack::STACK_SIZE)
            .spawn(move || make_texture(&image, key, blurred.as_deref()));
        if let Ok(job) = job {
            self.pending.push(PendingTexture { key: k, source, job });
        }
    }

    /// Takes in the textures finished on their threads, and hands their copies to `renderer`. Those of an image that
    /// was replaced since are dropped.
    fn collect(&mut self, renderer: &mut Renderer, editor: &Editor) {
        let image = ImageKey::of(&editor.document.image);
        let (done, pending): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending).into_iter().partition(|p| p.job.is_finished());
        self.pending = pending;
        for p in done {
            let Ok((copy, tiles)) = p.job.join() else { continue };
            if p.key.0 == image {
                renderer.add_effect_copy(&p.source, p.key.1, copy);
                self.insert(p.key, tiles);
            }
        }
    }

    /// The texture for `key`, if it is made.
    fn ready(&mut self, editor: &Editor, key: EffectKey) -> Option<EffectTiles> {
        let k = Self::key(editor, key);
        let i = self.entries.iter().position(|(e, _)| *e == k)?;
        let entry = self.entries.remove(i);
        let tiles = entry.1.clone();
        self.entries.push(entry);
        Some(tiles)
    }

    fn insert(&mut self, key: (ImageKey, EffectKey), tiles: EffectTiles) {
        // Each texture is as large as the image.
        if self.entries.len() >= 3 {
            let (_, old) = self.entries.remove(0);
            self.evicted.extend(old.iter().map(|(_, i)| i.clone()));
        }
        self.entries.push((key, tiles));
    }

    /// Waits for the textures being made (tests).
    #[cfg(test)]
    fn finish(&mut self) {
        while self.pending.iter().any(|p| !p.job.is_finished()) {
            std::thread::yield_now();
        }
    }

    /// Textures that are no longer used, for every window that painted them to drop.
    pub fn take_evicted(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.evicted)
    }
}

/// What the GPU paints for the annotation being dragged.
#[derive(Clone)]
enum GpuPaint {
    /// The effect texture inside `clip` (image pixels).
    Effect { tiles: EffectTiles, clip: Rect },
    /// The darkened texture over the whole image, with the image itself in the lit rectangles and the patches.
    Spotlight { tiles: EffectTiles, holes: Vec<Rect>, patches: Vec<SpotlightPatch> },
}

/// The box of an ellipse or rotated spotlight, which the GPU can't cut out of the darkened texture: the image itself is
/// painted in `clip` (window pixels), and over it `layer`, all spotlights drawn by the CPU in that box.
#[derive(Clone)]
struct SpotlightPatch {
    clip: Bounds<Pixels>,
    layer: Option<Layer>,
}

/// What a patch was drawn from: its target pixel box, the view and image, and the spotlights that reach into it.
#[derive(Clone, PartialEq)]
struct PatchKey {
    area: [u32; 4],
    transform: [u32; 6],
    image: ImageKey,
    spots: Vec<Annotation>,
}

/// How the GPU paints the dragged annotation.
enum Plan {
    /// A rectangle of an effect, from its whole-image copy.
    Effect { key: EffectKey, clip: Rect },
    /// All spotlights: holes for the rectangles, patches (image pixel boxes) for the others.
    Spotlight { key: EffectKey, holes: Vec<Rect>, patches: Vec<Rect> },
}

#[derive(Clone, PartialEq)]
struct StaticKey {
    id: Uuid,
    edits: u64,
    image: ImageKey,
    editing: Option<Uuid>,
    transform: [u32; 6],
    size: (u32, u32),
}

/// The whole view transform, to compare.
fn transform_key(target: &LayerTarget) -> [u32; 6] {
    let t = target.view.transform;
    [t.sx, t.kx, t.ky, t.sy, t.tx, t.ty].map(f32::to_bits)
}

fn static_key(editor: &Editor, id: Uuid, target: &LayerTarget) -> StaticKey {
    StaticKey {
        id,
        edits: editor.edit_count(),
        image: ImageKey::of(&editor.document.image),
        editing: editor.editing_text(),
        transform: transform_key(target),
        size: (target.width, target.height),
    }
}

/// The layer of all annotations at rest as it was drawn, so a scroll can move it instead of drawing it again.
struct RestSource {
    annotations: Vec<Annotation>,
    image: ImageKey,
    editing: Option<Uuid>,
    /// The view's scale and rotation, and the target's display scale.
    linear: [u32; 5],
    /// Where image pixel (0, 0) lands in window device pixels.
    origin: (f32, f32),
    bounds: Bounds<Pixels>,
}

/// The view's `[sx, kx, ky, sy]` and the target's display scale.
fn linear_key(target: &LayerTarget) -> [u32; 5] {
    let t = target.view.transform;
    [t.sx, t.kx, t.ky, t.sy, target.scale].map(f32::to_bits)
}

/// Where image pixel (0, 0) lands in window device pixels.
fn device_origin(target: &LayerTarget) -> (f32, f32) {
    let t = target.view.transform;
    (f32::from(target.origin.x) * target.scale + t.tx, f32::from(target.origin.y) * target.scale + t.ty)
}

/// The dragged annotation as its layer was drawn, so the layer can be moved instead of drawn again.
struct ActiveSource {
    annotation: Annotation,
    key: StaticKey,
    bounds: Bounds<Pixels>,
}

/// A canvas's annotation layers in one window.
#[derive(Default)]
pub struct AnnotationLayers {
    below: Option<Layer>,
    active: Option<Layer>,
    above: Option<Layer>,
    gpu: Option<GpuPaint>,
    static_key: Option<StaticKey>,
    active_source: Option<ActiveSource>,
    /// Set while `below` holds all annotations at rest and none is cut by the target's edge.
    rest_source: Option<RestSource>,
    patches: Vec<(PatchKey, SpotlightPatch)>,
}

/// Whether an annotation looks the same wherever it is: not an effect, which shows the image under it.
fn movable(a: &Annotation) -> bool {
    !matches!(a.kind, Kind::Blur { .. } | Kind::Pixelate { .. } | Kind::Highlight | Kind::Magnify { .. } | Kind::Spotlight { .. })
}

/// How far `now` is from `before` in image pixels when it is the same annotation only moved: every point moved by the
/// same amount and nothing else changed. Points are compared to 1/64 pixel, as moving adds up each mouse step.
fn moved_by(before: &Annotation, now: &Annotation) -> Option<ImagePoint> {
    let d = ImagePoint::new(now.start.x - before.start.x, now.start.y - before.start.y);
    let snapped = |a: &Annotation| {
        let mut a = a.clone();
        a.transform_points(|p| ImagePoint::new((p.x * 64.0).round(), (p.y * 64.0).round()));
        // A line's or arrow's curve anchor is the midpoint until it is dragged, and moving the shape leaves it where it
        // was, so it is not compared.
        if let Some(c) = a.curve_mut().filter(|c| !c.activated) {
            c.point = ImagePoint::default();
        }
        a
    };
    let mut moved = before.clone();
    moved.translate(d.x, d.y);
    (snapped(&moved) == snapped(now)).then_some(d)
}

/// Which annotations a layer holds. Spotlights are drawn under all other annotations.
#[derive(Clone, Copy)]
enum Part {
    All,
    Below(Uuid),
    Only(Uuid),
    Above(Uuid),
}

fn is_spotlight(a: &Annotation) -> bool {
    matches!(a.kind, Kind::Spotlight { .. })
}

fn part_of(editor: &Editor, part: Part) -> Vec<&Annotation> {
    let all = &editor.document.annotations;
    let (Part::Below(id) | Part::Only(id) | Part::Above(id)) = part else { return all.iter().collect() };
    let Some(index) = all.iter().position(|a| a.id == id) else { return Vec::new() };
    let spotlight = is_spotlight(&all[index]);
    all.iter()
        .enumerate()
        .filter(|(i, a)| match (part, spotlight) {
            // Dragging a spotlight redraws all spotlights (they darken together), under everything else.
            (Part::Below(_), true) => false,
            (Part::Only(_), true) => is_spotlight(a),
            (Part::Above(_), true) => !is_spotlight(a),
            (Part::Below(_), false) => is_spotlight(a) || *i < index,
            (Part::Only(_), false) => *i == index,
            (Part::Above(_), false) => !is_spotlight(a) && *i > index,
            (Part::All, _) => true,
        })
        .map(|(_, a)| a)
        .collect()
}

/// The whole-image copy dragging annotation `id` draws from: its effect's, or for a spotlight everything outside all
/// spotlights, blurred and darkened by the strongest of them.
fn effect_key(editor: &Editor, id: Uuid) -> Option<EffectKey> {
    let a = editor.document.find(id)?;
    if !is_spotlight(a) {
        return EffectKey::of(a);
    }
    let (mut blur, mut darken) = (0.0f32, 0u8);
    for s in editor.document.annotations.iter() {
        if let Kind::Spotlight { darken_opacity, blur: b, .. } = s.kind {
            blur = blur.max(b);
            darken = darken.max(darken_opacity);
        }
    }
    Some(EffectKey::SpotlightOutside { blur: (blur.max(0.0) * 100.0) as u32, darken })
}

/// How the GPU can paint the dragged annotation: a rectangle of an effect with a whole-image copy, or all spotlights.
/// Other ellipses and rotated shapes are drawn by the CPU.
fn gpu_plan(editor: &Editor, id: Uuid) -> Option<Plan> {
    let a = editor.document.find(id)?;
    if is_spotlight(a) {
        let (mut holes, mut patches) = (Vec::new(), Vec::new());
        for s in editor.document.annotations.iter().filter(|a| is_spotlight(a)) {
            let Kind::Spotlight { ellipse, .. } = s.kind else { continue };
            if ellipse || s.rotation != 0.0 {
                patches.push(spotlight_box(s));
            } else {
                holes.push(s.rect());
            }
        }
        return Some(Plan::Spotlight { key: effect_key(editor, id)?, holes, patches });
    }
    let ellipse = matches!(a.kind, Kind::Blur { ellipse: true, .. } | Kind::Pixelate { ellipse: true, .. });
    if ellipse || a.rotation != 0.0 {
        return None;
    }
    Some(Plan::Effect { key: EffectKey::of(a)?, clip: a.rect() })
}

/// The image pixel box a spotlight lights: its rectangle, or the circle around it when rotated.
fn spotlight_box(s: &Annotation) -> Rect {
    let r = s.rect();
    if s.rotation == 0.0 {
        return r;
    }
    let (c, d) = (r.center(), (r.width().powi(2) + r.height().powi(2)).sqrt() / 2.0);
    Rect::new(c.x - d, c.y - d, c.x + d, c.y + d)
}

/// The whole target pixels `[left, top, right, bottom]` of image pixel box `r`, a pixel wider for antialiasing and cut
/// to the target.
fn target_box(r: Rect, target: &LayerTarget) -> Option<[u32; 4]> {
    let t = target.view.transform;
    let (x0, y0) = ((r.left * t.sx + t.tx).floor() - 1.0, (r.top * t.sy + t.ty).floor() - 1.0);
    let (x1, y1) = ((r.right * t.sx + t.tx).ceil() + 1.0, (r.bottom * t.sy + t.ty).ceil() + 1.0);
    let (x0, y0, x1, y1) = (x0.max(0.0), y0.max(0.0), x1.min(target.width as f32), y1.min(target.height as f32));
    (x1 > x0 && y1 > y0).then(|| [x0, y0, x1, y1].map(|v| v as u32))
}

impl AnnotationLayers {
    /// Redraws the layers for the editor's current state. Images that are no longer painted go to `stale`.
    pub fn update(&mut self, renderer: &mut Renderer, editor: &Editor, textures: &mut EffectTextures, target: &LayerTarget, stale: &mut Vec<Arc<RenderImage>>) {
        // The spotlight patches drawn last frame; those still the same are kept, the rest dropped.
        let mut old_patches = std::mem::take(&mut self.patches);
        self.update_layers(renderer, editor, textures, target, stale, &mut old_patches);
        stale.extend(old_patches.into_iter().filter_map(|(_, p)| p.layer.map(|l| l.image)));
    }

    fn update_layers(
        &mut self,
        renderer: &mut Renderer,
        editor: &Editor,
        textures: &mut EffectTextures,
        target: &LayerTarget,
        stale: &mut Vec<Arc<RenderImage>>,
        old_patches: &mut Vec<(PatchKey, SpotlightPatch)>,
    ) {
        let drop = |l: &mut Option<Layer>, stale: &mut Vec<Arc<RenderImage>>| stale.extend(l.take().map(|l| l.image));
        textures.collect(renderer, editor);
        // An effect pressed, even before it moves: its whole-image copy starts now, off this thread.
        if let Some(key) = editor.interacting_id().and_then(|id| effect_key(editor, id)) {
            textures.prepare(renderer, editor, key);
        }
        let moved = self.moved_active(editor, target);
        if moved.is_none() {
            drop(&mut self.active, stale);
            self.active_source = None;
        }
        self.gpu = None;
        let render = |renderer: &mut Renderer, part: Part| {
            let annotations = part_of(editor, part);
            let (image, r) = render_annotations(renderer, editor, &annotations, target.width, target.height, target.view)?;
            Some(Layer { image, bounds: target.bounds(r) })
        };

        // A shape only pressed, not yet moved or resized, stays as drawn at rest, so a click redraws nothing.
        // A text being typed is drawn on its own too, so each key draws only that text.
        let dragged = editor.interacting_id().filter(|id| editor.document.find(*id).is_some() && editor.interaction_changed());
        let Some(id) = dragged.or_else(|| editor.editing_text().filter(|id| editor.document.find(*id).is_some())) else {
            self.static_key = None;
            drop(&mut self.above, stale);
            if let (Some(bounds), Some(layer)) = (self.scrolled_rest(editor, target), self.below.as_mut()) {
                layer.bounds = bounds;
                if let Some(rest) = self.rest_source.as_mut() {
                    (rest.origin, rest.bounds) = (device_origin(target), bounds);
                }
                return;
            }
            drop(&mut self.below, stale);
            self.below = render(renderer, Part::All);
            self.rest_source = self.below.as_ref().and_then(|layer| {
                let all: Vec<&Annotation> = editor.document.annotations.iter().collect();
                let [x0, y0, x1, y1] = layer_device_area(editor, &all, target.view)?;
                let inside = x0 >= 0.0 && y0 >= 0.0 && x1 <= target.width as f32 && y1 <= target.height as f32;
                inside.then(|| RestSource {
                    annotations: editor.document.annotations.clone(),
                    image: ImageKey::of(&editor.document.image),
                    editing: editor.editing_text(),
                    linear: linear_key(target),
                    origin: device_origin(target),
                    bounds: layer.bounds,
                })
            });
            return;
        };
        self.rest_source = None;

        let key = static_key(editor, id, target);
        if self.static_key.as_ref() != Some(&key) {
            drop(&mut self.below, stale);
            drop(&mut self.above, stale);
            self.below = render(renderer, Part::Below(id));
            self.above = render(renderer, Part::Above(id));
            self.static_key = Some(key.clone());
        }

        // Until the whole-image copy is made, the dragged effect (all spotlights, for one) is drawn exactly by the CPU,
        // as at rest.
        let plan = gpu_plan(editor, id);
        let copy = match &plan {
            Some(Plan::Effect { key, .. } | Plan::Spotlight { key, .. }) => textures.ready(editor, *key),
            None => None,
        };
        if plan.is_some() && copy.is_none() {
            self.active = render(renderer, Part::Only(id));
            return;
        }
        match plan {
            Some(Plan::Effect { clip, .. }) => {
                let tiles = copy.expect("checked above");
                self.gpu = Some(GpuPaint::Effect { tiles, clip });
            }
            Some(Plan::Spotlight { holes, patches, .. }) => {
                let tiles = copy.expect("checked above");
                let spots = part_of(editor, Part::Only(id));
                for area in patches {
                    if let Some(patch) = Self::patch(renderer, editor, &spots, area, target, old_patches) {
                        self.patches.push(patch);
                    }
                }
                self.gpu = Some(GpuPaint::Spotlight { tiles, holes, patches: self.patches.iter().map(|(_, p)| p.clone()).collect() });
            }
            None => {
                if let (Some(bounds), Some(layer)) = (moved, self.active.as_mut()) {
                    layer.bounds = bounds;
                    return;
                }
                // An ellipse or rotated effect fills its shape from the whole-image copy once it is made.
                let from_copy = effect_key(editor, id).is_none_or(|key| renderer.has_effect_copy(key));
                renderer.set_interacting(from_copy.then_some(id));
                self.active = render(renderer, Part::Only(id));
                renderer.set_interacting(None);
                self.active_source = self.active.as_ref().and_then(|layer| {
                    let a = editor.document.find(id)?;
                    // A layer cut by the target edge would show the cut when moved.
                    let [x0, y0, x1, y1] = layer_device_area(editor, &[a], target.view)?;
                    let inside = x0 >= 0.0 && y0 >= 0.0 && x1 <= target.width as f32 && y1 <= target.height as f32;
                    (inside && movable(a) && editor.drawing_id().is_none()).then(|| ActiveSource { annotation: a.clone(), key, bounds: layer.bounds })
                });
            }
        }
    }

    /// The patch for the spotlight box `area` (image pixels): kept from last frame when nothing in it changed, else all
    /// spotlights drawn by the CPU in that box.
    fn patch(renderer: &mut Renderer, editor: &Editor, spots: &[&Annotation], area: Rect, target: &LayerTarget, old: &mut Vec<(PatchKey, SpotlightPatch)>) -> Option<(PatchKey, SpotlightPatch)> {
        let [x0, y0, x1, y1] = target_box(area, target)?;
        let reaches = |s: &Annotation| target_box(spotlight_box(s), target).is_some_and(|[a0, b0, a1, b1]| a0 < x1 && x0 < a1 && b0 < y1 && y0 < b1);
        let key = PatchKey {
            area: [x0, y0, x1, y1],
            transform: transform_key(target),
            image: ImageKey::of(&editor.document.image),
            spots: spots.iter().filter(|s| reaches(s)).map(|s| (*s).clone()).collect(),
        };
        if let Some(i) = old.iter().position(|(k, _)| *k == key) {
            return Some(old.swap_remove(i));
        }
        let rect = PixelRect { x: x0, y: y0, width: x1 - x0, height: y1 - y0 };
        let layer = render_annotations_in(renderer, editor, spots, target.width, target.height, target.view, [x0, y0, x1, y1].map(|v| v as f32))
            .map(|(image, r)| Layer { image, bounds: target.bounds(r) });
        Some((key, SpotlightPatch { clip: target.bounds(rect), layer }))
    }

    /// Where the dragged annotation's layer goes when the annotation was only moved since it was drawn: moved by whole
    /// device pixels, so it stays sharp. It is drawn exactly again on release.
    fn moved_active(&self, editor: &Editor, target: &LayerTarget) -> Option<Bounds<Pixels>> {
        let source = self.active_source.as_ref()?;
        if !editor.interaction_changed() {
            return None;
        }
        let now = editor.document.find(editor.interacting_id()?)?;
        if static_key(editor, now.id, target) != source.key || gpu_plan(editor, now.id).is_some() {
            return None;
        }
        let d = moved_by(&source.annotation, now)?;
        let t = target.view.transform;
        let (dx, dy) = ((d.x * t.sx).round() / target.scale, (d.y * t.sy).round() / target.scale);
        Some(Bounds::new(point(source.bounds.origin.x + px(dx), source.bounds.origin.y + px(dy)), source.bounds.size))
    }

    /// Where the layer of all annotations at rest goes when only the view moved since it was drawn, by whole device
    /// pixels (a scroll): every annotation, the image and the zoom are as they were.
    fn scrolled_rest(&self, editor: &Editor, target: &LayerTarget) -> Option<Bounds<Pixels>> {
        let rest = self.rest_source.as_ref()?;
        let same = rest.image == ImageKey::of(&editor.document.image)
            && rest.editing == editor.editing_text()
            && rest.linear == linear_key(target)
            && rest.annotations == editor.document.annotations;
        if !same {
            return None;
        }
        let (x, y) = device_origin(target);
        let (dx, dy) = (x - rest.origin.0, y - rest.origin.1);
        let whole = |d: f32| (d - d.round()).abs() < 1e-3;
        (whole(dx) && whole(dy)).then(|| {
            let (dx, dy) = (dx.round() / target.scale, dy.round() / target.scale);
            Bounds::new(point(rest.bounds.origin.x + px(dx), rest.bounds.origin.y + px(dy)), rest.bounds.size)
        })
    }

    /// Drops all layers into `stale`.
    pub fn clear(&mut self, stale: &mut Vec<Arc<RenderImage>>) {
        for l in [&mut self.below, &mut self.active, &mut self.above] {
            stale.extend(l.take().map(|l| l.image));
        }
        stale.extend(self.patches.drain(..).filter_map(|(_, p)| p.layer.map(|l| l.image)));
        self.gpu = None;
        self.static_key = None;
        self.active_source = None;
        self.rest_source = None;
    }

    /// What to paint this frame.
    pub fn frame(&self) -> LayersFrame {
        LayersFrame { below: self.below.clone(), active: self.active.clone(), above: self.above.clone(), gpu: self.gpu.clone() }
    }
}

#[cfg(test)]
impl AnnotationLayers {
    /// Where the layer of the annotations at rest (or under the one being edited) is painted.
    pub(crate) fn below_bounds(&self) -> Option<Bounds<Pixels>> {
        self.below.as_ref().map(|l| l.bounds)
    }

    pub(crate) fn below_bytes(&self) -> Option<Vec<u8>> {
        self.below.as_ref().and_then(|l| l.image.as_bytes(0)).map(<[u8]>::to_vec)
    }

    /// The colour (red, green, blue, alpha) the layer of the annotations at rest has at the window point `at`.
    pub(crate) fn below_color_at(&self, at: Point<Pixels>) -> Option<[u8; 4]> {
        let layer = self.below.as_ref()?;
        let size = layer.image.size(0);
        let bytes = layer.image.as_bytes(0)?;
        let (x, y) = (at.x - layer.bounds.origin.x, at.y - layer.bounds.origin.y);
        let scale = size.width.0 as f32 / f32::from(layer.bounds.size.width);
        let (x, y) = ((f32::from(x) * scale) as i32, (f32::from(y) * scale) as i32);
        if x < 0 || y < 0 || x >= size.width.0 || y >= size.height.0 {
            return None;
        }
        let i = (y as usize * size.width.0 as usize + x as usize) * 4;
        // The image is BGRA.
        Some([bytes[i + 2], bytes[i + 1], bytes[i], bytes[i + 3]])
    }
}

/// The layers of one frame, captured so painting does not borrow the canvas.
#[derive(Clone, Default)]
pub struct LayersFrame {
    below: Option<Layer>,
    active: Option<Layer>,
    above: Option<Layer>,
    gpu: Option<GpuPaint>,
}

impl LayersFrame {
    /// Paints the layers in order. `to_window` maps image pixels to window pixels; `source_tiles` are the canvas
    /// image's tiles in window pixels, painted in the lit areas of spotlights.
    pub fn paint(&self, window: &mut Window, to_window: impl Fn(sharex_annotate::Point) -> Point<Pixels>, source_tiles: &[(Bounds<Pixels>, Arc<RenderImage>)]) {
        let paint_layer = |l: &Option<Layer>, window: &mut Window| {
            if let Some(l) = l {
                let _ = window.paint_image(l.bounds, l.bounds, Corners::default(), l.image.clone(), 0, false);
            }
        };
        let rect = |r: Rect| Bounds::from_corners(to_window(r.top_left()), to_window(r.bottom_right()));
        // Only the visible part of an image is drawn (`paint_image` paints `bounds` within `image_bounds`), and only
        // tiles under it are uploaded.
        let visible = window.content_mask().bounds;
        let paint_clipped = |window: &mut Window, clip: Bounds<Pixels>, tiles: &mut dyn Iterator<Item = (Bounds<Pixels>, &Arc<RenderImage>)>| {
            let clip = clip.intersect(&visible);
            for (b, image) in tiles {
                if b.intersects(&clip) {
                    let _ = window.paint_image(clip, b, Corners::default(), image.clone(), 0, false);
                }
            }
        };

        paint_layer(&self.below, window);
        match &self.gpu {
            Some(GpuPaint::Effect { tiles, clip }) => {
                paint_clipped(window, rect(*clip), &mut tiles.iter().map(|(r, i)| (rect(*r), i)));
            }
            Some(GpuPaint::Spotlight { tiles, holes, patches }) => {
                for (r, image) in tiles.iter() {
                    let b = rect(*r);
                    if b.intersects(&visible) {
                        let _ = window.paint_image(b, b, Corners::default(), image.clone(), 0, false);
                    }
                }
                for hole in holes {
                    paint_clipped(window, rect(*hole), &mut source_tiles.iter().map(|(b, i)| (*b, i)));
                }
                // Each patch holds every spotlight in its box, so painting it over the image there is the whole result.
                for patch in patches {
                    paint_clipped(window, patch.clip, &mut source_tiles.iter().map(|(b, i)| (*b, i)));
                    paint_layer(&patch.layer, window);
                }
            }
            None => {}
        }
        paint_layer(&self.active, window);
        paint_layer(&self.above, window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_annotate::{EditorOptions, EditorTool, Handle, Modifiers, Point as P};

    fn draw(e: &mut Editor, tool: EditorTool, a: P, b: P) -> Uuid {
        e.set_tool(tool);
        e.press(a, Modifiers::default());
        e.drag(b, Modifiers::default());
        e.release(b, Modifiers::default());
        e.document.annotations.last().unwrap().id
    }

    #[test]
    fn parts_split_around_the_dragged_annotation() {
        let mut e = Editor::new(image::RgbaImage::new(400, 300), EditorOptions::default());
        let r1 = draw(&mut e, EditorTool::Rectangle, P::new(10.0, 10.0), P::new(50.0, 50.0));
        let spot = draw(&mut e, EditorTool::Spotlight, P::new(200.0, 10.0), P::new(250.0, 50.0));
        let blur = draw(&mut e, EditorTool::Blur, P::new(10.0, 100.0), P::new(80.0, 150.0));
        let r2 = draw(&mut e, EditorTool::Rectangle, P::new(300.0, 200.0), P::new(350.0, 250.0));
        let ids = |part| part_of(&e, part).iter().map(|a| a.id).collect::<Vec<_>>();
        assert_eq!(ids(Part::Below(blur)), vec![r1, spot]);
        assert_eq!(ids(Part::Only(blur)), vec![blur]);
        assert_eq!(ids(Part::Above(blur)), vec![r2]);
        // A spotlight is redrawn with the others under everything.
        assert_eq!(ids(Part::Below(spot)), Vec::<Uuid>::new());
        assert_eq!(ids(Part::Only(spot)), vec![spot]);
        assert_eq!(ids(Part::Above(spot)), vec![r1, blur, r2]);
    }

    /// A `w` x `h` device pixel target at 150% display scale, the image at 100% zoom.
    fn target(w: u32, h: u32) -> LayerTarget {
        LayerTarget { width: w, height: h, view: View::new(1.5, 0.0, 0.0), origin: point(px(0.0), px(0.0)), scale: 1.5 }
    }

    /// Updates `layers` and returns the dragged annotation's layer, and whether its image was dropped as stale.
    fn active(layers: &mut AnnotationLayers, r: &mut Renderer, e: &Editor, t: &LayerTarget, previous: Option<&Layer>) -> (Layer, bool) {
        let mut stale = Vec::new();
        layers.update(r, e, &mut EffectTextures::default(), t, &mut stale);
        let dropped = previous.is_some_and(|p| stale.iter().any(|i| Arc::ptr_eq(i, &p.image)));
        (layers.active.clone().unwrap(), dropped)
    }

    fn shadowed_editor() -> Editor {
        let mut e = Editor::new(image::RgbaImage::from_pixel(400, 300, image::Rgba([255, 255, 255, 255])), EditorOptions::default());
        e.options.shadow = true;
        e
    }

    #[test]
    fn a_moved_shape_keeps_its_layer_and_moves_it_by_whole_device_pixels() {
        let mut e = shadowed_editor();
        draw(&mut e, EditorTool::Rectangle, P::new(50.0, 50.0), P::new(150.0, 120.0));
        assert!(e.document.annotations[0].shadow.is_some());
        let (mut layers, mut r, t) = (AnnotationLayers::default(), Renderer::new(), target(600, 450));
        e.press(P::new(100.0, 80.0), Modifiers::default());
        e.drag(P::new(101.0, 80.0), Modifiers::default());
        let (first, _) = active(&mut layers, &mut r, &e, &t, None);
        e.drag(P::new(111.0, 87.0), Modifiers::default());
        let (moved, dropped) = active(&mut layers, &mut r, &e, &t, Some(&first));
        assert!(Arc::ptr_eq(&moved.image, &first.image) && !dropped);
        // 10 and 7 image pixels are 15 and 10.5 device pixels; 10.5 rounds to 11.
        let shift = moved.bounds.origin - first.bounds.origin;
        assert!((f32::from(shift.x) - 15.0 / 1.5).abs() < 1e-4 && (f32::from(shift.y) - 11.0 / 1.5).abs() < 1e-4, "{shift:?}");
        assert_eq!(moved.bounds.size, first.bounds.size);
        // On release everything is drawn exactly again.
        e.release(P::new(111.0, 87.0), Modifiers::default());
        layers.update(&mut r, &e, &mut EffectTextures::default(), &t, &mut Vec::new());
        assert!(layers.active.is_none() && layers.active_source.is_none());
    }

    #[test]
    fn typing_draws_only_the_text_being_typed() {
        let mut e = shadowed_editor();
        draw(&mut e, EditorTool::Rectangle, P::new(10.0, 10.0), P::new(60.0, 60.0));
        draw(&mut e, EditorTool::Text, P::new(100.0, 100.0), P::new(100.0, 100.0));
        assert!(e.creating_text().is_some());
        let (mut layers, mut r, t) = (AnnotationLayers::default(), Renderer::new(), target(600, 450));
        let typed = |e: &mut Editor, s: &str| {
            e.set_editing_text(s);
            let a = e.document.find(e.creating_text().unwrap()).unwrap();
            let Kind::Text { text, style } = &a.kind else { unreachable!() };
            let size = sharex_render::text_natural_size(text, style, a.stroke_width);
            e.size_editing_text(size);
        };
        typed(&mut e, "H");
        layers.update(&mut r, &e, &mut EffectTextures::default(), &t, &mut Vec::new());
        let below = layers.below.clone().expect("the rectangle under the text");
        let first = layers.active.clone().expect("the text being typed");
        typed(&mut e, "Hi");
        let mut stale = Vec::new();
        layers.update(&mut r, &e, &mut EffectTextures::default(), &t, &mut stale);
        assert!(Arc::ptr_eq(&layers.below.as_ref().unwrap().image, &below.image));
        assert!(!Arc::ptr_eq(&layers.active.as_ref().unwrap().image, &first.image));
        assert!(stale.iter().all(|i| !Arc::ptr_eq(i, &below.image)));
    }

    #[test]
    fn resized_shapes_effects_and_cut_layers_are_drawn_again() {
        let mut r = Renderer::new();
        let redrawn = |e: &mut Editor, t: &LayerTarget, r: &mut Renderer, step: &dyn Fn(&mut Editor)| {
            let mut layers = AnnotationLayers::default();
            let (first, _) = active(&mut layers, r, e, t, None);
            step(e);
            let (next, dropped) = active(&mut layers, r, e, t, Some(&first));
            !Arc::ptr_eq(&next.image, &first.image) && dropped
        };

        // Resized.
        let mut e = shadowed_editor();
        draw(&mut e, EditorTool::Rectangle, P::new(50.0, 50.0), P::new(150.0, 120.0));
        e.press_handle(Handle::BottomRight, P::new(150.0, 120.0));
        e.drag(P::new(151.0, 121.0), Modifiers::default());
        assert!(redrawn(&mut e, &target(600, 450), &mut r, &|e| { e.drag(P::new(170.0, 130.0), Modifiers::default()); }));

        // A rotated blur is drawn by the CPU, and shows what is under it.
        let mut e = shadowed_editor();
        draw(&mut e, EditorTool::Blur, P::new(50.0, 50.0), P::new(150.0, 120.0));
        e.document.annotations[0].rotation = 30.0;
        e.press(P::new(100.0, 80.0), Modifiers::default());
        e.drag(P::new(101.0, 80.0), Modifiers::default());
        assert!(redrawn(&mut e, &target(600, 450), &mut r, &|e| { e.drag(P::new(110.0, 87.0), Modifiers::default()); }));

        // Cut by the target's edge.
        let mut e = shadowed_editor();
        draw(&mut e, EditorTool::Rectangle, P::new(50.0, 50.0), P::new(150.0, 120.0));
        e.press(P::new(100.0, 80.0), Modifiers::default());
        e.drag(P::new(99.0, 80.0), Modifiers::default());
        assert!(redrawn(&mut e, &target(200, 450), &mut r, &|e| { e.drag(P::new(90.0, 80.0), Modifiers::default()); }));
    }

    #[test]
    fn a_pressed_effect_stays_as_drawn_at_rest_until_it_changes() {
        let mut e = Editor::new(image::RgbaImage::from_pixel(400, 300, image::Rgba([40, 120, 200, 255])), EditorOptions::default());
        let pixelate = draw(&mut e, EditorTool::Pixelate, P::new(13.0, 17.0), P::new(150.0, 120.0));
        let (mut layers, mut r, t) = (AnnotationLayers::default(), Renderer::new(), target(600, 450));
        let at_rest = |layers: &AnnotationLayers| layers.gpu.is_none() && layers.active.is_none() && layers.above.is_none() && layers.below.is_some();
        let mut textures = blocking_textures();
        let mut update = |layers: &mut AnnotationLayers, r: &mut Renderer, e: &Editor| layers.update(r, e, &mut textures, &t, &mut Vec::new());

        e.press(P::new(100.0, 80.0), Modifiers::default());
        assert_eq!(e.interacting_id(), Some(pixelate));
        update(&mut layers, &mut r, &e);
        assert!(at_rest(&layers), "pressed without moving");

        e.drag(P::new(110.0, 87.0), Modifiers::default());
        update(&mut layers, &mut r, &e);
        assert!(matches!(layers.gpu, Some(GpuPaint::Effect { .. })), "moved");

        e.drag(P::new(100.0, 80.0), Modifiers::default());
        update(&mut layers, &mut r, &e);
        assert!(at_rest(&layers), "moved back to where it was pressed");

        e.release(P::new(100.0, 80.0), Modifiers::default());
        e.press_handle(Handle::BottomRight, P::new(150.0, 120.0));
        update(&mut layers, &mut r, &e);
        assert!(at_rest(&layers), "handle pressed without moving");
    }

    #[test]
    fn a_scrolled_view_moves_the_layer_at_rest() {
        let mut e = shadowed_editor();
        draw(&mut e, EditorTool::Rectangle, P::new(50.0, 50.0), P::new(150.0, 120.0));
        draw(&mut e, EditorTool::Blur, P::new(200.0, 100.0), P::new(300.0, 200.0));
        let mut r = Renderer::new();
        let mut layers = AnnotationLayers::default();
        // 400 x 300 at 150% fills a 600 x 450 target; scrolled targets are offset by `dx` device pixels.
        let at = |dx: f32| LayerTarget { width: 600, height: 450, view: View::new(1.5, dx / 1.5, 0.0), origin: point(px(0.0), px(0.0)), scale: 1.5 };
        let update = |layers: &mut AnnotationLayers, r: &mut Renderer, e: &Editor, t: &LayerTarget| {
            let mut stale = Vec::new();
            layers.update(r, e, &mut EffectTextures::default(), t, &mut stale);
            (layers.below.clone().unwrap(), stale)
        };
        let (first, _) = update(&mut layers, &mut r, &e, &at(0.0));
        let (scrolled, stale) = update(&mut layers, &mut r, &e, &at(9.0));
        assert!(Arc::ptr_eq(&scrolled.image, &first.image) && stale.is_empty());
        assert!((f32::from(first.bounds.origin.x - scrolled.bounds.origin.x) - 6.0).abs() < 1e-4, "{:?}", scrolled.bounds);
        // Half a device pixel, a changed annotation, or one cut by the target's edge: drawn again.
        let (half, stale) = update(&mut layers, &mut r, &e, &at(9.5));
        assert!(!Arc::ptr_eq(&half.image, &scrolled.image) && stale.iter().any(|i| Arc::ptr_eq(i, &scrolled.image)));
        e.document.annotations[0].stroke_width += 1.0;
        let (changed, _) = update(&mut layers, &mut r, &e, &at(9.5));
        assert!(!Arc::ptr_eq(&changed.image, &half.image));
        let (cut, _) = update(&mut layers, &mut r, &e, &at(150.0));
        let (again, _) = update(&mut layers, &mut r, &e, &at(152.0));
        assert!(!Arc::ptr_eq(&again.image, &cut.image), "the rectangle is cut at the left edge");
    }

    /// A selected arrow with a shadow switched to each style, as the toolbar's style picker does, is drawn at once with
    /// its shadow in the new style: the layer is the one a new canvas draws for it, and it changes with the style
    /// (#1590).
    #[test]
    fn a_selected_arrow_switched_to_another_style_redraws_its_shadow() {
        use sharex_annotate::ArrowStyle;
        let mut e = shadowed_editor();
        let id = draw(&mut e, EditorTool::Arrow, P::new(50.0, 150.0), P::new(300.0, 150.0));
        assert_eq!(e.selected_id(), Some(id));
        assert!(e.document.annotations[0].shadow.is_some());
        let t = target(600, 450);
        let (mut layers, mut r) = (AnnotationLayers::default(), Renderer::new());
        layers.update(&mut r, &e, &mut EffectTextures::default(), &t, &mut Vec::new());
        let drawn = |l: &AnnotationLayers| {
            assert!(l.active.is_none() && l.above.is_none() && l.gpu.is_none(), "at rest");
            l.below.as_ref().map(|l| (l.bounds, l.image.as_bytes(0).map(<[u8]>::to_vec)))
        };
        let mut seen = vec![drawn(&layers)];
        // Every style from every other: Line after Classic is the one #1590 saw.
        for style in [ArrowStyle::Line, ArrowStyle::Classic, ArrowStyle::Modern, ArrowStyle::Line, ArrowStyle::Double, ArrowStyle::Basic, ArrowStyle::Line] {
            let changes = e.modify_selected(|a| {
                if let Kind::Arrow { style: s, .. } = &mut a.kind {
                    *s = style;
                }
            });
            assert!(changes.any());
            layers.update(&mut r, &e, &mut EffectTextures::default(), &t, &mut Vec::new());
            let mut fresh = AnnotationLayers::default();
            fresh.update(&mut Renderer::new(), &e, &mut EffectTextures::default(), &t, &mut Vec::new());
            let now = drawn(&layers);
            assert!(now == drawn(&fresh), "{style:?} differs from a fresh drawing");
            assert!(now != *seen.last().unwrap(), "{style:?} drawn as the style before");
            seen.push(now);
        }
    }

    #[test]
    fn a_moved_line_keeps_its_layer() {
        let mut e = shadowed_editor();
        draw(&mut e, EditorTool::Line, P::new(50.0, 50.0), P::new(150.0, 120.0));
        let (mut layers, mut r, t) = (AnnotationLayers::default(), Renderer::new(), target(600, 450));
        e.press(P::new(75.0, 67.5), Modifiers::default());
        e.drag(P::new(76.0, 67.5), Modifiers::default());
        let (first, _) = active(&mut layers, &mut r, &e, &t, None);
        e.drag(P::new(86.0, 74.5), Modifiers::default());
        let (moved, dropped) = active(&mut layers, &mut r, &e, &t, Some(&first));
        assert!(Arc::ptr_eq(&moved.image, &first.image) && !dropped);
    }

    #[test]
    fn moved_by_needs_every_point_moved_alike() {
        let mut e = shadowed_editor();
        draw(&mut e, EditorTool::Rectangle, P::new(50.0, 50.0), P::new(150.0, 120.0));
        let before = e.document.annotations[0].clone();
        let mut now = before.clone();
        for _ in 0..10 {
            now.move_by(0.1, 0.3);
        }
        let d = moved_by(&before, &now).unwrap();
        assert!((d.x - 1.0).abs() < 1e-4 && (d.y - 3.0).abs() < 1e-4);
        now.end.x += 1.0;
        assert_eq!(moved_by(&before, &now), None);
        let mut now = before.clone();
        now.stroke_width += 1.0;
        assert_eq!(moved_by(&before, &now), None);
    }

    #[test]
    fn rectangles_of_effects_are_painted_by_the_gpu() {
        let mut e = Editor::new(image::RgbaImage::new(400, 300), EditorOptions::default());
        let blur = draw(&mut e, EditorTool::Blur, P::new(10.0, 100.0), P::new(80.0, 150.0));
        let rect = draw(&mut e, EditorTool::Rectangle, P::new(300.0, 200.0), P::new(350.0, 250.0));
        assert!(matches!(gpu_plan(&e, blur), Some(Plan::Effect { key: EffectKey::Blur(_), .. })));
        assert!(gpu_plan(&e, rect).is_none());
        e.document.annotations[0].rotation = 30.0;
        assert!(gpu_plan(&e, blur).is_none());
    }

    /// Textures made on the calling thread, ready on the frame that asks for them.
    fn blocking_textures() -> EffectTextures {
        EffectTextures { blocking: true, ..Default::default() }
    }

    #[test]
    fn an_effect_texture_is_made_off_the_ui_thread_from_the_press() {
        let mut e = Editor::new(image::RgbaImage::from_pixel(400, 300, image::Rgba([40, 120, 200, 255])), EditorOptions::default());
        let blur = draw(&mut e, EditorTool::Blur, P::new(20.0, 20.0), P::new(150.0, 120.0));
        let (mut layers, mut r, t, mut textures) = (AnnotationLayers::default(), Renderer::new(), target(600, 450), EffectTextures::default());
        let update = |layers: &mut AnnotationLayers, r: &mut Renderer, e: &Editor, textures: &mut EffectTextures| layers.update(r, e, textures, &t, &mut Vec::new());

        // Pressed: drawn as at rest, the texture started on its own thread.
        e.press(P::new(80.0, 70.0), Modifiers::default());
        update(&mut layers, &mut r, &e, &mut textures);
        assert_eq!(textures.pending.len() + textures.entries.len(), 1);
        assert!(layers.gpu.is_none() && layers.active.is_none());

        // Dragged before it is made: the CPU draws the effect, nothing waits. Once made, the GPU paints it.
        e.drag(P::new(90.0, 75.0), Modifiers::default());
        update(&mut layers, &mut r, &e, &mut textures);
        assert!(matches!(layers.gpu, Some(GpuPaint::Effect { .. })) || (layers.gpu.is_none() && layers.active.is_some()));
        textures.finish();
        e.drag(P::new(95.0, 80.0), Modifiers::default());
        update(&mut layers, &mut r, &e, &mut textures);
        assert!(matches!(layers.gpu, Some(GpuPaint::Effect { .. })) && layers.active.is_none());
        let key = effect_key(&e, blur).unwrap();
        assert!(r.has_effect_copy(key), "the copy is handed to the renderer for ellipse and rotated effects");
        e.release(P::new(95.0, 80.0), Modifiers::default());

        // A texture finished for an image that was replaced meanwhile is dropped.
        let (mut r, mut textures) = (Renderer::new(), EffectTextures::default());
        textures.prepare(&mut r, &e, key);
        e.apply_image_operation(image::RgbaImage::from_pixel(400, 300, image::Rgba([0, 0, 0, 255])), sharex_annotate::ImageTransform::None);
        textures.finish();
        textures.collect(&mut r, &e);
        assert!(textures.entries.is_empty() && textures.pending.is_empty() && !r.has_effect_copy(key));
    }

    /// Updates `layers` and returns the images of the spotlight patches painted, and the images dropped as stale.
    fn spotlight_patches(layers: &mut AnnotationLayers, r: &mut Renderer, e: &Editor, t: &LayerTarget) -> (Vec<Arc<RenderImage>>, Vec<Arc<RenderImage>>) {
        let mut stale = Vec::new();
        layers.update(r, e, &mut blocking_textures(), t, &mut stale);
        let Some(GpuPaint::Spotlight { patches, .. }) = &layers.gpu else { panic!("spotlights not painted by the GPU") };
        (patches.iter().filter_map(|p| p.layer.as_ref().map(|l| l.image.clone())).collect(), stale)
    }

    #[test]
    fn ellipse_spotlights_are_painted_by_the_gpu_with_their_boxes_drawn_by_the_cpu() {
        let mut e = Editor::new(image::RgbaImage::from_pixel(400, 300, image::Rgba([40, 120, 200, 255])), EditorOptions::default());
        let rect = draw(&mut e, EditorTool::Spotlight, P::new(20.0, 20.0), P::new(120.0, 100.0));
        let ellipse = draw(&mut e, EditorTool::Spotlight, P::new(200.0, 150.0), P::new(330.0, 260.0));
        if let Kind::Spotlight { ellipse, .. } = &mut e.document.annotations[1].kind {
            *ellipse = true;
        }
        let Some(Plan::Spotlight { holes, patches, .. }) = gpu_plan(&e, ellipse) else { panic!("no GPU plan") };
        assert_eq!((holes.len(), patches.len()), (1, 1));
        let (mut layers, mut r, t) = (AnnotationLayers::default(), Renderer::new(), target(600, 450));

        // Dragging the rectangle leaves the ellipse's box as it was: its patch is kept, not drawn again.
        e.press(P::new(70.0, 60.0), Modifiers::default());
        e.drag(P::new(71.0, 60.0), Modifiers::default());
        assert_eq!(e.interacting_id(), Some(rect));
        let (first, _) = spotlight_patches(&mut layers, &mut r, &e, &t);
        assert_eq!(first.len(), 1);
        e.drag(P::new(90.0, 75.0), Modifiers::default());
        let (kept, stale) = spotlight_patches(&mut layers, &mut r, &e, &t);
        assert!(Arc::ptr_eq(&kept[0], &first[0]) && stale.is_empty());
        e.release(P::new(90.0, 75.0), Modifiers::default());

        // Dragging the ellipse draws its box again where it is, and drops the old one.
        e.press(P::new(265.0, 205.0), Modifiers::default());
        e.drag(P::new(266.0, 205.0), Modifiers::default());
        assert_eq!(e.interacting_id(), Some(ellipse));
        let (before, _) = spotlight_patches(&mut layers, &mut r, &e, &t);
        e.drag(P::new(250.0, 190.0), Modifiers::default());
        let (after, stale) = spotlight_patches(&mut layers, &mut r, &e, &t);
        assert!(!Arc::ptr_eq(&after[0], &before[0]) && stale.iter().any(|i| Arc::ptr_eq(i, &before[0])));

        // On release everything is one layer again, and the patch is dropped.
        e.release(P::new(250.0, 190.0), Modifiers::default());
        let mut stale = Vec::new();
        layers.update(&mut r, &e, &mut EffectTextures::default(), &t, &mut stale);
        assert!(layers.gpu.is_none() && layers.patches.is_empty() && stale.iter().any(|i| Arc::ptr_eq(i, &after[0])));
    }
}
