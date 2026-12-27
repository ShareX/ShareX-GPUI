//! The properties of what is selected, on the right of the tracks: of a clip or a part of the time, of the track that is
//! worked on, and of the whole project.

use crate::heads::{balance, decibels, LOUDEST};
use crate::window::AudioEditorWindow;
use gpui::{div, prelude::FluentBuilder, px, AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, Window};
use sharex_audio_editor::edit::{Selection, Target};
use sharex_audio_editor::model::{Clip, Id, Track, PITCHES, RATES, SPEEDS, VOLUMES};
use sharex_audio_editor::time::{format_time, Time};
use sharex_core::locale::decimal;
use sharex_icons::app as i;
use sharex_l10n::{audio_editor as a, image_effects as fx, photo_editor as ph, tools as t, tr, video_editor as v};
use sharex_media_ui::controls::{check_row, panel_strip, row, scrolled, slide, slider, tool_button, Section, Slide};
use sharex_media_ui::lists::HasLists as _;
use sharex_media_ui::timeline::seconds_text;
use sharex_theme::photo_editor::colors as c;
use sharex_theme::Palette;
use sharex_ui::hsla;

const WIDTH: f32 = 288.0;
const COMBO_WIDTH: f32 = 130.0;

impl AudioEditorWindow {
    /// A group of properties, folded when the user folded it.
    pub(crate) fn section(&self, id: &'static str, title: impl Into<SharedString>, cx: &mut Context<Self>) -> Section {
        let view = cx.entity().downgrade();
        Section::new(id, title, !self.folded.contains(id), move |_, cx| {
            let _ = view.update(cx, |this, cx| {
                if !this.folded.remove(id) {
                    this.folded.insert(id);
                }
                cx.notify();
            });
        })
    }

    /// Ends the change a slider makes, when it is let go.
    pub(crate) fn committer(&self, cx: &mut Context<Self>) -> impl Fn(&mut Window, &mut gpui::App) + use<> {
        let view = cx.entity().downgrade();
        move |_, cx| {
            let _ = view.update(cx, |this, cx| this.finish_edit(cx));
        }
    }

    pub(crate) fn render_inspector(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut cards = Vec::new();
        match &self.selection {
            Selection::Range { from, to, .. } => {
                cards.push(self.range_card(*from, *to, cx));
                // The clip it is in, whose effects can learn from it.
                cards.extend(self.clip_in_range().cloned().map(|clip| self.clip_card(&clip, p, window, cx)));
            }
            Selection::Clips(clips) => match clips[..] {
                [id] => cards.extend(self.project().clip(id).cloned().map(|clip| self.clip_card(&clip, p, window, cx))),
                _ => {
                    // What they have in common can be changed for all of them.
                    let target = Target::Clips(clips.clone());
                    let title = tr(v::ClipsSelected).replace("{0}", &clips.len().to_string());
                    cards.push(self.section("ae-sec-clips", title, cx).children(self.effect_rows("ae-add-clips", target, p, window, cx)).into_any_element());
                }
            },
            Selection::None => {}
        }
        cards.extend(self.track.map(|id| self.track_card(id, p, window, cx)));
        cards.push(self.project_card(p, window, cx));
        div().flex_none().w(px(WIDTH)).h_full().ml(px(2.0)).flex().flex_col().overflow_hidden().bg(hsla(c::CHROME)).child(panel_strip(tr(ph::EditorCommands_Properties), None)).child(scrolled(
            "ae-inspector-list",
            div().id("ae-inspector").flex().flex_col().children(cards),
            &self.inspector_scroll,
            cx,
        ))
    }

    fn range_card(&self, from: Time, to: Time, cx: &mut Context<Self>) -> AnyElement {
        self.section("ae-sec-range", tr(ph::ReplaceColorEditor_Selection), cx)
            .child(row(tr(v::Duration), format_time(to - from)))
            .child(div().text_color(hsla(c::TEXT_DIM)).child(tr(a::RangeHint)))
            .child(self.add_effect_button("ae-add-range", None, cx))
            .into_any_element()
    }

    /// A slider that changes something of a clip.
    pub(crate) fn clip_slider(&self, clip: Id, slide_: Slide, cx: &mut Context<Self>, set: impl Fn(&mut Clip, f64) + 'static) -> AnyElement {
        let name = slide_.id;
        let change = sharex_ui::fields::by_value(cx, move |this: &mut Self, value: f64, _, cx| {
            this.edit_open(&format!("{name}-{}", clip.0), cx, |p| p.clip_mut(clip).map(|c| set(c, value)));
        });
        slide(slide_, change, self.committer(cx)).into_any_element()
    }

    fn clip_card(&self, clip: &Clip, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let id = clip.id;
        let muted = clip.muted;
        let longest = clip.length.seconds().min(10.0);
        let fade = |id: &'static str, label: &'static str, value: Time| slider(id, label, value.seconds(), (0.0, longest), 0.05, 0.0, seconds_text(value.seconds(), 2));
        let mute = tool_button("ae-clip-mute", if muted { i::MUTE } else { i::VOLUME }, tr(if muted { t::VideoPlayer_Unmute } else { t::VideoPlayer_Mute }), true, muted, cx.listener(move |this, _, _, cx| {
            this.edit(cx, |p| p.clip_mut(id).map(|c| c.muted = !c.muted));
        }));
        self.section("ae-sec-clip", self.clip_name(clip), cx)
            .trailing(mute)
            .child(row(tr(v::Duration), format_time(clip.length)))
            .when(!muted, |d| {
                d.child(self.clip_slider(id, slider("ae-clip-volume", tr(v::Volume), clip.volume, (VOLUMES.0, VOLUMES.1), 0.5, 0.0, decibels(clip.volume)), cx, |c, v| c.volume = v))
                    .child(self.clip_slider(id, fade("ae-fade-in-length", tr(v::FadeIn), clip.fade_in), cx, |c, v| c.fade_in = Time::from_seconds(v).min(c.length - c.fade_out)))
                    .child(self.clip_slider(id, fade("ae-fade-out-length", tr(v::FadeOut), clip.fade_out), cx, |c, v| c.fade_out = Time::from_seconds(v).min(c.length - c.fade_in)))
                    .children(self.speed_rows(clip, p, cx))
                    .children(self.effect_rows("ae-add-clip", Target::Clips(vec![id]), p, window, cx))
            })
            .into_any_element()
    }

    /// A slider that changes something of a track.
    fn track_slider(&self, track: Id, slide_: Slide, cx: &mut Context<Self>, set: impl Fn(&mut Track, f64) + 'static) -> AnyElement {
        let name = slide_.id;
        let change = sharex_ui::fields::by_value(cx, move |this: &mut Self, value: f64, _, cx| {
            this.edit_open(&format!("{name}-{}", track.0), cx, |p| p.track_mut(track).map(|t| set(t, value)));
        });
        slide(slide_, change, self.committer(cx)).into_any_element()
    }

    /// How fast and how high a clip is played, and which way round.
    fn speed_rows(&self, clip: &Clip, p: &Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let id = clip.id;
        // The slider goes by doublings, so slower has as much room as faster.
        let speed = Slide { id: "ae-speed", label: tr(t::MonitorTestWindow_Speed).into(), value: clip.speed.log2(), range: (SPEEDS.0.log2(), SPEEDS.1.log2()), step: 0.01, rest: 0.0, text: format!("{}×", decimal(clip.speed, 2)) };
        let speed = slide(speed, sharex_ui::fields::by_value(cx, move |this: &mut Self, value: f64, _, cx| {
            let speed = value.exp2();
            // Whole numbers of tenths near them.
            let speed = if (speed * 10.0 - (speed * 10.0).round()).abs() < 0.12 { (speed * 10.0).round() / 10.0 } else { (speed * 100.0).round() / 100.0 };
            this.speed_to(id, speed, cx);
        }), self.committer(cx));
        let pitch = Slide { id: "ae-pitch", label: tr(a::Pitch).into(), value: clip.pitch, range: PITCHES, step: 0.5, rest: 0.0, text: format!("{}{}", if clip.pitch > 0.0 { "+" } else { "" }, decimal(clip.pitch, 1)) };
        let keep = check_row("ae-keep-pitch", tr(a::KeepPitch), !clip.tape, true, p, cx.listener(move |this, _, _, cx| {
            this.edit(cx, |p| p.clip_mut(id).map(|c| c.tape = !c.tape));
        }));
        let reverse = check_row("ae-reversed", tr(ph::AdjustmentEditor_Reverse), clip.reversed, true, p, cx.listener(|this, _, _, cx| this.reverse(cx)));
        vec![speed.into_any_element(), self.clip_slider(id, pitch, cx, |c, v| c.pitch = v), keep.into_any_element(), reverse.into_any_element()]
    }

    /// Sets a clip's speed while its slider is moved. Each move starts over from before, so what comes after the clip goes
    /// back to its place too.
    pub(crate) fn speed_to(&mut self, clip: Id, speed: f64, cx: &mut Context<Self>) {
        let step = format!("ae-speed-{}", clip.0);
        let before = self.history.before_open(&step).clone();
        self.edit_open(&step, cx, |p| {
            *p = (*before).clone();
            p.set_speed(clip, speed);
        });
    }

    fn track_card(&self, id: Id, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(track) = self.project().track(id).cloned() else { return div().into_any_element() };
        self.section("ae-sec-track", self.numbered_name(&track), cx)
            .child(self.track_slider(id, slider("ae-track-volume", tr(v::Volume), track.volume, (VOLUMES.0, LOUDEST), 0.5, 0.0, decibels(track.volume)), cx, |t, v| t.volume = v))
            .child(self.track_slider(id, slider("ae-track-balance", tr(a::Balance), track.pan, (-1.0, 1.0), 0.05, 0.0, balance(track.pan)), cx, |t, v| t.pan = v))
            .child(row(tr(fx::ImageEffectProperty_Color), self.color_squares(id, track.color, cx)))
            .children(self.effect_rows("ae-add-track-effect", Target::Track(id), p, window, cx))
            .into_any_element()
    }

    fn project_card(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let project = self.project().clone();
        let hertz = |rate: u32| SharedString::from(tr(a::Hertz).replace("{0}", &rate.to_string()));
        let rates = self.combo("ae-rate", tr(a::SampleRate), RATES.iter().map(|&r| hertz(r)).collect(), RATES.iter().position(|&r| r == project.rate), COMBO_WIDTH, window, cx, |this, n, _, cx| {
            this.edit(cx, |p| p.set_rate(RATES[n]));
        });
        let change = sharex_ui::fields::by_value(cx, |this: &mut Self, value: f64, _, cx| this.edit_open("ae-project-volume", cx, |p| p.volume = value));
        self.section("ae-sec-project", tr(v::Project), cx)
            .child(slide(slider("ae-project-volume", tr(a::OverallVolume), project.volume, (VOLUMES.0, LOUDEST), 0.5, 0.0, decibels(project.volume)), change, self.committer(cx)))
            .child(row(tr(a::SampleRate), rates))
            .children(self.effect_rows("ae-add-project-effect", Target::Project, p, window, cx))
            .into_any_element()
    }
}
