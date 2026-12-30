//! The Quick task menu editor (`QuickTaskMenuEditorWindow.axaml` and `QuickTaskMenuEditorIntegration`): the presets
//! of the Quick task menu (`QuickTaskPresets`) in order, with Add..., Edit..., Remove, Move up, Move down and Reset...
//! above them. Add and Edit open the item editor over the window: the menu text and the after capture and after upload
//! tasks, as check boxes. Reset asks first, over the window too. Every change goes to the settings at once and is
//! saved, and the Quick task menu shows it the next time it opens. One window at a time: opening it again brings the
//! open one to the front. Escape closes the topmost of the reset question, the item editor and the window; Delete
//! removes the selected preset; a double click edits it.

use sharex_ui::border::DockedTopToolbar as _;
use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::actions_toolbar_editor::{move_item, remove_at, toolbar_button};
use crate::state::AppState;
use gpui::component::input::InputState;
use gpui::{
    div, prelude::FluentBuilder, px, size, AnyElement, App, AppContext, Context, Entity, FocusHandle, Focusable,
    FontWeight, Global, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, TitlebarOptions, Window, WindowBounds, WindowHandle, WindowOptions,
};
use sharex_core::settings::QuickTaskInfo;
use sharex_core::text::{after_capture_task_description, after_upload_task_description};
use sharex_core::{AfterCaptureTasks, AfterUploadTasks};
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr};
use sharex_theme::Palette;
use sharex_ui::controls::{text_button_frame, ButtonContent};
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::{content_text, hsla, icon, Theme};

/// `Title`: the label the Quick task menu shows (`ToString`), or "Separator" for a preset without after capture tasks.
pub fn title(task: &QuickTaskInfo) -> String {
    if task.is_valid() { task.label() } else { tr(m::QuickTaskMenuEditorWindow_Separator).to_string() }
}

/// `Summary`: the after capture tasks, and the after upload tasks after them when there are any (even when the preset
/// doesn't upload). Empty for a separator.
pub fn summary(task: &QuickTaskInfo) -> String {
    if !task.is_valid() {
        return String::new();
    }
    let capture = flag_names(task.after_capture_tasks, AfterCaptureTasks::ALL.iter().map(|(f, _)| *f), |f, t| t.contains(f), after_capture_task_description);
    let upload = flag_names(task.after_upload_tasks, AfterUploadTasks::ALL.iter().map(|(f, _)| *f), |f, t| t.contains(f), after_upload_task_description);
    if upload.is_empty() {
        capture
    } else {
        tr(m::QuickTaskMenuEditorWindow_AfterUploadSummary).replace("{0}", &capture).replace("{1}", &upload)
    }
}

/// `GetFlags` with each flag's description, joined with ", ", in the enum's order.
fn flag_names<F: Copy, T: Copy>(value: T, all: impl Iterator<Item = F>, contains: impl Fn(F, T) -> bool, name: impl Fn(F) -> &'static str) -> String {
    all.filter(|f| contains(*f, value)).map(name).collect::<Vec<_>>().join(", ")
}

/// `UpdateEditorPreview`: the menu text box's placeholder, the text the menu would make from the checked tasks, or
/// "Separator" when none are checked.
pub fn name_placeholder(capture: AfterCaptureTasks, upload: AfterUploadTasks) -> String {
    let generated = QuickTaskInfo { name: None, after_capture_tasks: capture, after_upload_tasks: upload }.label();
    if generated.is_empty() { tr(m::QuickTaskMenuEditorWindow_Separator).to_string() } else { generated }
}

/// `OnSaveItemClick`: a new preset goes to the end, an edited one changes in place; the name is saved as typed, empty
/// included. Returns the index of the saved preset, which becomes the selection.
pub fn save_item(list: &mut Vec<QuickTaskInfo>, editing: Option<usize>, name: String, capture: AfterCaptureTasks, upload: AfterUploadTasks) -> usize {
    let task = QuickTaskInfo { name: Some(name), after_capture_tasks: capture, after_upload_tasks: upload };
    match editing {
        Some(index) if index < list.len() => {
            list[index] = task;
            index
        }
        _ => {
            list.push(task);
            list.len() - 1
        }
    }
}

/// `OnConfirmResetClick`: the default presets (`GetDefaultPresets`), with the first one selected (`ReloadItems`).
pub fn reset(list: &mut Vec<QuickTaskInfo>) -> Option<usize> {
    *list = QuickTaskInfo::default_presets();
    (!list.is_empty()).then_some(0)
}

/// What the buttons above the list can do with `selected` in a list of `count` presets (`UpdateSelectionState`):
/// Edit and Remove, Move up, Move down.
pub fn button_states(selected: Option<usize>, count: usize) -> (bool, bool, bool) {
    let selected = selected.filter(|s| *s < count);
    (selected.is_some(), selected.is_some_and(|s| s > 0), selected.is_some_and(|s| s + 1 < count))
}

/// The open item editor (`ItemEditorOverlay`).
struct ItemEditor {
    /// The preset being edited, or `None` when adding one.
    editing: Option<usize>,
    name: Entity<InputState>,
    capture: AfterCaptureTasks,
    upload: AfterUploadTasks,
}

pub struct QuickTaskMenuEditor {
    selected: Option<usize>,
    editor: Option<ItemEditor>,
    /// `ResetConfirmationOverlay` is open.
    confirm_reset: bool,
    focus: FocusHandle,
    list_focus: FocusHandle,
    /// The reset question's panel, to tell whether the keyboard is on one of its buttons.
    reset_focus: FocusHandle,
}

#[derive(Default)]
struct OpenEditor(Option<WindowHandle<QuickTaskMenuEditor>>);
impl Global for OpenEditor {}

/// `QuickTaskMenuEditorIntegration.Show`: opens the editor, or brings the open one to the front (`Activate`). It is not
/// owned by the window that opens it and opens in the middle of the screen (`CenterScreen`), 760 by 640.
pub fn open(cx: &mut App) {
    cx.default_global::<OpenEditor>();
    if let Some(handle) = cx.global::<OpenEditor>().0
        && handle.update(cx, |_, w, _| w.activate_window()).is_ok()
    {
        return;
    }
    let Some(opening) = sharex_ui::single_window::begin("quick task menu editor", cx) else { return };
    let title = SharedString::from(tr(m::QuickTaskMenuEditorWindow_Title));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(sharex_ui::window_place::centered(None, size(px(760.0), px(640.0)), cx))),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(620.0), px(500.0))),
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let result = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        // Kept as the window opens, so a second request after it finds it open.
        cx.global_mut::<OpenEditor>().0 = window.window_handle().downcast::<QuickTaskMenuEditor>();
        window.on_window_should_close(cx, |_, cx| {
            closed(cx);
            true
        });
        let empty = AppState::get(cx).config.quick_task_presets.is_empty();
        let view = cx.new(|cx| QuickTaskMenuEditor {
            // `TaskList.SelectedItem = _items.FirstOrDefault()`.
            selected: (!empty).then_some(0),
            editor: None,
            confirm_reset: false,
            focus: cx.focus_handle(),
            list_focus: cx.focus_handle().tab_stop(true),
            reset_focus: cx.focus_handle(),
        });
        let focus = view.read(cx).focus.clone();
        window.focus(&focus, cx);
        view
    });
    opening.detached(result, "Quick task menu editor", cx);
}

/// The window is gone: the next call opens a new one, and the settings are saved (`Closed`).
fn closed(cx: &mut App) {
    cx.default_global::<OpenEditor>().0 = None;
    AppState::get_mut(cx).save();
}

fn presets(cx: &App) -> &Vec<QuickTaskInfo> {
    &AppState::get(cx).config.quick_task_presets
}

impl QuickTaskMenuEditor {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        closed(cx);
        window.remove_window();
    }

    /// The selection, if it still points at a preset.
    fn selection(&self, cx: &App) -> Option<usize> {
        self.selected.filter(|s| *s < presets(cx).len())
    }

    /// `SaveSettings`, after a change to the presets.
    fn changed(&mut self, cx: &mut Context<Self>) {
        AppState::get_mut(cx).save();
        cx.notify();
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.selection(cx) else { return };
        self.selected = remove_at(&mut AppState::get_mut(cx).config.quick_task_presets, index);
        self.changed(cx);
    }

    fn move_selected(&mut self, offset: isize, cx: &mut Context<Self>) {
        let Some(index) = self.selection(cx) else { return };
        if let Some(new) = move_item(&mut AppState::get_mut(cx).config.quick_task_presets, index, offset) {
            self.selected = Some(new);
            self.changed(cx);
        }
    }

    fn confirm_reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_reset_question(window, cx);
        self.selected = reset(&mut AppState::get_mut(cx).config.quick_task_presets);
        self.changed(cx);
    }

    /// The question's buttons hide it (`ResetConfirmationOverlay.IsVisible = false`) and the clicked button goes with
    /// it. Avalonia then gives the keyboard to the window, whose `KeyDown` still takes Escape and Delete. GPUI sends
    /// keys for a focused element that is gone to the window's root, past this view's key handler, so the view's own
    /// focus takes the keyboard here.
    fn close_reset_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_reset = false;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// `ShowItemEditor`: the preset's values (or a new preset's), with the menu text focused and selected.
    fn open_editor(&mut self, editing: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let task = editing.and_then(|i| presets(cx).get(i).cloned()).unwrap_or_default();
        let name = cx.new(|cx| InputState::new(window, cx).default_value(task.name.clone().unwrap_or_default()));
        name.update(cx, |state, cx| {
            state.focus(window, cx);
            state.select_all(window, cx);
        });
        self.editor = Some(ItemEditor { editing, name, capture: task.after_capture_tasks, upload: task.after_upload_tasks });
        cx.notify();
    }

    /// `HideItemEditor`; the keyboard goes back to the list, since the focused text box goes with the editor.
    fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor = None;
        window.focus(&self.list_focus, cx);
        cx.notify();
    }

    fn save_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else { return };
        let name = editor.name.read(cx).value().to_string();
        let (editing, capture, upload) = (editor.editing, editor.capture, editor.upload);
        self.selected = Some(save_item(&mut AppState::get_mut(cx).config.quick_task_presets, editing, name, capture, upload));
        self.close_editor(window, cx);
        self.changed(cx);
    }

    /// A task's check box changed: the editor's tasks change, and the menu text's placeholder (drawn from them at each
    /// render, as a `fields::watermark`) follows.
    fn set_tasks(&mut self, change: impl FnOnce(&mut ItemEditor), cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else { return };
        change(editor);
        cx.notify();
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.modifiers.modified() {
            return;
        }
        match sharex_ui::keys::key_name(&e.keystroke) {
            // `OnWindowKeyDown`: the reset question, then the item editor, then the window.
            "escape" => {
                if self.confirm_reset {
                    // A question button reached with Tab goes with the question too; focus elsewhere (the toolbar's
                    // Reset...) stays where it is.
                    if self.reset_focus.contains_focused(window, cx) {
                        self.close_reset_question(window, cx);
                    } else {
                        self.confirm_reset = false;
                        cx.notify();
                    }
                } else if self.editor.is_some() {
                    self.close_editor(window, cx);
                } else {
                    self.close(window, cx);
                }
                cx.stop_propagation();
            }
            "delete" if self.editor.is_none() && !self.confirm_reset => {
                self.remove(cx);
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn list(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Theme::get(cx).palette.clone();
        let list = presets(cx).clone();
        let selected = self.selection(cx);
        let hover = hsla(p.control_background_hover);
        // `ListBox TaskList`: one tab stop, the arrow keys move the selection.
        let focus = self.list_focus.clone();
        let scroll = sharex_ui::focus::keyed_scroll("quick-task-list", window, cx);
        let ring = sharex_ui::focus::keyboard_focused(&focus, window, cx);
        let list_focused = focus.is_focused(window);
        let (view, to) = (cx.entity().downgrade(), scroll.clone());
        let pick = move |n: usize, _: &mut Window, cx: &mut App| {
            to.scroll_to_item(n);
            let _ = view.update(cx, |v, cx| {
                v.selected = Some(n);
                cx.notify();
            });
        };
        let current = sharex_ui::focus::keyboard_item(selected, list.len());
        let rows = sharex_ui::a11y::list_box(div().id("quick-task-list"), list.len()).track_scroll(&scroll);
        let mut rows = sharex_ui::focus::list_keys(rows, &focus, list.len(), current, sharex_ui::focus::ListKind::Vertical, pick)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .bg(hsla(p.background_main))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .flex()
            .flex_col()
            // `OnTaskListDoubleTapped`: anywhere in the list, after a row's click has selected it, edits the selection.
            .on_click(cx.listener(|v, e: &gpui::ClickEvent, window, cx| {
                if e.click_count() == 2
                    && let Some(selected) = v.selection(cx)
                {
                    v.open_editor(Some(selected), window, cx);
                }
            }));
        // `:pointerover` on the `ListBoxItem`, which a held press keeps (#697).
        let count = list.len();
        let pointer = sharex_ui::list_item::pointer("quick-task-list", |k| k.parse().is_ok_and(|i: usize| i < count), window, cx);
        rows = rows.child(sharex_ui::list_item::exit_tracker(&pointer));
        // Avalonia rounds each line up to whole device pixels (18 for the 13px title and 16 for the 12px summary at
        // 100%, 22 and 20 at 125%), the paddings to the nearest (halves to even) and the `StackPanel`'s height up, so a
        // row is 49, 60 and 74 device pixels high at 100%, 125% and 150% (#1436).
        let scale = window.scale_factor();
        let (title_line, summary_line) = (sharex_ui::form::text_block_line_scaled(13.0), sharex_ui::form::text_block_line_scaled(12.0));
        let (line_gaps, lines_height) = sharex_ui::layout_round::stack(&[title_line, summary_line], 1.0, scale);
        let round = |v: f32| sharex_ui::layout_round::round(v, scale);
        for (index, task) in list.iter().enumerate() {
            let is_selected = selected == Some(index);
            let focus = focus.clone();
            let (title, summary) = (title(task), summary(task));
            // `Border.quick-task-row`: at least 42 high, padding 8,5, radius 4, inside the item's padding of 2.
            let content = if task.is_valid() {
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h(px(lines_height))
                    .flex()
                    .flex_col()
                    .child(div().line_height(px(title_line)).font_weight(FontWeight::NORMAL).whitespace_nowrap().overflow_hidden().text_ellipsis().child(title.clone()))
                    .child(div().mt(px(line_gaps[0])).line_height(px(summary_line)).text_size(px(12.0)).font_weight(FontWeight::NORMAL).whitespace_nowrap().overflow_hidden().text_ellipsis().child(summary.clone()))
            } else {
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    // Avalonia centres the 1px lines on the 16px hint line at 7.5 and draws them at 8; GPUI rounds
                    // down, so the 1px top margin puts them on the same row.
                    .child(div().flex_1().h(px(1.0)).mt(px(1.0)).bg(hsla(p.border)))
                    .child(div().line_height(px(16.0)).text_size(px(12.0)).font_weight(FontWeight::NORMAL).child(title.clone()))
                    .child(div().flex_1().h(px(1.0)).mt(px(1.0)).bg(hsla(p.border)))
            };
            let a11y = sharex_ui::a11y::OptionA11y::new(title, index, is_selected, is_selected && list_focused).description(summary);
            rows = rows.child(
                // The `ListBoxItem`, padding 2: a press anywhere on it selects, and it is the option screen readers see.
                sharex_ui::list_item::track(sharex_ui::focus::list_item(a11y.apply(div().id(("quick-task-item", index))).p(px(round(2.0)))), index.to_string().into(), &pointer)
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
                            .id(("quick-task-row", index))
                            .min_h(px(sharex_ui::layout_round::round_up(42.0, scale)))
                            .px(px(round(8.0)))
                            .py(px(round(5.0)))
                            .rounded(px(4.0))
                            .flex()
                            .items_center()
                            .when(is_selected || sharex_ui::list_item::is_pointer_over(&index.to_string(), &pointer, window, cx), |d| d.bg(hover))
                            .child(content)
                            .when(ring && current == Some(index), |d| d.relative().child(sharex_ui::combo::focus_ring(&p))),
                    ),
            );
        }
        rows.vertical_scroll_bar_inside_border(&scroll, 1.0, cx).into_any_element()
    }

    /// `ItemEditorOverlay`: 700 wide and at most 600 high on the modal scrim, which does nothing when clicked.
    fn editor_overlay(&self, editor: &ItemEditor, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Theme::get(cx).palette.clone();
        let body_scroll = sharex_ui::focus::keyed_scroll("quick-task-editor-body", window, cx);
        let title = tr(if editor.editing.is_some() { m::QuickTaskMenuEditorWindow_EditQuickTask } else { m::QuickTaskMenuEditorWindow_AddQuickTask });
        let column = |heading: &'static str, boxes: Vec<gpui::Stateful<gpui::Div>>| {
            div()
                .flex_1()
                .min_w_0()
                .p(px(10.0))
                .bg(hsla(p.control_background))
                .scaled_border(1.0)
                .border_color(hsla(p.border))
                .rounded(px(5.0))
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(div().text_size(px(14.0)).line_height(px(19.0)).font_weight(FontWeight::SEMIBOLD).child(heading))
                .child(div().flex().flex_col().children(boxes))
        };
        let capture_boxes = AfterCaptureTasks::ALL
            .iter()
            .enumerate()
            .map(|(n, (flag, _))| {
                let (flag, view) = (*flag, cx.entity());
                // `CheckBox.task-option`: margin 0,1.
                sharex_ui::form::check_box(("quick-task-capture", n), after_capture_task_description(flag), editor.capture.contains(flag), true, &p, move |on, _, cx| {
                    view.update(cx, |v, cx| v.set_tasks(|e| e.capture.set(flag, on), cx));
                })
            })
            .collect();
        let upload_boxes = AfterUploadTasks::ALL
            .iter()
            .enumerate()
            .map(|(n, (flag, _))| {
                let (flag, view) = (*flag, cx.entity());
                sharex_ui::form::check_box(("quick-task-upload", n), after_upload_task_description(flag), editor.upload.contains(flag), true, &p, move |on, _, cx| {
                    view.update(cx, |v, cx| v.set_tasks(|e| e.upload.set(flag, on), cx));
                })
            })
            .collect();
        let menu_text = tr(m::QuickTaskMenuEditorWindow_MenuText);
        let body = div()
            .mr(px(4.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(div().line_height(px(18.0)).font_weight(FontWeight::NORMAL).child(menu_text))
                    // `TextBox.form-control`: at least 32 high, padding 8,4.
                    .child(
                        sharex_ui::form::text_box_frame_for(&gpui::Focusable::focus_handle(&editor.name, cx), true, &p)
                            .relative()
                            .child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(sharex_ui::form::frame_input(&editor.name).w_full(), menu_text), &editor.name))
                            .children(sharex_ui::fields::watermark(&editor.name, name_placeholder(editor.capture, editor.upload), 8.0, cx)),
                    )
                    .child(hint(tr(m::QuickTaskMenuEditorWindow_MenuTextHint), &p)),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(column(tr(m::QuickTaskMenuEditorWindow_AfterCaptureTasks), capture_boxes))
                    .child(column(tr(m::QuickTaskMenuEditorWindow_AfterUploadTasks), upload_boxes)),
            );
        let (save, cancel) = (cx.entity(), cx.entity());
        let panel = div()
            .w(px(700.0))
            .max_h(window.viewport_size().height.min(px(600.0)))
            .p(px(16.0))
            .bg(hsla(p.background_panel))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(8.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .child(icon(i::WORKFLOWS, 21.0, p.accent_icon))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .child(div().text_size(px(19.0)).line_height(px(26.0)).font_weight(FontWeight::SEMIBOLD).child(title))
                            .child(hint(tr(m::QuickTaskMenuEditorWindow_ChooseActions), &p)),
                    ),
            )
            .child(
                sharex_ui::focus::scroll_viewer(div(), &body_scroll)
                    .id("quick-task-editor-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&body_scroll)
                    .child(body)
                    .vertical_scroll_bar(&body_scroll, cx),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .child(dialog_button("quick-task-save", tr(m::QuickTaskMenuEditorWindow_Save), &p).on_click(move |_, w, cx| save.update(cx, |v, cx| v.save_editor(w, cx))))
                    .child(dialog_button("quick-task-cancel", tr(m::QuickTaskMenuEditorWindow_Cancel), &p).on_click(move |_, w, cx| cancel.update(cx, |v, cx| v.close_editor(w, cx)))),
            );
        sharex_ui::dialog::modal(panel, &p, |_, _| {}).into_any_element()
    }

    /// `ResetConfirmationOverlay`: 420 wide on the modal scrim, which does nothing when clicked.
    fn reset_overlay(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let (confirm, cancel) = (cx.entity(), cx.entity());
        let panel = div()
            .track_focus(&self.reset_focus)
            // The panel is tracked only to find a focused button in it: a press of any button on its text or padding
            // leaves the focus where it is, as in the C# app. This runs before the panel's own focus-on-press listener.
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .w(px(420.0))
            .p(px(18.0))
            .bg(hsla(p.background_panel))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(8.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .child(icon(i::RESET, 20.0, p.accent_icon))
                    .child(div().flex_1().text_size(px(18.0)).line_height(px(24.0)).font_weight(FontWeight::SEMIBOLD).child(tr(m::QuickTaskMenuEditorWindow_ResetPrompt))),
            )
            .child(div().line_height(px(18.0)).font_weight(FontWeight::NORMAL).child(sharex_ui::line_text::wrapping(tr(m::QuickTaskMenuEditorWindow_ResetConfirmation))))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .child(dialog_button("quick-task-reset-confirm", tr(m::QuickTaskMenuEditorWindow_ResetAction), p).on_click(move |_, window, cx| confirm.update(cx, |v, cx| v.confirm_reset(window, cx))))
                    .child(
                        dialog_button("quick-task-reset-cancel", tr(m::QuickTaskMenuEditorWindow_Cancel), p)
                            .on_click(move |_, window, cx| cancel.update(cx, |v, cx| v.close_reset_question(window, cx))),
                    ),
            );
        sharex_ui::dialog::modal(panel, p, |_, _| {}).into_any_element()
    }
}

/// A `TextBlock.hint` (12px, `Text.Secondary`, wrapping), on lines of 16px: Avalonia rounds each line up to whole
/// pixels, as it does the 18px lines of 13px text, 19 of 14px, 24 of 18px and 26 of 19px set here.
fn hint(text: &'static str, p: &Palette) -> gpui::Div {
    sharex_ui::form::hint(text, p).line_height(px(16.0)).font_weight(FontWeight::NORMAL)
}

/// The overlays' `Button.compact` holding a string (the window's style: height 34, padding 9,4), at least 84 wide.
fn dialog_button(id: &'static str, label: &'static str, p: &Palette) -> gpui::Stateful<gpui::Div> {
    content_text(sharex_ui::a11y::name(text_button_frame(id, ButtonContent::Text, true, p), label))
        .h(px(34.0))
        .min_w(px(84.0))
        .px(px(9.0))
        .py(px(4.0))
        .flex()
        .items_center()
        .justify_center()
        .child(label)
}

impl Focusable for QuickTaskMenuEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for QuickTaskMenuEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let count = presets(cx).len();
        // The presets can change outside this window (Import, Reset all settings): keep the selection on a preset.
        if self.selected.is_some() && self.selection(cx).is_none() {
            self.selected = count.checked_sub(1);
        }
        let selected = self.selection(cx);
        let (has_selection, can_up, can_down) = button_states(selected, count);

        let entity = cx.entity();
        let square = |id: &'static str, key: &'static str, tip: &'static str, enabled: bool, offset: isize| {
            let e = entity.clone();
            sharex_ui::controls::IconButton::new(id, key).size(34.0).icon_size(16.0).disabled(!enabled).tooltip(tip).on_click(move |_, _, cx| {
                e.update(cx, |v, cx| v.move_selected(offset, cx));
            })
        };
        // `Border.tool-panel.docked-top-toolbar`: padding 8, border 1,0,1,1, radius 0,0,4,4, column spacing 6.
        let widths = window.use_keyed_state("quick-task-menu-editor-toolbar", cx, |_, _| sharex_ui::layout_round::Measured::default()).read(cx).clone();
        let toolbar = div()
            .docked_top_toolbar(&p)
            .flex()
            .gap(px(6.0))
            // `Grid ColumnSpacing="6"`: each column starts at the widths and spacings before it, rounded.
            .child(div().flex().children(widths.row(
                vec![
                    toolbar_button("add", i::PLUS, tr(m::QuickTaskMenuEditorWindow_Add), true, &p).on_click(cx.listener(|v, _, w, cx| v.open_editor(None, w, cx))).into_any_element(),
                    toolbar_button("edit", i::SETTINGS, tr(m::QuickTaskMenuEditorWindow_Edit), has_selection, &p).when(has_selection, |d| {
                        d.on_click(cx.listener(|v, _, w, cx| {
                            let selected = v.selection(cx);
                            v.open_editor(selected, w, cx);
                        }))
                    }).into_any_element(),
                    toolbar_button("remove", i::TRASH, tr(m::QuickTaskMenuEditorWindow_Remove), has_selection, &p).when(has_selection, |d| d.on_click(cx.listener(|v, _, _, cx| v.remove(cx)))).into_any_element(),
                    square("move-up", i::CHEVRON_UP, tr(m::QuickTaskMenuEditorWindow_MoveUp), can_up, -1).into_any_element(),
                    square("move-down", i::CHEVRON_DOWN, tr(m::QuickTaskMenuEditorWindow_MoveDown), can_down, 1).into_any_element(),
                ],
                6.0,
                sharex_ui::border::scale(),
            )))
            .child(div().flex_1())
            .child(toolbar_button("reset", i::RESET, tr(m::QuickTaskMenuEditorWindow_Reset), true, &p).on_click(cx.listener(|v, _, _, cx| {
                v.confirm_reset = true;
                cx.notify();
            })));

        let footer = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            // Wraps in a narrow window rather than pushing Close out of it.
            .child(hint(tr(m::QuickTaskMenuEditorWindow_SeparatorHint), &p).flex_1().min_w_0())
            .child(
                sharex_ui::a11y::name(text_button_frame("close", ButtonContent::Text, true, &p), tr(m::QuickTaskMenuEditorWindow_Close))
                    .flex_none()
                    .w(px(88.0))
                    .h(px(34.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(tr(m::QuickTaskMenuEditorWindow_Close))
                    .on_click(cx.listener(|v, _, window, cx| v.close(window, cx))),
            );

        let list = self.list(window, cx);
        let editor = self.editor.as_ref().map(|editor| self.editor_overlay(editor, window, cx));
        let reset = self.confirm_reset.then(|| self.reset_overlay(&p, cx));
        div()
            .id("quick-task-menu-editor")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .relative()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            // The global `TextBlock` style: `Text.Secondary`.
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            .child(div().size_full().px(px(12.0)).pb(px(12.0)).flex().flex_col().gap(px(8.0)).child(toolbar).child(list).child(footer))
            .children(editor)
            .children(reset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AfterCaptureTasks as C;
    use AfterUploadTasks as U;

    #[test]
    fn rows_show_the_label_and_the_tasks_and_a_separator_for_a_preset_without_after_capture_tasks() {
        let presets = QuickTaskInfo::default_presets();
        assert_eq!(title(&presets[0]), "Save, Upload, Copy URL");
        assert_eq!(summary(&presets[0]), "Save image to file, Upload image to host  \u{2022}  After upload: Copy URL to clipboard");
        assert_eq!(summary(&presets[1]), "Copy image to clipboard, Save image to file");
        assert_eq!(title(&presets[4]), "Separator");
        assert_eq!(summary(&presets[4]), "");
        // After upload tasks show even when the preset doesn't upload; the label leaves them out.
        let task = QuickTaskInfo { name: None, after_capture_tasks: C::SaveImageToFile, after_upload_tasks: U::OpenURL };
        assert_eq!(title(&task), "Save image to file");
        assert_eq!(summary(&task), "Save image to file  \u{2022}  After upload: Open URL");
    }

    #[test]
    fn the_menu_text_placeholder_follows_the_checked_tasks() {
        assert_eq!(name_placeholder(C::None, U::None), "Separator");
        assert_eq!(name_placeholder(C::None, U::CopyURLToClipboard), "Separator");
        assert_eq!(name_placeholder(C::SaveImageToFile, U::CopyURLToClipboard), "Save image to file");
        assert_eq!(name_placeholder(C::SaveImageToFile | C::UploadImageToHost, U::CopyURLToClipboard), "Save image to file, Upload image to host, Copy URL to clipboard");
    }

    #[test]
    fn adding_appends_and_editing_changes_in_place() {
        let mut list = QuickTaskInfo::default_presets();
        let index = save_item(&mut list, None, "Pin".into(), C::PinToScreen, U::None);
        assert_eq!(index, 9);
        assert_eq!(list[9], QuickTaskInfo::new("Pin", C::PinToScreen, U::None));
        // An empty name is kept as typed (`TaskNameBox.Text ?? string.Empty`), so the menu makes the text.
        assert_eq!(save_item(&mut list, Some(4), String::new(), C::None, U::None), 4);
        assert_eq!(list[4].name.as_deref(), Some(""));
        assert!(!list[4].is_valid());
        assert_eq!(save_item(&mut list, Some(0), String::new(), C::UploadImageToHost, U::OpenURL), 0);
        assert_eq!(list[0].label(), "Upload image to host, Open URL");
        assert_eq!(list.len(), 10);
    }

    #[test]
    fn removing_moving_and_resetting_keep_a_sensible_selection() {
        let mut list = QuickTaskInfo::default_presets();
        assert_eq!(remove_at(&mut list, 8), Some(7));
        assert_eq!(list.len(), 8);
        assert_eq!(move_item(&mut list, 0, -1), None);
        assert_eq!(move_item(&mut list, 0, 1), Some(1));
        assert_eq!(list[1].label(), "Save, Upload, Copy URL");
        assert_eq!(move_item(&mut list, 7, 1), None);
        assert_eq!(reset(&mut list), Some(0));
        assert_eq!(list, QuickTaskInfo::default_presets());
        let mut empty: Vec<QuickTaskInfo> = Vec::new();
        assert_eq!(remove_at(&mut empty, 0), None);
        assert_eq!(remove_at(&mut vec![QuickTaskInfo::default()], 0), None);
    }

    #[test]
    fn an_edited_list_is_saved_as_the_csharp_app_writes_it_and_shows_in_the_menu() {
        use crate::quick_task_menu::{rows, Row};
        let mut config = sharex_core::settings::ApplicationConfig::default();
        let list = &mut config.quick_task_presets;
        // Add a preset, rename the first, turn the separator into a task without a name, move the new one up.
        let added = save_item(list, None, "Pin it".into(), C::PinToScreen | C::CopyImageToClipboard, U::None);
        save_item(list, Some(0), "Share".into(), C::SaveImageToFile | C::UploadImageToHost, U::CopyURLToClipboard | U::OpenURL);
        save_item(list, Some(4), String::new(), C::SaveImageToFile, U::None);
        assert_eq!(move_item(list, added, -1), Some(8));
        remove_at(list, 7);

        let saved = serde_json::to_value(&config).unwrap();
        let expected = serde_json::json!([
            {"Name": "Share", "AfterCaptureTasks": "SaveImageToFile, UploadImageToHost", "AfterUploadTasks": "CopyURLToClipboard, OpenURL"},
            {"Name": "Save, Copy image", "AfterCaptureTasks": "CopyImageToClipboard, SaveImageToFile", "AfterUploadTasks": "None"},
            {"Name": "Save, Copy image file", "AfterCaptureTasks": "SaveImageToFile, CopyFileToClipboard", "AfterUploadTasks": "None"},
            {"Name": "Annotate, Save, Upload, Copy URL", "AfterCaptureTasks": "AnnotateImage, SaveImageToFile, UploadImageToHost", "AfterUploadTasks": "CopyURLToClipboard"},
            {"Name": "", "AfterCaptureTasks": "SaveImageToFile", "AfterUploadTasks": "None"},
            {"Name": "Upload, Copy URL", "AfterCaptureTasks": "UploadImageToHost", "AfterUploadTasks": "CopyURLToClipboard"},
            {"Name": "Save", "AfterCaptureTasks": "SaveImageToFile", "AfterUploadTasks": "None"},
            {"Name": "Pin it", "AfterCaptureTasks": "CopyImageToClipboard, PinToScreen", "AfterUploadTasks": "None"},
            {"Name": "Annotate", "AfterCaptureTasks": "AnnotateImage", "AfterUploadTasks": "None"}
        ]);
        assert_eq!(saved["QuickTaskPresets"], expected);

        // Read back, the menu has every preset (no separator left) with its label.
        let read: sharex_core::settings::ApplicationConfig = serde_json::from_value(saved).unwrap();
        assert_eq!(read.quick_task_presets, config.quick_task_presets);
        let menu = rows(&read.quick_task_presets);
        assert_eq!(menu.iter().filter(|r| matches!(r, Row::Preset(_))).count(), 9);
        assert_eq!(read.quick_task_presets[4].label(), "Save image to file");
        assert_eq!(read.quick_task_presets[7].label(), "Pin it");
    }

    #[test]
    fn the_buttons_follow_the_selection() {
        assert_eq!(button_states(None, 3), (false, false, false));
        assert_eq!(button_states(Some(0), 3), (true, false, true));
        assert_eq!(button_states(Some(1), 3), (true, true, true));
        assert_eq!(button_states(Some(2), 3), (true, true, false));
        assert_eq!(button_states(Some(0), 1), (true, false, false));
        assert_eq!(button_states(Some(5), 3), (false, false, false));
    }
}
