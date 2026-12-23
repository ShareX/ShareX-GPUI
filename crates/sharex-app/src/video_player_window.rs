//! The Video player (`ShareX.Tools/Tools/VideoPlayer/VideoPlayerWindow.axaml`, `VideoPlayerViewModel`): a video fitted
//! into a black viewport with its sound, and a strip of controls over its bottom (open, frame back, play or pause,
//! frame forward, the time, mute, volume, fullscreen, and the seek bar above them) that hides three seconds after the
//! pointer stops while the video plays. Playback is `sharex_media`.
//!
//! Keys: Space plays or pauses, Left and Right go 5 s back or on, Up and Down change the volume, M mutes, Ctrl+O opens,
//! F11 or Alt+Enter toggles fullscreen and Escape leaves it. A click on the video plays or pauses; a dropped file opens.

use sharex_core::files::file_name;
use sharex_ui::tooltip::TooltipExt as _;
use sharex_ui::fonts::TextFont as _;
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, size, App, AppContext, Bounds, Context, Corners, FocusHandle, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, Render, RenderImage, SharedString,
    StatefulInteractiveElement, Styled, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use sharex_icons::app as i;
use sharex_l10n::{tools as t, tr};
use sharex_media::{MediaInfo, Player, Status};
use sharex_theme::Rgba8;
use sharex_ui::slider::Slider;
use sharex_ui::{hsla, icon, Theme};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long the controls stay after the last pointer move while the video plays.
const CONTROLS_TIMEOUT: Duration = Duration::from_secs(3);

/// How often the window looks for a new frame or a change in the player. It redraws only when something changed.
const POLL: Duration = Duration::from_millis(8);

/// `TaskHelpers.OpenVideoPlayer(filePath)`: a new window, playing `file` when given.
pub fn show(file: Option<PathBuf>, cx: &mut App) {
    // Width 960, Height 600, MinWidth 540, MinHeight 320, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(960.0), px(600.0)), cx);
    let title = SharedString::from(tr(t::VideoPlayer_Title));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(540.0), px(320.0))),
        is_resizable: true,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|cx| {
            let mut view = VideoPlayerWindow::new(window, cx);
            if let Some(file) = file {
                view.load(file, window, cx);
            }
            view
        })
    });
    sharex_ui::open_detached(opened, "Video player", cx);
}

/// `FormatTime`: `m:ss` as `mm:ss`, or `h:mm:ss` from an hour on.
pub(crate) fn format_time(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    let (h, m, s) = (total / 3600, (total / 60) % 60, total % 60);
    if h >= 1 { format!("{h}:{m:02}:{s:02}") } else { format!("{m:02}:{s:02}") }
}

/// `Image Stretch="Uniform"`: the video scaled to fit `area` keeping its shape, centred.
pub(crate) fn fit(area: (f32, f32), video: (f32, f32)) -> (f32, f32, f32, f32) {
    if video.0 <= 0.0 || video.1 <= 0.0 || area.0 <= 0.0 || area.1 <= 0.0 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let scale = (area.0 / video.0).min(area.1 / video.1);
    let (w, h) = (video.0 * scale, video.1 * scale);
    ((area.0 - w) / 2.0, (area.1 - h) / 2.0, w, h)
}

pub struct VideoPlayerWindow {
    player: Option<Player>,
    path: Option<PathBuf>,
    info: Option<MediaInfo>,
    loading: bool,
    status: String,
    frame: Option<Arc<RenderImage>>,
    /// The frame's size.
    frame_size: (u32, u32),
    position: f64,
    playing: bool,
    /// The seek bar is held: the position shown is the bar's, and playback resumes after it if it was playing.
    seeking: Option<bool>,
    volume: f64,
    muted: bool,
    last_interaction: Instant,
    last_pointer: Option<gpui::Point<Pixels>>,
    over_controls: bool,
    /// The Open dialog is up: the controls stay (`_dialogOpen`).
    dialog_open: bool,
    /// The player's version and whether the controls were shown, as last drawn.
    drawn: (u64, bool),
    focus: FocusHandle,
}

impl VideoPlayerWindow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // Redraws when the player has something new, or when the controls are due to hide.
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let alive = this.update_in(cx, |this, window, cx| {
                    let version = this.player.as_ref().map_or(0, Player::version);
                    if (version, this.controls_visible(window)) != this.drawn {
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
            player: None,
            path: None,
            info: None,
            loading: false,
            status: tr(t::VideoTrimmer_ChooseVideo).to_owned(),
            frame: None,
            frame_size: (0, 0),
            position: 0.0,
            playing: false,
            seeking: None,
            volume: 1.0,
            muted: false,
            last_interaction: Instant::now(),
            last_pointer: None,
            over_controls: false,
            dialog_open: false,
            drawn: (0, false),
            focus,
        }
    }

    fn has_video(&self) -> bool {
        self.info.is_some_and(|i| i.duration > 0.0)
    }

    fn sound_off(&self) -> bool {
        self.muted || self.volume == 0.0
    }

    /// `LoadInputAsync`: the old video goes, the new one loads and plays.
    fn load(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.drop_frame(window);
        self.player = None;
        self.info = None;
        self.position = 0.0;
        self.playing = false;
        self.seeking = None;
        let name = file_name(&path);
        window.set_window_title(&format!("{name} - {}", tr(t::VideoPlayer_Title)));
        self.path = Some(path.clone());
        if !path.is_file() {
            return self.fail(tr(t::VideoTrimmer_InvalidVideo).to_owned(), window, cx);
        }
        // The Video player has no task of its own: the default task's FFmpeg, which decodes on Linux.
        let ffmpeg = crate::video_thumbnailer_window::ffmpeg_path(&crate::state::AppState::get(cx).config.default_task_settings, cx);
        match Player::open(&path, &ffmpeg) {
            Ok(player) => {
                player.set_volume(self.volume);
                player.set_muted(self.muted);
                self.player = Some(player);
                self.loading = true;
                self.status = tr(t::VideoPlayer_Loading).to_owned();
            }
            Err(e) => self.fail(e.to_string(), window, cx),
        }
        self.show_controls();
        cx.notify();
    }

    /// `HandlePlaybackFailure`.
    fn fail(&mut self, message: String, window: &mut Window, cx: &mut Context<Self>) {
        self.drop_frame(window);
        self.player = None;
        self.seeking = None;
        self.info = None;
        self.loading = false;
        self.position = 0.0;
        self.playing = false;
        self.status = playback_error(&message);
        cx.notify();
    }

    fn drop_frame(&mut self, window: &mut Window) {
        if let Some(old) = self.frame.take() {
            let _ = window.drop_image(old);
        }
    }

    /// Takes in what the engine did since the last frame: loading, the newest picture, the position.
    fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(player) = &self.player else { return };
        match player.status() {
            Status::Loading => {}
            Status::Ready(info) => {
                if self.loading {
                    self.loading = false;
                    self.info = Some(info);
                    self.status.clear();
                    player.play();
                }
            }
            Status::Invalid => return self.fail(tr(t::VideoTrimmer_InvalidVideo).to_owned(), window, cx),
            Status::Failed(message) => return self.fail(message, window, cx),
        }
        if let Some(frame) = player.take_frame() {
            if let Some(image) = image::RgbaImage::from_raw(frame.width, frame.height, frame.bgra) {
                // The pixels are BGRA already, which is what `RenderImage` takes.
                let render = Arc::new(RenderImage::new([image::Frame::new(image)]));
                if let Some(old) = self.frame.take() {
                    let _ = window.drop_image(old);
                }
                self.frame = Some(render);
                self.frame_size = (frame.width, frame.height);
            }
        }
        let (position, playing) = (player.position(), player.is_playing());
        if self.seeking.is_none() {
            self.position = position;
        } else if !window.is_window_active() {
            // The window lost the pointer mid-drag (`PointerCaptureLost`).
            self.end_seek();
        }
        if playing != self.playing {
            self.playing = playing;
            self.show_controls();
        }
    }

    fn show_controls(&mut self) {
        self.last_interaction = Instant::now();
    }

    fn controls_visible(&self, window: &Window) -> bool {
        self.dialog_open
            || window.is_window_active() && (!self.playing || self.seeking.is_some() || self.over_controls || self.last_interaction.elapsed() < CONTROLS_TIMEOUT)
    }

    /// `EndSeek`: playback goes on if it was playing when the bar was taken.
    fn end_seek(&mut self) {
        if let Some(resume) = self.seeking.take()
            && resume
            && let Some(p) = &self.player
        {
            p.play();
        }
    }

    /// `TogglePlay`.
    fn toggle_play(&mut self) {
        if !self.has_video() {
            return;
        }
        if let Some(p) = &self.player {
            if self.playing { p.pause() } else { p.play() }
        }
        self.show_controls();
    }

    fn step(&mut self, forward: bool) {
        if let (true, Some(p)) = (self.has_video(), &self.player) {
            p.step(forward);
        }
    }

    /// `SeekRelative`.
    fn seek_by(&mut self, seconds: f64) {
        if let (Some(info), Some(p)) = (self.info.filter(|_| self.has_video()), &self.player) {
            self.position = (self.position + seconds).clamp(0.0, info.duration);
            p.seek(self.position);
        }
    }

    fn set_volume(&mut self, v: f64) {
        self.volume = v.clamp(0.0, 1.0);
        if let Some(p) = &self.player {
            p.set_volume(self.volume);
        }
    }

    /// `ToggleMute`: from silence back to full volume, else muted.
    fn toggle_mute(&mut self) {
        if self.sound_off() {
            if self.volume == 0.0 {
                self.set_volume(1.0);
            }
            self.muted = false;
        } else {
            self.muted = true;
        }
        if let Some(p) = &self.player {
            p.set_muted(self.muted);
        }
    }

    /// `BrowseAsync`.
    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog_open {
            return;
        }
        self.dialog_open = true;
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::file().file_types(crate::picker_types::video_player_types()).title(tr(t::VideoTrimmer_Open)), cx);
        cx.spawn_in(window, async move |this, cx| {
            let path = match receiver.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.dialog_open = false;
                this.show_controls();
                if let Some(path) = path {
                    this.load(path, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let m = k.modifiers;
        let plain = !m.control && !m.alt && !m.shift && !m.platform;
        match k.key.as_str() {
            "o" if sharex_ui::keys::ctrl_held(&m) && !m.alt && !m.shift => self.browse(window, cx),
            "f11" => window.toggle_fullscreen(),
            "enter" if m.alt => window.toggle_fullscreen(),
            "escape" if window.is_fullscreen() => window.toggle_fullscreen(),
            "space" if plain => self.toggle_play(),
            "left" if plain => self.seek_by(-5.0),
            "right" if plain => self.seek_by(5.0),
            "up" if plain => self.set_volume(self.volume + 0.05),
            "down" if plain => self.set_volume(self.volume - 0.05),
            "m" if plain => self.toggle_mute(),
            "tab" => {}
            _ => return,
        }
        self.show_controls();
        cx.stop_propagation();
        cx.notify();
    }

    fn controls(&self, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let has_video = self.has_video();
        let duration = self.info.map_or(0.0, |i| i.duration);
        // `Button.player-button`: 32x32, white, #30FFFFFF over and #55FFFFFF pressed, 35% when disabled.
        let button = |id: &'static str, key: &'static str, tip: SharedString, enabled: bool| {
            sharex_ui::a11y::name(
                div()
                    .id(id)
                    .size(px(32.0))
                    .flex_none()
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(!enabled, |d| d.opacity(0.35))
                    .when(enabled, |d| d.hover(|s| s.bg(hsla(Rgba8::argb(0x30FFFFFF)))).active(|s| s.bg(hsla(Rgba8::argb(0x55FFFFFF)))))
                    // The icon takes the button's font size, 13.
                    .child(icon(key, 13.0, Rgba8::rgb(0xFFFFFF))),
                tip.clone(),
            )
            .button_tip_if_enabled(enabled, tip)
        };
        let play_tip: SharedString = if self.playing { tr(t::AnimatedGifTrimmer_Pause) } else { tr(t::AnimatedGifTrimmer_Play) }.into();
        let mute_tip: SharedString = if self.sound_off() { tr(t::VideoPlayer_Unmute) } else { tr(t::VideoPlayer_Mute) }.into();
        let fullscreen_tip: SharedString = if window.is_fullscreen() { tr(t::VideoPlayer_ExitFullscreen) } else { tr(t::VideoPlayer_Fullscreen) }.into();
        let row = div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .child(button("vp-open", i::FOLDER_OPEN, tr(t::VideoTrimmer_Open).into(), true).on_click(cx.listener(|this, _, w, cx| this.browse(w, cx))))
            .child(button("vp-back", i::STEP_BACK, tr(t::AnimatedGifTrimmer_PreviousFrame).into(), has_video).when(has_video, |d| d.on_click(cx.listener(|this, _, _, _| this.step(false)))))
            .child(button("vp-play", if self.playing { i::PAUSE } else { i::PLAY }, play_tip, has_video).when(has_video, |d| d.on_click(cx.listener(|this, _, _, cx| {
                this.toggle_play();
                cx.notify();
            }))))
            .child(button("vp-forward", i::STEP_FORWARD, tr(t::AnimatedGifTrimmer_NextFrame).into(), has_video).when(has_video, |d| d.on_click(cx.listener(|this, _, _, _| this.step(true)))))
            .child(div().flex_1().min_w_0().mx(px(6.0)).flex().justify_center().text_color(hsla(Rgba8::rgb(0xFFFFFF))).font_weight(FontWeight::NORMAL).child(format!("{} / {}", format_time(self.position), format_time(duration))))
            .child(button("vp-mute", if self.sound_off() { i::MUTE } else { i::VOLUME }, mute_tip, true).on_click(cx.listener(|this, _, _, cx| {
                this.toggle_mute();
                cx.notify();
            })))
            .child(
                // `ToolTip.Tip` on the `Slider`: Regular, as the bar's `TextBlock` style sets `Normal` on its text too.
                div().id("vp-volume-tip").w(px(60.0)).flex_none().button_tip(tr(t::VideoPlayer_Volume)).child(
                    Slider::new("vp-volume", self.volume as f32, 0.0, 1.0)
                        .name(tr(t::VideoPlayer_Volume))
                        .width(60.0)
                        .height(36.0)
                        .on_change(sharex_ui::fields::by_value(cx, |this: &mut Self, v: f32, _, cx| {
                            this.set_volume(v as f64);
                            this.show_controls();
                            cx.notify();
                        })),
                ),
            )
            .child(button("vp-fullscreen", if window.is_fullscreen() { i::SHRINK } else { i::EXPAND }, fullscreen_tip, true).on_click(|_, w, _| w.toggle_fullscreen()));
        let seek = Slider::new("vp-seek", self.position as f32, 0.0, duration.max(0.001) as f32)
            .name(tr(t::VideoPlayer_Seek))
            .fill()
            .height(30.0)
            .on_change(sharex_ui::fields::by_value(cx, |this: &mut Self, v: f32, _, cx| {
                // `BeginSeek`: paused while the bar is held, `EndSeek` resumes it.
                if !this.has_video() {
                    return;
                }
                if this.seeking.is_none() {
                    let resume = this.playing;
                    if let Some(p) = &this.player {
                        p.pause();
                    }
                    this.seeking = Some(resume);
                }
                this.position = v as f64;
                if let Some(p) = &this.player {
                    p.seek(this.position);
                }
                this.show_controls();
                cx.notify();
            }))
            .on_commit({
                let view = cx.entity().downgrade();
                move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.end_seek();
                        cx.notify();
                    });
                }
            });
        div()
            .id("vp-controls")
            .w_full()
            .bg(hsla(Rgba8::argb(0x80000000)))
            .rounded(px(6.0))
            .px(px(8.0))
            .py(px(4.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.over_controls = *hovered;
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().px(px(5.0)).when(!has_video, |d| d.opacity(0.35)).child(seek))
            .child(row)
            .into_any_element()
    }
}

/// `ProgressBar IsIndeterminate="True" Height="4" Width="160"`.
fn busy_bar(p: &sharex_theme::Palette) -> impl IntoElement {
    use gpui::{relative, Animation, AnimationExt};
    div().w(px(160.0)).h(px(4.0)).flex_none().relative().overflow_hidden().child(
        div().absolute().top_0().h_full().w(relative(0.4)).bg(sharex_ui::accent_gradient(p)).with_animation(
            "video-player-busy",
            Animation::new(Duration::from_millis(1500)).repeat(),
            |d, t| d.left(relative(-0.4 + 1.4 * t)),
        ),
    )
}

impl Render for VideoPlayerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        self.poll(window, cx);
        self.drawn = (self.player.as_ref().map_or(0, Player::version), self.controls_visible(window));
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let has_video = self.has_video();
        let frame = self.frame.clone();
        let video_size = (self.frame_size.0 as f32, self.frame_size.1 as f32);
        let video = canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _| {
                let Some(image) = &frame else { return };
                let (x, y, w, h) = fit((f32::from(bounds.size.width), f32::from(bounds.size.height)), video_size);
                let r = Bounds::new(point(bounds.origin.x + px(x), bounds.origin.y + px(y)), size(px(w), px(h)));
                let _ = window.paint_image(r, r, Corners::default(), image.clone(), 0, false);
            },
        )
        .absolute()
        .inset_0();
        let empty = (!has_video).then(|| {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .mt(px(32.0))
                        .mx(px(32.0))
                        .mb(px(100.0))
                        .max_w(px(640.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(16.0))
                        .child(icon(i::FILM, 40.0, p.text_secondary))
                        .child(div().font_weight(FontWeight::NORMAL).text_center().child(sharex_ui::line_text::wrapping(self.status.clone())))
                        .when(self.loading, |d| d.child(busy_bar(&p))),
                )
        });
        let viewport_width = f32::from(window.viewport_size().width);
        let controls = self.controls_visible(window).then(|| {
            // 12 above the bottom, at most 500 wide (`PositionControls`).
            let width = (viewport_width - 24.0).clamp(0.0, 500.0);
            div().absolute().bottom(px(12.0)).left_0().right_0().flex().justify_center().child(div().w(px(width)).child(self.controls(window, cx)))
        });
        div()
            .id("video-player")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .text_color(hsla(p.text_secondary))
            .bg(if has_video { hsla(Rgba8::rgb(0x000000)) } else { hsla(p.background_main) })
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| this.on_key(e, w, cx)))
            .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, _, cx| {
                if this.last_pointer != Some(e.position) {
                    this.last_pointer = Some(e.position);
                    this.show_controls();
                    cx.notify();
                }
            }))
            // `VideoClicked`: a click on the picture plays or pauses.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    w.focus(&this.focus, cx);
                    this.toggle_play();
                    cx.notify();
                }),
            )
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, w, cx| {
                if let Some(path) = paths.paths().first().cloned() {
                    this.load(path, w, cx);
                }
            }))
            .child(video)
            .children(empty)
            .children(controls)
    }
}

/// `VideoTrimmer_PlaybackError` with the player's reason. The reference text names
/// Windows and its media components, which is right on Windows only: Linux and macOS play through FFmpeg, and elsewhere
/// there is no player yet (D129). The reason is a clause (`video playback is not available on this system yet`) after the text's
/// full stop, so it starts a sentence of its own.
fn playback_error(message: &str) -> String {
    let text = match std::env::consts::OS {
        "windows" => tr(t::VideoTrimmer_PlaybackError),
        "linux" | "macos" => tr(t::VideoTrimmer_PlaybackErrorFFmpeg),
        _ => tr(t::VideoTrimmer_PlaybackErrorOther),
    };
    text.replace("{0}", &sharex_core::text::sentence(message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_like_the_player() {
        assert_eq!(format_time(0.0), "00:00");
        assert_eq!(format_time(83.9), "01:23");
        assert_eq!(format_time(3725.0), "1:02:05");
        assert_eq!(format_time(-3.0), "00:00");
    }

    #[test]
    fn video_fits_the_viewport() {
        let (x, y, w, h) = fit((1000.0, 500.0), (1920.0, 1080.0));
        assert_eq!((x.round(), y, w.round(), h), (56.0, 0.0, 889.0, 500.0));
        assert_eq!(fit((400.0, 400.0), (100.0, 50.0)), (0.0, 100.0, 400.0, 200.0));
        assert_eq!(fit((0.0, 400.0), (100.0, 50.0)), (0.0, 0.0, 0.0, 0.0));
    }

    #[test]
    fn the_playback_error_names_windows_only_on_windows() {
        let text = playback_error("the reason");
        assert!(text.ends_with(". The reason"), "{text}");
        assert_eq!(text.contains("Windows"), std::env::consts::OS == "windows", "{text}");
        assert_eq!(text.contains("FFmpeg"), matches!(std::env::consts::OS, "linux" | "macos"), "{text}");
    }
}
