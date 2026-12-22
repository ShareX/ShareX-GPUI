//! The properties: of the selected clip, or of the project's picture when nothing is selected.

use crate::controls::{card, heading, row, slide, tool_button, Slide};
use crate::window::{OpenPicker, VideoEditorWindow};
use gpui::{div, prelude::FluentBuilder, px, AnyElement, AppContext, Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window};
use sharex_icons::image_effect as fx;
use sharex_l10n::{image_editor as im, main as mn, photo_editor as ph, screen_capture as sc, tools as t, tr, video_editor as v};
use sharex_theme::{Palette, Rgba8};
use sharex_ui::border::ScaledBorder;
use sharex_ui::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerKind};
use sharex_ui::hsla;
use sharex_video_editor::model::{Backdrop, Canvas, Clip, Color, Id, MediaKind, SPEEDS};
use sharex_video_editor::time::{format_time, FrameRate, Time};

const WIDTH: f32 = 272.0;

/// The usual shapes of a video, by its shorter side of 1080 pixels.
const SIZES: [(u32, u32, &str); 6] = [(1920, 1080, "16:9"), (1080, 1920, "9:16"), (1080, 1080, "1:1"), (1080, 1350, "4:5"), (1440, 1080, "4:3"), (2520, 1080, "21:9")];
const RATES: [(i32, i32, &str); 7] = [(24, 1, "24"), (25, 1, "25"), (30000, 1001, "29.97"), (30, 1, "30"), (50, 1, "50"), (60000, 1001, "59.94"), (60, 1, "60")];

pub fn percent(v: f64) -> String {
    format!("{:.0}%", v * 100.0)
}

pub fn rate_text(rate: FrameRate) -> String {
    let v = rate.as_f64();
    if (v - v.round()).abs() < 0.001 { format!("{v:.0}") } else { format!("{v:.2}") }
}

pub fn to_rgba8(c: Color) -> Rgba8 {
    let [r, g, b, a] = c.0;
    Rgba8 { r, g, b, a }
}

impl VideoEditorWindow {
    /// A slider that changes something of a clip.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn clip_slider(&self, clip: Id, slide_: Slide, cx: &mut Context<Self>, set: impl Fn(&mut Clip, f64) + 'static) -> AnyElement {
        let step = format!("{}-{}", slide_.id, clip.0);
        slide(
            slide_,
            sharex_ui::fields::by_value(cx, move |this: &mut Self, value: f64, _, cx| {
                this.edit_open(&step, cx, |p| {
                    if p.is_editable(clip)
                        && let Some(c) = p.clip_mut(clip)
                    {
                        set(c, value);
                    }
                });
            }),
            self.committer(cx),
        )
        .into_any_element()
    }

    pub(crate) fn render_inspector(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let cards = match self.selection[..] {
            [id] if self.project().clip(id).is_some() => self.clip_cards(id, p, cx),
            [] => vec![self.canvas_card(p, window, cx)],
            _ => vec![card(p).child(heading(tr(v::ClipsSelected).replace("{0}", &self.selection.len().to_string()), p)).into_any_element()],
        };
        div()
            .id("ve-inspector")
            .flex_none()
            .w(px(WIDTH))
            .overflow_y_scroll()
            .p(px(8.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .scaled_border_l(1.0)
            .border_color(hsla(p.border))
            .children(cards)
    }

    fn clip_cards(&self, id: Id, p: &Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let project = self.project();
        let (Some(clip), Some((track, _))) = (project.clip(id).cloned(), project.find(id)) else { return Vec::new() };
        let Some(media) = project.media_of(&clip).cloned() else { return Vec::new() };
        if project.tracks[track].locked {
            return vec![card(p).child(heading(media.name(), p)).child(tr(v::TrackIsLocked)).into_any_element()];
        }
        let on_picture = project.tracks[track].kind == sharex_video_editor::model::TrackKind::Visual;
        let mut cards = Vec::new();

        let mut about = card(p).child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().child(heading(media.name(), p))).child(row(tr(v::Duration), format_time(clip.length)));
        if media.kind != MediaKind::Image {
            let speed = clip.source().map_or(1.0, |s| s.speed);
            // The slider goes by doublings, so slower has as much room as faster.
            let step = format!("ve-speed-{}", id.0);
            about = about.child(slide(
                Slide { id: "ve-speed", label: tr(t::MonitorTestWindow_Speed).into(), value: speed.log2(), range: (-2.0, 3.0), step: 0.05, rest: 0.0, text: format!("{speed:.2}×") },
                sharex_ui::fields::by_value(cx, move |this: &mut Self, value: f64, _, cx| {
                    let speed = value.exp2();
                    // Whole numbers of tenths near them.
                    let speed = if (speed * 10.0 - (speed * 10.0).round()).abs() < 0.15 { (speed * 10.0).round() / 10.0 } else { (speed * 100.0).round() / 100.0 };
                    this.edit_open(&step, cx, |p| p.set_speed(id, speed.clamp(SPEEDS.0, SPEEDS.1)));
                }),
                self.committer(cx),
            ));
        }
        cards.push(about.into_any_element());

        if on_picture {
            let b = clip.placement;
            let slider = |id_: &'static str, label: &'static str, value: f64, range, step, rest, text: String| Slide { id: id_, label: label.into(), value, range, step, rest, text };
            let flips = div()
                .flex()
                .gap(px(4.0))
                .child(tool_button("ve-flip-x", fx::FLIP_HORIZONTAL, tr(ph::EditorCommands_FlipHorizontal), true, b.flip_x, cx.listener(move |this, _, _, cx| this.change_clip(id, cx, |c| c.placement.flip_x = !c.placement.flip_x))))
                .child(tool_button("ve-flip-y", fx::FLIP_VERTICAL, tr(ph::EditorCommands_FlipVertical), true, b.flip_y, cx.listener(move |this, _, _, cx| this.change_clip(id, cx, |c| c.placement.flip_y = !c.placement.flip_y))))
                .child(tool_button("ve-reset-place", sharex_icons::app::RESET, tr(ph::ColorPickerDialog_Reset), b != Default::default(), false, cx.listener(move |this, _, _, cx| this.change_clip(id, cx, |c| c.placement = Default::default()))));
            cards.push(
                card(p)
                    .child(row(heading(tr(v::Placement), p), flips))
                    .child(self.clip_slider(id, slider("ve-scale", tr(t::ImageWatermarkWindow_Scale), b.scale, (0.05, 4.0), 0.01, 1.0, percent(b.scale)), cx, |c, v| c.placement.scale = v))
                    .child(self.clip_slider(id, slider("ve-x", "X", b.x, (-1.0, 1.0), 0.005, 0.0, percent(b.x)), cx, |c, v| c.placement.x = v))
                    .child(self.clip_slider(id, slider("ve-y", "Y", b.y, (-1.0, 1.0), 0.005, 0.0, percent(b.y)), cx, |c, v| c.placement.y = v))
                    .child(self.clip_slider(id, slider("ve-rotation", tr(t::ImageWatermarkWindow_Rotation), b.rotation, (-180.0, 180.0), 1.0, 0.0, format!("{:.0}°", b.rotation)), cx, |c, v| c.placement.rotation = v))
                    .child(self.clip_slider(id, slider("ve-opacity", tr(im::AnnotationToolbar_Opacity), b.opacity, (0.0, 1.0), 0.01, 1.0, percent(b.opacity)), cx, |c, v| c.placement.opacity = v))
                    .into_any_element(),
            );
            let crop = b.crop;
            cards.push(
                card(p)
                    .child(heading(tr(ph::EditorCommands_Crop), p))
                    .child(self.clip_slider(id, slider("ve-crop-left", tr(ph::Enum_CanvasAnchor_Left), crop.left, (0.0, 0.9), 0.005, 0.0, percent(crop.left)), cx, |c, v| {
                        c.placement.crop.left = v;
                        c.placement.crop = c.placement.crop.valid();
                    }))
                    .child(self.clip_slider(id, slider("ve-crop-top", tr(ph::Enum_CanvasAnchor_Top), crop.top, (0.0, 0.9), 0.005, 0.0, percent(crop.top)), cx, |c, v| {
                        c.placement.crop.top = v;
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

        if media.has_audio {
            let s = clip.sound;
            let longest = clip.length.seconds().min(10.0);
            let fade = |id_: &'static str, label: &'static str, value: Time| Slide { id: id_, label: label.into(), value: value.seconds(), range: (0.0, longest), step: 0.1, rest: 0.0, text: format!("{:.1} s", value.seconds()) };
            let muted = s.muted;
            cards.push(
                card(p)
                    .child(row(
                        heading(tr(sc::FFmpegOptionsWindow_Audio), p),
                        tool_button("ve-clip-mute", if muted { sharex_icons::app::MUTE } else { sharex_icons::app::VOLUME }, tr(if muted { t::VideoPlayer_Unmute } else { t::VideoPlayer_Mute }), true, muted, cx.listener(move |this, _, _, cx| this.change_clip(id, cx, |c| c.sound.muted = !c.sound.muted))),
                    ))
                    .when(!muted, |d| {
                        d.child(self.clip_slider(id, Slide { id: "ve-clip-volume", label: tr(v::Volume).into(), value: s.volume, range: (0.0, 3.0), step: 0.01, rest: 1.0, text: percent(s.volume) }, cx, |c, v| c.sound.volume = v))
                            .child(self.clip_slider(id, fade("ve-fade-in", tr(v::FadeIn), s.fade_in), cx, |c, v| c.sound.fade_in = Time::from_seconds(v).min(c.length)))
                            .child(self.clip_slider(id, fade("ve-fade-out", tr(v::FadeOut), s.fade_out), cx, |c, v| c.sound.fade_out = Time::from_seconds(v).min(c.length)))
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

    /// Changes a clip as one step to undo.
    pub(crate) fn change_clip(&mut self, clip: Id, cx: &mut Context<Self>, change: impl FnOnce(&mut Clip)) {
        self.edit(cx, |p| {
            if p.is_editable(clip)
                && let Some(c) = p.clip_mut(clip)
            {
                change(c);
            }
        });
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
            WIDTH - 42.0,
            p,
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
            96.0,
            p,
            window,
            cx,
            move |this, i, _, cx| {
                let rate = rates[i].0;
                this.edit(cx, |p| p.canvas.rate = rate);
            },
        );
        let Backdrop::Color(color) = canvas.backdrop;
        card(p)
            .gap(px(10.0))
            .child(heading(tr(v::Project), p))
            .child(div().flex().flex_col().gap(px(4.0)).child(tr(im::ToolbarCustomizationItemViewModel_CanvasSize)).child(size_combo))
            .child(row(tr(v::FrameRate), rate_combo))
            .child(row(tr(t::ImageConverterWindow_BackgroundColor), self.color_button("ve-backdrop", to_rgba8(color), p, cx, |this, c, cx| {
                this.edit_open("backdrop", cx, |p| p.canvas.backdrop = Backdrop::Color(Color([c.r, c.g, c.b, 255])));
            })))
            .into_any_element()
    }

    /// A button that shows a colour and opens a picker for it.
    pub(crate) fn color_button(&self, id: &'static str, color: Rgba8, p: &Palette, cx: &mut Context<Self>, set: impl Fn(&mut Self, Rgba8, &mut Context<Self>) + Clone + 'static) -> AnyElement {
        let open = self.picker.as_ref().filter(|o| o.id == id).map(|o| o.picker.clone());
        let button = sharex_ui::a11y::name(sharex_ui::controls::button_frame(id, p, false, false), sharex_ui::color_picker::format_hex(color))
            .h(px(30.0))
            .px(px(6.0))
            .flex()
            .items_center()
            .child(div().w(px(36.0)).h(px(18.0)).rounded(px(3.0)).scaled_border(1.0).border_color(hsla(p.separator)).bg(hsla(color)))
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.picker.take().is_none_or(|o| o.id != id) {
                    let picker = cx.new(|cx| ColorPicker::new(color, window, cx).kind(ColorPickerKind::FlyoutViewOpaque));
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
            let view = cx.entity().downgrade();
            el = el.child(div().absolute().top(px(34.0)).right_0().child(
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
        self.project().media_of(clip).map(|m| m.name()).unwrap_or_else(|| tr(mn::DestinationRoutesWindow_KindFile).to_owned())
    }
}
