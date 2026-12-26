//! The editing session: a document, the active tool and the pointer interactions that create and change
//! annotations. It has no UI dependency, so the Image Editor and Region Capture share it; views translate
//! pointer positions into image pixels and draw what [`Editor`] describes.

use crate::crop::CropHandle;
use crate::geometry::{Point, Rect};
use crate::model::*;
use crate::options::EditorOptions;
use image::RgbaImage;
use sharex_theme::Rgba8;
use std::sync::Arc;
use uuid::Uuid;

mod commands;
mod image_ops;

pub use commands::{cut_out_rect, PASTE_OFFSET};
pub use image_ops::ImageTransform;

/// Shapes smaller than this in both directions are discarded when released (`MinShapeSize`).
pub const MIN_SHAPE_SIZE: f32 = 5.0;
/// Hit tolerance in image pixels.
pub const HIT_TOLERANCE: f32 = 5.0;
/// Distance of the rotate handle above the top edge, in image pixels.
pub const ROTATE_HANDLE_OFFSET: f32 = 30.0;

/// Keyboard modifiers relevant to drawing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
}

/// A selection handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Handle {
    TopLeft,
    TopCenter,
    TopRight,
    RightCenter,
    BottomRight,
    BottomCenter,
    BottomLeft,
    LeftCenter,
    Rotate,
    SegmentStart,
    SegmentEnd,
    SegmentCenter,
    StepTail,
    BalloonTail,
}

impl Handle {
    fn direction(self) -> (i32, i32) {
        match self {
            Handle::TopLeft => (-1, -1),
            Handle::TopCenter => (0, -1),
            Handle::TopRight => (1, -1),
            Handle::RightCenter => (1, 0),
            Handle::BottomRight => (1, 1),
            Handle::BottomCenter => (0, 1),
            Handle::BottomLeft => (-1, 1),
            Handle::LeftCenter => (-1, 0),
            _ => (0, 0),
        }
    }

    pub const RESIZE: [Handle; 8] = [
        Handle::TopLeft,
        Handle::TopCenter,
        Handle::TopRight,
        Handle::RightCenter,
        Handle::BottomRight,
        Handle::BottomCenter,
        Handle::BottomLeft,
        Handle::LeftCenter,
    ];
}

/// The image and its annotations.
#[derive(Clone)]
pub struct Document {
    pub image: Arc<RgbaImage>,
    pub annotations: Vec<Annotation>,
}

impl Document {
    pub fn new(image: RgbaImage) -> Self {
        Self { image: Arc::new(image), annotations: Vec::new() }
    }

    pub fn width(&self) -> u32 {
        self.image.width()
    }

    pub fn height(&self) -> u32 {
        self.image.height()
    }

    pub fn image_rect(&self) -> Rect {
        Rect::from_xywh(0.0, 0.0, self.width() as f32, self.height() as f32)
    }

    pub fn find(&self, id: Uuid) -> Option<&Annotation> {
        self.annotations.iter().find(|a| a.id == id)
    }

    pub fn find_mut(&mut self, id: Uuid) -> Option<&mut Annotation> {
        self.annotations.iter_mut().find(|a| a.id == id)
    }
}

#[derive(Clone, Debug)]
struct Snapshot {
    image: Arc<RgbaImage>,
    annotations: Vec<Annotation>,
    selected: Option<Uuid>,
}

/// Undo and redo stacks of whole-document snapshots. Images are shared, so a snapshot is cheap.
#[derive(Default)]
struct History {
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// Counts changes to the document (each new undo step, undo and redo), for unsaved-changes checks.
    edits: u64,
}

const MAX_HISTORY: usize = 100;

/// Measures text for annotations whose size depends on it (the step circle, an auto-sized speech balloon).
pub trait TextMeasure {
    /// Width and height of `text` drawn with `font_size` pixels.
    fn measure(&self, text: &str, font_size: f32, bold: bool) -> (f32, f32);

    /// Width and height of `text` in `style`, on its own lines without wrapping.
    fn measure_styled(&self, text: &str, style: &TextStyle) -> (f32, f32) {
        self.measure(text, style.font_size, style.bold)
    }
}

/// A rough measurer used when the renderer's is not available (tests).
pub struct ApproximateMeasure;

impl TextMeasure for ApproximateMeasure {
    fn measure(&self, text: &str, font_size: f32, _bold: bool) -> (f32, f32) {
        (text.chars().count() as f32 * font_size * 0.55, font_size * 1.33)
    }
}

/// What a pointer press did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PressResult {
    /// Nothing happened (outside anything interactive).
    None,
    /// A new annotation is being drawn.
    Drawing,
    /// An annotation was selected and is being moved.
    Moving,
    /// A crop rectangle is being drawn.
    Cropping,
}

#[derive(Clone, Debug)]
enum Interaction {
    Idle,
    /// `straight`: Shift is drawing a straight segment in a freehand stroke (`_isFreehandStraightLine`).
    Drawing { id: Uuid, origin: Point, last: Point, moving: bool, ctrl_was_held: bool, straight: bool },
    Moving { id: Uuid, last: Point, before: Snapshot },
    /// `free` is the last pointer position handled without Shift: Shift keeps the proportions the shape had there.
    Handle { id: Uuid, handle: Handle, origin: Point, free: Point, original: Annotation, before: Snapshot },
    /// A rectangle dragged for the Crop, Clone or Cut out tool.
    /// For Cut out, `vertical` is the cut direction once the drag passed the direction threshold.
    Region { tool: EditorTool, origin: Point, rect: Rect, vertical: Option<bool> },
    /// A handle of the pending crop, or its inside, dragged from `start`; `original` is the crop before the drag.
    CropDrag { handle: CropHandle, start: Point, original: Rect },
    /// The Text or Speech balloon tool pressed: nothing is drawn, and the text box opens where the button is released.
    PlacingText,
}

/// Something views must react to after an editor call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Annotations or the image changed: redraw.
    pub content: bool,
    /// The selection or tool changed: update the toolbars.
    pub selection: bool,
    /// The image itself was replaced (crop, ...): refit the view.
    pub image: bool,
}

impl Changes {
    pub const NONE: Changes = Changes { content: false, selection: false, image: false };
    pub const CONTENT: Changes = Changes { content: true, selection: false, image: false };
    pub const SELECTION: Changes = Changes { content: true, selection: true, image: false };
    pub const ALL: Changes = Changes { content: true, selection: true, image: true };

    pub fn any(&self) -> bool {
        self.content || self.selection || self.image
    }
}

impl std::ops::BitOr for Changes {
    type Output = Changes;
    fn bitor(mut self, rhs: Self) -> Changes {
        self |= rhs;
        self
    }
}

impl std::ops::BitOrAssign for Changes {
    fn bitor_assign(&mut self, rhs: Self) {
        self.content |= rhs.content;
        self.selection |= rhs.selection;
        self.image |= rhs.image;
    }
}

/// An editing session.
pub struct Editor {
    pub document: Document,
    pub tool: EditorTool,
    pub options: EditorOptions,
    selected: Option<Uuid>,
    interaction: Interaction,
    history: History,
    /// The number the next step annotation gets.
    pub next_step_number: i32,
    /// The starting number picked in the options row (`StepStartNumber`, 1 to 10).
    pub step_start_number: i32,
    measure: Box<dyn TextMeasure>,
    /// The Cursor tool's images, from the UI crate (the platform's cursors).
    cursor_images: Option<Box<dyn Fn(CursorType) -> Option<RgbaImage>>>,
    /// A pending crop rectangle awaiting confirmation (Enter or double click).
    pub pending_crop: Option<Rect>,
    /// The text annotation being edited, and the document before the edit for undo.
    text_edit: Option<(Uuid, Snapshot)>,
    /// The image before the canvas grew while a new text was typed (`_liveExpandOriginal`).
    live_expand_original: Option<Arc<RgbaImage>>,
    /// An effect preview that shows in place of the document's image, and the image it stands for.
    preview: Option<(Arc<RgbaImage>, Arc<RgbaImage>)>,
    /// The group of the last undo step, while further changes of that group join it.
    coalesce: Option<(u64, Uuid)>,
}

impl Editor {
    pub fn new(image: RgbaImage, options: EditorOptions) -> Self {
        Self {
            document: Document::new(image),
            tool: EditorTool::Rectangle,
            options,
            selected: None,
            interaction: Interaction::Idle,
            history: History::default(),
            next_step_number: 1,
            step_start_number: 1,
            measure: Box::new(ApproximateMeasure),
            cursor_images: None,
            pending_crop: None,
            text_edit: None,
            live_expand_original: None,
            preview: None,
            coalesce: None,
        }
    }

    /// Sets where the Cursor tool gets its images.
    pub fn set_cursor_images(&mut self, images: Box<dyn Fn(CursorType) -> Option<RgbaImage>>) {
        self.cursor_images = Some(images);
    }

    /// The image of a cursor type, for the Cursor tool and its picker.
    pub fn cursor_image(&self, t: CursorType) -> Option<RgbaImage> {
        self.cursor_images.as_ref().and_then(|f| f(t))
    }

    pub fn set_text_measure(&mut self, measure: Box<dyn TextMeasure>) {
        self.measure = measure;
    }

    // ----- queries -----

    pub fn selected(&self) -> Option<&Annotation> {
        self.selected.and_then(|id| self.document.find(id))
    }

    pub fn selected_id(&self) -> Option<Uuid> {
        self.selected
    }

    /// A number that changes whenever the document changes (`IsDirty`): compare it with the value when the image was
    /// opened or saved.
    pub fn edit_count(&self) -> u64 {
        self.history.edits
    }

    pub fn can_undo(&self) -> bool {
        !self.history.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.history.redo.is_empty()
    }

    pub fn is_interacting(&self) -> bool {
        !matches!(self.interaction, Interaction::Idle)
    }

    /// The annotation being drawn, moved or resized right now.
    pub fn interacting_id(&self) -> Option<Uuid> {
        match self.interaction {
            Interaction::Drawing { id, .. } | Interaction::Moving { id, .. } | Interaction::Handle { id, .. } => Some(id),
            _ => None,
        }
    }

    /// Whether the annotation being drawn, moved or resized differs from how it was when pressed. A shape that is only
    /// pressed is unchanged, so it can still be drawn as it is at rest.
    pub fn interaction_changed(&self) -> bool {
        match &self.interaction {
            Interaction::Drawing { .. } => true,
            Interaction::Moving { id, before, .. } => self.document.find(*id) != before.annotations.iter().find(|a| a.id == *id),
            Interaction::Handle { id, original, .. } => self.document.find(*id) != Some(original),
            _ => false,
        }
    }

    /// The annotation being drawn right now.
    pub fn drawing_id(&self) -> Option<Uuid> {
        match self.interaction {
            Interaction::Drawing { id, .. } => Some(id),
            _ => None,
        }
    }

    /// The rectangle being dragged for the Clone or Cut out tool, with its tool.
    pub fn region_rect(&self) -> Option<(EditorTool, Rect)> {
        match self.interaction {
            Interaction::Region { tool, rect, .. } if tool != EditorTool::Crop => Some((tool, rect)),
            _ => None,
        }
    }

    /// The crop rectangle being dragged or awaiting confirmation.
    pub fn crop_rect(&self) -> Option<Rect> {
        match self.interaction {
            Interaction::Region { tool: EditorTool::Crop, rect, .. } => Some(rect),
            _ => self.pending_crop,
        }
    }

    pub fn step_radius(&self, a: &Annotation) -> f32 {
        if let Kind::Step { number, step_type, text, .. } = &a.kind {
            let label = step_type.format(*number);
            let (w, h) = self.measure.measure(&label, (text.font_size * 0.6).max(1.0), text.bold);
            Annotation::step_radius(text.font_size, w, h)
        } else {
            0.0
        }
    }

    pub fn bounds_of(&self, a: &Annotation) -> Rect {
        a.bounds(|a| self.step_radius(a))
    }

    /// The topmost annotation under `p`; with `only_tool`, ignores annotations of other tools.
    pub fn hit_test(&self, p: Point, only_tool: Option<EditorTool>) -> Option<Uuid> {
        self.document
            .annotations
            .iter()
            .rev()
            .filter(|a| only_tool.is_none_or(|t| a.tool == t))
            .find(|a| a.hit_test(p, HIT_TOLERANCE, |a| self.step_radius(a)))
            .map(|a| a.id)
    }

    /// The topmost annotation under `p` that the active tool acts on (`HitTestActiveToolShape`): any annotation with
    /// the Select tool, none with Crop and Cut out, otherwise only the active tool's own.
    pub fn hit_test_active_tool(&self, p: Point) -> Option<Uuid> {
        match self.tool {
            EditorTool::Select => self.hit_test(p, None),
            EditorTool::Crop | EditorTool::CutOut => None,
            t => self.hit_test(p, Some(t)),
        }
    }

    /// The handles of the selected annotation, in image pixels.
    pub fn handles(&self) -> Vec<(Handle, Point)> {
        let Some(a) = self.selected() else { return Vec::new() };
        // A text being created is not selected until it is committed.
        if self.drawing_id() == Some(a.id) || self.creating_text() == Some(a.id) {
            return Vec::new();
        }
        let mut out = Vec::new();
        match &a.kind {
            Kind::Line { .. } | Kind::Arrow { .. } => {
                out.push((Handle::SegmentStart, a.start));
                out.push((Handle::SegmentEnd, a.end));
                if a.curve().is_some() {
                    out.push((Handle::SegmentCenter, a.curve_anchor()));
                }
            }
            Kind::Freehand { .. } => {}
            Kind::Step { tail, tail_enabled, .. } => {
                if *tail_enabled {
                    let b = self.bounds_of(a);
                    out.push((Handle::StepTail, tail.unwrap_or(b.bottom_right())));
                }
            }
            _ => {
                let b = self.bounds_of(a);
                let c = b.center();
                let corner = |h: Handle| {
                    let (dx, dy) = h.direction();
                    let x = match dx {
                        -1 => b.left,
                        1 => b.right,
                        _ => c.x,
                    };
                    let y = match dy {
                        -1 => b.top,
                        1 => b.bottom,
                        _ => c.y,
                    };
                    Point::new(x, y).rotate_around(c, a.rotation)
                };
                for h in Handle::RESIZE {
                    out.push((h, corner(h)));
                }
                if supports_rotation(a) {
                    out.push((Handle::Rotate, Point::new(c.x, b.top - ROTATE_HANDLE_OFFSET).rotate_around(c, a.rotation)));
                }
                if let Kind::SpeechBalloon { tail_enabled: true, .. } = a.kind {
                    out.push((Handle::BalloonTail, a.balloon_world_tail()));
                }
            }
        }
        out
    }

    // ----- commands -----

    /// Shows `image` without an undo step: an effect preview standing for `original`, or `original` itself. An edit
    /// made meanwhile records `original`, so undoing it never brings a preview back.
    pub fn show_preview(&mut self, image: Arc<RgbaImage>, original: Arc<RgbaImage>) {
        self.document.image = image.clone();
        self.preview = (!Arc::ptr_eq(&image, &original)).then_some((image, original));
    }

    fn snapshot(&self) -> Snapshot {
        let image = match &self.preview {
            Some((shown, original)) if Arc::ptr_eq(shown, &self.document.image) => original,
            _ => &self.document.image,
        };
        Snapshot { image: image.clone(), annotations: self.document.annotations.clone(), selected: self.selected }
    }

    /// Records `snapshot` (the state before a change that is already made) as an undo step.
    fn push_undo(&mut self, snapshot: Snapshot) {
        self.coalesce = None;
        self.history.edits += 1;
        self.history.undo.push(snapshot);
        if self.history.undo.len() > MAX_HISTORY {
            self.history.undo.remove(0);
        }
        self.history.redo.clear();
        // C# recalculates the step counter on every history change (`RecalculateNumberCounter`), so a duplicated,
        // pasted, cropped away or renumbered step moves it too (#1279).
        self.renumber_steps();
    }

    /// Like [`Editor::modify_selected`], but consecutive changes with the same `group` (a color dragged in the
    /// picker) undo as one step. Any other change, undo, redo or selection change ends the group.
    pub fn modify_selected_coalesced(&mut self, group: u64, f: impl FnOnce(&mut Annotation)) -> Changes {
        let Some(id) = self.selected else { return Changes::NONE };
        let before = self.snapshot();
        let Some(a) = self.document.find_mut(id) else { return Changes::NONE };
        let old = a.clone();
        f(a);
        if *a == old {
            return Changes::NONE;
        }
        self.history.edits += 1;
        if self.coalesce != Some((group, id)) || self.history.undo.is_empty() {
            self.push_undo(before);
            self.coalesce = Some((group, id));
        } else {
            self.renumber_steps();
        }
        Changes::CONTENT
    }

    /// Ends the group of [`Editor::modify_selected_coalesced`], so the next change of the same group is its own undo
    /// step: called when a slider drag ends.
    pub fn end_coalesce(&mut self) {
        self.coalesce = None;
    }

    fn restore(&mut self, s: Snapshot) -> Changes {
        self.history.edits += 1;
        let image_changed = !Arc::ptr_eq(&s.image, &self.document.image);
        self.document.image = s.image;
        self.document.annotations = s.annotations;
        self.selected = s.selected.filter(|id| self.document.find(*id).is_some());
        self.coalesce = None;
        self.interaction = Interaction::Idle;
        self.pending_crop = None;
        self.renumber_steps();
        Changes { content: true, selection: true, image: image_changed }
    }

    pub fn undo(&mut self) -> Changes {
        if self.is_interacting() {
            return Changes::NONE;
        }
        match self.history.undo.pop() {
            Some(s) => {
                let current = self.snapshot();
                self.history.redo.push(current);
                self.restore(s)
            }
            None => Changes::NONE,
        }
    }

    pub fn redo(&mut self) -> Changes {
        if self.is_interacting() {
            return Changes::NONE;
        }
        match self.history.redo.pop() {
            Some(s) => {
                let current = self.snapshot();
                self.history.undo.push(current);
                self.restore(s)
            }
            None => Changes::NONE,
        }
    }

    pub fn set_tool(&mut self, tool: EditorTool) -> Changes {
        self.cancel_interaction();
        self.pending_crop = None;
        self.tool = tool;
        if tool != EditorTool::Select {
            // Keep a selection of the new tool's kind, like the toolbar does for the options row.
            if self.selected().is_some_and(|a| a.tool != tool) {
                self.selected = None;
            }
        }
        Changes::SELECTION
    }

    pub fn select(&mut self, id: Option<Uuid>) -> Changes {
        if self.selected == id {
            return Changes::NONE;
        }
        self.selected = id;
        self.coalesce = None;
        Changes::SELECTION
    }

    pub fn delete_selected(&mut self) -> Changes {
        if self.is_interacting() {
            return Changes::NONE;
        }
        let Some(id) = self.selected else { return Changes::NONE };
        let before = self.snapshot();
        self.document.annotations.retain(|a| a.id != id);
        self.selected = None;
        self.push_undo(before);
        Changes::SELECTION
    }

    pub fn clear_annotations(&mut self) -> Changes {
        if self.document.annotations.is_empty() || self.is_interacting() {
            return Changes::NONE;
        }
        let before = self.snapshot();
        self.document.annotations.clear();
        self.selected = None;
        self.push_undo(before);
        Changes::SELECTION
    }

    /// Changes the selected annotation's z-order: `to_end` moves it all the way, `forward` toward the top.
    pub fn reorder_selected(&mut self, forward: bool, to_end: bool) -> Changes {
        if self.is_interacting() {
            return Changes::NONE;
        }
        let Some(id) = self.selected else { return Changes::NONE };
        let list = &mut self.document.annotations;
        let Some(index) = list.iter().position(|a| a.id == id) else { return Changes::NONE };
        let target = match (forward, to_end) {
            (true, true) => list.len() - 1,
            (false, true) => 0,
            (true, false) => (index + 1).min(list.len() - 1),
            (false, false) => index.saturating_sub(1),
        };
        if target == index {
            return Changes::NONE;
        }
        let before = self.snapshot();
        let a = self.document.annotations.remove(index);
        self.document.annotations.insert(target, a);
        self.push_undo(before);
        Changes::CONTENT
    }

    pub fn duplicate_selected(&mut self) -> Changes {
        if self.is_interacting() {
            return Changes::NONE;
        }
        let Some(a) = self.selected().cloned() else { return Changes::NONE };
        let before = self.snapshot();
        let mut copy = a;
        copy.id = Uuid::new_v4();
        copy.translate(PASTE_OFFSET, PASTE_OFFSET);
        self.selected = Some(copy.id);
        self.document.annotations.push(copy);
        self.push_undo(before);
        Changes::SELECTION
    }

    /// Applies a change to the selected annotation as one undo step (used by the option controls).
    pub fn modify_selected(&mut self, f: impl FnOnce(&mut Annotation)) -> Changes {
        let Some(id) = self.selected else { return Changes::NONE };
        let before = self.snapshot();
        let Some(a) = self.document.find_mut(id) else { return Changes::NONE };
        let old = a.clone();
        f(a);
        if *a == old {
            return Changes::NONE;
        }
        self.push_undo(before);
        Changes::CONTENT
    }

    /// Bakes `flattened` (the rendered image with annotations) in and removes the annotations.
    pub fn flatten(&mut self, flattened: RgbaImage) -> Changes {
        let before = self.snapshot();
        self.document.image = Arc::new(flattened);
        self.document.annotations.clear();
        self.selected = None;
        self.push_undo(before);
        Changes::ALL
    }

    /// The starting number picker (`OnStepStartNumberChanged`).
    pub fn set_step_start_number(&mut self, number: i32) {
        self.step_start_number = number.clamp(1, 10);
        self.renumber_steps();
    }

    /// The step type picker (`ApplyStepTypeToAnnotations`): new steps get `step_type`, and so do all that are there, as
    /// one undo step.
    pub fn set_step_type(&mut self, step_type: StepType) -> Changes {
        self.options.step_type = step_type;
        if self.is_interacting() || !self.document.annotations.iter().any(|a| matches!(a.kind, Kind::Step { step_type: t, .. } if t != step_type)) {
            return Changes::NONE;
        }
        let before = self.snapshot();
        for a in &mut self.document.annotations {
            if let Kind::Step { step_type: t, .. } = &mut a.kind {
                *t = step_type;
            }
        }
        self.push_undo(before);
        Changes::CONTENT
    }

    fn renumber_steps(&mut self) {
        let max = self
            .document
            .annotations
            .iter()
            .filter_map(|a| match a.kind {
                Kind::Step { number, .. } => Some(number),
                _ => None,
            })
            .max();
        // `RecalculateNumberCounter`: after the highest number in use, and never below the chosen start number.
        self.next_step_number = max.map_or(1, |m| m + 1).max(self.step_start_number);
    }

    // ----- crop -----

    /// Crops the image to `rect` (image pixels), moving annotations with it.
    pub fn crop(&mut self, rect: Rect) -> Changes {
        let bounds = rect.round_out();
        let image_rect = crate::geometry::IntRect { x: 0, y: 0, width: self.document.width(), height: self.document.height() };
        let Some(r) = bounds.intersect(&image_rect) else { return Changes::NONE };
        let before = self.snapshot();
        let cropped = image::imageops::crop_imm(&*self.document.image, r.x as u32, r.y as u32, r.width, r.height).to_image();
        self.document.image = Arc::new(cropped);
        let (dx, dy) = (r.x as f32, r.y as f32);
        for a in &mut self.document.annotations {
            a.transform_points(|p| Point::new(p.x - dx, p.y - dy));
        }
        self.pending_crop = None;
        self.push_undo(before);
        Changes::ALL
    }

    /// The resize handles of the pending crop (non-quick crop), shown while it waits for confirmation.
    pub fn crop_handles(&self) -> Vec<(CropHandle, Point)> {
        match self.pending_crop {
            Some(r) if self.tool == EditorTool::Crop => CropHandle::RESIZE.iter().map(|&h| (h, h.position(r))).collect(),
            _ => Vec::new(),
        }
    }

    /// Starts dragging a handle of the pending crop at `p` (image pixels).
    pub fn press_crop_handle(&mut self, handle: CropHandle, p: Point) {
        if let Some(original) = self.pending_crop {
            self.cancel_interaction();
            self.interaction = Interaction::CropDrag { handle, start: p, original };
        }
    }

    /// Whether a crop handle or the crop rectangle is being dragged.
    pub fn is_dragging_crop(&self) -> bool {
        matches!(self.interaction, Interaction::CropDrag { .. })
    }

    /// Crops to the pending crop. A handle still held (Enter during a drag) lets go of it.
    pub fn confirm_crop(&mut self) -> Changes {
        let Some(r) = self.pending_crop.take() else { return Changes::NONE };
        if self.is_dragging_crop() {
            self.interaction = Interaction::Idle;
        }
        self.crop(r)
    }

    // ----- pointer -----

    /// Left button pressed at `p` (image pixels). Handles are hit-tested by the view in screen space and
    /// reported with [`Editor::press_handle`] instead.
    pub fn press(&mut self, p: Point, mods: Modifiers) -> PressResult {
        self.cancel_interaction();

        if self.tool == EditorTool::Crop {
            if let Some(r) = self.pending_crop
                && r.contains(p)
            {
                // Inside the pending crop: moves it (`Crop_Move`).
                self.interaction = Interaction::CropDrag { handle: CropHandle::Move, start: p, original: r };
                return PressResult::Cropping;
            }
            self.pending_crop = None;
        }
        if matches!(self.tool, EditorTool::Crop | EditorTool::CutOut) {
            let p = clamp_to(p, self.document.image_rect());
            self.selected = None;
            self.interaction = Interaction::Region { tool: self.tool, origin: p, rect: Rect::from_points(p, p), vertical: None };
            return PressResult::Cropping;
        }

        // Selecting: the Select tool picks any annotation, a drawing tool only its own kind (not freehand).
        let pick = match self.tool {
            EditorTool::Select => self.hit_test(p, None),
            EditorTool::Freehand => None,
            t => self.hit_test(p, Some(t)),
        };
        if let Some(id) = pick {
            self.selected = Some(id);
            self.interaction = Interaction::Moving { id, last: p, before: self.snapshot() };
            return PressResult::Moving;
        }

        if self.tool == EditorTool::Clone {
            let p = clamp_to(p, self.document.image_rect());
            self.selected = None;
            self.interaction = Interaction::Region { tool: EditorTool::Clone, origin: p, rect: Rect::from_points(p, p), vertical: None };
            return PressResult::Cropping;
        }

        if self.tool == EditorTool::Select || !self.tool.creates_annotation() {
            self.selected = None;
            return PressResult::None;
        }

        let p = if self.tool == EditorTool::SmartEraser {
            clamp_to(p, self.document.image_rect())
        } else {
            p
        };
        if matches!(self.tool, EditorTool::Text | EditorTool::SpeechBalloon) {
            self.selected = None;
            self.interaction = Interaction::PlacingText;
            return PressResult::Drawing;
        }
        let Some(annotation) = self.create_annotation(p) else {
            return PressResult::None;
        };
        let id = annotation.id;
        // The new shape is added to the document right away so it is drawn with the others; it is
        // committed to the history on release.
        self.document.annotations.push(annotation);
        self.selected = Some(id);
        self.interaction = Interaction::Drawing { id, origin: p, last: p, moving: false, ctrl_was_held: mods.control, straight: false };
        PressResult::Drawing
    }

    /// Left button pressed on a selection handle of the selected annotation.
    pub fn press_handle(&mut self, handle: Handle, p: Point) {
        let Some(a) = self.selected().cloned() else { return };
        let before = self.snapshot();
        self.interaction = Interaction::Handle { id: a.id, handle, origin: p, free: p, original: a, before };
    }

    /// Pointer moved with the left button down.
    pub fn drag(&mut self, p: Point, mods: Modifiers) -> Changes {
        let image_rect = self.document.image_rect();
        // Taken out and put back rather than cloned: the snapshot in it holds every annotation.
        match std::mem::replace(&mut self.interaction, Interaction::Idle) {
            still @ (Interaction::Idle | Interaction::PlacingText) => {
                self.interaction = still;
                Changes::NONE
            }
            Interaction::CropDrag { handle, start, original } => {
                self.interaction = Interaction::CropDrag { handle, start, original };
                self.pending_crop = Some(crate::crop::resize_bounds(handle, start, p, original, image_rect.width(), image_rect.height()));
                Changes::CONTENT
            }
            Interaction::Region { tool, origin, .. } => {
                let p = clamp_to(p, image_rect);
                let (rect, vertical) = match tool {
                    EditorTool::CutOut => cut_out_rect(origin, p, image_rect),
                    EditorTool::Crop => (shift_square(origin, p, mods.shift), None),
                    _ => (Rect::from_points(origin, p), None),
                };
                self.interaction = Interaction::Region { tool, origin, rect, vertical };
                Changes::CONTENT
            }
            Interaction::Moving { id, last, before } => {
                if let Some(a) = self.document.find_mut(id) {
                    a.move_by(p.x - last.x, p.y - last.y);
                }
                self.interaction = Interaction::Moving { id, last: p, before };
                Changes::CONTENT
            }
            Interaction::Handle { id, handle, origin, free, original, before } => {
                let rotation_center = self.bounds_of(&original).center();
                if let Some(a) = self.document.find_mut(id) {
                    apply_handle(a, &original, handle, origin, free, p, mods, rotation_center);
                }
                let free = if mods.shift { free } else { p };
                self.interaction = Interaction::Handle { id, handle, origin, free, original, before };
                Changes::CONTENT
            }
            Interaction::Drawing { id, origin, last, moving, ctrl_was_held, mut straight } => {
                let tool = self.tool;
                let p = if tool == EditorTool::SmartEraser { clamp_to(p, image_rect) } else { p };

                // Ctrl moves the shape being drawn instead of resizing it.
                if mods.control && (moving || !ctrl_was_held) && !matches!(tool, EditorTool::Freehand) {
                    let (dx, dy) = (p.x - last.x, p.y - last.y);
                    if let Some(a) = self.document.find_mut(id) {
                        a.move_by(dx, dy);
                    }
                    let origin = Point::new(origin.x + dx, origin.y + dy);
                    self.interaction = Interaction::Drawing { id, origin, last: p, moving: true, ctrl_was_held: true, straight };
                    self.update_eraser_fill(id);
                    return Changes::CONTENT;
                }

                if let Some(a) = self.document.find_mut(id) {
                    match &mut a.kind {
                        Kind::Freehand { points, .. } => {
                            add_freehand_point(points, p, mods.shift, &mut straight);
                        }
                        Kind::Line { .. } | Kind::Arrow { .. } => {
                            let end = if mods.shift { snap_45(origin, p) } else { p };
                            a.set_segment_ends(origin, end);
                        }
                        // The step follows the pointer until the button is released.
                        Kind::Step { .. } => a.move_by(p.x - last.x, p.y - last.y),
                        // The cursor follows the pointer at its own size.
                        Kind::Image { .. } if tool == EditorTool::Cursor => {
                            let (w, h) = (a.end.x - a.start.x, a.end.y - a.start.y);
                            a.start = p;
                            a.end = Point::new(p.x + w, p.y + h);
                        }
                        _ => {
                            let r = shift_square(origin, p, mods.shift);
                            a.start = r.top_left();
                            a.end = r.bottom_right();
                        }
                    }
                }
                self.update_eraser_fill(id);
                self.interaction = Interaction::Drawing { id, origin, last: p, moving: false, ctrl_was_held: mods.control, straight };
                Changes::CONTENT
            }
        }
    }

    /// `UpdateSmartEraserFill`: the fill of a smart eraser being drawn follows its new bounds.
    fn update_eraser_fill(&mut self, id: Uuid) {
        let image = self.document.image.clone();
        if let Some(a) = self.document.find_mut(id) {
            let r = a.rect();
            if let Kind::SmartEraser { fill } = &mut a.kind {
                *fill = EraserFill::configure(&image, r);
            }
        }
    }

    /// Left button released.
    pub fn release(&mut self, p: Point, _mods: Modifiers) -> Changes {
        match std::mem::replace(&mut self.interaction, Interaction::Idle) {
            Interaction::Idle => Changes::NONE,
            Interaction::CropDrag { .. } => Changes::CONTENT,
            // A new text or speech balloon starts where the button is released and is edited first; it enters the
            // history when its text is committed.
            Interaction::PlacingText => {
                let Some(mut a) = self.create_annotation(p) else { return Changes::NONE };
                if matches!(a.kind, Kind::SpeechBalloon { tail_enabled: true, .. }) {
                    a.ensure_balloon_tail();
                }
                let (id, before) = (a.id, self.snapshot());
                self.document.annotations.push(a);
                self.start_text_edit(id, before);
                Changes::SELECTION
            }
            Interaction::Region { tool: EditorTool::Crop, rect, .. } => {
                if rect.width() >= MIN_SHAPE_SIZE && rect.height() >= MIN_SHAPE_SIZE {
                    if self.options.quick_crop {
                        return self.crop(rect);
                    }
                    self.pending_crop = Some(rect);
                }
                Changes::CONTENT
            }
            Interaction::Region { tool: EditorTool::Clone, rect, .. } => {
                if rect.width() >= MIN_SHAPE_SIZE && rect.height() >= MIN_SHAPE_SIZE {
                    return self.clone_region(rect);
                }
                Changes::CONTENT
            }
            Interaction::Region { rect, vertical, .. } => match vertical {
                Some(true) if rect.width() > 0.0 => self.cut_out(rect.left.round() as i64, rect.right.round() as i64, true),
                Some(false) if rect.height() > 0.0 => self.cut_out(rect.top.round() as i64, rect.bottom.round() as i64, false),
                _ => Changes::CONTENT,
            },
            Interaction::Moving { id, before, .. } => {
                let moved = self.document.find(id) != before.annotations.iter().find(|a| a.id == id);
                if moved {
                    self.push_undo(before);
                }
                Changes::SELECTION
            }
            Interaction::Handle { id, original, before, .. } => {
                if self.document.find(id) != Some(&original) {
                    self.push_undo(before);
                }
                Changes::SELECTION
            }
            Interaction::Drawing { id, origin, .. } => {
                let tool = self.tool;
                let size_based = !matches!(tool, EditorTool::Step | EditorTool::Freehand | EditorTool::Cursor);
                let too_small = size_based && (p.x - origin.x).abs() < MIN_SHAPE_SIZE && (p.y - origin.y).abs() < MIN_SHAPE_SIZE;
                let freehand_empty = matches!(self.document.find(id).map(|a| &a.kind), Some(Kind::Freehand { points, .. }) if points.len() < 2);
                if too_small || freehand_empty {
                    self.document.annotations.retain(|a| a.id != id);
                    self.selected = None;
                    return Changes::SELECTION;
                }

                // Committed: the snapshot before the shape existed goes to the undo stack.
                let mut before = self.snapshot();
                before.annotations.retain(|a| a.id != id);
                before.selected = None;
                self.push_undo(before);
                // Freehand paths are not resizable with handles, so they are not left selected.
                if tool == EditorTool::Freehand {
                    self.selected = None;
                }
                Changes::SELECTION
            }
        }
    }

    /// Cancels the interaction in progress (right click or Escape while drawing).
    pub fn cancel_interaction(&mut self) -> Changes {
        match std::mem::replace(&mut self.interaction, Interaction::Idle) {
            Interaction::Idle | Interaction::PlacingText => Changes::NONE,
            Interaction::Drawing { id, .. } => {
                self.document.annotations.retain(|a| a.id != id);
                self.selected = None;
                Changes::SELECTION
            }
            Interaction::Moving { before, .. } | Interaction::Handle { before, .. } => {
                self.document.annotations = before.annotations;
                Changes::CONTENT
            }
            Interaction::Region { .. } => Changes::CONTENT,
            Interaction::CropDrag { original, .. } => {
                self.pending_crop = Some(original);
                Changes::CONTENT
            }
        }
    }

    /// Escape: cancels drawing or a pending crop, else deselects. Returns false when there was nothing to do,
    /// so the host can close the editor.
    pub fn escape(&mut self) -> (bool, Changes) {
        if self.is_interacting() {
            return (true, self.cancel_interaction());
        }
        if self.pending_crop.take().is_some() {
            return (true, Changes::CONTENT);
        }
        if self.selected.take().is_some() {
            return (true, Changes::SELECTION);
        }
        (false, Changes::NONE)
    }

    /// Moves the selection with the arrow keys.
    pub fn nudge_selected(&mut self, dx: f32, dy: f32) -> Changes {
        if self.is_interacting() {
            return Changes::NONE;
        }
        self.modify_selected(|a| a.move_by(dx, dy))
    }

    fn create_annotation(&mut self, p: Point) -> Option<Annotation> {
        let o = &self.options;
        let tool = self.tool;
        let thickness = o.thickness_for(tool) as f32;
        let shadow = o.shadow.then(|| o.shadow_settings());
        let kind = match tool {
            EditorTool::Rectangle => Kind::Rectangle { corner_radius: o.corner_radius as f32, border_style: o.border_style },
            EditorTool::Ellipse => Kind::Ellipse { border_style: o.border_style },
            EditorTool::Line => Kind::Line { border_style: o.border_style, curve: Curve { point: p, activated: false } },
            EditorTool::Arrow => Kind::Arrow {
                style: o.arrow_style,
                rounded_corners: o.arrow_rounded_corners,
                curve: Curve { point: p, activated: false },
            },
            EditorTool::Freehand => Kind::Freehand { points: vec![p], border_style: o.border_style, arrow_head: o.freehand_arrow },
            EditorTool::Highlight => Kind::Highlight,
            EditorTool::Blur => Kind::Blur { amount: o.blur_strength, ellipse: false },
            EditorTool::Pixelate => Kind::Pixelate { amount: o.pixelate_strength, ellipse: false },
            EditorTool::Magnify => Kind::Magnify { zoom: o.magnifier_strength, ellipse: o.magnifier_ellipse, border_style: o.magnifier_border_style },
            EditorTool::Spotlight => Kind::Spotlight {
                darken_opacity: spotlight_opacity(o.spotlight_strength),
                blur: o.spotlight_blur,
                ellipse: o.spotlight_ellipse,
            },
            EditorTool::SmartEraser => Kind::SmartEraser { fill: EraserFill::configure(&self.document.image, crate::geometry::Rect::new(p.x, p.y, p.x, p.y)) },
            EditorTool::Text => Kind::Text { text: String::new(), style: o.text_style_for(EditorTool::Text) },
            EditorTool::SpeechBalloon => Kind::SpeechBalloon {
                text: String::new(),
                style: o.text_style_for(EditorTool::SpeechBalloon),
                corner_radius: o.corner_radius as f32,
                tail: None,
                tail_placed: false,
                tail_enabled: o.speech_balloon_tail,
            },
            EditorTool::Step => Kind::Step {
                number: self.next_step_number,
                step_type: o.step_type,
                text: o.text_style_for(EditorTool::Step),
                tail: None,
                tail_enabled: o.step_tail,
            },
            // The cursor image at its own size, its top left at the pointer; nothing without an image.
            EditorTool::Cursor => {
                let image = self.cursor_image(o.cursor_type)?;
                let (w, h) = (image.width() as f32, image.height() as f32);
                let mut a = Annotation::new(tool, Kind::Image { image: crate::model::SharedImage::new(image), path: None }, p);
                a.end = Point::new(p.x + w, p.y + h);
                a.stroke_width = 0.0;
                a.stroke_color = Rgba8::TRANSPARENT;
                return Some(a);
            }
            // The other tools make no annotation from a press: Select and the region tools (Crop, Cut out, Clone) work
            // on the image, and Image and Emoji insert theirs from a picker.
            _ => return None,
        };
        let mut a = Annotation::new(tool, kind, p);
        a.stroke_color = o.border_color_for(tool);
        a.stroke_width = thickness;
        a.fill_color = o.fill_color_for(tool);
        a.shadow = shadow;
        match tool {
            EditorTool::Highlight | EditorTool::Blur | EditorTool::Pixelate | EditorTool::Spotlight => {
                a.stroke_color = Rgba8::TRANSPARENT;
                a.stroke_width = 0.0;
                a.shadow = None;
            }
            EditorTool::Magnify => a.shadow = None,
            // A transparent fill becomes black or white, whichever stands out from the border.
            EditorTool::SpeechBalloon if a.fill_color.a == 0 => {
                let c = a.stroke_color;
                let light = (0.299 * c.r as f32 + 0.587 * c.g as f32 + 0.114 * c.b as f32) / 255.0 > 0.5;
                a.fill_color = if light { Rgba8::BLACK } else { Rgba8::WHITE };
            }
            EditorTool::SmartEraser => {
                // `SampleCanvasColor`: the image's color where drawing starts, else the preview red.
                let image = &self.document.image;
                let sampled = (p.x >= 0.0 && p.y >= 0.0 && (p.x as u32) < image.width() && (p.y as u32) < image.height()).then(|| {
                    let [r, g, b, a] = image.get_pixel(p.x as u32, p.y as u32).0;
                    Rgba8 { r, g, b, a }
                });
                let color = sampled.unwrap_or(Rgba8::argb(0x80FF0000));
                a.stroke_color = color;
                a.fill_color = color;
                a.stroke_width = 0.0;
                a.shadow = None;
            }
            _ => {}
        }
        Some(a)
    }
}

/// How much a spotlight of `strength` (0 to 100) darkens the image outside it, of 255 (`DarkenOpacity`).
pub fn spotlight_opacity(strength: f32) -> u8 {
    (strength / 100.0 * 255.0).clamp(0.0, 255.0) as u8
}

fn supports_rotation(a: &Annotation) -> bool {
    matches!(
        a.kind,
        Kind::Rectangle { .. }
            | Kind::Ellipse { .. }
            | Kind::Blur { .. }
            | Kind::Pixelate { .. }
            | Kind::Highlight
            | Kind::Magnify { .. }
            | Kind::Text { .. }
            | Kind::SpeechBalloon { .. }
            | Kind::SmartEraser { .. }
            | Kind::Emoji { .. }
    ) || (matches!(a.kind, Kind::Image { .. }) && a.tool != EditorTool::Cursor)
}

fn clamp_to(p: Point, r: Rect) -> Point {
    Point::new(p.x.clamp(r.left, r.right), p.y.clamp(r.top, r.bottom))
}

/// The rectangle from `origin` to `p`, squared with Shift (keeping the drag direction).
fn shift_square(origin: Point, p: Point, shift: bool) -> Rect {
    let mut left = origin.x.min(p.x);
    let mut top = origin.y.min(p.y);
    let mut w = (p.x - origin.x).abs();
    let mut h = (p.y - origin.y).abs();
    if shift {
        w = w.max(h);
        h = w;
        if p.x < origin.x {
            left = origin.x - w;
        }
        if p.y < origin.y {
            top = origin.y - h;
        }
    }
    Rect::from_xywh(left, top, w, h)
}

/// Snaps the direction from `origin` to `p` to the nearest 45 degrees.
pub fn snap_45(origin: Point, p: Point) -> Point {
    let d = p - origin;
    let len = d.length();
    if len == 0.0 {
        return p;
    }
    let angle = d.y.atan2(d.x);
    let step = std::f32::consts::FRAC_PI_4;
    let snapped = (angle / step).round() * step;
    Point::new(origin.x + len * snapped.cos(), origin.y + len * snapped.sin())
}

/// `AddFreehandPoint`: while Shift is held the stroke stops following the pointer and draws one straight segment
/// from its last point to the pointer instead. The smoothed path uses each point as a curve control point, so the
/// segment's ends are doubled to keep it straight and its corners sharp. `in_segment` says a segment is being drawn.
fn add_freehand_point(points: &mut Vec<Point>, p: Point, straight: bool, in_segment: &mut bool) {
    let Some(&last) = points.last() else {
        points.push(p);
        return;
    };
    if straight {
        if *in_segment {
            *points.last_mut().unwrap() = p;
        } else {
            points.extend([last, p]);
            *in_segment = true;
        }
        return;
    }
    if *in_segment {
        // The segment's far end, doubled; the stroke follows the pointer again from there.
        points.push(last);
        *in_segment = false;
    }
    if last.distance(p) < 1.0 {
        return;
    }
    points.push(p);
}

/// Moves `handle` of `a` (`original` when the drag started at `origin`) to `p`. `free` is the last pointer position
/// handled without Shift, where Shift's proportional resizing starts from.
#[allow(clippy::too_many_arguments)]
fn apply_handle(a: &mut Annotation, original: &Annotation, handle: Handle, origin: Point, free: Point, p: Point, mods: Modifiers, center: Point) {
    let delta = p - origin;
    match handle {
        Handle::SegmentStart => {
            let start = if mods.shift { snap_45(original.end, p) } else { p };
            a.set_segment_ends(start, original.end);
        }
        Handle::SegmentEnd => {
            let end = if mods.shift { snap_45(original.start, p) } else { p };
            a.set_segment_ends(original.start, end);
        }
        Handle::SegmentCenter => {
            if let Some(c) = a.curve_mut() {
                c.point = p;
                c.activated = true;
            }
        }
        Handle::StepTail => {
            if let Kind::Step { tail, .. } = &mut a.kind {
                *tail = Some(p);
            }
        }
        // The tail is placed once the pointer moves (`BalloonTail` handle).
        Handle::BalloonTail => {
            if matches!(original.kind, Kind::SpeechBalloon { tail_placed: true, .. }) || p != origin {
                a.set_balloon_tail_from_world(p);
            }
        }
        Handle::Rotate => {
            let angle = (p.y - center.y).atan2(p.x - center.x).to_degrees() + 90.0;
            let mut angle = angle.rem_euclid(360.0);
            if mods.shift {
                angle = (angle / 15.0).round() * 15.0;
            }
            a.rotation = if angle > 180.0 { angle - 360.0 } else { angle };
            // A placed balloon tail stays where it is on the canvas.
            if let Kind::SpeechBalloon { tail_placed: true, .. } = original.kind {
                a.set_balloon_tail_from_world(original.balloon_world_tail());
            }
        }
        _ => {
            // Resize in the annotation's own (unrotated) frame.
            let r = original.rect();
            let to_local = |d: Point| {
                if original.rotation != 0.0 {
                    let (sin, cos) = (-original.rotation).to_radians().sin_cos();
                    Point::new(d.x * cos - d.y * sin, d.x * sin + d.y * cos)
                } else {
                    d
                }
            };
            let local = to_local(delta);
            let (hx, hy) = handle.direction();
            // An emoji stays square (`TryGetRotatedSquareResizeBounds`), and a cursor keeps its image's proportions.
            let keep = match &original.kind {
                Kind::Emoji { .. } => {
                    let size = r.width().max(r.height());
                    let c = r.center();
                    Some((Rect::new(c.x - size / 2.0, c.y - size / 2.0, c.x + size / 2.0, c.y + size / 2.0), MIN_EMOJI_SIZE))
                }
                Kind::Image { image, .. } if original.tool == EditorTool::Cursor && image.width() > 0 && image.height() > 0 => {
                    let aspect = image.width() as f32 / image.height() as f32;
                    // The rectangle at the image's proportions, as wide as it is now.
                    let (c, w) = (r.center(), r.width().max(1.0));
                    let h = w / aspect;
                    Some((Rect::new(c.x - w / 2.0, c.y - h / 2.0, c.x + w / 2.0, c.y + h / 2.0), MIN_CURSOR_SIZE))
                }
                _ => None,
            };
            if let Some((r, min)) = keep {
                if let Some(resized) = proportional_resize(r, original.rotation, (hx, hy), local, min, None, Lead::Larger) {
                    a.start = resized.top_left();
                    a.end = resized.bottom_right();
                }
                return;
            }
            let balloon = matches!(original.kind, Kind::SpeechBalloon { .. });
            let min = if balloon { crate::balloon::MIN_BODY_SIZE } else { 1.0 };
            let new_rect = if mods.shift && hx != 0 && hy != 0 {
                // `TryGetProportionalResizeRect`: Shift on a corner keeps the proportions the shape had when Shift
                // resizing started, the opposite corner staying in place; an image keeps its bitmap's proportions.
                let base = free_resize(r, original.rotation, (hx, hy), to_local(free - origin), min);
                let aspect = match &original.kind {
                    Kind::Image { image, .. } if image.width() > 0 && image.height() > 0 => Some((image.width() as f32, image.height() as f32)),
                    _ => None,
                };
                proportional_resize(base, original.rotation, (hx, hy), to_local(p - free), min, aspect, Lead::Smaller).unwrap_or(base)
            } else {
                free_resize(r, original.rotation, (hx, hy), local, min)
            };
            a.start = new_rect.top_left();
            a.end = new_rect.bottom_right();
            if balloon {
                a.kind = original.kind.clone();
                a.resize_balloon_tail(r);
            }
        }
    }
}

/// The smallest side an emoji is resized to (`ResizeEmojiAnnotation` `minSize`).
const MIN_EMOJI_SIZE: f32 = 16.0;

/// The smallest side a cursor is resized to.
const MIN_CURSOR_SIZE: f32 = 8.0;

/// `r` resized freely by the handle in direction (`hx`, `hy`) moved by `local` in the annotation's unrotated frame,
/// each side at least `min`, with the opposite corner or edge staying in place on screen.
fn free_resize(r: Rect, rotation: f32, (hx, hy): (i32, i32), local: Point, min: f32) -> Rect {
    let (mut left, mut top, mut right, mut bottom) = (r.left, r.top, r.right, r.bottom);
    if hx > 0 {
        right = (right + local.x).max(left + min);
    } else if hx < 0 {
        left = (left + local.x).min(right - min);
    }
    if hy > 0 {
        bottom = (bottom + local.y).max(top + min);
    } else if hy < 0 {
        top = (top + local.y).min(bottom - min);
    }
    let new_rect = Rect::new(left, top, right, bottom);
    if rotation == 0.0 {
        return new_rect;
    }
    // Keep the opposite edge fixed on screen: shift by how far the rotated center moved.
    let new_c = new_rect.center();
    let moved = new_c.rotate_around(r.center(), rotation) - new_c;
    new_rect.offset(moved.x, moved.y)
}

/// Which axis a proportional corner resize follows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lead {
    /// The larger move, so the shape reaches the pointer (emoji and cursor, `TryGetRotatedSquareResizeBounds`).
    Larger,
    /// The smaller move, so the shape stays within the pointer (Shift, `TryGetProportionalResizeRect`).
    Smaller,
}

/// `r` resized at the proportions `aspect` (width, height; `r`'s own when `None`) by the handle in direction
/// (`hx`, `hy`) moved by `local` in the annotation's unrotated frame, with the opposite corner or edge staying in
/// place on screen (`TryGetRotatedSquareResizeBounds`, for any proportions). A corner follows the move `lead` picks;
/// a side handle keeps the rectangle centered on the other axis. The shorter side stays at least `min`.
fn proportional_resize(r: Rect, rotation: f32, (hx, hy): (i32, i32), local: Point, min: f32, aspect: Option<(f32, f32)>, lead: Lead) -> Option<Rect> {
    let (w, h) = (r.width(), r.height());
    let (aw, ah) = aspect.unwrap_or((w, h));
    if (hx == 0 && hy == 0) || w <= 0.0 || h <= 0.0 || aw <= 0.0 || ah <= 0.0 {
        return None;
    }
    let center = r.center();
    let (hx, hy) = (hx.signum() as f32, hy.signum() as f32);
    // The grabbed handle followed the pointer: where it is now, and the anchor across from it.
    let (anchor_x, anchor_y) = (center.x - hx * w / 2.0, center.y - hy * h / 2.0);
    let (dragged_x, dragged_y) = (center.x + hx * w / 2.0 + local.x, center.y + hy * h / 2.0 + local.y);
    // The new size from the axis that leads, relative to the proportions.
    let from_x = (dragged_x - anchor_x) * hx;
    let from_y = (dragged_y - anchor_y) * hy;
    let by_width = match (hx != 0.0, hy != 0.0) {
        (true, true) if lead == Lead::Larger => from_x * ah >= from_y * aw,
        (true, true) => from_x * ah <= from_y * aw,
        (by_x, _) => by_x,
    };
    let (mut nw, mut nh) = if by_width { (from_x, from_x * ah / aw) } else { (from_y * aw / ah, from_y) };
    if nw.min(nh) < min {
        (nw, nh) = if aw <= ah { (min, min * ah / aw) } else { (min * aw / ah, min) };
    }
    let new_center = Point::new(
        if hx != 0.0 { anchor_x + hx * nw / 2.0 } else { center.x },
        if hy != 0.0 { anchor_y + hy * nh / 2.0 } else { center.y },
    );
    // The local center back on the canvas: the rectangle rotates around its own center.
    let world = new_center.rotate_around(center, rotation);
    Some(Rect::new(world.x - nw / 2.0, world.y - nh / 2.0, world.x + nw / 2.0, world.y + nh / 2.0))
}

impl Editor {
    /// The text annotation being edited.
    pub fn editing_text(&self) -> Option<Uuid> {
        self.text_edit.as_ref().map(|(id, _)| *id)
    }

    /// The text annotation whose text box is open and that did not exist before the edit (a new text).
    pub fn creating_text(&self) -> Option<Uuid> {
        let (id, before) = self.text_edit.as_ref()?;
        (!before.annotations.iter().any(|a| a.id == *id)).then_some(*id)
    }

    /// Starts editing an existing text annotation or speech balloon (double click).
    pub fn begin_text_edit(&mut self, id: Uuid) -> Changes {
        if !matches!(self.document.find(id).map(|a| &a.kind), Some(Kind::Text { .. } | Kind::SpeechBalloon { .. })) {
            return Changes::NONE;
        }
        self.cancel_interaction();
        let before = self.snapshot();
        self.start_text_edit(id, before);
        Changes::SELECTION
    }

    /// Opens the text box. A speech balloon too small for one (a click or a short drag) first fits its text, so it
    /// is ready to grow as it is typed ([`Self::set_editing_text`]).
    fn start_text_edit(&mut self, id: Uuid, before: Snapshot) {
        let small = |a: &Annotation| matches!(a.kind, Kind::SpeechBalloon { .. }) && (a.rect().width() < 50.0 || a.rect().height() < 30.0);
        if self.document.find(id).is_some_and(small) {
            self.fit_balloon(id);
        }
        self.selected = Some(id);
        self.text_edit = Some((id, before));
    }

    /// The body size that fits a speech balloon's text (`MeasureTextFitSize`).
    fn balloon_fit_size(&self, a: &Annotation) -> Option<(f32, f32)> {
        let Kind::SpeechBalloon { text, style, .. } = &a.kind else { return None };
        let (measured, has_width) = crate::balloon::text_to_measure(text);
        let (w, h) = self.measure.measure_styled(&measured, style);
        Some(crate::balloon::text_fit_size(if has_width { w } else { 0.0 }, h, a.stroke_width))
    }

    #[cfg(test)]
    fn font_fit_for_test(&self, text: &str, id: Uuid) -> (f32, f32) {
        let mut a = self.document.find(id).unwrap().clone();
        if let Kind::SpeechBalloon { text: t, .. } = &mut a.kind {
            *t = text.to_string();
        }
        self.balloon_fit_size(&a).unwrap()
    }

    /// Sizes a speech balloon's body to its text.
    fn fit_balloon(&mut self, id: Uuid) {
        let Some(size) = self.document.find(id).and_then(|a| self.balloon_fit_size(a)) else { return };
        if let Some(a) = self.document.find_mut(id) {
            a.fit_balloon_to_text(size);
        }
    }

    /// Commits the edited text. `natural_size` is the text box size for the text (`MeasureNaturalSize`). Empty
    /// text removes a text annotation; a speech balloon stays without text. Returns the changes.
    pub fn finish_text_edit(&mut self, text: &str, natural_size: impl Fn(&Annotation) -> (f32, f32)) -> Changes {
        let Some((id, before)) = self.text_edit.take() else { return Changes::NONE };
        if let Some(a) = self.document.find_mut(id)
            && let Kind::SpeechBalloon { text: t, .. } = &mut a.kind
        {
            *t = text.to_string();
            if before.annotations.iter().find(|b| b.id == id) != Some(&*a) {
                self.push_undo(before);
            }
            self.selected = Some(id);
            return Changes::SELECTION;
        }
        if text.trim().is_empty() {
            self.document.annotations.retain(|a| a.id != id);
            self.selected = None;
            // An edit that removed existing text is undoable; a new empty box leaves no trace.
            if before.annotations.iter().any(|a| a.id == id) {
                self.push_undo(before);
            }
            return Changes::SELECTION;
        }
        let Some(a) = self.document.find_mut(id) else { return Changes::NONE };
        if let Kind::Text { text: t, .. } = &mut a.kind {
            *t = text.to_string();
        }
        let (w, h) = natural_size(a);
        if w > 0.0 && h > 0.0 {
            let start = Point::new(a.start.x.min(a.end.x), a.start.y.min(a.end.y));
            a.start = start;
            a.end = Point::new(start.x + w, start.y + h);
        }
        let changed = before.annotations.iter().find(|b| b.id == id) != Some(&*a);
        if changed {
            self.push_undo(before);
        }
        self.selected = Some(id);
        Changes::SELECTION
    }

    /// Sizes the text being typed to `(width, height)`, its text's natural size, so it is drawn as it will be when
    /// committed ([`Self::finish_text_edit`] sizes every text so). A speech balloon keeps its size.
    pub fn size_editing_text(&mut self, (width, height): (f32, f32)) -> Changes {
        let Some(id) = self.editing_text() else { return Changes::NONE };
        let Some(a) = self.document.find_mut(id).filter(|a| matches!(a.kind, Kind::Text { .. })) else { return Changes::NONE };
        let start = Point::new(a.start.x.min(a.end.x), a.start.y.min(a.end.y));
        let end = Point::new(start.x + width, start.y + height);
        if a.start == start && a.end == end {
            return Changes::NONE;
        }
        a.start = start;
        a.end = end;
        Changes::CONTENT
    }

    /// Updates the text while it is typed, so the annotation previews it.
    pub fn set_editing_text(&mut self, text: &str) -> Changes {
        let Some((id, _)) = &self.text_edit else { return Changes::NONE };
        let id = *id;
        let Some(a) = self.document.find_mut(id) else { return Changes::NONE };
        match &mut a.kind {
            Kind::Text { text: t, .. } => {
                *t = text.to_string();
                Changes::CONTENT
            }
            // A balloon fits its text as it is typed, as a text does; resized afterwards, it keeps that size until
            // its text is typed again.
            Kind::SpeechBalloon { text: t, .. } => {
                if t == text {
                    return Changes::NONE;
                }
                *t = text.to_string();
                self.fit_balloon(id);
                Changes::CONTENT
            }
            _ => Changes::NONE,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_commands_wait_for_a_drag_to_end() {
        let mut e = Editor::new(RgbaImage::new(200, 100), EditorOptions::default());
        e.set_tool(EditorTool::Rectangle);
        e.press(Point::new(10.0, 10.0), Modifiers::default());
        e.drag(Point::new(60.0, 60.0), Modifiers::default());
        assert!(!e.delete_selected().any() && !e.clear_annotations().any() && !e.duplicate_selected().any());
        assert!(!e.reorder_selected(true, true).any() && !e.nudge_selected(1.0, 0.0).any());
        e.release(Point::new(60.0, 60.0), Modifiers::default());
        assert_eq!(e.document.annotations.len(), 1);
        e.undo();
        assert!(e.document.annotations.is_empty() && !e.can_undo());
    }

    #[test]
    fn emoji_resizes_as_a_square() {
        let r = Rect::new(0.0, 0.0, 100.0, 100.0);
        // Bottom right corner: the larger move wins, the top left stays.
        let s = proportional_resize(r, 0.0, (1, 1), Point::new(50.0, 10.0), MIN_EMOJI_SIZE, None, Lead::Larger).unwrap();
        assert_eq!(s, Rect::new(0.0, 0.0, 150.0, 150.0));
        // Left edge: grows to the left and stays centered vertically.
        let s = proportional_resize(r, 0.0, (-1, 0), Point::new(-20.0, 30.0), MIN_EMOJI_SIZE, None, Lead::Larger).unwrap();
        assert_eq!(s, Rect::new(-20.0, -10.0, 100.0, 110.0));
        // Top edge dragged past the bottom stops at the smallest size.
        let s = proportional_resize(r, 0.0, (0, -1), Point::new(0.0, 500.0), MIN_EMOJI_SIZE, None, Lead::Larger).unwrap();
        assert_eq!((s.width(), s.height()), (MIN_EMOJI_SIZE, MIN_EMOJI_SIZE));
        assert_eq!(s.bottom, 100.0);
        assert!(proportional_resize(r, 0.0, (0, 0), Point::new(5.0, 5.0), MIN_EMOJI_SIZE, None, Lead::Larger).is_none());
    }

    #[test]
    fn a_wide_rectangle_keeps_its_proportions() {
        let r = Rect::new(0.0, 0.0, 40.0, 20.0);
        // Bottom right corner: the larger move wins (x doubles), the top left stays.
        let s = proportional_resize(r, 0.0, (1, 1), Point::new(40.0, 5.0), MIN_CURSOR_SIZE, None, Lead::Larger).unwrap();
        assert_eq!(s, Rect::new(0.0, 0.0, 80.0, 40.0));
        // Bottom edge: the height sets the size, centered horizontally.
        let s = proportional_resize(r, 0.0, (0, 1), Point::new(0.0, 20.0), MIN_CURSOR_SIZE, None, Lead::Larger).unwrap();
        assert_eq!(s, Rect::new(-20.0, 0.0, 60.0, 40.0));
        // Dragged past the anchor: the shorter side stops at the smallest size.
        let s = proportional_resize(r, 0.0, (1, 1), Point::new(-500.0, -500.0), MIN_CURSOR_SIZE, None, Lead::Larger).unwrap();
        assert_eq!((s.width(), s.height()), (16.0, 8.0));
    }

    #[test]
    fn a_cursor_resizes_at_its_image_proportions() {
        let mut e = editor();
        e.insert_image(RgbaImage::new(20, 40), Point::new(10.0, 10.0), EditorTool::Cursor, None);
        let original = e.document.annotations.last().unwrap().clone();
        assert_eq!(original.tool, EditorTool::Cursor);
        // The bottom right handle dragged 20px right: the height follows at 1:2.
        let mut a = original.clone();
        let c = original.rect().center();
        apply_handle(&mut a, &original, Handle::BottomRight, Point::new(30.0, 50.0), Point::new(30.0, 50.0), Point::new(50.0, 50.0), Modifiers::default(), c);
        assert_eq!(a.rect(), Rect::new(10.0, 10.0, 50.0, 90.0));
    }

    #[test]
    fn rotated_emoji_keeps_its_anchor_corner() {
        let r = Rect::new(0.0, 0.0, 100.0, 100.0);
        // The top left corner on screen, rotated 90 degrees around the center.
        let anchor = r.top_left().rotate_around(r.center(), 90.0);
        let s = proportional_resize(r, 90.0, (1, 1), Point::new(40.0, 40.0), MIN_EMOJI_SIZE, None, Lead::Larger).unwrap();
        assert!((s.width() - 140.0).abs() < 1e-3 && (s.height() - 140.0).abs() < 1e-3);
        let moved = s.top_left().rotate_around(s.center(), 90.0);
        assert!((moved.x - anchor.x).abs() < 1e-3 && (moved.y - anchor.y).abs() < 1e-3, "{moved:?} vs {anchor:?}");
    }

    fn editor() -> Editor {
        Editor::new(RgbaImage::new(200, 100), EditorOptions::default())
    }

    const SHIFT: Modifiers = Modifiers { shift: true, control: false, alt: false };

    fn freehand_points(e: &Editor) -> Vec<(f32, f32)> {
        match &e.document.annotations.last().unwrap().kind {
            Kind::Freehand { points, .. } => points.iter().map(|p| (p.x, p.y)).collect(),
            k => panic!("{k:?}"),
        }
    }

    #[test]
    fn freehand_shift_draws_a_sharp_straight_segment() {
        let mut e = editor();
        e.set_tool(EditorTool::Freehand);
        e.press(Point::new(10.0, 10.0), Modifiers::default());
        e.drag(Point::new(20.0, 10.0), Modifiers::default());
        // Shift: the last sampled point stays and is doubled, and the segment's end follows the pointer.
        e.drag(Point::new(40.0, 30.0), SHIFT);
        assert_eq!(freehand_points(&e), [(10.0, 10.0), (20.0, 10.0), (20.0, 10.0), (40.0, 30.0)]);
        e.drag(Point::new(60.0, 50.0), SHIFT);
        assert_eq!(freehand_points(&e), [(10.0, 10.0), (20.0, 10.0), (20.0, 10.0), (60.0, 50.0)]);
        // Shift released: the segment's far end is doubled too, and the stroke follows the pointer again.
        e.drag(Point::new(70.0, 50.0), Modifiers::default());
        assert_eq!(freehand_points(&e), [(10.0, 10.0), (20.0, 10.0), (20.0, 10.0), (60.0, 50.0), (60.0, 50.0), (70.0, 50.0)]);
        // A second segment starts from the stroke's last point.
        e.drag(Point::new(90.0, 20.0), SHIFT);
        e.release(Point::new(90.0, 20.0), SHIFT);
        assert_eq!(
            freehand_points(&e),
            [(10.0, 10.0), (20.0, 10.0), (20.0, 10.0), (60.0, 50.0), (60.0, 50.0), (70.0, 50.0), (70.0, 50.0), (90.0, 20.0)]
        );
        assert_eq!(e.document.annotations.len(), 1);
    }

    #[test]
    fn freehand_shift_from_the_first_point_draws_a_line() {
        let mut e = editor();
        e.set_tool(EditorTool::Freehand);
        e.press(Point::new(10.0, 10.0), SHIFT);
        e.drag(Point::new(50.0, 30.0), SHIFT);
        e.drag(Point::new(80.0, 40.0), SHIFT);
        e.release(Point::new(80.0, 40.0), SHIFT);
        assert_eq!(freehand_points(&e), [(10.0, 10.0), (10.0, 10.0), (80.0, 40.0)]);
    }

    /// The annotation's rect after its `handle` is dragged from `from` through `path` (pointer, Shift held).
    fn drag_handle(e: &mut Editor, handle: Handle, from: Point, path: &[(Point, bool)]) -> Rect {
        e.press_handle(handle, from);
        for &(p, shift) in path {
            e.drag(p, Modifiers { shift, ..Default::default() });
        }
        let (p, _) = *path.last().unwrap();
        e.release(p, Modifiers::default());
        e.selected().unwrap().rect()
    }

    fn rectangle(e: &mut Editor, r: Rect) {
        e.set_tool(EditorTool::Rectangle);
        draw(e, r.top_left(), r.bottom_right());
        e.set_tool(EditorTool::Select);
        e.selected = Some(e.document.annotations.last().unwrap().id);
    }

    #[test]
    fn shift_on_a_corner_keeps_the_proportions_with_the_opposite_corner_fixed() {
        // 2:1. The bottom right corner dragged to (200, 200): the shape stays within the pointer (C# takes the
        // smaller ratio), so it is 200 x 100 from the top left.
        let mut e = editor();
        rectangle(&mut e, Rect::new(0.0, 0.0, 100.0, 50.0));
        let r = drag_handle(&mut e, Handle::BottomRight, Point::new(100.0, 50.0), &[(Point::new(200.0, 200.0), true)]);
        assert_eq!(r, Rect::new(0.0, 0.0, 200.0, 100.0));

        // The top left corner: the bottom right stays.
        let mut e = editor();
        rectangle(&mut e, Rect::new(0.0, 0.0, 100.0, 50.0));
        let r = drag_handle(&mut e, Handle::TopLeft, Point::new(0.0, 0.0), &[(Point::new(50.0, -100.0), true)]);
        assert_eq!(r, Rect::new(50.0, 25.0, 100.0, 50.0));

        // A side handle resizes freely with Shift.
        let mut e = editor();
        rectangle(&mut e, Rect::new(0.0, 0.0, 100.0, 50.0));
        let r = drag_handle(&mut e, Handle::RightCenter, Point::new(100.0, 25.0), &[(Point::new(150.0, 90.0), true)]);
        assert_eq!(r, Rect::new(0.0, 0.0, 150.0, 50.0));

        // Without Shift a corner resizes freely.
        let mut e = editor();
        rectangle(&mut e, Rect::new(0.0, 0.0, 100.0, 50.0));
        let r = drag_handle(&mut e, Handle::BottomRight, Point::new(100.0, 50.0), &[(Point::new(130.0, 120.0), false)]);
        assert_eq!(r, Rect::new(0.0, 0.0, 130.0, 120.0));
    }

    #[test]
    fn shift_pressed_during_a_drag_keeps_the_proportions_from_then() {
        let mut e = editor();
        rectangle(&mut e, Rect::new(0.0, 0.0, 100.0, 50.0));
        // Freely to 150 x 50 (3:1), then Shift: 300 x 100, not the 2:1 the shape had when the drag started.
        let r = drag_handle(
            &mut e,
            Handle::BottomRight,
            Point::new(100.0, 50.0),
            &[(Point::new(150.0, 50.0), false), (Point::new(300.0, 120.0), true)],
        );
        assert_eq!(r, Rect::new(0.0, 0.0, 300.0, 100.0));
    }

    #[test]
    fn shift_resizes_an_image_at_its_bitmap_proportions() {
        let mut e = editor();
        e.insert_image(RgbaImage::new(40, 20), Point::new(0.0, 0.0), EditorTool::Image, None);
        let id = e.document.annotations.last().unwrap().id;
        // Stretched to a square without Shift, then Shift brings back the image's 2:1.
        let r = drag_handle(&mut e, Handle::BottomRight, Point::new(40.0, 20.0), &[(Point::new(100.0, 100.0), false)]);
        assert_eq!(r, Rect::new(0.0, 0.0, 100.0, 100.0));
        e.selected = Some(id);
        let r = drag_handle(&mut e, Handle::BottomRight, Point::new(100.0, 100.0), &[(Point::new(101.0, 100.0), true)]);
        assert_eq!(r, Rect::new(0.0, 0.0, 101.0, 50.5));
    }

    #[test]
    fn shift_keeps_a_rotated_shape_s_proportions_and_anchor() {
        let mut e = editor();
        rectangle(&mut e, Rect::new(0.0, 0.0, 100.0, 50.0));
        let id = e.selected.unwrap();
        e.document.find_mut(id).unwrap().rotation = 90.0;
        let original = e.document.find(id).unwrap().clone();
        let anchor = original.rect().top_left().rotate_around(original.rect().center(), 90.0);
        // Rotated 90 degrees, the bottom right handle's local +x is screen +y.
        let handle = original.rect().bottom_right().rotate_around(original.rect().center(), 90.0);
        let r = drag_handle(&mut e, Handle::BottomRight, handle, &[(Point::new(handle.x - 50.0, handle.y + 100.0), true)]);
        assert!((r.width() - 200.0).abs() < 1e-3 && (r.height() - 100.0).abs() < 1e-3, "{r:?}");
        let moved = r.top_left().rotate_around(r.center(), 90.0);
        assert!((moved.x - anchor.x).abs() < 1e-3 && (moved.y - anchor.y).abs() < 1e-3, "{moved:?} vs {anchor:?}");
    }

    #[test]
    fn new_magnify_shapes_take_the_magnifier_border_style() {
        let options = EditorOptions {
            border_style: crate::model::BorderStyle::Dot,
            magnifier_border_style: crate::model::BorderStyle::Dash,
            ..Default::default()
        };
        let mut e = Editor::new(RgbaImage::new(200, 100), options);
        e.set_tool(EditorTool::Magnify);
        draw(&mut e, Point::new(10.0, 10.0), Point::new(60.0, 60.0));
        assert!(matches!(e.document.annotations.last().unwrap().kind, Kind::Magnify { border_style: crate::model::BorderStyle::Dash, .. }));
        e.set_tool(EditorTool::Rectangle);
        draw(&mut e, Point::new(100.0, 10.0), Point::new(150.0, 60.0));
        assert!(matches!(e.document.annotations.last().unwrap().kind, Kind::Rectangle { border_style: crate::model::BorderStyle::Dot, .. }));
    }

    fn draw(e: &mut Editor, from: Point, to: Point) {
        e.press(from, Modifiers::default());
        e.drag(to, Modifiers::default());
        e.release(to, Modifiers::default());
    }

    #[test]
    fn spotlight_tool_moves_only_spotlights() {
        let mut e = editor();
        e.set_tool(EditorTool::Rectangle);
        draw(&mut e, Point::new(10.0, 10.0), Point::new(50.0, 40.0));
        let rect = e.document.annotations[0].id;
        e.set_tool(EditorTool::Spotlight);
        // Pressing on the rectangle draws a new spotlight instead of moving the rectangle.
        draw(&mut e, Point::new(30.0, 20.0), Point::new(80.0, 60.0));
        let r = e.document.find(rect).unwrap();
        assert_eq!((r.start, r.end), (Point::new(10.0, 10.0), Point::new(50.0, 40.0)));
        assert_eq!(e.document.annotations.len(), 2);
        let spot = e.document.annotations[1].id;
        // Pressing on the spotlight moves it.
        draw(&mut e, Point::new(70.0, 50.0), Point::new(75.0, 55.0));
        assert_eq!(e.document.annotations.len(), 2);
        assert_eq!(e.document.find(spot).unwrap().start, Point::new(35.0, 25.0));
    }

    #[test]
    fn active_tool_hit_test_finds_only_that_tools_shapes() {
        let mut e = editor();
        e.set_tool(EditorTool::Ellipse);
        draw(&mut e, Point::new(10.0, 10.0), Point::new(50.0, 40.0));
        let ellipse = e.document.annotations[0].id;
        e.set_tool(EditorTool::Rectangle);
        draw(&mut e, Point::new(100.0, 10.0), Point::new(150.0, 40.0));
        let rect = e.document.annotations[1].id;
        let on_ellipse = Point::new(10.0, 25.0);
        let on_rect = Point::new(100.0, 25.0);
        assert_eq!(e.hit_test_active_tool(on_ellipse), None);
        assert_eq!(e.hit_test_active_tool(on_rect), Some(rect));
        e.set_tool(EditorTool::Ellipse);
        assert_eq!(e.hit_test_active_tool(on_ellipse), Some(ellipse));
        assert_eq!(e.hit_test_active_tool(on_rect), None);
        e.set_tool(EditorTool::Select);
        assert_eq!(e.hit_test_active_tool(on_ellipse), Some(ellipse));
        assert_eq!(e.hit_test_active_tool(on_rect), Some(rect));
        e.set_tool(EditorTool::Crop);
        assert_eq!(e.hit_test_active_tool(on_rect), None);
    }

    #[test]
    fn edit_count_changes_with_every_edit_undo_and_redo() {
        let mut e = editor();
        assert_eq!(e.edit_count(), 0);
        e.set_tool(EditorTool::Rectangle);
        draw(&mut e, Point::new(10.0, 10.0), Point::new(50.0, 40.0));
        let after_draw = e.edit_count();
        assert!(after_draw > 0);
        // Selecting is not an edit.
        e.select(None);
        assert_eq!(e.edit_count(), after_draw);
        e.undo();
        assert_ne!(e.edit_count(), after_draw);
        let after_undo = e.edit_count();
        e.redo();
        assert_ne!(e.edit_count(), after_undo);
    }
    #[test]
    fn pending_crop_handles_resize_and_move_it() {
        let mut e = editor();
        e.options.quick_crop = false;
        e.set_tool(EditorTool::Crop);
        draw(&mut e, Point::new(20.0, 20.0), Point::new(120.0, 80.0));
        assert_eq!(e.pending_crop, Some(Rect::new(20.0, 20.0, 120.0, 80.0)));
        assert_eq!(e.crop_handles().len(), 8);
        // The right handle widens it, clamped to the image.
        e.press_crop_handle(CropHandle::Right, Point::new(120.0, 50.0));
        e.drag(Point::new(500.0, 50.0), Modifiers::default());
        e.release(Point::new(500.0, 50.0), Modifiers::default());
        assert_eq!(e.pending_crop, Some(Rect::new(20.0, 20.0, 200.0, 80.0)));
        // Dragging inside moves it.
        assert_eq!(e.press(Point::new(50.0, 50.0), Modifiers::default()), PressResult::Cropping);
        e.drag(Point::new(40.0, 40.0), Modifiers::default());
        assert_eq!(e.pending_crop, Some(Rect::new(10.0, 10.0, 190.0, 70.0)));
        // Escape during a drag puts it back.
        e.escape();
        assert_eq!(e.pending_crop, Some(Rect::new(20.0, 20.0, 200.0, 80.0)));
        e.confirm_crop();
        assert_eq!((e.document.width(), e.document.height()), (180, 60));
    }

    #[test]
    fn confirming_a_crop_lets_go_of_its_handle() {
        let mut e = editor();
        e.options.quick_crop = false;
        e.set_tool(EditorTool::Crop);
        draw(&mut e, Point::new(20.0, 20.0), Point::new(120.0, 80.0));
        e.press_crop_handle(CropHandle::Right, Point::new(120.0, 50.0));
        e.drag(Point::new(140.0, 50.0), Modifiers::default());
        e.confirm_crop();
        assert_eq!((e.document.width(), e.document.height()), (120, 60));
        // The button is still down: moving on starts no new crop.
        e.drag(Point::new(60.0, 30.0), Modifiers::default());
        assert_eq!(e.pending_crop, None);
        assert!(!e.is_interacting());
    }

    #[test]
    fn a_smart_eraser_moved_while_drawn_takes_the_colors_where_it_is() {
        // Each row has its own color.
        let image = RgbaImage::from_fn(100, 100, |_, y| image::Rgba([y as u8, 0, 0, 255]));
        let mut e = Editor::new(image, EditorOptions::default());
        e.set_tool(EditorTool::SmartEraser);
        e.press(Point::new(10.0, 10.0), Modifiers::default());
        e.drag(Point::new(30.0, 20.0), Modifiers::default());
        e.drag(Point::new(30.0, 60.0), Modifiers { control: true, ..Default::default() });
        e.release(Point::new(30.0, 60.0), Modifiers::default());
        let Kind::SmartEraser { fill: EraserFill::StretchHorizontally(rows) } = &e.document.annotations[0].kind else { panic!("no row fill") };
        assert_eq!((rows[0].r, rows.len()), (50, 10));
    }
    #[test]
    fn speech_balloon_starts_on_a_click_then_is_edited_and_undoes_as_one_step() {
        let mut e = editor();
        e.set_tool(EditorTool::SpeechBalloon);
        e.options.speech_balloon_fill_color = Rgba8::TRANSPARENT;
        draw(&mut e, Point::new(10.0, 10.0), Point::new(10.0, 10.0));
        let id = e.editing_text().expect("the new balloon is edited");
        let (w, h) = e.font_fit_for_test("", id);
        let a = e.document.find(id).unwrap();
        // Fitted to one empty line, the tail under the body.
        assert_eq!(a.rect(), Rect::new(10.0, 10.0, 10.0 + w, 10.0 + h));
        assert_eq!(a.balloon_tail(), Some(Point::new(10.0 + w / 2.0, 10.0 + h + crate::balloon::DEFAULT_TAIL_OFFSET)));
        // A transparent fill becomes white against a dark (here transparent) border.
        assert_eq!(a.fill_color, Rgba8::WHITE);
        e.set_editing_text("Hi");
        e.finish_text_edit("Hi", |_| (0.0, 0.0));
        assert!(matches!(&e.document.find(id).unwrap().kind, Kind::SpeechBalloon { text, .. } if text == "Hi"));
        e.undo();
        assert!(e.document.annotations.is_empty());
    }

    #[test]
    fn a_text_being_created_has_no_handles_until_committed() {
        let mut e = editor();
        e.set_tool(EditorTool::Text);
        draw(&mut e, Point::new(10.0, 10.0), Point::new(10.0, 10.0));
        let id = e.creating_text().expect("a new text is being created");
        assert!(e.handles().is_empty());
        e.set_editing_text("Hi\nthere");
        e.finish_text_edit("Hi\nthere", |_| (60.0, 50.0));
        assert!(e.creating_text().is_none());
        assert!(matches!(&e.document.find(id).unwrap().kind, Kind::Text { text, .. } if text == "Hi\nthere"));
        assert!(!e.handles().is_empty());
        // Editing it again is not creating.
        e.begin_text_edit(id);
        assert_eq!(e.editing_text(), Some(id));
        assert!(e.creating_text().is_none());
        assert!(!e.handles().is_empty());
    }
    #[test]
    fn a_text_grows_with_its_text_while_typed() {
        let mut e = editor();
        e.set_tool(EditorTool::Text);
        // It starts where the button is released, not where it was pressed.
        draw(&mut e, Point::new(50.0, 40.0), Point::new(80.0, 90.0));
        let id = e.creating_text().unwrap();
        e.set_editing_text("Hi");
        assert!(e.size_editing_text((60.0, 50.0)).content);
        assert_eq!(e.document.find(id).unwrap().rect(), Rect::new(80.0, 90.0, 140.0, 140.0));
        assert!(!e.size_editing_text((60.0, 50.0)).any());
        // An existing text being edited grows too, as its commit sizes it.
        e.finish_text_edit("Hi", |_| (60.0, 50.0));
        e.begin_text_edit(id);
        assert!(e.size_editing_text((90.0, 50.0)).content);
        assert_eq!(e.document.find(id).unwrap().rect(), Rect::new(80.0, 90.0, 170.0, 140.0));
        // Not when nothing is edited.
        e.finish_text_edit("Hi there", |_| (90.0, 50.0));
        assert!(!e.size_editing_text((10.0, 10.0)).any());
    }

    #[test]
    fn a_speech_balloon_fits_its_text_while_typed_and_keeps_a_later_resize() {
        let mut e = editor();
        e.set_tool(EditorTool::SpeechBalloon);
        // A drag draws nothing: the balloon starts where the button is released, as a text does, fitting one empty
        // line.
        e.press(Point::new(310.0, 210.0), Modifiers::default());
        e.drag(Point::new(200.0, 150.0), Modifiers::default());
        assert!(e.document.annotations.is_empty());
        e.release(Point::new(10.0, 10.0), Modifiers::default());
        let id = e.editing_text().unwrap();
        let (w, h) = e.font_fit_for_test("", id);
        assert_eq!(e.document.find(id).unwrap().rect(), Rect::new(10.0, 10.0, 10.0 + w, 10.0 + h));
        assert!(e.set_editing_text("abcd").content);
        let (w, h) = e.font_fit_for_test("abcd", id);
        assert_eq!(e.document.find(id).unwrap().rect(), Rect::new(10.0, 10.0, 10.0 + w, 10.0 + h));
        e.finish_text_edit("abcd", |_| (0.0, 0.0));
        // Resized by the user, it keeps that size, also while its text box is open and nothing is typed.
        e.document.find_mut(id).unwrap().end = Point::new(200.0, 150.0);
        e.begin_text_edit(id);
        assert!(!e.set_editing_text("abcd").any());
        assert_eq!(e.document.find(id).unwrap().rect(), Rect::new(10.0, 10.0, 200.0, 150.0));
        // Typing fits it to the text again.
        e.set_editing_text("abcd efgh");
        let (w, h) = e.font_fit_for_test("abcd efgh", id);
        assert_eq!(e.document.find(id).unwrap().rect(), Rect::new(10.0, 10.0, 10.0 + w, 10.0 + h));
        // An empty balloon stays.
        e.finish_text_edit("", |_| (0.0, 0.0));
        assert_eq!(e.document.annotations.len(), 1);
    }

    #[test]
    fn balloon_tail_handle_places_the_tail() {
        let mut e = editor();
        e.set_tool(EditorTool::SpeechBalloon);
        draw(&mut e, Point::new(10.0, 10.0), Point::new(10.0, 10.0));
        e.finish_text_edit("", |_| (0.0, 0.0));
        let tail = e.handles().into_iter().find(|(h, _)| *h == Handle::BalloonTail).unwrap().1;
        let body = e.selected().unwrap().rect();
        assert_eq!(tail, Point::new(body.center().x, body.bottom + crate::balloon::DEFAULT_TAIL_OFFSET));
        e.press_handle(Handle::BalloonTail, tail);
        e.drag(Point::new(150.0, 90.0), Modifiers::default());
        e.release(Point::new(150.0, 90.0), Modifiers::default());
        // Moving the body leaves a placed tail where it is.
        e.nudge_selected(5.0, 0.0);
        assert_eq!(e.selected().unwrap().balloon_tail(), Some(Point::new(150.0, 90.0)));
    }

    #[test]
    fn draw_undo_redo() {
        let mut e = editor();
        draw(&mut e, Point::new(10.0, 10.0), Point::new(60.0, 50.0));
        assert_eq!(e.document.annotations.len(), 1);
        assert_eq!(e.document.annotations[0].rect(), Rect::new(10.0, 10.0, 60.0, 50.0));
        assert!(e.selected().is_some());

        e.undo();
        assert!(e.document.annotations.is_empty());
        e.redo();
        assert_eq!(e.document.annotations.len(), 1);
    }

    #[test]
    fn coalesced_changes_undo_as_one_step_until_something_else_changes() {
        let mut e = editor();
        draw(&mut e, Point::new(10.0, 10.0), Point::new(60.0, 50.0));
        let original = e.document.annotations[0].stroke_color;
        for c in [Rgba8::rgb(1), Rgba8::rgb(2), Rgba8::rgb(3)] {
            e.modify_selected_coalesced(7, |a| a.stroke_color = c);
        }
        // Another change in between ends the group: the next color change is its own step.
        e.nudge_selected(1.0, 0.0);
        e.modify_selected_coalesced(7, |a| a.stroke_color = Rgba8::rgb(4));
        e.undo();
        assert_eq!(e.document.annotations[0].stroke_color, Rgba8::rgb(3));
        e.undo();
        e.undo();
        assert_eq!(e.document.annotations[0].stroke_color, original);
        e.undo();
        assert!(e.document.annotations.is_empty());
    }

    /// Two slider drags are two undo steps, also when nothing else changed in between.
    #[test]
    fn an_ended_group_starts_a_new_undo_step() {
        let mut e = editor();
        draw(&mut e, Point::new(10.0, 10.0), Point::new(60.0, 50.0));
        e.modify_selected_coalesced(7, |a| a.stroke_color = Rgba8::rgb(1));
        e.end_coalesce();
        e.modify_selected_coalesced(7, |a| a.stroke_color = Rgba8::rgb(2));
        let id = e.selected.unwrap();
        e.select(None);
        e.select(Some(id));
        e.modify_selected_coalesced(7, |a| a.stroke_color = Rgba8::rgb(3));
        e.undo();
        assert_eq!(e.document.annotations[0].stroke_color, Rgba8::rgb(2));
        e.undo();
        assert_eq!(e.document.annotations[0].stroke_color, Rgba8::rgb(1));
    }

    #[test]
    fn cursor_tool_places_the_cursor_image_at_the_pointer() {
        let mut e = editor();
        e.set_cursor_images(Box::new(|_| Some(RgbaImage::from_pixel(12, 19, image::Rgba([0, 0, 0, 255])))));
        e.set_tool(EditorTool::Cursor);
        draw(&mut e, Point::new(10.0, 10.0), Point::new(40.0, 30.0));
        let a = &e.document.annotations[0];
        assert_eq!(a.tool, EditorTool::Cursor);
        assert_eq!(a.rect(), Rect::new(40.0, 30.0, 52.0, 49.0));
        // Without images nothing is created.
        let mut e = editor();
        e.set_tool(EditorTool::Cursor);
        e.press(Point::new(10.0, 10.0), Modifiers::default());
        e.release(Point::new(10.0, 10.0), Modifiers::default());
        assert!(e.document.annotations.is_empty());
    }

    #[test]
    fn small_shapes_are_discarded() {
        let mut e = editor();
        draw(&mut e, Point::new(10.0, 10.0), Point::new(12.0, 12.0));
        assert!(e.document.annotations.is_empty());
        assert!(!e.can_undo());
    }

    #[test]
    fn press_on_same_tool_shape_moves_it() {
        let mut e = editor();
        draw(&mut e, Point::new(10.0, 10.0), Point::new(60.0, 50.0));
        assert_eq!(e.press(Point::new(30.0, 30.0), Modifiers::default()), PressResult::Moving);
        e.drag(Point::new(40.0, 35.0), Modifiers::default());
        e.release(Point::new(40.0, 35.0), Modifiers::default());
        assert_eq!(e.document.annotations[0].rect(), Rect::new(20.0, 15.0, 70.0, 55.0));
        e.undo();
        assert_eq!(e.document.annotations[0].rect(), Rect::new(10.0, 10.0, 60.0, 50.0));
    }

    #[test]
    fn shift_squares_and_snaps() {
        assert_eq!(shift_square(Point::new(0.0, 0.0), Point::new(-10.0, 4.0), true), Rect::new(-10.0, 0.0, 0.0, 10.0));
        let s = snap_45(Point::new(0.0, 0.0), Point::new(10.0, 1.0));
        assert!((s.y).abs() < 0.001);
    }

    #[test]
    fn crop_moves_annotations() {
        let mut e = editor();
        draw(&mut e, Point::new(50.0, 50.0), Point::new(80.0, 80.0));
        e.crop(Rect::new(40.0, 40.0, 140.0, 90.0));
        assert_eq!(e.document.width(), 100);
        assert_eq!(e.document.height(), 50);
        assert_eq!(e.document.annotations[0].start, Point::new(10.0, 10.0));
    }

    #[test]
    fn step_numbers_increment() {
        let mut e = editor();
        e.set_tool(EditorTool::Step);
        for x in [20.0, 80.0] {
            e.press(Point::new(x, 20.0), Modifiers::default());
            e.release(Point::new(x, 20.0), Modifiers::default());
        }
        let numbers: Vec<i32> = e
            .document
            .annotations
            .iter()
            .map(|a| match a.kind {
                Kind::Step { number, .. } => number,
                _ => 0,
            })
            .collect();
        assert_eq!(numbers, vec![1, 2]);
    }

    fn click_step(e: &mut Editor, x: f32) {
        e.set_tool(EditorTool::Step);
        e.press(Point::new(x, 20.0), Modifiers::default());
        e.release(Point::new(x, 20.0), Modifiers::default());
    }

    fn step_numbers(e: &Editor) -> Vec<i32> {
        e.document
            .annotations
            .iter()
            .filter_map(|a| match a.kind {
                Kind::Step { number, .. } => Some(number),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn step_start_number_stays_after_deleting_steps() {
        let mut e = editor();
        e.set_step_start_number(3);
        click_step(&mut e, 20.0);
        click_step(&mut e, 80.0);
        assert_eq!(step_numbers(&e), vec![3, 4]);

        // Delete the selected step: the next one follows the highest left.
        e.delete_selected();
        assert_eq!(e.next_step_number, 4);
        // Delete the last one too: back to the start number, not 1 (#1267).
        e.set_tool(EditorTool::Select);
        e.press(Point::new(20.0, 20.0), Modifiers::default());
        e.release(Point::new(20.0, 20.0), Modifiers::default());
        e.delete_selected();
        assert!(e.document.annotations.is_empty());
        assert_eq!(e.next_step_number, 3);

        click_step(&mut e, 20.0);
        e.clear_annotations();
        click_step(&mut e, 20.0);
        assert_eq!(step_numbers(&e), vec![3]);
    }

    #[test]
    fn a_picked_step_type_changes_every_step_and_undoes_at_once() {
        let mut e = editor();
        click_step(&mut e, 20.0);
        click_step(&mut e, 80.0);
        let types = |e: &Editor| e.document.annotations.iter().map(|a| if let Kind::Step { step_type, .. } = a.kind { step_type } else { panic!() }).collect::<Vec<_>>();
        assert!(e.set_step_type(StepType::UppercaseRoman).content);
        assert_eq!(types(&e), [StepType::UppercaseRoman; 2]);
        assert!(!e.set_step_type(StepType::UppercaseRoman).any());
        e.undo();
        assert_eq!(types(&e), [StepType::Numeric; 2]);
    }

    /// C# recalculates the counter on every history change, so a duplicated or pasted step moves it on (#1279).
    #[test]
    fn duplicated_and_pasted_steps_move_the_next_number_on() {
        let mut e = editor();
        click_step(&mut e, 20.0);
        click_step(&mut e, 80.0);
        let copy = e.selected().cloned().unwrap();
        e.delete_selected();
        assert_eq!(e.next_step_number, 2);
        // Pasting step 2 back (paste goes through `add_annotation`) means the next one is 3, not 2 again.
        e.add_annotation(Annotation { id: Uuid::new_v4(), ..copy });
        assert_eq!(e.next_step_number, 3);

        // Undo the paste, raise the remaining step's number and duplicate it.
        e.undo();
        e.set_tool(EditorTool::Select);
        e.press(Point::new(20.0, 20.0), Modifiers::default());
        e.release(Point::new(20.0, 20.0), Modifiers::default());
        e.modify_selected(|a| {
            if let Kind::Step { number, .. } = &mut a.kind {
                *number = 4;
            }
        });
        e.duplicate_selected();
        assert_eq!(step_numbers(&e), vec![4, 4]);
        assert_eq!(e.next_step_number, 5);
    }

    #[test]
    fn step_start_number_counts_after_undo_and_redo() {
        let mut e = editor();
        e.set_step_start_number(5);
        click_step(&mut e, 20.0);
        e.undo();
        assert_eq!(e.next_step_number, 5);
        e.redo();
        assert_eq!(e.next_step_number, 6);
    }

    /// `RecalculateNumberCounter`: choosing a start number below the numbers in use goes on after them.
    #[test]
    fn a_lower_step_start_number_does_not_repeat_numbers() {
        let mut e = editor();
        click_step(&mut e, 20.0);
        click_step(&mut e, 80.0);
        e.set_step_start_number(1);
        assert_eq!(e.next_step_number, 3);
        e.set_step_start_number(7);
        assert_eq!(e.next_step_number, 7);
    }

    #[test]
    fn step_start_number_stays_after_flatten() {
        let mut e = editor();
        e.set_step_start_number(3);
        click_step(&mut e, 20.0);
        click_step(&mut e, 80.0);
        assert_eq!(e.next_step_number, 5);
        // The steps are baked into the image: numbering starts again at the chosen number.
        e.flatten(RgbaImage::new(200, 100));
        assert!(step_numbers(&e).is_empty());
        assert_eq!(e.next_step_number, 3);
        // Undo brings the steps back and numbering goes on after them.
        e.undo();
        assert_eq!(e.next_step_number, 5);
    }

    #[test]
    fn a_click_on_a_curve_handle_is_not_an_edit() {
        let mut e = editor();
        e.set_tool(EditorTool::Line);
        e.press(Point::new(10.0, 10.0), Modifiers::default());
        e.drag(Point::new(90.0, 10.0), Modifiers::default());
        e.release(Point::new(90.0, 10.0), Modifiers::default());
        let (center, edits) = (Point::new(50.0, 10.0), e.edit_count());
        e.press_handle(Handle::SegmentCenter, center);
        e.release(center, Modifiers::default());
        assert_eq!(e.edit_count(), edits);
        e.press_handle(Handle::SegmentCenter, center);
        e.drag(Point::new(50.0, 40.0), Modifiers::default());
        e.release(Point::new(50.0, 40.0), Modifiers::default());
        assert!(e.document.annotations[0].has_curve());
        assert_eq!(e.edit_count(), edits + 1);
    }

    #[test]
    fn step_follows_the_pointer_until_release() {
        let mut e = editor();
        e.set_tool(EditorTool::Step);
        e.press(Point::new(20.0, 20.0), Modifiers::default());
        e.drag(Point::new(50.0, 40.0), Modifiers::default());
        e.drag(Point::new(70.0, 45.0), Modifiers::default());
        e.release(Point::new(70.0, 45.0), Modifiers::default());
        assert_eq!(e.document.annotations.len(), 1);
        assert_eq!(e.document.annotations[0].start, Point::new(70.0, 45.0));
        e.undo();
        assert!(e.document.annotations.is_empty());
    }
}
