//! The Actions page of the task settings (`TaskSettingsPageBuilder.BuildActionsPage`) and its action editor
//! (`TaskSettingsWindow`'s `ActionEditorOverlay`): the task's external programs, each turned on or off in the list,
//! added, edited, duplicated and removed. Running them is `sharex_core::external_program` (TP-12).

use crate::task_settings::{close_editor, update_editor};
use sharex_ui::border::ScaledBorder;
use sharex_ui::tooltip::TooltipExt as _;
use super::{s, Pages, Target};
use gpui::component::input::InputState;
use gpui::{
    div, point, prelude::FluentBuilder, px, AnyElement, App, AppContext, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window,
};
use sharex_core::external_program::ExternalProgram;
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr};
use sharex_ui::form::{check_box, compact_button, frame_input, settings_text_box_for};
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::settings::{Card, Page, Row};
use sharex_ui::{accent_gradient, dialog, hsla, icon, Theme};
use std::rc::Rc;
use sharex_ui::text_undo::SetText as _;

/// The page's own state: the selected action and the open editor.
#[derive(Default)]
pub(super) struct ActionsState {
    selected: Option<usize>,
    editor: Option<Editor>,
}

impl crate::task_settings::ListEditorState for ActionsState {
    type Editor = Editor;
    fn editor_mut(&mut self) -> &mut Option<Editor> {
        &mut self.editor
    }
}

impl ActionsState {
    pub(super) fn new() -> Self {
        Self::default()
    }
}

/// The action editor: the action at `index`, or a new one.
pub(crate) struct Editor {
    index: Option<usize>,
    name: Entity<InputState>,
    path: Entity<InputState>,
    args: Entity<InputState>,
    output_extension: Entity<InputState>,
    extensions: Entity<InputState>,
    hidden_window: bool,
    delete_input_file: bool,
    error: Option<String>,
    focus: FocusHandle,
}

/// The task's actions as they are shown (the defaults' while a hotkey doesn't override them).
fn actions(t: Target, cx: &App) -> Vec<ExternalProgram> {
    t.shown(cx).external_programs.clone().unwrap_or_default()
}

/// Changes the target's own list, starting from the defaults' when it has none.
fn update_actions(t: Target, cx: &mut App, f: impl FnOnce(&mut Vec<ExternalProgram>)) {
    t.update(cx, |task, defaults| {
        task.ensure_section("ExternalPrograms", defaults);
        f(task.external_programs.get_or_insert_with(Vec::new));
    });
    cx.refresh_windows();
}

/// `AddDefaultExternalPrograms` when the page is built: the image programs found on this system, once by name. They
/// join the target's own list (the defaults' when it has none yet), the one they are added to, and not the list shown,
/// which for a hotkey using the default actions is the defaults' and would let a name its own list has in twice.
pub(super) fn add_default_programs(t: Target, cx: &mut App) {
    let raw = t.raw(cx);
    let mut list = raw.external_programs.clone().or_else(|| crate::state::AppState::get(cx).config.default_task_settings.external_programs.clone()).unwrap_or_default();
    let before = list.len();
    sharex_core::external_program::add_default_programs(&mut list, sharex_core::sys::search_program_path);
    if list.len() != before {
        let added: Vec<ExternalProgram> = list[before..].to_vec();
        t.update(cx, |task, defaults| {
            task.ensure_section("ExternalPrograms", defaults);
            task.external_programs.get_or_insert_with(Vec::new).extend(added);
        });
    }
}

/// Opens the editor for the action at `index`, or for a new one (`ShowActionEditor`).
fn open_editor(state: &Entity<ActionsState>, t: Target, index: Option<usize>, window: &mut Window, cx: &mut App) {
    let values = index.and_then(|i| actions(t, cx).get(i).cloned()).unwrap_or_default();
    let field = |value: &str, window: &mut Window, cx: &mut App| cx.new(|cx| InputState::new(window, cx).default_value(value.to_string()));
    let editor = Editor {
        index,
        name: field(&values.name, window, cx),
        path: field(&values.path, window, cx),
        args: field(&values.args, window, cx),
        output_extension: field(&values.output_extension, window, cx),
        extensions: field(&values.extensions, window, cx),
        hidden_window: values.hidden_window,
        delete_input_file: values.delete_input_file,
        error: None,
        focus: cx.focus_handle(),
    };
    // The name gets the focus with its text selected.
    let name = editor.name.clone();
    state.update(cx, |s, cx| {
        s.editor = Some(editor);
        cx.notify();
    });
    name.update(cx, |s, cx| {
        s.focus(window, cx);
        s.select_all(window, cx);
    });
    cx.refresh_windows();
}

/// `OnSaveActionEditorClick`: a name and a path are needed; a new action starts on.
fn save_editor(state: &Entity<ActionsState>, t: Target, window: &mut Window, cx: &mut App) {
    let Some(editor) = state.read(cx).editor.as_ref() else { return };
    let value = |input: &Entity<InputState>, cx: &App| input.read(cx).value().to_string();
    let (name, path) = (value(&editor.name, cx), value(&editor.path, cx));
    let missing = if name.trim().is_empty() {
        Some((tr(m::ActionsForm_btnOK_Click_Name_can_t_be_empty_), editor.name.clone()))
    } else if path.trim().is_empty() {
        Some((tr(m::ActionsForm_btnOK_Click_File_path_can_t_be_empty_), editor.path.clone()))
    } else {
        None
    };
    if let Some((message, field)) = missing {
        state.update(cx, |s, cx| {
            if let Some(e) = s.editor.as_mut() {
                e.error = Some(message.to_string());
            }
            cx.notify();
        });
        field.update(cx, |s, cx| {
            s.focus(window, cx);
            s.select_all(window, cx);
        });
        cx.refresh_windows();
        return;
    }
    let index = editor.index;
    let (args, output_extension, extensions) = (value(&editor.args, cx), value(&editor.output_extension, cx), value(&editor.extensions, cx));
    let (hidden_window, delete_input_file) = (editor.hidden_window, editor.delete_input_file);
    let mut selected = index;
    update_actions(t, cx, |list| {
        let action = match index.and_then(|i| list.get_mut(i)) {
            Some(existing) => existing,
            None => {
                list.push(ExternalProgram { is_active: true, ..Default::default() });
                selected = Some(list.len() - 1);
                list.last_mut().expect("just pushed")
            }
        };
        action.name = name;
        action.path = path;
        action.args = args;
        action.output_extension = output_extension;
        action.extensions = extensions;
        action.hidden_window = hidden_window;
        action.delete_input_file = delete_input_file;
    });
    state.update(cx, |s, cx| {
        s.selected = selected;
        s.editor = None;
        cx.notify();
    });
    cx.refresh_windows();
}

/// `OnBrowseActionPathClick`: a program picked from the file picker goes into the path box.
fn browse(state: &Entity<ActionsState>, window: &mut Window, cx: &mut App) {
    let Some(path_input) = state.read(cx).editor.as_ref().map(|e| e.path.clone()) else { return };
    let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::file().file_types(crate::picker_types::every_file_types()).title(tr(m::TaskSettingsWindow_ChooseProgram)), cx);
    let state = state.clone();
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(paths))) = receiver.await
            && let Some(path) = paths.into_iter().next()
        {
            let _ = handle.update(cx, |_, window, cx| {
                path_input.set_text(path.to_string_lossy().into_owned(), window, cx);
                update_editor(&state, cx, |e| e.error = None);
            });
        }
    })
    .detach();
}

impl Pages {
    pub(super) fn actions_page(&self, state: &Entity<ActionsState>) -> Page {
        let t = self.t;
        let mut cards: Vec<Card> = self.override_card(m::TaskSettingsWindow_OverrideActions, "UseDefaultActions", None).into_iter().collect();

        let list_state = state.clone();
        let list_row = Row::Custom(Rc::new(move |window, cx| list(t, &list_state, window, cx)));
        let buttons_state = state.clone();
        let buttons_row = Row::Custom(Rc::new(move |_, cx| buttons(t, &buttons_state, cx)));
        cards.push(Card::new(
            s(m::TaskSettingsWindow_Actions),
            vec![
                list_row,
                buttons_row.search_text([m::TaskSettingsWindow_AddWithEllipsis, m::TaskSettingsWindow_EditWithEllipsis, m::TaskSettingsWindow_Duplicate, m::TaskSettingsWindow_Remove].map(tr)),
                Row::Custom(Rc::new(|_, cx| {
                    let p = Theme::get(cx).palette.clone();
                    sharex_ui::form::hint(tr(m::TaskSettingsWindow_YouCanEnableOrDisableActionsFromAfterCaptureTasksPerformActions), &p)
                        // `Margin="0,4"` after the card's 4px row spacing, 20px below the buttons (measured).
                        .mt(px(8.0))
                        .mb(px(4.0))
                        .font_weight(FontWeight::NORMAL)
                        .into_any_element()
                }))
                .search_text([tr(m::TaskSettingsWindow_YouCanEnableOrDisableActionsFromAfterCaptureTasksPerformActions)]),
            ],
        ));
        Page { id: "actions", level: 0, icon: i::ZAP, title: s(m::TaskSettingsWindow_Actions), cards }
    }
}

/// The list (`ListBox.settings-list.action-list`, MinHeight 230): each action's check box, its name, and "— path" in
/// the secondary color; a press selects it. With the editor open, the editor over the window.
fn list(t: Target, state: &Entity<ActionsState>, window: &mut Window, cx: &mut App) -> AnyElement {
    let enabled = t.overrides("UseDefaultActions", cx);
    let items = actions(t, cx);
    let selected = state.read(cx).selected.filter(|&i| i < items.len());
    let p = Theme::get(cx).palette.clone();
    let hover = hsla(p.control_background_hover);
    let scroll = sharex_ui::focus::keyed_scroll("task-actions-list", window, cx);
    // One tab stop: Up, Down, Home and End move the selection.
    let focus = sharex_ui::focus::list_focus("task-actions-list", window, cx);
    let ring = sharex_ui::focus::keyboard_focused(&focus, window, cx);
    let current = sharex_ui::focus::keyboard_item(selected, items.len());
    let select: Rc<dyn Fn(usize, &mut Window, &mut App)> = Rc::new({
        let (state, scroll) = (state.clone(), scroll.clone());
        move |index, _, cx| {
            if !enabled {
                return;
            }
            scroll.scroll_to_item(index);
            state.update(cx, |s, cx| {
                s.selected = Some(index);
                cx.notify();
            });
            cx.refresh_windows();
        }
    });
    let list = sharex_ui::a11y::list_box(div().id("task-actions-list"), items.len());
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
        .when(!enabled, |d| d.opacity(0.6))
        .flex()
        .flex_col();
    for (index, action) in items.iter().enumerate() {
        let is_selected = selected == Some(index);
        let fg = if is_selected { p.accent_foreground } else { p.text };
        let secondary = if is_selected { p.accent_foreground } else { p.text_secondary };
        let toggle_state = state.clone();
        let on = action.is_active;
        // `CheckBox.action-list-toggle`: the 20px box alone, no label and no minimum height.
        let mut boxed = div().size(px(20.0)).flex_none().rounded(px(4.0)).scaled_border(1.0).flex().items_center().justify_center();
        boxed = if on {
            boxed.bg(accent_gradient(&p)).border_color(hsla(p.accent_border)).child(icon(i::CHECK, 14.0, p.accent_foreground))
        } else {
            boxed.bg(hsla(p.control_background)).border_color(hsla(p.border))
        };
        let toggle = sharex_ui::a11y::check_box(div().id(("task-action-enabled", index)), tr(m::TaskSettingsWindow_EnableAction), on)
            .flex_none()
            .child(boxed)
            .when(enabled, |d| {
                d.cursor_pointer().on_click(move |_, _, cx| {
                    update_actions(t, cx, |list| {
                        if let Some(a) = list.get_mut(index) {
                            a.is_active = !on;
                        }
                    });
                    toggle_state.update(cx, |s, cx| {
                        s.selected = Some(index);
                        cx.notify();
                    });
                })
            })
            .tip_if_enabled(enabled, tr(m::TaskSettingsWindow_EnableAction));
        let (select, focus) = (select.clone(), focus.clone());
        list = list.child(
            sharex_ui::a11y::OptionA11y::new(SharedString::from(action.name.clone()), index, is_selected, focus.is_focused(window) && current == Some(index))
                .apply(div().id(("task-action", index)))
                .mx(px(2.0))
                .px(px(6.0))
                .my(px(1.0))
                .min_h(px(26.0))
                .rounded(px(4.0))
                .flex()
                .items_center()
                // `ColumnSpacing="6"` (the name starts 6px after the box's edge, measured).
                .gap(px(5.0))
                .font_weight(FontWeight::SEMIBOLD)
                .when(is_selected, |d| d.bg(accent_gradient(&p)))
                .when(!is_selected && enabled, |d| d.hover(move |s| s.bg(hover)))
                .child(toggle)
                .child(div().flex_none().text_color(hsla(fg)).child(action.name.clone()))
                .child(div().flex_1().min_w_0().truncate().text_color(hsla(secondary)).child(format!("— {}", action.path)))
                .when(enabled, |d| {
                    d.on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                        sharex_ui::focus::list_clicked(&focus, index, current, window, cx);
                        select(index, window, cx);
                    })
                })
                .relative()
                .when(ring && current == Some(index), |d| d.child(sharex_ui::combo::focus_ring(&p))),
        );
    }
    let list = list.vertical_scroll_bar_inside_border(&scroll, 1.0, cx);
    let overlay = state.read(cx).editor.is_some().then(|| editor_overlay(t, state, window, cx));
    div().w_full().child(list).children(overlay).into_any_element()
}

/// Add..., Edit..., Duplicate and Remove (`ButtonRow`).
fn buttons(t: Target, state: &Entity<ActionsState>, cx: &mut App) -> AnyElement {
    let enabled = t.overrides("UseDefaultActions", cx);
    let p = Theme::get(cx).palette.clone();
    let (add, edit, duplicate, remove) = (state.clone(), state.clone(), state.clone(), state.clone());
    div()
        .mt(px(4.0))
        .flex()
        .gap(px(6.0))
        .child(compact_button("task-action-add", tr(m::TaskSettingsWindow_AddWithEllipsis), enabled, &p, move |window, cx| open_editor(&add, t, None, window, cx)))
        .child(compact_button("task-action-edit", tr(m::TaskSettingsWindow_EditWithEllipsis), enabled, &p, move |window, cx| {
            if let Some(index) = edit.read(cx).selected.filter(|&i| i < actions(t, cx).len()) {
                open_editor(&edit, t, Some(index), window, cx);
            }
        }))
        .child(compact_button("task-action-duplicate", tr(m::TaskSettingsWindow_Duplicate), enabled, &p, move |_, cx| {
            let Some(index) = duplicate.read(cx).selected else { return };
            let mut copied = None;
            update_actions(t, cx, |list| {
                if let Some(a) = list.get(index).cloned() {
                    list.push(a);
                    copied = Some(list.len() - 1);
                }
            });
            if copied.is_some() {
                duplicate.update(cx, |s, cx| {
                    s.selected = copied;
                    cx.notify();
                });
            }
        }))
        .child(compact_button("task-action-remove", tr(m::TaskSettingsWindow_Remove), enabled, &p, move |_, cx| {
            let Some(index) = remove.read(cx).selected else { return };
            update_actions(t, cx, |list| {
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

/// One labelled field of the editor (`TextBlock.action-editor-label` 3px above its `TextBox.form-control`).
fn field(label: &'static str, input: &Entity<InputState>, cx: &App) -> gpui::Div {
    labelled(label, input, sharex_ui::text_menu::input(sharex_ui::a11y::text_input(frame_input(input), label), input), cx)
}

/// [`field`] with the text box given.
fn labelled(label: &'static str, input: &Entity<InputState>, text_box: sharex_ui::text_menu::TextBoxMenu, cx: &App) -> gpui::Div {
    let theme = Theme::get(cx);
    let p = &theme.palette;
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(label))
        .child(settings_text_box_for(&gpui::Focusable::focus_handle(input, cx), true, p, &theme.density).w_full().child(text_box))
}

/// The Arguments box's `ContextMenu` (`AttachActionArgumentsMenu`): `$input` and `$output`, each as
/// `"{token} — {description}"`.
fn argument_tokens() -> [(&'static str, String); 2] {
    use sharex_core::external_program::{INPUT, OUTPUT};
    use sharex_l10n::helpers as h;
    [
        (INPUT, format!("{INPUT} \u{2014} {}", tr(h::ActionsCodeMenuEntry_FilePath_File_path))),
        (OUTPUT, format!("{OUTPUT} \u{2014} {}", tr(h::ActionsCodeMenuEntry_OutputFilePath_File_path_without_extension____Output_file_name_extension_))),
    ]
}

/// The Arguments box with its token menu on a right-click: an item puts its token in place of the selection, at the
/// caret, and gives the box the focus (`InsertArgumentToken`).
fn arguments_box(label: &'static str, args: &Entity<InputState>) -> sharex_ui::text_menu::TextBoxMenu {
    let input = args.downgrade();
    sharex_ui::text_menu::input(sharex_ui::a11y::text_input(frame_input(args), label), args).variables(move |window, _| {
        argument_tokens()
            .into_iter()
            .map(|(token, text)| {
                let input = input.clone();
                sharex_ui::flyout::FlyoutEntry::item(text, "", move |cx| {
                    let input = input.clone();
                    // Menu actions get no window; insert once the click is handled.
                    cx.defer(move |cx| {
                        let _ = window.update(cx, |_, window, cx| {
                            let _ = input.update(cx, |s, cx| {
                                s.replace(token, window, cx);
                                s.focus(window, cx);
                            });
                        });
                    });
                })
            })
            .collect()
    })
}

/// `ActionEditorOverlay`: the modal scrim over the whole window, with the 640px editor in its middle.
fn editor_overlay(t: Target, state: &Entity<ActionsState>, window: &mut Window, cx: &mut App) -> AnyElement {
    let theme = Theme::get(cx).clone();
    let p = theme.palette.clone();
    let editor = state.read(cx).editor.as_ref().expect("the editor is open");
    let title = if editor.index.is_some() { tr(m::TaskSettingsWindow_EditAction) } else { tr(m::TaskSettingsWindow_AddAction) };
    let can_delete_input = !editor.output_extension.read(cx).value().is_empty();
    let (hidden_window, delete_input_file) = (editor.hidden_window, editor.delete_input_file);
    let error = editor.error.clone();
    let focus = editor.focus.clone();
    let (name, path, args, output_extension, extensions) = (editor.name.clone(), editor.path.clone(), editor.args.clone(), editor.output_extension.clone(), editor.extensions.clone());

    let close_state = state.clone();
    let header = div()
        .flex()
        .items_center()
        .gap(px(9.0))
        .child(icon(i::ZAP, 21.0, p.accent_icon))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(div().text_size(px(19.0)).font_weight(FontWeight::SEMIBOLD).text_color(hsla(p.text)).child(title))
                .child(sharex_ui::form::hint(tr(m::TaskSettingsWindow_RunAnExternalProgramAsPartOfACaptureWorkflow), &p).my(px(4.0)).font_weight(FontWeight::NORMAL)),
        )
        .child(
            // `Button.icon-button` (measured 37 x 40).
            sharex_ui::a11y::name(sharex_ui::controls::button_frame("task-action-editor-close", &p, false, false), tr(m::TaskSettingsWindow_Close))
                .button_tip(tr(m::TaskSettingsWindow_Close))
                .w(px(37.0))
                .h(px(40.0))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(i::CLOSE, 16.0, p.text))
                .on_click(move |_, _, cx| close_editor(&close_state, cx)),
        );

    let browse_state = state.clone();
    let path_row = div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(tr(m::TaskSettingsWindow_FilePath)))
        .child(
            div()
                .flex()
                .gap(px(6.0))
                .child(settings_text_box_for(&gpui::Focusable::focus_handle(&path, cx), true, &p, &theme.density).flex_1().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(frame_input(&path), tr(m::TaskSettingsWindow_FilePath)), &path)))
                .child(
                    sharex_ui::a11y::name(sharex_ui::controls::button_frame("task-action-browse", &p, false, false), tr(m::TaskSettingsWindow_BrowseWithEllipsis))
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
    let (hidden_state, delete_state) = (state.clone(), state.clone());
    // The two check boxes wrap onto their own rows when the form is too narrow for both labels, so one never sits over
    // the other.
    let checks = div()
        .flex()
        .flex_wrap()
        .gap(px(18.0))
        .child(check_box("task-action-hidden", tr(m::TaskSettingsWindow_HiddenWindow), hidden_window, true, &p, move |on, _, cx| {
            update_editor(&hidden_state, cx, |e| e.hidden_window = on);
        }))
        // `UpdateDeleteInputFileState`: only with an output extension.
        .child(check_box("task-action-delete-input", tr(m::TaskSettingsWindow_DeleteInputFile), delete_input_file, can_delete_input, &p, move |on, _, cx| {
            update_editor(&delete_state, cx, |e| e.delete_input_file = on);
        }));
    let body_scroll = sharex_ui::focus::keyed_scroll("task-action-editor-body", window, cx);
    let body = div()
        .id("task-action-editor-body")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&body_scroll)
        .pr(px(4.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(field(tr(m::TaskSettingsWindow_Name), &name, cx))
        .child(path_row)
        // The hint's `Margin="0,4"`.
        .child(labelled(tr(m::TaskSettingsWindow_Arguments), &args, arguments_box(tr(m::TaskSettingsWindow_Arguments), &args), cx).child(sharex_ui::form::hint(tr(m::TaskSettingsWindow_RightClickToInsertAnInputOrOutputFileToken), &p).my(px(4.0)).font_weight(FontWeight::NORMAL)))
        .child(field(tr(m::TaskSettingsWindow_OutputFileNameExtensionEmptyUsesTheSameFileName), &output_extension, cx))
        .child(field(tr(m::TaskSettingsWindow_ExtensionFilterExampleJpgPngMp4), &extensions, cx))
        .child(checks)
        .children(error.map(|e| div().font_weight(FontWeight::NORMAL).text_color(hsla(p.task_cancel_border)).child(sharex_ui::line_text::wrapping(e))))
        .vertical_scroll_bar(&body_scroll, cx);
    let (save_state, cancel_state) = (state.clone(), state.clone());
    let footer = div()
        .mt(px(4.0))
        .flex()
        .justify_end()
        .gap(px(8.0))
        .child(compact_button("task-action-save", tr(m::TaskSettingsWindow_Save), true, &p, move |window, cx| save_editor(&save_state, t, window, cx)).min_w(px(84.0)))
        .child(compact_button("task-action-cancel", tr(m::TaskSettingsWindow_Cancel), true, &p, move |_, cx| close_editor(&cancel_state, cx)).min_w(px(84.0)));
    let key_state = state.clone();
    let panel = div()
        .id("task-action-editor")
        .track_focus(&focus)
        // The panel is drawn deferred, where a check box label was measured at the page's size and painted at the default
        // 16, so "Hidden window" ran into the next check box (S1). A size set here holds for both.
        .text_size(px(13.0))
        .w(px(640.0))
        .max_h(px(590.0))
        .p(px(16.0))
        .pb(px(20.0))
        .bg(hsla(p.background_panel))
        .scaled_border(1.0)
        .border_color(hsla(p.border))
        .rounded(px(8.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        // Escape cancels the editor (`OnWindowKeyDown`) rather than closing the window.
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
        gpui::anchored().position_mode(gpui::AnchoredPositionMode::Window).position(point(px(0.0), px(0.0))).child(
            div().w(size.width).h(size.height).relative().child(dialog::modal(panel, &p, move |_, cx| close_editor(&dismiss_state, cx))),
        ),
    )
    .with_priority(5)
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arguments_menu_offers_the_input_and_output_tokens() {
        let items = argument_tokens();
        assert_eq!([items[0].0, items[1].0], ["$input", "$output"]);
        assert_eq!(items[0].1, "$input \u{2014} File path");
        assert_eq!(items[1].1, "$output \u{2014} File path with output file name extension");
    }
    #[test]
    fn a_new_action_starts_on_with_the_quoted_input() {
        let a = sharex_core::external_program::ExternalProgram { is_active: true, ..Default::default() };
        assert!(a.is_active);
        assert_eq!(a.args, "\"$input\"");
    }

    #[test]
    fn the_state_starts_with_nothing_selected() {
        let s = super::ActionsState::new();
        assert!(s.selected.is_none() && s.editor.is_none());
    }
}
