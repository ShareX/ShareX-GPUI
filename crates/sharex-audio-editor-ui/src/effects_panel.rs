//! The effects of what is selected: their list in the properties, the settings of the one that is open, the menus that add
//! one, and the equalizer's curve.

use crate::window::AudioEditorWindow;
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, size, AnyElement, Bounds, ClickEvent, Context, Corners, DispatchPhase, Edges, FontWeight, HitboxBehavior, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, SharedString, StatefulInteractiveElement, Styled, Window,
};
use sharex_audio_editor::edit::{Selection, Target};
use sharex_audio_editor::effects::{response, Effect, Kind, NoiseSample, Param, PresetName, Unit, BANDS};
use sharex_audio_editor::model::Clip;
use sharex_core::locale::decimal;
use sharex_icons::{app as i, audio_editor as ai};
use sharex_l10n::{audio_editor as a, image_effects as fx, main as mn, photo_editor as ph, screen_capture as sc, tr, video_editor as v, Key};
use sharex_media_ui::controls::{row, slide, tool_button, Slide};
use sharex_media_ui::lists::HasLists as _;
use sharex_media_ui::timeline::{seconds_text, text};
use sharex_photo_editor_ui::controls;
use sharex_theme::photo_editor::colors as c;
use sharex_theme::Palette;
use sharex_ui::border::ScaledBorder;
use sharex_ui::flyout::FlyoutEntry;
use sharex_ui::{hsla, icon};
use std::cell::Cell;
use std::rc::Rc;

const COMBO: f32 = 140.0;
const CURVE_HEIGHT: f32 = 118.0;
/// The most that the curve shows, in decibels.
const CURVE_MOST: f64 = 14.0;

/// The equalizer's curve: where it was last drawn, and the band whose handle is held.
#[derive(Default)]
pub struct Curve {
    bounds: Rc<Cell<Bounds<Pixels>>>,
    pub held: Option<usize>,
}

impl Curve {
    /// Where it was last drawn.
    #[cfg(test)]
    pub fn place(&self) -> Bounds<Pixels> {
        self.bounds.get()
    }
}

pub fn kind_name(kind: Kind) -> &'static str {
    tr(match kind {
        Kind::Equalizer => a::Effect_Equalizer,
        Kind::Filter => a::Effect_Filter,
        Kind::Compressor => a::Effect_Compressor,
        Kind::Normalize => a::Effect_Normalize,
        Kind::Loudness => a::Effect_Loudness,
        Kind::Limiter => a::Effect_Limiter,
        Kind::NoiseReduction => v::ReduceNoise,
        Kind::NoiseGate => a::Effect_NoiseGate,
        Kind::HumRemoval => a::Effect_HumRemoval,
        Kind::Reverb => a::Effect_Reverb,
        Kind::Echo => a::Effect_Echo,
        Kind::Chorus => a::Effect_Chorus,
        Kind::Distortion => a::Effect_Distortion,
        Kind::StereoWidth => a::Effect_StereoWidth,
        Kind::VocalRemover => a::Effect_VocalRemover,
    })
}

fn param_name(key: &str) -> &'static str {
    let key: Key = match key {
        "amount" => ph::Filters_ParamAmount,
        "threshold" => ph::Filters_ParamThreshold,
        "size" => ph::Filters_ParamSize,
        "width" => fx::ImageEffectProperty_Width,
        "attack" => a::Param_attack,
        "ceiling" => a::Param_ceiling,
        "decay" => a::Param_decay,
        "delay" => a::Param_delay,
        "depth" => a::Param_depth,
        "drive" => a::Param_drive,
        "feedback" => a::Param_feedback,
        "frequency" => a::Param_frequency,
        "gain" => a::Param_gain,
        "harmonics" => a::Param_harmonics,
        "high_cut" => a::Param_high_cut,
        "low_cut" => a::Param_low_cut,
        "mix" => a::Param_mix,
        "rate" => a::Param_rate,
        "ratio" => a::Param_ratio,
        "reduction" => a::Param_reduction,
        "release" => a::Param_release,
        "sensitivity" => a::Param_sensitivity,
        "target" => a::Param_target,
        // The equalizer's bands are frequencies.
        _ => a::Param_frequency,
    };
    tr(key)
}

fn preset_name(name: PresetName) -> String {
    let hertz = |n: &str| tr(a::Hertz).replace("{0}", n);
    tr(match name {
        PresetName::Mains50 => return hertz("50"),
        PresetName::Mains60 => return hertz("60"),
        PresetName::Flat => a::Preset_Flat,
        PresetName::BassBoost => a::Preset_BassBoost,
        PresetName::TrebleBoost => a::Preset_TrebleBoost,
        PresetName::Voice => a::Preset_Voice,
        PresetName::Warm => a::Preset_Warm,
        PresetName::Telephone => a::Preset_Telephone,
        PresetName::Light => a::Preset_Light,
        PresetName::Medium => a::Preset_Medium,
        PresetName::Strong => a::Preset_Strong,
        PresetName::Podcast => a::Preset_Podcast,
        PresetName::Streaming => a::Preset_Streaming,
        PresetName::Broadcast => a::Preset_Broadcast,
        PresetName::SmallRoom => a::Preset_SmallRoom,
        PresetName::LargeRoom => a::Preset_LargeRoom,
        PresetName::Hall => a::Preset_Hall,
        PresetName::Cathedral => a::Preset_Cathedral,
        PresetName::Short => a::Preset_Short,
        PresetName::Long => a::Preset_Long,
    })
    .to_owned()
}

/// A setting as text, in the region's number format.
fn value_text(param: &Param, value: f64) -> String {
    let whole = |v: f64| format!("{:.0}", v.round() + 0.0);
    let fill = |key: Key, number: String| tr(key).replace("{0}", &number);
    match param.unit {
        Unit::Decibels => fill(a::Decibels, decimal((value * 10.0).round() / 10.0 + 0.0, 1)),
        Unit::Loudness => fill(a::LoudnessUnits, whole(value)),
        Unit::Percent => format!("{}%", whole(value)),
        Unit::Hertz => fill(a::Hertz, if param.max <= 10.0 { decimal(value, 1) } else { whole(value) }),
        Unit::Milliseconds => fill(a::Milliseconds, if value < 10.0 { decimal(value, 1) } else { whole(value) }),
        Unit::Seconds => seconds_text(value, 1),
        Unit::Ratio => format!("{}:1", decimal(value, 1)),
        Unit::Count => whole(value),
    }
}

/// How finely a setting's slider goes.
fn step(param: &Param) -> f64 {
    if param.is_by_doublings() {
        return 0.02;
    }
    match param.unit {
        Unit::Decibels => 0.5,
        Unit::Ratio | Unit::Seconds => 0.1,
        Unit::Hertz if param.max <= 10.0 => 0.1,
        _ => 1.0,
    }
}

impl AudioEditorWindow {
    /// What a new effect goes on: what is selected, or the track that is worked on.
    fn effect_target(&self) -> Option<Target> {
        match &self.selection {
            Selection::Clips(clips) => Some(Target::Clips(clips.clone())),
            _ => self.track.map(Target::Track),
        }
    }

    /// Adds an effect to `target`, or to what is selected. A range is cut out as clips of its own for that.
    pub(crate) fn add_effect(&mut self, kind: Kind, target: Option<Target>, cx: &mut Context<Self>) {
        let made = if target.is_none() && self.selection.range().is_some() {
            // Silence has nothing to go through it.
            if self.clip_in_range().is_none() {
                return;
            }
            let range = self.selection.clone();
            let (clips, id) = self.edit(cx, |p| {
                let clips = p.take_clips(&range);
                let id = p.add_effect(&Target::Clips(clips.clone()), kind);
                (clips, id)
            });
            self.select(if clips.is_empty() { Selection::None } else { Selection::Clips(clips) }, cx);
            id
        } else {
            let Some(target) = target.or_else(|| self.effect_target()) else { return };
            self.edit(cx, |p| p.add_effect(&target, kind))
        };
        self.open_effect = Some(made);
        self.lists.open_combo = None;
        cx.notify();
    }

    /// Turns the selected part or clips around.
    pub(crate) fn reverse(&mut self, cx: &mut Context<Self>) {
        let selection = self.selection.clone();
        let clips = self.edit(cx, |p| {
            let clips = p.take_clips(&selection);
            clips.iter().for_each(|&c| p.clip_mut(c).into_iter().for_each(|c| c.reversed = !c.reversed));
            clips
        });
        self.select(if clips.is_empty() { Selection::None } else { Selection::Clips(clips) }, cx);
    }

    /// The effects to choose from.
    fn kind_entries(&self, target: Option<Target>, window: &Window, cx: &mut Context<Self>) -> Vec<FlyoutEntry> {
        Kind::ALL.into_iter().map(|kind| { let target = target.clone(); self.entry(kind_name(kind), "", "", window, cx, move |this, _, cx| this.add_effect(kind, target.clone(), cx)) }).collect()
    }

    /// The entry of a menu with all effects under it.
    pub(crate) fn effects_entry(&self, window: &Window, cx: &mut Context<Self>) -> FlyoutEntry {
        let entries = self.kind_entries(None, window, cx);
        FlyoutEntry::parent(tr(a::AddEffect), i::SLIDERS, move |_| entries.clone())
    }

    pub(crate) fn effects_menu(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let entries = self.kind_entries(None, window, cx);
        self.open_menu(at, entries, cx);
    }

    pub(crate) fn add_effect_button(&self, id: &'static str, target: Option<Target>, cx: &mut Context<Self>) -> AnyElement {
        sharex_ui::a11y::button(div().id(id), tr(a::AddEffect))
            .h(px(24.0))
            .mt(px(2.0))
            .gap(px(6.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(3.0))
            .scaled_border(1.0)
            .border_dashed()
            .border_color(hsla(c::FIELD_BORDER))
            .text_color(hsla(c::TEXT_DIM))
            .hover(|s| s.bg(hsla(c::HOVER)).text_color(hsla(c::TEXT)))
            .child(icon(i::PLUS, 12.0, c::TEXT_DIM))
            .child(tr(a::AddEffect))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                let entries = this.kind_entries(target.clone(), window, cx);
                this.open_menu(window.mouse_position(), entries, cx);
            }))
            .into_any_element()
    }

    /// The effects of `target` in the order the sound goes through them, and the button for another.
    pub(crate) fn effect_rows(&self, add: &'static str, target: Target, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let effects = self.project().effects(&target).cloned().unwrap_or_default();
        let mut rows: Vec<AnyElement> = effects.iter().map(|e| self.effect_row(e, &target, p, window, cx)).collect();
        rows.push(self.add_effect_button(add, Some(target), cx));
        rows
    }

    fn effect_row(&self, effect: &Effect, target: &Target, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (id, open) = (effect.id, self.open_effect == Some(effect.id));
        let name = kind_name(effect.kind);
        let number = id.0 as usize;
        let (toggled, removed, menu) = (target.clone(), target.clone(), target.clone());
        let title = sharex_ui::a11y::button(div().id(("ae-effect", number)), name)
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .gap(px(5.0))
            .cursor_pointer()
            .child(icon(if open { i::CHEVRON_DOWN } else { i::CHEVRON_RIGHT }, 11.0, c::TEXT_DIM))
            .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(FontWeight::MEDIUM).text_color(hsla(if effect.on { c::TEXT } else { c::TEXT_DISABLED })).child(name));
        let title = sharex_ui::focus::tab_stop(title, true, p).on_click(cx.listener(move |this, _, _, cx| {
            this.open_effect = if this.open_effect == Some(id) { None } else { Some(id) };
            this.lists.open_combo = None;
            cx.notify();
        }));
        let power = tool_button("on", ai::POWER, tr(if effect.on { a::TurnOff } else { a::TurnOn }), true, false, cx.listener(move |this, _, _, cx| {
            this.edit(cx, |p| p.change_effect(&toggled, id, |e| e.on = !e.on));
        }));
        let head = div()
            .h(px(26.0))
            .pl(px(6.0))
            .pr(px(2.0))
            .flex()
            .items_center()
            .child(title)
            .child(div().id(("ae-effect-on", number)).when(!effect.on, |d| d.opacity(0.4)).child(power.size(22.0, 20.0).icon_size(12.0)))
            .child(div().id(("ae-effect-remove", number)).child(tool_button("x", i::CLOSE, tr(mn::AccessibleName_Remove), true, false, cx.listener(move |this, _, _, cx| this.edit(cx, |p| p.remove_effect(&removed, id)))).size(22.0, 20.0).icon_size(12.0)))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                let count = this.project().effects(&menu).map_or(0, Vec::len);
                let at = this.project().effects(&menu).and_then(|l| l.iter().position(|e| e.id == id)).unwrap_or(0);
                let (up, down, gone) = (menu.clone(), menu.clone(), menu.clone());
                let entries = vec![
                    this.entry(tr(mn::HotkeySettingsWindow_MoveUp), i::ARROW_UP, "", window, cx, move |this, _, cx| this.edit(cx, |p| p.move_effect(&up, id, -1))).enabled(at > 0),
                    this.entry(tr(mn::HotkeySettingsWindow_MoveDown), i::ARROW_DOWN, "", window, cx, move |this, _, cx| this.edit(cx, |p| p.move_effect(&down, id, 1))).enabled(at + 1 < count),
                    FlyoutEntry::Separator,
                    this.entry(tr(mn::AccessibleName_Remove), i::TRASH, "", window, cx, move |this, _, cx| this.edit(cx, |p| p.remove_effect(&gone, id))),
                ];
                this.open_menu(e.position, entries, cx);
            }));
        div()
            .rounded(px(4.0))
            .bg(hsla(c::DEEP))
            .flex()
            .flex_col()
            .child(head)
            .when(open, |d| d.child(div().px(px(8.0)).pb(px(8.0)).flex().flex_col().gap(px(3.0)).children(self.effect_settings(effect, target, p, window, cx))))
            .into_any_element()
    }

    fn effect_settings(&self, effect: &Effect, target: &Target, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let id = effect.id;
        let mut rows = Vec::new();
        let presets = effect.kind.presets();
        if !presets.is_empty() {
            let now = effect.preset();
            let mut names: Vec<SharedString> = presets.iter().map(|p| preset_name(p.0).into()).collect();
            // Settings of one's own are none of them.
            if now.is_none() {
                names.push(tr(mn::AfterUploadWindow_GroupCustom).into());
            }
            let on = target.clone();
            let combo = self.combo("ae-preset", tr(sc::FFmpegOptionsWindow_Preset), names, now.or(Some(presets.len())), COMBO, window, cx, move |this, n, _, cx| {
                if let Some(preset) = presets.get(n) {
                    this.edit(cx, |p| p.change_effect(&on, id, |e| e.values = preset.1.to_vec()));
                }
            });
            rows.push(row(tr(sc::FFmpegOptionsWindow_Preset), combo).into_any_element());
        }
        if effect.kind == Kind::Equalizer {
            rows.push(self.curve(effect, target, p, cx));
            return rows;
        }
        for (n, param) in effect.kind.params().iter().enumerate() {
            let on = target.clone();
            let by_doublings = param.is_by_doublings();
            let scale = |v: f64| if by_doublings { v.log2() } else { v };
            let value = effect.values[n];
            let slider = Slide {
                id: param.key,
                label: param_name(param.key).into(),
                value: scale(value),
                range: (scale(param.min), scale(param.max)),
                step: step(param),
                rest: scale(param.usual),
                text: value_text(param, value),
            };
            let (min, max) = (param.min, param.max);
            let change = sharex_ui::fields::by_value(cx, move |this: &mut Self, value: f64, _, cx| {
                let value = if by_doublings { value.exp2() } else { value }.clamp(min, max);
                this.edit_open(&format!("effect-{}-{n}", id.0), cx, |p| p.change_effect(&on, id, |e| e.values[n] = value));
            });
            rows.push(slide(slider, change, self.committer(cx)).into_any_element());
        }
        if effect.kind == Kind::NoiseReduction {
            rows.extend(self.noise_rows(effect, target, p, cx));
        }
        if effect.on && effect.kind.asks().is_some() && self.player.measures().is_busy() {
            rows.push(div().text_color(hsla(p.accent_icon)).child(tr(a::Analyzing)).into_any_element());
        }
        rows
    }

    /// Where the noise that is taken away is learned from.
    fn noise_rows(&self, effect: &Effect, target: &Target, p: &Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (id, on) = (effect.id, target.clone());
        let hint = |text: &'static str| div().text_size(px(11.0)).text_color(hsla(c::TEXT_DIM)).child(text).into_any_element();
        if effect.noise.is_some() {
            let forget = sharex_ui::focus::tab_stop(controls::button("ae-forget-noise", tr(ph::ColorPickerDialog_Reset), None), true, p).on_click(cx.listener(move |this, _, _, cx| {
                this.edit(cx, |p| p.change_effect(&on, id, |e| e.noise = None));
            }));
            return vec![hint(tr(a::NoiseLearned)), div().flex().child(forget).into_any_element()];
        }
        let sample = self.selected_noise();
        let learn = if sample.is_some() {
            sharex_ui::focus::tab_stop(controls::button("ae-learn-noise", tr(a::LearnNoise), None), true, p).on_click(cx.listener(move |this, _, _, cx| {
                this.edit(cx, |p| p.change_effect(&on, id, |e| e.noise = sample));
            }))
        } else {
            controls::button_disabled("ae-learn-noise", tr(a::LearnNoise))
        };
        vec![hint(tr(a::NoiseHint)), div().flex().child(learn).into_any_element()]
    }

    /// The first clip that the selected part of the time is in.
    pub(crate) fn clip_in_range(&self) -> Option<&Clip> {
        let Selection::Range { from, to, tracks } = &self.selection else { return None };
        self.project().tracks.iter().filter(|t| tracks.contains(&t.id)).flat_map(|t| &t.clips).find(|c| c.start < *to && c.end() > *from)
    }

    /// The selected part of the time as a part of the file that is played there.
    pub(crate) fn selected_noise(&self) -> Option<NoiseSample> {
        let ((from, to), clip) = (self.selection.range()?, self.clip_in_range()?);
        let (x, y) = (clip.source_time(from.max(clip.start)), clip.source_time(to.min(clip.end())));
        (x != y).then(|| NoiseSample { source: clip.source, from: x.min(y), to: x.max(y) })
    }

    // The equalizer.

    /// The curve of the equalizer with a handle for each band: they are dragged up and down.
    fn curve(&self, effect: &Effect, target: &Target, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let (entity, cell) = (cx.entity().downgrade(), self.curve.bounds.clone());
        let (id, on, gains, rate) = (effect.id, target.clone(), effect.values.clone(), self.project().rate);
        let (accent, held) = (p.accent_icon, self.curve.held);
        let surface = canvas(
            move |bounds, window, _| {
                cell.set(bounds);
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |bounds: Bounds<Pixels>, hitbox, window, cx| {
                let height = f32::from(bounds.size.height) - 14.0;
                let y = |db: f64| bounds.top() + px(curve_y(db, height));
                window.paint_quad(gpui::quad(bounds, Corners::all(px(3.0)), hsla(c::GUTTER), Edges::default(), gpui::transparent_black(), gpui::BorderStyle::Solid));
                for db in [-12.0, -6.0, 0.0, 6.0, 12.0] {
                    window.paint_quad(gpui::fill(Bounds::new(point(bounds.left(), y(db)), size(bounds.size.width, px(1.0))), hsla(if db == 0.0 { c::FIELD_BORDER } else { c::CHROME })));
                }
                let width = f32::from(bounds.size.width);
                let mut line = gpui::PathBuilder::stroke(px(1.8));
                let mut under = gpui::PathBuilder::fill();
                under.move_to(point(bounds.left(), y(0.0)));
                for n in 0..=100 {
                    let x = width * n as f32 / 100.0;
                    let at = point(bounds.left() + px(x), y(response(&gains, curve_hertz(x, width), rate)));
                    if n == 0 { line.move_to(at) } else { line.line_to(at) }
                    under.line_to(at);
                }
                under.line_to(point(bounds.right(), y(0.0)));
                under.close();
                if let Ok(under) = under.build() {
                    window.paint_path(under, hsla(accent.with_alpha(0x30)));
                }
                if let Ok(line) = line.build() {
                    window.paint_path(line, hsla(accent));
                }
                for (n, hz) in BANDS.iter().enumerate() {
                    let x = band_x(n, width);
                    let dot = Bounds::new(point(bounds.left() + px(x - 4.5), y(gains[n]) - px(4.5)), size(px(9.0), px(9.0)));
                    window.paint_quad(gpui::quad(dot, Corners::all(px(4.5)), hsla(if held == Some(n) { accent } else { c::WHITE }), Edges::all(px(1.5)), hsla(accent), gpui::BorderStyle::Solid));
                    let label = if *hz >= 1000.0 { format!("{}k", hz / 1000.0) } else { hz.to_string() };
                    text(label.clone(), point(bounds.left() + px(x - label.len() as f32 * 2.6), bounds.bottom() - px(13.0)), 12.0, 9.0, hsla(c::TEXT_DIM), window, cx);
                }
                let set = move |this: &mut Self, band: usize, db: f64, cx: &mut Context<Self>| {
                    this.edit_open(&format!("effect-{}-{band}", id.0), cx, |p| p.change_effect(&on, id, |e| e.values[band] = db));
                };
                let (down, moved, up) = (entity.clone(), entity.clone(), entity.clone());
                let first = set.clone();
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || e.button != MouseButton::Left || !hitbox.is_hovered(window) {
                        return;
                    }
                    let band = nearest_band(f32::from(e.position.x - bounds.left()), width);
                    let _ = down.update(cx, |this, cx| {
                        // Twice puts it back in the middle.
                        if e.click_count == 2 {
                            first(this, band, 0.0, cx);
                            return this.finish_edit(cx);
                        }
                        this.curve.held = Some(band);
                        first(this, band, curve_db(f32::from(e.position.y - bounds.top()), height), cx);
                    });
                    cx.stop_propagation();
                });
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && e.pressed_button == Some(MouseButton::Left) {
                        let _ = moved.update(cx, |this, cx| {
                            if let Some(band) = this.curve.held {
                                set(this, band, curve_db(f32::from(e.position.y - bounds.top()), height), cx);
                            }
                        });
                    }
                });
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                        let _ = up.update(cx, |this, cx| {
                            if this.curve.held.take().is_some() {
                                this.finish_edit(cx);
                            }
                        });
                    }
                });
            },
        )
        .size_full();
        div().h(px(CURVE_HEIGHT)).cursor_pointer().child(surface).into_any_element()
    }
}

/// How far from the top of the curve a gain is.
fn curve_y(db: f64, height: f32) -> f32 {
    (0.5 - db.clamp(-CURVE_MOST, CURVE_MOST) / CURVE_MOST / 2.0) as f32 * height
}

/// The gain at a height, in halves of a decibel.
fn curve_db(y: f32, height: f32) -> f64 {
    let db = (0.5 - f64::from(y / height)) * 2.0 * CURVE_MOST;
    ((db * 2.0).round() / 2.0).clamp(-12.0, 12.0) + 0.0
}

fn band_x(band: usize, width: f32) -> f32 {
    (band as f32 + 0.5) / BANDS.len() as f32 * width
}

fn nearest_band(x: f32, width: f32) -> usize {
    ((x / width * BANDS.len() as f32) as usize).min(BANDS.len() - 1)
}

/// The frequency at `x`: the bands are as far from each other as they sound.
fn curve_hertz(x: f32, width: f32) -> f64 {
    BANDS[0] * f64::from(x / width * BANDS.len() as f32 - 0.5).exp2()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_has_a_name() {
        for kind in Kind::ALL {
            assert!(!kind_name(kind).is_empty());
            for param in kind.params().iter().filter(|_| kind != Kind::Equalizer) {
                assert!(param.key == "frequency" || param_name(param.key) != tr(a::Param_frequency), "{}", param.key);
                assert!(!value_text(param, param.usual).contains('{'));
            }
            assert!(kind.presets().iter().all(|p| !preset_name(p.0).is_empty()));
        }
    }

    #[test]
    fn values_read_well() {
        let dot = sharex_core::locale::decimal_separator();
        let text = |kind: Kind, n: usize, value: f64| value_text(&kind.params()[n], value).replace(&dot, ".");
        assert_eq!(text(Kind::Compressor, 0, -20.0), "-20.0 dB");
        assert_eq!(text(Kind::Compressor, 1, 3.0), "3.0:1");
        assert_eq!(text(Kind::Compressor, 2, 1.25), "1.3 ms");
        assert_eq!(text(Kind::Filter, 0, 80.4), "80 Hz");
        assert_eq!(text(Kind::Chorus, 0, 0.8), "0.8 Hz");
        assert_eq!(text(Kind::Loudness, 0, -16.0), "-16 LUFS");
        assert_eq!(text(Kind::Reverb, 1, 1.8), "1.8s");
    }

    #[test]
    fn a_handle_is_where_its_gain_is() {
        for db in [-12.0, -3.5, 0.0, 12.0] {
            assert_eq!(curve_db(curve_y(db, 104.0), 104.0), db);
        }
        for (n, hz) in BANDS.iter().enumerate() {
            assert_eq!(nearest_band(band_x(n, 250.0), 250.0), n);
            assert!((curve_hertz(band_x(n, 250.0), 250.0) / hz - 1.0).abs() < 0.05);
        }
        assert_eq!((nearest_band(-5.0, 250.0), nearest_band(900.0, 250.0)), (0, 9));
    }
}
