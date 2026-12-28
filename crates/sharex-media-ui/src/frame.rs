//! What is around every window: the options they open with, the title bar, the status bar and the frame of a dialog.

use crate::TitleIcon;
use gpui::{
    div, img, prelude::FluentBuilder, px, AnyElement, App, Context, Div, FontWeight, ImageSource, InteractiveElement, IntoElement, ParentElement, Pixels, Render, SharedString, Size,
    Stateful, StatefulInteractiveElement, Styled, TitlebarOptions, Window, WindowBounds, WindowControlArea, WindowOptions,
};
use sharex_l10n::{photo_editor as ph, tr};
use sharex_photo_editor_ui::{chrome as pe, controls};
use sharex_theme::photo_editor::{colors as c, metrics as m};
use sharex_theme::Palette;
use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use sharex_ui::window_place::{self, TargetScreen};
use sharex_ui::{hsla, own_frame, Theme};

/// The options of a window that draws its own title bar, in the middle of `screen`.
pub fn window_options(screen: Option<TargetScreen>, title: &'static str, wanted: Size<Pixels>, least: Size<Pixels>, cx: &mut App) -> WindowOptions {
    // On Linux the window draws its frame around that.
    let wanted = own_frame::outer_size(wanted);
    let bounds = match screen {
        Some(screen) => window_place::centered_with_own_title_bar_on_screen(screen, wanted, cx),
        None => window_place::centered_with_own_title_bar(None, wanted, cx),
    };
    let mut options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(SharedString::from(title)), appears_transparent: true, traffic_light_position: None }),
        window_min_size: Some(least),
        is_resizable: true,
        display_id: screen.and_then(|s| s.display),
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    own_frame::apply(&mut options);
    options
}

/// The look of everything in a window, from its root.
pub fn root(root: Stateful<Div>, theme: &Theme) -> Stateful<Div> {
    root.relative()
        .size_full()
        .flex()
        .flex_col()
        .text_font(theme.font_family)
        .text_size(px(m::FONT_SIZE))
        .line_height(gpui::relative(theme.line_height))
        .font_weight(FontWeight::NORMAL)
        .text_color(hsla(c::TEXT))
        .bg(hsla(c::GUTTER))
}

/// The icon and `leading` on the left, `name` in the middle, and `action` before the caption buttons. Everything else
/// moves the window.
pub fn title_bar<V: Render>(
    icon: Option<&TitleIcon>,
    leading: AnyElement,
    name: String,
    action: AnyElement,
    close: fn(&mut V, &mut Window, &mut Context<V>),
    window: &mut Window,
    cx: &mut Context<V>,
) -> impl IntoElement + use<V> {
    bar(icon, leading, name, action, true, close, window, cx)
}

/// The [`title_bar`] of a small window that keeps its size: it can't be maximized, and `name` is beside the icon, as
/// `action` leaves no room for it in the middle.
pub fn fixed_title_bar<V: Render>(
    icon: Option<&TitleIcon>,
    name: String,
    action: AnyElement,
    close: fn(&mut V, &mut Window, &mut Context<V>),
    window: &mut Window,
    cx: &mut Context<V>,
) -> impl IntoElement + use<V> {
    let name = own_frame::move_area(div().flex_none().h_full().pl(px(4.0)).flex().items_center().whitespace_nowrap().text_color(hsla(c::TEXT_DIM)).child(name));
    bar(icon, name.into_any_element(), String::new(), action, false, close, window, cx)
}

#[allow(clippy::too_many_arguments)]
fn bar<V: Render>(
    icon: Option<&TitleIcon>,
    leading: AnyElement,
    name: String,
    action: AnyElement,
    resizable: bool,
    close: fn(&mut V, &mut Window, &mut Context<V>),
    window: &mut Window,
    cx: &mut Context<V>,
) -> impl IntoElement + use<V> {
    let area: fn(Div) -> Div = if resizable { own_frame::drag_area } else { own_frame::move_area };
    let drag = || area(div().h_full());
    let maximized = window.is_maximized();
    let icon = icon.and_then(|f| f((m::TITLE_ICON_SIZE * window.scale_factor()).round() as u32));
    let left = div()
        .flex_1()
        .flex_basis(px(0.0))
        .h_full()
        .flex()
        .items_center()
        .child(drag().w(px(pe::SYSTEM_BUTTONS_INSET)).flex_none())
        .child(drag().flex_none().flex().items_center().pl(px(m::TITLE_ICON_MARGIN_LEFT)).pr(px(m::TITLE_ICON_MARGIN_RIGHT)).child(match icon {
            Some(icon) => img(ImageSource::Render(icon)).size(px(m::TITLE_ICON_SIZE)).into_any_element(),
            None => div().size(px(m::TITLE_ICON_SIZE)).into_any_element(),
        }))
        .child(leading)
        .child(drag().flex_1());
    let title = area(
        div()
            .flex_shrink(1.0)
            .min_w_0()
            .h_full()
            .px(px(m::TITLE_TEXT_MARGIN))
            .flex()
            .items_center()
            .child(div().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().text_color(hsla(c::TEXT_DIM)).child(name)),
    );
    let right = div().flex_1().flex_basis(px(0.0)).h_full().flex().items_center().child(drag().flex_1()).child(action).when(pe::DRAWS_CAPTION_BUTTONS, |d| {
        let (tip, glyph) = if maximized { (ph::TitleBar_Restore, pe::RESTORE_GLYPH) } else { (ph::TitleBar_Maximize, pe::MAXIMIZE_GLYPH) };
        d.child(pe::caption_button("ve-minimize", tr(ph::TitleBar_Minimize), pe::MINIMIZE_GLYPH, WindowControlArea::Min, false).on_click(|_, window, _| window.minimize_window()))
            .when(resizable, |d| d.child(pe::caption_button("ve-maximize", tr(tip), glyph, WindowControlArea::Max, false).on_click(|_, window, _| window.zoom_window())))
            .child(pe::caption_button("ve-close", tr(ph::EditorCommands_Close), pe::CLOSE_GLYPH, WindowControlArea::Close, true).on_click(cx.listener(move |this, _, window, cx| close(this, window, cx))))
    });
    div().id("ve-title-bar").flex_none().h(px(m::TITLE_BAR_HEIGHT)).w_full().flex().items_center().bg(hsla(c::CHROME)).child(left).child(title).child(right)
}

/// A button of the title bar, outlined like the other buttons.
pub fn title_button(id: &'static str, name: &'static str, icon: &'static str, p: &Palette) -> Stateful<Div> {
    let button = controls::button_frame(id, name, None).gap(px(6.0)).child(sharex_ui::icon(icon, 14.0, c::TEXT)).child(name);
    sharex_ui::focus::tab_stop(button, true, p)
}

/// The button of the title bar for what the window is for: tinted in the accent, so it is found at once, also while there
/// is nothing to do yet.
pub fn main_button(id: &'static str, name: &'static str, icon: &'static str, enabled: bool, p: &Palette) -> Stateful<Div> {
    let accent = p.accent_icon;
    let button = sharex_ui::a11y::button(div().id(id), name)
        .flex_none()
        .h(px(24.0))
        .px(px(14.0))
        .gap(px(7.0))
        .flex()
        .items_center()
        .whitespace_nowrap()
        .rounded(px(4.0))
        .scaled_border(1.0)
        .border_color(hsla(accent))
        .bg(hsla(accent.with_alpha(0x48)))
        .text_color(hsla(c::WHITE))
        .font_weight(FontWeight::SEMIBOLD)
        .child(sharex_ui::icon(icon, 14.0, c::WHITE))
        .child(name)
        .map(|d| if enabled { d.hover(|s| s.bg(hsla(accent.with_alpha(0x78)))).active(|s| s.bg(hsla(accent.with_alpha(0x98)))) } else { d.opacity(0.4) });
    sharex_ui::focus::tab_stop(button, enabled, p)
}

/// Facts, the first of them brighter, then what the mouse and the keys do.
pub fn status_bar(facts: Vec<String>, hint: &str) -> impl IntoElement + use<> {
    let facts = facts.into_iter().enumerate().map(|(n, fact)| div().flex_none().whitespace_nowrap().when(n == 0, |d| d.text_color(hsla(c::TEXT))).child(fact).into_any_element());
    div()
        .flex_none()
        .mt(px(m::STATUS_MARGIN_TOP))
        .h(px(m::STATUS_HEIGHT))
        .px(px(8.0))
        .bg(hsla(c::CHROME))
        .flex()
        .items_center()
        .gap(px(20.0))
        .text_size(px(m::SMALL_FONT_SIZE))
        .text_color(hsla(c::TEXT_DIM))
        .children(facts.collect::<Vec<AnyElement>>())
        .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(sharex_ui::keys::shortcut_text(hint).into_owned()))
}

/// The frame of a dialog over a window.
pub fn dialog(title: &'static str, width: f32, body: impl IntoElement, close: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
    div()
        .w(px(width))
        .bg(hsla(c::CHROME))
        .scaled_border(1.0)
        .border_color(hsla(c::DIVIDER))
        .rounded(px(5.0))
        .overflow_hidden()
        .shadow_lg()
        .flex()
        .flex_col()
        .child(
            div()
                .h(px(32.0))
                .pl(px(14.0))
                .bg(hsla(crate::controls::STRIP))
                .flex()
                .items_center()
                .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).text_color(hsla(c::HEADER_TEXT)).child(title))
                .child(pe::caption_button("ve-dialog-close", tr(ph::EditorCommands_Close), pe::CLOSE_GLYPH, WindowControlArea::Drag, true).on_click(move |_, window, cx| close(window, cx))),
        )
        .child(body)
}
