//! The window around the editor's panels, with the Photo editor's chrome: the title bar with the menus and the export, the
//! gutters that size the panels and the status bar.

use crate::controls::palette;
use crate::inspector::rate_text;
use crate::frame;
use crate::host::{PlaysVideo as _, VideoWindow as _};
use crate::viewer::TRANSPORT_HEIGHT;
use crate::window::VideoEditorWindow;
use gpui::{
    div, prelude::FluentBuilder, px, App, Context, CursorStyle, DispatchPhase, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, ParentElement,
    Pixels, Point, SharedString, StatefulInteractiveElement, Styled, Window,
};
use sharex_icons::app as i;
use sharex_l10n::{image_editor as im, photo_editor as ph, tr, video_editor as v};
use sharex_media_ui::lists::{HasLists, Lists};
use sharex_media_ui::menu_bar::{HasMenuBar, MainMenu};
use sharex_photo_editor_ui::menu_keys::{MenuBarHost, MenuBarKeyboard};
use sharex_theme::photo_editor::{colors as c, metrics as m};
use sharex_ui::flyout::{FlyoutEntry, Toggle};
use sharex_ui::{hsla, message_box};
use sharex_video_editor::edit::Edge;
use sharex_video_editor::model::TrackKind;
use sharex_video_editor::time::{format_time, Time};

/// The space between the panels.
pub const GUTTER: f32 = 4.0;
/// The least the stage gets.
const STAGE_LEAST: (f32, f32) = (320.0, 140.0);

/// A panel that a gutter sizes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Shelf,
    Inspector,
    Timeline,
}

/// The panels' sizes, as they were last set.
pub struct Panels {
    shelf: f32,
    inspector: f32,
    timeline: f32,
    /// The gutter being dragged: where it was pressed, and the panel's size then.
    drag: Option<(Panel, f32, f32)>,
}

impl Default for Panels {
    fn default() -> Self {
        Self { shelf: 232.0, inspector: 300.0, timeline: 300.0, drag: None }
    }
}

impl Panels {
    fn set(&mut self, panel: Panel, size: f32) {
        match panel {
            Panel::Shelf => self.shelf = size.clamp(160.0, 480.0),
            Panel::Inspector => self.inspector = size.clamp(240.0, 520.0),
            Panel::Timeline => self.timeline = size.clamp(150.0, 900.0),
        }
    }

    /// The sizes in a window of `width` by `height`: what doesn't fit beside the least stage is taken off them, and comes
    /// back when the window grows.
    pub fn fitted(&self, width: f32, height: f32) -> (f32, f32, f32) {
        let room = (width - crate::shelf::RAIL_WIDTH - GUTTER * 2.0 - STAGE_LEAST.0).max(0.0);
        let part = (room / (self.shelf + self.inspector)).min(1.0);
        let rest = height - m::TITLE_BAR_HEIGHT - m::STATUS_HEIGHT - m::STATUS_MARGIN_TOP - TRANSPORT_HEIGHT - GUTTER - STAGE_LEAST.1;
        (self.shelf * part, self.inspector * part, self.timeline.min(rest).max(100.0))
    }
}

impl MenuBarHost for VideoEditorWindow {
    fn menu_bar_keyboard(&mut self) -> &mut MenuBarKeyboard {
        &mut self.main_menu.keys
    }

    fn show_menu(&mut self, index: usize, first: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open_main_menu(index, first, window, cx);
    }

    fn hide_menu(&mut self, cx: &mut Context<Self>) {
        self.close_main_menu(cx);
    }

    fn root_focus(&self) -> FocusHandle {
        self.focus.clone()
    }
}

impl HasLists for VideoEditorWindow {
    fn lists(&self) -> &Lists {
        &self.lists
    }

    fn lists_mut(&mut self) -> &mut Lists {
        &mut self.lists
    }
}

impl HasMenuBar for VideoEditorWindow {
    fn main_menu(&self) -> &MainMenu {
        &self.main_menu
    }

    fn main_menu_mut(&mut self) -> &mut MainMenu {
        &mut self.main_menu
    }

    fn headers() -> Vec<&'static str> {
        vec![tr(ph::EditorCommands_MenuFile), tr(ph::EditorCommands_MenuEdit), tr(v::MenuClip), tr(ph::EditorCommands_MenuView)]
    }

    fn menu_entries(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> Vec<FlyoutEntry> {
        let selected = self.selection.iter().any(|&id| self.project().is_editable(id));
        let any = !self.project().is_empty();
        let trims = self.can_trim();
        match index {
            0 => vec![
                self.entry(tr(v::NewProject), "", "Ctrl+N", window, cx, |this, w, cx| this.new_project(w, cx)),
                self.entry(tr(v::OpenProject), "", "Ctrl+O", window, cx, |this, w, cx| this.browse_project(w, cx)),
                FlyoutEntry::Separator,
                self.entry(tr(ph::EditorCommands_Save), "", "Ctrl+S", window, cx, |this, w, cx| this.save(false, w, cx, |_, _, _| {})),
                self.entry(tr(im::AnnotationToolbar_SaveasEllipsis), "", "Ctrl+Shift+S", window, cx, |this, w, cx| this.save(true, w, cx, |_, _, _| {})),
                FlyoutEntry::Separator,
                self.entry(tr(v::ImportMedia), "", "Ctrl+I", window, cx, |this, w, cx| this.browse_media(w, cx)),
                self.entry(tr(v::ExportVideo), "", "Ctrl+E", window, cx, |this, _, cx| this.open_export(cx)).enabled(any),
                FlyoutEntry::Separator,
                self.entry(tr(ph::EditorCommands_Close), "", "", window, cx, |this, w, cx| this.close(w, cx)),
            ],
            1 => vec![
                self.entry(tr(ph::EditorCommands_Undo), "", "Ctrl+Z", window, cx, |this, _, cx| this.undo(cx)).enabled(self.history.can_undo()),
                self.entry(tr(ph::EditorCommands_Redo), "", "Ctrl+Y", window, cx, |this, _, cx| this.redo(cx)).enabled(self.history.can_redo()),
                FlyoutEntry::Separator,
                self.entry(tr(im::EditorView_Duplicate), "", "Ctrl+D", window, cx, |this, _, cx| this.duplicate(cx)).enabled(selected),
                self.entry(tr(ph::EditorCommands_Delete), "", "Delete", window, cx, |this, _, cx| this.delete(false, cx)).enabled(selected),
                self.entry(tr(v::DeleteAndCloseGap), "", "Shift+Delete", window, cx, |this, _, cx| this.delete(true, cx)).enabled(selected),
                FlyoutEntry::Separator,
                self.entry(tr(v::SelectAllClips), "", "Ctrl+A", window, cx, |this, _, cx| this.select_all(cx)).enabled(any),
            ],
            2 => vec![
                self.entry(tr(v::Split), "", "S", window, cx, |this, _, cx| this.split(cx)).enabled(self.can_split()),
                self.entry(tr(v::TrimStart), "", "Q", window, cx, |this, _, cx| this.trim_to_playhead(Edge::Start, cx)).enabled(trims),
                self.entry(tr(v::TrimEnd), "", "W", window, cx, |this, _, cx| this.trim_to_playhead(Edge::End, cx)).enabled(trims),
                FlyoutEntry::Separator,
                self.entry(tr(v::DetachSound), "", "", window, cx, |this, _, cx| this.detach_sound(cx)).enabled(self.can_detach()),
                FlyoutEntry::Separator,
                self.entry(tr(v::AddVisualTrack), "", "", window, cx, |this, _, cx| { this.edit(cx, |p| p.add_track(TrackKind::Visual)); }),
                self.entry(tr(v::AddSoundTrack), "", "", window, cx, |this, _, cx| { this.edit(cx, |p| p.add_track(TrackKind::Sound)); }),
            ],
            _ => vec![
                self.entry(tr(ph::EditorCommands_ZoomIn), "", "Ctrl++", window, cx, |this, _, cx| this.zoom_timeline(1.25, cx)).enabled(any),
                self.entry(tr(ph::EditorCommands_ZoomOut), "", "Ctrl+-", window, cx, |this, _, cx| this.zoom_timeline(0.8, cx)).enabled(any),
                self.entry(tr(im::ZoomPickerDropdown_ZoomtoFit), "", "Ctrl+0", window, cx, |this, _, cx| this.fit_timeline(cx)).enabled(any),
                FlyoutEntry::Separator,
                self.entry(tr(ph::EditorCommands_Snap), "", "N", window, cx, |this, _, cx| this.toggle_snapping(cx)).toggle(Toggle::CheckBox(self.timeline.snapping)),
            ],
        }
    }

    fn is_covered(&self, window: &Window, cx: &App) -> bool {
        self.export.is_some() || message_box::blocks(window.window_handle(), cx)
    }

    fn is_typing(&self, window: &Window, cx: &App) -> bool {
        self.types_text(window, cx)
    }

    fn before_menu(&mut self, cx: &mut Context<Self>) {
        self.end_hover(cx);
    }

    fn shortcut(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let m = &e.keystroke.modifiers;
        let key = e.keystroke.key.as_str();
        let command = if cfg!(target_os = "macos") { m.platform } else { m.control };
        if m.alt || (m.control && m.platform) {
            return false;
        }
        match (command, m.shift, key) {
            (true, false, "z") => self.undo(cx),
            (true, true, "z") | (true, false, "y") => self.redo(cx),
            (true, false, "n") => self.new_project(window, cx),
            (true, false, "o") => self.browse_project(window, cx),
            (true, false, "s") => self.save(false, window, cx, |_, _, _| {}),
            (true, true, "s") => self.save(true, window, cx, |_, _, _| {}),
            (true, false, "i") => self.browse_media(window, cx),
            (true, false, "e") => self.open_export(cx),
            (true, false, "d") => self.duplicate(cx),
            (true, false, "a") => self.select_all(cx),
            (false, false, "s") => self.split(cx),
            (false, false, "q") => self.trim_to_playhead(Edge::Start, cx),
            (false, false, "w") => self.trim_to_playhead(Edge::End, cx),
            (false, false, "delete" | "backspace") => self.delete(false, cx),
            (false, true, "delete" | "backspace") => self.delete(true, cx),
            (false, false, "escape") => {
                self.selection.clear();
                cx.notify();
            }
            _ if self.view_shortcut(command, m.shift, key, cx) => {}
            _ => return false,
        }
        // What a key does, it does at the playhead.
        self.end_hover(cx);
        true
    }
}

impl VideoEditorWindow {
    /// Closes the window as its caption button does: after the question about unsaved changes.
    pub(crate) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.may_close(window, cx) {
            window.remove_window();
        }
    }

    // The bars.

    /// The title bar with the menus, the project's name and the export.
    pub(crate) fn title_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let empty = self.project().is_empty();
        let p = palette(cx);
        let menus = self.menu_bar(window, cx);
        let name = format!("{}{}", self.name(), if self.history.is_saved() { "" } else { "*" });
        let export = frame::main_button("ve-export", tr(ph::EditorCommands_Export), i::FILE_VIDEO, !empty, &p)
            .mr(px(10.0))
            .when(!empty, |d| d.on_click(cx.listener(|this, _, _, cx| this.open_export(cx))));
        frame::title_bar(self.services.title_icon.as_ref(), menus.into_any_element(), name, export.into_any_element(), Self::close, window, cx)
    }

    /// The picture's size and rate, the project's length and what the mouse and the keys do.
    pub(crate) fn status_bar(&self) -> impl IntoElement + use<> {
        let canvas = &self.project().canvas;
        frame::status_bar(
            vec![
                format!("{} × {}", canvas.width, canvas.height),
                format!("{}: {}", tr(v::FrameRate), rate_text(canvas.rate)),
                format!("{}: {}", tr(v::Duration), format_time(self.project().duration().max(Time::ZERO))),
            ],
            tr(v::StatusHint),
        )
    }

    // The gutters.

    /// The space beside a panel: a drag sizes the panel.
    pub(crate) fn gutter(&self, panel: Panel, size: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let row = panel == Panel::Timeline;
        let dragging = self.panels.drag.is_some_and(|d| d.0 == panel);
        let along = move |at: Point<Pixels>| f32::from(if row { at.y } else { at.x });
        div()
            .id(SharedString::from(format!("ve-gutter-{panel:?}")))
            .flex_none()
            .map(|d| if row { d.h(px(GUTTER)).w_full().cursor(CursorStyle::ResizeRow) } else { d.w(px(GUTTER)).h_full().cursor(CursorStyle::ResizeColumn) })
            .bg(hsla(if dragging { c::PRESSED } else { c::GUTTER }))
            .hover(|s| s.bg(hsla(c::PRESSED)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.panels.drag = Some((panel, along(e.position), size));
                cx.notify();
            }))
            .when(dragging, |d| {
                d.child(sharex_ui::pointer::on_move(cx, DispatchPhase::Capture, move |this: &mut Self, e, _, cx| this.drag_gutter(along(e.position), e.pressed_button == Some(MouseButton::Left), cx)))
                    .child(sharex_ui::pointer::on_release(cx, DispatchPhase::Capture, |this: &mut Self, _, _, cx| this.drag_gutter(0.0, false, cx)))
            })
    }

    fn drag_gutter(&mut self, at: f32, held: bool, cx: &mut Context<Self>) {
        let Some((panel, start, size)) = self.panels.drag else { return };
        if held {
            // The shelf is before its gutter, the others after theirs.
            let by = if panel == Panel::Shelf { at - start } else { start - at };
            self.panels.set(panel, size + by);
        } else {
            self.panels.drag = None;
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_photo_editor_ui::chrome as pe;

    #[test]
    fn the_panels_leave_room_for_the_stage() {
        let mut p = Panels::default();
        assert_eq!(p.fitted(1440.0, 900.0), (232.0, 300.0, 300.0));
        p.set(Panel::Shelf, 9000.0);
        p.set(Panel::Timeline, 10.0);
        assert_eq!((p.shelf, p.timeline), (480.0, 150.0));
        // A small window takes as much off each as it needs, and gives it back.
        p.set(Panel::Timeline, 900.0);
        let (shelf, inspector, timeline) = p.fitted(1000.0, 640.0);
        assert!((1000.0 - shelf - inspector - crate::shelf::RAIL_WIDTH - GUTTER * 2.0 - STAGE_LEAST.0).abs() < 0.01);
        assert!(timeline < 640.0 - STAGE_LEAST.1 && timeline > 200.0);
        assert_eq!(p.fitted(3000.0, 2000.0), (480.0, 300.0, 900.0));
    }

    #[test]
    fn every_menu_has_an_access_key_of_its_own() {
        let mut keys: Vec<_> = VideoEditorWindow::headers().iter().map(|h| pe::access_text(h)).map(|(text, at)| text.chars().nth(at.expect("an access key")).unwrap().to_lowercase().to_string()).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), VideoEditorWindow::headers().len());
    }
}
