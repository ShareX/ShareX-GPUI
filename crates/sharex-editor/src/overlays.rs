//! The editor's overlays: the toast, the context menu and the dialogs.

use crate::view::{EditorView, InsertPlacement, Modal};
use gpui::{
    div, px, App, Context, CursorStyle, InteractiveElement, IntoElement, MouseButton, ParentElement,
    StatefulInteractiveElement, Styled, Window,
};
use sharex_l10n::{image_editor as s, tr};
use sharex_ui::menu::{Menu, MenuEntry, MenuStyle};
use sharex_ui::{hsla, icon, Theme};
use sharex_theme::Rgba8;

impl EditorView {
    /// The toast (`Border.app-toast`): `Background.Popup`, 1px border, radius 8, padding 14,10, shadow
    /// `0 14 28 -16 #70000000`; an 18px accent icon 10px from the wrapped text, a TextBlock in `Text` (13px semibold,
    /// the global TextBlock style); 68px above the bottom.
    pub(crate) fn notification_element(&self, p: &sharex_theme::Palette, scale: f32, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let n = self.notification.as_ref()?;
        let lines: Vec<String> = n.text.split('\n').map(str::to_string).collect();
        Some(
            div()
                .absolute()
                .bottom(px(68.0))
                .left(px(16.0))
                .right(px(16.0))
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("notification")
                        .cursor(CursorStyle::PointingHand)
                        .bg(hsla(p.background_popup))
                        .border_1()
                        .border_color(hsla(p.border))
                        .rounded(px(8.0))
                        .px(px(14.0))
                        .py(px(10.0))
                        // `Border.app-toast`.
                        .shadow(vec![sharex_ui::shadow::from_avalonia(scale, 0.0, 14.0, 28.0, -16.0, Rgba8::argb(0x70000000))])
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .on_hover(cx.listener(|this, hovered: &bool, _, _| this.notification_hovered = *hovered))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.notification = None;
                                this.notification_hovered = false;
                                cx.notify();
                            }),
                        )
                        .children(n.icon.map(|k| icon(k, 18.0, p.accent_icon)))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .text_color(hsla(p.text))
                                .text_size(px(13.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .children(lines.into_iter().map(|l| div().child(sharex_ui::line_text::wrapping(l)))),
                        ),
                )
                .into_any_element(),
        )
    }

    /// `EditorContextMenu`.
    pub(crate) fn context_menu_element(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let position = self.context_menu?;
        let view = cx.entity();
        let entries = self.context_menu_entries(cx);
        let dismiss = view;
        // At the pointer; the menu keeps itself on the screen, past the window's edge where it can ([`Menu`]).
        Some(
            gpui::deferred(
                gpui::anchored().position(position).child(Menu::new("editor-context-menu", entries, MenuStyle::Context).on_dismiss(
                    move |_, cx| {
                        dismiss.update(cx, |v, cx| {
                            v.context_menu = None;
                            cx.notify();
                        })
                    },
                )),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    /// The entries of the context menu, with the gestures as the system names them (Cmd for Ctrl on macOS, #1575).
    pub(crate) fn context_menu_entries(&self, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        use sharex_icons::app as i;
        let view = cx.entity();
        let has_selection = self.editor.selected().is_some();
        let has_annotations = !self.editor.document.annotations.is_empty();
        type Command = fn(&mut EditorView, &mut Window, &mut Context<EditorView>);
        let item = |icon: &'static str, label: &'static str, gesture: &'static str, f: Command| {
            let v = view.clone();
            MenuEntry::item(Some(icon), label, Some(&sharex_ui::keys::shortcut_text(gesture)), move |w, cx| v.update(cx, |this, cx| f(this, w, cx)))
        };
        let toggle_label = if self.toolbars_hidden { tr(s::MainViewModel_ShowToolbars) } else { tr(s::MainViewModel_HideToolbars) };
        vec![
            item(i::UNDO, tr(s::EditorView_Undo), "Ctrl+Z", |v, w, cx| {
                let c = v.editor.undo();
                v.apply_changes(c, w, cx)
            })
            .enabled(self.editor.can_undo()),
            item(i::REDO, tr(s::EditorView_Redo), "Ctrl+Y", |v, w, cx| {
                let c = v.editor.redo();
                v.apply_changes(c, w, cx)
            })
            .enabled(self.editor.can_redo()),
            MenuEntry::Separator,
            item(i::TRASH, tr(s::EditorView_Delete), "Delete", |v, w, cx| {
                let c = v.editor.delete_selected();
                v.apply_changes(c, w, cx)
            })
            .enabled(has_selection),
            item(i::CLEAR_ALL, tr(s::EditorView_Deleteall), "Shift+Delete", |v, w, cx| {
                let c = v.editor.clear_annotations();
                v.apply_changes(c, w, cx)
            })
            .enabled(has_annotations),
            item(i::LAYERS, tr(s::EditorView_Flatten), "Ctrl+Shift+F", |v, w, cx| v.flatten_image(w, cx)).enabled(has_annotations),
            MenuEntry::Separator,
            item(i::SCISSORS, tr(s::EditorView_Cut), "Ctrl+X", |v, w, cx| v.cut_annotation(w, cx)).enabled(has_selection),
            item(i::CLIPBOARD, tr(s::EditorView_Copy), "Ctrl+Shift+C", |v, _, _| v.copy_annotation()).enabled(has_selection),
            item(i::CLIPBOARD_PASTE, tr(s::EditorView_Paste), "Ctrl+V", |v, w, cx| v.paste(w, cx)),
            item(i::DUPLICATE, tr(s::EditorView_Duplicate), "Ctrl+D", |v, w, cx| {
                let c = v.editor.duplicate_selected();
                v.apply_changes(c, w, cx)
            })
            .enabled(has_selection),
            MenuEntry::Separator,
            item(i::BRING_TO_FRONT, tr(s::EditorView_Bringtofront), "Home", |v, w, cx| {
                let c = v.editor.reorder_selected(true, true);
                v.apply_changes(c, w, cx)
            })
            .enabled(has_selection),
            item(i::BRING_FORWARD, tr(s::EditorView_Bringforward), "PageUp", |v, w, cx| {
                let c = v.editor.reorder_selected(true, false);
                v.apply_changes(c, w, cx)
            })
            .enabled(has_selection),
            item(i::SEND_BACKWARD, tr(s::EditorView_Sendbackward), "PageDown", |v, w, cx| {
                let c = v.editor.reorder_selected(false, false);
                v.apply_changes(c, w, cx)
            })
            .enabled(has_selection),
            item(i::SEND_TO_BACK, tr(s::EditorView_Sendtoback), "End", |v, w, cx| {
                let c = v.editor.reorder_selected(false, true);
                v.apply_changes(c, w, cx)
            })
            .enabled(has_selection),
            MenuEntry::Separator,
            item(i::CHEVRONS_UP_DOWN, toggle_label, "Ctrl+H", |v, _, cx| {
                v.toolbars_hidden = !v.toolbars_hidden;
                cx.notify();
            }),
        ]
    }

    /// The open dialog over the editor.
    pub(crate) fn modal_element(&self, viewport: gpui::Size<gpui::Pixels>, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        use sharex_ui::dialog::{dialog_frame, modal, option_button};
        let p = Theme::get(cx).palette.clone();
        let view = cx.entity();
        match &self.modal {
            Some(Modal::InsertImage { .. }) => {}
            Some(Modal::Emoji { picker, .. }) => {
                let close = move |window: &mut Window, cx: &mut App| {
                    view.update(cx, |v, cx| {
                        v.modal = None;
                        window.focus(&v.focus, cx);
                        cx.notify();
                    })
                };
                return Some(modal(picker.clone(), &p, close).into_any_element());
            }
            Some(Modal::ConfirmExit) => return Some(self.confirm_exit_dialog(&p, cx)),
            Some(Modal::NewImage(_)) => return self.new_image_dialog(&p, viewport, cx),
            Some(Modal::StartScreen(_)) => return self.start_screen_dialog(&p, cx),
            None => return None,
        }
        fn choose(placement: InsertPlacement, cx: &mut Context<EditorView>) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
            cx.listener(move |this: &mut EditorView, _: &gpui::ClickEvent, window, cx| {
                if let Some(Modal::InsertImage { image, path }) = this.modal.take() {
                    this.insert_image_with(image, path, placement, window, cx);
                }
            })
        }
        // `InsertImageDialogView`: width 380, margin 20, spacing 12.
        let body = div()
            .m(px(20.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                option_button("insert-center", sharex_icons::app::LOCATE, tr(s::InsertImageDialogView_Center), tr(s::InsertImageDialogView_CenterDescription), &p)
                    .on_click(choose(InsertPlacement::Center, cx)),
            )
            .child(
                option_button("insert-below", sharex_icons::app::ARROW_DOWN_TO_LINE, tr(s::InsertImageDialogView_Below), tr(s::InsertImageDialogView_BelowDescription), &p)
                    .on_click(choose(InsertPlacement::CanvasExpandDown, cx)),
            )
            .child(
                option_button("insert-right", sharex_icons::app::ARROW_RIGHT_TO_LINE, tr(s::InsertImageDialogView_Right), tr(s::InsertImageDialogView_RightDescription), &p)
                    .on_click(choose(InsertPlacement::CanvasExpandRight, cx)),
            );
        let close = move |_: &mut Window, cx: &mut App| {
            view.update(cx, |v, cx| {
                v.modal = None;
                cx.notify();
            })
        };
        let close = std::rc::Rc::new(close);
        let c1 = close.clone();
        let frame = dialog_frame(tr(s::InsertImageDialogView_Title), 380.0, body, cx, move |w, cx| c1(w, cx));
        Some(modal(frame, &p, move |w, cx| close(w, cx)).into_any_element())
    }
}

/// An answer to the exit confirmation typed on the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExitAnswer {
    Yes,
    No,
}

/// `ConfirmationDialogView.OnTopLevelKeyDown`: which button a key answers. Y and N always work, like a Windows message
/// box; the first letter of the translated button (`yes`, `no`) works too (J for "Ja", O for "Oui") unless both
/// buttons share it. `key` is the key's name and `typed` the text it types.
pub(crate) fn exit_answer_for_key(key: &str, typed: Option<&str>, yes: &str, no: &str) -> Option<ExitAnswer> {
    fn first_letter(label: &str) -> Option<String> {
        label.chars().next().map(|c| c.to_lowercase().collect())
    }
    let typed: Option<String> = typed.filter(|t| !t.is_empty()).map(str::to_lowercase);
    let answers = |physical: &str, label: &str, other: &str| {
        if key.eq_ignore_ascii_case(physical) {
            return true;
        }
        let (Some(typed), Some(first)) = (typed.as_deref(), first_letter(label)) else { return false };
        first_letter(other).as_deref() != Some(first.as_str()) && typed == first
    };
    if answers("y", yes, no) {
        Some(ExitAnswer::Yes)
    } else if answers("n", no, yes) {
        Some(ExitAnswer::No)
    } else {
        None
    }
}

impl EditorView {
    /// Answers the exit confirmation: Yes saves and closes the editor (`SaveAndCloseAfterConfirmationAsync`), No
    /// closes it without saving.
    pub(crate) fn answer_exit(&mut self, answer: ExitAnswer, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.modal, Some(Modal::ConfirmExit)) {
            return;
        }
        self.modal = None;
        cx.notify();
        match answer {
            ExitAnswer::Yes => self.save_then_close(window, cx),
            ExitAnswer::No => self.close_now(window, cx),
        }
    }

    /// `ConfirmationDialogView`: 400px, a 15px title on the toolbar background, a 40px warning sign 25px from the
    /// message, and Yes, No and Cancel on the right. Yes saves and closes, No closes, Cancel or a click outside keeps
    /// editing.
    fn confirm_exit_dialog(&self, p: &sharex_theme::Palette, cx: &mut Context<Self>) -> gpui::AnyElement {
        let hover = hsla(p.control_background_hover);
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .h(px(40.0))
                .px(px(20.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.0))
                .border_1()
                .border_color(hsla(p.border))
                .bg(hsla(p.control_background))
                .hover(move |s| s.bg(hover))
                .cursor_pointer()
                .child(label)
        };
        let dialog = div()
            .id("confirm-exit")
            .w(px(400.0))
            .bg(hsla(p.background_panel))
            .border_1()
            .border_color(hsla(p.border))
            .rounded(px(4.0))
            .overflow_hidden()
            // No shadow: `ConfirmationDialogView` declares `BoxShadow="0 4 10 0 #40000000"`, but none shows around it in the modal host (measured on Windows, #1751).
            .flex()
            .flex_col()
            .child(div().bg(hsla(p.background_toolbar)).border_b_1().border_color(hsla(p.border)).px(px(14.0)).py(px(8.0)).text_size(px(15.0)).child(tr(s::ConfirmationDialogView_Title)))
            .child(
                div()
                    .p(px(25.0))
                    .flex()
                    .items_center()
                    .gap(px(25.0))
                    .child(div().text_size(px(40.0)).child("\u{26A0}\u{FE0F}"))
                    .child(div().flex_1().min_w_0().child(sharex_ui::line_text::wrapping(tr(s::ConfirmationDialogView_Message)))),
            )
            .child(
                div()
                    .bg(hsla(p.background_toolbar))
                    .border_t_1()
                    .border_color(hsla(p.border))
                    .p(px(10.0))
                    .flex()
                    .justify_end()
                    .gap(px(5.0))
                    .child(button("confirm-yes", tr(s::ConfirmationDialogView_Yes)).on_click(cx.listener(|this, _, window, cx| this.answer_exit(ExitAnswer::Yes, window, cx))))
                    .child(button("confirm-no", tr(s::ConfirmationDialogView_No)).on_click(cx.listener(|this, _, window, cx| this.answer_exit(ExitAnswer::No, window, cx))))
                    .child(button("confirm-cancel", tr(s::ConfirmationDialogView_Cancel)).on_click(cx.listener(|this, _, _, cx| {
                        this.modal = None;
                        cx.notify();
                    }))),
            );
        let view = cx.entity();
        sharex_ui::dialog::modal(dialog, p, move |_, cx| {
            view.update(cx, |v, cx| {
                v.modal = None;
                cx.notify();
            })
        })
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{exit_answer_for_key, ExitAnswer};

    #[test]
    fn y_and_n_always_answer_the_exit_confirmation() {
        assert_eq!(exit_answer_for_key("y", Some("y"), "Yes", "No"), Some(ExitAnswer::Yes));
        assert_eq!(exit_answer_for_key("y", Some("Y"), "Yes", "No"), Some(ExitAnswer::Yes));
        assert_eq!(exit_answer_for_key("n", Some("n"), "Yes", "No"), Some(ExitAnswer::No));
        // The key, not the character: Y on a layout that types something else still answers Yes.
        assert_eq!(exit_answer_for_key("y", Some("\u{43d}"), "Yes", "No"), Some(ExitAnswer::Yes));
        assert_eq!(exit_answer_for_key("x", Some("x"), "Yes", "No"), None);
        assert_eq!(exit_answer_for_key("escape", None, "Yes", "No"), None);
    }

    #[test]
    fn the_first_letter_of_a_translated_button_answers_unless_both_share_it() {
        // French: O answers Oui, N answers Non.
        assert_eq!(exit_answer_for_key("o", Some("o"), "Oui", "Non"), Some(ExitAnswer::Yes));
        // German: J answers Ja.
        assert_eq!(exit_answer_for_key("j", Some("J"), "Ja", "Nein"), Some(ExitAnswer::Yes));
        // Czech: A answers Ano.
        assert_eq!(exit_answer_for_key("a", Some("a"), "Ano", "Ne"), Some(ExitAnswer::Yes));
        // Arabic: the typed letter, whatever the key's name.
        assert_eq!(exit_answer_for_key("m", Some("\u{646}"), "\u{646}\u{639}\u{645}", "\u{644}\u{627}"), Some(ExitAnswer::Yes));
        assert_eq!(exit_answer_for_key("g", Some("\u{644}"), "\u{646}\u{639}\u{645}", "\u{644}\u{627}"), Some(ExitAnswer::No));
        // Both start with the same letter: only Y and N answer.
        assert_eq!(exit_answer_for_key("s", Some("s"), "Si", "Salir"), None);
        assert_eq!(exit_answer_for_key("y", Some("y"), "Si", "Salir"), Some(ExitAnswer::Yes));
        // English: other letters answer nothing.
        assert_eq!(exit_answer_for_key("e", Some("e"), "Yes", "No"), None);
    }
}
