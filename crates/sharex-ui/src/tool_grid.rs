//! The Tools grid (`MainWindow.BuildGridMenuContent`): the tools in categories, each an accent name at the left over its
//! tools in columns, with separators between the categories and an Edit button at the top right that switches to
//! choosing which tools are shown. It opens from Tools in the main window navigation (a `Flyout.tool-grid-flyout`) and
//! as the Tools submenu of the tray menu.
//!
//! Unlike C#, whose categories are centered headers over three columns, a fourth column and small headers keep the grid
//! short enough for small screens ([`MAX_COLUMNS`]); a screen too narrow for all the columns gets fewer. The Vivid icon
//! pack has a 32px multicolor picture for each tool, in taller buttons; the others have 16px icons.
//!
//! Sizes are the `tool_grid_*` values of `Theme::density`, which follow the Tool menus spacing slider. At the default
//! spacing: padding 10, 34px buttons (40px with pictures) with padding 8,4 and 8px between icon, label and badge, and
//! 14px names. All columns are as wide as the widest button.

use crate::border::ScaledBorder;
use crate::fonts::TextFont as _;
use crate::form::switch_pill;
use crate::scroll_bar::ScrollBarExt;
use crate::{hsla, icon, Theme};
use gpui::{
    div, prelude::FluentBuilder, px, App, Bounds, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels, Render,
    SharedString, StatefulInteractiveElement, Styled, Window,
};
use std::rc::Rc;

/// The most columns of tools; a narrow screen gets fewer.
const MAX_COLUMNS: usize = 4;
/// The columns in the spacing preview, which is in a settings page.
const PREVIEW_COLUMNS: usize = 2;
/// How far the grid keeps from the edges of its screen, both sides together.
const SCREEN_MARGIN: f32 = 8.0;
/// The Edit button (`Button.tool-grid-edit-button`): its height, side padding, icon and the gap after it.
const EDIT_HEIGHT: f32 = 22.0;
const EDIT_PADDING: f32 = 5.0;
const EDIT_ICON: f32 = 14.0;
const EDIT_GAP: f32 = 6.0;
/// The size of a tool's icon.
const ICON_SIZE: f32 = 16.0;
/// The size of a tool's picture in the Vivid pack: the grid it is drawn on, so its lines are sharp.
const PICTURE_SIZE: f32 = 32.0;
/// How much taller a button with a picture is, and the least it is.
const PICTURE_BUTTON_EXTRA: f32 = 6.0;
const PICTURE_BUTTON_MIN_HEIGHT: f32 = 34.0;

/// A tool of the grid.
#[derive(Clone)]
pub struct ToolEntry {
    /// The setting name of the tool in `HiddenTools`.
    pub id: &'static str,
    pub label: SharedString,
    /// The icon, in the grid and in a plain menu ([`as_menu`]).
    pub icon: &'static str,
    /// The picture the grid has instead in the Vivid pack (`sharex_icons::tools`).
    pub picture: &'static str,
    pub badge: Option<SharedString>,
    /// Not in `HiddenTools`.
    pub visible: bool,
    pub enabled: bool,
    pub action: Rc<dyn Fn(&mut App)>,
}

/// A category of tools (`MainMenuCategory`): its entries are sorted by label, as there.
#[derive(Clone)]
pub struct ToolCategory {
    pub header: SharedString,
    pub entries: Vec<ToolEntry>,
}

impl ToolCategory {
    pub fn new(header: impl Into<SharedString>, mut entries: Vec<ToolEntry>) -> Self {
        entries.sort_by_key(|e| e.label.to_lowercase());
        Self { header: header.into(), entries }
    }
}

/// Where the grid gets its tools, and how it shows or hides one (`SetToolVisibility`).
#[derive(Clone)]
pub struct ToolGridSource {
    pub categories: Rc<dyn Fn(&App) -> Vec<ToolCategory>>,
    pub set_visible: Rc<dyn Fn(&'static str, bool, &mut App)>,
}

pub struct ToolGrid {
    source: ToolGridSource,
    editing: bool,
    radius: f32,
    on_close: Rc<dyn Fn(&mut Window, &mut App)>,
    scroll: gpui::ScrollHandle,
    /// The widths measured with shaped text (kerning included) in the last frame.
    widths: std::cell::Cell<Option<Widths>>,
    /// The width of the window's screen in the last frame.
    screen_width: std::cell::Cell<Option<f32>>,
    /// The spacing preview: the categories alone (no Edit button), drawn only, so the pointer and the wheel go
    /// through it.
    preview: bool,
    /// Opened from a menu item (the tray menu's Tools): the `MenuItem`'s popup frame ([`ToolGrid::in_submenu`]).
    submenu: bool,
    /// Where the grid was in the window in the last frame, inside its border, and its frame's corner radius then.
    bounds: Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    radius_drawn: f32,
    /// The area the grid could take when it was last drawn past its window (`Window::beyond_window_area`), in window
    /// coordinates: the screen it is on, whose height it goes by instead of the window's. `None` in the window.
    room: Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
}

impl ToolGrid {
    /// `radius` is the corner radius of the frame: 8 for the navigation flyout (`FlyoutPresenter.tool-grid-flyout`).
    pub fn new(source: ToolGridSource, radius: f32, on_close: Rc<dyn Fn(&mut Window, &mut App)>) -> Self {
        Self {
            source,
            editing: false,
            radius,
            on_close,
            scroll: gpui::ScrollHandle::new(),
            widths: Default::default(),
            screen_width: Default::default(),
            preview: false,
            submenu: false,
            bounds: Default::default(),
            radius_drawn: 0.0,
            room: Default::default(),
        }
    }

    /// The grid as a menu item's submenu (`AddLazyGridSubmenu`): it is drawn in the `MenuItem`'s popup, so it has the
    /// submenu frame of [`crate::flyout::chrome`] rather than the navigation flyout's.
    pub(crate) fn in_submenu(mut self) -> Self {
        self.submenu = true;
        self
    }

    /// The frame: the submenu's, or the navigation flyout's (ShareX's border at `radius`). Neither casts a shadow: the
    /// C# `tool-grid-flyout` `FlyoutPresenter` has none (measured on screen, #567).
    fn frame(&self, p: &sharex_theme::Palette) -> crate::flyout::Chrome {
        if self.submenu {
            crate::flyout::chrome(false, 1, p)
        } else {
            crate::flyout::Chrome { radius: self.radius, border: p.border }
        }
    }

    /// The grid's frame as last drawn ([`crate::flyout::Panel`]), at `scale` device pixels a logical pixel.
    pub(crate) fn panel(&self, scale: f32) -> Option<crate::flyout::Panel> {
        self.bounds.get().map(|b| crate::flyout::Panel::around(b, scale, self.radius_drawn))
    }

    /// The grid as the spacing preview draws it: `MainWindow.PopulateGridMenuCategories` alone, without the Edit
    /// button, taking no pointer input and not scrolling.
    pub fn preview(mut self) -> Self {
        self.preview = true;
        self
    }

    /// The categories with the tools shown: all of them while editing, otherwise the visible ones.
    fn shown(&self, cx: &App) -> Vec<ToolCategory> {
        let editing = self.editing;
        (self.source.categories)(cx)
            .into_iter()
            .map(|c| ToolCategory { entries: c.entries.into_iter().filter(|e| editing || e.visible).collect(), ..c })
            .filter(|c| !c.entries.is_empty())
            .collect()
    }

    /// The columns of tools that fit the screen, no more than the largest category fills.
    fn columns(&self, categories: &[ToolCategory], widths: Widths, cx: &App) -> usize {
        if self.preview {
            return PREVIEW_COLUMNS;
        }
        let screen = self
            .room
            .get()
            .map(|room| f32::from(room.size.width))
            .or(self.screen_width.get())
            .or_else(|| cx.primary_display().map(|d| f32::from(d.bounds().size.width)));
        let padding = Theme::get(cx).density.tool_grid_padding;
        let fit = screen.map_or(MAX_COLUMNS, |w| columns_in(w - SCREEN_MARGIN - 2.0 - padding.left - padding.right, widths.column));
        fit.min(categories.iter().map(|c| c.entries.len()).max().unwrap_or(1)).max(1)
    }

    /// The grid's size with its frame.
    pub fn size(&self, cx: &App) -> gpui::Size<Pixels> {
        let categories = self.shown(cx);
        let widths = self
            .widths
            .get()
            .unwrap_or_else(|| Widths::measure(&categories, self.editing, !self.preview, |s, size, weight| char_width(s, size, weight, cx), cx));
        let columns = self.columns(&categories, widths, cx);
        let d = &Theme::get(cx).density;
        let mut height = 0.0;
        for (index, category) in categories.iter().enumerate() {
            if index > 0 {
                height += d.tool_grid_separator_margin.top + 1.0 + d.tool_grid_separator_margin.bottom;
            }
            height += d.tool_grid_header_margin.top + header_height(cx) + d.tool_grid_header_margin.bottom;
            height += category.entries.len().div_ceil(columns) as f32 * button_height(Theme::get(cx));
        }
        let width = widths.top.max(if categories.is_empty() { 0.0 } else { widths.column * columns as f32 });
        if !self.preview {
            height = height.max(EDIT_HEIGHT);
        }
        let padding = d.tool_grid_padding;
        gpui::size(px(width + 2.0 + padding.left + padding.right), px(height + 2.0 + padding.top + padding.bottom))
    }
}

/// How many columns `column` wide fit in `width`, from one to [`MAX_COLUMNS`].
fn columns_in(width: f32, column: f32) -> usize {
    if column <= 0.0 {
        return MAX_COLUMNS;
    }
    ((width / column).floor().max(1.0) as usize).min(MAX_COLUMNS)
}

/// Whether the grid shows the tools' pictures instead of their icons.
fn has_pictures(theme: &Theme) -> bool {
    theme.icon_pack == sharex_icons::IconPack::Vivid
}

fn icon_size(theme: &Theme) -> f32 {
    if has_pictures(theme) { PICTURE_SIZE } else { ICON_SIZE }
}

fn button_height(theme: &Theme) -> f32 {
    let height = theme.density.tool_grid_button_height;
    if has_pictures(theme) { (height + PICTURE_BUTTON_EXTRA).max(PICTURE_BUTTON_MIN_HEIGHT) } else { height }
}

fn header_height(cx: &App) -> f32 {
    let theme = Theme::get(cx);
    (theme.density.tool_grid_header_font_size * theme.line_height).ceil()
}

fn edit_label(editing: bool) -> &'static str {
    sharex_l10n::tr(if editing { sharex_l10n::main::MainMenuBuilder_FinishEditingTools } else { sharex_l10n::main::MainMenuBuilder_EditTools })
}

/// The widths the grid is laid out with.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Widths {
    /// The least the grid takes: the widest category name with its margins, and the Edit button beside it.
    top: f32,
    /// A column of tools.
    column: f32,
}

impl Widths {
    fn measure(categories: &[ToolCategory], editing: bool, edit_button: bool, width_of: impl Fn(&str, f32, FontWeight) -> f32, cx: &App) -> Self {
        let d = &Theme::get(cx).density;
        let margin = d.tool_grid_header_margin;
        let name = categories.iter().map(|c| margin.left + width_of(&c.header, d.tool_grid_header_font_size, FontWeight::NORMAL) + margin.right).fold(0.0, f32::max);
        let edit = if edit_button { 2.0 * EDIT_PADDING + EDIT_ICON + EDIT_GAP + width_of(edit_label(editing), 13.0, FontWeight::NORMAL) } else { 0.0 };
        Self { top: name + edit, column: column_width(categories, editing, width_of, cx) }
    }
}

/// A text's width before the grid is laid out: shaped as the window shapes it, rounded up to device pixels.
fn char_width(s: &str, size: f32, weight: FontWeight, cx: &App) -> f32 {
    let font = gpui::Font { weight, ..crate::fonts::font(Theme::get(cx).font_family) };
    crate::layout_round::round_up(crate::fonts::Shaper::new(cx).width(s, &font, size), crate::border::scale())
}

/// A text's shaped width (with kerning), rounded up to device pixels like Avalonia's layout rounding. Rounded down, the
/// widest name would not fit its own column and would be cut off with an ellipsis.
fn shaped_width(s: &str, size: f32, weight: FontWeight, window: &Window, cx: &App) -> f32 {
    let font = gpui::Font { weight, ..crate::fonts::font(Theme::get(cx).font_family) };
    crate::layout_round::round_up(crate::fonts::line_width(window.text_system(), s, &font, size), window.scale_factor())
}

/// The width of a column: the widest button (`UniformGrid` makes every cell as wide as its widest child). Each part is
/// rounded to device pixels on its own, as it is drawn, so at 125% the parts do not add up to more than the column.
fn column_width(categories: &[ToolCategory], editing: bool, width_of: impl Fn(&str, f32, FontWeight) -> f32, cx: &App) -> f32 {
    let d = &Theme::get(cx).density;
    let round = |value: f32| crate::layout_round::round(value, crate::border::scale());
    let spacing = round(d.tool_grid_item_spacing);
    let padding = round(d.tool_grid_button_padding.left) + round(d.tool_grid_button_padding.right);
    categories
        .iter()
        .flat_map(|c| c.entries.iter())
        .map(|e| {
            let badge = e.badge.as_ref().map(|b| spacing + 2.0 * round(6.0) + width_of(b, 10.0, FontWeight::SEMIBOLD)).unwrap_or(0.0);
            let switch = if editing { round(40.0) + round(2.0) } else { 0.0 };
            padding + switch + round(icon_size(Theme::get(cx))) + spacing + width_of(&e.label, 13.0, FontWeight::NORMAL) + badge
        })
        .fold(0.0f32, f32::max)
}

impl Render for ToolGrid {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let d = theme.density.clone();
        let frame = self.frame(&p);
        self.radius_drawn = frame.radius;
        let categories = self.shown(cx);
        let widths = Widths::measure(&categories, self.editing, !self.preview, |s, size, weight| shaped_width(s, size, weight, window, cx), cx);
        self.widths.set(Some(widths));
        self.screen_width.set(window.display(cx).map(|d| f32::from(d.bounds().size.width)));
        let columns = self.columns(&categories, widths, cx);
        let column = widths.column;
        let editing = self.editing;
        let hover = hsla(p.control_background_hover);

        let edit = (!self.preview).then(|| {
            crate::a11y::button(div().id("tool-grid-edit"), edit_label(editing))
                .absolute()
                .top_0()
                .right_0()
                .h(px(EDIT_HEIGHT))
                .px(px(EDIT_PADDING))
                .rounded(px(5.0))
                .flex()
                .items_center()
                .gap(px(EDIT_GAP))
                .whitespace_nowrap()
                .hover(move |s| s.bg(hover))
                .child(icon(if editing { sharex_icons::app::CHECK } else { sharex_icons::app::EDIT }, EDIT_ICON, p.accent_icon))
                .child(div().text_color(hsla(p.text)).child(edit_label(editing)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.editing = !this.editing;
                    cx.notify();
                }))
        });

        let mut content = div().flex().flex_col().min_w(px(widths.top)).when(!self.preview, |c| c.min_h(px(EDIT_HEIGHT)));
        let m = d.tool_grid_header_margin;
        let header_h = header_height(cx);
        for (index, category) in categories.into_iter().enumerate() {
            if index > 0 {
                let m = d.tool_grid_separator_margin;
                content = content.child(div().ml(px(m.left)).mr(px(m.right)).mt(px(m.top)).mb(px(m.bottom)).h(px(1.0)).bg(hsla(p.separator)));
            }
            content = content.child(
                div()
                    .ml(px(m.left))
                    .mr(px(m.right))
                    .mt(px(m.top))
                    .mb(px(m.bottom))
                    .h(px(header_h))
                    .whitespace_nowrap()
                    .text_size(px(d.tool_grid_header_font_size))
                    .text_color(hsla(p.accent_text))
                    .child(category.header.clone()),
            );
            let mut grid = div().flex().flex_wrap().w(px(column * columns as f32));
            for (n, entry) in category.entries.into_iter().enumerate() {
                let fg = p.text;
                // A `Button` named after the tool; while editing, a `ToggleButton` (a Button with Toggle) that is on
                // while the tool is shown.
                let a11y = crate::a11y::ControlA11y::button(entry.label.clone());
                let a11y = if editing { a11y.toggled(entry.visible) } else { a11y };
                let mut cell = a11y
                    .apply(div().id(SharedString::from(format!("tool-{index}-{n}"))))
                    .w(px(column))
                    .h(px(button_height(&theme)))
                    .map(|c| crate::flyout::thickness_padding(c, d.tool_grid_button_padding))
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .when(entry.enabled || editing, |d| d.hover(move |s| s.bg(hover)))
                    .when(!entry.enabled && !editing, |d| d.opacity(0.35));
                if editing {
                    cell = cell.child(div().mr(px(2.0)).child(switch_pill(entry.visible, true, &p)));
                }
                cell = cell
                    .child(div().flex_none().mr(px(d.tool_grid_item_spacing)).child(if has_pictures(&theme) { icon(entry.picture, PICTURE_SIZE, sharex_theme::Rgba8::WHITE) } else { icon(entry.icon, ICON_SIZE, p.accent_icon) }))
                    .child(div().debug_selector(|| "tool-name".into()).min_w_0().flex_shrink(1.0).whitespace_nowrap().overflow_hidden().text_ellipsis().text_color(hsla(fg)).child(entry.label.clone()))
                    .children(entry.badge.clone().map(|b| {
                        div()
                            .flex_none()
                            .ml(px(d.tool_grid_item_spacing))
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded_full()
                            .bg(crate::accent_gradient(&p))
                            .text_size(px(10.0))
                            // Avalonia rounds the line up to whole pixels: 14px for 10px Segoe UI.
                            .line_height(px((10.0 * theme.line_height).ceil()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hsla(p.accent_foreground))
                            .child(b)
                    }));
                if editing {
                    let set_visible = self.source.set_visible.clone();
                    let (id, visible) = (entry.id, entry.visible);
                    cell = cell.on_click(cx.listener(move |_, _, _, cx| {
                        set_visible(id, !visible, cx);
                        cx.notify();
                    }));
                } else if entry.enabled {
                    let action = entry.action.clone();
                    let on_close = self.on_close.clone();
                    cell = cell.on_click(move |_, window, cx| {
                        on_close(window, cx);
                        action(cx);
                    });
                }
                grid = grid.child(cell);
            }
            content = content.child(grid);
        }

        div()
            .id("tool-grid")
            .when(!self.preview, |d| d.occlude())
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            // The labels inside the grid's buttons are drawn Regular (measured on the reference).
            .font_weight(FontWeight::NORMAL)
            .bg(hsla(p.background_menu))
            .scaled_border(1.0)
            .border_color(hsla(frame.border))
            .rounded(px(frame.radius))
            .map(|g| crate::flyout::thickness_padding(g, d.tool_grid_padding))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child({
                let (store, room) = (self.bounds.clone(), self.room.clone());
                let view = cx.entity().downgrade();
                gpui::canvas(
                    move |bounds, window, cx| {
                        store.set(Some(bounds));
                        // Drawn past the window, the grid goes by the screen; a change draws it again.
                        let area = crate::dismiss::beyond_window_area(window);
                        if room.replace(area) != area {
                            cx.defer(move |cx| {
                                let _ = view.update(cx, |_, cx| cx.notify());
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
            })
            // Taller than the room it has, the window or, drawn past it, the screen, it scrolls (keeping 4px from the
            // edges).
            .max_h(self.room.get().map_or(window.viewport_size().height, |room| room.size.height) - px(8.0))
            .flex()
            .flex_col()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("tool-grid-scroll")
                            .flex_1()
                            .min_h_0()
                            .when(!self.preview, |d| d.overflow_y_scroll())
                            .track_scroll(&self.scroll)
                            .child(div().relative().child(content).children(edit))
                            .vertical_scroll_bar(&self.scroll, cx),
                    ),
            )
    }
}

/// The tools as a plain menu, one section per category (for native menus that cannot show the grid).
pub fn as_menu(source: &ToolGridSource, cx: &App) -> Vec<crate::flyout::FlyoutEntry> {
    let mut items = Vec::new();
    for category in (source.categories)(cx) {
        let entries: Vec<ToolEntry> = category.entries.into_iter().filter(|e| e.visible).collect();
        if entries.is_empty() {
            continue;
        }
        if !items.is_empty() {
            items.push(crate::flyout::FlyoutEntry::Separator);
        }
        for e in entries {
            let action = e.action.clone();
            let mut item = crate::flyout::FlyoutEntry::item(e.label, e.icon, move |cx| action(cx)).enabled(e.enabled);
            if let Some(b) = e.badge {
                item = item.badge(b);
            }
            items.push(item);
        }
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext as _;

    /// A window that shows `grid` at its top left, drawn past the window the way the main window's Tools flyout is.
    struct Host {
        grid: gpui::Entity<ToolGrid>,
    }

    impl Render for Host {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            crate::border::set_scale(window);
            div().size_full().child(
                crate::dismiss::beyond(gpui::deferred(gpui::anchored().position(gpui::point(px(10.0), px(10.0))).child(self.grid.clone())))
                    .with_priority(3),
            )
        }
    }

    /// The Tools grid taller than its window, drawn past it, takes the screen's height instead of scrolling in the
    /// window's.
    #[gpui::test]
    fn a_grid_taller_than_its_window_is_shown_whole_on_the_screen(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::new(sharex_theme::ThemeKind::Dark)));
        let tool = |i: usize| ToolEntry {
            id: "tool",
            label: format!("Tool {i}").into(),
            icon: "",
            picture: "",
            badge: None,
            visible: true,
            enabled: true,
            action: Rc::new(|_: &mut App| {}),
        };
        let categories = Rc::new(move |_: &App| (0..4).map(|c| ToolCategory::new(format!("Category {c}"), (0..9).map(tool).collect())).collect());
        let source = ToolGridSource { categories, set_visible: Rc::new(|_, _, _| {}) };
        let window = cx.open_window(gpui::size(px(400.0), px(150.0)), move |_, cx| Host {
            grid: cx.new(|_| ToolGrid::new(source, 8.0, Rc::new(|_: &mut Window, _: &mut App| {}))),
        });
        let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
        cx.update(|window, _| window.simulate_popup_room(Some(Bounds::new(gpui::point(px(-500.0), px(-500.0)), gpui::size(px(1920.0), px(1080.0))))));
        let grid = window.update(&mut cx, |host, _, _| host.grid.clone()).unwrap();
        // GPUI Fast keeps what didn't change: drawn again, twice, as the grid goes by the screen from the frame after
        // it learns it.
        for _ in 0..2 {
            window.update(&mut cx, |_, _, cx| cx.notify()).unwrap();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
        }
        let bounds = cx.update(|_, cx| grid.read(cx).bounds.get()).expect("drawn");
        assert!(bounds.size.height > px(150.0), "taller than the window, not cut to it: {bounds:?}");
        let scroll = cx.update(|_, cx| grid.read(cx).scroll.clone());
        assert_eq!(scroll.max_offset().y, px(0.0), "nothing to scroll");
    }

    #[test]
    fn a_narrow_screen_gets_fewer_columns() {
        assert_eq!(columns_in(1900.0, 205.0), MAX_COLUMNS);
        assert_eq!(columns_in(820.0, 205.0), 4);
        assert_eq!(columns_in(819.0, 205.0), 3);
        assert_eq!(columns_in(100.0, 205.0), 1);
        assert_eq!(columns_in(-50.0, 205.0), 1);
    }

    /// The size a tray menu makes room for before the grid is drawn is the size it is drawn at: whole, on a screen with
    /// room for fewer columns, with one narrow column, and with no tools (the Edit button alone).
    #[gpui::test]
    fn the_grid_is_drawn_at_the_size_it_reports(cx: &mut gpui::TestAppContext) {
        let cases = [(sharex_icons::IconPack::Modern, 340.0), (sharex_icons::IconPack::Vivid, 380.0)].into_iter().flat_map(|(pack, narrow)| {
            [(vec![6usize, 14, 5], 1920.0, 4usize), (vec![6, 14, 5], narrow, 3), (vec![9, 2], 1920.0, 4), (vec![2, 1], 1920.0, 2), (vec![1], 1920.0, 1), (vec![], 1920.0, 1)].map(|case| (pack, case))
        });
        for (pack, (counts, screen, columns)) in cases {
            cx.update(|cx| cx.set_global(Theme { icon_pack: pack, ..Theme::new(sharex_theme::ThemeKind::Dark) }));
            let tool = |i: usize| ToolEntry {
                id: "tool",
                label: format!("Tool {i}").into(),
                icon: "",
                picture: "",
                badge: None,
                visible: true,
                enabled: true,
                action: Rc::new(|_: &mut App| {}),
            };
            let shown = counts.clone();
            let categories = Rc::new(move |_: &App| shown.iter().map(|n| ToolCategory::new("Category", (0..*n).map(tool).collect())).collect());
            let source = ToolGridSource { categories, set_visible: Rc::new(|_, _, _| {}) };
            let window = cx.open_window(gpui::size(px(400.0), px(150.0)), move |_, cx| Host {
                grid: cx.new(|_| ToolGrid::new(source, 8.0, Rc::new(|_: &mut Window, _: &mut App| {}))),
            });
            let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
            cx.update(|window, _| window.simulate_popup_room(Some(Bounds::new(gpui::point(px(-10.0), px(-10.0)), gpui::size(px(screen), px(1080.0))))));
            let grid = window.update(&mut cx, |host, _, _| host.grid.clone()).unwrap();
            for _ in 0..2 {
                window.update(&mut cx, |_, _, cx| cx.notify()).unwrap();
                cx.update(|window, cx| window.draw(cx).clear(cx));
                cx.run_until_parked();
            }
            cx.update(|_, cx| {
                let grid = grid.read(cx);
                let (drawn, size) = (grid.bounds.get().expect("drawn").size, grid.size(cx));
                // The bounds are inside the 1px border.
                assert_eq!((drawn.width + px(2.0), drawn.height + px(2.0)), (size.width, size.height), "{pack:?}: {counts:?} on {screen}");
                assert_eq!(grid.columns(&grid.shown(cx), grid.widths.get().unwrap(), cx), columns, "{pack:?}: {counts:?} on {screen}");
            });
        }
    }

    /// The widest name, which the columns are sized by, fits its button at every scale, so it is not cut off with an
    /// ellipsis ("Remote storage browse...").
    #[gpui::test]
    fn the_widest_name_is_shown_whole(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::new(sharex_theme::ThemeKind::Dark)));
        let shown = Rc::new(std::cell::RefCell::new((SharedString::default(), None::<SharedString>)));
        let tool = shown.clone();
        let categories = Rc::new(move |_: &App| {
            let (label, badge) = tool.borrow().clone();
            let entry = ToolEntry { id: "tool", label, icon: "", picture: "", badge, visible: true, enabled: true, action: Rc::new(|_: &mut App| {}) };
            vec![ToolCategory::new("", vec![entry])]
        });
        let source = ToolGridSource { categories, set_visible: Rc::new(|_, _, _| {}) };
        let window = cx.open_window(gpui::size(px(800.0), px(400.0)), move |_, cx| Host {
            grid: cx.new(|_| ToolGrid::new(source, 8.0, Rc::new(|_: &mut Window, _: &mut App| {}))),
        });
        let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
        for pack in [sharex_icons::IconPack::Modern, sharex_icons::IconPack::Vivid] {
            cx.update(|_, cx| cx.set_global(Theme { icon_pack: pack, ..Theme::new(sharex_theme::ThemeKind::Dark) }));
            for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
                cx.simulate_scale_factor_change(scale);
                for (length, badge) in (1..=20).flat_map(|n| [(n, None), (n, Some("New".into()))]) {
                    let label = SharedString::from("m".repeat(length));
                    *shown.borrow_mut() = (label.clone(), badge.clone());
                    window.update(&mut cx, |host, _, cx| host.grid.update(cx, |_, cx| cx.notify())).unwrap();
                    cx.update(|window, cx| window.draw(cx).clear(cx));
                    cx.run_until_parked();
                    let room = f32::from(cx.debug_bounds("tool-name").expect("drawn").size.width);
                    let text = cx.update(|window, cx| {
                        let font = crate::fonts::font(Theme::get(cx).font_family);
                        crate::fonts::line_width(window.text_system(), &label, &font, 13.0)
                    });
                    assert!(room + 1e-3 >= text, "{pack:?} at {scale}, {length} letters, badge {badge:?}: {text} in {room}");
                }
            }
        }
    }

    #[test]
    fn the_grid_in_a_menu_item_has_the_submenu_frame() {
        let source = ToolGridSource { categories: Rc::new(|_: &App| Vec::new()), set_visible: Rc::new(|_, _, _| {}) };
        let grid = || ToolGrid::new(source.clone(), 8.0, Rc::new(|_: &mut Window, _: &mut App| {}));
        for p in [sharex_theme::Palette::dark(), sharex_theme::Palette::light()] {
            // The navigation flyout keeps ShareX's `tool-grid-flyout` frame; in a menu item it is the submenu's.
            let nav = grid().frame(&p);
            assert_eq!(nav, crate::flyout::Chrome { radius: 8.0, border: p.border });
            assert_eq!(grid().in_submenu().frame(&p), crate::flyout::chrome(false, 1, &p));
        }
    }
}
