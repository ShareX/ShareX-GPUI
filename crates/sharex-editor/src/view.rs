//! `EditorView`: the image canvas with zoom and scrolling, pointer input for the annotation tools, and the
//! built-in toolbars of the Image Editor window.

use crate::annotation_canvas::{self, DoubleClick, HoverOutline};
use crate::annotation_layers::{AnnotationLayers, EffectTextures, LayerTarget, LayersFrame};
use crate::canvas_pan::Span;
use crate::scroll_bars::{Axis, Bar, Part, ScrollPress};
use crate::surface::{self, ImageTile};
use crate::toolbar::{self, Popup, ToolbarHost};
use crate::toolbar_items::{ItemKind, ToolbarLayout};
use crate::tools::ToolbarItem;
use gpui::AnimationExt as _;
use gpui::AppContext as _;
use gpui::{
    canvas, div, fill, point, prelude::FluentBuilder, px, size, App, BorderStyle, Bounds, Context, Corners,
    CursorStyle, DispatchPhase, Edges, Entity, FocusHandle, Focusable, Hitbox, HitboxBehavior, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point,
    Render, RenderImage, ScrollDelta, ScrollEvent, SharedString, StatefulInteractiveElement, Styled, Window,
};
use sharex_annotate::crop::CropHandle;
use sharex_annotate::{Changes, Editor, EditorOptions, EditorTool, Handle, PressResult, Rgba8};
use sharex_l10n::{image_editor as s, tr};
use sharex_render::{EngineMeasure, Renderer, View};
use sharex_ui::dismiss::{popup, Align, Hanging};
use sharex_ui::controls::{v_separator, DropdownButton, IconButton};
use sharex_ui::menu::MenuEntry;
use sharex_ui::{hsla, icon, Theme};
use std::path::PathBuf;
use std::sync::Arc;

/// `EditorView`'s canvas margin.
const CANVAS_MARGIN: f32 = 8.0;
const ZOOM_LEVELS: [f32; 9] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0];
/// The zoom range Zoom to Fit keeps to (`MainViewModel.MinZoom`, `MaxZoom`).
const FIT_MIN_ZOOM: f32 = 0.25;
const FIT_MAX_ZOOM: f32 = 4.0;

/// The window's scale factor as the zoom divides it out: at least 0.01 (`MainViewModel.DpiScale`).
fn dpi_scale(scale: f32) -> f32 {
    if scale.is_finite() { scale.max(0.01) } else { 1.0 }
}

/// Window pixels per image pixel at `zoom` in a window of `scale` device pixels per window pixel: 100% shows one image
/// pixel per device pixel at any display scale (`MainViewModel.EffectiveZoom => Zoom / _dpiScale`, #1776).
fn effective_zoom(zoom: f32, scale: f32) -> f32 {
    zoom / dpi_scale(scale)
}

/// What Zoom to Fit leaves free inside the canvas, in window pixels (`ZoomToFit`'s `margin`).
const FIT_MARGIN: f32 = 24.0;

/// The zoom at which content of `content_w` x `content_h` image pixels fits a canvas of `canvas_w` x `canvas_h` window
/// pixels less [`FIT_MARGIN`], in a window of `scale` device pixels per window pixel, at most `max_zoom` and within
/// 25% to 400% (`EditorZoomController.ZoomToFit`: the fit ratio times `DpiScale`). Zoom to Fit magnifies up to 400%;
/// on open the most is 100%, so an image that fits is not magnified.
fn fit_zoom(canvas_w: f32, canvas_h: f32, content_w: f32, content_h: f32, scale: f32, max_zoom: f32) -> f32 {
    let (w, h) = ((canvas_w - FIT_MARGIN).max(1.0), (canvas_h - FIT_MARGIN).max(1.0));
    ((w / content_w).min(h / content_h) * dpi_scale(scale)).min(max_zoom).clamp(FIT_MIN_ZOOM, FIT_MAX_ZOOM)
}

/// How the editor is hosted.
#[derive(Clone)]
pub struct EditorConfig {
    pub show_file_menu: bool,
    pub show_bottom_toolbar: bool,
    /// What the main application does for the editor (`ImageEditorCallbacks`); the standalone editor has none.
    pub services: HostServices,
    /// Receives the options when the editor closes, so the host can keep what changed (recent files, background,
    /// tool settings). C# shares the options object with the task settings.
    pub on_options: Option<OptionsCallback>,
    /// Show the start screen when the editor opens (no image was given, `ShowStartScreen`).
    pub show_start_screen: bool,
    /// Downloads a URL for the start screen's "Load image from URL".
    pub fetch_url: Option<crate::start_screen::FetchUrl>,
    /// Runs the after capture tasks on the edited image. An editor the app opens outside an after capture task shows
    /// the task buttons with it (`ShowTaskButtons` without `UseContinueWorkflow`): "Run after capture tasks" closes the
    /// editor and hands the image here (`UploadManager.RunImageTask`).
    pub run_tasks: Option<ImageAction>,
    /// Opens with the Background panel showing (`openBackgroundPanel`, `IsSettingsPanelOpen`): the Image beautifier.
    pub open_background_panel: bool,
}

/// Hands the edited image to the host (pin, print, upload).
pub type ImageAction = std::rc::Rc<dyn Fn(image::RgbaImage, &mut App)>;

/// Has the host copy the edited image, and says whether it did.
pub type CopyAction = std::rc::Rc<dyn Fn(image::RgbaImage, &mut App) -> bool>;

/// Asks the host for a screenshot; it calls back with the image, or `None` when the capture was cancelled.
pub type CaptureRequest = std::rc::Rc<dyn Fn(Box<dyn FnOnce(Option<image::RgbaImage>, &mut App)>, &mut App)>;

/// How a save by the host ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveOutcome {
    Saved(PathBuf),
    /// The dialog was cancelled, or the host doesn't save.
    NotSaved,
    /// The host has told the user why.
    Failed,
}

/// Hears how a save by the host ended.
pub type SaveDone = Box<dyn FnOnce(SaveOutcome, &mut App)>;

/// `SaveImageRequested`: the host saves the image, to the editor's file or, without one, where it chooses, then calls
/// back. It calls back later, never from inside the call, so it can encode and write off the UI thread.
pub type SaveRequest = std::rc::Rc<dyn Fn(image::RgbaImage, Option<PathBuf>, SaveDone, &mut App)>;

/// `SaveImageAsRequested`: the host asks where to save (its own dialog) and saves there, then calls back.
pub type SaveAsRequest = SaveRequest;

/// The services of `ImageEditorCallbacks`: each is offered (its button or menu item enabled or shown) only when the
/// host gives it. Copy, save and save as fall back to the editor's own without the host's.
#[derive(Clone, Default)]
pub struct HostServices {
    pub pin: Option<ImageAction>,
    pub print: Option<ImageAction>,
    pub upload: Option<ImageAction>,
    pub capture_region: Option<CaptureRequest>,
    pub capture_fullscreen: Option<CaptureRequest>,
    /// `CopyImageRequested`: the host's copy, with its clipboard settings.
    pub copy: Option<CopyAction>,
    pub save: Option<SaveRequest>,
    pub save_as: Option<SaveAsRequest>,
}

impl std::fmt::Debug for HostServices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostServices")
            .field("pin", &self.pin.is_some())
            .field("print", &self.print.is_some())
            .field("upload", &self.upload.is_some())
            .field("copy", &self.copy.is_some())
            .field("save", &self.save.is_some())
            .field("save_as", &self.save_as.is_some())
            .field("capture_region", &self.capture_region.is_some())
            .field("capture_fullscreen", &self.capture_fullscreen.is_some())
            .finish()
    }
}

/// Called once when an editor opened for a task (`ShowTaskButtons`) finishes: the edited image, or `None` when
/// cancelled.
pub type TaskCallback = Box<dyn FnOnce(Option<image::RgbaImage>, &mut App)>;

/// Receives the editor options when the editor closes.
pub type OptionsCallback = std::rc::Rc<dyn Fn(&EditorOptions, &mut App)>;

impl std::fmt::Debug for EditorConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EditorConfig").field("show_file_menu", &self.show_file_menu).field("show_bottom_toolbar", &self.show_bottom_toolbar).field("services", &self.services).field("run_tasks", &self.run_tasks.is_some()).finish()
    }
}

impl Default for EditorConfig {
    fn default() -> Self {
        Self { show_file_menu: true, show_bottom_toolbar: true, services: HostServices::default(), on_options: None, show_start_screen: false, fetch_url: None, run_tasks: None, open_background_panel: false }
    }
}

/// The panels' transitions (`Border.editor-sidebar`, `Border.floating-panel`).
pub(crate) struct PanelTransitions {
    pub(crate) background: crate::transition::Transition,
    pub(crate) effect_panel: crate::transition::Transition,
    pub(crate) browser: crate::transition::Transition,
    /// The top and bottom toolbars hidden and shown by Ctrl+H.
    pub(crate) toolbars: crate::transition::Transition,
}

impl Default for PanelTransitions {
    fn default() -> Self {
        use crate::transition::{Transition, FLOATING_PANEL, SIDEBAR_MOVE, TOOLBARS};
        Self {
            background: Transition::new(SIDEBAR_MOVE),
            effect_panel: Transition::new(SIDEBAR_MOVE),
            browser: Transition::new(FLOATING_PANEL),
            toolbars: Transition::opened(TOOLBARS),
        }
    }
}

pub struct EditorView {
    pub editor: Editor,
    toolbar_layout: ToolbarLayout,
    color_picker: Option<toolbar::OpenColorPicker>,
    font_picker: Option<toolbar::OpenFontPicker>,
    pub(crate) top_toolbar: crate::top_toolbar::TopToolbar,
    /// A new-from-screenshot capture is running (`_isCapturingScreenshot`).
    pub(crate) capturing: bool,
    pub config: EditorConfig,
    pub file_path: Option<PathBuf>,
    /// Set when the editor runs as an after capture task.
    pub task: Option<TaskCallback>,
    renderer: Renderer,
    pub(crate) focus: FocusHandle,
    /// The zoom as the picker shows it: 100% is one image pixel per device pixel ([`EditorView::effective_zoom`]).
    pub(crate) zoom: f32,
    /// The window's scale factor as last read (`DpiScale`): each frame reads it again, so a move to a monitor of
    /// another scale follows.
    dpi_scale: f32,
    /// "Zoom to fit on open" is on and the image just opened has not been fitted yet: the first frame with a canvas
    /// size does it (`QueueZoomToFitOnOpenIfNeeded`).
    zoom_to_fit_pending: bool,
    /// Scroll offset into the zoomed content, in logical pixels.
    pub(crate) scroll: Point<f32>,
    /// How far a pan dragged the content past where it rests, in logical pixels ([`crate::canvas_pan`]).
    pub(crate) overdrag: Point<f32>,
    /// The image's size at the last layout: an image of another size goes back to where it rests.
    laid_out_image: (u32, u32),
    tiles: Vec<ImageTile>,
    tiles_key: sharex_render::ImageKey,
    layers: AnnotationLayers,
    effect_textures: EffectTextures,
    pub(crate) layer_dirty: bool,
    /// Where the canvas was when the annotation layers last followed it.
    layer_placement: Option<Placement>,
    pub(crate) stale: Vec<Arc<RenderImage>>,
    pub(crate) popup: Option<Popup>,
    pointer_down: bool,
    /// Where the pointer was last while it was down, in image pixels.
    pressed_at: sharex_annotate::Point,
    /// The pointer over the canvas, in image pixels, for the hover outline; `None` once it leaves or while dragging.
    hover_point: Option<sharex_annotate::Point>,
    /// Where the middle button was pressed, and the content's place in the canvas then.
    panning: Option<(Point<Pixels>, Point<f32>)>,
    pub(crate) toolbars_hidden: bool,
    /// Where the compact toolbar has the tool options.
    pub(crate) tool_options: crate::compact_toolbar::ToolOptionsPlace,
    pub(crate) notification: Option<Notification>,
    /// How many toasts were shown: each one's timer closes only its own.
    notifications: u64,
    pub(crate) notification_hovered: bool,
    /// Where the context menu is open, in window coordinates.
    pub(crate) context_menu: Option<Point<Pixels>>,
    pub(crate) modal: Option<Modal>,
    /// Content placement from the last layout, used to map pointer positions.
    pub(crate) placement: Placement,
    /// The canvas size tool, while it is open.
    pub(crate) canvas_resize: Option<crate::canvas_size::CanvasResize>,
    /// Room around the image in window pixels per side, so the canvas size frame can be dragged past it.
    pub(crate) room: (f32, f32),
    /// The Background panel and its frame around the image.
    pub(crate) background: crate::background_panel::BackgroundState,
    /// The effect browser and the effect panel.
    pub(crate) effects: crate::effects_panel::EffectsState,
    /// The open and close transitions of the Background panel, the effect panel and the effect browser.
    pub(crate) anim: PanelTransitions,
    /// The frame layout from the last layout, while the Background panel is open.
    bg_layout: Option<sharex_render::background::Layout>,
    /// The edit count when the image was opened or last saved, for the exit confirmation.
    saved_edits: u64,
    /// The image as "Auto copy image to clipboard" last saw it (how many were loaded, and the edit count), and the copy
    /// of it that is still to come.
    auto_copy_seen: Option<(u64, u64)>,
    auto_copy: Option<gpui::Task<()>>,
    /// The host is saving: another Save waits for it instead of writing the same file at the same time.
    saving: bool,
    /// How many images were loaded, to tell whether a save that ends later was of the image shown now.
    loads: u64,
    /// Goes up with every image asked for: a file that is read after a later one was asked for is not shown.
    pub(crate) asked: u64,
    /// The window may close without asking again.
    close_confirmed: bool,
    /// The text box over a text annotation being edited.
    pub(crate) text_box: Option<crate::text_box::TextBox>,
    /// The scroll bar under the pointer, which shows expanded.
    scroll_hover: Option<Axis>,
    /// A held press on a scroll bar.
    scroll_press: Option<ScrollPress>,
    scroll_press_id: u64,
    /// The window's state as `SaveWindowState` keeps it ([`EditorView::watch_window_state`]).
    window_state: WindowStateTracking,
    /// The bottom toolbar's bounds in the view, measured each frame, for `TryAutoSize`.
    bottom_toolbar_bounds: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
}

/// The frames `QueueAutoSize` tries on before it sizes the window anyway: the reference retries 10 times while the
/// editor can't be measured, and this also waits for the system to show the window maximized (a few frames on Windows).
const AUTO_SIZE_TRIES: u32 = 120;

/// What the editor window keeps of its own state while it is open (`SaveNormalWindowSize`, `QueueAutoSize`).
#[derive(Default)]
struct WindowStateTracking {
    /// The last normal placement seen: the frame's position and the client size (`SaveNormalWindowSize`).
    normal: Option<((i32, i32), (f32, f32))>,
    /// Where only sampling the window gives its normal placement and maximized state (X11).
    sampled: sharex_ui::window_place::TrackedPlacement,
    /// The window sizes itself to the image once it shows one (`AutoSizeWindow`, `_autoSizePending`).
    auto_size_pending: bool,
    /// The active tool as last seen, so a change of it is remembered once (`OnActiveToolChanged`).
    tool: EditorTool,
    /// The window has been seen shown maximized, as it opens (`Opened`), so a later size is kept.
    shown: bool,
}

/// A toast above the bottom toolbar (`EditorNotificationHost`).
pub(crate) struct Notification {
    pub(crate) icon: Option<&'static str>,
    pub(crate) text: SharedString,
    pub(crate) version: u64,
}

/// A dialog shown over the editor.
pub(crate) enum Modal {
    /// Where to put an inserted image (`InsertImageDialogView`).
    InsertImage { image: image::RgbaImage, path: Option<String> },
    /// Unsaved changes: save before closing? (`ConfirmationDialogView`)
    ConfirmExit,
    /// File > New (`NewImageDialogView`).
    NewImage(crate::file_menu::NewImage),
    /// The start screen (`StartScreenDialogView`).
    StartScreen(crate::start_screen::StartScreen),
    /// The emoji picker, inserting a new emoji or replacing the emoji of `replace` (`EmojiPickerDialogView`).
    Emoji { picker: Entity<crate::emoji_picker::EmojiPicker>, replace: Option<uuid::Uuid>, _subscription: gpui::Subscription },
}

/// Where an inserted image goes (`InsertImagePlacement`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InsertPlacement {
    Center,
    CanvasExpandDown,
    CanvasExpandRight,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Placement {
    pub(crate) host: Bounds<Pixels>,
    pub(crate) origin: Point<Pixels>,
    zoom: f32,
}

impl Placement {
    pub(crate) fn to_image(&self, p: Point<Pixels>) -> sharex_annotate::Point {
        sharex_annotate::Point::new(
            f32::from(p.x - self.origin.x) / self.zoom,
            f32::from(p.y - self.origin.y) / self.zoom,
        )
    }

    pub(crate) fn to_window(&self, p: sharex_annotate::Point) -> Point<Pixels> {
        point(self.origin.x + px(p.x * self.zoom), self.origin.y + px(p.y * self.zoom))
    }
}

/// An editor of `image` that measures and draws texts and cursors as the view does.
fn new_editor(image: image::RgbaImage, options: EditorOptions) -> Editor {
    let mut editor = Editor::new(image, options);
    editor.set_text_measure(Box::new(EngineMeasure));
    editor.set_cursor_images(Box::new(crate::cursors::cursor_image));
    editor
}

impl EditorView {
    pub fn new(image: image::RgbaImage, options: EditorOptions, config: EditorConfig, cx: &mut Context<Self>) -> Self {
        let toolbar_layout = ToolbarLayout::editor(&options.toolbar_items).with_emoji_easter_egg();
        let top_toolbar = crate::top_toolbar::TopToolbar::new(options.top_toolbar_offset_x, options.top_toolbar_offset_y);
        let mut editor = new_editor(image, options);
        // Where the wallpaper lookup is slow (Linux), start it now so it is ready when picked (`MainViewModel`).
        sharex_capture::prewarm_desktop_wallpaper();
        let zoom_to_fit_pending = editor.options.zoom_to_fit_on_open;
        // The editor starts on the last used annotation tool (`GetInitialAnnotationTool`).
        editor.tool = crate::window_state::initial_tool(&editor.options);
        let (auto_size_pending, tool) = (editor.options.auto_size_window, editor.tool);
        Self {
            toolbar_layout,
            editor,
            config,
            file_path: None,
            task: None,
            renderer: Renderer::new(),
            focus: cx.focus_handle(),
            zoom: 1.0,
            dpi_scale: 1.0,
            zoom_to_fit_pending,
            scroll: Point::default(),
            overdrag: Point::default(),
            laid_out_image: (0, 0),
            tiles: Vec::new(),
            tiles_key: Default::default(),
            layers: AnnotationLayers::default(),
            effect_textures: EffectTextures::default(),
            layer_dirty: true,
            layer_placement: None,
            stale: Vec::new(),
            popup: None,
            color_picker: None,
            font_picker: None,
            top_toolbar,
            capturing: false,
            pointer_down: false,
            pressed_at: Default::default(),
            hover_point: None,
            panning: None,
            toolbars_hidden: false,
            tool_options: Default::default(),
            notification: None,
            notifications: 0,
            notification_hovered: false,
            context_menu: None,
            modal: None,
            placement: Placement::default(),
            text_box: None,
            canvas_resize: None,
            room: (0.0, 0.0),
            background: Default::default(),
            effects: Default::default(),
            anim: PanelTransitions::default(),
            bg_layout: None,
            saved_edits: 0,
            auto_copy_seen: None,
            auto_copy: None,
            saving: false,
            loads: 0,
            asked: 0,
            close_confirmed: false,
            scroll_hover: None,
            scroll_press: None,
            scroll_press_id: 0,
            window_state: WindowStateTracking { auto_size_pending, tool, ..Default::default() },
            bottom_toolbar_bounds: Default::default(),
        }
    }

    /// "ShareX - Image editor - {width}x{height}", then the file name when there is one, in the app's language.
    pub fn title(&self) -> String {
        let (w, h) = (self.editor.document.width(), self.editor.document.height());
        let editor = sharex_l10n::tr(sharex_l10n::helpers::HotkeyType_ImageEditor);
        let name = self.file_path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        match name {
            Some(n) => format!("ShareX - {editor} - {w}x{h} - {n}"),
            None => format!("ShareX - {editor} - {w}x{h}"),
        }
    }

    /// The rendered image with annotations.
    pub fn flattened(&mut self) -> image::RgbaImage {
        let editor = &self.editor;
        self.renderer.flatten(&editor.document, &|a| editor.step_radius(a))
    }

    /// The image as copied, saved and handed back: in its background frame while the Background panel is open
    /// (`GetSnapshot`).
    pub fn exported(&mut self) -> image::RgbaImage {
        let flat = self.flattened();
        self.framed(flat)
    }

    /// The shown content in image pixels, before the zoom (`PreviewFrame.Bounds`): with the Background panel open the
    /// content is the whole frame.
    fn content_image_size(&self) -> (f32, f32) {
        match &self.bg_layout {
            Some(l) => (l.width as f32, l.height as f32),
            None => (self.editor.document.width() as f32, self.editor.document.height() as f32),
        }
    }

    /// The zoomed content and the room around it, in window pixels.
    fn content_size(&self) -> (f32, f32) {
        let (w, h) = self.content_image_size();
        let z = self.effective_zoom();
        (w * z + 2.0 * self.room.0, h * z + 2.0 * self.room.1)
    }

    /// Window pixels per image pixel: the zoom with the window's scale factor divided out (`EffectiveZoom`).
    pub(crate) fn effective_zoom(&self) -> f32 {
        effective_zoom(self.zoom, self.dpi_scale)
    }

    /// Reads the window's scale factor again (`UpdateDpiScaleFromTopLevel`, every layout pass): after a move to a
    /// monitor of another scale the image keeps one image pixel per device pixel at 100%, and the scroll offset moves
    /// with the content so the same part of the image stays in view.
    fn sync_dpi_scale(&mut self, window: &Window) {
        let scale = dpi_scale(window.scale_factor());
        if (scale - self.dpi_scale).abs() <= 0.0001 {
            return;
        }
        let ratio = self.dpi_scale / scale;
        self.dpi_scale = scale;
        self.scroll = Point { x: self.scroll.x * ratio, y: self.scroll.y * ratio };
        self.overdrag = Point { x: self.overdrag.x * ratio, y: self.overdrag.y * ratio };
        self.layer_dirty = true;
    }

    /// The content and the canvas `host` along both axes.
    fn spans(&self, host: Bounds<Pixels>) -> (Span, Span) {
        let (cw, ch) = self.content_size();
        (Span { content: cw, view: f32::from(host.size.width) }, Span { content: ch, view: f32::from(host.size.height) })
    }

    /// The content's place in the canvas `host`.
    fn content_place(&self, host: Bounds<Pixels>) -> Point<f32> {
        let (h, v) = self.spans(host);
        Point { x: h.place(self.scroll.x, self.overdrag.x), y: v.place(self.scroll.y, self.overdrag.y) }
    }

    /// Moves the content to `place` in the canvas `host`, as far as it goes.
    fn place_content(&mut self, place: Point<f32>, host: Bounds<Pixels>) {
        let (h, v) = self.spans(host);
        (self.scroll.x, self.overdrag.x) = h.split(place.x);
        (self.scroll.y, self.overdrag.y) = v.split(place.y);
    }

    fn layout(&mut self, window: &Window) -> Placement {
        let host = self.canvas_host(window);
        self.bg_layout = self.background_layout();
        let zoom = self.effective_zoom();
        let image_origin = self.bg_layout.map_or((0.0, 0.0), |l| (l.image_origin.0 * zoom, l.image_origin.1 * zoom));
        let scale = window.scale_factor();
        // Avalonia's layout rounding (`Math.Round`) takes a half to the even pixel.
        let snap = |v: f32| (v * scale).round_ties_even() / scale;
        // A crop or a resize shows its result from where it rests, and the canvas size tool has room of its own.
        let image = (self.editor.document.width(), self.editor.document.height());
        if std::mem::replace(&mut self.laid_out_image, image) != image || self.room != (0.0, 0.0) {
            self.overdrag = Point::default();
        }
        // The window or the content may have changed since it was placed.
        self.place_content(self.content_place(host), host);
        let place = self.content_place(host);
        let (x, y) = (snap(place.x), snap(place.y));
        let placement = Placement { host, origin: point(host.origin.x + px(x + self.room.0 + image_origin.0), host.origin.y + px(y + self.room.1 + image_origin.1)), zoom };
        self.placement = placement;
        placement
    }

    pub(crate) fn set_zoom(&mut self, zoom: f32, anchor: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let zoom = zoom.clamp(0.05, 32.0);
        if (zoom - self.zoom).abs() < f32::EPSILON {
            return;
        }
        let pl = self.placement;
        let anchor = anchor.unwrap_or_else(|| pl.host.center());
        let image_point = pl.to_image(anchor);
        self.zoom = zoom;
        // Keep the image point under the anchor, in window pixels (`AdjustZoomToAnchor`).
        let z = self.effective_zoom();
        let ax = f32::from(anchor.x - pl.host.origin.x);
        let ay = f32::from(anchor.y - pl.host.origin.y);
        let io = self.bg_layout.map_or((0.0, 0.0), |l| l.image_origin);
        let scroll = Point { x: (image_point.x + io.0) * z + self.room.0 - ax, y: (image_point.y + io.1) * z + self.room.1 - ay };
        // Overdragged content stays under the anchor too; other content goes no further than it scrolls.
        let (h, v) = self.spans(pl.host);
        let zoomed = |span: Span, scroll: f32, overdrag: f32| if overdrag == 0.0 { (scroll, 0.0) } else { span.split(-scroll) };
        (self.scroll.x, self.overdrag.x) = zoomed(h, scroll.x, self.overdrag.x);
        (self.scroll.y, self.overdrag.y) = zoomed(v, scroll.y, self.overdrag.y);
        self.layer_dirty = true;
        cx.notify();
    }

    /// The canvas's viewport in the window (`CanvasScrollViewer`): the window less the canvas margin and the side panels,
    /// whose width moves with their open and close transitions.
    fn canvas_host(&self, window: &Window) -> Bounds<Pixels> {
        let viewport = window.viewport_size();
        // The Background panel takes the left side, the effect panel the right.
        let left = crate::background_panel::PANEL_WIDTH * self.anim.background.value(crate::transition::SIDEBAR_MOVE);
        let right = crate::effects_panel::SIDEBAR_WIDTH * self.anim.effect_panel.value(crate::transition::SIDEBAR_MOVE);
        Bounds::new(
            point(px(CANVAS_MARGIN + left), px(CANVAS_MARGIN)),
            size(viewport.width - px(2.0 * CANVAS_MARGIN + left + right), viewport.height - px(2.0 * CANVAS_MARGIN)),
        )
    }

    /// The zoom that fits the shown content (the frame, with the Background panel open) in the canvas.
    fn fitting_zoom(&self, window: &Window, max_zoom: f32) -> f32 {
        let host = self.canvas_host(window).size;
        let (cw, ch) = self.content_image_size();
        fit_zoom(f32::from(host.width), f32::from(host.height), cw, ch, self.dpi_scale, max_zoom)
    }

    pub fn zoom_to_fit(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.sync_dpi_scale(window);
        self.zoom = self.fitting_zoom(window, FIT_MAX_ZOOM);
        self.overdrag = Point::default();
        self.layer_dirty = true;
        cx.notify();
    }

    /// "Zoom to fit on open": once the canvas has a size, an image that does not fit it is zoomed to fit, once
    /// (`TryApplyPendingZoomToFitOnOpen`; an image that fits stays at 100%, it is not magnified).
    fn apply_pending_zoom_to_fit(&mut self, window: &Window) {
        if !self.zoom_to_fit_pending {
            return;
        }
        let host = self.canvas_host(window).size;
        // The window has no size yet: the next frame tries again.
        if host.width <= px(0.0) || host.height <= px(0.0) {
            return;
        }
        self.zoom_to_fit_pending = false;
        let zoom = self.fitting_zoom(window, 1.0);
        if zoom < self.zoom {
            self.zoom = zoom;
            self.layer_dirty = true;
        }
    }

    fn step_zoom(&mut self, up: bool, anchor: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let next = if up {
            ZOOM_LEVELS.iter().copied().find(|z| *z > self.zoom + 0.001).unwrap_or(self.zoom * 1.25)
        } else {
            ZOOM_LEVELS.iter().rev().copied().find(|z| *z < self.zoom - 0.001).unwrap_or(self.zoom / 1.25)
        };
        self.set_zoom(next, anchor, cx);
    }

    fn handle_at(&self, p: Point<Pixels>) -> Option<Handle> {
        let pl = self.placement;
        annotation_canvas::handle_at(&self.editor, p, |ip| pl.to_window(ip))
    }

    /// Whether the pointer is over a handle of the selected annotation: the open hand.
    fn over_handle(&self) -> bool {
        !self.pointer_down && self.hover_point.is_some_and(|ip| self.handle_at(self.placement.to_window(ip)).is_some())
    }

    fn on_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        // A popup that lets the press through (a context menu's) is already closed; the others' layers take it.
        if self.popup.is_some() {
            self.popup = None;
            cx.notify();
        }
        if e.button == MouseButton::Left && self.scroll_bar_mouse_down(e, cx) {
            return;
        }
        // While an effect is previewed the canvas only pans: an edit would put the preview into the undo history.
        if self.effect_panel_open() && e.button != MouseButton::Middle {
            return;
        }
        // The canvas size tool takes the presses; the middle button still pans.
        if self.canvas_resize.is_some() && e.button != MouseButton::Middle {
            self.canvas_size_mouse_down(e, window, cx);
            return;
        }
        match e.button {
            MouseButton::Middle => {
                self.panning = Some((e.position, self.content_place(self.placement.host)));
                cx.notify();
            }
            MouseButton::Right => {
                let changes = if self.editor.is_interacting() {
                    self.editor.cancel_interaction()
                } else if self.editor.pending_crop.is_some() {
                    self.editor.pending_crop = None;
                    Changes::CONTENT
                } else if self.editor.options.right_click_deletes_shape {
                    // Shapes of other tools are ignored, like empty space; the Select tool deletes any shape.
                    let p = self.placement.to_image(e.position);
                    match self.editor.hit_test_active_tool(p) {
                        Some(id) => {
                            self.editor.select(Some(id));
                            self.editor.delete_selected()
                        }
                        None => {
                            self.open_context_menu(e.position, cx);
                            Changes::NONE
                        }
                    }
                } else {
                    // Selects the shape under the pointer, then opens the context menu.
                    let p = self.placement.to_image(e.position);
                    let changes = match self.editor.hit_test(p, None) {
                        Some(id) => self.editor.select(Some(id)),
                        None => Changes::NONE,
                    };
                    self.open_context_menu(e.position, cx);
                    changes
                };
                self.apply(changes, window, cx);
            }
            MouseButton::Left => {
                let p = self.placement.to_image(e.position);
                if self.text_box.is_some() {
                    self.commit_text(window, cx);
                }
                // Double click on a text annotation or speech balloon edits its text; on an emoji it picks another
                // (`TryHandleDoubleClickEdit`).
                if e.click_count == 2 {
                    match annotation_canvas::double_click_target(&self.editor, p) {
                        Some(DoubleClick::EditText(id)) => {
                            let changes = self.editor.begin_text_edit(id);
                            self.apply(changes, window, cx);
                            return;
                        }
                        Some(DoubleClick::PickEmoji(id)) => {
                            annotation_canvas::select_for_double_click(self, id, window, cx);
                            self.open_emoji_picker(Some(id), window, cx);
                            return;
                        }
                        Some(DoubleClick::ReplaceImage(id)) => {
                            annotation_canvas::select_for_double_click(self, id, window, cx);
                            annotation_canvas::replace_image_from_file(id, window, cx);
                            return;
                        }
                        None => {}
                    }
                }
                if self.editor.tool == EditorTool::Crop
                    && e.click_count == 2
                    && let Some(r) = self.editor.pending_crop
                    && r.contains(p)
                {
                    self.confirm_crop(window, cx);
                    return;
                }
                // A handle of the pending crop resizes it.
                if let Some(h) = crop_handle_at(&self.editor.crop_handles(), e.position, self.placement) {
                    (self.pointer_down, self.pressed_at) = (true, p);
                    self.editor.press_crop_handle(h, p);
                    self.layer_dirty = true;
                    cx.notify();
                    return;
                }
                // Presses outside the image only deselect: the annotation canvas covers the image (`AnnotationCanvas`).
                if self.handle_at(e.position).is_none() && !self.editor.document.image_rect().contains(p) {
                    let changes = self.editor.select(None);
                    self.apply(changes, window, cx);
                    return;
                }
                (self.pointer_down, self.pressed_at) = (true, p);
                let pl = self.placement;
                if annotation_canvas::press(&mut self.editor, e.position, p, annotation_canvas::modifiers(&e.modifiers), |ip| pl.to_window(ip)) == Some(PressResult::None) {
                    self.apply(Changes::SELECTION, window, cx);
                }
                self.layer_dirty = true;
                cx.notify();
            }
            _ => {}
        }
    }

    fn on_mouse_move(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let left_down = e.pressed_button == Some(MouseButton::Left);
        // Released where the editor didn't see it (outside the window, or while another program had the mouse): what was
        // dragged ends where it was last.
        if !left_down {
            self.end_toolbar_drag(cx);
            if self.pointer_down {
                self.end_press(self.pressed_at, annotation_canvas::modifiers(&e.modifiers), window, cx);
            }
        }
        if self.top_toolbar.mouse_move(e.position) {
            cx.notify();
            return;
        }
        if self.scroll_bar_mouse_move(e, cx) {
            return;
        }
        // The pan ends the same way.
        if self.panning.is_some() && e.pressed_button.is_none() {
            self.panning = None;
            cx.notify();
        }
        if self.panning.is_none() && self.canvas_size_mouse_move(e, cx) {
            return;
        }
        if let Some((start, place)) = self.panning {
            let place = Point { x: place.x + f32::from(e.position.x - start.x), y: place.y + f32::from(e.position.y - start.y) };
            self.place_content(place, self.placement.host);
            self.layer_dirty = true;
            cx.notify();
            return;
        }
        if self.pointer_down {
            let p = self.placement.to_image(e.position);
            self.pressed_at = p;
            let changes = self.editor.drag(p, annotation_canvas::modifiers(&e.modifiers));
            self.apply(changes, window, cx);
            return;
        }
        // `UpdateHoverState`: the shape under the pointer gets an outline.
        let hover = self.placement.host.contains(&e.position).then(|| self.placement.to_image(e.position));
        if hover != self.hover_point {
            let before = self.hovered_outline_index();
            let handle_before = self.over_handle();
            let handles = self.editor.crop_handles();
            let crop_before = crop_handle_at(&handles, e.position, self.placement);
            let crop_was = self.hover_point.and_then(|ip| crop_handle_at(&handles, self.placement.to_window(ip), self.placement));
            self.hover_point = hover;
            // The cursor changes over the crop and selection handles.
            if self.hovered_outline_index() != before || crop_before != crop_was || self.over_handle() != handle_before {
                cx.notify();
            }
        }
    }

    /// The index of the annotation with the hover outline (none while the pointer is down or the canvas is resized).
    fn hovered_outline_index(&self) -> Option<usize> {
        if self.pointer_down || self.canvas_resize.is_some() {
            return None;
        }
        annotation_canvas::hovered_index(&self.editor, self.hover_point?)
    }

    fn hover_outline(&self) -> Option<HoverOutline> {
        let pl = self.placement;
        HoverOutline::of(&self.editor, self.hovered_outline_index()?, pl.zoom, |p| pl.to_window(p))
    }

    fn on_mouse_up(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.end_toolbar_drag(cx) {
            return;
        }
        if e.button == MouseButton::Left && self.scroll_press.take().is_some() {
            cx.notify();
            return;
        }
        if e.button != MouseButton::Middle && self.canvas_size_mouse_up(cx) {
            return;
        }
        if e.button == MouseButton::Middle {
            self.panning = None;
            cx.notify();
            return;
        }
        if e.button == MouseButton::Left && self.pointer_down {
            self.end_press(self.placement.to_image(e.position), annotation_canvas::modifiers(&e.modifiers), window, cx);
        }
    }

    /// Ends a drag of the floating toolbar, if there is one.
    fn end_toolbar_drag(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.top_toolbar.is_dragging() {
            return false;
        }
        if self.top_toolbar.mouse_up() {
            self.save_top_toolbar_offset();
        }
        cx.notify();
        true
    }

    /// The left button of a press on the canvas came up at `p` in the image.
    fn end_press(&mut self, p: sharex_annotate::Point, modifiers: sharex_annotate::Modifiers, window: &mut Window, cx: &mut Context<Self>) {
        self.pointer_down = false;
        let tool = self.editor.tool;
        let changes = self.editor.release(p, modifiers);
        self.apply(changes | Changes::SELECTION, window, cx);
        if changes.image {
            match tool {
                EditorTool::Crop => self.notify_size(sharex_icons::image_editor::CROP, tr(s::MainViewModel_ImageCropped), cx),
                EditorTool::CutOut => self.notify_size(sharex_icons::image_editor::CUT_OUT, tr(s::MainViewModel_ImageCutOut), cx),
                _ => {}
            }
        }
        // A shape drawn, moved or resized past the image edge grows the canvas (`ScheduleAutoExpandCanvas`).
        if changes.content && !changes.image && self.editor.editing_text().is_none() {
            self.auto_expand_selected(window, cx);
        }
    }

    /// The scroll bar of `axis`, when the content overflows along it.
    fn scroll_bar(&self, axis: Axis) -> Option<Bar> {
        Bar::new(axis, self.placement.host, self.content_size(), self.scroll)
    }

    fn scroll_bar_at(&self, p: Point<Pixels>) -> Option<Bar> {
        Bar::both(self.placement.host, self.content_size(), self.scroll).into_iter().flatten().find(|b| b.contains(p))
    }

    fn axis_scroll(&self, axis: Axis) -> f32 {
        match axis {
            Axis::Horizontal => self.scroll.x,
            Axis::Vertical => self.scroll.y,
        }
    }

    fn set_axis_scroll(&mut self, axis: Axis, value: f32, cx: &mut Context<Self>) {
        let (scroll, overdrag) = match axis {
            Axis::Horizontal => (&mut self.scroll.x, &mut self.overdrag.x),
            Axis::Vertical => (&mut self.scroll.y, &mut self.overdrag.y),
        };
        if *scroll != value || *overdrag != 0.0 {
            (*scroll, *overdrag) = (value, 0.0);
            self.layer_dirty = true;
            cx.notify();
        }
    }

    /// A left press on a scroll bar: the thumb drags, the track pages and the end buttons step, repeating while held.
    fn scroll_bar_mouse_down(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(bar) = self.scroll_bar_at(e.position) else {
            return false;
        };
        let part = bar.part_at(e.position);
        self.scroll_press_id += 1;
        let id = self.scroll_press_id;
        let scroll = self.axis_scroll(bar.axis);
        self.scroll_press = Some(ScrollPress { axis: bar.axis, part, origin: e.position, scroll, pointer: e.position, id });
        self.scroll_hover = Some(bar.axis);
        self.hover_point = None;
        if part != Part::Thumb {
            self.set_axis_scroll(bar.axis, bar.step(part, scroll), cx);
            // `RepeatButton`: a 400ms delay, then a step every 50ms while held.
            cx.spawn(async move |this, cx| {
                let mut delay = 400;
                loop {
                    cx.background_executor().timer(std::time::Duration::from_millis(delay)).await;
                    delay = 50;
                    let held = this.update(cx, |v, cx| {
                        let Some(press) = v.scroll_press.filter(|p| p.id == id) else {
                            return false;
                        };
                        if let Some(bar) = v.scroll_bar(press.axis)
                            && bar.repeats(press.part, press.pointer)
                        {
                            let next = bar.step(press.part, v.axis_scroll(press.axis));
                            v.set_axis_scroll(press.axis, next, cx);
                        }
                        true
                    });
                    if !matches!(held, Ok(true)) {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.notify();
        true
    }

    /// Drags the pressed thumb, and expands the bar under the pointer.
    fn scroll_bar_mouse_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        // A release the canvas did not see (outside the window) ends the press.
        if self.scroll_press.is_some() && e.pressed_button != Some(MouseButton::Left) {
            self.scroll_press = None;
            cx.notify();
        }
        if let Some(press) = &mut self.scroll_press {
            press.pointer = e.position;
            let press = *press;
            if press.part == Part::Thumb
                && let Some(bar) = self.scroll_bar(press.axis)
            {
                let value = bar.drag(press.scroll, press.origin, e.position);
                self.set_axis_scroll(press.axis, value, cx);
            }
            return true;
        }
        let idle = e.pressed_button.is_none() && self.panning.is_none();
        let over = if idle { self.scroll_bar_at(e.position).map(|b| b.axis) } else { None };
        if over != self.scroll_hover {
            self.scroll_hover = over;
            cx.notify();
        }
        if over.is_some() && self.hover_point.take().is_some() {
            cx.notify();
        }
        over.is_some()
    }

    fn on_scroll(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) {
        let (dx, dy) = match e.delta {
            ScrollDelta::Pixels(p) => (f32::from(p.x), f32::from(p.y)),
            ScrollDelta::Lines(l) => (l.x * 48.0, l.y * 48.0),
            ScrollDelta::Pages(p) => (p.x * 144.0, p.y * 144.0),
        };
        if e.modifiers.control || e.modifiers.platform {
            match sharex_ui::wheel::step(e.delta, e.modifiers.shift) {
                0 => {}
                step => self.step_zoom(step > 0, Some(e.position), cx),
            }
            return;
        }
        let (dx, dy) = if e.modifiers.shift && dx == 0.0 { (dy, 0.0) } else { (dx, dy) };
        let host = self.placement.host;
        let (place, (h, v)) = (self.content_place(host), self.spans(host));
        self.place_content(Point { x: h.wheel(place.x, dx), y: v.wheel(place.y, dy) }, host);
        self.layer_dirty = true;
        cx.notify();
    }

    /// A trackpad pinch (#1522, macOS's magnify gesture): zooms by its magnification around its centre, as Ctrl +
    /// wheel zooms around the pointer.
    fn on_pinch(&mut self, e: &gpui::PinchEvent, cx: &mut Context<Self>) {
        let zoom = sharex_ui::wheel::pinch_zoom(f64::from(self.zoom), e.delta) as f32;
        self.set_zoom(zoom, Some(e.position), cx);
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // The exit confirmation takes the keys while it is open: Y and N answer it (`ConfirmationDialogView.OnTopLevelKeyDown`),
        // with Shift or no modifier, and Escape keeps editing. It answers once: the answer closes it, and a held key's
        // repeats answer nothing. Other keys don't reach the editor behind it.
        if matches!(self.modal, Some(Modal::ConfirmExit)) {
            let k = &e.keystroke;
            let m = &k.modifiers;
            if k.key == "escape" {
                self.close_modal(cx);
            } else if !(m.control || m.alt || m.platform || m.function) && !e.is_held {
                let answer = crate::overlays::exit_answer_for_key(&k.key, k.key_char.as_deref(), tr(s::ConfirmationDialogView_Yes), tr(s::ConfirmationDialogView_No));
                if let Some(answer) = answer {
                    self.answer_exit(answer, window, cx);
                }
            }
            return;
        }
        // The effect browser and panel: Escape closes or cancels; keys typed into their boxes are not hotkeys.
        if self.effects_key(e.keystroke.key.as_str(), window, cx) || self.effects_typing(window, cx) {
            return;
        }
        // Undo and redo wait until the effect is applied or cancelled: the preview is not in the history.
        let m = &e.keystroke.modifiers;
        if self.effect_panel_open() && (m.control || m.platform) && matches!(e.keystroke.key.as_str(), "z" | "y") {
            return;
        }
        // The canvas size tool: keys typed into its fill color field are not hotkeys; Enter applies, Escape cancels.
        if self.canvas_resize.is_some() {
            if self.canvas_fill_typing(window, cx) && e.keystroke.key != "escape" {
                return;
            }
            // Escape closes the color picker first.
            if e.keystroke.key == "escape" && self.close_canvas_fill_picker(cx) {
                return;
            }
            match e.keystroke.key.as_str() {
                "enter" => return self.confirm_canvas_size(window, cx),
                "escape" => return self.cancel_canvas_size(cx),
                _ => {}
            }
        }
        // Keys typed into the color picker's hex field are not hotkeys; Escape still closes the popup.
        if toolbar::is_typing_color(self, window, cx) && e.keystroke.key != "escape" {
            return;
        }
        // The Background panel's color picker: keys typed into its hex field are not hotkeys; Escape closes it.
        if e.keystroke.key == "escape" {
            if self.modal.is_none() && self.close_background_picker(cx) {
                return;
            }
        } else if self.background_typing(window, cx) {
            return;
        }
        // The start screen: keys go to its URL box; Enter loads the URL, Escape closes the screen.
        if matches!(self.modal, Some(Modal::StartScreen(_))) {
            match e.keystroke.key.as_str() {
                "enter" => self.start_enter(window, cx),
                "escape" => self.close_modal(cx),
                _ => {}
            }
            return;
        }
        // The New image dialog: keys go to its fields; Enter creates the image, Escape closes it.
        if matches!(self.modal, Some(Modal::NewImage(_))) {
            match e.keystroke.key.as_str() {
                "enter" => self.create_new_image(window, cx),
                "escape" if self.close_new_image_picker(cx) => {}
                "escape" => self.close_modal(cx),
                _ => {}
            }
            return;
        }
        // The emoji picker takes the keys while it is open; Escape closes it.
        if matches!(self.modal, Some(Modal::Emoji { .. })) && e.keystroke.key != "escape" {
            return;
        }
        // Nothing behind the Insert image dialog is edited while it asks; Escape closes it.
        if matches!(self.modal, Some(Modal::InsertImage { .. })) && e.keystroke.key != "escape" {
            return;
        }
        // Keys typed into a text box are not editor hotkeys; Escape ends the edit.
        if self.text_box.is_some() {
            if e.keystroke.key == "escape" {
                self.commit_text(window, cx);
            }
            return;
        }
        let k = &e.keystroke;
        let ctrl = k.modifiers.control || k.modifiers.platform;
        let shift = k.modifiers.shift;
        let key = sharex_ui::keys::key_name(k);
        if key == "escape" && self.popup.is_none() && std::mem::take(&mut self.tool_options.open) {
            cx.notify();
            return;
        }
        // A tool's own hotkey goes before the editor's shortcuts, all but the keys that act on the selection.
        let reserved = crate::shortcuts::edits_selection(key) || matches!(key, "escape" | "enter");
        if self.modal.is_none() && !reserved && self.try_toolbar_hotkey(k, window, cx) {
            return;
        }
        if self.modal.is_none() && crate::shortcuts::annotation_shortcut(self, k, window, cx) {
            if matches!(key, "up" | "down" | "left" | "right") {
                self.auto_expand_selected(window, cx);
            }
            return;
        }
        let changes = match (ctrl, shift, key) {
            (true, false, "c") => {
                self.copy_to_clipboard(window, cx);
                Changes::NONE
            }
            (true, true, "f") => {
                self.flatten_image(window, cx);
                Changes::NONE
            }
            (true, false, "s") => {
                self.save(false, window, cx);
                Changes::NONE
            }
            (true, true, "s") => {
                self.save(true, window, cx);
                Changes::NONE
            }
            (true, false, "n") => {
                self.open_new_image_dialog(window, cx);
                Changes::NONE
            }
            (true, false, "o") => {
                self.open(window, cx);
                Changes::NONE
            }
            (true, false, "p") => {
                self.hand_to_host(crate::file_menu::HostAction::Pin, window, cx);
                Changes::NONE
            }
            (true, true, "p") => {
                self.hand_to_host(crate::file_menu::HostAction::Print, window, cx);
                Changes::NONE
            }
            (true, false, "u") => {
                self.hand_to_host(crate::file_menu::HostAction::Upload, window, cx);
                Changes::NONE
            }
            (true, false, "h") => {
                self.toolbars_hidden = !self.toolbars_hidden;
                cx.notify();
                Changes::NONE
            }
            (true, false, "0") => {
                self.zoom_to_fit(window, cx);
                Changes::NONE
            }
            (true, false, "+") | (true, false, "=") => {
                self.step_zoom(true, None, cx);
                Changes::NONE
            }
            (true, false, "-") => {
                self.step_zoom(false, None, cx);
                Changes::NONE
            }
            (false, false, "enter") if self.shows_task_buttons() && self.editor.pending_crop.is_none() && self.modal.is_none() && self.context_menu.is_none() => {
                self.continue_task(window, cx);
                Changes::NONE
            }
            (false, false, "escape") if self.task.is_some() && !self.editor.is_interacting() && self.editor.pending_crop.is_none() && self.editor.selected().is_none() && self.popup.is_none() && self.modal.is_none() && self.context_menu.is_none() => {
                self.request_close(window, cx);
                Changes::NONE
            }
            (false, false, "enter") => {
                self.confirm_crop(window, cx);
                Changes::NONE
            }
            (false, false, "escape") if self.modal.is_some() || self.context_menu.is_some() => {
                self.modal = None;
                self.context_menu = None;
                cx.notify();
                Changes::NONE
            }
            (false, false, "escape") => {
                let (handled, changes) = self.editor.escape();
                if !handled && self.popup.is_none() {
                    self.request_close(window, cx);
                    return;
                }
                self.popup = None;
                changes
            }
            _ => {
                if self.modal.is_none() {
                    self.try_toolbar_hotkey(k, window, cx);
                }
                Changes::NONE
            }
        };
        self.apply(changes, window, cx);
    }

    // ----- commands -----

    /// Crops the image to the pending crop (its button, Enter or a double click in it) and says so.
    fn confirm_crop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let changes = self.editor.confirm_crop();
        self.apply(changes, window, cx);
        if changes.image {
            self.notify_size(sharex_icons::image_editor::CROP, tr(s::MainViewModel_ImageCropped), cx);
        }
    }

    /// `Copy`: the image to the clipboard, by the host's copy when it gives one (`HasHostCopyHandler`, as the rest of
    /// ShareX copies images), then the notification and, with Auto close editor on task, the editor closes. When it can't
    /// be copied the notification says that, and the editor stays open.
    pub fn copy_to_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.copy_exported(cx) {
            self.notify(None, tr(s::EditorView_FailedToCopyImageToClipboard), cx);
            return;
        }
        self.task_action_notification(sharex_icons::app::CLIPBOARD, tr(s::MainViewModel_ImageCopiedToClipboard), cx);
        self.close_after_task_action(window, cx);
    }

    /// Copies the image (`RequestCopyToClipboardAsync`), and says whether it did.
    fn copy_exported(&mut self, cx: &mut Context<Self>) -> bool {
        let image = self.exported();
        if let Some(copy) = self.config.services.copy.clone() {
            return copy(image, cx);
        }
        // The persistent process-wide handle, not a transient one: on Linux the copying process owns the clipboard
        // contents while its handle lives, and on Windows `copy_image` writes CF_DIB, PNG and HTML.
        sharex_core::clipboard::copy_image(&image).inspect_err(|e| log::error!("copy failed: {e}")).is_ok()
    }

    /// The image as it is needs no automatic copy: the blank one under the start screen (`HasPreviewImage` is false).
    pub(crate) fn skip_auto_copy(&mut self) {
        self.auto_copy_seen = Some((self.loads, self.editor.edit_count()));
    }

    /// "Auto copy image to clipboard" (`QueueAutoCopyImageToClipboard`): the image is copied as it opens and after each
    /// edit, once the edits pause, so a held key or a dragged slider doesn't copy it at every step.
    fn queue_auto_copy(&mut self, cx: &mut Context<Self>) {
        let state = (self.loads, self.editor.edit_count());
        if !self.editor.options.auto_copy_image_to_clipboard || self.auto_copy_seen == Some(state) {
            return;
        }
        self.auto_copy_seen = Some(state);
        self.auto_copy = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
            let _ = this.update(cx, |v, cx| v.finish_auto_copy(cx));
        }));
    }

    /// Makes the automatic copy that is still to come, if there is one.
    fn finish_auto_copy(&mut self, cx: &mut Context<Self>) {
        if self.auto_copy.take().is_some() {
            self.copy_exported(cx);
        }
    }

    /// Shows a toast for 2.4 seconds, kept open while hovered (`MainViewModel.ShowNotification`).
    pub(crate) fn notify(&mut self, icon: Option<&'static str>, text: &str, cx: &mut Context<Self>) {
        if !self.editor.options.show_notifications || text.trim().is_empty() {
            return;
        }
        self.notifications += 1;
        let version = self.notifications;
        self.notification = Some(Notification { icon, text: SharedString::from(text.to_string()), version });
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(2400)).await;
            loop {
                let hovered = this.update(cx, |v, _| v.notification.as_ref().map(|n| (n.version, v.notification_hovered)));
                match hovered {
                    Ok(Some((v, true))) if v == version => cx.background_executor().timer(std::time::Duration::from_millis(50)).await,
                    _ => break,
                }
            }
            let _ = this.update(cx, |v, cx| {
                if v.notification.as_ref().is_some_and(|n| n.version == version) {
                    v.notification = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// "Image opened." and the file path (`ShowOpenImageNotification`), after Open and Open recent.
    pub(crate) fn notify_opened(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        self.notify_path(sharex_icons::app::FOLDER_OPEN, tr(s::MainViewModel_ImageOpened), path, cx);
    }

    /// A toast with the file's path under `headline`.
    fn notify_path(&mut self, icon: &'static str, headline: &str, path: &std::path::Path, cx: &mut Context<Self>) {
        let path = tr(s::MainViewModel_FilePathFormat).replace("{0}", &path.display().to_string());
        self.notify(Some(icon), &format!("{headline}\n{path}"), cx);
    }

    pub(crate) fn notify_size(&mut self, icon: &'static str, headline: &str, cx: &mut Context<Self>) {
        let (w, h) = (self.editor.document.width(), self.editor.document.height());
        let size = tr(s::MainViewModel_SizeFormat).replace("{0}", &w.to_string()).replace("{1}", &h.to_string());
        self.notify(Some(icon), &format!("{headline}\n{size}"), cx);
    }

    pub(crate) fn apply_changes(&mut self, changes: Changes, window: &mut Window, cx: &mut Context<Self>) {
        ToolbarHost::apply(self, changes, window, cx);
    }

    /// Opens the context menu at `position` (`EditorView.OpenContextMenu`).
    fn open_context_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.popup = None;
        self.context_menu = Some(position);
        cx.notify();
    }

    pub fn flatten_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.document.annotations.is_empty() || self.editor.is_interacting() {
            return;
        }
        self.cancel_effect(window, cx);
        let flat = self.flattened();
        let changes = self.editor.flatten(flat);
        self.apply(changes, window, cx);
    }

    /// The Image tool: picks an image file and inserts it (`OnImageInsertionRequested`).
    pub fn insert_image_from_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        annotation_canvas::pick_image_file(window, cx, |v: &mut Self, image, path, window, cx| {
            v.insert_external_image(image, Some(path), window, cx)
        });
    }

    /// Inserts an image from outside (file, clipboard, drop), asking where to put it when
    /// `ShowInsertImageDialog` is on (`InsertExternalImageAsync`).
    pub fn insert_external_image(&mut self, image: image::RgbaImage, path: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.options.show_insert_image_dialog && self.config.show_file_menu {
            self.modal = Some(Modal::InsertImage { image, path });
            cx.notify();
        } else {
            self.insert_image_with(image, path, InsertPlacement::Center, window, cx);
        }
    }

    pub(crate) fn insert_image_with(&mut self, image: image::RgbaImage, path: Option<String>, placement: InsertPlacement, window: &mut Window, cx: &mut Context<Self>) {
        if placement != InsertPlacement::Center {
            // The canvas grows: around the image itself, not around an effect that was not applied.
            self.cancel_effect(window, cx);
        }
        let (cw, ch) = (self.editor.document.width() as i64, self.editor.document.height() as i64);
        let (w, h) = (image.width() as i64, image.height() as i64);
        let top_left = match placement {
            InsertPlacement::Center => {
                // Centered on the visible part of the canvas.
                let pl = self.placement;
                let c = pl.to_image(pl.host.center());
                let c = sharex_annotate::Point::new(c.x.clamp(0.0, cw as f32), c.y.clamp(0.0, ch as f32));
                sharex_annotate::Point::new(c.x - w as f32 / 2.0, c.y - h as f32 / 2.0)
            }
            InsertPlacement::CanvasExpandDown => {
                let changes = self.editor.resize_canvas(0, 0, (w - cw).max(0), h, Rgba8::TRANSPARENT);
                self.apply(changes, window, cx);
                sharex_annotate::Point::new(0.0, ch as f32)
            }
            InsertPlacement::CanvasExpandRight => {
                let changes = self.editor.resize_canvas(0, 0, w, (h - ch).max(0), Rgba8::TRANSPARENT);
                self.apply(changes, window, cx);
                sharex_annotate::Point::new(cw as f32, 0.0)
            }
        };
        let changes = self.editor.insert_image(image, top_left, EditorTool::Image, path);
        self.apply(changes, window, cx);
        self.notify(Some(sharex_icons::image_editor::IMAGE), tr(s::MainViewModel_ImageInserted), cx);
    }

    /// Opens the emoji picker (`ShowEmojiPickerDialog`): the chosen emoji replaces the emoji of `replace`, or is
    /// inserted. Nothing happens while another dialog is open.
    pub fn open_emoji_picker(&mut self, replace: Option<uuid::Uuid>, window: &mut Window, cx: &mut Context<Self>) {
        use crate::emoji_picker::{EmojiPicker, EmojiPickerEvent};
        if self.modal.is_some() {
            return;
        }
        self.popup = None;
        let picker = cx.new(|cx| EmojiPicker::new(window, cx));
        let subscription = cx.subscribe_in(&picker, window, |this: &mut Self, _, e: &EmojiPickerEvent, window, cx| {
            let Some(Modal::Emoji { replace, .. }) = this.modal.take() else { return };
            if let EmojiPickerEvent::Selected { unicode, name } = e {
                match replace {
                    Some(id) => {
                        let changes = this.editor.replace_emoji(id, unicode, name);
                        this.apply(changes, window, cx);
                    }
                    None => this.insert_emoji(unicode, name, window, cx),
                }
            }
            window.focus(&this.focus, cx);
            cx.notify();
        });
        self.modal = Some(Modal::Emoji { picker, replace, _subscription: subscription });
        cx.notify();
    }

    /// Inserts an emoji at the center of the visible canvas and selects it (`InsertEmojiAnnotation`).
    fn insert_emoji(&mut self, unicode: &str, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let pl = self.placement;
        let center = pl.to_image(pl.host.center());
        let changes = self.editor.insert_emoji(unicode, name, center);
        self.apply(changes, window, cx);
    }

    /// Files dropped on the editor: the first image, read off the UI thread, is inserted.
    fn on_drop_paths(&mut self, paths: &gpui::ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        let paths = paths.paths().to_vec();
        let Some(first) = paths.first().cloned() else { return };
        let decoded = sharex_ui::large_stack::spawn_opt("editor-dropped-image", move || {
            paths.into_iter().find_map(|path| match sharex_imaging::load_image(&path) {
                Ok(image) => Some((image, path)),
                Err(e) => {
                    log::warn!("cannot open the dropped file {}: {e:#}", path.display());
                    None
                }
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            let decoded = decoded.await;
            let _ = this.update_in(cx, |v, window, cx| match decoded {
                Some((image, path)) => v.insert_external_image(image, Some(path.to_string_lossy().into_owned()), window, cx),
                None => v.image_unreadable(&first, cx),
            });
        })
        .detach();
    }

    pub fn save(&mut self, save_as: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.save_then(save_as, false, window, cx);
    }

    /// Saves, asking where first when there is no file, and closes the editor after a successful save when `close`
    /// is set (the exit confirmation's Yes, `SaveAndCloseAfterConfirmationAsync`).
    pub(crate) fn save_then_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_then(false, true, window, cx);
    }

    fn save_then(&mut self, save_as: bool, close: bool, window: &mut Window, cx: &mut Context<Self>) {
        // `HasHostSaveHandler`: the host saves, to the file or, without one, a new file in its screenshots folder.
        // After a Save or Save as the user asked for (not the exit confirmation's, `close`), the editor closes with Auto
        // close editor on task, also when nothing was saved (`CloseAfterTaskActionIfEnabled`). Unlike in C#, it stays
        // open when the save failed: what was drawn would be lost.
        if !save_as && let Some(save) = self.config.services.save.clone() {
            if self.saving {
                return;
            }
            self.saving = true;
            // The edits made while it saves are still unsaved.
            let edits = (self.loads, self.editor.edit_count());
            let this = cx.entity().downgrade();
            let handle = window.window_handle();
            let done = Box::new(move |outcome: SaveOutcome, cx: &mut App| {
                let _ = handle.update(cx, |_, window, cx| {
                    this.update(cx, |v, cx| {
                        v.saving = false;
                        let (was_saved, failed) = (matches!(outcome, SaveOutcome::Saved(_)), outcome == SaveOutcome::Failed);
                        if let SaveOutcome::Saved(path) = outcome {
                            v.saved_to(path, edits, window, cx);
                        }
                        match close {
                            // Another image was opened while this one was saving: it isn't closed with it.
                            _ if edits.0 != v.loads || failed => {}
                            // What was edited meanwhile isn't saved: the editor stays open with it.
                            true if was_saved && !v.is_dirty() => v.close_now(window, cx),
                            true => {}
                            false => v.close_after_task_action(window, cx),
                        }
                    })
                });
            });
            save(self.exported(), self.file_path.clone(), done, cx);
            return;
        }
        // `HasHostSaveAsHandler`: the host asks where, in its own save dialog.
        if save_as && let Some(save_as) = self.config.services.save_as.clone() {
            let edits = (self.loads, self.editor.edit_count());
            let this = cx.entity().downgrade();
            let handle = window.window_handle();
            let done = Box::new(move |outcome: SaveOutcome, cx: &mut App| {
                let _ = handle.update(cx, |_, window, cx| {
                    this.update(cx, |v, cx| {
                        let failed = outcome == SaveOutcome::Failed;
                        if let SaveOutcome::Saved(path) = outcome {
                            v.saved_to(path, edits, window, cx);
                        }
                        if edits.0 == v.loads && !failed {
                            v.close_after_task_action(window, cx);
                        }
                    })
                });
            });
            save_as(self.exported(), self.file_path.clone(), done, cx);
            return;
        }
        let target = if save_as { None } else { self.file_path.clone() };
        match target {
            Some(path) => {
                let saved = self.write_to(path, cx);
                match close {
                    // The editor stays open with the image that wasn't saved.
                    _ if !saved => {}
                    true => self.close_now(window, cx),
                    false => self.close_after_task_action(window, cx),
                }
            }
            None => {
                let dir = self.file_path.as_ref().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_else(std::env::temp_dir);
                let name = self.file_path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "image.png".into());
                // `FileTypeChoices`: PNG, JPEG and WebP.
                let types = [
                    sharex_ui::save_dialog::FileType::new("PNG", &["png"]),
                    sharex_ui::save_dialog::FileType::new("JPEG", &["jpg", "jpeg"]),
                    sharex_ui::save_dialog::FileType::new("WebP", &["webp"]),
                ];
                let receiver = sharex_ui::save_dialog::prompt_for_new_path(&dir, Some(&name), &types, cx);
                cx.spawn_in(window, async move |this, cx| {
                    let chosen = receiver.await.ok().and_then(Result::ok).flatten();
                    let _ = this.update_in(cx, |v, window, cx| {
                        let mut saved = false;
                        if let Some(path) = chosen {
                            saved = v.write_to(path.clone(), cx);
                            if saved {
                                v.file_path = Some(path);
                                window.set_window_title(&v.title());
                                cx.notify();
                            }
                        }
                        match close {
                            _ if !saved => {}
                            true => v.close_now(window, cx),
                            false => v.close_after_task_action(window, cx),
                        }
                    });
                })
                .detach();
            }
        }
    }

    /// The host saved the image, as it was at `loads` and edit count `edits`, to `path`: it is the editor's file now,
    /// with nothing left unsaved but later edits (`vm.ImageFilePath = savedPath; vm.IsDirty = false`), and
    /// `ShowSaveNotification` says where. An image opened while the last one was saving keeps its own file.
    fn saved_to(&mut self, path: PathBuf, (loads, edits): (u64, u64), window: &mut Window, cx: &mut Context<Self>) {
        self.saved_notification(&path, cx);
        if loads != self.loads {
            return;
        }
        self.saved_edits = edits;
        self.file_path = Some(path);
        window.set_window_title(&self.title());
        cx.notify();
    }

    /// `ShowSaveNotification`: "Image saved to file" and the path, unless the editor closes after the action.
    fn saved_notification(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        if !self.editor.options.auto_close_editor_on_task {
            self.notify_path(sharex_icons::app::SAVE, tr(s::MainViewModel_ImageSavedToFile), path, cx);
        }
    }

    fn write_to(&mut self, path: PathBuf, cx: &mut Context<Self>) -> bool {
        let image = self.exported();
        let result = sharex_imaging::save_image(&image, &path);
        match result {
            Ok(()) => {
                self.saved_edits = self.editor.edit_count();
                self.saved_notification(&path, cx);
                true
            }
            Err(e) => {
                log::error!("save failed: {e:#}");
                self.notify(None, &tr(s::EditorView_FailedToSaveImageFileFormat).replace("{0}", &path.display().to_string()), cx);
                false
            }
        }
    }

    /// Whether there are changes since the image was opened or saved (`IsDirty`).
    pub fn is_dirty(&self) -> bool {
        self.editor.edit_count() != self.saved_edits
    }

    /// Closes the editor, asking first about unsaved changes when `ShowExitConfirmation` is on (`RequestClose`).
    pub fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal.is_some() {
            return;
        }
        self.commit_text(window, cx);
        if self.editor.options.show_exit_confirmation && self.is_dirty() {
            self.open_exit_confirmation(window, cx);
        } else {
            self.close_now(window, cx);
        }
    }

    /// Closes the open dialog, changing nothing.
    pub(crate) fn close_modal(&mut self, cx: &mut Context<Self>) {
        self.modal = None;
        cx.notify();
    }

    /// Opens the exit confirmation. It takes the keyboard from any box or popup, as C#'s takes it for its Yes button,
    /// so Y and N reach it.
    fn open_exit_confirmation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        self.modal = Some(Modal::ConfirmExit);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Whether closing the window asks about unsaved changes first. A text being typed is one before it is committed.
    pub fn asks_to_close(&self) -> bool {
        !self.close_confirmed && self.editor.options.show_exit_confirmation && (self.is_dirty() || self.text_box.is_some())
    }

    /// Whether the window may close now (its close button); otherwise the exit confirmation opens.
    pub fn should_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // The title bar's button doesn't take the keyboard from the text box, which would commit it.
        self.commit_text(window, cx);
        if !self.asks_to_close() {
            self.hand_back_options(window, cx);
            return true;
        }
        if self.modal.is_none() {
            self.open_exit_confirmation(window, cx);
        }
        false
    }

    /// Closes the window without asking; a task editor cancels its task.
    pub(crate) fn close_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_confirmed = true;
        self.hand_back_options(window, cx);
        self.modal = None;
        if self.task.is_some() {
            self.finish_task(false, window, cx);
        } else {
            window.remove_window();
        }
    }

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = annotation_canvas::pick_image(tr(s::EditorView_OpenImage), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Some(path) = receiver.await {
                let _ = this.update_in(cx, |v, window, cx| v.open_file(path, window, cx));
            }
        })
        .detach();
    }

    pub fn load(&mut self, image: image::RgbaImage, path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        // The effect panel and the canvas size tool are open on the old image. Closing the tool restores the zoom, so
        // it goes before the new image sets its own.
        self.effects.session = None;
        self.cancel_canvas_size(cx);
        let options = self.editor.options.clone();
        let tool = self.editor.tool;
        self.editor = new_editor(image, options);
        self.loads += 1;
        self.asked += 1;
        self.saved_edits = self.editor.edit_count();
        if let Some(p) = &path {
            self.remember_recent(p);
        }
        self.editor.set_tool(tool);
        self.file_path = path;
        self.zoom = 1.0;
        self.zoom_to_fit_pending = self.editor.options.zoom_to_fit_on_open;
        self.scroll = Point::default();
        self.overdrag = Point::default();
        self.layer_dirty = true;
        window.set_window_title(&self.title());
        // A window still waiting to size itself does it for the image it now shows (`HasPreviewImage` -> `QueueAutoSize`).
        self.queue_auto_size(AUTO_SIZE_TRIES, window, cx);
        cx.notify();
    }

    // ----- rendering -----

    fn ensure_tiles(&mut self) {
        let key = sharex_render::ImageKey::of(&self.editor.document.image);
        if key != self.tiles_key {
            self.stale.extend(self.tiles.drain(..).map(|t| t.image));
            self.tiles = surface::tiles(&self.editor.document.image);
            self.tiles_key = key;
            self.layer_dirty = true;
        }
    }

    /// Marks the annotation layers for drawing again when the canvas has moved since they were drawn: they are placed
    /// in window coordinates, and a side panel's transition moves the canvas on every frame (#1516).
    fn follow_canvas(&mut self, pl: Placement) {
        if self.layer_placement.replace(pl) == Some(pl) {
            return;
        }
        self.layer_dirty = true;
        // While a text is typed or a shape is dragged, the other shapes' layers are kept by a key that leaves the
        // window position out.
        if self.editor.editing_text().is_some() || self.editor.interacting_id().is_some() {
            self.layers.clear(&mut self.stale);
        }
    }

    /// Renders the annotations of the visible image area at device resolution.
    fn ensure_layer(&mut self, pl: Placement, window: &Window) {
        if !self.layer_dirty {
            return;
        }
        self.layer_dirty = false;
        if self.editor.document.annotations.is_empty() {
            self.layers.clear(&mut self.stale);
            return;
        }
        let scale = window.scale_factor();
        let (iw, ih) = (self.editor.document.width() as f32, self.editor.document.height() as f32);
        let image_bounds = Bounds::new(pl.origin, size(px(iw * pl.zoom), px(ih * pl.zoom)));
        let visible = image_bounds.intersect(&pl.host);
        if visible.size.width <= px(0.0) || visible.size.height <= px(0.0) {
            self.layers.clear(&mut self.stale);
            return;
        }
        // Device-pixel aligned layer rectangle.
        let dx0 = (f32::from(visible.origin.x) * scale).floor();
        let dy0 = (f32::from(visible.origin.y) * scale).floor();
        let dx1 = (f32::from(visible.origin.x + visible.size.width) * scale).ceil();
        let dy1 = (f32::from(visible.origin.y + visible.size.height) * scale).ceil();
        let (w, h) = ((dx1 - dx0) as u32, (dy1 - dy0) as u32);

        // Image pixel -> layer device pixel.
        let s = pl.zoom * scale;
        let ox = f32::from(pl.origin.x) * scale - dx0;
        let oy = f32::from(pl.origin.y) * scale - dy0;
        let view = View { transform: tiny_skia::Transform::from_row(s, 0.0, 0.0, s, ox, oy), scale: s };
        // The layers cover the visible image; only the part with something drawn is uploaded.
        let target = LayerTarget { width: w, height: h, view, origin: point(px(dx0 / scale), px(dy0 / scale)), scale };
        self.layers.update(&mut self.renderer, &self.editor, &mut self.effect_textures, &target, &mut self.stale);
        self.stale.extend(self.effect_textures.take_evicted());
    }

    fn canvas_frame(&self, p: sharex_theme::Palette) -> CanvasFrame {
        let over_crop_handle = self
            .hover_point
            .and_then(|ip| crop_handle_at(&self.editor.crop_handles(), self.placement.to_window(ip), self.placement));
        let cursor = if self.scroll_hover.is_some() || self.scroll_press.is_some() {
            CursorStyle::Arrow
        } else if self.panning.is_some() || annotation_canvas::dragging_shape(&self.editor) {
            CursorStyle::ClosedHand
        } else if let Some(c) = self.canvas_size_cursor() {
            c
        } else if let Some(h) = over_crop_handle {
            crop_cursor(h)
        } else {
            annotation_canvas::canvas_cursor(&self.editor, self.over_handle(), self.hovered_outline_index().is_some())
        };
        CanvasFrame {
            canvas_resize: self.canvas_size_paint(&p),
            background: self.background.layers.as_ref().map(|l| l.frame.clone()),
            palette: p,
            image_size: (self.editor.document.width() as f32, self.editor.document.height() as f32),
            tiles: self.tiles.iter().map(|t| (t.x, t.y, t.width, t.height, t.image.clone())).collect(),
            layers: self.layers.frame(),
            crop: self.editor.crop_rect(),
            crop_handles: self.editor.crop_handles(),
            region: self.editor.region_rect(),
            handles: self.editor.handles().into_iter().map(|(_, p)| p).collect(),
            hover: self.hover_outline(),
            cursor,
            content: self.content_size(),
            scroll: self.scroll,
            scroll_expanded: self.scroll_press.map(|p| p.axis).or(self.scroll_hover),
            scroll_pressed: self.scroll_press.filter(|p| p.part == Part::Thumb).map(|p| p.axis),
        }
    }
}

/// What the canvas paints, captured from the view so painting does not borrow it.
struct CanvasFrame {
    palette: sharex_theme::Palette,
    image_size: (f32, f32),
    tiles: Vec<(u32, u32, u32, u32, Arc<RenderImage>)>,
    layers: LayersFrame,
    crop: Option<sharex_annotate::Rect>,
    crop_handles: Vec<(CropHandle, sharex_annotate::Point)>,
    canvas_resize: Option<crate::canvas_size::CanvasResizePaint>,
    /// The Background panel's frame.
    background: Option<crate::background_panel::FramePaint>,
    region: Option<(EditorTool, sharex_annotate::Rect)>,
    handles: Vec<sharex_annotate::Point>,
    hover: Option<HoverOutline>,
    cursor: CursorStyle,
    content: (f32, f32),
    scroll: Point<f32>,
    /// The scroll bar shown expanded (hovered or pressed), and the one whose thumb is dragged.
    scroll_expanded: Option<Axis>,
    scroll_pressed: Option<Axis>,
}

impl CanvasFrame {
    fn paint(&self, pl: Placement, hitbox: &Hitbox, window: &mut Window) {
        let (iw, ih) = self.image_size;
        let image_bounds = Bounds::new(pl.origin, size(px(iw * pl.zoom), px(ih * pl.zoom)));
        let clip = pl.host;

        // The Background panel's frame: under the image, the image clipped to its viewport, and the frame again on top.
        let frame = self.background.as_ref().map(|f| (f, f.bounds(pl.origin, pl.zoom).1));
        window.with_content_mask(Some(gpui::ContentMask { bounds: clip }), |window| {
            if let Some((f, _)) = &frame {
                f.paint_under(pl.origin, pl.zoom, window);
            }
        });
        let image_clip = frame.as_ref().map_or(clip, |(_, vp)| vp.intersect(&clip));
        window.with_content_mask(Some(gpui::ContentMask { bounds: image_clip }), |window| {
            if frame.is_none() {
                self.paint_checker(image_bounds, clip, pl.zoom, window);
            }

            // The image.
            let image_tiles: Vec<_> = self
                .tiles
                .iter()
                .map(|(tx, ty, tw, th, image)| {
                    let b = Bounds::new(
                        point(pl.origin.x + px(*tx as f32 * pl.zoom), pl.origin.y + px(*ty as f32 * pl.zoom)),
                        size(px(*tw as f32 * pl.zoom), px(*th as f32 * pl.zoom)),
                    );
                    (b, image.clone())
                })
                .collect();
            for (b, image) in &image_tiles {
                if b.intersects(&clip) {
                    let _ = window.paint_image(*b, *b, Corners::default(), image.clone(), 0, false);
                }
            }

            // Annotations.
            self.layers.paint(window, |p| pl.to_window(p), &image_tiles);
        });
        if let Some((f, _)) = &frame {
            window.with_content_mask(Some(gpui::ContentMask { bounds: clip }), |window| f.paint_over(pl.origin, pl.zoom, window));
        }

        self.paint_scroll_bars(pl, window);

        if let Some(r) = self.crop {
            paint_crop(r, &self.crop_handles, (iw, ih), pl, window);
        }

        if let Some(c) = &self.canvas_resize {
            crate::canvas_size::paint(c, (iw, ih), |p| pl.to_window(p), pl.zoom, window);
        }

        if let Some((tool, r)) = self.region {
            let bounds = Bounds::from_corners(pl.to_window(r.top_left()), pl.to_window(r.bottom_right()));
            annotation_canvas::paint_tool_region(tool, bounds, pl.zoom.max(1.0), window);
        }

        if let Some(h) = &self.hover {
            h.paint(window);
        }

        for ip in &self.handles {
            annotation_canvas::paint_handle(pl.to_window(*ip), window);
        }

        window.set_cursor_style(self.cursor, hitbox);
    }

    /// The checkered background (30px tiles of 15px squares, scaled with the zoom) and its 1px border.
    fn paint_checker(&self, image_bounds: Bounds<Pixels>, clip: Bounds<Pixels>, zoom: f32, window: &mut Window) {
        let p = &self.palette;
        let visible = image_bounds.intersect(&clip);
        window.paint_quad(fill(image_bounds, hsla(p.checker_base)));
        let cell = 15.0 * zoom;
        if cell >= 1.0 {
            let x0 = ((f32::from(visible.origin.x - image_bounds.origin.x)) / cell).floor() as i32;
            let y0 = ((f32::from(visible.origin.y - image_bounds.origin.y)) / cell).floor() as i32;
            let x1 = ((f32::from(visible.origin.x + visible.size.width - image_bounds.origin.x)) / cell).ceil() as i32;
            let y1 = ((f32::from(visible.origin.y + visible.size.height - image_bounds.origin.y)) / cell).ceil() as i32;
            for y in y0.max(0)..y1 {
                for x in x0.max(0)..x1 {
                    if (x + y) % 2 == 0 {
                        let b = Bounds::new(
                            point(image_bounds.origin.x + px(x as f32 * cell), image_bounds.origin.y + px(y as f32 * cell)),
                            size(px(cell), px(cell)),
                        )
                        .intersect(&image_bounds);
                        window.paint_quad(fill(b, hsla(p.checker_alt)));
                    }
                }
            }
        }
        window.paint_quad(gpui::quad(image_bounds, Corners::default(), gpui::transparent_black(), Edges::all(px(1.0)), hsla(p.border), BorderStyle::Solid));
    }

    /// Fluent's overlay scroll bars, thicker to be easier to press: a 6px `#858585` thumb, 2px from the edge, on a track
    /// inset 17px at both ends; the bar under the pointer expands to a 10px thumb with arrow buttons.
    fn paint_scroll_bars(&self, pl: Placement, window: &mut Window) {
        let p = &self.palette;
        for bar in Bar::both(pl.host, self.content, self.scroll).into_iter().flatten() {
            let expanded = self.scroll_expanded == Some(bar.axis);
            let thumb = if self.scroll_pressed == Some(bar.axis) { hsla(p.text_secondary) } else { hsla(Rgba8::rgb(0x858585)) };
            bar.paint(expanded, hsla(p.background_panel), thumb, window);
        }
    }
}

impl EditorView {
    fn bottom_toolbar(&mut self, viewport: gpui::Size<Pixels>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = Theme::get(cx).palette.clone();
        let zoom_text = format!("{} %", (self.zoom * 100.0).round() as i32);
        let zoom_open = self.popup == Some(Popup::Zoom);
        let m = ToolbarHost::toolbar_metrics(self);
        // `Border#BottomToolbarHost`, and `.compact`.
        let sized = |normal: f32, compact: f32| px(if m.compact { compact } else { normal });
        // They keep their background, unlike the compact top toolbar's.
        let button = |b: IconButton| b.size(m.button()).icon_size(m.icon());
        let mut zoom = div().relative().child(
            DropdownButton::new(
                "zoom",
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .child(div().mr(sized(6.0, 4.0)).child(icon(sharex_icons::app::ZOOM_IN, m.icon(), p.text_secondary)))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .justify_center()
                            .text_size(px(12.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(hsla(p.text_secondary))
                            .child(zoom_text),
                    ),
            )
            .stretch()
            .chevron_margin(8.0, 4.0)
            .height(m.button())
            .min_width(if m.compact { 0.0 } else { 80.0 })
            .compact(m.compact)
            .open(zoom_open)
            .tooltip(sharex_ui::keys::shortcut_text(tr(s::EditorView_ZoomCtrlWheel)).into_owned())
            .on_click(cx.listener(|v, _, _, cx| v.toggle_popup(Popup::Zoom, cx))),
        );
        if zoom_open {
            // `ZoomPickerDropdown`'s popup: 32px buttons with centered 12px SemiBold text, a separator (margin 4,4) and Zoom
            // to Fit, above the button. ShareX adds 6px under Zoom to Fit; it is left out so the bottom matches the top.
            // Rows show the hover of the other pickers (`picker-button`), where ShareX's `transparent-button` shows none.
            let entity = cx.entity();
            let hover = hsla(p.control_background_disabled);
            let item = |id: gpui::ElementId, text: String| {
                sharex_ui::a11y::button(div().id(id), text.clone())
                    .h(px(32.0))
                    .min_w(px(60.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(hsla(p.text_secondary))
                    .rounded(px(4.0))
                    .hover(move |s| s.bg(hover))
                    .child(text)
            };
            let mut list = div().flex().flex_col();
            for (i, z) in ZOOM_LEVELS.iter().copied().enumerate() {
                list = list.child(item(("zoom-level", i).into(), format!("{} %", (z * 100.0) as i32)).on_click(cx.listener(move |v, _, _, cx| {
                    v.popup = None;
                    v.set_zoom(z, None, cx);
                })));
            }
            list = list.child(div().mx(px(4.0)).my(px(4.0)).h(px(1.0)).bg(hsla(p.separator)));
            list = list.child(item("zoom-fit".into(), tr(s::ZoomPickerDropdown_ZoomtoFit).to_string()).on_click(cx.listener(|v, _, window, cx| {
                v.popup = None;
                v.zoom_to_fit(window, cx);
            })));
            // `IsLightDismissEnabled`: a press outside only closes the picker; the layer under it takes the press.
            let close = entity.downgrade();
            zoom = zoom.child(sharex_ui::dismiss::window_layer("zoom-dismiss", sharex_ui::dismiss::Kind::Popup, 0, viewport, move |_, cx| {
                let _ = close.update(cx, |v, cx| v.set_popup(None, cx));
            }));
            let content = div()
                .relative()
                .child(div().id("zoom-popup").occlude().bg(hsla(p.control_background)).border_1().border_color(hsla(p.border)).rounded(px(4.0)).p(px(8.0)).child(list))
                // `popup-surface zoom-upward`: fades in while it rises 8px over 0.18 s.
                .with_animation("zoom-popup-open", gpui::Animation::new(std::time::Duration::from_millis(180)).with_easing(gpui::ease_out_quint()), |d, t| {
                    d.top(px(8.0 - 8.0 * t)).opacity(t)
                });
            zoom = zoom.child(Hanging::above(m.button(), Align::Center).place(content, popup));
        }

        // The background and border are a layer under the buttons, not the row's own: GPUI paints a border over the
        // children, and the round Continue button sticks out above the toolbar (Avalonia's `Border` draws under it).
        div()
            .id("bottom-toolbar")
            .occlude()
            .relative()
            .flex()
            .flex_row()
            .gap(sized(4.0, 1.0))
            .p(sized(5.0, 3.0))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(hsla(p.background_toolbar))
                    .border_1()
                    .border_color(hsla(p.border))
                    .rounded_tl(sized(4.0, 3.0))
                    .rounded_tr(sized(4.0, 3.0)),
            )
            .child(zoom)
            .child(div().flex().items_center().mx(sized(4.0, 2.0)).h(sized(38.0, 28.0)).child(v_separator(&p).h(sized(38.0, 22.0))))
            .children(self.shows_task_buttons().then(|| task_buttons(self.task.is_some(), m.compact, cx)))
            .child(button(IconButton::new("copy", sharex_icons::app::CLIPBOARD)).tooltip(sharex_ui::keys::shortcut_text(tr(s::EditorView_CopyimagetoclipboardCtrlC)).into_owned()).on_click(cx.listener(|v, _, window, cx| v.copy_to_clipboard(window, cx))))
            .child(button(IconButton::new("save", sharex_icons::app::SAVE)).tooltip(sharex_ui::keys::shortcut_text(tr(s::EditorView_SaveimageCtrlS)).into_owned()).on_click(cx.listener(|v, _, window, cx| v.save(false, window, cx))))
            .child(button(IconButton::new("save-as", sharex_icons::app::SAVE_AS)).tooltip(sharex_ui::keys::shortcut_text(tr(s::EditorView_SaveimageasEllipsisCtrlShiftS)).into_owned()).on_click(cx.listener(|v, _, window, cx| v.save(true, window, cx))))
            // Pin, print and upload are the host's (disabled in the standalone editor, as in ShareX).
            .child(button(IconButton::new("pin", sharex_icons::app::PIN)).disabled(self.config.services.pin.is_none()).tooltip(sharex_ui::keys::shortcut_text(tr(s::EditorView_PinimagetoscreenCtrlP)).into_owned()).on_click(cx.listener(|v, _, window, cx| v.hand_to_host(crate::file_menu::HostAction::Pin, window, cx))))
            .child(button(IconButton::new("print", sharex_icons::app::PRINTER)).disabled(self.config.services.print.is_none()).tooltip(sharex_ui::keys::shortcut_text(tr(s::EditorView_PrintimageEllipsisCtrlShiftP)).into_owned()).on_click(cx.listener(|v, _, window, cx| v.hand_to_host(crate::file_menu::HostAction::Print, window, cx))))
            .child(button(IconButton::new("upload", sharex_icons::app::CLOUD_UPLOAD)).disabled(self.config.services.upload.is_none()).tooltip(sharex_ui::keys::shortcut_text(tr(s::EditorView_UploadimageCtrlU)).into_owned()).on_click(cx.listener(|v, _, window, cx| v.hand_to_host(crate::file_menu::HostAction::Upload, window, cx))))
    }
}

impl ToolbarHost for EditorView {
    fn insert_pasted_image(&mut self, image: image::RgbaImage, path: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.insert_external_image(image, path, window, cx);
    }

    fn editor(&self) -> &Editor {
        &self.editor
    }

    fn editor_mut(&mut self) -> &mut Editor {
        &mut self.editor
    }

    fn image_unreadable(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        self.notify(None, &tr(s::EditorView_FailedToLoadImageFileFormat).replace("{0}", &path.display().to_string()), cx);
    }

    fn apply(&mut self, changes: Changes, window: &mut Window, cx: &mut Context<Self>) {
        // `OnActiveToolChanged` -> `RememberAnnotationToolIfEligible`: a tool change comes through here.
        if self.editor.tool != self.window_state.tool {
            self.window_state.tool = self.editor.tool;
            crate::window_state::remember_tool(&mut self.editor.options, self.editor.tool);
        }
        // The image changed from somewhere else (undo, a new image): the canvas size tool closes.
        if changes.image && self.canvas_resize.is_some() {
            self.cancel_canvas_size(cx);
        }
        if changes.any() {
            self.layer_dirty = true;
            // The image changed under the effect preview (undo, a new image): the effect panel closes.
            if changes.image && self.effects.session.as_ref().is_some_and(|s| !s.shows(&self.editor.document.image)) {
                self.effects.session = None;
            }
            if changes.content || changes.image {
                self.renderer.retain(&self.editor.document);
            }
            if changes.image {
                // The title shows the image size (`BuildWindowTitle` on `PreviewImage` changes).
                window.set_window_title(&self.title());
            }
            cx.notify();
        }
    }

    /// Only over the canvas or during a drag: with the pointer on a toolbar or in another window, the arrow keys leave
    /// it alone.
    fn move_pointer(&mut self, dx: i32, dy: i32, window: &Window) {
        // The test platform's windows are never hovered.
        let over_canvas = self.hover_point.is_some() && (cfg!(test) || window.is_window_hovered());
        if self.context_menu.is_some() || !(over_canvas || self.editor.is_interacting()) {
            return;
        }
        #[cfg(test)]
        tests::POINTER_MOVES.with_borrow_mut(|moves| moves.push((dx, dy)));
        #[cfg(not(test))]
        sharex_capture::move_cursor_by(dx, dy);
    }

    fn popup(&self) -> Option<Popup> {
        self.popup
    }

    fn set_popup(&mut self, popup: Option<Popup>, cx: &mut Context<Self>) {
        self.popup = popup;
        cx.notify();
    }

    fn color_picker(&self) -> Option<&toolbar::OpenColorPicker> {
        self.color_picker.as_ref()
    }

    fn color_picker_mut(&mut self) -> &mut Option<toolbar::OpenColorPicker> {
        &mut self.color_picker
    }

    fn font_picker(&self) -> Option<&toolbar::OpenFontPicker> {
        self.font_picker.as_ref()
    }

    fn font_picker_mut(&mut self) -> &mut Option<toolbar::OpenFontPicker> {
        &mut self.font_picker
    }

    fn toolbar_metrics(&self) -> toolbar::ToolbarMetrics {
        // Docked to the top edge the toolbar keeps its flat top; anywhere else it is a floating panel.
        toolbar::ToolbarMetrics { compact: self.editor.options.compact_toolbar, all_corners: self.top_toolbar.floating(), ..Default::default() }
    }

    fn toggle_tool_options(&mut self, cx: &mut Context<Self>) {
        self.flip_tool_options(cx);
    }

    fn toolbar_layout(&self) -> &ToolbarLayout {
        &self.toolbar_layout
    }

    /// The Canvas size item opens or applies the canvas size tool (`OnCanvasSizeModeRequested`).
    fn toolbar_action(&mut self, item: ToolbarItem, window: &mut Window, cx: &mut Context<Self>) {
        match item {
            ToolbarItem::CanvasSize => {
                self.popup = None;
                self.toggle_canvas_size(window, cx);
            }
            ToolbarItem::Background => {
                self.popup = None;
                self.toggle_background_panel(cx);
            }
            ToolbarItem::ImageEffects => {
                self.popup = None;
                self.toggle_effects(window, cx);
            }
            _ => {}
        }
    }

    fn is_item_active(&self, kind: ItemKind) -> bool {
        match kind {
            ItemKind::Builtin(ToolbarItem::CanvasSize) => self.canvas_size_active(),
            ItemKind::Builtin(ToolbarItem::Background) => self.background.open,
            ItemKind::Builtin(ToolbarItem::ImageEffects) => self.effects.browser_open || self.effect_panel_open(),
            k => k.tool().is_some_and(|t| self.is_tool_active(t)),
        }
    }

    /// The Image tool inserts an image instead of becoming active (`MainViewModel.SelectTool`).
    fn activate_tool(&mut self, tool: EditorTool, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        // Choosing a tool closes the canvas size tool (`CancelCanvasResize` on `ActiveTool`).
        self.cancel_canvas_size(cx);
        if tool == EditorTool::Image {
            let changes = self.editor.select(None);
            self.apply(changes, window, cx);
            if self.modal.is_none() {
                self.insert_image_from_file(window, cx);
            }
            return;
        }
        // The Emoji tool opens the emoji picker and inserts the chosen emoji.
        if tool == EditorTool::Emoji {
            let changes = self.editor.select(None);
            self.apply(changes, window, cx);
            self.open_emoji_picker(None, window, cx);
            return;
        }
        // Choosing the active crop or cut out tool again keeps the operation in progress.
        if self.editor.tool == tool && matches!(tool, EditorTool::Crop | EditorTool::CutOut) {
            return;
        }
        let changes = self.editor.set_tool(tool) | self.editor.select(None);
        self.apply(changes, window, cx);
    }

    fn favorite_effects_menu(&self, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        crate::effects_panel::favorite_effects_menu(&cx.entity(), &self.editor.options.favorite_effects)
    }

    fn file_menu(&self, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        use sharex_icons::app as i;
        let view = cx.entity();
        let entry = |icon: &'static str, label: sharex_l10n::Key, keys: Option<&str>, run: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            let view = view.clone();
            MenuEntry::item(Some(icon), tr(label), keys.map(sharex_ui::keys::shortcut_text).as_deref(), move |w, cx| view.update(cx, |v, cx| run(v, w, cx)))
        };
        let mut entries = vec![
            entry(i::FILE_ADD, s::AnnotationToolbar_NewEllipsis, Some("Ctrl+N"), |v, w, cx| v.open_new_image_dialog(w, cx)),
            entry(i::FOLDER_OPEN, s::AnnotationToolbar_OpenEllipsis, Some("Ctrl+O"), |v, w, cx| v.open(w, cx)),
        ];
        // Open recent, when there are recent files (`HasRecentImageFiles`).
        let recent: Vec<MenuEntry> = self
            .editor
            .options
            .recent_image_files
            .iter()
            .map(|p| {
                let (view, path) = (view.clone(), PathBuf::from(p));
                // A `TextBlock` header with `MaxWidth=300` and `TextTrimming.LeadingCharacterEllipsis`
                // (`SyncRecentImageMenuItems`).
                MenuEntry::item(None, p.clone(), None, move |w, cx| view.update(cx, |v, cx| v.open_recent(path.clone(), w, cx))).text_block_header(300.0)
            })
            .collect();
        if !recent.is_empty() {
            entries.push(MenuEntry::Submenu { icon: Some(i::HISTORY), label: tr(s::AnnotationToolbar_Openrecent).into(), entries: recent });
        }
        // New from screenshot, when the host can capture (`CanCaptureRegion`, `CanCaptureFullscreen`).
        if self.config.services.capture_region.is_some() {
            entries.push(entry(i::REGION, s::EditorView_NewFromScreenshotRegionEllipsis, None, |v, w, cx| v.new_from_screenshot(true, w, cx)));
        }
        if self.config.services.capture_fullscreen.is_some() {
            entries.push(entry(i::FULLSCREEN, s::EditorView_NewFromScreenshotFullScreen, None, |v, w, cx| v.new_from_screenshot(false, w, cx)));
        }
        entries.extend([
            MenuEntry::Separator,
            entry(i::SAVE, s::AnnotationToolbar_Save, Some("Ctrl+S"), |v, w, cx| v.save(false, w, cx)),
            entry(i::SAVE_AS, s::AnnotationToolbar_SaveasEllipsis, Some("Ctrl+Shift+S"), |v, w, cx| v.save(true, w, cx)),
            MenuEntry::Separator,
            entry(i::EXIT, s::AnnotationToolbar_Exit, Some("Escape"), |v, w, cx| v.request_close(w, cx)),
        ]);
        entries
    }
}

impl Focusable for EditorView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for EditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        crate::text_box::sync_text_box(self, window, cx);
        toolbar::sync_color_picker(self, cx);
        self.anim.background.sync(self.background.open);
        self.anim.effect_panel.sync(self.effect_panel_open());
        self.anim.browser.sync(self.effects.browser_open);
        self.anim.toolbars.sync(!self.toolbars_hidden);
        if self.anim.background.animating() || self.anim.effect_panel.animating() || self.anim.browser.animating() || self.anim.toolbars.animating() {
            window.request_animation_frame();
        }
        self.queue_auto_copy(cx);
        self.sync_dpi_scale(window);
        self.apply_pending_zoom_to_fit(window);
        let pl = self.layout(window);
        self.ensure_tiles();
        self.follow_canvas(pl);
        self.ensure_layer(pl, window);
        surface::drop_images(window, self.stale.drain(..));

        let entity: Entity<Self> = cx.entity();
        let paint_entity = entity;
        self.update_background_layers(&p);
        let frame = self.canvas_frame(p.clone());
        let canvas_el = canvas(
            move |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                let view = paint_entity.clone();
                frame.paint(pl, &hitbox, window);

                let v = view.clone();
                let hb = hitbox.clone();
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && hb.is_hovered(window) {
                        v.update(cx, |this, cx| this.on_mouse_down(e, window, cx));
                    }
                });
                let v = view.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        v.update(cx, |this, cx| this.on_mouse_move(e, window, cx));
                    }
                });
                let v = view.clone();
                window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        v.update(cx, |this, cx| this.on_mouse_up(e, window, cx));
                    }
                });
                let v = view.clone();
                let hb = hitbox.clone();
                window.on_mouse_event(move |e: &gpui::PinchEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && hb.is_hovered(window) {
                        v.update(cx, |this, cx| this.on_pinch(e, cx));
                    }
                });
                let v = view;
                let hb = hitbox.clone();
                window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && hb.is_hovered(window) {
                        v.update(cx, |this, cx| this.on_scroll(e, cx));
                    }
                });
            },
        )
        .absolute()
        .inset_0();

        // Hidden, the toolbars fade out and slide off their edge (`.top.hidden` and `.bottom.hidden`).
        let show_toolbars = self.anim.toolbars.visible();
        let toolbars_shown = self.anim.toolbars.value(crate::transition::TOOLBARS);
        let toolbar_slide = crate::transition::TOOLBAR_SLIDE * (1.0 - toolbars_shown);
        let inline = self.editor.options.compact_toolbar.then(|| self.place_tool_options(window, cx));
        let options = if inline.is_some() { None } else { toolbar::options_toolbar(self, window, cx) };
        let options_popup = show_toolbars.then(|| self.tool_options_popup(window, cx)).flatten();
        let handle = crate::top_toolbar::drag_handle(&p, |this: &mut Self, e, _, cx| {
            if this.top_toolbar.mouse_down(e) {
                this.save_top_toolbar_offset();
            }
            cx.notify();
        }, cx);
        let main = toolbar::main_toolbar(self, Some(handle), self.config.show_file_menu, inline, window, cx);
        let drawn = self.top_toolbar.clamped(window.viewport_size());
        let measured = self.top_toolbar.bounds.clone();
        let bottom_measured = self.bottom_toolbar_bounds.clone();
        let viewport = window.viewport_size();
        let bottom = self.config.show_bottom_toolbar.then(|| self.bottom_toolbar(viewport, cx));

        div()
            .id("editor-view")
            .key_context("ImageEditor")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| this.on_drop_paths(paths, window, cx)))
            .size_full()
            .relative()
            .font_family(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .child(canvas_el)
            .children(self.crop_chrome(&p, cx))
            .children(self.canvas_size_panel(&p, viewport, cx))
            .children(self.background_panel(&p, window, cx))
            .children(self.effect_panel(&p, window, cx))
            .children({
                let pl = self.placement;
                crate::text_box::text_box_element(self, |p| pl.to_window(p), pl.zoom)
            })
            .when(show_toolbars, |d| {
                // The bottom toolbar comes first, so a top toolbar dragged down over it is drawn, hovered and clicked on
                // top (`TopToolbarHost`'s `ZIndex="1"`). Their popups are deferred, so this order leaves them alone.
                d.children(bottom.map(|b| {
                    div()
                        .absolute()
                        .bottom(px(-toolbar_slide))
                        .left_0()
                        .right(px(-1.0))
                        .flex()
                        .justify_center()
                        .opacity(toolbars_shown)
                        .on_children_prepainted(move |children, _, _| bottom_measured.set(children.first().copied()))
                        .child(b)
                }))
                .child(
                    // One pixel wider than the window: GPUI rounds a centered half-pixel position down where
                    // Avalonia rounds it up.
                    // Moved by the drag handle's offset; the toolbars' bounds are measured without it to keep them in view.
                    div()
                        .absolute()
                        .top(px(drawn.y - toolbar_slide))
                        .left(px(drawn.x))
                        .right(px(-1.0 - drawn.x))
                        .flex()
                        .flex_col()
                        .items_center()
                        .opacity(toolbars_shown)
                        .on_children_prepainted(move |children, _, _| {
                            let union = children.iter().copied().reduce(|a, b| a.union(&b));
                            measured.set(union.map(|b| {
                                Bounds::new(gpui::point(b.origin.x - px(drawn.x), b.origin.y - px(drawn.y - toolbar_slide)), b.size)
                            }));
                        })
                        .child(main)
                        .children(options),
                )
                .children(options_popup)
            })
            .children(self.effect_browser(&p, window, cx))
            .children(self.notification_element(&p, window.scale_factor(), cx))
            .children(self.context_menu_element(cx))
            .children(self.modal_element(viewport, cx))
    }
}

impl EditorView {
    /// Keeps the top toolbar's offset in the options (`SaveTopToolbarOffset`).
    fn save_top_toolbar_offset(&mut self) {
        let o = self.top_toolbar.offset;
        self.editor.options.top_toolbar_offset_x = o.x as f64;
        self.editor.options.top_toolbar_offset_y = o.y as f64;
    }

    /// Grows the canvas around the selected annotation when it crosses the image edge and auto expand is on, keeping
    /// the view in place when the canvas grows left or up (`ExpandCanvasToFit`).
    fn auto_expand_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Not while an effect is previewed: the canvas would grow around the preview, which was not applied. Nor under a
        // shape being dragged (an arrow key pressed meanwhile): its release does it.
        if !self.editor.options.auto_expand_canvas || self.effect_panel_open() || self.editor.is_interacting() {
            return;
        }
        let Some(id) = self.editor.selected().map(|a| a.id) else { return };
        let (changes, left, top) = self.editor.auto_expand_to_fit(&[id]);
        if changes.image {
            let z = self.effective_zoom();
            self.scroll.x += left as f32 * z;
            self.scroll.y += top as f32 * z;
            self.laid_out_image = (self.editor.document.width(), self.editor.document.height());
            self.apply(changes, window, cx);
        }
    }

    /// Ends text editing with the text box's text (`TextAnnotation.SetCreatedText`).
    pub(crate) fn commit_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::text_box::commit_text_box(self, window, cx);
    }

    /// The crop's size label (`CropAdorner.UpdateCropInfo`) and, for a pending crop, the Crop button
    /// (`ShowCropConfirmButton`). The label sits above the crop's top-left corner, or just inside it near the image
    /// top; the button is centered 10px below the crop, or above it (and the label) when it would leave the image.
    fn crop_chrome(&self, p: &sharex_theme::Palette, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        const LABEL_HEIGHT: f32 = 26.0;
        const MARGIN: f32 = 6.0;
        const BUTTON: (f32, f32) = (80.0, 40.0);
        let mut out = Vec::new();
        let Some(r) = self.editor.crop_rect() else { return out };
        let pl = self.placement;
        let z = pl.zoom;
        let (iw, ih) = (self.editor.document.width() as f32, self.editor.document.height() as f32);
        let (left, top) = (r.left.clamp(0.0, iw), r.top.clamp(0.0, ih));
        let (w, h) = ((r.right.clamp(0.0, iw) - left).round(), (r.bottom.clamp(0.0, ih) - top).round());
        let origin = pl.to_window(sharex_annotate::Point::new(left, top));
        let mut label_above = 0.0;
        if w > 0.0 && h > 0.0 {
            let above = top * z >= LABEL_HEIGHT + MARGIN;
            let (x, y) = if above { (origin.x, origin.y - px(LABEL_HEIGHT + MARGIN)) } else { (origin.x + px(MARGIN), origin.y + px(MARGIN)) };
            if above {
                label_above = LABEL_HEIGHT + MARGIN;
            }
            out.push(
                div()
                    .absolute()
                    .left(x)
                    .top(y)
                    .h(px(LABEL_HEIGHT))
                    .px(px(7.0))
                    .flex()
                    .items_center()
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(hsla(p.border))
                    .bg(hsla(p.background_main))
                    .text_size(px(12.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .whitespace_nowrap()
                    .child(format!("X: {} Y: {} W: {} H: {}", left.round(), top.round(), w, h))
                    .into_any_element(),
            );
        }
        if self.editor.crop_handles().is_empty() {
            return out;
        }
        let center = pl.to_window(sharex_annotate::Point::new((r.left + r.right) / 2.0, r.bottom));
        let below = r.bottom * z + 10.0 * z + BUTTON.1 <= ih * z;
        let y = if below {
            center.y + px(10.0 * z)
        } else {
            pl.to_window(sharex_annotate::Point::new(0.0, r.top)).y - px(10.0 * z + BUTTON.1 + label_above)
        };
        let hover = hsla(p.control_background_hover);
        out.push(
            // `Button.crop-confirm-button`: the standard button on the popup background.
            sharex_ui::a11y::button(div().id("crop-confirm"), tr(s::EditorView_Crop))
                .occlude()
                .rounded(px(4.0))
                .border_1()
                .border_color(hsla(p.border))
                .absolute()
                .left(center.x - px(BUTTON.0 / 2.0))
                .top(y)
                .w(px(BUTTON.0))
                .h(px(BUTTON.1))
                .bg(hsla(p.background_popup))
                .hover(move |s| s.bg(hover))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .child(tr(s::EditorView_Crop))
                .on_click(cx.listener(|this, _, window, cx| this.confirm_crop(window, cx)))
                .into_any_element(),
        );
        out
    }
}

impl EditorView {
    /// Ends a task-mode session: Continue runs the remaining tasks with the edited image, Cancel stops them.
    pub fn finish_task(&mut self, continue_task: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.hand_back_options(window, cx);
        if let Some(done) = self.task.take() {
            let image = continue_task.then(|| self.exported());
            window.remove_window();
            cx.defer(move |cx| done(image, cx));
        }
    }

    /// The Continue and Cancel buttons show for an after capture task and for an editor the app opened
    /// (`ShowTaskButtons`); the standalone editor has none.
    pub fn shows_task_buttons(&self) -> bool {
        self.task.is_some() || self.config.run_tasks.is_some()
    }

    /// The green button or Enter (`ContinueCommand`): an after capture task continues with the edited image; an editor
    /// the app opened closes and runs the after capture tasks on it. Neither asks to save first.
    pub fn continue_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() {
            self.finish_task(true, window, cx);
        } else if let Some(run) = self.config.run_tasks.clone() {
            self.close_confirmed = true;
            self.hand_back_options(window, cx);
            let image = self.exported();
            window.remove_window();
            cx.defer(move |cx| run(image, cx));
        }
    }
}

/// The pack of the task buttons' icons whatever pack the user picked: the Modern play and X are drawn in white on the
/// green and red buttons. The Legacy pack's full-colour play (blue) and X (red) are hard to see on them, so unlike
/// C#'s `IconPresenter` they have no Legacy variant (D181). The play icon also has no `Margin="4,0,0,0"`: that margin
/// moves the Legacy glyph, which sits left of its box's centre, to the middle of the circle, while the Modern glyph is
/// already set right of centre in its box (as a triangle is centred by eye), so the margin would push it off centre.
const TASK_BUTTON_ICON_PACK: sharex_icons::IconPack = sharex_icons::IconPack::Modern;

/// The task buttons (`ShowTaskButtons`): Cancel (red, 55x40, radius 0,4,4,0, icon on its right part) under a round
/// 56px green Continue button that overlaps its left end and sticks out 8px above and below; all smaller in the
/// compact toolbar. Continue reads "Continue"
/// for an after capture task (`UseContinueWorkflow`) and "Run after capture tasks" otherwise; Cancel closes the editor
/// as its close button does (`RequestClose`, which asks first when there are unsaved changes). Both icons come from
/// [`TASK_BUTTON_ICON_PACK`].
fn task_buttons(continue_workflow: bool, compact: bool, cx: &mut Context<EditorView>) -> impl IntoElement {
    let sized = |normal: f32, small: f32| px(if compact { small } else { normal });
    let icon_size = if compact { 16.0 } else { 20.0 };
    let continue_tip = if continue_workflow { s::MainViewModel_ContinueEnter } else { s::MainViewModel_RunAfterCaptureTasksEnter };
    let (cancel_bg, cancel_border) = (Rgba8::rgb(0xDC2626), Rgba8::rgb(0xEF4444));
    let (continue_bg, continue_border) = (Rgba8::rgb(0x10B981), Rgba8::rgb(0x13DD9A));
    let fg = Rgba8::WHITE;
    div()
        .relative()
        .w(sized(90.0, 62.0))
        .h(sized(40.0, 28.0))
        .ml(sized(4.0, 2.0))
        .mr(sized(10.0, 4.0))
        .child(
            sharex_ui::a11y::button(div().id("task-cancel"), tr(s::EditorView_CancelEsc))
                .absolute()
                .right_0()
                .top_0()
                .w(sized(55.0, 40.0))
                .h(sized(40.0, 28.0))
                .pl(sized(27.0, 18.0))
                .pr(sized(10.0, 6.0))
                .flex()
                .items_center()
                .justify_center()
                .bg(hsla(cancel_bg))
                .border_1()
                .border_color(hsla(cancel_border))
                .rounded_tr(sized(4.0, 3.0))
                .rounded_br(sized(4.0, 3.0))
                .hover(move |s| s.bg(hsla(cancel_border)))
                .tooltip(|window, cx| sharex_ui::tooltip::Tooltip::view(SharedString::from(tr(s::EditorView_CancelEsc)), window, cx))
                .child(icon(sharex_icons::app::CLOSE, icon_size, fg).pack(TASK_BUTTON_ICON_PACK))
                .on_click(cx.listener(|v, _, window, cx| v.request_close(window, cx))),
        )
        .child(
            sharex_ui::a11y::button(div().id("task-continue"), tr(continue_tip))
                .absolute()
                .left_0()
                .bottom(sized(-8.0, -2.0))
                .size(sized(56.0, 32.0))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(hsla(continue_bg))
                .border_1()
                .border_color(hsla(continue_border))
                .hover(move |s| s.bg(hsla(continue_border)))
                .tooltip(move |window, cx| sharex_ui::tooltip::Tooltip::view(SharedString::from(tr(continue_tip)), window, cx))
                .child(icon(sharex_icons::app::PLAY, icon_size, fg).pack(TASK_BUTTON_ICON_PACK))
                .on_click(cx.listener(|v, _, window, cx| v.continue_task(window, cx))),
        )
}

/// The crop adorner (`CropAdorner`, `CropAnnotation.CreateResizeHandle`), in overlay units that scale with the zoom:
/// #8C000000 shade outside the crop, a white 2px dashed outline, rule-of-thirds guides (1px dashed #D2FFFFFF) once the
/// crop is at least 24 x 24, and for a pending crop white handles: 24px L brackets at the corners and 30 x 5 bars at
/// the edges, 5px thick.
fn paint_crop(r: sharex_annotate::Rect, handles: &[(CropHandle, sharex_annotate::Point)], image: (f32, f32), pl: Placement, window: &mut Window) {
    let (iw, ih) = image;
    let z = pl.zoom;
    let clamped = sharex_annotate::Rect::new(r.left.clamp(0.0, iw), r.top.clamp(0.0, ih), r.right.clamp(0.0, iw), r.bottom.clamp(0.0, ih));
    let to = |x: f32, y: f32| pl.to_window(sharex_annotate::Point::new(x, y));
    let shade = hsla(Rgba8::argb(0x8C000000));
    let c = clamped;
    for (l, t, rr, b) in [(0.0, 0.0, iw, c.top), (0.0, c.top, c.left, c.bottom), (c.right, c.top, iw, c.bottom), (0.0, c.bottom, iw, ih)] {
        if rr > l && b > t {
            window.paint_quad(fill(Bounds::from_corners(to(l, t), to(rr, b)), shade));
        }
    }
    let outline = Bounds::from_corners(to(c.left, c.top), to(c.right, c.bottom));
    window.paint_quad(gpui::quad(outline, Corners::default(), gpui::transparent_black(), Edges::all(px(2.0 * z)), hsla(Rgba8::WHITE), BorderStyle::Dashed));
    if c.width() >= 24.0 && c.height() >= 24.0 {
        let guide = hsla(Rgba8::argb(0xD2FFFFFF));
        let t = z.max(0.5);
        // Dashes of 3 on, 3 off, in overlay units.
        let dash = 3.0 * z;
        let dashed = |window: &mut Window, start: Point<Pixels>, len: f32, vertical: bool| {
            let mut d = 0.0;
            while d < len {
                let l = dash.min(len - d);
                let (x, y) = if vertical { (f32::from(start.x) - t / 2.0, f32::from(start.y) + d) } else { (f32::from(start.x) + d, f32::from(start.y) - t / 2.0) };
                let s = if vertical { size(px(t), px(l)) } else { size(px(l), px(t)) };
                window.paint_quad(fill(Bounds::new(point(px(x), px(y)), s), guide));
                d += dash * 2.0;
            }
        };
        for i in [1.0, 2.0] {
            let x = c.left + c.width() * i / 3.0;
            dashed(window, to(x, c.top), c.height() * z, true);
            let y = c.top + c.height() * i / 3.0;
            dashed(window, to(c.left, y), c.width() * z, false);
        }
    }
    let white = hsla(Rgba8::WHITE);
    let thick = CROP_HANDLE_THICKNESS * z;
    let bar = |window: &mut Window, x0: f32, y0: f32, x1: f32, y1: f32| {
        let b = Bounds::from_corners(point(px(x0.min(x1)), px(y0.min(y1))), point(px(x0.max(x1)), px(y0.max(y1))));
        window.paint_quad(gpui::quad(b, Corners::all(px(thick / 2.0)), white, Edges::default(), gpui::transparent_black(), BorderStyle::Solid));
    };
    for &(h, ip) in handles {
        let wp = pl.to_window(ip);
        let (x, y) = (f32::from(wp.x), f32::from(wp.y));
        let half = thick / 2.0;
        if h.is_corner() {
            // Arms point into the crop from the corner.
            let arm = 24.0 * z;
            let dx = if matches!(h, CropHandle::TopRight | CropHandle::BottomRight) { -arm } else { arm };
            let dy = if matches!(h, CropHandle::BottomLeft | CropHandle::BottomRight) { -arm } else { arm };
            bar(window, x - half.copysign(dx), y - half, x + dx + half.copysign(dx), y + half);
            bar(window, x - half, y - half.copysign(dy), x + half, y + dy + half.copysign(dy));
        } else {
            let len = 30.0 * z;
            if matches!(h, CropHandle::Top | CropHandle::Bottom) {
                bar(window, x - len / 2.0, y - half, x + len / 2.0, y + half);
            } else {
                bar(window, x - half, y - len / 2.0, x + half, y + len / 2.0);
            }
        }
    }
}

/// Crop handle thickness (`CropHandleThickness`).
const CROP_HANDLE_THICKNESS: f32 = 5.0;

/// The crop handle under `p` (window pixels): 40 x 40 around a corner, 40 x 28 around an edge's middle, scaled with the
/// zoom; the last handle wins, like the topmost control in C#.
fn crop_handle_at(handles: &[(CropHandle, sharex_annotate::Point)], p: Point<Pixels>, pl: Placement) -> Option<CropHandle> {
    let z = pl.zoom;
    handles.iter().rev().find_map(|&(h, ip)| {
        let c = pl.to_window(ip);
        let (w, hgt) = if h.is_corner() {
            (40.0, 40.0)
        } else if matches!(h, CropHandle::Top | CropHandle::Bottom) {
            (40.0, 28.0)
        } else {
            (28.0, 40.0)
        };
        let (dx, dy) = (f32::from(p.x - c.x).abs(), f32::from(p.y - c.y).abs());
        (dx <= w * z / 2.0 && dy <= hgt * z / 2.0).then_some(h)
    })
}

/// The cursor over a crop handle (`CreateResizeHandle`).
fn crop_cursor(h: CropHandle) -> CursorStyle {
    match h {
        CropHandle::TopLeft | CropHandle::BottomRight => CursorStyle::ResizeUpLeftDownRight,
        CropHandle::TopRight | CropHandle::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
        CropHandle::Top | CropHandle::Bottom => CursorStyle::ResizeUpDown,
        CropHandle::Left | CropHandle::Right => CursorStyle::ResizeLeftRight,
        CropHandle::Move => CursorStyle::ClosedHand,
    }
}

impl EditorView {
    /// Follows the window's state once it has opened, `opened_maximized` or not: its normal placement on each move and
    /// resize (`OnWindowResized` -> `SaveNormalWindowSize`), and with `AutoSizeWindow` on, its size to the image
    /// (`Opened` -> `QueueAutoSize`).
    pub fn watch_window_state(view: &Entity<Self>, opened_maximized: bool, window: &mut Window, cx: &mut App) {
        view.update(cx, |v, cx| {
            v.window_state.sampled = sharex_ui::window_place::TrackedPlacement::opening(opened_maximized);
            // A window opening maximized isn't sampled as it opens: the window manager may have maximized it before
            // that is read (X11).
            if !opened_maximized {
                v.sample_window(window);
            }
            // Each on the next frame, as a maximize can move the window before its state says so (X11).
            cx.observe_window_bounds(window, |_, window, cx| cx.on_next_frame(window, |v: &mut Self, window, _| v.sample_window(window))).detach();
            if v.window_state.auto_size_pending {
                v.queue_auto_size(AUTO_SIZE_TRIES, window, cx);
            }
        });
    }

    /// `SaveNormalWindowSize`: the window's position and client size while it is normal, when it remembers its state.
    fn sample_window(&mut self, window: &Window) {
        use sharex_ui::window_place as wp;
        if !self.editor.options.remember_window_state || self.window_state.sampled.sample(window) {
            return;
        }
        if wp::is_maximized(window) || window.is_fullscreen() || sharex_ui::native::is_minimized(window) {
            return;
        }
        let gpui::WindowBounds::Windowed(bounds) = wp::saved_window_bounds(window) else { return };
        let origin = (f32::from(bounds.origin.x).round() as i32, f32::from(bounds.origin.y).round() as i32);
        let position = wp::remembered_frame_position(window).unwrap_or(origin);
        self.window_state.normal = Some((position, (f32::from(bounds.size.width), f32::from(bounds.size.height))));
    }

    /// `SaveWindowState`, as the window closes: its last normal placement and whether it is maximized.
    fn save_window_state(&mut self, window: &Window) {
        if !self.editor.options.remember_window_state {
            return;
        }
        self.sample_window(window);
        let (normal, maximized) = if self.window_state.sampled.sample(window) {
            // X11: the frame's position and the last normal placement seen, as GPUI has no restore rectangle there.
            let (normal, maximized) = self.window_state.sampled.to_save();
            (normal.map(|(p, (w, h))| (p, (w as f32, h as f32))), maximized)
        } else {
            (self.window_state.normal, sharex_ui::window_place::is_maximized(window))
        };
        crate::window_state::save_window_state(&mut self.editor.options, normal, maximized);
    }

    /// Whether the window is shown maximized, as it opens with `AutoSizeWindow`: as the system has it where that is
    /// known (Windows), else as GPUI says.
    fn shown_maximized(window: &Window) -> bool {
        sharex_ui::native::shown_maximized(window).unwrap_or_else(|| sharex_ui::window_place::is_maximized(window))
    }

    /// `QueueAutoSize`: tries to size the window to the image on the next frames, `retries` more times while it can't
    /// be measured yet.
    fn queue_auto_size(&mut self, retries: u32, window: &mut Window, cx: &mut Context<Self>) {
        // Under the start screen there is no image yet; loading one closes it and queues this again.
        if !self.window_state.auto_size_pending || matches!(self.modal, Some(Modal::StartScreen(_))) {
            return;
        }
        cx.on_next_frame(window, move |v: &mut Self, window, cx| {
            if !v.try_auto_size(retries == 0, window, cx) && retries > 0 {
                v.queue_auto_size(retries - 1, window, cx);
            }
        });
        cx.notify();
    }

    /// `TryAutoSize`: once the editor shows an image (no start screen) and its toolbars are laid out, the window takes
    /// the size of the image with the toolbars above and below it, or is maximized when that doesn't fit its screen.
    /// The window opens maximized, and is sized once it is (`Opened`): GPUI shows it maximized after its first frames,
    /// which would undo a size given before that; the last try goes ahead anyway. Returns whether there is nothing left
    /// to do.
    fn try_auto_size(&mut self, last_try: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.window_state.auto_size_pending || matches!(self.modal, Some(Modal::StartScreen(_))) {
            return !self.window_state.auto_size_pending;
        }
        let viewport = window.viewport_size();
        let host = self.placement.host;
        let Some(top) = self.top_toolbar.bounds.get() else { return false };
        // The canvas and the toolbars were laid out at this viewport (the last frame may predate a resize).
        let laid_out = (f32::from(host.size.height) + 2.0 * CANVAS_MARGIN - f32::from(viewport.height)).abs() < 0.5;
        self.window_state.shown = self.window_state.shown || Self::shown_maximized(window);
        if host.size.width <= px(0.0) || viewport.width <= px(0.0) || !(last_try || (laid_out && self.window_state.shown)) {
            return false;
        }
        self.window_state.auto_size_pending = false;
        // The toolbars float over the canvas: the widest one, and the most one reaches in from its edge.
        let bottom = self.bottom_toolbar_bounds.get();
        let toolbar_width = f32::from(top.size.width).max(bottom.map_or(0.0, |b| f32::from(b.size.width)));
        let toolbar_height = f32::from(top.bottom()).max(bottom.map_or(0.0, |b| f32::from(viewport.height - b.origin.y)));
        let size = crate::window_state::auto_size(crate::window_state::AutoSizeInput {
            // In image pixels, whatever the zoom: `auto_size` divides the scale out, as the reference does.
            image: self.content_image_size(),
            toolbar: (toolbar_width, toolbar_height),
            chrome: (f32::from(viewport.width - host.size.width), f32::from(viewport.height - host.size.height)),
            scale: window.scale_factor(),
        });
        sharex_ui::window_place::auto_size_window(window, gpui::size(px(size.0), px(size.1)), cx);
        true
    }

    /// Gives the options to the host (`EditorConfig::on_options`), once, when the editor closes.
    pub(crate) fn hand_back_options(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.finish_auto_copy(cx);
        if let Some(f) = self.config.on_options.take() {
            self.save_window_state(window);
            f(&self.editor.options, cx);
        }
    }
}

impl crate::text_box::TextBoxHost for EditorView {
    fn text_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.live_text_expand(window, cx);
    }

    fn text_box(&self) -> Option<&crate::text_box::TextBox> {
        self.text_box.as_ref()
    }

    fn text_box_mut(&mut self) -> &mut Option<crate::text_box::TextBox> {
        &mut self.text_box
    }

    /// A committed text past the image edge grows the canvas (replacing the growth while typing, `FinishLiveTextExpansion`),
    /// and the canvas takes the keys again.
    fn text_committed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let changes = self.editor.end_live_expansion();
        self.apply(changes, window, cx);
        self.auto_expand_selected(window, cx);
        window.focus(&self.focus, cx);
    }
}

impl EditorView {
    /// While a text is typed, the canvas grows right and down so the text stays on it (`OnLiveTextEditorBoundsChanged`).
    /// ShareX grows it for a new text; an edited text grows with its text here too, so it grows the canvas as well.
    pub(crate) fn live_text_expand(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editor.options.auto_expand_canvas {
            return;
        }
        let Some(id) = self.editor.editing_text() else { return };
        let Some(a) = self.editor.document.find(id) else { return };
        let sharex_annotate::Kind::Text { text, style } = &a.kind else { return };
        let (w, h) = sharex_render::text_natural_size(text, style, a.stroke_width);
        let (right, bottom) = (a.start.x + w, a.start.y + h);
        let changes = self.editor.expand_canvas_live(right, bottom);
        self.apply(changes, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::VisualTestContext;
    use sharex_annotate::{Modifiers, Point as P};
    use std::time::Duration;

    // The pointer moves asked for by the arrow keys, instead of moving the pointer of whoever runs the tests.
    thread_local! {
        pub(super) static POINTER_MOVES: std::cell::RefCell<Vec<(i32, i32)>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    #[test]
    fn task_buttons_draw_white_modern_icons_in_every_pack() {
        use sharex_icons::{app, svg_source, IconPack};
        for key in [app::PLAY, app::CLOSE] {
            let modern = svg_source(key, IconPack::Modern, false).unwrap();
            for dark in [false, true] {
                assert_eq!(svg_source(key, TASK_BUTTON_ICON_PACK, dark), Some(modern), "{key}");
            }
            assert!(std::str::from_utf8(modern).unwrap().contains("currentColor"), "{key} follows the white foreground");
            assert_ne!(svg_source(key, IconPack::Legacy, true), Some(modern), "{key} has a Legacy icon to leave out");
        }
    }

    #[gpui::test]
    fn every_control_has_a_name(cx: &mut gpui::TestAppContext) {
        use EditorTool as T;
        let (view, cx) = editor(false, cx);
        cx.simulate_resize(gpui::size(px(1600.0), px(1000.0)));
        cx.simulate_accessibility_activation();
        let tools = [
            T::Select, T::Rectangle, T::Ellipse, T::Line, T::Arrow, T::Freehand, T::Text, T::SpeechBalloon, T::Step, T::Image, T::Clone, T::Emoji, T::Cursor, T::Highlight, T::SmartEraser,
            T::Blur, T::Pixelate, T::Magnify, T::Spotlight, T::Crop, T::CutOut,
        ];
        let mut unnamed = std::collections::BTreeMap::new();
        for tool in tools {
            view.update(cx, |v, cx| {
                v.editor.set_tool(tool);
                cx.notify();
            });
            cx.run_until_parked();
            draw_frame(cx);
            let tree = cx.update(|window, _| window.debug_a11y_tree_json().unwrap());
            for control in sharex_test_support::unnamed_controls(&tree) {
                unnamed.entry(control).or_insert(tool);
            }
        }
        assert!(unnamed.is_empty(), "each with the first tool that shows it: {unnamed:#?}");
    }

    fn draw_frame(cx: &mut VisualTestContext) {
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    /// An editor with one rectangle drawn on its image, and, with `typing`, a text being typed.
    fn editor(typing: bool, cx: &mut gpui::TestAppContext) -> (Entity<EditorView>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui::component::init(cx);
            Theme::init(cx, sharex_theme::ThemeKind::Dark);
        });
        let (view, cx) = cx.add_window_view(|_, cx| {
            let image = image::RgbaImage::from_pixel(400, 300, image::Rgba([255, 255, 255, 255]));
            EditorView::new(image, EditorOptions::default(), EditorConfig::default(), cx)
        });
        view.update_in(cx, |v, window, cx| {
            v.editor.set_tool(EditorTool::Rectangle);
            v.editor.press(P::new(50.0, 50.0), Modifiers::default());
            v.editor.drag(P::new(150.0, 120.0), Modifiers::default());
            v.editor.release(P::new(150.0, 120.0), Modifiers::default());
            if typing {
                v.editor.set_tool(EditorTool::Text);
                v.editor.press(P::new(200.0, 200.0), Modifiers::default());
                v.editor.release(P::new(200.0, 200.0), Modifiers::default());
                assert!(v.editor.editing_text().is_some());
            }
            v.layer_dirty = true;
            window.refresh();
            cx.notify();
        });
        draw_frame(cx);
        (view, cx)
    }

    #[gpui::test]
    fn a_selected_text_takes_the_picked_color(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(true, cx);
        view.update(cx, |v, _| {
            let id = v.editor.editing_text().unwrap();
            v.editor.finish_text_edit("text", |_| (40.0, 20.0));
            v.editor.set_tool(EditorTool::Select);
            v.editor.select(Some(id));
            let color = Rgba8::rgb(0x123456);
            toolbar::apply_color(v, Popup::TextColor, color, None);
            assert_eq!(v.editor.selected().and_then(|a| a.text_style()).unwrap().color, color);
        });
    }

    /// The text box still has the keyboard when the title bar's close button is pressed.
    #[gpui::test]
    fn a_text_being_typed_is_asked_about_when_the_window_closes(cx: &mut gpui::TestAppContext) {
        for text in ["", "typed"] {
            let (view, cx) = editor(true, cx);
            view.update_in(cx, |v, window, cx| {
                v.editor.options.show_exit_confirmation = true;
                // Only what is typed is not saved.
                v.saved_edits = v.editor.edit_count();
                crate::text_box::sync_text_box(v, window, cx);
                let state = v.text_box.as_ref().unwrap().state.clone();
                state.update(cx, |s, cx| s.set_value(text, window, cx));
                assert!(v.asks_to_close());
                assert_eq!(v.should_close(window, cx), text.is_empty(), "{text:?}");
                assert_eq!(v.modal.is_some(), !text.is_empty());
                assert!(v.text_box.is_none());
            });
        }
    }

    #[gpui::test]
    fn a_shadow_setting_changes_only_itself(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(false, cx);
        view.update_in(cx, |v, window, cx| {
            let own = sharex_annotate::Shadow { color: Rgba8::rgb(0xFF0000), blur_radius: 9.0, opacity: 0.5, offset_x: 7.0, offset_y: -2.0 };
            v.editor.modify_selected(|a| a.shadow = Some(own));
            toolbar::set_shadow(v, |o| o.shadow_blur_radius = 20.0, window, cx);
            assert_eq!(v.editor.selected().unwrap().shadow, Some(sharex_annotate::Shadow { blur_radius: 20.0, ..own }));
            toolbar::apply_color(v, Popup::ShadowColor, Rgba8::BLACK, None);
            assert_eq!(v.editor.selected().unwrap().shadow, Some(sharex_annotate::Shadow { blur_radius: 20.0, color: Rgba8::BLACK, ..own }));
        });
    }

    #[gpui::test]
    fn the_shortcuts_edit_the_selected_shape_unless_a_dialog_is_open(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(false, cx);
        view.update_in(cx, |v, window, cx| {
            let mut key = |v: &mut EditorView, keys: &'static str| {
                let keystroke = gpui::Keystroke::parse(keys).unwrap();
                v.on_key_down(&KeyDownEvent { keystroke, is_held: false, prefer_character_input: false }, window, cx);
                (v.editor.document.annotations.len(), v.editor.selected().map(|a| a.start.x))
            };
            assert_eq!(key(v, "shift-right"), (1, Some(60.0)));
            assert_eq!(key(v, "ctrl-shift-c"), (1, Some(60.0)));
            assert_eq!(key(v, "ctrl-x"), (0, None));
            assert_eq!(key(v, "ctrl-z").0, 1);
            v.modal = Some(Modal::StartScreen(Default::default()));
            assert_eq!(key(v, "shift-delete").0, 1);
            v.modal = None;
            assert_eq!(key(v, "shift-delete").0, 0);
            v.paste_annotation(window, cx);
            assert_eq!(v.editor.selected().map(|a| a.start.x), Some(80.0));
        });
    }

    /// ShareX/ShareX#9497: the arrow keys place the pointer before a crop or shape is started and while it is dragged.
    #[gpui::test]
    fn the_arrow_keys_move_the_pointer_without_a_selection_and_during_a_drag(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(false, cx);
        view.update_in(cx, |v, window, cx| {
            let mut key = |v: &mut EditorView, keys: &'static str| {
                let keystroke = gpui::Keystroke::parse(keys).unwrap();
                v.on_key_down(&KeyDownEvent { keystroke, is_held: false, prefer_character_input: false }, window, cx);
                POINTER_MOVES.take()
            };
            let start = |v: &EditorView| v.editor.document.annotations[0].start.x;
            v.hover_point = Some(P::new(200.0, 200.0));
            // The selected rectangle moves, not the pointer.
            assert_eq!((key(v, "right"), start(v)), (vec![], 51.0));

            // Nothing selected: the pointer moves, over the canvas and with nothing open over it.
            v.editor.set_tool(EditorTool::Crop);
            v.editor.select(None);
            assert_eq!(key(v, "left"), [(-1, 0)]);
            assert_eq!(key(v, "shift-down"), [(0, 10)]);
            v.popup = Some(Popup::TextColor);
            assert_eq!(key(v, "up"), []);
            v.popup = None;
            v.context_menu = Some(Point::default());
            assert_eq!(key(v, "up"), []);
            v.context_menu = None;
            v.hover_point = None;
            assert_eq!(key(v, "up"), []);

            // A crop being dragged follows the pointer, wherever it is.
            v.editor.press(P::new(200.0, 100.0), Modifiers::default());
            v.editor.drag(P::new(300.0, 200.0), Modifiers::default());
            assert_eq!(key(v, "up"), [(0, -1)]);
            assert!(v.editor.is_interacting());
            v.editor.cancel_interaction();

            // So does a shape being dragged, though it is selected.
            v.editor.set_tool(EditorTool::Rectangle);
            v.editor.press(P::new(200.0, 200.0), Modifiers::default());
            v.editor.drag(P::new(250.0, 250.0), Modifiers::default());
            assert!(v.editor.selected().is_some());
            assert_eq!(key(v, "shift-right"), [(10, 0)]);
            assert_eq!(start(v), 51.0);
        });
    }

    #[gpui::test]
    fn auto_copy_copies_the_opened_image_and_each_edit(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(false, cx);
        let copies = std::rc::Rc::new(std::cell::Cell::new(0));
        view.update(cx, |v, _| {
            let count = copies.clone();
            v.config.services.copy = Some(std::rc::Rc::new(move |_, _| {
                count.set(count.get() + 1);
                true
            }));
        });
        let copies_after = |edit: &dyn Fn(&mut EditorView, &mut Window, &mut Context<EditorView>), cx: &mut VisualTestContext| {
            view.update_in(cx, |v, window, cx| {
                edit(v, window, cx);
                cx.notify();
            });
            draw_frame(cx);
            cx.executor().advance_clock(Duration::from_millis(200));
            cx.run_until_parked();
            copies.get()
        };
        assert_eq!(copies_after(&|_, _, _| {}, cx), 0, "the option is off");
        assert_eq!(copies_after(&|v, _, _| v.editor.options.auto_copy_image_to_clipboard = true, cx), 1);
        assert_eq!(copies_after(&|_, _, _| {}, cx), 1, "nothing changed");
        let nudges = |v: &mut EditorView, _: &mut Window, _: &mut Context<EditorView>| {
            v.editor.nudge_selected(1.0, 0.0);
            v.editor.nudge_selected(1.0, 0.0);
        };
        assert_eq!(copies_after(&nudges, cx), 2);
        assert_eq!(copies_after(&|v, _, _| assert!(v.editor.undo().any()), cx), 3);
        // Closed before the copy was made: it is made then.
        view.update_in(cx, |v, window, cx| {
            v.editor.undo();
            v.queue_auto_copy(cx);
            v.hand_back_options(window, cx);
        });
        assert_eq!(copies.get(), 4);
    }

    /// The compact toolbar holds the tool options while they fit, and a button for a popup with them when they don't.
    #[gpui::test]
    fn the_compact_toolbar_stays_one_row_high(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(false, cx);
        let frames = |view: &Entity<EditorView>, cx: &mut VisualTestContext, width: f32| {
            cx.simulate_resize(gpui::size(px(width), px(600.0)));
            for _ in 0..3 {
                view.update(cx, |_, cx| cx.notify());
                draw_frame(cx);
                cx.run_until_parked();
            }
            view.read_with(cx, |v, _| f32::from(v.top_toolbar.bounds.get().unwrap().size.height))
        };
        assert!(frames(&view, cx, 1800.0) > 80.0, "two rows");
        view.update(cx, |v, _| v.editor.options.compact_toolbar = true);
        assert_eq!(frames(&view, cx, 1800.0), 34.0);
        view.update(cx, |v, cx| v.flip_tool_options(cx));
        assert_eq!(frames(&view, cx, 1800.0), 34.0);
        assert!(!view.read_with(cx, |v, _| v.tool_options.open), "the options are in the row");

        assert_eq!(frames(&view, cx, 500.0), 34.0);
        view.update(cx, |v, cx| v.flip_tool_options(cx));
        frames(&view, cx, 500.0);
        assert!(view.read_with(cx, |v, _| v.tool_options.open));
        view.update_in(cx, |v, window, cx| {
            let keystroke = gpui::Keystroke::parse("escape").unwrap();
            v.on_key_down(&KeyDownEvent { keystroke, is_held: false, prefer_character_input: false }, window, cx);
            assert!(!v.tool_options.open && v.editor.selected().is_some());
            v.tool_options.open = true;
        });
        frames(&view, cx, 500.0);
        cx.simulate_click(gpui::point(px(250.0), px(400.0)), gpui::Modifiers::default());
        assert!(view.read_with(cx, |v, _| !v.tool_options.open && v.editor.selected().is_some()), "a press beside it only closes it");
        view.update(cx, |v, _| v.tool_options.open = true);
        frames(&view, cx, 1800.0);
        assert!(!view.read_with(cx, |v, _| v.tool_options.open));
    }

    /// The timer of a toast closed by a click doesn't close the next one early.
    #[gpui::test]
    fn a_toast_stays_for_its_own_time(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(false, cx);
        view.update(cx, |v, cx| {
            v.editor.options.show_notifications = true;
            v.notify(None, "first", cx);
            v.notification = None;
        });
        cx.executor().advance_clock(Duration::from_millis(2000));
        view.update(cx, |v, cx| v.notify(None, "second", cx));
        cx.executor().advance_clock(Duration::from_millis(1000));
        cx.run_until_parked();
        assert!(view.update(cx, |v, _| v.notification.is_some()));
        cx.executor().advance_clock(Duration::from_millis(1500));
        cx.run_until_parked();
        assert!(view.update(cx, |v, _| v.notification.is_none()));
    }

    #[gpui::test]
    fn a_double_click_in_the_crop_crops_and_says_so(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(false, cx);
        view.update_in(cx, |v, window, cx| {
            v.editor.options.show_notifications = true;
            v.editor.set_tool(EditorTool::Crop);
            v.editor.pending_crop = Some(sharex_annotate::Rect::new(100.0, 50.0, 300.0, 250.0));
            let position = v.placement.to_window(P::new(200.0, 150.0));
            v.on_mouse_down(&MouseDownEvent { button: MouseButton::Left, position, click_count: 2, ..Default::default() }, window, cx);
            assert_eq!((v.editor.document.width(), v.editor.document.height()), (200, 200));
            assert!(v.notification.is_some());
        });
    }

    /// An edit that changes the image itself must not keep an effect that was never applied.
    #[gpui::test]
    fn an_edit_of_the_image_leaves_an_effect_preview_out(cx: &mut gpui::TestAppContext) {
        type Edit = fn(&mut EditorView, &mut Window, &mut Context<EditorView>);
        let edits: [(&str, Edit); 4] = [
            ("insert below", |v, window, cx| v.insert_image_with(image::RgbaImage::new(20, 20), None, InsertPlacement::CanvasExpandDown, window, cx)),
            ("flatten", |v, window, cx| v.flatten_image(window, cx)),
            ("canvas size", |v, window, cx| {
                v.toggle_canvas_size(window, cx);
                v.canvas_resize.as_mut().unwrap().rect = sharex_annotate::Rect::new(-10.0, -10.0, 410.0, 310.0);
                v.toggle_canvas_size(window, cx);
            }),
            ("auto expand", |v, window, cx| {
                v.editor.options.auto_expand_canvas = true;
                v.editor.nudge_selected(-100.0, 0.0);
                v.auto_expand_selected(window, cx);
                v.cancel_effect(window, cx);
            }),
        ];
        let effect = sharex_imaging::effects::find("brightness").expect("the brightness effect");
        for (name, edit) in edits {
            let (view, cx) = editor(false, cx);
            cx.executor().allow_parking();
            view.update_in(cx, |v, window, cx| {
                v.choose_effect(effect, window, cx);
                v.set_effect_value(0, sharex_imaging::effects::Value::Number(-50.0), false, window, cx);
            });
            // The preview is drawn on a thread of its own.
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            loop {
                cx.run_until_parked();
                if view.update(cx, |v, _| v.editor.document.image.get_pixel(200, 200).0 != [255; 4]) {
                    break;
                }
                assert!(std::time::Instant::now() < deadline, "{name}: no preview");
                std::thread::sleep(Duration::from_millis(2));
            }
            view.update_in(cx, |v, window, cx| {
                edit(v, window, cx);
                assert_eq!(v.editor.document.image.get_pixel(200, 200).0, [255; 4], "{name}");
                assert!(!v.effect_panel_open(), "{name}");
            });
        }
    }

    #[gpui::test]
    fn an_edit_during_an_effect_preview_keeps_the_preview_out_of_undo(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(false, cx);
        cx.executor().allow_parking();
        let original = view.update(cx, |v, _| v.editor.document.image.clone());
        let effect = sharex_imaging::effects::catalog().iter().find(|d| d.id == "brightness").expect("the brightness effect");
        view.update_in(cx, |v, window, cx| v.choose_effect(effect, window, cx));
        cx.run_until_parked();
        view.update_in(cx, |v, window, cx| {
            let changes = v.editor.delete_selected();
            assert!(changes.any());
            v.cancel_effect(window, cx);
            assert!(Arc::ptr_eq(&v.editor.document.image, &original));
            v.editor.undo();
            assert_eq!(v.editor.document.annotations.len(), 1);
            assert!(Arc::ptr_eq(&v.editor.document.image, &original), "undo brought the preview back");
        });
    }

    /// The favorites menu can start an effect while another one's panel is open: the first one's preview was never
    /// applied, so the second starts from the original.
    #[gpui::test]
    fn an_effect_chosen_over_an_open_one_starts_from_the_original(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(false, cx);
        cx.executor().allow_parking();
        let original = view.update(cx, |v, _| v.editor.document.image.clone());
        let find = |id| sharex_imaging::effects::find(id).unwrap();
        view.update_in(cx, |v, window, cx| {
            v.choose_effect(find("brightness"), window, cx);
            v.set_effect_value(0, sharex_imaging::effects::Value::Number(-50.0), false, window, cx);
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while view.update(cx, |v, _| Arc::ptr_eq(&v.editor.document.image, &original)) {
            assert!(std::time::Instant::now() < deadline, "no preview");
            std::thread::sleep(Duration::from_millis(2));
            cx.run_until_parked();
        }
        view.update_in(cx, |v, window, cx| {
            v.choose_effect(find("contrast"), window, cx);
            assert!(Arc::ptr_eq(&v.editor.document.image, &original));
            v.cancel_effect(window, cx);
            assert!(Arc::ptr_eq(&v.editor.document.image, &original));
        });
    }

    /// The closed hand shows from the press of the middle button to its release, seen or not (`StopPanning`).
    #[gpui::test]
    fn a_pan_ends_with_its_button(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(false, cx);
        let cursor = |cx: &mut VisualTestContext| {
            draw_frame(cx);
            view.update(cx, |v, cx| v.canvas_frame(Theme::get(cx).palette.clone()).cursor)
        };
        let at = point(px(200.0), px(200.0));
        let drawn = std::rc::Rc::new(std::cell::Cell::new(0));
        let _drawn = cx.update(|_, cx| {
            let drawn = drawn.clone();
            cx.observe(&view, move |_, _| drawn.set(drawn.get() + 1))
        });
        cx.simulate_mouse_down(at, MouseButton::Middle, Default::default());
        assert_eq!(cursor(cx), CursorStyle::ClosedHand);
        let before = drawn.get();
        cx.simulate_mouse_up(at, MouseButton::Middle, Default::default());
        assert!(drawn.get() > before, "the release asks for a frame with the usual cursor");
        assert_ne!(cursor(cx), CursorStyle::ClosedHand);

        cx.simulate_mouse_down(at, MouseButton::Middle, Default::default());
        cx.simulate_mouse_move(at + point(px(5.0), px(0.0)), None, Default::default());
        assert!(view.read_with(cx, |v, _| v.panning.is_none()), "a move without the button ends the pan");
    }

    /// A pan with the middle button goes past the image's edges, whether the image fits the canvas or not, and leaves a
    /// part of it in view. Zoom to fit, an image of another size and the canvas size tool put it back.
    #[gpui::test]
    fn a_pan_drags_the_image_past_its_edges(cx: &mut gpui::TestAppContext) {
        for (width, height) in [(400, 300), (4000, 3000)] {
            let (view, cx) = editor_of(width, height, false, cx);
            draw_frame(cx);
            let origin = |cx: &mut VisualTestContext| view.read_with(cx, |v, _| v.placement.origin);
            let pan = |cx: &mut VisualTestContext, x: f32, y: f32| {
                let from = view.read_with(cx, |v, _| v.placement.host.center());
                cx.simulate_mouse_down(from, MouseButton::Middle, Default::default());
                cx.simulate_mouse_move(from + point(px(x), px(y)), MouseButton::Middle, Default::default());
                cx.simulate_mouse_up(from + point(px(x), px(y)), MouseButton::Middle, Default::default());
                draw_frame(cx);
            };
            let rest = origin(cx);
            pan(cx, 60.0, 40.0);
            assert_eq!(origin(cx), rest + point(px(60.0), px(40.0)), "{width}: the image follows the pointer and stays there");

            // A zoom keeps the image point under the pointer, in the overdragged place too.
            let anchor = rest + point(px(160.0), px(140.0));
            let before = view.read_with(cx, |v, _| v.placement.to_image(anchor));
            view.update(cx, |v, cx| v.step_zoom(true, Some(anchor), cx));
            draw_frame(cx);
            let after = view.read_with(cx, |v, _| v.placement.to_image(anchor));
            assert!((before.x - after.x).abs() < 1.0 && (before.y - after.y).abs() < 1.0, "{width}: {before:?} -> {after:?}");

            for far in [-20000.0, 20000.0] {
                pan(cx, far, far);
                view.read_with(cx, |v, _| {
                    let (w, h) = v.content_size();
                    let seen = Bounds::new(v.placement.origin, size(px(w), px(h))).intersect(&v.placement.host).size;
                    let host = v.placement.host.size;
                    assert!(f32::from(seen.width) >= w.min(f32::from(host.width) * 0.25) - 1.0, "{width}: {seen:?}");
                    assert!(f32::from(seen.height) >= h.min(f32::from(host.height) * 0.25) - 1.0, "{width}: {seen:?}");
                });
            }

            let over = |cx: &mut VisualTestContext| view.read_with(cx, |v, _| v.overdrag != Point::default());
            assert!(over(cx));
            view.update_in(cx, |v, window, cx| v.zoom_to_fit(window, cx));
            draw_frame(cx);
            assert!(!over(cx), "{width}: zoom to fit");
            pan(cx, 9000.0, 9000.0);
            assert!(over(cx));
            view.update_in(cx, |v, window, cx| v.toggle_canvas_size(window, cx));
            draw_frame(cx);
            assert!(!over(cx), "{width}: the canvas size tool");
            view.update(cx, |v, cx| v.cancel_canvas_size(cx));
            draw_frame(cx);
            pan(cx, 9000.0, 9000.0);
            assert!(over(cx));
            view.update_in(cx, |v, window, cx| {
                let changes = v.editor.resize_canvas(-10, 0, 0, 0, v.editor.options.canvas_fill_color);
                v.apply(changes, window, cx);
            });
            draw_frame(cx);
            assert!(!over(cx), "{width}: an image of another size");
        }
    }

    /// A shape whose release the window never saw, as another program had the mouse, is finished as it was last drawn, in
    /// one undo step.
    #[gpui::test]
    fn a_shape_let_go_out_of_sight_is_finished(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(false, cx);
        view.update(cx, |v, _| v.editor.tool = EditorTool::Rectangle);
        draw_frame(cx);
        let at = |x: f32, y: f32| view.read_with(cx, |v, _| v.placement.to_window(sharex_annotate::Point::new(x, y)));
        let (from, to, back) = (at(200.0, 200.0), at(260.0, 240.0), at(210.0, 280.0));
        cx.simulate_mouse_down(from, MouseButton::Left, Default::default());
        cx.simulate_mouse_move(to, MouseButton::Left, Default::default());
        assert!(view.read_with(cx, |v, _| v.editor.is_interacting()));
        cx.simulate_mouse_move(back, None, Default::default());
        view.update(cx, |v, _| {
            assert!(!v.pointer_down && !v.editor.is_interacting());
            let bounds = v.editor.document.annotations.last().expect("the rectangle").bounds(|_| 0.0);
            assert_eq!((bounds.width().round(), bounds.height().round()), (60.0, 40.0));
            assert!(v.editor.can_undo());
        });
    }

    /// An image opened while the last one is still being saved doesn't take that one's file, which the next save would
    /// overwrite.
    #[gpui::test]
    fn a_save_that_ends_after_another_image_was_opened_leaves_it_alone(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(false, cx);
        let done: std::rc::Rc<std::cell::RefCell<Option<SaveDone>>> = Default::default();
        let save = |done: &std::rc::Rc<std::cell::RefCell<Option<SaveDone>>>| -> SaveRequest {
            let done = done.clone();
            std::rc::Rc::new(move |_, _, saved, _| *done.borrow_mut() = Some(saved))
        };
        view.update_in(cx, |v, window, cx| {
            v.config.services.save = Some(save(&done));
            v.save(false, window, cx);
            v.load(image::RgbaImage::new(90, 70), Some("second.png".into()), window, cx);
        });
        let first = done.borrow_mut().take().expect("the host was asked to save");
        cx.update(|_, cx| cx.defer(move |cx| first(SaveOutcome::Saved("first.png".into()), cx)));
        view.update_in(cx, |v, window, cx| {
            assert_eq!(v.file_path.as_deref(), Some(std::path::Path::new("second.png")));
            assert!(!v.saving);
            v.save(false, window, cx);
        });
        let second = done.borrow_mut().take().expect("the host was asked to save");
        cx.update(|_, cx| cx.defer(move |cx| second(SaveOutcome::Saved("saved.png".into()), cx)));
        assert_eq!(view.read_with(cx, |v, _| v.file_path.clone()), Some("saved.png".into()));
    }

    /// Auto close editor on task closes the editor after a save or a cancelled dialog, but not with an image that could
    /// not be saved.
    #[gpui::test]
    fn a_failed_save_keeps_the_editor_open(cx: &mut gpui::TestAppContext) {
        for save_as in [false, true] {
            for (outcome, closes) in [(SaveOutcome::Failed, false), (SaveOutcome::NotSaved, true), (SaveOutcome::Saved("saved.png".into()), true)] {
                let (view, cx) = editor(false, cx);
                let ended = outcome.clone();
                view.update_in(cx, |v, window, cx| {
                    v.editor.options.auto_close_editor_on_task = true;
                    let request: SaveRequest = std::rc::Rc::new(move |_, _, done, cx| {
                        let outcome = ended.clone();
                        cx.defer(move |cx| done(outcome, cx));
                    });
                    v.config.services.save = Some(request.clone());
                    v.config.services.save_as = Some(request);
                    v.save(save_as, window, cx);
                });
                assert_eq!(view.read_with(cx, |v, _| v.close_confirmed), closes, "{outcome:?}, save as: {save_as}");
            }
        }
    }

    /// The same for an image that could not be copied, which the notification says.
    #[gpui::test]
    fn a_failed_copy_keeps_the_editor_open_and_says_so(cx: &mut gpui::TestAppContext) {
        for (copied, auto_close) in [(false, false), (false, true), (true, false), (true, true)] {
            let (view, cx) = editor(false, cx);
            view.update_in(cx, |v, window, cx| {
                v.editor.options.auto_close_editor_on_task = auto_close;
                v.config.services.copy = Some(std::rc::Rc::new(move |_, _| copied));
                v.copy_to_clipboard(window, cx);
                assert_eq!(v.close_confirmed, copied && auto_close);
                let text = v.notification.as_ref().map(|n| n.text.to_string());
                let wanted = if copied { s::MainViewModel_ImageCopiedToClipboard } else { s::EditorView_FailedToCopyImageToClipboard };
                assert_eq!(text, (!v.close_confirmed).then(|| tr(wanted).to_string()));
            });
        }
    }

    #[gpui::test]
    fn opening_an_image_closes_the_canvas_size_tool(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(false, cx);
        view.update_in(cx, |v, window, cx| {
            v.toggle_canvas_size(window, cx);
            assert!(v.canvas_size_active());
            v.load(image::RgbaImage::new(900, 700), None, window, cx);
            assert!(!v.canvas_size_active());
            assert_eq!(v.room, (0.0, 0.0));
        });
    }

    /// Where the annotations' layer is painted, from the image's corner.
    fn layer_offset(view: &Entity<EditorView>, cx: &mut VisualTestContext) -> (f32, f32, f32) {
        view.update(cx, |v, _| {
            let layer = v.layers.below_bounds().expect("the annotations have a layer");
            let origin = v.placement.origin;
            (f32::from(layer.origin.x - origin.x), f32::from(layer.origin.y - origin.y), f32::from(origin.x))
        })
    }

    /// Steps the running transition to its end, checking on every frame that the layer is where it was on the image.
    /// Returns how far the image moved.
    fn follow(
        view: &Entity<EditorView>,
        cx: &mut VisualTestContext,
        before: (f32, f32, f32),
        transition: fn(&mut PanelTransitions) -> &mut crate::transition::Transition,
    ) -> f32 {
        // The frame that sees the panel flip starts the transition.
        cx.update(|window, _| window.refresh());
        draw_frame(cx);
        let mut positions = 0;
        let mut last = before.2;
        for step in 0..6 {
            view.update(cx, |v, cx| {
                transition(&mut v.anim).age(Duration::from_millis(55));
                cx.notify();
            });
            draw_frame(cx);
            let now = layer_offset(view, cx);
            assert!((now.0 - before.0).abs() <= 1.0 && (now.1 - before.1).abs() <= 1.0, "step {step}: {before:?} {now:?}");
            if (now.2 - last).abs() > 0.5 {
                positions += 1;
            }
            last = now.2;
        }
        assert!(positions >= 3, "the canvas moved over several frames, not {positions}");
        // At rest the same placement marks nothing.
        view.update_in(cx, |v, window, _| {
            assert!(!transition(&mut v.anim).animating());
            assert!(!v.layer_dirty);
            let pl = v.layout(window);
            v.follow_canvas(pl);
            assert!(!v.layer_dirty, "an idle frame marks the layer");
        });
        last - before.2
    }

    /// In a window narrower than the toolbars (640px, the editor's minimum), both stay inside it, their rows scrolling
    /// from their left ends, as C#'s `ScrollViewer`s do, where they were centred and cut off at both ends (#1663).
    #[gpui::test]
    fn the_toolbars_stay_inside_a_narrow_window(cx: &mut gpui::TestAppContext) {
        // The Text tool, whose options row is wider than 640px too.
        let (view, cx) = editor(true, cx);
        cx.simulate_resize(size(px(640.0), px(600.0)));
        draw_frame(cx);
        draw_frame(cx);
        let bounds = view.update(cx, |v, _| v.top_toolbar.bounds.get()).expect("the toolbars were measured");
        // Centring may leave half a pixel.
        assert!(bounds.left() >= px(0.0) && bounds.right() <= px(641.0), "{bounds:?}");
    }

    /// A top toolbar dragged down over the bottom toolbar takes the clicks where they overlap (`TopToolbarHost`'s
    /// `ZIndex="1"`, #1700): a click on the Zoom button, now under the top toolbar, leaves its picker closed.
    #[gpui::test]
    fn a_top_toolbar_dragged_over_the_bottom_toolbar_takes_its_clicks(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(false, cx);
        // The Select tool has no options row, so the top toolbar is the main toolbar alone, and a click on the canvas
        // draws nothing.
        view.update(cx, |v, cx| {
            v.editor.set_tool(EditorTool::Select);
            v.editor.select(None);
            cx.notify();
        });
        cx.simulate_resize(size(px(1280.0), px(800.0)));
        draw_frame(cx);
        draw_frame(cx);
        // From the left along the bottom toolbar's middle, the first thing that opens a popup is the Zoom button.
        let y = px(800.0 - 24.0);
        let zoom = (0..320).map(|i| px(i as f32 * 4.0)).find(|&x| {
            cx.simulate_click(gpui::point(x, y), gpui::Modifiers::default());
            draw_frame(cx);
            view.update(cx, |v, cx| {
                let open = v.popup.take();
                cx.notify();
                open
            }) == Some(Popup::Zoom)
        });
        let zoom = gpui::point(zoom.expect("a click opened the Zoom picker") + px(8.0), y);
        draw_frame(cx);
        // Drag the top toolbar down until its top is 10px above that point.
        let bounds = view.update(cx, |v, _| v.top_toolbar.bounds.get()).expect("the toolbars were measured");
        assert!(bounds.left() < zoom.x && zoom.x < bounds.right(), "the top toolbar spans the Zoom button: {bounds:?} {zoom:?}");
        view.update(cx, |v, cx| {
            v.top_toolbar.offset = gpui::Point::new(0.0, f32::from(zoom.y - bounds.top()) - 10.0);
            cx.notify();
        });
        draw_frame(cx);
        draw_frame(cx);
        let drawn = view.update(cx, |v, _| v.top_toolbar.drawn.get());
        assert!(f32::from(bounds.top()) + drawn.y < f32::from(zoom.y) && f32::from(bounds.bottom()) + drawn.y > f32::from(zoom.y), "the top toolbar covers the Zoom button: {bounds:?} {drawn:?} {zoom:?}");
        cx.simulate_click(zoom, gpui::Modifiers::default());
        draw_frame(cx);
        assert!(view.update(cx, |v, _| v.popup) != Some(Popup::Zoom), "the click went to the bottom toolbar under the top one");
    }

    #[gpui::test]
    fn the_annotations_follow_the_canvas_while_the_background_panel_moves(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(false, cx);
        for _open_then_close in 0..2 {
            let before = layer_offset(&view, cx);
            view.update(cx, |v, cx| v.toggle_background_panel(cx));
            assert!(follow(&view, cx, before, |a| &mut a.background).abs() > 50.0);
        }
    }

    #[gpui::test]
    fn the_annotations_follow_the_canvas_while_the_effect_panel_moves(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(false, cx);
        let before = layer_offset(&view, cx);
        // One that keeps the image's size: the preview of Auto crop turns the white image into a single pixel.
        let effect = sharex_imaging::effects::find("brightness").expect("the brightness effect");
        // The effect's preview runs on a thread of its own: let the test scheduler wait for it instead of finding it
        // active mid-test.
        cx.executor().allow_parking();
        view.update_in(cx, |v, window, cx| v.choose_effect(effect, window, cx));
        cx.run_until_parked();
        assert!(follow(&view, cx, before, |a| &mut a.effect_panel) < -50.0);
        let before = layer_offset(&view, cx);
        view.update_in(cx, |v, window, cx| v.cancel_effect(window, cx));
        assert!(follow(&view, cx, before, |a| &mut a.effect_panel) > 50.0);
    }

    #[gpui::test]
    fn the_other_shapes_follow_the_canvas_while_a_text_is_typed(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(true, cx);
        let before = layer_offset(&view, cx);
        view.update(cx, |v, cx| v.toggle_background_panel(cx));
        follow(&view, cx, before, |a| &mut a.background);
        // A window resize moves the canvas by whole pixels, which leaves the cached layers' keys the same.
        let before = layer_offset(&view, cx);
        let viewport = cx.update(|window, _| window.viewport_size());
        cx.simulate_resize(size(viewport.width - px(200.0), viewport.height));
        draw_frame(cx);
        let now = layer_offset(&view, cx);
        assert!(now.2 < before.2 - 50.0, "the canvas moved: {before:?} {now:?}");
        assert!((now.0 - before.0).abs() <= 1.0 && (now.1 - before.1).abs() <= 1.0, "{before:?} {now:?}");
        assert!(view.update(cx, |v, _| v.editor.editing_text().is_some()));
    }

    #[gpui::test]
    fn the_other_shapes_follow_the_canvas_while_a_shape_is_dragged(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(false, cx);
        view.update(cx, |v, cx| {
            // A second rectangle, pressed on its edge and moved, not released.
            v.editor.set_tool(EditorTool::Rectangle);
            v.editor.press(P::new(200.0, 150.0), Modifiers::default());
            v.editor.drag(P::new(300.0, 220.0), Modifiers::default());
            v.editor.release(P::new(300.0, 220.0), Modifiers::default());
            v.editor.set_tool(EditorTool::Select);
            v.editor.press(P::new(200.0, 185.0), Modifiers::default());
            v.editor.drag(P::new(210.0, 195.0), Modifiers::default());
            assert!(v.editor.interacting_id().is_some() && v.editor.interaction_changed());
            v.layer_dirty = true;
            cx.notify();
        });
        draw_frame(cx);
        // The layer under the dragged shape holds the first rectangle.
        let before = layer_offset(&view, cx);
        view.update(cx, |v, cx| v.toggle_background_panel(cx));
        follow(&view, cx, before, |a| &mut a.background);
        // A window resize moves the canvas by whole pixels, which leaves the cached layers' keys the same.
        let before = layer_offset(&view, cx);
        let viewport = cx.update(|window, _| window.viewport_size());
        cx.simulate_resize(size(viewport.width - px(200.0), viewport.height));
        draw_frame(cx);
        let now = layer_offset(&view, cx);
        assert!(now.2 < before.2 - 50.0, "the canvas moved: {before:?} {now:?}");
        assert!((now.0 - before.0).abs() <= 1.0 && (now.1 - before.1).abs() <= 1.0, "{before:?} {now:?}");
        assert!(view.update(cx, |v, _| v.editor.interacting_id().is_some()));
    }

    /// Two overlapping filled rectangles, red under blue, on the editor's image (the red one is the rectangle
    /// `editor()` drew; the blue one is drawn from outside it so that the press does not pick the red one).
    fn red_under_blue(cx: &mut VisualTestContext, view: &Entity<EditorView>) -> (uuid::Uuid, uuid::Uuid) {
        view.update(cx, |v, cx| {
            v.editor.set_tool(EditorTool::Rectangle);
            let red = v.editor.document.annotations[0].id;
            v.editor.select(Some(red));
            v.editor.modify_selected(|a| a.fill_color = sharex_theme::Rgba8::argb(0xFFFF0000));
            v.editor.press(P::new(180.0, 150.0), Modifiers::default());
            v.editor.drag(P::new(100.0, 80.0), Modifiers::default());
            v.editor.release(P::new(100.0, 80.0), Modifiers::default());
            let blue = v.editor.document.annotations[1].id;
            v.editor.modify_selected(|a| a.fill_color = sharex_theme::Rgba8::argb(0xFF0000FF));
            v.editor.set_tool(EditorTool::Select);
            v.layer_dirty = true;
            cx.notify();
            (red, blue)
        })
    }

    /// The colour the drawn annotations have where the rectangles overlap (image pixel 120, 100), after a frame.
    fn overlap_color(cx: &mut VisualTestContext, view: &Entity<EditorView>) -> [u8; 4] {
        draw_frame(cx);
        view.update(cx, |v, _| {
            let at = v.placement.to_window(P::new(120.0, 100.0));
            v.layers.below_color_at(at).expect("the overlap is in the layer")
        })
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    fn press_key(cx: &mut VisualTestContext, view: &Entity<EditorView>, key: &'static str, is_held: bool) {
        let event = KeyDownEvent { keystroke: gpui::Keystroke::parse(key).unwrap(), is_held, prefer_character_input: false };
        view.update_in(cx, |v, window, cx| v.on_key_down(&event, window, cx));
    }

    /// Y answers the unsaved changes prompt with Yes (save, then close) once: the held key's repeats start no second
    /// save (#1711). Ctrl+Y doesn't answer, and N answers No.
    #[gpui::test]
    fn y_and_n_answer_the_exit_confirmation_once(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(false, cx);
        let saves = std::rc::Rc::new(std::cell::Cell::new(0));
        let counted = saves.clone();
        let open_prompt = |cx: &mut VisualTestContext| {
            view.update_in(cx, |v, window, cx| {
                v.editor.options.show_exit_confirmation = true;
                v.request_close(window, cx);
                assert!(matches!(v.modal, Some(Modal::ConfirmExit)));
            })
        };
        view.update(cx, |v, _| {
            // The host's save fails, so the editor stays open after Yes.
            v.config.services.save = Some(std::rc::Rc::new(move |_, _, done, cx| {
                counted.set(counted.get() + 1);
                cx.defer(move |cx| done(SaveOutcome::Failed, cx));
            }));
        });
        open_prompt(cx);
        // Other keys don't answer it, and don't reach the editor behind it: Ctrl+Z doesn't undo the rectangle.
        press_key(cx, &view, "ctrl-y", false);
        press_key(cx, &view, "ctrl-z", false);
        press_key(cx, &view, "x", false);
        assert_eq!(saves.get(), 0);
        assert!(view.update(cx, |v, _| matches!(v.modal, Some(Modal::ConfirmExit)) && v.editor.document.annotations.len() == 1));
        // Escape keeps editing.
        press_key(cx, &view, "escape", false);
        assert!(view.update(cx, |v, _| v.modal.is_none() && !v.close_confirmed));

        open_prompt(cx);
        press_key(cx, &view, "shift-y", false);
        press_key(cx, &view, "y", true);
        press_key(cx, &view, "y", true);
        assert_eq!(saves.get(), 1);
        assert!(view.update(cx, |v, _| v.modal.is_none() && !v.close_confirmed));

        // A repeat that arrives while the prompt is open answers nothing either.
        open_prompt(cx);
        press_key(cx, &view, "n", true);
        assert!(view.update(cx, |v, _| matches!(v.modal, Some(Modal::ConfirmExit))));
        press_key(cx, &view, "n", false);
        assert_eq!(saves.get(), 1);
        assert!(view.update(cx, |v, _| v.modal.is_none() && v.close_confirmed));
    }

    fn click(cx: &mut VisualTestContext, view: &Entity<EditorView>, x: f32, y: f32) {
        view.update_in(cx, |v, window, cx| {
            let position = v.placement.to_window(P::new(x, y));
            let modifiers = gpui::Modifiers::default();
            v.on_mouse_down(&MouseDownEvent { button: MouseButton::Left, position, modifiers, click_count: 1, first_mouse: false }, window, cx);
            v.on_mouse_up(&MouseUpEvent { button: MouseButton::Left, position, modifiers, click_count: 1 }, window, cx);
        });
    }

    fn order(cx: &mut VisualTestContext, view: &Entity<EditorView>) -> Vec<uuid::Uuid> {
        view.update(cx, |v, _| v.editor.document.annotations.iter().map(|a| a.id).collect())
    }

    /// Home, End, Page Up and Page Down each change what the canvas draws on top (#1574): the document's order and
    /// the colour drawn where two shapes overlap agree after every move, and after deselecting.
    #[gpui::test]
    fn the_z_order_keys_change_which_annotation_is_drawn_on_top(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(false, cx);
        let (red, blue) = red_under_blue(cx, &view);
        assert_eq!(overlap_color(cx, &view), BLUE);
        view.update(cx, |v, _| v.editor.select(Some(red)));
        for (key, expected_order, expected_color) in [
            ("home", [blue, red], RED),
            ("end", [red, blue], BLUE),
            ("pageup", [blue, red], RED),
            ("pagedown", [red, blue], BLUE),
        ] {
            press_key(cx, &view, key, false);
            assert_eq!(order(cx, &view), expected_order, "{key}");
            assert_eq!(overlap_color(cx, &view), expected_color, "{key}");
        }
        press_key(cx, &view, "home", false);
        view.update_in(cx, |v, window, cx| {
            let changes = v.editor.select(None);
            v.apply(changes, window, cx);
        });
        assert_eq!(overlap_color(cx, &view), RED, "deselected");
    }

    /// The same by the mouse: a click on the top shape selects it, End sends it to the back, and a click on the empty
    /// image deselects, leaving the other shape on top.
    #[gpui::test]
    fn a_shape_picked_by_a_click_stays_at_the_back_after_deselecting(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(false, cx);
        let (red, blue) = red_under_blue(cx, &view);
        click(cx, &view, 120.0, 100.0);
        assert_eq!(view.update(cx, |v, _| v.editor.selected_id()), Some(blue));
        press_key(cx, &view, "end", false);
        assert_eq!(overlap_color(cx, &view), RED);
        click(cx, &view, 350.0, 280.0);
        assert_eq!(view.update(cx, |v, _| v.editor.selected_id()), None);
        assert_eq!(order(cx, &view), vec![blue, red]);
        assert_eq!(overlap_color(cx, &view), RED);
    }

    /// Overlapping numbered steps: the drawn layer changes with the order too.
    #[gpui::test]
    fn the_order_of_overlapping_steps_changes_what_is_drawn(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(false, cx);
        view.update(cx, |v, cx| {
            v.editor.clear_annotations();
            v.editor.set_tool(EditorTool::Step);
            v.editor.press(P::new(60.0, 60.0), Modifiers::default());
            v.editor.release(P::new(60.0, 60.0), Modifiers::default());
            v.editor.press(P::new(200.0, 200.0), Modifiers::default());
            v.editor.release(P::new(200.0, 200.0), Modifiers::default());
            v.editor.nudge_selected(-125.0, -135.0);
            v.editor.set_tool(EditorTool::Select);
            v.layer_dirty = true;
            cx.notify();
        });
        draw_frame(cx);
        let ids = order(cx, &view);
        let drawn = |cx: &mut VisualTestContext| view.update(cx, |v, _| v.layers.below_bytes().unwrap());
        let (first_on_top, second_on_top) = (drawn(cx), ids.clone());
        view.update(cx, |v, _| v.editor.select(Some(ids[1])));
        press_key(cx, &view, "end", false);
        draw_frame(cx);
        assert_eq!(order(cx, &view), vec![ids[1], ids[0]]);
        assert_ne!(drawn(cx), first_on_top, "the step that was under is on top");
        press_key(cx, &view, "home", false);
        draw_frame(cx);
        assert_eq!(order(cx, &view), second_on_top);
        assert_eq!(drawn(cx), first_on_top);
    }

    /// An editor of `width` x `height` pixels with "Zoom to fit on open" on or off, before its first frame.
    fn editor_of(width: u32, height: u32, fit_on_open: bool, cx: &mut gpui::TestAppContext) -> (Entity<EditorView>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui::component::init(cx);
            Theme::init(cx, sharex_theme::ThemeKind::Dark);
        });
        cx.add_window_view(|_, cx| {
            let image = image::RgbaImage::from_pixel(width, height, image::Rgba([255, 255, 255, 255]));
            let options = EditorOptions { zoom_to_fit_on_open: fit_on_open, ..EditorOptions::default() };
            EditorView::new(image, options, EditorConfig::default(), cx)
        })
    }

    fn zoom_of(view: &Entity<EditorView>, cx: &mut VisualTestContext) -> f32 {
        view.update(cx, |v, _| v.zoom)
    }

    /// "Zoom to fit on open" (#1573): an image larger than the canvas opens zoomed to fit once the view has its size;
    /// with the option off, or an image that fits, it opens at 100%.
    #[gpui::test]
    fn a_large_image_opens_zoomed_to_fit_when_the_option_is_on(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor_of(3840, 2160, true, cx);
        draw_frame(cx);
        let (viewport, scale) = cx.update(|window, _| (window.viewport_size(), window.scale_factor()));
        // The canvas less its 8px margins and the 24px fit margin; the fit ratio in window pixels times the scale, as
        // the zoom counts device pixels (#1776).
        let expected = ((f32::from(viewport.width) - 40.0) / 3840.0).min((f32::from(viewport.height) - 40.0) / 2160.0) * scale;
        assert!(expected < 1.0);
        assert_eq!(zoom_of(&view, cx), expected);
        // The image fits the canvas, and the layers are drawn for that zoom.
        view.update(cx, |v, _| assert_eq!(v.placement.zoom, effective_zoom(expected, scale)));
    }

    #[gpui::test]
    fn the_image_opens_at_100_percent_with_the_option_off_or_when_it_fits(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor_of(3840, 2160, false, cx);
        draw_frame(cx);
        assert_eq!(zoom_of(&view, cx), 1.0, "option off");
        let (view, cx) = editor_of(400, 300, true, cx);
        draw_frame(cx);
        assert_eq!(zoom_of(&view, cx), 1.0, "a small image is not magnified");
    }

    #[gpui::test]
    fn the_image_is_fitted_once_and_a_loaded_image_is_fitted_again(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor_of(3840, 2160, true, cx);
        draw_frame(cx);
        let fitted = zoom_of(&view, cx);
        assert!(fitted < 1.0);
        // The user zooms to 100%: later frames leave it.
        view.update(cx, |v, cx| v.set_zoom(1.0, None, cx));
        draw_frame(cx);
        draw_frame(cx);
        assert_eq!(zoom_of(&view, cx), 1.0, "fitted once");
        // A new image replaces it (File > Open): it is fitted too, as C# does when the annotations are cleared.
        view.update_in(cx, |v, window, cx| v.load(image::RgbaImage::from_pixel(4000, 3000, image::Rgba([0, 0, 0, 255])), None, window, cx));
        draw_frame(cx);
        let (viewport, scale) = cx.update(|window, _| (window.viewport_size(), window.scale_factor()));
        let expected = ((f32::from(viewport.width) - 40.0) / 4000.0).min((f32::from(viewport.height) - 40.0) / 3000.0) * scale;
        assert_eq!(zoom_of(&view, cx), expected);
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    /// 100% zoom shows one image pixel per device pixel at any display scale (`EffectiveZoom => Zoom / _dpiScale`,
    /// #1776): a 900 pixel wide image is 900 device pixels wide at 100%, 1800 at 200%.
    #[test]
    fn the_zoom_counts_device_pixels_at_every_scale() {
        for (scale, window_px) in [(1.0, 900.0), (1.25, 720.0), (1.5, 600.0), (2.0, 450.0)] {
            let z = effective_zoom(1.0, scale);
            assert!(close(900.0 * z, window_px), "{scale}: {} window pixels", 900.0 * z);
            assert!(close(900.0 * z * scale, 900.0), "{scale}: {} device pixels", 900.0 * z * scale);
            assert!(close(900.0 * effective_zoom(2.0, scale) * scale, 1800.0), "{scale} at 200%");
            assert!(close(900.0 * effective_zoom(0.5, scale) * scale, 450.0), "{scale} at 50%");
        }
        // A scale the window can't report counts as 1, and the smallest is 0.01 (`DpiScale`'s `Math.Max(0.01, …)`).
        assert_eq!(effective_zoom(1.0, f32::NAN), 1.0);
        assert!(close(effective_zoom(1.0, 0.0), 100.0));
    }

    /// Zoom to Fit fits the image in device pixels: the fit ratio in window pixels times the scale, at most 400% (the
    /// picker's Zoom to Fit) or 100% (on open), at least 25% (`EditorZoomController.ZoomToFit`).
    #[test]
    fn the_fit_zoom_counts_device_pixels() {
        // A 1024x776 canvas less the 24px fit margin: 1000x752 window pixels.
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let fit = fit_zoom(1024.0, 776.0, 1000.0, 1000.0, scale, FIT_MAX_ZOOM);
            assert!(close(fit, 0.752 * scale), "{scale}: {fit}");
            // The fitted image is as tall as the canvas, in window and in device pixels.
            assert!(close(1000.0 * effective_zoom(fit, scale), 752.0), "{scale}");
            assert!(close(1000.0 * effective_zoom(fit, scale) * scale, 752.0 * scale), "{scale}");
            assert!(close(fit_zoom(1024.0, 776.0, 2000.0, 100.0, scale, FIT_MAX_ZOOM), 0.5 * scale), "{scale}: the smaller ratio");
        }
        // Zoom to Fit magnifies a small image, up to 400%; on open an image that fits stays at 100%.
        assert_eq!(fit_zoom(1024.0, 776.0, 400.0, 300.0, 1.0, FIT_MAX_ZOOM), 2.5);
        assert_eq!(fit_zoom(1024.0, 776.0, 400.0, 300.0, 1.0, 1.0), 1.0);
        assert_eq!(fit_zoom(1024.0, 776.0, 100.0, 100.0, 1.5, FIT_MAX_ZOOM), 4.0);
        // At 150% a 1000 pixel image fits 1128 device pixels: 112.8% from the picker, 100% on open.
        assert!(close(fit_zoom(1024.0, 776.0, 1000.0, 1000.0, 1.5, FIT_MAX_ZOOM), 1.128));
        assert_eq!(fit_zoom(1024.0, 776.0, 1000.0, 1000.0, 1.5, 1.0), 1.0);
        // A huge image stops at 25%.
        assert_eq!(fit_zoom(1024.0, 776.0, 20000.0, 20000.0, 1.25, FIT_MAX_ZOOM), 0.25);
    }

    /// The canvas follows the window's scale: after a move to a 125% or 150% monitor the image is still one image pixel
    /// per device pixel at 100%, and the zoom the picker shows stays (`UpdateDpiScaleFromTopLevel`).
    #[gpui::test]
    fn a_move_to_another_scale_keeps_one_image_pixel_per_device_pixel(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor_of(300, 200, false, cx);
        for scale in [1.25, 1.5, 1.0, 2.0] {
            cx.simulate_scale_factor_change(scale);
            draw_frame(cx);
            assert_eq!(cx.update(|window, _| window.scale_factor()), scale);
            assert_eq!(zoom_of(&view, cx), 1.0);
            view.update(cx, |v, _| {
                let pl = v.placement;
                let width = f32::from(pl.to_window(sharex_annotate::Point::new(300.0, 0.0)).x - pl.origin.x);
                assert!(close(width * scale, 300.0), "{scale}: {} device pixels", width * scale);
                // The image's corner is on a device pixel, so it is drawn without blending.
                let x = f32::from(pl.origin.x) * scale;
                assert!(close(x, x.round()), "{scale}: the image starts at device x {x}");
            });
        }
    }

    /// Ctrl + wheel and the zoom steps keep the image point under the pointer at 125% and 150%, and step through the
    /// picker's levels in its units (`EditorZoomController`'s anchor maths).
    #[gpui::test]
    fn zooming_at_the_pointer_keeps_its_image_point_at_a_scaled_display(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor_of(4000, 3000, false, cx);
        for scale in [1.25, 1.5] {
            cx.simulate_scale_factor_change(scale);
            view.update(cx, |v, cx| v.set_zoom(1.0, None, cx));
            draw_frame(cx);
            let anchor = view.update(cx, |v, _| v.placement.host.center() + point(px(-120.0), px(80.0)));
            let before = view.update(cx, |v, _| v.placement.to_image(anchor));
            view.update(cx, |v, cx| v.step_zoom(true, Some(anchor), cx));
            draw_frame(cx);
            assert_eq!(zoom_of(&view, cx), 1.25, "{scale}: one step up from 100%");
            let after = view.update(cx, |v, _| v.placement.to_image(anchor));
            assert!((before.x - after.x).abs() < 1.0 && (before.y - after.y).abs() < 1.0, "{scale}: {before:?} -> {after:?}");
            view.update(cx, |v, _| assert!(close(v.placement.zoom, 1.25 / scale), "{scale}: {}", v.placement.zoom));
        }
    }

    /// The gestures of the entries of a menu, as written.
    fn gestures(entries: &[MenuEntry]) -> Vec<String> {
        entries
            .iter()
            .filter_map(|e| match e {
                MenuEntry::Item { gesture, .. } => gesture.as_ref().map(|g| g.to_string()),
                _ => None,
            })
            .collect()
    }

    /// #1575: the menus name the shortcut key of the system: Ctrl, and Cmd on macOS, where Cmd does what Ctrl does
    /// (D161). The keys without it (Home, PageUp, Escape) read the same everywhere.
    #[gpui::test]
    fn the_menus_and_tooltips_name_the_shortcut_key_of_the_system(cx: &mut gpui::TestAppContext) {
        let (view, cx) = editor(false, cx);
        let key = if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" };
        let other = if cfg!(target_os = "macos") { "Ctrl" } else { "Cmd" };
        let (file, context) = view.update(cx, |v, cx| (gestures(&v.file_menu(cx)), gestures(&v.context_menu_entries(cx))));
        for expected in ["N", "O", "S", "Shift+S"] {
            assert!(file.contains(&format!("{key}+{expected}")), "{file:?}");
        }
        for expected in ["Z", "Y", "Shift+F", "X", "Shift+C", "V", "D", "H"] {
            assert!(context.contains(&format!("{key}+{expected}")), "{context:?}");
        }
        for gesture in ["Home", "PageUp", "PageDown", "End"] {
            assert!(context.iter().any(|g| g == gesture), "{context:?}");
        }
        assert!(file.iter().chain(&context).all(|g| !g.contains(other)), "{file:?} {context:?}");
    }
}
