//! The notification buttons of the task settings' Notifications page: the "Notification buttons:" row with its
//! "Configure..." button (`TaskSettingsPageBuilder`), and the editor it opens over the window
//! (`TaskSettingsWindow`'s `NotificationButtonsEditorOverlay`). The editor lists the buttons the notification shows at
//! its bottom, in order: Add... offers the actions not listed yet in a menu, Remove takes the selected one out, and the
//! arrows move it. Save stores the list (`GeneralSettings.ToastWindowButtons`); Cancel, Escape or a click beside the
//! editor drop the changes.

use crate::task_settings::{close_editor, update_editor};
use sharex_ui::border::ScaledBorder;
use sharex_ui::tooltip::TooltipExt as _;
use super::{Pages, Target};
use gpui::{
    div, point, prelude::FluentBuilder, px, AnyElement, App, AppContext, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Pixels, Point, SharedString, StatefulInteractiveElement, Styled, Window,
};
use serde_json::Value;
use sharex_core::settings::task::NotificationActionButton;
use sharex_core::ToastClickAction;
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr};
use sharex_ui::controls::{button_frame, button_icon};
use sharex_ui::flyout::{FlyoutEntry, FlyoutMenu};
use sharex_ui::form::compact_button;
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::settings::Row;
use sharex_ui::{accent_gradient, dialog, hsla, icon, Theme};
use std::collections::HashSet;
use std::rc::Rc;

const BUTTONS_PATH: &str = "GeneralSettings.ToastWindowButtons";

/// The editor while it is open.
#[derive(Default)]
pub(super) struct NotificationButtonsState {
    editor: Option<Editor>,
}

impl crate::task_settings::ListEditorState for NotificationButtonsState {
    type Editor = Editor;
    fn editor_mut(&mut self) -> &mut Option<Editor> {
        &mut self.editor
    }
}

impl NotificationButtonsState {
    pub(super) fn new() -> Self {
        Self::default()
    }
}

pub(crate) struct Editor {
    items: Vec<NotificationActionButton>,
    selected: Option<usize>,
    /// Add...'s menu, open at that point.
    add_menu: Option<(Point<Pixels>, Entity<FlyoutMenu>)>,
    focus: FocusHandle,
}

/// The buttons the editor starts with (`ShowNotificationButtonsEditor`): the saved ones, each action once, in order.
pub(super) fn editable(buttons: &[NotificationActionButton]) -> Vec<NotificationActionButton> {
    let mut seen = HashSet::new();
    buttons.iter().filter(|b| seen.insert(b.action)).cloned().collect()
}

/// The actions Add... offers: those not listed yet, in the enum's order.
pub(super) fn addable(items: &[NotificationActionButton]) -> Vec<ToastClickAction> {
    ToastClickAction::ALL.iter().copied().filter(|a| !items.iter().any(|b| b.action == *a)).collect()
}

/// `MoveNotificationButton`: the selected button `offset` places along, when there is room; returns its new place.
pub(super) fn move_item(items: &mut [NotificationActionButton], index: usize, offset: isize) -> Option<usize> {
    let to = index.checked_add_signed(offset).filter(|&to| to < items.len())?;
    items.swap(index, to);
    Some(to)
}

/// `OnRemoveNotificationButtonClick`: the button at `index` goes; the one now at its place (or the last) is selected.
pub(super) fn remove_item(items: &mut Vec<NotificationActionButton>, index: usize) -> Option<usize> {
    if index >= items.len() {
        return None;
    }
    items.remove(index);
    (!items.is_empty()).then(|| index.min(items.len() - 1))
}

fn title(action: ToastClickAction) -> String {
    sharex_core::text::enum_description("ToastClickAction", action.name()).to_string()
}

fn saved(t: Target, cx: &App) -> Vec<NotificationActionButton> {
    t.shown(cx).general().toast_window_buttons
}

fn open_editor(state: &Entity<NotificationButtonsState>, t: Target, window: &mut Window, cx: &mut App) {
    let items = editable(&saved(t, cx));
    let focus = cx.focus_handle();
    let editor = Editor { selected: (!items.is_empty()).then_some(0), items, add_menu: None, focus: focus.clone() };
    state.update(cx, |s, cx| {
        s.editor = Some(editor);
        cx.notify();
    });
    window.focus(&focus, cx);
    cx.refresh_windows();
}

/// `OnSaveNotificationButtonsClick`.
fn save_editor(state: &Entity<NotificationButtonsState>, t: Target, cx: &mut App) {
    let Some(items) = state.read(cx).editor.as_ref().map(|e| e.items.clone()) else { return };
    close_editor(state, cx);
    t.set(BUTTONS_PATH, serde_json::to_value(items).unwrap_or(Value::Array(Vec::new())), cx);
    cx.refresh_windows();
}

/// `OnAddNotificationButtonClick`: the menu of the actions not listed yet, below the button.
fn open_add_menu(state: &Entity<NotificationButtonsState>, at: Point<Pixels>, cx: &mut App) {
    let Some(items) = state.read(cx).editor.as_ref().map(|e| e.items.clone()) else { return };
    let actions = addable(&items);
    if actions.is_empty() {
        return;
    }
    let (add_state, close_state) = (state.clone(), state.clone());
    let menu = cx.new(|_| {
        FlyoutMenu::context(
            "notification-buttons-add-menu",
            move |_| {
                actions
                    .iter()
                    .map(|&action| {
                        let add_state = add_state.clone();
                        FlyoutEntry::item(title(action), crate::notification::default_icon(action), move |cx| {
                            // `AddNotificationButton`: the new button is selected.
                            update_editor(&add_state, cx, |e| {
                                e.items.push(NotificationActionButton { action, ..Default::default() });
                                e.selected = Some(e.items.len() - 1);
                                e.add_menu = None;
                            });
                        })
                    })
                    .collect()
            },
            move |_, cx| update_editor(&close_state, cx, |e| e.add_menu = None),
        )
    });
    update_editor(state, cx, |e| e.add_menu = Some((at, menu)));
}

impl Pages {
    /// "Notification buttons:" and its "Configure..." button (`Row(NotificationButtonsLabel, Button(ConfigureWithEllipsis))`),
    /// with the editor over the window while it is open. The button is enabled while `enabled` is true; the label keeps
    /// its colour either way, as an Avalonia `TextBlock` has no disabled look.
    pub(super) fn notification_buttons_row(&self, state: &Entity<NotificationButtonsState>, enabled: impl Fn(&App) -> bool + 'static) -> Row {
        let t = self.t;
        let state = state.clone();
        Row::Custom(Rc::new(move |window, cx| {
            let enabled = enabled(cx);
            let p = Theme::get(cx).palette.clone();
            let fg = p.text;
            let open_state = state.clone();
            let overlay = state.read(cx).editor.is_some().then(|| editor_overlay(t, &state, window, cx));
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(sharex_ui::settings::row_label(210.0, hsla(fg)).child(tr(m::TaskSettingsWindow_NotificationButtonsLabel)))
                .child(compact_button("notification-buttons-configure", tr(m::TaskSettingsWindow_ConfigureWithEllipsis), enabled, &p, move |window, cx| {
                    open_editor(&open_state, t, window, cx)
                }))
                .children(overlay)
                .into_any_element()
        }))
    }
}

/// A `Button.compact` with an icon 7px before its text (Add..., Remove): [`sharex_ui::fields::icon_label`].
fn icon_text_button(id: &'static str, glyph: &'static str, label: &'static str, enabled: bool, p: &sharex_theme::Palette) -> gpui::Stateful<gpui::Div> {
    let fg = sharex_ui::controls::button_text(sharex_ui::controls::ButtonContent::TextBlock, enabled, p).rest;
    sharex_ui::a11y::name(button_frame(id, p, false, !enabled), label)
        .h(px(32.0))
        .px(px(10.0))
        .flex()
        .items_center()
        .child(sharex_ui::fields::icon_label(7.0, |size| button_icon(glyph, size, false, enabled, p), div().text_color(hsla(fg)).child(sharex_ui::rounded_text::rounded_text(label))))
}

/// A 32 x 32 arrow button with its tooltip (Move up, Move down).
fn arrow_button(id: &'static str, glyph: &'static str, tip: &'static str, enabled: bool, p: &sharex_theme::Palette) -> gpui::Stateful<gpui::Div> {
    sharex_ui::a11y::name(button_frame(id, p, false, !enabled), tip)
        .size(px(32.0))
        .flex()
        .items_center()
        .justify_center()
        .child(button_icon(glyph, 16.0, false, enabled, p))
        .button_tip_if_enabled(enabled, tip)
}

fn editor_overlay(t: Target, state: &Entity<NotificationButtonsState>, window: &mut Window, cx: &mut App) -> AnyElement {
    let theme = Theme::get(cx).clone();
    let p = theme.palette;
    let editor = state.read(cx).editor.as_ref().expect("the editor is open");
    let items = editor.items.clone();
    let selected = editor.selected.filter(|&i| i < items.len());
    let add_menu = editor.add_menu.clone();
    let focus = editor.focus.clone();

    let header = div()
        .flex()
        .items_center()
        .gap(px(9.0))
        .child(icon(i::BELL, 21.0, p.accent_icon))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(div().text_size(px(19.0)).line_height(px(26.0)).font_weight(FontWeight::SEMIBOLD).text_color(hsla(p.text)).child(tr(m::TaskSettingsWindow_NotificationButtons)))
                .child(sharex_ui::form::hint(tr(m::TaskSettingsWindow_ChooseTheActionsShownAtTheBottomOfAfterCaptureNotifications), &p).my(px(4.0)).font_weight(FontWeight::NORMAL)),
        );

    // `UpdateNotificationButtonSelectionState`.
    let can_add = !addable(&items).is_empty();
    let can_remove = selected.is_some();
    let can_up = selected.is_some_and(|i| i > 0);
    let can_down = selected.is_some_and(|i| i + 1 < items.len());
    let (add_state, remove_state, up_state, down_state) = (state.clone(), state.clone(), state.clone(), state.clone());
    // Where Add... was drawn last, for its menu.
    let add_bounds: Rc<std::cell::Cell<Option<gpui::Bounds<Pixels>>>> = Rc::default();
    let add_anchor = add_bounds.clone();
    // 16 below the hint's text, as measured on the reference (the hint's line and margin come to 4 more than here).
    let toolbar = div()
        .mt(px(4.0))
        .flex()
        .gap(px(6.0))
        .child(icon_text_button("notification-buttons-add", i::PLUS, tr(m::TaskSettingsWindow_AddWithEllipsis), can_add, &p)
            .relative()
            .child(gpui::canvas(move |b, _, _| add_bounds.set(Some(b)), |_, _, _, _| {}).absolute().inset_0())
            .when(can_add, |d| {
                // `PlacementMode.BottomEdgeAlignedLeft`: under the button's left edge (2 below it, measured).
                let under = move || add_anchor.get().map(|b| point(b.left(), b.bottom() + px(1.0)));
                let (key_state, key_under) = (add_state.clone(), under.clone());
                d.on_mouse_down(gpui::MouseButton::Left, move |e, _, cx| {
                    cx.stop_propagation();
                    open_add_menu(&add_state, under().unwrap_or(e.position), cx);
                })
                // Enter and Space; the pointer opened it as it went down.
                .on_click(move |e, _, cx| {
                    if let (gpui::ClickEvent::Keyboard(_), Some(at)) = (e, key_under()) {
                        open_add_menu(&key_state, at, cx);
                    }
                })
            }))
        .child(icon_text_button("notification-buttons-remove", i::TRASH, tr(m::TaskSettingsWindow_Remove), can_remove, &p).when(can_remove, |d| {
            d.on_click(move |_, _, cx| {
                update_editor(&remove_state, cx, |e| {
                    if let Some(index) = e.selected {
                        e.selected = remove_item(&mut e.items, index);
                    }
                })
            })
        }))
        .child(arrow_button("notification-buttons-up", i::CHEVRON_UP, tr(m::TaskSettingsWindow_MoveUp), can_up, &p).when(can_up, |d| {
            d.on_click(move |_, _, cx| {
                update_editor(&up_state, cx, |e| {
                    if let Some(index) = e.selected {
                        e.selected = move_item(&mut e.items, index, -1).or(Some(index));
                    }
                })
            })
        }))
        .child(arrow_button("notification-buttons-down", i::CHEVRON_DOWN, tr(m::TaskSettingsWindow_MoveDown), can_down, &p).when(can_down, |d| {
            d.on_click(move |_, _, cx| {
                update_editor(&down_state, cx, |e| {
                    if let Some(index) = e.selected {
                        e.selected = move_item(&mut e.items, index, 1).or(Some(index));
                    }
                })
            })
        }));

    // `ListBox.settings-list.action-list`: each button's icon (16, accent, in a 26 column) and its action.
    let hover = hsla(p.control_background_hover);
    let scroll = sharex_ui::focus::keyed_scroll("notification-buttons-list", window, cx);
    // One tab stop: Up, Down, Home and End move the selection.
    let list_focus = sharex_ui::focus::list_focus("notification-buttons-list", window, cx);
    let ring = sharex_ui::focus::keyboard_focused(&list_focus, window, cx);
    let current = sharex_ui::focus::keyboard_item(selected, items.len());
    let list = sharex_ui::a11y::list_box(div().id("notification-buttons-list"), items.len());
    let mut list = sharex_ui::focus::list_keys(list, &list_focus, items.len(), current, sharex_ui::focus::ListKind::Vertical, {
        let (state, scroll) = (state.clone(), scroll.clone());
        move |index, _, cx| {
            scroll.scroll_to_item(index);
            update_editor(&state, cx, |e| e.selected = Some(index));
        }
    })
        .size_full()
        .overflow_y_scroll()
        .track_scroll(&scroll)
        .rounded(px(4.0))
        .scaled_border(1.0)
        .border_color(hsla(p.border))
        .bg(hsla(p.background_main))
        .flex()
        .flex_col();
    for (index, item) in items.iter().enumerate() {
        let is_selected = selected == Some(index);
        let fg = if is_selected { p.accent_foreground } else { p.text };
        let icon_color = if is_selected { p.accent_foreground } else { p.accent_icon };
        let name = title(item.action);
        let (select_state, focus) = (state.clone(), list_focus.clone());
        list = list.child(
            sharex_ui::a11y::OptionA11y::new(SharedString::from(name.clone()), index, is_selected, focus.is_focused(window) && current == Some(index))
                .apply(div().id(("notification-button", index)))
                // Edge to edge, 28 high, square, the icon's column 8 in (measured on the reference).
                .px(px(8.0))
                .min_h(px(28.0))
                .flex()
                .items_center()
                .gap(px(7.0))
                .when(is_selected, |d| d.bg(accent_gradient(&p)))
                .when(!is_selected, |d| d.hover(move |s| s.bg(hover)))
                .child(div().w(px(26.0)).flex_none().flex().justify_center().child(icon(crate::notification::default_icon(item.action), 16.0, icon_color)))
                .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::NORMAL).text_color(hsla(fg)).child(name))
                .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                    sharex_ui::focus::list_clicked(&focus, index, current, window, cx);
                    update_editor(&select_state, cx, |e| e.selected = Some(index));
                })
                .relative()
                .when(ring && current == Some(index), |d| d.child(sharex_ui::combo::focus_ring(&p))),
        );
    }
    let list = list.vertical_scroll_bar_inside_border(&scroll, 1.0, cx);
    // 16 below the buttons (measured).
    let list_area = div()
        .mt(px(4.0))
        .flex_1()
        .min_h_0()
        .relative()
        .child(list)
        // `NotificationButtonsEmptyText`.
        .when(items.is_empty(), |d| {
            d.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(sharex_ui::form::hint(tr(m::TaskSettingsWindow_NoButtonsConfiguredTheNotificationToolbarWillBeHidden), &p).font_weight(FontWeight::NORMAL)),
            )
        });

    let (save_state, cancel_state) = (state.clone(), state.clone());
    let footer = div()
        .flex()
        .justify_end()
        .gap(px(8.0))
        .child(compact_button("notification-buttons-save", tr(m::TaskSettingsWindow_Save), true, &p, move |_, cx| save_editor(&save_state, t, cx)).min_w(px(84.0)).h(px(36.0)))
        .child(compact_button("notification-buttons-cancel", tr(m::TaskSettingsWindow_Cancel), true, &p, move |_, cx| close_editor(&cancel_state, cx)).min_w(px(84.0)).h(px(36.0)));

    let key_state = state.clone();
    let menu_state = state.clone();
    let panel = div()
        .id("notification-buttons-editor")
        .track_focus(&focus)
        .w(px(600.0))
        .h(px(520.0))
        .p(px(16.0))
        // The buttons end 22 above the bottom edge (measured).
        .pb(px(20.0))
        .bg(hsla(p.background_panel))
        .scaled_border(1.0)
        .border_color(hsla(p.border))
        .rounded(px(8.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        // Escape closes the menu, then the editor, rather than the window.
        .on_key_down(move |e: &KeyDownEvent, _, cx| {
            if e.keystroke.key == "escape" {
                if key_state.read(cx).editor.as_ref().is_some_and(|e| e.add_menu.is_some()) {
                    update_editor(&key_state, cx, |e| e.add_menu = None);
                } else {
                    close_editor(&key_state, cx);
                }
                cx.stop_propagation();
            }
        })
        .child(header)
        .child(toolbar)
        .child(list_area)
        .child(footer);
    let dismiss_state = state.clone();
    let size = window.viewport_size();
    gpui::deferred(
        gpui::anchored().position_mode(gpui::AnchoredPositionMode::Window).position(point(px(0.0), px(0.0))).child(
            div()
                .w(size.width)
                .h(size.height)
                .relative()
                .child(dialog::modal(panel, &p, move |_, cx| close_editor(&dismiss_state, cx)))
                // A `ContextMenu`: a press outside it closes it and goes on to what is under it.
                .when_some(add_menu, |d, (at, menu)| {
                    let close_state = menu_state.clone();
                    d.child(sharex_ui::dismiss::window_layer(
                        "notification-buttons-add-dismiss",
                        sharex_ui::dismiss::Kind::ContextMenu,
                        6,
                        size,
                        move |_, cx| update_editor(&close_state, cx, |e| e.add_menu = None),
                    ))
                    .child(sharex_ui::dismiss::popup(gpui::anchored().position(at).snap_to_window_with_margin(px(4.0)).child(menu)).with_priority(6))
                }),
        ),
    )
    .with_priority(5)
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn button(action: ToastClickAction) -> NotificationActionButton {
        NotificationActionButton { action, ..Default::default() }
    }

    fn actions(items: &[NotificationActionButton]) -> Vec<ToastClickAction> {
        items.iter().map(|b| b.action).collect()
    }

    #[test]
    fn the_editor_lists_each_action_once() {
        use ToastClickAction as A;
        let items = editable(&[button(A::Upload), button(A::PinToScreen), button(A::Upload)]);
        assert_eq!(actions(&items), [A::Upload, A::PinToScreen]);
        // Add... offers the rest, in the enum's order.
        let rest = addable(&items);
        assert_eq!(rest.len(), ToastClickAction::ALL.len() - 2);
        assert_eq!(rest[0], A::CloseNotification);
        assert!(!rest.contains(&A::Upload));
    }

    #[test]
    fn moving_stays_in_the_list() {
        use ToastClickAction as A;
        let mut items = vec![button(A::Upload), button(A::PinToScreen), button(A::CopyUrl)];
        assert_eq!(move_item(&mut items, 0, -1), None);
        assert_eq!(move_item(&mut items, 2, 1), None);
        assert_eq!(move_item(&mut items, 1, -1), Some(0));
        assert_eq!(actions(&items), [A::PinToScreen, A::Upload, A::CopyUrl]);
    }

    #[test]
    fn removing_selects_the_next_or_the_last() {
        use ToastClickAction as A;
        let mut items = vec![button(A::Upload), button(A::PinToScreen), button(A::CopyUrl)];
        assert_eq!(remove_item(&mut items, 1), Some(1));
        assert_eq!(remove_item(&mut items, 1), Some(0));
        assert_eq!(remove_item(&mut items, 0), None);
        assert!(items.is_empty());
    }
}
