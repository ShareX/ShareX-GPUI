//! The properties: of the selected clip, or of the project's picture when nothing is selected.

use crate::controls::{check_row, panel_strip, row, slide, slider, tool_button, Section, Slide};
use crate::stage::{FARTHEST, SCALES};
use crate::host::PlaysVideo as _;
use crate::timeline::seconds_text;
use crate::window::{OpenPicker, VideoEditorWindow};
use gpui::{div, prelude::FluentBuilder, px, AnyElement, AppContext, Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window};
use sharex_icons::image_effect as fx_icons;
use sharex_l10n::{image_editor as im, image_effects as fx, main as mn, photo_editor as ph, screen_capture as sc, tools as t, tr, video_editor as v};
use sharex_theme::photo_editor::colors as c;
use sharex_theme::{Palette, Rgba8};
use sharex_ui::border::ScaledBorder;
use sharex_ui::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerKind};
use sharex_ui::hsla;
use sharex_video_editor::model::{Backdrop, Canvas, Clip, Color, Content, Id, MediaKind, MAX_VOLUME};
use sharex_video_editor::time::{format_time, FrameRate, Time};

/// The width of a list that fills its place.
pub const FILL: f32 = 0.0;
/// The width of the lists beside a name.
pub const COMBO_WIDTH: f32 = 140.0;

/// The usual shapes of a video, by its shorter side of 1080 pixels.
const SIZES: [(u32, u32, &str); 6] = [(1920, 1080, "16:9"), (1080, 1920, "9:16"), (1080, 1080, "1:1"), (1080, 1350, "4:5"), (1440, 1080, "4:3"), (2520, 1080, "21:9")];
const RATES: [(i32, i32, &str); 7] = [(24, 1, "24"), (25, 1, "25"), (30000, 1001, "29.97"), (30, 1, "30"), (50, 1, "50"), (60000, 1001, "59.94"), (60, 1, "60")];

/// `v` rounded, and never the `-0` that a number a little below zero is written as.
pub fn whole(v: f64) -> f64 {
    v.round() + 0.0
}

pub fn percent(v: f64) -> String {
    format!("{}%", whole(v * 100.0))
}

pub fn rate_text(rate: FrameRate) -> String {
    let v = rate.as_f64();
    if (v - v.round()).abs() < 0.001 { format!("{v:.0}") } else { format!("{v:.2}") }
}

pub fn to_rgba8(c: Color) -> Rgba8 {
    let [r, g, b, a] = c.0;
    Rgba8 { r, g, b, a }
}

/// A line in place of the properties.
fn note(text: String) -> AnyElement {
    div().p(px(10.0)).text_color(hsla(c::TEXT_DIM)).child(text).into_any_element()
}

impl VideoEditorWindow {
    /// A slider that changes something of a clip.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn clip_slider(&self, clip: Id, slide_: Slide, cx: &mut Context<Self>, set: impl Fn(&mut Clip, f64) + 'static) -> AnyElement {
        let name = slide_.id;
        slide(slide_, sharex_ui::fields::by_value(cx, move |this: &mut Self, value: f64, _, cx| this.change_clip_open(clip, name, cx, |c| set(c, value))), self.committer(cx))
        .into_any_element()
    }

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

    pub(crate) fn render_inspector(&self, width: f32, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let cards = match self.selection[..] {
            [id] if self.project().clip(id).is_some() => self.clip_cards(id, p, window, cx),
            [] => vec![self.canvas_card(p, window, cx)],
            _ => vec![note(tr(v::ClipsSelected).replace("{0}", &self.selection.len().to_string()))],
        };
        div().flex_none().w(px(width)).h_full().flex().flex_col().overflow_hidden().bg(hsla(c::CHROME)).child(panel_strip(tr(ph::EditorCommands_Properties), None)).child(
            crate::controls::scrolled("ve-inspector-list", div().id("ve-inspector").flex().flex_col().children(cards), &self.inspector_scroll, cx),
        )
    }

    fn clip_cards(&self, id: Id, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let project = self.project();
        let (Some(clip), Some((track, index))) = (project.clip(id).cloned(), project.find(id)) else { return Vec::new() };
        let media = project.media_of(&clip).cloned();
        let name = self.clip_name(&clip);
        if project.tracks[track].locked {
            return vec![self.section("ve-sec-clip", name, cx).child(tr(v::TrackIsLocked)).into_any_element()];
        }
        let neighbours = (project.tracks[track].before(index).is_some(), project.tracks[track].after(index).is_some());
        let on_picture = project.tracks[track].kind == sharex_video_editor::model::TrackKind::Visual;
        let mut cards = Vec::new();

        let mut about = self.section("ve-sec-clip", name, cx).child(row(tr(v::Duration), format_time(clip.length)));
        if media.as_ref().is_some_and(|m| m.kind != MediaKind::Image) {
            let speed = clip.source().map_or(1.0, |s| s.speed);
            // The slider goes by doublings, so slower has as much room as faster.
            about = about.child(slide(
                Slide { id: "ve-speed", label: tr(t::MonitorTestWindow_Speed).into(), value: speed.log2(), range: (-2.0, 3.0), step: 0.05, rest: 0.0, text: format!("{speed:.2}×") },
                sharex_ui::fields::by_value(cx, move |this: &mut Self, value: f64, _, cx| {
                    let speed = value.exp2();
                    // Whole numbers of tenths near them.
                    let speed = if (speed * 10.0 - (speed * 10.0).round()).abs() < 0.15 { (speed * 10.0).round() / 10.0 } else { (speed * 100.0).round() / 100.0 };
                    this.speed_to(id, speed, cx);
                }),
                self.committer(cx),
            ));
        }
        cards.push(about.into_any_element());
        if on_picture && let Some(track) = media.as_ref().and_then(|m| m.pointer.as_ref()) {
            cards.push(self.pointer_card(id, &clip, track, p, cx));
        }
        match &clip.content {
            Content::Media(_) => {}
            Content::Text(text) => cards.push(self.text_card(id, text, p, window, cx)),
            Content::Shape(shape) => cards.push(self.shape_card(id, shape, p, window, cx)),
            Content::Region(region) => cards.push(self.region_card(id, region, window, cx)),
            Content::Zoom(zoom) => {
                let pointer = project.media.iter().any(|m| m.pointer.is_some());
                cards.push(self.zoom_card(id, zoom, pointer, p, cx));
                return cards;
            }
        }

        if on_picture {
            let b = clip.placement;
            let flips = div()
                .flex()
                .gap(px(4.0))
                .when(media.is_some(), |d| d.child(tool_button("ve-flip-x", fx_icons::FLIP_HORIZONTAL, tr(ph::EditorCommands_FlipHorizontal), true, b.flip_x, cx.listener(move |this, _, _, cx| this.change_clip(id, cx, |c| c.placement.flip_x = !c.placement.flip_x)))))
                .when(media.is_some(), |d| d.child(tool_button("ve-flip-y", fx_icons::FLIP_VERTICAL, tr(ph::EditorCommands_FlipVertical), true, b.flip_y, cx.listener(move |this, _, _, cx| this.change_clip(id, cx, |c| c.placement.flip_y = !c.placement.flip_y)))))
                .child(tool_button("ve-reset-place", sharex_icons::app::RESET, tr(ph::ColorPickerDialog_Reset), b != Default::default(), false, cx.listener(move |this, _, _, cx| this.change_clip(id, cx, |c| c.placement = Default::default()))));
            cards.push(
                self.section("ve-sec-placement", tr(v::Placement), cx)
                    .trailing(flips)
                    .child(self.clip_slider(id, slider("ve-scale", tr(t::ImageWatermarkWindow_Scale), b.scale, SCALES, 0.01, 1.0, percent(b.scale)), cx, |c, v| c.placement.scale = v))
                    .child(self.clip_slider(id, slider("ve-x", "X", b.x, (-FARTHEST, FARTHEST), 0.005, 0.0, percent(b.x)), cx, |c, v| c.placement.x = v))
                    .child(self.clip_slider(id, slider("ve-y", "Y", b.y, (-FARTHEST, FARTHEST), 0.005, 0.0, percent(b.y)), cx, |c, v| c.placement.y = v))
                    .child(self.clip_slider(id, slider("ve-rotation", tr(t::ImageWatermarkWindow_Rotation), b.rotation, (-180.0, 180.0), 1.0, 0.0, format!("{}°", whole(b.rotation))), cx, |c, v| c.placement.rotation = v))
                    .child(self.clip_slider(id, slider("ve-opacity", tr(im::AnnotationToolbar_Opacity), b.opacity, (0.0, 1.0), 0.01, 1.0, percent(b.opacity)), cx, |c, v| c.placement.opacity = v))
                    .into_any_element(),
            );
            cards.push(self.transition_card(id, &clip, neighbours, window, cx));
        }
        if on_picture && media.is_some() {
            cards.extend(self.look_cards(id, &clip, p, cx));
            let crop = clip.placement.crop;
            cards.push(
                self.section("ve-sec-crop", tr(ph::EditorCommands_Crop), cx)
                    .child(self.clip_slider(id, slider("ve-crop-left", tr(ph::Enum_CanvasAnchor_Left), crop.left, (0.0, 0.9), 0.005, 0.0, percent(crop.left)), cx, |c, v| {
                        c.placement.crop.left = v.min(0.98 - c.placement.crop.right);
                        c.placement.crop = c.placement.crop.valid();
                    }))
                    .child(self.clip_slider(id, slider("ve-crop-top", tr(ph::Enum_CanvasAnchor_Top), crop.top, (0.0, 0.9), 0.005, 0.0, percent(crop.top)), cx, |c, v| {
                        c.placement.crop.top = v.min(0.98 - c.placement.crop.bottom);
                        c.placement.crop = c.placement.crop.valid();
                    }))
                    .child(self.clip_slider(id, slider("ve-crop-right", tr(ph::Enum_CanvasAnchor_Right), crop.right, (0.0, 0.9), 0.005, 0.0, percent(crop.right)), cx, |c, v| {
                        c.placement.crop.right = v.min(0.98 - c.placement.crop.left);
                        c.placement.crop = c.placement.crop.valid();
                    }))
                    .child(self.clip_slider(id, slider("ve-crop-bottom", tr(ph::Enum_CanvasAnchor_Bottom), crop.bottom, (0.0, 0.9), 0.005, 0.0, percent(crop.bottom)), cx, |c, v| {
                        c.placement.crop.bottom = v.min(0.98 - c.placement.crop.top);
                        c.placement.crop = c.placement.crop.valid();
                    }))
                    .into_any_element(),
            );
        }

        if media.is_some_and(|m| m.has_audio) {
            let s = clip.sound;
            let longest = clip.length.seconds().min(10.0);
            let fade = |id: &'static str, label: &'static str, value: Time| slider(id, label, value.seconds(), (0.0, longest), 0.1, 0.0, seconds_text(value.seconds(), 1));
            let muted = s.muted;
            cards.push(
                self.section("ve-sec-sound", tr(sc::FFmpegOptionsWindow_Audio), cx)
                    .trailing(
                        tool_button("ve-clip-mute", if muted { sharex_icons::app::MUTE } else { sharex_icons::app::VOLUME }, tr(if muted { t::VideoPlayer_Unmute } else { t::VideoPlayer_Mute }), true, muted, cx.listener(move |this, _, _, cx| this.change_clip(id, cx, |c| c.sound.muted = !c.sound.muted))),
                    )
                    .when(!muted, |d| {
                        d.child(self.clip_slider(id, slider("ve-clip-volume", tr(v::Volume), s.volume, (0.0, MAX_VOLUME), 0.01, 1.0, percent(s.volume)), cx, |c, v| c.sound.volume = v))
                            .child(self.clip_slider(id, fade("ve-fade-in", tr(v::FadeIn), s.fade_in), cx, |c, v| c.sound.fade_in = Time::from_seconds(v).min(c.length)))
                            .child(self.clip_slider(id, fade("ve-fade-out", tr(v::FadeOut), s.fade_out), cx, |c, v| c.sound.fade_out = Time::from_seconds(v).min(c.length)))
                            .child(check_row("ve-denoise", tr(v::ReduceNoise), s.denoise, true, p, cx.listener(move |this, _, _, cx| this.change_clip(id, cx, |c| c.sound.denoise = !c.sound.denoise))))
                            .child(check_row("ve-level", tr(v::EvenLoudness), s.level, true, p, cx.listener(move |this, _, _, cx| this.change_clip(id, cx, |c| c.sound.level = !c.sound.level))))
                    })
                    .into_any_element(),
            );
        }
        cards
    }

    /// Ends the change a slider makes, when it is let go.
    pub(crate) fn committer(&self, cx: &mut Context<Self>) -> impl Fn(&mut Window, &mut gpui::App) + use<> {
        let view = cx.entity().downgrade();
        move |_, cx| {
            let _ = view.update(cx, |this, cx| this.finish_edit(cx));
        }
    }

    /// Sets a clip's speed while its slider is moved. Each move starts over from the clip before it, whose length would
    /// otherwise be rounded to frames again and again.
    pub(crate) fn speed_to(&mut self, clip: Id, speed: f64, cx: &mut Context<Self>) {
        let step = format!("ve-speed-{}", clip.0);
        let before = self.history.before_open(&step).clone();
        self.edit_open(&step, cx, |p| {
            *p = (*before).clone();
            p.set_speed(clip, speed);
        });
    }

    /// Changes a clip as one step to undo, unless its track is locked.
    pub(crate) fn change_clip(&mut self, clip: Id, cx: &mut Context<Self>, change: impl FnOnce(&mut Clip)) {
        self.edit(cx, |p| p.clip_mut_unlocked(clip).map(change));
    }

    /// [`Self::change_clip`] as part of the step `name` of the clip, which goes on: a slider, a colour being picked, text
    /// being written.
    pub(crate) fn change_clip_open(&mut self, clip: Id, name: &str, cx: &mut Context<Self>, change: impl FnOnce(&mut Clip)) {
        self.edit_open(&format!("{name}-{}", clip.0), cx, |p| p.clip_mut_unlocked(clip).map(change));
    }

    fn canvas_card(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let canvas = self.project().canvas.clone();
        let now = (canvas.width, canvas.height);
        // The sizes to choose from: the project's own first when it is another, then the usual ones, then the media's.
        let mut sizes: Vec<(u32, u32, String)> = SIZES.iter().map(|&(w, h, shape)| (w, h, format!("{w} × {h} ({shape})"))).collect();
        for m in self.project().media.iter().filter(|m| m.is_visual()) {
            let (w, h) = Canvas::fit_size(m.width, m.height);
            if !sizes.iter().any(|s| (s.0, s.1) == (w, h)) && sizes.len() < 14 {
                sizes.push((w, h, format!("{w} × {h}")));
            }
        }
        if !sizes.iter().any(|s| (s.0, s.1) == now) {
            sizes.insert(0, (now.0, now.1, format!("{} × {}", now.0, now.1)));
        }
        let mut rates: Vec<(FrameRate, String)> = RATES.iter().filter_map(|&(n, d, name)| FrameRate::new(n, d).map(|r| (r, name.to_owned()))).collect();
        if !rates.iter().any(|r| r.0 == canvas.rate) {
            rates.insert(0, (canvas.rate, rate_text(canvas.rate)));
        }
        let size_combo = self.combo(
            "ve-canvas-size",
            tr(im::ToolbarCustomizationItemViewModel_CanvasSize),
            sizes.iter().map(|s| s.2.clone().into()).collect(),
            sizes.iter().position(|s| (s.0, s.1) == now),
            COMBO_WIDTH,
            window,
            cx,
            move |this, i, _, cx| {
                let (w, h, _) = sizes[i];
                this.edit(cx, |p| (p.canvas.width, p.canvas.height) = (w, h));
            },
        );
        let rate_combo = self.combo(
            "ve-canvas-rate",
            tr(v::FrameRate),
            rates.iter().map(|r| r.1.clone().into()).collect(),
            rates.iter().position(|r| r.0 == canvas.rate),
            COMBO_WIDTH,
            window,
            cx,
            move |this, i, _, cx| {
                let rate = rates[i].0;
                this.edit(cx, |p| p.canvas.rate = rate);
            },
        );
        self.section("ve-sec-project", tr(v::Project), cx)
            .child(row(tr(im::ToolbarCustomizationItemViewModel_CanvasSize), size_combo))
            .child(row(tr(v::FrameRate), rate_combo))
            .children(self.backdrop_rows(&canvas.backdrop, p, window, cx))
            .into_any_element()
    }

    /// What lies behind every clip.
    fn backdrop_rows(&self, backdrop: &Backdrop, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let kinds = [im::MainViewModel_BackgroundModeColor, im::MainViewModel_BackgroundModeGradient, im::MainViewModel_BackgroundModeImage, v::BackdropBlur];
        let now = match backdrop {
            Backdrop::Color(_) => 0,
            Backdrop::Gradient { .. } => 1,
            Backdrop::Image { .. } => 2,
            Backdrop::Blur { .. } => 3,
        };
        let kind = self.combo("ve-backdrop-kind", tr(im::EditorView_Background), kinds.iter().map(|&k| tr(k).into()).collect(), Some(now), COMBO_WIDTH, window, cx, move |this, i, window, cx| {
            let made = match i {
                _ if i == now => return,
                0 => Backdrop::Color(Color::BLACK),
                1 => Backdrop::Gradient { from: Color([37, 99, 235, 255]), to: Color([147, 51, 234, 255]), angle: 45.0 },
                2 => return this.browse_backdrop(window, cx),
                _ => Backdrop::Blur { strength: 0.6 },
            };
            this.edit(cx, |p| p.canvas.backdrop = made);
        });
        let mut rows = vec![row(tr(im::EditorView_Background), kind).into_any_element()];
        let picked = |c: Rgba8| Color([c.r, c.g, c.b, 255]);
        match backdrop {
            Backdrop::Color(color) => {
                let button = self.color_button("ve-backdrop", to_rgba8(*color), false, p, cx, move |this, c, cx| this.edit_open("backdrop", cx, |p| p.canvas.backdrop = Backdrop::Color(picked(c))));
                rows.push(row(tr(im::MainViewModel_BackgroundModeColor), button).into_any_element());
            }
            &Backdrop::Gradient { from, to, angle } => {
                let set = |this: &mut Self, cx: &mut Context<Self>, change: &dyn Fn(&mut Color, &mut Color, &mut f64)| {
                    this.edit_open("backdrop", cx, |p| {
                        if let Backdrop::Gradient { from, to, angle } = &mut p.canvas.backdrop {
                            change(from, to, angle);
                        }
                    });
                };
                let buttons = div()
                    .flex()
                    .gap(px(6.0))
                    .child(self.color_button("ve-gradient-from", to_rgba8(from), false, p, cx, move |this, c, cx| set(this, cx, &|from, _, _| *from = picked(c))))
                    .child(self.color_button("ve-gradient-to", to_rgba8(to), false, p, cx, move |this, c, cx| set(this, cx, &|_, to, _| *to = picked(c))));
                rows.push(row(tr(v::Colors), buttons).into_any_element());
                rows.push(
                    slide(
                        Slide { id: "ve-gradient-angle", label: tr(fx::ImageEffectProperty_Angle).into(), value: angle, range: (0.0, 360.0), step: 5.0, rest: 45.0, text: format!("{}°", whole(angle)) },
                        sharex_ui::fields::by_value(cx, move |this: &mut Self, value: f64, _, cx| set(this, cx, &|_, _, angle| *angle = value)),
                        self.committer(cx),
                    )
                    .into_any_element(),
                );
            }
            Backdrop::Image { path } => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let button = sharex_ui::focus::tab_stop(sharex_photo_editor_ui::controls::button("ve-backdrop-image", tr(v::ChooseImage), None), true, p).on_click(cx.listener(|this, _, window, cx| this.browse_backdrop(window, cx)));
                rows.push(row(div().overflow_hidden().whitespace_nowrap().text_ellipsis().child(name), button).into_any_element());
            }
            &Backdrop::Blur { strength } => rows.push(
                slide(
                    Slide { id: "ve-backdrop-blur", label: tr(fx::ImageEffectProperty_Strength).into(), value: strength, range: (0.05, 1.0), step: 0.01, rest: 0.6, text: percent(strength) },
                    sharex_ui::fields::by_value(cx, |this: &mut Self, value: f64, _, cx| this.edit_open("backdrop", cx, |p| p.canvas.backdrop = Backdrop::Blur { strength: value })),
                    self.committer(cx),
                )
                .into_any_element(),
            ),
        }
        rows
    }

    fn browse_backdrop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let types = sharex_ui::open_dialog::type_and_all(tr(im::MainViewModel_BackgroundModeImage), &sharex_video_editor::probe::IMAGE_EXTENSIONS);
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::file().file_types(types).title(tr(v::ChooseImage)), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| this.edit(cx, |p| p.canvas.backdrop = Backdrop::Image { path }));
            }
        })
        .detach();
    }

    /// A button that shows a colour and opens a picker for it.
    pub(crate) fn color_button(&self, id: &'static str, color: Rgba8, alpha: bool, p: &Palette, cx: &mut Context<Self>, set: impl Fn(&mut Self, Rgba8, &mut Context<Self>) + Clone + 'static) -> AnyElement {
        let open = self.picker.as_ref().filter(|o| o.id == id).map(|o| o.picker.clone());
        let button = sharex_ui::focus::tab_stop(sharex_ui::a11y::button(sharex_photo_editor_ui::controls::frame(id), sharex_ui::color_picker::format_hex(color)), true, p)
            .w(px(46.0))
            .h(px(22.0))
            .p(px(3.0))
            .cursor_pointer()
            .child(div().size_full().rounded(px(1.0)).bg(hsla(color)))
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.picker.take().is_none_or(|o| o.id != id) {
                    let picker = cx.new(|cx| ColorPicker::new(color, window, cx).kind(if alpha { ColorPickerKind::FlyoutView } else { ColorPickerKind::FlyoutViewOpaque }));
                    let set = set.clone();
                    let _subscription = cx.subscribe(&picker, move |this: &mut Self, _, e: &ColorPickerEvent, cx| {
                        if let ColorPickerEvent::Changed(c) = *e {
                            set(this, c, cx);
                        }
                    });
                    this.picker = Some(OpenPicker { id, picker, _subscription });
                }
                cx.notify();
            }));
        let mut el = div().relative().child(button);
        if let Some(picker) = open {
            // The picker is drawn in ShareX's theme, and so is what is behind it.
            let p = sharex_ui::Theme::get(cx).palette.clone();
            let view = cx.entity().downgrade();
            el = el.child(div().absolute().top(px(26.0)).right_0().child(
                sharex_ui::dismiss::popup_closed_by(
                    gpui::anchored().snap_to_window_with_margin(px(4.0)).child(
                        div().id(SharedString::from(format!("{id}-popup"))).occlude().bg(hsla(p.control_background)).scaled_border(1.0).border_color(hsla(p.border)).rounded(px(4.0)).p(px(8.0)).child(picker),
                    ),
                    move |_, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.picker = None;
                            this.finish_edit(cx);
                        });
                    },
                )
                .with_priority(3),
            ));
        }
        el.into_any_element()
    }

    /// The name of the media a clip plays, for lists.
    pub(crate) fn clip_name(&self, clip: &Clip) -> String {
        crate::properties::content_name(&clip.content).or_else(|| self.project().media_of(clip).map(|m| m.name())).unwrap_or_else(|| tr(mn::DestinationRoutesWindow_KindFile).to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_minus_zero() {
        assert_eq!([-0.004, -0.0, 0.0, 0.5, -1.0].map(percent), ["0%", "0%", "0%", "50%", "-100%"]);
        assert_eq!(format!("{}°", whole(-0.3)), "0°");
    }
}
