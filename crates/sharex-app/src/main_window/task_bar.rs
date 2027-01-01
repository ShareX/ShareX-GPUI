//! The bar above the tasks (not in the C# app, D282): a search box on the left that shows only the tasks whose name or
//! URL holds its text, beside it the All, Images and Videos & GIFs filters, and on the right the
//! thumbnail and list view buttons and Clear. The filter applies with or without a search. Ctrl+F puts the keyboard in
//! the search box, and Escape there clears the search, then leaves the box for the tasks.

use super::MainWindow;
use crate::state::AppState;
use crate::tasks::TaskItem;
use gpui::component::input::{InputEvent, InputState};
use gpui::{
    div, prelude::FluentBuilder, px, App, AppContext, Context, Focusable, FontWeight, InteractiveElement, KeyDownEvent, ParentElement,
    StatefulInteractiveElement, Styled, Window,
};
use sharex_core::files::{is_image_file, is_video_file};
use sharex_core::TaskViewMode;
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr};
use sharex_theme::Palette;
use sharex_ui::border::ScaledBorder;
use sharex_ui::text_undo::SetText as _;
use sharex_ui::tooltip::TooltipExt as _;
use sharex_ui::{hsla, icon, Theme};

/// The bar's height.
pub(super) const HEIGHT: f32 = 40.0;
/// The height of the search box and the buttons.
const CONTROL_HEIGHT: f32 = 28.0;
const SEARCH_WIDTH: f32 = 240.0;

pub(super) struct TaskBar {
    search: gpui::Entity<InputState>,
    /// The search as it is matched ([`normalize`]); empty shows every task.
    query: String,
    filter: TaskFilter,
    /// The last task [`MainWindow::follow_new_task`] saw: ids only grow.
    newest: Option<u64>,
}

/// The kind of task the bar's filter shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum TaskFilter {
    #[default]
    All,
    Images,
    Videos,
}

impl TaskFilter {
    /// Whether the filter shows `task`, by its file's extension (its path, else its file name): Images takes still
    /// images, and Videos & GIFs takes videos and GIFs, which play as animations. A capture that has no file yet holds
    /// its image, so it is an image.
    fn shows(self, task: &TaskItem) -> bool {
        let name = task.file_path.clone().unwrap_or_else(|| task.file_name.clone().into());
        let gif = name.extension().is_some_and(|e| e.eq_ignore_ascii_case("gif"));
        match self {
            TaskFilter::All => true,
            TaskFilter::Images => (is_image_file(&name) && !gif) || (task.file_path.is_none() && task.image.is_some()),
            TaskFilter::Videos => is_video_file(&name) || gif,
        }
    }
}

impl TaskBar {
    pub(super) fn new(window: &mut Window, cx: &mut Context<MainWindow>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe(&search, |this: &mut MainWindow, state, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                let query = normalize(&state.read(cx).value());
                this.set_query(query, cx);
            }
        })
        .detach();
        Self { search, query: String::new(), filter: TaskFilter::All, newest: None }
    }

    /// The filter and the search box's text, for the window that takes over from this one.
    pub(super) fn kept(&self, cx: &App) -> (TaskFilter, String) {
        (self.filter, self.search.read(cx).value().to_string())
    }

    /// Sets what [`Self::kept`] gave.
    pub(super) fn restore(&mut self, filter: TaskFilter, search: &str, window: &mut Window, cx: &mut App) {
        self.filter = filter;
        self.query = normalize(search);
        self.search.set_text(search.to_string(), window, cx);
    }
}

/// The search text as it is matched: without the spaces around it, in lower case.
fn normalize(text: &str) -> String {
    text.trim().to_lowercase()
}

/// Whether the search `query` ([`normalize`]d) and `filter` show `task`: the filter takes its kind, and its title (the
/// file name) or its URL holds the search, whatever the case. An empty search with the All filter shows every task.
pub(super) fn matches(task: &TaskItem, query: &str, filter: TaskFilter) -> bool {
    filter.shows(task)
        && (query.is_empty()
            || super::thumbnails::title(task).to_lowercase().contains(query)
            || super::thumbnails::result_url(task).is_some_and(|url| url.to_lowercase().contains(query)))
}

/// Whether the bar shows above the tasks (`ShowTaskBar`). While it is hidden its search and filter don't apply.
pub(super) fn is_shown(cx: &App) -> bool {
    AppState::get(cx).config.show_task_bar
}

/// The places in `AppState::tasks` of every task in the order the views list them: the newest first, or last
/// (`ShowNewestTaskFirst`).
pub(super) fn listed_indices(cx: &App) -> Vec<usize> {
    let state = AppState::get(cx);
    let mut places: Vec<usize> = (0..state.tasks.len()).collect();
    if state.config.show_newest_task_first {
        places.reverse();
    }
    places
}

impl MainWindow {
    /// [`listed_indices`] of the tasks the views show: every task, or the ones the search and the filter show.
    pub(super) fn shown_indices(&self, cx: &App) -> Vec<usize> {
        let tasks = &AppState::get(cx).tasks;
        let searching = self.is_searching(cx);
        let (query, filter) = (&self.task_bar.query, self.task_bar.filter);
        listed_indices(cx).into_iter().filter(|&index| !searching || matches(&tasks[index], query, filter)).collect()
    }

    /// Scrolls both views to the newest of the tasks they show.
    fn reveal_newest(&self, cx: &App) {
        let index = if AppState::get(cx).config.show_newest_task_first { 0 } else { self.shown_indices(cx).len().saturating_sub(1) };
        self.reveal_thumbnail_task(index);
        self.reveal_list_task(index);
    }

    /// Brings a task added since the last frame into view where new ones go to the end of the list. At the top, the views
    /// stay where they are.
    pub(super) fn follow_new_task(&mut self, cx: &App) {
        let state = AppState::get(cx);
        let newest = state.tasks.last().map(|t| t.id);
        if newest <= self.task_bar.newest {
            return;
        }
        self.task_bar.newest = newest;
        // The search may hide it.
        let shown = || self.shown_indices(cx).last().is_some_and(|&index| index + 1 == state.tasks.len());
        if !state.config.show_newest_task_first && shown() {
            self.reveal_newest(cx);
        }
    }

    /// Whether the search or the filter hides tasks, or would if there were any. Never while the bar is hidden.
    pub(super) fn is_searching(&self, cx: &App) -> bool {
        is_shown(cx) && (!self.task_bar.query.is_empty() || self.task_bar.filter != TaskFilter::All)
    }

    fn set_filter(&mut self, filter: TaskFilter, cx: &mut Context<Self>) {
        if filter == self.task_bar.filter {
            return;
        }
        self.task_bar.filter = filter;
        // As a new search: from the newest task.
        self.reveal_newest(cx);
        cx.notify();
    }

    /// Whether the keyboard is in the search box, which then takes the keys the window would use as shortcuts.
    pub(super) fn search_focused(&self, window: &Window, cx: &App) -> bool {
        self.task_bar.search.focus_handle(cx).is_focused(window)
    }

    /// Ctrl+F: the keyboard goes to the search box, with its text selected so typing replaces it.
    pub(super) fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.task_bar.search.update(cx, |s, cx| {
            s.focus(window, cx);
            s.select_all(window, cx);
        });
    }

    fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        if query == self.task_bar.query {
            return;
        }
        self.task_bar.query = query;
        // A new search starts at the newest task.
        self.reveal_newest(cx);
        cx.notify();
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.task_bar.search.set_text("", window, cx);
        self.set_query(String::new(), cx);
    }

    /// Escape in the search box clears it, and in an empty box gives the keyboard back to the tasks. Either way the
    /// window doesn't get it, where Escape would close the window.
    fn search_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if k.key != "escape" || k.modifiers.modified() {
            return;
        }
        if self.task_bar.search.read(cx).value().is_empty() {
            window.focus(&self.focus, cx);
        } else {
            self.clear_search(window, cx);
        }
        cx.stop_propagation();
    }

    /// The bar: the search box on the left, the view buttons and Clear on the right. Nothing while it is hidden.
    pub(super) fn task_bar(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<gpui::Stateful<gpui::Div>> {
        if !is_shown(cx) {
            return None;
        }
        let p = Theme::get(cx).palette.clone();
        let list = super::is_list_view(cx);
        let has_tasks = !AppState::get(cx).tasks.is_empty();
        let search = self.task_bar.search.clone();
        let searching = !search.read(cx).value().is_empty();
        let focused = search.focus_handle(cx).is_focused(window);
        let label = tr(m::MainWindow_SearchTasks);
        // Its own frame rather than a `TextBox`'s, whose fill is the bar's: sunk into the bar, in the fill behind a
        // thumbnail with the control border, which takes the accent while the box has the keyboard.
        let search_box = sharex_ui::content_text(div())
            .w(px(SEARCH_WIDTH))
            .h(px(CONTROL_HEIGHT))
            .flex()
            .items_center()
            .rounded(px(4.0))
            .scaled_border(1.0)
            .border_color(hsla(if focused { p.accent_border } else { p.control_border }))
            .bg(hsla(p.background_panel))
            .font_weight(FontWeight::NORMAL)
            .text_color(hsla(p.text))
            .child(sharex_ui::text_menu::frame(true))
            .pl(px(8.0))
            .pr(px(if searching { 2.0 } else { 8.0 }))
            .gap(px(6.0))
            .capture_key_down(cx.listener(Self::search_key_down))
            .child(icon(i::SEARCH, 14.0, p.text_secondary))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .relative()
                    .child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(sharex_ui::fields::input(&search).h(px(CONTROL_HEIGHT - 2.0)), label), &search))
                    .children(sharex_ui::fields::watermark(&search, label, 1.0, cx)),
            )
            .when(searching, |d| {
                d.child(
                    bar_button("clear-search", tr(m::MainWindow_ClearSearch), i::CAPTION_CLOSE, 22.0, None, true, &p)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.clear_search(window, cx);
                            let handle = this.task_bar.search.focus_handle(cx);
                            window.focus(&handle, cx);
                        })),
                )
            });
        let filter = self.task_bar.filter;
        // Each filter shows how many tasks it would show with the search as it is.
        let count = |value: TaskFilter| AppState::get(cx).tasks.iter().filter(|t| matches(t, &self.task_bar.query, value)).count();
        let counts = [count(TaskFilter::All), count(TaskFilter::Images), count(TaskFilter::Videos)];
        let filter_chip = |id: &'static str, value: TaskFilter, name: &'static str, count: usize| {
            chip(id, name, count, filter == value, &p).on_click(cx.listener(move |this, _, _, cx| this.set_filter(value, cx)))
        };
        let view_button = |id: &'static str, mode: TaskViewMode, name: &'static str, key: &'static str, active: bool| {
            bar_button(id, name, key, CONTROL_HEIGHT, Some(active), true, &p)
                .on_click(cx.listener(move |_, _, _, cx| {
                    if AppState::get(cx).config.task_view_mode != mode {
                        super::switch_task_view_mode(cx);
                    }
                }))
        };
        let clear_name = tr(if list { m::MainWindow_ClearTaskList } else { m::MainWindow_ClearThumbnailView });
        let bar = div()
            .id("task-bar")
            .flex_none()
            .h(px(HEIGHT))
            .px(px(6.0))
            .flex()
            .items_center()
            .gap(px(2.0))
            // The fill of a task's thumbnail card, so the bar stands apart from the tasks under it.
            .bg(hsla(p.control_background))
            .scaled_border_b(1.0)
            .border_color(hsla(p.separator))
            .child(search_box)
            .child(
                // Cut, the last one first, only when the search box can't give up more room (a narrow window in Spanish,
                // Polish), so that the buttons after them stay in the window.
                div()
                    .ml(px(8.0))
                    .min_w_0()
                    .flex_shrink(0.001)
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(filter_chip("filter-all", TaskFilter::All, tr(m::MainWindow_FilterAll), counts[0]).flex_shrink(0.001))
                    .child(filter_chip("filter-images", TaskFilter::Images, tr(m::MainWindow_FilterImages), counts[1]).flex_shrink(0.001))
                    .child(filter_chip("filter-videos", TaskFilter::Videos, tr(m::MainWindow_FilterVideos), counts[2])),
            )
            .child(div().flex_1())
            .child(view_button("thumbnail-view", TaskViewMode::ThumbnailView, tr(m::ApplicationSettingsWindow_ThumbnailView), i::GRID, !list))
            .child(view_button("list-view", TaskViewMode::ListView, tr(m::ApplicationSettingsWindow_ListView), i::LIST_VIEW, list))
            // The text colour at a quarter strength: the theme's separator colour is too faint on the bar's fill in the light
            // theme.
            .child(div().w(px(1.0)).h(px(20.0)).mx(px(4.0)).bg(hsla(p.text.with_alpha(0x40))))
            .child(
                bar_button("clear-tasks", clear_name, i::CLEAR_LIST, CONTROL_HEIGHT, None, has_tasks, &p)
                    .when(has_tasks, |b| b.on_click(cx.listener(|_, _, _, cx| super::clear_tasks(cx)))),
            );
        Some(bar)
    }
}

/// A square icon button of the bar, `size` pixels wide and high, named and with a tooltip. A view button is a toggle
/// (`toggled`), on for the view that shows: the hover fill and the accent icon.
fn bar_button(id: &'static str, name: &'static str, key: &'static str, size: f32, toggled: Option<bool>, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    let active = toggled == Some(true);
    let hover = hsla(p.control_background_hover);
    let color = if !enabled {
        p.text_disabled
    } else if active {
        p.accent_icon
    } else {
        p.text_secondary
    };
    let mut a11y = sharex_ui::a11y::ControlA11y::button(name);
    a11y.toggled = toggled;
    let button = a11y.apply(div().id(id))
        .flex_none()
        .size(px(size))
        .rounded(px(4.0))
        .flex()
        .items_center()
        .justify_center()
        .when(active, |d| d.bg(hover))
        .when(enabled, |d| d.hover(move |s| s.bg(hover)))
        .button_tip_if_enabled(enabled, name)
        .child(icon(key, if size < CONTROL_HEIGHT { 12.0 } else { 16.0 }, color));
    sharex_ui::focus::tab_stop(button, enabled, p)
}

/// A filter of the bar: a button with its name, followed by how many tasks it shows unless that is none, and the view
/// buttons' corners; on (an accent tint and border) for the filter that applies.
fn chip(id: &'static str, name: &'static str, count: usize, on: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    let hover = hsla(p.control_background_hover);
    let mut a11y = sharex_ui::a11y::ControlA11y::button(name);
    a11y.toggled = Some(on);
    let chip = a11y
        .apply(div().id(id))
        .min_w_0()
        .h(px(CONTROL_HEIGHT))
        .px(px(10.0))
        .rounded(px(4.0))
        .flex()
        .items_center()
        .scaled_border(1.0)
        .text_size(px(12.0))
        .whitespace_nowrap()
        .map(|d| {
            if on {
                d.bg(hsla(p.accent_start.with_alpha(0x38))).border_color(hsla(p.accent_border)).text_color(hsla(p.text))
            } else {
                // A soft outline, the hover fill's colour, rather than the near-black control border.
                d.border_color(hover).text_color(hsla(p.text_secondary)).hover(move |s| s.bg(hover))
            }
        })
        .child(div().min_w_0().truncate().child(name))
        .when(count > 0, |d| d.child(div().flex_none().ml(px(6.0)).opacity(0.65).child(count.to_string())));
    sharex_ui::focus::tab_stop(chip, true, p)
}

#[cfg(test)]
mod tests {
    use super::{matches, normalize, TaskFilter};
    use crate::main_window::MainWindow;
    use crate::state::AppState;
    use crate::tasks::TaskItem;
    use gpui::{TestAppContext, VisualTestContext};
    use sharex_core::TaskViewMode;

    /// Opens the main window with 200 tasks and adds one more: gives the first and the last listed task, and how
    /// far the view was scrolled down before and after that.
    fn listed(newest_first: bool, view: TaskViewMode, cx: &mut TestAppContext) -> ((u64, u64), f32, f32) {
        let add = |id: u64, cx: &mut gpui::App| AppState::get_mut(cx).tasks.push(TaskItem { id, ..task("shot.png") });
        cx.executor().allow_parking();
        let dir = crate::test_support::temp_dir("task-order");
        cx.update(|cx| {
            gpui::init(cx);
            sharex_ui::Theme::init(cx, sharex_theme::ThemeKind::Dark);
            let mut state = AppState::load(sharex_core::AppPaths { personal_folder: dir.to_path_buf(), portable: false, sandbox: true });
            assert!(state.config.show_newest_task_first, "on until it is turned off");
            state.config.show_newest_task_first = newest_first;
            state.config.task_view_mode = view;
            state.config.auto_check_update = false;
            cx.set_global(state);
            (1..=200).for_each(|id| add(id, cx));
            crate::main_window::open(cx).unwrap();
        });
        cx.run_until_parked();
        let handle = cx.windows()[0].downcast::<MainWindow>().unwrap();
        let mut window = VisualTestContext::from_window(handle.into(), cx);
        let place = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let y = handle.update(cx, |this, _, _| {
                let scroll = if view == TaskViewMode::ListView { &this.task_list.scroll } else { &this.thumbnails.scroll };
                -f32::from(scroll.0.borrow().base_handle.offset().y)
            });
            y.unwrap()
        };
        let before = place(&mut window);
        window.update(|window, cx| {
            add(201, cx);
            window.refresh();
        });
        let after = place(&mut window);
        let ids = handle.update(&mut window, |this, _, cx| this.ordered_ids(cx)).unwrap();
        ((ids[0], ids[200]), before, after)
    }

    #[gpui::test]
    fn the_newest_task_is_first_and_the_list_stays_at_its_top(cx: &mut TestAppContext) {
        assert_eq!(listed(true, TaskViewMode::ListView, cx), ((201, 1), 0.0, 0.0));
    }

    #[gpui::test]
    fn the_newest_task_can_be_last_and_the_list_follows_it(cx: &mut TestAppContext) {
        let (ends, before, after) = listed(false, TaskViewMode::ListView, cx);
        assert_eq!(ends, (1, 201));
        assert!(before > 0.0 && after > before, "{before} {after}");
    }

    #[gpui::test]
    fn the_thumbnails_follow_the_newest_task_too(cx: &mut TestAppContext) {
        let (ends, before, after) = listed(false, TaskViewMode::ThumbnailView, cx);
        assert_eq!(ends, (1, 201));
        assert!(before > 0.0 && after >= before, "{before} {after}");
    }

    fn task(file_name: &str) -> TaskItem {
        TaskItem::new(1, file_name.to_string(), None, sharex_uploaders::DataKind::Image, sharex_core::TaskStatus::Completed, None)
    }

    #[test]
    fn the_search_ignores_case_and_surrounding_spaces() {
        assert_eq!(normalize("  Firefox "), "firefox");
        assert!(matches(&task("firefox_Rt5mWq1Zc8.png"), &normalize("FIREFOX"), TaskFilter::All));
        assert!(matches(&task("firefox_Rt5mWq1Zc8.png"), &normalize(" .png"), TaskFilter::All));
        assert!(!matches(&task("firefox_Rt5mWq1Zc8.png"), &normalize("chrome"), TaskFilter::All));
    }

    #[test]
    fn an_empty_search_shows_every_task() {
        assert!(matches(&task("anything.png"), &normalize("   "), TaskFilter::All));
    }

    #[test]
    fn the_filter_works_with_or_without_a_search() {
        let (image, video) = (task("shot.png"), task("clip.mp4"));
        assert!(matches(&image, "", TaskFilter::Images));
        assert!(!matches(&video, "", TaskFilter::Images));
        assert!(matches(&video, "", TaskFilter::Videos));
        assert!(!matches(&image, "", TaskFilter::Videos));
        assert!(matches(&video, "clip", TaskFilter::Videos));
        assert!(!matches(&video, "shot", TaskFilter::Videos));
    }

    #[test]
    fn a_gif_is_with_the_videos_not_the_images() {
        let gif = task("Discord_Hx2cNv7Qr5.GIF");
        assert!(matches(&gif, "", TaskFilter::Videos));
        assert!(!matches(&gif, "", TaskFilter::Images));
        assert!(matches(&gif, "", TaskFilter::All));
    }
}
