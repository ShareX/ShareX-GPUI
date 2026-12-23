//! What the commands do (`EditorCommand.Execute`, `CanExecute` and `IsChecked` of `EditorCommands.*.cs`) for the
//! commands that need only the window: File's open, close and sharing, Edit's history and colors, the View menu and
//! the Window menu's own toggles. The other commands are in the modules of what they change.

use crate::layout::ScreenMode;
use crate::window::PhotoEditorWindow;
use gpui::{Context, Window};
use sharex_l10n::{photo_editor as s, tr};
use sharex_photo_editor::items::ChannelView;

/// The window's own commands (the document's are `doc_commands::PORTED`); every command C# registers has a port.
pub const PORTED: &[&str] = &[
    "edit.preferences",
    "edit.shortcuts",
    "edit.toolbar",
    "file.open",
    "file.newFromClipboard",
    "file.newFromRegion",
    "file.newFromScreen",
    "file.save",
    "file.saveAs",
    "file.saveCopy",
    "file.revert",
    "file.quickExport",
    "file.close",
    "file.closeAll",
    "file.upload",
    "file.runTasks",
    "file.pin",
    "file.print",
    "file.exit",
    "edit.undo",
    "edit.redo",
    "edit.stepBackward",
    "edit.stepForward",
    "edit.purge.history",
    "color.swap",
    "color.reset",
    "view.screenMode",
    "view.zoomIn",
    "view.zoomOut",
    "view.fit",
    "view.fill",
    "view.100",
    "view.200",
    "view.resetRotation",
    "view.channel.rgb",
    "view.channel.red",
    "view.channel.green",
    "view.channel.blue",
    "view.extras",
    "view.show.selection",
    "view.show.grid",
    "view.show.guides",
    "view.show.slices",
    "view.show.notes",
    "view.show.count",
    "view.show.pixelGrid",
    "view.rulers",
    "view.snap",
    "view.snap.guides",
    "view.snap.grid",
    "view.snap.document",
    "view.lockGuides",
    "view.clearGuides",
    "window.tools",
    "window.toolsTwoColumns",
    "window.options",
    "window.dock",
    "window.workspace.reset",
    "layer.rename",
    "window.workspace.save",
    "window.nextDocument",
    "window.previousDocument",
    "file.new",
    "file.exportAs",
    "file.exportLayers",
    "file.exportSlices",
    "file.place",
    "image.imageSize",
    "image.canvasSize",
    "image.rotateArbitrary",
    "image.trim",
    "edit.fill",
    "edit.fillForeground",
    "edit.fillBackground",
    "edit.stroke",
    "edit.contentAwareFill",
    "edit.fade",
    "edit.defineBrush",
    "edit.definePattern",
    "select.selectAndMask",
    "select.modify.border",
    "select.modify.smooth",
    "select.modify.expand",
    "select.modify.contract",
    "select.modify.feather",
    "select.transform",
    "select.colorRange",
    "view.newGuide",
    "view.newGuideLayout",
    "layer.style",
    "layer.fill.solid",
    "layer.fill.pattern",
    "layer.fill.gradient",
    "edit.cut",
    "edit.copy",
    "edit.copyMerged",
    "edit.paste",
    "edit.pasteInPlace",
    "edit.pasteInto",
    "edit.pasteNew",
    "edit.clear",
    "edit.purge.clipboard",
    "edit.freeTransform",
    "edit.transform.again",
    "edit.transform.scale",
    "edit.transform.rotate",
    "edit.transform.skew",
    "edit.transform.distort",
    "edit.transform.perspective",
    "edit.transform.rotate180",
    "edit.transform.rotate90cw",
    "edit.transform.rotate90ccw",
    "edit.transform.flipH",
    "edit.transform.flipV",
    "select.grow",
    "select.similar",
    "select.subject",
    "view.guidesFromShape",
    "edit.defineShape",
];

/// A View menu toggle of the settings (`Toggle`): what it reads and what it sets.
type Get = fn(&crate::EditorSettings) -> bool;
type Set = fn(&mut crate::EditorSettings, bool);

fn toggle(id: &str) -> Option<(Get, Set)> {
    Some(match id {
        "view.extras" => (|s| s.show_selection_edges && s.show_guides, |s, v| {
            s.show_selection_edges = v;
            s.show_guides = v;
            s.show_slices = v;
            s.show_notes = v;
            s.show_count = v;
        }),
        "view.show.selection" => (|s| s.show_selection_edges, |s, v| s.show_selection_edges = v),
        "view.show.grid" => (|s| s.show_grid, |s, v| s.show_grid = v),
        "view.show.guides" => (|s| s.show_guides, |s, v| s.show_guides = v),
        "view.show.slices" => (|s| s.show_slices, |s, v| s.show_slices = v),
        "view.show.notes" => (|s| s.show_notes, |s, v| s.show_notes = v),
        "view.show.count" => (|s| s.show_count, |s, v| s.show_count = v),
        "view.show.pixelGrid" => (|s| s.show_pixel_grid, |s, v| s.show_pixel_grid = v),
        "view.rulers" => (|s| s.show_rulers, |s, v| s.show_rulers = v),
        "view.snap" => (|s| s.snap, |s, v| s.snap = v),
        "view.snap.guides" => (|s| s.snap_to_guides, |s, v| s.snap_to_guides = v),
        "view.snap.grid" => (|s| s.snap_to_grid, |s, v| s.snap_to_grid = v),
        "view.snap.document" => (|s| s.snap_to_document, |s, v| s.snap_to_document = v),
        "view.lockGuides" => (|s| s.lock_guides, |s, v| s.lock_guides = v),
        _ => return None,
    })
}

fn channel(id: &str) -> Option<ChannelView> {
    Some(match id {
        "view.channel.rgb" => ChannelView::Composite,
        "view.channel.red" => ChannelView::Red,
        "view.channel.green" => ChannelView::Green,
        "view.channel.blue" => ChannelView::Blue,
        _ => return None,
    })
}

/// Whether the command has a port that runs it (whether it can run now is [`PhotoEditorWindow::can_execute`]).
pub(crate) fn ported(id: &str) -> bool {
    PORTED.contains(&id)
        || crate::doc_commands::ports(id)
        || id.starts_with("window.panel.")
        || crate::adjustment_editor::dialog_kind(id).is_some()
        || id.starts_with("filter.")
        || id == "image.adjust.shadowsHighlights"
}

impl PhotoEditorWindow {
    /// `CanExecute`: whether the command runs now.
    pub(crate) fn can_execute(&self, id: &str) -> bool {
        if crate::doc_commands::ports(id) {
            return crate::doc_commands::can_execute(id, self.active_doc());
        }
        if let Some(panel) = id.strip_prefix("window.panel.") {
            return crate::dock::title(panel).is_some();
        }
        if crate::adjustment_editor::dialog_kind(id).is_some() || crate::filter_commands::filter_for_id(id).is_some() {
            return self.active_doc().is_some();
        }
        match id {
            "image.adjust.shadowsHighlights" => return self.active_doc().is_some(),
            "filter.last" => return self.last_filter.is_some() && self.active_doc().is_some(),
            "filter.convertSmart" => return crate::doc_commands::can_execute("layer.smart.convert", self.active_doc()),
            _ => {}
        }
        if !PORTED.contains(&id) {
            return false;
        }
        let doc = self.active_doc();
        let has_doc = doc.is_some();
        match id {
            "file.newFromRegion" => self.services.capture_region.is_some(),
            "file.newFromScreen" => self.services.capture_fullscreen.is_some(),
            "file.close" | "file.closeAll" | "file.save" | "file.saveAs" | "file.saveCopy" | "file.quickExport" => has_doc,
            "file.exportAs" | "file.exportLayers" | "file.place" | "image.imageSize" | "image.canvasSize" | "image.rotateArbitrary" | "image.trim" => has_doc,
            "file.exportSlices" => doc.is_some_and(|d| !d.slices.is_empty()),
            "edit.fill" | "edit.fillForeground" | "edit.fillBackground" | "edit.defineBrush" | "edit.definePattern" => has_doc,
            "edit.stroke" | "edit.contentAwareFill" => doc.is_some_and(|d| d.selection().is_some()),
            "edit.fade" => doc.is_some_and(|d| d.history().previous().is_some()),
            "select.selectAndMask" | "select.transform" => doc.is_some_and(|d| d.selection().is_some()),
            _ if id.starts_with("select.modify.") => doc.is_some_and(|d| d.selection().is_some()),
            "select.colorRange" | "select.subject" | "view.newGuide" | "view.newGuideLayout" => has_doc,
            "select.grow" | "select.similar" => doc.is_some_and(|d| d.selection().is_some()),
            "view.guidesFromShape" => doc.is_some_and(|d| d.active().is_some()),
            "edit.defineShape" => doc.is_some_and(|d| d.active_path.is_some() || d.active().is_some_and(|l| matches!(l.content, sharex_photo_editor::layer::LayerContent::Shape(_)))),
            "layer.style" => doc.is_some_and(|d| d.active().is_some()),
            "layer.fill.solid" | "layer.fill.pattern" | "layer.fill.gradient" => has_doc,
            "edit.cut" | "edit.copy" | "edit.copyMerged" | "edit.pasteInPlace" | "edit.clear" => has_doc,
            "edit.pasteInto" => doc.is_some_and(|d| d.selection().is_some()),
            _ if id == "edit.freeTransform" || id.starts_with("edit.transform.") => doc.is_some_and(|d| d.active().is_some()),
            "file.revert" => doc.is_some_and(|d| d.file_path.is_some()),
            "file.upload" => has_doc && self.services.upload_image.is_some(),
            "file.runTasks" => has_doc && self.services.run_image_task.is_some(),
            "file.pin" => has_doc && self.services.pin_image.is_some(),
            "file.print" => has_doc && self.services.print_image.is_some(),
            // Undo also takes back the active tool's interaction under way (`CancelPending`); Step backward doesn't.
            "edit.undo" => doc.is_some_and(|d| d.history().can_undo()) || (has_doc && self.tools.pending),
            "edit.stepBackward" => doc.is_some_and(|d| d.history().can_undo()),
            "edit.redo" | "edit.stepForward" => doc.is_some_and(|d| d.history().can_redo()),
            "edit.purge.history" => has_doc,
            "view.clearGuides" => doc.is_some_and(|d| !d.guides.is_empty()),
            "window.nextDocument" | "window.previousDocument" => self.docs.len() > 1,
            _ if id.starts_with("view.") && toggle(id).is_none() && id != "view.screenMode" => has_doc,
            _ => true,
        }
    }

    /// `IsChecked`: `Some` for a command that shows a check mark.
    pub(crate) fn is_checked(&self, id: &str) -> Option<bool> {
        if let Some((get, _)) = toggle(id) {
            return Some(get(&self.settings));
        }
        if let Some(c) = channel(id) {
            return Some(self.active_doc().is_some_and(|d| d.channel_view == c));
        }
        if let Some(checked) = crate::doc_commands::is_checked(id, self.active_doc()) {
            return Some(checked);
        }
        // The window's commands C# registers with an `isChecked`.
        Some(match id {
            "window.tools" => self.settings.toolbar_visible,
            "window.toolsTwoColumns" => self.settings.toolbar_two_columns,
            "window.options" => self.settings.options_visible,
            "window.dock" => self.settings.right_dock_visible,
            _ if id.starts_with("window.panel.") => crate::dock::is_visible(&self.dock.layout, &id["window.panel.".len()..]),
            _ => return None,
        })
    }

    /// `Execute`: runs the command when it can run; one that fails (a bitmap too big to make, say) is reported with
    /// its text and why (`PhotoEditorWindow_CouldNotComplete`), as the reference's try/catch does.
    pub(crate) fn execute(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        // Nor while a tool drags (#909): the canvas holds the pointer until the release.
        if Self::dialog_open(window, cx) || self.tools.busy || self.tools.pointer_down {
            return;
        }
        self.run_reporting(id, window, cx, |v, window, cx| v.execute_command(id, window, cx));
    }

    /// A command a panel's button calls itself rather than through `Execute` (the Layers panel's footer:
    /// `EditorCommands.DeleteLayers(Editor)`, `NewLayer`, `NewGroup`, `AddMask`, `LayerStyle`, `ToggleLinkLayers`, and its
    /// flyout's adjustment layers): it runs whether or not its `CanExecute` holds, and text being edited stays open
    /// (#1293). The command may then delete or move the layer being edited; the editing copes, as C#'s box does when it
    /// is left on a layer that is no longer the document's ([`sharex_photo_editor::tools::TextEditing`]). The panel is
    /// disabled without a document, so nothing runs then.
    pub(crate) fn run_from_panel(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if Self::dialog_open(window, cx) || self.tools.busy || self.tools.pointer_down || self.active.is_none() {
            return;
        }
        self.run_reporting(id, window, cx, |v, window, cx| v.run_command(id, window, cx));
    }

    /// Runs `f` for command `id`, reporting a failure as `Execute`'s try/catch does.
    fn run_reporting(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>, f: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>)) {
        let run = sharex_panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(self, window, cx)));
        if let Err(panic) = run {
            let reason = panic.downcast_ref::<String>().cloned().or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
            let text = crate::commands::get(id).map(|c| c.text.replace("...", "")).unwrap_or_else(|| id.to_string());
            let message = tr(s::PhotoEditorWindow_CouldNotComplete).replacen("{0}", &text, 1).replacen("{1}", &reason, 1);
            self.show_message(message, window, cx);
        }
    }

    fn execute_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_execute(id) {
            if !ported(id) {
                log::warn!("Photo editor: the {id} command is not ported yet");
            }
            return;
        }
        // Menu commands act on committed content; undo and redo discard the pending edit themselves.
        if !matches!(id, "edit.undo" | "edit.redo" | "edit.stepBackward" | "edit.stepForward") {
            self.end_text_editing_now(true, window, cx);
        }
        self.run_command(id, window, cx);
    }

    /// The command itself (`command.Execute(this)`).
    fn run_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_property_change();
        if let Some((get, set)) = toggle(id) {
            let on = get(&self.settings);
            set(&mut self.settings, !on);
            // `Toggle` ends with `ApplyVisibility`.
            self.apply_visibility();
            cx.notify();
            return;
        }
        if let Some(c) = channel(id) {
            if let Some(i) = self.active {
                let entry = &mut self.docs[i];
                entry.doc.channel_view = c;
                let bounds = entry.doc.bounds();
                entry.display.mark_dirty(None, bounds);
                // `SetChannelView` ends with `RefreshPanels`.
                self.panels_refreshed(crate::text_editing::Refresh::All);
            }
            cx.notify();
            return;
        }
        if crate::doc_commands::ports(id) {
            return self.execute_document_command(id, window, cx);
        }
        if let Some(kind) = crate::adjustment_editor::dialog_kind(id) {
            return self.adjustment_dialog(kind, window, cx);
        }
        if let Some(filter) = crate::filter_commands::filter_for_id(id) {
            return self.run_filter(filter, None, window, cx);
        }
        match id {
            "image.adjust.shadowsHighlights" => return self.shadows_highlights(window, cx),
            "filter.last" => return self.repeat_last_filter(window, cx),
            // `ConvertToSmartObject`, as Layer > Smart Objects > Convert to Smart Object.
            "filter.convertSmart" => return self.execute_document_command("layer.smart.convert", window, cx),
            _ => {}
        }
        match id {
            "file.open" => self.open_dialog(window, cx),
            "edit.preferences" => self.preferences(window, cx),
            "edit.shortcuts" => self.keyboard_shortcuts(window, cx),
            "edit.toolbar" => self.customize_toolbar(window, cx),
            "file.new" => self.new_document(window, cx),
            "file.exportAs" => self.export_as(window, cx),
            "file.exportLayers" => self.export_layers(window, cx),
            "file.exportSlices" => self.export_slices(window, cx),
            "file.place" => self.place(window, cx),
            "image.imageSize" => self.image_size(window, cx),
            "image.canvasSize" => self.canvas_size(window, cx),
            "image.rotateArbitrary" => self.rotate_arbitrary(window, cx),
            "image.trim" => self.trim(window, cx),
            "edit.fill" => self.fill(window, cx),
            "edit.fillForeground" => self.fill_with(id, self.foreground, window, cx),
            "edit.fillBackground" => self.fill_with(id, self.background, window, cx),
            "edit.stroke" => self.stroke(window, cx),
            "edit.contentAwareFill" => self.content_aware_fill(window, cx),
            "edit.fade" => self.fade(window, cx),
            "edit.defineBrush" => self.define_brush(window, cx),
            "edit.definePattern" => self.define_pattern(window, cx),
            "select.selectAndMask" => self.select_and_mask(window, cx),
            "select.transform" => self.transform_selection(window, cx),
            "select.colorRange" => self.color_range(window, cx),
            "select.grow" => self.grow_similar(true, window, cx),
            "select.similar" => self.grow_similar(false, window, cx),
            "select.subject" => self.select_subject(window, cx),
            "view.guidesFromShape" => self.guides_from_shape(cx),
            "edit.defineShape" => self.define_shape(window, cx),
            "view.newGuide" => self.new_guide(window, cx),
            "view.newGuideLayout" => self.new_guide_layout(window, cx),
            "layer.style" => self.layer_style(window, cx),
            "layer.fill.solid" => self.new_fill_layer(sharex_photo_editor::kinds::FillKind::SolidColor, window, cx),
            "layer.fill.pattern" => self.new_fill_layer(sharex_photo_editor::kinds::FillKind::Pattern, window, cx),
            "layer.fill.gradient" => self.new_fill_layer(sharex_photo_editor::kinds::FillKind::Gradient, window, cx),
            "edit.cut" => self.copy_core(false, true, window, cx),
            "edit.copy" => self.copy_core(false, false, window, cx),
            "edit.copyMerged" => self.copy_core(true, false, window, cx),
            "edit.paste" => self.paste(false, false, window, cx),
            "edit.pasteInPlace" => self.paste(true, false, window, cx),
            "edit.pasteInto" => self.paste(true, true, window, cx),
            "edit.pasteNew" => self.new_from_clipboard(window, cx),
            "edit.clear" => self.clear(id, window, cx),
            "edit.purge.clipboard" => self.purge_clipboard(),
            "edit.transform.again" => self.transform_again(window, cx),
            _ if crate::transform_commands::quick_for(id).is_some() => {
                if let Some(quick) = crate::transform_commands::quick_for(id) {
                    self.quick_transform(quick, window, cx);
                }
            }
            _ if crate::transform_commands::mode_for(id).is_some() => {
                if let Some((mode, name)) = crate::transform_commands::mode_for(id) {
                    self.begin_transform(mode, name, window, cx);
                }
            }
            _ if crate::select_dialogs::Modify::from_id(id).is_some() => {
                if let Some(modify) = crate::select_dialogs::Modify::from_id(id) {
                    self.modify_selection(modify, window, cx);
                }
            }
            "file.newFromClipboard" => self.new_from_clipboard(window, cx),
            "file.newFromRegion" | "file.newFromScreen" => self.new_from_capture(id == "file.newFromScreen", window, cx),
            "file.close" => {
                if let Some(i) = self.active {
                    self.request_close(i, Box::new(|_, _, _, _| {}), window, cx);
                }
            }
            "file.closeAll" => self.close_all(Box::new(|_, _, _, _| {}), window, cx),
            "layer.rename" => self.rename_layer(None, sharex_l10n::photo_editor::EditorCommands_LayerProperties, window, cx),
            "file.save" | "file.saveAs" => self.save_document(id == "file.saveAs", Box::new(|_, _, _, _| {}), window, cx),
            "file.saveCopy" => self.save_copy(window, cx),
            "file.revert" => self.revert(window, cx),
            "file.quickExport" => self.quick_export(window, cx),
            "file.upload" => self.send_flat(|s| s.upload_image.clone().map(|f| Box::new(move |image, cx: &mut gpui::App| f(image, cx)) as _), cx),
            "file.pin" => self.send_flat(|s| s.pin_image.clone().map(|f| Box::new(move |image, cx: &mut gpui::App| f(image, cx)) as _), cx),
            "file.print" => self.send_flat(|s| s.print_image.clone().map(|f| Box::new(move |image, cx: &mut gpui::App| f(image, cx)) as _), cx),
            "file.runTasks" => {
                let path = self.active_doc().and_then(|d| d.file_path.clone());
                self.send_flat(move |s| s.run_image_task.clone().map(|f| Box::new(move |image, cx: &mut gpui::App| f(image, path.clone(), cx)) as _), cx)
            }
            // `w.Close()`: as the caption's close button.
            "file.exit" => self.close(window, cx),
            "edit.undo" => {
                // `CancelPending`: an interaction under way (a transform, a crop box) is cancelled instead.
                let cancelled = self.with_tools(window, cx, |m, h| {
                    let pending = m.active().has_pending_operation(h);
                    if pending {
                        m.cancel(h);
                    }
                    pending
                });
                if !cancelled {
                    self.history_step(true, window, cx);
                }
            }
            "edit.stepBackward" => self.history_step(true, window, cx),
            "edit.redo" | "edit.stepForward" => self.history_step(false, window, cx),
            "edit.purge.history" => {
                if let Some(i) = self.active {
                    self.docs[i].doc.history_mut().purge();
                }
                // `w.RefreshPanels()`, also when the history's place reads the same afterwards (#1297).
                self.panels_refreshed(crate::text_editing::Refresh::All);
                cx.notify();
            }
            "color.swap" => {
                let (fg, bg) = (self.foreground, self.background);
                self.set_foreground(bg);
                self.set_background(fg);
                cx.notify();
            }
            "color.reset" => {
                // `ResetColors`: black and white.
                self.set_foreground(sharex_photo_editor::color::Color::BLACK);
                self.set_background(sharex_photo_editor::color::Color::WHITE);
                cx.notify();
            }
            "view.screenMode" => self.cycle_screen_mode(window, cx),
            "view.zoomIn" | "view.zoomOut" => {
                self.with_view(cx, |v| {
                    let center = (v.viewport.0 / 2.0, v.viewport.1 / 2.0);
                    v.zoom_step(id == "view.zoomIn", center)
                });
                // `Zoom` ends with `RefreshPanels`.
                self.panels_refreshed(crate::text_editing::Refresh::All);
            }
            "view.fit" => self.with_view(cx, |v| v.fit_on_screen()),
            "view.fill" => self.with_view(cx, |v| v.fill_screen()),
            "view.100" => self.with_view(cx, |v| v.actual_pixels()),
            "view.200" => self.with_view(cx, |v| {
                let center = (v.viewport.0 / 2.0, v.viewport.1 / 2.0);
                v.zoom_at(2.0, center)
            }),
            "view.resetRotation" => self.with_view(cx, |v| v.rotation = 0.0),
            "view.clearGuides" => {
                if let Some(i) = self.active {
                    self.docs[i].doc.guides.clear();
                    self.docs[i].doc.commit(tr(s::EditorCommands_ClearGuides));
                }
                cx.notify();
            }
            "window.tools" => {
                self.settings.toolbar_visible = !self.settings.toolbar_visible;
                self.apply_visibility();
                cx.notify();
            }
            "window.toolsTwoColumns" => {
                self.settings.toolbar_two_columns = !self.settings.toolbar_two_columns;
                cx.notify();
            }
            "window.options" => {
                self.settings.options_visible = !self.settings.options_visible;
                self.apply_visibility();
                cx.notify();
            }
            "window.dock" => {
                self.settings.right_dock_visible = !self.settings.right_dock_visible;
                self.apply_visibility();
                cx.notify();
            }
            // `ResetEssentials`: the toolbar, options bar and dock shown, the dock 300 wide, the default panels.
            "window.workspace.reset" => {
                self.settings.toolbar_visible = true;
                self.settings.options_visible = true;
                self.settings.right_dock_visible = true;
                self.settings.right_dock_width = 300.0;
                self.dock.layout = crate::dock::default_layout();
                self.dock.changed();
                self.apply_visibility();
                cx.notify();
            }
            _ if id.starts_with("window.panel.") => {
                crate::dock::toggle(&mut self.dock.layout, &id["window.panel.".len()..]);
                self.dock.changed();
                cx.notify();
            }
            "window.workspace.save" => {
                self.save_settings(window, cx);
                self.set_status(Some(tr(s::EditorCommands_WorkspaceSaved).to_string()), cx);
            }
            "window.nextDocument" | "window.previousDocument" => {
                // `CycleDocument`.
                let count = self.docs.len() as i64;
                let index = self.active.unwrap_or(0) as i64;
                let delta = if id == "window.nextDocument" { 1 } else { -1 };
                self.activate((((index + delta) % count + count) % count) as usize, cx);
            }
            _ => {}
        }
    }

    /// Undo or redo, then `AfterHistoryChange`.
    fn history_step(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let entry = &mut self.docs[i];
        if back {
            entry.doc.undo();
        } else {
            entry.doc.redo();
        }
        self.after_history_change(window, cx);
    }

    /// `AfterHistoryChange`, after an undo, a redo, a History panel jump or a revert: a text editing in progress is
    /// dropped, a Free Transform session is abandoned (its layer is no longer the one it lifted), a crop box is
    /// cancelled, and the whole canvas is redrawn.
    pub(crate) fn after_history_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_text_editing(false, cx);
        self.with_tools(window, cx, |m, h| {
            m.abandon_transform(h);
            if m.active_id() == sharex_photo_editor::tools::ToolId::Crop {
                m.cancel(h);
            }
        });
        if let Some(i) = self.active {
            let entry = &mut self.docs[i];
            let bounds = entry.doc.bounds();
            entry.display.mark_dirty(None, bounds);
        }
        cx.notify();
    }

    fn with_view(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut crate::view::ViewState)) {
        if let Some(i) = self.active {
            f(&mut self.docs[i].view);
        }
        cx.notify();
    }

    /// `CycleScreenMode`: standard, maximized with the menu, full screen.
    pub(crate) fn cycle_screen_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.screen_mode = self.screen_mode.next();
        self.apply_visibility();
        match self.screen_mode {
            // The system can have made it full screen already.
            ScreenMode::Full if window.is_fullscreen() => {}
            ScreenMode::Full => window.toggle_fullscreen(),
            ScreenMode::FullWithMenu => {
                if !window.is_maximized() {
                    window.zoom_window();
                }
            }
            ScreenMode::Standard => {
                if window.is_fullscreen() {
                    // Leaving full screen takes effect after this update, back to the maximized window it started
                    // from; the window is restored after that.
                    window.toggle_fullscreen();
                    cx.spawn_in(window, async move |_, cx| {
                        cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                        let _ = cx.update(|window, _| crate::sys::restore(window));
                    })
                    .detach();
                } else {
                    crate::sys::restore(window);
                }
            }
        }
        cx.notify();
    }

    /// `SendFlat`: the flattened document to one of the host's services.
    fn send_flat(&mut self, service: impl FnOnce(&crate::PhotoEditorServices) -> Option<Box<dyn FnOnce(image::RgbaImage, &mut gpui::App)>>, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let Some(f) = service(&self.services) else { return };
        let image = self.docs[i].flattened();
        cx.defer(move |cx| f(image, cx));
    }

    /// `NewFromClipboard`: the clipboard's image as a new document titled "Clipboard", or a message when it has none.
    /// The clipboard is read on a background thread; the document opens on the UI thread, unless the window is gone.
    fn new_from_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // It lands only if no newer paste or New from Clipboard began meanwhile.
        self.clipboard_request += 1;
        let request = self.clipboard_request;
        cx.spawn_in(window, async move |this, cx| {
            let image = sharex_core::clipboard_read::read_image().await;
            Self::until_free(&this, cx).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !sharex_core::clipboard_read::is_current(request, this.clipboard_request, &(), &()) {
                    return;
                }
                match image {
                    Some(image) => this.open_image(image, Some(tr(s::EditorCommands_Clipboard).to_string()), window, cx),
                    None => this.show_message(tr(s::EditorCommands_ClipboardHasNoImage).to_string(), window, cx),
                }
            });
        })
        .detach();
    }

    /// `NewFromCaptureAsync`: the window out of the way for 250ms, a region or full screen capture through the host,
    /// then the window back and in front whether or not an image came, the image as a new document titled
    /// "Screenshot".
    fn new_from_capture(&mut self, full_screen: bool, window: &mut Window, cx: &mut Context<Self>) {
        let request = if full_screen { self.services.capture_fullscreen.clone() } else { self.services.capture_region.clone() };
        let Some(request) = request else { return };
        let Some(handle) = PhotoEditorWindow::handle(window) else { return };
        window.minimize_window();
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            cx.update(|cx| {
                request(
                    Box::new(move |image, cx| {
                        let _ = handle.update(cx, |v, window, cx| {
                            crate::sys::show(window);
                            if let Some(image) = image {
                                v.open_image(image, Some(tr(s::EditorCommands_Screenshot).to_string()), window, cx);
                            }
                        });
                    }),
                    cx,
                )
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ported_commands_are_registered() {
        for id in PORTED {
            assert!(crate::commands::get(id).is_some(), "{id}");
        }
        assert!(toggle("view.rulers").is_some() && toggle("view.zoomIn").is_none());
        assert_eq!(channel("view.channel.green"), Some(ChannelView::Green));
    }

    /// Every command C# registers has a port that runs it: none is left disabled for want of one.
    #[test]
    fn every_registered_command_is_ported() {
        let missing: Vec<&str> = crate::commands::all().iter().map(|c| c.id.as_str()).filter(|id| !ported(id)).collect();
        assert!(missing.is_empty(), "not ported: {missing:?}");
    }

    #[test]
    fn extras_switch_the_overlays_together() {
        let (get, set) = toggle("view.extras").unwrap();
        let mut s = crate::EditorSettings::default();
        assert!(get(&s));
        set(&mut s, false);
        assert!(!s.show_guides && !s.show_slices && !s.show_notes && !s.show_count && !s.show_selection_edges);
        assert!(!get(&s));
    }
}
