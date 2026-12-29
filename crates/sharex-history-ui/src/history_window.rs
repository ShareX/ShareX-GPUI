//! The History window (`HistoryWindow.axaml`): a toolbar (search, Advanced, Favorites, Stats, Import, Settings),
//! the item list with configurable columns, and the preview pane (with the advanced filters above it).

use sharex_ui::border::DockedTopToolbar as _;
use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::columns::{ColumnLayout, HistoryColumn, MIN_COLUMN_WIDTH};
use crate::dialogs::Modal;
use crate::widgets::{by_value, checkered, combo, empty_state, toolbar_button, watermark};
use crate::{file_exists, is_image, HistoryServices, StopOnDrop};
use chrono::{Datelike, Local, NaiveDate};
use gpui::component::input::{InputEvent, InputState};
use gpui::{
    div, prelude::FluentBuilder, px, uniform_list, AnyElement, AnyWindowHandle, App, AppContext, Context, DispatchPhase, Entity, FocusHandle,
    Focusable, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    ParentElement, Pixels, Point, Render, RenderImage, ScrollHandle, ScrollStrategy, SharedString, StatefulInteractiveElement, Styled, StyledImage, Subscription,
    Task, UniformListScrollHandle, Window,
};
use sharex_core::settings::{HistorySettings, ImageHistorySettings};
use sharex_history::{History, HistoryFilter, HistoryItem};
use sharex_icons::app as i;
use sharex_l10n::{history as s, tr};
use sharex_ui::dismiss::Kind as DismissKind;
use sharex_ui::flyout::{dismiss_layer, FlyoutEntry, FlyoutMenu, Toggle};
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::date_picker::{self, Field, Ymd};
use sharex_ui::{auto_complete, edit_combo};
use sharex_ui::{accent_gradient, hsla, icon, Theme};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use sharex_ui::text_undo::SetText as _;

const ROW_HEIGHT: f32 = 34.0;
/// The window's content margin (`Margin="10,0,10,10"`) and the gap between the list and the preview.
const MARGIN: f32 = 10.0;
const MIN_LIST_WIDTH: f32 = 300.0;
const MIN_PREVIEW_WIDTH: f32 = 200.0;
/// The list's and the preview's least heights when the preview is below the list (D246).
const MIN_LIST_HEIGHT: f32 = 150.0;
const DEFAULT_LIST_HEIGHT: f32 = 360.0;
/// The toolbar row's height with the gap under it, for the list's greatest height when the preview is below it.
const TOOLBAR_ROW: f32 = 60.0;
const MIN_PREVIEW_HEIGHT: f32 = 150.0;

pub(crate) struct Advanced {
    pub filename: Entity<InputState>,
    pub url: Entity<InputState>,
    pub filter_type: bool,
    pub kind: Option<String>,
    pub filter_host: bool,
    pub host: Entity<InputState>,
    pub filter_date: bool,
    pub from: NaiveDate,
    pub to: NaiveDate,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Popup {
    Type,
    Host,
    Date { to: bool },
    Search,
}

enum Drag {
    Column { column: HistoryColumn, start_x: f32, start_width: f32 },
    Splitter { start_x: f32, start_width: f32 },
    /// The splitter between the list and the preview below it (D246).
    SplitterBelow { start_y: f32, start_height: f32 },
}

#[derive(Default)]
struct Preview {
    id: Option<i64>,
    image: Option<(Arc<RenderImage>, u32, u32)>,
    loading: Option<Task<()>>,
    /// Stops the download of a remote image.
    cancel: Option<StopOnDrop>,
}

pub struct HistoryView {
    pub(crate) db_path: PathBuf,
    pub(crate) settings: Common,
    /// The settings of the window kind; `settings` holds the shared ones while the window is open.
    pub(crate) kind: WindowSettings,
    /// The thumbnail grid of the Image history window.
    pub(crate) grid: Option<crate::image_grid::Grid>,
    /// The window's normal placement and maximized state as last sampled, where they are sampled (X11).
    pub(crate) placement: sharex_ui::window_place::TrackedPlacement,
    /// The toolbar's children's widths, for its `ColumnSpacing="6"` (#1087).
    toolbar_widths: sharex_ui::layout_round::Measured,
    on_save: Rc<dyn Fn(WindowSettings, &mut App)>,
    pub(crate) services: HistoryServices,
    pub(crate) window_handle: AnyWindowHandle,
    pub(crate) focus: FocusHandle,
    /// The list's (or the grid's) own focus: a `ListBox`, one tab stop whose arrow keys move the cursor.
    pub(crate) list_focus: FocusHandle,

    /// Every item, newest first; shared with the work done on them in the background.
    pub(crate) items: Arc<Vec<HistoryItem>>,
    /// The indexes in `items` of the items that pass the filter.
    pub(crate) filtered: Vec<usize>,
    pub(crate) loaded: bool,
    types: Vec<String>,
    hosts: Vec<String>,
    process_names: Vec<String>,
    /// The ids of the selected items.
    pub(crate) selection: BTreeSet<i64>,
    /// The row that has the keyboard focus, and the row where a Shift selection starts.
    pub(crate) cursor: Option<usize>,
    pub(crate) anchor: Option<usize>,

    columns: ColumnLayout,
    list_width: f32,
    /// Whether the preview is below the list instead of beside it, and the list's height then (D246).
    pub(crate) preview_below: bool,
    list_height: f32,
    pub(crate) scroll: UniformListScrollHandle,

    pub(crate) search: Entity<InputState>,
    /// The text typed into the search box, which the suggestions are for (`AutoCompleteBox.SearchText`); a
    /// suggestion picked with the arrow keys shows in the box without changing it.
    search_term: String,
    /// The suggestion selected with the arrow keys.
    search_selected: Option<usize>,
    search_scroll: ScrollHandle,
    /// The date pickers' part order and month names, from the region's format.
    date_order: [Field; 3],
    month_names: Rc<[SharedString; 12]>,
    pub(crate) advanced_visible: bool,
    pub(crate) adv: Advanced,
    pub(crate) popup: Option<Popup>,
    /// The width of the Host combo's column, which holds the combo to it; its list is at least as wide as the combo
    /// (`MinWidth="{Binding Bounds.Width}"`).
    host_box_width: Rc<std::cell::Cell<f32>>,
    pub(crate) menu: Option<(Point<Pixels>, Entity<FlyoutMenu>)>,
    pub(crate) modal: Option<Modal>,
    preview: Preview,
    pub(crate) stale_images: Vec<Arc<RenderImage>>,
    pub(crate) scale_factor: f32,
    drag: Option<Drag>,
    /// A press on a row or card that may become a drag of the selected files out of the window (HI-04).
    pub(crate) file_drag: sharex_ui::file_drag::Gesture,
    /// The row (Image history: the card) under the pointer and the one a left press is held on, by row or card index as
    /// the elements' ids are (#697, #745); set at each render.
    pub(crate) pointer: Option<gpui::Entity<sharex_ui::list_item::ListPointer>>,
    pub(crate) filter_task: Option<Task<()>>,
    /// The reload under way.
    load_task: Option<Task<()>>,
    suppress_filter: bool,
    title: String,
    _subscriptions: Vec<Subscription>,
}

/// The settings of the History or Image history window.
#[derive(Clone, Debug)]
pub enum WindowSettings {
    History(HistorySettings),
    Images(ImageHistorySettings),
}

/// The settings both windows have.
#[derive(Clone, Debug, Default)]
pub(crate) struct Common {
    pub remember_window_state: bool,
    pub window_state: sharex_core::settings::WindowState,
    pub remember_search_text: bool,
    pub search_text: String,
    pub favorites: bool,
}

impl WindowSettings {
    fn common(&self) -> Common {
        match self {
            Self::History(s) => Common {
                remember_window_state: s.remember_window_state,
                window_state: s.window_state.clone(),
                remember_search_text: s.remember_search_text,
                search_text: s.search_text.clone(),
                favorites: s.favorites,
            },
            Self::Images(s) => Common {
                remember_window_state: s.remember_window_state,
                window_state: s.window_state.clone(),
                remember_search_text: s.remember_search_text,
                search_text: s.search_text.clone(),
                favorites: s.favorites,
            },
        }
    }

    fn with_common(mut self, c: &Common) -> Self {
        macro_rules! apply {
            ($s:expr) => {{
                $s.remember_window_state = c.remember_window_state;
                $s.window_state = c.window_state.clone();
                $s.remember_search_text = c.remember_search_text;
                $s.search_text = c.search_text.clone();
                $s.favorites = c.favorites;
            }};
        }
        match &mut self {
            Self::History(s) => apply!(s),
            Self::Images(s) => apply!(s),
        }
        self
    }
}

/// Opens the History window (`HistoryIntegration.ShowHistoryWindow`). `on_save` receives the window settings
/// when they change and when the window closes.
pub fn open_history_window(
    db_path: PathBuf,
    settings: HistorySettings,
    services: HistoryServices,
    on_save: impl Fn(HistorySettings, &mut App) + 'static,
    cx: &mut App,
) -> gpui::Task<anyhow::Result<gpui::WindowHandle<HistoryView>>> {
    open_window(db_path, WindowSettings::History(settings), services, Rc::new(move |s, cx| if let WindowSettings::History(s) = s { on_save(s, cx) }), cx)
}

/// Opens the Image history window (`HistoryIntegration.ShowImageHistoryWindow`).
pub fn open_image_history_window(
    db_path: PathBuf,
    settings: ImageHistorySettings,
    services: HistoryServices,
    on_save: impl Fn(ImageHistorySettings, &mut App) + 'static,
    cx: &mut App,
) -> gpui::Task<anyhow::Result<gpui::WindowHandle<HistoryView>>> {
    open_window(db_path, WindowSettings::Images(settings), services, Rc::new(move |s, cx| if let WindowSettings::Images(s) = s { on_save(s, cx) }), cx)
}

/// Hands the settings of the open history windows to the application, as each does when it closes: for its exit, which
/// closes the windows without asking them.
pub fn save_open_settings(cx: &mut App) {
    for window in cx.windows() {
        if let Some(history) = window.downcast::<HistoryView>() {
            let _ = history.update(cx, |v, window, cx| v.save_settings(window, cx));
        }
    }
}

fn open_window(
    db_path: PathBuf,
    settings: WindowSettings,
    services: HistoryServices,
    on_save: Rc<dyn Fn(WindowSettings, &mut App)>,
    cx: &mut App,
) -> gpui::Task<anyhow::Result<gpui::WindowHandle<HistoryView>>> {
    let images = matches!(settings, WindowSettings::Images(_));
    let (default_size, min_size, title) = if images {
        (gpui::size(px(1100.0), px(720.0)), gpui::size(px(720.0), px(500.0)), tr(s::HistoryWindows_ShareX_Image_History))
    } else {
        (gpui::size(px(1300.0), px(700.0)), gpui::size(px(850.0), px(560.0)), tr(s::HistoryWindows_ShareX_History))
    };
    let common = settings.common();
    let ws = &common.window_state;
    let remember = common.remember_window_state;
    // `ApplySavedWindowState`: the remembered size, and the remembered position where it is on a screen
    // (`WindowStartupLocation.Manual`, put there before the map on X11), else centred (`CenterScreen`).
    let size = if remember && ws.size.width > 0 && ws.size.height > 0 { gpui::size(px(ws.size.width as f32), px(ws.size.height as f32)) } else { default_size };
    let centered = sharex_ui::window_place::centered(None, size, cx);
    let saved = if remember { sharex_ui::window_place::at_saved_location((ws.location.x, ws.location.y), centered.size, cx) } else { None };
    let bounds = saved.unwrap_or(centered);
    let opens_maximized = remember && ws.is_maximized;
    let window_bounds = if opens_maximized {
        sharex_ui::window_place::maximized(bounds)
    } else {
        gpui::WindowBounds::Windowed(bounds)
    };
    let title = SharedString::from(title);
    let options = gpui::WindowOptions {
        window_bounds: Some(window_bounds),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(min_size),
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        let view = cx.new(|cx| HistoryView::new(db_path, settings, services, on_save, window, cx));
        // `OnResized` and `OnPositionChanged` keep the normal placement where only sampling it gives it (X11), each on
        // the next frame, as a maximize can move the window before its state says so. A window opening maximized isn't
        // sampled as it opens: the window manager may have maximized it before that is read.
        view.update(cx, |v, cx| {
            v.placement = sharex_ui::window_place::TrackedPlacement::opening(opens_maximized);
            if sharex_ui::native::wm_places_windows(window) {
                // Only while the window remembers its state (`SaveNormalWindowSize` returns early otherwise).
                if !opens_maximized && v.settings.remember_window_state {
                    v.placement.sample(window);
                }
                cx.observe_window_bounds(window, |_, window, cx| {
                    cx.on_next_frame(window, |v: &mut HistoryView, window, _| {
                        if v.settings.remember_window_state {
                            v.placement.sample(window);
                        }
                    })
                })
                .detach();
            }
        });
        let v = view.clone();
        window.on_window_should_close(cx, move |window, cx| {
            v.update(cx, |v, cx| v.save_settings(window, cx));
            true
        });
        if images {
            // `ImageHistoryWindow.OnOpened` focuses the search box, whose `AutoCompleteBox.OnGotFocus` selects its
            // text.
            let search = view.read(cx).search.clone();
            search.update(cx, |s, cx| {
                s.focus(window, cx);
                s.select_all(window, cx);
            });
        } else {
            // `HistoryWindow.OnOpened` focuses the window itself, so the search box waits for Tab or a click.
            let focus = view.read(cx).focus.clone();
            window.focus(&focus, cx);
        }
        view
    })
}

impl HistoryView {
    fn new(
        db_path: PathBuf,
        kind: WindowSettings,
        services: HistoryServices,
        on_save: Rc<dyn Fn(WindowSettings, &mut App)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = kind.common();
        let search_text = if settings.remember_search_text { settings.search_text.clone() } else { String::new() };
        let search = cx.new(|cx| InputState::new(window, cx).default_value(search_text.clone()));
        let input = |window: &mut Window, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx));
        let today = Local::now().date_naive();
        let adv = Advanced {
            filename: input(window, cx),
            url: input(window, cx),
            filter_type: false,
            kind: None,
            filter_host: false,
            host: input(window, cx),
            filter_date: false,
            from: today,
            to: today,
        };
        let mut subs = vec![cx.subscribe(&search, |this: &mut Self, state, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                if this.settings.remember_search_text {
                    this.settings.search_text = state.read(cx).value().to_string();
                }
                this.search_term = state.read(cx).value().to_string();
                this.search_selected = None;
                if this.search_suggestions().is_empty() {
                    this.popup = None;
                } else {
                    this.open_search();
                }
                this.schedule_filter(cx);
            }
        })];
        for state in [&adv.filename, &adv.url, &adv.host] {
            subs.push(cx.subscribe(state, |this: &mut Self, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    this.schedule_filter(cx);
                }
            }));
        }
        let (columns, list_width, preview_below, list_height) = match &kind {
            WindowSettings::History(h) => (
                ColumnLayout::load(h.columns.as_deref()),
                if h.remember_window_state { h.history_list_width.max(500.0) as f32 } else { 720.0 },
                h.preview_below_list,
                if h.remember_window_state && h.history_list_height > 0.0 { (h.history_list_height as f32).max(MIN_LIST_HEIGHT) } else { DEFAULT_LIST_HEIGHT },
            ),
            WindowSettings::Images(_) => (ColumnLayout::default(), 720.0, false, DEFAULT_LIST_HEIGHT),
        };
        let grid = matches!(kind, WindowSettings::Images(_)).then(crate::image_grid::Grid::default);
        let mut view = Self {
            toolbar_widths: Default::default(),
            db_path,
            settings,
            kind,
            grid,
            placement: Default::default(),
            on_save,
            services,
            window_handle: window.window_handle(),
            focus: cx.focus_handle(),
            list_focus: cx.focus_handle().tab_stop(true),
            items: Arc::default(),
            filtered: Vec::new(),
            loaded: false,
            types: Vec::new(),
            hosts: Vec::new(),
            process_names: Vec::new(),
            selection: BTreeSet::new(),
            cursor: None,
            anchor: None,
            columns,
            list_width,
            preview_below,
            list_height,
            scroll: UniformListScrollHandle::new(),
            search,
            search_term: search_text,
            search_selected: None,
            search_scroll: ScrollHandle::new(),
            date_order: date_picker::field_order(&sharex_core::locale::short_date_pattern()),
            month_names: Rc::new(std::array::from_fn(|i| sharex_core::locale::month_name(i as u32 + 1, false).into())),
            advanced_visible: false,
            adv,
            popup: None,
            host_box_width: Rc::default(),
            menu: None,
            modal: None,
            preview: Preview::default(),
            stale_images: Vec::new(),
            scale_factor: 1.0,
            drag: None,
            file_drag: Default::default(),
            pointer: None,
            filter_task: None,
            load_task: None,
            suppress_filter: false,
            title: String::new(),
            _subscriptions: subs,
        };
        view.refresh(cx);
        view
    }

    /// Writes the window settings back (`SaveWindowState`) and hands them to the application.
    pub(crate) fn save_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.remember_window_state {
            let ws = &mut self.settings.window_state;
            if self.placement.sample(window) {
                // X11: the frame's position and the last normal placement seen, as GPUI has no restore rectangle there.
                let (normal, maximized) = self.placement.to_save();
                if let Some(((x, y), (width, height))) = normal {
                    ws.location = sharex_core::drawing::DPoint { x, y };
                    ws.size = sharex_core::drawing::DSize { width, height };
                }
                ws.is_maximized = maximized;
            } else {
                let (bounds, maximized) = match sharex_ui::window_place::saved_window_bounds(window) {
                    gpui::WindowBounds::Windowed(b) => (b, false),
                    gpui::WindowBounds::Maximized(b) | gpui::WindowBounds::Fullscreen(b) => (b, true),
                };
                ws.is_maximized = maximized;
                ws.location = sharex_core::drawing::DPoint { x: f32::from(bounds.origin.x).round() as i32, y: f32::from(bounds.origin.y).round() as i32 };
                ws.size = sharex_core::drawing::DSize { width: f32::from(bounds.size.width).round() as i32, height: f32::from(bounds.size.height).round() as i32 };
            }
        }
        self.notify_settings(cx);
    }

    /// Hands the current settings to the application.
    pub(crate) fn notify_settings(&mut self, cx: &mut Context<Self>) {
        if let WindowSettings::History(h) = &mut self.kind {
            if self.settings.remember_window_state {
                h.history_list_width = self.list_width.round() as f64;
                h.history_list_height = self.list_height.round() as f64;
            }
            h.preview_below_list = self.preview_below;
            h.columns = Some(self.columns.to_settings());
        }
        let out = self.kind.clone().with_common(&self.settings);
        (self.on_save)(out, cx);
    }

    /// Loads the history (`RefreshHistoryAsync`). A history that can't be read is empty, after an error box
    /// (`HistoryManager.GetHistoryItems`).
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.cancel_marquee(cx);
        self.loaded = false;
        cx.notify();
        let path = self.db_path.clone();
        let task = sharex_ui::large_stack::spawn_fallible("history-load", {
            let path = path.clone();
            move || History::open(&path).and_then(|h| h.load())
        });
        // A newer reload replaces this one, so a slow read never brings back what was removed since.
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let mut items = match result {
                    Ok(items) => items,
                    Err(e) => {
                        log::error!("loading the history failed: {e:#}");
                        sharex_ui::message_box::show_over_active(read_error_box(&path, &e), |_, _, _| {}, cx);
                        Vec::new()
                    }
                };
                items.reverse();
                this.items = Arc::new(items);
                this.update_filter_lists();
                this.clear_filtered();
                this.loaded = true;
                this.apply_filter(cx);
            });
        }));
    }

    /// The types and hosts the advanced filters offer and the process names the search box suggests, from the items as
    /// they are now.
    fn update_filter_lists(&mut self) {
        use sharex_history::filter::{distinct_sorted, process_names};
        self.types = distinct_sorted(self.items.iter().map(|i| i.kind.as_str()));
        self.hosts = distinct_sorted(self.items.iter().map(|i| i.host.as_str()));
        self.process_names = process_names(&self.items);
    }

    pub(crate) fn schedule_filter(&mut self, cx: &mut Context<Self>) {
        if self.suppress_filter || !self.loaded {
            return;
        }
        self.filter_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(220)).await;
            let _ = this.update(cx, |this, cx| this.apply_filter(cx));
        }));
    }

    fn current_filter(&self, cx: &App) -> HistoryFilter {
        let mut f = HistoryFilter::new();
        if !self.advanced_visible {
            f.filename = self.search.read(cx).value().to_string();
            f.filter_favorites = self.settings.favorites;
            return f;
        }
        let a = &self.adv;
        f.filename = a.filename.read(cx).value().to_string();
        f.url = a.url.read(cx).value().to_string();
        f.filter_type = a.filter_type;
        f.kind = a.kind.clone().unwrap_or_default();
        f.filter_host = a.filter_host;
        f.host = a.host.read(cx).value().to_string();
        f.filter_date = a.filter_date;
        f.from_date = Some(a.from);
        f.to_date = Some(a.to);
        f
    }

    /// Applies the filter and selects the first item (`ApplyFilterAsync`).
    pub(crate) fn apply_filter(&mut self, cx: &mut Context<Self>) {
        if !self.loaded {
            return;
        }
        self.filter_task = None;
        self.selection.clear();
        self.cursor = None;
        self.anchor = None;
        if self.grid.is_some() {
            self.apply_image_filter(cx);
            return;
        }
        self.filtered = self.current_filter(cx).apply(&self.items);
        if let Some(&first) = self.filtered.first() {
            self.selection.insert(self.items[first].id);
            self.cursor = Some(0);
            self.anchor = Some(0);
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        self.update_preview(cx);
        cx.notify();
    }

    /// Forgets which items are shown, once their places in `items` have changed.
    fn clear_filtered(&mut self) {
        self.filtered.clear();
        if let Some(grid) = self.grid.as_mut() {
            grid.loaded_count = 0;
        }
    }

    pub(crate) fn item_by_id(&self, id: i64) -> Option<&HistoryItem> {
        self.items.iter().find(|i| i.id == id)
    }

    /// The selected items in list order.
    pub(crate) fn selected_items(&self) -> Vec<&HistoryItem> {
        self.filtered.iter().map(|&i| &self.items[i]).filter(|i| self.selection.contains(&i.id)).collect()
    }

    /// The selected files that a drag out of the window carries (`OnHistoryPointerMoved`).
    pub(crate) fn draggable_files(&self) -> Vec<PathBuf> {
        sharex_ui::file_drag::draggable_files(self.selected_items().iter().map(|i| i.file_path.as_str()), std::path::Path::is_file)
    }

    /// The item the actions for a single item use: the focused row when it is selected, otherwise the first
    /// selected item.
    pub(crate) fn primary_item(&self) -> Option<&HistoryItem> {
        if let Some(item) = self.cursor.and_then(|c| self.filtered.get(c)).map(|&i| &self.items[i])
            && self.selection.contains(&item.id)
        {
            return Some(item);
        }
        self.selected_items().into_iter().next()
    }

    fn select_row(&mut self, row: usize, modifiers: Modifiers, cx: &mut Context<Self>) {
        let Some(&index) = self.filtered.get(row) else { return };
        let id = self.items[index].id;
        if modifiers.shift {
            let anchor = self.anchor.unwrap_or(row);
            if !sharex_ui::keys::ctrl_held(&modifiers) {
                self.selection.clear();
            }
            let (a, b) = if anchor <= row { (anchor, row) } else { (row, anchor) };
            for r in a..=b {
                self.selection.insert(self.items[self.filtered[r]].id);
            }
        } else if sharex_ui::keys::ctrl_held(&modifiers) {
            if !self.selection.remove(&id) {
                self.selection.insert(id);
            }
            self.anchor = Some(row);
        } else {
            self.selection.clear();
            self.selection.insert(id);
            self.anchor = Some(row);
        }
        self.cursor = Some(row);
        self.update_preview(cx);
        cx.notify();
    }

    fn move_cursor(&mut self, row: usize, shift: bool, cx: &mut Context<Self>) {
        if self.filtered.is_empty() {
            return;
        }
        let row = row.min(self.filtered.len() - 1);
        self.select_row(row, Modifiers { shift, ..Default::default() }, cx);
        self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
    }

    /// Selects every item, or in Image history every card loaded so far (`_loadedEntries`), so Delete and the copy
    /// actions never reach cards that are not shown yet.
    fn select_all(&mut self, cx: &mut Context<Self>) {
        let shown = self.grid.as_ref().map_or(self.filtered.len(), |g| g.loaded_count.min(self.filtered.len()));
        self.selection = self.filtered[..shown].iter().map(|&i| self.items[i].id).collect();
        cx.notify();
    }

    /// Shows the primary item's image: the local file, or a remote image URL (`UpdatePreviewAsync`). Image history
    /// has no preview pane, so it decodes nothing.
    fn update_preview(&mut self, cx: &mut Context<Self>) {
        if self.grid.is_some() {
            return;
        }
        let item = self.primary_item().cloned();
        let id = item.as_ref().map(|i| i.id);
        if id == self.preview.id && (self.preview.image.is_some() || self.preview.loading.is_some()) {
            return;
        }
        self.preview.id = id;
        if let Some((img, _, _)) = self.preview.image.take() {
            self.stale_images.push(img);
        }
        self.preview.cancel = None;
        self.preview.loading = None;
        let Some(item) = item else { return };
        let task = match preview_source(&item) {
            Some(PreviewSource::LocalFile(path)) => sharex_ui::large_stack::spawn_fallible("history-preview-file", move || load_preview(&path)),
            Some(PreviewSource::RemoteUrl(url)) => {
                let Some(download) = self.services.download_image.as_ref().map(|make| make(cx)) else { return };
                let (guard, cancel) = StopOnDrop::new();
                self.preview.cancel = Some(guard);
                sharex_ui::large_stack::spawn_fallible("history-preview-url", move || {
                    let bytes = download(&url, cancel.clone())?;
                    if cancel.load(Ordering::Relaxed) {
                        anyhow::bail!("cancelled");
                    }
                    load_preview_bytes(&bytes)
                })
            }
            None => return,
        };
        self.preview.loading = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.preview.id != id {
                    return;
                }
                this.preview.loading = None;
                this.preview.cancel = None;
                match result {
                    Ok(image) => this.preview.image = Some(image),
                    Err(e) => log::warn!("history preview: {e:#}"),
                }
                cx.notify();
            });
        }));
    }

    /// Updates an item after an edit, in the list and in the database.
    pub(crate) fn save_item(&mut self, item: HistoryItem, cx: &mut Context<Self>) {
        self.save_items(vec![item], cx);
    }

    /// Saves edited items in one go: one database transaction, then the lists and the preview once.
    pub(crate) fn save_items(&mut self, items: Vec<HistoryItem>, cx: &mut Context<Self>) {
        if let Err(e) = History::open(&self.db_path).and_then(|mut h| h.edit_many(&items)) {
            log::error!("editing the history failed: {e:#}");
            show_errors(&[format!("{e:#}")], cx);
            return;
        }
        // By id, once: a search per item is 250M comparisons for Favorite on 5k of 50k items.
        let mut edited: std::collections::HashMap<i64, HistoryItem> = items.into_iter().map(|i| (i.id, i)).collect();
        for slot in Arc::make_mut(&mut self.items) {
            if let Some(item) = edited.remove(&slot.id) {
                *slot = item;
            }
        }
        self.update_filter_lists();
        self.preview.id = None;
        self.update_preview(cx);
        cx.notify();
    }

    /// Deletes items, with their files when `delete_files`, off the UI thread: there can be thousands, and on a slow
    /// network drive. The items go from the window once they are gone.
    pub(crate) fn delete_items(&mut self, ids: Vec<i64>, delete_files: bool, cx: &mut Context<Self>) {
        let mut files = Vec::new();
        if delete_files {
            let asked: std::collections::HashSet<i64> = ids.iter().copied().collect();
            files.extend(self.items.iter().filter(|i| asked.contains(&i.id)).map(|i| (i.id, i.file_path.clone())));
        }
        let db = self.db_path.clone();
        let work = sharex_ui::large_stack::spawn("history-delete", move || delete_from_history(&db, ids, &files));
        cx.spawn(async move |this, cx| {
            let (deleted, errors) = work.await.unwrap_or_else(|e| (Default::default(), vec![e.to_string()]));
            cx.update(|cx| show_errors(&errors, cx));
            let _ = this.update(cx, |this, cx| {
                Arc::make_mut(&mut this.items).retain(|i| !deleted.contains(&i.id));
                this.clear_filtered();
                this.update_filter_lists();
                this.apply_filter(cx);
            });
        })
        .detach();
    }

    pub(crate) fn toggle_favorite(&mut self, cx: &mut Context<Self>) {
        let mut items: Vec<HistoryItem> = self.selected_items().into_iter().cloned().collect();
        for item in &mut items {
            item.set_favorite(!item.favorite());
        }
        self.save_items(items, cx);
        if self.settings.favorites && !self.advanced_visible {
            self.apply_filter(cx);
        }
    }

    /// Opens the shortened URL, the URL or the file of the primary item (`TryOpen`).
    pub(crate) fn try_open(&self) {
        let Some(item) = self.primary_item() else { return };
        if !item.shortened_url.trim().is_empty() {
            sharex_core::shell::open_url(&item.shortened_url);
        } else if !item.url.trim().is_empty() {
            sharex_core::shell::open_url(&item.url);
        } else if file_exists(&item.file_path) {
            sharex_core::shell::open_path(std::path::Path::new(&item.file_path));
        }
    }

    /// Shows the primary item's image with up to 100 image items before and after it (`ShowSelectedImage`).
    pub(crate) fn show_selected_image(&self, cx: &mut App) {
        let Some(show) = self.services.show_images.clone() else { return };
        let Some(item) = self.primary_item() else { return };
        if !(file_exists(&item.file_path) && is_image(&item.file_path)) {
            return;
        }
        let current = self.filtered.iter().position(|&i| self.items[i].id == item.id).unwrap_or(0);
        let start = current.saturating_sub(100);
        let end = (start + 201).min(self.filtered.len());
        let mut files = Vec::new();
        let mut selected = 0;
        for &index in &self.filtered[start..end] {
            let it = &self.items[index];
            if !(file_exists(&it.file_path) && is_image(&it.file_path)) {
                continue;
            }
            if it.id == item.id {
                selected = files.len();
            }
            files.push(PathBuf::from(&it.file_path));
        }
        show(files, selected, cx);
    }

    /// Hands the primary item's file to another feature, when the file is one the feature takes
    /// (`InvokeFileService`, `OnTrimVideoClick`, `OnTrimAnimatedGifClick`, `ShowSelectedImage`).
    pub(crate) fn run_handoff(&self, handoff: crate::menu::Handoff, cx: &mut App) {
        if handoff == crate::menu::Handoff::ShowImagePreview {
            self.show_selected_image(cx);
            return;
        }
        let (Some(action), Some(item)) = (handoff.action(&self.services), self.primary_item()) else { return };
        if handoff.accepts(&item.file_path) {
            action(std::path::Path::new(&item.file_path), cx);
        }
    }

    pub(crate) fn close_overlays(&mut self, cx: &mut Context<Self>) {
        self.popup = None;
        self.menu = None;
        cx.notify();
    }

    /// The search box's suggestions for the typed text (`FilterMode="ContainsOrdinal"`).
    pub(crate) fn search_suggestions(&self) -> Vec<String> {
        auto_complete::suggestions(&self.process_names, &self.search_term).into_iter().cloned().collect()
    }

    /// Puts `text` in the search box as a picked suggestion does: the list filters on it (`OnSearchTextChanged`),
    /// but the suggestions stay those of the typed text.
    fn set_search_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.read(cx).value() == text {
            return;
        }
        self.search.set_text(text.to_string(), window, cx);
        if self.settings.remember_search_text {
            self.settings.search_text = text.to_string();
        }
        self.schedule_filter(cx);
    }

    /// The search box's keys for its suggestions (`AutoCompleteBox.OnKeyDown`).
    fn search_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = e.keystroke.modifiers;
        if sharex_ui::keys::ctrl_held(&m) {
            return;
        }
        let key = e.keystroke.key.as_str();
        if matches!(key, "up" | "down") && !m.shift && edit_combo::collapse_selection(&self.search, key == "up", cx) {
            return cx.stop_propagation();
        }
        let open = self.popup == Some(Popup::Search);
        let items = self.search_suggestions();
        let mods = combo::Mods { alt: m.alt, shift: m.shift };
        let Some(action) = auto_complete::key(e.keystroke.key.as_str(), mods, open, self.search_selected, items.len()) else {
            return;
        };
        match action {
            auto_complete::SuggestKey::Open => {
                // The text in the box becomes the typed text (`TextUpdated`).
                self.search_term = self.search.read(cx).value().to_string();
                self.search_selected = None;
                if !self.search_suggestions().is_empty() {
                    self.open_search();
                }
            }
            auto_complete::SuggestKey::Select(selected) => {
                self.search_selected = selected;
                let text = selected.and_then(|i| items.get(i).cloned()).unwrap_or_else(|| self.search_term.clone());
                self.set_search_text(&text, window, cx);
                if let Some(i) = selected {
                    self.search_scroll.scroll_to_item(i);
                }
            }
            auto_complete::SuggestKey::Cancel => {
                let term = self.search_term.clone();
                self.set_search_text(&term, window, cx);
                self.complete_search(cx);
            }
            auto_complete::SuggestKey::Commit => self.complete_search(cx),
            auto_complete::SuggestKey::Close => self.close_search(cx),
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn close_search(&mut self, cx: &mut Context<Self>) {
        if self.popup == Some(Popup::Search) {
            self.popup = None;
        }
        self.search_selected = None;
        cx.notify();
    }

    /// Shows the suggestions, at the top of the list when they were closed.
    fn open_search(&mut self) {
        if self.popup != Some(Popup::Search) {
            self.search_scroll = ScrollHandle::new();
        }
        self.popup = Some(Popup::Search);
    }

    /// Enter or Esc: the list closes with the caret after the text (`OnAdapterSelectionComplete` clears the
    /// selection).
    fn complete_search(&mut self, cx: &mut Context<Self>) {
        self.search.update(cx, |s, cx| {
            let end = s.value().len();
            s.set_selected_range(end..end, cx);
        });
        self.close_search(cx);
    }

    pub(crate) fn reset_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.suppress_filter = true;
        for input in [&self.adv.filename, &self.adv.url, &self.adv.host] {
            input.set_text("", window, cx);
        }
        let today = Local::now().date_naive();
        self.adv.filter_type = false;
        self.adv.kind = None;
        self.adv.filter_host = false;
        self.adv.filter_date = false;
        self.adv.from = today;
        self.adv.to = today;
        self.suppress_filter = false;
        self.apply_filter(cx);
    }

    pub(crate) fn open_context_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.selection.is_empty() {
            return;
        }
        let entries = crate::menu::context_menu(self, cx);
        let view = cx.entity().downgrade();
        let menu = cx.new(|_| {
            FlyoutMenu::context(
                "history-menu",
                move |_| entries.clone(),
                move |_, cx| {
                    let _ = view.update(cx, |v, cx| v.close_overlays(cx));
                },
            )
        });
        self.menu = Some((position, menu));
        cx.notify();
    }

    /// The selected items' menu, at the item with the keyboard while it is selected, or else at the first selected one.
    fn open_menu_from_key(&mut self, cx: &mut Context<Self>) {
        let is_selected = |row: usize| self.filtered.get(row).is_some_and(|&i| self.selection.contains(&self.items[i].id));
        let Some(item) = self.cursor.filter(|&row| is_selected(row)).or_else(|| (0..self.filtered.len()).find(|&row| is_selected(row))) else { return };
        let place = self.card_menu_place(item).unwrap_or_else(|| sharex_ui::list_item::menu_place(&self.scroll, Some(item), self.filtered.len()));
        self.open_context_menu(place, cx);
    }

    fn open_columns_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let mut entries = Vec::new();
        for column in HistoryColumn::configurable() {
            let visible = self.columns.is_visible(column);
            let v = view.clone();
            entries.push(
                FlyoutEntry::item(column.title(), "", move |cx| {
                    let _ = v.update(cx, |this, cx| {
                        let visible = this.columns.is_visible(column);
                        this.columns.set_visible(column, !visible);
                        this.notify_settings(cx);
                        cx.notify();
                    });
                })
                .toggle(Toggle::CheckBox(visible))
                // Keep at least one text column visible.
                .enabled(!visible || self.columns.visible_count() > 1),
            );
        }
        entries.push(FlyoutEntry::Separator);
        let v = view.clone();
        entries.push(FlyoutEntry::item(tr(s::HistoryWindow_ResetColumns), "", move |cx| {
            let _ = v.update(cx, |this, cx| {
                this.columns.reset();
                this.notify_settings(cx);
                cx.notify();
            });
        }));
        let menu = cx.new(|_| {
            FlyoutMenu::context(
                "history-columns-menu",
                move |_| entries.clone(),
                move |_, cx| {
                    let _ = view.update(cx, |v, cx| v.close_overlays(cx));
                },
            )
        });
        self.menu = Some((position, menu));
        cx.notify();
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = e.keystroke.key.as_str();
        let m = e.keystroke.modifiers;
        match key {
            "f5" => {
                self.refresh(cx);
                return cx.stop_propagation();
            }
            "escape" => {
                if self.menu.is_some() || self.popup.is_some() {
                    self.close_overlays(cx);
                } else if self.modal.is_some() {
                    self.close_modal(window, cx);
                } else {
                    self.save_settings(window, cx);
                    window.remove_window();
                }
                return cx.stop_propagation();
            }
            _ => {}
        }
        // The list's shortcuts (`OnHistoryListKeyDown`) work while it has the keyboard focus.
        if !(self.focus.is_focused(window) || self.list_focus.is_focused(window)) || self.modal.is_some() {
            return;
        }
        // As the main window's list; the C# window's menu needs the mouse.
        if sharex_ui::keys::opens_menu(&e.keystroke) {
            self.open_menu_from_key(cx);
            return cx.stop_propagation();
        }
        // The arrow keys move the keyboard into the list, without the focus adorner (`ListBox` focuses with `Focus()`).
        let nav = !(m.control || m.alt || m.platform) && matches!(key, "left" | "right" | "up" | "down" | "home" | "end" | "pageup" | "pagedown");
        if nav {
            window.focus(&self.list_focus, cx);
            sharex_ui::focus::moved_without_adorner(window, cx);
        }
        let ctrl = sharex_ui::keys::ctrl_held(&m);
        let row = self.cursor.unwrap_or(0);
        let page = 10;
        let handled = match key {
            "enter" if ctrl => {
                crate::menu::open_file(self);
                true
            }
            "enter" if m.shift => {
                crate::menu::open_folder(self);
                true
            }
            "enter" if self.grid.is_some() => {
                self.open_selected_item(window, cx);
                true
            }
            "enter" => {
                self.try_open();
                true
            }
            "left" | "right" | "up" | "down" | "home" | "end" if self.grid.is_some() => self.move_card(key, m.shift, cx),
            "c" if ctrl && m.shift => {
                crate::menu::copy_values(self, |i| Some(i.file_path.clone()), |i| !i.file_path.trim().is_empty());
                true
            }
            "c" if ctrl => {
                crate::menu::copy_values(self, |i| Some(i.url.clone()), |_| true);
                true
            }
            "c" if m.shift => {
                crate::menu::copy_files(self);
                true
            }
            "c" if m.alt => {
                crate::menu::copy_image(self, cx);
                true
            }
            k if sharex_ui::keys::delete_key(k, &m) => {
                self.confirm_delete(m.shift, window, cx);
                true
            }
            k if ctrl && let Some(handoff) = crate::menu::Handoff::for_ctrl_key(k) => {
                self.run_handoff(handoff, cx);
                true
            }
            "a" if ctrl => {
                self.select_all(cx);
                true
            }
            "up" => {
                self.move_cursor(row.saturating_sub(1), m.shift, cx);
                true
            }
            "down" => {
                self.move_cursor(if self.cursor.is_some() { row + 1 } else { 0 }, m.shift, cx);
                true
            }
            "pageup" if self.grid.is_none() => {
                self.move_cursor(row.saturating_sub(page), m.shift, cx);
                true
            }
            "pagedown" if self.grid.is_none() => {
                self.move_cursor(row + page, m.shift, cx);
                true
            }
            // `ThumbnailRows`' scroll viewer.
            "pageup" | "pagedown" => {
                sharex_ui::scroll_bar::page(&self.scroll, key == "pagedown");
                cx.notify();
                true
            }
            "home" => {
                self.move_cursor(0, m.shift, cx);
                true
            }
            "end" => {
                self.move_cursor(usize::MAX, m.shift, cx);
                true
            }
            _ => false,
        };
        if handled {
            cx.stop_propagation();
        }
    }

    fn on_mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = &self.drag else { return };
        if e.pressed_button != Some(MouseButton::Left) {
            self.end_drag(cx);
            return;
        }
        let (x, y) = (f32::from(e.position.x), f32::from(e.position.y));
        match *drag {
            Drag::Column { column, start_x, start_width } => self.columns.resize(column, start_width + x - start_x),
            Drag::Splitter { start_x, start_width } => self.list_width = (start_width + x - start_x).max(MIN_LIST_WIDTH),
            Drag::SplitterBelow { start_y, start_height } => self.list_height = (start_height + y - start_y).max(MIN_LIST_HEIGHT),
        }
        cx.notify();
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            self.notify_settings(cx);
            cx.notify();
        }
    }

    pub(crate) fn window_title(&self) -> String {
        let (base, items) = if self.grid.is_some() {
            (tr(s::HistoryWindows_ShareX_Image_History), tr(s::ImageHistoryWindow_ItemsFormat))
        } else {
            (tr(s::HistoryWindows_ShareX_History), tr(s::HistoryWindow_ItemsFormat))
        };
        if self.loaded { format!("{base} ({})", crate::format_count(items, self.filtered.len())) } else { base.to_string() }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PreviewSource {
    LocalFile(PathBuf),
    RemoteUrl(String),
}

pub(crate) fn preview_source(item: &HistoryItem) -> Option<PreviewSource> {
    if file_exists(&item.file_path) && is_image(&item.file_path) {
        Some(PreviewSource::LocalFile(PathBuf::from(&item.file_path)))
    } else if crate::is_image_url(&item.url) {
        Some(PreviewSource::RemoteUrl(item.url.trim().to_string()))
    } else {
        None
    }
}

/// Deletes the `files` (each with its item's id) and then the items `ids` from the history at `db`. Gives the items that
/// are gone, and what went wrong.
fn delete_from_history(db: &std::path::Path, mut ids: Vec<i64>, files: &[(i64, String)]) -> (std::collections::HashSet<i64>, Vec<String>) {
    let mut errors = Vec::new();
    let mut kept = std::collections::HashSet::new();
    for (id, path) in files {
        if file_exists(path)
            && let Err(e) = std::fs::remove_file(path)
        {
            log::error!("cannot delete {path}: {e}");
            // A file that is still there keeps its item, or nothing would lead to it any more.
            kept.insert(*id);
            errors.push(format!("{path}\n{e}"));
        }
    }
    ids.retain(|id| !kept.contains(id));
    if let Err(e) = History::open(db).and_then(|mut h| h.delete(&ids)) {
        log::error!("deleting from the history failed: {e:#}");
        ids.clear();
        errors.push(format!("{e:#}"));
    }
    (ids.into_iter().collect(), errors)
}

/// Tells the user what could not be done, the first few of many.
pub(crate) fn show_errors(errors: &[String], cx: &mut gpui::App) {
    use sharex_ui::message_box::{Buttons, Icon, MessageBox};
    if errors.is_empty() {
        return;
    }
    let mut text = errors.iter().take(5).cloned().collect::<Vec<_>>().join("\n\n");
    if errors.len() > 5 {
        text.push_str("\n\n...");
    }
    let caption = format!("ShareX - {}", tr(sharex_l10n::helpers::Error));
    sharex_ui::message_box::show_over_active(MessageBox::new(text, caption, Buttons::Ok).icon(Icon::Error), |_, _, _| {}, cx);
}

/// Converts a decoded image for the preview, scaled down to at most 4096 pixels on a side, as a GPUI image.
pub(crate) fn decode_preview_image(mut rgba: image::RgbaImage) -> (Arc<RenderImage>, u32, u32) {
    if rgba.width() > 4096 || rgba.height() > 4096 {
        let (w, h) = sharex_imaging::preview_size(rgba.width(), rgba.height(), 4096, 4096);
        rgba = sharex_imaging::resize_filtered(&rgba, w, h, image::imageops::FilterType::Triangle);
    }
    let (w, h) = rgba.dimensions();
    (sharex_ui::to_render_image(rgba), w, h)
}

/// Loads an image file for the preview by what is in it, whatever its extension says, scaled down to at most 4096 pixels on
/// a side, as a GPUI image.
fn load_preview(path: &std::path::Path) -> anyhow::Result<(Arc<RenderImage>, u32, u32)> {
    Ok(decode_preview_image(sharex_imaging::load_image(path)?))
}

/// Decodes in-memory image bytes for the preview, scaled down to at most 4096 pixels on a side, as a GPUI image.
pub(crate) fn load_preview_bytes(bytes: &[u8]) -> anyhow::Result<(Arc<RenderImage>, u32, u32)> {
    Ok(decode_preview_image(sharex_imaging::load_image_from_memory(bytes)?))
}

/// The date and time column (`{0:g}`).
pub(crate) fn short_date(item: &HistoryItem) -> String {
    item.date_time.map(|d| sharex_core::locale::short_date_time(&d.with_timezone(&Local).naive_local())).unwrap_or_default()
}

fn item_icon(item: &HistoryItem) -> &'static str {
    if item.favorite() {
        return i::STAR;
    }
    match item.kind.to_lowercase().as_str() {
        "image" => i::IMAGE,
        "text" => i::FILE_TEXT,
        "file" => i::FILE,
        _ => i::LINK,
    }
}

fn cell_text(item: &HistoryItem, column: HistoryColumn) -> String {
    match column {
        HistoryColumn::Icon => String::new(),
        HistoryColumn::Date => short_date(item),
        HistoryColumn::FileName => item.file_name.clone(),
        HistoryColumn::FilePath => item.file_path.clone(),
        HistoryColumn::Type => item.kind.clone(),
        HistoryColumn::Host => item.host.clone(),
        HistoryColumn::URL => item.url.clone(),
        HistoryColumn::ShortenedURL => item.shortened_url.clone(),
        HistoryColumn::ProcessName => item.process_name().unwrap_or_default().to_string(),
        HistoryColumn::WindowTitle => item.window_title().unwrap_or_default().to_string(),
        HistoryColumn::Tag => item.tag().unwrap_or_default().to_string(),
    }
}

/// What a history item reports to screen readers, in the list and in the Image history grid: an option named after
/// its file, or its URL when it has no file name (else its path or its type), with the URL read after a file name. The C# app's items are named
/// after their type (`ShareX.HistoryLib.HistoryItem`), which tells nothing.
pub(crate) fn item_a11y(item: &HistoryItem, index: usize, selected: bool, focused: bool) -> sharex_ui::a11y::OptionA11y {
    let file_name = item.file_name.trim();
    let (name, description) = if file_name.is_empty() {
        ([&item.url, &item.file_path, &item.kind].into_iter().map(|t| t.trim()).find(|t| !t.is_empty()).unwrap_or_default(), "")
    } else {
        (file_name, item.url.as_str())
    };
    sharex_ui::a11y::OptionA11y::new(name.to_string(), index, selected, focused).description(description.to_string())
}

fn secondary(column: HistoryColumn) -> bool {
    matches!(column, HistoryColumn::FilePath | HistoryColumn::URL | HistoryColumn::ShortenedURL)
}

impl Focusable for HistoryView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl HistoryView {
    pub(crate) fn toolbar(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = Theme::get(cx).palette.clone();
        let images = self.grid.is_some();
        // `Border.tool-panel.docked-top-toolbar`: padding 8, border 1,0,1,1, radius 0,0,4,4; column spacing 6, which
        // Avalonia rounds as each column's offset (7.5 device pixels at 125%: 320, 474.5 -> 474, ...), not each gap.
        let widths = self.toolbar_widths.clone();
        // The search box's column is fixed (it may still shrink when the window is too narrow): the gaps take the width
        // GPUI gives it (a length rounds half toward zero: 312.5 is 312 at 125%), so no measured size depends on them.
        let search_width = if images { 280.0 } else { 250.0 };
        let scale = sharex_ui::border::scale();
        widths.set(0, (search_width * scale - 0.5).ceil() / scale);
        let gaps = widths.gaps(if images { 5 } else { 6 }, 6.0, scale);
        let advanced = usize::from(!images);
        fn spaced<E: Styled + ParentElement>(d: E, column: usize, gaps: &[f32], widths: &sharex_ui::layout_round::Measured) -> E {
            if column == 0 {
                return d;
            }
            let gap = gaps.get(column - 1).copied().unwrap_or(6.0);
            d.relative().ml(px(gap)).child(widths.probe(column, true))
        }
        div()
            .docked_top_toolbar(&p)
            .flex()
            .child(spaced(
                // `AutoCompleteBox` (padding 12,7,38,7) with the search icon 12px from the right.
                div()
                    .w(px(search_width))
                    .relative()
                    .child(
                        sharex_ui::fields::text_box_for(&gpui::Focusable::focus_handle(&self.search, cx), true, &p)
                            .h(px(40.0))
                            .pl(px(11.0))
                            .pr(px(30.0))
                            .capture_key_down(cx.listener(Self::search_key))
                            .child(div().flex_1().relative().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(crate::widgets::input(&self.search), tr(s::HistoryWindows_Search_file_names_and_tags)), &self.search)).children(watermark(&self.search, tr(s::HistoryWindows_Search_file_names_and_tags), 1.0, cx))),
                    )
                    .child(div().absolute().right(px(12.0)).top_0().bottom_0().flex().items_center().child(icon(i::SEARCH, 14.0, p.text_secondary)))
                    .when(self.popup == Some(Popup::Search), |d| sharex_ui::combo::with_drop_down(d, self.search_popup(cx), 2)),
                0,
                &gaps,
                &widths,
            ))
            .when(!images, |d| d.child(spaced(
                toolbar_button("advanced", i::FILTER, tr(s::HistoryWindows_Advanced), self.advanced_visible, true, &p).on_click(cx.listener(|this, _, _, cx| {
                    this.advanced_visible = !this.advanced_visible;
                    this.apply_filter(cx);
                })),
                1,
                &gaps,
                &widths,
            )))
            .child(spaced(
                toolbar_button("favorites", i::STAR, tr(s::HistoryWindows_Favorites), self.settings.favorites, true, &p).on_click(cx.listener(|this, _, _, cx| {
                    this.settings.favorites = !this.settings.favorites;
                    this.notify_settings(cx);
                    this.apply_filter(cx);
                })),
                advanced + 1,
                &gaps,
                &widths,
            ))
            .child(spaced(toolbar_button("stats", i::BAR_CHART, tr(s::HistoryWindows_Stats), false, true, &p).on_click(cx.listener(|this, _, window, cx| this.show_stats(window, cx))), advanced + 2, &gaps, &widths))
            .child(spaced(toolbar_button("import", i::FOLDER_SEARCH, tr(s::HistoryWindows_Import), false, true, &p).on_click(cx.listener(|this, _, window, cx| this.show_import(window, cx))), advanced + 3, &gaps, &widths))
            .child(spaced(toolbar_button("settings", i::SETTINGS, tr(s::HistoryWindows_Settings), false, true, &p).on_click(cx.listener(|this, _, window, cx| this.show_settings(window, cx))), advanced + 4, &gaps, &widths))
    }

    fn search_popup(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = Theme::get(cx).palette.clone();
        let items: Vec<SharedString> = self.search_suggestions().into_iter().map(SharedString::from).collect();
        // The `AutoCompleteBox` gets the process names as strings, so they are SemiBold `TextBlock`s in `ListBoxItem`s.
        sharex_ui::form::suggestion_list(
            "search-suggestions",
            items.clone(),
            self.search_selected.unwrap_or(usize::MAX),
            250.0,
            sharex_ui::combo::ListKeys { highlight: None, ring: false, scroll: self.search_scroll.clone() },
            &p,
            by_value(cx, move |this, i: usize, window, cx| {
                if let Some(text) = items.get(i) {
                    this.set_search_text(text, window, cx);
                }
                this.close_search(cx);
            }),
        )
    }

    fn header(&self, width: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = Theme::get(cx);
        let p = theme.palette.clone();
        let fill = self.columns.fill_column();
        // A `TextBlock` line of the 13px text, and the `Padding="10,8"` around it, rounded to device pixels as Avalonia
        // rounds them at the window's scale: the line is 18, 22 and 26 device pixels at 100%, 125% and 150%, where a
        // fixed 18 would be 27 at 150% (#1086).
        let scale = sharex_ui::border::scale();
        let line = sharex_ui::layout_round::round_up(13.0 * theme.line_height, scale);
        let pad = |v: f32| px(sharex_ui::layout_round::round(v, scale));
        let mut cells = div().relative().h(px(line)).w(px(width));
        for (column, x, w) in self.columns.arrange(width) {
            if column == HistoryColumn::Icon {
                continue;
            }
            let mut cell = div()
                .absolute()
                .left(px(x))
                .top_0()
                .w(px(w))
                .h_full()
                .flex()
                .items_center()
                .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().child(column.title()));
            // The last visible column fills the remaining width, so its right edge has nothing to resize.
            if Some(column) != fill {
                let start_width = self.columns.width(column);
                cell = cell.child(
                    div()
                        .id(SharedString::from(format!("resize-{}", column.name())))
                        .absolute()
                        .right(px(-8.0))
                        .top(px(-8.0))
                        .bottom(px(-8.0))
                        .w(px(8.0))
                        .cursor_col_resize()
                        .flex()
                        .justify_center()
                        .py(px(5.0))
                        .child(div().w(px(1.0)).h_full().bg(hsla(p.separator)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                                this.drag = Some(Drag::Column { column, start_x: f32::from(e.position.x), start_width });
                                cx.stop_propagation();
                            }),
                        ),
                );
            }
            cells = cells.child(cell);
        }
        div()
            .id("history-header")
            .px(pad(10.0))
            .py(pad(8.0))
            .bg(hsla(p.control_background))
            .scaled_border_b(1.0)
            .border_color(hsla(p.border))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .child(cells)
            .on_mouse_down(MouseButton::Right, cx.listener(|this, e: &MouseDownEvent, _, cx| this.open_columns_menu(e.position, cx)))
    }

    fn rows(&mut self, range: std::ops::Range<usize>, width: f32, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = Theme::get(cx).palette.clone();
        let ring = sharex_ui::focus::keyboard_focused(&self.list_focus, window, cx);
        let cells = self.columns.arrange(width);
        range
            .filter_map(|row| {
                let item = &self.items[*self.filtered.get(row)?];
                let selected = self.selection.contains(&item.id);
                let (fg, fg2, icon_fg) = if selected {
                    (p.accent_foreground, p.accent_foreground, p.accent_foreground)
                } else {
                    (p.text, p.text_secondary, p.text_secondary)
                };
                let mut line = div().relative().w(px(width)).h_full();
                for &(column, x, w) in &cells {
                    let cell = div().absolute().left(px(x)).top_0().w(px(w)).h_full().flex().items_center();
                    line = line.child(if column == HistoryColumn::Icon {
                        cell.justify_center().child(icon(item_icon(item), 16.0, icon_fg))
                    } else {
                        cell.child(
                            div()
                                .w_full()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_color(hsla(if secondary(column) { fg2 } else { fg }))
                                .child(cell_text(item, column)),
                        )
                    });
                }
                let a11y = item_a11y(item, row, selected, self.cursor == Some(row));
                let row_element = sharex_ui::a11y::on_focus_request(a11y.apply(div().id(("history-row", row))), {
                    let view = cx.entity().downgrade();
                    move |window, cx| {
                        let _ = view.update(cx, |this, cx| this.focus_item(row, window, cx));
                    }
                });
                Some(
                    row_element.map(sharex_ui::focus::list_item)
                        .h(px(ROW_HEIGHT))
                        .px(px(10.0))
                        .when(selected, |d| d.bg(accent_gradient(&p)))
                        // `Control.Background.Hover` under the pointer, which a held press keeps (#697).
                        .map(|d| match &self.pointer {
                            Some(pointer) => sharex_ui::list_item::hover_fill(d, row.to_string().into(), (!selected).then_some(p.control_background_hover), pointer, window, cx),
                            None => d,
                        })
                        .child(line)
                        .when(ring && self.cursor == Some(row), |d| d.child(sharex_ui::combo::focus_ring(&p)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                                sharex_ui::focus::list_clicked(&this.list_focus, row, this.cursor, window, cx);
                                this.popup = None;
                                if e.click_count >= 2 {
                                    this.try_open();
                                } else {
                                    this.select_row(row, e.modifiers, cx);
                                }
                                this.file_drag.press(e.position);
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                                sharex_ui::focus::list_clicked(&this.list_focus, row, this.cursor, window, cx);
                                let id = this.filtered.get(row).map(|&i| this.items[i].id);
                                if id.is_some_and(|id| !this.selection.contains(&id)) {
                                    this.select_row(row, Modifiers::default(), cx);
                                }
                                this.open_context_menu(e.position, cx);
                            }),
                        )
                        .into_any_element(),
                )
            })
            .collect()
    }

    /// Moves the keyboard to the item at `index` without changing the selection, for a screen reader's request to
    /// focus it (Avalonia focuses a `ListBoxItem` from code without selecting it).
    pub(crate) fn focus_item(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index < self.filtered.len() {
            self.cursor = Some(index);
            window.focus(&self.list_focus, cx);
            cx.notify();
        }
    }

    /// The list, `list_width` wide; `height` is its height when the preview is below it, else it fills the height.
    fn list_panel(&mut self, list_width: f32, height: Option<f32>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = Theme::get(cx).palette.clone();
        // The columns panel is inside the list's 1px border and the rows' 10px margins.
        let width = (list_width - 2.0 - 20.0).max(MIN_COLUMN_WIDTH);
        let count = self.filtered.len();
        let list = uniform_list("history-list", count, cx.processor(move |this, range, window, cx| this.rows(range, width, window, cx)))
            .track_scroll(&self.scroll)
            .size_full();
        let list = sharex_ui::scroll_bar::reserve(list, &self.scroll, cx);
        let empty_text = if self.items.is_empty() { tr(s::HistoryWindows_No_history_items) } else { tr(s::HistoryWindow_NoItemsMatchCurrentFilters) };
        div()
            .w(px(list_width))
            .flex_none()
            .map(|d| match height {
                // It gives way before the preview's least height when the window is lower than the toolbar's estimate allows.
                Some(h) => d.h(px(h)).flex_shrink(1.0).min_h(px(MIN_LIST_HEIGHT)),
                None => d.h_full(),
            })
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(hsla(p.background_panel))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(4.0))
            .child(self.header(width, cx))
            .child(
                sharex_ui::a11y::list_box(div().id("history-list-area"), count)
                    .map(|d| sharex_ui::focus::list_area(d, &self.list_focus))
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .font_weight(FontWeight::NORMAL)
                    .child(list)
                    .children(self.pointer.as_ref().map(sharex_ui::list_item::exit_tracker))
                    .child(sharex_ui::scroll_bar::vertical(&self.scroll))
                    .when(!self.loaded, |d| d.child(empty_state(i::LOADING, 44.0, p.accent_icon, tr(s::HistoryWindows_Loading), &p)))
                    .when(self.loaded && count == 0, |d| d.child(empty_state(i::HISTORY, 44.0, p.text_secondary, empty_text, &p))),
            )
    }

    fn advanced_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = Theme::get(cx).palette.clone();
        let a = &self.adv;
        let check = |id: &'static str, label: &'static str, checked: bool, cx: &mut Context<Self>, set: fn(&mut Self, bool)| {
            // Plain `CheckBox`es with string content: ShareX's `CheckBox` style draws them in Inter SemiBold (#575).
            // They have no margin (the helper's 1px is for the settings pages): Date range is 8 under the Host row.
            sharex_ui::form::check_box(id, label, checked, true, &p, by_value(cx, move |this, v: bool, _, cx| {
                set(this, v);
                this.schedule_filter(cx);
                cx.notify();
            }))
            .font_weight(FontWeight::SEMIBOLD)
            .my(px(0.0))
        };
        let from_picker = self.date_picker(false, a.from, window, cx);
        let to_picker = self.date_picker(true, a.to, window, cx);
        // `TypeFilterComboBox` is a plain `ComboBox`, `HostFilterComboBox` an editable one, and the dates are
        // `DatePicker`s.
        let host_nav = edit_combo::state("host-combo", window, cx);
        let host_keys = {
            let hosts = self.hosts.clone();
            let set_open = by_value(cx, |this: &mut Self, open: bool, _, cx| {
                if open {
                    this.popup = Some(Popup::Host);
                } else if this.popup == Some(Popup::Host) {
                    this.popup = None;
                }
                cx.notify();
            });
            // Selecting an item puts its text in the box and filters, and leaves the list as it is.
            let select = by_value(cx, move |this: &mut Self, i: usize, window, cx| {
                if let Some(v) = hosts.get(i) {
                    this.adv.host.set_text(v.clone(), window, cx);
                    this.schedule_filter(cx);
                    cx.notify();
                }
            });
            edit_combo::EditComboKeys {
                open: self.popup == Some(Popup::Host),
                items: self.hosts.iter().cloned().map(SharedString::from).collect(),
                input: a.host.clone(),
                set_open: Rc::new(set_open),
                select: Rc::new(select),
            }
        };
        // `HostFilterComboBox` has no width: it is as wide as what it shows and no wider than its `*` column.
        let host_width = {
            let text = a.host.read(cx).value();
            let shown = if text.is_empty() {
                sharex_ui::fields::watermark_text_width(tr(s::HistoryWindows_All_hosts), window, cx)
            } else {
                sharex_ui::fields::content_text_width(&text, window)
            };
            sharex_ui::fields::edit_combo_width(shown)
        };
        // The combo is named after the check box in front of it.
        let host_frame = sharex_ui::a11y::name(sharex_ui::fields::edit_combo_box(&gpui::Focusable::focus_handle(&a.host, cx), &p).id("host-box"), tr(s::HistoryWindows_Host))
            .w(px(host_width))
            .max_w_full()
            .pr_0()
            .child(div().flex_1().relative().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(crate::widgets::input(&a.host), tr(s::HistoryWindows_Host)), &a.host)).children(watermark(&a.host, tr(s::HistoryWindows_All_hosts), 0.0, cx)))
            .child(
                div()
                    .id("host-drop")
                    .w(px(30.0))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(icon(i::CHEVRON_DOWN, 14.0, p.text))
                    .on_click(cx.listener(|this, _, window, cx| {
                        // A press on the combo focuses it, and it gives the focus to its text box and selects the text
                        // (`ComboBox.OnGotFocus`: `_inputTextBox.Focus(); _inputTextBox.SelectAll();`).
                        this.adv.host.update(cx, |s, cx| {
                            s.focus(window, cx);
                            s.select_all(window, cx);
                        });
                        this.popup = if this.popup == Some(Popup::Host) { None } else { Some(Popup::Host) };
                        cx.notify();
                    })),
            );
        let (host_frame, host_keys) = edit_combo::keyboard(host_frame, &host_nav, host_keys, window, cx);
        let host_list = (self.popup == Some(Popup::Host)).then(|| {
            let keys = host_nav.read(cx).list();
            let column = self.host_box_width.get();
            let laid_out = if column > 0.0 { host_width.min(column) } else { host_width };
            self.list_popup(Popup::Host, keys, Some((host_nav.clone(), host_keys.clone())), laid_out, cx)
        });
        let type_nav = combo::state("type-combo", window, cx);
        let type_keys = {
            let types = self.types.clone();
            let selected = a.kind.as_ref().and_then(|k| types.iter().position(|t| t == k));
            let labels: Vec<SharedString> = types.iter().cloned().map(SharedString::from).collect();
            let set_open = by_value(cx, |this: &mut Self, open: bool, _, cx| {
                if open {
                    this.popup = Some(Popup::Type);
                } else if this.popup == Some(Popup::Type) {
                    this.popup = None;
                }
                cx.notify();
            });
            let select = by_value(cx, move |this: &mut Self, i: usize, window, cx| {
                if let Some(v) = types.get(i) {
                    this.pick_from_list(Popup::Type, v, window, cx);
                }
            });
            ComboKeys::new(self.popup == Some(Popup::Type), labels, selected, set_open, select)
        };
        div()
            .p(px(12.0))
            .scaled_border_b(1.0)
            .border_color(hsla(p.border))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().flex_1().text_size(px(15.0)).text_color(hsla(p.text)).child(tr(s::HistoryWindows_Advanced_filters)))
                    .child(
                        sharex_ui::controls::IconButton::new("reset-filters", i::RESET)
                            .size(32.0)
                            .icon_size(16.0)
                            .tooltip(tr(s::HistoryWindows_Reset_filters))
                            .on_click(cx.listener(|this, _, window, cx| this.reset_filters(window, cx))),
                    ),
            )
            .child(sharex_ui::fields::text_box_for(&gpui::Focusable::focus_handle(&a.filename, cx), true, &p).child(div().flex_1().relative().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(crate::widgets::input(&a.filename), tr(s::HistoryWindows_File_name)), &a.filename)).children(watermark(&a.filename, tr(s::HistoryWindows_File_name), 0.0, cx))))
            .child(sharex_ui::fields::text_box_for(&gpui::Focusable::focus_handle(&a.url, cx), true, &p).child(div().flex_1().relative().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(crate::widgets::input(&a.url), tr(s::HistoryWindows_URL)), &a.url)).children(watermark(&a.url, tr(s::HistoryWindows_URL), 0.0, cx))))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(check("filter-type", tr(s::HistoryWindows_Type), a.filter_type, cx, |t, v| t.adv.filter_type = v).self_center())
                    .child(
                        div()
                            .relative()
                            .child(combo::keyboard(
                                sharex_ui::a11y::name(combo("type-combo", a.kind.clone().map(SharedString::from), tr(s::HistoryWindows_All_types), true, &p), tr(s::HistoryWindows_Type)).on_click(cx.listener(|this, _, _, cx| {
                                    this.popup = if this.popup == Some(Popup::Type) { None } else { Some(Popup::Type) };
                                    cx.notify();
                                })),
                                &type_nav,
                                type_keys,
                                &p,
                                window,
                                cx,
                            ))
                            .when(self.popup == Some(Popup::Type), |d| sharex_ui::combo::with_drop_down(d, self.list_popup(Popup::Type, type_nav.read(cx).list(), None, 96.0, cx), 2)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(check("filter-host", tr(s::HistoryWindows_Host), a.filter_host, cx, |t, v| t.adv.filter_host = v).self_center())
                    .child({
                        // The `*` column: the box is as wide as it asks, up to this.
                        let store = self.host_box_width.clone();
                        let open = host_list.is_some();
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            // The box first, in a wrapper as wide as the box: its list is placed from the first
                            // child's bounds and is at least as wide as the wrapper.
                            .child(div().relative().flex().w(px(host_width)).max_w_full().child(host_frame).when_some(host_list, |d, list| sharex_ui::combo::with_drop_down(d, list, 2)))
                            .child(
                                gpui::canvas(
                                    move |bounds, window, _| {
                                        let width = f32::from(bounds.size.width);
                                        // An open list read the old width this frame: draw again with the new one.
                                        if store.replace(width) != width && open {
                                            window.on_next_frame(|window, _| window.refresh());
                                        }
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .inset_0(),
                            )
                    }),
            )
            // Fluent's `CheckBox` is left aligned, so it is as wide as its label (97 on the reference), not the panel.
            .child(check("filter-date", tr(s::HistoryWindows_Date_range), a.filter_date, cx, |t, v| t.adv.filter_date = v).self_start())
            .child(from_picker)
            .child(to_picker)
    }

    /// Takes `v` from the Type or Host list and closes it.
    fn pick_from_list(&mut self, popup: Popup, v: &str, window: &mut Window, cx: &mut Context<Self>) {
        match popup {
            Popup::Type => self.adv.kind = Some(v.to_string()),
            _ => self.adv.host.set_text(v.to_string(), window, cx),
        }
        self.popup = None;
        self.schedule_filter(cx);
        cx.notify();
    }

    fn list_popup(
        &self,
        popup: Popup,
        keys: sharex_ui::combo::ListKeys,
        editable: Option<(Entity<edit_combo::EditComboState>, Rc<edit_combo::EditComboKeys>)>,
        min_width: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = Theme::get(cx).palette.clone();
        let items: Vec<String> = match popup {
            Popup::Type => self.types.clone(),
            _ => self.hosts.clone(),
        };
        let selected = match popup {
            Popup::Type => self.adv.kind.as_ref().and_then(|k| items.iter().position(|i| i == k)).unwrap_or(usize::MAX),
            _ => editable.as_ref().and_then(|(_, keys)| edit_combo::matching_item(&keys.items, &self.adv.host.read(cx).value())).unwrap_or(usize::MAX),
        };
        let labels: Vec<SharedString> = items.iter().cloned().map(SharedString::from).collect();
        // `TypeFilterComboBox` and `HostFilterComboBox` get plain strings as items, so they are SemiBold `TextBlock`s.
        let list = sharex_ui::form::combo_list(
            "filter-list",
            labels,
            selected,
            min_width,
            keys,
            &p,
            by_value(cx, move |this, i: usize, window, cx| match items.get(i) {
                Some(v) => this.pick_from_list(popup, v, window, cx),
                None => {
                    this.popup = None;
                    this.schedule_filter(cx);
                    cx.notify();
                }
            }),
        );
        let list = match editable {
            Some((state, keys)) => edit_combo::list(&state, keys, list, cx).into_any_element(),
            None => list,
        };
        // Placed by `combo::with_drop_down`: Fluent's popup (`Placement="Bottom"`) opens on the box's bottom edge, centred
        // on it, so a Host list wider than the box (a long host) sticks out on both sides. `min_width` is the Host box's
        // laid-out width.
        list
    }

    /// A `DatePicker` (`FromDatePicker` or `ToDatePicker`).
    fn date_picker(&self, to: bool, date: NaiveDate, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Theme::get(cx).palette.clone();
        let set_open = by_value(cx, move |this: &mut Self, open: bool, _, cx| {
            let popup = Popup::Date { to };
            if open {
                this.popup = Some(popup);
            } else if this.popup == Some(popup) {
                this.popup = None;
            }
            cx.notify();
        });
        let on_accept = by_value(cx, move |this: &mut Self, date: Ymd, _, cx| {
            let field = if to { &mut this.adv.to } else { &mut this.adv.from };
            if let Some(d) = NaiveDate::from_ymd_opt(date.year, date.month, date.day).filter(|d| d != field) {
                *field = d;
                this.schedule_filter(cx);
                cx.notify();
            }
        });
        let picker = date_picker::DatePicker {
            date: Ymd::new(date.year(), date.month(), date.day()),
            open: self.popup == Some(Popup::Date { to }),
            order: self.date_order,
            month_names: self.month_names.clone(),
            set_open: Rc::new(set_open),
            on_accept: Rc::new(on_accept),
        };
        date_picker::date_picker(if to { "to-date" } else { "from-date" }, picker, &p, window, cx)
    }

    fn preview_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = Theme::get(cx).palette.clone();
        let item = self.primary_item().is_some();
        let mut pane = div().relative().flex_1().min_h_0();
        if !item {
            pane = pane.child(empty_state(i::POINTER_CLICK, 40.0, p.text_secondary, tr(s::HistoryWindows_Select_an_item_to_preview), &p));
        } else {
            let mut frame = div()
                .id("preview")
                .absolute()
                .inset_0()
                .overflow_hidden()
                .rounded(px(4.0))
                .scaled_border(1.0)
                .border_color(hsla(p.border))
                .cursor_pointer()
                .child(checkered(p.checker_base, p.checker_alt))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.show_selected_image(cx)));
            match &self.preview.image {
                // `Stretch="Uniform" StretchDirection="DownOnly"`, centered.
                Some((img, w, h)) => {
                    let (w, h) = (*w as f32, *h as f32);
                    frame = frame.child(
                        div().absolute().inset_0().flex().items_center().justify_center().child(
                            gpui::img(gpui::ImageSource::Render(img.clone())).max_w(px(w)).max_h(px(h)).size_full().object_fit(gpui::ObjectFit::ScaleDown),
                        ),
                    );
                }
                None => {
                    if self.preview.loading.is_none() {
                        frame = frame.child(empty_state(i::FILE, 38.0, p.text_secondary, tr(s::HistoryWindows_No_image_preview), &p));
                    }
                }
            }
            pane = pane.child(frame);
        }
        div()
            .flex_1()
            .map(|d| if self.preview_below { d.min_h(px(MIN_PREVIEW_HEIGHT)).w_full() } else { d.min_w(px(MIN_PREVIEW_WIDTH)).h_full() })
            .flex()
            .flex_col()
            .overflow_hidden()
            .when(self.advanced_visible, |d| d.child(self.advanced_panel(window, cx)))
            .child(pane)
    }
}

impl Render for HistoryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        for img in self.stale_images.drain(..) {
            let _ = window.drop_image(img);
        }
        let rows = self.filtered.len();
        self.pointer = Some(sharex_ui::list_item::pointer("history-list", |k| k.parse().is_ok_and(|r: usize| r < rows), window, cx));
        // The suggestions close when the search box loses the keyboard (`AutoCompleteBox.OnLostFocus`).
        if self.popup == Some(Popup::Search) && !self.search.read(cx).focus_handle(cx).is_focused(window) {
            self.popup = None;
            self.search_selected = None;
        }
        let title = self.window_title();
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let viewport = window.viewport_size();
        let list_width = if self.preview_below {
            // The list takes the content's whole width; keep the preview at least `MIN_PREVIEW_HEIGHT` high. The
            // toolbar's height is only known after layout, so this leaves room for it as measured at 100% (60).
            let max_list = f32::from(viewport.height) - TOOLBAR_ROW - MARGIN * 2.0 - MIN_PREVIEW_HEIGHT;
            if self.list_height > max_list {
                self.list_height = max_list.max(MIN_LIST_HEIGHT);
            }
            f32::from(viewport.width) - MARGIN * 2.0
        } else {
            // Keep the preview at least `MIN_PREVIEW_WIDTH` wide.
            let max_list = f32::from(viewport.width) - MARGIN * 3.0 - MIN_PREVIEW_WIDTH;
            if self.list_width > max_list {
                self.list_width = max_list.max(MIN_LIST_WIDTH);
            }
            self.list_width
        };
        let menu = self.menu.as_ref().map(|(pos, m)| (*pos, m.clone()));
        let modal = self.modal.is_some().then(|| self.render_modal(window, cx));
        let body = if self.grid.is_some() { self.image_layout(window, cx).into_any_element() } else { self.list_layout(list_width, window, cx).into_any_element() };
        // The list and the grid keep the keyboard focus here, so it is a node their items can claim it from.
        sharex_ui::a11y::focus_container(div().id("history-window"))
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .key_context("HistoryWindow")
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.end_drag(cx)))
            // A press on a row or card that moves past the threshold drags the selected files out, wherever the
            // pointer is by then (`OnHistoryPointerMoved`): these listeners see every move and release of the window.
            .child(sharex_ui::pointer::on_move(cx, DispatchPhase::Bubble, |this: &mut Self, e, window, cx| {
                let left_down = e.pressed_button == Some(MouseButton::Left);
                if this.file_drag.moved(e.position, left_down, sharex_ui::file_drag::HISTORY_THRESHOLD) {
                    sharex_ui::file_drag::start(window, cx, this.draggable_files());
                }
                // The Image history grid's marquee follows the pointer out of the window too.
                this.marquee_moved(e.position, left_down, cx);
            }))
            .child(sharex_ui::pointer::on_release(cx, DispatchPhase::Bubble, |this: &mut Self, e, _, cx| {
                this.file_drag.cancel();
                this.marquee_released(e.position, cx);
            }))
            .size_full()
            .relative()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            // Before the body: deferred layers of the same priority stack in the order they are laid out, so the
            // open list or date flyout in the body stays above the layer that closes it.
            .when(self.popup.is_some() && self.popup != Some(Popup::Search), |d| {
                let e = cx.entity().downgrade();
                d.child(dismiss_layer(DismissKind::Popup, move |_, cx| {
                    let _ = e.update(cx, |v, cx| v.close_overlays(cx));
                }))
            })
            // The search suggestions' popup is light-dismiss too: a press of any button outside it closes them and goes
            // no further, and the search box keeps the keyboard.
            .when(self.popup == Some(Popup::Search), |d| {
                let e = cx.entity().downgrade();
                d.child(dismiss_layer(DismissKind::Popup, move |_, cx| {
                    let _ = e.update(cx, |v, cx| v.close_search(cx));
                }))
            })
            .child(body)
            // The item and column menus are `ContextMenu`s: the press that closes them goes on (a right-click on another
            // row selects it and opens its menu).
            .when_some(menu, |d, (pos, menu)| {
                d.child(dismiss_layer(DismissKind::ContextMenu, {
                    let e = cx.entity().downgrade();
                    move |_, cx| {
                        let _ = e.update(cx, |v, cx| v.close_overlays(cx));
                    }
                }))
                .child(sharex_ui::dismiss::popup(gpui::anchored().position(pos).child(menu)).with_priority(3))
            })
            .children(modal)
            // A message box over the window, where the system does not disable it: the window takes no clicks.
            .children(sharex_ui::message_box::owner_blocker(window.window_handle(), cx))
    }
}

impl HistoryView {
    /// The History window's content: the toolbar, then the list and the preview side by side, or the preview below the
    /// list (D246).
    fn list_layout(&mut self, list_width: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let below = self.preview_below;
        let list_height = self.list_height;
        div()
            .size_full()
            .px(px(MARGIN))
            .pb(px(MARGIN))
            .flex()
            .flex_col()
            .gap(px(MARGIN))
            .child(self.toolbar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .when(below, |d| d.flex_col())
                    .child(self.list_panel(list_width, below.then_some(list_height), cx))
                    .child(
                        // `GridSplitter`.
                        div()
                            .id("splitter")
                            .flex_none()
                            .map(|d| if below { d.h(px(MARGIN)).w_full().cursor_row_resize() } else { d.w(px(MARGIN)).h_full().cursor_col_resize() })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                                    this.drag = Some(if below {
                                        Drag::SplitterBelow { start_y: f32::from(e.position.y), start_height: list_height }
                                    } else {
                                        Drag::Splitter { start_x: f32::from(e.position.x), start_width: list_width }
                                    });
                                    cx.notify();
                                }),
                            ),
                    )
                    .child(self.preview_pane(window, cx)),
            )
    }
}

/// `HistoryManager.GetHistoryItems`'s box when the history file can't be read.
fn read_error_box(path: &std::path::Path, e: &anyhow::Error) -> sharex_ui::message_box::MessageBox {
    use sharex_ui::message_box::{Buttons, Icon, MessageBox};
    let text = format!("{} {}\n\n{e:#}", tr(s::HistoryManager_ErrorOccurredWhileReadingHistoryFile), path.display());
    MessageBox::new(text, format!("ShareX - {}", tr(s::HistoryManager_Error)), Buttons::Ok).icon(Icon::Error)
}

#[cfg(test)]
mod tests {
    use super::{item_a11y, load_preview_bytes, preview_source, PreviewSource};
    use sharex_history::HistoryItem;
    use std::io::Cursor;

    #[test]
    fn load_preview_bytes_decodes_png_to_bgra_render_image() {
        let mut rgba = image::RgbaImage::new(2, 1);
        rgba.put_pixel(0, 0, image::Rgba([0x11, 0x22, 0x33, 0xff]));
        rgba.put_pixel(1, 0, image::Rgba([0xaa, 0xbb, 0xcc, 0x80]));
        let mut png_bytes = Vec::new();
        image::DynamicImage::ImageRgba8(rgba)
            .write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
            .unwrap();

        let (render_image, w, h) = load_preview_bytes(&png_bytes).unwrap();
        assert_eq!((w, h), (2, 1));
        assert_eq!(render_image.size(0), gpui::size(gpui::DevicePixels(2), gpui::DevicePixels(1)));
        let bytes = render_image.as_bytes(0).expect("BGRA frame bytes");
        assert_eq!(&bytes[0..4], &[0x33, 0x22, 0x11, 0xff]);
        assert_eq!(&bytes[4..8], &[0xcc, 0xbb, 0xaa, 0x80]);
    }

    #[test]
    fn an_image_opens_by_its_content() {
        let path = sharex_test_support::temp_path("history-content.png");
        image::RgbImage::new(4, 3).save_with_format(&path, image::ImageFormat::Jpeg).unwrap();
        let (_, width, height) = super::load_preview(&path).unwrap();
        assert_eq!((width, height), (4, 3));
    }

    #[test]
    fn load_preview_bytes_decodes_jpeg_and_rejects_invalid_bytes() {
        let mut rgb = image::RgbImage::new(4, 3);
        for p in rgb.pixels_mut() {
            *p = image::Rgb([10, 200, 30]);
        }
        let mut jpg_bytes = Vec::new();
        image::DynamicImage::ImageRgb8(rgb)
            .write_to(&mut Cursor::new(&mut jpg_bytes), image::ImageFormat::Jpeg)
            .unwrap();

        let (render_image, w, h) = load_preview_bytes(&jpg_bytes).unwrap();
        assert_eq!((w, h), (4, 3));
        assert!(render_image.as_bytes(0).is_some());

        assert!(load_preview_bytes(b"").is_err());
        assert!(load_preview_bytes(b"not an image").is_err());
    }

    #[test]
    fn preview_source_prefers_existing_local_image_then_remote_url_then_none() {
        let dir = sharex_test_support::temp_dir("history-preview");
        let img_path = dir.join("shot.png");
        let txt_path = dir.join("notes.txt");
        std::fs::write(&img_path, b"png").unwrap();
        std::fs::write(&txt_path, b"txt").unwrap();

        let local_item = HistoryItem {
            file_path: img_path.to_string_lossy().into_owned(),
            url: "https://example.com/remote.png".into(),
            ..Default::default()
        };
        assert_eq!(preview_source(&local_item), Some(PreviewSource::LocalFile(img_path)));

        let missing_local_with_url = HistoryItem {
            file_path: dir.join("missing.png").to_string_lossy().into_owned(),
            url: "  https://example.com/remote.jpg?size=large#view  ".into(),
            ..Default::default()
        };
        assert_eq!(
            preview_source(&missing_local_with_url),
            Some(PreviewSource::RemoteUrl("https://example.com/remote.jpg?size=large#view".into()))
        );

        let non_image_local_with_url = HistoryItem {
            file_path: txt_path.to_string_lossy().into_owned(),
            url: "https://example.com/fallback.webp".into(),
            ..Default::default()
        };
        assert_eq!(
            preview_source(&non_image_local_with_url),
            Some(PreviewSource::RemoteUrl("https://example.com/fallback.webp".into()))
        );

        let neither = HistoryItem {
            file_path: txt_path.to_string_lossy().into_owned(),
            url: "https://example.com/page.html".into(),
            ..Default::default()
        };
        assert_eq!(preview_source(&neither), None);

        let empty = HistoryItem::default();
        assert_eq!(preview_source(&empty), None);
    }

    #[test]
    fn preview_cancels_in_flight_token_on_cancel_and_drop() {
        use super::Preview;
        use crate::StopOnDrop;
        use std::sync::atomic::Ordering;

        let (guard, stop) = StopOnDrop::new();
        let mut preview = Preview { cancel: Some(guard), ..Default::default() };
        assert!(!stop.load(Ordering::Relaxed));
        preview.cancel = None;
        assert!(stop.load(Ordering::Relaxed));

        let (guard, stop) = StopOnDrop::new();
        preview.cancel = Some(guard);
        drop(preview);
        assert!(stop.load(Ordering::Relaxed));
    }

    #[test]
    fn an_item_is_named_after_its_file_with_the_url_read_after_it() {
        let item = HistoryItem { file_name: "shot.png".into(), url: "https://example.com/shot.png".into(), ..Default::default() };
        let a11y = item_a11y(&item, 4, true, false);
        assert_eq!(a11y.name.as_ref(), "shot.png");
        assert_eq!(a11y.description.as_deref(), Some("https://example.com/shot.png"));
        assert_eq!((a11y.index, a11y.selected, a11y.focused), (4, true, false));
        // A URL upload has no file name, so the URL names it.
        let link = HistoryItem { url: "https://example.com/page".into(), ..Default::default() };
        let a11y = item_a11y(&link, 0, false, true);
        assert_eq!((a11y.name.as_ref(), a11y.description.as_deref(), a11y.focused), ("https://example.com/page", None, true));
        // A file that was never uploaded has no URL to read.
        let local = HistoryItem { file_name: "notes.txt".into(), ..Default::default() };
        assert_eq!(item_a11y(&local, 1, false, false).description, None);
    }
}

#[cfg(test)]
mod read_error_tests {
    use super::*;

    #[test]
    fn an_unreadable_history_is_an_error_box_naming_the_file() {
        use sharex_ui::message_box::{Buttons, Icon};
        let path = std::path::Path::new("History.db");
        let mb = read_error_box(path, &anyhow::anyhow!("file is not a database"));
        assert_eq!((mb.buttons, mb.icon), (Buttons::Ok, Icon::Error));
        assert_eq!(mb.caption, format!("ShareX - {}", tr(s::HistoryManager_Error)));
        assert!(mb.text.starts_with(&format!("{} History.db\n\n", tr(s::HistoryManager_ErrorOccurredWhileReadingHistoryFile))), "{}", mb.text);
        assert!(mb.text.ends_with("file is not a database"), "{}", mb.text);
    }

    #[test]
    fn deleting_takes_the_files_and_their_items() {
        let dir = sharex_test_support::temp_path("history-delete");
        std::fs::create_dir_all(&dir).unwrap();
        let there = dir.join("there.png");
        std::fs::write(&there, b"x").unwrap();
        let item = |path: &std::path::Path| HistoryItem { file_name: "a.png".into(), file_path: path.to_string_lossy().into_owned(), ..Default::default() };
        let mut items = [item(&there), item(&dir.join("gone.png")), item(&dir.join("other.png"))];
        let db = dir.join("History.db");
        History::open(&db).unwrap().append(&mut items).unwrap();
        let [there_id, gone_id, other_id] = History::open(&db).unwrap().load().unwrap().iter().map(|i| i.id).collect::<Vec<_>>()[..] else { panic!("three items") };
        let files = [(there_id, items[0].file_path.clone()), (gone_id, items[1].file_path.clone())];

        let (deleted, errors) = super::delete_from_history(&db, vec![there_id, gone_id], &files);
        assert_eq!((deleted, errors), ([there_id, gone_id].into(), Vec::new()), "a file that is gone already is no error");
        assert!(!there.exists());
        assert_eq!(History::open(&db).unwrap().load().unwrap().iter().map(|i| i.id).collect::<Vec<_>>(), [other_id]);
    }
}
