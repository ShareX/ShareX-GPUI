//! Standard buttons and in-window dialogs.

use crate::border::ScaledBorder;
use crate::fonts::TextFont as _;
use crate::controls::{button_frame, text_button_frame, ButtonContent};
use crate::{content_text, hsla, icon, Theme};
use gpui::{
    div, px, AnyElement, App, ElementId, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window,
};
use sharex_theme::Palette;

/// A standard `Button` holding a string: height 40 (`MinHeight` where the content is taller), padding 10,6, 13px text
/// in the colour of each state ([`ButtonContent::Text`]). Name it after the text the caller puts in it
/// ([`crate::a11y::name`]).
pub fn button(id: impl Into<ElementId>, p: &Palette) -> gpui::Stateful<gpui::Div> {
    button_for(id, ButtonContent::Text, true, p)
}

/// A [`button`] with `label`, named after it, as the footers of the editor's dialogs have them (`Padding="20,0"`).
pub fn footer_button(id: impl Into<ElementId>, label: &'static str, p: &Palette) -> gpui::Stateful<gpui::Div> {
    crate::a11y::name(button(id, p), label).px(px(20.0)).child(label)
}

/// A `Button.primary`: the accent fill with `Accent.Border`. Name it after its text, as [`button`].
pub fn primary_button(id: impl Into<ElementId>, p: &Palette) -> gpui::Stateful<gpui::Div> {
    button_for(id, ButtonContent::Primary, true, p)
}

/// [`button`] for any content, disabled when `enabled` is false: a `TextBlock` (alone or beside an icon) keeps its
/// colour when hovered, and a primary button keeps the accent foreground when disabled ([`crate::controls::button_text`]).
pub fn button_for(id: impl Into<ElementId>, content: ButtonContent, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    content_text(text_button_frame(id, content, enabled, p))
        .min_h(px(40.0))
        .px(px(10.0))
        .py(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(13.0))
        .font_weight(gpui::FontWeight::NORMAL)
}

/// `SizeToContent="Height"`: put this inside the element whose natural height the window's content should have
/// (an element that is not stretched to the window). The window is resized to it after layout whenever it differs,
/// for example when a validation message appears. The first time, a window that opened centred
/// ([`crate::window_place::centered`]) at a guess of its height is centred again at its real height, as `CenterScreen`
/// places it once it is measured; later changes keep its top left corner, as Avalonia does.
pub fn size_to_content() -> impl IntoElement {
    gpui::canvas(
        |bounds, window, _| {
            if crate::size_to_content::is_compositor_sized(window) {
                return;
            }
            let viewport = window.viewport_size();
            // Up to whole device pixels: in logical pixels a 297 pixel height at 125% (237.6) went up to 238, 297.5 (#1087).
            let height = px(crate::layout_round::round_up(f32::from(bounds.size.height), window.scale_factor()));
            let tolerance = px(0.5 / window.scale_factor());
            let previous = FITTED.with(|f| f.borrow_mut().insert(window.window_handle().window_id(), height));
            let first = previous.is_none();
            let unchanged = previous.is_some_and(|prev| (prev - height).abs() <= tolerance);
            if !unchanged && (viewport.height - height).abs() > tolerance {
                window.on_next_frame(move |window, cx| {
                    if crate::size_to_content::is_compositor_sized(window) {
                        return;
                    }
                    if first && recentre(window, f32::from(height - viewport.height), cx) {
                        return;
                    }
                    crate::native::resize_window(window, gpui::size(viewport.width, height))
                });
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

thread_local! {
    /// The last content height [`size_to_content`] laid out for each window.
    static FITTED: std::cell::RefCell<std::collections::HashMap<gpui::WindowId, gpui::Pixels>> = Default::default();
}

/// Grows the window by `grow` pixels (shrinks it when negative) and centres it in its display's work area again
/// (`PixelRect.CenterRect`), in desktop pixels. Windows and X11 (as Avalonia's X11 backend centres it,
/// [`crate::native::place_unframed`]): elsewhere there are no window rectangles, and this returns false.
fn recentre(window: &mut Window, grow: f32, cx: &mut App) -> bool {
    let Some((_, _, w, h)) = crate::native::window_rect(window) else {
        let scale = window.scale_factor();
        let viewport = window.viewport_size();
        let device = |v: f32| (v * scale).round() as i32;
        let size = (device(f32::from(viewport.width)), device(f32::from(viewport.height) + grow));
        return crate::native::place_unframed(window, crate::window_place::Startup::CenterScreen, size);
    };
    let Some(work) = window.display(cx).map(|d| d.visible_bounds()) else { return false };
    let scale = window.scale_factor();
    // The work area in desktop pixels: GPUI gives it in the display's logical pixels.
    let device = |v: gpui::Pixels| (f32::from(v) * scale).round() as i32;
    let area = (device(work.origin.x), device(work.origin.y), device(work.size.width), device(work.size.height));
    let height = h + (grow * scale).round() as i32;
    let (x, y) = crate::window_place::center_rect(area, (w, height));
    crate::native::set_window_rect(window, (x, y, w, height), cx);
    true
}

/// The modal scrim (`Border.modal-scrim`, `Overlay.Modal`) with `content` centered on it. Clicking the scrim
/// runs `on_dismiss`.
pub fn modal(content: impl IntoElement, p: &Palette, on_dismiss: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
    crate::focus::modal_scope(div().id("modal-scrim"))
        .absolute()
        .inset_0()
        .occlude()
        .bg(hsla(p.overlay_modal))
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(gpui::MouseButton::Left, move |_, w, cx| on_dismiss(w, cx))
        .child(div().id("modal-content").occlude().on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(content))
}

/// The frame of the editor's dialogs (`InsertImageDialogView`, `NewImageDialogView`, ...): `Background.Popup`,
/// 1px border, radius 4; a `Background.Toolbar` title bar (padding 14,8, 15px title, 32px close button) above the
/// body on `Background.Panel`. No shadow: `InsertImageDialogView` declares `BoxShadow="0 8 24 0 #50000000"`, but none
/// shows around it in the editor's modal host (measured on Windows, #1751), as for the start screen.
pub fn dialog_frame(
    title: impl Into<SharedString>,
    width: f32,
    body: impl IntoElement,
    cx: &App,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let theme = Theme::get(cx);
    let p = theme.palette.clone();
    div()
        .w(px(width))
        .bg(hsla(p.background_panel))
        .scaled_border(1.0)
        .border_color(hsla(p.border))
        .rounded(px(4.0))
        .overflow_hidden()
        .text_font(theme.font_family)
        .line_height(gpui::relative(theme.line_height))
        .flex()
        .flex_col()
        .child(
            div()
                .bg(hsla(p.background_toolbar))
                .scaled_border_b(1.0)
                .border_color(hsla(p.border))
                .px(px(14.0))
                .py(px(8.0))
                .flex()
                .items_center()
                .child(div().flex_1().text_size(px(15.0)).text_color(hsla(p.text)).child(title.into()))
                .child(
                    crate::a11y::name(crate::controls::button_frame("dialog-close", &p, false, false), sharex_l10n::tr(sharex_l10n::main::ActionsToolbarWindow_Close))
                        .size(px(32.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(sharex_icons::app::CLOSE, 16.0, p.text))
                        .on_click(move |_, w, cx| on_close(w, cx)),
                ),
        )
        .child(body)
        .into_any_element()
}

/// A two-line option button of the dialogs: an 18px icon, a title and an 11px secondary description
/// (`InsertImageDialogView`'s buttons: padding 14,10, MinHeight 58, spacing 12).
pub fn option_button(
    id: impl Into<ElementId>,
    icon_key: &'static str,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    p: &Palette,
) -> gpui::Stateful<gpui::Div> {
    let (title, description): (SharedString, SharedString) = (title.into(), description.into());
    crate::a11y::name(button_frame(id, p, false, false), title.clone())
        .aria_description(description.clone())
        .w_full()
        .min_h(px(58.0))
        .px(px(14.0))
        .py(px(10.0))
        .flex()
        .items_center()
        .gap(px(12.0))
        .text_size(px(13.0))
        .child(icon(icon_key, 18.0, p.text))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(div().text_color(hsla(p.text)).child(title))
                .child(div().text_size(px(11.0)).text_color(hsla(p.text_secondary)).child(description)),
        )
}
