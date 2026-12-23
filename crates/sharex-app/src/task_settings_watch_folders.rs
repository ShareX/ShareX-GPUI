//! The Watch folders page of the task settings (`TaskSettingsPageBuilder.BuildWatchFoldersPage`) and its editor
//! (`TaskSettingsWindow`'s `WatchFolderEditorOverlay`): Watch folders on or off for the task, and its folders added,
//! edited and removed. Watching them is `watch_folders.rs` (WF-01).

use crate::task_settings::{close_editor, update_editor};
use sharex_ui::border::ScaledBorder;
use sharex_ui::tooltip::TooltipExt as _;
use super::{s, Pages, Target};
use gpui::component::input::InputState;
use gpui::{
    div, point, prelude::FluentBuilder, px, AnyElement, App, AppContext, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, StatefulInteractiveElement, Styled, Window,
};
use sharex_core::watch_folder::WatchFolderSettings;
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr};
use sharex_ui::form::{check_box, compact_button, frame_input, settings_text_box_for};
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::settings::{Card, Page, Row};
use sharex_ui::{accent_gradient, dialog, hsla, icon, Theme};
use std::rc::Rc;
use sharex_ui::text_undo::SetText as _;

/// The page's own state: the selected folder and the open editor.
#[derive(Default)]
pub(super) struct WatchFoldersState {
    selected: Option<usize>,
    editor: Option<Editor>,
}

impl crate::task_settings::ListEditorState for WatchFoldersState {
    type Editor = Editor;
    fn editor_mut(&mut self) -> &mut Option<Editor> {
        &mut self.editor
    }
}

impl WatchFoldersState {
    pub(super) fn new() -> Self {
        Self::default()
    }
}

/// The editor: the folder at `index`, or a new one.
pub(crate) struct Editor {
    index: Option<usize>,
    path: Entity<InputState>,
    filter: Entity<InputState>,
    include_subdirectories: bool,
    move_to_screenshots: bool,
    focus: FocusHandle,
}

/// The target's own folders (`_settings.WatchFolderList`): watch folders aren't a section a hotkey takes from the
/// defaults.
fn folders(t: Target, cx: &App) -> Vec<WatchFolderSettings> {
    t.raw(cx).watch_folder_list.clone()
}

fn update_folders(t: Target, cx: &mut App, f: impl FnOnce(&mut Vec<WatchFolderSettings>)) {
    t.update(cx, |task, _| f(&mut task.watch_folder_list));
    crate::watch_folders::sync(cx);
    cx.refresh_windows();
}

/// `WatchFolderTitle`: "folder — filter — Include subfolders: Yes".
fn title(folder: &WatchFolderSettings) -> String {
    let sub = if folder.include_subdirectories { tr(m::TaskSettingsWindow_Yes) } else { tr(m::TaskSettingsWindow_No) };
    tr(m::TaskSettingsWindow_WatchFolderSummary).replace("{0}", &folder.folder_path).replace("{1}", &folder.filter).replace("{2}", sub)
}

/// `ShowWatchFolderEditor`: the path gets the focus with its text selected.
fn open_editor(state: &Entity<WatchFoldersState>, t: Target, index: Option<usize>, window: &mut Window, cx: &mut App) {
    let values = index.and_then(|i| folders(t, cx).get(i).cloned()).unwrap_or_default();
    let field = |value: &str, window: &mut Window, cx: &mut App| cx.new(|cx| InputState::new(window, cx).default_value(value.to_string()));
    let editor = Editor {
        index,
        path: field(&values.folder_path, window, cx),
        filter: field(&values.filter, window, cx),
        include_subdirectories: values.include_subdirectories,
        move_to_screenshots: values.move_files_to_screenshots_folder,
        focus: cx.focus_handle(),
    };
    let path = editor.path.clone();
    state.update(cx, |s, cx| {
        s.editor = Some(editor);
        cx.notify();
    });
    path.update(cx, |s, cx| {
        s.focus(window, cx);
        s.select_all(window, cx);
    });
    cx.refresh_windows();
}

/// `OnSaveWatchFolderEditorClick`: a new folder is added and selected.
fn save_editor(state: &Entity<WatchFoldersState>, t: Target, cx: &mut App) {
    let Some(editor) = state.read(cx).editor.as_ref() else { return };
    let index = editor.index;
    let folder_path = editor.path.read(cx).value().to_string();
    let filter = editor.filter.read(cx).value().to_string();
    let (include_subdirectories, move_to_screenshots) = (editor.include_subdirectories, editor.move_to_screenshots);
    let mut selected = index;
    update_folders(t, cx, |list| {
        let folder = match index.and_then(|i| list.get_mut(i)) {
            Some(existing) => existing,
            None => {
                list.push(WatchFolderSettings::default());
                selected = Some(list.len() - 1);
                list.last_mut().expect("just pushed")
            }
        };
        folder.folder_path = folder_path;
        folder.filter = filter;
        folder.include_subdirectories = include_subdirectories;
        folder.move_files_to_screenshots_folder = move_to_screenshots;
    });
    state.update(cx, |s, cx| {
        s.selected = selected;
        s.editor = None;
        cx.notify();
    });
    cx.refresh_windows();
}

/// `OnBrowseWatchFolderClick`: a folder picked from the folder picker goes into the path box.
fn browse(state: &Entity<WatchFoldersState>, window: &mut Window, cx: &mut App) {
    let Some(path_input) = state.read(cx).editor.as_ref().map(|e| e.path.clone()) else { return };
    let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::folder().title(tr(m::TaskSettingsWindow_ChooseWatchFolder)), cx);
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(paths))) = receiver.await
            && let Some(path) = paths.into_iter().next()
        {
            let _ = handle.update(cx, |_, window, cx| {
                path_input.set_text(path.to_string_lossy().into_owned(), window, cx);
                cx.refresh_windows();
            });
        }
    })
    .detach();
}

impl Pages {
    pub(super) fn watch_folders_page(&self, state: &Entity<WatchFoldersState>) -> Page {
        let t = self.t;
        let enabled = Row::check(tr(m::TaskSettingsWindow_WatchFoldersAndUploadNewlyCreatedFiles), move |cx| t.raw(cx).watch_folder_enabled, move |v, cx| {
            t.update(cx, |task, _| task.watch_folder_enabled = v);
            // `UpdateWatchFolderState` for each folder.
            crate::watch_folders::sync(cx);
        });
        let list_state = state.clone();
        let list_row = Row::Custom(Rc::new(move |window, cx| list(t, &list_state, window, cx)));
        let buttons_state = state.clone();
        let buttons_row = Row::Custom(Rc::new(move |_, cx| buttons(t, &buttons_state, cx)));
        Page {
            id: "watch-folders",
            level: 0,
            icon: i::FOLDER_SEARCH,
            title: s(m::TaskSettingsWindow_WatchFolders),
            cards: vec![Card::new(s(m::TaskSettingsWindow_WatchFolders), vec![enabled, list_row, buttons_row.search_text([m::TaskSettingsWindow_AddWithEllipsis, m::TaskSettingsWindow_EditWithEllipsis, m::TaskSettingsWindow_Remove].map(tr))])],
        }
    }
}

/// The list (`ListBox.settings-list`, MinHeight 230) of the folders' titles; a press selects one. With the editor
/// open, the editor over the window.
fn list(t: Target, state: &Entity<WatchFoldersState>, window: &mut Window, cx: &mut App) -> AnyElement {
    let items = folders(t, cx);
    let selected = state.read(cx).selected.filter(|&i| i < items.len());
    let p = Theme::get(cx).palette.clone();
    let hover = hsla(p.control_background_hover);
    let scroll = sharex_ui::focus::keyed_scroll("task-watch-folders-list", window, cx);
    // One tab stop: Up, Down, Home and End move the selection.
    let focus = sharex_ui::focus::list_focus("task-watch-folders-list", window, cx);
    let ring = sharex_ui::focus::keyboard_focused(&focus, window, cx);
    let current = sharex_ui::focus::keyboard_item(selected, items.len());
    let select: Rc<dyn Fn(usize, &mut Window, &mut App)> = Rc::new({
        let (state, scroll) = (state.clone(), scroll.clone());
        move |index, _, cx| {
            scroll.scroll_to_item(index);
            state.update(cx, |s, cx| {
                s.selected = Some(index);
                cx.notify();
            });
            cx.refresh_windows();
        }
    });
    let list = sharex_ui::a11y::list_box(div().id("task-watch-folders-list"), items.len());
    let mut list = sharex_ui::focus::list_keys(list, &focus, items.len(), current, sharex_ui::focus::ListKind::Vertical, {
        let select = select.clone();
        move |index, window, cx| select(index, window, cx)
    })
        .min_h(px(230.0))
        .max_h(px(320.0))
        .overflow_y_scroll()
        .track_scroll(&scroll)
        .py(px(3.0))
        .rounded(px(4.0))
        .scaled_border(1.0)
        .border_color(hsla(p.border))
        .bg(hsla(p.background_main))
        .flex()
        .flex_col();
    for (index, folder) in items.iter().enumerate() {
        let is_selected = selected == Some(index);
        let text = title(folder);
        let (select, focus) = (select.clone(), focus.clone());
        list = list.child(
            sharex_ui::a11y::OptionA11y::new(text.clone(), index, is_selected, focus.is_focused(window) && current == Some(index))
                .apply(div().id(("task-watch-folder", index)))
                .mx(px(2.0))
                .my(px(1.0))
                .px(px(10.0))
                // The item's text in SemiBold, 1px above the middle (measured).
                .pt(px(5.0))
                .pb(px(7.0))
                .rounded(px(4.0))
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(hsla(if is_selected { p.accent_foreground } else { p.text }))
                .when(is_selected, |d| d.bg(accent_gradient(&p)))
                .when(!is_selected, |d| d.hover(move |s| s.bg(hover)))
                .child(text)
                .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                    sharex_ui::focus::list_clicked(&focus, index, current, window, cx);
                    select(index, window, cx);
                })
                .relative()
                .when(ring && current == Some(index), |d| d.child(sharex_ui::combo::focus_ring(&p))),
        );
    }
    let list = list.vertical_scroll_bar_inside_border(&scroll, 1.0, cx);
    let overlay = state.read(cx).editor.is_some().then(|| editor_overlay(t, state, window, cx));
    div().w_full().child(list).children(overlay).into_any_element()
}

/// Add..., Edit... and Remove (`ButtonRow`).
fn buttons(t: Target, state: &Entity<WatchFoldersState>, cx: &mut App) -> AnyElement {
    let p = Theme::get(cx).palette.clone();
    let (add, edit, remove) = (state.clone(), state.clone(), state.clone());
    div()
        .mt(px(4.0))
        // The card ends 4px lower than after other rows (measured).
        .mb(px(4.0))
        .flex()
        .gap(px(6.0))
        .child(compact_button("task-watch-folder-add", tr(m::TaskSettingsWindow_AddWithEllipsis), true, &p, move |window, cx| open_editor(&add, t, None, window, cx)))
        .child(compact_button("task-watch-folder-edit", tr(m::TaskSettingsWindow_EditWithEllipsis), true, &p, move |window, cx| {
            if let Some(index) = edit.read(cx).selected.filter(|&i| i < folders(t, cx).len()) {
                open_editor(&edit, t, Some(index), window, cx);
            }
        }))
        .child(compact_button("task-watch-folder-remove", tr(m::TaskSettingsWindow_Remove), true, &p, move |_, cx| {
            let Some(index) = remove.read(cx).selected else { return };
            update_folders(t, cx, |list| {
                if index < list.len() {
                    list.remove(index);
                }
            });
            remove.update(cx, |s, cx| {
                s.selected = None;
                cx.notify();
            });
        }))
        .into_any_element()
}

fn label(text: &'static str, cx: &App) -> gpui::Div {
    let p = &Theme::get(cx).palette;
    div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(text)
}

/// `WatchFolderEditorOverlay`: the modal scrim over the whole window, with the 600px editor in its middle.
fn editor_overlay(t: Target, state: &Entity<WatchFoldersState>, window: &mut Window, cx: &mut App) -> AnyElement {
    let theme = Theme::get(cx).clone();
    let p = theme.palette.clone();
    let editor = state.read(cx).editor.as_ref().expect("the editor is open");
    let title = if editor.index.is_some() { tr(m::TaskSettingsWindow_EditWatchFolder) } else { tr(m::TaskSettingsWindow_AddWatchFolder) };
    let (include, move_to) = (editor.include_subdirectories, editor.move_to_screenshots);
    let (path, filter, focus) = (editor.path.clone(), editor.filter.clone(), editor.focus.clone());

    let header = div().flex().items_center().gap(px(9.0)).child(icon(i::FOLDER_SEARCH, 21.0, p.accent_icon)).child(
        div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .child(div().text_size(px(19.0)).font_weight(FontWeight::SEMIBOLD).text_color(hsla(p.text)).child(title))
            .child(sharex_ui::form::hint(tr(m::TaskSettingsWindow_UploadFilesWhenTheyAreCreatedInThisFolder), &p).my(px(4.0)).font_weight(FontWeight::NORMAL)),
    );
    let browse_state = state.clone();
    let path_field = div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(label(tr(m::TaskSettingsWindow_FolderPath), cx))
        .child(
            div()
                .flex()
                .gap(px(6.0))
                .child(settings_text_box_for(&gpui::Focusable::focus_handle(&path, cx), true, &p, &theme.density).flex_1().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(frame_input(&path), tr(m::TaskSettingsWindow_FolderPath)), &path)))
                .child(
                    sharex_ui::a11y::name(sharex_ui::controls::button_frame("task-watch-folder-browse", &p, false, false), tr(m::TaskSettingsWindow_BrowseWithEllipsis))
                        .button_tip(tr(m::TaskSettingsWindow_BrowseWithEllipsis))
                        .size(px(32.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(i::FOLDER, 15.0, p.text))
                        .on_click(move |_, window, cx| browse(&browse_state, window, cx)),
                ),
        );
    let filter_field = div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(label(tr(m::TaskSettingsWindow_Filter), cx))
        .child(settings_text_box_for(&gpui::Focusable::focus_handle(&filter, cx), true, &p, &theme.density).w_full().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(frame_input(&filter), tr(m::TaskSettingsWindow_Filter)), &filter)))
        .child(sharex_ui::form::hint(tr(m::TaskSettingsWindow_ExamplePng), &p).my(px(4.0)).font_weight(FontWeight::NORMAL));
    let (include_state, move_state) = (state.clone(), state.clone());
    let checks = div()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(check_box("task-watch-folder-subdirectories", tr(m::TaskSettingsWindow_IncludeSubdirectories), include, true, &p, move |on, _, cx| {
            update_editor(&include_state, cx, |e| e.include_subdirectories = on);
        }))
        .child(check_box("task-watch-folder-move", tr(m::TaskSettingsWindow_MoveFileToScreenshotsFolder), move_to, true, &p, move |on, _, cx| {
            update_editor(&move_state, cx, |e| e.move_to_screenshots = on);
        }));
    let body_scroll = sharex_ui::focus::keyed_scroll("task-watch-folder-editor-body", window, cx);
    let body = div()
        .id("task-watch-folder-editor-body")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&body_scroll)
        .pr(px(4.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(path_field)
        .child(filter_field)
        .child(checks)
        .vertical_scroll_bar(&body_scroll, cx);
    let (save_state, cancel_state) = (state.clone(), state.clone());
    let footer = div()
        .mt(px(4.0))
        .flex()
        .justify_end()
        .gap(px(8.0))
        .child(compact_button("task-watch-folder-save", tr(m::TaskSettingsWindow_Save), true, &p, move |_, cx| save_editor(&save_state, t, cx)).min_w(px(84.0)))
        .child(compact_button("task-watch-folder-cancel", tr(m::TaskSettingsWindow_Cancel), true, &p, move |_, cx| close_editor(&cancel_state, cx)).min_w(px(84.0)));
    let key_state = state.clone();
    let panel = div()
        .id("task-watch-folder-editor")
        .track_focus(&focus)
        // Drawn deferred, as the action editor's panel is: without a size here its check box labels paint at the
        // default 16 instead of the page's 13.
        .text_size(px(13.0))
        .w(px(600.0))
        .max_h(px(480.0))
        .p(px(16.0))
        .pb(px(20.0))
        .bg(hsla(p.background_panel))
        .scaled_border(1.0)
        .border_color(hsla(p.border))
        .rounded(px(8.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        // Escape cancels the editor rather than closing the window (`OnWindowKeyDown`).
        .on_key_down(move |e: &KeyDownEvent, _, cx| {
            if e.keystroke.key == "escape" {
                close_editor(&key_state, cx);
                cx.stop_propagation();
            }
        })
        .child(header)
        .child(body)
        .child(footer);
    let dismiss_state = state.clone();
    let size = window.viewport_size();
    gpui::deferred(
        gpui::anchored()
            .position_mode(gpui::AnchoredPositionMode::Window)
            .position(point(px(0.0), px(0.0)))
            .child(div().w(size.width).h(size.height).relative().child(dialog::modal(panel, &p, move |_, cx| close_editor(&dismiss_state, cx)))),
    )
    .with_priority(5)
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_follow_the_summary_format() {
        let f = WatchFolderSettings { folder_path: "C:\\in".into(), filter: "*.png".into(), include_subdirectories: true, ..Default::default() };
        assert_eq!(title(&f), "C:\\in — *.png — Include subfolders: Yes");
    }
}
