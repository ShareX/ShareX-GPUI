//! The Photo editor's panels in the shared dock ([`crate::dock_view`]): the History panel (`HistoryPanel.cs`), and
//! what the dock asks of the window (titles, bodies, the menu's texts).

use sharex_ui::border::ScaledBorder;
use sharex_ui::tooltip::TooltipExt as _;
use crate::side_panels::footer_button;
use crate::dock;
use crate::dock_view::{DockHost, DockState, DockTexts};
use crate::window::PhotoEditorWindow;
use gpui::prelude::FluentBuilder;
use gpui::{div, px, AnyElement, AppContext as _, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, Pixels, Point, StatefulInteractiveElement, Styled, Window};
use sharex_icons::photo_editor as icons;
use sharex_l10n::{photo_editor as s, tr};
use sharex_theme::photo_editor::colors as c;
use sharex_photo_editor::history::EntryId;
use sharex_theme::Rgba8;
use sharex_ui::flyout::{FlyoutEntry, FlyoutMenu};
use sharex_ui::{hsla, icon};

/// `Brushes.Gray`: the line under the History panel's snapshots.
const SNAPSHOT_LINE: Rgba8 = Rgba8::rgb(0x808080);
/// The History rows' source column border.
const SOURCE_BORDER: Rgba8 = Rgba8::rgb(0x282828);

impl DockHost for PhotoEditorWindow {
    fn dock(&mut self) -> &mut DockState {
        &mut self.dock
    }

    fn dock_ref(&self) -> &DockState {
        &self.dock
    }

    fn panel_title(&self, id: &str) -> &'static str {
        dock::title(id).map(tr).unwrap_or_default()
    }

    /// A panel's body.
    fn panel_body(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // While a new type layer's text is edited, the Layers panel shows the layers as before the click that made it.
        let frozen = crate::text_editing::panel_freezes(id).then(|| self.active.and_then(|i| self.frozen_layers(i).map(|(layer, focus)| (i, layer, focus.cloned())))).flatten();
        let Some((i, layer, focus)) = frozen else { return self.panel_content(id, window, cx) };
        let live = focus.map(|f| f.swap_into(&mut self.docs[i].doc));
        self.layers.hidden_row = Some(layer);
        let body = self.panel_content(id, window, cx);
        self.layers.hidden_row = None;
        if let Some(live) = live {
            live.swap_into(&mut self.docs[i].doc);
        }
        body
    }

    fn dock_texts(&self) -> DockTexts {
        DockTexts {
            menu_icon: icons::PANEL_MENU,
            menu_tip: tr(s::PanelDock_PanelMenuTip),
            move_to_group: tr(s::PanelDock_MoveToGroupWith),
            move_to_new_group: tr(s::PanelDock_MoveToNewGroup),
            expand: tr(s::PanelDock_ExpandPanelGroup),
            collapse: tr(s::PanelDock_CollapsePanelGroup),
            close_panel: tr(s::EditorCommands_Close),
            close_tab_group: tr(s::PanelDock_CloseTabGroup),
        }
    }
}

impl PhotoEditorWindow {
    /// A panel's body as drawn from the document.
    fn panel_content(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match id {
            "history" => self.history_panel(cx).into_any_element(),
            "layers" => self.layers_panel(window, cx),
            "channels" => self.channels_panel(window, cx),
            "paths" => self.paths_panel(cx),
            "navigator" => self.navigator_panel(window, cx),
            "info" => self.info_panel(cx),
            "color" => self.color_panel(window, cx),
            "swatches" => self.swatches_panel(window, cx),
            "adjustments" => self.adjustments_panel(cx),
            "brushes" => self.brushes_panel_view(window, cx),
            "properties" => self.properties_panel(window, cx),
            _ => div().flex_1().into_any_element(),
        }
    }
}

/// `HistoryIcon`: an icon for a history state from its operation's name. The states are named in the UI language and
/// the icon is chosen by the English words of the name, so a name that is a catalog string is matched by its English
/// text; others (a count in the name, an English name) by themselves. Kept per name, as the panel draws every state.
pub fn history_icon(name: &str) -> &'static str {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static ICONS: Mutex<Option<(&'static str, HashMap<String, &'static str>)>> = Mutex::new(None);
    let mut icons = ICONS.lock().unwrap_or_else(|e| e.into_inner());
    let language = sharex_l10n::language();
    if icons.as_ref().is_none_or(|(l, _)| *l != language) {
        *icons = Some((language, HashMap::new()));
    }
    let (_, map) = icons.as_mut().expect("just set");
    if let Some(icon) = map.get(name) {
        return icon;
    }
    let english = sharex_l10n::english_of(s::CATALOG, name).unwrap_or(name);
    let icon = icon_for_english(english);
    map.insert(name.to_string(), icon);
    icon
}

/// [`history_icon`] for a name in English.
fn icon_for_english(name: &str) -> &'static str {
    let n = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    if has(&["open", "new document", "duplicate image"]) {
        icons::NEW_DOCUMENT
    } else if has(&["brush", "pencil", "paint", "stamp", "healing", "smudge", "blur", "dodge", "burn", "sponge"]) {
        icons::BRUSH
    } else if has(&["eras"]) {
        icons::ERASER
    } else if has(&["select", "marquee", "lasso", "wand", "deselect"]) {
        icons::RECTANGULAR_MARQUEE
    } else if has(&["type", "text"]) {
        icons::HORIZONTAL_TYPE
    } else if has(&["move", "nudge", "align"]) {
        icons::MOVE
    } else if has(&["crop", "trim"]) {
        icons::CROP
    } else if has(&["transform", "rotate", "flip", "scale"]) {
        icons::FREE_TRANSFORM
    } else if has(&["gradient"]) {
        icons::GRADIENT
    } else if has(&["fill", "bucket"]) {
        icons::PAINT_BUCKET
    } else if has(&["layer", "merge", "flatten", "group"]) {
        icons::NEW_LAYER
    } else if has(&["shape", "rectangle", "ellipse", "polygon"]) {
        icons::RECTANGLE
    } else if has(&["path", "pen", "anchor"]) {
        icons::PEN
    } else {
        icons::ADJUSTMENT
    }
}

impl PhotoEditorWindow {
    /// `HistoryPanel`: the snapshots, a line, then the states (the current one selected, the ones after it dim), each
    /// with the history brush's source column; under them New Document, New Snapshot and Delete States.
    fn history_panel(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let mut rows: Vec<AnyElement> = Vec::new();
        // The row of the current state, when the history changed since the last frame.
        let mut reveal = None;
        if let Some(i) = self.active {
            let history = self.docs[i].doc.history();
            // The revision changes with every step, undo, purge and snapshot, also once the list is full and a new
            // step drops the oldest.
            let shown = (self.docs[i].id, history.revision());
            if self.dock.history_shown != Some(shown) {
                // Until the list has been laid out, GPUI drops the request: it is asked again on the next frame.
                if self.dock.history_scroll.bounds().size.height > gpui::px(0.0) {
                    self.dock.history_shown = Some(shown);
                }
                let line = usize::from(!history.snapshots().is_empty());
                reveal = usize::try_from(history.index()).ok().map(|n| history.snapshots().len() + line + n);
            }
            let source = history.source().map(|e| e.id());
            for (n, snap) in history.snapshots().iter().enumerate() {
                rows.push(Self::history_row(("pe-history-snapshot", n), snap.name.clone(), icons::SNAPSHOT, true, false, false, source == Some(snap.id()), HistoryTarget::Snapshot(n, snap.id()), cx));
            }
            if !history.snapshots().is_empty() {
                rows.push(div().h(px(1.0)).my(px(2.0)).bg(hsla(SNAPSHOT_LINE)).into_any_element());
            }
            let current = history.index();
            for (n, entry) in history.entries().iter().enumerate() {
                let future = n as i32 > current;
                rows.push(Self::history_row(
                    ("pe-history-entry", n),
                    entry.name.clone(),
                    history_icon(&entry.name),
                    false,
                    n as i32 == current,
                    future,
                    source == Some(entry.id()),
                    HistoryTarget::Entry(n as i32, entry.id()),
                    cx,
                ));
            }
        }
        let footer = div()
            .flex_none()
            .m(px(4.0))
            .flex()
            .justify_end()
            .gap(px(2.0))
            .child(footer_button("pe-history-new", icons::NEW_DOCUMENT, s::HistoryPanel_NewDocumentTip).on_click(cx.listener(|v, _, window, cx| v.execute("image.duplicate", window, cx))))
            .child(footer_button("pe-history-snapshot", icons::SNAPSHOT, s::HistoryPanel_NewSnapshotTip).on_click(cx.listener(|v, _, _, cx| {
                if let Some(i) = v.active {
                    v.docs[i].doc.create_snapshot(None);
                }
                cx.notify();
            })))
            .child(footer_button("pe-history-delete", icons::TRASH, s::HistoryPanel_DeleteStatesTip).on_click(cx.listener(|v, _, _, cx| {
                if let Some(i) = v.active {
                    v.docs[i].doc.history_mut().discard_redo();
                }
                cx.notify();
            })));
        let scroll = self.dock.history_scroll.clone();
        // `Refresh` keeps the current state visible (`BringIntoView`, as little as it takes). The rows are the scroll
        // viewer's own children, so it can find them.
        if let Some(row) = reveal {
            scroll.scroll_to_item(row);
        }
        let list = div().id("pe-history-list").flex_1().min_h_0().overflow_y_scroll().track_scroll(&scroll).flex().flex_col().children(rows.into_iter().map(|row| div().flex_none().child(row)));
        // The `ScrollViewer`'s bar beside the list.
        let list = sharex_ui::scroll_bar::ScrollBarExt::vertical_scroll_bar(div().relative().flex_1().min_h_0().flex().child(list), &scroll, cx);
        div().flex_1().min_h_0().flex().flex_col().child(list).child(footer)
    }

    #[allow(clippy::too_many_arguments)]
    fn history_row(
        id: impl Into<gpui::ElementId>,
        name: String,
        key: &'static str,
        snapshot: bool,
        current: bool,
        future: bool,
        is_source: bool,
        target: HistoryTarget,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let dim = if future { 0.45 } else { 1.0 };
        // Left: the history brush's source, which a press sets.
        let view = cx.entity().downgrade();
        let source = sharex_ui::a11y::ControlA11y::radio_button(tr(s::HistoryPanel_HistoryBrushSourceTip), is_source).apply(div().id(("pe-history-source", target.key())));
        let source = sharex_ui::a11y::on_press_request(source, {
            let view = view.clone();
            move |_, cx| {
                let _ = view.update(cx, |v, cx| {
                    if let Some(i) = v.active {
                        v.docs[i].doc.history_mut().set_source(Some(target.id()));
                    }
                    cx.notify();
                });
            }
        })
            .flex_none()
            .size(px(22.0))
            .flex()
            .items_center()
            .justify_center()
            .scaled_border_r(1.0)
            .border_color(hsla(SOURCE_BORDER))
            .cursor_pointer()
            .when(is_source, |d| d.child(icon(icons::HISTORY_BRUSH, 16.0, c::TEXT)))
            .tip_styled(tr(s::HistoryPanel_HistoryBrushSourceTip), crate::window::tooltip_style())
            // `PointerPressed` with any button, handled: the row under it doesn't hear it.
            .on_any_mouse_down(cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                v.dock.snapshot_press = target.menu(e.button);
                if let Some(i) = v.active {
                    v.docs[i].doc.history_mut().set_source(Some(target.id()));
                }
                cx.notify();
            }));
        let row = sharex_ui::a11y::ControlA11y::radio_button(name.clone(), current).apply(div().id(id));
        sharex_ui::a11y::on_press_request(row, move |window, cx| {
            let _ = view.update(cx, |v, cx| v.go_to(target, window, cx));
        })
            .flex_none()
            .h(px(if snapshot { 30.0 } else { 24.0 }))
            .when(current, |d| d.bg(hsla(c::ROW_SELECTED)))
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(source)
            .child(div().opacity(if future { 0.45 } else { 0.85 }).child(icon(key, 16.0, c::TEXT)))
            .child(div().ml(px(4.0)).opacity(dim).whitespace_nowrap().child(name))
            // `PointerPressed`: any button.
            .on_any_mouse_down(cx.listener(move |v, e: &MouseDownEvent, window, cx| {
                v.dock.snapshot_press = target.menu(e.button);
                v.go_to(target, window, cx);
            }))
            .into_any_element()
    }

    /// Puts the document back as it was in a snapshot or after a step.
    fn go_to(&mut self, target: HistoryTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_property_change();
        if let Some(i) = self.active {
            let entry = &mut self.docs[i];
            match target {
                HistoryTarget::Snapshot(_, id) => entry.doc.restore_snapshot(id),
                HistoryTarget::Entry(index, _) => entry.doc.jump_to(index),
            }
            self.after_history_change(window, cx);
        }
        cx.notify();
    }

    /// A right release anywhere (`ContextRequested` on the row that took the press, which may have scrolled away as it
    /// restored its snapshot): the snapshot's menu, Rename Snapshot... and Delete Snapshot (`row.ContextMenu`).
    pub(crate) fn snapshot_right_release(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.dock.snapshot_press.take() else { return };
        let Some(doc) = self.active.map(|i| self.docs[i].id) else { return };
        let view = cx.entity().downgrade();
        let close = view.clone();
        let handle = window.window_handle();
        let look = crate::menu_bar::menu_look(cx);
        let menu = cx.new(move |_| {
            FlyoutMenu::new(
                "pe-history-snapshot-menu",
                move |_| {
                    let (rename, delete) = (view.clone(), view.clone());
                    vec![
                        FlyoutEntry::item(tr(s::HistoryPanel_RenameSnapshotEllipsis), "", move |cx| {
                            crate::window::defer_in(&rename, handle, cx, move |v, window, cx| v.rename_snapshot(doc, id, window, cx));
                        }),
                        FlyoutEntry::item(tr(s::HistoryPanel_DeleteSnapshot), "", move |cx| {
                            crate::window::defer_in(&delete, handle, cx, move |v, _, cx| {
                                if let Some(doc) = v.doc_if(doc) {
                                    doc.history_mut().delete_snapshot(id);
                                }
                                cx.notify();
                            });
                        }),
                    ]
                },
                move |_, cx| {
                    let _ = close.update(cx, |v, cx| {
                        v.dock.menu = None;
                        cx.notify();
                    });
                },
            )
            .look(look)
            .priority(4)
        });
        self.dock.menu = Some((at, menu));
        self.dock.menu_is_flyout = false;
        cx.notify();
    }

    /// Asks for a snapshot's new name (`DialogBuilder.PromptAsync`).
    fn rename_snapshot(&mut self, doc: u64, id: EntryId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.doc_if(doc).and_then(|d| d.history().snapshots().iter().find(|s| s.id() == id).map(|s| s.name.clone())) else { return };
        let Some(handle) = PhotoEditorWindow::handle(window) else { return };
        let renamed = move |name, cx: &mut gpui::App| {
            let _ = handle.update(cx, |v, _, cx| {
                if let Some(doc) = v.doc_if(doc) {
                    doc.history_mut().rename_snapshot(id, name);
                }
                cx.notify();
            });
        };
        crate::dialogs::prompt_name(window.window_handle(), tr(s::HistoryPanel_RenameSnapshot), name, renamed, cx);
    }
}

/// What a History row stands for.
#[derive(Clone, Copy)]
enum HistoryTarget {
    Snapshot(usize, sharex_photo_editor::history::EntryId),
    Entry(i32, sharex_photo_editor::history::EntryId),
}

impl HistoryTarget {
    /// The snapshot whose menu a press with `button` asks for.
    fn menu(self, button: MouseButton) -> Option<EntryId> {
        match self {
            HistoryTarget::Snapshot(_, id) if button == MouseButton::Right => Some(id),
            _ => None,
        }
    }

    fn id(self) -> sharex_photo_editor::history::EntryId {
        match self {
            HistoryTarget::Snapshot(_, id) | HistoryTarget::Entry(_, id) => id,
        }
    }

    /// Unique among the panel's rows.
    fn key(self) -> usize {
        match self {
            HistoryTarget::Snapshot(n, _) => n * 2,
            HistoryTarget::Entry(i, _) => i as usize * 2 + 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_icons_follow_the_operation() {
        assert_eq!(history_icon("Open"), icons::NEW_DOCUMENT);
        assert_eq!(history_icon("Brush Tool"), icons::BRUSH);
        assert_eq!(history_icon("Deselect"), icons::RECTANGULAR_MARQUEE);
        assert_eq!(history_icon("Merge Down"), icons::NEW_LAYER);
        assert_eq!(history_icon("Invert"), icons::ADJUSTMENT);
    }
}
