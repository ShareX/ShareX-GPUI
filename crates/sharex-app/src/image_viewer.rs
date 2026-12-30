//! The image viewer (`ShareX.HelpersLib/Presentation/ImageViewer`): an image full screen on the monitor under the
//! pointer, borderless and above the other windows, on the checkered background. The image is centred and shrunk to
//! fit, never grown. Ctrl+wheel zooms around the pointer, the middle button resets the zoom; the wheel, the arrow keys
//! and the two side buttons go through the images; Escape, Enter, Space, a left or right click and leaving the window
//! close it. An animated GIF or WebP file plays at full size.
//!
//! It opens with a file (and the other images of its folder), a list of files on one of them, an image from memory,
//! or a file picker shown before it (`ImageViewerWindowIntegration.ShowImage`). Files and images decode off the UI
//! thread, and the image is resampled off it to the pixels it covers.

pub(crate) mod model;

pub use model::{status_text, Playlist, Zoom};

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::main_window::thumbnails::{can_be_animated, play_animation};
use sharex_ui::to_render_image;
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, size, AnyWindowHandle, App, AppContext, Bounds, Context, Corners,
    FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseUpEvent, ParentElement,
    Pixels, Render, RenderImage, ScrollEvent, SharedString, StatefulInteractiveElement, Styled, Window, WindowBounds,
    WindowOptions,
};
use image::RgbaImage;
use model::{fit_down_only, key_action, press_action, texture_size, wheel_navigation, wheel_notches, KeyAction, PressAction};
use sharex_icons::app as i;
use sharex_l10n::{helpers as h, tr};
use sharex_ui::{hsla, Theme};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// `ImageViewerWindowIntegration.ShowImage(string filePath)`: the file and the other images of its folder. An empty
/// path asks for a file first, as [`show_picker`].
pub fn show_file(path: &Path, cx: &mut App) {
    if path.as_os_str().is_empty() {
        return show_picker(cx);
    }
    open(Start::File(path.to_path_buf()), cx);
}

/// `ImageViewerWindowIntegration.ShowImage(IReadOnlyList<string> filePaths, int selectedIndex)`: the files, starting on
/// `index`. An empty list opens nothing.
pub fn show_files(paths: Vec<PathBuf>, index: usize, cx: &mut App) {
    if !paths.is_empty() {
        open(Start::Files(paths, index), cx);
    }
}

/// `ImageViewerWindowIntegration.ShowImage(byte[] imageData, string displayName)` and `ShowImage(SKBitmap image)`: an
/// image from memory, with the name the status shows, if any. An empty image opens nothing.
pub fn show_image(image: Arc<RgbaImage>, name: Option<String>, cx: &mut App) {
    if image.width() > 0 && image.height() > 0 {
        open(Start::Image(image, name), cx);
    }
}

/// `TaskHelpers.OpenImageViewer()`: asks for an image file with the Open image file picker, then shows the chosen file
/// with the other images of its folder. C# opens the full screen viewer first with the picker over it; here the picker
/// comes first, so the viewer (topmost) never covers it, and nothing opens when no file is chosen or it doesn't load.
pub fn show_picker(cx: &mut App) {
    use sharex_ui::open_dialog::{image_all_types, prompt_for_path, OpenOptions};
    let receiver = prompt_for_path(OpenOptions::file().file_types(image_all_types()).title(tr(h::ImageViewerWindow_Open_image)), cx);
    cx.spawn(async move |cx| {
        if let Some(path) = receiver.await {
            cx.update(|cx| open_with(Start::File(path), true, cx));
        }
    })
    .detach();
}

/// What the viewer opens with.
enum Start {
    File(PathBuf),
    Files(Vec<PathBuf>, usize),
    Image(Arc<RgbaImage>, Option<String>),
}

/// The screen the viewer covers: the monitor under the pointer (`CaptureHelpers.GetActiveScreenBounds`).
struct Screen {
    bounds: Bounds<Pixels>,
    display: Option<gpui::DisplayId>,
    scale: f32,
}

fn active_screen(cx: &App) -> Screen {
    let screens = crate::actions_toolbar::screens();
    let cursor = sharex_capture::cursor_position().unwrap_or((0, 0));
    if let Some(screen) = crate::actions_toolbar::screen_at(&screens, cursor) {
        let b = screen.bounds;
        let logical = size(px(b.width as f32 / screen.scale), px(b.height as f32 / screen.scale));
        if let Some((bounds, display)) = crate::actions_toolbar::placement((b.x, b.y), logical, cx) {
            return Screen { bounds, display, scale: screen.scale };
        }
    }
    let display = cx.primary_display();
    let bounds = display.as_ref().map_or(Bounds::new(point(px(0.0), px(0.0)), size(px(1024.0), px(768.0))), |d| d.bounds());
    Screen { bounds, display: display.map(|d| d.id()), scale: 1.0 }
}

/// An image ready to show: the decoded image, and the texture it is drawn from at the size it is laid out at.
struct Decoded {
    image: Arc<RgbaImage>,
    texture: Arc<RenderImage>,
    texture_size: (u32, u32),
}

/// Decodes and resamples an image for a `area` DIPs screen at `scale`, at zoom 100%. Runs off the UI thread.
fn prepare(image: Arc<RgbaImage>, area: (f32, f32), scale: f32) -> Decoded {
    let (fw, fh) = fit_down_only(image.dimensions(), area);
    let target = texture_size(image.dimensions(), (fw * scale, fh * scale));
    let texture = resample(&image, target);
    Decoded { image, texture, texture_size: target }
}

/// The image at `target` pixels, on premultiplied colours so transparent pixels do not darken the edges.
fn resample(image: &RgbaImage, target: (u32, u32)) -> Arc<RenderImage> {
    if target == image.dimensions() {
        to_render_image(image.clone())
    } else {
        to_render_image(sharex_imaging::effects::resize_smooth(image, target.0, target.1))
    }
}

fn load_file(path: &Path, area: (f32, f32), scale: f32) -> anyhow::Result<Decoded> {
    Ok(prepare(Arc::new(sharex_imaging::load_image(path)?), area, scale))
}

/// The window's content when it opens (`LoadFile`, `LoadFiles`, `LoadEncodedImage`). Runs off the UI thread.
struct Opening {
    playlist: Playlist,
    name: Option<String>,
    decoded: Option<Decoded>,
}

fn load_start(start: Start, area: (f32, f32), scale: f32) -> Opening {
    let playlist = match start {
        Start::File(path) => Playlist::from_file(&path),
        Start::Files(paths, index) => Playlist::from_files(&paths, index, Path::is_file),
        Start::Image(image, name) => {
            return Opening { playlist: Playlist::default(), name, decoded: Some(prepare(image, area, scale)) };
        }
    };
    // A missing file, or none of the files an image file that exists: the window opens empty.
    let Some(playlist) = playlist else {
        return Opening { playlist: Playlist::default(), name: None, decoded: None };
    };
    let path = playlist.current().map(Path::to_path_buf);
    let decoded = path.as_deref().and_then(|p| match load_file(p, area, scale) {
        Ok(d) => Some(d),
        Err(e) => {
            log::warn!("image viewer: {e:#}");
            None
        }
    });
    // The status names the file it tried, whether or not it loaded (`CurrentImageFilePath`).
    let name = path.map(|p| p.to_string_lossy().into_owned());
    Opening { playlist, name, decoded }
}

fn open(start: Start, cx: &mut App) {
    open_with(start, false, cx);
}

/// Opens the viewer once `start` has loaded; with `needs_image`, only when an image loaded.
fn open_with(start: Start, needs_image: bool, cx: &mut App) {
    let screen = active_screen(cx);
    // `Show(owner)`: the window that asked gets the focus back when the viewer closes.
    let owner = cx.active_window();
    let area = (f32::from(screen.bounds.size.width), f32::from(screen.bounds.size.height));
    let scale = screen.scale;
    let loading = sharex_ui::large_stack::spawn("image-viewer-open", move || load_start(start, area, scale));
    cx.spawn(async move |cx| {
        let opening = loading.await.unwrap_or_else(|e| {
            log::error!("{e}");
            Opening { playlist: Playlist::default(), name: None, decoded: None }
        });
        if needs_image && opening.decoded.is_none() {
            return;
        }
        cx.update(|cx| open_window(opening, screen, owner, cx));
    })
    .detach();
}

fn open_window(opening: Opening, screen: Screen, owner: Option<AnyWindowHandle>, cx: &mut App) {
    let title = SharedString::from(tr(h::ImageViewerWindow_Title));
    let options = WindowOptions {
        // `WindowState="FullScreen"`, `WindowDecorations="None"`, `CanResize="False"`, at the screen's top left corner.
        window_bounds: Some(WindowBounds::Fullscreen(screen.bounds)),
        display_id: screen.display,
        titlebar: None,
        is_resizable: false,
        is_minimizable: false,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        // `Topmost="True"`.
        crate::platform::set_topmost(window, true);
        cx.new(|cx| ImageViewer::new(opening, owner, window, cx))
    });
    sharex_ui::open_detached(opened, "image viewer", cx);
}

pub struct ImageViewer {
    focus: FocusHandle,
    playlist: Playlist,
    /// `CurrentImageFilePath`: the file shown (or last tried), or the display name of an image from memory.
    name: Option<String>,
    status: String,
    image: Option<Arc<RgbaImage>>,
    /// The still image's texture and its size in pixels.
    texture: Option<(Arc<RenderImage>, (u32, u32))>,
    resampling: Option<(u32, u32)>,
    /// The frame of an animated GIF or WebP playing, which replaces the still image's texture.
    frame: Option<Arc<RenderImage>>,
    animation: Option<gpui::Task<()>>,
    /// Told when a frame is painted, so its delay starts when it shows.
    painted: Option<async_channel::Sender<()>>,
    /// Textures no longer shown, released on the next frame.
    stale: Vec<Arc<RenderImage>>,
    zoom: Zoom,
    /// Counts the images shown, so a resample or a frame for an earlier one is dropped.
    version: u64,
    /// Counts the images asked for, so only the last one asked for shows.
    request: u64,
    /// Whether an image is loading.
    loading: bool,
    /// The window's size in DIPs and its scale factor, for loading the next image.
    screen: (f32, f32, f32),
    /// `_closeOnDeactivate`: whether leaving the window closes it, which it does once an image has loaded.
    close_on_deactivate: bool,
    /// The button that pressed on the image area, which its release acts on (`InitialPressMouseButton`).
    pressed: Option<MouseButton>,
    owner: Option<AnyWindowHandle>,
    closing: bool,
    _activation: gpui::Subscription,
}

impl ImageViewer {
    fn new(opening: Opening, owner: Option<AnyWindowHandle>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = sharex_ui::focus::initial_focus(window, cx);
        // `OnDeactivated`.
        let activation = cx.observe_window_activation(window, |this: &mut Self, window, cx| {
            if !window.is_window_active() && this.close_on_deactivate {
                // Not back to the owner: the user went to another window, which keeps the focus.
                this.close_without_owner(window, cx);
            }
        });
        let mut viewer = Self {
            focus,
            playlist: opening.playlist,
            name: opening.name,
            status: String::new(),
            image: None,
            texture: None,
            resampling: None,
            frame: None,
            animation: None,
            painted: None,
            stale: Vec::new(),
            zoom: Zoom::default(),
            version: 0,
            request: 0,
            loading: false,
            screen: {
                let v = window.viewport_size();
                (f32::from(v.width), f32::from(v.height), window.scale_factor())
            },
            close_on_deactivate: false,
            pressed: None,
            owner,
            closing: false,
            _activation: activation,
        };
        if let Some(decoded) = opening.decoded {
            viewer.replace_image(decoded, cx);
            viewer.close_on_deactivate = true;
        }
        viewer
    }

    fn has_image(&self) -> bool {
        self.image.is_some()
    }

    /// `ReplaceImage` and `UpdateStatus`: shows a new image at zoom 100%, and plays it when it is an animated file.
    fn replace_image(&mut self, decoded: Decoded, cx: &mut Context<Self>) {
        self.version += 1;
        self.animation = None;
        self.painted = None;
        self.stale.extend(self.frame.take());
        if let Some((old, _)) = self.texture.replace((decoded.texture, decoded.texture_size)) {
            self.stale.push(old);
        }
        self.resampling = None;
        self.zoom = Zoom::default();
        let size = decoded.image.dimensions();
        self.image = Some(decoded.image);
        self.status = status_text(self.playlist.position(), self.name.as_deref(), Some(size));
        if let Some(path) = self.playlist.current().filter(|p| can_be_animated(p)).map(Path::to_path_buf) {
            self.play(path, cx);
        }
        cx.notify();
    }

    /// `Navigate(offset)`: moves to the image, which shows once it has loaded; one that fails to load leaves the image
    /// and status as they were.
    fn navigate(&mut self, offset: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.playlist.target(offset) else { return };
        self.playlist.index = index;
        self.request += 1;
        let viewport = window.viewport_size();
        self.screen = (f32::from(viewport.width), f32::from(viewport.height), window.scale_factor());
        self.load_current(cx);
        // The side buttons follow the index, also when the image fails to load.
        cx.notify();
    }

    /// Loads the current image off the UI thread, one at a time: while one loads, moving on only changes which image
    /// is current, and the newest is loaded once that one is done, so holding an arrow key over large images doesn't
    /// decode them all at once.
    fn load_current(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.closing {
            return;
        }
        let Some(path) = self.playlist.current().map(Path::to_path_buf) else { return };
        self.loading = true;
        let request = self.request;
        let (w, h, scale) = self.screen;
        let load = sharex_ui::large_stack::spawn_fallible("image-viewer-load", {
            let path = path.clone();
            move || load_file(&path, (w, h), scale)
        });
        cx.spawn(async move |this, cx| {
            let result = load.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                if this.request != request || this.closing {
                    if let Ok(d) = result {
                        this.stale.push(d.texture);
                    }
                    this.load_current(cx);
                    return;
                }
                match result {
                    Ok(decoded) => {
                        // `CurrentImageFilePath`.
                        this.name = Some(path.to_string_lossy().into_owned());
                        this.replace_image(decoded, cx);
                    }
                    Err(e) => log::warn!("image viewer: {e:#}"),
                }
            });
        })
        .detach();
    }

    /// `PlayAnimation`: plays an animated GIF or WebP at full size until another image shows or the window closes,
    /// keeping the zoom from frame to frame. A file with one frame sends none, and the still image stays.
    fn play(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let version = self.version;
        let (tx, rx) = async_channel::bounded(1);
        let (painted_tx, painted) = async_channel::bounded::<()>(1);
        self.painted = Some(painted_tx);
        std::thread::spawn(move || play_animation(path, u32::MAX, tx));
        self.animation = Some(cx.spawn(async move |this, cx| {
            while let Ok((frame, ms)) = rx.recv().await {
                let alive = this.update(cx, |this, cx| {
                    if this.version != version {
                        this.stale.push(frame);
                        return;
                    }
                    if let Some(old) = this.frame.replace(frame) {
                        this.stale.push(old);
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
                while painted.try_recv().is_ok() {}
                if painted.recv().await.is_err() {
                    return;
                }
                cx.background_executor().timer(std::time::Duration::from_millis(ms as u64)).await;
            }
        }));
    }

    /// Where the image is laid out in the window (DIPs): centred and fitted without growing, at zoom 100%.
    fn layout(&self, viewport: (f32, f32), scale: f32) -> Option<Bounds<Pixels>> {
        let image = self.image.as_ref()?;
        let (fw, fh) = fit_down_only(image.dimensions(), viewport);
        let (x, w) = model::centred(viewport.0, fw, scale);
        let (y, h) = model::centred(viewport.1, fh, scale);
        Some(Bounds::new(point(px(x), px(y)), size(px(w), px(h))))
    }

    /// Where the image is drawn: its layout moved and scaled by the zoom.
    fn drawn(&self, viewport: (f32, f32), scale: f32) -> Option<Bounds<Pixels>> {
        let b = self.layout(viewport, scale)?;
        let z = self.zoom;
        Some(Bounds::new(
            point(b.origin.x + px(z.x), b.origin.y + px(z.y)),
            size(b.size.width * z.scale, b.size.height * z.scale),
        ))
    }

    /// Resamples the still image to the pixels it covers now, off the UI thread, when its texture has another size.
    fn update_texture(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.frame.is_some() {
            return;
        }
        let Some(image) = self.image.clone() else { return };
        let viewport = window.viewport_size();
        let scale = window.scale_factor();
        let Some(drawn) = self.drawn((f32::from(viewport.width), f32::from(viewport.height)), scale) else { return };
        let target = texture_size(image.dimensions(), (f32::from(drawn.size.width) * scale, f32::from(drawn.size.height) * scale));
        // One resample at a time: zooming several notches resamples again once the running one is done.
        if self.texture.as_ref().is_some_and(|(_, s)| *s == target) || self.resampling.is_some() {
            return;
        }
        self.resampling = Some(target);
        let version = self.version;
        let task = sharex_ui::large_stack::spawn("image-viewer-resample", move || resample(&image, target));
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |this, cx| {
                let texture = match outcome {
                    Ok(texture) => texture,
                    Err(e) => {
                        log::error!("{e}");
                        if this.version == version {
                            this.resampling = None;
                        }
                        return;
                    }
                };
                if this.version != version {
                    this.stale.push(texture);
                    return;
                }
                this.resampling = None;
                if let Some((old, _)) = this.texture.replace((texture, target)) {
                    this.stale.push(old);
                }
                // The next frame resamples again if the zoom moved on meanwhile.
                cx.notify();
            });
        })
        .detach();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_window(true, window, cx);
    }

    fn close_without_owner(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_window(false, window, cx);
    }

    fn close_window(&mut self, activate_owner: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        self.closing = true;
        self.animation = None;
        self.painted = None;
        let images = self.stale.drain(..).chain(self.frame.take()).chain(self.texture.take().map(|(t, _)| t));
        sharex_editor::surface::drop_images(window, images);
        window.remove_window();
        // `Closed`: the window that opened the viewer is activated again.
        if let Some(owner) = self.owner.filter(|_| activate_owner) {
            cx.defer(move |cx| {
                let _ = owner.update(cx, |_, window, _| window.activate_window());
            });
        }
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match key_action(&e.keystroke.key) {
            Some(KeyAction::Previous) => self.navigate(-1, window, cx),
            Some(KeyAction::Next) => self.navigate(1, window, cx),
            Some(KeyAction::Close) => self.close(window, cx),
            None => return,
        }
        cx.stop_propagation();
    }

    fn on_mouse_down(&mut self, e: &MouseDownEvent, _: &mut Window, _: &mut Context<Self>) {
        self.pressed = Some(e.button);
    }

    /// `OnPreviewPointerReleased`: the left or right button closes, the middle one resets the zoom.
    fn on_mouse_up(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.pressed.take() != Some(e.button) {
            return;
        }
        match press_action(e.button) {
            Some(PressAction::Close) => self.close(window, cx),
            Some(PressAction::ResetZoom) => {
                self.zoom = Zoom::default();
                cx.notify();
            }
            None => {}
        }
    }

    /// `OnPreviewPointerWheelChanged`: with Ctrl it zooms around the pointer, without it goes through the images.
    fn on_scroll(&mut self, e: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let line_height = f32::from(window.line_height());
        let notches = wheel_notches(e.delta, crate::sys::wheel_lines_per_notch(), line_height);
        if sharex_ui::keys::ctrl_held(&e.modifiers) {
            let viewport = window.viewport_size();
            if notches != 0.0
                && let Some(layout) = self.layout((f32::from(viewport.width), f32::from(viewport.height)), window.scale_factor())
            {
                let pointer = (f32::from(e.position.x - layout.origin.x), f32::from(e.position.y - layout.origin.y));
                self.zoom = self.zoom.zoomed(notches, pointer);
                cx.notify();
            }
            return;
        }
        let step = sharex_ui::wheel::step(e.delta, e.modifiers.shift);
        if let Some(offset) = wheel_navigation(step as f32, &self.playlist) {
            self.navigate(offset, window, cx);
        }
    }

    /// The previous and next buttons: 72 x 96, 20px from the side, centred, not focusable, with a 38px chevron.
    fn nav_button(&self, left: bool, p: &sharex_theme::Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (hover, pressed) = (hsla(p.control_background_hover), hsla(p.control_background));
        let icon = sharex_ui::controls::button_icon(if left { i::CHEVRON_LEFT } else { i::CHEVRON_RIGHT }, 38.0, false, true, p);
        let offset = if left { -1 } else { 1 };
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .when(left, |d| d.left(px(20.0)))
            .when(!left, |d| d.right(px(20.0)))
            .flex()
            .items_center()
            .child(
                div()
                    .id(if left { "image-viewer-previous" } else { "image-viewer-next" })
                    .group(sharex_ui::controls::BUTTON_GROUP)
                    .role(gpui::Role::Button)
                    .w(px(72.0))
                    .h(px(96.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .scaled_border(1.0)
                    .border_color(hsla(p.border))
                    .bg(hsla(p.control_background))
                    .hover(move |s| s.bg(hover))
                    .active(move |s| s.bg(pressed))
                    .child(icon)
                    // The press and the wheel are the button's, not the image area's.
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| this.navigate(offset, window, cx))),
            )
    }
}

impl Render for ImageViewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        self.update_texture(window, cx);
        sharex_editor::surface::drop_images(window, self.stale.drain(..));
        let theme = Theme::get(cx);
        let (p, font_family, line_height) = (theme.palette.clone(), theme.font_family, theme.line_height);
        let image = self.frame.clone().or_else(|| self.texture.as_ref().map(|(t, _)| t.clone()));
        let viewport = window.viewport_size();
        let drawn = self.drawn((f32::from(viewport.width), f32::from(viewport.height)), window.scale_factor());
        let painted = self.painted.clone();
        let picture = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let (Some(image), Some(drawn)) = (image.clone(), drawn) else { return };
                let target = Bounds::new(bounds.origin + drawn.origin, drawn.size);
                // `ClipToBounds="True"`: only what is in the window shows.
                window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                    let _ = window.paint_image(target, target, Corners::default(), image, 0, false);
                });
                if let Some(painted) = &painted {
                    let _ = painted.try_send(());
                }
            },
        )
        .absolute()
        .inset_0();
        let status = self.has_image().then(|| {
            div().absolute().top(px(16.0)).left_0().right_0().flex().justify_center().child(
                // `Border.tool-panel` with `Padding="10,7"`.
                div()
                    .id("image-viewer-status")
                    .px(px(10.0))
                    .py(px(7.0))
                    .bg(hsla(p.background_panel))
                    .scaled_border(1.0)
                    .border_color(hsla(p.border))
                    .rounded(px(4.0))
                    // The `TextBlock` style: 13px `ShareX.FontFamily.Default` in `Text.Secondary`, on a line Avalonia
                    // rounds up to whole pixels; this one sets `FontWeight="Normal"`.
                    .text_font(font_family)
                    .text_size(px(13.0))
                    .line_height(px((13.0 * line_height).ceil()))
                    .text_color(hsla(p.text_secondary))
                    .font_weight(gpui::FontWeight::NORMAL)
                    .child(self.status.clone())
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                    .on_scroll(|_, _, cx| cx.stop_propagation()),
            )
        });
        let (left, right) = (self.playlist.can_go_left(), self.playlist.can_go_right());
        // A `Pane` node for the keyboard focus the window keeps.
        sharex_ui::a11y::focus_container(div().id("image-viewer"))
            .size_full()
            .relative()
            .overflow_hidden()
            .track_focus(&self.focus)
            .bg(hsla(p.background_main))
            .child(sharex_ui::fields::checkered(p.checker_base, p.checker_alt))
            .child(picture)
            .children(status)
            .when(left, |d| d.child(self.nav_button(true, &p, cx)))
            .when(right, |d| d.child(self.nav_button(false, &p, cx)))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_any_mouse_down(cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
            .on_scroll(cx.listener(Self::on_scroll))
    }
}
