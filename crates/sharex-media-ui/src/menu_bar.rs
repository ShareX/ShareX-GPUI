//! The menus in the title bar, by the mouse and the keys.

use crate::controls::palette;
use crate::lists::HasLists;
use gpui::{
    canvas, div, prelude::FluentBuilder, px, AnyElement, App, AppContext, Bounds, Context, DispatchPhase, Entity, InteractiveElement, IntoElement, KeyDownEvent, ModifiersChangedEvent,
    MouseButton, MouseDownEvent, ParentElement, Pixels, Point, StatefulInteractiveElement, Styled, Window,
};
use sharex_photo_editor_ui::chrome as pe;
use sharex_photo_editor_ui::menu_keys::{self, Look, MenuBarHost, MenuBarKeyboard};
use sharex_theme::photo_editor::{colors as c, metrics as m};
use sharex_ui::flyout::{FlyoutEntry, FlyoutMenu};
use sharex_ui::hsla;
use std::cell::RefCell;
use std::rc::Rc;

/// The menu bar's state.
pub struct MainMenu {
    pub keys: MenuBarKeyboard,
    pub open: Option<(usize, Entity<FlyoutMenu>)>,
    /// Where the headers were last drawn.
    pub headers: Rc<RefCell<Vec<Bounds<Pixels>>>>,
}

impl MainMenu {
    /// For a bar with this many menus.
    pub fn new<V>(headers: usize, cx: &mut Context<V>) -> Self {
        Self { keys: MenuBarKeyboard::new(headers, cx), open: None, headers: Default::default() }
    }
}

/// A window with a menu bar. Its [`MenuBarHost`] leaves the menus to [`Self::open_main_menu`] and [`Self::close_main_menu`].
pub trait HasMenuBar: MenuBarHost + HasLists {
    fn main_menu(&self) -> &MainMenu;
    fn main_menu_mut(&mut self) -> &mut MainMenu;
    /// The menus' names, with their access keys.
    fn headers() -> Vec<&'static str>;
    /// What is in menu `index`.
    fn menu_entries(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> Vec<FlyoutEntry>;
    /// Whether something over the editor has the keyboard: a question or the export.
    fn is_covered(&self, window: &Window, cx: &App) -> bool;
    /// Whether a text box has the keyboard.
    fn is_typing(&self, window: &Window, cx: &App) -> bool;
    /// Does what a key is for in the editor. Whether it is for anything.
    fn shortcut(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool;

    /// A menu is about to open.
    fn before_menu(&mut self, _: &mut Context<Self>) {}

    /// Opens menu `index`, with its first item chosen when `first`.
    fn open_main_menu(&mut self, index: usize, first: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.lists_mut().menu = None;
        self.before_menu(cx);
        let entries = self.menu_entries(index, window, cx);
        let first = if first { entries.iter().position(|e| matches!(e, FlyoutEntry::Item(i) if i.enabled)) } else { None };
        let (close, hook, handle, look) = (cx.entity().downgrade(), cx.entity().downgrade(), window.window_handle(), pe::menu_look(cx));
        let menu = cx.new(move |_| {
            let menu = FlyoutMenu::new(
                format!("editor-menu-{index}"),
                move |_| entries.clone(),
                move |window, cx| {
                    let _ = close.update(cx, |this, cx| {
                        this.main_menu_mut().open = None;
                        let requests = this.main_menu_mut().keys.keys.menu_closed();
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
        self.main_menu_mut().open = Some((index, menu));
        cx.notify();
    }

    fn close_main_menu(&mut self, cx: &mut Context<Self>) {
        if self.main_menu_mut().open.take().is_some() {
            cx.notify();
        }
    }

    /// A key, once nothing over the editor has the keyboard.
    fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_menu_focus(cx);
        let alt = e.keystroke.modifiers.alt;
        if self.main_menu_mut().open.is_some() || self.lists().menu.is_some() || self.is_typing(window, cx) {
            if alt && self.lists().menu.is_none() && self.access_key(e, window, cx) {
                cx.stop_propagation();
            }
            return;
        }
        // The menu bar has the keyboard after Alt.
        if self.main_menu_mut().keys.keys.has_keyboard() {
            let taken = match menu_keys::Key::from_name(&e.keystroke.key) {
                Some(key) => {
                    let (taken, requests) = self.main_menu_mut().keys.keys.key(key);
                    menu_keys::apply(self, requests, window, cx);
                    taken
                }
                None => false,
            };
            if taken || self.access_key(e, window, cx) {
                cx.stop_propagation();
            }
            return;
        }
        if self.shortcut(e, window, cx) {
            self.main_menu_mut().keys.keys.window_took_key();
            cx.stop_propagation();
        } else if alt && self.access_key(e, window, cx) {
            cx.stop_propagation();
        }
    }

    fn header_at(&self, point: Point<Pixels>) -> Option<usize> {
        self.main_menu().headers.borrow().iter().position(|b| b.contains(&point))
    }

    fn header_entered(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let requests = self.main_menu_mut().keys.keys.header_entered(index);
        menu_keys::apply(self, requests, window, cx);
    }

    /// An access key (Alt+F): opens its menu. Whether it was one.
    fn access_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let k = &e.keystroke.modifiers;
        if k.platform || self.is_covered(window, cx) {
            return false;
        }
        let matches = menu_keys::access_matches(&e.keystroke.key, &Self::headers());
        let (taken, requests) = self.main_menu_mut().keys.keys.access_key(k.alt, k.control, &matches);
        menu_keys::apply(self, requests, window, cx);
        taken
    }

    /// Every key, before the focused element: with a menu open the editor's shortcuts still work.
    fn key_first(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.main_menu_mut().keys.keys.key_down();
        let m = &e.keystroke.modifiers;
        if self.main_menu_mut().open.is_none() || !(m.control || m.platform) || self.is_covered(window, cx) || menu_keys::main_menu_keeps(&e.keystroke) {
            return;
        }
        if self.shortcut(e, window, cx) {
            self.main_menu_mut().keys.keys.window_took_key();
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// Alt alone gives the menu bar the keyboard.
    fn modifiers_changed(&mut self, e: &ModifiersChangedEvent, window: &mut Window, cx: &mut Context<Self>) {
        let change = self.main_menu_mut().keys.modifiers(e.modifiers);
        if self.is_covered(window, cx) {
            return;
        }
        self.sync_menu_focus(cx);
        let keys = &mut self.main_menu_mut().keys.keys;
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

    fn sync_menu_focus(&mut self, cx: &App) {
        let open = self.main_menu_mut().open.as_ref().map(|(_, menu)| menu.clone());
        menu_keys::sync_menu_focus(self, open.as_ref(), cx);
    }

    /// A press anywhere, before anything hears it: one outside the menus ends their use.
    fn menu_press(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let inside = self.header_at(at).is_some() || self.main_menu_mut().open.as_ref().is_some_and(|(_, menu)| menu.read(cx).contains(at, cx));
        let requests = self.main_menu_mut().keys.keys.pointer_down(inside);
        menu_keys::apply(self, requests, window, cx);
        if !inside && self.main_menu_mut().keys.focus.is_focused(window) {
            window.focus(&self.root_focus(), cx);
        }
    }

    fn menu_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<Self> {
        let keys = &self.main_menu().keys.keys;
        let underlines = keys.underlines();
        let ring = sharex_ui::focus::focus_colors(&palette(cx));
        let items: Vec<AnyElement> = Self::headers()
            .into_iter()
            .enumerate()
            .map(|(n, name)| {
                let look = keys.look(n);
                let keyboard = keys.focus() == menu_keys::Focus::Header(n) && keys.submenu().is_none();
                let (fill, text) = menu_keys::header_colors(look);
                let header = div()
                    .id(("editor-menu", n))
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
                let places = self.main_menu().headers.clone();
                header
                    .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                        if *hovered {
                            this.header_entered(n, window, cx);
                        } else {
                            this.main_menu_mut().keys.keys.header_left(n);
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        let requests = this.main_menu_mut().keys.keys.header_pressed(n);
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
                    .when_some(self.main_menu().open.as_ref().filter(|(o, _)| *o == n).map(|(_, menu)| menu.clone()), |d, menu| {
                        d.child(div().absolute().top(px(m::MENU_HEADER_HEIGHT)).left_0().child(sharex_ui::dismiss::popup(gpui::anchored().snap_to_window_with_margin(px(4.0)).child(menu)).with_priority(4)))
                    })
                    .into_any_element()
            })
            .collect();
        sharex_ui::a11y::menu(div().id("editor-menu-bar").track_focus(&self.main_menu().keys.focus)).flex_none().h(px(m::MENU_HEIGHT)).px(px(m::MENU_PADDING_X)).flex().items_center().children(items)
    }

    /// Under an open menu: a press closes it, or goes to another header, which the pointer opens as it moves there.
    fn menu_layer(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<Self>> {
        self.main_menu().open.as_ref()?;
        let close = cx.entity().downgrade();
        Some(
            div()
                .absolute()
                .inset_0()
                .child(sharex_ui::flyout::dismiss_layer(sharex_ui::dismiss::Kind::Popup, move |window, cx| {
                    let at = window.mouse_position();
                    let _ = close.update(cx, |this, cx| {
                        let header = this.header_at(at);
                        let keys = &mut this.main_menu_mut().keys.keys;
                        let requests = match header {
                            _ if !window.is_window_active() => keys.deactivated(),
                            Some(n) => keys.header_pressed(n),
                            None => keys.pointer_down(false),
                        };
                        menu_keys::apply(this, requests, window, cx);
                    });
                }))
                .child(sharex_ui::pointer::on_move(cx, DispatchPhase::Bubble, |this: &mut Self, e, window, cx| {
                    if let Some(n) = this.header_at(e.position) {
                        this.header_entered(n, window, cx);
                    }
                })),
        )
    }

    /// Hears every press in the window before anything else does ([`Self::menu_press`]). A child of the window's root.
    fn menu_presses(&self, cx: &mut Context<Self>) -> impl IntoElement + use<Self> {
        let pressed = cx.entity().downgrade();
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = pressed.update(cx, |this, cx| this.menu_press(e.position, window, cx));
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }
}
