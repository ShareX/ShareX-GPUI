//! The canvas's context menu (`PhotoEditorWindow.ShowCanvasContextMenu`, #1219): a right press on the canvas view
//! opens it at the pointer, with the selection commands when there is a selection and the history and layer ones
//! when there isn't.

use crate::window::PhotoEditorWindow;
use gpui::{Context, MouseDownEvent, Window};
use sharex_ui::flyout::FlyoutEntry;

/// The menu's commands for a document with or without a selection; `None` is a separator.
pub(crate) fn items(has_selection: bool) -> &'static [Option<&'static str>] {
    if has_selection {
        &[
            Some("select.deselect"),
            Some("select.inverse"),
            Some("select.modify.feather"),
            Some("select.selectAndMask"),
            None,
            Some("layer.newViaCopy"),
            Some("layer.newViaCut"),
            Some("edit.fill"),
            Some("edit.stroke"),
            Some("edit.contentAwareFill"),
            Some("edit.freeTransform"),
            Some("paths.fromSelection"),
        ]
    } else {
        &[
            Some("select.all"),
            Some("select.reselect"),
            None,
            Some("edit.undo"),
            Some("edit.redo"),
            Some("edit.paste"),
            None,
            Some("edit.freeTransform"),
            Some("layer.duplicate"),
        ]
    }
}

/// An item's text and whether it shows enabled. The reference's items are plain `MenuItem`s with a click handler, so
/// each shows enabled whatever the state, and `Execute` does nothing for one that can't run now (Reselect with no
/// earlier selection, Undo with no history); only a command with no port yet shows disabled here.
pub(crate) fn item(id: &str) -> Option<(String, bool)> {
    let command = crate::commands::get(id)?;
    Some((command.text.clone(), crate::actions::ported(id)))
}

impl PhotoEditorWindow {
    /// `CanvasView.OnPointerPressed` with the right button: the canvas takes the focus and, with a document open, the
    /// menu opens at the pointer; the tool never hears the press. A right press while the left or middle button is
    /// held does nothing (Avalonia raises no second press), nor while slow work runs (its overlay takes the press).
    pub(crate) fn on_right_press(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        cx.stop_propagation();
        if self.active.is_none() || self.tools.pointer_down || self.tools.busy || self.panning() {
            return;
        }
        self.open_canvas_menu(e.position, window, cx);
    }

    /// `ShowCanvasContextMenu` at `at`: built from the state now, in the dock's menu slot, so it closes like the other
    /// context menus (the closing press goes on) and keeps its keys while open.
    fn open_canvas_menu(&mut self, at: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let has_selection = self.active_doc().is_some_and(|d| d.selection().is_some());
        let entries = items(has_selection)
            .iter()
            .filter_map(|id| match id {
                None => Some(FlyoutEntry::Separator),
                Some(id) => item(id).map(|(text, enabled)| FlyoutEntry::item(text, "", Self::run_later(id, window)).enabled(enabled)),
            })
            .collect();
        self.open_flyout(at, entries, true, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(has_selection: bool) -> Vec<String> {
        items(has_selection).iter().map(|id| id.map_or_else(|| "-".to_string(), |id| item(id).unwrap().0)).collect()
    }

    #[test]
    fn with_a_selection_the_menu_has_the_selection_commands() {
        let expected = [
            "Deselect",
            "Inverse",
            "Feather...",
            "Select and Mask...",
            "-",
            "Layer via Copy",
            "Layer via Cut",
            "Fill...",
            "Stroke...",
            "Content-Aware Fill",
            "Free Transform",
            "Make Work Path",
        ];
        assert_eq!(texts(true), expected);
    }

    #[test]
    fn without_a_selection_the_menu_has_the_history_and_layer_commands() {
        let expected = ["All", "Reselect", "-", "Undo", "Redo", "Paste", "-", "Free Transform", "Duplicate Layer"];
        assert_eq!(texts(false), expected);
    }

    #[test]
    fn every_item_is_ported_and_shows_enabled() {
        // As the reference's plain `MenuItem`s: enabled in every state, also where the command can't run now.
        for has_selection in [true, false] {
            for id in items(has_selection).iter().flatten() {
                assert_eq!(item(id).map(|(_, enabled)| enabled), Some(true), "{id}");
            }
        }
    }
}
