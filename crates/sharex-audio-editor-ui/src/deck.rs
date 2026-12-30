//! The deck under the tracks: the clock, the buttons that play and record, and how loud it is.

use crate::layout::exact_time;
use crate::timeline::RED;
use crate::window::AudioEditorWindow;
use gpui::{canvas, div, point, prelude::FluentBuilder, px, size, Bounds, Context, Corners, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, StatefulInteractiveElement, Styled, Window};
use sharex_audio_editor::time::Time;
use sharex_icons::{app as i, audio_editor as ai};
use sharex_l10n::{audio_editor as a, main as mn, tools as t, tr, video_editor as v};
use sharex_media_ui::controls::tool_button;
use sharex_photo_editor_ui::chrome::tooltip_style;
use sharex_theme::photo_editor::colors as c;
use sharex_theme::{Palette, Rgba8};
use sharex_ui::border::ScaledBorder;
use sharex_ui::slider::Slider;
use sharex_ui::tooltip::TooltipExt as _;
use sharex_ui::{hsla, icon};
use std::time::{Duration, Instant};

pub const DECK_HEIGHT: f32 = 60.0;
/// The quietest the meter shows, in decibels.
const FLOOR: f32 = -54.0;
/// Decibels a second that the meter falls by.
const FALL: f32 = 30.0;
/// How long the loudest moment stays marked.
const HOLD: Duration = Duration::from_millis(1200);

/// How loud it is, as the meter shows it: up at once, and slowly down.
pub struct Meter {
    /// In decibels, by channel.
    shown: [f32; 2],
    held: [f32; 2],
    held_at: [Instant; 2],
    /// Something was too loud since the last look.
    over: bool,
    at: Instant,
}

impl Default for Meter {
    fn default() -> Self {
        let now = Instant::now();
        Self { shown: [FLOOR; 2], held: [FLOOR; 2], held_at: [now; 2], over: false, at: now }
    }
}

impl Meter {
    fn update(&mut self, levels: [f32; 2], now: Instant) {
        let fallen = now.saturating_duration_since(self.at).as_secs_f32() * FALL;
        self.at = now;
        for side in 0..2 {
            let level = if levels[side] > 0.0 { (20.0 * levels[side].log10()).max(FLOOR) } else { FLOOR };
            self.shown[side] = level.max(self.shown[side] - fallen).max(FLOOR);
            if level >= self.held[side] || now.saturating_duration_since(self.held_at[side]) > HOLD {
                (self.held[side], self.held_at[side]) = (self.shown[side], now);
            }
            // Exactly as loud as a file goes is not too loud.
            self.over |= levels[side] > 1.0;
        }
    }

    /// Whether it still goes down.
    pub fn is_falling(&self) -> bool {
        self.shown.iter().chain(&self.held).any(|&l| l > FLOOR)
    }
}

/// How far along the meter `level` decibels are.
fn along(level: f32) -> f32 {
    ((level - FLOOR) / -FLOOR).clamp(0.0, 1.0)
}

impl AudioEditorWindow {
    pub(crate) fn update_meter(&mut self) {
        let levels = self.recording_level().or_else(|| self.player.levels().map(|l| l.all));
        self.meter.update(levels.unwrap_or_default(), Instant::now());
    }

    pub(crate) fn render_deck(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let any = !self.project().is_empty() && self.recording.is_none();
        let playing = self.player.is_playing() && self.recording.is_none();
        let recording = self.recording.is_some();
        let now = if recording { self.recording_end() } else { self.player.position() };
        let below = match self.selection.range() {
            Some((from, to)) => format!("{} – {}  ({})", exact_time(from), exact_time(to), exact_time(to - from)),
            None => format!("/ {}", exact_time(self.shown_duration().max(Time::ZERO))),
        };
        let clock = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .whitespace_nowrap()
            .child(div().text_size(px(22.0)).line_height(px(26.0)).font_weight(FontWeight::SEMIBOLD).text_color(hsla(if recording { RED } else { c::WHITE })).child(exact_time(now)))
            .child(div().text_size(px(11.0)).text_color(hsla(c::TEXT_DIM)).child(below));
        div()
            .flex_none()
            .h(px(DECK_HEIGHT))
            .px(px(14.0))
            .flex()
            .items_center()
            .gap(px(12.0))
            .bg(hsla(c::CHROME))
            .scaled_border_t(2.0)
            .border_color(hsla(c::GUTTER))
            .child(clock)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(tool_button("ae-start", i::ARROW_LEFT_TO_LINE, tr(v::GoToStart), any, false, cx.listener(|this, _, _, cx| this.seek(Time::ZERO, cx))).size(32.0, 30.0).icon_size(18.0))
                    .child(self.play_button(playing, any, p, cx))
                    .child(tool_button("ae-end", i::ARROW_RIGHT_TO_LINE, tr(v::GoToEnd), any, false, cx.listener(|this, _, _, cx| this.seek(this.project().duration(), cx))).size(32.0, 30.0).icon_size(18.0))
                    .child(tool_button("ae-loop", ai::LOOP, tr(a::Loop), !recording, self.player.is_looping(), cx.listener(|this, _, _, cx| this.toggle_loop(cx))).size(32.0, 30.0).icon_size(18.0))
                    .child(div().w(px(10.0)))
                    .child(self.record_button(p, cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(6.0))
                    .child(self.meter_view(cx))
                    .child(div().w(px(4.0)))
                    .child(tool_button("ae-mute", if self.preview_volume() > 0.0 { i::VOLUME } else { i::MUTE }, tr(if self.preview_volume() > 0.0 { t::VideoPlayer_Mute } else { t::VideoPlayer_Unmute }), true, false, cx.listener(|this, _, _, cx| this.toggle_mute(cx))))
                    .child(Slider::new("ae-preview-volume", self.preview_volume(), 0.0, 1.0).compact().step(0.01).small_change(0.05).large_change(0.2).width(84.0).name(tr(t::VideoPlayer_Volume)).on_change(sharex_ui::fields::by_value(cx, |this: &mut Self, volume: f32, _, cx| {
                        this.set_preview_volume(volume, false, cx);
                    }))),
            )
    }

    fn play_button(&self, playing: bool, enabled: bool, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tip = tr(if playing { t::AnimatedGifTrimmer_Pause } else { t::AnimatedGifTrimmer_Play });
        let button = sharex_ui::a11y::button(div().id("ae-play"), tip)
            .flex_none()
            .size(px(40.0))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(sharex_ui::accent_gradient(p))
            .child(icon(if playing { i::PAUSE } else { i::PLAY }, 20.0, p.accent_foreground).on_accent(true))
            .map(|d| if enabled { d.hover(|s| s.opacity(0.88)).tip_styled(tip, tooltip_style()) } else { d.opacity(0.35) });
        let button = sharex_ui::focus::tab_stop(button, enabled, p);
        if enabled { button.on_click(cx.listener(|this, _, _, cx| this.toggle_play(cx))) } else { button }
    }

    /// The button that records and stops, and beside it the one that says what is recorded.
    fn record_button(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let on = self.recording.is_some();
        let name = tr(if on { a::StopRecording } else { mn::ScreenRecorderBar_Record });
        let button = sharex_ui::a11y::button(div().id("ae-record"), name)
            .h(px(32.0))
            .px(px(12.0))
            .gap(px(7.0))
            .flex()
            .items_center()
            .whitespace_nowrap()
            .rounded_l(px(5.0))
            .when(on, |d| d.rounded_r(px(5.0)))
            .bg(hsla(RED.with_alpha(if on { 0xFF } else { 0x30 })))
            .hover(|s| s.bg(hsla(RED.with_alpha(if on { 0xD8 } else { 0x50 }))))
            .text_color(hsla(c::WHITE))
            .font_weight(FontWeight::SEMIBOLD)
            .child(icon(if on { i::STOP } else { ai::RECORD }, 14.0, if on { c::WHITE } else { RED }))
            .child(name);
        let button = sharex_ui::focus::tab_stop(button, true, p).on_click(cx.listener(|this, _, window, cx| this.toggle_recording(window, cx)));
        let choose = sharex_ui::a11y::button(div().id("ae-record-what").debug_selector(|| "ae-record-what".into()), tr(a::WhatToRecord))
            .h(px(32.0))
            .w(px(20.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_r(px(5.0))
            .bg(hsla(RED.with_alpha(0x30)))
            .hover(|s| s.bg(hsla(RED.with_alpha(0x50))))
            .child(icon(i::CHEVRON_DOWN, 12.0, c::TEXT))
            .tip_styled(tr(a::WhatToRecord), tooltip_style())
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e, window, cx| this.record_menu_at(e, window, cx)));
        div().flex().gap(px(1.0)).child(button).when(!on, |d| d.child(choose))
    }

    fn meter_view(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (shown, held, over) = (self.meter.shown, self.meter.held, self.meter.over);
        let bars = canvas(|_, _, _| (), move |bounds: Bounds<Pixels>, _, window: &mut Window, _| {
            // Green, then yellow from -12 dB and red from -3 dB on.
            const ZONES: [(f32, f32, Rgba8); 3] = [(FLOOR, -12.0, Rgba8::rgb(0x4CB782)), (-12.0, -3.0, Rgba8::rgb(0xE2C044)), (-3.0, 0.0, RED)];
            let (width, height) = (f32::from(bounds.size.width), (f32::from(bounds.size.height) - 3.0) / 2.0);
            let bar = |side: usize, from: f32, to: f32| Bounds::new(point(bounds.origin.x + px(from * width), bounds.origin.y + px(side as f32 * (height + 3.0))), size(px((to - from) * width), px(height)));
            for side in 0..2 {
                for (from, to, color) in ZONES {
                    window.paint_quad(gpui::fill(bar(side, along(from), along(to)), hsla(color.with_alpha(0x28))));
                    if shown[side] > from {
                        window.paint_quad(gpui::fill(bar(side, along(from), along(to.min(shown[side]))), hsla(color)));
                    }
                }
                if held[side] > FLOOR {
                    let at = along(held[side]);
                    window.paint_quad(gpui::fill(bar(side, (at - 2.0 / width).max(0.0), at), hsla(c::WHITE)).corner_radii(Corners::default()));
                }
            }
        })
        .size_full();
        // The lamp that stays on once something was too loud.
        let lamp = div().id("ae-over").flex_none().w(px(8.0)).h(px(17.0)).rounded(px(2.0)).bg(hsla(if over { RED } else { c::FIELD_BORDER })).when(over, |d| {
            sharex_ui::a11y::button(d, tr(a::TooLoud)).cursor_pointer().tip_styled(tr(a::TooLoud), tooltip_style()).on_click(cx.listener(|this, _, _, cx| {
                this.meter.over = false;
                cx.notify();
            }))
        });
        div().flex_none().flex().items_center().gap(px(3.0)).child(div().w(px(170.0)).h(px(17.0)).child(bars)).child(lamp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_meter_rises_at_once_and_falls_slowly() {
        let mut m = Meter::default();
        let start = m.at;
        let after = |s: f32| start + Duration::from_secs_f32(s);
        m.update([1.0, 0.1], after(0.1));
        assert!((m.shown[0] - 0.0).abs() < 1e-4 && (m.shown[1] + 20.0).abs() < 1e-3 && !m.over);
        m.update([0.0, 0.0], after(0.6));
        assert!((m.shown[0] + 15.0).abs() < 0.1, "{:?}", m.shown);
        assert_eq!(m.held[0], 0.0, "the loudest moment stays marked");
        m.update([1.01, 0.0], after(0.7));
        assert!(m.over && m.is_falling());
        m.update([0.0, 0.0], after(5.0));
        m.update([0.0, 0.0], after(9.0));
        assert!(!m.is_falling() && m.over);
        assert_eq!((along(FLOOR), along(0.0), along(6.0)), (0.0, 1.0, 1.0));
    }
}
