//! Menus in the `MenuFlyoutPresenter` / `ContextMenu` style of ShareX: `Background.Menu`, 1px border, items with an
//! icon column, 14px headers, the input gesture on the right and the accent gradient on hover.
//!
//! Built like the main window's cascading menus ([`crate::flyout`]): each panel takes the pointer and keeps presses
//! from reaching what is under it (the editor canvas), each panel is a layer of its own drawn past the window where it
//! doesn't fit in it (a submenu anchored to its row), and a press outside the menu lands on a full-window layer under it
//! that closes the menu, or, outside the window, reaches the menu itself.
//!
//! Screen readers see a `Menu` of `MenuItem`s named after their headers, a submenu's item expanded while it is open
//! ([`crate::a11y::MenuItemA11y`]).

use crate::border::ScaledBorder;
use crate::fonts::TextFont as _;
use crate::{accent_gradient, hsla, icon, Theme};
use gpui::base::A11yDisabledExt as _;
use gpui::{
    div, prelude::FluentBuilder, px, AnyElement, App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window,
};
use sharex_theme::Rgba8;
use std::rc::Rc;

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// An entry of a menu.
#[derive(Clone)]
pub enum MenuEntry {
    /// `trim`: the widest the label is drawn, cut from its start, as a `TextBlock` header ([`MenuEntry::text_block_header`]).
    Item { icon: Option<&'static str>, label: SharedString, gesture: Option<SharedString>, enabled: bool, trim: Option<f32>, action: Handler },
    /// An item that opens a nested menu on the right while it is hovered (`MenuItem` with items).
    Submenu { icon: Option<&'static str>, label: SharedString, entries: Vec<MenuEntry> },
    Separator,
}

impl MenuEntry {
    pub fn item(icon: Option<&'static str>, label: impl Into<SharedString>, gesture: Option<&str>, action: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        MenuEntry::Item { icon, label: label.into(), gesture: gesture.map(|g| SharedString::from(g.to_string())), enabled: true, trim: None, action: Rc::new(action) }
    }

    pub fn enabled(self, enabled: bool) -> Self {
        match self {
            MenuEntry::Item { icon, label, gesture, trim, action, .. } => MenuEntry::Item { icon, label, gesture, enabled, trim, action },
            s => s,
        }
    }

    /// Draws the item's label as a header `TextBlock` with `MaxWidth` `max_width` and
    /// `TextTrimming.LeadingCharacterEllipsis`, as Open recent builds its paths: at 13px (ShareX's `TextBlock` style,
    /// which doesn't reach the 14px `AccessText` of a string header), and cut from its start where it is wider, to "…"
    /// and as much of its end as fits ([`crate::fonts::leading_ellipsis`]). Screen readers still get the whole label.
    pub fn text_block_header(self, max_width: f32) -> Self {
        match self {
            MenuEntry::Item { icon, label, gesture, enabled, action, .. } => MenuEntry::Item { icon, label, gesture, enabled, trim: Some(max_width), action },
            s => s,
        }
    }
}

/// Which presenter style: flyout menus (`MenuFlyout`, items with 6,2 margins, Fluent's presenter frame) or context
/// menus (`ContextMenu`, radius 6).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MenuStyle {
    Flyout,
    Context,
}

/// Paint order of the menu layers: the outside-press layer, then the menu, then each level of submenus above it.
const DISMISS_PRIORITY: usize = 10;
const PANEL_PRIORITY: usize = 11;

/// How far a submenu reaches back over its row (as in the main window's menus), so the pointer never crosses a gap.
const SUBMENU_OVERLAP: f32 = 4.0;

/// Fluent's `MenuFlyoutScrollerMargin` (0,4,0,4): a `ContextMenu`, a `MenuFlyoutPresenter` and a submenu's popup keep
/// their rows 4px further in than their padding above and below.
const SCROLLER_MARGIN: f32 = 4.0;

/// `MenuInputGestureTextMargin` (24,0,0,0): the space before the input gesture column, which Fluent's `MenuItem` keeps
/// even when the item has no gesture (#1637).
const GESTURE_MARGIN: f32 = 24.0;

/// The submenu chevron column: `MenuFlyoutItemChevronMargin` (12,0,0,0) and the 8px wide `PART_ChevronPath`.
const CHEVRON_MARGIN: f32 = 12.0;
const CHEVRON_WIDTH: f32 = 8.0;

/// `ShareX.FontSize.Default`, which ShareX's `TextBlock` style gives a header built as a `TextBlock`
/// ([`MenuEntry::text_block_header`]).
const TEXT_BLOCK_SIZE: f32 = 13.0;

/// A menu panel. The caller places it (where the element is laid out, the panel's top-left goes: an absolute or
/// `anchored` position, not snapped, as the panel snaps itself to the screen); the menu closes itself through
/// `on_dismiss`, which runs after an item was chosen and on a press outside the menu.
#[derive(IntoElement)]
pub struct Menu {
    id: ElementId,
    entries: Vec<MenuEntry>,
    style: MenuStyle,
    on_dismiss: Option<Handler>,
    /// How deep a submenu this is (0 for the menu itself).
    depth: usize,
    /// Pad the ends as much as the sides ([`Menu::uniform_padding`]).
    uniform_padding: bool,
}

/// Which submenu is open.
#[derive(Default)]
struct MenuState {
    open: Option<usize>,
}

impl Menu {
    pub fn new(id: impl Into<ElementId>, entries: Vec<MenuEntry>, style: MenuStyle) -> Self {
        Self { id: id.into(), entries, style, on_dismiss: None, depth: 0, uniform_padding: false }
    }

    /// Leaves the same gap between the frame and the rows' highlights on every side, in its submenus too: 6px at the
    /// default spacing, where a context menu has 2 at the ends and a flyout's submenu 12 at the sides.
    pub fn uniform_padding(mut self) -> Self {
        self.uniform_padding = true;
        self
    }

    pub fn on_dismiss(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(f));
        self
    }
}

/// The space between the panel's border and its rows: the presenter's padding (a top-level flyout none, as ShareX's
/// `MenuFlyout` sets, a flyout's submenu `MenuFlyoutPresenterThemePadding`, a context menu
/// `ShareX.Density.Menu.Padding`) with the 4px scroller margin above and below. A uniform menu leaves the same gap
/// between its frame and its rows' highlights on every side, at every level, in place of both: a context menu's side
/// padding, or a flyout's 6px item margin (its top-level side gap).
fn panel_inset(style: MenuStyle, depth: usize, uniform: bool, d: &sharex_theme::Density) -> sharex_theme::Thickness {
    let (item_mx, item_my) = item_margins(style);
    let scroller = |t: sharex_theme::Thickness| sharex_theme::Thickness { top: t.top + SCROLLER_MARGIN, bottom: t.bottom + SCROLLER_MARGIN, ..t };
    match (style, uniform) {
        (MenuStyle::Flyout, true) => sharex_theme::Thickness::hv(0.0, item_mx - item_my),
        (MenuStyle::Flyout, false) if depth == 0 => scroller(sharex_theme::Thickness::all(0.0)),
        (MenuStyle::Flyout, false) => scroller(d.menu_flyout_padding),
        (MenuStyle::Context, true) => sharex_theme::Thickness::all(d.menu_padding.left),
        (MenuStyle::Context, false) => scroller(d.menu_padding),
    }
}

/// The columns a panel's rows share, as Fluent's `MenuItem` grid shares them (`SharedSizeGroup`): the icon column when
/// any row has an icon, the input gesture column after its 24px margin, and the chevron column when any row opens a
/// submenu. The gesture column is kept even where no row has a gesture (`PART_InputGestureText` keeps its margin when
/// empty); only a panel with neither icons nor gestures (Open recent's files) drops it, so its labels stay as far from
/// the row's left edge as from its right.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Columns {
    icons: bool,
    /// The gesture column's width after its margin, or `None` when the panel has no gesture column.
    gesture: Option<f32>,
    chevron: bool,
}

impl Columns {
    /// `gesture_width` measures a gesture's text; the column is rounded up to device pixels at `scale` with its margin,
    /// as Avalonia's grid rounds an `Auto` column's desired size.
    fn of(entries: &[MenuEntry], scale: f32, gesture_width: impl Fn(&str) -> f32) -> Self {
        let icons = has_icons(entries);
        let gestures: Vec<&SharedString> = entries
            .iter()
            .filter_map(|e| match e {
                MenuEntry::Item { gesture, .. } => gesture.as_ref(),
                _ => None,
            })
            .collect();
        let gesture = (icons || !gestures.is_empty()).then(|| {
            let widest = gestures.iter().map(|g| gesture_width(g)).fold(0.0f32, f32::max);
            crate::layout_round::round_up(GESTURE_MARGIN + widest, scale) - GESTURE_MARGIN
        });
        let chevron = entries.iter().any(|e| matches!(e, MenuEntry::Submenu { .. }));
        Columns { icons, gesture, chevron }
    }
}

/// A row's margins inside the panel: 6,2 in a flyout (`MenuFlyoutPresenter MenuItem`), none in a context menu.
fn item_margins(style: MenuStyle) -> (f32, f32) {
    match style {
        MenuStyle::Flyout => (6.0, 2.0),
        MenuStyle::Context => (0.0, 0.0),
    }
}

/// Whether any row of a panel has an icon, so the panel keeps its icon column.
fn has_icons(entries: &[MenuEntry]) -> bool {
    entries.iter().any(|e| match e {
        MenuEntry::Item { icon, .. } | MenuEntry::Submenu { icon, .. } => icon.is_some(),
        MenuEntry::Separator => false,
    })
}

impl RenderOnce for Menu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(SharedString::from(format!("{:?}-state", self.id)), cx, |_, _| MenuState::default());
        let open_sub = state.read(cx).open;
        let theme = Theme::get(cx);
        let p = theme.palette.clone();
        // Flyout menus (`MenuFlyoutPresenter`): no padding (ShareX's `MenuFlyout`, which the Menus spacing does not
        // move) inside the 4px scroller margin ([`panel_inset`]), items with 6,2 margins
        // (`MenuFlyoutPresenter MenuItem`) and separators 6,4. Their submenus (`MenuItem`'s popup) are padded with
        // `MenuFlyoutPresenterThemePadding` (6,2) instead; their items are still the flyout's logical descendants, so
        // they keep the 6,2 margins. Context menus (`ContextMenu`): padding `ShareX.Density.Menu.Padding` (6,2), items
        // and separators without margins. The two density paddings follow the Menus spacing slider. The frame (radius,
        // border, no shadow) is the main window menus' ([`crate::flyout::chrome`]): Fluent's presenter frame for a
        // flyout and every submenu, ShareX's `ContextMenu` style for a context menu.
        let d = theme.density.clone();
        let chrome = crate::flyout::chrome(self.style == MenuStyle::Flyout, self.depth, &p);
        let (item_mx, item_my) = item_margins(self.style);
        let (sep_mx, sep_my) = match self.style {
            MenuStyle::Flyout => (6.0, 4.0),
            MenuStyle::Context => (0.0, 0.0),
        };
        let padding = panel_inset(self.style, self.depth, self.uniform_padding, &d);
        // Where a submenu starts, from its row's right edge: 4px back over a context menu's row; a flyout's
        // submenu starts 2px past the panel's edge (measured), which is the padding past the row.
        let submenu_right = match self.style {
            MenuStyle::Flyout => -(padding.right + 2.0),
            MenuStyle::Context => SUBMENU_OVERLAP,
        };
        let icon_gap = d.menu_icon_margin.right;
        // Headers are 14px (`AccessText`, which the TextBlock styles do not reach). The input gesture is a TextBlock: 13px,
        // semibold in context menus and normal in flyouts that open from a button (`Button TextBlock`). A disabled item
        // dims its header and gesture but not its icon.
        let gesture_weight = if self.style == MenuStyle::Context { gpui::FontWeight::SEMIBOLD } else { gpui::FontWeight::NORMAL };
        let disabled_fg = crate::controls::disabled_foreground(&p);
        // Fluent's input gesture foreground (`SystemControlForegroundBaseMediumBrush`, base at 60%).
        let gesture_fg = if p.is_dark() { Rgba8::argb(0x99FFFFFF) } else { Rgba8::argb(0x99000000) };
        // Hovering a row opens its submenu, or closes the open one.
        let hover_row = |i: Option<usize>| {
            let state = state.clone();
            move |hovered: &bool, _: &mut Window, cx: &mut App| {
                if *hovered {
                    state.update(cx, |s, cx| {
                        if s.open != i {
                            s.open = i;
                            cx.notify();
                        }
                    });
                }
            }
        };

        let mut panel = crate::a11y::menu(div().id(self.id.clone()))
            .debug_selector(|| format!("menu-panel-{}", self.depth))
            .occlude()
            // Presses on the menu stay on the menu.
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(gpui::MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .text_font(theme.font_family)
            .text_size(px(14.0))
            .line_height(px(18.0))
            .bg(hsla(p.background_menu))
            .scaled_border(1.0)
            .border_color(hsla(chrome.border))
            .rounded(px(chrome.radius))
            .map(|m| crate::flyout::thickness_padding(m, padding))
            .flex()
            .flex_col()
            .min_w(px(160.0));

        // The icon column: a 13px icon (the `IconPresenter` takes the item's font size) in a 16px column, then
        // `MenuIconPresenterMargin` (12px). A panel without any icon (Open recent's files) has no column, so its
        // labels are as far from the row's left edge as they are from its right. The gesture and chevron columns are
        // as wide in every row ([`Columns`]).
        let header_font = crate::fonts::font(theme.font_family);
        let gesture_font = gpui::Font { weight: gesture_weight, ..crate::fonts::font(theme.font_family) };
        let columns = Columns::of(&self.entries, window.scale_factor(), |g| crate::fonts::line_width(window.text_system(), g, &gesture_font, 13.0));
        let with_icons = columns.icons;
        let chevron_column = |chevron: Option<(crate::flyout::ChevronState, SharedString)>| {
            div()
                .ml(px(CHEVRON_MARGIN))
                .w(px(CHEVRON_WIDTH))
                .flex()
                .items_center()
                .justify_center()
                .children(chevron.map(|(state, group)| crate::flyout::submenu_chevron(&p, state, Some(group))))
        };
        let icon_column = |key: Option<&'static str>, color: Rgba8, hover: Option<(SharedString, Rgba8)>, open: bool| {
            div().w(px(16.0)).mr(px(icon_gap)).flex().items_center().justify_center().when(!with_icons, |d| d.hidden()).children(key.map(|k| {
                div().relative().child(icon(k, 13.0, color)).children(hover.map(|(group, c)| {
                    div().absolute().inset_0().invisible().group_hover(group, |s| s.visible()).when(open, |d| d.visible()).child(icon(k, 13.0, c))
                }))
            }))
        };
        for (i, entry) in self.entries.into_iter().enumerate() {
            let child: AnyElement = match entry {
                // The 1px line and side margins rounded as Avalonia rounds a `Separator` (#1080): 2 device pixels at 125%.
                MenuEntry::Separator => div()
                    .mx(px(crate::layout_round::round(sep_mx, window.scale_factor())))
                    .my(px(sep_my))
                    .h(px(crate::layout_round::round_up(1.0, window.scale_factor())))
                    .bg(hsla(p.separator))
                    .into_any_element(),
                MenuEntry::Item { icon: icon_key, label, gesture, enabled, trim, action } => {
                    let shown = match trim {
                        Some(max) => SharedString::from(crate::fonts::leading_ellipsis(&label, max, |t| {
                            crate::fonts::line_width(window.text_system(), t, &header_font, TEXT_BLOCK_SIZE)
                        })),
                        None => label.clone(),
                    };
                    let hover_bg = accent_gradient(&p);
                    let fg_hover = hsla(p.accent_foreground);
                    let dismiss = self.on_dismiss.clone();
                    let group = SharedString::from(format!("menu-item-{i}"));
                    let hover_icon = enabled.then(|| (group.clone(), p.accent_foreground));
                    crate::a11y::MenuItemA11y::new(label, None, None, gesture.clone(), false)
                        .apply(div().id(i))
                        .group(group.clone())
                        .mx(px(item_mx))
                        .my(px(item_my))
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .text_color(hsla(p.text))
                        .on_hover(hover_row(None))
                        .when(enabled, |d| {
                            d.hover(move |s| s.bg(hover_bg).text_color(fg_hover)).on_click(move |_, w, cx| {
                                if let Some(dm) = &dismiss {
                                    dm(w, cx);
                                }
                                action(w, cx);
                            })
                        })
                        .child(icon_column(icon_key, p.text, hover_icon, false))
                        .child(div().flex_1().when(!enabled, |d| d.text_color(hsla(disabled_fg))).when(trim.is_some(), |d| d.text_size(px(TEXT_BLOCK_SIZE))).child(shown))
                        // The gesture on the right of its column (`HorizontalAlignment="Right"`).
                        .when_some(columns.gesture, |d, width| {
                            d.child(
                                div()
                                    .ml(px(GESTURE_MARGIN))
                                    .min_w(px(width))
                                    .flex()
                                    .justify_end()
                                    .text_size(px(13.0))
                                    .font_weight(gesture_weight)
                                    .text_color(hsla(if enabled { gesture_fg } else { disabled_fg }))
                                    .when(enabled, |d| d.group_hover(group.clone(), move |s| s.text_color(fg_hover)))
                                    .children(gesture),
                            )
                        })
                        .when(columns.chevron, |d| d.child(chevron_column(None)))
                        .a11y_disabled(!enabled)
                        .into_any_element()
                }
                MenuEntry::Submenu { icon: icon_key, label, entries } => {
                    let hover_bg = accent_gradient(&p);
                    let text = p.text;
                    let fg_hover = hsla(p.accent_foreground);
                    let group = SharedString::from(format!("menu-sub-{i}"));
                    let is_open = open_sub == Some(i);
                    let row = crate::a11y::MenuItemA11y::new(label.clone(), None, Some(is_open), None, false)
                        .apply(div().id(i))
                        .group(group.clone())
                        .mx(px(item_mx))
                        .my(px(item_my))
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .text_color(hsla(text))
                        .when(is_open, |d| d.bg(accent_gradient(&p)).text_color(fg_hover))
                        .hover(move |s| s.bg(hover_bg).text_color(fg_hover))
                        .on_hover(hover_row(Some(i)))
                        .child(icon_column(icon_key, text, Some((group.clone(), p.accent_foreground)), is_open))
                        .child(div().flex_1().child(label))
                        .when_some(columns.gesture, |d, width| d.child(div().ml(px(GESTURE_MARGIN)).min_w(px(width))))
                        .child(chevron_column(Some((crate::flyout::ChevronState::of(true, is_open), group))));
                    let mut wrapper = div().relative().child(row);
                    if is_open {
                        // The submenu is a layer of its own (it places itself, [`Menu`]'s render): its top-left at the
                        // row's top-right, reaching back over the row, and up by its own inset so its first row lines
                        // up with this one.
                        let nested_top = panel_inset(self.style, self.depth + 1, self.uniform_padding, &d).top;
                        let nested = Menu {
                            id: ElementId::Name(SharedString::from(format!("{:?}-sub-{i}", self.id))),
                            entries,
                            style: self.style,
                            on_dismiss: self.on_dismiss.clone(),
                            depth: self.depth + 1,
                            uniform_padding: self.uniform_padding,
                        };
                        wrapper = wrapper.child(div().absolute().top(px(-(item_my + nested_top + 1.0))).right(px(submenu_right)).child(nested));
                    }
                    wrapper.into_any_element()
                }
            };
            panel = panel.child(child);
        }

        // A press the window can't see (another app, the desktop, the title bar) reaches only the listeners of layers
        // drawn past the window, so the menu closes itself on it ([`crate::dismiss::close_on_press_outside_window`]).
        if self.depth == 0
            && let Some(dismiss) = self.on_dismiss.clone()
        {
            panel = panel.child(crate::dismiss::closes_outside_window(move |w, cx| dismiss(w, cx)));
        }

        // The menu itself, at this element's place: a popup of its own in Avalonia, so it opens past the window's edge
        // where GPUI Fast can draw it there ([`crate::dismiss::beyond`]: on Windows and X11 it goes by the screen; on
        // Wayland the compositor places it; macOS keeps it in the window), and is pushed in only at the edge of that
        // room. The top level also brings the outside-press layer under it: a `ContextMenu` lets the press that closes
        // it through, a `MenuFlyout` doesn't.
        let placed = gpui::anchored().snap_to_window_with_margin(px(4.0)).child(panel);
        let mut root = div().child(crate::dismiss::beyond(gpui::deferred(placed)).with_priority(PANEL_PRIORITY + self.depth));
        if self.depth == 0 {
            if let Some(dismiss) = self.on_dismiss.clone() {
                let kind = match self.style {
                    MenuStyle::Context => crate::dismiss::Kind::ContextMenu,
                    MenuStyle::Flyout => crate::dismiss::Kind::Popup,
                };
                let layer = crate::dismiss::window_layer(
                    SharedString::from(format!("{:?}-dismiss", self.id)),
                    kind,
                    DISMISS_PRIORITY,
                    window.viewport_size(),
                    move |w, cx| dismiss(w, cx),
                );
                root = root.child(layer);
            }
        }
        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Pixels, Render};
    use sharex_theme::{Density, Thickness};
    use std::cell::Cell;

    /// A window showing a menu with its top-left at `at` until it closes, as the Image Editor's toolbar places its
    /// File menu.
    struct Host {
        entries: Vec<MenuEntry>,
        at: gpui::Point<Pixels>,
        closed: Rc<Cell<bool>>,
    }

    impl Render for Host {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            crate::border::set_scale(window);
            let closed = self.closed.clone();
            div().size_full().when(!self.closed.get(), |d| {
                d.child(div().absolute().left(self.at.x).top(self.at.y).child(Menu::new("edge-menu", self.entries.clone(), MenuStyle::Flyout).on_dismiss(
                    move |window, _| {
                        closed.set(true);
                        window.refresh();
                    },
                )))
            })
        }
    }

    /// A menu opened near the bottom right of a small window opens past it onto the screen, where GPUI Fast can, at its
    /// place instead of pushed back into the window, as C#'s popup does (#1656); an item past the window's edge takes a
    /// click, and a press the window doesn't see closes the menu.
    #[gpui::test]
    fn a_menu_near_the_edge_of_a_small_window_opens_past_it(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::new(sharex_theme::ThemeKind::Dark)));
        let closed = Rc::new(Cell::new(false));
        let ran: Rc<Cell<Option<usize>>> = Rc::default();
        let entries: Vec<MenuEntry> = (0..6)
            .map(|i| {
                let ran = ran.clone();
                MenuEntry::item(None, format!("Item {i}"), None::<&str>, move |_, _| ran.set(Some(i)))
            })
            .collect();
        let host_closed = closed.clone();
        let window = cx.open_window(gpui::size(px(200.0), px(120.0)), move |_, _| Host { entries, at: gpui::point(px(150.0), px(90.0)), closed: host_closed });
        let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
        // The screen around the window, which starts 500px in from its left and top.
        cx.update(|window, _| window.simulate_popup_room(Some(gpui::Bounds::new(gpui::point(px(-500.0), px(-500.0)), gpui::size(px(1920.0), px(1080.0))))));
        let redraw = |cx: &mut gpui::VisualTestContext| {
            window.update(cx, |_, _, cx| cx.notify()).unwrap();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
        };
        redraw(&mut cx);
        let bounds = cx.debug_bounds("menu-panel-0").expect("the menu is drawn");
        assert_eq!(bounds.origin, gpui::point(px(150.0), px(90.0)), "at its place, not pushed into the window");
        assert!(bounds.bottom() > px(120.0) && bounds.right() > px(200.0), "past the window: {bounds:?}");
        // A click on an item below the window's bottom edge runs it, and closes the menu as any chosen item does.
        cx.simulate_click(gpui::point(px(170.0), bounds.bottom() - px(20.0)), gpui::Modifiers::none());
        assert!(ran.get().is_some_and(|i| i >= 3), "an item past the window ran: {:?}", ran.get());
        assert!(closed.get());
        // Open again: GPUI Fast's press nowhere in the window (another app, the desktop) reaches the menu's listener.
        closed.set(false);
        ran.set(None);
        redraw(&mut cx);
        cx.simulate_mouse_down(gpui::point(px(-1_000_000.0), px(-1_000_000.0)), gpui::MouseButton::Left, gpui::Modifiers::none());
        assert!(closed.get(), "a press outside the window closes the menu");
        assert_eq!(ran.get(), None);
    }

    /// A trimmed item is drawn at most its width wide (a 300px label, not the whole path).
    #[gpui::test]
    fn a_trimmed_item_keeps_the_end_of_its_label(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::new(sharex_theme::ThemeKind::Dark)));
        let path = format!("C:\\{}\\image.png", "folder\\".repeat(20));
        let entries = vec![MenuEntry::item(None, path, None::<&str>, |_, _| {}).text_block_header(300.0)];
        let window = cx.open_window(gpui::size(px(800.0), px(300.0)), move |_, _| Host { entries, at: gpui::point(px(10.0), px(10.0)), closed: Rc::default() });
        let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let bounds = cx.debug_bounds("menu-panel-0").expect("the menu is drawn");
        // At most the 300px label with its row's 12px padding and 6px margins on each side, and the 1px border (a
        // flyout's top level has no padding of its own, and a panel without icons or gestures no other column); the
        // whole path would be well over 1000px.
        let most = 300.0 + 2.0 * (12.0 + 6.0) + 2.0;
        assert!(bounds.size.width <= px(most) && bounds.size.width >= px(most - 20.0), "{bounds:?}");
    }

    #[test]
    fn a_panel_without_icons_has_no_icon_column() {
        let item = |icon| MenuEntry::item(icon, "x", None::<&str>, |_, _| {});
        assert!(!has_icons(&[item(None), MenuEntry::Separator, item(None)]));
        assert!(has_icons(&[item(None), item(Some("icon"))]));
    }

    #[test]
    fn a_uniform_menu_pads_its_ends_as_its_sides() {
        let d = Density::default();
        // The Image Editor's canvas menu: padding 6,2 and the 4px scroller margin at each end, 494px tall as C#'s.
        assert_eq!(panel_inset(MenuStyle::Context, 0, false, &d), Thickness::hv(6.0, 6.0));
        assert_eq!(panel_inset(MenuStyle::Context, 0, true, &d), Thickness::all(6.0));
        assert_eq!(panel_inset(MenuStyle::Flyout, 0, false, &d), Thickness::hv(0.0, 4.0));
        assert_eq!(panel_inset(MenuStyle::Flyout, 1, false, &d), Thickness::hv(6.0, 6.0));
        // At other Menus spacings C#'s ends keep the 4px scroller margin on top of the padding; a uniform menu doesn't.
        let tight = Density::for_spacing(sharex_theme::Spacing::uniform(0));
        let side = tight.menu_padding.left;
        assert_eq!(panel_inset(MenuStyle::Context, 0, false, &tight), Thickness { left: side, right: side, top: tight.menu_padding.top + 4.0, bottom: tight.menu_padding.bottom + 4.0 });
        assert_eq!(panel_inset(MenuStyle::Context, 0, true, &tight), Thickness::all(side));
    }

    #[test]
    fn a_uniform_flyout_leaves_the_same_gap_around_its_rows_at_every_level() {
        let d = Density::default();
        let (mx, my) = item_margins(MenuStyle::Flyout);
        for depth in [0, 1, 2] {
            let p = panel_inset(MenuStyle::Flyout, depth, true, &d);
            assert_eq!((p.left + mx, p.right + mx, p.top + my, p.bottom + my), (6.0, 6.0, 6.0, 6.0));
        }
    }

    fn entry(icon: Option<&'static str>, gesture: Option<&str>) -> MenuEntry {
        MenuEntry::item(icon, "x", gesture, |_, _| {})
    }

    /// Each gesture's width is its length in characters, times 7.
    fn columns(entries: &[MenuEntry], scale: f32) -> Columns {
        Columns::of(entries, scale, |g| 7.0 * g.chars().count() as f32)
    }

    #[test]
    fn a_menu_keeps_the_empty_input_gesture_column() {
        // The favorite image effects menu: icons and no gestures still keep the 24px margin, as Fluent's MenuItem does.
        let favorites = [entry(Some("i"), None), entry(Some("i"), None)];
        assert_eq!(columns(&favorites, 1.0), Columns { icons: true, gesture: Some(0.0), chevron: false });
        // The column is as wide as the widest gesture in every row (`SharedSizeGroup="MenuItemIGT"`).
        let mixed = [entry(Some("i"), Some("Ctrl+Z")), entry(Some("i"), None), entry(None, Some("Ctrl+Shift+S"))];
        assert_eq!(columns(&mixed, 1.0).gesture, Some(84.0));
        // A panel with neither icons nor gestures (Open recent's files) keeps neither column.
        assert_eq!(columns(&[entry(None, None), MenuEntry::Separator, entry(None, None)], 1.0), Columns { icons: false, gesture: None, chevron: false });
        // Gestures without icons keep the column.
        assert_eq!(columns(&[entry(None, Some("Del"))], 1.0).gesture, Some(21.0));
    }

    #[test]
    fn the_gesture_column_rounds_up_to_device_pixels_with_its_margin() {
        // 24 + 21 = 45 logical is 56.25 device px at 125%: Avalonia's grid takes 57, so the column is 21.6.
        let c = columns(&[entry(Some("i"), Some("Del"))], 1.25);
        assert!((c.gesture.unwrap() - (57.0 / 1.25 - 24.0)).abs() < 1e-4, "{c:?}");
    }

    #[test]
    fn a_submenu_gives_every_row_the_chevron_column() {
        let file = [entry(Some("i"), Some("Ctrl+N")), MenuEntry::Submenu { icon: Some("i"), label: "Open recent".into(), entries: vec![entry(None, None)] }];
        assert!(columns(&file, 1.0).chevron);
        assert!(!columns(&[entry(Some("i"), Some("Ctrl+N"))], 1.0).chevron);
    }
}
