//! The menus and drop-down lists of a window.

use gpui::{div, prelude::FluentBuilder, px, AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, Pixels, Point, Render, SharedString, Styled, Window};
use sharex_photo_editor_ui::chrome as pe;
use sharex_ui::flyout::{FlyoutEntry, FlyoutMenu};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

/// Which list of a window is open, and its context menu.
#[derive(Default)]
pub struct Lists {
    pub open_combo: Option<&'static str>,
    /// How wide the lists' boxes were last drawn.
    combo_widths: RefCell<HashMap<&'static str, Rc<Cell<f32>>>>,
    /// The context menu.
    pub menu: Option<(Point<Pixels>, Entity<FlyoutMenu>)>,
}

/// A window with [`Lists`].
pub trait HasLists: Render + Sized {
    fn lists(&self) -> &Lists;
    fn lists_mut(&mut self) -> &mut Lists;

    /// A menu item that does something in this window.
    fn entry(&self, label: impl Into<SharedString>, icon: &'static str, gesture: &'static str, window: &Window, cx: &mut Context<Self>, act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static) -> FlyoutEntry {
        let (view, handle, act) = (cx.entity().downgrade(), window.window_handle(), Rc::new(act));
        let entry = FlyoutEntry::item(label, icon, move |cx| {
            let (view, act) = (view.clone(), act.clone());
            // The menu runs this while the window is being updated.
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| view.update(cx, |this, cx| act(this, window, cx)));
            });
        });
        if gesture.is_empty() { entry } else { entry.gesture(SharedString::from(sharex_ui::keys::shortcut_text(gesture).into_owned())) }
    }

    /// Opens the context menu.
    fn open_menu(&mut self, at: Point<Pixels>, entries: Vec<FlyoutEntry>, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        // With room for the icons.
        let mut look = (*pe::menu_look(cx)).clone();
        (look.icon_column, look.icon_gap) = (16.0, 8.0);
        let menu = cx.new(|_| {
            FlyoutMenu::new("editor-menu", move |_| entries.clone(), move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.lists_mut().menu = None;
                    cx.notify();
                });
            })
            .look(Rc::new(look))
        });
        self.lists_mut().menu = Some((at, menu));
        cx.notify();
    }

    /// The open context menu, over what is under it.
    fn context_menu_layer(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some((position, menu)) = self.lists().menu.clone() else { return Vec::new() };
        let view = cx.entity().downgrade();
        let dismiss = sharex_ui::flyout::dismiss_layer(sharex_ui::dismiss::Kind::ContextMenu, move |_, cx| {
            let _ = view.update(cx, |this, cx| {
                this.lists_mut().menu = None;
                cx.notify();
            });
        });
        let menu = sharex_ui::dismiss::popup(gpui::anchored().position(position).snap_to_window_with_margin(px(4.0)).child(menu)).with_priority(3);
        vec![dismiss.into_any_element(), menu.into_any_element()]
    }

    /// A drop-down list of `items`, `width` wide or as wide as its place (0).
    #[allow(clippy::too_many_arguments)]
    fn combo(
        &self,
        id: &'static str,
        name: &'static str,
        items: Vec<SharedString>,
        selected: Option<usize>,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_select: impl Fn(&mut Self, usize, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let select = Rc::new(sharex_ui::fields::by_value(cx, move |this: &mut Self, index: usize, window, cx| {
            this.lists_mut().open_combo = None;
            on_select(this, index, window, cx);
            cx.notify();
        }));
        let set_open = sharex_ui::fields::by_value(cx, move |this: &mut Self, open: bool, _, cx| {
            this.lists_mut().open_combo = open.then_some(id);
            cx.notify();
        });
        let combo = pe::Combo { key: id.into(), name: name.into(), items, selected, open: self.lists().open_combo == Some(id), enabled: true, min_width: width };
        let drawn = self.lists().combo_widths.borrow_mut().entry(id).or_default().clone();
        let combo = pe::combo(combo, drawn, Rc::new(set_open), Rc::new(move |i, w: &mut Window, cx: &mut App| select(i, w, cx)), window, cx);
        div()
            .map(|d| if width > 0.0 { d.flex_none().w(px(width)) } else { d.w_full() })
            .child(combo)
            .into_any_element()
    }
}
