//! Region Capture (`ShareX.ScreenCaptureLib/Presentation/RegionCapture`): a frozen screenshot of every monitor,
//! shown full screen, where the user selects regions (rectangles, ellipses, freehand shapes, or a hovered window) and
//! can annotate them with the Image Editor's tools before they are captured.
//!
//! One borderless, topmost window covers each monitor. All windows render the same [`RegionCapture`] entity,
//! which works in image pixels of the composed virtual screen; each window maps its own monitor's slice.

mod fps;
mod magnifier;
pub mod overlay;
mod paint;
pub mod selection;
mod transparent;

pub use transparent::select_transparent_region;
pub use overlay::{displays_are_x_screens, image_scale, layer_shell_unsupported, match_monitors, overlay_bounds, overlay_open_order, overlay_style, overlay_takes_keys, overlay_window_options, on_wayland, OverlayStyle};

use gpui::{
    canvas, div, point, px, size, AnyWindowHandle, App, AppContext, Bounds, Context, Corners, CursorStyle,
    DispatchPhase, Entity, FocusHandle, HitboxBehavior, InteractiveElement, IntoElement, KeyDownEvent,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, NavigationDirection,
    ParentElement, Pixels, Point, Render, RenderImage, ScrollEvent, StatefulInteractiveElement, Styled,
    Window, WindowHandle, WindowId,
};
use image::RgbaImage;
use paint::{Frame, Mapping, Overlay};
use selection::{CaptureRegion, MagnifierChange, PointD, RectD, RegionShape, ResizeNode};
use sharex_annotate::{Changes, Editor, EditorOptions, EditorTool, PressResult, Rgba8, ToolbarItemOptions};
use sharex_capture::{MonitorInfo, PixelRect, Screenshot, WindowInfo, WindowKind};
use sharex_editor::annotation_canvas::{self, DoubleClick, HoverOutline};
use sharex_editor::annotation_layers::{AnnotationLayers, EffectTextures, LayerTarget};
use sharex_editor::shortcuts;
use sharex_editor::surface::{self, ImageTile};
use sharex_editor::toolbar::{self, Popup, ToolbarHost, ToolbarMetrics};
use sharex_editor::toolbar_items::{HostItem, ItemKind, ToolbarLayout};
use sharex_editor::tools::ToolbarItem;
use sharex_l10n::screen_capture as sc;
use sharex_render::{EngineMeasure, Renderer, View};
use sharex_ui::{hsla, Theme};
use std::collections::HashMap;
use std::sync::Arc;

/// `RegionCaptureAction`: what a mouse button does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RegionAction {
    None,
    CancelCapture,
    #[default]
    RemoveShapeCancelCapture,
    RemoveShape,
    SwapToolType,
    CaptureFullscreen,
    CaptureActiveMonitor,
    CaptureLastRegion,
    CaptureSelection,
}

/// `RegionCaptureMagnifierScrollAction`: what the mouse wheel does to the magnifier (Ctrl does the other one).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MagnifierScrollAction {
    #[default]
    Resize,
    Zoom,
}

/// `RegionCaptureOptions` and the request flags, the settings Region Capture reads.
#[derive(Clone, Debug)]
pub struct RegionOptions {
    pub quick_capture: bool,
    pub multi_region_mode: bool,
    /// `AvaloniaRegionCaptureRequest.AllowMultipleRegions`: only image captures allow multi region mode.
    pub allow_multiple_regions: bool,
    /// `EnableAnnotations`: false hides the annotation tools (custom region selection).
    pub enable_annotations: bool,
    pub detect_windows: bool,
    /// `DetectControls`: the controls inside windows (buttons, text areas) can be selected by hovering too, not only
    /// windows and their client areas.
    pub detect_controls: bool,
    /// `BackgroundDimStrength`, percent.
    pub background_dim_strength: u8,
    pub dim_all_except_selection: bool,
    pub action_right_click: RegionAction,
    pub action_middle_click: RegionAction,
    pub action_x1_click: RegionAction,
    pub action_x2_click: RegionAction,
    pub magnifier_scroll_action: MagnifierScrollAction,
    pub show_info: bool,
    pub use_custom_info_text: bool,
    pub custom_info_text: String,
    pub show_magnifier: bool,
    pub use_square_magnifier: bool,
    pub magnifier_size: u32,
    pub magnifier_pixel_count: u32,
    pub show_center_crosshair: bool,
    pub show_screen_crosshair: bool,
    /// `ShowFPS`: each window redraws every frame and shows its frames per second in its top right corner.
    pub show_fps: bool,
    /// `ToolbarItems`: Region Capture's own toolbar layout. Empty means the default layout.
    pub toolbar_items: Vec<ToolbarItemOptions>,
    /// `CompactToolbar`: small flat buttons and tight spacing, as in ShareX 21.
    pub compact_toolbar: bool,
    /// `UseCustomToolbarButtonSize` and `ToolbarButtonSize`: scales the toolbar so its buttons are this tall.
    pub use_custom_toolbar_button_size: bool,
    pub toolbar_button_size: u32,
    /// `ToolbarPosition`: the desktop pixel of the toolbar's top centre, saved by dragging it. `None` centres it on
    /// the monitor under the pointer.
    pub toolbar_position: Option<(i32, i32)>,
    /// `ActiveMonitorMode`: the pointer stays on the captured monitor until the capture ends.
    pub active_monitor_mode: bool,
    /// The cursor to show as a movable image annotation, with the desktop pixel of its top left
    /// (`AvaloniaRegionCaptureRequest.CursorBitmap`, `CursorPosition`).
    pub cursor: Option<(RgbaImage, (i32, i32))>,
    /// The last captured regions in desktop pixels (`RegionCaptureIntegration.LastRegionRectangles`), for the
    /// capture last region action.
    pub last_regions: Vec<PixelRect>,
    /// The annotation options Region Capture finished with (tool colors, sizes, toolbar), for the host to keep;
    /// set when it finishes.
    pub editor_options: Option<EditorOptions>,
}

impl Default for RegionOptions {
    fn default() -> Self {
        Self {
            quick_capture: true,
            multi_region_mode: false,
            allow_multiple_regions: false,
            enable_annotations: true,
            detect_windows: true,
            detect_controls: true,
            background_dim_strength: 20,
            dim_all_except_selection: false,
            action_right_click: RegionAction::RemoveShapeCancelCapture,
            action_middle_click: RegionAction::SwapToolType,
            action_x1_click: RegionAction::CaptureFullscreen,
            action_x2_click: RegionAction::CaptureActiveMonitor,
            magnifier_scroll_action: MagnifierScrollAction::Resize,
            show_info: true,
            use_custom_info_text: false,
            custom_info_text: "X: $x, Y: $y$nR: $r, G: $g, B: $b$nHex: $hex".into(),
            show_magnifier: true,
            use_square_magnifier: false,
            magnifier_size: 150,
            magnifier_pixel_count: 15,
            show_center_crosshair: true,
            show_screen_crosshair: false,
            show_fps: false,
            toolbar_items: Vec::new(),
            compact_toolbar: false,
            use_custom_toolbar_button_size: false,
            toolbar_button_size: 32,
            toolbar_position: None,
            active_monitor_mode: false,
            cursor: None,
            last_regions: Vec::new(),
            editor_options: None,
        }
    }
}

/// `RegionCaptureToolbar.RectangleRegionItemId` and the other region shape items.
pub const RECTANGLE_REGION_ITEM_ID: &str = "RegionRectangle";
pub const ELLIPSE_REGION_ITEM_ID: &str = "RegionEllipse";
pub const FREEHAND_REGION_ITEM_ID: &str = "RegionFreehand";

/// `RegionCaptureToolbar.CreateRegionItems`: the rectangle region tool has Tab and the ShareX 21 NumPad0 key, which
/// keep working when it is hidden. The ellipse and freehand region tools are hidden until turned on in the toolbar
/// customization.
pub fn region_host_items() -> [HostItem; 3] {
    [
        HostItem { id: RECTANGLE_REGION_ITEM_ID, name: sc::RegionCaptureWindow_RectangleRegion, icon: sharex_icons::image_editor::REGION, hotkey: "Tab", secondary_hotkey: "NumPad0", visible_by_default: true, begin_group_by_default: false },
        HostItem { id: ELLIPSE_REGION_ITEM_ID, name: sc::RegionCaptureWindow_EllipseRegion, icon: sharex_icons::image_editor::REGION_ELLIPSE, hotkey: "", secondary_hotkey: "", visible_by_default: false, begin_group_by_default: false },
        HostItem { id: FREEHAND_REGION_ITEM_ID, name: sc::RegionCaptureWindow_FreehandRegion, icon: sharex_icons::image_editor::REGION_FREEHAND, hotkey: "", secondary_hotkey: "", visible_by_default: false, begin_group_by_default: false },
    ]
}

/// `RegionCaptureToolbar.CreateItems`: the region items and the annotation tools, without Crop and Cut out.
pub fn region_toolbar_layout(options: &[ToolbarItemOptions], enable_annotations: bool) -> ToolbarLayout {
    ToolbarLayout::from_options(options, &region_host_items())
        .retain(|i| i.is_host_item() || (enable_annotations && i.kind.tool().is_some_and(|t| !matches!(t, EditorTool::Crop | EditorTool::CutOut))))
        .with_emoji_easter_egg()
}

fn shape_item_id(shape: RegionShape) -> &'static str {
    match shape {
        RegionShape::Rectangle => RECTANGLE_REGION_ITEM_ID,
        RegionShape::Ellipse => ELLIPSE_REGION_ITEM_ID,
        RegionShape::Freehand => FREEHAND_REGION_ITEM_ID,
    }
}

fn item_shape(id: &str) -> Option<RegionShape> {
    [RegionShape::Rectangle, RegionShape::Ellipse, RegionShape::Freehand].into_iter().find(|s| shape_item_id(*s).eq_ignore_ascii_case(id))
}

/// The outcome of a region capture.
pub enum RegionResult {
    Captured {
        /// The captured image; with several regions, or an ellipse or freehand region, pixels outside every region
        /// are transparent.
        image: RgbaImage,
        /// The bounds of the captured regions in desktop pixels.
        rect: PixelRect,
        /// Each captured region's bounds in desktop pixels.
        regions: Vec<PixelRect>,
        /// The window that was selected or is under the selection.
        window: Option<WindowInfo>,
        /// The native handle of the window or control picked whole: one rectangular region exactly its bounds,
        /// selected by clicking it (`AvaloniaRegionCaptureResult.WindowHandle`), for its transparent capture.
        window_handle: Option<u64>,
    },
    Cancelled,
}

/// Called once with the result and the options as they ended, so the host can keep what the user changed (the
/// magnifier size, the toolbar position and button size), as ShareX does.
type Completion = Box<dyn FnOnce(RegionResult, &RegionOptions, &mut App)>;

/// `RegionInteraction`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Interaction {
    None,
    /// Pressed on a hovered window, not moved far enough to start drawing: a release selects the window.
    PendingHover,
    Creating,
    Moving,
    Resizing(ResizeNode),
}

struct Slot {
    monitor: usize,
    handle: AnyWindowHandle,
    layers: AnnotationLayers,
    layer_dirty: bool,
    /// The dim over ellipse and freehand regions: its key, image and bounds in image pixels.
    dim: Option<(u64, Arc<RenderImage>, RectD)>,
    stale: Vec<Arc<RenderImage>>,
    /// The magnifier drawn in this window; the images it replaces go to `stale`.
    magnifier: magnifier::Magnifier,
    /// Where the main toolbar was laid out in this window, while it is shown.
    toolbar_bounds: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    /// Counts this window's frames while `ShowFPS` is on.
    fps: fps::FpsCounter,
    /// Whether this window's first frame was logged (`SHAREX_PROFILE_STARTUP`).
    profiled: bool,
}

/// The state shared by all Region Capture windows.
pub struct RegionCapture {
    origin: (i32, i32),
    monitors: Vec<MonitorInfo>,
    windows: Vec<WindowInfo>,
    pub editor: Editor,
    options: RegionOptions,
    renderer: Renderer,
    /// Whole-image effect textures for dragging effects, shared by all windows.
    effect_textures: EffectTextures,
    tiles: Vec<ImageTile>,
    region_tool: bool,
    region_shape: RegionShape,
    /// The region being drawn or edited; an invalid one means none.
    selection: CaptureRegion,
    selected_window: Option<WindowInfo>,
    /// Regions already added in multi region mode.
    regions: Vec<CaptureRegion>,
    hover: RectD,
    hover_window: Option<WindowInfo>,
    interaction: Interaction,
    press_point: PointD,
    last_pointer: PointD,
    last_creation_point: PointD,
    interaction_start: CaptureRegion,
    /// Points of the freehand region being drawn, while the button is held.
    freehand: Option<Vec<PointD>>,
    freehand_straight: bool,
    moving_during_creation: bool,
    control_held_during_creation: bool,
    /// The right button was pressed on the capture surface, so its release runs the right click action. A press on
    /// the toolbar never reaches the surface, so releasing it there does nothing.
    right_pressed: bool,
    magnifier_hidden_by_wheel: bool,
    /// Keys are ignored for `RegionCaptureOptions.InputDelay` after opening, so the hotkey that started the capture
    /// does not act on it.
    keyboard_enabled: bool,
    toolbar_hidden: bool,
    cursor: Option<PointD>,
    /// The toolbar's top centre in desktop pixels.
    toolbar_anchor: (f64, f64),
    /// Until the user interacts with the capture, the toolbar follows the pointer to whichever monitor it is on.
    toolbar_follows_pointer: bool,
    /// While the toolbar is dragged: the pointer's offset from its anchor, in desktop pixels.
    toolbar_drag: Option<(f64, f64)>,
    slots: HashMap<WindowId, Slot>,
    focus: FocusHandle,
    /// The text box over a text annotation or speech balloon being typed.
    text_box: Option<sharex_editor::text_box::TextBox>,
    /// The emoji picker and the window it is open in.
    emoji_picker: Option<(Entity<sharex_editor::emoji_picker::EmojiPicker>, gpui::Subscription, gpui::WindowId)>,
    popup: Option<Popup>,
    completion: Option<Completion>,
    /// Cancels the capture when a compositor closes one overlay by itself.
    close_watch: Option<gpui::Subscription>,
    /// The keyboard the overlay under the pointer took on X11, given back as the capture ends.
    keyboard: Option<sharex_ui::native::TakenKeyboard>,
    toolbar_layout: ToolbarLayout,
    color_picker: Option<toolbar::OpenColorPicker>,
    font_picker: Option<toolbar::OpenFontPicker>,
    /// The toolbar color picker's screen color picker button was pressed: a click picks the color for this popup.
    color_pick: Option<Popup>,
    /// The classic ruler ([`classic_ruler`]): the selection is measured and never captured.
    ruler: bool,
}

impl RegionCapture {
    fn image_size(&self) -> (i32, i32) {
        (self.editor.document.width() as i32, self.editor.document.height() as i32)
    }

    fn image_size_f(&self) -> (f64, f64) {
        let (w, h) = self.image_size();
        (w as f64, h as f64)
    }

    /// The captured screens' rectangle in desktop pixels.
    fn screen_rect(&self) -> PixelRect {
        PixelRect { x: self.origin.0, y: self.origin.1, width: self.editor.document.width(), height: self.editor.document.height() }
    }

    /// The desktop pixel at an image point.
    fn to_desktop(&self, p: PointD) -> (i32, i32) {
        (p.0.round() as i32 + self.origin.0, p.1.round() as i32 + self.origin.1)
    }

    /// The monitor's rectangle in image pixels.
    fn monitor_rect(&self, index: usize) -> PixelRect {
        self.monitors[index].bounds.offset(-self.origin.0, -self.origin.1)
    }

    /// Image pixels per logical pixel of `window` (see [`image_scale`]).
    fn window_image_scale(&self, window: &Window) -> f32 {
        match self.slot(window) {
            Some(slot) => image_scale(window, self.monitor_rect(slot.monitor).width),
            None => window.scale_factor(),
        }
    }

    fn slot(&self, window: &Window) -> Option<&Slot> {
        self.slots.get(&window.window_handle().window_id())
    }

    /// Window logical point -> image pixel, clamped to the image (`ClampPoint`).
    fn to_image(&self, window: &Window, p: Point<Pixels>) -> Option<PointD> {
        let slot = self.slot(window)?;
        let m = self.monitor_rect(slot.monitor);
        let s = image_scale(window, m.width) as f64;
        let (w, h) = self.image_size_f();
        Some(((m.x as f64 + f32::from(p.x) as f64 * s).clamp(0.0, w), (m.y as f64 + f32::from(p.y) as f64 * s).clamp(0.0, h)))
    }

    fn pixel(&self, p: PointD) -> (i32, i32) {
        let (w, h) = self.image_size();
        ((p.0.round() as i32).clamp(0, w - 1), (p.1.round() as i32).clamp(0, h - 1))
    }

    fn image_rect(&self) -> RectD {
        let (w, h) = self.image_size_f();
        RectD::new(0.0, 0.0, w, h)
    }

    fn is_multi_region_mode(&self) -> bool {
        self.options.allow_multiple_regions && self.options.multi_region_mode
    }

    fn is_quick_capture(&self) -> bool {
        self.options.quick_capture && !self.is_multi_region_mode()
    }

    fn has_valid_selection(&self) -> bool {
        // The classic ruler measures any rectangle, down to a 1px line (`ClassicRulerOverlayControl`).
        if self.ruler { self.selection.bounds.is_valid() } else { self.selection.is_valid_selection() }
    }

    fn has_any_region(&self) -> bool {
        self.has_valid_selection() || !self.regions.is_empty()
    }

    /// A freehand region can be moved but has no resize nodes.
    fn can_resize_selection(&self) -> bool {
        self.has_valid_selection() && self.selection.shape != RegionShape::Freehand
    }

    fn resize_nodes_visible(&self) -> bool {
        self.region_tool && !self.is_quick_capture() && self.can_resize_selection() && self.interaction == Interaction::None
    }

    fn magnifier_shown(&self) -> bool {
        self.options.show_magnifier && !self.magnifier_hidden_by_wheel
    }

    fn hover_shape(&self) -> RegionShape {
        if self.region_shape == RegionShape::Ellipse {
            RegionShape::Ellipse
        } else {
            RegionShape::Rectangle
        }
    }

    /// The index of the topmost added region containing the point.
    fn find_region_at(&self, p: PointD) -> Option<usize> {
        self.regions.iter().rposition(|r| r.contains(p))
    }

    fn is_point_in_any_region(&self, p: PointD) -> bool {
        (self.has_valid_selection() && self.selection.contains(p)) || self.find_region_at(p).is_some()
    }

    /// `SetSelection`: the region, clipped to the image.
    fn set_selection(&mut self, region: CaptureRegion, window: Option<WindowInfo>) {
        let bounds = region.bounds.intersect(&self.image_rect());
        self.selection = region.with_bounds(bounds);
        self.selected_window = window;
    }

    /// Selects the hovered window, control or monitor.
    fn select_hovered(&mut self) {
        let region = CaptureRegion::new(self.hover_shape(), self.hover);
        self.set_selection(region, self.hover_window.clone());
    }

    fn clear_selection(&mut self) {
        self.interaction = Interaction::None;
        self.reset_creation_modifiers();
        self.selected_window = None;
        self.freehand = None;
        self.selection = CaptureRegion::default();
        self.update_hover(self.last_pointer);
    }

    /// In multi region mode, keeps the current selection as an added region before another one starts.
    fn add_selection_to_regions(&mut self) {
        if self.is_multi_region_mode() && self.has_valid_selection() {
            self.regions.push(self.selection.clone());
        }
    }

    fn try_remove_region_at(&mut self, p: PointD) -> bool {
        if self.has_valid_selection() && self.selection.contains(p) {
            self.clear_selection();
            return true;
        }
        if let Some(i) = self.find_region_at(p) {
            self.regions.remove(i);
            self.update_hover(self.last_pointer);
            return true;
        }
        false
    }

    fn reset_creation_modifiers(&mut self) {
        self.moving_during_creation = false;
        self.control_held_during_creation = false;
    }

    /// `UpdateHoverRectangle`: the window under the pointer, or the monitor when there is none.
    fn update_hover(&mut self, p: PointD) {
        let blocked = if self.is_multi_region_mode() { self.is_point_in_any_region(p) } else { self.has_valid_selection() };
        if !self.options.detect_windows || blocked || self.interaction != Interaction::None || self.region_shape == RegionShape::Freehand || !self.region_tool {
            self.hover = RectD::default();
            self.hover_window = None;
            return;
        }
        let desktop = self.to_desktop(p);
        let screen = self.screen_rect();
        let window = self.windows.iter().find(|w| w.bounds.contains(desktop.0, desktop.1)).cloned();
        let rect = match &window {
            Some(w) => w.bounds.intersect(&screen).map(|r| r.offset(-self.origin.0, -self.origin.1)),
            // Over the desktop: the monitor itself.
            None => self.monitor_at(desktop).map(|m| self.monitor_rect(m)),
        };
        match rect {
            Some(r) => {
                self.hover = RectD::from_pixel(r);
                self.hover_window = window;
            }
            None => {
                self.hover = RectD::default();
                self.hover_window = None;
            }
        }
    }

    fn invalidate_layers(&mut self) {
        for slot in self.slots.values_mut() {
            slot.layer_dirty = true;
        }
    }

    fn finish(&mut self, result: RegionResult, cx: &mut Context<Self>) {
        let handles: Vec<AnyWindowHandle> = self.slots.values().map(|s| s.handle).collect();
        if self.options.active_monitor_mode {
            sharex_capture::clip_cursor(None);
        }
        let mut options = self.options.clone();
        options.editor_options = Some(self.editor.options.clone());
        // Nothing left to watch: drop the window-closed subscription (it holds this entity's weak handle only).
        self.close_watch.take();
        let keyboard = self.keyboard.take();
        if let Some(done) = self.completion.take() {
            cx.defer(move |cx| {
                for h in handles {
                    let _ = h.update(cx, |_, window, _| window.remove_window());
                }
                // Before `done`, which can open a window (the editor) that the window manager then focuses.
                if let Some(keyboard) = keyboard {
                    keyboard.give_back();
                }
                done(result, &options, cx);
            });
        }
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.finish(RegionResult::Cancelled, cx);
    }

    /// `Complete`: captures the bounds of the regions. With more than one region, or an ellipse or freehand region,
    /// pixels outside every region are transparent, matching the classic region capture.
    fn complete(&mut self, regions: Vec<CaptureRegion>, include_window_info: bool, cx: &mut Context<Self>) {
        if self.completion.is_none() {
            return;
        }
        let size = self.image_size();
        let shapes: Vec<CaptureRegion> = regions.into_iter().filter(|r| r.bounds.is_valid()).collect();
        let rects: Vec<PixelRect> = shapes.iter().map(|r| r.bounds.to_pixels(size)).collect();
        let Some(bounds) = rects.iter().copied().reduce(|a, b| a.union(&b)) else { return };

        let editor = &self.editor;
        // Without annotations, crop the screenshot itself rather than a copy of the whole virtual screen.
        let flattened = (!editor.document.annotations.is_empty()).then(|| self.renderer.flatten(&editor.document, &|a| editor.step_radius(a)));
        let full = flattened.as_ref().unwrap_or(&*editor.document.image);
        let mut image = image::imageops::crop_imm(full, bounds.x as u32, bounds.y as u32, bounds.width, bounds.height).to_image();
        let origin = (bounds.x as f64, bounds.y as f64);
        if shapes.iter().any(|s| !s.is_rectangle()) {
            image = paint::apply_region_mask(&image, &shapes, origin);
        } else if rects.len() > 1 {
            let pixel_shapes: Vec<CaptureRegion> = rects.iter().map(|r| CaptureRegion::rectangle(RectD::from_pixel(*r))).collect();
            image = paint::apply_region_mask(&image, &pixel_shapes, origin);
        }

        let screen = bounds.offset(self.origin.0, self.origin.1);
        let window = if include_window_info { self.find_window_info(screen) } else { None };
        let window_handle = (include_window_info && shapes.len() == 1 && shapes[0].is_rectangle())
            .then(|| selected_window_handle(self.selected_window.as_ref(), screen))
            .flatten();
        let regions = rects.iter().map(|r| r.offset(self.origin.0, self.origin.1)).collect();
        self.finish(RegionResult::Captured { image, rect: screen, regions, window, window_handle }, cx);
    }

    fn find_window_info(&self, screen: PixelRect) -> Option<WindowInfo> {
        let pointer = (self.last_pointer.0 as i32 + self.origin.0, self.last_pointer.1 as i32 + self.origin.1);
        top_level_window_info(self.selected_window.as_ref(), &self.windows, pointer, screen)
    }

    fn selected_regions(&self) -> Vec<CaptureRegion> {
        let mut regions = self.regions.clone();
        if self.has_valid_selection() {
            regions.push(self.selection.clone());
        }
        regions
    }

    /// `TryCompleteSelection`: the selection and added regions, or the hovered window when nothing is selected.
    fn try_complete_selection(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.has_any_region() && self.region_tool && self.hover.is_valid() {
            self.select_hovered();
        }
        if !self.has_any_region() {
            return false;
        }
        self.complete(self.selected_regions(), true, cx);
        true
    }

    fn complete_fullscreen(&mut self, cx: &mut Context<Self>) {
        let r = self.image_rect();
        self.complete(vec![CaptureRegion::rectangle(r)], false, cx);
    }

    fn complete_active_monitor(&mut self, cx: &mut Context<Self>) {
        let Some(i) = self.monitor_at(self.to_desktop(self.last_pointer)) else { return };
        let r = RectD::from_pixel(self.monitor_rect(i)).intersect(&self.image_rect());
        self.complete(vec![CaptureRegion::rectangle(r)], false, cx);
    }

    fn complete_last_region(&mut self, cx: &mut Context<Self>) {
        let screen = self.screen_rect();
        let regions: Vec<CaptureRegion> = self
            .options
            .last_regions
            .iter()
            .filter_map(|r| r.intersect(&screen))
            .map(|r| CaptureRegion::rectangle(RectD::from_pixel(r.offset(-self.origin.0, -self.origin.1))))
            .collect();
        if !regions.is_empty() {
            self.complete(regions, false, cx);
        }
    }

    /// `RunCaptureAction`.
    fn run_action(&mut self, action: RegionAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            RegionAction::None => {}
            RegionAction::CancelCapture => self.cancel(cx),
            RegionAction::RemoveShapeCancelCapture => {
                if !self.try_remove_region_at(self.last_pointer) {
                    self.cancel(cx);
                }
            }
            RegionAction::RemoveShape => {
                self.try_remove_region_at(self.last_pointer);
            }
            RegionAction::SwapToolType => {
                if self.region_tool {
                    self.activate_annotation_tool(window, cx);
                } else {
                    self.activate_region_tool(None, window, cx);
                }
            }
            RegionAction::CaptureFullscreen => self.complete_fullscreen(cx),
            RegionAction::CaptureActiveMonitor => self.complete_active_monitor(cx),
            RegionAction::CaptureLastRegion => self.complete_last_region(cx),
            RegionAction::CaptureSelection => {
                self.try_complete_selection(cx);
            }
        }
        cx.notify();
    }

    /// `RunAnnotationCaptureAction`: the remove shape actions remove the annotation under the pointer.
    fn run_annotation_action(&mut self, action: RegionAction, p: PointD, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            RegionAction::RemoveShapeCancelCapture => {
                if !self.delete_annotation_at(p, window, cx) {
                    self.cancel(cx);
                }
            }
            RegionAction::RemoveShape => {
                self.delete_annotation_at(p, window, cx);
            }
            other => self.run_action(other, window, cx),
        }
    }

    fn delete_annotation_at(&mut self, p: PointD, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // Only a shape of the active tool (any shape with Select), like `DeleteWorkspaceAnnotationAt`.
        let Some(id) = self.editor.hit_test_active_tool(sharex_annotate::Point::new(p.0 as f32, p.1 as f32)) else { return false };
        self.editor.select(Some(id));
        let c = self.editor.delete_selected();
        self.apply(c, window, cx);
        true
    }

    /// `ActivateRegionTool`: switches to the region tool, selecting `shape` or else the last used shape.
    fn activate_region_tool(&mut self, shape: Option<RegionShape>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = shape {
            if s != self.region_shape && matches!(self.interaction, Interaction::Creating | Interaction::PendingHover) {
                self.clear_selection();
            }
            self.region_shape = s;
        }
        self.region_tool = true;
        self.popup = None;
        let c = self.editor.cancel_interaction() | self.editor.select(None);
        self.apply(c, window, cx);
        self.update_hover(self.last_pointer);
        cx.notify();
    }

    /// `ActivateAnnotationTool`.
    fn activate_annotation_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.options.enable_annotations {
            return;
        }
        self.region_tool = false;
        self.interaction = Interaction::None;
        // A freehand region being drawn ends here; its points would otherwise go on in the next region drawn.
        self.freehand = None;
        self.hover = RectD::default();
        self.hover_window = None;
        self.apply(Changes::SELECTION, window, cx);
    }

    // ----- input -----

    fn on_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if self.popup.take().is_some() {
            cx.notify();
        }
        // A press outside the text box ends the edit first.
        if self.text_box.is_some() {
            sharex_editor::text_box::commit_text_box(self, window, cx);
        }
        let Some(p) = self.to_image(window, e.position) else { return };
        self.last_pointer = p;
        if e.button == MouseButton::Right {
            self.right_pressed = false;
        }

        if let Some(pick) = self.color_pick {
            match e.button {
                MouseButton::Left => {
                    let color = self.pixel_color(self.pixel(p));
                    self.end_color_pick(pick, Some(color), window, cx);
                }
                _ => self.end_color_pick(pick, None, window, cx),
            }
            return;
        }

        if !self.region_tool {
            self.on_annotation_mouse_down(e, p, window, cx);
            return;
        }

        // `TryCancelRegionCreation`: a right press while drawing cancels the region, and its release does nothing.
        if e.button == MouseButton::Right && matches!(self.interaction, Interaction::Creating | Interaction::PendingHover) {
            self.clear_selection();
            cx.notify();
            return;
        }

        match e.button {
            MouseButton::Left => {}
            MouseButton::Middle => return self.run_action(self.options.action_middle_click, window, cx),
            MouseButton::Navigate(NavigationDirection::Back) => return self.run_action(self.options.action_x1_click, window, cx),
            MouseButton::Navigate(NavigationDirection::Forward) => return self.run_action(self.options.action_x2_click, window, cx),
            MouseButton::Right => {
                self.right_pressed = true;
                return;
            }
        }

        if e.click_count >= 2 && !self.ruler && self.is_point_in_any_region(p) {
            self.complete(self.selected_regions(), true, cx);
            return;
        }

        // The pointer may not have moved since the overlay opened, or been elsewhere when the screen was captured (and
        // Wayland compositors other than Hyprland don't tell where it is): the press selects what is under it now.
        self.update_hover(p);
        self.press_point = p;
        self.interaction_start = self.selection.clone();
        let node = self.resize_node_at(window, e.position);

        if let Some(node) = node {
            self.interaction = Interaction::Resizing(node);
            self.resize_selection(p);
        } else if self.has_valid_selection() && self.selection.contains(p) {
            self.interaction = Interaction::Moving;
        } else if let Some(i) = self.find_region_at(p) {
            // Multi region mode: pressing an added region makes it the one being edited.
            let region = self.regions.remove(i);
            self.add_selection_to_regions();
            self.set_selection(region, None);
            self.interaction_start = self.selection.clone();
            self.interaction = Interaction::Moving;
        } else if self.hover.is_valid() {
            self.add_selection_to_regions();
            self.select_hovered();
            self.interaction_start = self.selection.clone();
            self.interaction = Interaction::PendingHover;
        } else {
            self.add_selection_to_regions();
            if self.region_shape == RegionShape::Freehand {
                self.freehand = Some(vec![p]);
                self.freehand_straight = false;
                self.set_selection(CaptureRegion::freehand(vec![p]), None);
            } else {
                self.set_selection(CaptureRegion::new(self.region_shape, RectD::default()), None);
            }
            self.interaction = Interaction::Creating;
        }

        if matches!(self.interaction, Interaction::Creating | Interaction::PendingHover) {
            self.last_creation_point = p;
            self.moving_during_creation = false;
            self.control_held_during_creation = e.modifiers.control;
        }
        cx.notify();
    }

    fn on_annotation_mouse_down(&mut self, e: &MouseDownEvent, p: PointD, window: &mut Window, cx: &mut Context<Self>) {
        let ip = sharex_annotate::Point::new(p.0 as f32, p.1 as f32);
        match e.button {
            MouseButton::Left => {
                if e.click_count == 2 {
                    match annotation_canvas::double_click_target(&self.editor, ip) {
                        Some(DoubleClick::EditText(id)) => {
                            let changes = self.editor.begin_text_edit(id);
                            self.apply(changes, window, cx);
                            sharex_editor::text_box::sync_text_box(self, window, cx);
                            // The window's click-to-focus runs after this press and would take the focus back from
                            // the text box just opened, leaving no caret and no typing.
                            window.prevent_default();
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
                let Some(map) = self.window_mapping(window) else { return };
                let to_window = |p: sharex_annotate::Point| map.point((p.x as f64, p.y as f64));
                if annotation_canvas::press(&mut self.editor, e.position, ip, annotation_canvas::modifiers(&e.modifiers), to_window) == Some(PressResult::None) {
                    self.apply(Changes::SELECTION, window, cx);
                }
                self.invalidate_layers();
                cx.notify();
            }
            MouseButton::Right => {
                // Right click while drawing cancels the shape; otherwise its release runs the right click action.
                if self.editor.is_interacting() {
                    let c = self.editor.cancel_interaction();
                    self.apply(c, window, cx);
                } else {
                    self.right_pressed = true;
                }
            }
            MouseButton::Middle => self.run_annotation_action(self.options.action_middle_click, p, window, cx),
            MouseButton::Navigate(NavigationDirection::Back) => self.run_annotation_action(self.options.action_x1_click, p, window, cx),
            MouseButton::Navigate(NavigationDirection::Forward) => self.run_annotation_action(self.options.action_x2_click, p, window, cx),
        }
    }

    /// Image pixels to this window's logical pixels.
    fn window_mapping(&self, window: &Window) -> Option<Mapping> {
        let m = self.monitor_rect(self.slot(window)?.monitor);
        Some(Mapping { origin: (m.x as f64, m.y as f64), scale: image_scale(window, m.width) })
    }

    /// The annotation with the hover outline: the one under the pointer while an annotation tool is active.
    fn annotation_hover(&self) -> Option<usize> {
        if self.region_tool || self.color_pick.is_some() || self.toolbar_drag.is_some() {
            return None;
        }
        let (x, y) = self.cursor?;
        annotation_canvas::hovered_index(&self.editor, sharex_annotate::Point::new(x as f32, y as f32))
    }

    /// The resize node under a window point, when the nodes are shown.
    fn resize_node_at(&self, window: &Window, position: Point<Pixels>) -> Option<ResizeNode> {
        if !self.resize_nodes_visible() {
            return None;
        }
        let map = self.window_mapping(window)?;
        ResizeNode::ALL.into_iter().find(|n| {
            let c = map.point(n.position(&self.selection.bounds));
            (f32::from(position.x - c.x)).abs() <= 7.5 && (f32::from(position.y - c.y)).abs() <= 7.5
        })
    }

    fn on_mouse_move(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.to_image(window, e.position) else { return };
        self.cursor = Some(p);
        self.last_pointer = p;
        let desktop = (p.0 + self.origin.0 as f64, p.1 + self.origin.1 as f64);
        // The button came up where the overlay didn't see it: the toolbar stays where it is.
        if e.pressed_button != Some(MouseButton::Left) {
            self.end_toolbar_drag(cx);
        }
        if let Some((ox, oy)) = self.toolbar_drag {
            self.toolbar_anchor = (desktop.0 - ox, desktop.1 - oy);
            cx.notify();
            return;
        }
        // `FollowPointerWithCaptureToolbar`: a position the user saved by dragging the toolbar always wins.
        if self.toolbar_follows_pointer && self.options.toolbar_position.is_none() {
            let d = (desktop.0.round() as i32, desktop.1.round() as i32);
            if self.monitor_at(d).is_some_and(|i| i != self.toolbar_monitor()) {
                self.update_toolbar_position(d);
            }
        }

        if !self.region_tool || self.color_pick.is_some() {
            if !self.region_tool && e.pressed_button == Some(MouseButton::Left) && self.color_pick.is_none() {
                let changes = self.editor.drag(sharex_annotate::Point::new(p.0 as f32, p.1 as f32), annotation_canvas::modifiers(&e.modifiers));
                self.apply(changes, window, cx);
            }
            cx.notify();
            return;
        }

        match self.interaction {
            Interaction::None => self.update_hover(p),
            Interaction::PendingHover => {
                let (dx, dy) = (p.0 - self.press_point.0, p.1 - self.press_point.1);
                if (dx * dx + dy * dy).sqrt() >= selection::PENDING_HOVER_DISTANCE {
                    self.interaction = Interaction::Creating;
                    self.selected_window = None;
                    self.selection = CaptureRegion::new(self.hover_shape(), RectD::default());
                    self.update_selection_during_creation(p, &e.modifiers);
                }
            }
            Interaction::Creating if self.freehand.is_some() => self.add_freehand_point(p, e.modifiers.shift),
            Interaction::Creating => self.update_selection_during_creation(p, &e.modifiers),
            Interaction::Moving => {
                let start = self.interaction_start.clone();
                self.move_selection(p.0 - self.press_point.0, p.1 - self.press_point.1, &start);
            }
            Interaction::Resizing(_) => self.resize_selection(p),
        }
        cx.notify();
    }

    fn on_modifiers_changed(&mut self, e: &ModifiersChangedEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if !e.modifiers.control && matches!(self.interaction, Interaction::Creating | Interaction::PendingHover) {
            self.reset_creation_modifiers();
        }
        // Shift pressed or released while drawing squares the region at once, without waiting for the mouse.
        if self.region_tool && self.interaction == Interaction::Creating && self.freehand.is_none() {
            let p = self.last_creation_point;
            self.update_selection_during_creation(p, &e.modifiers);
            cx.notify();
        }
    }

    /// `MoveSelection`: moves `source` by the offset, staying on the image.
    fn move_selection(&mut self, dx: f64, dy: f64, source: &CaptureRegion) {
        let (w, h) = self.image_size_f();
        let r = source.bounds;
        let x = (r.x + dx).clamp(0.0, (w - r.width).max(0.0));
        let y = (r.y + dy).clamp(0.0, (h - r.height).max(0.0));
        self.set_selection(source.offset(x - r.x, y - r.y), None);
    }

    /// `AddFreehandPoint`: while Shift is held the region draws one straight edge from its last point to the pointer.
    fn add_freehand_point(&mut self, p: PointD, straight: bool) {
        let Some(points) = self.freehand.as_mut() else { return };
        if points.last() == Some(&p) {
            return;
        }
        if straight && self.freehand_straight {
            *points.last_mut().unwrap() = p;
        } else {
            points.push(p);
        }
        self.freehand_straight = straight;
        let region = CaptureRegion::freehand(points.clone());
        self.set_selection(region, None);
    }

    /// `UpdateSelectionDuringCreation`: Ctrl moves the region being drawn, Shift makes it a square.
    fn update_selection_during_creation(&mut self, p: PointD, m: &gpui::Modifiers) {
        if self.freehand.is_some() {
            return;
        }
        let control = m.control;
        if !control {
            self.moving_during_creation = false;
        } else if self.selection.bounds.is_valid() && (self.moving_during_creation || !self.control_held_during_creation) {
            let before = self.selection.bounds;
            let current = self.selection.clone();
            self.move_selection(p.0 - self.last_creation_point.0, p.1 - self.last_creation_point.1, &current);
            let after = self.selection.bounds;
            let (w, h) = self.image_size_f();
            self.press_point = ((self.press_point.0 + after.x - before.x).clamp(0.0, w), (self.press_point.1 + after.y - before.y).clamp(0.0, h));
            self.moving_during_creation = true;
            self.last_creation_point = p;
            self.control_held_during_creation = true;
            return;
        }
        let rect = selection::selection_rect(self.press_point, p, self.image_size_f(), m.shift);
        let region = self.selection.with_bounds(rect);
        self.set_selection(region, None);
        self.last_creation_point = p;
        self.control_held_during_creation = control;
    }

    fn resize_selection(&mut self, p: PointD) {
        let Interaction::Resizing(node) = self.interaction else { return };
        let start = self.interaction_start.bounds;
        let at = node.position(&start);
        let resized = node.resize(&start, (p.0 - at.0, p.1 - at.1));
        let region = self.selection.with_bounds(resized);
        self.set_selection(region, None);
    }

    /// Ends a drag of the toolbar, if there is one, and saves where it ended up after clamping, not where the pointer was
    /// released.
    fn end_toolbar_drag(&mut self, cx: &mut Context<Self>) -> bool {
        if self.toolbar_drag.take().is_none() {
            return false;
        }
        let (x, y) = self.clamped_toolbar_anchor();
        self.toolbar_anchor = (x, y);
        self.options.toolbar_position = Some((x.round() as i32, y.round() as i32));
        cx.notify();
        true
    }

    fn on_mouse_up(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.to_image(window, e.position) else { return };
        self.last_pointer = p;
        if self.end_toolbar_drag(cx) {
            return;
        }
        if self.color_pick.is_some() {
            return;
        }

        if !self.region_tool {
            match e.button {
                MouseButton::Left => {
                    let changes = self.editor.release(sharex_annotate::Point::new(p.0 as f32, p.1 as f32), annotation_canvas::modifiers(&e.modifiers));
                    self.apply(changes | Changes::SELECTION, window, cx);
                    // A new text or speech balloon opens its text box in this window.
                    sharex_editor::text_box::sync_text_box(self, window, cx);
                }
                MouseButton::Right if self.right_pressed => {
                    self.right_pressed = false;
                    self.run_annotation_action(self.options.action_right_click, p, window, cx);
                }
                _ => {}
            }
            return;
        }

        // `TryHandleRightButtonRelease`: only a right press on the surface runs the action; one that cancelled the
        // region being drawn, or one on the toolbar, does nothing.
        if e.button == MouseButton::Right {
            if std::mem::take(&mut self.right_pressed) {
                self.run_action(self.options.action_right_click, window, cx);
            }
            return;
        }
        if e.button != MouseButton::Left || self.interaction == Interaction::None {
            return;
        }

        self.interaction = Interaction::None;
        self.reset_creation_modifiers();
        if let Some(points) = self.freehand.take() {
            let region = CaptureRegion::freehand(points);
            self.set_selection(region, None);
        }
        if !self.has_valid_selection() {
            if self.hover.is_valid() {
                self.select_hovered();
            } else {
                self.clear_selection();
            }
        }
        if self.has_valid_selection() && self.is_quick_capture() {
            self.complete(vec![self.selection.clone()], true, cx);
            return;
        }
        self.update_hover(p);
        cx.notify();
    }

    fn on_scroll(&mut self, e: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let over_toolbar = self.slot(window).and_then(|s| s.toolbar_bounds.get()).is_some_and(|b| b.contains(&e.position)) && monitor_has_toolbar(self, window);
        if over_toolbar {
            self.on_toolbar_scroll(e, window, cx);
            return;
        }
        // The classic ruler does not use the wheel.
        if !self.region_tool || !self.options.show_magnifier || self.ruler {
            return;
        }
        let step = sharex_ui::wheel::step(e.delta, false);
        if step == 0 {
            return;
        }
        let up = step > 0;
        if self.magnifier_hidden_by_wheel {
            // A magnifier scrolled away comes back on scroll up, at the zoom and size it had.
            if up {
                self.magnifier_hidden_by_wheel = false;
                cx.notify();
            }
            return;
        }
        let mut action = self.options.magnifier_scroll_action;
        if e.modifiers.control {
            action = if action == MagnifierScrollAction::Zoom { MagnifierScrollAction::Resize } else { MagnifierScrollAction::Zoom };
        }
        let scale = self.window_image_scale(window);
        match action {
            MagnifierScrollAction::Resize => match selection::resize_magnifier(self.options.magnifier_size, selection::normalize_magnifier_pixel_count(self.options.magnifier_pixel_count as i32, self.options.magnifier_size, scale), up) {
                MagnifierChange::Set { size, pixel_count } => {
                    self.options.magnifier_size = size;
                    self.options.magnifier_pixel_count = pixel_count;
                }
                MagnifierChange::Hide => self.magnifier_hidden_by_wheel = true,
                MagnifierChange::Unchanged => {}
            },
            MagnifierScrollAction::Zoom => {
                self.options.magnifier_pixel_count = selection::zoom_magnifier(self.options.magnifier_size, self.options.magnifier_pixel_count, up, scale);
            }
        }
        cx.notify();
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // The emoji picker takes the keys while it is open.
        if self.emoji_picker.is_some() {
            if e.keystroke.key == "escape" {
                self.emoji_picker = None;
                window.focus(&self.focus, cx);
                cx.notify();
            }
            return;
        }
        // Keys typed into the text box are not Region Capture keys; Escape ends the edit.
        if self.text_box.is_some() {
            if e.keystroke.key == "escape" {
                sharex_editor::text_box::commit_text_box(self, window, cx);
            }
            return;
        }
        let k = &e.keystroke;
        // Modifier keys alone are not an interaction, e.g. holding Shift while moving to another monitor.
        if self.keyboard_enabled && !matches!(k.key.as_str(), "shift" | "control" | "alt" | "platform" | "function") {
            self.toolbar_follows_pointer = false;
        }
        if let Some(pick) = self.color_pick {
            if k.key == "escape" {
                self.end_color_pick(pick, None, window, cx);
            } else if k.key == "enter"
                && let Some(c) = self.cursor
            {
                let color = self.pixel_color(self.pixel(c));
                self.end_color_pick(pick, Some(color), window, cx);
            }
            return;
        }
        // Escape is handled on key up in ShareX, so the input delay does not hold it back.
        if self.completion.is_none() || (!self.keyboard_enabled && k.key != "escape") {
            return;
        }
        if toolbar::is_typing_color(self, window, cx) && k.key != "escape" {
            return;
        }
        let ctrl = k.modifiers.control || k.modifiers.platform;
        let key = sharex_ui::keys::key_name(k);

        if key == "escape" {
            if self.popup.take().is_some() {
                cx.notify();
                return;
            }
            if !self.region_tool {
                let (handled, c) = self.editor.escape();
                self.apply(c, window, cx);
                if handled {
                    return;
                }
            }
            self.cancel(cx);
            return;
        }
        if self.ruler && ctrl && key == "c" {
            if let Some(text) = self.ruler_measurement_text() {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            }
            return;
        }
        if ctrl && key == "h" {
            self.toolbar_hidden = !self.toolbar_hidden;
            cx.notify();
            return;
        }
        // The editor's shortcuts, after the toolbar's own (`EditorView.OnKeyDown`, which gets the window's keys).
        let annotates = self.options.enable_annotations && !self.ruler;
        if annotates && ctrl && (self.try_toolbar_hotkey(k, window, cx) || shortcuts::annotation_shortcut(self, k, window, cx)) {
            return;
        }
        if key == "enter" && self.popup.is_none() && !self.ruler {
            self.try_complete_selection(cx);
            return;
        }
        if self.region_tool {
            match key {
                "space" if !self.ruler => return self.complete_fullscreen(cx),
                "`" if !self.ruler => return self.complete_active_monitor(cx),
                "left" | "right" | "up" | "down" => {
                    let d = if k.modifiers.shift { selection::MOVE_SPEED_MAXIMUM } else { selection::MOVE_SPEED_MINIMUM };
                    let (dx, dy) = match key {
                        "left" => (-d, 0),
                        "right" => (d, 0),
                        "up" => (0, -d),
                        _ => (0, d),
                    };
                    // The classic ruler moves or resizes its rectangle; without one the keys move the pointer.
                    if self.ruler && self.has_valid_selection() && self.interaction == Interaction::None {
                        let r = selection::ruler_key_rect(self.selection.bounds, (dx as f64, dy as f64), ctrl, k.modifiers.alt, self.image_size_f());
                        let region = self.selection.with_bounds(r);
                        self.set_selection(region, None);
                        cx.notify();
                        return;
                    }
                    self.move_pointer(dx, dy, window);
                    return;
                }
                "delete" if self.has_any_region() => {
                    if self.has_valid_selection() {
                        self.clear_selection();
                    } else {
                        self.regions.pop();
                        self.update_hover(self.last_pointer);
                    }
                    cx.notify();
                    return;
                }
                _ => {}
            }
        } else if annotates {
            if !shortcuts::edits_selection(key) && self.try_toolbar_hotkey(k, window, cx) {
                return;
            }
            if shortcuts::annotation_shortcut(self, k, window, cx) {
                return;
            }
        }
        // The classic ruler has no toolbar, so its shortcuts (other region shapes) do nothing.
        if !self.ruler {
            self.try_toolbar_hotkey(k, window, cx);
        }
    }

    // ----- color picking -----

    /// The screenshot's color at an image pixel.
    fn pixel_color(&self, (x, y): (i32, i32)) -> Rgba8 {
        let image = &self.editor.document.image;
        let x = x.clamp(0, image.width() as i32 - 1) as u32;
        let y = y.clamp(0, image.height() as i32 - 1) as u32;
        let [r, g, b, a] = image.get_pixel(x, y).0;
        Rgba8 { r, g, b, a }
    }

    /// Ends picking a color: `None` cancels.
    fn end_color_pick(&mut self, which: Popup, color: Option<Rgba8>, window: &mut Window, cx: &mut Context<Self>) {
        self.color_pick = None;
        if let Some(c) = color {
            sharex_ui::color_picker::add_recent_color(c, cx);
            let changes = toolbar::apply_color(self, which, c, None);
            self.apply(changes, window, cx);
        }
        cx.notify();
    }

    /// `GetPointerInfoText`: the pointer position, the custom info text, or the color under the pointer while
    /// picking a color.
    fn pointer_info_text(&self, p: PointD) -> String {
        let (x, y) = self.pixel(p);
        let (sx, sy) = (x + self.origin.0, y + self.origin.1);
        if self.options.use_custom_info_text || self.color_pick.is_some() {
            let c = self.pixel_color((x, y));
            if !self.options.custom_info_text.is_empty() && self.color_pick.is_none() {
                return sharex_imaging::color::pixel_info(&self.options.custom_info_text, [c.r, c.g, c.b], sx, sy);
            }
            return format!("RGB: {}, {}, {}\nHex: {:02X}{:02X}{:02X}\nX: {sx} Y: {sy}", c.r, c.g, c.b, c.r, c.g, c.b);
        }
        format!("X: {sx} Y: {sy}")
    }

    /// `ClassicRulerOverlayControl.GetMeasurementText`: the selection's or hovered window's measurement, else the
    /// pointer's info text.
    fn ruler_measurement_text(&self) -> Option<String> {
        let r = if self.has_valid_selection() { self.selection.bounds } else { self.hover };
        if r.is_valid() {
            return Some(selection::ruler_text(r.to_pixels(self.image_size()).offset(self.origin.0, self.origin.1)));
        }
        self.cursor.map(|c| self.pointer_info_text(c))
    }

    // ----- rendering -----

    fn ensure_layer(&mut self, window: &Window) {
        let id = window.window_handle().window_id();
        let Some(slot) = self.slots.get(&id) else { return };
        if !slot.layer_dirty {
            return;
        }
        let monitor = self.monitor_rect(slot.monitor);
        let slot = self.slots.get_mut(&id).unwrap();
        slot.layer_dirty = false;
        if self.editor.document.annotations.is_empty() {
            slot.layers.clear(&mut slot.stale);
        } else {
            // The layers cover this monitor at one device pixel per image pixel, as in the Image Editor.
            let view = View::new(1.0, monitor.x as f32, monitor.y as f32);
            let target = LayerTarget { width: monitor.width, height: monitor.height, view, origin: point(px(0.0), px(0.0)), scale: image_scale(window, monitor.width) };
            slot.layers.update(&mut self.renderer, &self.editor, &mut self.effect_textures, &target, &mut slot.stale);
        }
        // Every window may have painted a texture that is no longer used.
        let evicted = self.effect_textures.take_evicted();
        if !evicted.is_empty() {
            for slot in self.slots.values_mut() {
                slot.stale.extend(evicted.iter().cloned());
            }
        }
    }

    /// Whether the region chrome is shown: always with the region tool, and with an annotation tool only when a
    /// region was selected without quick capture.
    fn overlay_visible(&self) -> bool {
        self.color_pick.is_none() && (self.region_tool || (!self.is_quick_capture() && self.has_any_region()))
    }

    /// `RegionSelectionOverlay.Render` for one monitor, in image pixels mapped to the window.
    fn overlay(&mut self, id: WindowId, surface: RectD, map: Mapping) -> Overlay {
        let dim_alpha = if self.options.background_dim_strength == 0 { 0 } else { ((self.options.background_dim_strength as f64 / 100.0) * 255.0).round().clamp(0.0, 255.0) as u8 };
        let dim_color = Rgba8::BLACK.with_alpha(dim_alpha);
        let valid_selection = self.selection.bounds.is_valid();
        let active = if valid_selection { self.selection.bounds } else { self.hover }.intersect(&self.image_rect());
        let active_region = if valid_selection { self.selection.with_bounds(active) } else { CaptureRegion::new(self.hover_shape(), active) };
        // In multi region mode a window can be hovered while another region is selected.
        let show_hover_with_selection = self.interaction == Interaction::None && self.is_multi_region_mode();
        let extra_hover = if show_hover_with_selection && valid_selection && self.hover != self.selection.bounds { self.hover } else { RectD::default() };
        let pending = self.interaction == Interaction::PendingHover;
        let dim_all = self.options.dim_all_except_selection;

        let mut dim_rects = Vec::new();
        let mut dim_path = None;
        let mut dim_image = None;
        if dim_alpha > 0 {
            let undimmed = if dim_all && (pending || !valid_selection) { RectD::default() } else { active };
            let mut clear: Vec<CaptureRegion> = self.regions.clone();
            if undimmed.is_valid() {
                clear.push(active_region.clone());
            }
            if !dim_all && extra_hover.is_valid() {
                clear.push(CaptureRegion::new(self.hover_shape(), extra_hover));
            }
            if clear.iter().any(|r| !r.is_rectangle()) {
                // Rectangles stay quads; the area of the other shapes is drawn as an image with them cut out.
                let area = clear.iter().filter(|r| !r.is_rectangle()).map(|r| r.bounds).reduce(|a, b| a.union(&b)).unwrap_or_default().intersect(&surface);
                let mut covered: Vec<RectD> = clear.iter().filter(|r| r.is_rectangle()).map(|r| r.bounds).collect();
                covered.push(area);
                dim_rects = selection::uncovered_rects(surface, &covered).iter().map(|r| map.rect(r)).collect();
                // While the regions don't overlap, the GPU fills the dim around them as one even-odd path, so
                // drawing an ellipse costs no image each frame.
                let holes = if area.is_valid() { selection::dim_holes(&clear, area) } else { None };
                if let Some(holes) = holes {
                    let hole = |r: &CaptureRegion| match r.shape {
                        RegionShape::Rectangle => paint::Hole::Rect(map.rect(&r.bounds)),
                        RegionShape::Ellipse => paint::Hole::Ellipse(map.rect(&r.bounds)),
                        RegionShape::Freehand => paint::Hole::Polygon(r.points.iter().map(|&p| map.point(p)).collect()),
                    };
                    dim_path = Some(paint::DimPath { area: map.rect(&area), holes: holes.iter().map(hole).collect() });
                    let slot = self.slots.get_mut(&id).unwrap();
                    if let Some((_, old, _)) = slot.dim.take() {
                        slot.stale.push(old);
                    }
                } else if area.is_valid() {
                    let key = {
                        use std::hash::{Hash, Hasher};
                        // The bits of every coordinate, not a formatted string of the regions (and their freehand
                        // points) each frame.
                        let mut h = std::collections::hash_map::DefaultHasher::new();
                        let rect = |h: &mut std::collections::hash_map::DefaultHasher, r: &RectD| [r.x, r.y, r.width, r.height].iter().for_each(|v| v.to_bits().hash(h));
                        rect(&mut h, &area);
                        for r in &clear {
                            std::mem::discriminant(&r.shape).hash(&mut h);
                            rect(&mut h, &r.bounds);
                            r.points.iter().for_each(|&(x, y)| (x.to_bits(), y.to_bits()).hash(&mut h));
                        }
                        dim_alpha.hash(&mut h);
                        h.finish()
                    };
                    let slot = self.slots.get_mut(&id).unwrap();
                    let cached = slot.dim.as_ref().filter(|(k, _, _)| *k == key).map(|(_, img, _)| img.clone());
                    let image = cached.or_else(|| {
                        let pixmap = paint::dim_pixmap(area, &clear, dim_color)?;
                        let image = surface::pixmap_image(&pixmap);
                        if let Some((_, old, _)) = slot.dim.replace((key, image.clone(), area)) {
                            slot.stale.push(old);
                        }
                        Some(image)
                    });
                    dim_image = image.map(|img| (map.rect(&area), img));
                }
            } else {
                let covered: Vec<RectD> = clear.iter().map(|r| r.bounds).collect();
                dim_rects = selection::uncovered_rects(surface, &covered).iter().map(|r| map.rect(r)).collect();
            }
        }

        let mut outlines = Vec::new();
        for region in &self.regions {
            let visible = region.bounds.intersect(&surface);
            if visible.is_valid() {
                outlines.extend(map.outline(&region.with_bounds(if region.is_rectangle() { visible } else { region.bounds })));
            }
        }
        if extra_hover.is_valid() {
            outlines.extend(map.outline(&CaptureRegion::new(self.hover_shape(), extra_hover)));
        }
        if active.is_valid() {
            outlines.extend(map.outline(&active_region));
        }
        let center_crosshair = (self.options.show_center_crosshair && valid_selection).then(|| map.rect(&self.selection.bounds));
        let screen_crosshair = (self.region_tool && self.options.show_screen_crosshair).then_some(()).and(self.cursor).map(|c| map.point(c));
        let nodes = if self.resize_nodes_visible() { ResizeNode::ALL.iter().map(|n| map.point(n.position(&self.selection.bounds))).collect() } else { Vec::new() };
        let ticks = if self.ruler && valid_selection { selection::ruler_ticks(self.selection.bounds).iter().map(|r| map.rect(r)).collect() } else { Vec::new() };
        Overlay { dim_color, dim_rects, dim_path, dim_image, outlines, ticks, center_crosshair, screen_crosshair, nodes }
    }

    fn frame(&mut self, window: &mut Window, palette: &sharex_theme::Palette) -> Option<Frame> {
        self.ensure_layer(window);
        let id = window.window_handle().window_id();
        let monitor = self.monitor_rect(self.slots.get(&id)?.monitor);
        let s = image_scale(window, monitor.width);
        let map = Mapping { origin: (monitor.x as f64, monitor.y as f64), scale: s };
        let surface = RectD::from_pixel(monitor);

        let overlay = self.overlay_visible().then(|| self.overlay(id, surface, map));

        let slot = self.slots.get_mut(&id)?;
        let stale = std::mem::take(&mut slot.stale);
        surface::drop_images(window, stale);
        let slot = self.slots.get(&id)?;

        let tiles = self
            .tiles
            .iter()
            .filter_map(|t| {
                let tr = PixelRect { x: t.x as i32, y: t.y as i32, width: t.width, height: t.height };
                tr.intersect(&monitor)?;
                Some((map.rect(&RectD::from_pixel(tr)), t.image.clone()))
            })
            .collect();

        // `RegionCaptureWindow`: the crosshair, the open hand over a resize node and the closed hand while moving or
        // resizing the selection.
        // A hit test over every annotation: once per frame.
        let hovered = self.annotation_hover();
        let cursor = if self.color_pick.is_some() {
            CursorStyle::Crosshair
        } else if self.region_tool {
            match self.interaction {
                Interaction::Moving | Interaction::Resizing(_) => CursorStyle::ClosedHand,
                _ if self.cursor.is_some_and(|c| self.resize_node_at(window, map.point(c)).is_some()) => CursorStyle::OpenHand,
                _ => CursorStyle::Crosshair,
            }
        } else {
            let to_window = |p: sharex_annotate::Point| map.point((p.x as f64, p.y as f64));
            let over_handle = self.cursor.is_some_and(|c| annotation_canvas::handle_at(&self.editor, map.point(c), to_window).is_some());
            annotation_canvas::canvas_cursor(&self.editor, over_handle, hovered.is_some())
        };
        let hover = hovered.and_then(|i| HoverOutline::of(&self.editor, i, 1.0 / s, |p| map.point((p.x as f64, p.y as f64))));

        let tool_region = self.editor.region_rect().map(|(tool, r)| {
            (tool, Bounds::from_corners(map.point((r.left as f64, r.top as f64)), map.point((r.right as f64, r.bottom as f64))))
        });

        Some(Frame {
            hover,
            tool_region,
            tiles,
            layers: slot.layers.frame(),
            map,
            monitor_size: size(px(monitor.width as f32 / s), px(monitor.height as f32 / s)),
            scale: s,
            accent: palette.accent_start,
            overlay,
            handles: self.editor.handles().into_iter().map(|(_, p)| map.point((p.x.round() as f64, p.y.round() as f64))).collect(),
            cursor,
        })
    }
}

impl ToolbarHost for RegionCapture {
    fn insert_pasted_image(&mut self, image: RgbaImage, path: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.insert_image_at_cursor_monitor(image, path, window, cx);
    }

    fn paste_annotation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let changes = self.editor.paste_annotation();
        if changes.any() {
            // Leaves the region tool, under which the pasted annotation could not be moved.
            self.activate_annotation_tool(window, cx);
        }
    }

    fn editor(&self) -> &Editor {
        &self.editor
    }

    fn editor_mut(&mut self) -> &mut Editor {
        &mut self.editor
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

    /// Picks from the frozen screenshot this capture already shows.
    fn pick_screen_color(&mut self, which: Popup, _window: &mut Window, cx: &mut Context<Self>) {
        self.color_pick = Some(which);
        cx.notify();
    }

    fn apply(&mut self, changes: Changes, _window: &mut Window, cx: &mut Context<Self>) {
        if changes.any() {
            self.invalidate_layers();
            cx.notify();
        }
    }

    #[cfg(test)]
    fn move_pointer(&mut self, dx: i32, dy: i32, _window: &Window) {
        window_click_tests::POINTER_MOVES.with_borrow_mut(|moves| moves.push((dx, dy)));
    }

    fn popup(&self) -> Option<Popup> {
        self.popup
    }

    fn set_popup(&mut self, popup: Option<Popup>, cx: &mut Context<Self>) {
        self.popup = popup;
        cx.notify();
    }

    fn toolbar_metrics(&self) -> ToolbarMetrics {
        self.capture_toolbar_metrics()
    }

    fn toolbar_layout(&self) -> &ToolbarLayout {
        &self.toolbar_layout
    }

    fn is_tool_active(&self, tool: EditorTool) -> bool {
        !self.region_tool && self.editor.tool == tool
    }

    fn is_item_active(&self, kind: ItemKind) -> bool {
        match kind {
            ItemKind::Host(id) => self.region_tool && id == shape_item_id(self.region_shape),
            ItemKind::Builtin(ToolbarItem::Tool(t)) => self.is_tool_active(t),
            ItemKind::Builtin(_) => false,
        }
    }

    fn activate_host_item(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(shape) = item_shape(id) {
            self.activate_region_tool(Some(shape), window, cx);
        }
    }

    /// The Image tool picks an image file and inserts it; the Emoji tool opens the emoji picker in this window and
    /// inserts the chosen emoji (`MainViewModel.SelectTool`). Neither becomes the active tool.
    fn activate_tool(&mut self, tool: EditorTool, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        if tool == EditorTool::Image {
            let changes = self.editor.select(None);
            self.apply(changes, window, cx);
            if self.emoji_picker.is_none() {
                annotation_canvas::pick_image_file(window, cx, |this: &mut Self, image, path, window, cx| {
                    this.insert_image_at_cursor_monitor(image, Some(path), window, cx);
                });
            }
            return;
        }
        if tool == EditorTool::Emoji {
            let changes = self.editor.select(None);
            self.apply(changes, window, cx);
            self.open_emoji_picker(None, window, cx);
            return;
        }
        let changes = self.editor.set_tool(tool);
        self.apply(changes, window, cx);
        self.activate_annotation_tool(window, cx);
    }
}

impl Render for RegionCapture {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        toolbar::sync_color_picker(self, cx);
        let Some(frame) = self.frame(window, &p) else { return div().into_any_element() };
        let monitor_index = self.slot(window).map(|s| s.monitor).unwrap_or(0);
        let entity: Entity<Self> = cx.entity();

        let paint_entity = entity;
        let surface = canvas(
            move |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                frame.paint(&hitbox, window);
                // X11: a press on another monitor's overlay (a text box there) takes the keyboard to that overlay,
                // before any element handles the press, as Windows activates the overlay pressed on.
                let v = paint_entity.clone();
                window.on_mouse_event(move |_: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        v.update(cx, |this, _| {
                            if let Some(keyboard) = this.keyboard.as_mut() {
                                keyboard.move_to(window);
                            }
                        });
                    }
                });
                let v = paint_entity.clone();
                let hb = hitbox.clone();
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && hb.is_hovered(window) {
                        v.update(cx, |this, cx| this.on_mouse_down(e, window, cx));
                    }
                });
                let v = paint_entity.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        v.update(cx, |this, cx| this.on_mouse_move(e, window, cx));
                    }
                });
                let v = paint_entity.clone();
                window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        v.update(cx, |this, cx| this.on_mouse_up(e, window, cx));
                    }
                });
                let v = paint_entity.clone();
                window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        v.update(cx, |this, cx| this.on_scroll(e, window, cx));
                    }
                });
            },
        )
        .absolute()
        .inset_0();

        // HUD: magnifier with the pointer label below it, near the pointer; the selection size label below (or
        // above) the selection. While an annotation tool is active only Blur, Pixelate and Smart eraser keep the
        // magnifier and pointer label, and the selection size label is hidden.
        let s = self.window_image_scale(window);
        let monitor_size = window.viewport_size();
        let mut hud = div().absolute().inset_0();
        let hud_tool = magnifier::shown_for_tool(self.region_tool, self.editor.tool) || self.color_pick.is_some();
        if let (Some(c), true) = (frame_cursor(self, window), hud_tool && (self.magnifier_shown() || self.options.show_info || self.color_pick.is_some())) {
            let magnifier = self.magnifier_view(window, &p);
            let (mw, mh) = magnifier.1;
            // `PositionPanelNearPointer` with offset 18, flipped when it would leave the monitor.
            let offset = 18.0;
            let (mut x, mut y) = (f32::from(c.x) + offset, f32::from(c.y) + offset);
            if x + mw > f32::from(monitor_size.width) {
                x = f32::from(c.x) - mw - offset;
            }
            if y + mh > f32::from(monitor_size.height) {
                y = f32::from(c.y) - mh - offset;
            }
            let x = (x.clamp(0.0, (f32::from(monitor_size.width) - mw).max(0.0)) * s).round() / s;
            let y = (y.clamp(0.0, (f32::from(monitor_size.height) - mh).max(0.0)) * s).round() / s;
            hud = hud.child(div().absolute().left(px(x)).top(px(y)).child(magnifier.0));
        }
        if let Some((text, below, above)) = self.selection_label(window) {
            let w_est = estimated_text_width(&text) + 16.0;
            let h = 8.0 + 18.0 * text.lines().count().max(1) as f32;
            let mut y = f32::from(below.y) + 8.0;
            if y + h > f32::from(monitor_size.height) {
                y = f32::from(above.y) - h;
            }
            let x = f32::from(below.x).clamp(0.0, (f32::from(monitor_size.width) - w_est).max(0.0));
            let y = y.clamp(0.0, (f32::from(monitor_size.height) - h).max(0.0));
            hud = hud.child(div().absolute().left(px(x)).top(px(y)).child(info_panel(text, false, &p)));
        }
        if sharex_capture::profile::enabled() {
            self.profile_first_frame(window);
        }
        if self.options.show_fps {
            // Redraws every frame, so the count is how fast Region Capture can draw, up to the display's rate.
            window.request_animation_frame();
            let fps = self.slots.get_mut(&window.window_handle().window_id()).and_then(|slot| {
                slot.fps.tick(std::time::Instant::now());
                slot.fps.fps()
            });
            if let Some(fps) = fps {
                hud = hud.child(div().absolute().top(px(10.0)).right(px(10.0)).child(info_panel(format!("FPS: {fps}"), true, &p)));
            }
        }

        let toolbar = monitor_has_toolbar(self, window).then(|| {
            let leading = self.toolbar_leading(&p, cx);
            let main = toolbar::main_toolbar(self, Some(leading), false, None, window, cx);
            let options = if self.region_tool { None } else { toolbar::options_toolbar(self, window, cx) };
            // Anchored by its top centre, so it stays put when the options row changes its width.
            let m = &self.monitors[monitor_index].bounds;
            let (ax, ay) = self.clamped_toolbar_anchor();
            let center = ((ax - m.x as f64) / s as f64) as f32;
            let top = ((ay - m.y as f64) / s as f64) as f32;
            let span = 8000.0;
            div()
                .id("capture-toolbar")
                .absolute()
                .top(px(top))
                .left(px(center - span / 2.0))
                .w(px(span))
                .flex()
                .flex_col()
                .items_center()
                .child({
                    // Records where the main toolbar is, so the wheel over it sizes it instead of the magnifier.
                    let cell = self.slot(window).map(|s| s.toolbar_bounds.clone());
                    div().relative().child(main).child(
                        canvas(move |bounds, _, _| { if let Some(c) = &cell { c.set(Some(bounds)) } }, |_, _, _, _| ()).absolute().inset_0(),
                    )
                })
                .children(options)
        });

        div()
            .id("region-capture")
            .key_context("RegionCapture")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_modifiers_changed(cx.listener(Self::on_modifiers_changed))
            .capture_any_mouse_down(cx.listener(|this, _, _, _| this.toolbar_follows_pointer = false))
            .size_full()
            .relative()
            .overflow_hidden()
            .font_family(theme.font_family)
            .line_height(gpui::relative(theme.line_height))
            .text_size(px(13.0))
            .text_color(hsla(p.text))
            .bg(gpui::black())
            .child(surface)
            .child(hud)
            .children(toolbar)
            .children(self.text_box_in(window))
            .children(self.emoji_picker_in(window, &p, cx))
            .into_any_element()
    }
}

fn frame_cursor(this: &RegionCapture, window: &Window) -> Option<Point<Pixels>> {
    let slot = this.slot(window)?;
    let m = this.monitor_rect(slot.monitor);
    let (x, y) = this.cursor?;
    let (x, y) = (x as i32, y as i32);
    if !m.contains(x, y) {
        return None;
    }
    let s = image_scale(window, m.width);
    Some(point(px((x - m.x) as f32 / s), px((y - m.y) as f32 / s)))
}

/// About how wide [`info_panel`] draws the longest line of `text`, for placing the panel before it is laid out. By
/// character, not by byte: a Cyrillic letter has two bytes, a CJK character three and twice the width.
fn estimated_text_width(text: &str) -> f32 {
    let width = |line: &str| line.chars().map(|c| if c >= '\u{1100}' { 12.0 } else { 7.0 }).sum::<f32>();
    text.lines().map(width).fold(0.0, f32::max)
}

/// `Border` of the pointer and selection labels: Background.Main, 1px border, radius 5, padding 7,4, 12px SemiBold.
/// The pointer label's lines are centred (`TextAlignment="Center"`); the selection label's start at the left.
fn info_panel(text: String, centered: bool, p: &sharex_theme::Palette) -> impl IntoElement {
    use gpui::prelude::FluentBuilder as _;
    div()
        .bg(hsla(p.background_main))
        .border_1()
        .border_color(hsla(p.border))
        .rounded(px(5.0))
        .px(px(7.0))
        .py(px(4.0))
        .text_size(px(12.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(hsla(p.text))
        .when(centered, |d| d.text_center())
        .whitespace_nowrap()
        .flex()
        .flex_col()
        .when(centered, |d| d.items_center())
        .children(text.lines().map(|l| div().child(l.to_string())))
}

impl RegionCapture {
    /// `UpdateSelectionInfo`: the size of the selection, or of the hovered window when nothing is selected yet.
    fn selection_label(&self, window: &Window) -> Option<(String, Point<Pixels>, Point<Pixels>)> {
        if !self.options.show_info || self.color_pick.is_some() || !self.region_tool {
            return None;
        }
        let r = if self.selection.bounds.is_valid() { self.selection.bounds } else { self.hover };
        if !r.is_valid() {
            return None;
        }
        let slot = self.slot(window)?;
        let m = self.monitor_rect(slot.monitor);
        // The label is on the monitor containing the rectangle's bottom-left corner.
        let bottom = (r.bottom() - 1.0).max(r.y);
        if !m.contains(r.x.floor() as i32, bottom.floor() as i32) {
            return None;
        }
        let map = Mapping { origin: (m.x as f64, m.y as f64), scale: image_scale(window, m.width) };
        let width = (r.width.round() as i32).max(1);
        let height = (r.height.round() as i32).max(1);
        let text = if self.ruler {
            selection::ruler_text(r.to_pixels(self.image_size()).offset(self.origin.0, self.origin.1))
        } else {
            format!("X: {} Y: {} W: {width} H: {height}", self.origin.0 + r.x.round() as i32, self.origin.1 + r.y.round() as i32)
        };
        Some((
            text,
            map.point((r.x, r.bottom())),
            map.point((r.x, r.y)),
        ))
    }

    /// The magnifier and the pointer label (`MagnifierPanel`: spacing 10).
    fn magnifier_view(&mut self, window: &Window, p: &sharex_theme::Palette) -> (gpui::AnyElement, (f32, f32)) {
        let s = self.window_image_scale(window);
        let cursor = self.cursor;
        let mut col = div().flex().flex_col().items_center().gap(px(10.0));
        let mut w: f32 = 0.0;
        let mut h: f32 = 0.0;
        let show_magnifier = self.magnifier_shown() || self.color_pick.is_some();
        if show_magnifier
            && let Some(c) = cursor.map(|c| self.pixel(c))
        {
            let id = window.window_handle().window_id();
            let rendered = self.slots.get_mut(&id).and_then(|slot| {
                slot.magnifier.render(&self.editor.document.image, c, &self.options, p.accent_start, s, &mut slot.stale)
            });
            if let Some((image, sz)) = rendered {
                w = f32::from(sz.width);
                h += f32::from(sz.height);
                col = col.child(
                    canvas(|_, _, _| (), move |bounds, _, window, _| {
                        let _ = window.paint_image(bounds, bounds, Corners::default(), image, 0, false);
                    })
                    .w(sz.width)
                    .h(sz.height),
                );
            }
        }
        if (self.options.show_info || self.color_pick.is_some())
            && let Some(c) = cursor
        {
            let text = self.pointer_info_text(c);
            let lines = text.lines().count().max(1) as f32;
            w = w.max(estimated_text_width(&text) + 16.0);
            h += if show_magnifier { 10.0 } else { 0.0 } + 8.0 + 18.0 * lines;
            col = col.child(info_panel(text, true, p));
        }
        (col.into_any_element(), (w, h))
    }

    /// The drag handle (`toolbar-drag-handle`: 14px wide, six dots, `Text.Secondary`, `Text` when hovered). Dragging it
    /// moves the toolbar; a double click puts it back in its default place.
    fn toolbar_leading(&mut self, p: &sharex_theme::Palette, cx: &mut Context<Self>) -> gpui::AnyElement {
        let m = self.capture_toolbar_metrics();
        let dots = |color: Rgba8| {
            sharex_ui::vector::vector(
                format!(
                    "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 6 14\" width=\"6\" height=\"14\"><path fill=\"{}\" d=\"M0,0h2v2h-2z M4,0h2v2h-2z M0,4h2v2h-2z M4,4h2v2h-2z M0,8h2v2h-2z M4,8h2v2h-2z M0,12h2v2h-2z M4,12h2v2h-2z\"/></svg>",
                    sharex_ui::vector::svg_hex(color)
                ),
                6.0 * m.scale,
                14.0 * m.scale,
            )
        };
        let tip = sharex_l10n::tr(sc::RegionCaptureWindow_MoveToolbar);
        div()
            .id("toolbar-drag-handle")
            .group("toolbar-drag-handle")
            .w(px(14.0 * m.scale))
            .flex()
            .items_center()
            .justify_center()
            // `Cursor="SizeAll"`.
            .cursor(sharex_ui::cursor::size_all())
            .relative()
            .child(div().group_hover("toolbar-drag-handle", |d| d.invisible()).child(dots(p.text_secondary)))
            .child(div().absolute().inset_0().flex().items_center().justify_center().invisible().group_hover("toolbar-drag-handle", |d| d.visible()).child(dots(p.text)))
            .tooltip(move |window, cx| sharex_ui::tooltip::Tooltip::view(tip.into(), window, cx))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                let Some(p) = this.to_image(window, e.position) else { return };
                let desktop = (p.0 + this.origin.0 as f64, p.1 + this.origin.1 as f64);
                if e.click_count >= 2 {
                    this.toolbar_drag = None;
                    this.options.toolbar_position = None;
                    this.update_toolbar_position((desktop.0 as i32, desktop.1 as i32));
                } else {
                    let anchor = this.clamped_toolbar_anchor();
                    this.toolbar_anchor = anchor;
                    this.toolbar_drag = Some((desktop.0 - anchor.0, desktop.1 - anchor.1));
                }
                cx.notify();
            }))
            .into_any_element()
    }

    /// The toolbar's metrics: compact, and scaled so its buttons are the custom button size tall.
    fn capture_toolbar_metrics(&self) -> ToolbarMetrics {
        let compact = self.options.compact_toolbar;
        let mut metrics = ToolbarMetrics { compact, scale: 1.0, all_corners: compact };
        if self.options.use_custom_toolbar_button_size {
            metrics.scale = self.options.toolbar_button_size.clamp(TOOLBAR_BUTTON_SIZE_MIN, TOOLBAR_BUTTON_SIZE_MAX) as f32 / metrics.button();
        }
        metrics
    }

    /// The main toolbar's size in logical pixels, from its items (the options row is centred under it).
    fn toolbar_size(&self) -> (f64, f64) {
        let m = self.capture_toolbar_metrics();
        let s = m.scale as f64;
        let button = m.button() as f64;
        let (pad, gap) = if m.compact { (2.0 * s, s) } else { (4.0 * s, 4.0 * s) };
        let mut w = 2.0 + 2.0 * pad + 14.0 * s;
        let mut children = 1;
        for item in self.toolbar_layout.visible() {
            if item.shows_group_separator() {
                w += 1.0 + item.spacer_width as f64 * s + if m.compact { 4.0 * s } else { 0.0 };
                children += 1;
            }
            w += button;
            children += 1;
        }
        w += gap * (children - 1) as f64;
        (w, 2.0 + 2.0 * pad + button)
    }

    fn monitor_at(&self, (x, y): (i32, i32)) -> Option<usize> {
        self.monitors.iter().position(|m| m.bounds.contains(x, y))
    }

    /// The monitor the toolbar is on: the one with its anchor, else the nearest.
    fn toolbar_monitor(&self) -> usize {
        let (x, y) = (self.toolbar_anchor.0 as i32, self.toolbar_anchor.1 as i32);
        self.monitor_at((x, y)).unwrap_or_else(|| {
            let distance = |m: &MonitorInfo| {
                let dx = (m.bounds.x - x).max(0).max(x - m.bounds.right());
                let dy = (m.bounds.y - y).max(0).max(y - m.bounds.bottom());
                dx as i64 * dx as i64 + dy as i64 * dy as i64
            };
            (0..self.monitors.len()).min_by_key(|i| distance(&self.monitors[*i])).unwrap_or(0)
        })
    }

    /// `UpdateToolbarPosition`: the saved position when it is on a monitor, else the top centre of the monitor at
    /// `desktop`, below the camera housing of a MacBook, which would hide the middle of the toolbar.
    fn update_toolbar_position(&mut self, desktop: (i32, i32)) {
        if let Some(saved) = self.options.toolbar_position
            && self.monitor_at(saved).is_some()
        {
            self.toolbar_anchor = (saved.0 as f64, saved.1 as f64);
            return;
        }
        if let Some(i) = self.monitor_at(desktop) {
            let m = &self.monitors[i];
            let b = m.bounds;
            let obscured = sharex_ui::native::obscured_top(m.id) * m.pixels_per_point();
            self.toolbar_anchor = (b.x as f64 + b.width as f64 / 2.0, b.y as f64 + obscured.ceil() as f64);
        }
    }

    /// `PositionCaptureToolbar`: the anchor, moved so the whole toolbar stays on its monitor.
    fn clamped_toolbar_anchor(&self) -> (f64, f64) {
        let m = &self.monitors[self.toolbar_monitor()];
        // Image pixels per logical pixel, as the overlay draws with: not the reported scale factor, which differs on
        // a 1x monitor beside a Retina one (macOS) and at fractional X11 scales.
        let s = m.pixels_per_point() as f64;
        let (w, h) = self.toolbar_size();
        let (w, h) = (w * s, h * s);
        let b = m.bounds;
        let x = if w >= b.width as f64 { b.x as f64 + b.width as f64 / 2.0 } else { self.toolbar_anchor.0.clamp(b.x as f64 + w / 2.0, b.right() as f64 - w / 2.0) };
        let y = self.toolbar_anchor.1.clamp(b.y as f64, (b.bottom() as f64 - h).max(b.y as f64));
        (x, y)
    }

    /// Ctrl + mouse wheel over the toolbar makes it bigger or smaller, and keeps the size for the next capture.
    fn on_toolbar_scroll(&mut self, e: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if !e.modifiers.control {
            return;
        }
        cx.stop_propagation();
        let step = sharex_ui::wheel::step(e.delta, false);
        if step == 0 {
            return;
        }
        let current = self.capture_toolbar_metrics().button().round() as i32;
        let size = (current + step * TOOLBAR_BUTTON_SIZE_STEP).clamp(TOOLBAR_BUTTON_SIZE_MIN as i32, TOOLBAR_BUTTON_SIZE_MAX as i32);
        self.options.use_custom_toolbar_button_size = true;
        self.options.toolbar_button_size = size as u32;
        cx.notify();
    }
}

impl RegionCapture {
    /// `SHAREX_PROFILE_STARTUP`: logs when this window first renders and when its next frame starts, which is after
    /// the first one was drawn.
    fn profile_first_frame(&mut self, window: &mut Window) {
        let Some(slot) = self.slots.get_mut(&window.window_handle().window_id()) else { return };
        if slot.profiled {
            return;
        }
        slot.profiled = true;
        let index = slot.monitor;
        sharex_capture::profile::mark(&format!("region: overlay {index} first render"));
        window.on_next_frame(move |_, _| sharex_capture::profile::frame_drawn(|| format!("region: overlay {index} first frame drawn")));
    }
}

/// `ToolbarButtonSizeWheelStep` and the button size limits.
const TOOLBAR_BUTTON_SIZE_STEP: i32 = 4;
const TOOLBAR_BUTTON_SIZE_MIN: u32 = 16;
const TOOLBAR_BUTTON_SIZE_MAX: u32 = 96;

/// Starts Region Capture on every monitor. `done` receives the result after the windows close, a cancelled one when they
/// could not open.
pub fn start(screenshot: Screenshot, options: RegionOptions, editor_options: EditorOptions, cx: &mut App, done: impl FnOnce(RegionResult, &RegionOptions, &mut App) + 'static) {
    start_with(screenshot, options, editor_options, false, cx, done)
}

/// The classic ruler over the frozen screen (`ClassicRulerWindow`, the ShareX 21 ruler), with Region Capture's
/// options: draw, move or resize a rectangle, or click a window, to measure it. Ctrl+C copies the measurement, a right
/// click on the rectangle removes it, and a right click elsewhere or Escape closes the ruler.
pub fn classic_ruler(screenshot: Screenshot, options: RegionOptions, cx: &mut App) {
    let options = RegionOptions {
        quick_capture: false,
        multi_region_mode: false,
        allow_multiple_regions: false,
        enable_annotations: false,
        action_right_click: RegionAction::RemoveShapeCancelCapture,
        action_middle_click: RegionAction::None,
        action_x1_click: RegionAction::None,
        action_x2_click: RegionAction::None,
        active_monitor_mode: false,
        cursor: None,
        last_regions: Vec::new(),
        ..options
    };
    start_with(screenshot, options, EditorOptions::default(), true, cx, |_, _, _| {})
}

/// The rectangles hovering can select: the capture's window list, without the controls inside windows unless
/// `detect_controls` (`WindowsRectangleList.IncludeChildWindows`).
fn hover_targets(mut windows: Vec<WindowInfo>, detect_controls: bool) -> Vec<WindowInfo> {
    if !detect_controls {
        windows.retain(|w| w.kind != WindowKind::Control);
    }
    windows
}

/// `FindTopLevelWindowInfo`: the window the capture is named after (`%t`, the process). The selected rectangle when it
/// is a window, else the window under the pointer (the clicked one), else the one under the selection's center. A
/// client area or a control never names it: they fall through to the window around them.
fn top_level_window_info(selected: Option<&WindowInfo>, windows: &[WindowInfo], pointer: (i32, i32), screen: PixelRect) -> Option<WindowInfo> {
    if let Some(w) = selected.filter(|w| w.kind.is_window()) {
        return Some(w.clone());
    }
    let mut p = pointer;
    if !screen.contains(p.0, p.1) {
        p = (screen.x + screen.width as i32 / 2, screen.y + screen.height as i32 / 2);
    }
    windows.iter().find(|w| w.kind.is_window() && w.bounds.contains(p.0, p.1)).cloned()
}

/// The result's `windowHandle`: the selected rectangle's handle when it is a window and the capture is exactly its
/// bounds. A client area or a control gives none, as in C# (`_selectedCandidate is { IsWindow: true }`).
fn selected_window_handle(selected: Option<&WindowInfo>, screen: PixelRect) -> Option<u64> {
    selected.filter(|w| w.kind.is_window() && w.bounds == screen && w.handle != 0).map(|w| w.handle)
}

/// `RegionCaptureOptions.InputDelay`.
const INPUT_DELAY: std::time::Duration = std::time::Duration::from_millis(500);

fn start_with(
    screenshot: Screenshot,
    options: RegionOptions,
    editor_options: EditorOptions,
    ruler: bool,
    cx: &mut App,
    done: impl FnOnce(RegionResult, &RegionOptions, &mut App) + 'static,
) {
    // The pointer as the capture read it (Hyprland), else as the platform tells it now; read once.
    let pointer = screenshot.pointer();
    let Screenshot { image, bgra, origin, mut monitors, windows, .. } = screenshot;
    let windows = hover_targets(windows, options.detect_controls);
    overlay::monitors_in_gpui_units(&mut monitors, cx);
    let tiles = match bgra {
        Some(bgra) if bgra.len() == image.width() as usize * image.height() as usize * 4 => {
            surface::tiles_from_bgra(image.width(), image.height(), bgra)
        }
        _ => surface::tiles(&image),
    };
    sharex_capture::profile::mark("region: tiles");
    let mut editor = Editor::new(image, editor_options);
    editor.set_text_measure(Box::new(EngineMeasure));
    editor.set_cursor_images(Box::new(sharex_editor::cursors::cursor_image));
    editor.set_tool(EditorTool::Rectangle);
    let mut options = options;
    if let Some((image, (x, y))) = options.cursor.take() {
        // `InsertWorkspaceImageAnnotation`: the cursor can be moved or deleted before capturing.
        editor.insert_image(image, sharex_annotate::Point::new((x - origin.0) as f32, (y - origin.1) as f32), EditorTool::Image, None);
        editor.select(None);
    }
    if options.active_monitor_mode
        && let Some(bounds) = monitors.iter().map(|m| m.bounds).reduce(|a, b| a.union(&b))
    {
        sharex_capture::clip_cursor(Some(bounds));
    }

    let toolbar_layout = region_toolbar_layout(&options.toolbar_items, options.enable_annotations);
    let cursor_monitor = pointer.and_then(|(x, y)| monitors.iter().position(|m| m.bounds.contains(x, y))).unwrap_or(0);
    let cursor = pointer.map(|(x, y)| ((x - origin.0) as f64, (y - origin.1) as f64));
    let state = cx.new(|cx| {
        let mut state = RegionCapture {
            origin,
            monitors: monitors.clone(),
            windows,
            editor,
            options,
            renderer: Renderer::new(),
            effect_textures: EffectTextures::default(),
            tiles,
            region_tool: true,
            region_shape: RegionShape::Rectangle,
            selection: CaptureRegion::default(),
            selected_window: None,
            regions: Vec::new(),
            hover: RectD::default(),
            hover_window: None,
            interaction: Interaction::None,
            press_point: (0.0, 0.0),
            last_pointer: cursor.unwrap_or_default(),
            last_creation_point: (0.0, 0.0),
            interaction_start: CaptureRegion::default(),
            freehand: None,
            freehand_straight: false,
            moving_during_creation: false,
            control_held_during_creation: false,
            right_pressed: false,
            magnifier_hidden_by_wheel: false,
            keyboard_enabled: false,
            toolbar_hidden: false,
            cursor,
            toolbar_anchor: (0.0, 0.0),
            toolbar_follows_pointer: true,
            toolbar_drag: None,
            slots: HashMap::new(),
            focus: cx.focus_handle(),
            text_box: None,
            emoji_picker: None,
            popup: None,
            completion: Some(Box::new(done)),
            close_watch: None,
            keyboard: None,
            toolbar_layout,
            color_picker: None,
            font_picker: None,
            color_pick: None,
            ruler,
        };
        if let Some(c) = cursor {
            state.update_hover(c);
        }
        let pointer = pointer.unwrap_or_else(|| {
            let b = state.monitors.get(cursor_monitor).map(|m| m.bounds).unwrap_or_default();
            (b.x, b.y)
        });
        state.update_toolbar_position(pointer);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(INPUT_DELAY).await;
            let _ = this.update(cx, |s: &mut RegionCapture, _| s.keyboard_enabled = true);
        })
        .detach();
        state
    });

    let displays = cx.displays();
    let matched = match_monitors(&monitors, &displays);
    let wayland = on_wayland();
    let mut style = overlay_style(std::env::consts::OS, wayland);
    let x_screens = displays_are_x_screens(std::env::consts::OS, wayland);
    // Each overlay: its monitor, the bounds of a window and of a layer surface, its display and whether it is the one
    // under the pointer, which takes the keyboard.
    let overlays: Vec<(usize, Bounds<Pixels>, Bounds<Pixels>, Option<gpui::DisplayId>, bool)> = overlay_open_order(style, monitors.len(), cursor_monitor)
        .into_iter()
        .map(|index| {
            let monitor = &monitors[index];
            let display = matched[index].map(|i| &displays[i]);
            let bounds = overlay_bounds(monitor.logical, display.map(|d| d.bounds()), x_screens);
            // Layer surfaces: the output's logical size (`monitor.logical`, never 0x0). GPUI's `wl_output` bounds use
            // the integer scale, so under a fractional scale `monitor.logical` is the real logical rect.
            let layer_bounds = {
                let (x, y, w, h) = monitor.logical;
                Bounds::new(point(px(x), px(y)), size(px(w.max(1.0)), px(h.max(1.0))))
            };
            (index, bounds, layer_bounds, display.map(|d| d.id()), index == cursor_monitor)
        })
        .collect();
    let monitor_count = monitors.len();
    // GPUI opens each window asynchronously, so the overlays open one after another in a task, with the open animation
    // off until the last has opened. Queue the first overlay synchronously here so it does not wait an extra executor
    // turn before creating its surface.
    let animation = sharex_capture::open_animation_off();
    let open_overlay = |state_for_window: Entity<RegionCapture>, style: OverlayStyle, index: usize, bounds: Bounds<Pixels>, layer_bounds: Bounds<Pixels>, display_id: Option<gpui::DisplayId>, focus: bool, cx: &mut App| -> gpui::Task<anyhow::Result<WindowHandle<RegionCapture>>> {
        let options = overlay_window_options(style, if style == OverlayStyle::LayerShell { layer_bounds } else { bounds }, display_id, focus);
        cx.open_window(options, move |window, cx| {
            // The slot before the window's first frame, which GPUI draws as it opens: without it that frame
            // is empty and nothing asks for the next.
            let any = window.window_handle();
            state_for_window.update(cx, |s, _| {
                s.slots.insert(any.window_id(), Slot { monitor: index, handle: any, layers: AnnotationLayers::default(), layer_dirty: true, dim: None, stale: Vec::new(), magnifier: Default::default(), toolbar_bounds: Default::default(), fps: Default::default(), profiled: false });
            });
            // macOS: the whole display, menu bar included, not the part below it (#1505).
            sharex_ui::native::cover_screen(window, cx);
            // The frozen screen, which was converted to sRGB, looks as the screen under it.
            sharex_ui::native::show_in_srgb(window);
            if overlay_takes_keys(style, focus) {
                let handle = state_for_window.read(cx).focus.clone();
                window.focus(&handle, cx);
            }
            // A font or color picker that had the focus gives it back as it closes, so Escape and the hotkeys still work.
            state_for_window.update(cx, |s, cx| sharex_ui::focus::keep_focus(&s.focus.clone(), window, cx));
            if focus {
                // X11: an override-redirect overlay gets no keyboard from the window manager (Escape).
                let keyboard = sharex_ui::native::take_overlay_keyboard(window, cx);
                state_for_window.update(cx, |s, _| s.keyboard = keyboard);
            }
            state_for_window.clone()
        })
    };
    let mut overlay_iter = overlays.into_iter().enumerate();
    let first_overlay = overlay_iter.next().map(|(position, (index, bounds, layer_bounds, display_id, focus))| {
        let task = open_overlay(state.clone(), style, index, bounds, layer_bounds, display_id, focus, cx);
        (position, index, bounds, layer_bounds, display_id, focus, task)
    });
    let remaining: Vec<_> = overlay_iter.collect();
    cx.spawn(async move |cx| {
        let _animation = animation;
        let first_iter = first_overlay.into_iter().map(|(pos, idx, b, lb, did, foc, t)| (pos, idx, b, lb, did, foc, Some(t)));
        let rest_iter = remaining.into_iter().map(|(pos, (idx, b, lb, did, foc))| (pos, idx, b, lb, did, foc, None));
        for (position, index, bounds, layer_bounds, display_id, focus, queued) in first_iter.chain(rest_iter) {
            let mut opened = match queued {
                Some(task) => task.await,
                None => cx.update(|cx| open_overlay(state.clone(), style, index, bounds, layer_bounds, display_id, focus, cx)).await,
            };
            if let Err(e) = &opened
                && style == OverlayStyle::LayerShell
                && position == 0
                && layer_shell_unsupported(e)
            {
                // A compositor without wlr-layer-shell (GNOME): every overlay becomes a normal window, so the
                // capture is never half layer-shell and half toplevel.
                log::warn!("layer-shell overlay unavailable ({e}); falling back to normal windows");
                style = OverlayStyle::Windowed;
                opened = cx.update(|cx| open_overlay(state.clone(), style, index, bounds, layer_bounds, display_id, focus, cx)).await;
            }
            let opened = cx.update(|cx| match opened {
                // The capture ended (Escape on an overlay already open) before this one opened: it goes, with the
                // keyboard it may have taken as it opened.
                Ok(handle) if state.read(cx).completion.is_none() => {
                    let keyboard = state.update(cx, |s, _| {
                        s.slots.remove(&handle.window_id());
                        s.keyboard.take()
                    });
                    if let Some(keyboard) = keyboard {
                        keyboard.give_back();
                    }
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                    false
                }
                Ok(_) => {
                    sharex_capture::profile::mark_with(|| format!("region: overlay {index} opened"));
                    true
                }
                // The overlays already open close, and `done` hears that nothing was captured.
                Err(e) => {
                    log::error!("region capture failed: opening the overlay of monitor {index}: {e:#}");
                    sharex_capture::profile::finish("region capture failed");
                    state.update(cx, |s, cx| s.cancel(cx));
                    false
                }
            });
            if !opened {
                return;
            }
        }
        cx.update(|cx| {
            sharex_capture::profile::expect_frames(monitor_count);
            // A compositor can close one overlay by itself (layer surface `closed`: monitor unplugged, session
            // locked). That would strand the other overlays and never call `done`, so it cancels the whole capture.
            // Registered after the windows are open so that a failed open does not trigger it; `finish` takes
            // `completion` first, so the closes it causes itself are ignored.
            let watched = state.downgrade();
            let subscription = cx.on_window_closed(move |cx, id| {
                let _ = watched.update(cx, |s, cx| {
                    if s.completion.is_some() && s.slots.contains_key(&id) {
                        s.cancel(cx);
                    }
                });
            });
            state.update(cx, |s, _| s.close_watch = Some(subscription));
        });
    })
    .detach();
}

/// `RegionCaptureTasks.ApplyRegionMask` for an image of `bounds` (desktop pixels): keeps only the pixels inside
/// `regions`.
pub fn mask_regions(image: &RgbaImage, bounds: PixelRect, regions: &[PixelRect]) -> RgbaImage {
    let shapes: Vec<CaptureRegion> = regions.iter().map(|r| CaptureRegion::rectangle(RectD::from_pixel(*r))).collect();
    paint::apply_region_mask(image, &shapes, (bounds.x as f64, bounds.y as f64))
}

/// Whether the toolbar is shown in this window.
fn monitor_has_toolbar(this: &RegionCapture, window: &Window) -> bool {
    this.slot(window).is_some_and(|s| s.monitor == this.toolbar_monitor()) && this.color_pick.is_none() && !this.toolbar_hidden && this.options.enable_annotations
}

impl RegionCapture {
    /// The text box, in the window of the monitor its annotation starts on.
    fn text_box_in(&self, window: &Window) -> Option<gpui::AnyElement> {
        let id = self.text_box.as_ref()?.id;
        let a = self.editor.document.find(id)?;
        let slot = self.slot(window)?;
        let m = self.monitor_rect(slot.monitor);
        let start = (a.rect().left as f64, a.rect().top as f64);
        let inside = start.0 >= m.x as f64 && start.1 >= m.y as f64 && start.0 < (m.x + m.width as i32) as f64 && start.1 < (m.y + m.height as i32) as f64;
        if !inside {
            return None;
        }
        let s = image_scale(window, m.width);
        let (mx, my) = (m.x as f32, m.y as f32);
        sharex_editor::text_box::text_box_element(self, move |p| gpui::point(px((p.x - mx) / s), px((p.y - my) / s)), 1.0 / s)
    }
}

impl sharex_editor::text_box::TextBoxHost for RegionCapture {
    fn text_box(&self) -> Option<&sharex_editor::text_box::TextBox> {
        self.text_box.as_ref()
    }

    fn text_box_mut(&mut self) -> &mut Option<sharex_editor::text_box::TextBox> {
        &mut self.text_box
    }

    fn text_committed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }
}

impl RegionCapture {
    /// Opens the emoji picker over this window (`ShowEmojiPickerDialog`): the chosen emoji replaces `replace`, or goes
    /// to the middle of this window's monitor.
    fn open_emoji_picker(&mut self, replace: Option<annotation_canvas::Uuid>, window: &mut Window, cx: &mut Context<Self>) {
        use sharex_editor::emoji_picker::{EmojiPicker, EmojiPickerEvent};
        if self.emoji_picker.is_some() {
            return;
        }
        let Some(monitor) = self.slot(window).map(|s| s.monitor) else { return };
        let picker = cx.new(|cx| EmojiPicker::new(window, cx));
        let sub = cx.subscribe_in(&picker, window, move |this: &mut Self, _, e: &EmojiPickerEvent, window, cx| {
            this.emoji_picker = None;
            if let EmojiPickerEvent::Selected { unicode, name } = e {
                let changes = match replace {
                    Some(id) => this.editor.replace_emoji(id, unicode, name),
                    None => {
                        let m = this.monitor_rect(monitor);
                        let center = sharex_annotate::Point::new(m.x as f32 + m.width as f32 / 2.0, m.y as f32 + m.height as f32 / 2.0);
                        this.editor.insert_emoji(unicode, name, center)
                    }
                };
                this.apply(changes, window, cx);
                // Inserting switches the editor to the Select tool; leave the region tool for it.
                if replace.is_none() {
                    this.activate_annotation_tool(window, cx);
                }
            }
            window.focus(&this.focus, cx);
            cx.notify();
        });
        self.emoji_picker = Some((picker, sub, window.window_handle().window_id()));
        cx.notify();
    }

    /// Inserts a picked image centered on the monitor under the pointer, with no placement dialog
    /// (`InsertExternalImageAsync` in workspace host mode, `GetCursorScreenCenter`).
    fn insert_image_at_cursor_monitor(&mut self, image: RgbaImage, path: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let monitor = sharex_capture::cursor_position()
            .and_then(|p| self.monitor_at(p))
            .or_else(|| self.slot(window).map(|s| s.monitor))
            .unwrap_or(0);
        let Some(m) = self.monitors.get(monitor).map(|_| self.monitor_rect(monitor)) else { return };
        let top_left = sharex_annotate::Point::new(
            m.x as f32 + (m.width as f32 - image.width() as f32) / 2.0,
            m.y as f32 + (m.height as f32 - image.height() as f32) / 2.0,
        );
        let changes = self.editor.insert_image(image, top_left, EditorTool::Image, path);
        self.apply(changes, window, cx);
        // The editor switched to the Select tool; leave the region tool for it.
        self.activate_annotation_tool(window, cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// The emoji picker over the window it was opened in.
    fn emoji_picker_in(&self, window: &Window, p: &sharex_theme::Palette, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (picker, _, id) = self.emoji_picker.as_ref()?;
        if *id != window.window_handle().window_id() {
            return None;
        }
        let view = cx.entity();
        Some(
            sharex_ui::dialog::modal(picker.clone(), p, move |window, cx| {
                view.update(cx, |this, cx| {
                    this.emoji_picker = None;
                    window.focus(&this.focus, cx);
                    cx.notify();
                })
            })
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod hover_target_tests {
    use super::hover_targets;
    use sharex_capture::{PixelRect, WindowInfo, WindowKind};

    fn info(title: &str, control: bool) -> WindowInfo {
        let kind = if control { WindowKind::Control } else { WindowKind::Window };
        WindowInfo { title: title.into(), app_name: String::new(), pid: 1, bounds: PixelRect { x: 0, y: 0, width: 100, height: 100 }, handle: 1, kind }
    }

    fn titles(list: &[WindowInfo]) -> Vec<&str> {
        list.iter().map(|w| w.title.as_str()).collect()
    }

    #[test]
    fn controls_are_hover_targets_only_when_detected() {
        // Topmost first, as the capture lists them: a control, the client area, the window.
        let list = vec![info("Text area", true), info("Notepad client", false), info("Notepad", false)];
        assert_eq!(titles(&hover_targets(list.clone(), true)), ["Text area", "Notepad client", "Notepad"]);
        assert_eq!(titles(&hover_targets(list, false)), ["Notepad client", "Notepad"]);
    }
}

#[cfg(test)]
mod window_info_tests {
    //! Which window names a capture and gives its handle, as C#'s `FindTopLevelWindowInfo` and `windowHandle` do
    //! (#1780): only a rectangle with `IsWindow`, never a client area or a control.
    use super::{selected_window_handle, top_level_window_info};
    use sharex_capture::{PixelRect, WindowInfo, WindowKind};

    const WINDOW: PixelRect = PixelRect { x: 100, y: 100, width: 400, height: 300 };
    const CLIENT: PixelRect = PixelRect { x: 108, y: 131, width: 384, height: 261 };
    const BUTTON: PixelRect = PixelRect { x: 400, y: 350, width: 80, height: 30 };
    const OTHER: PixelRect = PixelRect { x: 600, y: 100, width: 300, height: 300 };

    fn rect(title: &str, bounds: PixelRect, handle: u64, kind: WindowKind) -> WindowInfo {
        WindowInfo { title: title.into(), app_name: String::new(), pid: 7, bounds, handle, kind }
    }

    /// Topmost first, as Windows lists them: the dialog's OK button, its client area, the dialog, then another window.
    fn list() -> Vec<WindowInfo> {
        vec![
            rect("OK", BUTTON, 20, WindowKind::Control),
            rect("Dialog", CLIENT, 10, WindowKind::ClientArea),
            rect("Dialog", WINDOW, 10, WindowKind::Window),
            rect("Other", OTHER, 30, WindowKind::Window),
        ]
    }

    fn center(r: PixelRect) -> (i32, i32) {
        (r.x + r.width as i32 / 2, r.y + r.height as i32 / 2)
    }

    fn named(selected: Option<&WindowInfo>, pointer: (i32, i32), screen: PixelRect) -> Option<(String, WindowKind, u64)> {
        top_level_window_info(selected, &list(), pointer, screen).map(|w| (w.title, w.kind, w.handle))
    }

    fn dialog() -> Option<(String, WindowKind, u64)> {
        Some(("Dialog".into(), WindowKind::Window, 10))
    }

    #[test]
    fn a_selected_window_names_the_capture_and_gives_its_handle() {
        let window = &list()[2];
        assert_eq!(named(Some(window), center(WINDOW), WINDOW), dialog());
        assert_eq!(selected_window_handle(Some(window), WINDOW), Some(10));
    }

    #[test]
    fn a_selected_client_area_is_named_after_its_window_without_a_handle() {
        let client = &list()[1];
        assert_eq!(named(Some(client), center(CLIENT), CLIENT), dialog());
        assert_eq!(selected_window_handle(Some(client), CLIENT), None);
    }

    #[test]
    fn a_selected_control_is_named_after_its_window_without_a_handle() {
        let button = &list()[0];
        assert_eq!(named(Some(button), center(BUTTON), BUTTON), dialog());
        assert_eq!(selected_window_handle(Some(button), BUTTON), None);
    }

    #[test]
    fn a_resized_window_selection_keeps_the_name_but_loses_the_handle() {
        let window = &list()[2];
        let smaller = PixelRect { x: 120, y: 120, width: 200, height: 100 };
        assert_eq!(named(Some(window), center(smaller), smaller), dialog());
        assert_eq!(selected_window_handle(Some(window), smaller), None);
    }

    #[test]
    fn a_drawn_region_is_named_after_the_window_under_the_pointer_else_its_center() {
        // Dragged from the OK button over to the other window and released there: the pointer names it.
        let region = PixelRect { x: 450, y: 360, width: 200, height: 20 };
        assert_eq!(named(None, (640, 370), region).map(|n| n.0).as_deref(), Some("Other"));
        // The pointer is outside the region: its center, on the button, names the dialog, not the button.
        let over_button = PixelRect { x: 405, y: 355, width: 60, height: 20 };
        assert_eq!(named(None, (10, 10), over_button), dialog());
        assert_eq!(selected_window_handle(None, over_button), None);
        // Only a client area and a control under the point: nothing names it.
        let only_children = vec![rect("OK", BUTTON, 20, WindowKind::Control), rect("Dialog", CLIENT, 10, WindowKind::ClientArea)];
        assert!(top_level_window_info(None, &only_children, center(BUTTON), BUTTON).is_none());
    }
}

#[cfg(test)]
mod window_click_tests {
    //! Selecting a window with one click: what is captured is the hovered window, whole.
    use super::*;
    use gpui::{TestAppContext, WindowHandle};
    use std::cell::RefCell;
    use std::rc::Rc;

    const SCREEN: PixelRect = PixelRect { x: 0, y: 0, width: 1920, height: 1080 };
    const SHAREX: PixelRect = PixelRect { x: 200, y: 100, width: 800, height: 600 };
    const BEHIND: PixelRect = PixelRect { x: 100, y: 50, width: 1200, height: 900 };

    /// What a capture ended with: its rectangle, and the title and handle of its window.
    type Captured = Rc<RefCell<Option<Option<(PixelRect, Option<String>, Option<u64>)>>>>;

    /// Region Capture over one monitor with the ShareX window on top of another, the pointer over it as it opens.
    fn open(options: RegionOptions, cx: &mut TestAppContext) -> (WindowHandle<RegionCapture>, Captured) {
        let window = |title: &str, bounds, handle| WindowInfo { title: title.into(), app_name: "app".into(), pid: std::process::id(), bounds, handle, kind: WindowKind::Window };
        let shot = Screenshot {
            image: RgbaImage::new(SCREEN.width, SCREEN.height),
            bgra: None,
            origin: (0, 0),
            monitors: vec![MonitorInfo { id: 1, name: "screen".into(), primary: true, bounds: SCREEN, scale_factor: 1.0, logical: (0.0, 0.0, 1920.0, 1080.0) }],
            windows: vec![window("ShareX", SHAREX, 5), window("Behind", BEHIND, 6)],
            pointer: Some((600, 400)),
        };
        let captured: Captured = Rc::default();
        let record = captured.clone();
        cx.update(|cx| {
            gpui::init(cx);
            sharex_ui::Theme::init(cx, sharex_theme::ThemeKind::Dark);
            start(shot, options, EditorOptions::default(), cx, move |result, _, _| {
                *record.borrow_mut() = Some(match result {
                    RegionResult::Captured { rect, window, window_handle, .. } => Some((rect, window.map(|w| w.title), window_handle)),
                    RegionResult::Cancelled => None,
                });
            });
        });
        cx.run_until_parked();
        let overlay = cx.update(|cx| cx.windows()[0].downcast::<RegionCapture>().unwrap());
        (overlay, captured)
    }

    /// `desktop` (a pixel of the screen) as a point of the overlay's window.
    fn at(s: &RegionCapture, window: &Window, (x, y): (f64, f64)) -> Point<Pixels> {
        let scale = s.window_image_scale(window);
        gpui::point(px(x as f32 / scale), px(y as f32 / scale))
    }

    fn press(overlay: WindowHandle<RegionCapture>, p: PointD, cx: &mut TestAppContext) {
        overlay
            .update(cx, |s, window, cx| {
                let position = at(s, window, p);
                s.on_mouse_down(&MouseDownEvent { button: MouseButton::Left, position, click_count: 1, ..Default::default() }, window, cx);
            })
            .unwrap();
    }

    fn drag(overlay: WindowHandle<RegionCapture>, p: PointD, cx: &mut TestAppContext) {
        overlay
            .update(cx, |s, window, cx| {
                let position = at(s, window, p);
                s.on_mouse_move(&MouseMoveEvent { position, pressed_button: Some(MouseButton::Left), modifiers: Default::default() }, window, cx);
            })
            .unwrap();
    }

    fn release(overlay: WindowHandle<RegionCapture>, p: PointD, cx: &mut TestAppContext) {
        overlay
            .update(cx, |s, window, cx| {
                let position = at(s, window, p);
                s.on_mouse_up(&MouseUpEvent { button: MouseButton::Left, position, click_count: 1, ..Default::default() }, window, cx);
            })
            .unwrap();
        cx.run_until_parked();
    }

    fn sharex() -> Option<Option<(PixelRect, Option<String>, Option<u64>)>> {
        Some(Some((SHAREX, Some("ShareX".into()), Some(5))))
    }

    #[gpui::test]
    fn the_window_under_the_pointer_is_highlighted_as_the_overlay_opens(cx: &mut TestAppContext) {
        let (overlay, _) = open(RegionOptions::default(), cx);
        overlay.update(cx, |s, _, _| assert_eq!((s.hover, s.hover_window.as_ref().map(|w| w.handle)), (RectD::from_pixel(SHAREX), Some(5)))).unwrap();
    }

    #[gpui::test]
    fn a_click_captures_the_window(cx: &mut TestAppContext) {
        let (overlay, captured) = open(RegionOptions::default(), cx);
        press(overlay, (600.0, 400.0), cx);
        release(overlay, (600.0, 400.0), cx);
        assert_eq!(*captured.borrow(), sharex());
    }

    #[gpui::test]
    fn a_click_with_a_little_movement_captures_the_window(cx: &mut TestAppContext) {
        // Within the distance a press may move, and past it but too small for a region.
        for to in [(602.0, 402.0), (603.0, 403.0), (604.0, 400.0), (600.0, 409.0)] {
            let (overlay, captured) = open(RegionOptions::default(), cx);
            press(overlay, (600.0, 400.0), cx);
            drag(overlay, to, cx);
            release(overlay, to, cx);
            assert_eq!(*captured.borrow(), sharex(), "moved to {to:?}");
        }
    }

    /// Where the pointer isn't known until it moves (Wayland compositors other than Hyprland), or it moved between the
    /// screenshot and the overlay, the press is the first to tell where it is.
    #[gpui::test]
    fn a_click_before_the_first_movement_captures_the_window_pressed(cx: &mut TestAppContext) {
        for hover in [RectD::default(), RectD::from_pixel(BEHIND)] {
            let (overlay, captured) = open(RegionOptions::default(), cx);
            overlay
                .update(cx, |s, _, _| {
                    s.hover = hover;
                    s.hover_window = None;
                })
                .unwrap();
            press(overlay, (600.0, 400.0), cx);
            release(overlay, (600.0, 400.0), cx);
            assert_eq!(*captured.borrow(), sharex());
        }
    }

    #[gpui::test]
    fn a_drag_over_the_window_draws_a_region(cx: &mut TestAppContext) {
        let (overlay, captured) = open(RegionOptions::default(), cx);
        press(overlay, (600.0, 400.0), cx);
        drag(overlay, (699.0, 449.0), cx);
        release(overlay, (699.0, 449.0), cx);
        let captured = captured.borrow().clone().flatten().unwrap();
        assert_eq!((captured.0, captured.2), (PixelRect { x: 600, y: 400, width: 100, height: 50 }, None));
    }

    /// The Image editor's shortcuts edit the shapes drawn here too.
    #[gpui::test]
    fn the_editors_shortcuts_edit_the_shapes(cx: &mut TestAppContext) {
        let (overlay, _) = open(RegionOptions::default(), cx);
        overlay
            .update(cx, |s, window, cx| {
                s.keyboard_enabled = true;
                s.editor.set_tool(EditorTool::Rectangle);
                s.activate_annotation_tool(window, cx);
                s.editor.press(sharex_annotate::Point::new(50.0, 50.0), Default::default());
                s.editor.drag(sharex_annotate::Point::new(150.0, 120.0), Default::default());
                s.editor.release(sharex_annotate::Point::new(150.0, 120.0), Default::default());
                let mut key = |s: &mut RegionCapture, keys: &'static str| {
                    let keystroke = gpui::Keystroke::parse(keys).unwrap();
                    s.on_key_down(&KeyDownEvent { keystroke, is_held: false, prefer_character_input: false }, window, cx);
                    (s.editor.document.annotations.len(), s.editor.selected().map(|a| a.start.x))
                };
                assert_eq!(key(s, "right"), (1, Some(51.0)));
                assert_eq!(key(s, "shift-left"), (1, Some(41.0)));
                assert_eq!(key(s, "ctrl-d"), (2, Some(61.0)));
                assert_eq!(key(s, "ctrl-z").0, 1);
                assert_eq!(key(s, "ctrl-shift-z").0, 2);
                assert_eq!(key(s, "shift-delete").0, 0);
            })
            .unwrap();
    }

    // The pointer moves asked for by the arrow keys, instead of moving the pointer of whoever runs the tests.
    thread_local! {
        pub(super) static POINTER_MOVES: std::cell::RefCell<Vec<(i32, i32)>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// ShareX/ShareX#9497: the arrow keys place the pointer with the annotation tools too, not only the region tool.
    #[gpui::test]
    fn the_arrow_keys_move_the_pointer_with_every_tool(cx: &mut TestAppContext) {
        let (overlay, _) = open(RegionOptions::default(), cx);
        overlay
            .update(cx, |s, window, cx| {
                s.keyboard_enabled = true;
                let key = |s: &mut RegionCapture, keys: &'static str, window: &mut Window, cx: &mut Context<RegionCapture>| {
                    let keystroke = gpui::Keystroke::parse(keys).unwrap();
                    s.on_key_down(&KeyDownEvent { keystroke, is_held: false, prefer_character_input: false }, window, cx);
                    POINTER_MOVES.take()
                };
                assert_eq!(key(s, "shift-up", window, cx), [(0, -10)]);
                s.editor.set_tool(EditorTool::Rectangle);
                s.activate_annotation_tool(window, cx);
                assert_eq!(key(s, "left", window, cx), [(-1, 0)]);
                s.editor.press(sharex_annotate::Point::new(50.0, 50.0), Default::default());
                s.editor.drag(sharex_annotate::Point::new(150.0, 120.0), Default::default());
                assert_eq!(key(s, "shift-right", window, cx), [(10, 0)]);
                s.editor.release(sharex_annotate::Point::new(150.0, 120.0), Default::default());
                // The drawn shape is selected and moves instead.
                assert_eq!(key(s, "down", window, cx), []);
                assert_eq!(s.editor.selected().map(|a| a.start.y), Some(51.0));
            })
            .unwrap();
    }

    #[gpui::test]
    fn without_window_detection_a_click_captures_nothing(cx: &mut TestAppContext) {
        let (overlay, captured) = open(RegionOptions { detect_windows: false, ..Default::default() }, cx);
        press(overlay, (600.0, 400.0), cx);
        release(overlay, (600.0, 400.0), cx);
        assert_eq!(*captured.borrow(), None);
        overlay.update(cx, |s, _, _| assert!(!s.has_valid_selection() && !s.hover.is_valid())).unwrap();
    }
}
