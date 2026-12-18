//! The image preview beside the task list (`Panel.image-preview` in `MainWindow.axaml`, `UpdateImagePreview` and the
//! `ImagePreview*` members of `MainWindow.axaml.cs`): the first selected task's image file, docked on the right of the
//! list or below it (`ImagePreviewLocation`), shown always, never or only while there is an image to show
//! (`ImagePreviewVisibility`). A 6px handle on its inner edge resizes it, and the size is stored in
//! `ImagePreviewWidth` or `ImagePreviewHeight`. The thumbnail view has no preview.

use sharex_ui::border::ScaledBorder;
use super::thumbnails::{can_be_animated, play_animation, ClickCommand};
use sharex_ui::to_render_image;
use super::MainWindow;
use crate::state::AppState;
use crate::tasks::TaskItem;
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, Bounds, Context, Corners, CursorStyle, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Pixels, Point, RenderImage, Styled, Window,
};
use sharex_core::files::is_image_file;
use sharex_core::{ImagePreviewLocation, ImagePreviewVisibility};
use sharex_ui::{fields::checkered, hsla, Theme};
use sharex_core::TaskStatus;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// `MinImagePreviewWidth` and `MinImagePreviewHeight`.
const MIN_WIDTH: i32 = 100;
const MIN_HEIGHT: i32 = 100;
/// The room `MaxImagePreviewWidth` and `MaxImagePreviewHeight` keep for the list.
const LIST_MIN_WIDTH: i32 = 200;
const LIST_MIN_HEIGHT: i32 = 100;
/// `MaxAnimatedImagePreviewSize`: animated previews are decoded at most this large.
const MAX_ANIMATED_SIZE: u32 = 1024;
/// `Border.image-preview-frame` has a 1px separator on the list's side; the image's border sits 6px inside it and is
/// 1px wide.
const FRAME_BORDER: f32 = 1.0;
const IMAGE_MARGIN: f32 = 6.0;
const IMAGE_BORDER: f32 = 1.0;
/// `Thumb.preview-resizer`: 6px across, centred on the pane's inner edge.
const RESIZER_SIZE: f32 = 6.0;

/// The file the preview shows for the selection (`UpdateImagePreview`): the first selected task's file, in selection
/// order, when it is an image file that exists, in the list view with the preview not hidden.
pub(super) fn preview_path(visibility: ImagePreviewVisibility, list_view: bool, first_selected: Option<&TaskItem>, mut exists: impl FnMut(&Path) -> bool) -> Option<PathBuf> {
    if !list_view || visibility == ImagePreviewVisibility::Hide {
        return None;
    }
    let path = first_selected?.file_path.as_deref().filter(|p| !p.as_os_str().is_empty())?;
    (is_image_file(path) && exists(path)).then(|| path.to_path_buf())
}

/// Whether the pane shows (`IsImagePreviewVisible`): in the list view while there are tasks (an empty list shows the
/// hotkey tips over the whole area), always with Show, and with Automatic only while there is an image file to show.
pub(super) fn is_visible(visibility: ImagePreviewVisibility, list_view: bool, has_tasks: bool, has_path: bool) -> bool {
    list_view && has_tasks && (visibility == ImagePreviewVisibility::Show || (visibility == ImagePreviewVisibility::Automatic && has_path))
}

/// The pane's width beside the list (`ImagePreviewWidth`): the stored width, at least 100px and leaving 200px for the
/// list, so a window smaller than when the width was saved keeps room for the list. `area` is the task area's width,
/// truncated as `(int)ThumbnailPanel.Bounds.Width`.
pub(super) fn pane_width(stored: i32, area: f32) -> i32 {
    stored.clamp(MIN_WIDTH, MIN_WIDTH.max(area as i32 - LIST_MIN_WIDTH))
}

/// The pane's height below the list (`ImagePreviewHeight`): at least 100px and leaving 100px for the list.
pub(super) fn pane_height(stored: i32, area: f32) -> i32 {
    stored.clamp(MIN_HEIGHT, MIN_HEIGHT.max(area as i32 - LIST_MIN_HEIGHT))
}

/// The box the image is fitted in: the pane less its separator, the image's 6px margin and its 1px border. `pane` is
/// the pane's size across the list (its width at the side, its height at the bottom), and `area` the task area's size.
/// The borders are as their `scaled_border` lays them out at the current window's scale.
pub(super) fn image_box(location: ImagePreviewLocation, pane: f32, area: (f32, f32)) -> (f32, f32) {
    let border = |w: f32| sharex_ui::border::width_at(w, sharex_ui::border::scale());
    let (frame, inset) = (border(FRAME_BORDER), 2.0 * (IMAGE_MARGIN + border(IMAGE_BORDER)));
    let (w, h) = match location {
        ImagePreviewLocation::Side => (pane - frame - inset, area.1 - inset),
        ImagePreviewLocation::Bottom => (area.0 - inset, pane - frame - inset),
    };
    (w.max(0.0), h.max(0.0))
}

/// The size an image shows at in a `box_w` x `box_h` box with `Stretch="Uniform" StretchDirection="DownOnly"`: as
/// large as fits, but never larger than the image (one pixel to a 96 DPI unit, as Avalonia sizes a bitmap).
pub(super) fn fit_down_only(image_w: u32, image_h: u32, box_w: f32, box_h: f32) -> (f32, f32) {
    if image_w == 0 || image_h == 0 {
        return (0.0, 0.0);
    }
    let scale = (box_w / image_w as f32).min(box_h / image_h as f32).clamp(0.0, 1.0);
    (image_w as f32 * scale, image_h as f32 * scale)
}

/// Where an image `size` long goes in a box `space` long that starts at `origin` (window pixels): centred, starting on
/// the whole device pixel Avalonia's layout rounding puts it on (its position in the window, rounded half to even). The
/// reference keeps the fractional size and blends the far edge; this ends on the nearest whole pixel instead. Returns
/// the start, relative to the box, and the length.
pub(super) fn snap(origin: f32, space: f32, size: f32, scale: f32) -> (f32, f32) {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let first = ((origin + (space - size) / 2.0) * scale).round_ties_even();
    let last = (first + size * scale).round_ties_even();
    (first / scale - origin, (last - first) / scale)
}

/// The device pixels the still image is resampled to so the GPU does not shrink it
/// (`RenderOptions.BitmapInterpolationMode="HighQuality"`): what it covers on screen, but never more than the image, so
/// a scale over 100% stretches it instead.
pub(super) fn resample_size(image_w: u32, image_h: u32, shown: (f32, f32), scale: f32) -> (u32, u32) {
    let w = ((shown.0 * scale).round() as u32).clamp(1, image_w.max(1));
    let h = ((shown.1 * scale).round() as u32).clamp(1, image_h.max(1));
    (w, h)
}

/// The new size after the resize handle moved `delta` pixels from where the drag started (`OnImagePreviewResizerDragDelta`):
/// the handle is on the pane's left or top edge, so moving it left or up grows the pane.
pub(super) fn dragged_size(start: i32, delta: f32, min: i32, max: i32) -> i32 {
    (start - delta.round() as i32).clamp(min, min.max(max))
}

/// Whether a press only continues a double-click whose previous press, in the window, already opened the image.
pub(super) fn is_repeat_press(previous_press_opened: bool, click_count: usize) -> bool {
    previous_press_opened && click_count > 1
}

/// The still image resampled for the pane, and the device pixel size it was made for.
struct Shown {
    image: Arc<RenderImage>,
    pixels: (u32, u32),
}

/// The resize handle being dragged: where the pointer went down and the pane's size then.
#[derive(Clone, Copy)]
struct ResizeDrag {
    start: Point<Pixels>,
    size: i32,
}

/// The preview's state.
#[derive(Default)]
pub(super) struct PreviewPane {
    /// The file shown (`_imagePreviewPath`), and a count that goes up with each new file, so a decode for an earlier
    /// one is dropped (`_imagePreviewVersion`).
    path: Option<PathBuf>,
    version: u64,
    /// The decoded file, kept so the pane can be resampled when its size changes.
    still: Option<Arc<image::RgbaImage>>,
    shown: Option<Shown>,
    /// The device pixel size being resampled to.
    resampling: Option<(u32, u32)>,
    /// The frame of an animated GIF or WebP playing in the pane, which replaces the still image.
    frame: Option<Arc<RenderImage>>,
    animation: Option<gpui::Task<()>>,
    /// Told when the animation's frame is painted, so the frame's delay starts when it shows, and frames nobody sees
    /// (the window is hidden or minimized) are not decoded.
    painted: Option<async_channel::Sender<()>>,
    /// The GPU images no longer shown, released on the next frame.
    stale: Vec<Arc<RenderImage>>,
    /// The task area's size (`ThumbnailPanel.Bounds`), measured on the last frame.
    area: Option<(f32, f32)>,
    /// Whether the window's latest press opened the image, and whether the one before it did, so the next press of
    /// the same double-click does not open it again.
    press_opened: bool,
    previous_press_opened: bool,
    /// The selected task's id, state and file when its file was last looked for, and whether it was there.
    checked: Option<(u64, TaskStatus, PathBuf, bool)>,
    /// Where the image's box is in the window, measured on the last frame it showed.
    box_origin: Option<(f32, f32)>,
    drag: Option<ResizeDrag>,
}

impl PreviewPane {
    /// Forgets the file and its images (`SetImagePreview(null)`), stopping its decode and animation.
    fn clear(&mut self) {
        self.version += 1;
        self.path = None;
        self.still = None;
        self.resampling = None;
        self.animation = None;
        self.painted = None;
        if let Some(shown) = self.shown.take() {
            self.stale.push(shown.image);
        }
        if let Some(frame) = self.frame.take() {
            self.stale.push(frame);
        }
    }

    /// Whether there is an image to show (`ImagePreview != null`).
    fn has_image(&self) -> bool {
        self.frame.is_some() || self.shown.is_some()
    }
}

impl MainWindow {
    /// A press anywhere in the window, before the element under it handles it: whether the previous press opened the
    /// image.
    pub(super) fn preview_window_press(&mut self) {
        self.preview.previous_press_opened = std::mem::take(&mut self.preview.press_opened);
    }

    /// The size the pane takes across the list, from the stored setting and the task area's size.
    fn preview_pane_size(&self, location: ImagePreviewLocation, cx: &gpui::App) -> i32 {
        let config = &AppState::get(cx).config;
        // Until the area has been measured the stored size shows, at least the minimum.
        let area = self.preview.area.unwrap_or((f32::MAX, f32::MAX));
        match location {
            ImagePreviewLocation::Side => pane_width(config.image_preview_width, area.0.min(i32::MAX as f32)),
            ImagePreviewLocation::Bottom => pane_height(config.image_preview_height, area.1.min(i32::MAX as f32)),
        }
    }

    /// Follows the selection: starts loading the first selected image when it changed, and resamples the still image
    /// when the pane's size did. Returns whether the pane shows.
    pub(super) fn sync_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let state = AppState::get(cx);
        let config = &state.config;
        let (visibility, location) = (config.image_preview, config.image_preview_location);
        let list_view = super::is_list_view(cx);
        let first = self.selection.selection.selected().first().and_then(|id| state.tasks.iter().find(|t| t.id == *id));
        // `UpdateImagePreview` looks for the file when the selection or a task changes, so the disk is asked again only
        // when the selected task, its state or its file did, not on every frame of an animation or a resize. A frame
        // with nothing to look for forgets the answer, so selecting the task again looks again.
        let checked = &mut self.preview.checked;
        let mut looked = false;
        let path = preview_path(visibility, list_view, first, |p| {
            looked = true;
            let Some(task) = first else { return false };
            match checked {
                Some((id, status, path, exists)) if *id == task.id && *status == task.status && path.as_path() == p => *exists,
                _ => {
                    let exists = p.is_file();
                    *checked = Some((task.id, task.status, p.to_path_buf(), exists));
                    exists
                }
            }
        });
        if !looked {
            self.preview.checked = None;
        }
        let visible = is_visible(visibility, list_view, !state.tasks.is_empty(), path.is_some());

        if path != self.preview.path {
            self.preview.clear();
            if let Some(path) = path.clone() {
                self.load_preview(path, cx);
            }
            self.preview.path = path;
        }

        // Resample the still image for the box it shows in, one size at a time.
        if visible
            && self.preview.frame.is_none()
            && self.preview.resampling.is_none()
            && let (Some(still), Some(area)) = (self.preview.still.clone(), self.preview.area)
        {
            let pane = self.preview_pane_size(location, cx) as f32;
            let (bw, bh) = image_box(location, pane, area);
            let (fw, fh) = fit_down_only(still.width(), still.height(), bw, bh);
            let scale = window.scale_factor();
            let (ox, oy) = self.preview.box_origin.unwrap_or_default();
            let shown = (snap(ox, bw, fw, scale).1, snap(oy, bh, fh, scale).1);
            let target = resample_size(still.width(), still.height(), shown, scale);
            if self.preview.shown.as_ref().is_none_or(|s| s.pixels != target) {
                self.resample_preview(still, target, cx);
            }
        }
        sharex_editor::surface::drop_images(window, self.preview.stale.drain(..));
        visible
    }

    /// `LoadImagePreviewAsync`: decodes the file off the UI thread, and plays it when it is an animated GIF or WebP.
    fn load_preview(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let version = self.preview.version;
        if can_be_animated(&path) {
            self.play_preview(path, version, cx);
        } else {
            self.decode_still(path, version, cx);
        }
    }

    /// Decodes the file as a still image off the UI thread.
    fn decode_still(&mut self, path: PathBuf, version: u64, cx: &mut Context<Self>) {
        let decode = sharex_ui::large_stack::spawn_fallible("main-preview-decode", {
            let path = path;
            // By its content: a file saved with another extension keeps the encoder's format.
            move || sharex_imaging::load_image(&path)
        });
        cx.spawn(async move |this, cx| {
            let result = decode.await;
            let _ = this.update(cx, |this, cx| {
                if this.preview.version != version {
                    return;
                }
                match result {
                    Ok(image) => this.preview.still = Some(Arc::new(image)),
                    Err(e) => log::debug!("image preview: {e:#}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Scales the still image to `target` device pixels off the UI thread.
    fn resample_preview(&mut self, still: Arc<image::RgbaImage>, target: (u32, u32), cx: &mut Context<Self>) {
        let version = self.preview.version;
        self.preview.resampling = Some(target);
        // On premultiplied colours, so transparent pixels do not darken the edges over the checkered background.
        let scale = sharex_ui::large_stack::spawn("main-preview-scale", move || {
            to_render_image(sharex_imaging::effects::resize_smooth(&still, target.0, target.1))
        });
        cx.spawn(async move |this, cx| {
            let outcome = scale.await;
            let _ = this.update(cx, |this, cx| {
                let preview = &mut this.preview;
                let image = match outcome {
                    Ok(image) => image,
                    Err(e) => {
                        log::error!("{e}");
                        if preview.version == version && preview.frame.is_none() {
                            preview.resampling = None;
                        }
                        return;
                    }
                };
                if preview.version != version || preview.frame.is_some() {
                    preview.stale.push(image);
                    return;
                }
                preview.resampling = None;
                if let Some(old) = preview.shown.replace(Shown { image, pixels: target }) {
                    preview.stale.push(old.image);
                }
                // The next frame resamples again if the pane changed size meanwhile.
                cx.notify();
            });
        })
        .detach();
    }

    /// Plays an animated GIF or WebP in the pane until another file is selected (`AnimatedImagePreview.PlayAsync`).
    /// A file with one frame, or one that cannot be played, sends none, and is decoded as a still image instead.
    fn play_preview(&mut self, path: PathBuf, version: u64, cx: &mut Context<Self>) {
        let (tx, rx) = async_channel::bounded(1);
        let (painted_tx, painted) = async_channel::bounded::<()>(1);
        self.preview.painted = Some(painted_tx);
        std::thread::spawn({
            let path = path.clone();
            move || play_animation(path, MAX_ANIMATED_SIZE, tx)
        });
        self.preview.animation = Some(cx.spawn(async move |this, cx| {
            let mut played = false;
            while let Ok((frame, ms)) = rx.recv().await {
                played = true;
                let alive = this.update(cx, |this, cx| {
                    let preview = &mut this.preview;
                    if preview.version != version {
                        preview.stale.push(frame);
                        return;
                    }
                    if let Some(old) = preview.frame.replace(frame) {
                        preview.stale.push(old);
                    }
                    preview.still = None;
                    preview.resampling = None;
                    if let Some(shown) = preview.shown.take() {
                        preview.stale.push(shown.image);
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
                // Forget the paints of the previous frame: the frame just set paints on the next one. While the window
                // paints nothing (in the tray or minimized), the frame waits to be shown, then shows for its delay.
                while painted.try_recv().is_ok() {}
                if painted.recv().await.is_err() {
                    return;
                }
                cx.background_executor().timer(std::time::Duration::from_millis(ms as u64)).await;
            }
            if !played {
                let _ = this.update(cx, |this, cx| {
                    if this.preview.version == version {
                        this.decode_still(path, version, cx);
                    }
                });
            }
        }));
    }

    /// Follows the pointer while the pane is resized (`OnImagePreviewResizerDragDelta`), storing the size as it goes.
    pub(super) fn preview_resize_drag(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = self.preview.drag else { return };
        if e.pressed_button != Some(MouseButton::Left) {
            self.end_preview_resize(cx);
            return;
        }
        let area = self.preview.area.unwrap_or_default();
        let config = &mut AppState::get_mut(cx).config;
        let changed = match config.image_preview_location {
            ImagePreviewLocation::Side => {
                let width = dragged_size(drag.size, f32::from(e.position.x - drag.start.x), MIN_WIDTH, area.0 as i32 - LIST_MIN_WIDTH);
                std::mem::replace(&mut config.image_preview_width, width) != width
            }
            ImagePreviewLocation::Bottom => {
                let height = dragged_size(drag.size, f32::from(e.position.y - drag.start.y), MIN_HEIGHT, area.1 as i32 - LIST_MIN_HEIGHT);
                std::mem::replace(&mut config.image_preview_height, height) != height
            }
        };
        if changed {
            cx.notify();
        }
    }

    pub(super) fn end_preview_resize(&mut self, cx: &mut Context<Self>) {
        if self.preview.drag.take().is_some() {
            cx.notify();
        }
    }

    /// The list view with the preview docked beside or below it (`DockPanel` in `ThumbnailPanel`).
    pub(super) fn list_with_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let visible = self.sync_preview(window, cx);
        let list = self.task_list_view(window, cx);
        let location = AppState::get(cx).config.image_preview_location;
        let bottom = location == ImagePreviewLocation::Bottom;
        let entity = cx.entity();
        let dragging = self.preview.drag.is_some();
        div()
            .size_full()
            .relative()
            .flex()
            .when(bottom, |d| d.flex_col())
            .child(div().flex_1().min_w_0().min_h_0().child(list))
            .when(visible, |d| d.child(self.preview_pane(location, cx)))
            // Measures the task area, for the pane's limits; and keeps the resize cursor while the handle is dragged
            // off it, as the `Thumb` that captures the pointer does.
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let area = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                        entity.update(cx, |this, cx| {
                            if this.preview.area != Some(area) {
                                this.preview.area = Some(area);
                                cx.notify();
                            }
                        });
                    },
                    move |_, _, window, _| {
                        if dragging {
                            window.set_window_cursor_style(if bottom { CursorStyle::ResizeUpDown } else { CursorStyle::ResizeLeftRight });
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
    }

    /// `Panel.image-preview`: the panel with its separator, the image on the checkered background with a rounded
    /// border 6px inside it, and the resize handle over the edge next to the list.
    fn preview_pane(&mut self, location: ImagePreviewLocation, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = Theme::get(cx).palette.clone();
        let bottom = location == ImagePreviewLocation::Bottom;
        let size = self.preview_pane_size(location, cx);
        let area = self.preview.area.unwrap_or_default();
        let (bw, bh) = image_box(location, size as f32, area);

        // The animation's frame, else the still image, `Uniform` and `DownOnly`, centred on whole device pixels.
        let shown = match (&self.preview.frame, &self.preview.shown, &self.preview.still) {
            (Some(frame), _, _) => {
                let s = frame.size(0);
                let fit = fit_down_only(s.width.0 as u32, s.height.0 as u32, bw, bh);
                Some((frame.clone(), fit))
            }
            // Fitted for the still image, so a stale resample stretches to the new size until the next one is ready.
            (None, Some(shown), Some(still)) => Some((shown.image.clone(), fit_down_only(still.width(), still.height(), bw, bh))),
            _ => None,
        };
        let entity = cx.entity();
        let image = shown.map(|(image, (fw, fh))| {
            let painted = self.preview.painted.clone();
            canvas(
                // The box's place in the window, which the image's rounding depends on.
                move |bounds, _, cx| {
                    let origin = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                    entity.update(cx, |this, cx| {
                        if this.preview.box_origin != Some(origin) {
                            this.preview.box_origin = Some(origin);
                            cx.notify();
                        }
                    });
                },
                move |bounds, _, window, _| {
                    let scale = window.scale_factor();
                    let (x, w) = snap(f32::from(bounds.origin.x), f32::from(bounds.size.width), fw, scale);
                    let (y, h) = snap(f32::from(bounds.origin.y), f32::from(bounds.size.height), fh, scale);
                    let target = Bounds::new(bounds.origin + point(px(x), px(y)), gpui::size(px(w), px(h)));
                    let _ = window.paint_image(target, target, Corners::default(), image.clone(), 0, false);
                    if let Some(painted) = &painted {
                        let _ = painted.try_send(());
                    }
                },
            )
            .absolute()
            .inset_0()
        });
        let has_image = self.preview.has_image();

        let frame = div()
            .id("image-preview")
            .size_full()
            .bg(hsla(p.background_panel))
            .border_color(hsla(p.separator))
            .map(|d| if bottom { d.scaled_border_t(1.0) } else { d.scaled_border_l(1.0) })
            .p(px(IMAGE_MARGIN))
            // `OnImagePreviewPointerPressed`: a press on the preview keeps the selection and the focus where they are,
            // and a left press opens the image. A right press's release still opens the menu of the task area.
            .on_any_mouse_down(cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                match e.button {
                    // `ShowImagesInViewer`. Once for a double-click: the viewer opens when its image has loaded, so a
                    // second press could still land here and open another. A press that only completes a double-click
                    // begun elsewhere (the pane appeared under the pointer) still opens it.
                    MouseButton::Left if this.preview.has_image() => {
                        let repeat = is_repeat_press(this.preview.previous_press_opened, e.click_count);
                        this.preview.press_opened = true;
                        if !repeat && let Some(path) = this.preview.path.clone() {
                            ClickCommand::ShowImages(path).run(cx);
                        }
                    }
                    MouseButton::Right => {
                        this.task_area_right_press = true;
                    }
                    _ => {}
                }
            }))
            .when(has_image, |d| {
                d.child(
                    div()
                        .size_full()
                        .relative()
                        .overflow_hidden()
                        .rounded(px(4.0))
                        .scaled_border(1.0)
                        .border_color(hsla(p.border))
                        .cursor_pointer()
                        .child(checkered(p.checker_base, p.checker_alt))
                        .children(image),
                )
            });

        let resizer = div()
            .id("image-preview-resizer")
            .absolute()
            .map(|d| {
                if bottom {
                    d.left_0().right_0().top(px(-RESIZER_SIZE / 2.0)).h(px(RESIZER_SIZE)).cursor_row_resize()
                } else {
                    d.top_0().bottom_0().left(px(-RESIZER_SIZE / 2.0)).w(px(RESIZER_SIZE)).cursor_col_resize()
                }
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.preview.drag = Some(ResizeDrag { start: e.position, size });
                }),
            );

        div()
            .relative()
            .flex_none()
            .map(|d| if bottom { d.w_full().h(px(size as f32)) } else { d.h_full().w(px(size as f32)) })
            .child(frame)
            .child(resizer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_core::TaskStatus;
    use sharex_uploaders::DataKind;

    fn task(path: Option<&str>) -> TaskItem {
        TaskItem::new(1, String::new(), path.map(PathBuf::from), DataKind::File, TaskStatus::Completed, None)
    }

    #[test]
    fn previews_the_first_selected_existing_image_in_the_list_view() {
        use ImagePreviewVisibility::*;
        let exists = |_: &Path| true;
        let image = task(Some("a.png"));
        assert_eq!(preview_path(Automatic, true, Some(&image), exists), Some(PathBuf::from("a.png")));
        assert_eq!(preview_path(Show, true, Some(&image), exists), Some(PathBuf::from("a.png")));
        // Hidden, the thumbnail view, nothing selected, a missing file, not an image, no file.
        assert_eq!(preview_path(Hide, true, Some(&image), exists), None);
        assert_eq!(preview_path(Automatic, false, Some(&image), exists), None);
        assert_eq!(preview_path(Automatic, true, None, exists), None);
        assert_eq!(preview_path(Automatic, true, Some(&image), |_| false), None);
        assert_eq!(preview_path(Automatic, true, Some(&task(Some("a.txt"))), exists), None);
        assert_eq!(preview_path(Automatic, true, Some(&task(Some(""))), exists), None);
        assert_eq!(preview_path(Automatic, true, Some(&task(None)), exists), None);
        // A task still uploading or one that failed shows its image file too.
        let mut failed = task(Some("b.jpg"));
        failed.status = TaskStatus::Failed;
        assert_eq!(preview_path(Automatic, true, Some(&failed), exists), Some(PathBuf::from("b.jpg")));
    }

    #[test]
    fn the_pane_shows_always_never_or_with_an_image() {
        use ImagePreviewVisibility::*;
        assert!(is_visible(Show, true, true, false));
        assert!(is_visible(Automatic, true, true, true));
        assert!(!is_visible(Automatic, true, true, false));
        assert!(!is_visible(Hide, true, true, true));
        // Not in the thumbnail view, nor over the hotkey tips of an empty list.
        assert!(!is_visible(Show, false, true, true));
        assert!(!is_visible(Show, true, false, false));
    }

    #[test]
    fn the_pane_keeps_room_for_the_list() {
        assert_eq!(pane_width(300, 800.0), 300);
        assert_eq!(pane_width(700, 800.0), 600);
        assert_eq!(pane_width(50, 800.0), 100);
        // A window too small for both gives the pane its minimum.
        assert_eq!(pane_width(300, 250.0), 100);
        assert_eq!(pane_width(300, 0.0), 100);
        // Truncated, as `(int)Bounds.Width`.
        assert_eq!(pane_width(1000, 500.9), 300);
        assert_eq!(pane_height(250, 600.0), 250);
        assert_eq!(pane_height(550, 600.0), 500);
        assert_eq!(pane_height(10, 600.0), 100);
        assert_eq!(pane_height(250, 150.0), 100);
    }

    #[test]
    fn dragging_the_handle_toward_the_list_grows_the_pane() {
        assert_eq!(dragged_size(300, -40.0, 100, 600), 340);
        assert_eq!(dragged_size(300, 40.0, 100, 600), 260);
        assert_eq!(dragged_size(300, 500.0, 100, 600), 100);
        assert_eq!(dragged_size(300, -500.0, 100, 600), 600);
        // With no room for the list, the minimum still holds.
        assert_eq!(dragged_size(300, -500.0, 100, 40), 100);
        assert_eq!(dragged_size(300, -0.6, 100, 600), 301);
    }

    #[test]
    fn the_image_box_is_inside_the_separator_margin_and_border() {
        assert_eq!(image_box(ImagePreviewLocation::Side, 300.0, (800.0, 400.0)), (285.0, 386.0));
        assert_eq!(image_box(ImagePreviewLocation::Bottom, 250.0, (800.0, 400.0)), (786.0, 235.0));
        assert_eq!(image_box(ImagePreviewLocation::Side, 10.0, (800.0, 5.0)), (0.0, 0.0));
    }

    #[test]
    fn images_fit_without_growing() {
        // Shrunk to fit, keeping the aspect ratio.
        assert_eq!(fit_down_only(1920, 1080, 285.0, 386.0), (285.0, 160.3125));
        assert_eq!(fit_down_only(1000, 2000, 285.0, 386.0), (193.0, 386.0));
        // A small image keeps its size.
        assert_eq!(fit_down_only(100, 50, 285.0, 386.0), (100.0, 50.0));
        assert_eq!(fit_down_only(0, 50, 285.0, 386.0), (0.0, 0.0));
        assert_eq!(fit_down_only(100, 50, 0.0, 0.0), (0.0, 0.0));
    }

    #[test]
    fn images_are_placed_on_whole_pixels_as_avalonia_rounds_them() {
        // Centred, with each edge's window position rounded half to even: measured on the C# app at 100%.
        assert_eq!(snap(599.0, 285.0, 200.0, 1.0), (43.0, 200.0));
        assert_eq!(snap(47.0, 657.0, 480.0, 1.0), (89.0, 480.0));
        assert_eq!(snap(429.0, 455.0, 48.0, 1.0), (203.0, 48.0));
        // The start rounds and the size follows it: 242.67 starts at 243 and its 626.67 pixels end at 869.67.
        assert_eq!(snap(47.0, 657.0, 178.125, 1.0), (239.0, 178.0));
        assert_eq!(snap(228.0, 656.0, 640.0 * 235.0 / 240.0, 1.0), (15.0, 627.0));
        // At 150% the edges go on device pixels.
        let (start, len) = snap(10.0, 100.0, 50.0, 1.5);
        assert_eq!((((10.0 + start) * 1.5).round(), (len * 1.5).round()), (52.0, 75.0));
    }

    #[test]
    fn only_the_press_after_the_one_that_opened_the_image_is_a_repeat() {
        assert!(!is_repeat_press(false, 1));
        assert!(is_repeat_press(true, 2));
        assert!(is_repeat_press(true, 3));
        // The first press of the double-click was on a list row: the pane's press opens the image.
        assert!(!is_repeat_press(false, 2));
        // A new click after one that opened the image opens it again.
        assert!(!is_repeat_press(true, 1));
    }

    #[test]
    fn the_still_image_is_resampled_to_the_pixels_it_covers() {
        assert_eq!(resample_size(1920, 1080, (285.0, 160.0), 1.0), (285, 160));
        assert_eq!(resample_size(1920, 1080, (285.0, 160.0), 1.5), (428, 240));
        // Never larger than the image: at 200% a small image is stretched, not resampled up.
        assert_eq!(resample_size(100, 50, (100.0, 50.0), 2.0), (100, 50));
        assert_eq!(resample_size(100, 50, (0.0, 0.0), 1.0), (1, 1));
    }
}
