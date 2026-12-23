//! What the upload, response, update check and sign-in dialogs share: the line height, the card, the compact button
//! and closing.

use crate::tool_style::panel_card;
use gpui::{px, App, FontWeight, ParentElement, Styled, Window};
use sharex_theme::Palette;
use sharex_ui::controls::{text_button_frame, ButtonContent};

/// The height of a one-line `TextBlock`: Avalonia rounds the line height up to whole device pixels, at the scale of the
/// window being drawn.
pub(crate) fn line_box(font_size: f32, line_height: f32) -> gpui::Pixels {
    px(line_box_at(font_size, line_height, sharex_ui::border::scale()))
}

/// [`line_box`] at `scale`.
pub(crate) fn line_box_at(font_size: f32, line_height: f32, scale: f32) -> f32 {
    sharex_ui::layout_round::round_up(font_size * line_height, scale)
}

/// Closes a dialog window after the current event.
pub(crate) fn close(window: &mut Window, cx: &mut App) {
    let handle = window.window_handle();
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    });
}

/// The card around the dialog content (`Border.input-card` and its siblings): margin 18,14, `Background.Panel`,
/// 1px border, radius 6.
pub(crate) fn card(p: &Palette) -> gpui::Div {
    panel_card(p).relative().mx(px(18.0)).my(px(14.0))
}

/// `Button.compact`: at least `min_width` wide, padding 14,5, 40px tall like ShareX's buttons; the primary one is
/// filled with the accent.
pub(crate) fn dialog_button(id: &'static str, label: &'static str, min_width: f32, primary: bool, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    // `Button.primary`: the accent with `Accent.Border`; disabled, the normal control background at 35% with the accent
    // foreground and border kept. The other buttons hold a string.
    let content = if primary { ButtonContent::Primary } else { ButtonContent::Text };
    // Named after its text.
    sharex_ui::a11y::name(text_button_frame(id, content, enabled, p), label)
        .min_w(px(min_width))
        .h(px(40.0))
        .px(px(sharex_ui::layout_round::round(14.0, sharex_ui::border::scale())))
        .flex()
        .items_center()
        .justify_center()
        .font_weight(FontWeight::NORMAL)
        .child(label)
}
