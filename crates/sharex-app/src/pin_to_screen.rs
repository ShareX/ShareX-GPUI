//! Pin to screen (`ShareX.Tools/Tools/PinToScreen`): an image in a borderless window above the others, shown pixel
//! for pixel at 100%. Drag to move, wheel to scale, Ctrl+wheel for opacity, double click to shrink to a preview,
//! middle click to reset, right click to close; arrow keys move it, Ctrl+C copies it, and a toolbar shows on hover.

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use sharex_ui::tooltip::TooltipExt as _;
use gpui::{
    div, img, point, prelude::FluentBuilder, px, size, App, AppContext, Bounds, Context, CursorStyle, FocusHandle,
    FontWeight, Global, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Render, RenderImage, ScrollEvent, SharedString, StatefulInteractiveElement, Styled,
    Window, WindowBackgroundAppearance, WindowBounds, WindowControlArea, WindowDecorations, WindowHandle,
};
use image::RgbaImage;
use sharex_core::settings::task::PinToScreenOptions;
use sharex_core::settings::TaskSettings;
use sharex_core::ContentAlignment;
use sharex_icons::app as i;
use sharex_l10n::{main as m, tools as t, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_ui::{hsla, Theme};
use crate::state::AppState;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

/// `ShadowMargin`: room around the image for its shadow, in DIPs.
const SHADOW_MARGIN: f32 = 10.0;
const MIN_SCALE: i32 = 20;
const MAX_SCALE: i32 = 500;
const MIN_OPACITY: i32 = 10;
const MAX_OPACITY: i32 = 100;

/// `Math.Clamp(scale, 20, 500)`.
pub fn clamp_scale(scale: i32) -> i32 {
    scale.clamp(MIN_SCALE, MAX_SCALE)
}

/// `Math.Clamp(opacity, 10, 100)`.
pub fn clamp_opacity(opacity: i32) -> i32 {
    opacity.clamp(MIN_OPACITY, MAX_OPACITY)
}

/// `GetDisplayedImagePixelSize`: the image's size on screen in pixels, at `scale` percent, or the preview size when
/// minimized (`MinimizeSize` is in DIPs).
pub fn displayed_size(image: (u32, u32), scale: i32, minimized: Option<(i32, i32)>, scaling: f32) -> (i32, i32) {
    match minimized {
        Some((w, h)) => (((w as f32 * scaling).round() as i32).max(1), ((h as f32 * scaling).round() as i32).max(1)),
        None => {
            let s = scale as f64 / 100.0;
            (((image.0 as f64 * s).round() as i32).max(1), ((image.1 as f64 * s).round() as i32).max(1))
        }
    }
}

/// `GetBorderPixels`.
pub fn border_pixels(options: &PinToScreenOptions, scaling: f32) -> i32 {
    if options.border { ((options.border_size.clamp(1, 30) as f32 * scaling).round() as i32).max(1) } else { 0 }
}

/// `GetShadowPixels`.
pub fn shadow_pixels(options: &PinToScreenOptions, scaling: f32) -> i32 {
    if options.shadow { (SHADOW_MARGIN * scaling).round() as i32 } else { 0 }
}

/// `Helpers.GetPosition`: where a `size` box goes inside `area` (x, y, width, height) for `placement`, `offset` from
/// the edges it is aligned to.
pub fn placement_position(placement: ContentAlignment, offset: i32, area: (i32, i32, i32, i32), size: (i32, i32)) -> (i32, i32) {
    use ContentAlignment::*;
    let (ax, ay, aw, ah) = area;
    let mid_x = (aw as f32 / 2.0 - size.0 as f32 / 2.0).round() as i32;
    let mid_y = (ah as f32 / 2.0 - size.1 as f32 / 2.0).round() as i32;
    let right = aw - size.0;
    let bottom = ah - size.1;
    let (x, y) = match placement {
        TopLeft => (offset, offset),
        TopCenter => (mid_x, offset),
        TopRight => (right - offset, offset),
        MiddleLeft => (offset, mid_y),
        MiddleCenter => (mid_x, mid_y),
        MiddleRight => (right - offset, mid_y),
        BottomLeft => (offset, bottom - offset),
        BottomCenter => (mid_x, bottom - offset),
        BottomRight => (right - offset, bottom - offset),
    };
    (ax + x, ay + y)
}

/// `ResizeWindow`: where the window goes when its size changes from `old` (x, y, width, height) to `size`: its top
/// left stays, or with `KeepCenterLocation` its centre (C#'s integer halving).
pub fn resized_origin(old: (i32, i32, i32, i32), size: (i32, i32), keep_center: bool) -> (i32, i32) {
    let (x, y, w, h) = old;
    if keep_center { (x + (w - size.0) / 2, y + (h - size.1) / 2) } else { (x, y) }
}

/// The rectangle (x, y, width, height, desktop pixels) a window was last asked to take, until it has it. On Windows the
/// window is moved and sized only after the current event (`set_window_rect`), so in the meantime the window still
/// reports its old place and size: a frame drawn then, or a second key handled before the move, would read the old
/// rectangle and undo the move, or keep the centre of the wrong one (#1176). Like C#'s `Position` and
/// `_windowPixelSize`, which `ResizeWindow` reads, the place asked for is where the window is from then on.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PendingPlace {
    asked: Option<(u64, (i32, i32, i32, i32))>,
    last: u64,
}

impl PendingPlace {
    /// Remembers `rect` as asked for; [`Self::applied`] with the number returned clears it once the window has it.
    pub fn ask(&mut self, rect: (i32, i32, i32, i32)) -> u64 {
        self.last += 1;
        self.asked = Some((self.last, rect));
        self.last
    }

    /// The move asked for as number `id` has been made. A later one still waits.
    pub fn applied(&mut self, id: u64) -> bool {
        let done = self.asked.is_some_and(|(asked, _)| asked == id);
        if done {
            self.asked = None;
        }
        done
    }

    /// Whether a move is waiting: the window doesn't have the size it was asked for yet, which is no reason to ask again.
    pub fn waiting(&self) -> bool {
        self.asked.is_some()
    }

    /// Where the window is: the place asked for while it waits, otherwise what the window reports (`actual`).
    pub fn rect(&self, actual: Option<(i32, i32, i32, i32)>) -> Option<(i32, i32, i32, i32)> {
        self.asked.map(|(_, rect)| rect).or(actual)
    }
}

/// `OnKeyDown`'s arrow keys: how far the window moves, 1 pixel, 10 with Shift.
pub fn arrow_step(key: &str, shift: bool) -> Option<(i32, i32)> {
    let distance = if shift { 10 } else { 1 };
    match key {
        "left" => Some((-distance, 0)),
        "right" => Some((distance, 0)),
        "up" => Some((0, -distance)),
        "down" => Some((0, distance)),
        _ => None,
    }
}

/// `UpdateToolbarVisibility`: the toolbar shows while the pointer is over a window of at least 155x55 DIPs.
pub fn toolbar_visible(pointer_inside: bool, width: f32, height: f32) -> bool {
    pointer_inside && width >= 155.0 && height >= 55.0
}

/// The pinned windows (`PinToScreenManager.Windows`).
#[derive(Default)]
struct PinnedWindows(Vec<WindowHandle<PinnedImage>>);
impl Global for PinnedWindows {}

/// Keeps options saved in the options window in the settings they came from (C# shares `PinToScreenOptions` with the
/// task settings): the default task settings, or the hotkey's own tools settings.
pub type OptionsSaver = Rc<dyn Fn(&PinToScreenOptions, &mut App)>;

fn options_saver(task: &TaskSettings) -> OptionsSaver {
    let task = task.clone();
    Rc::new(move |o: &PinToScreenOptions, cx: &mut App| {
        AppState::get_mut(cx).tools_owner_mut(&task).set_pin_to_screen_options(o);
    })
}

/// `PinToScreenManager.Pin` with the task's options: pins `image`; `location` puts the image's top left corner there
/// (a region from the screen), otherwise it goes to `Placement` on the monitor under the pointer.
pub fn pin(image: impl Into<Arc<RgbaImage>>, location: Option<(i32, i32)>, task: &TaskSettings, cx: &mut App) {
    let image = image.into();
    let options = options_of(task);
    let save_options = options_saver(task);
    if image.width() == 0 || image.height() == 0 {
        return;
    }
    let work_area = crate::platform::active_work_area();
    let anchor = match (location, work_area) {
        (Some(p), _) => p,
        (None, Some((x, y, w, h))) => (x + w / 2, y + h / 2),
        (None, None) => (0, 0),
    };
    // Like ShareX 21, 100% shows the image pixel for pixel, so sizes come from the scale of the monitor it goes on.
    let scaling = sharex_region::overlay::gpui_monitors()
        .ok()
        .and_then(|ms| ms.into_iter().find(|m| m.bounds.contains(anchor.0, anchor.1)))
        .map_or(1.0, |m| crate::notification::desktop_scale(&m));
    let view = PinnedImage::new(image, options, save_options, scaling);
    let (w, h) = view.window_size(scaling);
    let (x, y) = match (location, work_area) {
        (Some((x, y)), _) => {
            let inset = view.inset(scaling);
            (x - inset, y - inset)
        }
        (None, Some(area)) => placement_position(view.options.placement, view.options.placement_offset, area, (w, h)),
        (None, None) => (0, 0),
    };
    // On Windows the window opens on the monitor that holds most of the image: moving it there from another monitor
    // inside `open_window` would abort ShareX (#416).
    let window_size = size(px(w as f32 / scaling), px(h as f32 / scaling));
    let (bounds, display_id) = crate::sys::window_placement((x, y, w, h), cx)
        .or_else(|| crate::actions_toolbar::placement((x, y), window_size, cx))
        .unwrap_or_else(|| (Bounds::new(point(px(x as f32 / scaling), px(y as f32 / scaling)), window_size), None));
    let options = gpui::WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id,
        titlebar: None,
        window_decorations: Some(WindowDecorations::Client),
        is_resizable: false,
        is_minimizable: false,
        // A popup, except on Linux, where it is a normal window the window manager moves and focuses (#1166, #1167).
        kind: sharex_ui::native::frameless_kind(),
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let title = SharedString::from(tr(t::PinToScreenWindow_Pinned_image));
    let top_most = view.options.top_most;
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        // A plain popup at exactly these desktop pixels, without Windows 11's frame.
        crate::platform::make_popup(window, true, Some((x, y, w, h)), top_most, cx);
        // On top, or at the normal level so other windows can cover it: on macOS the floating level, as after Stay
        // on top is turned off and on again; on Windows `make_popup` above settles it after the update; on X11
        // `_NET_WM_STATE_ABOVE`.
        crate::platform::set_topmost(window, top_most);
        // The rest of `make_popup` on X11 (nothing elsewhere): no frame, off the taskbar, and moved to its place, which
        // the window manager doesn't take from GPUI (#1169).
        sharex_ui::native::make_frameless(window, top_most);
        if sharex_ui::native::wm_places_windows(window) {
            crate::platform::set_placed_window_rect(window, (x, y, w, h), cx);
        }
        // The root takes the focus back when a focused toolbar button goes with the toolbar, so the keys still work.
        cx.new(|cx| {
            // While its options are open as a modal dialog, the pin hands its activation to them, as Avalonia's
            // `ActivateTransientChildIfNeeded` does: i3 raises a clicked pin above its dialog, which the pin's own input
            // can't reach while the dialog is open (#1184).
            cx.observe_window_activation(window, |this: &mut PinnedImage, window, cx| {
                if window.is_window_active()
                    && let Some(dialog) = this.options_dialog
                    && dialog.update(cx, |_, window, _| window.activate_window()).is_err()
                {
                    this.options_dialog = None;
                }
            })
            .detach();
            PinnedImage { focus: Some(sharex_ui::focus::initial_focus(window, cx)), scaling: window.scale_factor(), ..view }
        })
    });
    let task = task.clone();
    sharex_ui::when_open(opened, cx, move |opened, cx| match opened {
        Ok(handle) => {
            // Drops the windows closed since (`Closed += Windows.Remove`).
            let mut open = std::mem::take(&mut cx.default_global::<PinnedWindows>().0);
            open.retain(|h| h.update(cx, |_, _, _| ()).is_ok());
            open.push(handle);
            cx.global_mut::<PinnedWindows>().0 = open;
            // `TaskHelpers.PinToScreen` and the startup window's `ImagePinned`.
            crate::sound::play(sharex_core::NotificationSound::ActionCompleted, &task);
        }
        Err(e) => log::error!("pinning the image failed: {e:#}"),
    });
}

/// `PinToScreenManager.CloseAll`.
pub fn close_all(cx: &mut App) {
    let handles = std::mem::take(&mut cx.default_global::<PinnedWindows>().0);
    for handle in handles {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
}

/// From this many pixels on, scaling takes long enough to be felt on the UI thread.
const LARGE_IMAGE: i64 = 1_000_000;

/// Whether an image of `size` pixels is scaled off the UI thread.
fn is_large(size: (i32, i32)) -> bool {
    i64::from(size.0) * i64::from(size.1) > LARGE_IMAGE
}

/// The image at `size`: smooth with `HighQualityScale`, nearest pixel without. One that a GPU texture can't hold (a long
/// scrolling capture) is made smaller, and stretched as it is drawn.
fn scaled_image(original: &RgbaImage, size: (i32, i32), smooth: bool) -> Arc<RenderImage> {
    let (w, h) = crate::image_viewer::model::texture_size((size.0 as u32, size.1 as u32), (size.0 as f32, size.1 as f32));
    if (w, h) == original.dimensions() {
        return sharex_editor::surface::render_image(original, 0, 0, w, h);
    }
    let filter = if smooth { image::imageops::FilterType::CatmullRom } else { image::imageops::FilterType::Nearest };
    sharex_editor::surface::render_image(&sharex_imaging::resize_filtered(original, w, h, filter), 0, 0, w, h)
}

pub struct PinnedImage {
    original: Arc<RgbaImage>,
    options: PinToScreenOptions,
    save_options: OptionsSaver,
    scale: i32,
    opacity: i32,
    minimized: bool,
    /// The image at its displayed size, scaled once so it is drawn pixel for pixel.
    shown: Option<Arc<RenderImage>>,
    shown_size: (i32, i32),
    /// Whether a large image is being scaled off the UI thread; one at a time.
    rescaling: bool,
    /// The scale factor the window was last sized for.
    scaling: f32,
    hovered: bool,
    /// X11, while the image is dragged: where it was pressed (window pixels) and the window's top left last asked for
    /// (desktop pixels).
    drag: Option<crate::window_drag::Drag>,
    /// X11: the size last asked for, which isn't asked for again while the window manager keeps another one.
    asked: Option<(i32, i32)>,
    /// The place and size last asked for with [`Self::place`], until the window has them.
    pending: PendingPlace,
    /// Set when the window is created.
    focus: Option<FocusHandle>,
    /// The options window, while it is open as a modal dialog (X11, [`sharex_ui::native::owned_dialog_kind`]).
    options_dialog: Option<gpui::AnyWindowHandle>,
}

impl PinnedImage {
    fn new(original: Arc<RgbaImage>, options: PinToScreenOptions, save_options: OptionsSaver, scaling: f32) -> Self {
        let scale = clamp_scale(options.initial_scale);
        let opacity = clamp_opacity(options.initial_opacity);
        let mut view = Self {
            original,
            options,
            save_options,
            scale,
            opacity,
            minimized: false,
            shown: None,
            shown_size: (0, 0),
            rescaling: false,
            scaling,
            hovered: false,
            drag: None,
            asked: None,
            pending: PendingPlace::default(),
            focus: None,
            options_dialog: None,
        };
        view.update_shown(scaling);
        view
    }

    fn minimize_size(&self) -> Option<(i32, i32)> {
        self.minimized.then_some((self.options.minimize_size.width, self.options.minimize_size.height))
    }

    fn inset(&self, scaling: f32) -> i32 {
        border_pixels(&self.options, scaling) + shadow_pixels(&self.options, scaling)
    }

    /// The window's size in pixels: the image, its border and the room for the shadow.
    fn window_size(&self, scaling: f32) -> (i32, i32) {
        let (w, h) = displayed_size(self.original.dimensions(), self.scale, self.minimize_size(), scaling);
        let inset = self.inset(scaling);
        (w + inset * 2, h + inset * 2)
    }

    /// Sets the image's displayed size and scales the image to it. A large one is left to the caller, to scale off the UI
    /// thread ([`scaled_image`]): true, and the image shown until then is stretched.
    fn update_shown(&mut self, scaling: f32) -> bool {
        let size = displayed_size(self.original.dimensions(), self.scale, self.minimize_size(), scaling);
        if size == self.shown_size {
            return false;
        }
        self.shown_size = size;
        if self.shown.is_some() && is_large(size) {
            return true;
        }
        self.shown = Some(scaled_image(&self.original, size, self.options.high_quality_scale));
        false
    }

    /// `ResizeWindow`: sizes the window for the image, keeping its center with `KeepCenterLocation`.
    fn resize(&mut self, keep_center: bool, window: &mut Window, cx: &mut Context<Self>) {
        let scaling = window.scale_factor();
        self.scaling = scaling;
        if self.update_shown(scaling) {
            self.rescale_large(cx);
        }
        let (w, h) = self.window_size(scaling);
        let (x, y) = self.window_rect(window).map_or((0, 0), |old| resized_origin(old, (w, h), keep_center));
        self.asked = Some((w, h));
        self.place((x, y, w, h), window, cx);
        cx.notify();
    }

    /// Scales a large image to its displayed size off the UI thread. One at a time: while one runs, scaling on only
    /// changes the size, and the newest one is made once that one is done, so turning the wheel over a large image
    /// doesn't scale it at every step at once.
    fn rescale_large(&mut self, cx: &mut Context<Self>) {
        if self.rescaling {
            return;
        }
        self.rescaling = true;
        let (original, size, smooth) = (self.original.clone(), self.shown_size, self.options.high_quality_scale);
        cx.spawn(async move |this, cx| {
            let image = cx.background_executor().spawn(async move { scaled_image(&original, size, smooth) }).await;
            let _ = this.update(cx, |this, cx| {
                this.rescaling = false;
                if (this.shown_size, this.options.high_quality_scale) == (size, smooth) {
                    this.shown = Some(image);
                    cx.notify();
                } else if is_large(this.shown_size) {
                    this.rescale_large(cx);
                }
            });
        })
        .detach();
    }

    /// The window's rectangle in desktop pixels: where it was last asked to go while it hasn't got there yet.
    fn window_rect(&self, window: &Window) -> Option<(i32, i32, i32, i32)> {
        self.pending.rect(crate::platform::placed_window_rect(window))
    }

    /// Moves and sizes the window, which on Windows happens after the current event. Until then the place asked for is
    /// the window's ([`PendingPlace`]); the task that clears it runs after the move, as tasks on the main thread run in
    /// the order they were spawned.
    fn place(&mut self, rect: (i32, i32, i32, i32), window: &mut Window, cx: &mut Context<Self>) {
        let id = self.pending.ask(rect);
        crate::platform::set_placed_window_rect(window, rect, cx);
        cx.spawn_in(window, async move |this, cx| {
            let _ = this.update(cx, |view, cx| {
                if view.pending.applied(id) {
                    // Checked again with the size the window has now (the size retry in `render`).
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// `ChangeScale`.
    fn change_scale(&mut self, delta: i32, window: &mut Window, cx: &mut Context<Self>) {
        if self.minimized {
            return;
        }
        let value = clamp_scale(self.scale + delta);
        if value != self.scale {
            self.scale = value;
            self.resize(self.options.keep_center_location, window, cx);
        }
    }

    /// `ChangeOpacity`.
    fn change_opacity(&mut self, delta: i32, cx: &mut Context<Self>) {
        if self.minimized {
            return;
        }
        self.opacity = clamp_opacity(self.opacity + delta);
        cx.notify();
    }

    /// `ResetImage`.
    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scale = 100;
        self.opacity = 100;
        self.resize(self.options.keep_center_location, window, cx);
    }

    /// `ToggleMinimized`.
    fn toggle_minimized(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.minimized = !self.minimized;
        self.resize(self.options.keep_center_location, window, cx);
    }

    /// `OnOptionsClick`: hides the toolbar and opens the options; Save applies them here and keeps them in the task.
    fn open_options(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hovered = false;
        cx.notify();
        let this = cx.entity().downgrade();
        let handle = window.window_handle();
        let options = self.options.clone();
        let owner = sharex_ui::native::placed_owner(window);
        let owner_rect = crate::platform::owner_rect(window);
        let display = window.display(cx).map(|d| d.id());
        cx.defer(move |cx| {
            let applied = this.clone();
            let dialog = crate::pin_to_screen_options::show(
                options,
                owner,
                owner_rect,
                display,
                move |options, cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        let _ = applied.update(cx, |view, cx| view.apply_options(options, window, cx));
                    });
                },
                cx,
            );
            if sharex_ui::native::owned_dialog_kind() == gpui::WindowKind::Dialog {
                cx.spawn(async move |cx| {
                    let dialog = dialog.await;
                    let _ = this.update(cx, |view, _| view.options_dialog = dialog);
                })
                .detach();
            } else {
                dialog.detach();
            }
        });
    }

    /// `ApplyOptions`: always on top, colors, shadow, scaling quality and the size, keeping the center with
    /// `KeepCenterLocation`.
    fn apply_options(&mut self, options: PinToScreenOptions, window: &mut Window, cx: &mut Context<Self>) {
        self.options = options;
        (self.save_options)(&self.options, cx);
        crate::platform::set_topmost(window, self.options.top_most);
        // Scaled again: the quality may have changed.
        self.shown_size = (0, 0);
        self.resize(self.options.keep_center_location, window, cx);
        window.refresh();
    }

    fn copy(&self) {
        if let Err(e) = sharex_core::clipboard::copy_image(&self.original) {
            log::warn!("copying the pinned image failed: {e:#}");
        }
    }

    fn on_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.click_count > 1 {
            self.toggle_minimized(window, cx);
            cx.stop_propagation();
        } else if let Some(drag) = crate::window_drag::Drag::start(e.position, window) {
            // X11: ShareX moves the window itself as the pointer moves ([`crate::window_drag`]).
            self.drag = Some(drag);
        } else {
            // Left unhandled, so the window's drag area moves it on Windows; the window manager does on macOS and Wayland.
            crate::platform::begin_move_drag(window);
        }
    }

    /// X11: a step of a drag, anywhere the pointer goes while the left button is held (the window keeps the pointer).
    fn on_any_mouse_move(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(drag) = self.drag.as_mut()
            && !drag.step(e, window, cx)
        {
            self.drag = None;
        }
    }

    /// X11: the left button went up anywhere in the window, which ends a drag.
    fn on_any_left_up(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else { return };
        let size = self.window_size(window.scale_factor());
        drag.end(e.position, size, window, cx);
    }

    fn on_mouse_up(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e.button {
            MouseButton::Right => window.remove_window(),
            MouseButton::Middle if !self.minimized => self.reset(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn on_scroll(&mut self, e: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.minimized {
            return;
        }
        let dy = sharex_ui::wheel::vertical(e.delta);
        let direction = if dy > 0.0 { 1 } else if dy < 0.0 { -1 } else { return };
        let m = e.modifiers;
        if sharex_ui::keys::ctrl_held(&m) {
            self.change_opacity(direction * self.options.opacity_step.max(1), cx);
        } else if !m.shift && !m.alt && !m.platform {
            self.change_scale(direction * self.options.scale_step.max(1), window, cx);
        }
        cx.stop_propagation();
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if let Some((dx, dy)) = arrow_step(k.key.as_str(), k.modifiers.shift) {
            if let Some((x, y, w, h)) = self.window_rect(window) {
                self.place((x + dx, y + dy, w, h), window, cx);
            }
            return cx.stop_propagation();
        }
        if sharex_ui::keys::ctrl_held(&k.modifiers) && k.key == "c" {
            self.copy();
            return cx.stop_propagation();
        }
        // `Key.Add`/`OemPlus` and `Key.Subtract`/`OemMinus`: the + key shares a key with =.
        let direction = match k.key.as_str() {
            "+" | "=" => 1,
            "-" => -1,
            _ => return,
        };
        if self.minimized {
            return;
        }
        if sharex_ui::keys::ctrl_held(&k.modifiers) {
            self.change_opacity(direction * self.options.opacity_step.max(1), cx);
        } else {
            self.change_scale(direction * self.options.scale_step.max(1), window, cx);
        }
        cx.stop_propagation();
    }

    /// The toolbar (`Border.tool-panel`, padding 4, buttons 2 apart): copy, the scale (resets), options and close.
    fn toolbar(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("pin-toolbar")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .id("pin-toolbar-panel")
                    .p(px(4.0))
                    .bg(hsla(p.background_panel))
                    .scaled_border(1.0)
                    .border_color(hsla(p.border))
                    .rounded(px(4.0))
                    .cursor(CursorStyle::Arrow)
                    .flex()
                    .gap(px(2.0))
                    // `OnToolbarPointerPressed`: clicks on the toolbar do not move the window.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(icon_button("pin-copy", i::COPY, tr(t::PinToScreenWindow_Copy_image), p).on_click(cx.listener(|this, _, _, _| this.copy())))
                    .child(
                        // Named after its tooltip, as ShareX's style names a button.
                        sharex_ui::a11y::name(picker_button("pin-scale", p), tr(t::PinToScreenWindow_Reset_scale_and_opacity))
                            .px(px(8.0))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(hsla(p.text))
                            .child(SharedString::from(format!("{}%", self.scale)))
                            .button_tip(tr(t::PinToScreenWindow_Reset_scale_and_opacity))
                            .on_click(cx.listener(|this, _, window, cx| this.reset(window, cx))),
                    )
                    .child(icon_button("pin-options", i::SETTINGS, tr(t::PinToScreenWindow_Options), p).on_click(cx.listener(|this, _, window, cx| this.open_options(window, cx))))
                    .child(icon_button("pin-close", i::CLOSE, tr(t::PinToScreenWindow_Close), p).on_click(|_, window, _| window.remove_window())),
            )
    }
}

/// `Button.picker-button`: transparent, radius 4, `Control.Background.Disabled` on hover; height 32. A `Button` for
/// screen readers, which the caller names.
fn picker_button(id: &'static str, p: &Palette) -> gpui::Stateful<gpui::Div> {
    let hover = hsla(p.control_background_disabled);
    let button = sharex_ui::a11y::button(div().id(id).group(sharex_ui::controls::BUTTON_GROUP), "").h(px(32.0)).rounded(px(4.0)).flex().items_center().justify_center().cursor_pointer().hover(move |s| s.bg(hover));
    // A tab stop while the toolbar shows, as the C# toolbar's buttons are.
    sharex_ui::focus::tab_stop(button, true, p)
}

/// A 34x32 `picker-button` with a 13px icon (it takes the button's font size) and a tooltip.
fn icon_button(id: &'static str, icon_key: &'static str, tip: &'static str, p: &Palette) -> gpui::Stateful<gpui::Div> {
    sharex_ui::a11y::name(picker_button(id, p), tip).w(px(34.0)).child(sharex_ui::controls::button_icon(icon_key, 13.0, false, true, p)).button_tip(tip)
}

impl Render for PinnedImage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let shadow_scale = window.scale_factor();
        // `OnScalingChanged`: keep the image pixel for pixel on a monitor with another scale. Windows also gives the
        // window its own size for the new scale, sometimes after ours, so whenever the window is not the size the
        // image needs, it is sized again right after this frame.
        let scale = window.scale_factor();
        let viewport = window.viewport_size();
        let actual = ((f32::from(viewport.width) * scale).round() as i32, (f32::from(viewport.height) * scale).round() as i32);
        let wanted = self.window_size(scale);
        let wrong_size = (actual.0 - wanted.0).abs() > 1 || (actual.1 - wanted.1).abs() > 1;
        // A size already asked for that the window doesn't have yet isn't asked for again: from the old place, it would
        // undo keeping the centre (#1176). On X11 the window manager moves and sizes the window after it was asked, and
        // may keep a size of its own: the size is asked for once, not on every frame until it changes.
        let ask = wrong_size && !self.pending.waiting() && !(sharex_ui::native::wm_places_windows(window) && self.asked == Some(wanted));
        if (scale - self.scaling).abs() > f32::EPSILON || ask {
            self.scaling = scale;
            cx.defer_in(window, |this, window, cx| this.resize(false, window, cx));
        }
        let p = Theme::get(cx).palette.clone();
        let scaling = self.scaling;
        let dip = |v: i32| px(v as f32 / scaling);
        let border = border_pixels(&self.options, scaling);
        let shadow = shadow_pixels(&self.options, scaling);
        let (iw, ih) = self.shown_size;
        // `OnPointerExited`: GPUI sends no mouse event when the pointer leaves the window, so the window's own hover
        // flag, which redraws it as it changes, hides the toolbar. The hover listener's state stays as it is: over the
        // drag area the flag drops for a moment as the pointer comes in.
        let pointer_inside = self.hovered && !sharex_ui::pointer_left_window(window);
        let show_toolbar = toolbar_visible(pointer_inside, f32::from(viewport.width), f32::from(viewport.height));
        let opacity = if self.minimized { 1.0 } else { self.opacity as f32 / 100.0 };
        div()
            .id("pinned-image")
            // The whole window drags it, like `BeginMoveDrag` on `Surface`.
            .window_control_area(WindowControlArea::Drag)
            .when_some(self.focus.as_ref(), |d, f| d.track_focus(f))
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .relative()
            .opacity(opacity)
            .text_font(Theme::get(cx).font_family)
            .text_size(px(13.0))
            .cursor(CursorStyle::OpenHand)
            .on_hover(cx.listener(|this, hovered, _, cx| {
                if this.hovered != *hovered {
                    this.hovered = *hovered;
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_scroll(cx.listener(Self::on_scroll))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
            .child(
                // `ImageBorder`: the background behind a transparent image, the border and the shadow.
                div()
                    .absolute()
                    .left(dip(shadow))
                    .top(dip(shadow))
                    .w(dip(iw + border * 2))
                    .h(dip(ih + border * 2))
                    .bg(hsla(self.options.background_color.0))
                    .when(border > 0, |d| d.border(dip(border)).border_color(hsla(self.options.border_color.0)))
                    .when(self.options.shadow, |d| {
                        d.shadow(vec![sharex_ui::shadow::from_avalonia(shadow_scale, 0.0, 3.0, 14.0, 0.0, Rgba8 { r: 0, g: 0, b: 0, a: 110 })])
                    })
                    .children(self.shown.clone().map(|shown| img(shown).w(dip(iw)).h(dip(ih)))),
            )
            .when(show_toolbar, |d| d.child(self.toolbar(&p, cx)))
            .child({
                let (on_move, on_up) = (cx.entity(), cx.entity());
                crate::window_drag::listener(
                    move |e, window, cx| on_move.update(cx, |this, cx| this.on_any_mouse_move(e, window, cx)),
                    move |e, window, cx| on_up.update(cx, |this, cx| this.on_any_left_up(e, window, cx)),
                )
            })
    }
}

/// The pin options of a task (`ToolsSettingsReference.PinToScreenOptions`).
fn options_of(task: &TaskSettings) -> PinToScreenOptions {
    task.tools().pin_to_screen_options
}

/// `TaskHelpers.PinToScreen(Image)`.
pub fn pin_image(image: impl Into<Arc<RgbaImage>>, task: &TaskSettings, cx: &mut App) {
    pin(image, None, task, cx);
}

/// `TaskHelpers.PinToScreen(string filePath)`. The file is read off the UI thread: a large image takes a while.
pub fn pin_file(path: &Path, task: &TaskSettings, cx: &mut App) {
    let (path, task) = (path.to_path_buf(), task.clone());
    let file = path.clone();
    let loading = sharex_ui::large_stack::spawn_fallible("pin-load", move || sharex_imaging::load_image(&file));
    cx.spawn(async move |cx| {
        let loaded = loading.await;
        cx.update(|cx| match loaded {
            Ok(image) => pin_image(image, &task, cx),
            Err(e) => {
                log::error!("cannot pin {}: {e:#}", path.display());
                let text = tr(t::PinToScreenStartupViewModel_Unable_load_image).replace("{0}", &format!("{e:#}"));
                crate::message_box::show_over_active(crate::message_box::MessageBox::error(text), |_, _, _| {}, cx);
            }
        });
    })
    .detach();
}

/// `TaskHelpers.PinToScreenFromScreen`: the selected region, pinned where it was.
pub fn pin_from_screen(task: TaskSettings, cx: &mut App) {
    pin_from_screen_until(task, None, cx);
}

/// [`pin_from_screen`], holding `done` until the region is pinned or the capture ends without one (the job's await).
pub fn pin_from_screen_until(task: TaskSettings, done: Option<crate::jobs::JobDone>, cx: &mut App) {
    let region_task = task.clone();
    crate::jobs::select_region(
        &region_task,
        Box::new(move |selection, cx| {
            if let Some((image, location)) = selection {
                pin(image, Some(location), &task, cx);
            }
            drop(done);
        }),
        cx,
    );
}

/// `TaskHelpers.PinToScreenFromClipboard`.
pub fn pin_from_clipboard(task: TaskSettings, cx: &mut App) {
    cx.spawn(async move |cx| {
        let image = sharex_core::clipboard_read::read_image().await;
        cx.update(|cx| match image {
            Some(image) => pin_image(image, &task, cx),
            None => crate::main_window::show_message(tr(m::ClipboardDoesNotContainAnImage), cx),
        });
    })
    .detach();
}

/// Asks for an image file (`SkiaImageHelpers.LoadImageWithFileDialog`); `None` when none was chosen.
fn choose_image_file(cx: &mut App, done: impl FnOnce(Option<PathBuf>, &mut App) + 'static) {
    let receiver = sharex_ui::open_dialog::prompt_for_path(sharex_ui::open_dialog::OpenOptions::file().file_types(sharex_ui::open_dialog::image_file_types()), cx);
    cx.spawn(async move |cx| {
        let path = receiver.await;
        cx.update(|cx| done(path, cx));
    })
    .detach();
}

/// `TaskHelpers.PinToScreenFromFile`.
pub fn pin_from_file(task: TaskSettings, cx: &mut App) {
    choose_image_file(cx, move |path, cx| {
        if let Some(path) = path {
            pin_file(&path, &task, cx);
        }
    });
}

/// `PinToScreenStartupWindow`: choose a region, the clipboard or a file to pin (`TaskHelpers.PinToScreen()`).
pub fn show_startup(task: TaskSettings, cx: &mut App) {
    let bounds = sharex_ui::window_place::centered(None, size(px(560.0), px(210.0)), cx);
    let title = SharedString::from(tr(t::PinToScreenStartupWindow_ShareX_Pin_to_Screen));
    let options = gpui::WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        is_resizable: false,
        is_minimizable: false,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        cx.new(|_| StartupWindow { task, busy: false, error: None, focus })
    });
    sharex_ui::when_open(opened, cx, |opened, _| {
        if let Err(e) = opened {
            log::error!("opening Pin to screen failed: {e:#}");
        }
    });
}

struct StartupWindow {
    task: TaskSettings,
    busy: bool,
    error: Option<String>,
    focus: FocusHandle,
}

impl StartupWindow {
    /// `SourceSelected`: pins the image and closes the window.
    fn pin(&mut self, image: RgbaImage, location: Option<(i32, i32)>, window: &mut Window, cx: &mut Context<Self>) {
        pin(image, location, &self.task, cx);
        window.remove_window();
    }

    /// `CaptureRegionAsync`: hides the window, waits 200 ms, and shows it again only to say that no region was
    /// selected.
    fn capture_region(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        self.error = None;
        crate::platform::set_window_visible(window, false, cx);
        let task = self.task.clone();
        let handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(200)).await;
            cx.update(|cx| {
                let done = Box::new(move |selection: Option<(RgbaImage, (i32, i32))>, cx: &mut App| {
                    let _ = handle.update(cx, |_, window, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.busy = false;
                            match selection {
                                Some((image, location)) => this.pin(image, Some(location), window, cx),
                                None => {
                                    this.error = Some(tr(t::PinToScreenStartupViewModel_No_region_selected).to_string());
                                    crate::platform::set_window_visible(window, true, cx);
                                    cx.notify();
                                }
                            }
                        });
                    });
                });
                crate::jobs::select_region(&task, done, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn from_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let image = sharex_core::clipboard_read::read_image().await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match image {
                    Some(image) => this.pin(image, None, window, cx),
                    None => this.error = Some(tr(t::PinToScreenStartupViewModel_Clipboard_no_image).to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn from_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        self.error = None;
        cx.notify();
        let this = cx.entity().downgrade();
        let handle = window.window_handle();
        choose_image_file(cx, move |path, cx| {
            // Read off the UI thread; the window stays busy until then.
            let loading = sharex_ui::large_stack::spawn_fallible("pin-load", move || match path {
                None => Err(tr(t::PinToScreenStartupViewModel_No_image_selected).to_string()),
                Some(path) => {
                    sharex_imaging::load_image(&path).map_err(|e| tr(t::PinToScreenStartupViewModel_Unable_load_image).replace("{0}", &format!("{e:#}")))
                }
            });
            cx.spawn(async move |cx| {
                let result = loading.await;
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.busy = false;
                        match result {
                            Ok(image) => this.pin(image, None, window, cx),
                            Err(message) => {
                                this.error = Some(message);
                                cx.notify();
                            }
                        }
                    });
                });
            })
            .detach();
        });
    }

    /// An 88 high source button: a 24px icon above its label, 8 apart.
    fn source_button(&self, id: &'static str, icon_key: &'static str, label: &'static str, p: &Palette) -> gpui::Stateful<gpui::Div> {
        sharex_ui::a11y::name(sharex_ui::controls::button_frame(id, p, false, self.busy), label)
            .flex_1()
            .h(px(88.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .font_weight(FontWeight::NORMAL)
            .text_color(hsla(sharex_ui::controls::button_text(sharex_ui::controls::ButtonContent::TextBlock, !self.busy, p).rest))
            .child(sharex_ui::controls::button_icon(icon_key, 24.0, false, !self.busy, p))
            .child(label)
    }
}

impl Render for StartupWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let busy = self.busy;
        div()
            .id("pin-to-screen-startup")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .on_key_up(cx.listener(|_, e: &gpui::KeyUpEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    window.remove_window();
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            .child(
                div()
                    .relative()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .child(
                        // `Border.tool-panel` (padding 12), 12 above the buttons.
                        div()
                            .mb(px(12.0))
                            .p(px(12.0))
                            .bg(hsla(p.background_panel))
                            .scaled_border(1.0)
                            .border_color(hsla(p.border))
                            .rounded(px(4.0))
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(div().text_size(px(15.0)).text_color(hsla(p.text)).child(tr(t::PinToScreenStartupWindow_Choose_an_image)))
                            .child(div().font_weight(FontWeight::NORMAL).child(tr(t::PinToScreenStartupWindow_Pin_an_image_above_your_other_windows_for_quick_reference))),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(10.0))
                            .child(
                                self.source_button("pin-region", i::REGION, tr(t::PinToScreenStartupWindow_Select_region), &p)
                                    .when(!busy, |d| d.on_click(cx.listener(|this, _, window, cx| this.capture_region(window, cx)))),
                            )
                            .child(
                                self.source_button("pin-clipboard", i::CLIPBOARD_PASTE, tr(t::PinToScreenStartupWindow_From_clipboard), &p)
                                    .when(!busy, |d| d.on_click(cx.listener(|this, _, window, cx| this.from_clipboard(window, cx)))),
                            )
                            .child(
                                self.source_button("pin-file", i::FOLDER_OPEN, tr(t::PinToScreenStartupWindow_Select_image), &p)
                                    .when(!busy, |d| d.on_click(cx.listener(|this, _, window, cx| this.from_file(window, cx)))),
                            ),
                    )
                    .when_some(self.error.clone(), |d, error| {
                        d.child(div().mt(px(12.0)).font_weight(FontWeight::NORMAL).text_color(hsla(p.task_cancel_border)).child(sharex_ui::line_text::wrapping(error)))
                    })
                    .child(sharex_ui::dialog::size_to_content()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_and_opacity_stay_in_range() {
        assert_eq!(clamp_scale(5), 20);
        assert_eq!(clamp_scale(900), 500);
        assert_eq!(clamp_opacity(0), 10);
        assert_eq!(clamp_opacity(150), 100);
    }

    #[test]
    fn an_image_a_texture_cannot_hold_is_made_smaller() {
        let size = |image: &RenderImage| (i32::from(image.size(0).width), i32::from(image.size(0).height));
        let long = RgbaImage::new(8, 20_000);
        assert_eq!(size(&scaled_image(&long, (8, 20_000), true)), (6, 16_384));
        assert_eq!(size(&scaled_image(&long, (4, 10_000), true)), (4, 10_000));
        assert_eq!(size(&scaled_image(&RgbaImage::new(5, 5_000), (25, 25_000), false)), (16, 16_384));
    }

    #[test]
    fn sizes_are_in_screen_pixels() {
        assert_eq!(displayed_size((200, 100), 100, None, 1.5), (200, 100));
        assert_eq!(displayed_size((200, 101), 150, None, 1.0), (300, 152));
        assert_eq!(displayed_size((200, 100), 20, None, 1.0), (40, 20));
        // The preview size is in DIPs.
        assert_eq!(displayed_size((200, 100), 300, Some((100, 100)), 1.5), (150, 150));

        let options = PinToScreenOptions::default();
        assert_eq!(border_pixels(&options, 1.0), 2);
        assert_eq!(border_pixels(&options, 1.25), 3);
        assert_eq!(shadow_pixels(&options, 1.5), 15);
        let plain = PinToScreenOptions { border: false, shadow: false, ..Default::default() };
        assert_eq!((border_pixels(&plain, 2.0), shadow_pixels(&plain, 2.0)), (0, 0));
    }

    /// #1176: what the C# pin did on Windows (a 400 x 300 image with the default border and shadow, opened at 2126,1058):
    /// +, +, - and the wheel keep its centre. Here each step reads the window before Windows has moved it.
    #[test]
    fn scaling_keeps_the_centre_before_the_window_moves() {
        let mut pending = PendingPlace::default();
        let reported = Some((2126, 1058, 424, 324));
        let mut step = |size: (i32, i32)| {
            let old = pending.rect(reported).unwrap();
            let (x, y) = resized_origin(old, size, true);
            pending.ask((x, y, size.0, size.1));
            (x, y, size.0, size.1)
        };
        // Two quick + keys, then -, then the wheel twice: every step starts from the one before, not from the old place
        // the window still reports.
        assert_eq!(step((464, 354)), (2106, 1043, 464, 354));
        assert_eq!(step((504, 384)), (2086, 1028, 504, 384));
        assert_eq!(step((464, 354)), (2106, 1043, 464, 354));
        assert_eq!(step((504, 384)), (2086, 1028, 504, 384));
        assert_eq!(step((544, 414)), (2066, 1013, 544, 414));
        // The size retry waits while a move is on its way.
        assert!(pending.waiting());
    }

    #[test]
    fn a_pending_place_clears_only_for_its_own_move() {
        let mut pending = PendingPlace::default();
        assert!(!pending.waiting());
        assert_eq!(pending.rect(Some((1, 2, 3, 4))), Some((1, 2, 3, 4)));
        assert_eq!(pending.rect(None), None);
        let first = pending.ask((10, 10, 100, 100));
        let second = pending.ask((5, 5, 110, 110));
        // The first move's task runs before the second move: the second still waits.
        assert!(!pending.applied(first));
        assert!(pending.waiting());
        assert_eq!(pending.rect(Some((10, 10, 100, 100))), Some((5, 5, 110, 110)));
        assert!(pending.applied(second));
        assert!(!pending.waiting());
        // Then the window's own report counts again, so a scale change between monitors is sized from where Windows put
        // the window.
        assert_eq!(pending.rect(Some((3000, 10, 110, 110))), Some((3000, 10, 110, 110)));
        assert!(!pending.applied(second));
    }

    #[test]
    fn placement_follows_helpers_get_position() {
        let area = (100, 50, 1000, 600);
        assert_eq!(placement_position(ContentAlignment::TopLeft, 10, area, (200, 100)), (110, 60));
        assert_eq!(placement_position(ContentAlignment::MiddleCenter, 10, area, (200, 100)), (500, 300));
        assert_eq!(placement_position(ContentAlignment::BottomRight, 10, area, (200, 100)), (890, 540));
        assert_eq!(placement_position(ContentAlignment::TopRight, 0, area, (201, 100)), (899, 50));
    }

    #[test]
    fn resizing_keeps_the_top_left_or_the_centre() {
        let old = (100, 50, 420, 320);
        assert_eq!(resized_origin(old, (630, 470), false), (100, 50));
        // Twice the size around the same centre: (420 - 630) / 2 = -105, (320 - 470) / 2 = -75.
        assert_eq!(resized_origin(old, (630, 470), true), (-5, -25));
        assert_eq!(resized_origin(old, (210, 160), true), (205, 130));
        // An odd difference drops the half pixel towards zero, as C#'s integer division does.
        assert_eq!(resized_origin((0, 0, 101, 101), (100, 100), true), (0, 0));
        assert_eq!(resized_origin((0, 0, 100, 100), (101, 101), true), (0, 0));
    }

    #[test]
    fn arrows_move_one_pixel_or_ten_with_shift() {
        assert_eq!(arrow_step("left", false), Some((-1, 0)));
        assert_eq!(arrow_step("right", true), Some((10, 0)));
        assert_eq!(arrow_step("up", true), Some((0, -10)));
        assert_eq!(arrow_step("down", false), Some((0, 1)));
        assert_eq!(arrow_step("a", false), None);
    }

    #[test]
    fn toolbar_needs_room_and_the_pointer() {
        assert!(toolbar_visible(true, 155.0, 55.0));
        assert!(!toolbar_visible(false, 500.0, 500.0));
        assert!(!toolbar_visible(true, 154.0, 300.0));
        assert!(!toolbar_visible(true, 300.0, 54.0));
    }
}
