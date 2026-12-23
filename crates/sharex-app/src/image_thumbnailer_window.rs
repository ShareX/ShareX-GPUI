//! The Image thumbnailer window (`ShareX.Tools/Tools/ImageThumbnailer/ImageThumbnailerWindow.axaml` and
//! `ImageThumbnailerViewModel`): a list of images on the left, the thumbnail size and output options on the right, and
//! Generate thumbnails below. The thumbnails themselves are `sharex_tools::image_thumbnailer`.
//!
//! The window shares the resizer window's count text, number parsing and panel and text styles (`image_resizer_window`),
//! which legacy's two windows also share. Its image list is its own: unlike the resizer, which selects the first image for its preview,
//! the thumbnailer has no preview and leaves the selection alone when images are added, and clears it on Remove.

use crate::image_resizer_window::ListKey;
use sharex_ui::fonts::TextFont as _;
use crate::tool_style::{path_text, section_heading, tool_panel};
use crate::image_resizer_window::{cut_label, drop_hint, image_count_text, parse_dimension, row_label};
use gpui::component::input::{Input, InputEvent, InputState};
use gpui::{
    div, prelude::FluentBuilder, px, relative, size, App, AppContext, ClickEvent, Context, Entity, ExternalPaths,
    FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, TitlebarOptions, Window, WindowBounds,
    WindowOptions,
};
use sharex_icons::app as i;
use sharex_l10n::{main as m, tools as s, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_tools::image_resizer as resizer;
use sharex_tools::image_thumbnailer as thumbnailer;
use sharex_ui::combo;
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::{dialog, fields, hsla, icon, slider::Slider, Theme};
use std::collections::BTreeSet;
use std::path::PathBuf;
use sharex_ui::text_undo::SetText as _;

/// `ToolsIntegration.ShowImageThumbnailerWindow`: opens a new, empty window.
pub fn show(cx: &mut App) {
    // Width 900, Height 590, MinWidth 760, MinHeight 520, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(900.0), px(590.0)), cx);
    let title = SharedString::from(tr(s::ImageThumbnailerWindow_ShareX_Image_Thumbnailer));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(760.0), px(520.0))),
        is_resizable: true,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|cx| ImageThumbnailerWindow::new(window, cx))
    });
    sharex_ui::open_detached(opened, "Image thumbnailer window", cx);
}

/// The image list and its selection (`Images` and the ListBox's multiple selection, `SetSelectedImages`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThumbnailList {
    pub images: Vec<PathBuf>,
    /// The selected rows.
    pub selected: BTreeSet<usize>,
    /// Where a Shift click's range starts.
    anchor: Option<usize>,
    /// The most recently moved-to or selected row, used as the active end of keyboard navigation.
    active: Option<usize>,
}

impl crate::image_resizer_window::SelectionList for ThumbnailList {
    fn step(&mut self, delta: i64, extend: bool) {
        self.move_selection(delta, extend);
    }
    fn to_edge(&mut self, last: bool, extend: bool) {
        self.select_to_edge(last, extend);
    }
    fn all(&mut self) {
        self.select_all();
    }
}

impl ThumbnailList {
    /// `AddFiles`: adds the files that exist, in order, and leaves the selection as it is. Returns the added files.
    pub fn add(&mut self, files: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
        let added: Vec<PathBuf> = files.into_iter().filter(|f| f.is_file()).collect();
        self.images.extend(added.iter().cloned());
        added
    }

    fn select_only(&mut self, index: usize) {
        self.selected = BTreeSet::from([index]);
        self.anchor = Some(index);
        self.active = Some(index);
    }

    /// The active (keyboard cursor) row, when one is selected.
    pub fn active_row(&self) -> Option<usize> {
        let len = self.images.len();
        self.active
            .filter(|&i| i < len && self.selected.contains(&i))
            .or_else(|| self.selected.last().copied().filter(|&i| i < len))
    }

    fn select_to(&mut self, target: usize, current: Option<usize>, extend: bool) {
        if extend && let Some(curr) = current {
            let anchor = self.anchor.filter(|&a| a < self.images.len() && self.selected.contains(&a)).unwrap_or(curr);
            let (from, to) = if anchor <= target { (anchor, target) } else { (target, anchor) };
            self.selected = (from..=to).collect();
            self.anchor = Some(anchor);
            self.active = Some(target);
        } else {
            self.select_only(target);
        }
    }

    /// Moves the selection by `delta` rows (Up is `-1`, Down is `+1`), clamped to the list ends. With `extend`
    /// (Shift), selects the range from the anchor to the moved-to row while keeping the anchor.
    pub fn move_selection(&mut self, delta: i64, extend: bool) {
        if self.images.is_empty() {
            return;
        }
        let last = self.images.len() - 1;
        let current = self.active_row();
        let target = match current {
            Some(curr) => (curr as i64).saturating_add(delta).clamp(0, last as i64) as usize,
            None => if delta < 0 { last } else { 0 },
        };
        self.select_to(target, current, extend);
    }

    /// Moves the selection to the first (`last == false`, Home) or last (`last == true`, End) row. With `extend`
    /// (Shift), selects the range from the anchor to that edge while keeping the anchor.
    pub fn select_to_edge(&mut self, last: bool, extend: bool) {
        if self.images.is_empty() {
            return;
        }
        let target = if last { self.images.len() - 1 } else { 0 };
        let current = self.active_row();
        self.select_to(target, current, extend);
    }

    /// Selects every row. Resolves `active` independently (keeping it if valid, else the last selected row, else 0)
    /// and keeps `anchor` if it was a valid selected row before the call (else uses `active`).
    pub fn select_all(&mut self) {
        if self.images.is_empty() {
            return;
        }
        let len = self.images.len();
        let active = self
            .active
            .filter(|&i| i < len)
            .or_else(|| self.selected.last().copied().filter(|&i| i < len))
            .unwrap_or(0);
        let anchor = self.anchor.filter(|&i| i < len && self.selected.contains(&i)).unwrap_or(active);
        self.active = Some(active);
        self.anchor = Some(anchor);
        self.selected = (0..len).collect();
    }

    /// A click on a row: alone it selects only that row, with Ctrl (Cmd on macOS) it toggles the row, with Shift it
    /// selects the range from the last clicked row, and with both it adds that range (`SelectionMode="Multiple"`).
    pub fn click(&mut self, index: usize, toggle: bool, range: bool) {
        if index >= self.images.len() {
            return;
        }
        if range && let Some(anchor) = self.anchor {
            let (from, to) = if anchor <= index { (anchor, index) } else { (index, anchor) };
            // With Ctrl as well, the range is added to the selection.
            if !toggle {
                self.selected.clear();
            }
            self.selected.extend(from..=to);
            self.active = Some(index);
        } else if toggle {
            // Avalonia's `SelectionModel`: selecting a row makes it the anchor; deselecting another leaves the anchor,
            // and deselecting the active row or anchor itself moves it to a remaining selected row (or None).
            if !self.selected.remove(&index) {
                self.selected.insert(index);
                self.anchor = Some(index);
                self.active = Some(index);
            } else {
                if self.active == Some(index) {
                    self.active = self.selected.last().copied();
                }
                if self.anchor == Some(index) {
                    self.anchor = self.active.or_else(|| self.selected.last().copied());
                }
            }
        } else {
            self.select_only(index);
        }
    }

    /// `CanRemove`.
    pub fn can_remove(&self) -> bool {
        !self.selected.is_empty()
    }

    /// `Remove`: removes the selected rows and clears the selection (`SelectedImage = null`).
    pub fn remove_selected(&mut self) {
        let mut index = 0;
        let selected = std::mem::take(&mut self.selected);
        self.images.retain(|_| {
            let keep = !selected.contains(&index);
            index += 1;
            keep
        });
        self.anchor = None;
        self.active = None;
    }
}

/// A Width or Height spinner click: one step from `current`, kept within 1 to `MAX_DIMENSION` (`Minimum="1"
/// Maximum="10000"`).
pub fn stepped_dimension(current: u32, delta: i64) -> u32 {
    (i64::from(current) + delta).clamp(1, i64::from(resizer::MAX_DIMENSION)) as u32
}

/// `ImageThumbnailerViewModel_Generated_one` / `_Generated_many`: the message after a batch, with the number of
/// thumbnails written.
pub fn generated_message(count: usize) -> String {
    let format = if count == 1 { tr(s::ImageThumbnailerViewModel_Generated_one) } else { tr(s::ImageThumbnailerViewModel_Generated_many) };
    format.replace("{0}", &count.to_string())
}

/// `ImageThumbnailerViewModel_Generation_failed`: the message when the batch stopped on an error.
pub fn failed_message(error: &str) -> String {
    tr(s::ImageThumbnailerViewModel_Generation_failed).replace("{0}", error)
}

pub struct ImageThumbnailerWindow {
    list: ThumbnailList,
    width: u32,
    height: u32,
    width_input: Entity<InputState>,
    height_input: Entity<InputState>,
    quality: u8,
    output_folder: PathBuf,
    file_name_input: Entity<InputState>,
    busy: bool,
    message: String,
    focus: FocusHandle,
    list_focus: FocusHandle,
    list_scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl ImageThumbnailerWindow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let width_input = cx.new(|cx| InputState::new(window, cx).default_value(thumbnailer::DEFAULT_WIDTH.to_string()));
        let height_input = cx.new(|cx| InputState::new(window, cx).default_value(thumbnailer::DEFAULT_HEIGHT.to_string()));
        sharex_ui::text_undo::number_box(&width_input, cx);
        sharex_ui::text_undo::number_box(&height_input, cx);
        let file_name_input = cx.new(|cx| InputState::new(window, cx).default_value(thumbnailer::DEFAULT_OUTPUT_FILE_NAME));
        let subscriptions = vec![
            cx.subscribe_in(&width_input, window, |this: &mut Self, state, e: &InputEvent, window, cx| this.dimension_event(true, state, e, window, cx)),
            cx.subscribe_in(&height_input, window, |this: &mut Self, state, e: &InputEvent, window, cx| this.dimension_event(false, state, e, window, cx)),
            // `OnOutputFileNameChanged`: `NotifyStateChanged`.
            cx.subscribe(&file_name_input, |this: &mut Self, _, e: &InputEvent, cx| {
                if let InputEvent::Change = e {
                    this.state_changed(cx);
                }
            }),
        ];
        Self {
            list: ThumbnailList::default(),
            width: thumbnailer::DEFAULT_WIDTH,
            height: thumbnailer::DEFAULT_HEIGHT,
            width_input,
            height_input,
            quality: thumbnailer::DEFAULT_JPEG_QUALITY,
            output_folder: PathBuf::new(),
            file_name_input,
            busy: false,
            message: String::new(),
            focus: cx.focus_handle(),
            list_focus: cx.focus_handle().tab_stop(true),
            list_scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    /// The Width or Height box changed: a valid number takes effect as it is typed; on Enter or leaving the box the
    /// text shows the value in use again, as `NumericUpDown` does when it commits (empty or invalid text goes back to
    /// the last value, an out-of-range number to the limit).
    fn dimension_event(&mut self, is_width: bool, state: &Entity<InputState>, e: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e {
            InputEvent::Change => {
                let current = if is_width { self.width } else { self.height };
                if let Some(v) = parse_dimension(&state.read(cx).value())
                    && v != current
                {
                    if is_width { self.width = v } else { self.height = v }
                    self.state_changed(cx);
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } | InputEvent::Blur => {
                let value = (if is_width { self.width } else { self.height }).to_string();
                state.set_text_if_changed(value, window, cx);
            }
            _ => {}
        }
    }

    /// A spinner button: steps the value in use and shows it in the box. `set_value` sends no `Change`, so the value
    /// is set here as well.
    fn step_dimension(&mut self, is_width: bool, delta: i64, window: &mut Window, cx: &mut Context<Self>) {
        let current = if is_width { self.width } else { self.height };
        let value = stepped_dimension(current, delta);
        let state = if is_width { self.width_input.clone() } else { self.height_input.clone() };
        state.set_text(value.to_string(), window, cx);
        if value != current {
            if is_width { self.width = value } else { self.height = value }
            self.state_changed(cx);
        }
        cx.notify();
    }

    fn file_name(&self, cx: &App) -> String {
        self.file_name_input.read(cx).value().to_string()
    }

    /// `CanGenerate`.
    fn can_generate(&self, cx: &App) -> bool {
        !self.busy && thumbnailer::can_generate(!self.list.images.is_empty(), self.width, self.height, &self.output_folder, &self.file_name(cx))
    }

    /// `AddFiles`: the output folder starts as the folder of the first image added.
    fn add_files(&mut self, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        let added = self.list.add(files);
        if self.output_folder.as_os_str().is_empty()
            && let Some(first) = added.first()
        {
            self.output_folder = resizer::default_output_folder(first).to_path_buf();
        }
        self.state_changed(cx);
    }

    /// `NotifyCollectionChanged` and `NotifyStateChanged`: both clear the message.
    fn state_changed(&mut self, cx: &mut Context<Self>) {
        self.message.clear();
        cx.notify();
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::file().file_types(sharex_ui::open_dialog::image_all_types()).multiple(true).title(tr(s::ImageThumbnailerWindow_Add_images_dialog)), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                let _ = this.update(cx, |this, cx| this.add_files(paths, cx));
            }
        })
        .detach();
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        self.list.remove_selected();
        self.state_changed(cx);
    }

    fn browse_output_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::folder().start_folder_opt(sharex_ui::open_dialog::existing_folder(&self.output_folder)).title(tr(s::ImageThumbnailerWindow_Choose_output_folder_dialog)), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(folder) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| {
                    this.output_folder = folder;
                    this.state_changed(cx);
                });
            }
        })
        .detach();
    }

    /// `GenerateAsync`: thumbnails every image off the UI thread, shows how many were written, and opens the folder of
    /// the first one. A failure shows its message under the options.
    fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_generate(cx) {
            return;
        }
        let images = self.list.images.clone();
        let (width, height, quality) = (self.width, self.height, self.quality);
        let folder = self.output_folder.clone();
        let file_name = self.file_name(cx);
        self.busy = true;
        self.message = tr(s::ImageThumbnailerViewModel_Generating).to_string();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = sharex_ui::large_stack::spawn_fallible("image-thumbnailer", move || {
                thumbnailer::generate_thumbnails(&images, width, height, quality, &folder, &file_name)
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(files) => {
                        this.message = generated_message(files.len());
                        if let Some(first) = files.first() {
                            sharex_core::shell::show_in_explorer(first);
                        }
                    }
                    Err(e) => {
                        log::warn!("failed to generate thumbnails: {e:#}");
                        this.message = failed_message(&format!("{e:#}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A `NumericUpDown`: the number box with the two spinner buttons side by side on the right.
    fn numeric(&self, id: &'static str, is_width: bool, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = if is_width { &self.width_input } else { &self.height_input };
        // `TextAlignment="Center"`: the input is as wide as its text (and the caret), centred in the box.
        let text = SharedString::from(state.read(cx).value().to_string());
        let font = sharex_ui::fonts::font(sharex_ui::fonts::INTER);
        let run = gpui::TextRun { len: text.len(), font, color: hsla(p.text), background_color: None, underline: None, strikethrough: None };
        let text_width = f32::from(window.text_system().shape_line(text, px(13.0), &[run], None).width).ceil() + 2.0;
        let step = |delta: i64| cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| this.step_dimension(is_width, delta, window, cx));
        // A button stops at its end of the range (`SetValidSpinDirection`).
        let value = if is_width { self.width } else { self.height };
        let (can_up, can_down) = (value < resizer::MAX_DIMENSION, value > 1);
        fields::text_box(p)
            .flex_1()
            .h(px(40.0))
            .pr(px(0.0))
            .child(
                // The number sits 1px lower than the input centres it (measured against the reference).
                sharex_ui::text_menu::beside_text(div().flex_1().h_full().min_w_0().mr(px(6.0)).flex().items_center().justify_center())
                    .child(div().w(px(text_width)).relative().top(px(1.0)).child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(state).appearance(false).px_0(), tr(if is_width { s::ImageThumbnailerWindow_Width } else { s::ImageThumbnailerWindow_Height })), state))),
            )
            .child(
                sharex_ui::text_menu::keeps_press(div().h_full().flex())
                    .child(sharex_ui::form::spin_button(SharedString::from(format!("{id}-up")), true, can_up, p, step(1)))
                    .child(sharex_ui::form::spin_button(SharedString::from(format!("{id}-down")), false, can_down, p, step(-1))),
            )
    }

    /// Applies a selection change to the image list and redraws.
    fn update_selection(&mut self, change: impl FnOnce(&mut ThumbnailList), cx: &mut Context<Self>) {
        change(&mut self.list);
        cx.notify();
    }

    fn on_list_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = ListKey::of(e, cx) else { return };
        let before = self.list.active_row();
        self.update_selection(|list| key.apply(list), cx);
        if key.moves() {
            if let Some(row) = self.list.active_row() {
                self.list_scroll.scroll_to_item(row);
            }
            // `ListBox` moves the focus to the next item with the arrow keys, without the focus adorner (`Focus()`).
            if self.list.active_row() != before {
                sharex_ui::focus::moved_without_adorner(window, cx);
            }
        }
        cx.stop_propagation();
    }

    fn image_list(&self, p: &Palette, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hover = hsla(p.control_background_hover);
        let focused = sharex_ui::focus::keyboard_focused(&self.list_focus, window, cx);
        let active = self.list.active_row();
        // A `ListBox` of the files for screen readers, each named after its path as the C# `ListBoxItem`s are.
        let mut rows = sharex_ui::a11y::list_box(div().id("thumbnail-images"), self.list.images.len())
            .map(|d| sharex_ui::focus::list_area(d, &self.list_focus))
            .track_scroll(&self.list_scroll)
            .on_key_down(cx.listener(Self::on_list_key_down))
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col();
        for (index, path) in self.list.images.iter().enumerate() {
            let selected = self.list.selected.contains(&index);
            let fg = if selected { p.accent_foreground } else { p.text };
            let name = path.to_string_lossy().into_owned();
            rows = rows.child(
                // `ListBoxItem` (padding 12,9,12,12) with the template's `Margin="4,3"`: the image icon and the path.
                sharex_ui::a11y::OptionA11y::new(name.clone(), index, selected, active == Some(index))
                    .apply(div().id(("thumbnail-image", index))).map(sharex_ui::focus::list_item)
                    .relative()
                    .flex_none()
                    .pl(px(16.0))
                    .pr(px(16.0))
                    .pt(px(12.0))
                    .pb(px(16.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .when(selected, |d| d.bg(sharex_ui::accent_gradient(p)))
                    .when(!selected, |d| d.hover(move |s| s.bg(hover)))
                    .child(icon(i::IMAGE, 12.0, if selected { p.accent_foreground } else { p.text_secondary }))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(hsla(fg)).child(name))
                    .when(focused && active == Some(index), |d| d.child(combo::focus_ring(p)))
                    .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                        // Another item takes the focus from the pointer, without the focus rectangle.
                        if this.list.active_row() != Some(index) {
                            sharex_ui::focus::moved_without_adorner(window, cx);
                        }
                        window.focus(&this.list_focus, cx);
                        let m = e.modifiers();
                        let (toggle, range) = (m.secondary(cx), m.shift);
                        this.update_selection(|list| list.click(index, toggle, range), cx);
                    })),
            );
        }
        let can_remove = self.list.can_remove();
        div().flex_1().min_w_0().min_h_0().child(
            tool_panel(p)
                .size_full()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            sharex_ui::a11y::name(dialog::button_for("thumbnail-add", sharex_ui::controls::ButtonContent::TextBlock, true, p), tr(s::ImageThumbnailerWindow_Add))
                                .child(sharex_ui::fields::icon_label(8.0, |size| sharex_ui::controls::button_icon(i::PLUS, size, false, true, p), sharex_ui::fields::button_text_block(tr(s::ImageThumbnailerWindow_Add), cx)))
                                .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                        )
                        .child(
                            sharex_ui::a11y::name(sharex_ui::controls::button_frame("thumbnail-remove", p, false, !can_remove), tr(m::AccessibleName_Remove))
                                .min_h(px(40.0))
                                .px(px(10.0))
                                .flex()
                                .items_center()
                                .child(sharex_ui::fields::icon_only(40.0, 13.0, |size| sharex_ui::controls::button_icon(i::TRASH, size, false, can_remove, p)))
                                .when(can_remove, |d| d.on_click(cx.listener(|this, _, _, cx| this.remove(cx)))),
                        )
                        .child(div().flex_1().flex().justify_end().text_color(hsla(p.text_secondary)).child(image_count_text(self.list.images.len()))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .relative()
                        // Fluent's `ListBox` background, `SystemChromeMediumLowColor` (measured on the reference).
                        .bg(hsla(if p.is_dark() { Rgba8::rgb(0x2B2B2B) } else { Rgba8::rgb(0xF2F2F2) }))
                        .child(rows.vertical_scroll_bar(&self.list_scroll, cx))
                        .when(self.list.images.is_empty(), |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(8.0))
                                    .child(icon(i::DRAG_DROP_UPLOAD, 42.0, p.text_secondary))
                                    .child(drop_hint(tr(s::ImageThumbnailerWindow_Drop_images_here_or_use_the_Add_button), p)),
                            )
                        })
                        .when(focused && active.is_none(), |d| d.child(combo::focus_ring(p))),
                ),
        )
    }

    fn options(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // `ColumnDefinitions="90,*"` with `ColumnSpacing="10"`.
        let row = |label: &'static str, control: gpui::AnyElement| {
            div().flex().items_center().gap(px(10.0)).child(cut_label(label, 90.0, p)).child(control)
        };
        let quality = Slider::new("thumbnail-quality", f32::from(self.quality), 0.0, 100.0)
            .name(tr(s::ImageThumbnailerWindow_JPEG_quality))
            // The `*` column: 360 less the border, the 16px padding, the 90px label, the 40px value and two 10px gaps;
            // Fluent's horizontal slider height, as measured for the resizer.
            .width(176.0)
            .height(50.0)
            .on_change(fields::by_value(cx, |this: &mut Self, v: f32, _, cx| {
                let v = v.round().clamp(0.0, 100.0) as u8;
                if v != this.quality {
                    this.quality = v;
                    this.state_changed(cx);
                }
            }));
        let size_panel = tool_panel(p)
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(section_heading(tr(s::ImageThumbnailerWindow_Thumbnail_size), p))
            .child(row(tr(s::ImageThumbnailerWindow_Width), self.numeric("thumbnail-width", true, p, window, cx).into_any_element()))
            .child(row(tr(s::ImageThumbnailerWindow_Height), self.numeric("thumbnail-height", false, p, window, cx).into_any_element()))
            .child(row(
                tr(s::ImageThumbnailerWindow_JPEG_quality),
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(div().flex_1().child(quality))
                    // `FontWeight="Normal" MinWidth="40"`: the text starts at the left of its 40px box.
                    .child(div().min_w(px(40.0)).font_weight(FontWeight::NORMAL).child(format!("{}%", self.quality)))
                    .into_any_element(),
            ));

        let output = tool_panel(p)
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(section_heading(tr(s::ImageThumbnailerWindow_Output), p))
            // A TextBlock line that Avalonia's layout rounding takes up to 18px.
            .child(row_label(tr(s::ImageThumbnailerWindow_File_name_template), p).h(px(18.0)))
            .child(
                fields::text_box_for(&gpui::Focusable::focus_handle(&self.file_name_input, cx), true, p)
                    .relative()
                    .child(div().flex_1().min_w_0().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(fields::input(&self.file_name_input), tr(s::ImageThumbnailerWindow_File_name_template)), &self.file_name_input)))
                    .children(fields::watermark(&self.file_name_input, tr(s::ImageThumbnailerWindow_filename_th), 8.0, cx)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(path_text(self.output_folder.to_string_lossy().into_owned(), p).flex_1())
                    .child(sharex_ui::a11y::name(dialog::button("thumbnail-browse", p), tr(s::ImageThumbnailerWindow_Browse)).child(tr(s::ImageThumbnailerWindow_Browse)).on_click(cx.listener(|this, _, window, cx| this.browse_output_folder(window, cx)))),
            );

        div()
            .w(px(360.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(size_panel)
            .child(output)
            .when(!self.message.trim().is_empty(), |d| d.child(tool_panel(p).child(div().text_color(hsla(p.text_secondary)).child(sharex_ui::line_text::wrapping(self.message.clone())))))
    }
}

impl Render for ImageThumbnailerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let can_generate = self.can_generate(cx);
        if !self.focus.contains_focused(window, cx) && window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        div()
            .id("image-thumbnailer")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .relative()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(div().flex_1().min_h_0().flex().gap(px(12.0)).child(self.image_list(&p, window, cx)).child(self.options(&p, window, cx)))
            .child(
                div().flex().justify_end().child(
                    sharex_ui::a11y::name(sharex_ui::controls::button_frame("thumbnail-generate", &p, false, !can_generate), tr(s::ImageThumbnailerWindow_Generate_thumbnails))
                        .min_h(px(40.0))
                        .px(px(10.0))
                        .py(px(6.0))
                        .flex()
                        .items_center()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(hsla(sharex_ui::controls::button_text(sharex_ui::controls::ButtonContent::TextBlock, can_generate, &p).rest))
                        .child(sharex_ui::fields::icon_label(8.0, |size| sharex_ui::controls::button_icon(i::IMAGES, size, false, can_generate, &p), sharex_ui::fields::button_text_block(tr(s::ImageThumbnailerWindow_Generate_thumbnails), cx)))
                        .when(can_generate, |d| d.on_click(cx.listener(|this, _, window, cx| this.generate(window, cx)))),
                ),
            )
            // `DragDrop.AllowDrop`: dropped files are added.
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                // `OnDrop` keeps only files, and does nothing when there are none.
                let files: Vec<PathBuf> = paths.paths().iter().filter(|p| p.is_file()).cloned().collect();
                if !files.is_empty() {
                    this.add_files(files, cx);
                }
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::test_support::temp_files;

    #[test]
    fn adding_keeps_existing_files_and_leaves_the_selection() {
        let (dir, files) = temp_files(&["a.png", "b.png"]);
        let mut list = ThumbnailList::default();
        let added = list.add(vec![files[0].clone(), dir.join("missing.png"), files[1].clone()]);
        assert_eq!(added, files);
        assert_eq!(list.images, files);
        // Nothing is selected on add, so Remove starts disabled.
        assert!(list.selected.is_empty());
        assert!(!list.can_remove());
        list.click(1, false, false);
        list.add(vec![files[0].clone()]);
        assert_eq!(list.selected, BTreeSet::from([1]));
        assert_eq!(list.images.len(), 3);
    }

    #[test]
    fn clicks_select_toggle_and_extend() {
        let (_, files) = temp_files(&["c.png", "d.png", "e.png", "f.png"]);
        let mut list = ThumbnailList::default();
        list.add(files.clone());
        // Shift with no earlier click selects just the row.
        list.click(1, false, true);
        assert_eq!(list.selected, BTreeSet::from([1]));
        list.click(2, false, false);
        assert_eq!(list.selected, BTreeSet::from([2]));
        list.click(0, true, false);
        assert_eq!(list.selected, BTreeSet::from([0, 2]));
        list.click(2, true, false);
        assert_eq!(list.selected, BTreeSet::from([0]));
        // Shift selects the range from the anchor: the last row selected (0), not the row just deselected.
        list.click(3, false, true);
        assert_eq!(list.selected, BTreeSet::from([0, 1, 2, 3]));
        list.click(2, false, false);
        list.click(3, false, true);
        assert_eq!(list.selected, BTreeSet::from([2, 3]));
        list.click(0, false, true);
        assert_eq!(list.selected, BTreeSet::from([0, 1, 2]));
        // Ctrl+Shift adds the range from the last clicked row to what is selected.
        list.click(0, false, false);
        list.click(2, true, true);
        assert_eq!(list.selected, BTreeSet::from([0, 1, 2]));
        list.click(3, false, false);
        list.click(1, true, false);
        list.click(0, true, true);
        assert_eq!(list.selected, BTreeSet::from([0, 1, 3]));
        // A Ctrl click that deselects a row leaves the anchor where the last selected row put it (3).
        list.click(1, false, false);
        list.click(3, true, false);
        list.click(1, true, false);
        list.click(2, true, true);
        assert_eq!(list.selected, BTreeSet::from([2, 3]));
        // A row past the end is ignored.
        list.click(9, false, false);
        assert_eq!(list.selected, BTreeSet::from([2, 3]));
    }

    #[test]
    fn removing_drops_the_selected_rows_and_clears_the_selection() {
        let (_, files) = temp_files(&["g.png", "h.png", "i.png"]);
        let mut list = ThumbnailList::default();
        list.add(files.clone());
        list.click(0, false, false);
        list.click(2, true, false);
        assert!(list.can_remove());
        list.remove_selected();
        assert_eq!(list.images, vec![files[1].clone()]);
        assert!(list.selected.is_empty());
        assert!(!list.can_remove());
        // With nothing selected, Remove removes nothing.
        list.remove_selected();
        assert_eq!(list.images, vec![files[1].clone()]);
        // The same file added twice is two rows, and only the selected one goes.
        list.add(vec![files[1].clone()]);
        list.click(1, false, false);
        list.remove_selected();
        assert_eq!(list.images, vec![files[1].clone()]);
    }

    #[test]
    fn spinner_steps_stay_in_range() {
        assert_eq!(stepped_dimension(150, 1), 151);
        assert_eq!(stepped_dimension(150, -1), 149);
        assert_eq!(stepped_dimension(1, -1), 1);
        assert_eq!(stepped_dimension(10_000, 1), 10_000);
    }

    #[test]
    fn messages_fill_in_the_count_and_the_error() {
        assert_eq!(generated_message(1), "Generated 1 thumbnail.");
        assert_eq!(generated_message(0), "Generated 0 thumbnails.");
        assert_eq!(generated_message(4), "Generated 4 thumbnails.");
        assert_eq!(failed_message("disk full"), "Generation failed: disk full");
    }

    #[test]
    fn keyboard_moves_and_clamps_at_both_ends() {
        let (_, files) = temp_files(&["k1.png", "k2.png", "k3.png", "k4.png"]);
        let mut list = ThumbnailList::default();
        list.add(files.clone());
        // With nothing selected, Down selects the first row.
        assert!(list.selected.is_empty());
        list.move_selection(1, false);
        assert_eq!(list.selected, BTreeSet::from([0]));
        // Up at the top stays clamped at 0.
        list.move_selection(-1, false);
        assert_eq!(list.selected, BTreeSet::from([0]));
        // Down steps through rows and clamps at the end.
        list.move_selection(1, false);
        assert_eq!(list.selected, BTreeSet::from([1]));
        list.move_selection(1, false);
        assert_eq!(list.selected, BTreeSet::from([2]));
        list.move_selection(1, false);
        assert_eq!(list.selected, BTreeSet::from([3]));
        list.move_selection(1, false);
        assert_eq!(list.selected, BTreeSet::from([3]));
        // Out-of-range deltas clamp without panicking.
        list.move_selection(i64::MIN, false);
        assert_eq!(list.selected, BTreeSet::from([0]));
        list.move_selection(i64::MAX, false);
        assert_eq!(list.selected, BTreeSet::from([3]));
        // With nothing selected, Up selects the last row.
        list.click(3, true, false);
        assert!(list.selected.is_empty());
        list.move_selection(-1, false);
        assert_eq!(list.selected, BTreeSet::from([3]));
    }

    #[test]
    fn keyboard_shift_extends_and_shrinks_from_anchor() {
        let (_, files) = temp_files(&["s1.png", "s2.png", "s3.png", "s4.png", "s5.png"]);
        let mut list = ThumbnailList::default();
        list.add(files.clone());
        // Shift+Down with nothing selected starts at row 0 and makes it the anchor.
        list.move_selection(1, true);
        assert_eq!(list.selected, BTreeSet::from([0]));
        list.move_selection(1, true);
        assert_eq!(list.selected, BTreeSet::from([0, 1]));
        // Starting from row 2, Shift+Down extends and clamps at the end.
        list.click(2, false, false);
        list.move_selection(1, true);
        assert_eq!(list.selected, BTreeSet::from([2, 3]));
        list.move_selection(1, true);
        assert_eq!(list.selected, BTreeSet::from([2, 3, 4]));
        list.move_selection(1, true);
        assert_eq!(list.selected, BTreeSet::from([2, 3, 4]));
        // Shift+Up shrinks back toward anchor 2, then extends above it.
        list.move_selection(-1, true);
        assert_eq!(list.selected, BTreeSet::from([2, 3]));
        list.move_selection(-1, true);
        assert_eq!(list.selected, BTreeSet::from([2]));
        list.move_selection(-1, true);
        assert_eq!(list.selected, BTreeSet::from([1, 2]));
        list.move_selection(-1, true);
        assert_eq!(list.selected, BTreeSet::from([0, 1, 2]));
        list.move_selection(-1, true);
        assert_eq!(list.selected, BTreeSet::from([0, 1, 2]));
        // Shift+Down shrinks the upward range back toward anchor 2.
        list.move_selection(1, true);
        assert_eq!(list.selected, BTreeSet::from([1, 2]));
        // Plain Down collapses selection to the row after the active row (1 -> 2).
        list.move_selection(1, false);
        assert_eq!(list.selected, BTreeSet::from([2]));
    }

    #[test]
    fn keyboard_home_end_and_select_all() {
        let (_, files) = temp_files(&["e1.png", "e2.png", "e3.png", "e4.png", "e5.png"]);
        let mut list = ThumbnailList::default();
        list.add(files.clone());
        // Home and End with nothing selected.
        list.select_to_edge(false, false);
        assert_eq!(list.selected, BTreeSet::from([0]));
        list.select_to_edge(true, false);
        assert_eq!(list.selected, BTreeSet::from([4]));
        // Shift+End and Shift+Home keep the anchor at 2.
        list.click(2, false, false);
        list.select_to_edge(true, true);
        assert_eq!(list.selected, BTreeSet::from([2, 3, 4]));
        list.select_to_edge(false, true);
        assert_eq!(list.selected, BTreeSet::from([0, 1, 2]));
        // Ctrl+A selects every row and keeps the anchor at 2.
        list.click(2, false, false);
        list.select_all();
        assert_eq!(list.selected, BTreeSet::from([0, 1, 2, 3, 4]));
        list.move_selection(1, true);
        assert_eq!(list.selected, BTreeSet::from([2, 3]));
    }

    #[test]
    fn keyboard_navigation_on_empty_list_does_nothing() {
        let mut list = ThumbnailList::default();
        list.move_selection(1, false);
        list.move_selection(-1, false);
        list.move_selection(1, true);
        list.move_selection(-1, true);
        list.select_to_edge(false, false);
        list.select_to_edge(true, false);
        list.select_to_edge(false, true);
        list.select_to_edge(true, true);
        list.select_all();
        assert!(list.selected.is_empty());
        assert_eq!(list.anchor, None);
        assert_eq!(list.active, None);
    }

    #[test]
    fn keyboard_select_all_and_ctrl_deselect_keep_anchor_and_active_consistent() {
        let (_, files) = temp_files(&["a1.png", "a2.png", "a3.png", "a4.png", "a5.png"]);
        let mut list = ThumbnailList::default();
        list.add(files.clone());
        // Ctrl+A with nothing ever selected sets anchor and active to 0, so Down moves to 1 (not last row).
        list.select_all();
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([0, 1, 2, 3, 4]), Some(0)));
        list.move_selection(1, false);
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([1]), Some(1)));
        // Ctrl+A with nothing ever selected followed by Shift+Down selects {0, 1}.
        let mut list = ThumbnailList::default();
        list.add(files.clone());
        list.select_all();
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([0, 1]), Some(1)));
        // Click 1, Ctrl+click 3, Ctrl+click 3 off -> selected {1}, active 1, anchor 1.
        // Ctrl+A keeps active and anchor on 1: Down goes to 2, Shift+Down selects {1, 2}.
        list.click(1, false, false);
        list.click(3, true, false);
        list.click(3, true, false);
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([1]), Some(1)));
        list.select_all();
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([0, 1, 2, 3, 4]), Some(1)));
        list.move_selection(1, false);
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([2]), Some(2)));
        list.click(1, false, false);
        list.click(3, true, false);
        list.click(3, true, false);
        list.select_all();
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([1, 2]), Some(2)));
        // Ctrl+A when both anchor and active are valid and non-zero keeps both.
        list.click(1, false, false);
        list.click(3, false, true);
        list.select_all();
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([0, 1, 2, 3, 4]), Some(3)));
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([1, 2, 3, 4]), Some(4)));
        // Deselecting the last selected row clears anchor and active; Ctrl+A resets both to 0.
        list.click(3, false, false);
        list.click(3, true, false);
        assert!(list.selected.is_empty());
        assert_eq!(list.active_row(), None);
        list.select_all();
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([0, 1, 2, 3, 4]), Some(0)));
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([0, 1]), Some(1)));
    }
}
