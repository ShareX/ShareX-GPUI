//! The Video player window: one video, a bar to go anywhere in it and the transport, on what the Video editor's window is
//! made of. In fullscreen there is only the picture, and the controls over it hide while it plays.

use crate::controls::{palette, tool_button};
use crate::host::{PlaysVideo, Viewer};
use crate::single::{self, OneVideo, Opened};
use crate::{viewer, TitleIcon};
use gpui::{
    div, prelude::FluentBuilder, px, size, App, Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseMoveEvent, ParentElement, Pixels,
    Point, Render, StatefulInteractiveElement, Styled, Window,
};
use sharex_icons::app as i;
use sharex_l10n::{tools as t, tr};
use sharex_theme::photo_editor::colors as c;
use sharex_ui::slider::Slider;
use sharex_ui::{hsla, message_box, own_frame, Theme};
use sharex_video_editor::model::Project;
use sharex_video_editor::time::Time;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long the controls stay over a video that plays in fullscreen after the pointer last moved.
const CONTROLS_TIMEOUT: Duration = Duration::from_secs(3);

/// What the application gives the player.
#[derive(Clone, Default)]
pub struct VideoPlayerServices {
    /// ShareX's icon at a size in pixels, for the title bar.
    pub title_icon: Option<TitleIcon>,
    /// The screen the window opens on.
    pub screen: Option<sharex_ui::window_place::TargetScreen>,
}

pub struct VideoPlayerWindow {
    services: VideoPlayerServices,
    video: Opened,
    viewer: Viewer,
    /// The bar is held, and whether the video plays on after it.
    seeking: Option<bool>,
    /// When something was last done, and where the pointer was: the system also reports one that hasn't moved.
    last_used: Instant,
    pointer: Option<Point<Pixels>>,
    over_controls: bool,
    /// Whether the video played before the picture was last pressed, and where it was: a double click changes neither.
    pressed: (bool, Time),
    focus: FocusHandle,
}

/// Opens the player, playing `file` when given.
pub fn show(services: VideoPlayerServices, file: Option<PathBuf>, cx: &mut App) -> gpui::Task<anyhow::Result<gpui::AnyWindowHandle>> {
    let sizes = [size(px(1100.0), px(720.0)), size(px(560.0), px(360.0))];
    single::show(services.screen, tr(t::VideoPlayer_Title), sizes, file, move |window, cx| VideoPlayerWindow::new(services, window, cx), cx)
}

impl VideoPlayerWindow {
    fn new(services: VideoPlayerServices, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let video = Opened::default();
        let viewer = Viewer::new(video.project.clone(), cx);
        let focus = sharex_ui::focus::initial_focus(window, cx);
        cx.on_focus_lost(window, |this, window, cx| window.focus(&this.focus.clone(), cx)).detach();
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                // The user may have put a missing file back meanwhile.
                this.viewer.retry();
            } else {
                // The bar isn't held any more either.
                this.end_seek();
            }
            cx.notify();
        })
        .detach();
        Self { services, video, viewer, seeking: None, last_used: Instant::now(), pointer: None, over_controls: false, pressed: (false, Time::ZERO), focus }
    }

    /// The bar is moved to `time`. Playback waits until it is let go.
    fn seek_to(&mut self, time: Time, cx: &mut Context<Self>) {
        if self.seeking.is_none() {
            self.seeking = Some(self.viewer.player.is_playing());
            self.viewer.player.pause();
        }
        self.seek(time, cx);
    }

    fn end_seek(&mut self) {
        if self.seeking.take() == Some(true) {
            self.viewer.player.play();
        }
    }

    /// Whether the controls are shown over the picture in fullscreen.
    fn shows_controls(&self) -> bool {
        !self.viewer.player.is_playing() || self.seeking.is_some() || self.over_controls || self.last_used.elapsed() < CONTROLS_TIMEOUT
    }

    fn change_volume(&mut self, by: f32, cx: &mut Context<Self>) {
        self.viewer.change_volume(by);
        cx.notify();
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if message_box::blocks(window.window_handle(), cx) {
            return;
        }
        let m = &e.keystroke.modifiers;
        let key = e.keystroke.key.as_str();
        let plain = !m.control && !m.alt && !m.shift && !m.platform;
        match key {
            "o" if sharex_ui::keys::ctrl_held(m) && !m.alt && !m.shift => self.browse(window, cx),
            "enter" if m.alt => window.toggle_fullscreen(),
            _ if !plain => return,
            "f11" => window.toggle_fullscreen(),
            "escape" if window.is_fullscreen() => window.toggle_fullscreen(),
            "left" => self.seek_by(-5.0, cx),
            "right" => self.seek_by(5.0, cx),
            "up" => self.change_volume(0.05, cx),
            "down" => self.change_volume(-0.05, cx),
            "m" => {
                self.viewer.toggle_mute();
                cx.notify();
            }
            _ if self.play_shortcut(key, cx) => {}
            _ => return,
        }
        self.last_used = Instant::now();
        cx.stop_propagation();
    }

    /// The bar to go anywhere in the video, over the transport.
    fn controls(&self, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let any = !self.video.project.is_empty();
        let duration = self.video.project.duration().seconds();
        let bar = Slider::new("vp-seek", self.viewer.player.position().seconds() as f32, 0.0, duration.max(0.001) as f32)
            .compact()
            .fill()
            .step(0.0)
            .small_change(1.0)
            .large_change(5.0)
            .name(tr(t::VideoPlayer_Seek))
            .on_change(sharex_ui::fields::by_value(cx, |this: &mut Self, value: f32, _, cx| {
                if !this.video.project.is_empty() {
                    this.seek_to(Time::from_seconds(f64::from(value)), cx);
                }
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
        let (glyph, tip) = if window.is_fullscreen() { (i::SHRINK, t::VideoPlayer_ExitFullscreen) } else { (i::EXPAND, t::VideoPlayer_Fullscreen) };
        let fullscreen = tool_button("vp-fullscreen", glyph, tr(tip), true, false, |_, window, _| window.toggle_fullscreen());
        div()
            .flex_none()
            .flex()
            .flex_col()
            .bg(hsla(c::CHROME))
            .child(div().debug_selector(|| "vp-seek".into()).flex_none().px(px(10.0)).pt(px(6.0)).when(!any, |d| d.opacity(0.35)).child(bar))
            .child(viewer::transport(self, Some(div().ml(px(8.0)).child(fullscreen).into_any_element()), cx))
    }
}

impl PlaysVideo for VideoPlayerWindow {
    fn project(&self) -> &Arc<Project> {
        &self.video.project
    }

    fn viewer(&self) -> &Viewer {
        &self.viewer
    }

    fn viewer_mut(&mut self) -> &mut Viewer {
        &mut self.viewer
    }

    fn focus(&self) -> &FocusHandle {
        &self.focus
    }

    /// With one video, there is nothing to see when it can't be read.
    fn failure(&self) -> Option<String> {
        self.viewer.player.error().or_else(|| self.viewer.player.unseen())
    }

    fn before_moving(&mut self, _: &mut Context<Self>) {
        self.last_used = Instant::now();
    }
}

impl OneVideo for VideoPlayerWindow {
    fn title(&self) -> &'static str {
        tr(t::VideoPlayer_Title)
    }

    fn title_icon(&self) -> Option<&TitleIcon> {
        self.services.title_icon.as_ref()
    }

    fn opened(&self) -> &Opened {
        &self.video
    }

    fn opened_mut(&mut self) -> &mut Opened {
        &mut self.video
    }

    /// A click plays or pauses, a double click goes to fullscreen or back.
    fn picture_pressed(&mut self, clicks: usize, window: &mut Window, cx: &mut Context<Self>) {
        let player = &self.viewer.player;
        if !clicks.is_multiple_of(2) {
            self.pressed = (player.is_playing(), player.position());
            return self.toggle_play(cx);
        }
        // What the first click did is taken back.
        let (played, at) = self.pressed;
        if played {
            player.play();
        } else {
            player.pause();
            self.seek(at, cx);
        }
        window.toggle_fullscreen();
    }

    fn video_opened(&mut self, _: &mut Context<Self>) {
        self.seeking = None;
        self.viewer.player.play();
    }
}

impl Render for VideoPlayerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        self.viewer.poll(Duration::ZERO, window);
        let theme = Theme::get(cx).clone();
        let p = palette(cx);
        let blocker = message_box::owner_blocker(window.window_handle(), cx);
        let (surface, begin) = self.surface(&p, cx);
        let picture = viewer::picture(self, surface, begin);
        let player = self
            .root("video-player", &theme, cx)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if this.pointer.replace(e.position) != Some(e.position) {
                    this.last_used = Instant::now();
                    cx.notify();
                }
            }))
            // The keys go to the window again after a press on a button or the bar.
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, window, cx| window.focus(&this.focus.clone(), cx)));
        let player = if window.is_fullscreen() {
            let controls = self.shows_controls().then(|| {
                let panel = self.controls(window, cx).bg(hsla(c::CHROME.with_alpha(0xE0))).rounded(px(6.0)).overflow_hidden();
                div().absolute().bottom(px(16.0)).left_0().right_0().px(px(16.0)).flex().justify_center().child(
                    panel.id("vp-controls").w_full().max_w(px(760.0)).occlude().on_hover(cx.listener(|this, over: &bool, _, cx| {
                        this.over_controls = *over;
                        cx.notify();
                    })),
                )
            });
            // One that hid under the pointer says nothing when that leaves.
            self.over_controls &= controls.is_some();
            player.child(picture).children(controls)
        } else {
            self.over_controls = false;
            let title_bar = self.title_bar(gpui::Empty.into_any_element(), &p, window, cx);
            player.child(title_bar).child(picture).child(self.controls(window, cx))
        };
        // The frame the window draws itself on Linux.
        let resizable = !message_box::blocks(window.window_handle(), cx);
        own_frame::frame(window, resizable, player.children(blocker))
    }
}

#[cfg(test)]
mod tests;
