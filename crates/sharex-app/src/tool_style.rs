//! The styles the tool windows share: their panels, section headings and path lines.

use gpui::{div, px, App, ClickEvent, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window};
use sharex_theme::{Palette, Rgba8};
use sharex_ui::border::ScaledBorder;
use sharex_ui::controls::{button_icon, button_text, ButtonContent};
use sharex_ui::dialog::button_for;
use sharex_ui::dismiss::{popup, Align, Hanging};
use sharex_ui::fonts::TextFont as _;
use sharex_ui::{hsla, Theme};

/// `Border.tool-panel` without its padding: the panel background, a 1px border and radius 4.
pub(crate) fn panel(p: &Palette) -> gpui::Div {
    div().bg(hsla(p.background_panel)).scaled_border(1.0).border_color(hsla(p.border)).rounded(px(4.0))
}

/// `Border.tool-panel`: a [`panel`] with padding 12.
pub(crate) fn tool_panel(p: &Palette) -> gpui::Div {
    panel(p).p(px(12.0))
}

/// `TextBlock.section-heading`: 15px in the text color.
pub(crate) fn section_heading(text: impl IntoElement, p: &Palette) -> gpui::Div {
    div().text_size(px(15.0)).text_color(hsla(p.text)).child(text)
}

/// `TextBlock.path-text`: normal weight, the secondary text color, trimmed with an ellipsis.
pub(crate) fn path_text(text: impl IntoElement, p: &Palette) -> gpui::Div {
    div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(text)
}

/// `Border.panel-card`: the panel background, a 1px border and radius 6.
pub(crate) fn panel_card(p: &Palette) -> gpui::Div {
    div().bg(hsla(p.background_panel)).scaled_border(1.0).border_color(hsla(p.border)).rounded(px(6.0))
}

/// A [`panel_card`] with padding 12 that stacks its rows.
pub(crate) fn card(p: &Palette) -> gpui::Div {
    panel_card(p).p(px(12.0)).flex().flex_col()
}

/// A [`card`]'s title: 14px semibold.
pub(crate) fn card_title(text: impl Into<SharedString>, p: &Palette) -> gpui::Div {
    div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).text_color(hsla(p.text)).child(text.into())
}

/// A dialog header's icon: `key` at 20px in the accent icon color, centred in a 40px tile of the panel background with
/// radius 6.
pub(crate) fn header_icon_tile(key: &'static str, p: &Palette) -> gpui::Div {
    div()
        .size(px(40.0))
        .flex_none()
        .rounded(px(6.0))
        .bg(hsla(p.background_panel))
        .flex()
        .items_center()
        .justify_center()
        .child(sharex_ui::icon(key, 20.0, p.accent_icon))
}

/// A button whose content is a string (`Button Content="..."`), which keeps its width.
pub(crate) fn text_button(id: &'static str, label: &'static str, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    sharex_ui::a11y::name(button_for(id, ButtonContent::Text, enabled, p), label).flex_none().child(label)
}

/// The button that starts or stops a tool's work: its icon and a `TextBlock` in Normal weight, 8 apart.
pub(crate) fn action_button(id: &'static str, key: &'static str, label: &'static str, enabled: bool, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    let p = &theme.palette;
    sharex_ui::a11y::name(button_for(id, ButtonContent::TextBlock, enabled, p), label)
        .flex_none()
        .gap(px(8.0))
        .text_color(hsla(button_text(ButtonContent::TextBlock, enabled, p).rest))
        .child(button_icon(key, 13.0, false, enabled, p))
        .child(div().text_font(theme.font_family).font_weight(FontWeight::NORMAL).child(label))
}

/// The box of the flyout that the button `key` opens.
pub(crate) fn flyout_box(key: &str, content: impl IntoElement, p: &Palette) -> gpui::Stateful<gpui::Div> {
    div()
        .id(SharedString::from(format!("{key}-popup")))
        .occlude()
        .bg(hsla(p.control_background))
        .scaled_border(1.0)
        .border_color(hsla(p.border))
        .rounded(px(4.0))
        .p(px(8.0))
        .child(content)
}

/// The flyout of the button `key`, `button_height` high, under it. Goes into a `relative` box around the button.
pub(crate) fn flyout(key: &str, button_height: f32, content: impl IntoElement, p: &Palette) -> gpui::Div {
    Hanging::below(button_height, Align::Left).place(flyout_box(key, content, p), |placed| popup(placed).with_priority(3))
}

/// Avalonia's `ColorPicker` button: 64x32 in Fluent's `SystemControlBackgroundBaseLowBrush`, the color in a 2px inset on
/// the left and a chevron on the right (measured on the reference), with its `picker` in a [`flyout`] while it is open.
pub(crate) fn color_picker_button(
    key: &'static str,
    name: &'static str,
    color: Rgba8,
    picker: Option<impl IntoElement>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    p: &Palette,
) -> gpui::Div {
    let base_low = p.list_medium();
    // A `Button` named after the row's label (D034).
    let button = sharex_ui::a11y::button(div().id(key), name)
        .w(px(64.0))
        .h(px(32.0))
        .p(px(2.0))
        .rounded(px(4.0))
        .bg(hsla(base_low))
        .flex()
        .items_center()
        .cursor_pointer()
        .child(div().w(px(29.0)).h_full().rounded_l(px(2.0)).bg(hsla(color)))
        .child(div().flex_1().flex().justify_center().child(sharex_ui::icon(sharex_icons::app::CHEVRON_DOWN, 12.0, p.text)))
        .on_click(on_click);
    div().relative().child(sharex_ui::focus::tab_stop(button, true, p)).children(picker.map(|picker| flyout(key, 32.0, picker, p)))
}
