//! The Photo editor's tools (`Tools/`), without a window: each tool is a state machine over pointer and key events,
//! working on the document through an [`EditorHost`] the window provides. What a tool draws over the canvas comes
//! back as an [`Overlay`] list, and its options bar as a list of [`ToolOption`]s; the window draws both.

mod annotation;
mod artboard;
mod auto_selection;
mod brush;
mod crop;
mod paint;
mod retouch;
mod stamp;
mod transform;
mod fill;
mod frame;
mod lasso;
mod manager;
mod move_tool;
mod navigation;
mod path;
mod path_edit;
mod pen;
mod ruler;
mod sampling;
mod selection;
mod shape;
mod slice;
#[cfg(test)]
pub(crate) mod test_host;
mod type_tool;
pub mod view;

use std::any::Any;

use tiny_skia::Pixmap;

pub use annotation::{CountTool, NoteTool};
pub use artboard::ArtboardTool;
pub use brush::{
    AdjustmentBrushKind, AdjustmentBrushTool, BrushBase, BrushKind, BrushKindBrush, BrushTool, ColorReplacementKind, ColorReplacementTool, MixerBrushTool, MixerKind,
    PaintSurface, PaintTarget, Painting, PencilKind, PencilTool, stroke_path,
};
pub use paint::{
    ArtHistoryBrushKind, ArtHistoryBrushTool, ArtStyle, BackgroundEraserKind, BackgroundEraserTool, BlurKind, BlurTool, DodgeBurnKind, DodgeBurnTool,
    EraserKind, EraserMode, EraserSampling, EraserTool, HistoryBrushKind, HistoryBrushTool, SharpenKind, SharpenTool, SmudgeKind, SmudgeTool, SpongeKind,
    SpongeTool, history_sampler,
};
pub use retouch::{ContentAwareMoveTool, PatchTool, RedEyeTool, SelectionDrag};
pub use stamp::{CloneStampKind, CloneStampTool, HealType, HealingBrushKind, HealingBrushTool, PatternStampKind, PatternStampTool, SpotHealingKind, SpotHealingTool};
pub use crop::{CropTool, PerspectiveCropTool};
pub use fill::{GradientTool, MagicEraserTool, PaintBucketTool};
pub use frame::FrameTool;
pub use auto_selection::{MagicWandTool, ObjectSelectionTool, QuickSelectionTool, SelectionBrushTool};
pub use lasso::{LassoTool, MagneticLassoTool, PolygonalLassoTool};
pub use shape::{CUSTOM_SHAPES, CustomShape, PathCombine, custom_shape_count, custom_shape_name, custom_shape_path, define_custom_shape, ShapeKind, ShapeSettings, ShapeTool, ShapeToolMode, set_shape_settings, shape_settings};
pub use selection::{MarqueeStyle, MarqueeTool, SelectionBase, SingleLineMarqueeTool};
pub use manager::{ToolGroup, ToolManager, default_layout, shortcut};
pub use move_tool::MoveTool;
pub use transform::{TransformMode, TransformTool};
pub use navigation::{HandTool, RotateViewTool, ZoomTool};
pub use path::PathToolMode;
pub use path_edit::{AnchorPointTool, DirectSelectionTool, PathSelectionTool};
pub use pen::{CurvaturePenTool, FreeformPenTool, PenTool};
pub use ruler::RulerTool;
pub use sampling::{ColorSamplerTool, EyedropperTool};
pub use slice::{SliceSelectTool, SliceTool};
pub use type_tool::{TextEditing, TypeTool, finish_mask_editing, is_type_mask_tool, type_settings};
pub use view::{DocumentView, ScreenPoint};

use crate::blend::LayerBlendMode;
use crate::color::Color;
pub(crate) use crate::document::format1;
use crate::document::PhotoDocument;
use crate::geometry::{Point, PointI, Rect, RectI};
use crate::imaging::SelectionMode;
use crate::resample::ResampleMethod;
use crate::resources::{BrushPreset, GradientDefinition, PatternDefinition};

/// Every tool (`ToolId`), in the C# order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ToolId {
    Move,
    Artboard,
    RectangularMarquee,
    EllipticalMarquee,
    SingleRowMarquee,
    SingleColumnMarquee,
    Lasso,
    PolygonalLasso,
    MagneticLasso,
    ObjectSelection,
    QuickSelection,
    MagicWand,
    SelectionBrush,
    Crop,
    PerspectiveCrop,
    Slice,
    SliceSelect,
    Frame,
    Eyedropper,
    ColorSampler,
    Ruler,
    Note,
    Count,
    SpotHealingBrush,
    HealingBrush,
    Patch,
    ContentAwareMove,
    RedEye,
    Remove,
    Brush,
    Pencil,
    ColorReplacement,
    MixerBrush,
    AdjustmentBrush,
    CloneStamp,
    PatternStamp,
    HistoryBrush,
    ArtHistoryBrush,
    Eraser,
    BackgroundEraser,
    MagicEraser,
    Gradient,
    PaintBucket,
    Blur,
    Sharpen,
    Smudge,
    Dodge,
    Burn,
    Sponge,
    Pen,
    FreeformPen,
    CurvaturePen,
    AddAnchorPoint,
    DeleteAnchorPoint,
    ConvertPoint,
    HorizontalType,
    VerticalType,
    HorizontalTypeMask,
    VerticalTypeMask,
    PathSelection,
    DirectSelection,
    Rectangle,
    Ellipse,
    Triangle,
    Polygon,
    Line,
    CustomShape,
    Hand,
    RotateView,
    Zoom,
    FreeTransform,
}

impl ToolId {
    /// Every id, in declaration order.
    pub const ALL: [ToolId; 71] = {
        use ToolId::*;
        [
            Move, Artboard, RectangularMarquee, EllipticalMarquee, SingleRowMarquee, SingleColumnMarquee, Lasso, PolygonalLasso, MagneticLasso,
            ObjectSelection, QuickSelection, MagicWand, SelectionBrush, Crop, PerspectiveCrop, Slice, SliceSelect, Frame, Eyedropper,
            ColorSampler, Ruler, Note, Count, SpotHealingBrush, HealingBrush, Patch, ContentAwareMove, RedEye, Remove, Brush, Pencil,
            ColorReplacement, MixerBrush, AdjustmentBrush, CloneStamp, PatternStamp, HistoryBrush, ArtHistoryBrush, Eraser,
            BackgroundEraser, MagicEraser, Gradient, PaintBucket, Blur, Sharpen, Smudge, Dodge, Burn, Sponge, Pen, FreeformPen,
            CurvaturePen, AddAnchorPoint, DeleteAnchorPoint, ConvertPoint, HorizontalType, VerticalType, HorizontalTypeMask,
            VerticalTypeMask, PathSelection, DirectSelection, Rectangle, Ellipse, Triangle, Polygon, Line, CustomShape, Hand,
            RotateView, Zoom, FreeTransform,
        ]
    };

    /// The C# enum name, as a saved toolbar layout stores it (`ToolId.ToString()`).
    pub fn name(self) -> String {
        format!("{self:?}")
    }

    /// `Enum.TryParse` of a saved name (exact, case-sensitive).
    pub fn parse(name: &str) -> Option<ToolId> {
        ToolId::ALL.into_iter().find(|id| id.name() == name)
    }
}

/// The pointer shape a tool wants over the canvas (`ToolCursor`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ToolCursor {
    Arrow,
    #[default]
    Crosshair,
    Precise,
    Move,
    Hand,
    Grab,
    ZoomIn,
    ZoomOut,
    Text,
    Brush,
    Eyedropper,
    Pen,
    Bucket,
    NotAllowed,
    SizeAll,
    Rotate,
}

/// Keyboard modifiers (`KeyModifiers`; Meta is Command on macOS).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub meta: bool,
}

/// The keys tools and tool shortcuts react to (Avalonia's `Key`, the ones C# uses).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// A letter, `'A'` to `'Z'`.
    Letter(char),
    /// A digit on the main keyboard, 0 to 9.
    Digit(u8),
    Back,
    Delete,
    Enter,
    Escape,
    Left,
    Right,
    Up,
    Down,
    /// `[`
    OpenBracket,
    /// `]`
    CloseBracket,
    Other,
}

/// The pointer as a tool sees it (`ToolInput`): in document and screen coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToolInput {
    pub doc: Point,
    pub screen: ScreenPoint,
    pub pressure: f32,
    pub left_button: bool,
    pub is_pressed: bool,
    pub modifiers: Modifiers,
    pub click_count: i32,
}

impl Default for ToolInput {
    fn default() -> Self {
        Self {
            doc: Point::default(),
            screen: ScreenPoint::default(),
            pressure: 1.0,
            left_button: false,
            is_pressed: false,
            modifiers: Modifiers::default(),
            click_count: 1,
        }
    }
}

impl ToolInput {
    pub fn shift(&self) -> bool {
        self.modifiers.shift
    }

    pub fn ctrl(&self) -> bool {
        self.modifiers.control
    }

    pub fn alt(&self) -> bool {
        self.modifiers.alt
    }

    /// The document pixel under the pointer (`DocPixel`).
    pub fn doc_pixel(&self) -> PointI {
        PointI::new(self.doc.x.floor() as i32, self.doc.y.floor() as i32)
    }
}

/// A question for the user that a tool waits on (`PromptTextAsync`). The window shows it and hands the answer, or
/// `None` when cancelled, to [`ToolManager::answer_prompt`]. Like C#'s dialog it must be modal: the tool remembers
/// what it asked about (a note's index), which canvas input in between could change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextPrompt {
    pub tool: ToolId,
    pub title: String,
    pub label: String,
    pub initial: String,
    pub multiline: bool,
}

/// An editor command a tool runs from its options bar (`EditorCommands`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EditorCommand {
    /// Select > Select and Mask...
    SelectAndMask,
    /// Select > Subject.
    SelectSubject,
    /// The gradient editor, for the host's gradient (the Gradient tool's Edit... button).
    EditGradient,
    /// `EditorCommands.RotateCanvasOrLayer` (the Ruler's Straighten Layer): the whole canvas by `degrees` when
    /// `canvas`, else the active layer through the Free Transform tool's `ApplyImmediate` about its bounds' center,
    /// recorded as "Straighten Layer".
    RotateCanvasOrLayer { degrees: f32, canvas: bool },
    /// File > Place into Frame... (the Frame tool's Place Image... button): pick an image for the active frame.
    PlaceIntoFrame,
    /// Layer > Align (the Move tool's align buttons, `EditorCommands.AlignLayers`), which the window commits.
    AlignLayers(crate::commands::LayerAlignment),
    /// The path tools' Make: Selection... (`EditorCommands.PathToSelection`).
    PathToSelection,
    /// The path tools' Make: Mask (`EditorCommands.PathToVectorMask`).
    PathToVectorMask,
    /// The path tools' Make: Shape (`EditorCommands.PathToShape`).
    PathToShape,
}

/// What a tool asks the manager to do once its event is handled. C#'s tools call `Host.Tools` themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolRequest {
    /// `Host.Tools.Select(tool)`: Free Transform going back to the tool it came from.
    Select(ToolId),
}

/// The result of a [`BusyJob`].
pub type BusyResult = Box<dyn Any + Send>;

/// A [`BusyJob`]'s work: it gets a progress callback (0..1).
pub type BusyWork = Box<dyn FnOnce(&mut dyn FnMut(f32)) -> BusyResult + Send>;

/// Slow work a tool hands to the window (`RunBusyAsync`): the window runs `work` off the UI thread under a busy
/// indicator with `message`, reporting 0..1 progress, then hands the result to [`ToolManager::busy_finished`]. Like
/// C#'s busy overlay it is modal.
pub struct BusyJob {
    pub tool: ToolId,
    pub message: String,
    pub work: BusyWork,
}

/// What the editor gives its tools (`IEditorHost`). The window implements it; tests use a plain struct.
pub trait EditorHost {
    fn document(&self) -> Option<&PhotoDocument>;
    /// The document for writing. Tools edit its masks in place between events (the Selection Brush), so the window
    /// should not keep clones of them across pointer events, or each edit copies the whole mask.
    fn document_mut(&mut self) -> Option<&mut PhotoDocument>;
    /// The view. The window keeps its `document_width` and `document_height` equal to the document's after each
    /// event, as C#'s view reads them from the document.
    fn view(&self) -> Option<&DocumentView>;
    fn view_mut(&mut self) -> Option<&mut DocumentView>;
    /// The flattened image of all visible layers the canvas shows (`View.Composite`), when it has one.
    fn composite(&self) -> Option<&Pixmap>;
    fn foreground(&self) -> Color;
    fn set_foreground(&mut self, color: Color);
    fn background(&self) -> Color;
    fn set_background(&mut self, color: Color);
    /// Re-composites part of the document (`None`: all of it) and repaints the canvas.
    fn invalidate_canvas(&mut self, area: Option<RectI>);
    /// Repaints the tool overlay without re-compositing.
    fn invalidate_overlay(&mut self);
    fn refresh_panels(&mut self);
    /// Rebuilds the options bar from [`Tool::options`].
    fn refresh_options(&mut self);
    fn set_status(&mut self, text: Option<String>);
    /// A flattened copy of the active layer, or of all visible layers, at document size (`GetSampleImage`).
    fn sample_image(&self, all_layers: bool) -> Pixmap;
    fn show_message(&mut self, text: String);
    /// Asks the user for text; the answer comes back through [`ToolManager::answer_prompt`].
    fn prompt_text(&mut self, prompt: TextPrompt);
    /// The signed-in user's name, a new note's author (`Environment.UserName`).
    fn user_name(&self) -> String;
    fn run_command(&mut self, command: EditorCommand);
    /// The gradient the Gradient tool and gradient fills start from (`Gradient`), resolved with the current colours
    /// (`ResolveColors`), as C#'s window returns it: the dynamic presets follow the foreground and background.
    fn gradient(&self) -> GradientDefinition;
    fn set_gradient(&mut self, gradient: GradientDefinition);
    /// The pattern the Paint Bucket and pattern fills use (`Pattern`), and the patterns to choose from.
    fn pattern(&self) -> Option<PatternDefinition>;
    fn set_pattern(&mut self, pattern: Option<PatternDefinition>);
    fn patterns(&self) -> &[PatternDefinition];
    /// The brush presets the picker offers (`BrushPresets`).
    fn brush_presets(&self) -> Vec<BrushPreset>;
    /// Starts calling [`ToolManager::timer_tick`] for `tool` every `interval_ms` (the airbrush).
    fn start_timer(&mut self, tool: ToolId, interval_ms: u32);
    fn stop_timer(&mut self, tool: ToolId);
    fn run_busy(&mut self, job: BusyJob);
    /// The editor settings the tools read and write (`Host.Settings`).
    fn settings(&self) -> ToolSettings;
    fn set_settings(&mut self, settings: ToolSettings);
    /// Whether a text layer is being edited in place (`IsTextEditing`).
    fn is_text_editing(&self) -> bool;
    /// Opens the in-place text editor on a text layer, ending any editing first (`BeginTextEditing`). The window keeps
    /// a [`TextEditing`] for the document side, and calls its `sync` from `invalidate_canvas` while the editor is open.
    fn begin_text_editing(&mut self, layer: crate::layer::LayerId, is_new: bool);
    /// Closes the text editor, keeping the text or putting it back (`EndTextEditing`); nothing when none is open. The
    /// window ends its [`TextEditing`] with the active tool, which a Type Mask tool needs.
    fn end_text_editing(&mut self, commit: bool);
    /// The Type tools' font list (`SKFontManager.Default.FontFamilies` ordered ignoring case): by default the
    /// installed families, [`crate::font::families`].
    fn font_families(&self) -> &[String] {
        crate::font::families()
    }
}

/// The editor settings tools use (`EditorSettings`' `ShowGuides`, `LockGuides`, `MoveAutoSelect`,
/// `MoveAutoSelectGroups`, `MoveShowTransformControls` and `DefaultResample`). The window keeps them with its other
/// settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToolSettings {
    pub show_guides: bool,
    pub lock_guides: bool,
    pub move_auto_select: bool,
    pub move_auto_select_groups: bool,
    pub move_show_transform_controls: bool,
    pub default_resample: ResampleMethod,
}

impl Default for ToolSettings {
    fn default() -> Self {
        Self {
            show_guides: true,
            lock_guides: false,
            move_auto_select: false,
            move_auto_select_groups: false,
            move_show_transform_controls: true,
            default_resample: ResampleMethod::Bicubic,
        }
    }
}

/// A pen for the overlay's outlines. The window draws each line or outline with a halo under it first, black or
/// white to contrast with the pen, as `OverlayContext` does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OverlayPen {
    /// `LightPen`: white, dashed 4 on 4 off (the default).
    Light,
    /// `DarkPen`: black at 200 alpha.
    Dark,
    /// `AccentPen`: the accent colour.
    Accent,
    /// A plain white pen (`Circle`'s default).
    White,
    /// White, dashed 4 on 4 off, starting at the view's marching ants phase (`Ants`).
    Ants(f64),
    /// A solid pen of a colour and width (`new Pen(brush, width)`).
    Solid { color: Color, width: f64 },
}

/// One thing a tool draws over the canvas, in screen coordinates (`OverlayContext`'s calls).
#[derive(Clone, Debug, PartialEq)]
pub enum OverlayItem {
    /// `Line`: the halo, offset half a unit, then the pen.
    Line { from: ScreenPoint, to: ScreenPoint, pen: OverlayPen },
    /// `Handle`: a square of `size`, white or accent filled, with a halo outline.
    Handle { center: ScreenPoint, filled: bool, size: f64 },
    /// `Circle`: a halo ring one unit larger, filled with `fill`, then the pen's ring.
    Circle { center: ScreenPoint, radius: f64, pen: OverlayPen, fill: Option<OverlayFill> },
    /// `Text`: a label at `at` plus the offset, on a rounded box (default dark grey at 200 alpha); on a given fill the
    /// text takes whichever colour reads on it.
    Text { at: ScreenPoint, text: String, offset: ScreenPoint, background: Option<OverlayFill> },
    /// A plain stroked ring (`DrawEllipse` with no fill).
    Ring { center: ScreenPoint, radius: f64, color: Color, width: f64 },
    /// A plain stroked open polyline (`DrawGeometry` with a pen only).
    Polyline { points: Vec<ScreenPoint>, color: Color, width: f64 },
    /// Closed figures filled even-odd with no outline (`DrawGeometry` with a brush only), as the Crop tool's shade.
    Area { figures: Vec<Vec<ScreenPoint>>, color: Color },
    /// `Path`: a vector path's outline, optionally filled, then a halo two units wide at 160 alpha and the pen.
    Path { figures: Vec<ScreenFigure>, pen: OverlayPen, fill: Option<OverlayFill> },
}

/// One figure of an overlay path in screen coordinates: a start, then cubic segments (control, control, end).
/// Straight segments have their controls on their ends, as `VectorPath.ToSKPath` writes a line there.
#[derive(Clone, Debug, PartialEq)]
pub struct ScreenFigure {
    pub start: ScreenPoint,
    pub segments: Vec<ScreenSegment>,
    pub closed: bool,
}

/// A segment of a [`ScreenFigure`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScreenSegment {
    Line(ScreenPoint),
    /// A quadratic, also how C#'s overlay draws a Skia conic (`QuadraticBezierTo`, without the weight).
    Quad(ScreenPoint, ScreenPoint),
    Cubic(ScreenPoint, ScreenPoint, ScreenPoint),
}

/// A fill for overlay shapes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OverlayFill {
    Accent,
    Color(Color),
}

/// What a tool draws over the canvas this frame, built by [`Tool::draw_overlay`] (`OverlayContext`).
pub struct Overlay<'a> {
    pub view: &'a DocumentView,
    pub items: Vec<OverlayItem>,
}

impl<'a> Overlay<'a> {
    pub fn new(view: &'a DocumentView) -> Self {
        Self { view, items: Vec::new() }
    }

    pub fn zoom(&self) -> f64 {
        self.view.zoom
    }

    pub fn to_screen(&self, p: Point) -> ScreenPoint {
        self.view.doc_to_screen(p)
    }

    /// A screen distance in document pixels (`DocLength`).
    pub fn doc_length(&self, screen: f64) -> f32 {
        (screen / self.view.zoom) as f32
    }

    pub fn line(&mut self, a: Point, b: Point, pen: OverlayPen) {
        let (from, to) = (self.to_screen(a), self.to_screen(b));
        self.items.push(OverlayItem::Line { from, to, pen });
    }

    pub fn polygon(&mut self, points: &[Point], closed: bool, pen: OverlayPen) {
        if points.len() < 2 {
            return;
        }
        for w in points.windows(2) {
            self.line(w[0], w[1], pen);
        }
        if closed {
            self.line(points[points.len() - 1], points[0], pen);
        }
    }

    pub fn rect(&mut self, r: Rect, pen: OverlayPen) {
        self.polygon(&r.corners(), true, pen);
    }

    /// `Ellipse`: 72 straight segments.
    pub fn ellipse(&mut self, r: Rect, pen: OverlayPen) {
        let points: Vec<Point> = (0..72)
            .map(|i| {
                let a = i as f32 / 72.0 * std::f32::consts::PI * 2.0;
                Point::new(r.mid_x() + a.cos() * r.width() / 2.0, r.mid_y() + a.sin() * r.height() / 2.0)
            })
            .collect();
        self.polygon(&points, true, pen);
    }

    pub fn handle(&mut self, p: Point, filled: bool, size: f64) {
        let center = self.to_screen(p);
        self.items.push(OverlayItem::Handle { center, filled, size });
    }

    pub fn circle(&mut self, center: Point, radius: f64, pen: OverlayPen, fill: Option<OverlayFill>) {
        let center = self.to_screen(center);
        self.items.push(OverlayItem::Circle { center, radius, pen, fill });
    }

    /// The outline of a round brush `size` document pixels wide.
    pub fn brush_circle(&mut self, center: Point, size: f32) {
        self.circle(center, (size / 2.0) as f64 * self.zoom(), OverlayPen::White, None);
    }

    /// `Text` with C#'s default offset of 8, 8.
    pub fn text(&mut self, at: Point, text: String, background: Option<OverlayFill>) {
        let at = self.to_screen(at);
        self.items.push(OverlayItem::Text { at, text, offset: ScreenPoint::new(8.0, 8.0), background });
    }

    /// `Path`: a vector path as `VectorPath.ToSKPath` writes it (a line where neither end has a handle).
    pub fn path(&mut self, path: &crate::vector::VectorPath, pen: OverlayPen, fill: Option<OverlayFill>) {
        let mut figures = Vec::new();
        for sub in &path.sub_paths {
            let Some(first) = sub.anchors.first() else { continue };
            let mut segments = Vec::new();
            for i in 0..sub.segment_count() {
                let (_, c0, c1, p1) = sub.segment(i);
                segments.push(if sub.is_line(i) {
                    ScreenSegment::Line(self.to_screen(p1))
                } else {
                    ScreenSegment::Cubic(self.to_screen(c0), self.to_screen(c1), self.to_screen(p1))
                });
            }
            figures.push(ScreenFigure { start: self.to_screen(first.point), segments, closed: sub.closed });
        }
        self.items.push(OverlayItem::Path { figures, pen, fill });
    }

    /// `Path(SKPath)`: a Skia path as `OverlayContext.ToGeometry` draws it, a conic as a plain quadratic.
    pub fn sk_path(&mut self, path: &crate::sk_path::SkPath, pen: OverlayPen) {
        use crate::sk_path::Verb;
        let mut figures: Vec<ScreenFigure> = Vec::new();
        let mut open = false;
        for v in &path.verbs {
            match *v {
                Verb::Move(p) => {
                    figures.push(ScreenFigure { start: self.to_screen(p), segments: Vec::new(), closed: false });
                    open = true;
                }
                Verb::Line(p) if open => figures.last_mut().unwrap().segments.push(ScreenSegment::Line(self.to_screen(p))),
                Verb::Quad(c, p) | Verb::Conic(c, p, _) if open => {
                    let segment = ScreenSegment::Quad(self.to_screen(c), self.to_screen(p));
                    figures.last_mut().unwrap().segments.push(segment);
                }
                Verb::Cubic(a, b, p) if open => {
                    let segment = ScreenSegment::Cubic(self.to_screen(a), self.to_screen(b), self.to_screen(p));
                    figures.last_mut().unwrap().segments.push(segment);
                }
                Verb::Close if open => {
                    figures.last_mut().unwrap().closed = true;
                    open = false;
                }
                _ => {}
            }
        }
        self.items.push(OverlayItem::Path { figures, pen, fill: None });
    }

    /// `PathAnchors`: each anchor's square (filled when selected), and the handles of selected and smooth anchors.
    /// `selected` says whether an anchor, by sub-path and index, is selected.
    pub fn path_anchors(&mut self, path: &crate::vector::VectorPath, selected: &dyn Fn(usize, usize) -> bool, show_handles: bool) {
        for (s, sub) in path.sub_paths.iter().enumerate() {
            for (i, anchor) in sub.anchors.iter().enumerate() {
                let is_selected = selected(s, i);
                if show_handles && (is_selected || anchor.smooth) {
                    if anchor.has_in() {
                        self.line(anchor.point, anchor.r#in, OverlayPen::Accent);
                        self.circle(anchor.r#in, 3.0, OverlayPen::Accent, Some(OverlayFill::Accent));
                    }
                    if anchor.has_out() {
                        self.line(anchor.point, anchor.out, OverlayPen::Accent);
                        self.circle(anchor.out, 3.0, OverlayPen::Accent, Some(OverlayFill::Accent));
                    }
                }
                self.handle(anchor.point, is_selected, 6.0);
            }
        }
    }

    pub fn ants(&mut self, points: &[Point], closed: bool) {
        let pen = OverlayPen::Ants(self.view.ants_phase);
        self.polygon(points, closed, pen);
    }
}

/// One control of a tool's options bar (`OptionsBuilder`'s calls). `id` names the setting for
/// [`Tool::set_option`]; labels are already translated.
#[derive(Clone, Debug, PartialEq)]
pub enum ToolOption {
    Label { text: String, tooltip: Option<String> },
    Separator,
    /// `Number`: a numeric box with a scrubby label, and a slider flyout when `max - min <= 5000`.
    Number {
        id: &'static str,
        label: String,
        min: f64,
        max: f64,
        value: f64,
        format: &'static str,
        suffix: Option<String>,
        increment: f64,
        width: f64,
        tooltip: Option<String>,
        /// Whether the box takes input (C# sets `IsEnabled` on the box only).
        enabled: bool,
    },
    /// `Combo` (and `EnumCombo`, `BlendMode`): the items' texts; the value set is the chosen index.
    Combo { id: &'static str, label: Option<String>, items: Vec<String>, selected: usize, width: f64, tooltip: Option<String> },
    Check { id: &'static str, text: String, value: bool, tooltip: Option<String> },
    Button { id: &'static str, text: String, tooltip: Option<String> },
    /// `IconButton`: `icon` is the icon key (`sharex_icons::photo_editor`, as in `PhotoEditorIcons`).
    IconButton { id: &'static str, icon: &'static str, tooltip: String, active: bool },
    Text { id: &'static str, label: Option<String>, value: String, width: f64 },
    /// `ColorButton`: `none` when the colour is switched off (with `allow_none`).
    ColorButton { id: &'static str, tooltip: String, value: Color, allow_none: bool, none: bool },
    SelectionMode { id: &'static str, value: SelectionMode },
    BrushPicker { id: &'static str, preset: BrushPreset, size: f32 },
}

/// A value the options bar hands back to [`Tool::set_option`].
#[derive(Clone, Debug, PartialEq)]
pub enum OptionValue {
    Number(f64),
    Index(usize),
    Bool(bool),
    Text(String),
    /// A colour, or `None` for "no colour".
    Color(Option<Color>),
    Blend(LayerBlendMode),
    Selection(SelectionMode),
    Brush(BrushPreset),
    /// A button was clicked.
    Click,
}

impl ToolOption {
    /// `Number` with C#'s defaults for the increment (1) and the width (50).
    pub fn number(id: &'static str, label: String, min: f64, max: f64, value: f64, format: &'static str, suffix: Option<String>) -> ToolOption {
        ToolOption::Number { id, label, min, max, value: value.clamp(min, max), format, suffix, increment: 1.0, width: 50.0, tooltip: None, enabled: true }
    }

    /// `Combo` without a tooltip.
    pub fn combo(id: &'static str, label: Option<&str>, items: Vec<String>, selected: usize, width: f64) -> ToolOption {
        ToolOption::Combo { id, label: label.map(Into::into), items, selected, width, tooltip: None }
    }

    /// A number box's step (`increment`).
    pub fn with_increment(mut self, step: f64) -> ToolOption {
        if let ToolOption::Number { increment, .. } = &mut self {
            *increment = step;
        }
        self
    }

    /// A number box's width.
    pub fn with_width(mut self, w: f64) -> ToolOption {
        if let ToolOption::Number { width, .. } = &mut self {
            *width = w;
        }
        self
    }

    /// A number box that takes input or not (`IsEnabled`).
    pub fn with_enabled(mut self, on: bool) -> ToolOption {
        if let ToolOption::Number { enabled, .. } = &mut self {
            *enabled = on;
        }
        self
    }

    /// A check box labelled with the catalog text of `key`.
    pub fn check(id: &'static str, key: sharex_l10n::Key, value: bool) -> ToolOption {
        ToolOption::Check { id, text: sharex_l10n::tr(key).into(), value, tooltip: None }
    }

    /// A color button that always has a color.
    pub fn color(id: &'static str, tooltip: sharex_l10n::Key, value: Color) -> ToolOption {
        ToolOption::ColorButton { id, tooltip: sharex_l10n::tr(tooltip).into(), value, allow_none: false, none: false }
    }

    pub fn button(id: &'static str, text: impl Into<String>) -> ToolOption {
        ToolOption::Button { id, text: text.into(), tooltip: None }
    }
}

/// A toolbar tool (`ToolBase`). Every call gets the host, so a tool holds only its own state.
pub trait Tool: Any {
    fn id(&self) -> ToolId;
    fn name(&self) -> &'static str;
    /// The short description in tooltips and the status bar.
    fn hint(&self) -> &'static str {
        ""
    }
    fn cursor(&self) -> ToolCursor {
        ToolCursor::Crosshair
    }

    /// The brush outline's diameter in document pixels, or 0 for none.
    fn brush_outline_size(&self, _host: &dyn EditorHost) -> f32 {
        0.0
    }

    /// The painting tools' brush (`BrushToolBase`: its size and tip), which the Brushes panel edits; `None` for the
    /// other tools.
    fn brush(&self) -> Option<&BrushBase> {
        None
    }

    fn brush_mut(&mut self) -> Option<&mut BrushBase> {
        None
    }

    /// Whether an interaction is under way that Enter or Escape finishes.
    fn has_pending_operation(&self, _host: &dyn EditorHost) -> bool {
        false
    }

    /// A request for the manager, taken after each event the manager hands this tool.
    fn take_request(&mut self) -> Option<ToolRequest> {
        None
    }

    /// Whether a press goes to Free Transform instead (the Move tool's transform controls). The manager asks before
    /// [`Self::pointer_down`], starts the transform and hands it the press; when the transform can't start the press
    /// comes here as usual.
    fn transform_handle_at(&self, _host: &dyn EditorHost, _input: &ToolInput) -> bool {
        false
    }
    fn activate(&mut self, _host: &mut dyn EditorHost) {}
    fn deactivate(&mut self, host: &mut dyn EditorHost) {
        if self.has_pending_operation(host) {
            self.commit(host);
        }
    }
    fn pointer_down(&mut self, _host: &mut dyn EditorHost, _input: &ToolInput) {}
    fn pointer_move(&mut self, _host: &mut dyn EditorHost, _input: &ToolInput) {}
    fn pointer_up(&mut self, _host: &mut dyn EditorHost, _input: &ToolInput) {}
    /// Handles a key; true when used. The default commits on Enter and cancels on Escape while pending.
    fn key_down(&mut self, host: &mut dyn EditorHost, key: Key, _modifiers: Modifiers) -> bool {
        base_key_down(self, host, key)
    }
    fn key_up(&mut self, _host: &mut dyn EditorHost, _key: Key, _modifiers: Modifiers) -> bool {
        false
    }
    fn commit(&mut self, _host: &mut dyn EditorHost) {}
    fn cancel(&mut self, _host: &mut dyn EditorHost) {}
    /// What a tool changes in the document as it draws (C#'s path tools make the work path active in `DrawOverlay`).
    /// The window calls it, through [`ToolManager::prepare_overlay`], just before [`Self::draw_overlay`].
    fn prepare_overlay(&mut self, _host: &mut dyn EditorHost) {}
    fn draw_overlay(&self, _host: &dyn EditorHost, _overlay: &mut Overlay) {}
    /// The options bar (`BuildOptions`).
    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        Vec::new()
    }

    /// A change made in the options bar.
    fn set_option(&mut self, _host: &mut dyn EditorHost, _id: &str, _value: OptionValue) {}
    /// The answer to a [`TextPrompt`] this tool asked (`None`: cancelled).
    fn prompt_answered(&mut self, _host: &mut dyn EditorHost, _answer: Option<String>) {}
    /// A tick of the timer this tool started.
    fn timer_tick(&mut self, _host: &mut dyn EditorHost) {}
    /// The result of a [`BusyJob`] this tool started.
    fn busy_finished(&mut self, _host: &mut dyn EditorHost, _result: BusyResult) {}
}

impl dyn Tool {
    /// The tool as `Any`, to downcast it to its concrete type.
    pub fn as_any(&self) -> &dyn Any {
        self
    }

    pub fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// The view's zoom, 1 without a view.
pub(crate) fn zoom(host: &dyn EditorHost) -> f64 {
    host.view().map_or(1.0, |v| v.zoom)
}

/// How far an arrow key moves what a tool holds: a document pixel, or ten with Shift.
pub(crate) fn arrow_step(key: Key, modifiers: Modifiers) -> Option<Point> {
    let step = if modifiers.shift { 10.0 } else { 1.0 };
    Some(match key {
        Key::Left => Point::new(-step, 0.0),
        Key::Right => Point::new(step, 0.0),
        Key::Up => Point::new(0.0, -step),
        Key::Down => Point::new(0.0, step),
        _ => return None,
    })
}

/// `ToolBase.KeyDown`: Enter commits and Escape cancels a pending operation.
pub fn base_key_down<T: Tool + ?Sized>(tool: &mut T, host: &mut dyn EditorHost, key: Key) -> bool {
    if key == Key::Enter && tool.has_pending_operation(host) {
        tool.commit(host);
        return true;
    }
    if key == Key::Escape && tool.has_pending_operation(host) {
        tool.cancel(host);
        return true;
    }
    false
}

/// `View.FitOnScreen()` after the canvas changed size. C#'s view reads the document's size; this one keeps a copy,
/// which the window brings up to date after each event, so a tool that fits the view right after resizing the canvas
/// updates it first.
pub(crate) fn fit_view(host: &mut dyn EditorHost) {
    let Some((w, h)) = host.document().map(|d| (d.width(), d.height())) else { return };
    if let Some(view) = host.view_mut() {
        (view.document_width, view.document_height) = (w, h);
        view.fit_on_screen();
    }
}

/// `SKPath.AddPoly(points, true).Contains(x, y)`: whether a point is inside a closed polygon, by the non-zero rule.
/// A point on the outline is inside, as Skia counts it.
pub(crate) fn polygon_contains(points: &[Point], p: Point) -> bool {
    let mut winding = 0;
    for (i, &a) in points.iter().enumerate() {
        let b = points[(i + 1) % points.len()];
        let cross = (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
        if cross == 0.0 && p.x >= a.x.min(b.x) && p.x <= a.x.max(b.x) && p.y >= a.y.min(b.y) && p.y <= a.y.max(b.y) {
            return true;
        }
        if (a.y <= p.y) != (b.y <= p.y) {
            let x = a.x + (p.y - a.y) * (b.x - a.x) / (b.y - a.y);
            if x > p.x {
                winding += if b.y > a.y { 1 } else { -1 };
            }
        }
    }
    winding != 0
}

/// `ToolBase.PushHistory`: records a history state and refreshes the panels.
pub fn push_history(host: &mut dyn EditorHost, name: &str) {
    let Some(doc) = host.document_mut() else { return };
    doc.commit(name);
    host.refresh_panels();
}

/// `ToolBase.RequireEditableLayer`: the active layer when it is a visible raster layer whose pixels can be edited;
/// otherwise a message saying why the tool cannot be used, and `None`.
pub fn require_editable_layer(host: &mut dyn EditorHost, tool_name: &str) -> Option<crate::layer::LayerId> {
    let doc = host.document()?;
    let id = doc.active_layer?;
    let layer = doc.find_layer(id)?;
    let (raster, editable, visible) = (layer.is_raster(), layer.can_edit_pixels(), doc.is_effectively_visible(id));
    if raster && editable && visible {
        // The tools grow the layer to the document first, which a layer moved far away can't.
        if !crate::transforms::can_cover(doc, id) {
            bitmap_too_large(host, tool_name);
            return None;
        }
        return Some(id);
    }
    let key = if raster && !editable {
        sharex_l10n::photo_editor::ToolBase_CannotUseLocked
    } else if raster && !visible {
        sharex_l10n::photo_editor::ToolBase_CannotUseHidden
    } else {
        sharex_l10n::photo_editor::ToolBase_CannotUseNotPixelLayer
    };
    host.show_message(format1(sharex_l10n::tr(key), tool_name));
    None
}

/// Says that `action` needs a bitmap that can't be made ([`crate::transforms::fits_bitmap`]).
pub(crate) fn bitmap_too_large(host: &mut dyn EditorHost, action: &str) {
    use sharex_l10n::photo_editor as s;
    let reason = sharex_l10n::tr(s::PhotoEditorWindow_BitmapAllocationFailed);
    host.show_message(crate::string_format(sharex_l10n::tr(s::PhotoEditorWindow_CouldNotComplete), &[action, reason]));
}

/// `ToolBase.Constrain45`: a drag held to 45 degree steps (Shift).
pub fn constrain_45(start: Point, end: Point) -> Point {
    let d = Point::new(end.x - start.x, end.y - start.y);
    let angle = d.y.atan2(d.x);
    let snapped = (angle / (std::f32::consts::PI / 4.0)).round_ties_even() * (std::f32::consts::PI / 4.0);
    let length = (d.x * d.x + d.y * d.y).sqrt();
    Point::new(start.x + snapped.cos() * length, start.y + snapped.sin() * length)
}

/// `MathF.Sign`: -1, 0 or 1.
pub(crate) fn sign(v: f32) -> f32 {
    if v > 0.0 {
        1.0
    } else if v < 0.0 {
        -1.0
    } else {
        0.0
    }
}

/// `ToolBase.DragRect`: the rectangle of a drag, square with Shift and from the centre with Alt.
pub fn drag_rect(start: Point, end: Point, square: bool, from_center: bool) -> Rect {
    let (mut dx, mut dy) = (end.x - start.x, end.y - start.y);
    if square {
        let size = crate::imaging::color_math::max_nan(dx.abs(), dy.abs());
        dx = sign(if dx == 0.0 { 1.0 } else { dx }) * size;
        dy = sign(if dy == 0.0 { 1.0 } else { dy }) * size;
    }
    if from_center {
        return Rect::new(start.x - dx.abs(), start.y - dy.abs(), start.x + dx.abs(), start.y + dy.abs());
    }
    let (x2, y2) = (start.x + dx, start.y + dy);
    use crate::imaging::color_math::{max_nan, min_nan};
    Rect::new(min_nan(start.x, x2), min_nan(start.y, y2), max_nan(start.x, x2), max_nan(start.y, y2))
}

/// A float in a .NET custom format of `decimals` places (`{0:0}`, `{0:0.0}`): .NET first rounds a float to 7
/// significant digits, then rounds those half away from zero.
pub fn dotnet_fixed(v: f32, decimals: usize) -> String {
    if !v.is_finite() {
        return crate::imaging::filters::dotnet_float(v);
    }
    // The 7 significant digits as an integer `n`, worth n x 10^(exponent - 6).
    let sci = format!("{:.6e}", v.abs());
    let (mantissa, exponent) = sci.split_once('e').unwrap();
    let exponent: i32 = exponent.parse().unwrap();
    let n: u128 = mantissa.replace('.', "").parse().unwrap();
    // Scaled by 10^decimals and rounded half away from zero.
    let p = exponent - 6 + decimals as i32;
    let r = if p >= 0 {
        n * 10u128.pow(p as u32)
    } else if p < -30 {
        0
    } else {
        let q = 10u128.pow((-p) as u32);
        n / q + u128::from(n % q * 2 >= q)
    };
    let digits = format!("{r:0>width$}", width = decimals + 1);
    let (whole, fraction) = digits.split_at(digits.len() - decimals);
    let sign = if v.is_sign_negative() { "-" } else { "" };
    if decimals == 0 { format!("{sign}{whole}") } else { format!("{sign}{whole}.{fraction}") }
}

/// How C#'s window reports busy work that failed (`RunBusyAsync`'s catch): "{0} failed: {1}" with the busy message
/// less its trailing periods.
pub(crate) fn report_failure(host: &mut dyn EditorHost, busy_message: &str, reason: &str) {
    let text = format_args(sharex_l10n::tr(sharex_l10n::photo_editor::PhotoEditorWindow_OperationFailed), &[busy_message.trim_end_matches('.'), reason]);
    host.show_message(text);
}

/// The C# `string.Format` of a catalog string: each `{n}` or `{n:format}` replaced by `args[n]`, already formatted.
pub fn format_args(template: &str, args: &[&str]) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('}') else { break };
        let inner = &rest[start + 1..start + end];
        let index: Option<usize> = inner.split(':').next().and_then(|n| n.parse().ok());
        match index.and_then(|i| args.get(i)) {
            Some(arg) => out.push_str(arg),
            None => out.push_str(&rest[start..=start + end]),
        }
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::{dotnet_fixed, polygon_contains};
    use crate::geometry::Point;

    #[test]
    fn polygons_contain_their_outline() {
        let square = [Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 10.0), Point::new(0.0, 10.0)];
        for (x, y, inside) in [(5.0, 5.0, true), (0.0, 5.0, true), (10.0, 5.0, true), (5.0, 10.0, true), (10.0, 10.0, true), (10.5, 5.0, false), (5.0, -0.5, false)] {
            assert_eq!(polygon_contains(&square, Point::new(x, y)), inside, "{x}, {y}");
        }
    }

    #[test]
    fn floats_format_as_dotnet_custom_formats() {
        for (v, d, s) in [
            (0.0, 0, "0"),
            (2.5, 0, "3"),
            (-2.5, 0, "-3"),
            (0.4, 0, "0"),
            (-0.4, 0, "-0"),
            (9.96, 1, "10.0"),
            (123.45, 1, "123.5"),
            (0.05, 1, "0.1"),
            (1234567.9, 0, "1234568"),
            (99.95, 1, "100.0"),
            (45.0, 1, "45.0"),
            (0.001, 1, "0.0"),
        ] {
            assert_eq!(dotnet_fixed(v, d), s, "{v} to {d}");
        }
    }
}
