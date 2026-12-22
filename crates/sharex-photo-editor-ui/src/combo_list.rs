//! A `ComboBox` in the editor's look with its list: the Layers panel's blend combo and the options bar's combos.

use sharex_ui::border::ScaledBorder;
use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    canvas, div, prelude::FluentBuilder, px, App, Context, ElementId, InteractiveElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, Window,
};
use sharex_theme::photo_editor::colors as c;
use sharex_ui::hsla;

use crate::controls;
use crate::window::PhotoEditorWindow;

/// What opens and closes a combo's list.
pub type SetOpen = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// What a picked item's index goes to.
pub type Select = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// What a combo shows. `key` names it: its keyboard state, its items and its popup take ids from it.
pub struct Combo {
    pub key: SharedString,
    pub items: Vec<SharedString>,
    pub selected: Option<usize>,
    pub text: SharedString,
    pub open: bool,
    pub enabled: bool,
    pub min_width: f32,
    /// Fluent's own drop-down glyph (the Layers panel's), else the icon set's chevron.
    pub fluent_glyph: bool,
}

/// The combo in the editor window, with [`combo`]'s parts: while its list is closed, the editor's gestures, Space and
/// Tab are the window's.
pub(crate) fn element(
    spec: Combo,
    width: Rc<Cell<f32>>,
    set_open: impl Fn(bool, &mut Window, &mut App) + 'static,
    select: Select,
    window: &mut Window,
    cx: &mut Context<PhotoEditorWindow>,
) -> gpui::Div {
    let open = spec.open && spec.enabled;
    // `OnKeyDownTunnel` runs before the combo's own keys: while its list is closed, Space, Tab and the editor's gestures
    // are the window's (a closed `ComboBox` isn't text input), and only the rest reach the combo.
    combo(spec, width, Rc::new(set_open), select, window, cx)
        .capture_key_down(cx.listener(move |v, e: &gpui::KeyDownEvent, window, cx| {
            // The editor takes no keys while a dialog of its is open.
            if PhotoEditorWindow::dialog_open(window, cx) {
                cx.stop_propagation();
                return;
            }
            if !open && v.open_menu_is_none() && v.run_shortcut(e, window, cx) {
                cx.stop_propagation();
            }
        }))
        .capture_action(cx.listener(move |v, _: &sharex_ui::focus::FocusNextControl, window, cx| {
            // No Tab while a dialog is open or slow work runs.
            if PhotoEditorWindow::dialog_open(window, cx) || v.tools.busy {
                cx.stop_propagation();
                return;
            }
            // While a type layer is edited, Tab moves the keyboard on (the window's handler), not `TogglePanels`.
            if !open && v.open_menu_is_none() && v.text_editing.is_none() {
                cx.stop_propagation();
                v.toggle_panels(cx);
            }
        }))
}

/// The combo, its list under it while `open`, and the keys as every combo box has them, in any view (the editor's
/// window, a dialog's form). `set_open` opens and closes it, `select` takes a picked item's index; `width` keeps the
/// box's drawn width for the list. The caller sizes the returned element.
pub fn combo<V: 'static>(spec: Combo, width: Rc<Cell<f32>>, set_open: SetOpen, select: Select, window: &mut Window, cx: &mut Context<V>) -> gpui::Div {
    let Combo { key, items, selected, text, open, enabled, min_width, fluent_glyph } = spec;
    let open = open && enabled;
    // The editor is always dark: its own palette, whatever ShareX's theme is.
    let mut palette = crate::controls::editor_palette(cx);
    let (accent, accent_text) = (palette.accent, palette.accent_foreground);
    // The keyboard as every combo box has it (`sharex_ui::combo`): Enter, Space, F4 and Alt+arrows open and close it,
    // the arrows select or move the highlight, Escape closes it, Tab closes it and moves on, typing finds an item; its
    // focus fill over the editor's field colours.
    palette.control_background = c::FIELD;
    palette.border = c::FIELD_BORDER;
    let keys_key: SharedString = format!("{key}-keys").into();
    let nav = sharex_ui::combo::state(ElementId::Name(keys_key.clone()), window, cx);
    let keys = sharex_ui::combo::ComboKeys::new(
        open,
        items.clone(),
        selected,
        {
            let set_open = set_open.clone();
            move |o, w, cx| set_open(o, w, cx)
        },
        {
            let select = select.clone();
            move |j, w, cx| select(j, w, cx)
        },
    )
    .enabled(enabled);
    let trigger = if fluent_glyph && !enabled {
        controls::combo_box_fluent_disabled(ElementId::Name(key.clone()), text, min_width)
    } else if fluent_glyph {
        controls::combo_box_fluent(ElementId::Name(key.clone()), text, min_width)
    } else {
        controls::combo_box(ElementId::Name(key.clone()), text, min_width)
    };
    let trigger = trigger.w_full().when(enabled, |d| {
        let set_open = set_open.clone();
        let keys_key = keys_key.clone();
        d.on_click(move |e, window, cx| {
            if sharex_ui::dismiss::just_closed(&keys_key, e) {
                return;
            }
            set_open(!open, window, cx);
        })
    });
    let trigger = sharex_ui::combo::keyboard(trigger, &nav, keys, &palette, window, cx);
    let focus_palette = palette.clone();
    let list_keys = nav.read(cx).list();
    let list_width = width.get().max(min_width);
    let list = open.then(|| {
        let rows = items.iter().enumerate().map(|(j, item)| {
            let select = select.clone();
            // Fluent's focus look only once the keyboard has moved the highlight.
            let highlighted = list_keys.ring && list_keys.highlight == Some(j);
            div()
                .id(ElementId::named_usize(format!("{key}-item"), j))
                .min_h(px(22.0))
                .px(px(10.0))
                .py(px(2.0))
                .flex()
                .items_center()
                .whitespace_nowrap()
                .when(Some(j) == selected, |d| d.bg(hsla(c::PRESSED)).text_color(hsla(c::WHITE)).font_weight(gpui::FontWeight::SEMIBOLD))
                // Fluent's focus rectangle on the item the keyboard moved to.
                .when(highlighted, |d| d.relative().child(sharex_ui::combo::focus_ring(&focus_palette)))
                .hover(move |s| s.bg(hsla(accent)).text_color(hsla(accent_text)))
                .on_click(move |_, window, cx| select(j, window, cx))
                .child(item.clone())
        });
        // Under the box from its outer left edge, as wide as the box at least; the theme's `MaxDropDownHeight` 420,
        // with the `ScrollViewer`'s bar. The reference's list is a window of its own that may go past the editor's;
        // drawn inside it here, a list with no room below moves up to fit.
        let scroll = list_keys.scroll.clone();
        let rows = div()
            .id(ElementId::Name(format!("{key}-list").into()))
            .flex_1()
            .max_h(px(418.0))
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .py(px(3.0))
            .flex()
            .flex_col()
            .children(rows);
        let list = sharex_ui::scroll_bar::ScrollBarExt::vertical_scroll_bar(div().relative().w_full().flex().child(rows), &scroll, cx);
        div().absolute().top(px(21.0)).left(px(-1.0)).child(
            sharex_ui::dismiss::popup(
                gpui::anchored().snap_to_window_with_margin(px(4.0)).child(
                    div()
                        .id(ElementId::Name(format!("{key}-popup").into()))
                        .occlude()
                        .min_w(px(list_width))
                        .rounded(px(3.0))
                        .scaled_border(1.0)
                        .border_color(hsla(c::GUTTER))
                        .bg(hsla(c::MENU))
                        .text_size(px(12.0))
                        .text_color(hsla(c::TEXT))
                        .child(list),
                ),
            )
            .with_priority(4),
        )
    });
    let measured = canvas(move |b, _, _| width.set(f32::from(b.size.width)), |_, _, _, _| {}).absolute().inset_0();
    div().relative().child(measured).child(trigger.children(list))
}
