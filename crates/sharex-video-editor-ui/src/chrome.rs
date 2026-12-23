//! The window around the editor's panels, with the Photo editor's chrome: the title bar with the menus and the export, the
//! gutters that size the panels and the status bar.

use crate::controls::palette;
use crate::inspector::rate_text;
use crate::frame;
use crate::host::{PlaysVideo as _, VideoWindow as _};
use crate::viewer::TRANSPORT_HEIGHT;
use crate::window::VideoEditorWindow;
use gpui::{
    canvas, div, prelude::FluentBuilder, px, AnyElement, App, AppContext, Bounds, Context, CursorStyle, DispatchPhase, Entity, FocusHandle,
    InteractiveElement, IntoElement, KeyDownEvent, ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Pixels, Point, SharedString,
    StatefulInteractiveElement, Styled, Window,
};
use sharex_icons::app as i;
use sharex_l10n::{image_editor as im, photo_editor as ph, tr, video_editor as v};
use sharex_photo_editor_ui::chrome as pe;
use sharex_photo_editor_ui::menu_keys::{self, KeyTurn, Look, MenuBarHost, MenuBarKeyboard, MenuInUse};
use sharex_theme::photo_editor::{colors as c, metrics as m};
use sharex_ui::flyout::{FlyoutEntry, FlyoutMenu, Toggle};
use sharex_ui::{hsla, message_box};
use sharex_video_editor::edit::Edge;
use sharex_video_editor::model::TrackKind;
use sharex_video_editor::time::{format_time, Time};
use std::cell::RefCell;
use std::rc::Rc;

/// The space between the panels.
pub const GUTTER: f32 = 4.0;
/// The least the stage gets.
const STAGE_LEAST: (f32, f32) = (320.0, 140.0);

fn headers() -> [&'static str; 4] {
    [tr(ph::EditorCommands_MenuFile), tr(ph::EditorCommands_MenuEdit), tr(v::MenuClip), tr(ph::EditorCommands_MenuView)]
}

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

/// The menu bar's state.
pub struct MainMenu {
    pub keys: MenuBarKeyboard,
    pub open: Option<(usize, Entity<FlyoutMenu>)>,
    /// Where the headers were last drawn.
    pub headers: Rc<RefCell<Vec<Bounds<Pixels>>>>,
}

impl MainMenu {
    pub fn new(cx: &mut Context<VideoEditorWindow>) -> Self {
        Self { keys: MenuBarKeyboard::new(headers().len(), cx), open: None, headers: Default::default() }
    }
}

impl MenuBarHost for VideoEditorWindow {
    fn menu_bar_keyboard(&mut self) -> &mut MenuBarKeyboard {
        &mut self.main_menu.keys
    }

    fn show_menu(&mut self, index: usize, first: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.end_hover(cx);
        let entries = self.menu_entries(index, window, cx);
        let first = if first { entries.iter().position(|e| matches!(e, FlyoutEntry::Item(i) if i.enabled)) } else { None };
        let (close, hook, handle, look) = (cx.entity().downgrade(), cx.entity().downgrade(), window.window_handle(), pe::menu_look(cx));
        let menu = cx.new(move |_| {
            let menu = FlyoutMenu::new(
                format!("ve-menu-{index}"),
                move |_| entries.clone(),
                move |window, cx| {
                    let _ = close.update(cx, |this, cx| {
                        this.main_menu.open = None;
                        let requests = this.main_menu.keys.keys.menu_closed();
                        menu_keys::apply(this, requests, window, cx);
                    });
                },
            )
            .look(look)
            .menu_bar(menu_keys::menu_hook(hook, handle))
            .priority(4);
            match first {
                Some(i) => menu.focused(i),
                None => menu,
            }
        });
        self.main_menu.open = Some((index, menu));
        cx.notify();
    }

    fn hide_menu(&mut self, cx: &mut Context<Self>) {
        if self.main_menu.open.take().is_some() {
            cx.notify();
        }
    }

    fn root_focus(&self) -> FocusHandle {
        self.focus.clone()
    }
}

impl VideoEditorWindow {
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

    /// Closes the window as its caption button does: after the question about unsaved changes.
    pub(crate) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.may_close(window, cx) {
            window.remove_window();
        }
    }

    // The menu bar.

    fn header_at(&self, point: Point<Pixels>) -> Option<usize> {
        self.main_menu.headers.borrow().iter().position(|b| b.contains(&point))
    }

    fn header_entered(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let requests = self.main_menu.keys.keys.header_entered(index);
        menu_keys::apply(self, requests, window, cx);
    }

    /// Whether something over the editor has the keyboard: a question or the export.
    pub(crate) fn is_covered(&self, window: &Window, cx: &App) -> bool {
        self.export.is_some() || message_box::blocks(window.window_handle(), cx)
    }

    /// An access key (Alt+F): opens its menu. Whether it was one.
    pub(crate) fn access_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let k = &e.keystroke.modifiers;
        if k.platform || self.is_covered(window, cx) {
            return false;
        }
        let matches = menu_keys::access_matches(&e.keystroke.key, &headers());
        let (taken, requests) = self.main_menu.keys.keys.access_key(k.alt, k.control, &matches);
        menu_keys::apply(self, requests, window, cx);
        taken
    }

    /// Every key, before the focused element: with a menu open the editor's shortcuts still work.
    pub(crate) fn key_first(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.main_menu.keys.keys.key_down();
        let m = &e.keystroke.modifiers;
        if self.main_menu.open.is_none() || !(m.control || m.platform) || self.is_covered(window, cx) || menu_keys::key_turn(MenuInUse::Main, false, &e.keystroke) != KeyTurn::Window {
            return;
        }
        if self.shortcut(e, window, cx) {
            self.main_menu.keys.keys.window_took_key();
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// Alt alone gives the menu bar the keyboard.
    pub(crate) fn modifiers_changed(&mut self, e: &ModifiersChangedEvent, window: &mut Window, cx: &mut Context<Self>) {
        let change = self.main_menu.keys.modifiers(e.modifiers);
        if self.is_covered(window, cx) {
            return;
        }
        self.sync_menu_focus(cx);
        let keys = &mut self.main_menu.keys.keys;
        if change.others_down {
            keys.key_down();
        }
        if change.others_up {
            keys.modifier_up();
        }
        let requests = match change.alt {
            Some(true) => keys.alt_down(false),
            Some(false) => keys.alt_up(false, change.others_held),
            None => return,
        };
        menu_keys::apply(self, requests, window, cx);
    }

    pub(crate) fn sync_menu_focus(&mut self, cx: &App) {
        let open = self.main_menu.open.as_ref().map(|(_, menu)| menu.clone());
        menu_keys::sync_menu_focus(self, open.as_ref(), cx);
    }

    /// A press anywhere, before anything hears it: one outside the menus ends their use.
    pub(crate) fn menu_press(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let inside = self.header_at(at).is_some() || self.main_menu.open.as_ref().is_some_and(|(_, menu)| menu.read(cx).contains(at, cx));
        let requests = self.main_menu.keys.keys.pointer_down(inside);
        menu_keys::apply(self, requests, window, cx);
        if !inside && self.main_menu.keys.focus.is_focused(window) {
            window.focus(&self.focus.clone(), cx);
        }
    }

    fn menu_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let keys = &self.main_menu.keys.keys;
        let underlines = keys.underlines();
        let ring = sharex_ui::focus::focus_colors(&palette(cx));
        let items: Vec<AnyElement> = headers()
            .into_iter()
            .enumerate()
            .map(|(n, name)| {
                let look = keys.look(n);
                let keyboard = keys.focus() == menu_keys::Focus::Header(n) && keys.submenu().is_none();
                let (fill, text) = menu_keys::header_colors(look);
                let header = div()
                    .id(("ve-menu", n))
                    .relative()
                    .h(px(m::MENU_HEADER_HEIGHT))
                    .px(px(m::MENU_HEADER_PADDING_X))
                    .rounded(px(m::MENU_HEADER_RADIUS))
                    .flex()
                    .items_center()
                    .whitespace_nowrap()
                    .text_color(hsla(text))
                    .when_some(fill, |d, fill| d.bg(hsla(fill)))
                    .hover(|s| s.bg(hsla(c::HOVER)));
                let header = sharex_ui::a11y::MenuItemA11y::new(pe::access_text(name).0, None, Some(look == Look::Open), None, keyboard).apply(header);
                let header = if matches!(look, Look::Selected { adorner: true }) { sharex_ui::focus::adorn(header, ring.0, ring.1) } else { header };
                let places = self.main_menu.headers.clone();
                header
                    .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                        if *hovered {
                            this.header_entered(n, window, cx);
                        } else {
                            this.main_menu.keys.keys.header_left(n);
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        let requests = this.main_menu.keys.keys.header_pressed(n);
                        menu_keys::apply(this, requests, window, cx);
                    }))
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                let mut places = places.borrow_mut();
                                if places.len() <= n {
                                    places.resize(n + 1, Bounds::default());
                                }
                                places[n] = bounds;
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(menu_keys::header_label(name, underlines, text, window, cx))
                    .when_some(self.main_menu.open.as_ref().filter(|(o, _)| *o == n).map(|(_, menu)| menu.clone()), |d, menu| {
                        d.child(div().absolute().top(px(m::MENU_HEADER_HEIGHT)).left_0().child(sharex_ui::dismiss::popup(gpui::anchored().snap_to_window_with_margin(px(4.0)).child(menu)).with_priority(4)))
                    })
                    .into_any_element()
            })
            .collect();
        sharex_ui::a11y::menu(div().id("ve-menu-bar").track_focus(&self.main_menu.keys.focus)).flex_none().h(px(m::MENU_HEIGHT)).px(px(m::MENU_PADDING_X)).flex().items_center().children(items)
    }

    /// Under an open menu: a press closes it, or goes to another header, which the pointer opens as it moves there.
    pub(crate) fn menu_layer(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        self.main_menu.open.as_ref()?;
        let (close, hover) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(
            div()
                .absolute()
                .inset_0()
                .child(sharex_ui::flyout::dismiss_layer(sharex_ui::dismiss::Kind::Popup, move |window, cx| {
                    let at = window.mouse_position();
                    let _ = close.update(cx, |this, cx| {
                        let header = this.header_at(at);
                        let keys = &mut this.main_menu.keys.keys;
                        let requests = match header {
                            _ if !window.is_window_active() => keys.deactivated(),
                            Some(n) => keys.header_pressed(n),
                            None => keys.pointer_down(false),
                        };
                        menu_keys::apply(this, requests, window, cx);
                    });
                }))
                .child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, window, _| {
                            window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                                if phase == DispatchPhase::Bubble {
                                    let _ = hover.update(cx, |this, cx| {
                                        if let Some(n) = this.header_at(e.position) {
                                            this.header_entered(n, window, cx);
                                        }
                                    });
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_0(),
                ),
        )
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
        status_bar(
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
                let view = cx.entity().downgrade();
                d.child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, window, _| {
                            let moved = view.clone();
                            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                                if phase == DispatchPhase::Capture {
                                    let _ = moved.update(cx, |this, cx| this.drag_gutter(along(e.position), e.pressed_button == Some(MouseButton::Left), cx));
                                }
                            });
                            window.on_mouse_event(move |_: &gpui::MouseUpEvent, phase, _, cx| {
                                if phase == DispatchPhase::Capture {
                                    let _ = view.update(cx, |this, cx| this.drag_gutter(0.0, false, cx));
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_0(),
                )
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

/// Facts, the first of them brighter, then what the mouse and the keys do.
fn status_bar(facts: Vec<String>, hint: &str) -> impl IntoElement + use<> {
    let facts = facts.into_iter().enumerate().map(|(n, fact)| div().flex_none().whitespace_nowrap().when(n == 0, |d| d.text_color(hsla(c::TEXT))).child(fact).into_any_element());
    div()
        .flex_none()
        .mt(px(m::STATUS_MARGIN_TOP))
        .h(px(m::STATUS_HEIGHT))
        .px(px(8.0))
        .bg(hsla(c::CHROME))
        .flex()
        .items_center()
        .gap(px(20.0))
        .text_size(px(m::SMALL_FONT_SIZE))
        .text_color(hsla(c::TEXT_DIM))
        .children(facts.collect::<Vec<AnyElement>>())
        .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(sharex_ui::keys::shortcut_text(hint).into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let mut keys: Vec<_> = headers().iter().map(|h| pe::access_text(h)).map(|(text, at)| text.chars().nth(at.expect("an access key")).unwrap().to_lowercase().to_string()).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), headers().len());
    }
}
