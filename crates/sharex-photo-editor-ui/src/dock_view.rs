//! The dock as a window draws it (`PanelDock.BuildGroup`, `Rebuild`): the groups of tabbed panels with the splitters
//! between them, the tab menu, and the splitter that sets the dock's width. A window is a [`DockHost`] that gives the
//! panels' titles and bodies and the texts.

use sharex_ui::tooltip::TooltipExt as _;
use crate::dock;
use crate::settings::PanelGroupLayout;
use gpui::prelude::FluentBuilder;
use gpui::{
    canvas, div, px, AnyElement, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, ParentElement, Pixels, Point, StatefulInteractiveElement, Styled, Window,
};
use sharex_theme::photo_editor::colors as c;
use sharex_theme::Rgba8;
use sharex_ui::flyout::{FlyoutEntry, FlyoutMenu};
use sharex_ui::{hsla, icon};
use std::cell::RefCell;
use std::rc::Rc;

/// The tab strip (`strip`, `Ui.Strip`) and an inactive tab under the pointer.
const STRIP: Rgba8 = Rgba8::rgb(0x282828);
const TAB_HOVER: Rgba8 = Rgba8::rgb(0x2E2E2E);

/// A window with a dock: it keeps the dock's state and gives the panels' titles and bodies and the menu's texts.
pub trait DockHost: Sized + 'static {
    fn dock(&mut self) -> &mut DockState;
    fn dock_ref(&self) -> &DockState;
    /// A panel's title (`EditorPanel.Title`), empty for an unknown one.
    fn panel_title(&self, id: &str) -> &'static str;
    /// The selected panel's body in an expanded group.
    fn panel_body(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement;
    fn dock_texts(&self) -> DockTexts;
}

/// The dock's texts and the panel menu button's icon.
#[derive(Clone, Copy)]
pub struct DockTexts {
    pub menu_icon: &'static str,
    pub menu_tip: &'static str,
    /// `Move to Group with {0}`.
    pub move_to_group: &'static str,
    pub move_to_new_group: &'static str,
    pub expand: &'static str,
    pub collapse: &'static str,
    pub close_panel: &'static str,
    pub last: LastItem,
}

/// The tab menu's last item.
#[derive(Clone, Copy)]
pub enum LastItem {
    /// Closes every panel of the group (the Photo editor).
    CloseTabGroup(&'static str),
    /// Puts the default layout back (`ResetLayout`).
    Reset(&'static str, fn() -> Vec<PanelGroupLayout>),
    /// `ShowPanel` ([`dock::show`]).
    pub fn show(&mut self, id: &str) {
        dock::show(&mut self.layout, id);
        self.changed();
    }

}

impl DockState {
    /// The dock with a layout (the saved one, checked, or the default).
    pub fn new(layout: Vec<PanelGroupLayout>) -> Self {
        DockState { layout, ..Default::default() }
    }

    /// `Rebuild`: after a change of the layout, the rows take their stars again (a splitter's move doesn't last), and
    /// a right press on a tab that may be gone is forgotten.
    pub fn changed(&mut self) {
        self.live = None;
        self.right_press = None;
        // The rows are new: a splitter's drag ends with the splitter it was on, which takes the keyboard with it, and
        // the old rows' measurements aren't the new ones' (a new row has none until it is laid out).
        self.drag = None;
        // Before the dock's first frame there are no splitters yet.
        if self.focus.len() > 1 {
            self.retired.extend(self.focus.drain(1..));
        }
        self.heights.borrow_mut().clear();
        self.measured.set(false);
    }

    /// The splitters' drags end, keeping what they did.
    pub fn end_drags(&mut self) {
        self.drag = None;
        self.width_drag = None;
    }

    /// Whether the keyboard was on a row splitter a rebuild replaced; those are forgotten.
    pub fn focus_on_retired_splitter(&mut self, window: &Window) -> bool {
        let focused = self.retired.iter().any(|f| f.is_focused(window));
        self.retired.clear();
        focused
    }

    /// `SaveLayout`: each group in a star row gets its share of the dock now, in the layout (for the next rebuild),
    /// and that layout is what's saved; the row definitions drawn now stay as they are until then.
    pub fn saved_layout(&mut self) -> Vec<PanelGroupLayout> {
        let heights = self.heights.borrow().clone();
        // Only rows laid out since the last rebuild have heights (`ActualHeight`).
        if self.measured.get() && heights.len() == self.layout.len() {
            let rows = dock::start_rows(&self.layout, self.live.as_deref());
            dock::saved_heights(&mut self.layout, &rows, &heights, self.dock_height.get());
            self.live = Some(rows);
        }
        self.layout.clone()
    }

    /// Whether the keyboard is on a splitter that isn't drawn: of the dock's own and its row splitters, the first
    /// `drawn` are.
    pub fn focus_on_hidden_splitter(&self, drawn: usize, window: &Window) -> bool {
        self.focus.iter().skip(drawn).any(|f| f.is_focused(window))
    }

    /// A right release away from the window: the tab's press is over.
    pub fn forget_right_press(&mut self) {
        self.right_press = None;
    }

    /// The centre column's drawn width, the dock splitter's budget with the dock's own width.
    pub fn center_width(&self) -> Rc<std::cell::Cell<f32>> {
        self.center_width.clone()
    }

    /// A row as drawn: as a splitter left it, else from its group (`Height` stars, at least 0.2; collapsed:
    /// automatic).
    fn row(&self, index: usize) -> dock::Row {
        if let Some(r) = self.live.as_ref().and_then(|l| l.get(index)) {
            return *r;
        }
        match self.layout.get(index) {
            Some(g) if g.collapsed => dock::Row::Auto,
            Some(g) => dock::Row::Star(g.height.max(0.2)),
            None => dock::Row::Auto,
        }
    }

    /// Starts moving the row splitter `above` (`InitializeData`).
    fn begin_rows(&mut self, above: usize, at: f32) {
        let heights = self.heights.borrow().clone();
        let start = dock::start_rows(&self.layout, self.live.as_deref());
        self.drag = Some((above, at, heights, start, self.live.clone()));
    }
}

/// What the dock keeps between frames.
#[derive(Default)]
pub struct DockState {
    /// The groups, as the settings' `Panels`.
    pub layout: Vec<PanelGroupLayout>,
    /// The groups' drawn heights, for the splitters and `SaveLayout`.
    heights: Rc<RefCell<Vec<f32>>>,
    /// The dock's drawn height.
    dock_height: Rc<std::cell::Cell<f32>>,
    /// Whether the rows were laid out since the last rebuild, so `heights` are theirs.
    measured: Rc<std::cell::Cell<bool>>,
    /// The rows as splitters left them, until the next change of the layout (`GridSplitter` sets the row
    /// definitions, not the groups' `Height`).
    live: Option<Vec<dock::Row>>,
    /// The centre column's drawn width.
    center_width: Rc<std::cell::Cell<f32>>,
    /// The splitters' focus (`GridSplitter` is focusable): the dock's own, then one per row splitter.
    focus: Vec<gpui::FocusHandle>,
    /// The row splitters' focus a rebuild replaced, until the next frame gives the window the keyboard if one had it.
    retired: Vec<gpui::FocusHandle>,
    /// The tab a right press went to: its release opens that tab's menu (the press captures the pointer).
    right_press: Option<(usize, String)>,
    /// The dock's own width while its splitter is dragged, until visibility is applied again (`ApplyVisibility`
    /// sets the column back to the clamped setting).
    pub live_width: Option<f32>,
    /// The dock splitter being dragged: where the press was, the width then and the budget (that width and the
    /// centre column's), and the width to go back to on Escape.
    width_drag: Option<(f32, f32, f32, Option<f32>)>,
    /// The Photo editor's History list's scroll position.
    pub(crate) history_scroll: gpui::ScrollHandle,
    /// The Photo editor's Properties panel's scroll position.
    pub(crate) properties_scroll: gpui::ScrollHandle,
    /// The history the History list last showed (the document and its history's revision), so a change brings the
    /// current state into view.
    pub(crate) history_shown: Option<(u64, u64)>,
    /// A row splitter being dragged: which, where the press was, the heights and rows it started from, and the rows
    /// to go back to on Escape.
    drag: Option<(usize, f32, Vec<f32>, Vec<dock::Row>, Option<Vec<dock::Row>>)>,
    /// The tab menu open, where it opens.
    pub menu: Option<(Point<Pixels>, Entity<FlyoutMenu>)>,
    /// The menu is a button's flyout (`Popup` light dismiss) rather than a context menu.
    pub menu_is_flyout: bool,
}

/// The dock: the groups stacked by their heights (`Height` stars, at least 60 each; a collapsed group is its 26px
/// header) with splitters between them.
pub fn dock_view<V: DockHost>(v: &mut V, window: &mut Window, cx: &mut Context<V>) -> impl IntoElement + use<V> {
    let count = v.dock_ref().layout.len();
    let heights = v.dock_ref().heights.clone();
    {
        let mut h = heights.borrow_mut();
        h.resize(count, 0.0);
    }
    let (dock_height, measured) = (v.dock_ref().dock_height.clone(), v.dock_ref().measured.clone());
    // The rows' own measuring canvases run in the same frame.
    let mut column = div().relative().flex().flex_col().size_full().bg(hsla(c::CHROME)).child(
        canvas(
            move |b, _, _| {
                dock_height.set(f32::from(b.size.height));
                measured.set(true);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0(),
    );
    for i in 0..count {
        if i > 0 {
            column = column.child(splitter(v, i - 1, cx));
        }
        let group = group_view(v, i, window, cx);
        let store = heights.clone();
        let measured = group.child(
            canvas(
                move |b, _, _| {
                    if let Some(h) = store.borrow_mut().get_mut(i) {
                        *h = f32::from(b.size.height);
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
        column = column.child(measured);
    }
    column
}

/// A splitter's focus handle (`index` 0 is the dock's own splitter, then the row splitters).
fn splitter_focus<V: DockHost>(v: &mut V, index: usize, cx: &mut Context<V>) -> gpui::FocusHandle {
    let dock = v.dock();
    while dock.focus.len() <= index {
        dock.focus.push(cx.focus_handle().tab_stop(true));
    }
    dock.focus[index].clone()
}

/// A splitter between group `above` and the next (`GridSplitter`, 6px, #1E1E1E): a drag, or the Up and Down keys
/// by 10 (`KeyboardIncrement`), move the rows as [`dock::move_rows`] does; Escape during a drag puts them back.
fn splitter<V: DockHost>(v: &mut V, above: usize, cx: &mut Context<V>) -> AnyElement {
    let dragging = v.dock_ref().drag.as_ref().is_some_and(|d| d.0 == above);
    let focus = splitter_focus(v, above + 1, cx);
    let to_focus = focus.clone();
    div()
        .id(("pe-dock-splitter", above))
        .track_focus(&focus)
        .flex_none()
        .h(px(dock::SPLITTER))
        .bg(hsla(c::GUTTER))
        .cursor(gpui::CursorStyle::ResizeRow)
        .on_mouse_down(MouseButton::Left, cx.listener(move |v: &mut V, e: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            window.focus(&to_focus, cx);
            v.dock().begin_rows(above, f32::from(e.position.y));
            cx.notify();
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(|v: &mut V, _, _, cx| {
            v.dock().drag = None;
            cx.notify();
        }))
        .on_mouse_up_out(MouseButton::Left, cx.listener(|v: &mut V, _, _, cx| {
            v.dock().drag = None;
            cx.notify();
        }))
        .on_key_down(cx.listener(move |v: &mut V, e: &gpui::KeyDownEvent, _, cx| {
            let dock = v.dock();
            match e.keystroke.key.as_str() {
                "escape" if dock.drag.is_some() => {
                    if let Some((_, _, _, _, before)) = dock.drag.take() {
                        dock.live = before;
                    }
                }
                "up" | "down" if dock.drag.is_none() => {
                    let d = if e.keystroke.key == "up" { -10.0 } else { 10.0 };
                    let heights = dock.heights.borrow().clone();
                    let start = dock::start_rows(&dock.layout, dock.live.as_deref());
                    dock.live = Some(dock::move_rows(&start, &heights, above, d));
                }
                _ => return,
            }
            cx.stop_propagation();
            cx.notify();
        }))
        .when(dragging, |d| {
            // The drag follows the pointer anywhere until the button comes up.
            let view = cx.entity().downgrade();
            d.child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                            if phase != gpui::DispatchPhase::Bubble {
                                return;
                            }
                            let _ = view.update(cx, |v, cx| drag_splitter(v, e, cx));
                        });
                    },
                )
                .absolute()
                .size_0(),
            )
        })
        .into_any_element()
}

fn drag_splitter<V: DockHost>(v: &mut V, e: &MouseMoveEvent, cx: &mut Context<V>) {
    let dock = v.dock();
    let Some((above, start, heights, rows, _)) = dock.drag.clone() else { return };
    if e.pressed_button != Some(MouseButton::Left) {
        dock.drag = None;
        cx.notify();
        return;
    }
    dock.live = Some(dock::move_rows(&rows, &heights, above, f32::from(e.position.y) - start));
    cx.notify();
}

/// `BuildGroup`: the 26px tab strip (#282828) with the tabs and the panel menu button, and under it the selected
/// panel on the panel colour while the group is expanded.
fn group_view<V: DockHost>(v: &mut V, index: usize, window: &mut Window, cx: &mut Context<V>) -> gpui::Div {
    let group = v.dock_ref().layout[index].clone();
    let texts = v.dock_texts();
    // Heights round up to device pixels and paddings to the nearest (halves to even), as Avalonia rounds them: the 26px
    // strip is 33 device pixels at 125%, where GPUI made it 32 (#1087).
    let scale = window.scale_factor();
    let (up, round) = (|v: f32| px(sharex_ui::layout_round::round_up(v, scale)), |v: f32| px(sharex_ui::layout_round::round(v, scale)));
    let tabs = group.panels.iter().enumerate().map(|(t, id)| {
        let selected = group.selected.as_deref() == Some(id.as_str()) && !group.collapsed;
        let (pressed, menu_id) = (id.clone(), id.clone());
        div()
            .id(("pe-dock-tab", index * 64 + t))
            .h(up(26.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .whitespace_nowrap()
            .cursor_pointer()
            .when(selected, |d| d.bg(hsla(c::CHROME)).text_color(hsla(c::WHITE)).font_weight(FontWeight::SEMIBOLD))
            .when(!selected, |d| d.text_color(hsla(c::TAB_INACTIVE_TEXT)).hover(|s| s.bg(hsla(TAB_HOVER))))
            .child(v.panel_title(id).to_string())
            // `PointerPressed`: every button but the right one selects or collapses; the right press opens the
            // tab's menu on its release, wherever that is (the press captures the pointer, `ContextRequested`).
            .on_any_mouse_down(cx.listener(move |v: &mut V, e: &MouseDownEvent, _, cx| {
                let dock = v.dock();
                if e.button == MouseButton::Right {
                    dock.right_press = Some((index, menu_id.clone()));
                    return;
                }
                if let Some(g) = dock.layout.get_mut(index) {
                    dock::press_tab(g, &pressed, e.click_count >= 2);
                }
                dock.changed();
                cx.notify();
            }))
    });
    let tabs: Vec<_> = tabs.collect();
    let menu_target = group.selected.clone();
    let menu_button = div()
        .id(("pe-dock-menu", index))
        .h(up(22.0))
        .px(round(6.0))
        .mr(px(4.0))
        .flex()
        .items_center()
        .rounded(px(3.0))
        .hover(|s| s.bg(hsla(c::HOVER)))
        .child(icon(texts.menu_icon, 12.0, c::TEXT))
        .tip_styled(texts.menu_tip, crate::window::tooltip_style())
        .when_some(menu_target, |d, id| {
            d.on_click(cx.listener(move |v: &mut V, e: &gpui::ClickEvent, window, cx| {
                open_dock_menu(v, index, id.clone(), e.position(), window, cx);
            }))
        });
    let header = div().flex_none().h(up(26.0)).bg(hsla(STRIP)).flex().items_center().child(div().flex_1().min_w_0().flex().overflow_hidden().children(tabs)).child(menu_button);
    let body = (!group.collapsed).then(|| group.selected.clone()).flatten().map(|id| v.panel_body(&id, window, cx));
    let mut d = div().relative().flex().flex_col().overflow_hidden().bg(hsla(c::CHROME)).child(header).children(body);
    let dock = v.dock_ref();
    match dock.row(index) {
        dock::Row::Auto => d = d.flex_none(),
        dock::Row::Px(h) => d = d.flex_none().h(px(h)),
        dock::Row::Star(star) => {
            // `GridLength(Height, Star)` with `MinHeight = 60`. The star rows share all the room left (a flex
            // factor sum under 1 would leave some), so the factors are scaled to sum to the number of star rows.
            let stars: Vec<f64> = (0..dock.layout.len())
                .filter_map(|i| match dock.row(i) {
                    dock::Row::Star(v) => Some(v),
                    _ => None,
                })
                .collect();
            let sum: f64 = stars.iter().sum();
            let factor = if sum > 0.0 { star / sum * stars.len() as f64 } else { 1.0 };
            d.style().flex_grow = Some(factor as f32);
            d = d.flex_basis(px(0.0)).min_h(px(60.0));
        }
    }
    d
}

/// The splitter left of the dock (`_dockSplitter`, 6px #1E1E1E): a drag, or Left and Right by 10, set the dock's
/// width, at least 200 (`MinWidth`) and at most the width it had and the centre column's together; Escape during
/// a drag puts it back.
pub fn dock_gutter<V: DockHost>(v: &mut V, width: f32, cx: &mut Context<V>) -> AnyElement {
    let dragging = v.dock_ref().width_drag.is_some();
    let focus = splitter_focus(v, 0, cx);
    let to_focus = focus.clone();
    let center = v.dock_ref().center_width.clone();
    let key_center = center.clone();
    div()
        .id("pe-dock-gutter")
        .track_focus(&focus)
        .flex_none()
        .w(px(sharex_ui::layout_round::round_up(sharex_theme::photo_editor::metrics::DOCK_SPLITTER_WIDTH, sharex_ui::border::scale())))
        .h_full()
        .bg(hsla(c::GUTTER))
        .cursor(gpui::CursorStyle::ResizeColumn)
        .on_mouse_down(MouseButton::Left, cx.listener(move |v: &mut V, e: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            window.focus(&to_focus, cx);
            let dock = v.dock();
            dock.width_drag = Some((f32::from(e.position.x), width, width + center.get(), dock.live_width));
            cx.notify();
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(|v: &mut V, _, _, cx| {
            v.dock().width_drag = None;
            cx.notify();
        }))
        .on_mouse_up_out(MouseButton::Left, cx.listener(|v: &mut V, _, _, cx| {
            v.dock().width_drag = None;
            cx.notify();
        }))
        .on_key_down(cx.listener(move |v: &mut V, e: &gpui::KeyDownEvent, _, cx| {
            let dock = v.dock();
            match e.keystroke.key.as_str() {
                "escape" if dock.width_drag.is_some() => {
                    if let Some((_, _, _, before)) = dock.width_drag.take() {
                        dock.live_width = before;
                    }
                }
                "left" | "right" if dock.width_drag.is_none() => {
                    let d = if e.keystroke.key == "left" { -10.0 } else { 10.0 };
                    dock.live_width = Some(dock::dock_width(width, d, width + key_center.get()));
                }
                _ => return,
            }
            cx.stop_propagation();
            cx.notify();
        }))
        .when(dragging, |d| {
            let view = cx.entity().downgrade();
            d.child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                            if phase != gpui::DispatchPhase::Bubble {
                                return;
                            }
                            let _ = view.update(cx, |v, cx| {
                                let dock = v.dock();
                                let Some((start, from, budget, _)) = dock.width_drag else { return };
                                if e.pressed_button != Some(MouseButton::Left) {
                                    dock.width_drag = None;
                                } else {
                                    dock.live_width = Some(dock::dock_width(from, f32::from(e.position.x) - start, budget));
                                }
                                cx.notify();
                            });
                        });
                    },
                )
                .absolute()
                .size_0(),
            )
        })
        .into_any_element()
}

/// A right release anywhere (`ContextRequested` on the tab that took the press): that tab's menu.
pub fn right_release<V: DockHost>(v: &mut V, at: Point<Pixels>, window: &mut Window, cx: &mut Context<V>) {
    if let Some((index, id)) = v.dock().right_press.take() {
        if v.dock_ref().layout.get(index).is_some_and(|g| g.panels.contains(&id)) {
            open_dock_menu(v, index, id, at, window, cx);
        }
    }
}

/// `CreatePanelMenu`: move the panel to another group or a new one, collapse or expand the group, close the panel,
/// then close the group or reset the layout.
fn open_dock_menu<V: DockHost>(v: &mut V, group: usize, id: String, at: Point<Pixels>, window: &mut Window, cx: &mut Context<V>) {
    let layout = v.dock_ref().layout.clone();
    let Some(this) = layout.get(group) else { return };
    let texts = v.dock_texts();
    let view = cx.entity().downgrade();
    let handle = window.window_handle();
    let act = |f: Rc<dyn Fn(&mut DockState)>| {
        let view = view.clone();
        move |cx: &mut gpui::App| {
            let (view, f) = (view.clone(), f.clone());
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, _, cx| {
                    let _ = view.update(cx, |v, cx| {
                        let dock = v.dock();
                        f(dock);
                        dock.changed();
                        cx.notify();
                    });
                });
            });
        }
    };
    let mut entries: Vec<FlyoutEntry> = Vec::new();
    for (i, other) in layout.iter().enumerate().filter(|(i, _)| *i != group) {
        let titles: Vec<String> = other.panels.iter().map(|p| v.panel_title(p).to_string()).collect();
        let text = texts.move_to_group.replacen("{0}", &titles.join(", "), 1);
        let id = id.clone();
        entries.push(FlyoutEntry::item(text, "", act(Rc::new(move |d| dock::move_to(&mut d.layout, &id, Some(i))))));
    }
    if !entries.is_empty() {
        entries.push(FlyoutEntry::Separator);
    }
    let (move_id, close_id) = (id.clone(), id);
    let group_panels = this.panels.clone();
    entries.push(FlyoutEntry::item(texts.move_to_new_group.to_string(), "", act(Rc::new(move |d| dock::move_to(&mut d.layout, &move_id, None)))));
    let collapse = if this.collapsed { texts.expand } else { texts.collapse };
    entries.push(FlyoutEntry::item(collapse.to_string(), "", act(Rc::new(move |d| {
        if let Some(g) = d.layout.get_mut(group) {
            g.collapsed = !g.collapsed;
        }
    }))));
    entries.push(FlyoutEntry::Separator);
    entries.push(FlyoutEntry::item(texts.close_panel.to_string(), "", act(Rc::new(move |d| dock::close(&mut d.layout, &close_id)))));
    match texts.last {
        LastItem::CloseTabGroup(text) => entries.push(FlyoutEntry::item(text.to_string(), "", act(Rc::new(move |d| {
            for p in &group_panels {
                dock::close(&mut d.layout, p);
            }
        })))),
        LastItem::Reset(text, default) => entries.push(FlyoutEntry::item(text.to_string(), "", act(Rc::new(move |d| d.layout = default())))),
    }
    let entries = Rc::new(entries);
    let look = crate::menu_bar::menu_look(cx);
    let close_view = cx.entity().downgrade();
    let menu = cx.new(move |_| {
        FlyoutMenu::new(
            "pe-dock-tab-menu",
            move |_| entries.as_ref().clone(),
            move |_, cx| {
                let _ = close_view.update(cx, |v, cx| {
                    v.dock().menu = None;
                    cx.notify();
                });
            },
        )
        .look(look)
        .priority(4)
    });
    let dock = v.dock();
    dock.menu = Some((at, menu));
    dock.menu_is_flyout = false;
    cx.notify();
}

/// The open tab menu at its place, with the layer a press outside closes it on (`ContextMenu`).
pub fn dock_menu_layer<V: DockHost>(v: &mut V, cx: &mut Context<V>) -> Option<AnyElement> {
    let (at, menu) = v.dock_ref().menu.clone()?;
    let view = cx.entity().downgrade();
    let flyout = v.dock_ref().menu_is_flyout;
    let kind = if flyout { sharex_ui::dismiss::Kind::Popup } else { sharex_ui::dismiss::Kind::ContextMenu };
    // A context menu opens with its top left at the pointer and, where that runs past the window's right or bottom
    // edge, on the other side of the pointer (Avalonia's `PlacementMode.Pointer` flips it), sliding in only when
    // neither side fits. A button's flyout stays in the window, 4 from its edges.
    let anchored = gpui::anchored().position(at);
    let anchored = if flyout { anchored.snap_to_window_with_margin(px(4.0)) } else { anchored };
    Some(
        div()
            .absolute()
            .inset_0()
            .child(sharex_ui::flyout::dismiss_layer(kind, move |_, cx| {
                let _ = view.update(cx, |v, cx| {
                    v.dock().menu = None;
                    cx.notify();
                });
            }))
            .child(sharex_ui::dismiss::popup(anchored.child(menu)).with_priority(4))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rebuild_before_the_dock_was_drawn_has_no_splitters_to_drop() {
        let mut dock = DockState::new(dock::default_layout());
        dock.changed();
        assert!(dock.retired.is_empty());
        assert_eq!(dock.saved_layout().len(), dock.layout.len());
    }
}
