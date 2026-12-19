//! The Video trimmer (`ShareX.Tools/Tools/VideoTrimmer/VideoTrimmerWindow.axaml`, `VideoTrimmerViewModel`,
//! `VideoTrimmerTimeline`, `TaskHelpers.OpenVideoTrimmer`): a video with its preview, the transport under it, a
//! filmstrip timeline with the selection handles and the playhead, the start and end times, and the export with a
//! lossless stream copy or an exact re-encode. Playback and the filmstrip are `sharex_media`; the export is FFmpeg
//! (`sharex_tools::video_trimmer`), found only when the export starts.
//!
//! Timeline keys: Left and Right move 0.1 s (Shift 1 s), Home and End go to the selection's ends, I and O set them,
//! Space plays or pauses, comma and period step a frame.

use sharex_ui::tooltip::TooltipExt as _;
use sharex_ui::fonts::TextFont as _;
use crate::tool_style::{section_heading, tool_panel};
use crate::trimmer_timeline::{self, Cell, Drag, TimelineHost, TimelineModel, CELLS};
use crate::video_thumbnailer_window::row_label;
use gpui::component::input::{Input, InputEvent, InputState};
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, size, AnyElement, App, AppContext, Bounds, Context, Corners, Entity, ExternalPaths,
    FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Render, RenderImage, SharedString,
    StatefulInteractiveElement, Styled, Subscription, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use sharex_core::settings::TaskSettings;
use sharex_icons::app as i;
use sharex_l10n::{tools as t, tr};
use sharex_media::{Frame, Player, Status};
use sharex_theme::{Palette, Rgba8};
use sharex_tools::video_trimmer::{self as trimmer, Outcome, TrimError};
use sharex_ui::controls::{button_icon, ButtonContent};
use sharex_ui::{dialog, fields, hsla, icon, Theme};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use sharex_ui::text_undo::SetText as _;

/// How often the window looks for a new frame or a change in the player.
const POLL: Duration = Duration::from_millis(8);
/// `TaskHelpers.OpenVideoTrimmer(taskSettings, inputFilePath)`: a new window, loading `file` when given.
pub fn show(file: Option<PathBuf>, task: TaskSettings, cx: &mut App) {
    // Width 900, Height 720, MinWidth 760, MinHeight 620, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(900.0), px(720.0)), cx);
    let title = SharedString::from(tr(t::VideoTrimmer_Title));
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
            let mut view = VideoTrimmerWindow::new(task, window, cx);
            if let Some(file) = file {
                view.load(file, window, cx);
            }
            view
        })
    });
    sharex_ui::open_detached(opened, "Video trimmer", cx);
}

/// `MinimumSelection`: a millisecond, or the whole video when it is shorter.
fn minimum_selection(duration: f64) -> f64 {
    0.001f64.min(duration)
}

/// `OnStartChanged`: within the video and at least the minimum before the end.
pub(crate) fn clamp_start(value: f64, end: f64, duration: f64) -> f64 {
    if value.is_finite() { value.clamp(0.0, (end - minimum_selection(duration)).max(0.0)) } else { 0.0 }
}

/// `OnEndChanged`: within the video and at least the minimum after the start.
pub(crate) fn clamp_end(value: f64, start: f64, duration: f64) -> f64 {
    let low = duration.min(start + minimum_selection(duration));
    if value.is_finite() { value.clamp(low, duration.max(low)) } else { duration }
}

/// `VideoTrimmer_PlaybackError` with the player's reason, shared with the Video player. The reference text names
/// Windows and its media components, which is right on Windows only: Linux and macOS play through FFmpeg, and elsewhere
/// there is no player yet (D129). The reason is a clause (`video playback is not available on this system yet`) after the text's
/// full stop, so it starts a sentence of its own.
pub(crate) fn playback_error(message: &str) -> String {
    let text = match std::env::consts::OS {
        "windows" => tr(t::VideoTrimmer_PlaybackError),
        "linux" | "macos" => tr(t::VideoTrimmer_PlaybackErrorFFmpeg),
        _ => tr(t::VideoTrimmer_PlaybackErrorOther),
    };
    text.replace("{0}", &sharex_core::text::sentence(message))
}

/// The words for an export that went wrong.
fn trim_message(e: &TrimError) -> String {
    match e {
        TrimError::SourceOverwrite => tr(t::VideoTrimmer_SourceOverwrite).to_owned(),
        TrimError::Extension(ext) => tr(t::VideoTrimmer_OutputExtension).replace("{0}", ext),
        TrimError::EmptyOutput => tr(t::VideoTrimmer_EmptyOutput).to_owned(),
        TrimError::Range | TrimError::Failed(_) => e.to_string(),
    }
}

fn to_image(frame: Frame) -> Option<(Arc<RenderImage>, (u32, u32))> {
    let (w, h) = (frame.width, frame.height);
    // The pixels are BGRA already, which is what `RenderImage` takes.
    let image = image::RgbaImage::from_raw(w, h, frame.bgra)?;
    Some((Arc::new(RenderImage::new([image::Frame::new(image)])), (w, h)))
}

#[derive(Clone)]
struct Thumbnail {
    image: Arc<RenderImage>,
    size: (u32, u32),
}

pub struct VideoTrimmerWindow {
    task: TaskSettings,
    player: Option<Player>,
    input: Option<PathBuf>,
    duration: f64,
    position: f64,
    start: f64,
    end: f64,
    playing: bool,
    status: String,
    output: Option<PathBuf>,
    precise: bool,
    loading: bool,
    exporting: bool,
    progress: f64,
    thumbnails: Vec<Thumbnail>,
    /// Stops the filmstrip of the video being loaded (`_loadCancellation`).
    load_cancel: Option<Arc<AtomicBool>>,
    export_cancel: Option<Arc<AtomicBool>>,
    frame: Option<(Arc<RenderImage>, (u32, u32))>,
    drag: Option<Drag>,
    /// The position shown is the player's (`PositionChanged`): while playing and after a frame step, not after a
    /// seek the window asked for, whose time it keeps exactly.
    follow_player: bool,
    start_text: Entity<InputState>,
    end_text: Entity<InputState>,
    timeline_focus: FocusHandle,
    focus: FocusHandle,
    /// The player's version as last drawn.
    drawn: u64,
    _subscriptions: Vec<Subscription>,
}

impl VideoTrimmerWindow {
    fn new(task: TaskSettings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let start_text = cx.new(|cx| InputState::new(window, cx).default_value(trimmer::format_time(0.0)));
        let end_text = cx.new(|cx| InputState::new(window, cx).default_value(trimmer::format_time(0.0)));
        // `OnStartTimeLostFocus` and `OnStartTimeKeyDown`: the typed time is taken on Enter or when the field is left.
        let subscriptions = vec![
            cx.subscribe_in(&start_text, window, |this: &mut Self, state, e: &InputEvent, window, cx| {
                if matches!(e, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    let text = state.read(cx).value().to_string();
                    if let Some(v) = trimmer::parse_time(&text).filter(|_| this.can_edit()) {
                        this.set_start(v, window, cx);
                    }
                    this.sync_times(window, cx);
                }
            }),
            cx.subscribe_in(&end_text, window, |this: &mut Self, state, e: &InputEvent, window, cx| {
                if matches!(e, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    let text = state.read(cx).value().to_string();
                    if let Some(v) = trimmer::parse_time(&text).filter(|_| this.can_edit()) {
                        this.set_end(v, window, cx);
                    }
                    this.sync_times(window, cx);
                }
            }),
        ];
        // Redraws when the player has something new.
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let alive = this.update(cx, |this, cx| {
                    if this.player.as_ref().map_or(0, Player::version) != this.drawn {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            task,
            player: None,
            input: None,
            duration: 0.0,
            position: 0.0,
            start: 0.0,
            end: 0.0,
            playing: false,
            status: tr(t::VideoTrimmer_ChooseVideo).to_owned(),
            output: None,
            precise: false,
            loading: false,
            exporting: false,
            progress: 0.0,
            thumbnails: Vec::new(),
            load_cancel: None,
            export_cancel: None,
            frame: None,
            drag: None,
            follow_player: false,
            start_text,
            end_text,
            timeline_focus: cx.focus_handle(),
            focus: sharex_ui::focus::initial_focus(window, cx),
            drawn: 0,
            _subscriptions: subscriptions,
        }
    }

    fn has_video(&self) -> bool {
        self.duration > 0.0
    }

    /// `CanEdit`.
    fn can_edit(&self) -> bool {
        self.has_video() && !self.exporting
    }

    /// `CanTrim`: something is cut off.
    fn can_trim(&self) -> bool {
        self.can_edit() && (self.start >= 0.001 || self.end <= self.duration - 0.001)
    }

    /// `CanBrowse`.
    fn can_browse(&self) -> bool {
        !self.exporting
    }

    /// The start and end fields show the selection (`StartTimeText`, `EndTimeText`).
    fn sync_times(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (state, value) in [(self.start_text.clone(), self.start), (self.end_text.clone(), self.end)] {
            let text = trimmer::format_time(value);
            state.set_text_if_changed(text, window, cx);
        }
    }

    fn drop_images(&mut self, window: &mut Window) {
        if let Some((old, _)) = self.frame.take() {
            let _ = window.drop_image(old);
        }
        for thumb in self.thumbnails.drain(..) {
            let _ = window.drop_image(thumb.image);
        }
    }

    /// `Position` set by the user: kept within the video, and the player follows.
    fn set_position(&mut self, value: f64, cx: &mut Context<Self>) {
        self.follow_player = false;
        self.position = if value.is_finite() { value.clamp(0.0, self.duration) } else { 0.0 };
        if self.has_video()
            && let Some(p) = &self.player
        {
            p.seek(self.position);
        }
        cx.notify();
    }

    fn set_start(&mut self, value: f64, window: &mut Window, cx: &mut Context<Self>) {
        self.start = clamp_start(value, self.end, self.duration);
        self.sync_times(window, cx);
        if self.has_video() {
            self.set_position(self.start, cx);
        }
    }

    fn set_end(&mut self, value: f64, window: &mut Window, cx: &mut Context<Self>) {
        self.end = clamp_end(value, self.start, self.duration);
        self.sync_times(window, cx);
        if self.has_video() {
            self.set_position(self.end, cx);
        }
    }

    /// `LoadInputAsync`: the old video goes, the new one loads paused at its start.
    fn load(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_browse() {
            return;
        }
        if let Some(c) = self.load_cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        self.player = None;
        self.drop_images(window);
        self.duration = 0.0;
        self.position = 0.0;
        self.start = 0.0;
        self.end = 0.0;
        self.playing = false;
        self.follow_player = false;
        self.input = Some(path.clone());
        self.output = None;
        self.loading = true;
        self.status = tr(t::VideoTrimmer_Loading).to_owned();
        self.sync_times(window, cx);
        if !path.is_file() {
            return self.fail(tr(t::VideoTrimmer_InvalidVideo).to_owned(), window, cx);
        }
        match Player::open(&path, &crate::video_thumbnailer_window::ffmpeg_path(&self.task, cx)) {
            Ok(player) => self.player = Some(player),
            Err(e) => self.fail(e.to_string(), window, cx),
        }
        cx.notify();
    }

    /// `HandlePlaybackFailure`, and a load that failed: the message, and the error box.
    fn fail(&mut self, message: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(c) = self.load_cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        self.player = None;
        self.drop_images(window);
        // No video is left, so no times are either, as after a load.
        self.duration = 0.0;
        self.position = 0.0;
        self.start = 0.0;
        self.end = 0.0;
        self.follow_player = false;
        self.sync_times(window, cx);
        self.loading = false;
        self.playing = false;
        self.status = playback_error(&message);
        self.show_error(self.status.clone(), window, cx);
        cx.notify();
    }

    /// `ShowErrorRequested`: a message box over this window.
    /// Deferred: a failed load is found while the window draws, and the box disables this window.
    fn show_error(&self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        cx.defer_in(window, move |_, window, cx| {
            let mb = crate::message_box::MessageBox::new(text, tr(t::VideoTrimmer_Title).to_owned(), crate::message_box::Buttons::Ok).icon(crate::message_box::Icon::Error);
            crate::message_box::show_over(Some(window.window_handle()), mb, |_, _, _| {}, cx);
        });
    }

    /// Takes in what the player did: the load, the newest frame, the position, playing.
    fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(player) = &self.player else { return };
        match player.status() {
            Status::Loading => {}
            Status::Ready(info) => {
                if self.loading && !self.has_video() {
                    self.duration = info.duration;
                    self.end = info.duration;
                    self.position = 0.0;
                    self.sync_times(window, cx);
                    self.build_filmstrip(cx);
                }
            }
            Status::Invalid => return self.fail(tr(t::VideoTrimmer_InvalidVideo).to_owned(), window, cx),
            Status::Failed(message) => return self.fail(message, window, cx),
        }
        let Some(player) = &self.player else { return };
        if let Some(frame) = player.take_frame()
            && let Some(image) = to_image(frame)
            && let Some((old, _)) = self.frame.replace(image)
        {
            let _ = window.drop_image(old);
        }
        let (position, playing) = (player.position(), player.is_playing());
        self.playing = playing;
        // `UpdatePlaybackPosition`: playback stops at the selection's end.
        if self.has_video() && self.drag.is_none() && (playing || self.follow_player) {
            if playing && position >= self.end {
                player.pause();
                self.position = self.end;
                self.follow_player = false;
                player.seek(self.end);
            } else {
                self.follow_player = true;
                self.position = position.clamp(0.0, self.duration);
            }
        }
    }

    /// The filmstrip from a decoder of its own, off the UI thread. Its failure is not an error: the player may play
    /// formats the reader cannot convert.
    fn build_filmstrip(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.input.clone() else { return };
        let cancel = Arc::new(AtomicBool::new(false));
        self.load_cancel = Some(cancel.clone());
        let duration = self.duration;
        let worker = cancel.clone();
        let ffmpeg = crate::video_thumbnailer_window::ffmpeg_path(&self.task, cx);
        let work = sharex_ui::large_stack::spawn_fallible("video-trimmer-thumbs", move || sharex_media::thumbnails(&path, &ffmpeg, duration, CELLS, (160, 90), &worker));
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                this.load_cancel = None;
                match result {
                    Ok(frames) => {
                        this.thumbnails = frames
                            .into_iter()
                            .filter_map(|f| to_image(f).map(|(image, size)| Thumbnail { image, size }))
                            .collect()
                    }
                    Err(e) => log::debug!("the Video trimmer's filmstrip failed: {e:#}"),
                }
                this.loading = false;
                this.status.clear();
                cx.notify();
            });
        })
        .detach();
    }

    /// `BrowseAsync`.
    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_browse() {
            return;
        }
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::file().file_types(crate::picker_types::trimmer_video_types()).title(tr(t::VideoTrimmer_Open)), cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else { return };
            if let Some(path) = paths.into_iter().next() {
                let _ = this.update_in(cx, |this, window, cx| this.load(path, window, cx));
            }
        })
        .detach();
    }

    /// `TogglePlay`: from the selection's start when outside it or at its end.
    fn toggle_play(&mut self, cx: &mut Context<Self>) {
        if !self.can_edit() {
            return;
        }
        if self.playing {
            if let Some(p) = &self.player {
                p.pause();
            }
        } else {
            if self.position < self.start || self.position >= self.end - 0.001 {
                self.set_position(self.start, cx);
            }
            if let Some(p) = &self.player {
                p.play();
            }
            self.follow_player = true;
        }
        cx.notify();
    }

    fn step(&mut self, forward: bool) {
        if self.can_edit()
            && let Some(p) = &self.player
        {
            p.step(forward);
            self.follow_player = true;
        }
    }

    /// `Reset`: the whole video, from its start.
    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_edit() {
            return;
        }
        self.start = 0.0;
        self.end = self.duration;
        self.sync_times(window, cx);
        self.set_position(0.0, cx);
    }

    /// `Cancel`.
    fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = self.load_cancel.take() {
            c.store(true, Ordering::Relaxed);
            self.loading = false;
        }
        // Only the export's Cancel button calls this, while it exports: the export reports its own cancellation.
        if let Some(c) = &self.export_cancel {
            c.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    /// `ExportAsync`: FFmpeg is found first (its message when it is missing), then where to save, then the export
    /// off the UI thread with its progress.
    fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.input.clone().filter(|_| self.can_trim()) else { return };
        let Some(ffmpeg) = crate::video_thumbnailer_window::check_ffmpeg(&self.task, cx) else { return };
        self.exporting = true;
        if let Some(p) = &self.player {
            p.pause();
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.export_cancel = Some(cancel.clone());
        cx.notify();
        let dir = input.parent().map(Path::to_path_buf).unwrap_or_default();
        let name = trimmer::suggested_name(&input, self.precise);
        // `FileTypeChoices`: video files of the output's extension.
        let ext = Path::new(&name).extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
        let receiver = sharex_ui::save_dialog::prompt_for_new_path(&dir, Some(&name), &[sharex_ui::save_dialog::FileType::new(tr(t::VideoTrimmer_VideoFiles), &[ext.as_str()])], cx);
        let (start, end, duration, precise) = (self.start, self.end, self.duration, self.precise);
        cx.spawn_in(window, async move |this, cx| {
            let output = match receiver.await {
                Ok(Ok(Some(path))) if !cancel.load(Ordering::Relaxed) => path,
                _ => {
                    let _ = this.update(cx, |this, cx| {
                        this.exporting = false;
                        this.export_cancel = None;
                        if cancel.load(Ordering::Relaxed) {
                            this.status = tr(t::VideoTrimmer_Cancelled).to_owned();
                        }
                        cx.notify();
                    });
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(c) = this.load_cancel.take() {
                    c.store(true, Ordering::Relaxed);
                    this.loading = false;
                }
                this.progress = 0.0;
                this.status = tr(t::VideoTrimmer_Exporting).to_owned();
                cx.notify();
            });
            let (tx, rx) = async_channel::unbounded::<f64>();
            let worker = cancel.clone();
            let target = output.clone();
            let work = sharex_ui::large_stack::spawn("video-trimmer-export", move || {
                trimmer::trim(&ffmpeg, &input, &target, start, end, duration, precise, worker, |p| {
                    let _ = tx.try_send(p);
                })
            });
            let progress_view = this.clone();
            let progress_cancel = cancel.clone();
            cx.spawn(async move |cx| {
                while let Ok(p) = rx.recv().await {
                    if progress_cancel.load(Ordering::Relaxed) {
                        continue;
                    }
                    let _ = progress_view.update(cx, |this, cx| {
                        this.progress = p;
                        cx.notify();
                    });
                }
            })
            .detach();
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.exporting = false;
                this.export_cancel = None;
                match result {
                    Ok(Ok(Outcome::Saved)) => {
                        this.progress = 100.0;
                        this.status = tr(t::VideoTrimmer_Saved).replace("{0}", &output.to_string_lossy());
                        this.output = Some(output);
                        crate::sound::play(sharex_core::NotificationSound::ActionCompleted, &this.task);
                    }
                    Ok(Ok(Outcome::Cancelled)) => {
                        this.progress = 0.0;
                        this.status = tr(t::VideoTrimmer_Cancelled).to_owned();
                    }
                    Ok(Err(e)) => {
                        log::warn!("trimming a video failed: {e}");
                        this.progress = 0.0;
                        this.status = trim_message(&e);
                        if !cancel.load(Ordering::Relaxed) {
                            this.show_error(this.status.clone(), window, cx);
                        }
                    }
                    Err(e) => {
                        log::warn!("trimming a video failed: {e}");
                        this.progress = 0.0;
                        this.status = e.to_string();
                        if !cancel.load(Ordering::Relaxed) {
                            this.show_error(this.status.clone(), window, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `OnKeyDown` on the timeline.
    fn timeline_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_edit() {
            return;
        }
        // As C#, whatever the other modifiers (a layout may send a letter with AltGr, which is Ctrl+Alt).
        let step = if e.keystroke.modifiers.shift { 1.0 } else { 0.1 };
        match e.keystroke.key.as_str() {
            "left" => self.set_position((self.position - step).max(0.0), cx),
            "right" => self.set_position((self.position + step).min(self.duration), cx),
            "home" => self.set_position(self.start, cx),
            "end" => self.set_position(self.end, cx),
            "i" => self.set_start(self.position, window, cx),
            "o" => self.set_end(self.position, window, cx),
            "space" => self.toggle_play(cx),
            "," => self.step(false),
            "." => self.step(true),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// A 40-wide button with an icon (`Width="40"` and an `IconPresenter`).
    pub(crate) fn icon_button(id: &'static str, key: &'static str, tip: &'static str, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
        sharex_ui::a11y::name(dialog::button_for(id, ButtonContent::TextBlock, enabled, p), tip)
            .w(px(40.0))
            .flex_none()
            .child(button_icon(key, 13.0, false, enabled, p))
            .button_tip_if_enabled(enabled, tip)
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

    /// A `RadioButton` of the trim mode, its `TextBlock` Normal.
    fn mode_radio(&self, precise: bool, label: &'static str, hint: &'static str, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let checked = self.precise == precise;
        let enabled = self.can_browse();
        let text = sharex_ui::form::radio_text(sharex_ui::form::RadioContent::TextBlock, enabled, p);
        sharex_ui::a11y::radio_button(div().id(("vtr-mode", precise as usize)), label, checked)
            .group("vtr-mode")
            .min_h(px(32.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_color(hsla(text.rest))
            .font_weight(FontWeight::NORMAL)
            .when(!enabled, |d| d.opacity(0.5))
            .child(sharex_ui::form::radio_glyph(checked, "vtr-mode", p))
            .child(label)
            .tip_if_enabled(enabled, hint)
            .when(enabled, |d| {
                d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                    this.precise = precise;
                    cx.notify();
                }))
            })
            .map(|d| sharex_ui::focus::tab_stop(d, enabled, p))
            .into_any_element()
    }
}

impl TimelineHost for VideoTrimmerWindow {
    fn timeline_can_edit(&self) -> bool {
        self.can_edit()
    }

    fn timeline_drag(&self) -> Option<Drag> {
        self.drag
    }

    fn set_timeline_drag(&mut self, drag: Option<Drag>) {
        self.drag = drag;
    }

    /// `UpdatePosition` while a handle or the playhead is dragged.
    fn timeline_drag_to(&mut self, drag: Drag, seconds: f64, window: &mut Window, cx: &mut Context<Self>) {
        match drag {
            Drag::Start => self.set_start(seconds, window, cx),
            Drag::End => self.set_end(seconds, window, cx),
            Drag::Playhead => self.set_position(seconds, cx),
        }
    }
}

impl Render for VideoTrimmerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        self.poll(window, cx);
        self.drawn = self.player.as_ref().map_or(0, Player::version);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let has_video = self.has_video();
        let can_edit = self.can_edit();
        let can_browse = self.can_browse();

        // The video and Open video.
        let path_text = self.input.as_ref().map_or_else(|| tr(t::VideoTrimmer_ChooseVideo).to_owned(), |p| p.display().to_string());
        let open_label = tr(t::VideoTrimmer_Open);
        let open = sharex_ui::a11y::name(dialog::button_for("vtr-open", ButtonContent::TextBlock, can_browse, &p), open_label)
            .flex_none()
            .gap(px(8.0))
            .child(button_icon(i::FOLDER_OPEN, 13.0, false, can_browse, &p))
            .child(div().text_font(theme.font_family).child(open_label))
            .when(can_browse, |d| d.on_click(cx.listener(|this, _, w, cx| this.browse(w, cx))));
        let video_panel = tool_panel(&p)
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(section_heading(tr(t::VideoThumbnailerWindow_Video), &p).flex_none())
            .child(
                // `ToolTip.Tip="{Binding InputFilePath}"`: the whole path, once a file is open.
                div().id("vtr-path").flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).when_some(self.input.as_ref(), |d, path| d.tip(path.display().to_string())).child(path_text),
            )
            .child(open);

        // The preview.
        let frame = self.frame.clone();
        let video = canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _| {
                let Some((image, (w, h))) = &frame else { return };
                let (x, y, fw, fh) = crate::video_player_window::fit((f32::from(bounds.size.width), f32::from(bounds.size.height)), (*w as f32, *h as f32));
                let r = Bounds::new(point(bounds.origin.x + px(x), bounds.origin.y + px(y)), size(px(fw), px(fh)));
                let _ = window.paint_image(r, r, Corners::default(), image.clone(), 0, false);
            },
        )
        .absolute()
        .inset_0();
        let preview = div()
            .flex_1()
            .min_h_0()
            .relative()
            .rounded(px(4.0))
            .overflow_hidden()
            .bg(if has_video { hsla(Rgba8::BLACK) } else { hsla(p.background_main) })
            .when(has_video, |d| d.child(video))
            .when(!has_video, |d| {
                d.flex()
                    .items_center()
                    .justify_center()
                    .child(div().flex().flex_col().items_center().gap(px(12.0)).child(icon(i::FILM, 36.0, p.text_secondary)).child(div().font_weight(FontWeight::NORMAL).child(tr(t::VideoTrimmer_ChooseVideo))))
            });

        // The transport and the time.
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
                    .child(Self::icon_button("vtr-back", i::STEP_BACK, tr(t::AnimatedGifTrimmer_PreviousFrame), can_edit, &p).when(can_edit, |d| d.on_click(cx.listener(|this, _, _, _| this.step(false)))))
                    .child(Self::icon_button("vtr-play", if self.playing { i::PAUSE } else { i::PLAY }, play_tip, can_edit, &p).when(can_edit, |d| d.on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx)))))
                    .child(Self::icon_button("vtr-forward", i::STEP_FORWARD, tr(t::AnimatedGifTrimmer_NextFrame), can_edit, &p).when(can_edit, |d| d.on_click(cx.listener(|this, _, _, _| this.step(true))))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .font_weight(FontWeight::NORMAL)
                    .child(div().text_color(hsla(p.text)).child(trimmer::format_time(self.position)))
                    .child("/")
                    .child(trimmer::format_time(self.duration)),
            );

        // The progress: indeterminate while loading, the export's percentage while exporting.
        let working = self.loading || self.exporting;
        let track = if p.is_dark() { Rgba8::argb(0x33FFFFFF) } else { Rgba8::argb(0x33000000) };
        // The grid's rows keep their 8px spacing while the bar and the status are hidden.
        let progress = if !working {
            div().h(px(0.0))
        } else {
            let bar = div().h(px(4.0)).w_full().rounded(px(2.0)).bg(hsla(track)).overflow_hidden().relative();
            if self.loading {
                use gpui::{relative, Animation, AnimationExt};
                bar.child(div().absolute().top_0().h_full().w(relative(0.4)).bg(sharex_ui::accent_gradient(&p)).with_animation(
                    "vtr-loading",
                    Animation::new(Duration::from_millis(1500)).repeat(),
                    |d, t| d.left(relative(-0.4 + 1.4 * t)),
                ))
            } else {
                bar.child(div().h_full().w(gpui::relative((self.progress / 100.0).clamp(0.0, 1.0) as f32)).bg(sharex_ui::accent_gradient(&p)))
            }
        };

        // Start, end, the selection's length and Reset.
        let set_start = Self::icon_button("vtr-set-start", i::ARROW_LEFT_TO_LINE, tr(t::VideoTrimmer_SetStart), can_edit, &p).when(can_edit, |d| {
            d.on_click(cx.listener(|this, _, w, cx| {
                let v = this.position;
                this.set_start(v, w, cx);
            }))
        });
        let set_end = Self::icon_button("vtr-set-end", i::ARROW_RIGHT_TO_LINE, tr(t::VideoTrimmer_SetEnd), can_edit, &p).when(can_edit, |d| {
            d.on_click(cx.listener(|this, _, w, cx| {
                let v = this.position;
                this.set_end(v, w, cx);
            }))
        });
        let field = |label: &'static str, input: AnyElement, button: gpui::Stateful<gpui::Div>| {
            div().flex_1().flex_basis(px(0.0)).min_w_0().flex().items_center().gap(px(8.0)).child(row_label(label, 0.0, &p).w_auto()).child(input).child(button)
        };
        let selection = div()
            .flex()
            .items_center()
            .gap(px(16.0))
            .child(field(tr(t::VideoTrimmer_Start), self.time_field(&self.start_text, tr(t::VideoTrimmer_Start), can_edit, &p), set_start))
            .child(field(tr(t::VideoTrimmer_End), self.time_field(&self.end_text, tr(t::VideoTrimmer_End), can_edit, &p), set_end))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(row_label(tr(t::VideoTrimmer_Duration), 0.0, &p).w_auto())
                    .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text)).child(trimmer::format_time(self.end - self.start))),
            )
            .child(Self::icon_button("vtr-reset", i::RESET, tr(t::VideoTrimmer_Reset), can_edit, &p).when(can_edit, |d| d.on_click(cx.listener(|this, _, w, cx| this.reset(w, cx)))));

        let editor = tool_panel(&p)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(preview)
            .child(transport)
            .child(trimmer_timeline::timeline(
                "vtr-timeline",
                tr(t::VideoTrimmer_Timeline),
                TimelineModel {
                    loaded: has_video,
                    duration: self.duration,
                    start: self.start,
                    end: self.end,
                    position: self.position,
                    cells: self.thumbnails.iter().map(|t| Cell { image: t.image.clone(), size: t.size }).collect(),
                },
                &self.timeline_focus,
                &p,
                |this: &mut Self, e, w, cx| this.timeline_key(e, w, cx),
                cx,
            ))
            .child(progress)
            .child(selection)
            .child(if self.status.is_empty() { div().h(px(0.0)) } else { div().font_weight(FontWeight::NORMAL).child(sharex_ui::line_text::wrapping(self.status.clone())) });

        // The trim mode and the export.
        let primary_enabled = self.exporting || self.can_trim();
        let primary_label = if self.exporting { tr(t::VideoTrimmer_Cancel) } else { tr(t::VideoTrimmer_Export) };
        let primary = sharex_ui::a11y::name(dialog::button_for("vtr-export", ButtonContent::TextBlock, primary_enabled, &p), primary_label)
            .flex_none()
            .gap(px(8.0))
            .child(button_icon(if self.exporting { i::CLOSE } else { i::SCISSORS }, 13.0, false, primary_enabled, &p))
            .child(div().text_font(theme.font_family).child(primary_label))
            .when(primary_enabled, |d| {
                d.on_click(cx.listener(|this, _, w, cx| {
                    if this.exporting {
                        this.cancel(cx);
                    } else {
                        this.export(w, cx);
                    }
                }))
            });
        let has_output = self.output.is_some();
        let show_output = Self::icon_button("vtr-show-output", i::FOLDER_OPEN, tr(t::VideoTrimmer_ShowOutput), has_output, &p).when(has_output, |d| {
            d.on_click(cx.listener(|this, _, _, _| {
                if let Some(output) = &this.output {
                    sharex_core::shell::show_in_explorer(output);
                }
            }))
        });
        let export_panel = tool_panel(&p)
            .flex()
            .items_center()
            .gap(px(16.0))
            .child(row_label(tr(t::VideoTrimmer_TrimMode), 0.0, &p).w_auto())
            .child(self.mode_radio(false, tr(t::VideoTrimmer_Lossless), tr(t::VideoTrimmer_CopyHint), &p, cx))
            .child(self.mode_radio(true, tr(t::VideoTrimmer_Precise), tr(t::VideoTrimmer_PreciseHint), &p, cx))
            .child(div().flex_1().flex().justify_end().gap(px(8.0)).child(primary).child(show_output));

        div()
            .id("video-trimmer")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            // `OnDrop`: the first dropped file, while not exporting.
            .on_drop(cx.listener(|this, paths: &ExternalPaths, w, cx| {
                if let Some(file) = paths.paths().first().cloned() {
                    this.load(file, w, cx);
                }
            }))
            .child(div().size_full().p(px(16.0)).flex().flex_col().gap(px(12.0)).child(video_panel).child(editor).child(export_panel))
    }
}

impl Drop for VideoTrimmerWindow {
    /// `Dispose`: the filmstrip and an export stop with the window.
    fn drop(&mut self) {
        for cancel in [&self.load_cancel, &self.export_cancel].into_iter().flatten() {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_selection_keeps_a_millisecond() {
        assert_eq!(clamp_start(5.0, 4.0, 10.0), 3.999);
        assert_eq!(clamp_start(-1.0, 4.0, 10.0), 0.0);
        assert_eq!(clamp_start(f64::NAN, 4.0, 10.0), 0.0);
        assert_eq!(clamp_end(1.0, 2.0, 10.0), 2.001);
        assert_eq!(clamp_end(12.0, 2.0, 10.0), 10.0);
        assert_eq!(clamp_end(f64::INFINITY, 2.0, 10.0), 10.0);
        // A video shorter than a millisecond keeps all of it.
        assert_eq!(clamp_end(0.0, 0.0, 0.0005), 0.0005);
    }

    #[test]
    fn the_playback_error_names_windows_only_on_windows() {
        let text = playback_error("the reason");
        assert!(text.ends_with(". The reason"), "{text}");
        assert_eq!(text.contains("Windows"), std::env::consts::OS == "windows", "{text}");
        assert_eq!(text.contains("FFmpeg"), matches!(std::env::consts::OS, "linux" | "macos"), "{text}");
    }
}
