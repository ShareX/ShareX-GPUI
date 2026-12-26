//! GPUI's platform on Linux, with the windows ShareX centres placed before they are mapped on X11.
//!
//! GPUI's X11 backend maps a window inside `Window::new` without saying where it should go (no `PPosition` in its size
//! hints), so the window manager puts it where it likes: the icon pack prompt opened at the top left under openbox, not
//! over the main window (#1223). Avalonia's X11 backend asks for the place it works out (`WindowStartupLocation`)
//! before the map. [`PlacingPlatform`] wraps GPUI's platform and passes every call through; a window it opens that
//! [`crate::window_place`] centred (`super::note_startup`) is given that place, and the owner it is centred on, while
//! it is still unmapped (`super::x11::place_before_map`). Wayland passes straight through: the compositor places
//! windows there.
//!
//! On X11 it also gives every window ShareX's icon before it is mapped (`super::x11::set_icon_before_map`), and keeps
//! the window manager hints of a window that can't be resized and of one that draws its own frame
//! as Avalonia keeps them ([`X11Window`]).
//!
//! It also wraps GPUI's text system ([`LeftToRightTextSystem`]): cosmic-text takes a paragraph's direction from its
//! first strong character, so an Arabic caption's trailing "..." went to the left; every paragraph is laid out left to
//! right instead, as on Windows and in C# (`sys::bidi_layout`, #1294).

use futures_channel::oneshot;
use gpui::{
    Action, ActivationPolicy, ActivityGuard, AnyWindowHandle, AppLifecyclePhase, ClipboardItem,
    ClipboardReadError, CursorStyle, ForegroundExecutor, GraphicalEnvironment, Keymap, Menu, MenuItem, OwnedMenu,
    PathPromptOptions, Platform, PlatformDisplay, PlatformGestures, PlatformInfo, PlatformKeyboardLayout,
    PlatformKeyboardMapper, PlatformTextSystem, PlatformWindow, PowerMode, SystemNotification,
    SystemNotificationResponse, Task, ThermalState, WindowAppearance, WindowButtonLayout, WindowParams,
    WindowingRequest,
};
use smallvec::SmallVec;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

pub fn application() -> gpui::Application {
    let inner = gpui::platform::current_platform(false);
    let text_system = Arc::new(LeftToRightTextSystem { inner: inner.text_system() });
    gpui::Application::with_platform(Rc::new(PlacingPlatform { inner, text_system }))
}

struct PlacingPlatform {
    inner: Rc<dyn Platform>,
    text_system: Arc<LeftToRightTextSystem>,
}

impl Platform for PlacingPlatform {
    fn open_window(&self, handle: AnyWindowHandle, options: WindowParams) -> anyhow::Result<Box<dyn PlatformWindow>> {
        let bounds = options.window_bounds.get_bounds();
        let windowed = matches!(options.window_bounds, gpui::WindowBounds::Windowed(_));
        let (resizable, minimizable) = (options.is_resizable, options.is_minimizable);
        // A pop-up (a menu, a tooltip) has no frame and no taskbar entry to show an icon in.
        let iconed = !matches!(options.kind, gpui::WindowKind::PopUp);
        let window = self.inner.open_window(handle, options)?;
        if iconed {
            super::x11::set_icon_before_map(window.as_ref());
        }
        // A fixed size first, so placing the window keeps it in the size hints.
        let fixed = if resizable { None } else { super::x11::fixed_size_open(window.as_ref(), minimizable) };
        // A window that can be resized may ask for client decorations next (GPUI asks after this returns, before the
        // map): it then draws its own frame (`crate::own_frame`).
        let framed_by_self = if resizable { super::x11::own_frame_open(window.as_ref()) } else { None };
        // GPUI maps the window after this returns (`Window::new` calls `map_window`).
        super::x11::place_before_map(window.as_ref(), bounds);
        super::x11::hide_before_map(window.as_ref(), bounds);
        if let Some(id) = fixed.or(framed_by_self) {
            return Ok(Box::new(LinuxWindow {
                inner: window,
                backend: WindowBackend::X11 { id, fixed: fixed.is_some(), own_frame: framed_by_self.is_some() },
            }));
        }
        // On Wayland, GPUI leaves `is_resizable: false` toplevels without equal min/max limits, so tiling compositors
        // (Hyprland/Omarchy) tile fixed-size dialogs instead of floating them. Mirror X11's fixed-size hints by setting
        // equal `xdg_toplevel` min and max limits before mapping and updating them on every programmatic resize. Also
        // track the requested size for all windowed Wayland toplevels so server-side decorated compositors (Hyprland)
        // that tile a window can be detected without shrinking its surface buffer inside a larger tile.
        if windowed && let Some(target) = wayland_target(window.as_ref()) {
            let fixed = !resizable && wayland_set_fixed_size(target, bounds.size);
            let window_id = handle.window_id();
            WAYLAND_REQUESTED_SIZES.with(|s| s.borrow_mut().insert(window_id, bounds.size));
            return Ok(Box::new(LinuxWindow {
                inner: window,
                backend: WindowBackend::Wayland { window_id, fixed: fixed.then_some(target) },
            }));
        }
        Ok(window)
    }

    fn set_cursor_style(&self, style: CursorStyle) {
        self.inner.set_cursor_style(style)
    }

    // Everything else passes through.

    fn platform_info(&self) -> PlatformInfo {
        self.inner.platform_info()
    }
    fn foreground_executor(&self) -> ForegroundExecutor {
        self.inner.foreground_executor()
    }
    fn text_system(&self) -> Arc<dyn PlatformTextSystem> {
        self.text_system.clone()
    }
    fn run(&self, on_finish_launching: Box<dyn 'static + FnOnce()>) {
        self.inner.run(on_finish_launching)
    }
    fn quit(&self) {
        self.inner.quit()
    }
    fn set_initial_windowing(&self, request: WindowingRequest) {
        self.inner.set_initial_windowing(request)
    }
    fn request_windowing(&self, request: WindowingRequest) -> Task<anyhow::Result<()>> {
        self.inner.request_windowing(request)
    }
    fn restart(&self, binary_path: Option<PathBuf>, arguments: Vec<OsString>) {
        self.inner.restart(binary_path, arguments)
    }
    fn activate(&self, ignoring_other_apps: bool) {
        self.inner.activate(ignoring_other_apps)
    }
    fn set_activation_policy(&self, policy: ActivationPolicy) {
        self.inner.set_activation_policy(policy)
    }
    fn hide(&self) {
        self.inner.hide()
    }
    fn hide_other_apps(&self) {
        self.inner.hide_other_apps()
    }
    fn unhide_other_apps(&self) {
        self.inner.unhide_other_apps()
    }
    fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>> {
        self.inner.displays()
    }
    fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        self.inner.primary_display()
    }
    fn on_displays_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_displays_changed(callback)
    }
    fn active_window(&self) -> Option<AnyWindowHandle> {
        self.inner.active_window()
    }
    fn window_stack(&self) -> Option<Vec<AnyWindowHandle>> {
        self.inner.window_stack()
    }
    fn window_appearance(&self) -> WindowAppearance {
        self.inner.window_appearance()
    }
    fn set_window_appearance(&self, appearance: Option<WindowAppearance>) {
        self.inner.set_window_appearance(appearance)
    }
    fn button_layout(&self) -> Option<WindowButtonLayout> {
        self.inner.button_layout()
    }
    fn open_url(&self, url: &str) {
        self.inner.open_url(url)
    }
    fn on_open_urls(&self, callback: Box<dyn FnMut(Vec<String>)>) {
        self.inner.on_open_urls(callback)
    }
    fn register_url_scheme(&self, url: &str) -> Task<anyhow::Result<()>> {
        self.inner.register_url_scheme(url)
    }
    fn prompt_for_paths(&self, options: PathPromptOptions) -> oneshot::Receiver<anyhow::Result<Option<Vec<PathBuf>>>> {
        self.inner.prompt_for_paths(options)
    }
    fn prompt_for_new_path(&self, directory: &Path, suggested_name: Option<&str>) -> oneshot::Receiver<anyhow::Result<Option<PathBuf>>> {
        self.inner.prompt_for_new_path(directory, suggested_name)
    }
    fn can_select_mixed_files_and_dirs(&self) -> bool {
        self.inner.can_select_mixed_files_and_dirs()
    }
    fn reveal_path(&self, path: &Path) {
        self.inner.reveal_path(path)
    }
    fn open_with_system(&self, path: &Path) {
        self.inner.open_with_system(path)
    }
    fn on_quit(&self, callback: Box<dyn FnMut() -> bool>) {
        self.inner.on_quit(callback)
    }
    fn on_reopen(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_reopen(callback)
    }
    fn on_system_sleep(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_system_sleep(callback)
    }
    fn on_system_wake(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_system_wake(callback)
    }
    fn on_app_lifecycle(&self, callback: Box<dyn FnMut(AppLifecyclePhase)>) {
        self.inner.on_app_lifecycle(callback)
    }
    fn on_memory_warning(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_memory_warning(callback)
    }
    fn gestures(&self) -> Option<Rc<dyn PlatformGestures>> {
        self.inner.gestures()
    }
    fn set_menus(&self, menus: Vec<Menu>, keymap: &Keymap) {
        self.inner.set_menus(menus, keymap)
    }
    fn get_menus(&self) -> Option<Vec<OwnedMenu>> {
        self.inner.get_menus()
    }
    fn set_dock_menu(&self, menu: Vec<MenuItem>, keymap: &Keymap) {
        self.inner.set_dock_menu(menu, keymap)
    }
    fn perform_dock_menu_action(&self, action: usize) {
        self.inner.perform_dock_menu_action(action)
    }
    fn add_recent_document(&self, path: &Path) {
        self.inner.add_recent_document(path)
    }
    fn update_jump_list(&self, menus: Vec<MenuItem>, entries: Vec<SmallVec<[PathBuf; 2]>>) -> Task<Vec<SmallVec<[PathBuf; 2]>>> {
        self.inner.update_jump_list(menus, entries)
    }
    // The three below have defaults in the trait, so leaving one out would still build and hide GPUI's own answer.
    fn debug_state(&self) -> serde_json::Value {
        self.inner.debug_state()
    }
    fn text_scale_factor(&self) -> f32 {
        self.inner.text_scale_factor()
    }
    fn on_text_scale_factor_change(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_text_scale_factor_change(callback)
    }
    fn on_app_menu_action(&self, callback: Box<dyn FnMut(&dyn Action)>) {
        self.inner.on_app_menu_action(callback)
    }
    fn on_will_open_app_menu(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_will_open_app_menu(callback)
    }
    fn on_validate_app_menu_command(&self, callback: Box<dyn FnMut(&dyn Action) -> bool>) {
        self.inner.on_validate_app_menu_command(callback)
    }
    fn thermal_state(&self) -> ThermalState {
        self.inner.thermal_state()
    }
    fn on_thermal_state_change(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_thermal_state_change(callback)
    }
    fn prevent_idle_sleep(&self, reason: &str) -> Task<anyhow::Result<ActivityGuard>> {
        self.inner.prevent_idle_sleep(reason)
    }
    fn power_mode(&self) -> PowerMode {
        self.inner.power_mode()
    }
    fn on_power_mode_change(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_power_mode_change(callback)
    }
    fn set_app_identity(&self, identifier: &str, name: &str) {
        self.inner.set_app_identity(identifier, name)
    }
    fn show_system_notification(&self, notification: SystemNotification) {
        self.inner.show_system_notification(notification)
    }
    fn dismiss_system_notification(&self, tag: &str) -> Task<()> {
        self.inner.dismiss_system_notification(tag)
    }
    fn on_system_notification_response(&self, callback: Box<dyn FnMut(SystemNotificationResponse)>) {
        self.inner.on_system_notification_response(callback)
    }
    fn compositor_name(&self) -> &'static str {
        self.inner.compositor_name()
    }
    fn graphical_environment(&self) -> Option<GraphicalEnvironment> {
        self.inner.graphical_environment()
    }
    fn app_path(&self) -> anyhow::Result<PathBuf> {
        self.inner.app_path()
    }
    fn path_for_auxiliary_executable(&self, name: &str) -> anyhow::Result<PathBuf> {
        self.inner.path_for_auxiliary_executable(name)
    }
    fn hide_cursor_until_mouse_moves(&self) {
        self.inner.hide_cursor_until_mouse_moves()
    }
    fn is_cursor_visible(&self) -> bool {
        self.inner.is_cursor_visible()
    }
    fn should_auto_hide_scrollbars(&self) -> bool {
        self.inner.should_auto_hide_scrollbars()
    }
    fn read_from_clipboard(&self) -> Option<ClipboardItem> {
        self.inner.read_from_clipboard()
    }
    fn write_to_clipboard(&self, item: ClipboardItem) {
        self.inner.write_to_clipboard(item)
    }
    fn read_from_primary(&self) -> Option<ClipboardItem> {
        self.inner.read_from_primary()
    }
    fn write_to_primary(&self, item: ClipboardItem) {
        self.inner.write_to_primary(item)
    }
    fn read_from_clipboard_async(&self) -> Task<Result<Option<ClipboardItem>, ClipboardReadError>> {
        self.inner.read_from_clipboard_async()
    }
    fn write_credentials(&self, url: &str, username: &str, password: &[u8]) -> Task<anyhow::Result<()>> {
        self.inner.write_credentials(url, username, password)
    }
    fn read_credentials(&self, url: &str) -> Task<anyhow::Result<Option<(String, Vec<u8>)>>> {
        self.inner.read_credentials(url)
    }
    fn delete_credentials(&self, url: &str) -> Task<anyhow::Result<()>> {
        self.inner.delete_credentials(url)
    }
    fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout> {
        self.inner.keyboard_layout()
    }
    fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper> {
        self.inner.keyboard_mapper()
    }
    fn on_keyboard_layout_change(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_keyboard_layout_change(callback)
    }
}

/// GPUI's cosmic-text text system, with every paragraph of right-to-left text laid out left to right: a left-to-right
/// mark goes before each one, and its glyph comes out again (`super::bidi_layout`, #1294). Every other method passes
/// through.
struct LeftToRightTextSystem {
    inner: Arc<dyn PlatformTextSystem>,
}

impl PlatformTextSystem for LeftToRightTextSystem {
    fn layout_line(&self, text: &str, font_size: gpui::Pixels, runs: &[gpui::FontRun]) -> gpui::LineLayout {
        let Some((marked, marks)) = super::bidi_layout::with_left_to_right_paragraphs(text) else {
            return self.inner.layout_line(text, font_size, runs);
        };
        let layout = self.inner.layout_line(&marked, font_size, &super::bidi_layout::runs_with_marks(runs, &marks));
        super::bidi_layout::without_marks(text, &marks, layout)
    }

    fn add_fonts(&self, fonts: Vec<std::borrow::Cow<'static, [u8]>>) -> anyhow::Result<()> {
        self.inner.add_fonts(fonts)
    }
    fn set_missing_glyph_sink(&self, sink: Option<Arc<dyn gpui::MissingGlyphSink>>) {
        self.inner.set_missing_glyph_sink(sink)
    }
    fn all_font_names(&self) -> Vec<String> {
        self.inner.all_font_names()
    }
    fn font_id(&self, descriptor: &gpui::Font) -> anyhow::Result<gpui::FontId> {
        self.inner.font_id(descriptor)
    }
    fn prewarm_fonts(&self, font_ids: &[gpui::FontId]) {
        self.inner.prewarm_fonts(font_ids)
    }
    fn font_metrics(&self, font_id: gpui::FontId) -> gpui::FontMetrics {
        self.inner.font_metrics(font_id)
    }
    fn typographic_bounds(&self, font_id: gpui::FontId, glyph_id: gpui::GlyphId) -> anyhow::Result<gpui::Bounds<f32>> {
        self.inner.typographic_bounds(font_id, glyph_id)
    }
    fn advance(&self, font_id: gpui::FontId, glyph_id: gpui::GlyphId) -> anyhow::Result<gpui::Size<f32>> {
        self.inner.advance(font_id, glyph_id)
    }
    fn glyph_for_char(&self, font_id: gpui::FontId, ch: char) -> Option<gpui::GlyphId> {
        self.inner.glyph_for_char(font_id, ch)
    }
    fn glyph_raster_bounds(&self, params: &gpui::RenderGlyphParams) -> anyhow::Result<gpui::Bounds<gpui::DevicePixels>> {
        self.inner.glyph_raster_bounds(params)
    }
    fn rasterize_glyph(
        &self,
        params: &gpui::RenderGlyphParams,
        raster_bounds: gpui::Bounds<gpui::DevicePixels>,
    ) -> anyhow::Result<(gpui::Size<gpui::DevicePixels>, Vec<u8>)> {
        self.inner.rasterize_glyph(params, raster_bounds)
    }
    fn recommended_rendering_mode(&self, font_id: gpui::FontId, font_size: gpui::Pixels) -> gpui::TextRenderingMode {
        self.inner.recommended_rendering_mode(font_id, font_size)
    }
    fn glyph_dilation_for_color(&self, color: gpui::Hsla) -> u8 {
        self.inner.glyph_dilation_for_color(color)
    }
}

thread_local! {
    /// The last logical size ShareX requested for each open windowed Wayland window (on open or via `resize`).
    /// Used to detect when a server-side decorated tiling compositor (such as Hyprland/Omarchy) has overridden the
    /// window's size, since `Window::window_decorations()` reports `Decorations::Server` without tiling flags there.
    static WAYLAND_REQUESTED_SIZES: std::cell::RefCell<std::collections::HashMap<gpui::WindowId, gpui::Size<gpui::Pixels>>> =
        Default::default();
}

/// Whether `window` is a server-side decorated Wayland window whose current viewport size diverges from the size
/// ShareX requested (for example, tiled by Hyprland/Omarchy).
pub(crate) fn is_wayland_compositor_sized(window: &gpui::Window) -> bool {
    if !matches!(window.window_decorations(), gpui::Decorations::Server) {
        return false;
    }
    let id = window.window_handle().window_id();
    let Some(requested) = WAYLAND_REQUESTED_SIZES.with(|s| s.borrow().get(&id).copied()) else {
        return false;
    };
    size_diverged(window.viewport_size(), requested)
}

/// Whether `viewport` differs from `requested` by more than fractional-scale rounding tolerance (2 logical pixels).
fn size_diverged(viewport: gpui::Size<gpui::Pixels>, requested: gpui::Size<gpui::Pixels>) -> bool {
    (f32::from(viewport.width) - f32::from(requested.width)).abs() > 2.0
        || (f32::from(viewport.height) - f32::from(requested.height)).abs() > 2.0
}

fn wayland_target(window: &dyn PlatformWindow) -> Option<gpui_platform_linux::external_drop::DropWindow> {
    let raw_window_handle::RawWindowHandle::Wayland(handle) = window.window_handle().ok()?.as_raw() else {
        return None;
    };
    Some(gpui_platform_linux::external_drop::DropWindow::Wayland(handle.surface.as_ptr() as usize))
}

/// Sets both the minimum and maximum size of a Wayland toplevel to `size` (logical pixels). Minimum goes first so
/// shrinking lowers the floor before maximum follows, and growing raises the floor (clamping maximum up) before
/// maximum takes the new size. Non-toplevels (layer-shell surfaces, popups) return `false`.
fn wayland_set_fixed_size(target: gpui_platform_linux::external_drop::DropWindow, size: gpui::Size<gpui::Pixels>) -> bool {
    gpui_platform_linux::window_size::set_min_size(target, Some(size))
        && gpui_platform_linux::window_size::set_max_size(target, Some(size))
}

enum WindowBackend {
    X11 { id: u32, fixed: bool, own_frame: bool },
    Wayland { window_id: gpui::WindowId, fixed: Option<gpui_platform_linux::external_drop::DropWindow> },
}

/// A Linux window whose window manager hints ShareX keeps as Avalonia keeps them: GPUI resizes a window with no word
/// to fixed-size limits (and on X11 writes its own `_MOTIF_WM_HINTS`), so the calls that do are caught here; the rest
/// passes through.
/// - `X11` with `fixed`: opened with `is_resizable: false`. Its size hints are fixed at its size
///   (`super::x11::fixed_size_open`) before every resize, and its `_MOTIF_WM_HINTS` are those of a window that can't be
///   resized, as Avalonia keeps them for a window with `CanResize="False"` (#1258).
/// - `X11` with `own_frame`: can be resized, so it draws its own frame when it asks for client decorations
///   (`crate::own_frame`). Its `_MOTIF_WM_HINTS` then ask for no frame even where GPUI falls back to the window
///   manager's (no compositor, or a window manager without `_GTK_FRAME_EXTENTS`), as Avalonia asks for none for a
///   window with `WindowDecorations="BorderOnly"` (#1461).
/// - `Wayland`: tracks the requested size in [`WAYLAND_REQUESTED_SIZES`] so tiled server-side decorated windows can be
///   detected; when `fixed` is `Some`, also keeps `xdg_toplevel` minimum and maximum sizes equal to its size before
///   every resize so tiling compositors float fixed-size dialogs at their content size.
struct LinuxWindow {
    inner: Box<dyn PlatformWindow>,
    backend: WindowBackend,
}

impl Drop for LinuxWindow {
    fn drop(&mut self) {
        match self.backend {
            WindowBackend::X11 { id, .. } => super::x11::window_closed(id),
            WindowBackend::Wayland { window_id, .. } => {
                WAYLAND_REQUESTED_SIZES.with(|s| s.borrow_mut().remove(&window_id));
            }
        }
    }
}

impl raw_window_handle::HasWindowHandle for LinuxWindow {
    fn window_handle(&self) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        self.inner.window_handle()
    }
}

impl raw_window_handle::HasDisplayHandle for LinuxWindow {
    fn display_handle(&self) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        self.inner.display_handle()
    }
}

impl PlatformWindow for LinuxWindow {
    fn resize(&mut self, size: gpui::Size<gpui::Pixels>) {
        match self.backend {
            WindowBackend::X11 { id, fixed: true, .. } => {
                // The device pixels GPUI's X11 backend asks for.
                let device = size.to_device_pixels(self.inner.scale_factor());
                super::x11::fixed_size_resize(id, (device.width.0, device.height.0));
            }
            WindowBackend::Wayland { window_id, fixed } => {
                WAYLAND_REQUESTED_SIZES.with(|s| s.borrow_mut().insert(window_id, size));
                if let Some(target) = fixed {
                    wayland_set_fixed_size(target, size);
                }
            }
            WindowBackend::X11 { fixed: false, .. } => {}
        }
        self.inner.resize(size)
    }
    fn request_decorations(&self, decorations: gpui::WindowDecorations) {
        self.inner.request_decorations(decorations);
        if let WindowBackend::X11 { id, fixed, own_frame } = self.backend {
            if fixed {
                // GPUI may fall back to the window manager's frame (no compositor): what it chose.
                let framed = matches!(self.inner.window_decorations(), gpui::Decorations::Server);
                super::x11::fixed_size_decorations(id, framed);
            } else if own_frame && matches!(decorations, gpui::WindowDecorations::Client) {
                super::x11::own_frame_decorations(id);
            }
        }
    }
    fn map_window(&mut self) -> anyhow::Result<()> {
        if matches!(self.backend, WindowBackend::X11 { .. }) {
            // The hints are on ShareX's connection, the map on GPUI's.
            super::x11::before_map();
        }
        self.inner.map_window()
    }

    // Everything else passes through, the methods the trait gives a default for too, so GPUI's own answer isn't hidden.

    fn bounds(&self) -> gpui::Bounds<gpui::Pixels> {
        self.inner.bounds()
    }
    fn is_maximized(&self) -> bool {
        self.inner.is_maximized()
    }
    fn window_bounds(&self) -> gpui::WindowBounds {
        self.inner.window_bounds()
    }
    fn content_size(&self) -> gpui::Size<gpui::Pixels> {
        self.inner.content_size()
    }
    fn visual_viewport_bounds(&self) -> gpui::Bounds<gpui::Pixels> {
        self.inner.visual_viewport_bounds()
    }
    fn on_visual_viewport_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_visual_viewport_changed(callback)
    }
    fn prepare_frame(&self) -> bool {
        self.inner.prepare_frame()
    }
    fn scale_factor(&self) -> f32 {
        self.inner.scale_factor()
    }
    fn appearance(&self) -> WindowAppearance {
        self.inner.appearance()
    }
    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        self.inner.display()
    }
    fn mouse_position(&self) -> gpui::Point<gpui::Pixels> {
        self.inner.mouse_position()
    }
    fn modifiers(&self) -> gpui::Modifiers {
        self.inner.modifiers()
    }
    fn capslock(&self) -> gpui::Capslock {
        self.inner.capslock()
    }
    fn set_input_handler(&mut self, input_handler: gpui::PlatformInputHandler) {
        self.inner.set_input_handler(input_handler)
    }
    fn take_input_handler(&mut self) -> Option<gpui::PlatformInputHandler> {
        self.inner.take_input_handler()
    }
    fn set_text_input_configuration(&mut self, configuration: gpui::TextInputConfiguration) {
        self.inner.set_text_input_configuration(configuration)
    }
    fn prompt(&self, level: gpui::PromptLevel, msg: &str, detail: Option<&str>, answers: &[gpui::PromptButton]) -> Option<oneshot::Receiver<usize>> {
        self.inner.prompt(level, msg, detail, answers)
    }
    fn activate(&self) {
        self.inner.activate()
    }
    fn request_attention(&self) {
        self.inner.request_attention()
    }
    fn is_active(&self) -> bool {
        self.inner.is_active()
    }
    fn visibility(&self) -> gpui::WindowVisibility {
        self.inner.visibility()
    }
    fn is_hovered(&self) -> bool {
        self.inner.is_hovered()
    }
    fn background_appearance(&self) -> gpui::WindowBackgroundAppearance {
        self.inner.background_appearance()
    }
    fn set_title(&mut self, title: &str) {
        self.inner.set_title(title)
    }
    fn set_background_appearance(&self, background_appearance: gpui::WindowBackgroundAppearance) {
        self.inner.set_background_appearance(background_appearance)
    }
    fn minimize(&self) {
        self.inner.minimize()
    }
    fn zoom(&self) {
        self.inner.zoom()
    }
    fn toggle_fullscreen(&self) {
        self.inner.toggle_fullscreen()
    }
    fn is_fullscreen(&self) -> bool {
        self.inner.is_fullscreen()
    }
    fn debug_state(&self) -> serde_json::Value {
        self.inner.debug_state()
    }
    fn frame_waker(&self) -> Option<Rc<dyn Fn()>> {
        self.inner.frame_waker()
    }
    fn on_request_frame(&self, callback: Box<dyn FnMut(gpui::RequestFrameOptions)>) {
        self.inner.on_request_frame(callback)
    }
    fn on_input(&self, callback: Box<dyn FnMut(gpui::PlatformInput) -> gpui::DispatchEventResult>) {
        self.inner.on_input(callback)
    }
    fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.inner.on_active_status_change(callback)
    }
    fn on_visibility_change(&self, callback: Box<dyn FnMut(gpui::WindowVisibility)>) {
        self.inner.on_visibility_change(callback)
    }
    fn on_hover_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.inner.on_hover_status_change(callback)
    }
    fn on_resize(&self, callback: Box<dyn FnMut(gpui::Size<gpui::Pixels>, f32)>) {
        self.inner.on_resize(callback)
    }
    fn on_moved(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_moved(callback)
    }
    fn on_display_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_display_changed(callback)
    }
    fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>) {
        self.inner.on_should_close(callback)
    }
    fn on_hit_test_window_control(&self, callback: Box<dyn FnMut() -> Option<gpui::WindowControlArea>>) {
        self.inner.on_hit_test_window_control(callback)
    }
    fn on_close(&self, callback: Box<dyn FnOnce()>) {
        self.inner.on_close(callback)
    }
    unsafe fn attach_native_view(&self, id: gpui::NativeViewId, view: std::ptr::NonNull<std::ffi::c_void>) -> Option<Box<dyn std::any::Any>> {
        // SAFETY: the caller's promise about `view` is passed on unchanged.
        unsafe { self.inner.attach_native_view(id, view) }
    }
    fn set_focused_native_view(&self, id: Option<gpui::NativeViewId>) {
        self.inner.set_focused_native_view(id)
    }
    fn on_hit_test_native_view(&self, callback: Box<dyn FnMut(gpui::Point<gpui::Pixels>) -> Option<gpui::NativeViewId>>) {
        self.inner.on_hit_test_native_view(callback)
    }
    fn on_native_view_focused(&self, callback: Box<dyn FnMut(gpui::NativeViewId)>) {
        self.inner.on_native_view_focused(callback)
    }
    fn on_key_down_before_native_view(&self, callback: Box<dyn FnMut(gpui::KeyDownEvent) -> bool>) {
        self.inner.on_key_down_before_native_view(callback)
    }
    fn on_appearance_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_appearance_changed(callback)
    }
    fn on_button_layout_changed(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_button_layout_changed(callback)
    }
    fn draw(&self, scene: &gpui::Scene) {
        self.inner.draw(scene)
    }
    fn schedule_frame(&self) {
        self.inner.schedule_frame()
    }
    fn sprite_atlas(&self) -> Arc<dyn gpui::PlatformAtlas> {
        self.inner.sprite_atlas()
    }
    fn is_subpixel_rendering_supported(&self) -> bool {
        self.inner.is_subpixel_rendering_supported()
    }
    fn get_title(&self) -> String {
        self.inner.get_title()
    }
    fn tabbed_windows(&self) -> Option<Vec<gpui::SystemWindowTab>> {
        self.inner.tabbed_windows()
    }
    fn tab_bar_visible(&self) -> bool {
        self.inner.tab_bar_visible()
    }
    fn set_edited(&mut self, edited: bool) {
        self.inner.set_edited(edited)
    }
    fn set_document_path(&self, path: Option<&Path>) {
        self.inner.set_document_path(path)
    }
    fn toggle_simple_fullscreen(&self) {
        self.inner.toggle_simple_fullscreen()
    }
    fn is_simple_fullscreen(&self) -> bool {
        self.inner.is_simple_fullscreen()
    }
    fn show_character_palette(&self) {
        self.inner.show_character_palette()
    }
    fn titlebar_double_click(&self, is_resizable: bool, is_minimizable: bool) {
        self.inner.titlebar_double_click(is_resizable, is_minimizable)
    }
    fn on_move_tab_to_new_window(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_move_tab_to_new_window(callback)
    }
    fn on_merge_all_windows(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_merge_all_windows(callback)
    }
    fn on_select_previous_tab(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_select_previous_tab(callback)
    }
    fn on_select_next_tab(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_select_next_tab(callback)
    }
    fn on_toggle_tab_bar(&self, callback: Box<dyn FnMut()>) {
        self.inner.on_toggle_tab_bar(callback)
    }
    fn merge_all_windows(&self) {
        self.inner.merge_all_windows()
    }
    fn move_tab_to_new_window(&self) {
        self.inner.move_tab_to_new_window()
    }
    fn toggle_window_tab_overview(&self) {
        self.inner.toggle_window_tab_overview()
    }
    fn set_tabbing_identifier(&self, identifier: Option<String>) {
        self.inner.set_tabbing_identifier(identifier)
    }
    fn native_window_state(&self) -> Option<Vec<u8>> {
        self.inner.native_window_state()
    }
    fn restore_native_window_state(&self, state: &[u8]) {
        self.inner.restore_native_window_state(state)
    }
    fn inner_window_bounds(&self) -> gpui::WindowBounds {
        self.inner.inner_window_bounds()
    }
    fn show_window_menu(&self, position: gpui::Point<gpui::Pixels>) {
        self.inner.show_window_menu(position)
    }
    fn start_window_move(&self) {
        self.inner.start_window_move()
    }
    fn can_start_external_drag(&self) -> bool {
        self.inner.can_start_external_drag()
    }
    fn start_external_drag(&self, payload: &gpui::ExternalDragPayload) -> bool {
        self.inner.start_external_drag(payload)
    }
    fn start_window_resize(&self, edge: gpui::ResizeEdge) {
        self.inner.start_window_resize(edge)
    }
    fn set_exclusive_zone(&self, zone: gpui::Pixels) {
        self.inner.set_exclusive_zone(zone)
    }
    fn set_input_region(&self, region: Option<&[gpui::Bounds<gpui::Pixels>]>) {
        self.inner.set_input_region(region)
    }
    fn window_decorations(&self) -> gpui::Decorations {
        self.inner.window_decorations()
    }
    fn set_app_id(&mut self, app_id: &str) {
        self.inner.set_app_id(app_id)
    }
    fn window_controls(&self) -> gpui::WindowControls {
        self.inner.window_controls()
    }
    fn set_client_inset(&self, inset: gpui::Pixels) {
        self.inner.set_client_inset(inset)
    }
    fn set_client_corner_radii(&self, radii: gpui::Corners<gpui::Pixels>) {
        self.inner.set_client_corner_radii(radii)
    }
    fn gpu_specs(&self) -> Option<gpui::GpuSpecs> {
        self.inner.gpu_specs()
    }
    fn update_ime_position(&self, bounds: gpui::Bounds<gpui::Pixels>) {
        self.inner.update_ime_position(bounds)
    }
    fn insets(&self) -> gpui::WindowInsets {
        self.inner.insets()
    }
    fn on_insets_changed(&self, callback: Box<dyn FnMut(gpui::WindowInsets)>) {
        self.inner.on_insets_changed(callback)
    }
    fn set_back_handler(&self, callback: Box<dyn FnMut()>) {
        self.inner.set_back_handler(callback)
    }
    fn set_back_enabled(&self, enabled: bool) {
        self.inner.set_back_enabled(enabled)
    }
    fn show_soft_keyboard(&self) {
        self.inner.show_soft_keyboard()
    }
    fn hide_soft_keyboard(&self) {
        self.inner.hide_soft_keyboard()
    }
    fn text_input_state_changed(&self, change: gpui::TextInputStateChange) {
        self.inner.text_input_state_changed(change)
    }
    fn play_system_bell(&self) {
        self.inner.play_system_bell()
    }
    fn a11y_init(&self, callbacks: gpui::A11yCallbacks) {
        self.inner.a11y_init(callbacks)
    }
    fn a11y_tree_update(&self, tree_update: gpui::accesskit::TreeUpdate) {
        self.inner.a11y_tree_update(tree_update)
    }
    fn a11y_update_window_bounds(&self) {
        self.inner.a11y_update_window_bounds()
    }
    fn popup_host(&self) -> Option<&dyn gpui::PlatformPopupHost> {
        self.inner.popup_host()
    }
    fn draw_composed(&self, scene: gpui::ComposedScene<'_>) {
        self.inner.draw_composed(scene)
    }
    fn enable_window_composition(&self) -> anyhow::Result<()> {
        self.inner.enable_window_composition()
    }
    fn create_native_surface(&self) -> anyhow::Result<std::rc::Rc<dyn gpui::PlatformSurfaceAttachment>> {
        self.inner.create_native_surface()
    }
    fn set_composition_order(&self, surfaces: &[gpui::PlatformCompositionSurface]) -> anyhow::Result<()> {
        self.inner.set_composition_order(surfaces)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The glyph indices of `text` as the wrapper lays it out in a font with Arabic, left to right.
    fn indices(text_system: &LeftToRightTextSystem, text: &str) -> Vec<usize> {
        let font_id = text_system.font_id(&gpui::font("DejaVu Sans")).or_else(|_| text_system.font_id(&gpui::font("Noto Sans"))).unwrap();
        let layout = text_system.layout_line(text, gpui::px(20.0), &[gpui::FontRun { len: text.len(), font_id }]);
        assert_eq!(layout.len, text.len());
        let mut glyphs: Vec<(f32, usize)> =
            layout.runs.iter().flat_map(|r| r.glyphs.iter()).map(|g| (f32::from(g.position.x), g.index)).collect();
        glyphs.sort_by(|a, b| a.0.total_cmp(&b.0));
        glyphs.into_iter().map(|g| g.1).collect()
    }

    /// An all-Arabic caption keeps its trailing "..." on the right, and a Latin word before Arabic stays on the left,
    /// as on Windows and in C#; Latin text lays out as GPUI lays it out.
    #[test]
    fn paragraphs_are_left_to_right() {
        let text_system = LeftToRightTextSystem { inner: gpui::platform::current_platform(true).text_system() };
        let caption = "إعدادات التطبيق...";
        let order = indices(&text_system, caption);
        let dots = caption.find("...").unwrap();
        assert_eq!(order[order.len() - 3..], [dots, dots + 1, dots + 2], "{order:?}");
        assert_eq!(order[order.len() - 4], 0, "the first letter just left of the dots: {order:?}");
        let mixed = "مرحبا ShareX";
        let order = indices(&text_system, mixed);
        assert_eq!(*order.last().unwrap(), mixed.len() - 1, "ShareX on the right after the Arabic: {order:?}");
        let latin = "Application settings...";
        assert_eq!(indices(&text_system, latin), (0..latin.len()).collect::<Vec<_>>());
    }

    #[test]
    fn wayland_size_divergence_allows_fractional_rounding_and_detects_tiling() {
        let requested = gpui::size(gpui::px(700.0), gpui::px(420.0));
        assert!(!size_diverged(requested, requested));
        assert!(!size_diverged(gpui::size(gpui::px(701.0), gpui::px(419.5)), requested));
        assert!(size_diverged(gpui::size(gpui::px(1920.0), gpui::px(1080.0)), requested));
        assert!(size_diverged(gpui::size(gpui::px(700.0), gpui::px(1080.0)), requested));
    }
}
