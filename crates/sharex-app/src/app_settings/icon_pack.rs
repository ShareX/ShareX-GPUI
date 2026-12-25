//! The Icons card of the Theme page: a tile for each icon pack, as on the start screen (the C# page has a combo box).
//! Picking one applies it at once.

use crate::start_screen::{choice_a11y, choices_name, icon_pack, icon_pack_label, icon_pack_tiles, set_icon_pack, Choices};
use crate::state::AppState;
use gpui::{div, prelude::FluentBuilder, px, AnyElement, App, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window};
use sharex_icons::IconPack;
use sharex_l10n::{main as m, tr};
use sharex_ui::focus::{self, ListKind};
use sharex_ui::settings::{Card, Row};
use sharex_ui::Theme;
use std::rc::Rc;

/// The Icons card.
pub fn card() -> Card {
    let texts = [tr(m::ApplicationSettingsWindow_IconPackLabel)].into_iter().chain(IconPack::ALL.map(icon_pack_label));
    Card::new(tr(m::ApplicationSettingsWindow_Icons), vec![Row::Custom(Rc::new(tiles)).search_text(texts)]).spacing(6.0)
}

fn select(index: usize, cx: &mut App) {
    if set_icon_pack(&mut AppState::get_mut(cx).config.theme_options, IconPack::ALL[index]) {
        crate::apply_theme(cx);
    }
}

/// The tiles: one tab stop, with the arrow keys moving the selection. They are in the control color, as the card has
/// the panel color they have on the start screen.
fn tiles(window: &mut Window, cx: &mut App) -> AnyElement {
    let theme = Theme::get(cx);
    let (p, lh) = (theme.palette.clone(), theme.line_height);
    let pack = icon_pack(&AppState::get(cx).config.theme_options);
    let selected = IconPack::ALL.iter().position(|p| *p == pack);
    let handle = focus::list_focus("icon-pack-focus", window, cx);
    let ring = focus::keyboard_focused(&handle, window, cx);
    let focused = handle.is_focused(window);
    let list = sharex_ui::a11y::name(sharex_ui::a11y::list_box(div().id("icon-pack"), IconPack::ALL.len()), choices_name(Choices::IconPack));
    focus::list_keys(list, &handle, IconPack::ALL.len(), selected, ListKind::Horizontal, |index, _, cx| select(index, cx))
        .flex()
        .gap(px(12.0))
        .children(icon_pack_tiles(pack, p.control_background, &p, lh).into_iter().enumerate().map(|(index, tile)| {
            let is_selected = selected == Some(index);
            let handle = handle.clone();
            choice_a11y(Choices::IconPack, index, is_selected, focused)
                .apply(div().id(("icon-pack", index)))
                .map(focus::list_item)
                .relative()
                .flex_1()
                .min_w_0()
                .cursor_pointer()
                .on_click(move |_, window, cx| {
                    focus::list_clicked(&handle, index, selected, window, cx);
                    select(index, cx);
                })
                .child(tile)
                .when(ring && is_selected, |d| d.child(sharex_ui::combo::focus_ring(&p)))
        }))
        .into_any_element()
}
