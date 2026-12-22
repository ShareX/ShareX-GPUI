//! The media shelf: the project's files, to put on the timeline.

use crate::controls::{heading, tool_button};
use crate::window::VideoEditorWindow;
use gpui::{
    div, img, prelude::FluentBuilder, px, AnyElement, AppContext, Context, InteractiveElement, IntoElement, MouseButton, ObjectFit, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, Window,
};
use sharex_icons::app as i;
use sharex_l10n::{main as mn, tr, video_editor as v};
use sharex_theme::Palette;
use sharex_ui::border::ScaledBorder;
use sharex_ui::tooltip::TooltipExt as _;
use sharex_ui::{hsla, icon, Theme};
use sharex_video_editor::model::{Id, Media, MediaKind};
use sharex_video_editor::time::{format_time, Time};

const WIDTH: f32 = 236.0;

/// A media file being dragged to the timeline.
#[derive(Clone)]
pub struct DraggedMedia {
    pub media: Id,
    name: SharedString,
}

impl Render for DraggedMedia {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Theme::get(cx).palette.clone();
        div().px(px(10.0)).py(px(6.0)).rounded(px(5.0)).bg(hsla(p.background_popup)).scaled_border(1.0).border_color(hsla(p.accent_border)).text_size(px(12.0)).text_color(hsla(p.text)).child(self.name.clone())
    }
}

pub fn kind_icon(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Video => i::FILM,
        MediaKind::Audio => i::AUDIO,
        MediaKind::Image => i::IMAGE,
    }
}

/// A tile of the shelf that adds something.
pub fn tile(n: usize, name: &'static str, key: &'static str, p: &Palette) -> gpui::Stateful<gpui::Div> {
    let tile = sharex_ui::a11y::name(div().id(("ve-add", n)), name)
        .w(px(50.0))
        .h(px(50.0))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .rounded(px(5.0))
        .bg(hsla(p.control_background))
        .hover(|s| s.bg(hsla(p.control_background_hover)))
        .cursor_pointer()
        .tip(name)
        .child(icon(key, 17.0, p.accent_icon))
        .child(div().w_full().px(px(2.0)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_center().text_size(px(10.0)).child(name));
    sharex_ui::focus::tab_stop(tile, true, p)
}

impl VideoEditorWindow {
    pub(crate) fn render_shelf(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let media = &self.project().media;
        let broken = self.player.broken();
        let mut rows = Vec::new();
        for m in media {
            rows.push(self.media_row(m, broken.contains_key(&m.path), p, cx));
        }
        let list: AnyElement = if media.is_empty() {
            div()
                .id("ve-shelf-empty")
                .flex_1()
                .m(px(10.0))
                .rounded(px(6.0))
                .border_1()
                .border_dashed()
                .border_color(hsla(p.separator))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .px(px(16.0))
                .text_center()
                .cursor_pointer()
                .hover(|s| s.bg(hsla(p.control_background)))
                .child(icon(i::IMAGE_ADD, 28.0, p.text_secondary))
                .child(tr(v::ShelfEmpty))
                .on_click(cx.listener(|this, _, w, cx| this.browse_media(w, cx)))
                .into_any_element()
        } else {
            div()
                .id("ve-shelf-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(8.0))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .children(rows)
                .into_any_element()
        };
        div()
            .flex_none()
            .w(px(WIDTH))
            .flex()
            .flex_col()
            .bg(hsla(p.background_panel))
            .scaled_border_r(1.0)
            .border_color(hsla(p.border))
            .child(
                div()
                    .flex_none()
                    .h(px(40.0))
                    .pl(px(14.0))
                    .pr(px(6.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(heading(tr(v::Media), p))
                    .child(tool_button("ve-import", i::PLUS, tr(v::ImportMedia), !self.is_importing(), false, cx.listener(|this, _, w, cx| this.browse_media(w, cx)))),
            )
            .child(list)
            .child(div().flex_none().mx(px(10.0)).mb(px(6.0)).h(px(1.0)).bg(hsla(p.separator)))
            .child(self.add_tiles(p, cx))
    }

    fn media_row(&self, m: &Media, broken: bool, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = m.id;
        let name = SharedString::from(m.name());
        let picture = self.strips.get(&m.path).and_then(|s| s.at(Time::ZERO)).map(|(image, _)| image.clone());
        let details = match m.kind {
            MediaKind::Image => format!("{} × {}", m.width, m.height),
            _ => format_time(m.duration),
        };
        let tip = if broken { format!("{}\n{}", m.path.display(), tr(v::MissingFile)) } else { m.path.display().to_string() };
        let drag = DraggedMedia { media: id, name: name.clone() };
        div()
            .id(("ve-media", id.0 as usize))
            .group("ve-media")
            .flex_none()
            .h(px(46.0))
            .p(px(4.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .rounded(px(5.0))
            .hover(|s| s.bg(hsla(p.control_background_hover)))
            .tip(tip)
            .child(
                div()
                    .flex_none()
                    .w(px(64.0))
                    .h(px(38.0))
                    .rounded(px(4.0))
                    .overflow_hidden()
                    .bg(hsla(p.background_main))
                    .flex()
                    .items_center()
                    .justify_center()
                    .map(|d| match picture {
                        Some(image) if !broken => d.child(img(image).size_full().object_fit(ObjectFit::Cover)),
                        _ => d.child(icon(if broken { i::WARNING } else { kind_icon(m.kind) }, 18.0, if broken { p.status_error } else { p.text_secondary })),
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(hsla(p.text)).child(name))
                    .child(div().text_size(px(11.0)).child(details)),
            )
            .child(
                div().invisible().group_hover("ve-media", |s| s.visible()).child(tool_button("ve-media-add", i::PLUS, tr(v::AddToTimeline), true, false, cx.listener(move |this, _, _, cx| {
                    this.place_media(id, cx);
                    cx.stop_propagation();
                }))),
            )
            .on_drag(drag, |d: &DraggedMedia, _, _, cx| cx.new(|_| d.clone()))
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                if e.click_count() == 2 {
                    this.place_media(id, cx);
                }
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                let entries = vec![
                    this.entry(tr(v::AddToTimeline), i::PLUS, "", window, cx, move |this, _, cx| this.place_media(id, cx)),
                    this.entry(tr(v::ShowFile), i::FOLDER_OPEN, "", window, cx, move |this, _, _| {
                        if let Some(m) = this.project().media_item(id) {
                            sharex_core::shell::show_in_explorer(&m.path);
                        }
                    }),
                    this.entry(tr(mn::AccessibleName_Remove), i::TRASH, "", window, cx, move |this, _, cx| this.edit(cx, |p| p.remove_media(id))),
                ];
                this.open_menu(e.position, entries, cx);
            }))
    }

    fn place_media(&mut self, media: Id, cx: &mut Context<Self>) {
        let placed = self.edit(cx, |p| {
            if let Some(m) = p.media_item(media).cloned() {
                p.adopt_canvas(&m);
            }
            crate::window::place_media(p, media, None)
        });
        self.selection = placed.into_iter().collect();
    }
}
