//! The tiles of the Theme page, as on the start screen (the C# page has a check box and combo boxes): the theme in the
//! Application theme card, and the Icons card with the icon packs. Picking one applies it at once.

use crate::start_screen::{
    choice_a11y, choices_name, icon_pack, icon_pack_label, icon_pack_tiles, set_icon_pack, set_theme_choice, theme_choice, theme_tiles, Choices, ThemeChoice,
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
        list(Choices::Theme, "theme-choice", "theme-choice-focus", tiles, selected, |o, index| set_theme_choice(o, ThemeChoice::ALL[index]), window, cx)
    }))
    .search_text(texts)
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
        list(Choices::IconPack, "icon-pack", "icon-pack-focus", tiles, selected, |o, index| set_icon_pack(o, IconPack::ALL[index]), window, cx)
    }));
    Card::new(tr(m::ApplicationSettingsWindow_Icons), vec![row.search_text(texts)]).spacing(6.0)
}

/// Stores the choice with `set`, which returns whether it changed, and applies it to every window.
fn select(set: fn(&mut ThemeOptions, usize) -> bool, index: usize, cx: &mut App) {
    if set(&mut AppState::get_mut(cx).config.theme_options, index) {
        crate::apply_theme(cx);
    }
}

/// A list of tiles: one tab stop, with the arrow keys moving the selection. The tiles are in the control color, as the
/// card has the panel color they have on the start screen.
#[allow(clippy::too_many_arguments)]
fn list(
    choices: Choices,
    id: &'static str,
    focus_id: &'static str,
    tiles: Vec<AnyElement>,
    selected: Option<usize>,
    set: fn(&mut ThemeOptions, usize) -> bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let p = Theme::get(cx).palette.clone();
    let handle = focus::list_focus(focus_id, window, cx);
    let ring = focus::keyboard_focused(&handle, window, cx);
    let focused = handle.is_focused(window);
    let count = tiles.len();
    let list = sharex_ui::a11y::name(sharex_ui::a11y::list_box(div().id(id), count), choices_name(choices));
    focus::list_keys(list, &handle, count, selected, ListKind::Horizontal, move |index, _, cx| select(set, index, cx))
        .flex()
        .gap(px(12.0))
        .children(tiles.into_iter().enumerate().map(|(index, tile)| {
            let is_selected = selected == Some(index);
            let handle = handle.clone();
            choice_a11y(choices, index, is_selected, focused)
                .apply(div().id((id, index)))
                .map(focus::list_item)
                .relative()
                .flex_1()
                .min_w_0()
                .cursor_pointer()
                .on_click(move |_, window, cx| {
                    focus::list_clicked(&handle, index, selected, window, cx);
                    select(set, index, cx);
                })
                .child(tile)
                .when(ring && is_selected, |d| d.child(sharex_ui::combo::focus_ring(&p)))
        }))
        .into_any_element()
}
