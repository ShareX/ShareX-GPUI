//! The Image splitter window (`ShareX.Tools/Tools/ImageSplitter/ImageSplitterWindow.axaml` and
//! `ImageSplitterViewModel`): the image and output folder, each with Browse..., the columns and rows of the grid with
//! its size between them, and Split image below. The splitting itself is `sharex_tools::image_splitter`, run off the UI
//! thread; when it is done the folder of the first piece opens.

use crate::tool_style::{path_text, section_heading, tool_panel};
use sharex_ui::fonts::TextFont as _;
use gpui::component::input::{Input, InputEvent, InputState};
use gpui::{
    div, prelude::FluentBuilder, px, relative, size, App, AppContext, ClickEvent, Context, Entity, ExternalPaths,
    Focusable, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, ScrollEvent, SharedString, StatefulInteractiveElement,
    Styled, Subscription, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use sharex_icons::app as i;
use sharex_l10n::{tools as s, tr};
use sharex_theme::Palette;
use sharex_tools::image_splitter::{self as splitter, MAX_GRID_COUNT, MIN_GRID_COUNT};
use sharex_ui::{dialog, fields, hsla, Theme};
use std::path::{Path, PathBuf};
use sharex_ui::text_undo::SetText as _;

/// `ToolsIntegration.ShowImageSplitterWindow`: opens a new window.
pub fn show(cx: &mut App) {
    // Width 680, MinWidth 580, `SizeToContent="Height"`, CenterScreen. The height is a first guess that
    // `dialog::size_to_content` corrects after the first layout.
    let bounds = sharex_ui::window_place::centered(None, size(px(680.0), px(390.0)), cx);
    let title = SharedString::from(tr(s::ImageSplitterWindow_ShareX_Image_Splitter));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(580.0), px(200.0))),
        is_resizable: true,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|cx| ImageSplitterWindow::new(window, cx))
    });
    sharex_ui::open_detached(opened, "Image splitter window", cx);
}

/// The image, the output folder and the grid (`ImageFilePath`, `OutputFolderPath`, `ColumnCount`, `RowCount`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitterState {
    pub image_file: String,
    pub output_folder: String,
    pub columns: u32,
    pub rows: u32,
}

impl Default for SplitterState {
    fn default() -> Self {
        // `_rowCount = 1` and `_columnCount = 1`.
        Self { image_file: String::new(), output_folder: String::new(), columns: MIN_GRID_COUNT, rows: MIN_GRID_COUNT }
    }
}

impl SplitterState {
    /// `SetImageFile`: only a file that exists is taken; the output folder starts as its folder when none is set.
    pub fn set_image_file(&mut self, file: &Path) {
        if !file.is_file() {
            return;
        }
        self.image_file = file.to_string_lossy().into_owned();
        if self.output_folder.trim().is_empty() {
            self.output_folder = file.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        }
    }

    /// `CanProcess` without the busy flag: the image exists, the output folder exists and the grid has more than one
    /// piece.
    pub fn can_split(&self) -> bool {
        Path::new(&self.image_file).is_file() && Path::new(&self.output_folder).is_dir() && splitter::can_split_grid(self.rows, self.columns)
    }

    /// `GridSizeText`: `{columns} × {rows}`.
    pub fn grid_size_text(&self) -> String {
        tr(s::ImageSplitterViewModel_Grid_size).replace("{0}", &self.columns.to_string()).replace("{1}", &self.rows.to_string())
    }
}

/// A number typed in the Columns or Rows box (`NumericUpDown Minimum="1" Maximum="100"`): a number outside 1 to 100,
/// or text that is not a number, is rejected and the last value stays, as `NumericUpDown` does without
/// `ClipValueToMinMax`. A fraction is cut to a whole number, as the view model's `(int)` casts do.
pub fn parse_grid_count(text: &str) -> Option<u32> {
    let value = text.trim().parse::<f64>().ok()?;
    (f64::from(MIN_GRID_COUNT)..=f64::from(MAX_GRID_COUNT)).contains(&value).then(|| value.trunc() as u32)
}

pub struct ImageSplitterWindow {
    state: SplitterState,
    columns_input: Entity<InputState>,
    rows_input: Entity<InputState>,
    busy: bool,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl ImageSplitterWindow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = SplitterState::default();
        let columns_input = cx.new(|cx| InputState::new(window, cx).default_value(state.columns.to_string()));
        let rows_input = cx.new(|cx| InputState::new(window, cx).default_value(state.rows.to_string()));
        sharex_ui::text_undo::number_box(&columns_input, cx);
        sharex_ui::text_undo::number_box(&rows_input, cx);
        let subscriptions = vec![
            cx.subscribe_in(&columns_input, window, |this: &mut Self, input, e: &InputEvent, window, cx| this.count_event(true, input, e, window, cx)),
            cx.subscribe_in(&rows_input, window, |this: &mut Self, input, e: &InputEvent, window, cx| this.count_event(false, input, e, window, cx)),
        ];
        Self { state, columns_input, rows_input, busy: false, focus: cx.focus_handle(), _subscriptions: subscriptions }
    }

    /// The Columns or Rows box changed: a valid number takes effect as it is typed; on Enter or leaving the box the
    /// text shows the value in use again, as `NumericUpDown` does when it commits.
    fn count_event(&mut self, is_columns: bool, input: &Entity<InputState>, e: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e {
            InputEvent::Change => {
                if let Some(v) = parse_grid_count(&input.read(cx).value()) {
                    if is_columns { self.state.columns = v } else { self.state.rows = v }
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } | InputEvent::Blur => {
                let value = (if is_columns { self.state.columns } else { self.state.rows }).to_string();
                input.set_text_if_changed(value, window, cx);
            }
            _ => {}
        }
    }

    /// A spinner button, Up, Down or the mouse wheel: one step within 1 to 100. `set_value` sends no
    /// `InputEvent::Change`, so the count is set here as well as in the box.
    fn step_count(&mut self, is_columns: bool, delta: i64, window: &mut Window, cx: &mut Context<Self>) {
        let current = if is_columns { self.state.columns } else { self.state.rows };
        let v = (i64::from(current) + delta).clamp(i64::from(MIN_GRID_COUNT), i64::from(MAX_GRID_COUNT)) as u32;
        if is_columns { self.state.columns = v } else { self.state.rows = v }
        let input = if is_columns { self.columns_input.clone() } else { self.rows_input.clone() };
        input.set_text(v.to_string(), window, cx);
        cx.notify();
    }

    fn can_split(&self) -> bool {
        !self.busy && self.state.can_split()
    }

    /// `BrowseImageAsync`: an image file picker (`FilePickerFileTypes.ImageAll`).
    fn browse_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::file().file_types(sharex_ui::open_dialog::image_all_types()).title(tr(s::ImageSplitterWindow_Choose_image_dialog)), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(file) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| {
                    this.state.set_image_file(&file);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// `BrowseOutputFolderAsync`.
    fn browse_output_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::folder().start_folder_opt(sharex_ui::open_dialog::existing_folder(&self.state.output_folder)).title(tr(s::ImageSplitterWindow_Choose_output_folder_dialog)), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(folder) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| {
                    this.state.output_folder = folder.to_string_lossy().into_owned();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// `SplitImageAsync`: splits off the UI thread, then opens the folder of the first piece. A failure is
    /// logged, as legacy's `ToolsDiagnostics.ReportWarning` does, and shown.
    fn split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_split() {
            return;
        }
        let file = PathBuf::from(&self.state.image_file);
        let folder = PathBuf::from(&self.state.output_folder);
        let (rows, columns) = (self.state.rows, self.state.columns);
        self.busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = sharex_ui::large_stack::spawn_fallible("image-splitter", move || splitter::split_image_file(&file, rows, columns, &folder)).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(files) => {
                        if let Some(first) = files.first() {
                            sharex_core::shell::show_in_explorer(first);
                        }
                    }
                    Err(e) => {
                        log::warn!("failed to split image: {e:#}");
                        crate::message_box::show(crate::message_box::MessageBox::error(format!("{e:#}")), Some(window), |_, _, _| {}, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A row of the first two panels: the heading, the path and Browse... (`ColumnDefinitions="Auto,*,Auto"`,
    /// `ColumnSpacing="12"`).
    fn path_panel(&self, id: &'static str, heading: &'static str, path: &str, p: &Palette, on_browse: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static, cx: &mut Context<Self>) -> impl IntoElement {
        tool_panel(p)
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(section_heading(heading, p).flex_none())
            .child(path_text(path.to_string(), p).flex_1())
            .child(sharex_ui::a11y::name(dialog::button(id, p), tr(s::ImageSplitterWindow_Browse)).flex_none().child(tr(s::ImageSplitterWindow_Browse)).on_click(cx.listener(move |this, _, window, cx| on_browse(this, window, cx))))
    }

    /// A `NumericUpDown` with `HorizontalContentAlignment="Center"`: the number box with the two spinner buttons side
    /// by side on the right.
    fn numeric(&self, is_columns: bool, input: &Entity<InputState>, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (id, value) = if is_columns { ("split-columns", self.state.columns) } else { ("split-rows", self.state.rows) };
        let step = |delta: i64| cx.listener(move |this, _: &ClickEvent, window, cx| this.step_count(is_columns, delta, window, cx));
        let (can_up, can_down) = (value < MAX_GRID_COUNT, value > MIN_GRID_COUNT);
        let focused = input.focus_handle(cx).contains_focused(window, cx);
        fields::text_box(p)
            .w_full()
            .h(px(40.0))
            .pr(px(0.0))
            // `ButtonSpinner`: Up and Down step the count while the box has focus, and so does the mouse wheel.
            .capture_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                let delta = match e.keystroke.key.as_str() {
                    "up" => 1,
                    "down" => -1,
                    _ => return,
                };
                cx.stop_propagation();
                this.step_count(is_columns, delta, window, cx);
            }))
            .when(focused, |d| {
                d.on_scroll(cx.listener(move |this, e: &ScrollEvent, window, cx| {
                    let dy = e.delta.pixel_delta(px(16.0)).y;
                    if dy != px(0.0) {
                        this.step_count(is_columns, if dy > px(0.0) { 1 } else { -1 }, window, cx);
                    }
                }))
            })
            // `TextAlignment="Center"` across the whole text area, so a click anywhere in it focuses the box. The 8px on
            // the right and 1px down put the digits where the reference has them.
            .child(div().flex_1().min_w_0().mr(px(8.0)).relative().top(px(1.0)).child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(input).appearance(false).px_0(), tr(if is_columns { s::ImageSplitterWindow_Columns } else { s::ImageSplitterWindow_Rows })).text_center(), input)))
            .child(
                sharex_ui::text_menu::keeps_press(div().h_full().flex())
                    .child(sharex_ui::form::spin_button(SharedString::from(format!("{id}-up")), true, can_up, p, step(1)))
                    .child(sharex_ui::form::spin_button(SharedString::from(format!("{id}-down")), false, can_down, p, step(-1))),
            )
    }

    fn layout_panel(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // `StackPanel Spacing="6"` under the 13px label, whose line Avalonia rounds up to whole device pixels (18 at 100%,
        // 26 at 150%), the spacing to the nearest (#1436): the box is 24, 30 and 35 device pixels under the label's top.
        // The panel's `Grid` (`RowDefinitions="Auto,Auto" RowSpacing="14"`) is arranged at its desired height, rounded up
        // as a whole, and hands the half pixel that leaves at 125% to the heading's row (`grid_tracks`), so the second
        // row starts 44 device pixels under the heading's top there, as measured on the reference.
        use sharex_ui::layout_round::{grid_tracks, stack};
        let scale = window.scale_factor();
        let label_line = sharex_ui::form::text_block_line_scaled(13.0);
        let heading_line = sharex_ui::form::text_block_line_scaled(15.0);
        let (gaps, column_height) = stack(&[label_line, 40.0], 6.0, scale);
        let (_, panel_height) = stack(&[heading_line, column_height], 14.0, scale);
        let rows = grid_tracks(&[heading_line, column_height], panel_height - 14.0, scale);
        let (row_gaps, _) = stack(&rows, 14.0, scale);
        let column = |label: &'static str, control: gpui::AnyElement| {
            div().flex_1().min_w_0().flex().flex_col().child(row_label(label, p).line_height(px(label_line))).child(div().mt(px(gaps[0])).child(control))
        };
        // The content box is the grid's rounded height; its last row may run a device pixel past it, as in the reference.
        tool_panel(p).p(px(16.0)).child(
            div()
                .h(px(panel_height))
                .flex()
                .flex_col()
                .child(section_heading(tr(s::ImageSplitterWindow_Split_layout), p).flex_none().line_height(px(heading_line)).h(px(rows[0])))
                .child(
                    // `ColumnDefinitions="*,Auto,*"`, `ColumnSpacing="24"`.
                    div()
                        .flex_none()
                        .mt(px(row_gaps[0]))
                        .h(px(rows[1]))
                        .flex()
                        .items_center()
                        .gap(px(24.0))
                        .child(column(tr(s::ImageSplitterWindow_Columns), self.numeric(true, &self.columns_input, p, window, cx).into_any_element()))
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(28.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(hsla(p.accent_text))
                                .child(self.state.grid_size_text()),
                        )
                        .child(column(tr(s::ImageSplitterWindow_Rows), self.numeric(false, &self.rows_input, p, window, cx).into_any_element())),
                ),
        )
    }
}


/// `TextBlock.row-label`: normal weight in the secondary text color.
fn row_label(text: &'static str, p: &Palette) -> gpui::Div {
    div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(text)
}

impl Render for ImageSplitterWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let can_split = self.can_split();
        if !self.focus.contains_focused(window, cx) && window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        let image_file = self.state.image_file.clone();
        let output_folder = self.state.output_folder.clone();
        div()
            .id("image-splitter")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            // `DragDrop.AllowDrop`: the first dropped file becomes the image.
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                if let Some(file) = crate::drag_drop_upload::dropped_file(paths.paths()) {
                    this.state.set_image_file(file);
                    cx.notify();
                }
            }))
            .child(
                div()
                    .relative()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(self.path_panel("split-browse-image", tr(s::ImageSplitterWindow_Image), &image_file, &p, |this, window, cx| this.browse_image(window, cx), cx))
                    .child(self.path_panel(
                        "split-browse-folder",
                        tr(s::ImageSplitterWindow_Output_folder),
                        &output_folder,
                        &p,
                        |this, window, cx| this.browse_output_folder(window, cx),
                        cx,
                    ))
                    .child(self.layout_panel(&p, window, cx))
                    .child(
                        div().flex().justify_end().child(
                            sharex_ui::a11y::name(sharex_ui::controls::button_frame("split-run", &p, false, !can_split), tr(s::ImageSplitterWindow_Split_image))
                                .min_h(px(40.0))
                                .px(px(10.0))
                                .py(px(6.0))
                                .flex()
                                .items_center()
                                .font_weight(FontWeight::NORMAL)
                                .text_color(hsla(sharex_ui::controls::button_text(sharex_ui::controls::ButtonContent::TextBlock, can_split, &p).rest))
                                .child(sharex_ui::fields::icon_label(8.0, |size| sharex_ui::controls::button_icon(i::SPLIT, size, false, can_split, &p), sharex_ui::fields::button_text_block(tr(s::ImageSplitterWindow_Split_image), cx)))
                                .when(can_split, |d| d.on_click(cx.listener(|this, _, window, cx| this.split(window, cx)))),
                        ),
                    )
                    .child(dialog::size_to_content()),
            )
            .children(crate::message_box::owner_blocker(window.window_handle(), cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_dir;

    #[test]
    fn defaults_are_a_one_by_one_grid_with_nothing_chosen() {
        let state = SplitterState::default();
        assert_eq!((state.columns, state.rows), (1, 1));
        assert!(state.image_file.is_empty() && state.output_folder.is_empty());
        assert!(!state.can_split());
        assert_eq!(state.grid_size_text(), "1 × 1");
    }

    #[test]
    fn setting_the_image_fills_an_empty_output_folder_only() {
        let dir = temp_dir("set");
        let file = dir.join("photo.png");
        std::fs::write(&file, b"x").unwrap();
        let mut state = SplitterState::default();

        state.set_image_file(&dir.join("missing.png"));
        state.set_image_file(&dir);
        assert!(state.image_file.is_empty() && state.output_folder.is_empty());

        state.set_image_file(&file);
        assert_eq!(state.image_file, file.to_string_lossy());
        assert_eq!(state.output_folder, dir.to_string_lossy());

        // A folder already chosen stays.
        let other = temp_dir("set-other");
        state.output_folder = other.to_string_lossy().into_owned();
        state.set_image_file(&file);
        assert_eq!(state.output_folder, other.to_string_lossy());

        std::fs::remove_dir_all(dir).unwrap();
        std::fs::remove_dir_all(other).unwrap();
    }

    #[test]
    fn split_needs_an_image_a_folder_and_more_than_one_piece() {
        let dir = temp_dir("can");
        let file = dir.join("a.png");
        std::fs::write(&file, b"x").unwrap();
        let mut state = SplitterState::default();
        state.set_image_file(&file);
        assert!(!state.can_split(), "a 1x1 grid");
        state.columns = 2;
        assert!(state.can_split());
        state.columns = 1;
        state.rows = 3;
        assert!(state.can_split());
        state.output_folder = dir.join("missing").to_string_lossy().into_owned();
        assert!(!state.can_split(), "the output folder must exist");
        state.output_folder = dir.to_string_lossy().into_owned();
        state.image_file = dir.join("gone.png").to_string_lossy().into_owned();
        assert!(!state.can_split(), "the image must exist");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn grid_size_text_is_columns_by_rows() {
        let state = SplitterState { columns: 4, rows: 2, ..Default::default() };
        assert_eq!(state.grid_size_text(), "4 × 2");
    }

    #[test]
    fn grid_counts_outside_1_to_100_are_rejected_and_fractions_cut() {
        assert_eq!(parse_grid_count(" 3 "), Some(3));
        assert_eq!(parse_grid_count("1"), Some(1));
        assert_eq!(parse_grid_count("100"), Some(100));
        assert_eq!(parse_grid_count("2.6"), Some(2));
        assert_eq!(parse_grid_count("0"), None);
        assert_eq!(parse_grid_count("-5"), None);
        assert_eq!(parse_grid_count("250"), None);
        assert_eq!(parse_grid_count("100.5"), None);
        assert_eq!(parse_grid_count("NaN"), None);
        assert_eq!(parse_grid_count(""), None);
        assert_eq!(parse_grid_count("abc"), None);
    }
}
