//! The media shelf: the project's files, to put on the timeline.

use crate::controls::{palette, panel_strip, tool_button};
use crate::host::PlaysVideo as _;
use crate::window::VideoEditorWindow;
use gpui::{
    div, img, prelude::FluentBuilder, px, AnyElement, AppContext, Context, InteractiveElement, IntoElement, MouseButton, ObjectFit, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, Window,
};
use sharex_icons::app as i;
use sharex_l10n::{main as mn, tr, video_editor as v};
use sharex_photo_editor_ui::chrome::tooltip_style;
use sharex_media_ui::lists::HasLists as _;
use sharex_theme::photo_editor::colors as c;
use sharex_theme::Palette;
use sharex_ui::border::ScaledBorder;
use sharex_ui::tooltip::TooltipExt as _;
use sharex_ui::{hsla, icon};
use sharex_video_editor::model::{Id, Media, MediaKind};
use sharex_video_editor::time::{format_time, Time};

/// The width of the rail with the tools.
pub const RAIL_WIDTH: f32 = 42.0;

/// A media file being dragged to the timeline.
#[derive(Clone)]
pub struct DraggedMedia {
    pub media: Id,
    name: SharedString,
}

impl Render for DraggedMedia {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let p = palette(cx);
        div().px(px(8.0)).py(px(4.0)).rounded(px(3.0)).bg(hsla(p.background_popup)).scaled_border(1.0).border_color(hsla(p.accent_border)).text_size(px(12.0)).text_color(hsla(p.text)).child(self.name.clone())
    }
}

pub fn kind_icon(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Video => i::FILM,
        MediaKind::Audio => i::AUDIO,
        MediaKind::Image => i::IMAGE,
    }
}

impl VideoEditorWindow {
    pub(crate) fn render_shelf(&self, width: f32, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let media = &self.project().media;
        let broken = self.viewer.player.broken();
        let mut rows = Vec::new();
        for m in media {
            rows.push(self.media_row(m, broken.contains_key(&m.path), p, cx));
        }
        let list: AnyElement = if media.is_empty() {
            sharex_ui::a11y::button(div().id("ve-shelf-empty"), tr(v::ImportMedia))
                .flex_1()
                .m(px(8.0))
                .rounded(px(3.0))
                .scaled_border(1.0)
                .border_dashed()
                .border_color(hsla(c::BUTTON_BORDER))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .px(px(16.0))
                .text_center()
                .cursor_pointer()
                .text_color(hsla(c::TEXT_DIM))
                .hover(|s| s.bg(hsla(c::HOVER)))
                .child(icon(i::IMAGE_ADD, 24.0, c::TEXT_DIM))
                .child(tr(v::ShelfEmpty))
                .on_click(cx.listener(|this, _, w, cx| this.browse_media(w, cx)))
                .into_any_element()
        } else {
            crate::controls::scrolled("ve-shelf-viewer", div().id("ve-shelf-list").flex().flex_col().children(rows), &self.shelf_scroll, cx).into_any_element()
        };
        let import = tool_button("ve-import", i::PLUS, tr(v::ImportMedia), !self.is_importing(), false, cx.listener(|this, _, w, cx| this.browse_media(w, cx))).size(26.0, 22.0).icon_size(14.0);
        div()
            .flex_none()
            .w(px(width))
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(hsla(c::CHROME))
            .child(panel_strip(tr(v::Media), Some(div().pr(px(2.0)).child(import).into_any_element())))
            .child(list)
    }

    fn media_row(&self, m: &Media, broken: bool, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = m.id;
        let name = SharedString::from(m.name());
        let picture = self.previews.strips.get(&m.path).and_then(|s| s.at(Time::ZERO)).map(|(image, _)| image.clone());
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
            .h(px(44.0))
            .px(px(8.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .scaled_border_b(1.0)
            .border_color(hsla(crate::controls::STRIP))
            .hover(|s| s.bg(hsla(c::HOVER)))
            .tip_styled(tip, tooltip_style())
            .child(
                div()
                    .flex_none()
                    .w(px(60.0))
                    .h(px(34.0))
                    .overflow_hidden()
                    .scaled_border(1.0)
                    .border_color(hsla(c::GUTTER))
                    .bg(hsla(c::DEEP))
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
                    .child(div().text_size(px(11.0)).text_color(hsla(c::TEXT_DIM)).child(details)),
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
