//! The History window's in-window dialogs (`ModalOverlay`): statistics, import folder, settings, edit item and
//! the prompts (edit tag, rename file, delete).

use sharex_core::files::{file_name, file_stem};
use sharex_ui::border::ScaledBorder;
use crate::history_window::{HistoryView, WindowSettings};
use sharex_core::settings::history::ImageHistoryThumbnailHeaderPosition as HeaderPosition;
use crate::widgets::{by_value, text_box, text_button};
use crate::{is_image, is_text};
use chrono::{DateTime, Local};
use gpui::component::Sizable as _;
use gpui::component::input::{InputState, Textarea, TextareaState};
use gpui::{div, prelude::FluentBuilder, px, AnyElement, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window};
use sharex_history::{History, HistoryItem};
use sharex_l10n::{history as s, tr};
use sharex_ui::form::{check_box, toggle_switch};
use sharex_ui::text_undo::SetText as _;

/// The frame padding of a `TextBox.dialog-multiline` (the global `TextBox` padding 8,6) around a textarea sized
/// `Size::Size(16)`, whose own editor padding is 8,2 around 14px text.
const DIALOG_TEXT_FRAME_PX: f32 = 0.0;
const DIALOG_TEXT_FRAME_PY: f32 = 4.0;
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::text_area::{text_area_box, VerticalContent};
use sharex_ui::{hsla, Theme};
use std::rc::Rc;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

pub(crate) enum PromptAction {
    EditTag(i64),
    Rename(i64),
    Delete { ids: Vec<i64>, files: bool },
    OpenFile(String),
}

pub(crate) struct ImageSettingsForm {
    pub width: Entity<InputState>,
    pub height: Entity<InputState>,
    pub batch: Entity<InputState>,
    pub header: HeaderPosition,
    pub header_open: bool,
    pub auto_load: bool,
    pub filter_missing: bool,
    pub image_only: bool,
    pub remember_search: bool,
    pub remember_window: bool,
}

pub(crate) enum Modal {
    Stats(Entity<TextareaState>),
    Import { folder: Entity<InputState>, images_only: bool, skip_duplicates: bool, status: String, busy: bool },
    Settings { remember_search: bool, remember_window: bool, preview_below: bool },
    ImageSettings(Box<ImageSettingsForm>),
    Edit { id: i64, date: String, fields: Vec<Entity<InputState>>, tags: Entity<TextareaState> },
    Prompt { title: String, message: String, confirm: &'static str, input: Option<Entity<InputState>>, action: PromptAction },
}

impl HistoryView {
    pub(crate) fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.modal = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn show_modal(&mut self, modal: Modal, cx: &mut Context<Self>) {
        self.popup = None;
        self.cancel_marquee(cx);
        self.modal = Some(modal);
        cx.notify();
    }

    pub(crate) fn show_stats(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // `TextWrapping="NoWrap"`, as the tags box: long lines scroll sideways.
        let state = cx.new(|cx| sharex_ui::scroll_bar::text_area(TextareaState::new(window, cx).soft_wrap(false).default_value(tr(s::HistoryWindow_CalculatingStatistics))));
        let items = self.items.clone();
        let task = sharex_ui::large_stack::spawn("history-output-stats", move || sharex_history::stats::output_stats(&items));
        let handle = self.window_handle;
        let target = state.clone();
        cx.spawn(async move |_, cx| {
            let text = task.await.unwrap_or_else(|e| {
                log::error!("{e}");
                e.to_string()
            });
            let _ = cx.update(|cx| handle.update(cx, |_, window, cx| target.set_text(text, window, cx)));
        })
        .detach();
        self.show_modal(Modal::Stats(state), cx);
    }

    pub(crate) fn show_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folder = cx.new(|cx| InputState::new(window, cx));
        self.show_modal(Modal::Import { folder, images_only: false, skip_duplicates: true, status: String::new(), busy: false }, cx);
    }

    pub(crate) fn show_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.grid.is_some() {
            let s = self.image_settings();
            let number = |v: i32, window: &mut Window, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx).default_value(v.to_string()));
            let form = ImageSettingsForm {
                width: number(s.thumbnail_size.width, window, cx),
                height: number(s.thumbnail_size.height, window, cx),
                batch: number(s.max_item_count, window, cx),
                header: s.thumbnail_header_position,
                header_open: false,
                auto_load: s.auto_load_more_items,
                filter_missing: s.filter_missing_files,
                image_only: s.image_only,
                remember_search: self.settings.remember_search_text,
                remember_window: self.settings.remember_window_state,
            };
            self.show_modal(Modal::ImageSettings(Box::new(form)), cx);
            return;
        }
        let (remember_search, remember_window) = (self.settings.remember_search_text, self.settings.remember_window_state);
        self.show_modal(Modal::Settings { remember_search, remember_window, preview_below: self.preview_below }, cx);
    }

    fn prompt(&mut self, title: &str, message: &str, confirm: &'static str, input: Option<String>, action: PromptAction, window: &mut Window, cx: &mut Context<Self>) {
        let input = input.map(|text| {
            let state = cx.new(|cx| InputState::new(window, cx).default_value(text));
            state.update(cx, |s, cx| {
                s.focus(window, cx);
                s.select_all(window, cx);
            });
            state
        });
        self.show_modal(Modal::Prompt { title: title.into(), message: message.into(), confirm, input, action }, cx);
    }

    pub(crate) fn edit_tag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.primary_item() else { return };
        let (id, tag) = (item.id, item.tag().unwrap_or_default().to_string());
        self.prompt(tr(s::HistoryWindow_EditTag), tr(s::HistoryWindow_EnterTagForHistoryItem), tr(s::HistoryWindows_Save), Some(tag), PromptAction::EditTag(id), window, cx);
    }

    pub(crate) fn rename_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.primary_item() else { return };
        if item.file_path.trim().is_empty() {
            return;
        }
        let (id, name) = (item.id, file_stem(&item.file_path));
        self.prompt(tr(s::HistoryWindow_RenameFile), tr(s::HistoryWindow_EnterNewFileName), tr(s::HistoryWindow_Rename), Some(name), PromptAction::Rename(id), window, cx);
    }

    pub(crate) fn confirm_delete(&mut self, files: bool, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<i64> = self.selected_items().iter().map(|i| i.id).collect();
        if ids.is_empty() {
            return;
        }
        let noun = match (ids.len() == 1, files) {
            (true, true) => tr(s::HistoryWindow_ThisFile).to_string(),
            (true, false) => tr(s::HistoryWindow_ThisItem).to_string(),
            (false, true) => crate::format_count(tr(s::HistoryWindow_TheseFilesFormat), ids.len()),
            (false, false) => crate::format_count(tr(s::HistoryWindow_TheseItemsFormat), ids.len()),
        };
        let title = if files { tr(s::HistoryWindow_DeleteFiles) } else { tr(s::HistoryWindow_DeleteHistoryItems) };
        let message = tr(s::HistoryWindow_ConfirmDeleteFormat).replace("{0}", &noun);
        self.prompt(title, &message, tr(s::HistoryWindow_Delete), None, PromptAction::Delete { ids, files }, window, cx);
    }

    pub(crate) fn edit_item(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.primary_item().cloned() else { return };
        let values = [&item.file_name, &item.file_path, &item.kind, &item.host, &item.url, &item.thumbnail_url, &item.deletion_url, &item.shortened_url];
        let fields = values.iter().map(|v| {
            let v = (*v).clone();
            cx.new(|cx| InputState::new(window, cx).default_value(v))
        });
        let fields: Vec<_> = fields.collect();
        let tags_text = item.tags.iter().map(|(k, v)| format!("{k}={}", v.as_deref().unwrap_or_default())).collect::<Vec<_>>().join("\n");
        let tags = cx.new(|cx| sharex_ui::scroll_bar::text_area(TextareaState::new(window, cx).soft_wrap(false).default_value(tags_text)));
        let date = item.date_time.map(|d| sharex_core::locale::date_time(&d.with_timezone(&Local).naive_local())).unwrap_or_default();
        self.show_modal(Modal::Edit { id: item.id, date, fields, tags }, cx);
    }

    fn confirm_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::Prompt { input, action, .. }) = self.modal.take() else { return };
        let text = input.map(|i| i.read(cx).value().to_string()).unwrap_or_default();
        match action {
            PromptAction::EditTag(id) => {
                if let Some(mut item) = self.item_by_id(id).cloned() {
                    item.set_tag(&text);
                    self.save_item(item, cx);
                }
            }
            PromptAction::Rename(id) => {
                if let Some(mut item) = self.item_by_id(id).cloned() {
                    let old = file_stem(&item.file_path);
                    let mut name = text.trim().to_string();
                    if !name.is_empty() && !name.eq_ignore_ascii_case(&old) {
                        if let Some(ext) = Path::new(&item.file_path).extension() {
                            name = format!("{name}.{}", ext.to_string_lossy());
                        }
                        let new_path = Path::new(&item.file_path).with_file_name(&name);
                        // `FileHelpers.RenameFile`: `File.Move`, which fails instead of replacing a file of that name,
                        // and the error box when it fails.
                        match sharex_core::sys::rename_no_replace(Path::new(&item.file_path), &new_path) {
                            Ok(()) => {
                                item.file_name = name;
                                item.file_path = new_path.to_string_lossy().into_owned();
                                self.save_item(item, cx);
                            }
                            Err(e) => {
                                log::error!("cannot rename {}: {e}", item.file_path);
                                sharex_ui::message_box::show_over_active(rename_error_box(&e), |_, _, _| {}, cx);
                            }
                        }
                    }
                }
            }
            PromptAction::Delete { ids, files } => self.delete_items(ids, files, cx),
            PromptAction::OpenFile(path) => sharex_core::shell::open_path(Path::new(&path)),
        }
        self.close_modal(window, cx);
    }

    fn save_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::Edit { id, fields, tags, .. }) = self.modal.take() else { return };
        let Some(mut item) = self.item_by_id(id).cloned() else {
            // Gone from the history meanwhile (reloaded with F5): the dialog still closes.
            return self.close_modal(window, cx);
        };
        let v: Vec<String> = fields.iter().map(|f| f.read(cx).value().to_string()).collect();
        item.file_name = v[0].clone();
        item.file_path = v[1].clone();
        item.kind = v[2].clone();
        item.host = v[3].clone();
        item.url = v[4].clone();
        item.thumbnail_url = v[5].clone();
        item.deletion_url = v[6].clone();
        item.shortened_url = v[7].clone();
        item.tags = parse_tags(&tags.read(cx).value());
        self.save_item(item, cx);
        self.close_modal(window, cx);
    }

    fn start_import(&mut self, cx: &mut Context<Self>) {
        let Some(Modal::Import { folder, images_only, skip_duplicates, status, busy }) = &mut self.modal else { return };
        let path = PathBuf::from(folder.read(cx).value().trim());
        if !path.is_dir() {
            *status = tr(s::HistoryWindow_SelectedFolderDoesNotExist).into();
            cx.notify();
            return;
        }
        *busy = true;
        *status = tr(s::HistoryWindow_ImportingFiles).into();
        let existing: HashSet<String> =
            if *skip_duplicates { self.items.iter().filter(|i| !i.file_path.trim().is_empty()).map(|i| i.file_path.to_lowercase()).collect() } else { HashSet::new() };
        let images_only = *images_only;
        let db = self.db_path.clone();
        // The dialog can be closed, and opened again, while the files are read: the result is this one's.
        let dialog = folder.entity_id();
        let task = sharex_ui::large_stack::spawn_fallible("history-import-folder", move || import_folder(&db, &path, images_only, &existing));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let imported = result.as_ref().map(|n| *n).unwrap_or(0);
                if let Err(e) = &result {
                    log::error!("importing a folder into the history failed: {e:#}");
                }
                match (&mut this.modal, &result) {
                    (Some(Modal::Import { folder, status, busy, .. }), result) if folder.entity_id() == dialog => {
                        *busy = false;
                        *status = match result {
                            Ok(n) => crate::format_count(tr(s::HistoryWindow_SuccessfullyImportedFilesFormat), *n),
                            Err(e) => format!("{e:#}"),
                        };
                    }
                    // Nothing shows the status any more.
                    (_, Err(e)) => crate::history_window::show_errors(&[format!("{e:#}")], cx),
                    _ => {}
                }
                if imported > 0 {
                    this.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn browse_import_folder(&mut self, cx: &mut Context<Self>) {
        let receiver = sharex_ui::open_dialog::prompt_for_paths(
            sharex_ui::open_dialog::OpenOptions::folder().title(tr(if self.grid.is_some() { s::ImageHistoryWindow_SelectFolderToImport } else { s::HistoryWindow_SelectFolderToImport })),
            cx,
        );
        let handle = self.window_handle;
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                if let Some(path) = paths.into_iter().next() {
                    let _ = cx.update(|cx| {
                        handle.update(cx, |_, window, cx| {
                            let _ = this.update(cx, |this, cx| {
                                if let Some(Modal::Import { folder, .. }) = &this.modal {
                                    let folder = folder.clone();
                                    this.set_input(&folder, &path.to_string_lossy(), window, cx);
                                }
                            });
                        })
                    });
                }
            }
        })
        .detach();
    }

    pub(crate) fn render_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let edit_scroll = sharex_ui::focus::keyed_scroll("edit-scroll", window, cx);
        let p = Theme::get(cx).palette.clone();
        let heading = |text: &str| div().text_size(px(15.0)).text_color(hsla(p.text)).child(SharedString::from(text.to_string()));
        let buttons = || div().flex().justify_end().gap(px(8.0));
        let (width, body): (f32, AnyElement) = match self.modal.as_ref() {
            None => return div().into_any_element(),
            Some(Modal::ImageSettings(_)) => (480.0, self.image_settings_body(window, cx)),
            Some(Modal::Stats(state)) => (
                640.0,
                div()
                    .h(px(504.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(heading(tr(s::HistoryWindows_History_statistics)))
                    .child(text_area_box(state, VerticalContent::Top, gpui::component::Size::Size(px(16.0)), false, true, &p, sharex_ui::text_menu::textarea(Textarea::new(state).appearance(false).readonly(true).with_size(gpui::component::Size::Size(px(16.0))).h_full(), state), cx).flex_1().min_h_0().px(px(DIALOG_TEXT_FRAME_PX)).py(px(DIALOG_TEXT_FRAME_PY)))
                    .child(buttons().child(text_button("stats-close", tr(s::HistoryWindows_Close), true, &p).on_click(cx.listener(|this, _, w, cx| this.close_modal(w, cx)))))
                    .into_any_element(),
            ),
            Some(Modal::Import { folder, images_only, skip_duplicates, status, busy }) => {
                let can_import = !*busy && !folder.read(cx).value().trim().is_empty();
                (
                    540.0,
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .child(heading(tr(s::HistoryWindows_Import_folder)))
                        .child(
                            div()
                                .flex()
                                .gap(px(8.0))
                                .child(sharex_ui::fields::text_box_for(&gpui::Focusable::focus_handle(folder, cx), true, &p).flex_1().child(div().flex_1().relative().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(crate::widgets::input(folder), tr(s::HistoryWindows_Folder_path)), folder)).children(crate::widgets::watermark(folder, tr(s::HistoryWindows_Folder_path), 0.0, cx))))
                                .child(text_button("browse", tr(s::HistoryWindows_Browse), true, &p).on_click(cx.listener(|this, _, _, cx| this.browse_import_folder(cx)))),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(8.0))
                                // Plain `CheckBox`es with string content, in Inter SemiBold (#575), left aligned as Fluent's
                                // are, with no margin: one every 40px, as measured.
                                .child(check_box("images-only", tr(s::HistoryWindows_Only_import_image_files), *images_only, true, &p, by_value(cx, |this, v: bool, _, cx| {
                                    if let Some(Modal::Import { images_only, .. }) = &mut this.modal {
                                        *images_only = v;
                                    }
                                    cx.notify();
                                })).font_weight(FontWeight::SEMIBOLD).self_start().my(px(0.0)))
                                .child(check_box("skip-duplicates", tr(s::HistoryWindows_Skip_duplicate_files), *skip_duplicates, true, &p, by_value(cx, |this, v: bool, _, cx| {
                                    if let Some(Modal::Import { skip_duplicates, .. }) = &mut this.modal {
                                        *skip_duplicates = v;
                                    }
                                    cx.notify();
                                })).font_weight(FontWeight::SEMIBOLD).self_start().my(px(0.0))),
                        )
                        .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(sharex_ui::line_text::wrapping(status.clone())))
                        .child(
                            buttons()
                                .child(text_button("import-confirm", tr(s::HistoryWindows_Import), can_import, &p).when(can_import, |b| b.on_click(cx.listener(|this, _, _, cx| this.start_import(cx)))))
                                .child(text_button("import-cancel", tr(s::HistoryWindows_Cancel), true, &p).on_click(cx.listener(|this, _, w, cx| this.close_modal(w, cx)))),
                        )
                        .into_any_element(),
                )
            }
            Some(Modal::Settings { remember_search, remember_window, preview_below }) => (
                440.0,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(heading(tr(s::HistoryWindows_History_settings)))
                    .child(toggle_switch("remember-search", tr(s::HistoryWindows_Remember_search_text), *remember_search, &p, by_value(cx, |this, v: bool, _, cx| {
                        if let Some(Modal::Settings { remember_search, .. }) = &mut this.modal {
                            *remember_search = v;
                        }
                        cx.notify();
                    })))
                    .child(toggle_switch("remember-window", tr(s::HistoryWindows_Remember_window_size_and_position), *remember_window, &p, by_value(cx, |this, v: bool, _, cx| {
                        if let Some(Modal::Settings { remember_window, .. }) = &mut this.modal {
                            *remember_window = v;
                        }
                        cx.notify();
                    })))
                    // Rust only (D246): the preview below the list, for a window taller than it is wide.
                    .child(toggle_switch("preview-below", tr(s::HistoryWindows_Show_preview_below_list), *preview_below, &p, by_value(cx, |this, v: bool, _, cx| {
                        if let Some(Modal::Settings { preview_below, .. }) = &mut this.modal {
                            *preview_below = v;
                        }
                        cx.notify();
                    })))
                    .child(buttons().child(text_button("settings-done", tr(s::HistoryWindows_Done), true, &p).on_click(cx.listener(|this, _, w, cx| {
                        if let Some(Modal::Settings { remember_search, remember_window, preview_below }) = this.modal {
                            this.preview_below = preview_below;
                            this.settings.remember_search_text = remember_search;
                            this.settings.remember_window_state = remember_window;
                            this.settings.search_text = if remember_search { this.search_text(cx) } else { String::new() };
                        }
                        this.save_settings(w, cx);
                        this.close_modal(w, cx);
                    }))))
                    .into_any_element(),
            ),
            Some(Modal::Edit { date, fields, tags, .. }) => {
                let labels = [
                    tr(s::HistoryWindows_File_name),
                    tr(s::HistoryWindows_File_path),
                    tr(s::HistoryWindows_Type),
                    tr(s::HistoryWindows_Host),
                    tr(s::HistoryWindows_URL),
                    tr(s::HistoryWindows_Thumbnail_URL),
                    tr(s::HistoryWindows_Deletion_URL),
                    tr(s::HistoryWindows_Shortened_URL),
                ];
                let row = |label: &str, control: AnyElement| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(div().w(px(120.0)).flex_none().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(SharedString::from(label.to_string())))
                        .child(div().flex_1().child(control))
                };
                let mut grid = div().flex().flex_col().gap(px(8.0));
                for (i, field) in fields.iter().enumerate() {
                    grid = grid.child(row(labels[i], sharex_ui::fields::text_box_for(&gpui::Focusable::focus_handle(field, cx), true, &p).child(div().flex_1().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(crate::widgets::input(field), labels[i]), field))).into_any_element()));
                    if i == 1 {
                        // The date is read-only.
                        grid = grid.child(row(tr(s::HistoryWindows_Date), text_box(&p).text_color(hsla(p.text_secondary)).child(date.clone()).into_any_element()));
                    }
                }
                grid = grid.child(
                    div()
                        .flex()
                        .gap(px(10.0))
                        .child(div().w(px(120.0)).flex_none().pt(px(8.0)).font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(tr(s::HistoryWindows_Tags)))
                        .child(
                            text_area_box(tags, VerticalContent::Top, gpui::component::Size::Size(px(16.0)), false, true, &p, sharex_ui::text_menu::textarea(Textarea::new(tags).appearance(false).aria_label(tr(s::HistoryWindows_Tags)).with_size(gpui::component::Size::Size(px(16.0))).h_full(), tags), cx)
                                .relative()
                                .flex_1()
                                .h(px(110.0))
                                .px(px(DIALOG_TEXT_FRAME_PX))
                                .py(px(DIALOG_TEXT_FRAME_PY))
                                // The `TextBox` padding 8,6 comes before the text and the watermark.
                                .children(crate::widgets::textarea_watermark(tags, tr(s::HistoryWindows_One_key_value_pair_per_line), 8.0, 6.0, cx)),
                        ),
                );
                (
                    700.0,
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .child(heading(tr(s::HistoryWindows_Edit_history_item)))
                        .child(sharex_ui::focus::scroll_viewer(div(), &edit_scroll).id("edit-scroll").max_h(px(520.0)).overflow_y_scroll().track_scroll(&edit_scroll).pr(px(8.0)).child(grid).vertical_scroll_bar(&edit_scroll, cx))
                        .child(
                            buttons()
                                .child(text_button("edit-save", tr(s::HistoryWindows_Save), true, &p).on_click(cx.listener(|this, _, w, cx| this.save_edit(w, cx))))
                                .child(text_button("edit-cancel", tr(s::HistoryWindows_Cancel), true, &p).on_click(cx.listener(|this, _, w, cx| this.close_modal(w, cx)))),
                        )
                        .into_any_element(),
                )
            }
            Some(Modal::Prompt { title, message, confirm, input, .. }) => (
                480.0,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(heading(title))
                    .child(div().font_weight(FontWeight::NORMAL).child(sharex_ui::line_text::wrapping(message.clone())))
                    .children(input.as_ref().map(|i| sharex_ui::fields::text_box_for(&gpui::Focusable::focus_handle(i, cx), true, &p).child(div().flex_1().child(sharex_ui::text_menu::input(crate::widgets::input(i), i)))))
                    .child(
                        buttons()
                            .child(text_button("prompt-confirm", *confirm, true, &p).on_click(cx.listener(|this, _, w, cx| this.confirm_prompt(w, cx))))
                            .child(text_button("prompt-cancel", tr(s::HistoryWindows_Cancel), true, &p).on_click(cx.listener(|this, _, w, cx| this.close_modal(w, cx)))),
                    )
                    .into_any_element(),
            ),
        };
        // `Border.tool-panel` (padding 18) on the `Overlay.Modal` scrim; clicking the scrim does nothing.
        let panel = div()
            .w(px(width))
            .p(px(18.0))
            .bg(hsla(p.background_panel))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(4.0))
            .child(body);
        sharex_ui::dialog::modal(panel, &p, |_, _| {}).into_any_element()
    }

    fn search_text(&self, cx: &gpui::App) -> String {
        self.search.read(cx).value().to_string()
    }
}

/// `ParseTags`: one `key=value` per line; a line without `=` is a key without a value.
fn parse_tags(text: &str) -> BTreeMap<String, Option<String>> {
    let mut tags = BTreeMap::new();
    for line in text.lines().filter(|l| !l.is_empty()) {
        let (key, value) = match line.split_once('=') {
            Some((k, v)) => (k.trim(), Some(v.to_string())),
            None => (line.trim(), None),
        };
        if !key.is_empty() {
            tags.insert(key.to_string(), value);
        }
    }
    tags
}

/// Adds the files of a folder and its subfolders to the history, oldest first (`ImportFolder`).
fn import_folder(db: &Path, folder: &Path, images_only: bool, existing: &HashSet<String>) -> anyhow::Result<usize> {
    let mut files = Vec::new();
    let mut stack = vec![folder.to_path_buf()];
    while let Some(dir) = stack.pop() {
        // The chosen folder must be readable; a subfolder that isn't (`System Volume Information` at a drive's root)
        // is skipped rather than failing the whole import.
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if dir == folder => return Err(e.into()),
            Err(e) => {
                log::warn!("history import skipped {}: {e}", dir.display());
                continue;
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else { continue };
            // `Directory.EnumerateFiles` doesn't descend into linked folders (symbolic links, junctions): one that
            // points at a parent would walk forever.
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_symlink() && path.is_dir() {
                continue;
            } else if !images_only || is_image(&path.to_string_lossy()) {
                files.push(path);
            }
        }
    }
    let mut items: Vec<(std::time::SystemTime, HistoryItem)> = Vec::new();
    for file in files {
        let path = file.to_string_lossy().into_owned();
        if existing.contains(&path.to_lowercase()) {
            continue;
        }
        let modified = std::fs::metadata(&file).and_then(|m| m.modified()).unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        let date: DateTime<Local> = modified.into();
        let kind = if is_image(&path) { "Image" } else if is_text(&path) { "Text" } else { "File" };
        items.push((
            modified,
            HistoryItem {
                file_name: file_name(&file),
                file_path: path,
                date_time: Some(date.fixed_offset()),
                kind: kind.into(),
                ..Default::default()
            },
        ));
    }
    items.sort_by_key(|(t, _)| *t);
    let mut items: Vec<HistoryItem> = items.into_iter().map(|(_, i)| i).collect();
    if !items.is_empty() {
        History::open(db)?.append(&mut items)?;
    }
    Ok(items.len())
}


/// `FileHelpers.RenameFile`'s box when the file cannot be renamed.
fn rename_error_box(e: &std::io::Error) -> sharex_ui::message_box::MessageBox {
    use sharex_l10n::helpers as h;
    use sharex_ui::message_box::{Buttons, Icon, MessageBox};
    let caption = format!("ShareX - {}", sharex_l10n::tr(h::Error));
    MessageBox::new(format!("{}\n{e}", sharex_l10n::tr(h::FileHelpers_Rename_file_error)), caption, Buttons::Ok).icon(Icon::Error)
}

impl HistoryView {
    /// Asks before opening a file that is not an image, text or video (`ImageHistoryWindow_ConfirmOpenFileFormat`).
    pub(crate) fn confirm_open_file(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let message = tr(s::ImageHistoryWindow_ConfirmOpenFileFormat).replace("{0}", &path);
        self.prompt(tr(s::ImageHistoryWindow_OpenFile), &message, tr(s::HistoryWindows_Open), None, PromptAction::OpenFile(path), window, cx);
    }
}

impl HistoryView {
    fn image_form(&mut self) -> Option<&mut ImageSettingsForm> {
        match &mut self.modal {
            Some(Modal::ImageSettings(f)) => Some(f),
            _ => None,
        }
    }

    /// The Image history settings dialog (`SettingsDialog` of `ImageHistoryWindow`).
    fn image_settings_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let settings_scroll = sharex_ui::focus::keyed_scroll("image-settings-scroll", window, cx);
        let p = Theme::get(cx).palette.clone();
        let Some(Modal::ImageSettings(form)) = &self.modal else { return div().into_any_element() };
        let header_index = match form.header {
            HeaderPosition::None => 0,
            HeaderPosition::Top => 1,
            HeaderPosition::Bottom => 2,
        };
        let header_open = form.header_open;
        let (width, height, batch) = (form.width.clone(), form.height.clone(), form.batch.clone());
        let toggles = [
            ("auto-load", tr(s::HistoryWindows_Load_the_next_batch_near_the_end), form.auto_load, 0usize),
            ("filter-missing", tr(s::HistoryWindows_Hide_missing_files), form.filter_missing, 1),
            ("image-only", tr(s::HistoryWindows_Show_image_files_only), form.image_only, 2),
            ("remember-search", tr(s::HistoryWindows_Remember_search_text), form.remember_search, 3),
            ("remember-window", tr(s::HistoryWindows_Remember_window_size_and_position), form.remember_window, 4),
        ];
        let label = |text: &str| div().w(px(170.0)).flex_none().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(SharedString::from(text.to_string()));
        let row = |text: &str, control: AnyElement| div().flex().items_center().gap(px(10.0)).child(label(text)).child(div().flex_1().child(control));
        let header_names = [tr(s::HistoryWindows_None), tr(s::HistoryWindows_Top), tr(s::HistoryWindows_Bottom)];
        let header_labels: Vec<SharedString> = header_names.iter().map(|n| SharedString::from(*n)).collect();
        let select = Rc::new(by_value(cx, |this: &mut Self, i: usize, _, cx| {
            if let Some(f) = this.image_form() {
                f.header = [HeaderPosition::None, HeaderPosition::Top, HeaderPosition::Bottom][i.min(2)];
                f.header_open = false;
            }
            cx.notify();
        }));
        let set_open = by_value(cx, |this: &mut Self, open: bool, _, cx| {
            if let Some(f) = this.image_form() {
                f.header_open = open;
            }
            cx.notify();
        });
        let nav = combo::state("header-combo", window, cx);
        let keys = ComboKeys::new(header_open, header_labels.clone(), Some(header_index), set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        });
        let trigger = sharex_ui::a11y::name(crate::widgets::combo("header-combo", Some(header_names[header_index].into()), "", true, &p), tr(s::HistoryWindows_Thumbnail_header)).on_click(cx.listener(|this, _, _, cx| {
            if let Some(f) = this.image_form() {
                f.header_open = !f.header_open;
            }
            cx.notify();
        }));
        let trigger = combo::keyboard(trigger, &nav, keys, &p, window, cx);
        let list_keys = nav.read(cx).list();
        // `ThumbnailHeaderPositionCombo` keeps the `ComboBox`'s left alignment: as wide as its text, not the column
        // (measured: 70px for "Top"), and its list as wide as its longest item (79).
        let header_combo = div().relative().flex().child(trigger).when(header_open, |d| {
            let list = sharex_ui::form::combo_list("header-list", header_labels, header_index, 0.0, list_keys, &p, move |i, w, cx| select(i, w, cx));
            sharex_ui::combo::with_drop_down(d, list, 5)
        });
        let mut grid = div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(row(tr(s::HistoryWindows_Thumbnail_width), number_box("thumb-width", tr(s::HistoryWindows_Thumbnail_width), &width, 32, 800, 10, &p, cx)))
            .child(row(tr(s::HistoryWindows_Thumbnail_height), number_box("thumb-height", tr(s::HistoryWindows_Thumbnail_height), &height, 32, 800, 10, &p, cx)))
            .child(row(tr(s::HistoryWindows_Thumbnail_header), div().flex().child(header_combo).into_any_element()))
            .child(row(tr(s::HistoryWindows_Items_per_batch), number_box("batch", tr(s::HistoryWindows_Items_per_batch), &batch, 0, 100000, 50, &p, cx)));
        for (id, text, on, index) in toggles {
            grid = grid.child(toggle_switch(
                id,
                text,
                on,
                &p,
                by_value(cx, move |this: &mut Self, v: bool, _, cx| {
                    if let Some(f) = this.image_form() {
                        match index {
                            0 => f.auto_load = v,
                            1 => f.filter_missing = v,
                            2 => f.image_only = v,
                            3 => f.remember_search = v,
                            _ => f.remember_window = v,
                        }
                    }
                    cx.notify();
                }),
            ));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(div().text_size(px(15.0)).text_color(hsla(p.text)).child(tr(s::HistoryWindows_Image_history_settings)))
            .child(sharex_ui::focus::scroll_viewer(div(), &settings_scroll).id("image-settings-scroll").max_h(px(540.0)).overflow_y_scroll().track_scroll(&settings_scroll).pr(px(8.0)).child(grid).vertical_scroll_bar(&settings_scroll, cx))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .child(text_button("image-settings-done", tr(s::HistoryWindows_Done), true, &p).on_click(cx.listener(|this, _, w, cx| this.save_image_settings(w, cx)))),
            )
            .into_any_element()
    }

    /// `OnSaveSettingsClick` of the Image history window.
    fn save_image_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::ImageSettings(form)) = self.modal.take() else { return };
        let read = |state: &Entity<InputState>, default: i32, cx: &mut Context<Self>| state.read(cx).value().trim().parse::<i32>().unwrap_or(default);
        let (w, h, batch) = (read(&form.width, 250, cx).clamp(32, 800), read(&form.height, 150, cx).clamp(32, 800), read(&form.batch, 500, cx).clamp(0, 100000));
        if let WindowSettings::Images(s) = &mut self.kind {
            s.thumbnail_size = sharex_core::drawing::DSize { width: w, height: h };
            s.thumbnail_header_position = form.header;
            s.max_item_count = batch;
            s.auto_load_more_items = form.auto_load;
            s.filter_missing_files = form.filter_missing;
            s.image_only = form.image_only;
        }
        self.settings.remember_search_text = form.remember_search;
        self.settings.remember_window_state = form.remember_window;
        self.settings.search_text = if form.remember_search { self.search_text(cx) } else { String::new() };
        self.notify_settings(cx);
        self.close_modal(window, cx);
        self.apply_filter(cx);
    }
}

/// A `NumericUpDown`: a text box with the up and down buttons on the right. The text box is named `name` (the label
/// in front of it).
#[allow(clippy::too_many_arguments)]
fn number_box(id: &'static str, name: &'static str, state: &Entity<InputState>, min: i32, max: i32, step: i32, p: &sharex_theme::Palette, cx: &mut Context<HistoryView>) -> AnyElement {
    // `NumericUpDown`: leaving it or Enter writes its text back, which clears its undo steps.
    sharex_ui::text_undo::number_box(state, cx);
    let spin = |delta: i32| {
        let state = state.clone();
        move |this: &mut HistoryView, _: &gpui::ClickEvent, window: &mut Window, cx: &mut Context<HistoryView>| {
            let v = state.read(cx).value().trim().parse::<i32>().unwrap_or(min);
            let v = (v + delta).clamp(min, max).to_string();
            this.set_input(&state, &v, window, cx);
        }
    };
    // A button stops at its end of the range (`SetValidSpinDirection`); with no number in the box both step.
    let value = state.read(cx).value().trim().parse::<i32>().ok();
    let button = |suffix: &str, up: bool, click| {
        let on = value.is_none_or(|v| if up { v < max } else { v > min });
        sharex_ui::form::spin_button(SharedString::from(format!("{id}-{suffix}")), up, on, p, click)
    };
    text_box(p)
        .h(px(40.0))
        .pr_0()
        .child(div().flex_1().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(crate::widgets::input(state), name), state)))
        .child(
            sharex_ui::text_menu::keeps_press(div().h_full().flex())
                .child(button("up", true, cx.listener(spin(step))))
                .child(button("down", false, cx.listener(spin(-step)))),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags() {
        let t = parse_tags("WindowTitle=Notepad\nFavorite\n=x\n\nTag= a=b");
        assert_eq!(t.get("WindowTitle"), Some(&Some("Notepad".into())));
        assert_eq!(t.get("Favorite"), Some(&None));
        assert_eq!(t.get("Tag"), Some(&Some(" a=b".into())));
        assert_eq!(t.len(), 3);
    }
}
