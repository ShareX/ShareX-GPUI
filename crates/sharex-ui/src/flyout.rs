//! Cascading menus in ShareX's compact style (`MenuItem.compact-menu-item` in a `ContextMenu`), used by the
//! main window navigation, the tray menu and the task menus.
//!
//! Layout of an item (Fluent `MenuItem` template, measured against the reference): a 16px toggle column (only
//! when an item of the menu has a check mark or radio dot) and a 16px icon column (only when an item has an icon), each followed by
//! `MenuIconPresenterMargin` (12px); the header; the input gesture 24px after it; the 8px submenu chevron 12px after
//! that. Items are 28px tall with padding 7,2 and separators have margins 6,2 (`ShareX.Density.Menu.*`); the menu has
//! a 1px border, radius 6, padding 6,2 (`ShareX.Density.Menu.Padding`) and a 4px scroller margin above and below.
//! The sizes in parentheses are the default spacing; they follow the Menus spacing slider. Submenus have Fluent's
//! presenter frame instead ([`chrome`]).
//!
//! An open menu takes the keyboard focus and answers the keys as ShareX's menus do ([`nav`]); it keeps the other keys
//! from the window under it, and gives the focus back when it closes. The item the keyboard highlights has Fluent's
//! `MenuItem:selected` look, the item under the pointer ShareX's hover look over it.
//!
//! Screen readers see a `Menu` of `MenuItem`s named after their headers ([`item_a11y`]), as the C# menus are: a check
//! mark or a radio dot is a checked state (Toggle), a submenu an expanded state (ExpandCollapse), the input gesture
//! the keyboard shortcut. The menu holds the keyboard focus and the highlighted item claims it, so moving the
//! highlight is announced. GPUI puts a submenu, which is drawn deferred, beside the menu in the tree rather than in
//! it, so a submenu's items are there to read and click but its highlight is not announced as the focus.

mod nav;
mod scroll;

use crate::border::ScaledBorder;
use crate::fonts::TextFont as _;
use crate::tooltip::TooltipExt as _;
use crate::scroll_bar::ScrollBarExt as _;
use crate::tool_grid::{ToolGrid, ToolGridSource};
use crate::{controls::disabled_foreground, hsla, icon, Theme};
use gpui::base::A11yDisabledExt as _;
use gpui::{
    div, prelude::FluentBuilder, px, AnyElement, App, Bounds, Context, Entity, FocusHandle, Pixels, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, WeakEntity, WeakFocusHandle,
    Window,
};
use nav::{Key, Nav, Outcome, Press, Row};
use sharex_theme::{Palette, Rgba8};
use std::cell::RefCell;
use std::rc::Rc;

pub type Action = Rc<dyn Fn(&mut App)>;

/// How far a submenu starts inside its item (measured on the reference: 11px into the menu, past its 1px border
/// and 6px padding).
const SUBMENU_OVERLAP: f32 = 4.0;
type CloseAction = Rc<dyn Fn(&mut Window, &mut App)>;
pub type Builder = Rc<dyn Fn(&App) -> Vec<FlyoutEntry>>;

/// How an item shows a checked state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    None,
    CheckBox(bool),
    Radio(bool),
}

impl Toggle {
    fn checked(self) -> bool {
        matches!(self, Toggle::CheckBox(true) | Toggle::Radio(true))
    }

    /// The checked state screen readers get: none for an item without a check mark or radio dot.
    fn state(self) -> Option<bool> {
        match self {
            Toggle::None => None,
            Toggle::CheckBox(on) | Toggle::Radio(on) => Some(on),
        }
    }

    /// What the toggle column shows: ShareX's accent check icon for a checked check box (`MenuItem:checked:toggle`),
    /// Fluent's dot for a checked radio item (`MenuItem:checked:radio`, which ShareX doesn't restyle), nothing when
    /// unchecked.
    fn mark(self) -> Mark {
        match self {
            Toggle::CheckBox(true) => Mark::Check,
            Toggle::Radio(true) => Mark::Dot,
            _ => Mark::None,
        }
    }
}

/// What a menu item reports to screen readers: its header, its checked state, whether its submenu is open (`open`)
/// when it has one, its input gesture, and whether it is the keyboard's highlight (`focused`).
pub fn item_a11y(item: &FlyoutItem, open: bool, focused: bool) -> crate::a11y::MenuItemA11y {
    crate::a11y::MenuItemA11y::new(item.label.clone(), item.toggle.state(), item.children.is_some().then_some(open), item.gesture.clone(), focused)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    None,
    Check,
    Dot,
}

/// The radio dot's size: an 8px `Ellipse` with margin 4 in the 16px toggle column, so it sits in the column's middle.
const RADIO_DOT: f32 = 8.0;

/// The radio dot's fill and its fill under the pointer. The C# dot is `$parent[MenuItem].Foreground`, the item's
/// text color; ours takes the accent icon color, as the menus' icons and submenu arrows do (D254), and a disabled
/// item's the disabled foreground. The compact item keeps its fill under the pointer; the full (`ContextMenu
/// MenuItem`) item takes the accent foreground there, on the accent fill, and a disabled item gets no pointer state.
fn dot_colors(p: &Palette, full: bool, enabled: bool) -> (Rgba8, Option<Rgba8>) {
    if !enabled {
        return (disabled_foreground(p), None);
    }
    (p.accent_icon, full.then_some(p.accent_foreground))
}

/// An icon: an icon key, or a decoded bitmap (window icons).
#[derive(Clone)]
pub enum EntryIcon {
    None,
    Key(&'static str),
    Image(std::sync::Arc<gpui::RenderImage>),
}

#[derive(Clone)]
pub struct FlyoutItem {
    pub label: SharedString,
    /// Part of the label drawn in the accent text color (the selected destination in "Image uploader: Imgur").
    pub accent_text: Option<SharedString>,
    pub icon: EntryIcon,
    pub toggle: Toggle,
    pub bold_when_checked: bool,
    pub enabled: bool,
    pub gesture: Option<SharedString>,
    pub badge: Option<SharedString>,
    pub stays_open: bool,
    pub action: Option<Action>,
    pub children: Option<SubmenuSource>,
    /// `ToolTip.SetTip` on the `MenuItem` ([`FlyoutEntry::tooltip`]). Boxed: few items have one, and it keeps
    /// [`FlyoutEntry`] under clippy's `large_enum_variant` size.
    pub tooltip: Option<Box<SharedString>>,
}

/// What an item opens: a cascading menu, or the Tools grid.
#[derive(Clone)]
pub enum SubmenuSource {
    Menu(Builder),
    Grid(ToolGridSource),
}

impl FlyoutItem {
    /// Whether the header is a `TextBlock` with an accent run (`MainWindow.CreateMenuHeader`) instead of a string.
    fn has_accent_header(&self) -> bool {
        self.accent_text.as_ref().is_some_and(|a| !a.is_empty() && self.label.contains(a.as_ref()))
    }
}

#[derive(Clone)]
pub enum FlyoutEntry {
    Item(FlyoutItem),
    Separator,
}

impl FlyoutEntry {
    pub fn item(label: impl Into<SharedString>, icon: &'static str, action: impl Fn(&mut App) + 'static) -> Self {
        FlyoutEntry::Item(FlyoutItem {
            label: label.into(),
            accent_text: None,
            icon: if icon.is_empty() { EntryIcon::None } else { EntryIcon::Key(icon) },
            toggle: Toggle::None,
            bold_when_checked: false,
            enabled: true,
            gesture: None,
            badge: None,
            stays_open: false,
            action: Some(Rc::new(action)),
            children: None,
            tooltip: None,
        })
    }

    pub fn parent(label: impl Into<SharedString>, icon: &'static str, children: impl Fn(&App) -> Vec<FlyoutEntry> + 'static) -> Self {
        FlyoutEntry::Item(FlyoutItem {
            label: label.into(),
            accent_text: None,
            icon: if icon.is_empty() { EntryIcon::None } else { EntryIcon::Key(icon) },
            toggle: Toggle::None,
            bold_when_checked: false,
            enabled: true,
            gesture: None,
            badge: None,
            stays_open: false,
            action: None,
            children: Some(SubmenuSource::Menu(Rc::new(children))),
            tooltip: None,
        })
    }

    /// A disabled placeholder item ("No windows found").
    pub fn disabled(label: impl Into<SharedString>, icon: &'static str) -> Self {
        Self::item(label, icon, |_| {}).enabled(false)
    }

    fn map_item(self, f: impl FnOnce(&mut FlyoutItem)) -> Self {
        match self {
            FlyoutEntry::Item(mut i) => {
                f(&mut i);
                FlyoutEntry::Item(i)
            }
            s => s,
        }
    }

    pub fn enabled(self, enabled: bool) -> Self {
        self.map_item(|i| i.enabled = enabled)
    }

    pub fn toggle(self, toggle: Toggle) -> Self {
        self.map_item(|i| i.toggle = toggle)
    }

    /// Checked items are bold and the menu stays open when clicked (destination and task pickers).
    pub fn bold_when_checked(self) -> Self {
        self.map_item(|i| {
            i.bold_when_checked = true;
            i.stays_open = true;
        })
    }

    pub fn stays_open(self) -> Self {
        self.map_item(|i| i.stays_open = true)
    }

    /// The shortcut shown beside the item, named as this system names it ([`crate::keys::shortcut_text`]: `Ctrl+C`
    /// reads `Cmd+C` on macOS, where Cmd does what Ctrl does).
    pub fn gesture(self, gesture: impl Into<SharedString>) -> Self {
        let g = gesture.into();
        let g = match crate::keys::shortcut_text(&g) {
            std::borrow::Cow::Borrowed(_) => g,
            std::borrow::Cow::Owned(text) => text.into(),
        };
        self.map_item(|i| i.gesture = Some(g))
    }

    pub fn accent_text(self, text: impl Into<SharedString>) -> Self {
        let t = text.into();
        self.map_item(|i| i.accent_text = Some(t))
    }

    /// Shows `text` as the item's tooltip while it's enabled. SemiBold: the tooltip's `TextBlock` takes the global
    /// style, which a `MenuItem`'s own header (an `AccessText`) doesn't.
    pub fn tooltip(self, text: impl Into<SharedString>) -> Self {
        let t = text.into();
        self.map_item(|i| i.tooltip = Some(Box::new(t)))
    }

    pub fn badge(self, text: impl Into<SharedString>) -> Self {
        let t = text.into();
        self.map_item(|i| i.badge = Some(t))
    }

    pub fn with_children(self, children: impl Fn(&App) -> Vec<FlyoutEntry> + 'static) -> Self {
        self.map_item(|i| i.children = Some(SubmenuSource::Menu(Rc::new(children))))
    }

    /// An item that opens the Tools grid (`CategoryParent`).
    pub fn grid_parent(label: impl Into<SharedString>, icon: &'static str, source: ToolGridSource) -> Self {
        Self::parent(label, icon, |_| Vec::new()).map_item(|i| i.children = Some(SubmenuSource::Grid(source)))
    }

    pub fn image_icon(self, image: std::sync::Arc<gpui::RenderImage>) -> Self {
        self.map_item(|i| i.icon = EntryIcon::Image(image))
    }
}

/// An open submenu.
#[derive(Clone)]
enum OpenSubmenu {
    Menu(Entity<FlyoutMenu>),
    Grid(Entity<ToolGrid>),
}

impl OpenSubmenu {
    fn size(&self, cx: &App) -> gpui::Size<Pixels> {
        match self {
            OpenSubmenu::Menu(m) => m.read(cx).size(cx),
            OpenSubmenu::Grid(g) => g.read(cx).size(cx),
        }
    }

    fn view(&self) -> gpui::AnyView {
        match self {
            OpenSubmenu::Menu(m) => m.clone().into(),
            OpenSubmenu::Grid(g) => g.clone().into(),
        }
    }
}

/// A menu level's frame as drawn: its bounds in the window, its border included, and its corner radius, logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Panel {
    pub bounds: Bounds<Pixels>,
    pub radius: f32,
}

impl Panel {
    /// The frame around `inner`, the bounds inside its 1px border (where a level records them), at `scale`.
    pub(crate) fn around(inner: Bounds<Pixels>, scale: f32, radius: f32) -> Self {
        let border = px(crate::border::width_at(1.0, scale));
        Self { bounds: inner.dilate(border), radius }
    }
}

/// How far a menu drawn in a window keeps from the window's edges.
const EDGE_MARGIN: f32 = 4.0;

/// One level of a cascading menu. The root level's `on_close` closes the whole menu.
pub struct FlyoutMenu {
    source: Builder,
    open_child: Option<(usize, OpenSubmenu)>,
    on_close: CloseAction,
    id: SharedString,
    /// The standard `ContextMenu` item style (padding 12,8, accent hover) instead of `compact-menu-item`.
    full: bool,
    /// Leaves out the check mark column when no item of this menu has a check mark (always, for now).
    trim_toggle: bool,
    /// Where each row was in the window in the last frame, to place submenus.
    row_bounds: Rc<std::cell::RefCell<Vec<Bounds<Pixels>>>>,
    /// Submenus open to the left of this menu first (it is itself a submenu that opened to the left).
    prefer_left: bool,
    scroll: gpui::ScrollHandle,
    /// The scroll buttons the last frame showed ([`scroll::Buttons::new`]).
    buttons: scroll::Buttons,
    /// The scroll button held down, and the task repeating its line while it is held.
    press: Option<(scroll::Dir, gpui::Task<()>)>,
    /// Drawn only (the spacing preview): it neither blocks the pointer nor scrolls.
    passive: bool,
    /// Separators without the `compact-menu-separator` class: 1px with no margin.
    plain_separators: bool,
    /// A `MenuFlyout` rather than a `ContextMenu` ([`FlyoutMenu::menu_flyout`]).
    menu_flyout: bool,
    /// The menu is the whole of a popup window of its own ([`FlyoutMenu::in_own_window`]).
    own_window: bool,
    /// How far the menu and its submenus keep from the edges of the window they are drawn in
    /// ([`FlyoutMenu::to_window_edges`]).
    edge_margin: f32,
    /// The menu never takes the keyboard focus ([`FlyoutMenu::unfocusable`]).
    unfocusable: bool,
    /// The deferred draw priority its submenus start from ([`FlyoutMenu::priority`]).
    priority: usize,
    /// A window's own look ([`FlyoutMenu::look`]); `None` draws ShareX's styles.
    look: Option<Rc<MenuLook>>,
    /// Where the menu was in the window in the last frame (inside its border).
    bounds: Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    /// Its submenus are drawn past the window where GPUI Fast can, as Avalonia's menus are popups of their own: not in a
    /// window that is only the menu or stands for the work area, nor in a preview ([`FlyoutMenu::beyond_window`]).
    beyond_window: bool,
    /// The area the menu could take when it was last drawn past its window, in window coordinates
    /// (`Window::beyond_window_area`): the screen it is on, which its submenus and its height go by instead of the
    /// window. `None` while it is drawn in the window.
    room: Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    /// Its frame's corner radius in the last frame.
    radius: f32,
    /// The level: 0 for the menu itself, one more for each submenu.
    depth: usize,
    /// The keyboard highlight and the open submenus, shared by all levels of the menu.
    shared: Rc<RefCell<Shared>>,
    /// The menu's keyboard focus (the menu itself only), taken when it is first drawn.
    focus: Option<FocusHandle>,
    _release: Option<gpui::Subscription>,
}

/// What the levels of one menu share.
struct Shared {
    nav: Nav,
    /// The menu opened with an item focused ([`FlyoutMenu::focused`]) keeps that focus while the pointer rests where
    /// it was when the menu opened: GPUI reports the row under a resting pointer as entered on the first frame, where
    /// Avalonia leaves the focused item highlighted until the pointer moves. GPUI does not know where the pointer is
    /// before the window's first mouse move (Windows sends one when a window appears under the pointer), so the place
    /// of that first move, once there was one.
    hold_focus: Option<FocusHold>,
    /// The menu itself, whose entries lead to every submenu.
    root: Builder,
    /// Each open level's view, by level.
    levels: Vec<WeakEntity<FlyoutMenu>>,
    /// The menu is a menu bar's ([`FlyoutMenu::menu_bar`]): the keys its header answers go there.
    menu_bar: Option<MenuBarHook>,
}

/// A key an open menu of a menu bar passes on to its header ([`FlyoutMenu::menu_bar`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarKey {
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Escape,
}

/// What a menu bar does with a key its open menu passed on: the key, and whether an item of the menu had the
/// keyboard (otherwise its header has it).
pub type MenuBarHook = Rc<dyn Fn(BarKey, bool, &mut Window, &mut App)>;

/// A focus held until the pointer moves ([`Shared::hold_focus`]): the place of the window's first mouse move, once
/// there was one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct FocusHold {
    first_move: Option<gpui::Point<Pixels>>,
}

impl FocusHold {
    /// A mouse move to `position`: whether it lets the focus go (the pointer left the place of the first move).
    fn releases(&mut self, position: gpui::Point<Pixels>) -> bool {
        match self.first_move {
            None => {
                self.first_move = Some(position);
                false
            }
            Some(first) => first != position,
        }
    }
}

impl Shared {
    fn new(root: Builder) -> Rc<RefCell<Self>> {
        Rc::new(RefCell::new(Shared { nav: Nav::default(), hold_focus: None, root, levels: Vec::new(), menu_bar: None }))
    }
}

/// The entries of the level reached through `path`, the rows whose submenus are open on the way.
fn entries_at(root: &Builder, path: &[usize], cx: &App) -> Vec<FlyoutEntry> {
    let mut entries = root(cx);
    for &index in path {
        entries = match entries.get(index) {
            Some(FlyoutEntry::Item(FlyoutItem { children: Some(SubmenuSource::Menu(builder)), .. })) => builder(cx),
            // The Tools grid has no rows to highlight.
            _ => return Vec::new(),
        };
    }
    entries
}

/// The rows of a level as the keyboard sees them.
fn rows_at(root: &Builder, path: &[usize], cx: &App) -> Vec<Row> {
    entries_at(root, path, cx)
        .iter()
        .map(|e| match e {
            FlyoutEntry::Separator => Row::Separator,
            FlyoutEntry::Item(i) => Row::Item { enabled: i.enabled, submenu: i.children.is_some() },
        })
        .collect()
}

/// Redraws every open level of a menu.
fn notify_levels(shared: &Rc<RefCell<Shared>>, cx: &mut App) {
    let ids: Vec<_> = shared.borrow().levels.iter().filter_map(|l| l.upgrade()).map(|l| l.entity_id()).collect();
    for id in ids {
        cx.notify(id);
    }
}

thread_local! {
    /// The open menus' focus handles and the focus each gives back when it closes.
    static RESTORE: RefCell<Vec<(WeakFocusHandle, Option<WeakFocusHandle>)>> = const { RefCell::new(Vec::new()) };
}

/// Whether an open menu has the keyboard focus. A menu drawn deferred from inside a view (a scroll bar's menu) is
/// still that view's descendant for keys, so a window that captures Escape at its root checks this to leave the key
/// to the menu, as a key in the C# menu's popup never reaches the window.
pub fn has_focus(window: &Window) -> bool {
    RESTORE.with(|r| r.borrow().iter().any(|(menu, _)| menu.upgrade().is_some_and(|m| m.is_focused(window))))
}

/// The focus the menu that has it now gives back when it goes: what it took the focus from. The window's root takes
/// the focus when the focused element goes from the window ([`crate::focus::initial_focus`]); a menu that has just
/// closed went from the window before it is released (the release gives the focus back too, but only while nothing
/// else took it), so the root gives it to this instead (#648: after Escape closed a text box's flyout, the keys went to
/// the root, not to the box).
pub fn focus_to_give_back(window: &Window, cx: &App) -> Option<FocusHandle> {
    let focused = window.focused(cx)?;
    RESTORE.with(|r| r.borrow().iter().find(|(menu, _)| *menu == focused).and_then(|(_, previous)| previous.as_ref()?.upgrade()))
}

/// The focus a menu taking it from `focused` gives back: what `focused` had, when it is a menu itself (one menu
/// replacing another).
fn focus_to_restore(focused: Option<FocusHandle>) -> Option<WeakFocusHandle> {
    let focused = focused?;
    RESTORE
        .with(|r| r.borrow().iter().find(|(menu, _)| *menu == focused).map(|(_, previous)| previous.clone()))
        .unwrap_or_else(|| Some(focused.downgrade()))
}

/// The keyboard highlight (`MenuItem:selected` in the Fluent theme, which ShareX's styles leave alone):
/// `MenuFlyoutItemBackgroundPointerOver` (`SystemListLowColor`, the base color at 10% over the menu), the header and
/// the chevron in `SystemBaseHighColor` and the input gesture in `SystemBaseMediumColor`. Measured on the C# app in
/// the dark theme: #3F3F3F over the menu's #2B2B2B and a white header.
struct Highlight {
    background: Rgba8,
    foreground: Rgba8,
    gesture: Rgba8,
}

/// A menu level's frame: its corner radius and its border colour. No menu casts a shadow: neither ShareX's
/// `ContextMenu` style nor Fluent's `ContextMenu` and `MenuFlyoutPresenter` templates set a `BoxShadow`, and the C#
/// popups have no system drop shadow either (measured on screen around every kind of menu, #567).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Chrome {
    pub(crate) radius: f32,
    pub(crate) border: Rgba8,
}

/// A window's own menu look, for windows whose C# theme restyles menus (the Photo editor's
/// `PhotoEditorTheme.axaml`): every colour and size a menu level draws with. Without one ([`FlyoutMenu::look`]) a menu
/// is drawn in ShareX's own styles, exactly as before.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuLook {
    /// The palette the highlight, the accent hover and the scroll buttons come from.
    pub palette: Palette,
    pub background: Rgba8,
    pub border: Rgba8,
    pub radius: f32,
    /// The presenter's padding above and below the rows (the 4px scroller margins come on top).
    pub padding_y: f32,
    pub font_family: &'static str,
    /// The font of the item headers where it isn't [`MenuLook::font_family`]: the headers of a text box's flyout are
    /// content in the box's own font (Inter, as the app's default font), while its input gestures are `TextBlock`s in
    /// the editor's.
    pub label_font_family: Option<&'static str>,
    pub text_size: f32,
    /// The text line's height relative to its size.
    pub line_height: f32,
    pub item_height: f32,
    pub item_padding_x: f32,
    pub item_radius: f32,
    pub text: Rgba8,
    pub disabled: Rgba8,
    /// The hovered item: the accent gradient with the accent foreground for all of its text and marks.
    pub hover_accent: bool,
    pub check: Rgba8,
    /// The check mark column (when an item has one) and the space after it.
    pub check_column: f32,
    pub check_gap: f32,
    /// Whether the check column shows only while an item is checked, as a `ContextMenu`'s radio items take no room
    /// until one is, rather than whenever an item can be.
    pub check_column_when_checked: bool,
    /// The icon column (when an item has an icon; 0 draws no icons), the icon centred in it, and the space after it.
    pub icon_column: f32,
    pub icon_size: f32,
    pub icon_gap: f32,
    /// The space round each row, across and along (a `MenuFlyout`'s item margins), which the hover fill keeps inside.
    pub item_margin: (f32, f32),
    /// The radio mark's diameter.
    pub radio_dot: f32,
    /// The menu's least width, border included.
    pub min_width: f32,
    /// Space kept after the input gesture column (Fluent's `MenuItem` keeps a column there in a `MenuFlyout`).
    pub trailing_space: f32,
    pub gesture: Rgba8,
    pub gesture_size: f32,
    pub gesture_margin: f32,
    /// The column after the input gestures, when an item has a submenu; the chevron's centre from the column's right
    /// edge (it may reach past the edge, as a path scaled about its centre does); the chevron's size.
    pub chevron_column: f32,
    pub chevron_center: f32,
    pub chevron_size: f32,
    pub separator: Rgba8,
    pub separator_margin_x: f32,
    pub separator_margin_y: f32,
}

impl MenuLook {
    /// The height of a menu of `items` rows without separators: the border, the presenter's padding, the scroller's 4px
    /// margins above and below, and each row with its margins.
    pub fn height_of(&self, items: usize) -> f32 {
        2.0 + 2.0 * self.padding_y + 8.0 + items as f32 * (self.item_height + 2.0 * self.item_margin.1)
    }
}

/// `OverlayCornerRadius` in Fluent 12.1.6, the corner radius of `MenuFlyoutPresenter` and of a `MenuItem`'s popup.
const PRESENTER_RADIUS: f32 = 5.0;

/// The frame of a menu level. ShareX styles only the `ContextMenu` itself (radius 6, `ShareX.Brush.Border`). A
/// `MenuFlyout` and every submenu, a `ContextMenu`'s too (the `MenuItem` template's `PART_Popup` border), keep
/// Fluent's presenter frame: `OverlayCornerRadius` and the `MenuFlyoutPresenterBorderBrush` border ([`presenter_border`]). Measured on screen on the C# selectable text and scroll bar flyouts and on the Capture menu's Window
/// submenu (#537).
pub(crate) fn chrome(menu_flyout: bool, depth: usize, p: &Palette) -> Chrome {
    if menu_flyout || depth > 0 {
        Chrome { radius: PRESENTER_RADIUS, border: presenter_border(p) }
    } else {
        Chrome { radius: 6.0, border: p.border }
    }
}

/// The presenter's border as it looks on screen. `MenuFlyoutPresenterBorderBrush` is
/// `SystemControlTransientBorderBrush`, black at 36% (dark) or 14% (light), over an edge pixel that is half the menu's
/// background and half the window under the popup. Measured over the C# Metadata window: #1A1A1A between the menu's
/// #2B2B2B and the window's #242424 (dark), #D5D5D5 between #F2F2F2 and #FDFDFD (light). A GPUI menu is drawn over its
/// own background, so it takes those colours.
fn presenter_border(p: &Palette) -> Rgba8 {
    if p.is_dark() { Rgba8::rgb(0x1A1A1A) } else { Rgba8::rgb(0xD5D5D5) }
}

fn highlight(p: &Palette) -> Highlight {
    if p.is_dark() {
        Highlight { background: Rgba8::argb(0x19FFFFFF), foreground: Rgba8::rgb(0xFFFFFF), gesture: Rgba8::argb(0x99FFFFFF) }
    } else {
        Highlight { background: Rgba8::argb(0x19000000), foreground: Rgba8::rgb(0x000000), gesture: Rgba8::argb(0x99000000) }
    }
}

impl FlyoutMenu {
    pub fn new(id: impl Into<SharedString>, source: impl Fn(&App) -> Vec<FlyoutEntry> + 'static, on_close: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        let source: Builder = Rc::new(source);
        Self {
            shared: Shared::new(source.clone()),
            depth: 0,
            focus: None,
            _release: None,
            source,
            open_child: None,
            on_close: Rc::new(on_close),
            id: id.into(),
            full: false,
            trim_toggle: true,
            row_bounds: Default::default(),
            prefer_left: false,
            scroll: gpui::ScrollHandle::new(),
            buttons: Default::default(),
            press: None,
            passive: false,
            plain_separators: false,
            menu_flyout: false,
            own_window: false,
            edge_margin: EDGE_MARGIN,
            unfocusable: false,
            priority: 3,
            bounds: Default::default(),
            beyond_window: true,
            room: Default::default(),
            radius: 0.0,
            look: None,
        }
    }

    /// Draws the menu and its submenus in a window's own look instead of ShareX's styles.
    pub fn look(mut self, look: Rc<MenuLook>) -> Self {
        self.look = Some(look);
        self
    }

    /// The menu only drawn, as the spacing preview shows it: the pointer and the wheel go through it.
    pub fn passive(mut self) -> Self {
        self.passive = true;
        self.beyond_window = false;
        self
    }

    /// Draws the separators as a bare `new Separator()` in a `ContextMenu` (the Quick task menu): 1px with no margin,
    /// rather than with the `compact-menu-separator` margins.
    pub fn plain_separators(mut self) -> Self {
        self.plain_separators = true;
        self
    }

    /// The menu is the whole of a popup window sized to it (the Quick task menu), as a C# `ContextMenu` is its own
    /// popup: it may be as tall as the window, without the 4px it keeps from the edges of a window it is drawn in.
    pub fn in_own_window(mut self) -> Self {
        self.own_window = true;
        self.beyond_window = false;
        self
    }

    /// The window the menu is drawn in stands for the screen's work area, as for the tray menu: C#'s tray menus are
    /// popups the system keeps inside the work area, right up to its edges (#999). The menu and its submenus may then
    /// reach the window's edges instead of keeping 4px from them.
    pub fn to_window_edges(mut self) -> Self {
        self.edge_margin = 0.0;
        self.beyond_window = false;
        self
    }

    /// Whether its host should draw the menu past its window (`Deferred::beyond_window`), as its submenus are: true
    /// but for a menu in a window of its own, one that stands for the work area, and a preview.
    pub fn beyond_window(&self) -> bool {
        self.beyond_window
    }

    /// The area the menu may take, in window coordinates: the screen it was last drawn on when it is drawn past its
    /// window ([`Self::room`]), else the window.
    fn area(&self, window: &Window) -> Bounds<Pixels> {
        self.room.get().unwrap_or_else(|| Bounds::new(gpui::Point::default(), window.viewport_size()))
    }

    /// A menu that never takes the keyboard focus, as a C# `ContextMenu` with `Focusable = false` (the name pattern
    /// boxes' variables menus): the keys go on to the control that has the focus, and only the pointer works the menu.
    pub fn unfocusable(mut self) -> Self {
        self.unfocusable = true;
        self
    }

    /// The deferred draw priority the menu itself is drawn at, so its submenus are drawn over it (they go above
    /// `base` and above one another). A menu drawn at a higher priority than the default needs it, or the menu covers
    /// the side of its submenus that overlaps it.
    pub fn priority(mut self, base: usize) -> Self {
        self.priority = base;
        self
    }

    /// The menu opens under a header of a menu bar (`Menu > MenuItem`), whose `DefaultMenuInteractionHandler` gets the
    /// keys the menu leaves (Avalonia 12.2, measured on the C# editors, #871). With an item having the keyboard,
    /// Escape on the menu itself goes back to the header and Left and Right that the menu doesn't answer move to the
    /// next header's menu. With the header having it (the menu opened by a press, nothing pointed at yet), Down, Up
    /// and Enter highlight the first item, and Left, Right, Home, End, Page Up, Page Down and Escape are the header's.
    pub fn menu_bar(self, hook: impl Fn(BarKey, bool, &mut Window, &mut App) + 'static) -> Self {
        self.shared.borrow_mut().menu_bar = Some(Rc::new(hook));
        self
    }

    /// How tall the menu may be in an area `viewport` tall (the window, or the screen when it is drawn past the window)
    /// before it scrolls: 4px short of its top and bottom ([`EDGE_MARGIN`]), or the whole window when it is the menu's
    /// own or stands for the work area.
    fn max_height(&self, viewport: Pixels) -> Pixels {
        if self.own_window { viewport } else { viewport - px(2.0 * self.edge_margin) }
    }

    /// Opens with item `index` focused and highlighted, as a menu whose item is focused from code (`item.Focus()`)
    /// when it opens: Enter runs it and the arrow keys move on from it.
    pub fn focused(self, index: usize) -> Self {
        let mut shared = self.shared.borrow_mut();
        shared.nav.focus_initial(index);
        shared.hold_focus = Some(FocusHold::default());
        drop(shared);
        self
    }

    /// The pointer moved over the menu: once it has left the place it was at when the menu opened, a held focus
    /// ([`Shared::hold_focus`]) is let go and the row under the pointer is entered as GPUI reported it before.
    fn pointer_moved(&mut self, position: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let released = match self.shared.borrow_mut().hold_focus.as_mut() {
            Some(hold) => hold.releases(position),
            None => return,
        };
        if !released {
            return;
        }
        self.shared.borrow_mut().hold_focus = None;
        let row = self.row_bounds.borrow().iter().position(|b| b.contains(&position));
        if let Some(index) = row {
            let enabled = matches!((self.source)(cx).get(index), Some(FlyoutEntry::Item(i)) if i.enabled);
            if enabled {
                self.pointer(self.depth, index, true, cx);
            }
        }
    }

    /// A menu in the standard `ContextMenu` style: 34px items with padding 12,8 and the accent gradient on hover,
    /// the toggle column only when an item has a toggle.
    pub fn context(id: impl Into<SharedString>, source: impl Fn(&App) -> Vec<FlyoutEntry> + 'static, on_close: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self { full: true, ..Self::new(id, source, on_close) }
    }

    /// A `MenuFlyout` (a control's `ContextFlyout`): the [`FlyoutMenu::context`] items in Fluent's
    /// `MenuFlyoutPresenter`, which ShareX's styles give 6,2 item margins and 6,4 separator margins
    /// (`MenuFlyoutPresenter MenuItem`, `MenuFlyoutPresenter Separator`). The presenter keeps Fluent's frame
    /// ([`chrome`]) and has no padding past the 4px scroller margin (the template pads with
    /// `FlyoutBorderThemePadding`, not the `MenuFlyoutPresenterThemePadding` ShareX sets). Measured on the C# scroll bar
    /// menu: 34px items 7px in from the border, 1px separators 6px in. Used for the flyouts that are a control's
    /// `ContextFlyout` in C# rather than a ShareX `ContextMenu`: the scroll bar's and the selectable text's.
    pub fn menu_flyout(id: impl Into<SharedString>, source: impl Fn(&App) -> Vec<FlyoutEntry> + 'static, on_close: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self { menu_flyout: true, ..Self::context(id, source, on_close) }
    }

    /// Whether this is a `MenuFlyout` ([`FlyoutMenu::menu_flyout`]) rather than a `ContextMenu`.
    #[cfg(test)]
    pub(crate) fn is_menu_flyout(&self) -> bool {
        self.menu_flyout
    }

    /// The view of the submenu of row `index`.
    fn make_child(&self, index: usize, source: SubmenuSource, cx: &mut Context<Self>) -> OpenSubmenu {
        let on_close = self.on_close.clone();
        let id = SharedString::from(format!("{}-{index}", self.id));
        match source {
            SubmenuSource::Menu(builder) => {
                let depth = self.depth + 1;
                let child = cx.new(|_| FlyoutMenu {
                    source: builder,
                    open_child: None,
                    on_close,
                    id,
                    full: self.full,
                    trim_toggle: self.trim_toggle,
                    row_bounds: Default::default(),
                    prefer_left: false,
                    scroll: gpui::ScrollHandle::new(),
                    buttons: Default::default(),
                    press: None,
                    passive: false,
                    plain_separators: self.plain_separators,
                    menu_flyout: self.menu_flyout,
                    own_window: false,
                    edge_margin: self.edge_margin,
                    unfocusable: false,
                    priority: self.priority,
                    bounds: Default::default(),
                    beyond_window: self.beyond_window,
                    // Its parent's screen until it learns its own, so its first frame goes by the screen too.
                    room: Rc::new(std::cell::Cell::new(self.room.get())),
                    radius: 0.0,
                    look: self.look.clone(),
                    depth,
                    shared: self.shared.clone(),
                    focus: None,
                    _release: None,
                });
                let mut shared = self.shared.borrow_mut();
                if shared.levels.len() <= depth {
                    shared.levels.resize(depth + 1, WeakEntity::new_invalid());
                }
                shared.levels[depth] = child.downgrade();
                OpenSubmenu::Menu(child)
            }
            SubmenuSource::Grid(grid) => OpenSubmenu::Grid(cx.new(|_| ToolGrid::new(grid, PRESENTER_RADIUS, on_close).in_submenu())),
        }
    }

    /// Makes the open submenu the one the navigation has open in this level.
    fn sync_submenu(&mut self, entries: &[FlyoutEntry], cx: &mut Context<Self>) {
        let want = self.shared.borrow().nav.open(self.depth);
        if self.open_child.as_ref().map(|(i, _)| *i) == want {
            return;
        }
        self.open_child = want.and_then(|index| match entries.get(index) {
            Some(FlyoutEntry::Item(FlyoutItem { children: Some(source), .. })) => Some((index, self.make_child(index, source.clone(), cx))),
            _ => None,
        });
    }

    /// Takes the keyboard focus when the menu is first drawn, and gives it back when the menu goes away: to what had
    /// it, unless something else took it meanwhile (a press beside the menu on something that takes the focus). A
    /// menu drawn during another element's prepaint takes it where it opens instead
    /// ([`crate::scroll_bar`]): a focus that moves mid-frame, after an element has reported the focus to screen
    /// readers, leaves two focused nodes in that frame.
    pub(crate) fn take_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.depth > 0 || self.passive || self.unfocusable || self.focus.is_some() {
            return;
        }
        let handle = cx.focus_handle();
        let previous = focus_to_restore(window.focused(cx));
        RESTORE.with(|r| r.borrow_mut().push((handle.downgrade(), previous)));
        window.focus(&handle, cx);
        self._release = Some(cx.on_release_in(window, |this: &mut FlyoutMenu, window, cx| {
            let Some(ours) = this.focus.take() else { return };
            let previous = RESTORE.with(|r| {
                let mut r = r.borrow_mut();
                let previous = r.iter().find(|(menu, _)| *menu == ours).and_then(|(_, p)| p.clone());
                r.retain(|(menu, _)| *menu != ours && menu.upgrade().is_some());
                previous
            });
            let focused = window.focused(cx);
            if focused.is_none() || focused.as_ref() == Some(&ours) {
                if let Some(previous) = previous.and_then(|p| p.upgrade()) {
                    window.focus(&previous, cx);
                }
            }
        }));
        self.focus = Some(handle);
    }

    /// The menu won't give the focus back when it goes: it closes on a press beside it, which Avalonia's light dismiss
    /// takes without moving the focus back to what had it (measured on the C# Photo editor: after a click outside the
    /// canvas text box's flyout, the box stays unfocused and typing goes nowhere), where Escape and a chosen item do.
    pub fn forget_focus_to_give_back(&self) {
        let Some(ours) = &self.focus else { return };
        RESTORE.with(|r| {
            for (menu, previous) in r.borrow_mut().iter_mut() {
                if menu == ours {
                    *previous = None;
                }
            }
        });
    }

    /// A key pressed while the menu has the focus ([`nav::press`]): the Alt ones but Alt+Escape go on to the window,
    /// every other key stays with the menu.
    fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let Press::Keep(key) = nav::press(&k.key, k.modifiers.alt, k.modifiers.shift) else { return };
        cx.stop_propagation();
        if let Some(key) = key {
            self.press(key, window, cx);
        }
    }

    fn press(&mut self, mut key: Key, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.shared.borrow().root.clone();
        let (hook, row_focused) = {
            let shared = self.shared.borrow();
            (shared.menu_bar.clone(), shared.nav.focus().is_some())
        };
        if let Some(hook) = hook.as_ref() {
            match bar_key(key, row_focused) {
                BarPress::Header(bar) => return hook(bar, false, window, cx),
                BarPress::First => key = Key::Down,
                BarPress::Menu => {}
            }
        }
        let outcome = {
            let rows = |path: &[usize]| rows_at(&root, path, cx);
            self.shared.borrow_mut().nav.key(key, &rows)
        };
        match outcome {
            Outcome::Ignored => {}
            Outcome::Moved => {
                notify_levels(&self.shared, cx);
                let focus = self.shared.borrow().nav.focus();
                if let Some((depth, index)) = focus {
                    self.with_level(depth, cx, |level| level.reveal(index));
                }
            }
            Outcome::Page { depth, up } => self.with_level(depth, cx, |level| level.page(up)),
            Outcome::Activate { depth, index } => {
                let path = self.shared.borrow().nav.path(depth);
                if let Some(FlyoutEntry::Item(item)) = entries_at(&root, &path, cx).into_iter().nth(index) {
                    self.activate(&item, window, cx);
                }
            }
            Outcome::Close if hook.is_some() && key == Key::Escape => hook.as_ref().map_or((), |hook| hook(BarKey::Escape, true, window, cx)),
            Outcome::Close => (self.on_close)(window, cx),
        }
        // A Left or Right the menu itself leaves goes on to its header.
        if let (Some(hook), Outcome::Ignored, Key::Left | Key::Right) = (hook.as_ref(), outcome, key) {
            hook(if key == Key::Left { BarKey::Left } else { BarKey::Right }, true, window, cx);
        }
    }

    /// Runs `f` on the view of level `depth`, this one or one of its open submenus, and redraws it.
    fn with_level(&self, depth: usize, cx: &mut Context<Self>, f: impl FnOnce(&FlyoutMenu)) {
        if depth == self.depth {
            f(self);
            cx.notify();
            return;
        }
        let level = self.shared.borrow().levels.get(depth).and_then(|l| l.upgrade());
        if let Some(level) = level {
            f(level.read(cx));
            let id = level.entity_id();
            App::notify(cx, id);
        }
    }

    /// The pointer entered or left row `index` of level `depth`.
    fn pointer(&mut self, depth: usize, index: usize, entered: bool, cx: &mut Context<Self>) {
        // A held scroll button keeps the pointer (`RepeatButton` captures it), so the rows don't see it meanwhile.
        if self.shared.borrow().hold_focus.is_some() || self.press.is_some() {
            return;
        }
        let root = self.shared.borrow().root.clone();
        let changed = {
            let rows = |path: &[usize]| rows_at(&root, path, cx);
            let mut shared = self.shared.borrow_mut();
            if entered { shared.nav.pointer_enter(depth, index, &rows) } else { shared.nav.pointer_leave(depth, index, &rows) }
        };
        if changed {
            notify_levels(&self.shared, cx);
        }
    }

    /// `MenuItem.Open()` on item `index` of this level from code (the tray menu's Capture item with
    /// `TrayAutoExpandCaptureMenu`): its submenu opens with the item highlighted and nothing in the submenu, as a click
    /// on it does. Nothing happens for an item without a submenu.
    pub fn open_submenu(&mut self, index: usize, cx: &mut Context<Self>) {
        self.press_submenu(index, cx);
    }

    /// A click on a submenu item of this level opens its submenu.
    fn press_submenu(&mut self, index: usize, cx: &mut Context<Self>) {
        let root = self.shared.borrow().root.clone();
        let changed = {
            let rows = |path: &[usize]| rows_at(&root, path, cx);
            self.shared.borrow_mut().nav.press_submenu(self.depth, index, &rows)
        };
        if changed {
            notify_levels(&self.shared, cx);
        }
    }

    /// A screen reader collapsed submenu item `index` of this level (UIA's ExpandCollapse): its submenu closes.
    fn collapse_submenu(&mut self, index: usize, cx: &mut Context<Self>) {
        let changed = self.shared.borrow_mut().nav.collapse_submenu(self.depth, index);
        if changed {
            notify_levels(&self.shared, cx);
        }
    }

    /// What a click on a plain item does: closes the menu (unless the item stays open) and runs the item.
    fn activate(&mut self, item: &FlyoutItem, window: &mut Window, cx: &mut Context<Self>) {
        // The entries are built again for the key, so one that changed since it was drawn can be disabled now.
        let Some(action) = item.action.as_ref().filter(|_| item.enabled) else { return };
        if !item.stays_open {
            (self.on_close)(window, cx);
        }
        action(cx);
        if item.stays_open {
            notify_levels(&self.shared, cx);
        }
    }

    /// Scrolls row `index` into view (`BringIntoView` on the focused item), from where the rows were in the last frame.
    /// The viewport is the one between the scroll buttons of the last frame; a button that appears afterwards takes
    /// its room from the items, as in the C# menu, where a row brought into view from the top of the menu ends up
    /// mostly behind the down button once the up button shows.
    fn reveal(&self, index: usize) {
        let Some(row) = self.row_bounds.borrow().get(index).copied() else { return };
        let view = self.scroll.bounds();
        let (row, view) = ((f32::from(row.top()), f32::from(row.bottom())), (f32::from(view.top()), f32::from(view.bottom())));
        if let Some(scrolled) = scroll::reveal(self.scrolled(), row, view) {
            self.scroll_to(px(-scrolled));
        }
    }

    /// How far down the menu is scrolled.
    fn scrolled(&self) -> f32 {
        -f32::from(self.scroll.offset().y)
    }

    /// One line in `dir` (a click on a scroll button, or a repeat while it is held).
    fn line(&self, dir: scroll::Dir) {
        let max = f32::from(self.scroll.max_offset().y);
        self.scroll_to(px(-scroll::line(self.scrolled(), max, dir)));
    }

    /// A scroll button pressed: it repeats its line after [`scroll::DELAY`] and then every [`scroll::INTERVAL`] while
    /// it is held, wherever the pointer goes (`RepeatButton`); the line of the click itself comes on the release.
    fn press_button(&mut self, dir: scroll::Dir, window: &mut Window, cx: &mut Context<Self>) {
        let task = cx.spawn_in(window, async move |this, cx| {
            let mut delay = scroll::DELAY;
            loop {
                cx.background_executor().timer(delay).await;
                delay = scroll::INTERVAL;
                let held = this.update(cx, |this, cx| {
                    let held = this.press.as_ref().is_some_and(|(d, _)| *d == dir);
                    if held {
                        this.line(dir);
                        cx.notify();
                    }
                    held
                });
                if !matches!(held, Ok(true)) {
                    break;
                }
            }
        });
        self.press = Some((dir, task));
        cx.notify();
    }

    /// The left button released while scroll button `dir` is held: a click (one more line) when the pointer is still
    /// `over` it.
    fn release_button(&mut self, dir: scroll::Dir, over: bool, cx: &mut Context<Self>) {
        if !self.press.as_ref().is_some_and(|(d, _)| *d == dir) {
            return;
        }
        self.press = None;
        if over {
            self.line(dir);
        }
        cx.notify();
    }

    /// Scrolls by the height of the menu (`ScrollViewer.PageUp`/`PageDown`).
    fn page(&self, up: bool) {
        let height = self.scroll.bounds().size.height;
        let offset = self.scroll.offset();
        self.scroll_to(if up { offset.y + height } else { offset.y - height });
    }

    fn scroll_to(&self, y: Pixels) {
        let max = self.scroll.max_offset().y;
        let offset = self.scroll.offset();
        self.scroll.set_offset(gpui::point(offset.x, y.min(px(0.0)).max(-max)));
    }

    fn style(&self) -> Style {
        Style { full: self.full, plain_separators: self.plain_separators, menu_flyout: self.menu_flyout, look: self.look.as_deref().map(LookSizes::of) }
    }

    /// This menu's size, measured with the theme's font (the look's, with one), at the scale of the window that
    /// rendered last ([`FlyoutMenu::size_at`]).
    pub fn size(&self, cx: &App) -> gpui::Size<Pixels> {
        self.size_at(crate::border::scale(), cx)
    }

    /// This menu's size at `scale`: for a menu that opens in a window of its own on a monitor of that scale. A menu
    /// with its own look ([`MenuLook`]) is measured as before, its text columns rounded up to `scale`'s pixels.
    pub fn size_at(&self, scale: f32, cx: &App) -> gpui::Size<Pixels> {
        match &self.look {
            // Once drawn, the size it was laid out at (the bounds are inside the 1px border, as `scaled_border` lays it
            // out).
            Some(_) if self.bounds.get().is_some() => {
                let border = px(2.0 * crate::border::width_at(1.0, crate::border::scale()));
                self.bounds.get().map(|b| b.size + gpui::size(border, border)).expect("checked")
            }
            Some(look) => measure_look(&(self.source)(cx), look, None, scale, cx),
            None => measure_menu(&(self.source)(cx), self.style(), self.trim_toggle, scale, cx),
        }
    }

    /// This menu's height in device pixels as GPUI lays it out at `scale` ([`device_height`]), for a window sized to
    /// the menu ([`FlyoutMenu::in_own_window`]).
    pub fn device_height(&self, scale: f32, cx: &App) -> f32 {
        device_height(&(self.source)(cx), self.style(), &Theme::get(cx).density, scale)
    }

    /// The logical window size (rounded up to whole logical pixels) needed by a popup window holding this menu and
    /// any currently open submenus, starting at `(0, 0)` (#1434).
    pub fn popup_size(&self, scale: f32, cx: &App) -> gpui::Size<Pixels> {
        let (w, h) = self.popup_extent(0.0, 0.0, scale, cx);
        gpui::size(px(w.ceil().max(1.0)), px(h.ceil().max(1.0)))
    }

    fn popup_extent(&self, origin_x: f32, origin_y: f32, scale: f32, cx: &App) -> (f32, f32) {
        let measured = self.size_at(scale, cx);
        let device_h = self.device_height(scale, cx) / scale.max(0.1);
        let own = (f32::from(measured.width), f32::from(measured.height).max(device_h));
        let child = self.open_child.as_ref().map(|(index, child)| {
            let row_y = self
                .row_bounds
                .borrow()
                .get(*index)
                .map(|r| {
                    let top = self.bounds.get().map_or(0.0, |b| f32::from(b.origin.y));
                    (f32::from(r.origin.y) - top).max(0.0)
                })
                .unwrap_or(0.0);
            let child_x = (origin_x + own.0 - SUBMENU_OVERLAP).max(0.0);
            let child_y = origin_y + row_y;
            match child {
                OpenSubmenu::Menu(m) => m.read(cx).popup_extent(child_x, child_y, scale, cx),
                OpenSubmenu::Grid(g) => {
                    let s = g.read(cx).size(cx);
                    (child_x + f32::from(s.width), child_y + f32::from(s.height))
                }
            }
        });
        popup_extent_with_child((origin_x, origin_y), own, child)
    }

    /// Whether the submenu of row `index` opens to the left: when it does not fit right of this menu (or this menu
    /// already opened to the left) and it fits on the left, in the window or, drawn past it, on the screen.
    fn submenu_opens_left(&self, index: usize, child: &OpenSubmenu, window: &Window, cx: &App) -> bool {
        let Some(row) = self.row_bounds.borrow().get(index).copied() else { return self.prefer_left };
        let width = child.size(cx).width;
        let area = self.area(window);
        let margin = px(self.edge_margin);
        let fits_right = row.right() - px(SUBMENU_OVERLAP) + width <= area.right() - margin;
        let fits_left = row.left() + px(SUBMENU_OVERLAP) - width >= area.left() + margin;
        if self.prefer_left { fits_left || !fits_right } else { !fits_right && fits_left }
    }

    /// Whether one of the menu's rows (at any level) has the keyboard focus, rather than the menu itself.
    pub fn row_focused(&self) -> bool {
        self.shared.borrow().nav.focus().is_some()
    }

    /// The frames of this menu and of its open submenus as they were last drawn, at `scale` device pixels a logical
    /// pixel: what a window that holds only the menu shows of itself (the tray menu's window on X11).
    pub fn panels(&self, scale: f32, cx: &App) -> Vec<Panel> {
        let mut panels: Vec<Panel> = self.bounds.get().map(|b| Panel::around(b, scale, self.radius)).into_iter().collect();
        match &self.open_child {
            Some((_, OpenSubmenu::Menu(m))) => panels.extend(m.read(cx).panels(scale, cx)),
            Some((_, OpenSubmenu::Grid(g))) => panels.extend(g.read(cx).panel(scale)),
            None => {}
        }
        panels
    }

    /// Whether `point` is on this menu or one of its open submenus (for menus that close on a press outside them).
    pub fn contains(&self, point: gpui::Point<Pixels>, cx: &App) -> bool {
        self.bounds.get().is_some_and(|b| b.contains(&point))
            || matches!(&self.open_child, Some((_, OpenSubmenu::Menu(m))) if m.read(cx).contains(point, cx))
    }
}

/// Bounding `(width, height)` for a menu at `origin` with size `own`, unioned with an optional open submenu's
/// bounding `(max_x, max_y)`.
fn popup_extent_with_child(origin: (f32, f32), own: (f32, f32), child: Option<(f32, f32)>) -> (f32, f32) {
    let max_x = origin.0 + own.0;
    let max_y = origin.1 + own.1;
    match child {
        Some((cx, cy)) => (max_x.max(cx), max_y.max(cy)),
        None => (max_x, max_y),
    }
}

use gpui::AppContext as _;

impl Render for FlyoutMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let d = theme.density.clone();
        let icon_gap = d.menu_icon_margin.right;
        let entries = (self.source)(cx);
        self.take_focus(window, cx);
        if self.depth == 0 && self.shared.borrow().levels.is_empty() {
            self.shared.borrow_mut().levels.push(cx.entity().downgrade());
        }
        self.sync_submenu(&entries, cx);
        let (selected, adorned, keyboard_item) = {
            let shared = self.shared.borrow();
            let keyboard_item = shared.nav.focus().filter(|&(depth, _)| depth == self.depth).map(|(_, index)| index);
            (shared.nav.selected(self.depth), shared.nav.adorned(self.depth), keyboard_item)
        };
        let open_row = self.open_child.as_ref().map(|(index, _)| *index);
        let look = self.look.clone();
        let p = look.as_ref().map_or(p, |l| l.palette.clone());
        let lit = highlight(&p);
        let chrome = match &look {
            Some(l) => Chrome { radius: l.radius, border: l.border },
            None => chrome(self.menu_flyout, self.depth, &p),
        };
        self.radius = chrome.radius;
        let (focus_primary, focus_secondary) = crate::focus::focus_colors(&p);
        let any_children = entries.iter().any(|e| matches!(e, FlyoutEntry::Item(i) if i.children.is_some()));
        let full = self.full;
        let any_toggles = any_checked(&entries);
        let (any_look_toggles, look_icons) = look.as_ref().map_or((false, false), |l| look_columns(&entries, l));
        let any_icons = has_icons(&entries);
        let (header_width, gesture_width) = match &look {
            Some(l) => look_text_columns(&entries, l, Some(window), window.scale_factor(), cx),
            None => (0.0, gesture_column_width(&entries, full, Some(window), cx)),
        };

        // The scroll buttons: the items with the 4px scroller margins, and the room the menu has for them within its
        // maximum height (below), less its border and padding.
        let style = self.style();
        let presenter = style.padding(&d);
        // A separator's line as drawn below (rounded up to device pixels), so the sums match what is laid out.
        let heights: Vec<f32> = entries.iter().map(|e| entry_height_with(e, style, &d, window.scale_factor(), &|v| v)).collect();
        let extent = 8.0 + heights.iter().sum::<f32>();
        let area = f32::from(self.max_height(self.area(window).size.height)) - 2.0 * crate::border::width_at(1.0, window.scale_factor()) - presenter.top - presenter.bottom;
        let laid_out_max = (self.scroll.bounds().size.height > px(0.0)).then(|| f32::from(self.scroll.max_offset().y));
        // In a window sized to it, the list and the room for it in device pixels, which is how the window was sized:
        // the logical sums above can be off by a pixel or two at a fractional scale, either way.
        let (extent, area) = if self.own_window {
            own_window_scroll_space(&entries, style, &d, window.scale_factor(), f32::from(window.viewport_size().height))
        } else {
            (extent, area)
        };
        let buttons = scroll::Buttons::new(self.scrolled(), extent, area, self.buttons, laid_out_max);
        self.buttons = buttons;
        // A held button that goes (the end is reached) stops repeating, and its release is no click.
        if self.press.as_ref().is_some_and(|(dir, _)| !buttons.shows(*dir)) {
            self.press = None;
        }

        // A separator's 1px line and side margins, rounded to device pixels as Avalonia rounds a `Separator`'s height (up)
        // and margins (halves to even): the line is 2 device pixels at 125% and 150% (#1080).
        let scale = window.scale_factor();
        let sep_line = px(crate::layout_round::round_up(1.0, scale));
        let sep_x = |v: f32| px(crate::layout_round::round(v, scale));
        let mut list = div().flex().flex_col().py(px(4.0));
        for (index, entry) in entries.into_iter().enumerate() {
            let row: AnyElement = match entry {
                FlyoutEntry::Separator if look.is_some() => {
                    let l = look.as_ref().expect("checked");
                    div().mx(sep_x(l.separator_margin_x)).my(px(l.separator_margin_y)).h(sep_line).bg(hsla(l.separator)).into_any_element()
                }
                FlyoutEntry::Item(item) if look.is_some() => {
                    let l = look.clone().expect("checked");
                    self.look_row(item, index, &l, LookRow { selected: selected == Some(index), adorned: adorned == Some(index), keyboard: keyboard_item == Some(index), open: open_row == Some(index), any_toggles: any_look_toggles, any_icons: look_icons, any_children, header_width, gesture_width }, window, cx)
                }
                FlyoutEntry::Separator if self.menu_flyout => div()
                    .mx(sep_x(FLYOUT_SEPARATOR_MARGIN.0))
                    .my(px(FLYOUT_SEPARATOR_MARGIN.1))
                    .h(sep_line)
                    .bg(hsla(p.separator))
                    .into_any_element(),
                // The 1px bottom margin rounded as a margin: 2 device pixels at 150%, where GPUI would draw 1.
                FlyoutEntry::Separator if full => div().mb(sep_x(FULL_SEPARATOR_MARGIN_BOTTOM)).h(sep_line).bg(hsla(p.separator)).into_any_element(),
                FlyoutEntry::Separator if self.plain_separators => div().h(sep_line).bg(hsla(p.separator)).into_any_element(),
                FlyoutEntry::Separator => div()
                    .ml(sep_x(d.menu_separator_margin.left))
                    .mr(sep_x(d.menu_separator_margin.right))
                    .mt(px(d.menu_separator_margin.top))
                    .mb(px(d.menu_separator_margin.bottom))
                    .h(sep_line)
                    .bg(hsla(p.separator))
                    .into_any_element(),
                FlyoutEntry::Item(item) => {
                    let fg = if item.enabled { p.text } else { disabled_foreground(&p) };
                    let accent = if !item.enabled { disabled_foreground(&p) } else if full { p.text } else { p.accent_icon };
                    let checked = item.toggle.checked();
                    // The keyboard highlight; a submenu's item keeps it while the submenu is open.
                    let is_selected = selected == Some(index);
                    let is_adorned = adorned == Some(index);
                    // A plain header is drawn by the `ContentPresenter` (Inter); one with accent text is a `TextBlock`
                    // (`CreateMenuHeader`), in the TextBlock font and weight.
                    let weight = if item.bold_when_checked && checked { FontWeight::BOLD } else { FontWeight::NORMAL };
                    let mut label = div().flex_1().flex().items_center().whitespace_nowrap();
                    label = if item.has_accent_header() {
                        label.text_font(theme.font_family).font_weight(FontWeight::SEMIBOLD)
                    } else {
                        label.text_font(theme.content_font_family).line_height(gpui::relative(theme.content_line_height)).font_weight(weight)
                    };
                    match &item.accent_text {
                        Some(a) if item.label.contains(a.as_ref()) => {
                            let (before, after) = item.label.split_once(a.as_ref()).unwrap_or((&item.label, ""));
                            label = label
                                .child(before.to_string())
                                .child(div().text_color(hsla(if item.enabled { p.accent_text } else { fg })).child(a.clone()))
                                .child(after.to_string());
                        }
                        _ => label = label.child(item.label.clone()),
                    }
                    if let Some(b) = &item.badge {
                        label = label.child(
                            div()
                                .ml(px(8.0))
                                .px(px(5.0))
                                .rounded(px(4.0))
                                .bg(hsla(p.accent_start))
                                .text_color(hsla(p.accent_foreground))
                                .text_size(px(10.0))
                                .child(b.clone()),
                        );
                    }
                    let group = SharedString::from(format!("{}-item-{index}", self.id));
                    let group_name = group.clone();
                    let secondary = hsla(p.text_secondary);
                    let icon_el: AnyElement = match &item.icon {
                        // In the full style the hovered item's icon takes the accent foreground.
                        EntryIcon::Key(k) if full => div()
                            .relative()
                            .child(icon(k, 14.0, accent))
                            .child(div().absolute().inset_0().invisible().group_hover(group.clone(), |s| s.visible()).child(icon(k, 14.0, p.accent_foreground)))
                            .into_any_element(),
                        EntryIcon::Key(k) => icon(k, 16.0, accent).into_any_element(),
                        EntryIcon::Image(img) => gpui::img(gpui::ImageSource::Render(img.clone())).size(px(16.0)).into_any_element(),
                        EntryIcon::None => div().into_any_element(),
                    };
                    let hover = hsla(p.control_background_hover);
                    let text = hsla(fg);
                    let entity = cx.entity();
                    let accent_bg = crate::accent_gradient(&p);
                    let accent_fg = hsla(p.accent_foreground);
                    let a11y = item_a11y(&item, open_row == Some(index), keyboard_item == Some(index));
                    let mut row = a11y
                        .apply(div().id(index))
                        .when_some(item.tooltip.as_deref().cloned(), |r, t| r.tip_if_enabled(item.enabled, t))
                        .group(group)
                        .h(px(if full { full_item_height(window.scale_factor()) } else { d.menu_item_height }))
                        .map(|r| if full { r.px(px(12.0)).py(px(2.0)) } else { thickness_padding(r, d.menu_item_padding) })
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .text_color(hsla(if is_selected { lit.foreground } else { fg }))
                        .font_weight(FontWeight::NORMAL)
                        .when(is_selected, |d| d.bg(hsla(lit.background)))
                        // ShareX's `:pointerover` styles win over `:selected`: the compact item's header keeps the text
                        // color, the full item takes the accent.
                        .when(item.enabled && !full, |d| d.hover(move |s| s.bg(hover).text_color(text)))
                        .when(item.enabled && full, |d| d.hover(move |s| s.bg(accent_bg).text_color(accent_fg)))
                        // Focus from Tab shows the focus adorner over the item.
                        .when(is_adorned, |d| crate::focus::adorn(d, focus_primary, focus_secondary))
                        .when((!full && !self.trim_toggle) || any_toggles, |d| {
                            let mark: Option<AnyElement> = match item.toggle.mark() {
                                Mark::None => None,
                                Mark::Check => Some(icon(sharex_icons::app::CHECK, 16.0, accent).into_any_element()),
                                Mark::Dot => {
                                    let (fill, hover_fill) = dot_colors(&p, full, item.enabled);
                                    let dot = div().size(px(RADIO_DOT)).rounded_full().bg(hsla(fill));
                                    Some(match hover_fill {
                                        Some(h) => dot.group_hover(group_name.clone(), move |s| s.bg(hsla(h))).into_any_element(),
                                        None => dot.into_any_element(),
                                    })
                                }
                            };
                            d.child(div().w(px(16.0)).mr(px(icon_gap)).flex().justify_center().children(mark))
                        })
                        .when(any_icons, |d| d.child(div().w(px(16.0)).mr(px(icon_gap)).flex().justify_center().child(icon_el)))
                        .child(label)
                        // The input gesture TextBlock keeps its 24px margin even when empty. Its column is as wide as the
                        // menu's widest gesture (`SharedSizeGroup="MenuItemIGT"`), the text on the right.
                        .child(
                            div()
                                .ml(px(24.0))
                                .min_w(px(gesture_width))
                                .flex()
                                .justify_end()
                                // A disabled item dims its gesture with its header (`MenuItem:disabled`).
                                .text_color(hsla(if !item.enabled { fg } else if is_selected { lit.gesture } else { p.text_secondary }))
                                .when(is_selected, |d| d.group_hover(group_name.clone(), move |s| s.text_color(secondary)))
                                .when(full, |d| d.font_weight(FontWeight::SEMIBOLD))
                                .children(item.gesture.clone()),
                        )
                        .when(any_children, |d| {
                            // The accent arrow; on the full style's accent fill under the pointer, the accent foreground.
                            d.child(div().ml(px(12.0)).w(px(8.0)).flex().justify_center().children(item.children.is_some().then(|| {
                                submenu_chevron(&p, ChevronState::of(item.enabled, false), full.then(|| group_name.clone()))
                            })))
                        });
                    if item.enabled {
                        let depth = self.depth;
                        row = row.on_hover(cx.listener(move |this: &mut FlyoutMenu, hovered: &bool, _, cx| this.pointer(depth, index, *hovered, cx)));
                        let action = item.action.clone();
                        let stays_open = item.stays_open;
                        let on_close = self.on_close.clone();
                        let children = item.children.clone();
                        if children.is_some() {
                            // UIA's ExpandCollapse on a submenu item, as on the C# app's.
                            let (open, close) = (entity.clone(), entity.clone());
                            row = row
                                .on_a11y_action(gpui::AccessibleAction::Expand, move |_, _, cx| open.update(cx, |this, cx| this.press_submenu(index, cx)))
                                .on_a11y_action(gpui::AccessibleAction::Collapse, move |_, _, cx| close.update(cx, |this, cx| this.collapse_submenu(index, cx)));
                        }
                        row = row.on_click(move |_, window, cx| {
                            if let Some(a) = &action {
                                if !stays_open {
                                    on_close(window, cx);
                                }
                                a(cx);
                                if stays_open {
                                    entity.update(cx, |_, cx| cx.notify());
                                }
                            } else if children.is_some() {
                                entity.update(cx, |this, cx| this.press_submenu(index, cx));
                            }
                        });
                    }
                    let bounds_store = self.row_bounds.clone();
                    let mut wrapper = div()
                        .relative()
                        .when(self.menu_flyout, |d| d.mx(sep_x(FLYOUT_ITEM_MARGIN.0)).my(px(FLYOUT_ITEM_MARGIN.1)))
                        .child(row.a11y_disabled(!item.enabled))
                        .child(
                        gpui::canvas(
                            move |bounds, _, _| {
                                let mut rows = bounds_store.borrow_mut();
                                if rows.len() <= index {
                                    rows.resize(index + 1, Bounds::default());
                                }
                                rows[index] = bounds;
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    );
                    if let Some((open, child)) = &self.open_child {
                        if *open == index {
                            // As measured on the reference: the submenu's top edge is level with the item, and it
                            // overlaps the menu by 11px (it starts 4px before the item's right edge). Without room
                            // on the right it opens to the left, mirrored.
                            let left = self.submenu_opens_left(index, child, window, cx);
                            if let OpenSubmenu::Menu(m) = child {
                                m.update(cx, |c, _| c.prefer_left = left);
                            }
                            let anchor = div().absolute().top_0();
                            let anchor = if left {
                                let width = f32::from(child.size(cx).width);
                                anchor.left(px(SUBMENU_OVERLAP - width))
                            } else {
                                anchor.right(px(SUBMENU_OVERLAP))
                            };
                            wrapper = wrapper.child(
                                anchor.child(
                                    beyond(gpui::deferred(gpui::anchored().snap_to_window_with_margin(px(self.edge_margin)).child(child.view())), self.beyond_window).with_priority(self.priority + self.id.len()),
                                ),
                            );
                        }
                    }
                    wrapper.into_any_element()
                }
            };
            list = list.child(row);
        }

        crate::a11y::menu(div().id(self.id.clone()))
            .when(!self.passive, |d| d.occlude())
            .when_some(self.focus.clone(), |d, focus| {
                d.track_focus(&focus)
                    .on_key_down(cx.listener(Self::key_down))
                    // Tab is bound to the window's focus actions, which run before the key listeners.
                    .on_action(cx.listener(|this, _: &crate::focus::FocusNextControl, window, cx| this.press(Key::Tab, window, cx)))
                    .on_action(cx.listener(|this, _: &crate::focus::FocusPreviousControl, window, cx| this.press(Key::BackTab, window, cx)))
            })
            .text_font(look.as_ref().map_or(theme.font_family, |l| l.font_family))
            .text_size(px(look.as_ref().map_or(13.0, |l| l.text_size)))
            .line_height(gpui::relative(look.as_ref().map_or(theme.line_height, |l| l.line_height)))
            .bg(hsla(look.as_ref().map_or(p.background_menu, |l| l.background)))
            .when_some(look.as_ref().map(|l| l.min_width).filter(|&w| w > 0.0), |d, w| d.min_w(px(w)))
            .scaled_border(1.0)
            .border_color(hsla(chrome.border))
            .rounded(px(chrome.radius))
            // Avalonia rounds the padding beside the rows to the nearest device pixel, halves to even, where GPUI would
            // round half toward zero: 6px is 8 device pixels at 125%, not 7, which [`menu_width`] counts too (#1089).
            .map(|m| thickness_padding(m, sharex_theme::Thickness { left: crate::layout_round::round(presenter.left, window.scale_factor()), right: crate::layout_round::round(presenter.right, window.scale_factor()), ..presenter }))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(self.depth == 0 && self.shared.borrow().hold_focus.is_some(), |d| {
                d.on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, _, cx| this.pointer_moved(e.position, cx)))
            })
            // A menu taller than the window scrolls (the presenter's `ScrollViewer`, `FluentMenuScrollViewer`), keeping
            // its margin from the window's edges ([`Self::max_height`]).
            .max_h(self.max_height(self.area(window).size.height))
            .child({
                let (store, room) = (self.bounds.clone(), self.room.clone());
                let view = cx.entity().downgrade();
                // The root closes on a press the window doesn't see, which GPUI Fast hands only to the listeners of
                // layers drawn past the window: on its title bar or frame, another window, the desktop
                // (`ListenForNonClientClick`, `WindowDeactivated`; [`crate::dismiss`]).
                let close = (self.depth == 0 && self.beyond_window).then(|| self.on_close.clone());
                gpui::canvas(
                    move |bounds, window, cx| {
                        store.set(Some(bounds));
                        // Drawn past the window, the menu goes by the screen; a change draws it again.
                        let area = crate::dismiss::beyond_window_area(window);
                        if room.replace(area) != area {
                            cx.defer(move |cx| {
                                let _ = view.update(cx, |_, cx| cx.notify());
                            });
                        }
                    },
                    move |_, _, window, _| {
                        if let Some(close) = close.clone() {
                            crate::dismiss::close_on_press_outside_window(window, move |window, cx| close(window, cx));
                        }
                    },
                )
                .absolute()
                .inset_0()
            })
            .flex()
            .flex_col()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .when(buttons.up, |d| d.child(self.scroll_button(scroll::Dir::Up, &p, cx)))
                    // A wheel notch scrolls 50px (`ScrollContentPresenter`), with no bar, as the template has none.
                    .child(
                        div()
                            .id("flyout-scroll")
                            .flex_1()
                            .min_h_0()
                            .when(!self.passive, |d| d.overflow_y_scroll())
                            .track_scroll(&self.scroll)
                            .child(list)
                            .when(!self.passive, |d| d.wheel_step(&self.scroll)),
                    )
                    .when(buttons.down, |d| d.child(self.scroll_button(scroll::Dir::Down, &p, cx))),
            )
    }
}

/// What a row of a look depends on besides its item.
struct LookRow {
    selected: bool,
    adorned: bool,
    keyboard: bool,
    open: bool,
    any_toggles: bool,
    any_icons: bool,
    any_children: bool,
    /// The header column's width and the gesture column's after its margin ([`look_text_columns`]).
    header_width: f32,
    gesture_width: f32,
}

impl FlyoutMenu {
    /// An item row in a window's own look: the check column when the menu has checks, the header, the input gesture
    /// after its margin, the chevron column when the menu has submenus; the accent gradient under the pointer.
    fn look_row(&mut self, item: FlyoutItem, index: usize, l: &MenuLook, r: LookRow, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = &l.palette;
        let lit = highlight(p);
        let (focus_primary, focus_secondary) = crate::focus::focus_colors(p);
        let fg = if item.enabled { l.text } else { l.disabled };
        let group = SharedString::from(format!("{}-item-{index}", self.id));
        let accent_fg = p.accent_foreground;
        let hover_mark = |key: &'static str, size: f32, color: Rgba8, hover: bool| -> AnyElement {
            if hover {
                div()
                    .relative()
                    .child(icon(key, size, color))
                    .child(div().absolute().inset_0().invisible().group_hover(group.clone(), |s| s.visible()).child(icon(key, size, accent_fg)))
                    .into_any_element()
            } else {
                icon(key, size, color).into_any_element()
            }
        };
        let hover = item.enabled && l.hover_accent;
        let mark: Option<AnyElement> = match item.toggle.mark() {
            Mark::None => None,
            Mark::Check => Some(hover_mark(sharex_icons::app::CHECK, l.check_column, if item.enabled { l.check } else { l.disabled }, hover)),
            Mark::Dot => Some(div().size(px(l.radio_dot)).rounded_full().bg(hsla(fg)).into_any_element()),
        };
        // A keyed icon takes the accent foreground on the hover fill, as the marks do; a picture stays as it is.
        let item_icon: Option<AnyElement> = match &item.icon {
            EntryIcon::Key(k) if r.any_icons => Some(hover_mark(k, l.icon_size, fg, hover)),
            EntryIcon::Image(img) if r.any_icons => Some(gpui::img(gpui::ImageSource::Render(img.clone())).size(px(l.icon_size)).into_any_element()),
            _ => None,
        };
        let chevron = item.children.is_some().then(|| hover_mark(sharex_icons::app::CHEVRON_RIGHT, l.chevron_size, if r.selected { lit.foreground } else { fg }, hover));
        let accent_bg = crate::accent_gradient(p);
        let a11y = item_a11y(&item, r.open, r.keyboard);
        let mut row = a11y
            .apply(div().id(index))
            .when_some(item.tooltip.as_deref().cloned(), |r, t| r.tip_if_enabled(item.enabled, t))
            .group(group)
            .h(px(l.item_height))
            .px(px(l.item_padding_x))
            .rounded(px(l.item_radius))
            .flex()
            .items_center()
            .text_color(hsla(if r.selected { lit.foreground } else { fg }))
            .when(r.selected, |d| d.bg(hsla(lit.background)))
            .when(hover, |d| d.hover(move |s| s.bg(accent_bg).text_color(hsla(accent_fg))))
            .when(r.adorned, |d| crate::focus::adorn(d, focus_primary, focus_secondary))
            .when(r.any_toggles, |d| d.child(div().flex_none().w(px(l.check_column)).mr(px(l.check_gap)).flex().justify_center().children(mark)))
            .when(r.any_icons, |d| d.child(div().flex_none().w(px(l.icon_column)).mr(px(l.icon_gap)).flex().justify_center().children(item_icon)))
            .child(div().flex_1().min_w(px(r.header_width)).whitespace_nowrap().when_some(l.label_font_family, |d, family| d.text_font(family)).child(item.label.clone()))
            .child(
                div()
                    .flex_none()
                    .ml(px(l.gesture_margin))
                    .mr(px(l.trailing_space))
                    .min_w(px(r.gesture_width))
                    .flex()
                    .justify_end()
                    .text_size(px(l.gesture_size))
                    .text_color(hsla(if item.enabled { l.gesture } else { fg }))
                    .when(hover, |d| d.group_hover(SharedString::from(format!("{}-item-{index}", self.id)), move |s| s.text_color(hsla(accent_fg))))
                    .children(item.gesture.clone()),
            )
            .when(r.any_children, |d| {
                d.child(
                    div()
                        .flex_none()
                        .relative()
                        .w(px(l.chevron_column))
                        .h_full()
                        .children(chevron.map(|c| div().absolute().top_0().bottom_0().right(px(l.chevron_center - l.chevron_size / 2.0)).flex().items_center().child(c))),
                )
            });
        let entity = cx.entity();
        if item.enabled {
            let depth = self.depth;
            row = row.on_hover(cx.listener(move |this: &mut FlyoutMenu, hovered: &bool, _, cx| this.pointer(depth, index, *hovered, cx)));
            let action = item.action.clone();
            let stays_open = item.stays_open;
            let on_close = self.on_close.clone();
            let children = item.children.clone();
            if children.is_some() {
                let (open, close) = (entity.clone(), entity.clone());
                row = row
                    .on_a11y_action(gpui::AccessibleAction::Expand, move |_, _, cx| open.update(cx, |this, cx| this.press_submenu(index, cx)))
                    .on_a11y_action(gpui::AccessibleAction::Collapse, move |_, _, cx| close.update(cx, |this, cx| this.collapse_submenu(index, cx)));
            }
            row = row.on_click(move |_, window, cx| {
                if let Some(a) = &action {
                    if !stays_open {
                        on_close(window, cx);
                    }
                    a(cx);
                    if stays_open {
                        entity.update(cx, |_, cx| cx.notify());
                    }
                } else if children.is_some() {
                    entity.update(cx, |this, cx| this.press_submenu(index, cx));
                }
            });
        }
        let bounds_store = self.row_bounds.clone();
        // The item's margins keep the row (and its hover fill) in from the menu's sides.
        // A disabled item is `IsEnabled = false` to UI Automation too (Cut and Copy of a text box without a selection).
        let mut wrapper = div().relative().mx(px(l.item_margin.0)).my(px(l.item_margin.1)).child(row.a11y_disabled(!item.enabled)).child(
            gpui::canvas(
                move |bounds, _, _| {
                    let mut rows = bounds_store.borrow_mut();
                    if rows.len() <= index {
                        rows.resize(index + 1, Bounds::default());
                    }
                    rows[index] = bounds;
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
        if let Some((open, child)) = &self.open_child
            && *open == index
        {
            let left = self.submenu_opens_left(index, child, window, cx);
            if let OpenSubmenu::Menu(m) = child {
                m.update(cx, |c, _| c.prefer_left = left);
            }
            let anchor = div().absolute().top_0();
            let anchor = if left { anchor.left(px(SUBMENU_OVERLAP - f32::from(child.size(cx).width))) } else { anchor.right(px(SUBMENU_OVERLAP)) };
            wrapper = wrapper.child(anchor.child(beyond(gpui::deferred(gpui::anchored().snap_to_window_with_margin(px(self.edge_margin)).child(child.view())), self.beyond_window).with_priority(self.priority + self.id.len())));
        }
        wrapper.into_any_element()
    }

    /// A scroll button (`RepeatButton` in `FluentMenuScrollViewer`), docked above or below the items: as wide as the
    /// menu inside its padding, transparent at rest, the base colour at 10% under the pointer and at 40% (and 98% of
    /// its size) while pressed, the chevron in the base colour. It scrolls on a press, never on hover.
    fn scroll_button(&self, dir: scroll::Dir, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = scroll::colors(p);
        let pressed = self.press.as_ref().is_some_and(|(d, _)| *d == dir);
        let passive = self.passive;
        let menu = cx.entity().downgrade();
        let view = cx.entity_id();
        gpui::canvas(
            move |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                let hovered = !passive && hitbox.is_hovered(window);
                let frame = (f32::from(bounds.origin.x), f32::from(bounds.origin.y), f32::from(bounds.size.width), f32::from(bounds.size.height));
                let ((x, y, w, h), points) = scroll::button_shape(dir, frame, pressed);
                let background = if pressed { Some(colors.pressed) } else if hovered { Some(colors.hover) } else { None };
                if let Some(background) = background {
                    let rect = Bounds::new(gpui::point(px(x), px(y)), gpui::size(px(w), px(h)));
                    window.paint_quad(gpui::fill(rect, hsla(background)).corner_radii(px(scroll::RADIUS)));
                }
                let mut path = gpui::PathBuilder::fill();
                path.add_polygon(&points.map(|(x, y)| gpui::point(px(x), px(y))), true);
                if let Ok(path) = path.build() {
                    window.paint_path(path, hsla(colors.chevron));
                }
                if passive {
                    return;
                }
                window.on_mouse_event({
                    let hitbox = hitbox.clone();
                    move |_: &gpui::MouseMoveEvent, phase, window, cx| {
                        if phase == gpui::DispatchPhase::Bubble && hitbox.is_hovered(window) != hovered {
                            cx.notify(view);
                        }
                    }
                });
                window.on_mouse_event({
                    let (hitbox, menu) = (hitbox.clone(), menu.clone());
                    move |e: &gpui::MouseDownEvent, phase, window, cx| {
                        if phase == gpui::DispatchPhase::Bubble && e.button == gpui::MouseButton::Left && hitbox.is_hovered(window) {
                            cx.stop_propagation();
                            let _ = menu.update(cx, |this, cx| this.press_button(dir, window, cx));
                        }
                    }
                });
                window.on_mouse_event(move |e: &gpui::MouseUpEvent, phase, window, cx| {
                    if phase == gpui::DispatchPhase::Bubble && e.button == gpui::MouseButton::Left {
                        let over = hitbox.is_hovered(window);
                        let _ = menu.update(cx, |this, cx| this.release_button(dir, over, cx));
                    }
                });
            },
        )
        .w_full()
        .h(px(scroll::BUTTON_HEIGHT))
        .flex_none()
    }
}

/// What a menu bar's open menu does with a key ([`FlyoutMenu::menu_bar`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BarPress {
    /// The menu answers it.
    Menu,
    /// The header has the keyboard and answers it.
    Header(BarKey),
    /// The header has the keyboard: the menu's first item is highlighted (`MoveSelection(First)`).
    First,
}

fn bar_key(key: Key, row_focused: bool) -> BarPress {
    if row_focused {
        return BarPress::Menu;
    }
    match key {
        Key::Down | Key::Up | Key::Enter => BarPress::First,
        Key::Left => BarPress::Header(BarKey::Left),
        Key::Right => BarPress::Header(BarKey::Right),
        Key::Home => BarPress::Header(BarKey::Home),
        Key::End => BarPress::Header(BarKey::End),
        Key::PageUp => BarPress::Header(BarKey::PageUp),
        Key::PageDown => BarPress::Header(BarKey::PageDown),
        Key::Escape => BarPress::Header(BarKey::Escape),
        Key::Tab | Key::BackTab => BarPress::Menu,
    }
}

/// `layer` drawn past its window where GPUI Fast can when `beyond` ([`crate::dismiss::beyond`]).
fn beyond(layer: gpui::Deferred, beyond: bool) -> gpui::Deferred {
    if beyond { crate::dismiss::beyond(layer) } else { layer }
}

/// The full-window layer under a popup of `kind` that `on_close` closes ([`crate::dismiss::layer`]); render it with
/// the popup, in the window's root, under popups deferred at priority 3 and up.
pub fn dismiss_layer(kind: crate::dismiss::Kind, on_close: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
    crate::dismiss::layer(kind, 2, on_close)
}

/// Whether the menu has its toggle column: Fluent's `MenuItem` shows `PART_ToggleIconPresenter` only while the item is
/// checked (`:checked:toggle`, `:checked:radio`), in an `Auto` column the items share, so the column is there only when an
/// item is checked; a radio group with none of its items checked has none (#1436: the hotkey task menu's root).
fn any_checked(entries: &[FlyoutEntry]) -> bool {
    entries.iter().any(|e| matches!(e, FlyoutEntry::Item(i) if i.toggle.checked()))
}

/// Whether an item of the menu has an icon. Without any, the icon column is left out, as the `MenuItem` template's
/// shared icon column collapses when no item shows an icon (the destination menus).
fn has_icons(entries: &[FlyoutEntry]) -> bool {
    entries.iter().any(|e| matches!(e, FlyoutEntry::Item(i) if !matches!(i.icon, EntryIcon::None)))
}

/// Padding from a XAML `Thickness`.
pub(crate) fn thickness_padding<E: Styled>(e: E, t: sharex_theme::Thickness) -> E {
    e.pl(px(t.left)).pt(px(t.top)).pr(px(t.right)).pb(px(t.bottom))
}

/// What the sizes of a menu's rows and presenter depend on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Style {
    full: bool,
    plain_separators: bool,
    menu_flyout: bool,
    /// A window's own look: its presenter padding, item height and separator margins.
    look: Option<LookSizes>,
}

/// The sizes of a [`MenuLook`] that rows and the presenter are laid out with.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct LookSizes {
    padding_y: f32,
    item_height: f32,
    item_margin_y: f32,
    separator_margin_y: f32,
}

impl LookSizes {
    fn of(look: &MenuLook) -> Self {
        LookSizes { padding_y: look.padding_y, item_height: look.item_height, item_margin_y: look.item_margin.1, separator_margin_y: look.separator_margin_y }
    }
}

impl Style {
    /// The presenter's padding inside its border: none in a `MenuFlyout`, whose items carry the margins.
    fn padding(self, d: &sharex_theme::Density) -> sharex_theme::Thickness {
        if let Some(l) = self.look {
            return sharex_theme::Thickness { left: 0.0, top: l.padding_y, right: 0.0, bottom: l.padding_y };
        }
        if self.menu_flyout { sharex_theme::Thickness::all(0.0) } else { d.menu_padding }
    }

    /// The space beside the rows: a `MenuFlyout`'s 6px item margins, otherwise the presenter's padding.
    fn side_space(self, d: &sharex_theme::Density) -> f32 {
        if self.look.is_some() {
            return 0.0;
        }
        if self.menu_flyout { 2.0 * FLYOUT_ITEM_MARGIN.0 } else { d.menu_padding.left + d.menu_padding.right }
    }
}

/// The `MenuFlyoutPresenter MenuItem` and `MenuFlyoutPresenter Separator` margins of ShareX's styles: across, along.
const FLYOUT_ITEM_MARGIN: (f32, f32) = (6.0, 2.0);
const FLYOUT_SEPARATOR_MARGIN: (f32, f32) = (6.0, 4.0);
/// The bottom margin of a separator in a full (`ContextMenu`) menu.
const FULL_SEPARATOR_MARGIN_BOTTOM: f32 = 1.0;

/// The height of a plain `ContextMenu` item at `scale` (`MenuItem` padding 12,8): its 8 + 8 padding and its 13px line,
/// whose height Avalonia rounds up to device pixels on its own. The line is 13 × 2724/2048 (Segoe UI's ascent and
/// descent), so the rows are 34 at 100%, 42 device pixels at 125% and 50 at 150%, as measured on the C# hotkey task menu
/// (#1436); a fixed 34 was 51 at 150%. The same on every platform, so 100% is 34 everywhere.
fn full_item_height(scale: f32) -> f32 {
    16.0 + crate::layout_round::round_up(13.0 * 2724.0 / 2048.0, scale)
}

/// The height of a menu row: items, or separators.
fn entry_height(entry: &FlyoutEntry, style: Style, d: &sharex_theme::Density) -> f32 {
    entry_height_with(entry, style, d, 1.0, &|v| v)
}

/// The height of a menu row with each length the row is drawn with passed through `len` (as authored in `render`).
/// `scale` is the window's: a separator's line and margins are authored rounded to device pixels there.
fn entry_height_with(entry: &FlyoutEntry, style: Style, d: &sharex_theme::Density, scale: f32, len: &dyn Fn(f32) -> f32) -> f32 {
    // A separator's line and the full separator's margin as they are drawn at `scale` (rounded the Avalonia way).
    let line = crate::layout_round::round_up(1.0, scale);
    let full_margin = crate::layout_round::round(FULL_SEPARATOR_MARGIN_BOTTOM, scale);
    if let Some(l) = style.look {
        return match entry {
            FlyoutEntry::Separator => 2.0 * len(l.separator_margin_y) + len(line),
            _ => len(l.item_height) + 2.0 * len(l.item_margin_y),
        };
    }
    match entry {
        FlyoutEntry::Separator if style.menu_flyout => 2.0 * len(FLYOUT_SEPARATOR_MARGIN.1) + len(line),
        FlyoutEntry::Separator if style.full => len(full_margin) + len(line),
        FlyoutEntry::Separator if style.plain_separators => len(line),
        FlyoutEntry::Separator => len(d.menu_separator_margin.top) + len(line) + len(d.menu_separator_margin.bottom),
        _ if style.menu_flyout => len(full_item_height(scale)) + 2.0 * len(FLYOUT_ITEM_MARGIN.1),
        _ if style.full => len(full_item_height(scale)),
        _ => len(d.menu_item_height),
    }
}

/// A menu's height in device pixels as GPUI lays it out at `scale`: GPUI rounds every authored length to whole device
/// pixels on its own (half toward zero; the border is `scaled_border`'s), so this is the sum of the rounded lengths, which
/// at a fractional scale can differ from the rounded sum by a pixel or two.
fn device_height(entries: &[FlyoutEntry], style: Style, d: &sharex_theme::Density, scale: f32) -> f32 {
    device_frame_height(style, d, scale) + device_list_height(entries, style, d, scale)
}

/// The border and the presenter's padding, top and bottom, in device pixels ([`device_height`]).
fn device_frame_height(style: Style, d: &sharex_theme::Density, scale: f32) -> f32 {
    let padding = style.padding(d);
    2.0 * crate::layout_round::device_stroke(1.0, scale) + crate::layout_round::device_px(padding.top, scale) + crate::layout_round::device_px(padding.bottom, scale)
}

/// For a menu that is its own window, `viewport` tall at `scale`: the list's height and the room the window leaves
/// for it, measured in device pixels as the window was sized, in logical pixels for [`scroll::Buttons::new`].
fn own_window_scroll_space(entries: &[FlyoutEntry], style: Style, d: &sharex_theme::Density, scale: f32, viewport: f32) -> (f32, f32) {
    let view = (viewport * scale).round() - device_frame_height(style, d, scale);
    (device_list_height(entries, style, d, scale) / scale, view / scale)
}

/// The scrolling list: its 4px scroller margins and the rows, in device pixels ([`device_height`]).
fn device_list_height(entries: &[FlyoutEntry], style: Style, d: &sharex_theme::Density, scale: f32) -> f32 {
    let len = |v: f32| crate::layout_round::device_px(v, scale);
    2.0 * len(4.0) + entries.iter().map(|e| entry_height_with(e, style, d, scale, &len)).sum::<f32>()
}


/// The width of the menu's input gesture column: its widest gesture, shaped in `window` when there is one.
fn gesture_column_width(entries: &[FlyoutEntry], full: bool, window: Option<&Window>, cx: &App) -> f32 {
    let theme = Theme::get(cx);
    let font = gpui::Font { weight: if full { FontWeight::SEMIBOLD } else { FontWeight::NORMAL }, ..crate::fonts::font(theme.font_family) };
    let gestures = entries.iter().filter_map(|e| match e {
        FlyoutEntry::Item(i) => i.gesture.as_ref(),
        FlyoutEntry::Separator => None,
    });
    match window {
        Some(window) => gestures.map(|g| crate::fonts::line_width(window.text_system(), g, &font, 13.0)).fold(0.0, f32::max),
        None if gestures.clone().next().is_none() => 0.0,
        None => {
            let shaper = crate::fonts::Shaper::new(cx);
            gestures.map(|g| shaper.width(g, &font, 13.0)).fold(0.0, f32::max)
        }
    }
}

/// The size a menu takes, measured with the theme's font: the widest item and the height of all rows.
pub fn measure(entries: &[FlyoutEntry], full: bool, trim_toggle: bool, cx: &App) -> gpui::Size<gpui::Pixels> {
    measure_menu(entries, Style { full, ..Style::default() }, trim_toggle, crate::border::scale(), cx)
}

fn measure_menu(entries: &[FlyoutEntry], style: Style, trim_toggle: bool, scale: f32, cx: &App) -> gpui::Size<gpui::Pixels> {
    let full = style.full;
    let theme = Theme::get(cx);
    let d = &theme.density;
    // Each text column and side of the padding rounded at `scale` ([`menu_width`]).
    let text = |w: f32| crate::layout_round::round_up(w, scale);
    // Shaped as the menu's window will shape them (kerned, #1089), before it exists.
    let shaper = crate::fonts::Shaper::new(cx);
    let width_of = |s: &str, size: f32, weight: FontWeight| -> f32 { shaper.width(s, &gpui::Font { weight, ..crate::fonts::font(theme.font_family) }, size) };
    let content_width_of = |s: &str, size: f32, weight: FontWeight| -> f32 { shaper.width(s, &gpui::Font { weight, ..crate::fonts::font(theme.content_font_family) }, size) };
    let any_children = entries.iter().any(|e| matches!(e, FlyoutEntry::Item(i) if i.children.is_some()));
    let any_toggles = any_checked(entries);
    // The header column is as wide as the widest header, and the input gesture column, which the items share
    // (`SharedSizeGroup="MenuItemIGT"`), as wide as the widest gesture.
    let header = entries
        .iter()
        .filter_map(|e| match e {
            FlyoutEntry::Item(i) => {
                let weight = if i.bold_when_checked && i.toggle.checked() { FontWeight::BOLD } else { FontWeight::NORMAL };
                let badge = i.badge.as_ref().map(|b| 8.0 + 10.0 + text(width_of(b, 10.0, FontWeight::NORMAL))).unwrap_or(0.0);
                let label = if i.has_accent_header() { width_of(&i.label, 13.0, FontWeight::SEMIBOLD) } else { content_width_of(&i.label, 13.0, weight) };
                Some(text(label) + badge)
            }
            FlyoutEntry::Separator => None,
        })
        .fold(0.0f32, f32::max);
    let content = header + text(gesture_column_width(entries, full, None, cx));
    let padding = if full { 24.0 } else { d.menu_item_padding.left + d.menu_item_padding.right };
    let column = 16.0 + d.menu_icon_margin.right;
    let toggle = if (!full && !trim_toggle) || any_toggles { column } else { 0.0 };
    let icon = if has_icons(entries) { column } else { 0.0 };
    let chevron = if any_children { 12.0 + 8.0 } else { 0.0 };
    let presenter = style.padding(d);
    // The presenter's padding (a `MenuFlyout`'s item margins) beside the rows.
    let sides = match (style.look.is_some(), style.menu_flyout) {
        (true, _) => (style.side_space(d) / 2.0, style.side_space(d) / 2.0),
        (false, true) => (FLYOUT_ITEM_MARGIN.0, FLYOUT_ITEM_MARGIN.0),
        (false, false) => (d.menu_padding.left, d.menu_padding.right),
    };
    // The 1px border on each side; nothing after the chevron column but the padding (a stray 2px here made the Quick
    // task menu's window 2-3 device pixels wider than the menu drawn in it, #1436).
    let width = menu_width(content, sides, 2.0 + padding + toggle + icon + 24.0 + chevron, scale);
    let height = 2.0 + presenter.top + presenter.bottom + 8.0 + entries.iter().map(|e| entry_height(e, style, d)).sum::<f32>();
    gpui::size(px(width), px(height))
}

/// A menu's width at `scale` from its text columns (`content`, each already rounded up to device pixels on its own, as
/// Avalonia lays each text out), the presenter's padding on each side (`sides`, each rounded to the nearest device
/// pixel, halves to even) and the rest of its frame and columns (`rest`), the whole rounded up to device pixels.
/// Measured on the C# Capture menu: 278 at 100% and 150% (417 device pixels), 349 device pixels at 125%, where its
/// widest text, "Screen recording (GIF)..." (149.61 in Inter 13, kerned), is 188 and each 6px side of the padding 8.
fn menu_width(content: f32, sides: (f32, f32), rest: f32, scale: f32) -> f32 {
    let r = |v: f32| crate::layout_round::round(v, scale);
    crate::layout_round::round_up(content + r(sides.0) + r(sides.1) + rest, scale)
}

/// How a look measures a line: shaped as the window shapes it (kerning included), which is how the reference measures
/// a `TextBlock`, in the window when there is one, else before it is drawn (a submenu's size).
fn look_text_width(text: &str, size: f32, family: &'static str, window: Option<&Window>, cx: &App) -> f32 {
    let font = crate::fonts::font(family);
    match window {
        Some(window) => crate::fonts::line_width(window.text_system(), text, &font, size),
        None => crate::fonts::Shaper::new(cx).width(text, &font, size),
    }
}

/// The widest input gesture of a menu in a look.
fn look_gesture_width(entries: &[FlyoutEntry], look: &MenuLook, window: Option<&Window>, cx: &App) -> f32 {
    entries
        .iter()
        .filter_map(|e| match e {
            FlyoutEntry::Item(i) => i.gesture.as_ref(),
            FlyoutEntry::Separator => None,
        })
        .map(|g| look_text_width(g, look.gesture_size, look.font_family, window, cx))
        .fold(0.0, f32::max)
}

/// Whether a menu in a look shows its check column (an item can be checked, or with
/// [`MenuLook::check_column_when_checked`] one is) and its icon column (an item has an icon and the look draws them).
fn look_columns(entries: &[FlyoutEntry], look: &MenuLook) -> (bool, bool) {
    let items = || entries.iter().filter_map(|e| match e {
        FlyoutEntry::Item(i) => Some(i),
        FlyoutEntry::Separator => None,
    });
    let toggles = if look.check_column_when_checked { items().any(|i| i.toggle.checked()) } else { items().any(|i| i.toggle != Toggle::None) };
    (toggles, look.icon_column > 0.0 && items().any(|i| !matches!(i.icon, EntryIcon::None)))
}

/// The widths of a menu's header column (its widest header) and of its gesture column after the gesture margin (its
/// widest gesture), each rounded up to device pixels at `scale` with the margin, as Avalonia's grid rounds each
/// column's desired size (#1323: the Photo editor's File menu at 300% was a pixel narrower than C#'s).
fn look_text_columns(entries: &[FlyoutEntry], look: &MenuLook, window: Option<&Window>, scale: f32, cx: &App) -> (f32, f32) {
    let round_up = |w: f32| crate::layout_round::round_up(w, scale);
    let header = entries
        .iter()
        .filter_map(|e| match e {
            FlyoutEntry::Item(i) => Some(look_text_width(&i.label, look.text_size, look.label_font_family.unwrap_or(look.font_family), window, cx)),
            FlyoutEntry::Separator => None,
        })
        .fold(0.0f32, f32::max);
    (round_up(header), round_up(look.gesture_margin + look_gesture_width(entries, look, window, cx)) - look.gesture_margin)
}

/// The size a menu takes in a look: border, padding, the check column when an item has a check mark, the header
/// column, the gesture margin and column ([`look_text_columns`]), and the chevron column when an item has a submenu.
fn measure_look(entries: &[FlyoutEntry], look: &MenuLook, window: Option<&Window>, scale: f32, cx: &App) -> gpui::Size<gpui::Pixels> {
    let any_children = entries.iter().any(|e| matches!(e, FlyoutEntry::Item(i) if i.children.is_some()));
    let (any_toggles, any_icons) = look_columns(entries, look);
    let (header, gesture) = look_text_columns(entries, look, window, scale, cx);
    let check = if any_toggles { look.check_column + look.check_gap } else { 0.0 };
    let icons = if any_icons { look.icon_column + look.icon_gap } else { 0.0 };
    let chevron = if any_children { look.chevron_column } else { 0.0 };
    let width = 2.0 * look.item_margin.0 + 2.0 + 2.0 * look.item_padding_x + check + icons + header + look.gesture_margin + gesture + look.trailing_space + chevron;
    let rows: f32 = entries.iter().map(|e| entry_height(e, Style { look: Some(LookSizes::of(look)), ..Style::default() }, &Theme::get(cx).density)).sum();
    gpui::size(px(crate::layout_round::round_up(width.max(look.min_width), scale)), px(2.0 + 2.0 * look.padding_y + 8.0 + rows))
}

/// The submenu arrow's size: the main window's menu buttons' chevron.
const SUBMENU_CHEVRON_SIZE: f32 = 14.0;
/// The submenu arrow's opacity at rest, as on the main window's menu buttons.
const SUBMENU_CHEVRON_OPACITY: f32 = 0.7;

/// How a submenu arrow is drawn ([`submenu_chevron`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum ChevronState {
    /// The accent icon colour at 70%, as the main window's menu buttons draw theirs.
    Rest,
    /// On the accent fill (its submenu open): the accent foreground.
    Lit,
    /// A disabled item's: its dimmed foreground.
    Disabled,
}

impl ChevronState {
    pub(crate) fn of(enabled: bool, lit: bool) -> Self {
        if !enabled {
            ChevronState::Disabled
        } else if lit {
            ChevronState::Lit
        } else {
            ChevronState::Rest
        }
    }

    /// The arrow's colour and opacity.
    pub(crate) fn paint(self, p: &Palette) -> (Rgba8, f32) {
        match self {
            ChevronState::Rest => (p.accent_icon, SUBMENU_CHEVRON_OPACITY),
            ChevronState::Lit => (p.accent_foreground, 1.0),
            ChevronState::Disabled => (disabled_foreground(p), 1.0),
        }
    }
}

/// The arrow of a menu item with a submenu, in every menu (the main window's menus and their submenus, the tray menu,
/// context menus): the main window's menu buttons' accent chevron, so they all match (a chosen difference from the
/// C# app's Fluent path in the base colour). At rest it takes the accent fill's foreground
/// while `hover_group` is hovered, when the row turns to the accent fill under the pointer. It is centred in its
/// column and may reach past it.
pub(crate) fn submenu_chevron(p: &Palette, state: ChevronState, hover_group: Option<SharedString>) -> AnyElement {
    let (color, opacity) = state.paint(p);
    let arrow = |color| icon(sharex_icons::app::CHEVRON_RIGHT, SUBMENU_CHEVRON_SIZE, color);
    let hover_group = hover_group.filter(|_| state == ChevronState::Rest);
    let rest = div().absolute().inset_0().opacity(opacity).when_some(hover_group.clone(), |d, g| d.group_hover(g, |s| s.invisible())).child(arrow(color));
    div()
        .flex_none()
        .relative()
        .size(px(SUBMENU_CHEVRON_SIZE))
        .child(rest)
        .when_some(hover_group, |d, g| d.child(div().absolute().inset_0().invisible().group_hover(g, |s| s.visible()).child(arrow(ChevronState::Lit.paint(p).0))))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_menu_is_as_wide_as_its_rounded_text_and_padding() {
        use crate::layout_round::round_up;
        // The C# Capture menu (#1089): its widest text 149.611 kerned, 6px of padding on each side, 116 of the rest.
        let width = |scale: f32| menu_width(round_up(149.611, scale), (6.0, 6.0), 116.0, scale) * scale;
        assert!((width(1.0) - 278.0).abs() < 1e-3, "{}", width(1.0));
        assert!((width(1.25) - 349.0).abs() < 1e-3, "{}", width(1.25));
        assert!((width(1.5) - 417.0).abs() < 1e-3, "{}", width(1.5));
        // Unkerned (150.276) it was a pixel wider at 100%.
        assert!((menu_width(round_up(150.276, 1.0), (6.0, 6.0), 116.0, 1.0) - 279.0).abs() < 1e-3);
    }

    use super::*;

    /// A window that shows `menu` at `at` until it closes, drawn past the window over the window-wide dismiss layer, the
    /// way the main window's menus are.
    struct Host {
        menu: Entity<FlyoutMenu>,
        at: gpui::Point<Pixels>,
        closed: Rc<std::cell::Cell<bool>>,
    }

    impl Render for Host {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            crate::border::set_scale(window);
            let open = !self.closed.get();
            let closed = self.closed.clone();
            div().size_full().when(open, |d| {
                d.child(crate::dismiss::layer(crate::dismiss::Kind::ContextMenu, 2, move |window, _| {
                    closed.set(true);
                    window.refresh();
                }))
                .child(
                    crate::dismiss::beyond(gpui::deferred(gpui::anchored().position(self.at).snap_to_window_with_margin(px(EDGE_MARGIN)).child(self.menu.clone())))
                        .with_priority(3),
                )
            })
        }
    }

    /// A menu opened near the bottom right of a small window opens past it onto the screen, where GPUI Fast can, with
    /// its top left at the pointer instead of pushed back into the window; its items past the window take a click, and
    /// a press the window doesn't see closes it.
    #[gpui::test]
    fn a_menu_near_the_edge_of_a_small_window_opens_past_it_and_closes_on_a_press_elsewhere(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::new(sharex_theme::ThemeKind::Dark)));
        let closed = Rc::new(std::cell::Cell::new(false));
        let ran: Rc<std::cell::Cell<Option<usize>>> = Rc::default();
        let (on_close, on_ran, host_closed) = (closed.clone(), ran.clone(), closed.clone());
        let window = cx.open_window(gpui::size(px(200.0), px(120.0)), move |_, cx| {
            let entries: Vec<FlyoutEntry> = (0..8)
                .map(|i| {
                    let ran = on_ran.clone();
                    FlyoutEntry::item(format!("Item {i}"), "", move |_| ran.set(Some(i)))
                })
                .collect();
            let menu = cx.new(|_| {
                FlyoutMenu::context("edge-menu", move |_| entries.clone(), move |window, _| {
                    on_close.set(true);
                    window.refresh();
                })
            });
            Host { menu, at: gpui::point(px(150.0), px(90.0)), closed: host_closed }
        });
        let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
        // The screen around the window, which starts 500px in from its left and top.
        cx.update(|window, _| window.simulate_popup_room(Some(Bounds::new(gpui::point(px(-500.0), px(-500.0)), gpui::size(px(1920.0), px(1080.0))))));
        let menu = window.update(&mut cx, |host, _, _| host.menu.clone()).unwrap();
        // GPUI Fast keeps what didn't change: the host is drawn again, twice, as the menu goes by the screen from the
        // frame after it learns it.
        let redraw = |cx: &mut gpui::VisualTestContext| {
            for _ in 0..2 {
                window.update(cx, |_, _, cx| cx.notify()).unwrap();
                cx.update(|window, cx| window.draw(cx).clear(cx));
                cx.run_until_parked();
            }
        };
        redraw(&mut cx);
        let bounds = cx.update(|_, cx| menu.read(cx).bounds.get()).expect("drawn");
        // Inside its 1px border, at the pointer rather than pushed into the window.
        assert_eq!(bounds.origin, gpui::point(px(151.0), px(91.0)), "at the pointer, not pushed into the window");
        assert!(bounds.bottom() > px(120.0) && bounds.right() > px(200.0), "past the window: {bounds:?}");
        assert!(cx.update(|_, cx| menu.read(cx).room.get()).is_some(), "it goes by the screen");
        // A click on an item below the window's bottom edge runs it: the press, outside the client area, is the menu's,
        // not a press on the title bar or elsewhere that closes it first.
        cx.simulate_click(gpui::point(px(180.0), px(140.0)), gpui::Modifiers::none());
        assert!(ran.get().is_some(), "the item past the window ran");
        // Open again: GPUI Fast's press nowhere in the window (another app, the desktop) reaches the menu's listener.
        closed.set(false);
        ran.set(None);
        redraw(&mut cx);
        cx.simulate_mouse_down(gpui::point(px(-1_000_000.0), px(-1_000_000.0)), gpui::MouseButton::Left, gpui::Modifiers::none());
        assert!(closed.get(), "a press outside the window closes the menu");
        assert_eq!(ran.get(), None);
    }

    #[test]
    fn a_menu_bar_menu_leaves_its_header_keys_while_the_header_has_the_keyboard() {
        // An item has the keyboard: the menu answers everything first.
        for key in [Key::Left, Key::Right, Key::Escape, Key::Down, Key::Home] {
            assert_eq!(bar_key(key, true), BarPress::Menu);
        }
        // The header has it (opened by a press): the arrows along the bar and Escape are the header's.
        assert_eq!(bar_key(Key::Left, false), BarPress::Header(BarKey::Left));
        assert_eq!(bar_key(Key::Right, false), BarPress::Header(BarKey::Right));
        assert_eq!(bar_key(Key::Home, false), BarPress::Header(BarKey::Home));
        assert_eq!(bar_key(Key::End, false), BarPress::Header(BarKey::End));
        assert_eq!(bar_key(Key::PageDown, false), BarPress::Header(BarKey::PageDown));
        assert_eq!(bar_key(Key::Escape, false), BarPress::Header(BarKey::Escape));
        // Down, Up and Enter on the header highlight the menu's first item.
        for key in [Key::Down, Key::Up, Key::Enter] {
            assert_eq!(bar_key(key, false), BarPress::First);
        }
        assert_eq!(bar_key(Key::Tab, false), BarPress::Menu);
    }

    #[test]
    fn menus_without_a_look_keep_their_sizes() {
        let d = sharex_theme::Density::default();
        let item = FlyoutEntry::item("Open", "", |_| {});
        let sep = FlyoutEntry::Separator;
        let compact = Style::default();
        let full = Style { full: true, ..Style::default() };
        let flyout = Style { full: true, menu_flyout: true, ..Style::default() };
        let plain = Style { plain_separators: true, ..Style::default() };
        assert_eq!(entry_height(&item, compact, &d), d.menu_item_height);
        assert_eq!(entry_height(&sep, compact, &d), d.menu_separator_margin.top + 1.0 + d.menu_separator_margin.bottom);
        assert_eq!((entry_height(&item, full, &d), entry_height(&sep, full, &d)), (34.0, 2.0));
        assert_eq!((entry_height(&item, flyout, &d), entry_height(&sep, flyout, &d)), (38.0, 9.0));
        assert_eq!(entry_height(&sep, plain, &d), 1.0);
        // A plain `ContextMenu` row in device pixels at 100%, 125% and 150%, as the C# hotkey task menu's (#1436).
        assert_eq!([1.0f32, 1.25, 1.5].map(|s| (full_item_height(s) * s * 1000.0).round() / 1000.0), [34.0, 42.0, 50.0]);
        assert_eq!((compact.padding(&d), compact.side_space(&d)), (d.menu_padding, d.menu_padding.left + d.menu_padding.right));
        assert_eq!((flyout.padding(&d), flyout.side_space(&d)), (sharex_theme::Thickness::all(0.0), 12.0));
        let p = Palette::dark();
        assert_eq!(chrome(false, 0, &p), Chrome { radius: 6.0, border: p.border });
        assert_eq!(chrome(true, 0, &p), Chrome { radius: PRESENTER_RADIUS, border: presenter_border(&p) });
        assert_eq!(PRESENTER_RADIUS, 5.0);
    }

    #[test]
    fn a_look_sets_the_rows_and_the_presenter() {
        let d = sharex_theme::Density::default();
        let look = Style { look: Some(LookSizes { padding_y: 4.0, item_height: 24.0, item_margin_y: 0.0, separator_margin_y: 3.0 }), ..Style::default() };
        assert_eq!(entry_height(&FlyoutEntry::item("New", "", |_| {}), look, &d), 24.0);
        assert_eq!(entry_height(&FlyoutEntry::Separator, look, &d), 7.0);
        assert_eq!((look.padding(&d), look.side_space(&d)), (sharex_theme::Thickness { left: 0.0, top: 4.0, right: 0.0, bottom: 4.0 }, 0.0));
        // A 24px item, 4px padding and 4px scroller margins inside a 1px border, as the reference's File menu.
        assert_eq!(device_height(&[FlyoutEntry::item("New", "", |_| {})], look, &d, 1.0), 2.0 + 8.0 + 8.0 + 24.0);
    }

    fn item(entry: FlyoutEntry) -> FlyoutItem {
        match entry {
            FlyoutEntry::Item(i) => i,
            FlyoutEntry::Separator => unreachable!(),
        }
    }

    #[test]
    fn menu_items_are_named_after_their_header_with_the_csharp_states() {
        // `Show cursor`: a check mark is Toggle, as Avalonia's `MenuItem` peer reports it.
        let check = item(FlyoutEntry::item("Show cursor", "", |_| {}).toggle(Toggle::CheckBox(true)));
        let a = item_a11y(&check, false, true);
        assert_eq!((a.control.role, a.control.name.as_deref(), a.control.toggled, a.control.expanded), (gpui::Role::MenuItem, Some("Show cursor"), Some(true), None));
        assert!(a.focused);
        // A radio dot is Toggle too ("Screenshot delay: 1s").
        let radio = item(FlyoutEntry::item("Screenshot delay: 1s", "", |_| {}).toggle(Toggle::Radio(false)));
        assert_eq!(item_a11y(&radio, false, false).control.toggled, Some(false));
        // A submenu is ExpandCollapse, expanded while it is open.
        let parent = item(FlyoutEntry::parent("Monitor", "", |_| Vec::new()));
        assert_eq!(item_a11y(&parent, false, false).control.expanded, Some(false));
        assert_eq!(item_a11y(&parent, true, false).control.expanded, Some(true));
        // The input gesture is the keyboard shortcut, named as this system names it (Cmd+U on macOS); the accent run
        // is part of the header.
        let plain = item(FlyoutEntry::item("Image uploader: Imgur", "", |_| {}).accent_text("Imgur").gesture("Ctrl+U"));
        let a = item_a11y(&plain, false, false);
        let shortcut = crate::keys::shortcut_text("Ctrl+U");
        assert_eq!((a.control.name.as_deref(), a.control.shortcut.as_deref(), a.control.toggled), (Some("Image uploader: Imgur"), Some(&*shortcut), None));
    }

    #[test]
    fn a_held_focus_goes_once_the_pointer_leaves_where_it_first_moved() {
        let at = |x: f32, y: f32| gpui::point(px(x), px(y));
        let mut hold = FocusHold::default();
        // The move Windows sends when the menu appears under the pointer, and the same place again, keep it.
        assert!(!hold.releases(at(147.0, 160.0)));
        assert!(!hold.releases(at(147.0, 160.0)));
        // A move anywhere else lets it go.
        assert!(hold.releases(at(148.0, 160.0)));
    }

    #[test]
    fn plain_separators_are_one_pixel_without_margins() {
        let d = sharex_theme::Density::default();
        let plain = Style { plain_separators: true, ..Style::default() };
        assert_eq!(entry_height(&FlyoutEntry::Separator, plain, &d), 1.0);
        assert_eq!(entry_height(&FlyoutEntry::Separator, Style::default(), &d), d.menu_separator_margin.top + 1.0 + d.menu_separator_margin.bottom);
        assert_eq!(entry_height(&FlyoutEntry::Separator, Style { full: true, ..plain }, &d), 2.0);
    }

    #[test]
    fn the_full_separators_margin_is_rounded_as_a_margin() {
        // A `ContextMenu` separator: the 1px line and its 1px bottom margin, 2 + 2 device pixels at 150% as Avalonia
        // rounds them (GPUI alone would give the margin 1), and 1 + 1 at 100%. The sums count what is drawn.
        let d = sharex_theme::Density::default();
        let full = Style { full: true, ..Style::default() };
        let device = |scale: f32| entry_height_with(&FlyoutEntry::Separator, full, &d, scale, &|v| crate::layout_round::device_px(v, scale));
        assert_eq!(device(1.0), 2.0);
        assert_eq!(device(1.25), 3.0);
        assert_eq!(device(1.5), 4.0);
        assert!((entry_height_with(&FlyoutEntry::Separator, full, &d, 1.5, &|v| v) * 1.5 - 4.0).abs() < 1e-4);
    }

    #[test]
    fn a_menu_flyout_spaces_its_rows_as_the_csharp_scroll_bar_menu() {
        // Measured on the C# scroll bar menu: 34px items 2px from the next row, 1px separators 4px from the items, and
        // the first item 7px in from the edge (the 1px border and the 6px margin, no padding).
        let d = sharex_theme::Density::default();
        let style = Style { full: true, plain_separators: false, menu_flyout: true, look: None };
        assert_eq!(entry_height(&FlyoutEntry::item("Top", "", |_| {}), style, &d), 38.0);
        assert_eq!(entry_height(&FlyoutEntry::Separator, style, &d), 9.0);
        assert_eq!(style.padding(&d), sharex_theme::Thickness::all(0.0));
        assert_eq!(style.side_space(&d), 12.0);
        // Seven items and three separators make the 303px menu: the 1px border and the 4px scroller margin at each end.
        assert_eq!(2.0 + 8.0 + 7.0 * 38.0 + 3.0 * 9.0, 303.0);
    }

    #[test]
    fn the_device_height_rounds_each_length_as_gpui_does() {
        let d = sharex_theme::Density::default();
        let entries = vec![FlyoutEntry::item("A", "", |_| {}), FlyoutEntry::Separator, FlyoutEntry::item("B", "", |_| {})];
        let style = Style { plain_separators: true, ..Style::default() };
        // At 100% it is the logical height.
        let logical = 2.0 + d.menu_padding.top + d.menu_padding.bottom + 8.0 + 2.0 * d.menu_item_height + 1.0;
        assert_eq!(device_height(&entries, style, &d, 1.0), logical);
        // At 150%, each length on its own, rounded toward zero; the 1px border is authored as Avalonia rounds a
        // `BorderThickness` (`scaled_border`: 1.5 to 2) and the separator's line rounded up as Avalonia rounds a size: 2.
        // So the sum of the rounded lengths differs from the rounded sum.
        let len = |v: f32| ((v * 1.5).abs() - 0.5).ceil();
        let expected = 2.0 * 2.0 + len(d.menu_padding.top) + len(d.menu_padding.bottom) + 2.0 * 6.0 + 2.0 * len(d.menu_item_height) + 2.0;
        assert_eq!(device_height(&entries, style, &d, 1.5), expected);
        assert_ne!(expected, (logical * 1.5).round());
    }

    #[test]
    fn a_menu_in_its_own_window_may_fill_it() {
        let menu = || FlyoutMenu::new("m", |_| Vec::new(), |_, _| {});
        // Drawn in a window, it keeps 4px from the top and the bottom; in a window sized to it, it doesn't scroll.
        assert_eq!(menu().max_height(px(326.0)), px(318.0));
        assert_eq!(menu().in_own_window().max_height(px(326.0)), px(326.0));
        // In the tray menu's window, which stands for the work area, it may reach both edges (#999).
        assert_eq!(menu().to_window_edges().max_height(px(1032.0)), px(1032.0));
    }

    #[test]
    fn a_menu_in_its_own_window_scrolls_exactly_when_its_device_pixels_overflow() {
        let d = sharex_theme::Density::default();
        let style = Style { plain_separators: true, ..Style::default() };
        let mut entries = Vec::new();
        for _ in 0..12 {
            entries.push(FlyoutEntry::item("A", "", |_| {}));
            entries.push(FlyoutEntry::Separator);
        }
        for scale in [1.0, 1.25, 1.5, 1.75] {
            let buttons = |viewport_dp: f32| {
                let (extent, area) = own_window_scroll_space(&entries, style, &d, scale, viewport_dp / scale);
                scroll::Buttons::new(0.0, extent, area, scroll::Buttons::default(), None)
            };
            // A window exactly the menu's device height shows no scroll buttons; one device pixel shorter, it does.
            let fit = device_height(&entries, style, &d, scale);
            assert_eq!(buttons(fit), scroll::Buttons::default(), "{scale}");
            assert!(buttons(fit - 1.0).shows(scroll::Dir::Down), "{scale}");
        }
    }

    #[test]
    fn menu_flyouts_and_submenus_have_the_fluent_presenter_frame() {
        for p in [Palette::dark(), Palette::light()] {
            // A `ContextMenu` itself: ShareX's style.
            let context = chrome(false, 0, &p);
            assert_eq!(context, Chrome { radius: 6.0, border: p.border });
            // A `MenuFlyout`, its submenus, and a `ContextMenu`'s submenus: `OverlayCornerRadius` 5, the transient
            // border as measured on screen.
            for (menu_flyout, depth) in [(true, 0), (true, 1), (false, 1), (false, 2)] {
                assert_eq!(chrome(menu_flyout, depth, &p), Chrome { radius: 5.0, border: presenter_border(&p) });
            }
        }
        assert_eq!(presenter_border(&Palette::dark()), Rgba8::rgb(0x1A1A1A));
        assert_eq!(presenter_border(&Palette::light()), Rgba8::rgb(0xD5D5D5));
    }

    #[test]
    fn a_checked_radio_item_draws_a_dot_and_a_check_box_item_a_check() {
        assert_eq!(Toggle::Radio(true).mark(), Mark::Dot);
        assert_eq!(Toggle::CheckBox(true).mark(), Mark::Check);
        assert_eq!(Toggle::Radio(false).mark(), Mark::None);
        assert_eq!(Toggle::CheckBox(false).mark(), Mark::None);
        assert_eq!(Toggle::None.mark(), Mark::None);
    }

    #[test]
    fn the_dot_is_the_accent_color_except_under_the_pointer_in_the_full_style() {
        for p in [Palette::dark(), Palette::light()] {
            let disabled = crate::controls::disabled_foreground(&p);
            assert_eq!(dot_colors(&p, false, true), (p.accent_icon, None));
            assert_eq!(dot_colors(&p, false, false), (disabled, None));
            assert_eq!(dot_colors(&p, true, true), (p.accent_icon, Some(p.accent_foreground)));
            assert_eq!(dot_colors(&p, true, false), (disabled, None));
        }
    }

    #[test]
    fn popup_extent_grows_for_open_submenus_and_rounds_up() {
        // Single menu without submenu.
        let single = popup_extent_with_child((0.0, 0.0), (180.4, 212.1), None);
        assert_eq!(single, (180.4, 212.1));
        // With an open submenu starting at row y=40, overlapping by SUBMENU_OVERLAP.
        let child_x = 180.4 - SUBMENU_OVERLAP;
        let child = popup_extent_with_child((child_x, 40.0), (150.0, 200.0), None);
        let combined = popup_extent_with_child((0.0, 0.0), (180.4, 212.1), Some(child));
        assert!((combined.0 - (180.4 + 150.0 - SUBMENU_OVERLAP)).abs() < 1e-4);
        assert!((combined.1 - 240.0).abs() < 1e-4);
        // A submenu shorter than the root leaves the height at the root's height.
        let short_child = popup_extent_with_child((child_x, 20.0), (120.0, 80.0), None);
        let combined_short = popup_extent_with_child((0.0, 0.0), (180.4, 212.1), Some(short_child));
        assert!((combined_short.1 - 212.1).abs() < 1e-4);
    }

    #[test]
    fn a_submenu_arrow_is_the_main_windows_accent_chevron() {
        use crate::flyout::ChevronState;
        for p in [Palette::dark(), Palette::light()] {
            // At rest as the main window's menu buttons draw theirs: the accent icon colour at 70%.
            assert_eq!(ChevronState::of(true, false).paint(&p), (p.accent_icon, 0.7));
            // On the accent fill, the accent foreground; disabled, the disabled foreground.
            assert_eq!(ChevronState::of(true, true).paint(&p), (p.accent_foreground, 1.0));
            assert_eq!(ChevronState::of(false, true).paint(&p), (crate::controls::disabled_foreground(&p), 1.0));
        }
    }
}
