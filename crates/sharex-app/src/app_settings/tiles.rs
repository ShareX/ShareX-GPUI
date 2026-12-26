//! The tiles and swatches of the Theme page, as on the start screen (the C# page has check boxes, combo boxes and a color
//! button): the theme and the accent color in the Application theme card, and the Icons card with the icon packs.
//! Picking one applies it at once.

use crate::start_screen::{
    accent_color, accent_swatches, choice_a11y, choices_name, icon_pack, icon_pack_label, icon_pack_tiles, preset, selected_accent, set_accent_color, set_icon_pack,
    set_theme_choice, theme_choice, theme_tiles, Choices, ThemeChoice,
};
use crate::state::AppState;
use gpui::{div, prelude::FluentBuilder, px, AnyElement, App, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window};
use sharex_core::settings::ThemeOptions;
use sharex_icons::IconPack;
use sharex_l10n::{main as m, tr};
use sharex_ui::focus::{self, ListKind};
use sharex_ui::settings::{Card, Row};
use sharex_ui::Theme;
use std::rc::Rc;

/// The theme tiles: the system's theme, Light or Dark, in place of the C# page's check box and combo box.
pub fn theme_row() -> Row {
    let texts = [m::ApplicationSettingsWindow_ThemeLabel, m::ApplicationSettingsWindow_FollowSystemTheme].map(tr).into_iter().chain(ThemeChoice::ALL.map(ThemeChoice::label));
    Row::Custom(Rc::new(|window, cx| {
        let theme = Theme::get(cx);
        let (p, lh) = (theme.palette.clone(), theme.line_height);
        let choice = theme_choice(&AppState::get(cx).config.theme_options);
        let selected = ThemeChoice::ALL.iter().position(|c| *c == choice);
        let tiles = theme_tiles(choice, p.control_background, &p, lh, window);
        list(Choices::Theme, "theme-choice", "theme-choice-focus", tiles, selected, true, |o, index| set_theme_choice(o, ThemeChoice::ALL[index]), window, cx)
    }))
    .search_text(texts)
}

/// The title over the accent color, as on the start screen, in the style of the card's own title.
pub fn accent_title() -> Row {
    Row::Custom(Rc::new(|window, cx| {
        let theme = Theme::get(cx);
        let size = theme.density.settings_section_title_font_size;
        let round = |v: f32| sharex_ui::layout_round::round(v, window.scale_factor());
        sharex_ui::form::section_title(choices_name(Choices::Accent), &theme.palette)
            .mt(px(round(10.0)))
            .text_size(px(size))
            .line_height(px(sharex_ui::layout_round::round_up(size * theme.line_height, window.scale_factor())))
            .into_any_element()
    }))
}

/// The accent color on one line: the preset swatches, the button of the color picker, and whether to follow the
/// system's color, which turns the other two off.
pub fn accent_row() -> Row {
    let can_edit = |cx: &App| !AppState::get(cx).config.theme_options.use_system_accent_color;
    let swatches = Row::Custom(Rc::new(move |window, cx| {
        let selected = selected_accent(&AppState::get(cx).config.theme_options);
        let enabled = can_edit(cx);
        let swatches = accent_swatches(selected, enabled, &Theme::get(cx).palette);
        list(Choices::Accent, "accent-color", "accent-color-focus", swatches, selected, enabled, |o, index| set_accent_color(o, preset(index)), window, cx)
    }));
    let picker = Row::color(
        tr(m::ApplicationSettingsWindow_AccentColorLabel),
        |cx| accent_color(&AppState::get(cx).config.theme_options),
        |color, cx| {
            if set_accent_color(&mut AppState::get_mut(cx).config.theme_options, color) {
                crate::apply_theme(cx);
            }
        },
    )
    .without_label()
    .enabled_when(can_edit);
    // Its text wraps beside the picker in the languages where it is too long for the line, as on the start screen.
    let label = tr(m::ApplicationSettingsWindow_FollowSystemAccentColor);
    let follow = Row::Custom(Rc::new(move |_, cx| {
        let p = Theme::get(cx).palette.clone();
        let text = div().min_w_0().child(sharex_ui::line_text::wrapping(label));
        let check = sharex_ui::form::check_box_with("follow-accent-color", text, !can_edit(cx), true, &p, |v, window, cx| {
            AppState::get_mut(cx).config.theme_options.use_system_accent_color = v;
            crate::apply_theme(cx);
            window.refresh();
        });
        sharex_ui::a11y::name(check, label).min_w_0().into_any_element()
    }))
    .search_text([label]);
    Row::inline(vec![swatches, picker, follow])
}

/// The Icons card.
pub fn icon_pack_card() -> Card {
    let texts = [tr(m::ApplicationSettingsWindow_IconPackLabel)].into_iter().chain(IconPack::ALL.map(icon_pack_label));
    let row = Row::Custom(Rc::new(|window, cx| {
        let theme = Theme::get(cx);
        let (p, lh) = (theme.palette.clone(), theme.line_height);
        let pack = icon_pack(&AppState::get(cx).config.theme_options);
        let selected = IconPack::ALL.iter().position(|p| *p == pack);
        let tiles = icon_pack_tiles(pack, p.control_background, &p, lh);
        list(Choices::IconPack, "icon-pack", "icon-pack-focus", tiles, selected, true, |o, index| set_icon_pack(o, IconPack::ALL[index]), window, cx)
    }));
    Card::new(tr(m::ApplicationSettingsWindow_Icons), vec![row.search_text(texts)]).spacing(6.0)
}

/// Stores the choice with `set`, which returns whether it changed, and applies it to every window.
fn select(set: fn(&mut ThemeOptions, usize) -> bool, index: usize, cx: &mut App) {
    if set(&mut AppState::get_mut(cx).config.theme_options, index) {
        crate::apply_theme(cx);
    }
}

/// A list of tiles or swatches: one tab stop, with the arrow keys moving the selection. The tiles share the row's width
/// and are in the control color, as the card has the panel color they have on the start screen. While it isn't
/// `enabled` it is dimmed and takes no input.
#[allow(clippy::too_many_arguments)]
fn list(
    choices: Choices,
    id: &'static str,
    focus_id: &'static str,
    items: Vec<AnyElement>,
    selected: Option<usize>,
    enabled: bool,
    set: fn(&mut ThemeOptions, usize) -> bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let p = Theme::get(cx).palette.clone();
    let handle = focus::list_focus(focus_id, window, cx);
    let ring = enabled && focus::keyboard_focused(&handle, window, cx);
    let focused = enabled && handle.is_focused(window);
    let count = items.len();
    let swatches = choices == Choices::Accent;
    let list = sharex_ui::a11y::name(sharex_ui::a11y::list_box(div().id(id), count), choices_name(choices));
    let list = if enabled { focus::list_keys(list, &handle, count, selected, ListKind::Horizontal, move |index, _, cx| select(set, index, cx)) } else { list.opacity(0.4) };
    list.flex()
        .gap(px(if swatches { 2.0 } else { 12.0 }))
        .children(items.into_iter().enumerate().map(|(index, item)| {
            let is_selected = selected == Some(index);
            let handle = handle.clone();
            choice_a11y(choices, index, is_selected, focused)
                .apply(div().id((id, index)))
                .map(focus::list_item)
                .relative()
                .when(!swatches, |d| d.flex_1().min_w_0())
                .when(enabled, |d| {
                    d.cursor_pointer().on_click(move |_, window, cx| {
                        focus::list_clicked(&handle, index, selected, window, cx);
                        select(set, index, cx);
                    })
                })
                .child(item)
                .when(ring && is_selected, |d| d.child(sharex_ui::combo::focus_ring(&p)))
        }))
        .into_any_element()
}
