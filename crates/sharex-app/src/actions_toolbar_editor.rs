//! The Actions toolbar editor (`ActionsToolbarEditorWindow.axaml`): the toolbar's actions in order, with Add... (a
//! menu of every action grouped by category, and Separator), Remove, Move up and Move down. Every change goes to
//! `ActionsToolbarList` at once, rebuilds the toolbar and saves the settings. Escape closes it, Delete removes the
//! selected action.

use sharex_ui::border::DockedTopToolbar as _;
use sharex_ui::border::ScaledBorder;
use sharex_ui::dismiss::{popup, Align, Hanging};
use sharex_ui::fonts::TextFont as _;
use crate::state::AppState;
use gpui::{
    div, prelude::FluentBuilder, px, App, AppContext, Context, Entity, FocusHandle, Focusable, FontWeight, Global,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Window, WindowHandle,
};
use sharex_core::{HotkeyCategory, HotkeyType};
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr};
use sharex_ui::controls::{button_frame, button_icon, button_text, text_button_frame, ButtonContent};
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::flyout::{dismiss_layer, FlyoutEntry, FlyoutMenu};
use sharex_ui::{hsla, icon, Theme};
use std::rc::Rc;

/// The categories of the Add menu, in the order `HotkeyType` first uses them (`Helpers.GetEnums<HotkeyType>()`).
pub fn menu_categories() -> Vec<HotkeyCategory> {
    let mut categories = Vec::new();
    for job in HotkeyType::ALL {
        let c = job.category();
        if c != HotkeyCategory::None && !categories.contains(&c) {
            categories.push(c);
        }
    }
    categories
}

/// Removes the item at `index` (`OnRemoveClick`); returns the new selection, the item now at that place or the last.
pub fn remove_at<T>(list: &mut Vec<T>, index: usize) -> Option<usize> {
    if index >= list.len() {
        return None;
    }
    list.remove(index);
    (!list.is_empty()).then(|| index.min(list.len() - 1))
}

/// Moves the item at `index` up (-1) or down (1) (`MoveSelected`); returns its new index, or `None` when it cannot move.
pub fn move_item<T>(list: &mut [T], index: usize, offset: isize) -> Option<usize> {
    let target = index.checked_add_signed(offset)?;
    if index >= list.len() || target >= list.len() {
        return None;
    }
    list.swap(index, target);
    Some(target)
}

pub struct ActionsToolbarEditor {
    selected: Option<usize>,
    add_menu: Option<Entity<FlyoutMenu>>,
    focus: FocusHandle,
    on_closed: Rc<dyn Fn(&mut App)>,
}

#[derive(Default)]
struct OpenEditor(Option<WindowHandle<ActionsToolbarEditor>>);
impl Global for OpenEditor {}

/// Opens the editor above `owner` (`ShowDialog(toolbar)`), centred on it (`WindowStartupLocation="CenterOwner"`;
/// `owner_rect` in desktop pixels); `on_closed` runs when it closes, or when it can't be opened. It opens after this returns:
/// `on_opened` runs then.
pub fn open(
    owner: Option<crate::platform::Owner>,
    owner_rect: Option<crate::actions_toolbar::Rect>,
    on_closed: impl Fn(&mut App) + 'static,
    on_opened: impl FnOnce(&mut App) + 'static,
    cx: &mut App,
) {
    cx.default_global::<OpenEditor>();
    if let Some(handle) = cx.global::<OpenEditor>().0
        && handle.update(cx, |_, w, _| w.activate_window()).is_ok()
    {
        return;
    }
    let Some(opening) = sharex_ui::single_window::begin("actions toolbar editor", cx) else { return };
    let on_closed: Rc<dyn Fn(&mut App)> = Rc::new(on_closed);
    let size = gpui::size(px(620.0), px(570.0));
    // Centred on the toolbar, on its monitor; the exact place, which needs the size of the window frame, follows once
    // the window exists.
    let screens = crate::actions_toolbar::screens();
    let work = owner_rect.and_then(|r| crate::actions_toolbar::screen_at(&screens, (r.x, r.y)).map(|s| (s.work, s.scale)));
    let (bounds, display_id) = match (owner_rect, work) {
        (Some(owner), Some((work, scale))) => {
            let approx = ((620.0 * scale).round() as i32, (570.0 * scale).round() as i32);
            let at = crate::actions_toolbar::center_on(owner, approx, work);
            // The client area cut to whole device pixels as Avalonia's is (712 high at 125%).
            crate::actions_toolbar::placement(at, sharex_ui::window_place::client_size(size, scale), cx).unwrap_or_else(|| (sharex_ui::window_place::centered(None, size, cx), None))
        }
        _ => (sharex_ui::window_place::centered(None, size, cx), None),
    };
    // On X11 it is placed as it opens, centred on the toolbar as Avalonia places it there.
    let bounds = owner_rect.map_or(bounds, |r| sharex_ui::window_place::opens_centered_on(bounds, (r.x, r.y, r.width, r.height)));
    let title = SharedString::from(tr(m::ActionsToolbarEditorWindow_Title));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        display_id,
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(gpui::size(px(520.0), px(430.0))),
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let closed = on_closed.clone();
    let failed = on_closed.clone();
    let result = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        // Kept as the window opens, so a second request after it finds it open.
        cx.default_global::<OpenEditor>().0 = window.window_handle().downcast::<ActionsToolbarEditor>();
        if let Some(owner) = owner {
            crate::platform::set_owner(window, owner);
        }
        window.on_window_should_close(cx, move |_, cx| {
            cx.default_global::<OpenEditor>().0 = None;
            closed(cx);
            true
        });
        let empty = AppState::get(cx).config.actions_toolbar_list.is_empty();
        let view = cx.new(|cx| ActionsToolbarEditor { selected: (!empty).then_some(0), add_menu: None, focus: cx.focus_handle(), on_closed });
        let focus = view.read(cx).focus.clone();
        window.focus(&focus, cx);
        view
    });
    opening.when_open(result, cx, move |result, cx| match result {
        Ok(handle) => {
            // The whole window, frame included, centred as Avalonia does it (after this event, like every move).
            if let (Some(owner), Some((work, _))) = (owner_rect, work) {
                let _ = handle.update(cx, |_, window, cx| {
                    if let Some((x, y, w, h)) = crate::platform::window_rect(window) {
                        let at = crate::actions_toolbar::center_on(owner, (w, h), work);
                        if at != (x, y) {
                            crate::platform::set_window_rect(window, (at.0, at.1, w, h), cx);
                        }
                    }
                });
            }
            // It may have been closed again meanwhile.
            if is_open(cx) {
                on_opened(cx);
            }
        }
        Err(e) => {
            log::error!("opening the actions toolbar editor failed: {e:#}");
            failed(cx);
        }
    });
}

/// Whether the editor is open.
pub fn is_open(cx: &App) -> bool {
    cx.try_global::<OpenEditor>().is_some_and(|e| e.0.is_some())
}

/// Closes the editor when it is open, as Avalonia closes a window's dialogs when the window closes.
pub fn close(cx: &mut App) {
    let Some(handle) = cx.default_global::<OpenEditor>().0 else { return };
    let _ = handle.update(cx, |view, window, cx| view.close(window, cx));
}

/// `NotifyChanged`: rebuilds the toolbar and saves.
fn changed(cx: &mut App) {
    crate::actions_toolbar::refresh(cx);
    AppState::get_mut(cx).save();
}

fn title(job: HotkeyType) -> &'static str {
    if job == HotkeyType::None {
        tr(m::ActionsToolbarEditorWindow_Separator)
    } else {
        sharex_core::text::hotkey_type_description(job)
    }
}

impl ActionsToolbarEditor {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.default_global::<OpenEditor>().0 = None;
        (self.on_closed)(cx);
        window.remove_window();
    }

    fn add(&mut self, job: HotkeyType, cx: &mut Context<Self>) {
        let list = &mut AppState::get_mut(cx).config.actions_toolbar_list;
        list.push(job);
        self.selected = Some(list.len() - 1);
        self.add_menu = None;
        changed(cx);
        cx.notify();
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.selected else { return };
        self.selected = remove_at(&mut AppState::get_mut(cx).config.actions_toolbar_list, index);
        changed(cx);
        cx.notify();
    }

    fn move_selected(&mut self, offset: isize, cx: &mut Context<Self>) {
        let Some(index) = self.selected else { return };
        if let Some(new) = move_item(&mut AppState::get_mut(cx).config.actions_toolbar_list, index, offset) {
            self.selected = Some(new);
            changed(cx);
            cx.notify();
        }
    }

    /// `BuildActionMenu`: Separator, then a submenu per category.
    fn open_add_menu(&mut self, cx: &mut Context<Self>) {
        let entity = cx.entity();
        let close = entity.clone();
        let menu = cx.new(|_| {
            FlyoutMenu::context(
                "toolbar-add-menu",
                move |_| {
                    let entity = entity.clone();
                    let item = move |job: HotkeyType| {
                        let entity = entity.clone();
                        FlyoutEntry::item(title(job), crate::menus::job_icon(job), move |cx| entity.update(cx, |v, cx| v.add(job, cx)))
                    };
                    let mut entries = vec![item(HotkeyType::None)];
                    for category in menu_categories() {
                        let jobs: Vec<HotkeyType> = HotkeyType::ALL.iter().copied().filter(|j| j.category() == category && crate::menus::job_offered_without_hotkey(*j)).collect();
                        let item = item.clone();
                        entries.push(FlyoutEntry::parent(crate::hotkey_settings::category_name(category), "", move |_| jobs.iter().map(|j| item(*j)).collect()));
                    }
                    entries
                },
                move |_, cx| {
                    close.update(cx, |v, cx| {
                        v.add_menu = None;
                        cx.notify();
                    })
                },
            )
        });
        self.add_menu = Some(menu);
        cx.notify();
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match sharex_ui::keys::key_name(&e.keystroke) {
            // The first Escape closes the Add menu, the next one the editor.
            "escape" => {
                if self.add_menu.take().is_some() {
                    cx.notify();
                } else {
                    self.close(window, cx);
                }
            }
            "delete" => self.remove(cx),
            _ => {}
        }
    }

    fn text_button(&self, id: &'static str, icon_key: &'static str, label: &'static str, enabled: bool, cx: &mut Context<Self>, action: impl Fn(&mut Self, &mut Context<Self>) + 'static) -> gpui::Stateful<gpui::Div> {
        let p = Theme::get(cx).palette.clone();
        toolbar_button(id, icon_key, label, enabled, &p).when(enabled, |d| d.on_click(cx.listener(move |v, _, _, cx| action(v, cx))))
    }
}

/// A `Button.compact` of an editor's toolbar (the window's own style: height 34, padding 9,4) holding an icon and a
/// `TextBlock` 7 apart ([`sharex_ui::fields::icon_label`]). Add the click handler while `enabled`.
pub(crate) fn toolbar_button(id: &'static str, icon_key: &'static str, label: &'static str, enabled: bool, p: &sharex_theme::Palette) -> gpui::Stateful<gpui::Div> {
    let text = div().text_color(hsla(button_text(ButtonContent::TextBlock, enabled, p).rest)).child(sharex_ui::rounded_text::rounded_text(label));
    let scale = sharex_ui::border::scale();
    sharex_ui::a11y::name(button_frame(id, p, false, !enabled), label)
        .h(px(sharex_ui::layout_round::round_up(34.0, scale)))
        // A padding rounds halves to even on its own: 9px is 14 device pixels at 150%, where GPUI makes 13.5 into 13.
        .px(px(sharex_ui::layout_round::round(9.0, scale)))
        .py(px(4.0))
        .flex()
        .items_center()
        .child(sharex_ui::fields::icon_label(7.0, |size| button_icon(icon_key, size, false, enabled, p), text))
}

impl Focusable for ActionsToolbarEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ActionsToolbarEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let list = AppState::get(cx).config.actions_toolbar_list.clone();
        let selected = self.selected.filter(|s| *s < list.len());
        let can_up = selected.is_some_and(|s| s > 0);
        let can_down = selected.is_some_and(|s| s + 1 < list.len());

        // The Add button with its menu below it (`PlacementMode.BottomEdgeAlignedLeft`).
        let mut add = div().relative().child(self.text_button("add", i::PLUS, tr(m::ActionsToolbarEditorWindow_Add), true, cx, |v, cx| v.open_add_menu(cx)));
        if let Some(menu) = &self.add_menu {
            // Under the button's bottom edge, as tall as `toolbar_button` lays it out.
            let button_height = sharex_ui::layout_round::round_up(34.0, sharex_ui::border::scale());
            add = add.child(Hanging::below(button_height, Align::Left).gap(0.0).place(menu.clone(), |placed| popup(placed).with_priority(3)));
        }
        let entity = cx.entity();
        let square = |id: &'static str, key: &'static str, tip: &'static str, enabled: bool, offset: isize| {
            let e = entity.clone();
            sharex_ui::controls::IconButton::new(id, key).size(34.0).icon_size(16.0).disabled(!enabled).tooltip(tip).on_click(move |_, _, cx| {
                e.update(cx, |v, cx| v.move_selected(offset, cx));
            })
        };
        // `Border.tool-panel.docked-top-toolbar`: padding 8, border 1,0,1,1, radius 0,0,4,4, column spacing 6.
        let widths = window.use_keyed_state("actions-toolbar-editor-toolbar", cx, |_, _| sharex_ui::layout_round::Measured::default()).read(cx).clone();
        let toolbar = div()
            .docked_top_toolbar(&p)
            .flex()
            // `Grid ColumnSpacing="6"`: each column starts at the widths and spacings before it, rounded.
            .children(widths.row(
                vec![
                    add.into_any_element(),
                    self.text_button("remove", i::TRASH, tr(m::ActionsToolbarEditorWindow_Remove), selected.is_some(), cx, |v, cx| v.remove(cx)).into_any_element(),
                    square("move-up", i::CHEVRON_UP, tr(m::ActionsToolbarEditorWindow_MoveUp), can_up, -1).into_any_element(),
                    square("move-down", i::CHEVRON_DOWN, tr(m::ActionsToolbarEditorWindow_MoveDown), can_down, 1).into_any_element(),
                ],
                6.0,
                sharex_ui::border::scale(),
            ));

        let hover = hsla(p.control_background_hover);
        // `ListBox ActionList`: one tab stop, the arrow keys move the selection.
        let focus = sharex_ui::focus::list_focus("action-list", window, cx);
        let scroll = sharex_ui::focus::keyed_scroll("action-list", window, cx);
        let ring = sharex_ui::focus::keyboard_focused(&focus, window, cx);
        let (view, to) = (cx.entity().downgrade(), scroll.clone());
        let pick = move |n: usize, _: &mut Window, cx: &mut gpui::App| {
            to.scroll_to_item(n);
            let _ = view.update(cx, |v, cx| {
                v.selected = Some(n);
                cx.notify();
            });
        };
        let list_focused = focus.is_focused(window);
        // A `List` of `ListItem`s for screen readers, as Avalonia's `ListBox` is.
        let rows = sharex_ui::a11y::list_box(div().id("action-list"), list.len()).track_scroll(&scroll);
        let current = sharex_ui::focus::keyboard_item(selected, list.len());
        let mut rows = sharex_ui::focus::list_keys(rows, &focus, list.len(), current, sharex_ui::focus::ListKind::Vertical, pick)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .bg(hsla(p.background_main))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .flex()
            .flex_col();
        // `:pointerover` on the `ListBoxItem`, which a held press keeps (#697).
        let count = list.len();
        let pointer = sharex_ui::list_item::pointer("action-list", |k| k.parse().is_ok_and(|i: usize| i < count), window, cx);
        rows = rows.child(sharex_ui::list_item::exit_tracker(&pointer));
        for (index, job) in list.iter().copied().enumerate() {
            let is_selected = selected == Some(index);
            let focus = focus.clone();
            // `Border.action-row`: at least 36 high, padding 8,4, radius 4, inside the item's padding of 2.
            let content = if job == HotkeyType::None {
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(div().flex_1().h(px(1.0)).bg(hsla(p.border)))
                    .child(div().text_size(px(12.0)).font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(tr(m::ActionsToolbarEditorWindow_Separator)))
                    .child(div().flex_1().h(px(1.0)).bg(hsla(p.border)))
            } else {
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(div().w(px(24.0)).flex().items_center().child(icon(crate::menus::job_icon(job), 16.0, p.accent_icon)))
                    .child(div().flex_1().min_w_0().font_weight(FontWeight::NORMAL).whitespace_nowrap().overflow_hidden().text_ellipsis().child(title(job)))
            };
            let a11y = sharex_ui::a11y::OptionA11y::new(title(job), index, is_selected, is_selected && list_focused);
            rows = rows.child(
                // The `ListBoxItem`, padding 2: a press anywhere on it selects, and it is the option screen readers see.
                sharex_ui::list_item::track(sharex_ui::focus::list_item(a11y.apply(div().id(("action-item", index))).p(px(2.0))), index.to_string().into(), &pointer)
                    .map(|d| {
                        let view = cx.entity().downgrade();
                        sharex_ui::focus::select_on_press(d, &focus, index, selected, move |_, cx| {
                            let _ = view.update(cx, |v, cx| {
                                v.selected = Some(index);
                                cx.notify();
                            });
                        })
                    })
                    .child(
                        div()
                            .id(("action-row", index))
                            .min_h(px(36.0))
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(4.0))
                            .flex()
                            .items_center()
                            .when(is_selected || sharex_ui::list_item::is_pointer_over(&index.to_string(), &pointer, window, cx), |d| d.bg(hover))
                            .child(content)
                            .when(ring && current == Some(index), |d| d.relative().child(sharex_ui::combo::focus_ring(&p))),
                    ),
            );
        }
        let list_box = rows.vertical_scroll_bar_inside_border(&scroll, 1.0, cx);

        let footer = div().flex().justify_end().child(
            sharex_ui::a11y::name(text_button_frame("close", ButtonContent::Text, true, &p), tr(m::ActionsToolbarEditorWindow_Close))
                .w(px(88.0))
                .h(px(34.0))
                .flex()
                .items_center()
                .justify_center()
                .child(tr(m::ActionsToolbarEditorWindow_Close))
                .on_click(cx.listener(|v, _, window, cx| v.close(window, cx))),
        );

        let entity = cx.entity();
        div()
            .id("actions-toolbar-editor")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .relative()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .child(div().size_full().px(px(12.0)).pb(px(12.0)).flex().flex_col().gap(px(8.0)).child(toolbar).child(list_box).child(footer))
            .when(self.add_menu.is_some(), |d| {
                d.child(dismiss_layer(sharex_ui::dismiss::Kind::ContextMenu, move |_, cx| {
                    entity.update(cx, |v, cx| {
                        v.add_menu = None;
                        cx.notify();
                    })
                }))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use HotkeyType::*;

    #[test]
    fn the_add_menu_lists_the_categories_in_enum_order() {
        assert_eq!(
            menu_categories(),
            vec![HotkeyCategory::Upload, HotkeyCategory::ScreenCapture, HotkeyCategory::ScreenRecord, HotkeyCategory::Tools, HotkeyCategory::Other]
        );
    }

    #[test]
    fn removing_selects_the_next_item_or_the_last() {
        let mut list = vec![PrintScreen, HotkeyType::None, FileUpload];
        assert_eq!(remove_at(&mut list, 1), Some(1));
        assert_eq!(list, vec![PrintScreen, FileUpload]);
        assert_eq!(remove_at(&mut list, 1), Some(0));
        assert_eq!(remove_at(&mut list, 0), Option::None);
        assert!(list.is_empty());
        assert_eq!(remove_at(&mut list, 0), Option::None);
    }

    #[test]
    fn moving_stops_at_the_ends() {
        let mut list = vec![PrintScreen, HotkeyType::None, FileUpload];
        assert_eq!(move_item(&mut list, 0, -1), Option::None);
        assert_eq!(move_item(&mut list, 2, 1), Option::None);
        assert_eq!(move_item(&mut list, 0, 1), Some(1));
        assert_eq!(list, vec![HotkeyType::None, PrintScreen, FileUpload]);
        assert_eq!(move_item(&mut list, 2, -1), Some(1));
        assert_eq!(list, vec![HotkeyType::None, FileUpload, PrintScreen]);
    }
}
