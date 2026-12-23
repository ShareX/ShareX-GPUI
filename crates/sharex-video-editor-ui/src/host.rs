//! What the video windows have in common: a project that plays in the window ([`PlaysVideo`]), and for the Video editor and
//! the Video trimmer a timeline under it ([`VideoWindow`]).

use crate::layout::{self, View};
use crate::media::MediaPreviews;
use crate::timeline::{overview_seconds, Drag, Hover, Timeline};
use gpui::{px, App, Context, FocusHandle, MouseDownEvent, Pixels, Point, Render, RenderImage, ScrollEvent, Window};
use sharex_theme::Palette;
use sharex_ui::scroll_bar;
use sharex_video_editor::model::Project;
use sharex_video_editor::player::Player;
use sharex_video_editor::time::Time;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// The player with what the window shows of it.
pub(crate) struct Viewer {
    pub player: Player,
    /// The picture on the stage.
    pub picture: Option<Arc<RenderImage>>,
    volume: f32,
    muted: bool,
}

impl Viewer {
    pub fn new<V: Render>(project: Arc<Project>, cx: &mut Context<V>) -> Self {
        // The player works on threads of its own; this wakes the window.
        let (wake, woken) = async_channel::bounded::<()>(1);
        let player = Player::new(project, move || {
            let _ = wake.try_send(());
        });
        cx.spawn(async move |this, cx| {
            while woken.recv().await.is_ok() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self { player, picture: None, volume: 1.0, muted: false }
    }

    pub fn volume(&self) -> f32 {
        if self.muted { 0.0 } else { self.volume }
    }

    pub fn set_volume(&mut self, volume: f32, muted: bool) {
        (self.volume, self.muted) = (volume.clamp(0.0, 1.0), muted);
        self.player.set_volume(self.volume());
    }

    /// Mutes the preview, or gives it the volume back that it had.
    pub fn toggle_mute(&mut self) {
        let on = self.volume() > 0.0;
        self.set_volume(if self.volume > 0.0 { self.volume } else { 1.0 }, on);
    }

    /// Louder or quieter. Louder is heard, also when it was muted.
    pub fn change_volume(&mut self, by: f32) {
        self.set_volume(self.volume + by, self.muted && by < 0.0);
    }

    /// Tries the files again that could not be read, and gives them.
    pub fn retry(&self) -> HashMap<PathBuf, String> {
        let broken = self.player.broken();
        if !broken.is_empty() {
            self.player.retry();
        }
        broken
    }

    /// Takes in what the player drew, waiting up to `wait` for the picture of the last change.
    pub fn poll(&mut self, wait: Duration, window: &mut Window) {
        if let Some(picture) = self.player.take_picture_within(wait)
            && let Some(pixels) = image::RgbaImage::from_raw(picture.width, picture.height, picture.bgra)
        {
            // The pixels are BGRA already, which is what `RenderImage` takes.
            let image = Arc::new(RenderImage::new([image::Frame::new(pixels)]));
            if let Some(old) = self.picture.replace(image) {
                let _ = window.drop_image(old);
            }
        }
        if self.player.is_playing() {
            window.request_animation_frame();
        }
    }
}

/// A window with a [`Viewer`].
pub(crate) trait PlaysVideo: Render + Sized {
    fn project(&self) -> &Arc<Project>;
    fn viewer(&self) -> &Viewer;
    fn viewer_mut(&mut self) -> &mut Viewer;
    /// What has the keyboard while nothing else needs it.
    fn focus(&self) -> &FocusHandle;

    /// Where the buttons and keys for the start and the end go.
    fn ends(&self) -> (Time, Time) {
        (Time::ZERO, self.project().duration())
    }

    /// Why the stage has no picture to show, if so.
    fn failure(&self) -> Option<String> {
        self.viewer().player.error()
    }

    /// The playhead is about to move, or to play.
    fn before_moving(&mut self, _: &mut Context<Self>) {}

    fn seek(&mut self, time: Time, cx: &mut Context<Self>) {
        self.before_moving(cx);
        self.viewer().player.seek(time);
        cx.notify();
    }

    fn seek_by(&mut self, seconds: f64, cx: &mut Context<Self>) {
        self.seek((self.viewer().player.position() + Time::from_seconds(seconds)).max(Time::ZERO), cx);
    }

    /// Goes `frames` pictures on, or back.
    fn step(&mut self, frames: i64, cx: &mut Context<Self>) {
        self.viewer().player.pause();
        let rate = self.project().canvas.rate;
        let n = rate.frame_at(self.viewer().player.position()) + frames;
        self.seek(rate.time_of(n.max(0)), cx);
    }

    fn toggle_play(&mut self, cx: &mut Context<Self>) {
        self.before_moving(cx);
        self.viewer().player.toggle();
        cx.notify();
    }

    /// Does what a key without others is for in every window. Whether it is for anything.
    fn play_shortcut(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        match key {
            "space" => self.toggle_play(cx),
            "," => self.step(-1, cx),
            "." => self.step(1, cx),
            "home" => self.seek(self.ends().0, cx),
            "end" => self.seek(self.ends().1, cx),
            _ => return false,
        }
        true
    }
}

/// A window with a [`Timeline`] too.
pub(crate) trait VideoWindow: PlaysVideo {
    /// What can be dragged on the timeline, other than the playhead.
    type Grab: Copy + 'static;
    /// The room for something beside the tracks, and the room between that and the start of the timeline.
    const HEADER: f32 = 0.0;
    const MARGIN: f32 = 0.0;

    fn timeline(&self) -> &Timeline<Self::Grab>;
    fn timeline_mut(&mut self) -> &mut Timeline<Self::Grab>;
    fn previews(&self) -> &MediaPreviews;
    fn previews_mut(&mut self) -> &mut MediaPreviews;
    /// Whether nothing is open over the window.
    fn is_free(&self) -> bool;
    /// The time near `time` that the playhead catches on.
    fn catch(&self, time: Time) -> Option<Time>;
    /// A press on the tracks, at a place counted from their corner. Gives what it drags.
    fn press(&mut self, e: &MouseDownEvent, x: f32, y: f32) -> Option<Drag<Self::Grab>>;
    fn drag(&mut self, grab: Self::Grab, at: Point<Pixels>, cx: &mut Context<Self>);
    /// A drag ended: of `grab`, or of the playhead or the overview.
    fn release(&mut self, grab: Option<Self::Grab>, cx: &mut Context<Self>);
    /// Whether an edge that can be dragged is there, or is what is dragged.
    fn is_edge(&self, x: f32, y: f32) -> bool;
    fn drags_edge(&self, grab: Self::Grab) -> bool;
    fn paint_tracks(&self, tracks: gpui::Bounds<Pixels>, p: &Palette, window: &mut Window, cx: &mut App);

    fn context_menu(&mut self, _: &MouseDownEvent, _: &mut Window, _: &mut Context<Self>) {}

    /// The parts of the timeline that are cut off.
    fn left_out(&self) -> Vec<(Time, Time)> {
        Vec::new()
    }

    /// The time the stage shows instead of the playhead's.
    fn peeked(&self) -> Option<Time> {
        self.hovered_picture()
    }

    // The timeline's view.

    fn zoom_timeline(&mut self, factor: f64, cx: &mut Context<Self>) {
        let now = self.viewer().player.position();
        let timeline = self.timeline_mut();
        let width = f32::from(timeline.bounds.get().size.width);
        // Around the playhead when it can be seen, else around the middle.
        let x = timeline.view.x(now);
        let x = if (0.0..=width).contains(&x) { x } else { width / 2.0 };
        timeline.view.zoom_at(factor, x);
        cx.notify();
    }

    fn fit_timeline(&mut self, cx: &mut Context<Self>) {
        let duration = self.project().duration();
        let timeline = self.timeline_mut();
        let width = f32::from(timeline.bounds.get().size.width);
        timeline.view = View { scroll_y: timeline.view.scroll_y, ..View::default() };
        timeline.view.fit(duration, width.max(layout::HEADER_WIDTH));
        cx.notify();
    }

    fn toggle_snapping(&mut self, cx: &mut Context<Self>) {
        let snapping = &mut self.timeline_mut().snapping;
        *snapping = !*snapping;
        cx.notify();
    }

    /// Puts the view where it can be, for tracks `content` high.
    fn settle_view(&mut self, content: f32) {
        let duration = self.project().duration();
        let (playing, now) = (self.viewer().player.is_playing(), self.viewer().player.position());
        let timeline = self.timeline_mut();
        let known = timeline.bounds.get().size;
        let (width, height) = (f32::from(known.width), f32::from(known.height));
        if timeline.fit_next && width > 0.0 && duration > Time::ZERO {
            timeline.fit_next = false;
            timeline.view.fit(duration, width);
        }
        if playing && timeline.drag.is_none() {
            timeline.view.follow(now, width);
        }
        if let Some(top) = timeline.scroll.asked.take() {
            timeline.view.scroll_y = top;
        }
        timeline.view.clamp(duration, (width, height), content);
        timeline.scroll.top.set(timeline.view.scroll_y);
        timeline.scroll.content_height.set(content);
    }

    /// Does what a key is for in both. Whether it is for anything.
    fn view_shortcut(&mut self, command: bool, shift: bool, key: &str, cx: &mut Context<Self>) -> bool {
        match (command, shift, key) {
            (true, false, "=" | "+") => self.zoom_timeline(1.25, cx),
            (true, false, "-") => self.zoom_timeline(0.8, cx),
            (true, false, "0") => self.fit_timeline(cx),
            (false, false, "n") => self.toggle_snapping(cx),
            (false, false, "left") => self.step(-1, cx),
            (false, false, "right") => self.step(1, cx),
            (false, true, "left") => self.seek_by(-1.0, cx),
            (false, true, "right") => self.seek_by(1.0, cx),
            (false, false, key) => return self.play_shortcut(key, cx),
            _ => return false,
        }
        true
    }

    // The mouse on the timeline.

    /// Mouse positions on the tracks, from their corner under the ruler.
    fn on_tracks(&self, at: Point<Pixels>) -> (f32, f32) {
        let o = self.timeline().bounds.get().origin;
        (f32::from(at.x - o.x), f32::from(at.y - o.y))
    }

    fn timeline_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus().clone(), cx);
        self.timeline_mut().hover = None;
        let (x, y) = self.on_tracks(e.position);
        let drag = if y < 0.0 { Some(Drag::Playhead) } else { self.press(e, x, y) };
        self.timeline_mut().drag = drag;
        if matches!(drag, Some(Drag::Playhead)) {
            self.timeline_move(e.position, cx);
        }
        cx.notify();
    }

    fn timeline_move(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        match self.timeline().drag {
            Some(Drag::Playhead) => self.playhead_to(self.on_tracks(at).0, cx),
            Some(Drag::Overview { hold }) => {
                let seconds = overview_seconds(self.project());
                let timeline = self.timeline_mut();
                let o = timeline.overview.get();
                let width = f32::from(o.size.width).max(1.0);
                let part = f64::from((f32::from(at.x - o.origin.x) - hold) / width);
                timeline.view.scroll = part * seconds * timeline.view.zoom;
                cx.notify();
            }
            Some(Drag::Own(grab)) => self.drag(grab, at, cx),
            None => {}
        }
    }

    fn timeline_up(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.timeline_mut().drag.take() else { return };
        self.timeline_mut().caught = None;
        self.release(if let Drag::Own(grab) = drag { Some(grab) } else { None }, cx);
        cx.notify();
    }

    /// The time a click at a place on the tracks is for. It catches on cuts, as cuts catch on the playhead.
    fn time_at(&self, x: f32) -> Time {
        let time = self.timeline().view.time(x).max(Time::ZERO);
        let caught = if self.timeline().snapping { self.catch(time) } else { None };
        self.project().canvas.rate.snap(caught.unwrap_or(time))
    }

    fn playhead_to(&mut self, x: f32, cx: &mut Context<Self>) {
        let time = self.time_at(x);
        self.seek(time, cx);
    }

    fn timeline_wheel(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) {
        let (dx, dy) = sharex_ui::wheel::notches(e.delta, e.modifiers.shift);
        let (x, _) = self.on_tracks(e.position);
        let timeline = self.timeline_mut();
        // Over the tracks' heads and the scroll bar the wheel goes through the tracks.
        let place = timeline.scroll.place.get();
        let on_bar = timeline.scroll.content_height.get() > f32::from(place.size.height) && e.position.x >= place.right() - px(scroll_bar::SIZE);
        if sharex_ui::keys::ctrl_held(&e.modifiers) {
            timeline.view.zoom_at(1.25f64.powf(dy), x.max(0.0));
        } else if e.modifiers.shift || x < -Self::MARGIN || on_bar {
            timeline.view.scroll_y -= dy as f32 * 60.0;
        } else {
            timeline.view.scroll -= (dx + dy) * 90.0;
        }
        cx.notify();
    }

    // The pointer over the timeline, with nothing pressed.

    fn timeline_hover(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let hover = Hover { x: self.on_tracks(at).0, picture: !self.viewer().player.is_playing() };
        self.timeline_mut().hover = self.is_free().then_some(hover);
        cx.notify();
    }

    /// Shows the playhead's picture again, until the pointer moves over the timeline.
    fn end_hover(&mut self, cx: &mut Context<Self>) {
        if self.timeline_mut().hover.take().is_some() {
            cx.notify();
        }
    }

    /// The window is drawn with the pointer outside it, or not. The timeline goes to the window's edges, and Windows sends no
    /// event when the pointer leaves there.
    fn track_leaving(&mut self, outside: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.timeline_mut().inside, !outside) && outside {
            self.pointer_left(cx);
        }
    }

    fn pointer_left(&mut self, cx: &mut Context<Self>) {
        self.timeline_mut().pointer = None;
        self.end_hover(cx);
    }

    /// The time under the pointer, while there is something of the project there.
    fn hover_time(&self) -> Option<Time> {
        let time = self.time_at(self.timeline().hover?.x);
        (!self.project().is_empty() && time <= self.project().duration()).then_some(time)
    }

    /// The time under the pointer when the stage shows its picture instead of the playhead's.
    fn hovered_picture(&self) -> Option<Time> {
        self.timeline().hover.filter(|h| h.picture)?;
        self.hover_time().filter(|_| !self.viewer().player.is_playing())
    }

    /// Tries the files again that could not be read.
    fn retry_files(&mut self, cx: &mut Context<Self>) {
        let broken = self.viewer().retry();
        // Their previews failed as well, unless they were made before.
        for media in self.project().media.iter().filter(|m| broken.contains_key(&m.path)) {
            self.previews().retry(media);
        }
        if !broken.is_empty() {
            cx.notify();
        }
    }
}
