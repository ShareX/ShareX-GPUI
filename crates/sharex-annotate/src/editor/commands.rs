//! Editor commands that change the image or move annotations between documents: the annotation
//! clipboard, inserted images, Clone, Cut out and canvas resizing.

use super::{Changes, Editor};
use crate::geometry::{Point, Rect};
use crate::model::*;
use image::RgbaImage;
use sharex_theme::Rgba8;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

/// Offset of pasted and duplicated annotations (`OffsetClonedAnnotation`).
pub const PASTE_OFFSET: f32 = 20.0;

/// The annotation clipboard, shared by every editor of the process (`EditorView._clipboardAnnotation`).
static CLIPBOARD: Mutex<Option<Annotation>> = Mutex::new(None);

/// Drags shorter than this in both directions do not pick a Cut out direction yet.
const CUT_OUT_DIRECTION_THRESHOLD: f32 = 15.0;
/// The square shown at the start point before a direction is picked.
const CUT_OUT_PREVIEW_SIZE: f32 = 30.0;

/// The Cut out overlay for a drag from `origin` to `p`: a full-height strip for a vertical cut (dragged
/// mostly sideways), a full-width strip for a horizontal one, and a small square until the drag passes the
/// threshold. The direction follows the drag on every move, as in C# (`_cutOutDirection`).
pub fn cut_out_rect(origin: Point, p: Point, image: Rect) -> (Rect, Option<bool>) {
    let dx = (p.x - origin.x).abs();
    let dy = (p.y - origin.y).abs();
    if dx < CUT_OUT_DIRECTION_THRESHOLD && dy < CUT_OUT_DIRECTION_THRESHOLD {
        let half = CUT_OUT_PREVIEW_SIZE / 2.0;
        return (Rect::from_xywh(origin.x - half, origin.y - half, CUT_OUT_PREVIEW_SIZE, CUT_OUT_PREVIEW_SIZE), None);
    }
    let vertical = dx > dy;
    let rect = if vertical {
        Rect::new(origin.x.min(p.x), image.top, origin.x.max(p.x), image.bottom)
    } else {
        Rect::new(image.left, origin.y.min(p.y), image.right, origin.y.max(p.y))
    };
    (rect, Some(vertical))
}

impl Editor {
    // ----- annotation clipboard -----

    /// Copies the selected annotation to the annotation clipboard.
    pub fn copy_selected(&mut self) -> bool {
        let Some(a) = self.selected().cloned() else { return false };
        if let Ok(mut c) = CLIPBOARD.lock() {
            *c = Some(a);
        }
        true
    }

    /// Copies the selected annotation and deletes it (one undo step).
    pub fn cut_selected(&mut self) -> Changes {
        if !self.copy_selected() {
            return Changes::NONE;
        }
        self.delete_selected()
    }

    /// Pastes the clipboard annotation 20px off its original position and selects it.
    pub fn paste_annotation(&mut self) -> Changes {
        if self.is_interacting() {
            return Changes::NONE;
        }
        let Some(mut a) = CLIPBOARD.lock().ok().and_then(|c| c.clone()) else { return Changes::NONE };
        a.id = Uuid::new_v4();
        a.translate(PASTE_OFFSET, PASTE_OFFSET);
        self.add_annotation(a)
    }

    /// Adds an annotation as one undo step and selects it.
    pub fn add_annotation(&mut self, a: Annotation) -> Changes {
        let before = self.snapshot();
        self.selected = Some(a.id);
        self.document.annotations.push(a);
        self.push_undo(before);
        Changes::SELECTION
    }

    // ----- images -----

    /// The size of an inserted emoji (`InsertEmojiAnnotation`: `defaultSize`).
    pub const EMOJI_SIZE: f32 = 160.0;

    /// Inserts an emoji sticker of [`Self::EMOJI_SIZE`] centered on `center` (clamped to the canvas), switches to the
    /// Select tool and selects it (`InsertEmojiAnnotation`).
    pub fn insert_emoji(&mut self, unicode: &str, name: &str, center: Point) -> Changes {
        let (w, h) = (self.document.width() as f32, self.document.height() as f32);
        let c = Point::new(center.x.clamp(0.0, w), center.y.clamp(0.0, h));
        let half = Self::EMOJI_SIZE / 2.0;
        let mut a = Annotation::new(EditorTool::Emoji, Kind::Emoji { unicode: unicode.to_string(), name: name.to_string() }, Point::new(c.x - half, c.y - half));
        a.end = Point::new(c.x + half, c.y + half);
        a.stroke_width = 0.0;
        a.stroke_color = Rgba8::TRANSPARENT;
        a.fill_color = Rgba8::TRANSPARENT;
        a.shadow = None;
        self.cancel_interaction();
        self.tool = EditorTool::Select;
        self.add_annotation(a)
    }

    /// Replaces the emoji of the emoji annotation `id`, keeping its place and size (`ShowEmojiPickerForReplacement`).
    pub fn replace_emoji(&mut self, id: Uuid, unicode: &str, name: &str) -> Changes {
        let Some(Kind::Emoji { unicode: current, .. }) = self.document.find(id).map(|a| &a.kind) else { return Changes::NONE };
        if current == unicode {
            return self.select(Some(id));
        }
        let before = self.snapshot();
        if let Some(a) = self.document.find_mut(id) {
            a.kind = Kind::Emoji { unicode: unicode.to_string(), name: name.to_string() };
        }
        self.selected = Some(id);
        self.push_undo(before);
        Changes::SELECTION
    }

    /// Inserts `image` as an annotation of `tool` (Image, Clone, Emoji, Cursor) with its top-left at
    /// `top_left`, at its own size, and selects it (`InsertImageAnnotationCore`). Inserting an image switches
    /// to the Select tool, cloning keeps the Clone tool.
    pub fn insert_image(&mut self, image: RgbaImage, top_left: Point, tool: EditorTool, path: Option<String>) -> Changes {
        let (w, h) = (image.width() as f32, image.height() as f32);
        let mut a = Annotation::new(tool, Kind::Image { image: SharedImage::new(image), path }, top_left);
        a.end = Point::new(top_left.x + w, top_left.y + h);
        a.stroke_width = 0.0;
        a.stroke_color = Rgba8::TRANSPARENT;
        if tool == EditorTool::Image {
            self.cancel_interaction();
            self.tool = EditorTool::Select;
        }
        self.add_annotation(a)
    }

    /// Replaces the image of the image annotation `id` with `image` at its own size, centered where the old one was
    /// (`ReplaceImageAnnotationFromFilePickerAsync`). One undo step.
    pub fn replace_annotation_image(&mut self, id: Uuid, image: RgbaImage, path: Option<String>) -> Changes {
        let Some(a) = self.document.find(id) else { return Changes::NONE };
        if !matches!(a.kind, Kind::Image { .. }) || a.tool == EditorTool::Cursor {
            return Changes::NONE;
        }
        let c = a.rect().center();
        let (w, h) = (image.width() as f32, image.height() as f32);
        let before = self.snapshot();
        if let Some(a) = self.document.find_mut(id) {
            a.start = Point::new(c.x - w / 2.0, c.y - h / 2.0);
            a.end = Point::new(c.x + w / 2.0, c.y + h / 2.0);
            a.kind = Kind::Image { image: SharedImage::new(image), path };
        }
        self.selected = Some(id);
        self.push_undo(before);
        Changes::SELECTION
    }

    /// Copies `rect` of the image (not the annotations) into a Clone annotation at the same place
    /// (`CloneRegion`).
    pub fn clone_region(&mut self, rect: Rect) -> Changes {
        let image = &self.document.image;
        let left = rect.left.max(0.0).floor();
        let top = rect.top.max(0.0).floor();
        let right = rect.right.min(image.width() as f32).ceil();
        let bottom = rect.bottom.min(image.height() as f32).ceil();
        if right <= left || bottom <= top {
            return Changes::CONTENT;
        }
        let region = image::imageops::crop_imm(&**image, left as u32, top as u32, (right - left) as u32, (bottom - top) as u32).to_image();
        self.insert_image(region, Point::new(left, top), EditorTool::Clone, None)
    }

    /// Adds `left`, `top`, `right` and `bottom` pixels around the image, filled with `color`, moving the
    /// annotations with the image (`EditorCore.ResizeCanvas`). Negative values crop.
    pub fn resize_canvas(&mut self, left: i64, top: i64, right: i64, bottom: i64, color: Rgba8) -> Changes {
        let image = &self.document.image;
        let new_w = image.width() as i64 + left + right;
        let new_h = image.height() as i64 + top + bottom;
        if new_w <= 0 || new_h <= 0 || (left, top, right, bottom) == (0, 0, 0, 0) {
            return Changes::NONE;
        }
        let Some(mut out) = filled_canvas(new_w, new_h, color) else { return Changes::NONE };
        image::imageops::replace(&mut out, &**image, left, top);
        let before = self.snapshot();
        self.document.image = Arc::new(out);
        let (dx, dy) = (left as f32, top as f32);
        for a in &mut self.document.annotations {
            a.transform_points(|p| Point::new(p.x + dx, p.y + dy));
        }
        self.pending_crop = None;
        self.push_undo(before);
        Changes::ALL
    }

    /// While typing a new text grows the canvas: room on the right and at the bottom, in steps (`ExpandCanvasLive`).
    const LIVE_EXPAND_STEP: i64 = 150;

    /// Grows the canvas so a text box reaching `right`, `bottom` (image pixels) stays on it while it is typed: past the
    /// right edge by the overflow plus 150px, past the bottom by the overflow plus the margin (`OnLiveTextEditorBoundsChanged`).
    /// Not an undo step; [`Self::end_live_expansion`] puts the image back.
    pub fn expand_canvas_live(&mut self, right: f32, bottom: f32) -> Changes {
        let (w, h) = (self.document.width() as f32, self.document.height() as f32);
        let add_right = if right > w { (right - w).ceil() as i64 + Self::LIVE_EXPAND_STEP } else { 0 };
        let add_bottom = if bottom > h { (bottom - h).ceil() as i64 + Self::AUTO_EXPAND_MARGIN as i64 } else { 0 };
        let (add_right, add_bottom) = (add_right.clamp(0, 20000), add_bottom.clamp(0, 20000));
        if add_right == 0 && add_bottom == 0 {
            return Changes::NONE;
        }
        let image = &self.document.image;
        let c = self.options.canvas_fill_color;
        let Some(mut out) = filled_canvas(image.width() as i64 + add_right, image.height() as i64 + add_bottom, c) else { return Changes::NONE };
        image::imageops::replace(&mut out, &**image, 0, 0);
        if self.live_expand_original.is_none() {
            self.live_expand_original = Some(self.document.image.clone());
        }
        self.document.image = Arc::new(out);
        Changes::ALL
    }

    /// Puts back the image from before [`Self::expand_canvas_live`] (`EndLiveCanvasExpansion`).
    pub fn end_live_expansion(&mut self) -> Changes {
        match self.live_expand_original.take() {
            Some(original) => {
                self.document.image = original;
                Changes::ALL
            }
            None => Changes::NONE,
        }
    }

    // ----- auto expand canvas -----

    /// Free space left between an annotation and the new canvas edge (`AutoExpandMargin`).
    pub const AUTO_EXPAND_MARGIN: f32 = 16.0;

    /// The bounds of `a` as drawn, for auto expand (`GetAutoExpandBounds`): rotated, with a speech balloon's tail,
    /// grown by half the stroke. `None` for annotations that never expand the canvas (`CanAutoExpandFor`: effects,
    /// spotlight and smart eraser).
    pub fn auto_expand_bounds(&self, a: &Annotation) -> Option<Rect> {
        if a.is_effect() || matches!(a.kind, Kind::SmartEraser { .. }) {
            return None;
        }
        let b = self.bounds_of(a);
        let mut b = Rect::new(b.left.min(b.right), b.top.min(b.bottom), b.left.max(b.right), b.top.max(b.bottom));
        if a.rotation % 360.0 != 0.0 {
            let c = b.center();
            b = Rect::bounding([b.top_left(), Point::new(b.right, b.top), b.bottom_right(), Point::new(b.left, b.bottom)].into_iter().map(|p| p.rotate_around(c, a.rotation)))
                .unwrap_or(b);
        }
        if let Kind::SpeechBalloon { tail_enabled: true, .. } = a.kind {
            let t = a.balloon_world_tail();
            b = Rect::new(b.left.min(t.x), b.top.min(t.y), b.right.max(t.x), b.bottom.max(t.y));
        }
        let s = a.stroke_width.max(0.0) / 2.0;
        Some(b.inflate(s, s))
    }

    /// Grows the canvas so the annotations `ids` fit in it, on the sides they cross only, with
    /// [`Self::AUTO_EXPAND_MARGIN`] to spare, filled with the canvas fill color (`AutoExpandCanvasToFit`). One undo step;
    /// growing left or up moves everything right or down. Returns the changes and the pixels added on the left and top.
    pub fn auto_expand_to_fit(&mut self, ids: &[Uuid]) -> (Changes, i64, i64) {
        const MAX_PER_SIDE: i64 = 20000;
        const TOLERANCE: f32 = 0.5;
        let union = ids
            .iter()
            .filter_map(|id| self.document.find(*id))
            .filter_map(|a| self.auto_expand_bounds(a))
            .filter(|b| b.left.is_finite() && b.top.is_finite() && b.right.is_finite() && b.bottom.is_finite())
            .reduce(|u, b| u.union(&b));
        let Some(u) = union else { return (Changes::NONE, 0, 0) };
        let (w, h) = (self.document.width() as f32, self.document.height() as f32);
        let m = Self::AUTO_EXPAND_MARGIN;
        let side = |cross: bool, amount: f32| if cross { (amount.ceil() as i64).clamp(0, MAX_PER_SIDE) } else { 0 };
        let left = side(u.left < -TOLERANCE, m - u.left);
        let top = side(u.top < -TOLERANCE, m - u.top);
        let right = side(u.right > w + TOLERANCE, u.right + m - w);
        let bottom = side(u.bottom > h + TOLERANCE, u.bottom + m - h);
        if (left, top, right, bottom) == (0, 0, 0, 0) {
            return (Changes::NONE, 0, 0);
        }
        let selected = self.selected;
        let changes = self.resize_canvas(left, top, right, bottom, self.options.canvas_fill_color);
        self.selected = selected;
        (changes, left, top)
    }

    /// Removes the columns (`vertical`) or rows from `start` to `end` and joins the remaining parts;
    /// annotations inside the strip are removed and the ones after it move back (`EditorCore.CutOut`).
    pub fn cut_out(&mut self, start: i64, end: i64, vertical: bool) -> Changes {
        let (start, end) = if start > end { (end, start) } else { (start, end) };
        let image = self.document.image.clone();
        let length = if vertical { image.width() } else { image.height() } as i64;
        if start < 0 || end > length || start >= end || end - start >= length {
            return Changes::CONTENT;
        }
        let cut = end - start;
        let (w, h) = (image.width() as i64, image.height() as i64);
        let mut out = if vertical { RgbaImage::new((w - cut) as u32, h as u32) } else { RgbaImage::new(w as u32, (h - cut) as u32) };
        if vertical {
            let left = image::imageops::crop_imm(&*image, 0, 0, start as u32, h as u32);
            let right = image::imageops::crop_imm(&*image, end as u32, 0, (w - end) as u32, h as u32);
            image::imageops::replace(&mut out, &*left, 0, 0);
            image::imageops::replace(&mut out, &*right, start, 0);
        } else {
            let upper = image::imageops::crop_imm(&*image, 0, 0, w as u32, start as u32);
            let lower = image::imageops::crop_imm(&*image, 0, end as u32, w as u32, (h - end) as u32);
            image::imageops::replace(&mut out, &*upper, 0, 0);
            image::imageops::replace(&mut out, &*lower, 0, start);
        }

        let before = self.snapshot();
        let (s, e) = (start as f32, end as f32);
        let bounds: Vec<Rect> = self.document.annotations.iter().map(|a| self.bounds_of(a)).collect();
        let mut kept = Vec::with_capacity(bounds.len());
        for (mut a, b) in std::mem::take(&mut self.document.annotations).into_iter().zip(bounds) {
            if adjust_for_cut_out(&mut a, b, s, e, vertical) {
                kept.push(a);
            }
        }
        self.document.annotations = kept;
        self.document.image = Arc::new(out);
        if self.selected.is_some_and(|id| self.document.find(id).is_none()) {
            self.selected = None;
        }
        self.push_undo(before);
        Changes::ALL
    }
}

/// `CutOutAnnotation.AdjustAnnotation`: false when the annotation lies inside the removed strip. Points after the strip
/// move back by its length and points in it to its start; points before it stay, where C# moves the start and end of a
/// shape that spans the strip back too, away from what they were drawn on. A shape with content of its own size (text,
/// a balloon, an image, an emoji) keeps that size.
fn adjust_for_cut_out(a: &mut Annotation, bounds: Rect, start: f32, end: f32, vertical: bool) -> bool {
    let (leading, trailing) = if vertical { (bounds.left, bounds.right) } else { (bounds.top, bounds.bottom) };
    if leading >= start && trailing <= end {
        return false;
    }
    if trailing <= end {
        return true;
    }
    let after = leading >= end;
    let get = |p: Point| if vertical { p.x } else { p.y };
    let set = |p: Point, v: f32| if vertical { Point::new(v, p.y) } else { Point::new(p.x, v) };
    let collapse = |p: Point| {
        let v = get(p);
        let v = if v >= end {
            v - (end - start)
        } else if v > start {
            start
        } else {
            v
        };
        set(p, v)
    };
    let sized = matches!(a.kind, Kind::Text { .. } | Kind::SpeechBalloon { .. } | Kind::Image { .. } | Kind::Emoji { .. });
    if sized && !after {
        let (from, size) = (a.rect().top_left(), a.end - a.start);
        let moved = collapse(from) - from;
        a.start = a.start + moved;
        a.end = a.start + size;
    } else {
        a.start = collapse(a.start);
        a.end = collapse(a.end);
    }
    a.transform_extra_points(collapse);
    true
}

/// A `w` x `h` canvas filled with `color`, or `None` when that much memory can't be had. The canvas can be dragged to
/// 30000 x 30000 (3.6 GB), and a failed allocation would abort the process, so the memory is asked for first.
fn filled_canvas(w: i64, h: i64, color: Rgba8) -> Option<RgbaImage> {
    let (w, h) = (u32::try_from(w).ok()?, u32::try_from(h).ok()?);
    let len = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(len).ok()?;
    pixels.resize(len, 0);
    let fill = color.to_array();
    for px in pixels.chunks_exact_mut(4) {
        px.copy_from_slice(&fill);
    }
    RgbaImage::from_raw(w, h, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::options::EditorOptions;
    use image::Rgba;

    fn editor(w: u32, h: u32) -> Editor {
        let mut img = RgbaImage::new(w, h);
        for (x, _, p) in img.enumerate_pixels_mut() {
            *p = Rgba([x as u8, 0, 0, 255]);
        }
        Editor::new(img, EditorOptions::default())
    }

    #[test]
    fn replace_annotation_image_recenters_at_the_new_size() {
        let mut e = editor(400, 300);
        e.insert_image(RgbaImage::new(100, 50), Point::new(10.0, 20.0), EditorTool::Image, None);
        let id = e.selected().unwrap().id;
        e.replace_annotation_image(id, RgbaImage::new(40, 80), Some("b.png".into()));
        let a = e.document.find(id).unwrap();
        assert_eq!((a.start, a.end), (Point::new(40.0, 5.0), Point::new(80.0, 85.0)));
        assert!(matches!(&a.kind, Kind::Image { image, path } if image.width() == 40 && path.as_deref() == Some("b.png")));
        e.undo();
        assert_eq!(e.document.find(id).unwrap().end, Point::new(110.0, 70.0));
    }

    #[test]
    fn insert_emoji_centers_a_160px_sticker_and_selects_it() {
        let mut e = editor(400, 300);
        e.set_tool(EditorTool::Rectangle);
        e.insert_emoji("1f600", "grinning face", Point::new(500.0, 100.0));
        let a = e.selected().expect("selected");
        assert_eq!(a.tool, EditorTool::Emoji);
        // The center is clamped to the canvas.
        assert_eq!((a.start, a.end), (Point::new(320.0, 20.0), Point::new(480.0, 180.0)));
        assert_eq!(e.tool, EditorTool::Select);
        assert!(matches!(&a.kind, Kind::Emoji { unicode, name } if unicode == "1f600" && name == "grinning face"));
        e.undo();
        assert!(e.document.annotations.is_empty());
    }

    #[test]
    fn replace_emoji_keeps_the_place_and_undoes() {
        let mut e = editor(400, 300);
        e.insert_emoji("1f600", "grinning face", Point::new(200.0, 150.0));
        let id = e.selected().unwrap().id;
        e.document.find_mut(id).unwrap().end = Point::new(400.0, 300.0);
        e.select(None);
        e.replace_emoji(id, "2764 fe0f", "red heart");
        let a = e.selected().expect("the replaced emoji is selected");
        assert!(matches!(&a.kind, Kind::Emoji { unicode, .. } if unicode == "2764 fe0f"));
        assert_eq!(a.end, Point::new(400.0, 300.0));
        e.undo();
        assert!(matches!(&e.document.find(id).unwrap().kind, Kind::Emoji { unicode, .. } if unicode == "1f600"));
        // The same emoji is no change, and other annotations are left alone.
        let before = e.document.annotations.clone();
        e.replace_emoji(id, "1f600", "grinning face");
        assert_eq!(e.document.annotations, before);
    }
    #[test]
    fn cut_out_joins_columns_and_moves_annotations() {
        let mut e = editor(100, 50);
        let mut a = Annotation::new(EditorTool::Rectangle, Kind::Rectangle { corner_radius: 0.0, border_style: BorderStyle::Solid }, Point::new(60.0, 10.0));
        a.end = Point::new(80.0, 20.0);
        e.document.annotations.push(a);
        e.cut_out(20, 40, true);
        assert_eq!(e.document.width(), 80);
        assert_eq!(e.document.image.get_pixel(20, 0)[0], 40);
        assert_eq!(e.document.annotations[0].start.x, 40.0);
        e.undo();
        assert_eq!(e.document.width(), 100);
    }

    #[test]
    fn cut_out_shrinks_the_shapes_over_the_strip() {
        let kind = || Kind::Rectangle { corner_radius: 0.0, border_style: BorderStyle::Solid };
        // The columns 20 to 40 go: (before, after) as the left and right of a shape.
        for (kind, before, after) in [
            (kind(), (10.0, 90.0), (10.0, 70.0)),
            (kind(), (30.0, 90.0), (20.0, 70.0)),
            (kind(), (10.0, 30.0), (10.0, 30.0)),
            (kind(), (40.0, 90.0), (20.0, 70.0)),
            (Kind::Line { border_style: BorderStyle::Solid, curve: Curve::default() }, (90.0, 10.0), (70.0, 10.0)),
            // An emoji stays square: only its place changes.
            (Kind::Emoji { unicode: "1f600".into(), name: String::new() }, (10.0, 50.0), (10.0, 50.0)),
            (Kind::Emoji { unicode: "1f600".into(), name: String::new() }, (30.0, 70.0), (20.0, 60.0)),
        ] {
            let mut e = editor(100, 100);
            let mut a = Annotation::new(EditorTool::Rectangle, kind, Point::new(before.0, 10.0));
            a.end = Point::new(before.1, 50.0);
            e.document.annotations.push(a);
            e.cut_out(20, 40, true);
            let a = &e.document.annotations[0];
            assert_eq!((a.start.x, a.end.x), after, "{before:?}");
        }
    }

    #[test]
    fn live_expansion_grows_in_steps_and_goes_back() {
        let mut e = editor(100, 80);
        assert_eq!(e.expand_canvas_live(90.0, 70.0), Changes::NONE);
        assert!(e.expand_canvas_live(110.0, 90.0).image);
        // 10 over on the right plus 150; 10 over at the bottom plus 16.
        assert_eq!((e.document.width(), e.document.height()), (260, 106));
        // Growing again keeps the first original.
        e.expand_canvas_live(300.0, 50.0);
        assert_eq!(e.document.width(), 450);
        assert!(!e.can_undo());
        e.end_live_expansion();
        assert_eq!((e.document.width(), e.document.height()), (100, 80));
        assert_eq!(e.end_live_expansion(), Changes::NONE);
    }
    #[test]
    fn auto_expand_grows_only_the_crossed_sides_with_a_margin() {
        let mut e = editor(100, 80);
        e.options.canvas_fill_color = Rgba8::WHITE;
        let mut a = Annotation::new(EditorTool::Rectangle, Kind::Rectangle { corner_radius: 0.0, border_style: BorderStyle::Solid }, Point::new(-10.0, 20.0));
        a.end = Point::new(90.0, 100.0);
        a.stroke_width = 4.0;
        let id = a.id;
        e.add_annotation(a);
        let (changes, left, top) = e.auto_expand_to_fit(&[id]);
        assert!(changes.image);
        // Left: 10 + 2 (half stroke) + 16; bottom: 100 + 2 + 16 - 80. Right and top are not crossed.
        assert_eq!((left, top), (28, 0));
        assert_eq!((e.document.width(), e.document.height()), (128, 118));
        assert_eq!(e.document.image.get_pixel(0, 0).0, [255, 255, 255, 255]);
        assert_eq!(e.document.find(id).unwrap().start, Point::new(18.0, 20.0));
        assert_eq!(e.selected().map(|a| a.id), Some(id));
        // Its own undo step.
        e.undo();
        assert_eq!((e.document.width(), e.document.height()), (100, 80));
        assert_eq!(e.document.annotations.len(), 1);
    }

    #[test]
    fn auto_expand_ignores_effects_and_shapes_inside() {
        let mut e = editor(100, 80);
        let mut blur = Annotation::new(EditorTool::Blur, Kind::Blur { amount: 5.0, ellipse: false }, Point::new(50.0, 50.0));
        blur.end = Point::new(500.0, 500.0);
        let mut inside = Annotation::new(EditorTool::Rectangle, Kind::Rectangle { corner_radius: 0.0, border_style: BorderStyle::Solid }, Point::new(10.0, 10.0));
        inside.end = Point::new(90.0, 70.0);
        let ids = [blur.id, inside.id];
        e.document.annotations.push(blur);
        e.document.annotations.push(inside);
        assert_eq!(e.auto_expand_to_fit(&ids), (Changes::NONE, 0, 0));
        assert_eq!(e.document.width(), 100);
    }
    #[test]
    fn resize_canvas_translates() {
        let mut e = editor(10, 10);
        let a = Annotation::new(EditorTool::Step, Kind::Highlight, Point::new(1.0, 1.0));
        e.document.annotations.push(a);
        e.resize_canvas(5, 6, 0, 0, Rgba8::TRANSPARENT);
        assert_eq!((e.document.width(), e.document.height()), (15, 16));
        assert_eq!(e.document.annotations[0].start, Point::new(6.0, 7.0));
    }

    #[test]
    fn copy_paste_offsets() {
        let mut e = editor(10, 10);
        let a = Annotation::new(EditorTool::Rectangle, Kind::Highlight, Point::new(1.0, 1.0));
        let id = a.id;
        e.document.annotations.push(a);
        e.select(Some(id));
        assert!(e.copy_selected());
        e.paste_annotation();
        assert_eq!(e.document.annotations.len(), 2);
        assert_eq!(e.selected().unwrap().start, Point::new(21.0, 21.0));
    }
}
