//! The Animated GIF trimmer (`ShareX.Tools/Tools/AnimatedGifTrimmer`: `AnimatedGifTrimmerWindow.axaml`,
//! `AnimatedGifTrimmerViewModel`, `AnimatedGifTrimmerTimeline`, `AnimatedGifTrimmerCropOverlay`,
//! `TaskHelpers.OpenAnimatedGifTrimmer`): a GIF with its frame preview and crop box, the transport, the timeline, the
//! start and end, the output size, and the export, lossless or re-encoded. The GIF work is
//! `sharex_tools::animated_gif_trimmer` (no FFmpeg); frames render off the UI thread.
//!
//! Timeline keys: Left and Right step a frame (Shift ten), Home and End go to the selection's ends, I and O set them,
//! Space plays or pauses, comma and period step a frame.

use sharex_ui::fonts::TextFont as _;
use crate::tool_style::{section_heading, tool_panel};
use crate::trimmer_timeline::{self, Cell, Drag, TimelineHost, TimelineModel};
use crate::video_thumbnailer_window::row_label;
use sharex_ui::tooltip::TooltipExt as _;

use gpui::component::input::{Input, InputEvent, InputState};
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, size, AnyElement, App, AppContext, Bounds, Context, Corners, DispatchPhase, Edges, Entity,
    ExternalPaths, FocusHandle, FontWeight, Hitbox, HitboxBehavior, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Render, RenderImage, SharedString, StatefulInteractiveElement, Styled, Subscription,
    TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use sharex_core::settings::TaskSettings;
use sharex_icons::app as i;
use sharex_l10n::{tools as t, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_tools::animated_gif_trimmer::{self as gif, GifExportOutcome, GifTrimmerDocument, GifTrimmerError, GifTrimmerState};
use sharex_ui::controls::{button_icon, ButtonContent};
use sharex_ui::{dialog, fields, hsla, icon, Theme};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use sharex_ui::text_undo::SetText as _;

/// `TaskHelpers.OpenAnimatedGifTrimmer(inputFilePath, taskSettings)`: a new window, loading `file` when given.
pub fn show(file: Option<PathBuf>, task: TaskSettings, cx: &mut App) {
    // Width 900, Height 720, MinWidth 760, MinHeight 620, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(900.0), px(720.0)), cx);
    let title = SharedString::from(tr(t::AnimatedGifTrimmer_Title));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(760.0), px(620.0))),
        is_resizable: true,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|cx| {
            let mut view = GifTrimmerWindow::new(task, window, cx);
            if let Some(file) = file {
                view.load(file, window, cx);
            }
            view
        })
    });
    sharex_ui::open_detached(opened, "Animated GIF trimmer", cx);
}

/// A 40-wide button with an icon (`Width="40"` and an `IconPresenter`).
fn icon_button(id: &'static str, key: &'static str, tip: &'static str, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    sharex_ui::a11y::name(dialog::button_for(id, ButtonContent::TextBlock, enabled, p), tip)
        .w(px(40.0))
        .flex_none()
        .child(button_icon(key, 13.0, false, enabled, p))
        .button_tip_if_enabled(enabled, tip)
}

/// The words for a trimmer error, localized when it is one of the trimmer's own.
fn error_text(e: &anyhow::Error) -> String {
    match e.downcast_ref::<GifTrimmerError>() {
        Some(GifTrimmerError::InvalidGif) => tr(t::AnimatedGifTrimmer_InvalidGif).to_owned(),
        Some(GifTrimmerError::UnsupportedGif) => tr(t::AnimatedGifTrimmer_UnsupportedGif).to_owned(),
        Some(GifTrimmerError::SourceOverwrite) => tr(t::AnimatedGifTrimmer_SourceOverwrite).to_owned(),
        Some(GifTrimmerError::OutputExtension) => tr(t::AnimatedGifTrimmer_OutputExtension).to_owned(),
        Some(GifTrimmerError::UseReencode) => tr(t::AnimatedGifTrimmer_UseReencode).to_owned(),
        None => format!("{e:#}"),
    }
}

/// An RGBA frame as GPUI's BGRA image.
fn to_render_image(image: image::RgbaImage) -> (Arc<RenderImage>, (u32, u32)) {
    let size = image.dimensions();
    (sharex_ui::to_render_image(image), size)
}

/// When frame boundary `index` is, in seconds; the end of the GIF past its last frame.
fn time_of(document: &GifTrimmerDocument, index: usize) -> f64 {
    if index >= document.frame_count() { document.duration() } else { document.frame_start(index) }
}

// ---------------------------------------------------------------------------------------------------------------
// The crop box (`AnimatedGifTrimmerCropOverlay`)
// ---------------------------------------------------------------------------------------------------------------

const HANDLE_SIZE: f32 = 8.0;
const GRIP_DISTANCE: f32 = 8.0;

/// What a press on the preview drags (`Edges`): edges and corners, the box, or a new box.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) struct CropGrip {
    pub left: bool,
    pub top: bool,
    pub right: bool,
    pub bottom: bool,
    pub moving: bool,
    pub new: bool,
}

/// A rectangle in view pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ViewRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl ViewRect {
    fn right(&self) -> f32 {
        self.x + self.w
    }
    fn bottom(&self) -> f32 {
        self.y + self.h
    }
    fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.right() && y >= self.y && y <= self.bottom()
    }
    fn inflate(&self, d: f32) -> ViewRect {
        ViewRect { x: self.x - d, y: self.y - d, w: self.w + 2.0 * d, h: self.h + 2.0 * d }
    }
}

/// `ImageBounds`: the GIF in an area of `area` (`Stretch="Uniform" StretchDirection="DownOnly"`, centred), and its scale.
pub(crate) fn image_bounds(area: (f32, f32), source: (u32, u32)) -> (ViewRect, f32) {
    if source.0 == 0 || source.1 == 0 {
        return (ViewRect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 }, 1.0);
    }
    let scale = 1f32.min((area.0 / source.0 as f32).min(area.1 / source.1 as f32));
    let (w, h) = (source.0 as f32 * scale, source.1 as f32 * scale);
    (ViewRect { x: (area.0 - w) / 2.0, y: (area.1 - h) / 2.0, w, h }, scale)
}

/// `ToView`.
fn crop_to_view(crop: gif::CropRect, image: ViewRect, scale: f32) -> ViewRect {
    ViewRect { x: image.x + crop.x as f32 * scale, y: image.y + crop.y as f32 * scale, w: crop.width as f32 * scale, h: crop.height as f32 * scale }
}

/// `EdgesAt`: what a press at `x, y` grabs.
pub(crate) fn grip_at(x: f32, y: f32, image: ViewRect, crop: ViewRect) -> Option<CropGrip> {
    if !image.inflate(GRIP_DISTANCE).contains(x, y) {
        return None;
    }
    let inside_y = y >= crop.y - GRIP_DISTANCE && y <= crop.bottom() + GRIP_DISTANCE;
    let inside_x = x >= crop.x - GRIP_DISTANCE && x <= crop.right() + GRIP_DISTANCE;
    let mut g = CropGrip::default();
    if inside_y && (x - crop.x).abs() <= GRIP_DISTANCE {
        g.left = true;
    } else if inside_y && (x - crop.right()).abs() <= GRIP_DISTANCE {
        g.right = true;
    }
    if inside_x && (y - crop.y).abs() <= GRIP_DISTANCE {
        g.top = true;
    } else if inside_x && (y - crop.bottom()).abs() <= GRIP_DISTANCE {
        g.bottom = true;
    }
    if g == CropGrip::default() {
        if crop.contains(x, y) {
            g.moving = true;
        } else {
            g.new = true;
        }
    }
    Some(g)
}

/// `OnPointerMoved` while dragging: the box from the press (`start`, `original`) to `current`, both in GIF pixels,
/// as edges (`left, top, right, bottom`), or `None` when it has no area.
pub(crate) fn dragged_crop(grip: CropGrip, start: (f64, f64), current: (f64, f64), original: gif::CropRect, source: (u32, u32)) -> Option<(i64, i64, i64, i64)> {
    let (x, y) = (current.0.round() as i64, current.1.round() as i64);
    let (mut l, mut t, mut r, mut b) = (original.x as i64, original.y as i64, original.right() as i64, original.bottom() as i64);
    if grip.new {
        let (sx, sy) = (start.0.round() as i64, start.1.round() as i64);
        (l, t, r, b) = (sx.min(x), sy.min(y), sx.max(x), sy.max(y));
    } else if grip.moving {
        let dx = ((current.0 - start.0).round() as i64).clamp(-l, source.0 as i64 - r);
        let dy = ((current.1 - start.1).round() as i64).clamp(-t, source.1 as i64 - b);
        (l, t, r, b) = (l + dx, t + dy, r + dx, b + dy);
    } else {
        if grip.left {
            l = x.min(r - 1);
        }
        if grip.right {
            r = x.max(l + 1);
        }
        if grip.top {
            t = y.min(b - 1);
        }
        if grip.bottom {
            b = y.max(t + 1);
        }
    }
    (r - l >= 1 && b - t >= 1).then_some((l, t, r, b))
}

/// A crop drag in progress.
#[derive(Clone, Copy)]
struct CropDrag {
    grip: CropGrip,
    start: (f64, f64),
    original: gif::CropRect,
}

// ---------------------------------------------------------------------------------------------------------------
// The window
// ---------------------------------------------------------------------------------------------------------------

pub struct GifTrimmerWindow {
    task: TaskSettings,
    document: Option<Arc<GifTrimmerDocument>>,
    state: Option<GifTrimmerState>,
    input: Option<PathBuf>,
    output: Option<PathBuf>,
    loading: bool,
    exporting: bool,
    progress: f64,
    playing: bool,
    /// Bumped by each play and stop, so an old playback timer ends.
    play_generation: u64,
    preview: Option<(Arc<RenderImage>, (u32, u32))>,
    /// Previews replaced off the window, dropped from the atlas when it next draws.
    stale_previews: Vec<Arc<RenderImage>>,
    /// The newest preview asked for; older renders that finish later are dropped.
    preview_version: Arc<AtomicU64>,
    thumbnails: Vec<Cell>,
    load_cancel: Option<Arc<AtomicBool>>,
    export_cancel: Option<Arc<AtomicBool>>,
    drag: Option<Drag>,
    crop_drag: Option<CropDrag>,
    start_text: Entity<InputState>,
    end_text: Entity<InputState>,
    width_text: Entity<InputState>,
    height_text: Entity<InputState>,
    timeline_focus: FocusHandle,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

/// Which text field an event came from.
#[derive(Clone, Copy)]
enum Field {
    Start,
    End,
    Width,
    Height,
}

impl GifTrimmerWindow {
    fn new(task: TaskSettings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let make = |window: &mut Window, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx));
        let (start_text, end_text, width_text, height_text) = (make(window, cx), make(window, cx), make(window, cx), make(window, cx));
        sharex_ui::text_undo::number_box(&width_text, cx);
        sharex_ui::text_undo::number_box(&height_text, cx);
        let subscriptions = [(&start_text, Field::Start), (&end_text, Field::End), (&width_text, Field::Width), (&height_text, Field::Height)]
            .into_iter()
            .map(|(state, field)| {
                cx.subscribe_in(state, window, move |this: &mut Self, state, e: &InputEvent, window, cx| {
                    if matches!(e, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                        let text = state.read(cx).value().to_string();
                        this.field_entered(field, &text, window, cx);
                    }
                })
            })
            .collect();
        let mut view = Self {
            task,
            document: None,
            state: None,
            input: None,
            output: None,
            loading: false,
            exporting: false,
            progress: 0.0,
            playing: false,
            play_generation: 0,
            preview: None,
            stale_previews: Vec::new(),
            preview_version: Arc::new(AtomicU64::new(0)),
            thumbnails: Vec::new(),
            load_cancel: None,
            export_cancel: None,
            drag: None,
            crop_drag: None,
            start_text,
            end_text,
            width_text,
            height_text,
            timeline_focus: cx.focus_handle(),
            focus: sharex_ui::focus::initial_focus(window, cx),
            _subscriptions: subscriptions,
        };
        view.sync_fields(window, cx);
        view
    }

    fn has_gif(&self) -> bool {
        self.state.is_some()
    }

    /// `CanEdit`.
    fn can_edit(&self) -> bool {
        self.has_gif() && !self.exporting
    }

    /// `CanBrowse`.
    fn can_browse(&self) -> bool {
        !self.exporting
    }

    /// `CanPlay`.
    fn can_play(&self) -> bool {
        self.can_edit() && self.state.as_ref().is_some_and(GifTrimmerState::can_play)
    }

    /// The start, end and size fields show the state (their `OneWay` bindings).
    fn sync_fields(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (start, end, (w, h)) = match (&self.document, &self.state) {
            (Some(d), Some(s)) => (time_of(d, s.start()), time_of(d, s.end()), s.output_size()),
            _ => (0.0, 0.0, (0, 0)),
        };
        let texts = [
            (self.start_text.clone(), gif::format_time(start)),
            (self.end_text.clone(), gif::format_time(end)),
            (self.width_text.clone(), if w > 0 { w.to_string() } else { String::new() }),
            (self.height_text.clone(), if h > 0 { h.to_string() } else { String::new() }),
        ];
        for (state, text) in texts {
            state.set_text_if_changed(text, window, cx);
        }
    }

    fn field_entered(&mut self, field: Field, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.can_edit()
            && let (Some(d), Some(s)) = (self.document.clone(), self.state.as_mut())
        {
            let moved = match field {
                Field::Start => s.set_start_time(&d, text),
                Field::End => s.set_end_time(&d, text),
                Field::Width => {
                    if let Some(v) = text.trim().parse::<u32>().ok().filter(|v| (1..=gif::MAX_OUTPUT_DIMENSION).contains(v)) {
                        s.set_output_width(v);
                    }
                    false
                }
                Field::Height => {
                    if let Some(v) = text.trim().parse::<u32>().ok().filter(|v| (1..=gif::MAX_OUTPUT_DIMENSION).contains(v)) {
                        s.set_output_height(v);
                    }
                    false
                }
            };
            if moved {
                self.refresh_preview(cx);
            }
        }
        self.sync_fields(window, cx);
        cx.notify();
    }

    /// Runs `f` on the state; a playhead that moved shows its frame.
    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>, f: impl FnOnce(&mut GifTrimmerState, &GifTrimmerDocument) -> bool) {
        if !self.can_edit() {
            return;
        }
        let (Some(d), Some(s)) = (self.document.clone(), self.state.as_mut()) else { return };
        if f(s, &d) {
            self.refresh_preview(cx);
        }
        self.sync_fields(window, cx);
        cx.notify();
    }

    /// `LoadInputAsync`: the GIF opens off the UI thread, then its first frame at full size, then the filmstrip.
    fn load(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_browse() {
            return;
        }
        if let Some(c) = self.load_cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        self.stop_playback();
        self.clear(window);
        self.input = Some(path.clone());
        self.output = None;
        self.loading = true;
        self.sync_fields(window, cx);
        cx.notify();
        let cancel = Arc::new(AtomicBool::new(false));
        self.load_cancel = Some(cancel.clone());
        let worker = cancel.clone();
        let opened = sharex_ui::large_stack::spawn_fallible("gif-trimmer-open", move || {
            let document = Arc::new(GifTrimmerDocument::open(&path)?);
            let first = document.render_frame(0, u32::MAX, &|| worker.load(Ordering::Relaxed))?;
            anyhow::Ok((document, first))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = opened.await;
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let document = match result {
                Ok((document, first)) => {
                    let ok = this.update_in(cx, |this, window, cx| {
                        this.state = Some(GifTrimmerState::new(&document));
                        this.document = Some(document.clone());
                        this.preview = first.map(to_render_image);
                        this.sync_fields(window, cx);
                        cx.notify();
                    });
                    if ok.is_err() {
                        return;
                    }
                    document
                }
                Err(e) => {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.loading = false;
                        this.load_cancel = None;
                        this.clear(window);
                        this.show_error(error_text(&e), window, cx);
                        cx.notify();
                    });
                    return;
                }
            };
            // The filmstrip, one frame at a time so it fills in as it renders.
            for index in document.thumbnail_frames() {
                let (d, c) = (document.clone(), cancel.clone());
                let frame = sharex_ui::large_stack::spawn_fallible("gif-trimmer-thumb", move || {
                    d.render_frame(index, gif::THUMBNAIL_MAX_DIMENSION, &|| c.load(Ordering::Relaxed))
                })
                .await;
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                match frame {
                    Ok(Some(image)) => {
                        let (image, size) = to_render_image(image);
                        let _ = this.update(cx, |this, cx| {
                            this.thumbnails.push(Cell { image, size });
                            cx.notify();
                        });
                    }
                    Ok(None) => return,
                    Err(e) => log::debug!("a filmstrip frame failed: {e:#}"),
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                this.load_cancel = None;
                cx.notify();
            });
        })
        .detach();
    }

    /// `ClearDocument`.
    fn clear(&mut self, window: &mut Window) {
        // A frame of the old GIF that is still being made is not shown under the new one.
        self.preview_version.fetch_add(1, Ordering::Relaxed);
        self.document = None;
        self.state = None;
        if let Some((old, _)) = self.preview.take() {
            let _ = window.drop_image(old);
        }
        for cell in self.thumbnails.drain(..) {
            let _ = window.drop_image(cell.image);
        }
        for old in self.stale_previews.drain(..) {
            let _ = window.drop_image(old);
        }
        self.drag = None;
        self.crop_drag = None;
    }

    /// `RefreshPreviewAsync`: the playhead's frame at full size, off the UI thread; a newer request wins.
    fn refresh_preview(&mut self, cx: &mut Context<Self>) {
        let (Some(document), Some(state)) = (self.document.clone(), self.state.as_ref()) else { return };
        let index = state.position();
        let version = self.preview_version.fetch_add(1, Ordering::Relaxed) + 1;
        let latest = self.preview_version.clone();
        let render_latest = latest.clone();
        let work = sharex_ui::large_stack::spawn_fallible("gif-trimmer-frame", move || {
            document.render_frame(index, u32::MAX, &|| render_latest.load(Ordering::Relaxed) != version)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            if latest.load(Ordering::Relaxed) != version {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Some(image)) => {
                        if let Some((old, _)) = this.preview.replace(to_render_image(image)) {
                            this.stale_previews.push(old);
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        log::warn!("a GIF frame failed: {e:#}");
                        this.stop_playback();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `ShowErrorRequested`: a message box over this window, after the frame that found the error.
    fn show_error(&self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        cx.defer_in(window, move |_, window, cx| {
            let mb = crate::message_box::MessageBox::new(text, tr(t::AnimatedGifTrimmer_Title).to_owned(), crate::message_box::Buttons::Ok)
                .icon(crate::message_box::Icon::Error);
            crate::message_box::show_over(Some(window.window_handle()), mb, |_, _, _| {}, cx);
        });
    }

    /// `BrowseAsync`.
    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_browse() {
            return;
        }
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::file().file_types(crate::picker_types::gif_trimmer_types()).title(tr(t::AnimatedGifTrimmer_Open)), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else { return };
            if let Some(path) = paths.into_iter().next() {
                let _ = this.update_in(cx, |this, window, cx| this.load(path, window, cx));
            }
        })
        .detach();
    }

    fn stop_playback(&mut self) {
        self.playing = false;
        self.play_generation += 1;
    }

    /// `TogglePlayAsync`, `ScheduleNextFrame` and `OnPlayTimerTick`: each frame shows for its own delay.
    fn toggle_play(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_play() {
            return;
        }
        if self.playing {
            self.stop_playback();
            cx.notify();
            return;
        }
        self.edit(window, cx, |s, _| s.start_playback());
        if !self.can_play() {
            return;
        }
        self.playing = true;
        self.play_generation += 1;
        let generation = self.play_generation;
        cx.spawn(async move |this, cx| {
            loop {
                let delay = this.update(cx, |this, _| {
                    let (Some(d), Some(s)) = (&this.document, &this.state) else { return None };
                    (this.playing && this.play_generation == generation).then(|| s.playback_delay_centiseconds(d))
                });
                let Ok(Some(delay)) = delay else { return };
                cx.background_executor().timer(Duration::from_millis(delay.max(1) * 10)).await;
                let go_on = this.update(cx, |this, cx| {
                    if !this.playing || this.play_generation != generation {
                        return false;
                    }
                    let advanced = this.state.as_mut().is_some_and(GifTrimmerState::advance_playback);
                    if advanced {
                        this.refresh_preview(cx);
                    } else {
                        this.stop_playback();
                    }
                    cx.notify();
                    advanced
                });
                if !matches!(go_on, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// `ExportAsync`: where to save, then the export off the UI thread with its progress.
    fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(document), Some(state), Some(input)) = (self.document.clone(), self.state.as_ref(), self.input.clone()) else { return };
        if !self.can_edit() {
            return;
        }
        let request = match state.export_request(&document) {
            None => return,
            Some(Err(e)) => return self.show_error(error_text(&anyhow::Error::new(e)), window, cx),
            Some(Ok(request)) => request,
        };
        let dir = input.parent().map(Path::to_path_buf).unwrap_or_default();
        let receiver = sharex_ui::save_dialog::prompt_for_new_path(&dir, Some(&gif::default_output_file_name(&input)), &[sharex_ui::save_dialog::FileType::new(tr(t::AnimatedGifTrimmer_GifFiles), &["gif"])], cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(output))) = receiver.await else { return };
            let cancel = Arc::new(AtomicBool::new(false));
            let started = this.update(cx, |this, cx| {
                this.stop_playback();
                this.exporting = true;
                this.progress = 0.0;
                this.export_cancel = Some(cancel.clone());
                cx.notify();
            });
            if started.is_err() {
                return;
            }
            let (tx, rx) = async_channel::unbounded::<f64>();
            let (worker, target) = (cancel.clone(), output.clone());
            let work = sharex_ui::large_stack::spawn_fallible("gif-trimmer-export", move || {
                document.export(&target, &request, &mut |p| {
                    let _ = tx.try_send(p);
                }, &|| worker.load(Ordering::Relaxed))
            });
            let progress_view = this.clone();
            cx.spawn(async move |cx| {
                while let Ok(p) = rx.recv().await {
                    let _ = progress_view.update(cx, |this, cx| {
                        if this.exporting {
                            this.progress = this.progress.max(p.clamp(0.0, 100.0));
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.exporting = false;
                this.export_cancel = None;
                match result {
                    Ok(GifExportOutcome::Saved) => {
                        this.output = Some(output);
                        if let Some(s) = this.state.as_mut() {
                            s.reset_crop();
                        }
                        this.progress = 100.0;
                        crate::sound::play(sharex_core::NotificationSound::ActionCompleted, &this.task);
                    }
                    Ok(GifExportOutcome::NeedsReencode) => {
                        this.progress = 0.0;
                        this.show_error(tr(t::AnimatedGifTrimmer_UseReencode).to_owned(), window, cx);
                    }
                    Ok(GifExportOutcome::Cancelled) => this.progress = 0.0,
                    Err(e) => {
                        this.progress = 0.0;
                        log::warn!("trimming a GIF failed: {e:#}");
                        if !cancel.load(Ordering::Relaxed) {
                            this.show_error(error_text(&e), window, cx);
                        }
                    }
                }
                this.sync_fields(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// `AnimatedGifTrimmerTimeline.OnKeyDown`.
    fn timeline_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_edit() {
            return;
        }
        let step = if e.keystroke.modifiers.shift { 10 } else { 1 };
        match e.keystroke.key.as_str() {
            "left" => self.edit(window, cx, |s, _| s.step(-step)),
            "right" => self.edit(window, cx, |s, _| s.step(step)),
            "home" => self.edit(window, cx, |s, _| s.seek_to_start()),
            "end" => self.edit(window, cx, |s, _| s.seek_to_end()),
            "i" => self.edit(window, cx, |s, _| s.set_start_here()),
            "o" => self.edit(window, cx, |s, _| s.set_end_here()),
            "space" => self.toggle_play(window, cx),
            "," => self.edit(window, cx, |s, _| s.step(-1)),
            "." => self.edit(window, cx, |s, _| s.step(1)),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The preview with the crop box over it (`AnimatedGifTrimmerCropOverlay`).
    fn preview(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let frame = self.preview.clone();
        let source = self.document.as_ref().map_or((0, 0), |d| (d.width(), d.height()));
        let crop = self.state.as_ref().map(GifTrimmerState::crop);
        let editable = self.can_edit();
        let accent = p.accent_start;
        let halo = if sharex_theme::accent::contrast_ratio(accent, Rgba8::BLACK) >= sharex_theme::accent::contrast_ratio(accent, Rgba8::WHITE) {
            Rgba8::BLACK
        } else {
            Rgba8::WHITE
        };
        let view = cx.entity().downgrade();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds: Bounds<Pixels>, hitbox: Hitbox, window, _| {
                let o = bounds.origin;
                let area = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                let (image, scale) = image_bounds(area, source);
                let at = |r: ViewRect| Bounds::new(point(o.x + px(r.x), o.y + px(r.y)), size(px(r.w.max(0.0)), px(r.h.max(0.0))));
                if let Some((img, _)) = &frame {
                    let b = at(image);
                    let _ = window.paint_image(b, b, Corners::default(), img.clone(), 0, false);
                }
                let Some(crop) = crop else { return };
                let c = crop_to_view(crop, image, scale);
                let fill = |r: ViewRect, color: Rgba8| gpui::fill(at(r), hsla(color));
                let shade = Rgba8::argb(0x96000000);
                window.paint_quad(fill(ViewRect { x: image.x, y: image.y, w: image.w, h: c.y - image.y }, shade));
                window.paint_quad(fill(ViewRect { x: image.x, y: c.bottom(), w: image.w, h: image.bottom() - c.bottom() }, shade));
                window.paint_quad(fill(ViewRect { x: image.x, y: c.y, w: c.x - image.x, h: c.h }, shade));
                window.paint_quad(fill(ViewRect { x: c.right(), y: c.y, w: image.right() - c.right(), h: c.h }, shade));
                // The frame, deflated by 1: a 3px halo pen, then the 1.5px accent pen, centred on it.
                let f = ViewRect { x: c.x + 1.0, y: c.y + 1.0, w: c.w - 2.0, h: c.h - 2.0 };
                let border = |r: ViewRect, d: f32, wdt: f32, color: Rgba8| {
                    gpui::quad(at(ViewRect { x: r.x - d, y: r.y - d, w: r.w + 2.0 * d, h: r.h + 2.0 * d }), Corners::default(), gpui::transparent_black(), Edges::all(px(wdt)), hsla(color), gpui::BorderStyle::Solid)
                };
                window.paint_quad(border(f, 1.5, 3.0, halo));
                window.paint_quad(border(f, 0.75, 1.5, accent));
                if editable {
                    for (hy, hx) in [f.y, f.y + f.h / 2.0, f.bottom()].into_iter().flat_map(|y| [(y, f.x), (y, f.x + f.w / 2.0), (y, f.right())]) {
                        if hx == f.x + f.w / 2.0 && hy == f.y + f.h / 2.0 {
                            continue;
                        }
                        let r = ViewRect { x: hx - HANDLE_SIZE / 2.0 - 0.5, y: hy - HANDLE_SIZE / 2.0 - 0.5, w: HANDLE_SIZE + 1.0, h: HANDLE_SIZE + 1.0 };
                        window.paint_quad(gpui::quad(at(r), Corners::default(), hsla(accent), Edges::all(px(1.0)), hsla(halo), gpui::BorderStyle::Solid));
                    }
                }
                // The pointer handling: the drag goes on outside the preview.
                if !editable {
                    return;
                }
                let local = move |pos: gpui::Point<Pixels>| (f32::from(pos.x - o.x), f32::from(pos.y - o.y));
                let to_source = move |(x, y): (f32, f32)| {
                    (((x - image.x) / scale).clamp(0.0, source.0 as f32) as f64, ((y - image.y) / scale).clamp(0.0, source.1 as f32) as f64)
                };
                let (down_view, hb) = (view.clone(), hitbox.clone());
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || e.button != MouseButton::Left || !hb.is_hovered(window) {
                        return;
                    }
                    let point = local(e.position);
                    let Some(grip) = grip_at(point.0, point.1, image, c) else { return };
                    let _ = down_view.update(cx, |this, _| this.crop_drag = Some(CropDrag { grip, start: to_source(point), original: crop }));
                    cx.stop_propagation();
                });
                let move_view = view.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let point = local(e.position);
                    let _ = move_view.update(cx, |this, cx| {
                        let Some(drag) = this.crop_drag else { return };
                        if e.pressed_button != Some(MouseButton::Left) || !this.can_edit() {
                            this.crop_drag = None;
                            return;
                        }
                        if let (Some((l, t, r, b)), Some(s)) = (dragged_crop(drag.grip, drag.start, to_source(point), drag.original, source), this.state.as_mut()) {
                            s.set_crop(l, t, r, b);
                            this.sync_fields(window, cx);
                            cx.notify();
                        }
                    });
                });
                let up_view = view.clone();
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                        let _ = up_view.update(cx, |this, _| this.crop_drag = None);
                    }
                });
                // `CursorFor`: the cursor the grip under the pointer takes.
                if let Some(position) = Some(window.mouse_position())
                    && hitbox.is_hovered(window)
                {
                    let (x, y) = local(position);
                    if let Some(g) = grip_at(x, y, image, c) {
                        let style = match (g.left || g.right, g.top || g.bottom) {
                            (true, true) if (g.left && g.top) || (g.right && g.bottom) => gpui::CursorStyle::ResizeUpLeftDownRight,
                            (true, true) => gpui::CursorStyle::ResizeUpRightDownLeft,
                            (true, false) => gpui::CursorStyle::ResizeLeftRight,
                            (false, true) => gpui::CursorStyle::ResizeUpDown,
                            _ if g.moving => gpui::CursorStyle::ClosedHand,
                            _ => gpui::CursorStyle::Crosshair,
                        };
                        window.set_cursor_style(style, &hitbox);
                    }
                }
            },
        )
        .size_full()
        .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    /// A `NumericUpDown` of the output size: the text box and its up and down buttons.
    fn size_field(&self, id: &'static str, state: &Entity<InputState>, name: &'static str, height: bool, enabled: bool, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let step = |up: bool| {
            cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, window, cx| {
                if !this.can_edit() {
                    return;
                }
                if let Some(s) = this.state.as_mut() {
                    let (w, h) = s.output_size();
                    let v = if height { h } else { w };
                    let v = if up { v.saturating_add(1).min(gif::MAX_OUTPUT_DIMENSION) } else { v.saturating_sub(1).max(1) };
                    if height { s.set_output_height(v) } else { s.set_output_width(v) }
                }
                this.sync_fields(window, cx);
                cx.notify();
            })
        };
        let (step_up, step_down) = (step(true), step(false));
        // A button stops at its end of the range (`SetValidSpinDirection`).
        let value = self.state.as_ref().map(|s| s.output_size()).map(|(w, h)| if height { h } else { w });
        let (can_up, can_down) = (enabled && value.is_some_and(|v| v < gif::MAX_OUTPUT_DIMENSION), enabled && value.is_some_and(|v| v > 1));
        fields::text_box(p)
            .w(px(120.0))
            .flex_none()
            .h(px(40.0))
            .pr(px(0.0))
            .when(!enabled, |d| d.opacity(0.5))
            .child(div().flex_1().min_w_0().mr(px(8.0)).child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(state).appearance(false).px_0().disabled(!enabled), name).text_center(), state)))
            .child(
                sharex_ui::text_menu::keeps_press(div().h_full().flex())
                    .child(sharex_ui::form::spin_button(SharedString::from(format!("{id}-up")), true, can_up, p, step_up))
                    .child(sharex_ui::form::spin_button(SharedString::from(format!("{id}-down")), false, can_down, p, step_down)),
            )
            .into_any_element()
    }

    fn time_field(&self, state: &Entity<InputState>, name: &'static str, enabled: bool, p: &Palette) -> AnyElement {
        fields::text_box_with(enabled, p)
            .flex_1()
            .min_w_0()
            .h(px(40.0))
            .when(!enabled, |d| d.opacity(0.5))
            .child(div().flex_1().min_w_0().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(state).appearance(false).px_0().disabled(!enabled), name).text_center(), state)))
            .into_any_element()
    }

    /// A trim mode `RadioButton`, its `TextBlock` Normal.
    fn mode_radio(&self, reencode: bool, label: &'static str, enabled: bool, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let checked = self.state.as_ref().is_some_and(|s| s.reencode() == reencode) || (self.state.is_none() && !reencode);
        let text = sharex_ui::form::radio_text(sharex_ui::form::RadioContent::TextBlock, enabled, p);
        sharex_ui::a11y::radio_button(div().id(("gtr-mode", reencode as usize)), label, checked)
            .group("gtr-mode")
            .min_h(px(32.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_color(hsla(text.rest))
            .font_weight(FontWeight::NORMAL)
            .when(!enabled, |d| d.opacity(0.5))
            .child(sharex_ui::form::radio_glyph(checked, "gtr-mode", p))
            .child(label)
            .when(enabled, |d| {
                d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(s) = this.state.as_mut() {
                        if reencode { s.set_reencode() } else { s.set_lossless() }
                    }
                    cx.notify();
                }))
            })
            .map(|d| sharex_ui::focus::tab_stop(d, enabled, p))
            .into_any_element()
    }
}

impl TimelineHost for GifTrimmerWindow {
    fn timeline_can_edit(&self) -> bool {
        self.can_edit()
    }

    fn timeline_drag(&self) -> Option<Drag> {
        self.drag
    }

    fn set_timeline_drag(&mut self, drag: Option<Drag>) {
        self.drag = drag;
    }

    /// `UpdatePosition`: `SetStart`, `SetEnd` or `Seek`.
    fn timeline_drag_to(&mut self, drag: Drag, seconds: f64, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(window, cx, |s, d| match drag {
            Drag::Start => s.set_start(d, seconds),
            Drag::End => s.set_end(d, seconds),
            Drag::Playhead => s.seek(d, seconds),
        });
    }
}

impl Render for GifTrimmerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        for old in self.stale_previews.drain(..) {
            let _ = window.drop_image(old);
        }
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let has_gif = self.has_gif();
        let can_edit = self.can_edit();
        let can_browse = self.can_browse();

        // The GIF and Open GIF.
        let path_text = self.input.as_ref().map_or_else(|| tr(t::AnimatedGifTrimmer_ChooseGif).to_owned(), |p| p.display().to_string());
        let open_label = tr(t::AnimatedGifTrimmer_Open);
        let open = sharex_ui::a11y::name(dialog::button_for("gtr-open", ButtonContent::TextBlock, can_browse, &p), open_label)
            .flex_none()
            .gap(px(8.0))
            .child(button_icon(i::FOLDER_OPEN, 13.0, false, can_browse, &p))
            .child(div().text_font(theme.font_family).child(open_label))
            .when(can_browse, |d| d.on_click(cx.listener(|this, _, w, cx| this.browse(w, cx))));
        let gif_panel = tool_panel(&p)
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(section_heading(tr(t::AnimatedGifTrimmer_Gif), &p).flex_none())
            .child(
                // `ToolTip.Tip="{Binding InputFilePath}"`: the whole path, once a file is open.
                div().id("gtr-path").flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).when_some(self.input.as_ref(), |d, path| d.tip(path.display().to_string())).child(path_text),
            )
            .child(open);

        // The preview, on the main background.
        let preview = div()
            .flex_1()
            .min_h_0()
            .relative()
            .rounded(px(4.0))
            .overflow_hidden()
            .bg(hsla(p.background_main))
            .child(div().absolute().inset_0().child(self.preview(&p, cx)))
            .when(!has_gif, |d| {
                d.flex()
                    .items_center()
                    .justify_center()
                    .child(div().flex().flex_col().items_center().gap(px(12.0)).child(icon(i::FILM, 36.0, p.text_secondary)).child(div().font_weight(FontWeight::NORMAL).child(tr(t::AnimatedGifTrimmer_ChooseGif))))
            });

        // The transport, the time and the frame.
        let (position, duration, frame_text, start, end) = match (&self.document, &self.state) {
            (Some(d), Some(s)) => (
                time_of(d, s.position()),
                d.duration(),
                tr(t::AnimatedGifTrimmer_Frame).replace("{0}", &(s.position() + 1).to_string()).replace("{1}", &d.frame_count().to_string()),
                time_of(d, s.start()),
                time_of(d, s.end()),
            ),
            _ => (0.0, 0.0, String::new(), 0.0, 0.0),
        };
        let can_play = self.can_play();
        let play_tip = if self.playing { tr(t::AnimatedGifTrimmer_Pause) } else { tr(t::AnimatedGifTrimmer_Play) };
        let transport = div()
            .mt(px(4.0))
            .flex()
            .justify_center()
            .items_center()
            .gap(px(16.0))
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(icon_button("gtr-back", i::STEP_BACK, tr(t::AnimatedGifTrimmer_PreviousFrame), can_edit, &p).when(can_edit, |d| d.on_click(cx.listener(|this, _, w, cx| this.edit(w, cx, |s, _| s.step(-1))))))
                    .child(icon_button("gtr-play", if self.playing { i::PAUSE } else { i::PLAY }, play_tip, can_play, &p).when(can_play, |d| d.on_click(cx.listener(|this, _, w, cx| this.toggle_play(w, cx)))))
                    .child(icon_button("gtr-forward", i::STEP_FORWARD, tr(t::AnimatedGifTrimmer_NextFrame), can_edit, &p).when(can_edit, |d| d.on_click(cx.listener(|this, _, w, cx| this.edit(w, cx, |s, _| s.step(1)))))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .font_weight(FontWeight::NORMAL)
                    .child(div().text_color(hsla(p.text)).child(gif::format_time(position)))
                    .child("/")
                    .child(gif::format_time(duration))
                    .child(frame_text),
            );

        // The progress: indeterminate while loading, the export's percentage while exporting. The grid keeps its row
        // spacing while it is hidden.
        let working = self.loading || self.exporting;
        let track = if p.is_dark() { Rgba8::argb(0x33FFFFFF) } else { Rgba8::argb(0x33000000) };
        let progress = if !working {
            div().h(px(0.0))
        } else {
            let bar = div().h(px(4.0)).w_full().rounded(px(2.0)).bg(hsla(track)).overflow_hidden().relative();
            if self.loading {
                use gpui::{relative, Animation, AnimationExt};
                bar.child(div().absolute().top_0().h_full().w(relative(0.4)).bg(sharex_ui::accent_gradient(&p)).with_animation(
                    "gtr-loading",
                    Animation::new(Duration::from_millis(1500)).repeat(),
                    |d, t| d.left(relative(-0.4 + 1.4 * t)),
                ))
            } else {
                bar.child(div().h_full().w(gpui::relative((self.progress / 100.0).clamp(0.0, 1.0) as f32)).bg(sharex_ui::accent_gradient(&p)))
            }
        };

        // Start, end, the selection's length and Reset.
        let field = |label: &'static str, input: AnyElement, button: gpui::Stateful<gpui::Div>| {
            div().flex_1().flex_basis(px(0.0)).min_w_0().flex().items_center().gap(px(8.0)).child(row_label(label, 0.0, &p).w_auto()).child(input).child(button)
        };
        let selection = div()
            .flex()
            .items_center()
            .gap(px(16.0))
            .child(field(
                tr(t::VideoTrimmer_Start),
                self.time_field(&self.start_text, tr(t::VideoTrimmer_Start), can_edit, &p),
                icon_button("gtr-set-start", i::ARROW_LEFT_TO_LINE, tr(t::VideoTrimmer_SetStart), can_edit, &p).when(can_edit, |d| d.on_click(cx.listener(|this, _, w, cx| this.edit(w, cx, |s, _| s.set_start_here())))),
            ))
            .child(field(
                tr(t::VideoTrimmer_End),
                self.time_field(&self.end_text, tr(t::VideoTrimmer_End), can_edit, &p),
                icon_button("gtr-set-end", i::ARROW_RIGHT_TO_LINE, tr(t::VideoTrimmer_SetEnd), can_edit, &p).when(can_edit, |d| d.on_click(cx.listener(|this, _, w, cx| this.edit(w, cx, |s, _| s.set_end_here())))),
            ))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(row_label(tr(t::VideoTrimmer_Duration), 0.0, &p).w_auto())
                    .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text)).child(gif::format_time(end - start))),
            )
            .child(icon_button("gtr-reset", i::RESET, tr(t::VideoTrimmer_Reset), can_edit, &p).when(can_edit, |d| d.on_click(cx.listener(|this, _, w, cx| this.edit(w, cx, |s, _| s.reset_selection())))));

        // The output size, Reset crop and the hint.
        let transformed = self.state.as_ref().is_some_and(GifTrimmerState::is_transformed) && can_edit;
        let size_row = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(row_label(tr(t::AnimatedGifTrimmer_Size), 0.0, &p).w_auto())
            .child(self.size_field("gtr-width", &self.width_text.clone(), tr(t::AnimatedGifTrimmer_Size), false, can_edit, &p, cx))
            .child(div().font_weight(FontWeight::NORMAL).child("×"))
            .child(self.size_field("gtr-height", &self.height_text.clone(), tr(t::AnimatedGifTrimmer_Size), true, can_edit, &p, cx))
            .child(icon_button("gtr-reset-crop", i::RESET, tr(t::AnimatedGifTrimmer_ResetCrop), transformed, &p).when(transformed, |d| {
                d.on_click(cx.listener(|this, _, w, cx| {
                    if let Some(s) = this.state.as_mut() {
                        s.reset_crop();
                    }
                    this.sync_fields(w, cx);
                    cx.notify();
                }))
            }))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(FontWeight::NORMAL).child(tr(t::AnimatedGifTrimmer_CropHint)));

        let timeline = trimmer_timeline::timeline(
            "gtr-timeline",
            tr(t::AnimatedGifTrimmer_Timeline),
            TimelineModel { loaded: has_gif, duration, start, end, position, cells: self.thumbnails.clone() },
            &self.timeline_focus,
            &p,
            |this: &mut Self, e, w, cx| this.timeline_key(e, w, cx),
            cx,
        );
        let editor = tool_panel(&p).flex_1().min_h_0().flex().flex_col().gap(px(8.0)).child(preview).child(transport).child(timeline).child(progress).child(selection).child(size_row);

        // The trim mode and the export.
        let can_trim = self.state.as_ref().is_some_and(GifTrimmerState::can_trim) && can_edit;
        let primary_enabled = self.exporting || can_trim;
        let primary_label = if self.exporting { tr(t::VideoTrimmer_Cancel) } else { tr(t::AnimatedGifTrimmer_Export) };
        let primary = sharex_ui::a11y::name(dialog::button_for("gtr-export", ButtonContent::TextBlock, primary_enabled, &p), primary_label)
            .flex_none()
            .gap(px(8.0))
            .child(button_icon(if self.exporting { i::CLOSE } else { i::SCISSORS }, 13.0, false, primary_enabled, &p))
            .child(div().text_font(theme.font_family).child(primary_label))
            .when(primary_enabled, |d| {
                d.on_click(cx.listener(|this, _, w, cx| {
                    if this.exporting {
                        if let Some(c) = &this.export_cancel {
                            c.store(true, Ordering::Relaxed);
                        }
                    } else {
                        this.export(w, cx);
                    }
                }))
            });
        let has_output = self.output.is_some();
        let show_output = icon_button("gtr-show-output", i::FOLDER_OPEN, tr(t::VideoTrimmer_ShowOutput), has_output, &p).when(has_output, |d| {
            d.on_click(cx.listener(|this, _, _, _| {
                if let Some(output) = &this.output {
                    sharex_core::shell::show_in_explorer(output);
                }
            }))
        });
        let lossless_enabled = can_browse && self.state.as_ref().is_none_or(GifTrimmerState::can_use_lossless);
        let export_panel = tool_panel(&p)
            .flex()
            .items_center()
            .gap(px(16.0))
            .child(row_label(tr(t::VideoTrimmer_TrimMode), 0.0, &p).w_auto())
            .child(self.mode_radio(false, tr(t::AnimatedGifTrimmer_Lossless), lossless_enabled, &p, cx))
            .child(self.mode_radio(true, tr(t::AnimatedGifTrimmer_Reencode), can_browse, &p, cx))
            .child(div().flex_1().flex().justify_end().gap(px(8.0)).child(primary).child(show_output));

        div()
            .id("animated-gif-trimmer")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, w, cx| {
                if let Some(file) = paths.paths().first().cloned() {
                    this.load(file, w, cx);
                }
            }))
            .child(div().size_full().p(px(16.0)).flex().flex_col().gap(px(12.0)).child(gif_panel).child(editor).child(export_panel))
    }
}

impl Drop for GifTrimmerWindow {
    /// `Dispose`: the load, a preview and an export stop with the window.
    fn drop(&mut self) {
        for cancel in [&self.load_cancel, &self.export_cancel].into_iter().flatten() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.preview_version.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crop(x: u32, y: u32, w: u32, h: u32) -> gif::CropRect {
        gif::CropRect::new(x, y, w, h)
    }

    #[test]
    fn the_gif_shrinks_to_fit_but_never_grows() {
        let (r, s) = image_bounds((400.0, 300.0), (800, 300));
        assert_eq!((r, s), (ViewRect { x: 0.0, y: 75.0, w: 400.0, h: 150.0 }, 0.5));
        let (r, s) = image_bounds((400.0, 300.0), (100, 50));
        assert_eq!((r, s), (ViewRect { x: 150.0, y: 125.0, w: 100.0, h: 50.0 }, 1.0));
    }

    #[test]
    fn presses_grab_edges_the_box_or_a_new_box() {
        let image = ViewRect { x: 0.0, y: 0.0, w: 400.0, h: 300.0 };
        let c = ViewRect { x: 100.0, y: 100.0, w: 100.0, h: 100.0 };
        assert_eq!(grip_at(102.0, 150.0, image, c), Some(CropGrip { left: true, ..Default::default() }));
        assert_eq!(grip_at(198.0, 198.0, image, c), Some(CropGrip { right: true, bottom: true, ..Default::default() }));
        assert_eq!(grip_at(150.0, 150.0, image, c), Some(CropGrip { moving: true, ..Default::default() }));
        assert_eq!(grip_at(300.0, 250.0, image, c), Some(CropGrip { new: true, ..Default::default() }));
        assert_eq!(grip_at(500.0, 250.0, image, c), None);
    }

    #[test]
    fn drags_resize_move_and_draw_the_box() {
        let original = crop(10, 10, 20, 20);
        let src = (100, 80);
        // A new box from the press to the pointer, either way round.
        assert_eq!(dragged_crop(CropGrip { new: true, ..Default::default() }, (50.0, 40.0), (30.0, 60.0), original, src), Some((30, 40, 50, 60)));
        // Moving stays inside the GIF.
        assert_eq!(dragged_crop(CropGrip { moving: true, ..Default::default() }, (20.0, 20.0), (200.0, 0.0), original, src), Some((80, 0, 100, 20)));
        // An edge never passes the other one.
        assert_eq!(dragged_crop(CropGrip { left: true, ..Default::default() }, (10.0, 20.0), (90.0, 20.0), original, src), Some((29, 10, 30, 30)));
        // A click without a drag draws no box.
        assert_eq!(dragged_crop(CropGrip { new: true, ..Default::default() }, (50.0, 40.0), (50.0, 40.0), original, src), None);
    }
}
