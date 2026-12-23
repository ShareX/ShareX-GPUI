//! The properties that belong to one kind of clip each: text, shapes, regions and zooms; and what every picture has: its
//! frame, its colours and its transitions.

use crate::controls::{check_row, row, slider, tool_button, vsep};
use crate::inspector::{percent, to_rgba8, COMBO_WIDTH, FILL};
use crate::stage::LEAST_ZOOM;
use crate::window::VideoEditorWindow;
use gpui::component::input::{InputEvent, Textarea, TextareaState};
use gpui::component::Sizable as _;
use gpui::{div, prelude::FluentBuilder, px, AnyElement, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, Subscription, Window};
use sharex_icons::{app as i, image_editor as ie_icons};
use sharex_l10n::{helpers as h, history as hi, image_editor as im, image_effects as fx, main as mn, photo_editor as ph, tools as t, tr, video_editor as v};
use sharex_theme::photo_editor::colors as c;
use sharex_theme::{Palette, Rgba8};
use sharex_ui::hsla;
use sharex_ui::text_undo::SetText as _;
use sharex_video_editor::model::{Align, Clip, Color, Content, Id, Region, RegionKind, Shape, ShapeKind, Side, Text, Transition, TransitionKind, Zoom, ZOOMS};
use sharex_video_editor::font_families;
use sharex_video_editor::pointer::PointerTrack;
use sharex_video_editor::time::Time;

/// The box a text clip is written in.
pub struct TextBox {
    clip: Id,
    pub state: Entity<TextareaState>,
    _subscription: Subscription,
}

pub fn to_color(c: Rgba8) -> Color {
    Color([c.r, c.g, c.b, c.a])
}

pub fn shape_name(kind: ShapeKind) -> &'static str {
    tr(match kind {
        ShapeKind::Rectangle => im::ToolbarCustomizationItemViewModel_Rectangle,
        ShapeKind::Ellipse => im::ToolbarCustomizationItemViewModel_Ellipse,
        ShapeKind::Arrow => im::ToolbarCustomizationItemViewModel_Arrow,
        ShapeKind::Line => ph::Enum_ShapeKind_Line,
    })
}

pub fn region_name(kind: RegionKind) -> &'static str {
    tr(match kind {
        RegionKind::Blur => im::ToolbarCustomizationItemViewModel_Blur,
        RegionKind::Pixelate => im::ToolbarCustomizationItemViewModel_Pixelate,
        RegionKind::Spotlight => im::ToolbarCustomizationItemViewModel_Spotlight,
    })
}

fn transition_name(kind: TransitionKind) -> &'static str {
    tr(match kind {
        TransitionKind::Fade => v::TransitionFade,
        TransitionKind::Slide => v::TransitionSlide,
        TransitionKind::Push => v::TransitionPush,
        TransitionKind::Wipe => v::TransitionWipe,
        TransitionKind::Grow => v::TransitionGrow,
    })
}

/// The transitions that differ from each other. A push without a clip right before to push out is a slide, so it is left out.
fn transition_kinds(pushes: bool) -> Vec<TransitionKind> {
    TransitionKind::ALL.into_iter().filter(|&k| pushes || k != TransitionKind::Push).collect()
}

/// Where `kind` is in `kinds`. A push set while there was a clip to push out is the slide it now looks like.
fn transition_index(kinds: &[TransitionKind], kind: TransitionKind) -> usize {
    let at = |kind| kinds.iter().position(|&k| k == kind);
    at(kind).or_else(|| at(TransitionKind::Slide)).unwrap_or(0)
}

fn side_name(side: Side) -> &'static str {
    tr(match side {
        Side::Left => ph::Enum_CanvasAnchor_Left,
        Side::Right => ph::Enum_CanvasAnchor_Right,
        Side::Top => ph::Enum_CanvasAnchor_Top,
        Side::Bottom => ph::Enum_CanvasAnchor_Bottom,
    })
}

/// The name and icon of a clip that plays no media.
pub fn content_label(content: &Content) -> Option<(String, &'static str)> {
    Some(match content {
        Content::Media(_) => return None,
        Content::Text(text) => {
            let line = text.text.split_whitespace().collect::<Vec<_>>().join(" ");
            (if line.is_empty() { tr(im::ToolbarCustomizationItemViewModel_Text).to_owned() } else { line }, ie_icons::TEXT)
        }
        Content::Shape(s) => (
            shape_name(s.kind).to_owned(),
            match s.kind {
                ShapeKind::Rectangle => ie_icons::RECTANGLE,
                ShapeKind::Ellipse => ie_icons::ELLIPSE,
                ShapeKind::Arrow => ie_icons::ARROW,
                ShapeKind::Line => ie_icons::LINE,
            },
        ),
        Content::Region(r) => (region_name(r.kind).to_owned(), region_icon(r.kind)),
        Content::Zoom(_) => (tr(v::Zoom).to_owned(), i::ZOOM_IN),
    })
}

fn region_icon(kind: RegionKind) -> &'static str {
    match kind {
        RegionKind::Blur => ie_icons::BLUR,
        RegionKind::Pixelate => ie_icons::PIXELATE,
        RegionKind::Spotlight => ie_icons::SPOTLIGHT,
    }
}

/// What the rail offers to add, with its name and icon.
pub fn addable() -> Vec<(Content, &'static str, &'static str)> {
    let text = Text { text: tr(v::TextPlaceholder).to_owned(), ..Default::default() };
    let arrow = Shape { kind: ShapeKind::Arrow, width: 0.35, stroke: 0.012, ..Default::default() };
    let region = |kind| Content::Region(Region { kind, ..Default::default() });
    let spotlight = Region { kind: RegionKind::Spotlight, round: 0.2, feather: 0.1, ..Default::default() };
    vec![
        (Content::Text(text), tr(im::ToolbarCustomizationItemViewModel_Text), ie_icons::TEXT),
        (Content::Zoom(Zoom::default()), tr(v::Zoom), i::ZOOM_IN),
        (Content::Shape(arrow), shape_name(ShapeKind::Arrow), ie_icons::ARROW),
        (Content::Shape(Shape { kind: ShapeKind::Line, width: 0.35, stroke: 0.012, ..Default::default() }), shape_name(ShapeKind::Line), ie_icons::LINE),
        (Content::Shape(Shape::default()), shape_name(ShapeKind::Rectangle), ie_icons::RECTANGLE),
        (Content::Shape(Shape { kind: ShapeKind::Ellipse, ..Default::default() }), shape_name(ShapeKind::Ellipse), ie_icons::ELLIPSE),
        (region(RegionKind::Blur), region_name(RegionKind::Blur), ie_icons::BLUR),
        (region(RegionKind::Pixelate), region_name(RegionKind::Pixelate), ie_icons::PIXELATE),
        (Content::Region(spotlight), region_name(RegionKind::Spotlight), ie_icons::SPOTLIGHT),
    ]
}

/// Parts of the canvas's height as pixels of a 1080 line video, which is what people know.
fn pixels(v: f64) -> String {
    format!("{:.0}", v * 1080.0)
}

impl VideoEditorWindow {
    /// Changes the text of a clip.
    fn set_text(&mut self, clip: Id, change: impl FnOnce(&mut Text), cx: &mut Context<Self>) {
        self.change_clip(clip, cx, |c| {
            if let Content::Text(t) = &mut c.content {
                change(t);
            }
        });
    }

    /// Whether the keyboard is in the text box.
    pub(crate) fn is_typing(&self, window: &Window, cx: &gpui::App) -> bool {
        self.text_box.as_ref().is_some_and(|b| b.state.focus_handle(cx).is_focused(window)) || self.picker.as_ref().is_some_and(|p| p.picker.read(cx).is_typing(window, cx))
    }

    /// Keeps the text box with the selected text clip: a new one for another clip, and the clip's text after an undo.
    pub(crate) fn sync_text_box(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = match self.selection[..] {
            [id] => self.project().clip(id).and_then(|c| if let Content::Text(t) = &c.content { Some((id, t.text.clone())) } else { None }),
            _ => None,
        };
        let Some((clip, text)) = selected else {
            self.text_box = None;
            return;
        };
        if let Some(b) = self.text_box.as_ref().filter(|b| b.clip == clip) {
            if b.state.read(cx).value() != text.as_str() {
                b.state.clone().set_text_if_changed(text, window, cx);
            }
            return;
        }
        let state = cx.new(|cx| sharex_ui::scroll_bar::text_area(TextareaState::new(window, cx).default_value(text)));
        let _subscription = cx.subscribe(&state, move |this: &mut Self, state, e: &InputEvent, cx| match e {
            InputEvent::Change => {
                let text = state.read(cx).value().to_string();
                if this.project().clip(clip).is_some_and(|c| matches!(&c.content, Content::Text(t) if t.text != text)) {
                    this.edit_open(&format!("text-{}", clip.0), cx, |p| {
                        if let Some(Content::Text(t)) = p.clip_mut(clip).map(|c| &mut c.content) {
                            t.text = text;
                        }
                    });
                }
            }
            InputEvent::Blur => this.finish_edit(cx),
            _ => {}
        });
        self.text_box = Some(TextBox { clip, state, _subscription });
    }

    pub(crate) fn text_card(&self, id: Id, text: &Text, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let edit = |set: fn(&mut Text, f64)| {
            move |c: &mut Clip, value: f64| {
                if let Content::Text(t) = &mut c.content {
                    set(t, value);
                }
            }
        };
        let writing = self.text_box.as_ref().filter(|b| b.clip == id).map(|b| {
            let size = gpui::component::Size::Size(px(16.0));
            let area = sharex_ui::text_menu::textarea(Textarea::new(&b.state).appearance(false).aria_label(tr(im::ToolbarCustomizationItemViewModel_Text)).with_size(size).h_full(), &b.state);
            sharex_ui::text_area::text_area_box(&b.state, sharex_ui::text_area::VerticalContent::Top, size, true, true, p, area, cx).h(px(76.0)).px(px(4.0)).py(px(4.0))
        });
        let fonts = font_families();
        let names = fonts.iter().map(|f| SharedString::from(f.clone())).collect();
        let font = self.combo("ve-font", tr(fx::ImageEffectProperty_Font), names, fonts.iter().position(|f| *f == text.font), FILL, window, cx, move |this, i, _, cx| {
            let font = font_families()[i].clone();
            this.set_text(id, |t| t.font = font, cx);
        });
        let align = |align: Align, name, icon, label, cx: &mut Context<Self>| tool_button(name, icon, tr(label), true, text.align == align, cx.listener(move |this, _, _, cx| this.set_text(id, |t| t.align = align, cx)));
        let looks = div()
            .flex()
            .justify_between()
            .child(
                div()
                    .flex()
                    .gap(px(2.0))
                    .child(tool_button("ve-bold", i::BOLD, tr(ph::PropertiesPanel_Bold), true, text.bold, cx.listener(move |this, _, _, cx| this.set_text(id, |t| t.bold = !t.bold, cx))))
                    .child(tool_button("ve-italic", i::ITALIC, tr(ph::PropertiesPanel_Italic), true, text.italic, cx.listener(move |this, _, _, cx| this.set_text(id, |t| t.italic = !t.italic, cx)))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(2.0))
                    .child(align(Align::Left, "ve-left", i::ALIGN_LEFT, ph::Enum_TextAlignment_Left, cx))
                    .child(align(Align::Center, "ve-center", i::ALIGN_CENTER, ph::EditorCommands_Center, cx))
                    .child(align(Align::Right, "ve-right", i::ALIGN_RIGHT, ph::Enum_TextAlignment_Right, cx)),
            );
        let color = self.color_button("ve-text-color", to_rgba8(text.color), true, p, cx, move |this, c, cx| this.edit_text_open(id, "color", cx, move |t| t.color = to_color(c)));
        let outline_color = self.color_button("ve-outline-color", to_rgba8(text.outline_color), true, p, cx, move |this, c, cx| this.edit_text_open(id, "outline", cx, move |t| t.outline_color = to_color(c)));
        let boxed = text.background;
        let shadow = text.shadow;
        self.section("ve-sec-text", tr(im::ToolbarCustomizationItemViewModel_Text), cx)
            .children(writing)
            .child(font)
            .child(looks)
            .child(self.clip_slider(id, slider("ve-text-size", tr(t::RemoteStorageBrowser_Size), text.size, (0.02, 0.4), 0.0025, 0.08, pixels(text.size)), cx, edit(|t, v| t.size = v)))
            .child(row(tr(im::MainViewModel_BackgroundModeColor), color))
            .child(self.clip_slider(id, slider("ve-text-outline", tr(fx::ImageEffect_Outline), text.outline, (0.0, 0.02), 0.0005, 0.0, pixels(text.outline)), cx, edit(|t, v| t.outline = v)))
            .when(text.outline > 0.0, |d| d.child(row(tr(v::OutlineColor), outline_color)))
            .child(check_row("ve-text-shadow", tr(im::AnnotationToolbar_Shadow), shadow, true, p, cx.listener(move |this, _, _, cx| this.set_text(id, |t| t.shadow = !t.shadow, cx))))
            .child(check_row("ve-text-box", tr(im::EditorView_Background), boxed.is_some(), true, p, cx.listener(move |this, _, _, cx| this.set_text(id, |t| t.background = if t.background.is_some() { None } else { Some(Color([0, 0, 0, 200])) }, cx))))
            .when_some(boxed, |d, boxed| {
                let button = self.color_button("ve-text-box-color", to_rgba8(boxed), true, p, cx, move |this, c, cx| this.edit_text_open(id, "box", cx, move |t| t.background = Some(to_color(c))));
                d.child(row(tr(t::ImageConverterWindow_BackgroundColor), button))
            })
            .into_any_element()
    }

    /// Changes text as part of a step that goes on (a colour being picked).
    fn edit_text_open(&mut self, clip: Id, name: &str, cx: &mut Context<Self>, change: impl FnOnce(&mut Text)) {
        self.edit_open(&format!("text-{name}-{}", clip.0), cx, |p| {
            if let Some(Content::Text(t)) = p.clip_mut(clip).map(|c| &mut c.content) {
                change(t);
            }
        });
    }

    pub(crate) fn shape_card(&self, id: Id, shape: &Shape, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let edit = |set: fn(&mut Shape, f64)| {
            move |c: &mut Clip, value: f64| {
                if let Content::Shape(s) = &mut c.content {
                    set(s, value);
                }
            }
        };
        let kinds = ShapeKind::ALL.iter().map(|&k| shape_name(k).into()).collect();
        let kind = self.combo("ve-shape", tr(hi::HistoryWindows_Type), kinds, ShapeKind::ALL.iter().position(|&k| k == shape.kind), COMBO_WIDTH, window, cx, move |this, i, _, cx| {
            this.change_clip(id, cx, |c| {
                if let Content::Shape(s) = &mut c.content {
                    s.kind = ShapeKind::ALL[i];
                }
            });
        });
        let set_color = move |this: &mut Self, name: &str, cx: &mut Context<Self>, set: &dyn Fn(&mut Shape)| {
            this.edit_open(&format!("shape-{name}-{}", id.0), cx, |p| {
                if let Some(Content::Shape(s)) = p.clip_mut(id).map(|c| &mut c.content) {
                    set(s);
                }
            });
        };
        let line = self.color_button("ve-stroke-color", to_rgba8(shape.stroke_color), true, p, cx, move |this, c, cx| set_color(this, "stroke", cx, &|s| s.stroke_color = to_color(c)));
        let fill = self.color_button("ve-fill-color", to_rgba8(shape.fill), true, p, cx, move |this, c, cx| set_color(this, "fill", cx, &|s| s.fill = to_color(c)));
        self.section("ve-sec-shape", shape_name(shape.kind), cx)
            .child(row(tr(hi::HistoryWindows_Type), kind))
            .child(self.clip_slider(id, slider("ve-stroke", tr(im::AnnotationToolbar_Thickness), shape.stroke, (0.0, 0.05), 0.0005, 0.009, pixels(shape.stroke)), cx, edit(|s, v| s.stroke = v)))
            .child(row(tr(im::MainViewModel_BackgroundModeColor), line))
            .when(!shape.kind.is_line(), |d| d.child(row(tr(v::Fill), fill)))
            .when(shape.kind == ShapeKind::Rectangle, |d| {
                d.child(self.clip_slider(id, slider("ve-shape-radius", tr(fx::ImageEffectProperty_CornerRadius), shape.radius, (0.0, 0.2), 0.0025, 0.0, pixels(shape.radius)), cx, edit(|s, v| s.radius = v)))
            })
            .child(check_row("ve-shape-shadow", tr(im::AnnotationToolbar_Shadow), shape.shadow, true, p, cx.listener(move |this, _, _, cx| {
                this.change_clip(id, cx, |c| {
                    if let Content::Shape(s) = &mut c.content {
                        s.shadow = !s.shadow;
                    }
                });
            })))
            .into_any_element()
    }

    pub(crate) fn region_card(&self, id: Id, region: &Region, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let edit = |set: fn(&mut Region, f64)| {
            move |c: &mut Clip, value: f64| {
                if let Content::Region(r) = &mut c.content {
                    set(r, value);
                }
            }
        };
        let kinds = RegionKind::ALL.iter().map(|&k| region_name(k).into()).collect();
        let kind = self.combo("ve-region", tr(hi::HistoryWindows_Type), kinds, RegionKind::ALL.iter().position(|&k| k == region.kind), COMBO_WIDTH, window, cx, move |this, i, _, cx| {
            this.change_clip(id, cx, |c| {
                if let Content::Region(r) = &mut c.content {
                    r.kind = RegionKind::ALL[i];
                }
            });
        });
        self.section("ve-sec-region", region_name(region.kind), cx)
            .child(row(tr(hi::HistoryWindows_Type), kind))
            .child(self.clip_slider(id, slider("ve-strength", tr(fx::ImageEffectProperty_Strength), region.strength, (0.0, 1.0), 0.01, 0.5, percent(region.strength)), cx, edit(|r, v| r.strength = v)))
            .child(self.clip_slider(id, slider("ve-feather", tr(v::Softness), region.feather, (0.0, 1.0), 0.01, 0.05, percent(region.feather)), cx, edit(|r, v| r.feather = v)))
            .child(self.clip_slider(id, slider("ve-round", tr(v::Roundness), region.round, (0.0, 1.0), 0.01, 0.1, percent(region.round)), cx, edit(|r, v| r.round = v)))
            .into_any_element()
    }

    pub(crate) fn zoom_card(&self, id: Id, zoom: &Zoom, pointer: bool, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let edit = |set: fn(&mut Zoom, f64)| {
            move |c: &mut Clip, value: f64| {
                if let Content::Zoom(z) = &mut c.content {
                    set(z, value);
                }
            }
        };
        self.section("ve-sec-zoom", tr(v::Zoom), cx)
            .child(div().pb(px(4.0)).text_color(hsla(c::TEXT_DIM)).child(tr(v::ZoomHint)))
            .child(self.clip_slider(id, slider("ve-zoom", tr(t::ImageWatermarkWindow_Scale), zoom.amount, (LEAST_ZOOM, ZOOMS.1), 0.05, 1.8, format!("{:.2}×", zoom.amount)), cx, edit(|z, v| z.amount = v)))
            .child(self.clip_slider(id, slider("ve-zoom-ease", tr(v::EaseLength), zoom.ease.seconds(), (0.0, 3.0), 0.05, 0.7, format!("{:.2} s", zoom.ease.seconds())), cx, edit(|z, v| z.ease = Time::from_seconds(v))))
            .when(pointer, |d| {
                d.child(check_row("ve-zoom-follow", tr(v::FollowCursor), zoom.follow, true, p, cx.listener(move |this, _, _, cx| {
                    this.change_clip(id, cx, |c| {
                        if let Content::Zoom(z) = &mut c.content {
                            z.follow = !z.follow;
                        }
                    });
                })))
            })
            .into_any_element()
    }

    /// What is made of the mouse pointer of a recording.
    pub(crate) fn pointer_card(&self, id: Id, clip: &Clip, track: &PointerTrack, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let look = clip.pointer;
        let color = self.color_button("ve-click-color", to_rgba8(look.click_color), true, p, cx, move |this, c, cx| {
            this.edit_open(&format!("click-{}", id.0), cx, |p| {
                if let Some(clip) = p.clip_mut(id) {
                    clip.pointer.click_color = to_color(c);
                }
            });
        });
        let amount = Zoom::default().amount;
        let zooms = tool_button("ve-click-zooms", i::ZOOM_IN, tr(v::ZoomAtClicks), !self.project().click_zooms(amount).is_empty(), false, cx.listener(move |this, _, _, cx| {
            this.edit(cx, |p| p.add_click_zooms(amount));
        }));
        self.section("ve-sec-cursor", tr(mn::DisplayDiagnosticsWindow_MouseCursor), cx)
            .trailing(div().debug_selector(|| "ve-click-zooms".into()).child(zooms))
            .child(check_row("ve-clicks", tr(v::HighlightClicks), look.clicks, !track.clicks.is_empty(), p, cx.listener(move |this, _, _, cx| this.change_clip(id, cx, |c| c.pointer.clicks = !c.pointer.clicks))))
            .when(look.clicks, |d| d.child(row(tr(im::MainViewModel_BackgroundModeColor), color)))
            .child(div().debug_selector(|| "ve-click-sound".into()).child(check_row("ve-click-sound", tr(v::PlayClickSound), look.click_sound, !track.clicks.is_empty(), p, cx.listener(move |this, _, _, cx| {
                this.change_clip(id, cx, |c| c.pointer.click_sound = !c.pointer.click_sound);
            }))))
            .when(look.click_sound, |d| {
                d.child(self.clip_slider(id, slider("ve-click-volume", tr(v::Volume), look.click_volume, (0.0, 1.0), 0.01, 0.5, percent(look.click_volume)), cx, |c, v| c.pointer.click_volume = v))
            })
            // A recording that shows the pointer would have two.
            .when(!track.drawn, |d| {
                d.child(check_row("ve-cursor", tr(mn::MainMenuBuilder_ShowCursor), look.show, true, p, cx.listener(move |this, _, _, cx| this.change_clip(id, cx, |c| c.pointer.show = !c.pointer.show))))
                    .when(look.show, |d| {
                        d.child(self.clip_slider(id, slider("ve-cursor-size", tr(t::RemoteStorageBrowser_Size), look.size, (0.02, 0.15), 0.0025, 0.045, pixels(look.size)), cx, |c, v| c.pointer.size = v))
                            .child(self.clip_slider(id, slider("ve-cursor-smooth", tr(fx::ImageEffect_Smooth), look.smooth, (0.0, 1.0), 0.01, 0.4, percent(look.smooth)), cx, |c, v| c.pointer.smooth = v))
                    })
            })
            .into_any_element()
    }

    /// The frame of a picture and its colours.
    pub(crate) fn look_cards(&self, id: Id, clip: &Clip, p: &Palette, cx: &mut Context<Self>) -> [AnyElement; 2] {
        let look = clip.look;
        let color = self.color_button("ve-border-color", to_rgba8(look.border_color), true, p, cx, move |this, c, cx| {
            this.edit_open(&format!("border-{}", id.0), cx, |p| {
                if let Some(clip) = p.clip_mut(id) {
                    clip.look.border_color = to_color(c);
                }
            });
        });
        let frame = self
            .section("ve-sec-frame", tr(v::Frame), cx)
            .child(self.clip_slider(id, slider("ve-radius", tr(fx::ImageEffectProperty_CornerRadius), look.radius, (0.0, 0.3), 0.0025, 0.0, pixels(look.radius)), cx, |c, v| c.look.radius = v))
            .child(self.clip_slider(id, slider("ve-shadow", tr(im::AnnotationToolbar_Shadow), look.shadow, (0.0, 1.0), 0.01, 0.0, percent(look.shadow)), cx, |c, v| c.look.shadow = v))
            .child(self.clip_slider(id, slider("ve-border", tr(fx::ImageEffect_DrawBorder), look.border, (0.0, 0.05), 0.0005, 0.0, pixels(look.border)), cx, |c, v| c.look.border = v))
            .when(look.border > 0.0, |d| d.child(row(tr(im::MainViewModel_BackgroundModeColor), color)));
        let g = clip.color;
        let level = |id: &'static str, label, value: f64| slider(id, tr(label), value, (-1.0, 1.0), 0.01, 0.0, format!("{:+.0}", value * 100.0));
        let reset = tool_button("ve-reset-color", i::RESET, tr(ph::ColorPickerDialog_Reset), g != Default::default(), false, cx.listener(move |this, _, _, cx| this.change_clip(id, cx, |c| c.color = Default::default())));
        let colors = self
            .section("ve-sec-colors", tr(v::Colors), cx)
            .trailing(reset)
            .child(self.clip_slider(id, level("ve-exposure", im::EffectBrowserPanel_Effect_exposure, g.exposure), cx, |c, v| c.color.exposure = v))
            .child(self.clip_slider(id, level("ve-contrast", im::EffectBrowserPanel_Effect_contrast, g.contrast), cx, |c, v| c.color.contrast = v))
            .child(self.clip_slider(id, level("ve-saturation", im::EffectBrowserPanel_Effect_saturation, g.saturation), cx, |c, v| c.color.saturation = v))
            .child(self.clip_slider(id, level("ve-temperature", v::Temperature, g.temperature), cx, |c, v| c.color.temperature = v))
            .child(self.clip_slider(id, slider("ve-vignette", tr(im::EffectBrowserPanel_Effect_vignette), g.vignette, (0.0, 1.0), 0.01, 0.0, percent(g.vignette)), cx, |c, v| c.color.vignette = v));
        [frame.into_any_element(), colors.into_any_element()]
    }

    /// How a clip comes and goes. `neighbours` says whether another clip is right before it, which it can push out, and right
    /// after it, whose own entry leads over.
    pub(crate) fn transition_card(&self, id: Id, clip: &Clip, (precedes, follows): (bool, bool), window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut section = self.section("ve-sec-transition", tr(v::Transition), cx);
        for entry in [true, false] {
            if !entry && follows {
                break;
            }
            let now = if entry { clip.entry } else { clip.exit };
            let set = move |this: &mut Self, cx: &mut Context<Self>, change: &dyn Fn(Option<Transition>) -> Option<Transition>| {
                this.change_clip(id, cx, |c| {
                    let slot = if entry { &mut c.entry } else { &mut c.exit };
                    *slot = change(*slot);
                });
            };
            let (kind_id, side_id, length_id) = if entry { ("ve-entry", "ve-entry-side", "ve-entry-length") } else { ("ve-exit", "ve-exit-side", "ve-exit-length") };
            let label = tr(if entry { v::TransitionIn } else { v::TransitionOut });
            let kinds = transition_kinds(entry && precedes);
            let names = std::iter::once(tr(h::HotkeyType_None)).chain(kinds.iter().map(|&k| transition_name(k))).map(SharedString::from).collect();
            let selected = now.map_or(0, |t| transition_index(&kinds, t.kind) + 1);
            let kind = self.combo(kind_id, label, names, Some(selected), COMBO_WIDTH, window, cx, move |this, i, _, cx| {
                set(this, cx, &|t| i.checked_sub(1).map(|i| Transition { kind: kinds[i], ..t.unwrap_or_default() }));
            });
            section = section.child(row(label, kind));
            let Some(now) = now else { continue };
            if matches!(now.kind, TransitionKind::Slide | TransitionKind::Push | TransitionKind::Wipe) {
                let names = Side::ALL.iter().map(|&s| side_name(s).into()).collect();
                let side = self.combo(side_id, tr(v::TransitionFrom), names, Side::ALL.iter().position(|&s| s == now.from), COMBO_WIDTH, window, cx, move |this, i, _, cx| {
                    set(this, cx, &|t| t.map(|t| Transition { from: Side::ALL[i], ..t }));
                });
                section = section.child(row(tr(v::TransitionFrom), side));
            }
            let seconds = now.length.seconds();
            section = section.child(self.clip_slider(id, slider(length_id, tr(v::Duration), seconds, (0.1, 3.0), 0.05, 0.5, format!("{seconds:.2} s")), cx, move |c, v| {
                if let Some(t) = if entry { &mut c.entry } else { &mut c.exit } {
                    t.length = Time::from_seconds(v);
                }
            }));
        }
        section.into_any_element()
    }

    /// The rail of tools beside the stage: each adds something of the editor's own at the playhead.
    pub(crate) fn tool_rail(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut rail = div().flex_none().w(px(crate::shelf::RAIL_WIDTH)).h_full().mr(px(2.0)).py(px(5.0)).flex().flex_col().items_center().gap(px(2.0)).bg(hsla(c::CHROME));
        for (n, (content, name, icon)) in addable().into_iter().enumerate() {
            // The lines between what is written, drawn and done to the picture.
            if n == 2 || n == 6 {
                rail = rail.child(vsep().w(px(24.0)).h(px(1.0)).mx_0().my(px(4.0)));
            }
            let tool = tool_button(("ve-add", n), icon, name, true, false, cx.listener(move |this, _, _, cx| this.add_at_playhead(&content, cx)));
            rail = rail.child(tool.size(34.0, 30.0).icon_size(18.0));
        }
        rail
    }

    fn add_at_playhead(&mut self, content: &Content, cx: &mut Context<Self>) {
        // At the start again when the playhead is at the end, where nothing would show.
        let (now, end) = (self.player.position(), self.project().duration());
        let time = if now >= end { Time::ZERO } else { now };
        let id = self.edit(cx, |p| p.add_content(content.clone(), time));
        self.selection = vec![id];
        self.player.pause();
        // Where it has come in, to see what was added.
        let shown = self.project().clip(id).map_or(time, |c| c.start + c.entry.map_or(Time::ZERO, |t| t.length));
        self.seek(shown, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_push_is_offered_only_with_a_clip_to_push_out() {
        assert_eq!(transition_kinds(true), TransitionKind::ALL);
        let kinds = transition_kinds(false);
        assert!(!kinds.contains(&TransitionKind::Push) && kinds.len() == TransitionKind::ALL.len() - 1);
        for kind in TransitionKind::ALL {
            let shown = if kind == TransitionKind::Push { TransitionKind::Slide } else { kind };
            assert_eq!(kinds[transition_index(&kinds, kind)], shown);
            assert_eq!(TransitionKind::ALL[transition_index(&transition_kinds(true), kind)], kind);
        }
    }
}
