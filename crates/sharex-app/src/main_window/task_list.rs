//! The task list view (`TaskViewMode.ListView`): the `TaskList` of `MainWindow.axaml` with its column header,
//! `TaskListColumnLayout`, the `List*` properties of `ThumbnailItemViewModel` and the row handlers of
//! `MainWindow.axaml.cs`.
//!
//! Rows are 25px high (22px in the reference) and only the rows on screen are built, as the reference's `VirtualizingStackPanel` does. The
//! six fixed columns can be resized from the header; the URL column fills the rest of the row.

use sharex_ui::border::ScaledBorder;
use sharex_ui::tooltip::TooltipExt as _;
use super::selection::NavKey;
use super::thumbnails::{focus_brushes, result_url, title};
use super::MainWindow;
use crate::state::AppState;
use crate::tasks::TaskItem;
use gpui::{
    div, prelude::FluentBuilder, px, uniform_list, AnyElement, Context, FontWeight, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, ParentElement, ScrollStrategy, SharedString, Styled, Window,
};
use sharex_core::locale::decimal;
use sharex_core::TaskStatus;
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr};
use sharex_theme::Rgba8;
use sharex_ui::{hsla, icon, Theme};
use sharex_uploaders::DataKind;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

/// `TaskListColumnLayout`: no column gets narrower than 24px.
const MIN_COLUMN_WIDTH: f32 = 24.0;
/// The status icon column in front of the resizable ones.
const STATUS_ICON_WIDTH: f32 = 22.0;
/// Filename, Status, Progress, Speed, Elapsed and Remaining.
const DEFAULT_WIDTHS: [f32; 6] = [150.0, 65.0, 125.0, 80.0, 55.0, 70.0];
const COLUMN_COUNT: usize = DEFAULT_WIDTHS.len();
/// `Border.task-list-header` is 24px high; 28px here for a little more room. A 1px separator runs along the bottom.
const HEADER_HEIGHT: f32 = 28.0;
/// `Border.task-row` is 22px high; 25px here for a little more room.
const ROW_HEIGHT: f32 = 25.0;
/// `TextBlock.task-header` and `TextBlock.task-cell`: 12px with 4px padding on both sides.
const CELL_FONT_SIZE: f32 = 12.0;
const CELL_PADDING: f32 = 4.0;
/// `controls|IconPresenter.task-status`: `FontSize="13"`.
const STATUS_ICON_SIZE: f32 = 13.0;
/// `Thumb.column-resizer`: 7px wide, reaching 4px past the column's right edge, with a 1px separator in its middle
/// 5px from the top and bottom.
const RESIZER_WIDTH: f32 = 7.0;
const RESIZER_OVERHANG: f32 = 4.0;
const RESIZER_LINE_INSET: f32 = 5.0;
/// `controls|IconPresenter.task-status.failed`.
const FAILED_ICON: Rgba8 = Rgba8::rgb(0xC65F5F);

/// The widths of the resizable columns (`TaskListColumnLayout`). The URL column is not stored: it fills the remaining
/// space.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ColumnLayout {
    widths: [f32; COLUMN_COUNT],
}

impl Default for ColumnLayout {
    fn default() -> Self {
        Self { widths: DEFAULT_WIDTHS }
    }
}

impl ColumnLayout {
    /// `Load`: a stored width that is missing or not positive takes the default, and none is narrower than 24px.
    pub(super) fn load(widths: &[i32]) -> Self {
        let mut layout = Self::default();
        for (i, width) in layout.widths.iter_mut().enumerate() {
            if let Some(&stored) = widths.get(i).filter(|&&w| w > 0) {
                *width = (stored as f32).max(MIN_COLUMN_WIDTH);
            }
        }
        layout
    }

    pub(super) fn width(&self, column: usize) -> f32 {
        self.widths[column]
    }

    /// Sets a column's width, never under 24px (`Resize`). Returns whether it changed.
    pub(super) fn set_width(&mut self, column: usize, width: f32) -> bool {
        let Some(current) = self.widths.get_mut(column) else { return false };
        let width = width.max(MIN_COLUMN_WIDTH);
        let changed = *current != width;
        *current = width;
        changed
    }

    /// Rows and the header never get narrower than their fixed columns, so a narrow list clips the columns instead
    /// of squeezing them (`MinRowWidth`).
    pub(super) fn min_row_width(&self) -> f32 {
        STATUS_ICON_WIDTH + self.widths.iter().sum::<f32>()
    }

    /// The widths as stored in `TaskListViewColumnWidths` (`ToSettings`, `Math.Round` half to even).
    pub(super) fn to_settings(&self) -> Vec<i32> {
        self.widths.iter().map(|w| w.round_ties_even() as i32).collect()
    }
}

/// What a row shows (`ListStatusIcon`, `ListStatus`, `ListProgress`, `ListSpeed`, `ListElapsed`, `ListRemaining` and
/// `ListUrl`). The transfer columns keep their last values once a task finishes, as in the ShareX 21 task list, so
/// each refresh starts from the previous values.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct RowCells {
    pub(super) status_icon: &'static str,
    pub(super) status: String,
    pub(super) progress: String,
    pub(super) speed: String,
    pub(super) elapsed: String,
    pub(super) remaining: String,
    pub(super) url: String,
}

/// `TaskInfo.Status`, which the task pipeline doesn't keep, from the task's state: "Preparing" for captures and text
/// before their upload starts and "Starting" for files and URLs (`Prepare`), "Downloading" while a download and
/// upload task downloads its file (`DownloadFromURL`), "Uploading" once the upload has started (`DoUploadJob`), then
/// "Stopping", "Stopped", "Error" or "Done" (`Stop`, `OnTaskCompleted`).
pub(super) fn status_text(task: &TaskItem) -> String {
    let key = match task.status {
        TaskStatus::InQueue => return String::new(),
        // `upload::start` keeps a download and upload task `Preparing` while it downloads. It has its file once the server
        // has named it: before that it is "Starting". A local file waiting on a warning is "Starting" too (`downloading`
        // is false for it).
        TaskStatus::Preparing if task.downloading && task.file_path.is_some() => m::UploadTask_DownloadAndUpload_Downloading,
        TaskStatus::Working if task.upload_cancel.is_some() => m::UploadTask_DoUploadJob_Uploading,
        // `TaskJob.Job` (a capture, which has its image before it has a file) and `TaskJob.TextUpload`.
        TaskStatus::Preparing | TaskStatus::Working if task.data_kind == DataKind::Text || (task.image.is_some() && task.file_path.is_none()) => {
            m::UploadTask_Prepare_Preparing
        }
        TaskStatus::Preparing | TaskStatus::Working => m::UploadTask_Prepare_Starting,
        TaskStatus::Stopping => m::UploadTask_Stop_Stopping,
        TaskStatus::Stopped => m::UploadTask_OnUploadCompleted_Stopped,
        TaskStatus::Failed => m::TaskManager_task_UploadCompleted_Error,
        TaskStatus::Completed => m::UploadTask_OnUploadCompleted_Done,
        TaskStatus::History => m::TaskListView_History,
    };
    tr(key).to_string()
}

/// `TaskInfo.ToString`: the result URL, else the file path.
fn info_text(task: &TaskItem) -> String {
    match result_url(task) {
        Some(url) => url.to_string(),
        None => task.file_path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
    }
}

/// `RefreshListColumns`: updates `cells` for the task's current state.
pub(super) fn refresh_cells(cells: &mut RowCells, task: &TaskItem, binary_units: bool) {
    let status = task.status;
    cells.status_icon = match status {
        TaskStatus::InQueue => i::CLOCK,
        TaskStatus::Preparing | TaskStatus::Working | TaskStatus::Stopping => i::UPLOAD,
        TaskStatus::Stopped => i::CIRCLE_STOP,
        TaskStatus::Failed => i::CIRCLE_X,
        TaskStatus::History => i::HISTORY,
        TaskStatus::Completed => i::CIRCLE_CHECK,
    };

    if status == TaskStatus::History {
        cells.status = tr(m::TaskListView_History).to_string();
        // `TaskEndTime.ToString()`: a history task's time is the one it was listed with.
        cells.progress = sharex_core::locale::date_time(&task.started.naive_local());
        cells.url = info_text(task);
        return;
    }

    if status == TaskStatus::InQueue {
        cells.status = tr(m::TaskListView_InQueue).to_string();
        return;
    }

    // The transfer columns show the last progress the upload reported, which the task keeps once it ends: the
    // reference updates them on every progress report while working, so they hold that report afterwards even when
    // this view was not drawn in between.
    let progress = task.progress.as_ref().filter(|p| p.length > 0);
    if let Some(progress) = progress {
        cells.progress = format!("{} / {}", size_string(progress.position, binary_units), size_string(progress.length, binary_units));
        if progress.speed > 0.0 {
            cells.speed = format!("{}/s", size_string(progress.speed as u64, binary_units));
        }
        cells.elapsed = proper_time_span(progress.elapsed);
        cells.remaining = proper_time_span(progress.remaining().unwrap_or_default());
    }
    cells.status = match progress.filter(|_| status == TaskStatus::Working) {
        // `{0:0.0}%` and `ToDecimalString` in the current culture: the region's decimal separator.
        Some(progress) => format!("{}%", decimal(progress.percentage(), 1)),
        None => status_text(task),
    };

    match status {
        TaskStatus::Failed => cells.url.clear(),
        TaskStatus::Completed | TaskStatus::Stopped => cells.url = info_text(task),
        _ => {}
    }
}

/// `NumberExtensions.ToSizeString` with two decimals: bytes below 1000 (1024 with binary units), else the size in
/// the largest unit that keeps it at least 1, rounded half away from zero as .NET's `"0.00"` format, with the
/// region's decimal separator.
pub(crate) fn size_string(bytes: u64, binary: bool) -> String {
    const DECIMAL: [&str; 7] = ["B", "KB", "MB", "GB", "TB", "PB", "EB"];
    const BINARY: [&str; 7] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    let step: u64 = if binary { 1024 } else { 1000 };
    if bytes < step {
        return format!("{bytes} B");
    }
    // `(int)Math.Floor(Math.Log(size, bytes))`.
    let place = ((bytes as f64).ln() / (step as f64).ln()).floor().clamp(1.0, 6.0) as i32;
    let number = bytes as f64 / (step as f64).powi(place);
    let suffix = if binary { BINARY[place as usize] } else { DECIMAL[place as usize] };
    format!("{} {suffix}", decimal(number, 2))
}

/// `Helpers.ProperTimeSpan`: minutes and seconds, with the whole hours in front once there are any.
pub(super) fn proper_time_span(span: Duration) -> String {
    let seconds = span.as_secs();
    let time = format!("{:02}:{:02}", seconds / 60 % 60, seconds % 60);
    match seconds / 3600 {
        0 => time,
        hours => format!("{hours}:{time}"),
    }
}

/// What a double-click on a row opens (`UploadInfoManager.TryOpen`): the shortened URL, else the URL, else the file
/// when its path has an extension (`IsFilePathValid`).
#[derive(Clone, Debug, PartialEq)]
pub(super) enum OpenCommand {
    Url(String),
    File(PathBuf),
}

impl OpenCommand {
    fn run(self, cx: &mut gpui::App) {
        match self {
            OpenCommand::Url(url) => sharex_core::shell::open_url(&url),
            OpenCommand::File(path) => crate::tasks::open_file(&path, cx),
        }
    }
}

pub(super) fn try_open_command(task: &TaskItem) -> Option<OpenCommand> {
    if let Some(url) = result_url(task) {
        return Some(OpenCommand::Url(url.to_string()));
    }
    task.file_path.as_deref().filter(|p| p.extension().is_some_and(|e| !e.is_empty())).map(|p| OpenCommand::File(p.to_path_buf()))
}

/// A column being resized from the header: the pointer's x and the column's width when the drag started.
#[derive(Clone, Copy, Debug)]
struct ColumnDrag {
    column: usize,
    start_x: f32,
    start_width: f32,
}

/// The state of the list view.
#[derive(Default)]
pub(super) struct TaskListView {
    columns: ColumnLayout,
    /// What each task's row last showed, which the next refresh starts from.
    cells: HashMap<u64, RowCells>,
    drag: Option<ColumnDrag>,
    scroll: gpui::UniformListScrollHandle,
    /// The row under the pointer and the row a left press is held on, by task id; set at each render (#745).
    pointer: Option<gpui::Entity<sharex_ui::list_item::ListPointer>>,
}

impl TaskListView {
    /// The view with the stored column widths (`TaskListColumns.Load`).
    pub(super) fn new(widths: &[i32]) -> Self {
        Self { columns: ColumnLayout::load(widths), ..Default::default() }
    }

}

impl MainWindow {
    /// Updates every row's cells and forgets the rows of tasks that are no longer listed.
    pub(super) fn refresh_rows(&mut self, cx: &mut Context<Self>) {
        let state = AppState::get(cx);
        let binary = state.config.binary_units;
        let ids: std::collections::HashSet<u64> = state.tasks.iter().map(|t| t.id).collect();
        let cells = &mut self.task_list.cells;
        cells.retain(|id, _| ids.contains(id));
        for task in &state.tasks {
            refresh_cells(cells.entry(task.id).or_default(), task, binary);
        }
    }

    /// Scrolls the list until the task at `index` is in view (`ScrollTaskIntoView`).
    pub(super) fn reveal_list_task(&self, index: usize) {
        self.task_list.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
    }

    /// Up, Down, Home and End while the list view has focus (`TryMoveListSelection`; Left and Right do nothing here).
    pub(super) fn list_key(&mut self, key: NavKey, extend: bool, cx: &mut Context<Self>) {
        if matches!(key, NavKey::Left | NavKey::Right) {
            return;
        }
        if let Some(index) = self.move_selection(key, extend, cx) {
            self.task_list.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
    }

    /// Follows the pointer while a column is resized (`OnTaskListColumnDragDelta`).
    pub(super) fn list_column_drag(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = self.task_list.drag else { return };
        if e.pressed_button != Some(MouseButton::Left) {
            self.end_list_column_drag(cx);
            return;
        }
        if self.task_list.columns.set_width(drag.column, drag.start_width + f32::from(e.position.x) - drag.start_x) {
            cx.notify();
        }
    }

    /// Stores the widths when a resize ends (`OnTaskListColumnDragCompleted`).
    pub(super) fn end_list_column_drag(&mut self, cx: &mut Context<Self>) {
        if self.task_list.drag.take().is_some() {
            AppState::get_mut(cx).config.task_list_view_column_widths = self.task_list.columns.to_settings();
            cx.notify();
        }
    }

    /// The list view: the column header (`ShowColumns`) over the rows.
    pub(super) fn task_list_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        self.refresh_rows(cx);
        let show_columns = AppState::get(cx).config.show_columns;
        let ids = self.ordered_ids(cx);
        let count = ids.len();
        let ids: std::collections::HashSet<u64> = ids.into_iter().collect();
        let pointer = sharex_ui::list_item::pointer("task-rows", |k| k.parse::<u64>().is_ok_and(|id| ids.contains(&id)), window, cx);
        self.task_list.pointer = Some(pointer.clone());
        let list = uniform_list("task-rows", count, cx.processor(|this, range, window, cx| this.task_rows(range, window, cx)))
            .track_scroll(&self.task_list.scroll)
            .size_full();
        let list = sharex_ui::scroll_bar::reserve(list, &self.task_list.scroll, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .when(show_columns, |d| d.child(self.list_header(cx)))
            // The rows are announced as the items of a list.
            .child(
                sharex_ui::a11y::list(div().id("task-list"))
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(list)
                    .child(sharex_ui::scroll_bar::vertical(&self.task_list.scroll))
                    .child(sharex_ui::list_item::exit_tracker(&pointer)),
            )
    }

    /// `Border.task-list-header`: the column titles, each with a resize handle on its right edge.
    fn list_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = Theme::get(cx).palette.clone();
        let titles = [
            m::TaskListView_Filename,
            m::TaskListView_Status,
            m::TaskListView_Progress,
            m::TaskListView_Speed,
            m::TaskListView_Elapsed,
            m::TaskListView_Remaining,
        ];
        // Avalonia puts the 16px text box on whole pixels 4px down the 23px header; GPUI would centre it 3.5px down.
        let header_text = |text: SharedString| div().h_full().px(px(CELL_PADDING)).pt(px(1.0)).line_height(px(HEADER_HEIGHT - 2.0)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(text);
        let columns = &self.task_list.columns;
        let mut line = div().relative().h_full().flex().min_w(px(columns.min_row_width())).child(div().flex_none().w(px(STATUS_ICON_WIDTH)));
        for (column, title) in titles.into_iter().enumerate() {
            line = line.child(header_text(tr(title).into()).flex_none().w(px(columns.width(column))));
        }
        line = line.child(header_text(tr(m::TaskListView_URL).into()).flex_1().min_w_0());
        // The resize handles go over all the titles, so the part of a handle past its column's edge is not under the
        // next title.
        let mut edge = STATUS_ICON_WIDTH;
        for column in 0..COLUMN_COUNT {
            edge += columns.width(column);
            line = line.child(
                div()
                    .id(("task-column-resizer", column))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(edge + RESIZER_OVERHANG - RESIZER_WIDTH))
                    .w(px(RESIZER_WIDTH))
                    .cursor_col_resize()
                    .flex()
                    .justify_center()
                    .py(px(RESIZER_LINE_INSET))
                    .child(div().w(px(1.0)).h_full().bg(hsla(p.separator)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            let start_width = this.task_list.columns.width(column);
                            this.task_list.drag = Some(ColumnDrag { column, start_x: f32::from(e.position.x), start_width });
                            cx.stop_propagation();
                        }),
                    ),
            );
        }
        div()
            .id("task-list-header")
            .flex_none()
            .h(px(HEADER_HEIGHT))
            .overflow_hidden()
            .bg(hsla(p.background_toolbar))
            .scaled_border_b(1.0)
            .border_color(hsla(p.separator))
            .text_size(px(CELL_FONT_SIZE))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .child(line)
    }

    /// The rows in `range`, newest first.
    fn task_rows(&mut self, range: std::ops::Range<usize>, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let shown = self.shown_indices(cx);
        let tasks = &AppState::get(cx).tasks;
        let rows: Vec<TaskItem> = range.filter_map(|index| shown.get(index).map(|&i| tasks[i].clone())).collect();
        rows.into_iter().map(|task| self.task_row(task, window, cx)).collect()
    }

    /// `Border.task-row`: the status icon and a cell for each column.
    fn task_row(&mut self, task: TaskItem, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Theme::get(cx).palette.clone();
        let id = task.id;
        let columns = self.task_list.columns.clone();
        let cells = self.task_list.cells.get(&id).cloned().unwrap_or_default();
        let selected = self.selection.selection.is_selected(id);
        let keyboard_focused = self.selection.keyboard_focus == Some(id) && self.focus.is_focused(window);
        // `Border.task-row.selected` takes the accent fill and accent text over the hover and failure colours.
        let text = if selected { p.accent_foreground } else { p.text };
        let icon_color = if selected {
            p.accent_foreground
        } else if task.status == TaskStatus::Failed {
            FAILED_ICON
        } else {
            p.text_secondary
        };
        let cell = |value: String, width: Option<f32>| {
            let d = div().h_full().px(px(CELL_PADDING)).line_height(px(ROW_HEIGHT)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(value);
            match width {
                Some(w) => d.flex_none().w(px(w)),
                None => d.flex_1().min_w_0(),
            }
        };
        let title_text = title(&task);
        let title_tip = SharedString::from(title_text.clone());
        let a11y_name = title_tip.clone();
        let url_tip = (!cells.url.is_empty()).then(|| SharedString::from(cells.url.clone()));
        let hover_bg = hsla(p.control_background_hover);
        let pointer_over = self.task_list.pointer.as_ref().is_some_and(|pointer| sharex_ui::list_item::is_pointer_over(&id.to_string(), pointer, window, cx));
        let line = div()
            .h_full()
            .flex()
            .min_w(px(columns.min_row_width()))
            .child(div().flex_none().w(px(STATUS_ICON_WIDTH)).h_full().flex().items_center().justify_center().child(icon(cells.status_icon, STATUS_ICON_SIZE, icon_color)))
            .child(
                cell(title_text, Some(columns.width(0)))
                    .id(("task-row-title", id as usize))
                    .tip(title_tip),
            )
            .child(cell(cells.status, Some(columns.width(1))))
            .child(cell(cells.progress, Some(columns.width(2))))
            .child(cell(cells.speed, Some(columns.width(3))))
            .child(cell(cells.elapsed, Some(columns.width(4))))
            .child(cell(cells.remaining, Some(columns.width(5))))
            .child(
                cell(cells.url, None)
                    .id(("task-row-url", id as usize))
                    .when_some(url_tip, |d, tip| d.tip(tip)),
            );
        // `TaskTile`: a list item named after its file, focused when the arrow keys move to it (`FocusTaskItem`).
        sharex_ui::a11y::list_item(div().id(("task-row", id as usize)), a11y_name, keyboard_focused, Self::focus_task_listener(id, cx))
            .relative()
            .h(px(ROW_HEIGHT))
            .overflow_hidden()
            .text_size(px(CELL_FONT_SIZE))
            .font_weight(FontWeight::NORMAL)
            .text_color(hsla(text))
            .when(selected, |d| d.bg(hsla(p.accent_start)))
            // `Border.task-row:pointerover`, which a key press doesn't drop and a press held on another row holds off.
            .when(!selected && pointer_over, |d| d.bg(hover_bg))
            .children(self.task_list.pointer.as_ref().map(|pointer| sharex_ui::list_item::pointer_area(id.to_string().into(), pointer)))
            .child(line)
            .child(self.task_menu.task_recorder(id, 0.0))
            .when(keyboard_focused, |d| d.child(row_focus_adorner(&p)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                this.press_task(id, &e.modifiers, e.position, window, cx);
                // `OnTaskRowDoubleTapped`: Avalonia raises `DoubleTapped` on the second press, so the row opens then,
                // not on its release (#763); not with Ctrl or Shift held.
                if e.click_count == 2 && !this.selection.suppress_click {
                    let command = AppState::get(cx).tasks.iter().find(|t| t.id == id).and_then(try_open_command);
                    if let Some(command) = command {
                        command.run(cx);
                    }
                }
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, _: &MouseDownEvent, window, cx| this.right_press_task(id, window, cx)))
            .on_mouse_up(MouseButton::Right, cx.listener(|this, e: &gpui::MouseUpEvent, window, cx| this.release_task_right(e.position, window, cx)))
            .into_any_element()
    }
}

/// Fluent's focus adorner on a row focused from the keyboard: a 2px primary border over the row's edge with a 1px
/// secondary border inside it.
fn row_focus_adorner(p: &sharex_theme::Palette) -> impl IntoElement {
    let (primary, secondary) = focus_brushes(p);
    div().absolute().inset_0().scaled_border(2.0).border_color(hsla(primary)).child(div().size_full().scaled_border(1.0).border_color(hsla(secondary)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_uploaders::Progress;

    /// `text` with the region's decimal separator, as `locale::decimal` writes it.
    fn r(text: &str) -> String {
        let separator = decimal(0.5, 1).chars().nth(1).unwrap();
        text.replace('.', &separator.to_string())
    }

    fn task(id: u64) -> TaskItem {
        TaskItem::new(id, String::new(), None, DataKind::File, TaskStatus::Completed, None)
    }

    #[test]
    fn column_widths_load_resize_and_store() {
        let layout = ColumnLayout::default();
        assert_eq!(layout.to_settings(), vec![150, 65, 125, 80, 55, 70]);
        assert_eq!(layout.min_row_width(), 22.0 + 545.0);
        // Missing and non-positive widths take the default; small ones the minimum.
        let mut layout = ColumnLayout::load(&[200, 0, -3, 10]);
        assert_eq!(layout.to_settings(), vec![200, 65, 125, 24, 55, 70]);
        assert!(layout.set_width(0, 10.0));
        assert_eq!(layout.width(0), 24.0);
        assert!(!layout.set_width(0, 3.0));
        assert!(!layout.set_width(9, 100.0));
        // `Math.Round` rounds half to even.
        layout.set_width(1, 64.5);
        layout.set_width(2, 125.5);
        assert_eq!(&layout.to_settings()[1..3], &[64, 126]);
    }

    #[test]
    fn sizes_like_to_size_string() {
        assert_eq!(size_string(0, false), "0 B");
        assert_eq!(size_string(999, false), "999 B");
        assert_eq!(size_string(1000, false), r("1.00 KB"));
        assert_eq!(size_string(1023, true), "1023 B");
        assert_eq!(size_string(1536, true), r("1.50 KiB"));
        assert_eq!(size_string(1_234_567, false), r("1.23 MB"));
        assert_eq!(size_string(1_125, false), r("1.13 KB"));
        assert_eq!(size_string(5 * 1024 * 1024 * 1024, true), r("5.00 GiB"));
    }

    #[test]
    fn time_spans_like_proper_time_span() {
        assert_eq!(proper_time_span(Duration::ZERO), "00:00");
        assert_eq!(proper_time_span(Duration::from_millis(65_900)), "01:05");
        assert_eq!(proper_time_span(Duration::from_secs(3599)), "59:59");
        assert_eq!(proper_time_span(Duration::from_secs(3600 + 61)), "1:01:01");
        assert_eq!(proper_time_span(Duration::from_secs(26 * 3600)), "26:00:00");
    }

    #[test]
    fn status_text_follows_the_task() {
        let mut t = task(1);
        assert_eq!(status_text(&t), tr(m::UploadTask_OnUploadCompleted_Done));
        t.status = TaskStatus::Failed;
        assert_eq!(status_text(&t), tr(m::TaskManager_task_UploadCompleted_Error));
        t.status = TaskStatus::Stopped;
        assert_eq!(status_text(&t), tr(m::UploadTask_OnUploadCompleted_Stopped));
        // A file upload starts; a capture (an image without a file yet) and text prepare.
        t.status = TaskStatus::Working;
        assert_eq!(status_text(&t), tr(m::UploadTask_Prepare_Starting));
        t.image = Some(std::sync::Arc::new(image::RgbaImage::new(1, 1)));
        assert_eq!(status_text(&t), tr(m::UploadTask_Prepare_Preparing));
        t.image = None;
        t.data_kind = DataKind::Text;
        assert_eq!(status_text(&t), tr(m::UploadTask_Prepare_Preparing));
        t.upload_cancel = Some(Default::default());
        assert_eq!(status_text(&t), tr(m::UploadTask_DoUploadJob_Uploading));
        // A download and upload task downloads while it is preparing, then uploads.
        t.status = TaskStatus::Preparing;
        t.file_path = Some(PathBuf::from("a.png"));
        t.downloading = true;
        assert_eq!(status_text(&t), tr(m::UploadTask_DownloadAndUpload_Downloading));
        t.status = TaskStatus::Stopping;
        assert_eq!(status_text(&t), tr(m::UploadTask_Stop_Stopping));
    }

    #[test]
    fn a_local_file_waiting_on_the_warning_is_starting_not_downloading() {
        // `upload::start` gives a local file a stop flag and its path while the large-file warning waits: "Starting".
        // Only a download task (`downloading`) reads "Downloading" while it has its path.
        let mut t = task(1);
        t.status = TaskStatus::Preparing;
        t.upload_cancel = Some(Default::default());
        t.file_path = Some(PathBuf::from("big.iso"));
        t.data_kind = DataKind::File;
        assert!(!t.downloading);
        assert_eq!(status_text(&t), tr(m::UploadTask_Prepare_Starting));
        // The same row as a download reads "Downloading" once it has its path.
        t.downloading = true;
        assert_eq!(status_text(&t), tr(m::UploadTask_DownloadAndUpload_Downloading));
        // A download that is still waiting for the server's name reads "Starting" (no path yet).
        t.file_path = None;
        assert_eq!(status_text(&t), tr(m::UploadTask_Prepare_Starting));
    }

    #[test]
    fn a_download_task_is_starting_while_the_server_names_the_file() {
        // `CreateDownloadTask` lists the task before `DownloadFromURL` asks for the name: preparing, with a stop flag
        // and no file; it reads "Starting" until the file is named, then "Downloading".
        let mut t = task(1);
        t.file_name = "from-url.png".into();
        let cancel = crate::upload_jobs::begin_download_row(&mut t);
        assert_eq!(status_text(&t), tr(m::UploadTask_Prepare_Starting));
        let mut cells = RowCells::default();
        refresh_cells(&mut cells, &t, false);
        assert_eq!((cells.progress.as_str(), cells.speed.as_str()), ("", ""));
        assert!(crate::upload_jobs::finish_head(&mut t, "a.png".into(), Some(PathBuf::from("/s/a.png")), DataKind::Image));
        assert_eq!(status_text(&t), tr(m::UploadTask_DownloadAndUpload_Downloading));
        // A stop during the request ends it Stopped.
        let mut stopped = task(2);
        let flag = crate::upload_jobs::begin_download_row(&mut stopped);
        flag.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(!crate::upload_jobs::finish_head(&mut stopped, "a.png".into(), Some(PathBuf::from("/s/a.png")), DataKind::Image));
        assert_eq!(status_text(&stopped), tr(m::UploadTask_OnUploadCompleted_Stopped));
        drop(cancel);
    }

    #[test]
    fn a_download_shows_downloading_without_progress() {
        let mut t = task(1);
        t.file_path = Some(PathBuf::from("a.png"));
        t.status = TaskStatus::Preparing;
        t.upload_cancel = Some(Default::default());
        t.downloading = true;
        let mut cells = RowCells::default();
        refresh_cells(&mut cells, &t, false);
        assert_eq!(cells.status_icon, i::UPLOAD);
        assert_eq!(cells.status, tr(m::UploadTask_DownloadAndUpload_Downloading));
        assert_eq!((cells.progress.as_str(), cells.speed.as_str(), cells.elapsed.as_str(), cells.remaining.as_str()), ("", "", "", ""));
        // The upload's first report replaces it once the task is working.
        t.status = TaskStatus::Working;
        refresh_cells(&mut cells, &t, false);
        assert_eq!(cells.status, tr(m::UploadTask_DoUploadJob_Uploading));
        t.progress = Some(Progress { position: 1, length: 4, speed: 0.0, elapsed: Duration::from_millis(300) });
        refresh_cells(&mut cells, &t, false);
        assert_eq!(cells.status, r("25.0%"));
        assert_eq!(cells.speed, "");
    }

    #[test]
    fn cells_show_progress_and_keep_it_after_the_upload() {
        let mut t = task(1);
        t.file_path = Some(PathBuf::from("a.png"));
        t.status = TaskStatus::InQueue;
        let mut cells = RowCells::default();
        refresh_cells(&mut cells, &t, false);
        assert_eq!(cells.status_icon, i::CLOCK);
        assert_eq!(cells.status, tr(m::TaskListView_InQueue));
        assert_eq!(cells.url, "");

        t.status = TaskStatus::Working;
        t.upload_cancel = Some(Default::default());
        t.progress = Some(Progress { position: 250_000, length: 1_000_000, speed: 50_000.0, elapsed: Duration::from_secs(5) });
        refresh_cells(&mut cells, &t, false);
        assert_eq!(cells.status_icon, i::UPLOAD);
        assert_eq!(cells.status, r("25.0%"));
        assert_eq!(cells.progress, r("250.00 KB / 1.00 MB"));
        assert_eq!(cells.speed, r("50.00 KB/s"));
        assert_eq!(cells.elapsed, "00:05");
        assert_eq!(cells.remaining, "00:15");

        // A speed of 0 leaves the last speed; no remaining time is 00:00.
        t.progress = Some(Progress { position: 500_000, length: 1_000_000, speed: 0.0, elapsed: Duration::from_secs(6) });
        refresh_cells(&mut cells, &t, true);
        assert_eq!(cells.progress, r("488.28 KiB / 976.56 KiB"));
        assert_eq!(cells.speed, r("50.00 KB/s"));
        assert_eq!(cells.remaining, "00:00");

        // Done: the transfer columns keep their values and the URL shows.
        t.status = TaskStatus::Completed;
        t.progress = None;
        t.upload_cancel = None;
        t.url = Some("https://x/a".into());
        refresh_cells(&mut cells, &t, false);
        assert_eq!(cells.status_icon, i::CIRCLE_CHECK);
        assert_eq!(cells.status, tr(m::UploadTask_OnUploadCompleted_Done));
        assert_eq!(cells.progress, r("488.28 KiB / 976.56 KiB"));
        assert_eq!(cells.url, "https://x/a");

        // A failure clears the URL.
        t.status = TaskStatus::Failed;
        refresh_cells(&mut cells, &t, false);
        assert_eq!(cells.status_icon, i::CIRCLE_X);
        assert_eq!(cells.url, "");
    }

    #[test]
    fn a_finished_upload_shows_its_last_progress_even_if_never_drawn_while_working() {
        let mut t = task(1);
        t.url = Some("https://x/a".into());
        t.progress = Some(Progress { position: 22, length: 22, speed: 0.0, elapsed: Duration::from_millis(30) });
        let mut cells = RowCells::default();
        refresh_cells(&mut cells, &t, false);
        assert_eq!(cells.status, tr(m::UploadTask_OnUploadCompleted_Done));
        assert_eq!(cells.progress, "22 B / 22 B");
        assert_eq!(cells.speed, "");
        assert_eq!((cells.elapsed.as_str(), cells.remaining.as_str()), ("00:00", "00:00"));
        // A failed one too, without its URL.
        t.status = TaskStatus::Failed;
        let mut cells = RowCells::default();
        refresh_cells(&mut cells, &t, false);
        assert_eq!(cells.progress, "22 B / 22 B");
        assert_eq!(cells.url, "");
    }

    #[test]
    fn completed_tasks_without_a_url_show_the_path() {
        let mut t = task(1);
        t.file_path = Some(PathBuf::from("dir").join("a.png"));
        let mut cells = RowCells::default();
        refresh_cells(&mut cells, &t, false);
        assert_eq!(cells.url, PathBuf::from("dir").join("a.png").to_string_lossy());
        t.status = TaskStatus::Stopped;
        t.shortened_url = Some("https://s/1".into());
        refresh_cells(&mut cells, &t, false);
        assert_eq!(cells.status_icon, i::CIRCLE_STOP);
        assert_eq!(cells.url, "https://s/1");
    }

    #[test]
    fn double_click_opens_the_url_else_a_file_with_an_extension() {
        let mut t = task(1);
        assert_eq!(try_open_command(&t), None);
        t.file_path = Some(PathBuf::from("noext"));
        assert_eq!(try_open_command(&t), None);
        t.file_path = Some(PathBuf::from("a.png"));
        assert_eq!(try_open_command(&t), Some(OpenCommand::File("a.png".into())));
        t.url = Some("https://x".into());
        assert_eq!(try_open_command(&t), Some(OpenCommand::Url("https://x".into())));
        t.shortened_url = Some("https://s".into());
        assert_eq!(try_open_command(&t), Some(OpenCommand::Url("https://s".into())));
    }
}
