//! The heads of the tracks, on the left of them: their names, volume and balance, and whether they are heard. And what is
//! there before there are any tracks.

use crate::layout::{self, HEAD_WIDTH, RULER_HEIGHT};
use crate::timeline::track_color;
use crate::window::AudioEditorWindow;
use gpui::{div, prelude::FluentBuilder, px, AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window};
use sharex_audio_editor::model::{Id, Track, VOLUMES};
use sharex_core::locale::decimal;
use sharex_icons::{app as i, audio_editor as ai};
use sharex_l10n::{audio_editor as a, history as hi, main as mn, tools as t, tr, video_editor as v};
use sharex_media_ui::controls::{accent_button, tool_button};
use sharex_media_ui::lists::HasLists as _;
use sharex_photo_editor_ui::chrome::tooltip_style;
use sharex_photo_editor_ui::controls;
use sharex_theme::photo_editor::colors as c;
use sharex_theme::Palette;
use sharex_ui::border::ScaledBorder;
use sharex_ui::flyout::FlyoutEntry;
use sharex_ui::slider::Slider;
use sharex_ui::tooltip::TooltipExt as _;
use sharex_ui::{hsla, icon};

/// The loudest that the sliders go to: more is rarely wanted, and the rest has more room.
pub const LOUDEST: f64 = 12.0;

/// A volume in decibels as text, in the region's number format.
pub fn decibels(volume: f64) -> String {
    let number = if volume <= VOLUMES.0 { "-∞".to_owned() } else { decimal((volume * 10.0).round() / 10.0 + 0.0, 1) };
    tr(a::Decibels).replace("{0}", &number)
}

/// A balance as text: how far it is to the left (below zero) or the right.
pub fn balance(pan: f64) -> String {
    format!("{:.0}%", (pan * 100.0).round() + 0.0)
}

impl AudioEditorWindow {
    pub(crate) fn render_heads(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tracks = self.project().tracks.clone();
        let heads: Vec<AnyElement> = tracks.iter().enumerate().map(|(n, track)| self.track_head(track, n, p, window, cx)).collect();
        div()
            .flex_none()
            .w(px(HEAD_WIDTH))
            .flex()
            .flex_col()
            .bg(hsla(c::DEEP))
            .scaled_border_r(1.0)
            .border_color(hsla(c::GUTTER))
            .child(
                div()
                    .flex_none()
                    .h(px(RULER_HEIGHT))
                    .bg(hsla(c::CHROME))
                    .px(px(6.0))
                    .flex()
                    .items_center()
                    .child(
                        sharex_ui::focus::tab_stop(sharex_ui::a11y::button(div().id("ae-add-track"), tr(a::AddTrack)), true, p)
                            .h(px(20.0))
                            .px(px(6.0))
                            .gap(px(5.0))
                            .flex()
                            .items_center()
                            .rounded(px(3.0))
                            .whitespace_nowrap()
                            .hover(|s| s.bg(hsla(c::HOVER)))
                            .child(icon(i::PLUS, 12.0, c::TEXT))
                            .child(tr(a::AddTrack))
                            .on_click(cx.listener(|this, _, _, cx| this.add_track(cx))),
                    ),
            )
            .child(div().relative().flex_1().min_h_0().w_full().overflow_hidden().children(heads))
    }

    fn track_head(&self, track: &Track, index: usize, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let id = track.id;
        let height = self.timeline.height;
        let active = self.track == Some(id);
        let quiet = !self.project().is_heard(track);
        let name = self.track_name(track);
        let naming = self.renaming.as_ref().filter(|r| r.track == id).map(|r| r.state.clone());
        let toggle = |key: &'static str, icon, tip, on, set: fn(&mut Track), cx: &mut Context<Self>| {
            div().id((key, id.0 as usize)).child(tool_button("b", icon, tip, true, on, cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| this.change_track(id, cx, set))).size(22.0, 20.0).icon_size(13.0))
        };
        let title = match naming {
            Some(state) => div().flex_1().min_w_0().child(controls::text_box(&state, tr(hi::HistoryWindow_Rename), 20.0, window, cx)).into_any_element(),
            None => div()
                .id(("ae-track-name", id.0 as usize))
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(hsla(if quiet { c::TEXT_DISABLED } else if active { c::WHITE } else { c::TEXT }))
                .tip_styled(name.clone(), tooltip_style())
                .child(SharedString::from(name))
                .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                    if e.click_count() == 2 {
                        this.rename_track(id, window, cx);
                    }
                }))
                .into_any_element(),
        };
        div()
            .id(("ae-track", id.0 as usize))
            .absolute()
            .top(px(layout::top(index, height) - self.timeline.view.scroll_y))
            .left_0()
            .right_0()
            .h(px(height))
            .flex()
            .overflow_hidden()
            .bg(hsla(if active { c::HOVER } else { c::CHROME }))
            .child(div().flex_none().w(px(4.0)).h_full().bg(hsla(track_color(track.color))))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(8.0))
                    .py(px(5.0))
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .h(px(22.0))
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .child(title)
                            .when(track.effects.iter().any(|e| e.on), |d| d.child(div().px(px(2.0)).child(icon(i::SLIDERS, 12.0, p.accent_icon))))
                            .child(toggle("ae-mute", if track.muted { i::MUTE } else { i::VOLUME }, tr(if track.muted { t::VideoPlayer_Unmute } else { t::VideoPlayer_Mute }), track.muted, |t| t.muted = !t.muted, cx))
                            .child(toggle("ae-solo", ai::SOLO, tr(a::Solo), track.solo, |t| t.solo = !t.solo, cx)),
                    )
                    .child(self.head_slider(id, "ae-head-volume", i::VOLUME, tr(v::Volume), track.volume.min(LOUDEST), (VOLUMES.0, LOUDEST), 0.5, decibels(track.volume), |t, v| t.volume = v, cx))
                    .when(height >= 78.0, |d| d.child(self.head_slider(id, "ae-head-balance", i::MOVE_HORIZONTAL, tr(a::Balance), track.pan, (-1.0, 1.0), 0.05, balance(track.pan), |t, v| t.pan = v, cx))),
            )
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                this.track = Some(id);
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                this.track = Some(id);
                let entries = this.track_entries(id, window, cx);
                this.open_menu(e.position, entries, cx);
            }))
            .into_any_element()
    }

    /// A small slider of a track's head. A double click on its icon puts it back in the middle.
    #[allow(clippy::too_many_arguments)]
    fn head_slider(&self, id: Id, key: &'static str, sign: &'static str, name: &'static str, value: f64, range: (f64, f64), step: f64, text: String, set: fn(&mut Track, f64), cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity().downgrade();
        let number = id.0 as usize;
        div()
            .h(px(20.0))
            .flex()
            .items_center()
            .gap(px(5.0))
            .child(
                div()
                    .id((SharedString::from(format!("{key}-sign")), number))
                    .flex_none()
                    .tip_styled(format!("{name}\n{}", tr(v::DoubleClickToReset)), tooltip_style())
                    .child(icon(sign, 12.0, c::TEXT_DIM))
                    .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                        if e.click_count() == 2 {
                            this.change_track(id, cx, |t| set(t, 0.0));
                        }
                    })),
            )
            .child(
                Slider::new((key, number), value as f32, range.0 as f32, range.1 as f32)
                    .compact()
                    .step(step as f32)
                    .small_change(step as f32)
                    .large_change(step as f32 * 6.0)
                    .fill()
                    .name(name)
                    .on_change(sharex_ui::fields::by_value(cx, move |this: &mut Self, value: f32, _, cx| {
                        this.edit_open(&format!("{key}-{}", id.0), cx, |p| p.track_mut(id).map(|t| set(t, f64::from(value))));
                    }))
                    .on_commit(move |_, cx| {
                        let _ = view.update(cx, |this, cx| this.finish_edit(cx));
                    }),
            )
            .child(div().flex_none().w(px(50.0)).text_right().whitespace_nowrap().text_size(px(11.0)).text_color(hsla(c::TEXT_DIM)).child(text))
    }

    /// What can be done with a track.
    pub(crate) fn track_entries(&self, id: Id, window: &Window, cx: &mut Context<Self>) -> Vec<FlyoutEntry> {
        let at = self.project().tracks.iter().position(|t| t.id == id);
        let last = self.project().tracks.len().saturating_sub(1);
        vec![
            self.entry(tr(hi::HistoryWindow_Rename), i::EDIT, "", window, cx, move |this, w, cx| this.rename_track(id, w, cx)).enabled(at.is_some()),
            self.entry(tr(a::DuplicateTrack), i::DUPLICATE, "", window, cx, move |this, _, cx| {
                this.edit(cx, |p| p.duplicate_track(id));
            })
            .enabled(at.is_some()),
            self.entry(tr(mn::HotkeySettingsWindow_MoveUp), i::ARROW_UP, "", window, cx, move |this, _, cx| this.edit(cx, |p| p.move_track(id, -1))).enabled(at.is_some_and(|n| n > 0)),
            self.entry(tr(mn::HotkeySettingsWindow_MoveDown), i::ARROW_DOWN, "", window, cx, move |this, _, cx| this.edit(cx, |p| p.move_track(id, 1))).enabled(at.is_some_and(|n| n < last)),
            FlyoutEntry::Separator,
            self.entry(tr(a::RemoveTrack), i::TRASH, "", window, cx, move |this, _, cx| this.edit(cx, |p| p.remove_track(id))).enabled(at.is_some()),
        ]
    }

    /// What there is before there is any sound: how to begin.
    pub(crate) fn start_screen(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let button = |id: &'static str, sign: &'static str, name: &'static str| {
            accent_button(id, name, true, p).h(px(34.0)).px(px(18.0)).gap(px(8.0)).rounded(px(5.0)).child(icon(sign, 16.0, p.accent_foreground).on_accent(true)).child(name)
        };
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(hsla(c::DEEP))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(18.0))
            .child(icon(i::AUDIO, 44.0, c::TEXT_DIM))
            .child(div().max_w(px(460.0)).text_center().text_size(px(13.0)).text_color(hsla(c::TEXT_DIM)).child(tr(a::StartHint)))
            .child(
                div()
                    .flex()
                    .gap(px(10.0))
                    .child(button("ae-begin-add", i::FOLDER_OPEN, tr(a::AddAudio)).on_click(cx.listener(|this, _, w, cx| this.browse_audio(w, cx))))
                    .child(button("ae-begin-record", i::MICROPHONE, tr(mn::ScreenRecorderBar_Record)).on_click(cx.listener(|this, _, w, cx| this.toggle_recording(w, cx)))),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_read_well() {
        let dot = sharex_core::locale::decimal_separator();
        assert_eq!([-60.0, -0.04, 3.0, -12.25].map(decibels), ["-∞ dB", "0.0 dB", "3.0 dB", "-12.3 dB"].map(|t| t.replace('.', &dot)));
        assert_eq!([-1.0, -0.001, 0.25].map(balance), ["-100%", "0%", "25%"]);
    }
}
