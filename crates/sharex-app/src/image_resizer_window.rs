//! The Image resizer window (`ShareX.Tools/Tools/ImageResizer/ImageResizerWindow.axaml` and `ImageResizerViewModel`):
//! a list of images on the left, the size, resize mode and output options in the middle, a live preview of the
//! selected image on the right, and Resize image below. The resizing itself is `sharex_tools::image_resizer`.
//!
//! Clicking the preview opens it in the image viewer (`OnPreviewPointerPressed`, TL-28).

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::tool_style::{path_text, section_heading, tool_panel};
use crate::image_thumbnailer_window::stepped_dimension;
use gpui::component::input::{Input, InputEvent, InputState};
use gpui::{
    canvas, div, fill, point, prelude::FluentBuilder, px, relative, size, App, AppContext,
    Bounds, ClickEvent, Context, Corners, Entity, ExternalPaths, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, Modifiers, ParentElement, Pixels, Render, RenderImage, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use sharex_icons::app as i;
use sharex_l10n::{main as m, tools as s, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_tools::image_resizer::{self as resizer, ImageResizeMode, ImageResizeOutputFormat};
use sharex_ui::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerKind};
use sharex_ui::text_undo::SetText as _;

/// The background color's picker: Avalonia's `ColorPicker` with `IsAlphaEnabled="False" IsAlphaVisible="False"`
/// (`ImageResizerWindow.axaml:152`).
pub(crate) const BACKGROUND_PICKER: ColorPickerKind = ColorPickerKind::ColorPickerOpaque;
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::{dialog, fields, flyout::dismiss_layer, form::combo_list, hsla, icon, slider::Slider, Theme};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// `ToolsIntegration.ShowImageResizerWindow`: opens a new window, with `files` already added (`AddFiles`).
pub fn show(files: Vec<PathBuf>, cx: &mut App) {
    // Width 1180, Height 650, MinWidth 960, MinHeight 560, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(1180.0), px(650.0)), cx);
    let title = SharedString::from(tr(s::ImageResizerWindow_Image_resizer));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(960.0), px(560.0))),
        is_resizable: true,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|cx| {
            let mut view = ImageResizerWindow::new(window, cx);
            view.add_files(files, window, cx);
            view
        })
    });
    sharex_ui::open_detached(opened, "Image resizer window", cx);
}

/// The image list and its selection (`Images`, `SelectedImage` and the ListBox's multiple selection).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImageList {
    pub images: Vec<PathBuf>,
    /// The selected rows (`SetSelectedImages`).
    pub selected: BTreeSet<usize>,
    /// `SelectedImage`: the row the preview shows.
    pub primary: Option<usize>,
    /// Where a Shift click's range starts.
    anchor: Option<usize>,
    /// The most recently clicked or moved-to row, used as the keyboard cursor.
    active: Option<usize>,
}

impl ImageList {
    /// Adds the files that exist, in order, and leaves the selection as it is (the Image thumbnailer's `AddFiles`).
    /// Returns the added files.
    pub fn append(&mut self, files: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
        let added: Vec<PathBuf> = files.into_iter().filter(|f| f.is_file()).collect();
        self.images.extend(added.iter().cloned());
        added
    }

    /// `AddFiles`: adds the files that exist, and selects the first image when none is selected. Returns the added
    /// files.
    pub fn add(&mut self, files: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
        let added = self.append(files);
        if self.primary.is_none() && !self.images.is_empty() {
            self.select_only(0);
        }
        added
    }

    fn select_only(&mut self, index: usize) {
        self.selected = BTreeSet::from([index]);
        self.primary = Some(index);
        self.anchor = Some(index);
        self.active = Some(index);
    }

    /// The active (keyboard cursor) row, when one is selected.
    pub fn active_row(&self) -> Option<usize> {
        let len = self.images.len();
        self.active
            .filter(|&i| i < len && self.selected.contains(&i))
            .or_else(|| self.primary.filter(|&i| i < len && self.selected.contains(&i)))
            .or_else(|| self.selected.last().copied().filter(|&i| i < len))
    }

    fn select_to(&mut self, target: usize, current: Option<usize>, extend: bool) {
        if extend && let Some(curr) = current {
            let anchor = self.anchor.filter(|&a| a < self.images.len() && self.selected.contains(&a)).unwrap_or(curr);
            let (from, to) = if anchor <= target { (anchor, target) } else { (target, anchor) };
            self.selected = (from..=to).collect();
            self.anchor = Some(anchor);
            self.active = Some(target);
            self.primary = Some(target);
        } else {
            self.select_only(target);
        }
    }

    /// Moves the selection by `delta` rows (Up is `-1`, Down is `+1`), clamped to the list ends. With `extend`
    /// (Shift), selects the range from the anchor to the moved-to row while keeping the anchor; `primary` follows
    /// the moved-to row.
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
    /// (Shift), selects the range from the anchor to that edge while keeping the anchor; `primary` follows it.
    pub fn select_to_edge(&mut self, last: bool, extend: bool) {
        if self.images.is_empty() {
            return;
        }
        let target = if last { self.images.len() - 1 } else { 0 };
        let current = self.active_row();
        self.select_to(target, current, extend);
    }

    /// Selects every row. Resolves `active` independently (keeping it if valid, else `primary`, else the last
    /// selected row, else 0) and keeps `anchor` if it was a valid selected row before the call (else uses `active`);
    /// `primary` becomes row 0 only when it was `None`.
    pub fn select_all(&mut self) {
        if self.images.is_empty() {
            return;
        }
        let len = self.images.len();
        let active = self
            .active
            .filter(|&i| i < len)
            .or_else(|| self.primary.filter(|&i| i < len))
            .or_else(|| self.selected.last().copied().filter(|&i| i < len))
            .unwrap_or(0);
        let anchor = self.anchor.filter(|&i| i < len && self.selected.contains(&i)).unwrap_or(active);
        self.active = Some(active);
        self.anchor = Some(anchor);
        self.selected = (0..len).collect();
        if self.primary.is_none() {
            self.primary = Some(0);
        }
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
            if self.primary.is_none_or(|p| !self.selected.contains(&p)) {
                self.primary = Some(anchor);
            }
        } else if toggle {
            // Avalonia's `SelectionModel`: selecting a row makes it the anchor; deselecting another leaves the anchor,
            // and deselecting the anchor or the active row itself moves it to a row still selected.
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
            if self.primary.is_none_or(|p| !self.selected.contains(&p)) {
                self.primary = self.selected.first().copied();
            }
        } else {
            self.select_only(index);
        }
    }

    /// `CanRemove`.
    pub fn can_remove(&self) -> bool {
        !self.selected.is_empty() || self.primary.is_some()
    }

    /// `Remove`: removes the selected rows (or the selected image), then selects the first image.
    pub fn remove_selected(&mut self) {
        let mut rows = self.selected.clone();
        if rows.is_empty() {
            rows.extend(self.primary);
        }
        let mut index = 0;
        self.images.retain(|_| {
            let keep = !rows.contains(&index);
            index += 1;
            keep
        });
        self.selected.clear();
        self.primary = None;
        self.anchor = None;
        self.active = None;
        if !self.images.is_empty() {
            self.select_only(0);
        }
    }

    /// Clears the selection (`SelectedImage = null`, as the Image combiner does after adding or removing).
    pub fn clear_selection(&mut self) {
        self.selected.clear();
        self.primary = None;
        self.anchor = None;
        self.active = None;
    }

    /// Whether the selected image (`primary`) can move by `delta` rows (`CanMoveUp`, `CanMoveDown`).
    pub fn can_move(&self, delta: i64) -> bool {
        self.primary.is_some_and(|i| {
            let target = i as i64 + delta;
            i < self.images.len() && target >= 0 && (target as usize) < self.images.len()
        })
    }

    /// `MoveUp` / `MoveDown`: moves the selected image by `delta` rows (`Images.Move`); it stays the selected row.
    pub fn move_primary(&mut self, delta: i64) -> bool {
        if !self.can_move(delta) {
            return false;
        }
        let Some(from) = self.primary else { return false };
        let to = (from as i64 + delta) as usize;
        let item = self.images.remove(from);
        self.images.insert(to, item);
        self.select_only(to);
        true
    }

    /// `PreviewFilePath`: the selected image, or the first one.
    pub fn preview_file(&self) -> Option<&Path> {
        self.primary.and_then(|i| self.images.get(i)).or(self.images.first()).map(PathBuf::as_path)
    }
}

/// `ImageThumbnailerViewModel_One_image` / `_Image_count` (`ImageCountText`).
pub fn image_count_text(count: usize) -> String {
    let format = if count == 1 { tr(s::ImageThumbnailerViewModel_One_image) } else { tr(s::ImageThumbnailerViewModel_Image_count) };
    format.replace("{0}", &count.to_string())
}

/// A number typed in the Width or Height box: whole pixels from 1 to `MAX_DIMENSION`
/// (`NumericUpDown Minimum="1" Maximum="10000" FormatString="0"`); text that is not a number keeps the last value.
pub fn parse_dimension(text: &str) -> Option<u32> {
    let value = text.trim().parse::<f64>().ok().filter(|v| v.is_finite())?;
    Some(value.round().clamp(1.0, f64::from(resizer::MAX_DIMENSION)) as u32)
}

/// `ImageComparisonSlider.GetImageBounds` with `StretchDirection="DownOnly"`: the image centred in `bounds`, scaled
/// down to fit and never up, with its edges rounded to whole pixels within the control (`Math.Round`, halves to even;
/// the control's own origin `x`, `y` is added after rounding). Sizes are in pixels; an image pixel is one logical
/// pixel, as for a 96 DPI bitmap in Avalonia.
pub fn image_bounds(x: f32, y: f32, width: f32, height: f32, image_width: f32, image_height: f32) -> (f32, f32, f32, f32) {
    if image_width <= 0.0 || image_height <= 0.0 || width <= 0.0 || height <= 0.0 {
        return (x, y, width, height);
    }
    let scale = (width / image_width).min(height / image_height).min(1.0);
    let (w, h) = (image_width * scale, image_height * scale);
    let left = ((width - w) / 2.0).round_ties_even();
    let top = ((height - h) / 2.0).round_ties_even();
    let right = ((width + w) / 2.0).round_ties_even();
    let bottom = ((height + h) / 2.0).round_ties_even();
    (x + left, y + top, (right - left).max(1.0), (bottom - top).max(1.0))
}

/// The preview's texture and size, and the decoded preview for the image viewer.
type Preview = (Arc<RenderImage>, u32, u32, Arc<image::RgbaImage>);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Combo {
    Mode,
    Format,
}

pub struct ImageResizerWindow {
    list: ImageList,
    width: u32,
    height: u32,
    width_input: Entity<InputState>,
    height_input: Entity<InputState>,
    mode: ImageResizeMode,
    format: ImageResizeOutputFormat,
    quality: u8,
    background: Rgba8,
    output_folder: String,
    file_name_input: Entity<InputState>,
    open_combo: Option<Combo>,
    picker: Option<(Entity<ColorPicker>, Subscription)>,
    preview: Option<Preview>,
    preview_loading: bool,
    preview_version: u64,
    preview_task: Option<Task<()>>,
    busy: bool,
    message: String,
    focus: FocusHandle,
    list_focus: FocusHandle,
    list_scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl ImageResizerWindow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let width_input = cx.new(|cx| InputState::new(window, cx).default_value(resizer::DEFAULT_WIDTH.to_string()));
        let height_input = cx.new(|cx| InputState::new(window, cx).default_value(resizer::DEFAULT_HEIGHT.to_string()));
        sharex_ui::text_undo::number_box(&width_input, cx);
        sharex_ui::text_undo::number_box(&height_input, cx);
        let file_name_input = cx.new(|cx| InputState::new(window, cx).default_value(resizer::DEFAULT_OUTPUT_FILE_NAME));
        let subscriptions = vec![
            cx.subscribe_in(&width_input, window, |this: &mut Self, state, e: &InputEvent, window, cx| this.dimension_event(true, state, e, window, cx)),
            cx.subscribe_in(&height_input, window, |this: &mut Self, state, e: &InputEvent, window, cx| this.dimension_event(false, state, e, window, cx)),
            // `OnOutputFileNameChanged`: `NotifyStateChanged`.
            cx.subscribe(&file_name_input, |this: &mut Self, _, e: &InputEvent, cx| {
                if let InputEvent::Change = e {
                    this.message.clear();
                    cx.notify();
                }
            }),
        ];
        Self {
            list: ImageList::default(),
            width: resizer::DEFAULT_WIDTH,
            height: resizer::DEFAULT_HEIGHT,
            width_input,
            height_input,
            mode: ImageResizeMode::default(),
            format: ImageResizeOutputFormat::default(),
            quality: resizer::DEFAULT_JPEG_QUALITY,
            background: Rgba8::WHITE,
            output_folder: String::new(),
            file_name_input,
            open_combo: None,
            picker: None,
            preview: None,
            preview_loading: false,
            preview_version: 0,
            preview_task: None,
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
                    self.options_changed(window, cx);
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
            self.options_changed(window, cx);
        }
        cx.notify();
    }

    fn file_name(&self, cx: &App) -> String {
        self.file_name_input.read(cx).value().to_string()
    }

    /// `CanResize`.
    fn can_resize(&self, cx: &App) -> bool {
        !self.busy && resizer::can_resize(!self.list.images.is_empty(), self.width, self.height, Path::new(&self.output_folder), &self.file_name(cx))
    }

    /// `AddFiles`: the output folder starts as the folder of the first image added.
    fn add_files(&mut self, files: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let added = self.list.add(files);
        if self.output_folder.is_empty()
            && let Some(first) = added.first()
        {
            self.output_folder = resizer::default_output_folder(first).to_string_lossy().into_owned();
        }
        self.collection_changed(window, cx);
    }

    /// `NotifyCollectionChanged`.
    fn collection_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.message.clear();
        self.refresh_preview(window, cx);
        cx.notify();
    }

    /// `NotifyOptionsChanged`.
    fn options_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.message.clear();
        self.refresh_preview(window, cx);
        cx.notify();
    }

    fn set_preview(&mut self, preview: Option<Preview>, window: &mut Window) {
        if let Some((old, _, _, _)) = std::mem::replace(&mut self.preview, preview) {
            let _ = window.drop_image(old);
        }
    }

    /// `QueuePreviewRefresh`: after 100ms without another change, resizes the selected image to a preview of at most
    /// 1600 pixels in the chosen format, off the UI thread. A newer refresh replaces the pending one.
    fn refresh_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.preview_version += 1;
        let version = self.preview_version;
        let Some(file) = self.list.preview_file().filter(|f| f.is_file()).map(Path::to_path_buf) else {
            self.preview_task = None;
            self.set_preview(None, window);
            self.preview_loading = false;
            return;
        };
        self.preview_loading = true;
        let (width, height, mode, format, quality) = (self.width, self.height, self.mode, self.format, self.quality);
        let background = image::Rgba([self.background.r, self.background.g, self.background.b, 255]);
        self.preview_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            let result = sharex_ui::large_stack::spawn_fallible("image-resizer-preview", move || {
                let bytes = resizer::create_preview(&file, width, height, mode, format, quality, background)?;
                if bytes.is_empty() {
                    return Ok(None);
                }
                let image = image::load_from_memory(&bytes)?.into_rgba8();
                let (w, h) = image.dimensions();
                anyhow::Ok(Some((sharex_editor::surface::render_image(&image, 0, 0, w, h), w, h, Arc::new(image))))
            })
            .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.preview_version != version {
                    return;
                }
                match result {
                    Ok(preview) => this.set_preview(preview, window),
                    Err(e) => {
                        this.set_preview(None, window);
                        log::warn!("failed to create the resize preview: {e:#}");
                    }
                }
                this.preview_loading = false;
                cx.notify();
            });
        }));
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::file().file_types(sharex_ui::open_dialog::image_all_types()).multiple(true).title(tr(s::ImageThumbnailerWindow_Add_images_dialog)), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                let _ = this.update_in(cx, |this, window, cx| this.add_files(paths, window, cx));
            }
        })
        .detach();
    }

    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list.remove_selected();
        self.collection_changed(window, cx);
    }

    fn browse_output_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::folder().start_folder_opt(sharex_ui::open_dialog::existing_folder(&self.output_folder)).title(tr(s::ImageThumbnailerWindow_Choose_output_folder_dialog)), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(folder) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| {
                    this.output_folder = folder.to_string_lossy().into_owned();
                    this.message.clear();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// `ResizeAsync`: resizes every image off the UI thread, then opens the folder of the first output file. A
    /// failure shows its message under the options.
    fn resize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_resize(cx) {
            return;
        }
        let images = self.list.images.clone();
        let (width, height, mode, format, quality) = (self.width, self.height, self.mode, self.format, self.quality);
        let background = image::Rgba([self.background.r, self.background.g, self.background.b, 255]);
        let folder = PathBuf::from(&self.output_folder);
        let file_name = self.file_name(cx);
        self.busy = true;
        self.message.clear();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = sharex_ui::large_stack::spawn_fallible("image-resizer", move || {
                resizer::resize_images(&images, width, height, mode, format, quality, background, &folder, &file_name)
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(files) => {
                        if let Some(first) = files.first() {
                            sharex_core::shell::show_in_explorer(first);
                        }
                    }
                    Err(e) => {
                        log::warn!("failed to resize images: {e:#}");
                        this.message = format!("{e:#}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_combo(&mut self, combo: Combo, e: &ClickEvent, cx: &mut Context<Self>) {
        let key = if combo == Combo::Mode { "resize-mode" } else { "resize-format" };
        if sharex_ui::dismiss::just_closed(key, e) {
            return;
        }
        self.picker = None;
        self.open_combo = if self.open_combo == Some(combo) { None } else { Some(combo) };
        cx.notify();
    }

    fn toggle_picker(&mut self, e: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if sharex_ui::dismiss::just_closed("resize-background", e) {
            return;
        }
        self.open_combo = None;
        if self.picker.take().is_some() {
            cx.notify();
            return;
        }
        let picker = cx.new(|cx| ColorPicker::new(self.background, window, cx).kind(BACKGROUND_PICKER));
        let subscription = cx.subscribe_in(&picker, window, |this: &mut Self, _, e: &ColorPickerEvent, window, cx| {
            if let ColorPickerEvent::Changed(c) = *e {
                // `IsAlphaEnabled="False"`: the color is always opaque.
                let c = Rgba8 { a: 255, ..c };
                if c != this.background {
                    this.background = c;
                    this.options_changed(window, cx);
                }
            }
        });
        self.picker = Some((picker, subscription));
        cx.notify();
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
                // `Padding="8,0"` on both sides of the text; the 2px for the caret are taken from the right side, as
                // measured against the reference.
                sharex_ui::text_menu::beside_text(div().flex_1().h_full().min_w_0().mr(px(6.0)).flex().items_center().justify_center()).child(div().w(px(text_width)).child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(state).appearance(false).px_0(), tr(if is_width { s::ImageThumbnailerWindow_Width } else { s::ImageThumbnailerWindow_Height })), state))),
            )
            .child(
                sharex_ui::text_menu::keeps_press(div().h_full().flex())
                    .child(sharex_ui::form::spin_button(SharedString::from(format!("{id}-up")), true, can_up, p, step(1)))
                    .child(sharex_ui::form::spin_button(SharedString::from(format!("{id}-down")), false, can_down, p, step(-1))),
            )
    }

    fn combo(&self, combo: Combo, items: Vec<SharedString>, selected: usize, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (id, list_id) = if combo == Combo::Mode { ("resize-mode", "resize-mode-list") } else { ("resize-format", "resize-format-list") };
        let open = self.open_combo == Some(combo);
        let text = items.get(selected).cloned();
        let select = std::rc::Rc::new(fields::by_value(cx, move |this: &mut Self, index: usize, window, cx| {
            this.open_combo = None;
            match combo {
                Combo::Mode => this.mode = ImageResizeMode::from_index(index as i64),
                Combo::Format => this.format = ImageResizeOutputFormat::from_index(index as i64),
            }
            this.options_changed(window, cx);
        }));
        let set_open = fields::by_value(cx, move |this: &mut Self, open: bool, _, cx| {
            if open {
                this.picker = None;
                this.open_combo = Some(combo);
            } else if this.open_combo == Some(combo) {
                this.open_combo = None;
            }
            cx.notify();
        });
        let nav = combo::state(id, window, cx);
        let keys = ComboKeys::new(open, items.clone(), Some(selected), set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        });
        // `ComboBox` (padding 8,6, min height 40) keeps its content's width, the selected item in SemiBold.
        // Named after the label in front of it (D034).
        let name = tr(if combo == Combo::Mode { s::ImageResizerWindow_Resize_mode } else { s::DirectoryIndexerWindow_Output_format });
        let trigger = sharex_ui::a11y::name(fields::combo(id, text, "", true, p), name).font_weight(FontWeight::SEMIBOLD).on_click(cx.listener(move |this, e, _, cx| this.toggle_combo(combo, e, cx)));
        let mut el = div().relative().child(combo::keyboard(trigger, &nav, keys, p, window, cx));
        if open {
            let list = combo_list(list_id, items, selected, 180.0, nav.read(cx).list(), p, move |i, w, cx| select(i, w, cx));
            el = sharex_ui::combo::with_drop_down(el, list, 3);
        }
        el
    }

    /// Applies a selection change to the image list, refreshing the preview when its file changed.
    fn update_selection(&mut self, change: impl FnOnce(&mut ImageList), window: &mut Window, cx: &mut Context<Self>) {
        let before = self.list.preview_file().map(Path::to_path_buf);
        change(&mut self.list);
        if self.list.preview_file().map(Path::to_path_buf) != before {
            self.refresh_preview(window, cx);
        }
        cx.notify();
    }

    fn on_list_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = ListKey::of(e, cx) else { return };
        let before = self.list.active_row();
        self.update_selection(|list| key.apply(list), window, cx);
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
        let mut rows = sharex_ui::a11y::list_box(div().id("resize-images"), self.list.images.len())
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
                    .apply(div().id(("resize-image", index))).map(sharex_ui::focus::list_item)
                    .relative()
                    .flex_none()
                    .pl(px(16.0))
                    .pr(px(16.0))
                    .pt(px(12.0))
                    .pb(px(16.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    // The template's `ColumnSpacing="10"` measures 12px from the 12px icon to the text on the reference.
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
                        this.update_selection(|list| list.click(index, toggle, range), window, cx);
                    })),
            );
        }
        let can_remove = self.list.can_remove();
        div()
            .w(px(360.0))
            .flex_none()
            .min_h_0()
            .child(tool_panel(p).size_full().flex().flex_col().gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            sharex_ui::a11y::name(dialog::button_for("resize-add", sharex_ui::controls::ButtonContent::TextBlock, true, p), tr(s::ImageThumbnailerWindow_Add))
                                .child(sharex_ui::fields::icon_label(8.0, |size| sharex_ui::controls::button_icon(i::PLUS, size, false, true, p), sharex_ui::fields::button_text_block(tr(s::ImageThumbnailerWindow_Add), cx)))
                                .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                        )
                        .child(
                            sharex_ui::a11y::name(sharex_ui::controls::button_frame("resize-remove", p, false, !can_remove), tr(m::AccessibleName_Remove))
                                .min_h(px(40.0))
                                .px(px(10.0))
                                .flex()
                                .items_center()
                                .child(sharex_ui::fields::icon_only(40.0, 13.0, |size| sharex_ui::controls::button_icon(i::TRASH, size, false, can_remove, p)))
                                .when(can_remove, |d| d.on_click(cx.listener(|this, _, window, cx| this.remove(window, cx)))),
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
                ))
    }

    fn preview_panel(&self, p: &Palette) -> impl IntoElement {
        let path = self.list.preview_file().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        let mut body = div().flex_1().min_h_0().relative();
        if self.preview_loading {
            // `ProgressBar IsIndeterminate="True" Height="4"` over the top of the preview.
            body = body.child(sharex_ui::progress::busy_bar("resize-preview-loading", p).absolute().top_0().left_0().right_0());
        }
        if let Some((image, w, h, source)) = self.preview.clone() {
            let (w, h) = (w as f32, h as f32);
            // `OnPreviewPointerPressed`: the preview in the image viewer, named after the previewed file (`Cursor="Hand"`).
            let name = Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned());
            body = body.child(
                div()
                    .id("resize-preview-viewer")
                    .absolute()
                    .top(px(12.0))
                    .left(px(12.0))
                    .right(px(12.0))
                    .bottom(px(12.0))
                    .cursor_pointer()
                    .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| crate::image_viewer::show_image(source.clone(), name.clone(), cx)),
            );
            body = body.child(
                canvas(
                    |_, _, _| (),
                    move |bounds: Bounds<Pixels>, _, window: &mut Window, _: &mut App| {
                        let (x, y, bw, bh) = image_bounds(f32::from(bounds.origin.x), f32::from(bounds.origin.y), f32::from(bounds.size.width), f32::from(bounds.size.height), w, h);
                        let target = Bounds::new(point(px(x), px(y)), size(px(bw), px(bh)));
                        paint_checkerboard(target, bounds.origin, window);
                        let _ = window.paint_image(target, target, Corners::default(), image, 0, false);
                    },
                )
                .absolute()
                .top(px(12.0))
                .left(px(12.0))
                .right(px(12.0))
                .bottom(px(12.0)),
            );
        }
        if self.list.images.is_empty() {
            body = body.child(div().absolute().inset_0().flex().items_center().justify_center().child(icon(i::IMAGE, 54.0, p.text_secondary)));
        }
        div().flex_1().min_w_0().min_h_0().child(
            tool_panel(p)
                .p_0()
                .size_full()
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(
                    div()
                        .bg(hsla(p.background_toolbar))
                        .scaled_border_b(1.0)
                        .border_color(hsla(p.border))
                        .px(px(12.0))
                        // Padding 12,10 around a TextBlock line that Avalonia's layout rounding takes up to 18px.
                        .h(px(39.0))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(path_text(path, p).flex_1())
                        .child(div().text_color(hsla(p.text_secondary)).child(format!("{} × {}", self.width, self.height))),
                )
                .child(body),
        )
    }

    fn options(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let row = |label_width: f32, label: &'static str, control: gpui::AnyElement| {
            div().flex().items_center().gap(px(10.0)).child(cut_label(label, label_width, p)).child(control)
        };
        let modes: Vec<SharedString> = [s::ImageResizerWindow_Fill, s::ImageResizerWindow_Fit, s::ImageResizerWindow_Stretch].iter().map(|k| SharedString::from(tr(*k))).collect();
        let formats: Vec<SharedString> = vec!["PNG".into(), "JPEG".into()];
        let resize = tool_panel(p)
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(section_heading(tr(s::ImageResizerWindow_Resize_image), p))
            .child(row(90.0, tr(s::ImageThumbnailerWindow_Width), self.numeric("resize-width", true, p, window, cx).into_any_element()))
            .child(row(90.0, tr(s::ImageThumbnailerWindow_Height), self.numeric("resize-height", false, p, window, cx).into_any_element()))
            .child(row(90.0, tr(s::ImageResizerWindow_Resize_mode), self.combo(Combo::Mode, modes, self.mode.index() as usize, p, window, cx).into_any_element()));

        let is_jpeg = self.format == ImageResizeOutputFormat::Jpeg;
        let mut output = tool_panel(p)
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(section_heading(tr(s::ImageThumbnailerWindow_Output), p))
            .child(row(110.0, tr(s::DirectoryIndexerWindow_Output_format), self.combo(Combo::Format, formats, self.format.index() as usize, p, window, cx).into_any_element()));
        if is_jpeg {
            let quality = Slider::new("resize-quality", f32::from(self.quality), 0.0, 100.0)
                .name(tr(s::ImageThumbnailerWindow_JPEG_quality))
                // The `*` column (136px) and Fluent's horizontal slider height, measured on the reference.
                .width(136.0)
                .height(50.0)
                .on_change(fields::by_value(cx, |this: &mut Self, v: f32, window, cx| {
                    let v = v.round().clamp(0.0, 100.0) as u8;
                    if v != this.quality {
                        this.quality = v;
                        this.options_changed(window, cx);
                    }
                }));
            output = output.child(row(
                110.0,
                tr(s::ImageThumbnailerWindow_JPEG_quality),
                div().flex_1().flex().items_center().gap(px(10.0)).child(div().flex_1().child(quality)).child(div().min_w(px(40.0)).child(format!("{}%", self.quality))).into_any_element(),
            ));
            // Avalonia's `ColorPicker` button: 64x32 in Fluent's `SystemControlBackgroundBaseLowBrush`, the color in a
            // 2px inset on the left and a chevron on the right (measured on the reference).
            let base_low = if p.is_dark() { Rgba8::argb(0x33FFFFFF) } else { Rgba8::argb(0x33000000) };
            let mut color = div().relative().child(
                // A `Button` named after the row's label (D034).
                sharex_ui::a11y::button(div().id("resize-background"), tr(s::PinToScreenOptionsWindow_Background_color))
                    .w(px(64.0))
                    .h(px(32.0))
                    .p(px(2.0))
                    .rounded(px(4.0))
                    .bg(hsla(base_low))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .child(div().w(px(29.0)).h_full().rounded_l(px(2.0)).bg(hsla(self.background)))
                    .child(div().flex_1().flex().justify_center().child(icon(i::CHEVRON_DOWN, 12.0, p.text)))
                    .on_click(cx.listener(|this, e, window, cx| this.toggle_picker(e, window, cx)))
                    .map(|d| sharex_ui::focus::tab_stop(d, true, p)),
            );
            if let Some((picker, _)) = &self.picker {
                color = color.child(
                    sharex_ui::dismiss::popup(
                        div().absolute().top(px(36.0)).left_0().child(
                            div().id("resize-background-popup").occlude().bg(hsla(p.control_background)).scaled_border(1.0).border_color(hsla(p.border)).rounded(px(4.0)).p(px(8.0)).child(picker.clone()),
                        ),
                    )
                    .with_priority(3),
                );
            }
            output = output.child(row(110.0, tr(s::PinToScreenOptionsWindow_Background_color), color.into_any_element()));
        }
        output = output
            // Hidden rows keep the Grid's `RowSpacing`: two more 10px gaps without the JPEG rows.
            .when(!is_jpeg, |d| d.child(div().h(px(10.0))))
            .child(row_label(tr(s::ImageThumbnailerWindow_File_name_template), p))
            .child(fields::text_box_for(&gpui::Focusable::focus_handle(&self.file_name_input, cx), true, p).child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(fields::input(&self.file_name_input), tr(s::ImageThumbnailerWindow_File_name_template)), &self.file_name_input)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(path_text(self.output_folder.clone(), p).flex_1())
                    .child(sharex_ui::a11y::name(dialog::button("resize-browse", p), tr(s::ImageThumbnailerWindow_Browse)).child(tr(s::ImageThumbnailerWindow_Browse)).on_click(cx.listener(|this, _, window, cx| this.browse_output_folder(window, cx)))),
            );

        div()
            .w(px(340.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(resize)
            .child(output)
            .when(!self.message.trim().is_empty(), |d| {
                d.child(tool_panel(p).child(div().font_weight(FontWeight::SEMIBOLD).text_color(hsla(p.text_secondary)).child(sharex_ui::line_text::wrapping(self.message.clone()))))
            })
    }
}

/// A key an image list handles (`ListBox`): Select All, or a move of the selection by one row or to an end, extending
/// it with Shift.
#[derive(Clone, Copy)]
pub(crate) enum ListKey {
    SelectAll,
    Step(i64, bool),
    Edge(bool, bool),
}

/// A list [`ListKey`] works on.
pub(crate) trait SelectionList {
    fn step(&mut self, delta: i64, extend: bool);
    fn to_edge(&mut self, last: bool, extend: bool);
    fn all(&mut self);
}

impl SelectionList for ImageList {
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

impl ListKey {
    /// The list key `e` is, if any.
    pub(crate) fn of(e: &KeyDownEvent, cx: &App) -> Option<Self> {
        let m = e.keystroke.modifiers;
        let key = e.keystroke.key.as_str();
        if is_select_all_key(key, m, Modifiers::secondary_key(cx)) {
            return Some(Self::SelectAll);
        }
        if !is_nav_modifiers(m) {
            return None;
        }
        match key {
            "up" => Some(Self::Step(-1, m.shift)),
            "down" => Some(Self::Step(1, m.shift)),
            "home" => Some(Self::Edge(false, m.shift)),
            "end" => Some(Self::Edge(true, m.shift)),
            _ => None,
        }
    }

    /// Whether the key moves the keyboard to another row.
    pub(crate) fn moves(self) -> bool {
        !matches!(self, Self::SelectAll)
    }

    pub(crate) fn apply(self, list: &mut impl SelectionList) {
        match self {
            Self::SelectAll => list.all(),
            Self::Step(delta, extend) => list.step(delta, extend),
            Self::Edge(last, extend) => list.to_edge(last, extend),
        }
    }
}

/// Whether a keystroke is Select All (`Ctrl+A` on Windows/Linux, `Cmd+A` on macOS) with no extra modifiers held.
pub(crate) fn is_select_all_key(key: &str, modifiers: Modifiers, secondary: Modifiers) -> bool {
    key == "a" && modifiers == secondary
}

/// Whether modifiers allow list navigation (`Up`, `Down`, `Home`, `End`, optionally with `Shift`). Ignores
/// `modifiers.function`, which macOS sets on arrow keys and `Fn+Left`/`Fn+Right` (`Home`/`End`).
pub(crate) fn is_nav_modifiers(modifiers: Modifiers) -> bool {
    !modifiers.control && !modifiers.alt && !modifiers.platform
}


/// `TextBlock.row-label`: normal weight in the secondary text color.
pub(crate) fn row_label(text: &'static str, p: &Palette) -> gpui::Div {
    div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(sharex_ui::line_text::wrapping(text))
}

/// The empty image list's hint (`Drop images here or use the Add button`), a `TextBlock` without wrapping in a
/// centred `StackPanel`: centred when it fits, otherwise on one line from the panel's left edge and cut at its right
/// one (German, Japanese), as Avalonia clips it.
pub(crate) fn drop_hint(text: &'static str, p: &Palette) -> gpui::Div {
    div().max_w_full().overflow_hidden().whitespace_nowrap().text_color(hsla(p.text_secondary)).child(text)
}

/// `TextBlock.row-label` in a fixed grid column (`ColumnDefinitions="90,*"`): the class doesn't wrap, so a label longer
/// than the column (German "Größenänderungsmodus", "Wasserzeichentyp") stays on one line and is cut at its edge, as
/// Avalonia clips it, instead of breaking inside the word.
pub(crate) fn cut_label(text: &'static str, width: f32, p: &Palette) -> gpui::Div {
    div().w(px(width)).flex_none().overflow_hidden().whitespace_nowrap().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(text)
}

/// `ImageComparisonSlider.CreateCheckerBrush`: 12px cells of #EBEBEB and #CDCDCD behind the preview, tiled from the
/// control's top-left corner (`origin`), not the image's.
pub(crate) fn paint_checkerboard(bounds: Bounds<Pixels>, origin: gpui::Point<Pixels>, window: &mut Window) {
    const CELL: f32 = 12.0;
    window.paint_quad(fill(bounds, hsla(Rgba8::rgb(0xEBEBEB))));
    let dark = hsla(Rgba8::rgb(0xCDCDCD));
    let (ox, oy) = (f32::from(origin.x), f32::from(origin.y));
    let first_col = ((f32::from(bounds.origin.x) - ox) / CELL).floor() as i32;
    let first_row = ((f32::from(bounds.origin.y) - oy) / CELL).floor() as i32;
    let last_col = ((f32::from(bounds.right()) - ox) / CELL).ceil() as i32;
    let last_row = ((f32::from(bounds.bottom()) - oy) / CELL).ceil() as i32;
    for y in first_row..last_row {
        for x in first_col..last_col {
            if (x + y).rem_euclid(2) == 1 {
                let cell = Bounds::new(point(px(ox + x as f32 * CELL), px(oy + y as f32 * CELL)), size(px(CELL), px(CELL))).intersect(&bounds);
                window.paint_quad(fill(cell, dark));
            }
        }
    }
}

impl Render for ImageResizerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let can_resize = self.can_resize(cx);
        if !self.focus.contains_focused(window, cx) && window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        div()
            .id("image-resizer")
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
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap(px(12.0))
                    .child(self.image_list(&p, window, cx))
                    .child(self.options(&p, window, cx))
                    .child(self.preview_panel(&p)),
            )
            .child(
                div().flex().justify_end().child(
                    sharex_ui::a11y::name(sharex_ui::controls::button_frame("resize-run", &p, false, !can_resize), tr(s::ImageResizerWindow_Resize_image))
                        .min_h(px(40.0))
                        .px(px(10.0))
                        .py(px(6.0))
                        .flex()
                        .items_center()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(hsla(sharex_ui::controls::button_text(sharex_ui::controls::ButtonContent::TextBlock, can_resize, &p).rest))
                        .child(sharex_ui::fields::icon_label(8.0, |size| sharex_ui::controls::button_icon(i::RESIZE, size, false, can_resize, &p), sharex_ui::fields::button_text_block(tr(s::ImageResizerWindow_Resize_image), cx)))
                        .when(can_resize, |d| d.on_click(cx.listener(|this, _, window, cx| this.resize(window, cx)))),
                ),
            )
            .when(self.open_combo.is_some() || self.picker.is_some(), |d| {
                let e = cx.entity().downgrade();
                d.child(dismiss_layer(sharex_ui::dismiss::Kind::Popup, move |w, cx| {
                    let _ = e.update(cx, |v, cx| {
                        let key = match (v.open_combo, v.picker.is_some()) {
                            (Some(Combo::Mode), _) => "resize-mode",
                            (Some(Combo::Format), _) => "resize-format",
                            (None, _) => "resize-background",
                        };
                        sharex_ui::dismiss::closed_by_press(key, w.mouse_position());
                        v.open_combo = None;
                        v.picker = None;
                        cx.notify();
                    });
                }))
            })
            // `DragDrop.AllowDrop`: dropped files are added.
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.add_files(paths.paths().to_vec(), window, cx);
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_files;

    #[test]
    fn background_picker_has_no_alpha_and_no_eyedropper() {
        // #1069: the C# `ColorPicker` is `IsAlphaEnabled="False" IsAlphaVisible="False"`.
        assert!(!BACKGROUND_PICKER.has_alpha() && !BACKGROUND_PICKER.has_eyedropper());
    }

    #[test]
    fn adding_keeps_existing_files_and_selects_the_first() {
        let (dir, files) = temp_files(&["a.png", "b.png"]);
        let mut list = ImageList::default();
        let added = list.add(vec![files[0].clone(), dir.join("missing.png"), files[1].clone()]);
        assert_eq!(added, files);
        assert_eq!(list.images, files);
        assert_eq!(list.primary, Some(0));
        assert_eq!(list.selected, BTreeSet::from([0]));
        assert_eq!(list.preview_file(), Some(files[0].as_path()));
        // Adding more keeps the selection.
        list.click(1, false, false);
        list.add(vec![files[0].clone()]);
        assert_eq!(list.primary, Some(1));
        assert_eq!(list.images.len(), 3);
    }

    #[test]
    fn clicks_select_toggle_and_extend() {
        let (_, files) = temp_files(&["c.png", "d.png", "e.png", "f.png"]);
        let mut list = ImageList::default();
        list.add(files.clone());
        list.click(2, false, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([2]), Some(2)));
        list.click(0, true, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0, 2]), Some(2)));
        list.click(2, true, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0]), Some(0)));
        // Shift extends from the row last selected (0), not from the one deselected after it (2).
        list.click(1, false, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0, 1]), Some(0)));
        // With Ctrl as well, the range is added.
        list.click(3, true, false);
        list.click(2, true, true);
        assert_eq!(list.selected, BTreeSet::from([0, 1, 2, 3]));
        // A row past the end is ignored.
        list.click(9, false, false);
        assert_eq!(list.selected.len(), 4);
    }

    #[test]
    fn shift_clicks_extend_from_the_row_last_selected() {
        let (_, files) = temp_files(&["c.png", "d.png", "e.png", "f.png"]);
        let mut list = ImageList::default();
        list.append(files.clone());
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
    fn removing_drops_the_selected_rows_and_selects_the_first() {
        let (_, files) = temp_files(&["g.png", "h.png", "i.png"]);
        let mut list = ImageList::default();
        assert!(!list.can_remove());
        list.add(files.clone());
        assert!(list.can_remove());
        list.click(0, false, false);
        list.click(2, true, false);
        list.remove_selected();
        assert_eq!(list.images, vec![files[1].clone()]);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0]), Some(0)));
        list.remove_selected();
        assert!(list.images.is_empty());
        assert_eq!(list.primary, None);
        assert!(!list.can_remove());
        assert_eq!(list.preview_file(), None);
    }

    #[test]
    fn dimensions_are_whole_pixels_in_range() {
        assert_eq!(parse_dimension(" 1920 "), Some(1920));
        assert_eq!(parse_dimension("0"), Some(1));
        assert_eq!(parse_dimension("99999"), Some(10_000));
        assert_eq!(parse_dimension("12.4"), Some(12));
        assert_eq!(parse_dimension(""), None);
        assert_eq!(parse_dimension("abc"), None);
    }

    #[test]
    fn preview_is_centred_and_only_scaled_down() {
        // Smaller than the area: drawn at its own size, centred.
        assert_eq!(image_bounds(0.0, 0.0, 400.0, 300.0, 200.0, 100.0), (100.0, 100.0, 200.0, 100.0));
        // Larger: scaled down to fit the narrower side.
        // Halves round to even within the control, like `Math.Round`: the edges 37.5 and 262.5 go to 38 and 262.
        assert_eq!(image_bounds(10.0, 20.0, 400.0, 300.0, 1600.0, 900.0), (10.0, 58.0, 400.0, 224.0));
        // 122.5 rounds down to 122, as the reference draws a 256px image in a 501px tall preview.
        assert_eq!(image_bounds(0.0, 69.0, 400.0, 501.0, 256.0, 256.0), (72.0, 191.0, 256.0, 256.0));
        // No image: the whole area.
        assert_eq!(image_bounds(0.0, 0.0, 50.0, 40.0, 0.0, 10.0), (0.0, 0.0, 50.0, 40.0));
    }

    #[test]
    fn image_count_text_uses_singular_for_one() {
        assert_eq!(image_count_text(1), "1 image");
        assert_eq!(image_count_text(3), "3 images");
        assert_eq!(image_count_text(0), "0 images");
    }

    #[test]
    fn keyboard_moves_and_clamps_at_both_ends() {
        let (_, files) = temp_files(&["k1.png", "k2.png", "k3.png", "k4.png"]);
        let mut list = ImageList::default();
        list.add(files.clone());
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0]), Some(0)));
        // Up at the top stays clamped at 0.
        list.move_selection(-1, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0]), Some(0)));
        // Down steps through rows and clamps at the end.
        list.move_selection(1, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([1]), Some(1)));
        list.move_selection(1, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([2]), Some(2)));
        list.move_selection(1, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([3]), Some(3)));
        list.move_selection(1, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([3]), Some(3)));
        // Out-of-range deltas clamp without panicking.
        list.move_selection(i64::MIN, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0]), Some(0)));
        list.move_selection(i64::MAX, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([3]), Some(3)));
        // With nothing selected, Down selects the first row and Up selects the last row.
        list.click(3, true, false);
        assert!(list.selected.is_empty());
        assert_eq!(list.primary, None);
        list.move_selection(1, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0]), Some(0)));
        list.click(0, true, false);
        assert!(list.selected.is_empty());
        assert_eq!(list.primary, None);
        list.move_selection(-1, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([3]), Some(3)));
    }

    #[test]
    fn keyboard_shift_extends_and_shrinks_from_anchor() {
        let (_, files) = temp_files(&["s1.png", "s2.png", "s3.png", "s4.png", "s5.png"]);
        let mut list = ImageList::default();
        list.add(files.clone());
        list.click(2, false, false);
        // Shift+Down extends from anchor 2 and moves primary along with it.
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([2, 3]), Some(3)));
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([2, 3, 4]), Some(4)));
        // Clamped at the end.
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([2, 3, 4]), Some(4)));
        // Shift+Up shrinks back toward anchor 2, then extends above it.
        list.move_selection(-1, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([2, 3]), Some(3)));
        list.move_selection(-1, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([2]), Some(2)));
        list.move_selection(-1, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([1, 2]), Some(1)));
        list.move_selection(-1, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0, 1, 2]), Some(0)));
        list.move_selection(-1, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0, 1, 2]), Some(0)));
        // Shift+Down shrinks the upward range back toward anchor 2.
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([1, 2]), Some(1)));
        // Plain Down collapses selection to the row after primary (1 -> 2) and updates the anchor.
        list.move_selection(1, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([2]), Some(2)));
    }

    #[test]
    fn keyboard_home_end_and_select_all() {
        let (_, files) = temp_files(&["e1.png", "e2.png", "e3.png", "e4.png", "e5.png"]);
        let mut list = ImageList::default();
        list.add(files.clone());
        list.click(2, false, false);
        // Shift+End selects from anchor 2 to the last row and moves primary to 4.
        list.select_to_edge(true, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([2, 3, 4]), Some(4)));
        // Shift+Home keeps anchor 2 and flips the range to 0..=2 with primary at 0.
        list.select_to_edge(false, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0, 1, 2]), Some(0)));
        // Plain End and Home select a single row and move primary and anchor.
        list.select_to_edge(true, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([4]), Some(4)));
        list.select_to_edge(false, false);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([0]), Some(0)));
        // Ctrl+A selects every row and keeps primary and anchor where they are.
        list.click(2, false, false);
        list.select_all();
        assert_eq!(list.selected, BTreeSet::from([0, 1, 2, 3, 4]));
        assert_eq!(list.primary, Some(2));
        // Anchor stayed at 2: Shift+Down selects 2..=3.
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.primary), (BTreeSet::from([2, 3]), Some(3)));
        // Ctrl+A when primary is None sets primary to 0.
        list.click(1, false, false);
        list.click(1, true, false);
        assert_eq!(list.primary, None);
        list.select_all();
        assert_eq!(list.selected, BTreeSet::from([0, 1, 2, 3, 4]));
        assert_eq!(list.primary, Some(0));
    }

    #[test]
    fn keyboard_navigation_on_empty_list_does_nothing() {
        let mut list = ImageList::default();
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
        assert_eq!(list.primary, None);
        assert_eq!(list.anchor, None);
        assert_eq!(list.active, None);
    }

    #[test]
    fn keyboard_cursor_follows_shift_and_ctrl_clicks() {
        let (_, files) = temp_files(&["c1.png", "c2.png", "c3.png", "c4.png", "c5.png"]);
        let mut list = ImageList::default();
        list.add(files.clone());
        // Click 1, Shift+click 3 leaves primary at 1, but keyboard cursor moves to 3.
        list.click(1, false, false);
        list.click(3, false, true);
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([1, 2, 3]), Some(1), Some(3)));
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([1, 2, 3, 4]), Some(4), Some(4)));
        // Click 0, Ctrl+click 3 leaves primary at 0, but keyboard cursor moves to 3.
        list.click(0, false, false);
        list.click(3, true, false);
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([0, 3]), Some(0), Some(3)));
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([3, 4]), Some(4), Some(4)));
        // Plain Down after Ctrl+click moves from the last clicked row (3 -> 4), not from primary (0).
        list.click(0, false, false);
        list.click(3, true, false);
        list.move_selection(1, false);
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([4]), Some(4), Some(4)));
    }

    #[test]
    fn keyboard_select_all_and_ctrl_deselect_keep_anchor_and_active_consistent() {
        let (_, files) = temp_files(&["a1.png", "a2.png", "a3.png", "a4.png", "a5.png"]);
        let mut list = ImageList::default();
        list.append(files.clone());
        // Ctrl+A with nothing ever selected sets anchor and active to 0, so Down moves to 1 (not last row).
        list.select_all();
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([0, 1, 2, 3, 4]), Some(0)));
        list.move_selection(1, false);
        assert_eq!((list.selected.clone(), list.active_row()), (BTreeSet::from([1]), Some(1)));
        // Ctrl+A with nothing ever selected followed by Shift+Down selects {0, 1}.
        let mut list = ImageList::default();
        list.append(files.clone());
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

    #[test]
    fn keyboard_select_all_preserves_valid_cursor_and_resets_stale_anchor() {
        let (_, files) = temp_files(&["a1.png", "a2.png", "a3.png", "a4.png", "a5.png"]);
        let mut list = ImageList::default();
        list.add(files.clone());
        // Click 1, Ctrl+click 3, Ctrl+click 3 off -> selected {1}, primary 1, active 1, stale anchor 3.
        // Ctrl+A must keep active at 1 and reset only the stale anchor to 1 (not move active to 0).
        list.click(1, false, false);
        list.click(3, true, false);
        list.click(3, true, false);
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([1]), Some(1), Some(1)));
        list.select_all();
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([0, 1, 2, 3, 4]), Some(1), Some(1)));
        // Down moves from 1 -> 2.
        list.move_selection(1, false);
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([2]), Some(2), Some(2)));
        // Repeat the same sequence and test Shift+Down -> {1, 2}.
        list.click(1, false, false);
        list.click(3, true, false);
        list.click(3, true, false);
        list.select_all();
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([1, 2]), Some(2), Some(2)));
        // Ctrl+A when nothing was ever selected sets cursor, anchor and primary to 0.
        let mut empty_sel = ImageList { images: files.clone(), ..Default::default() };
        empty_sel.select_all();
        assert_eq!((empty_sel.selected.clone(), empty_sel.primary, empty_sel.active_row()), (BTreeSet::from([0, 1, 2, 3, 4]), Some(0), Some(0)));
        empty_sel.move_selection(1, true);
        assert_eq!((empty_sel.selected.clone(), empty_sel.primary, empty_sel.active_row()), (BTreeSet::from([0, 1]), Some(1), Some(1)));
        // Click row 3, Ctrl+click row 3 off, Ctrl+A -> cursor, anchor and primary reset to 0.
        list.click(3, false, false);
        list.click(3, true, false);
        assert!(list.selected.is_empty());
        assert_eq!(list.primary, None);
        list.select_all();
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([0, 1, 2, 3, 4]), Some(0), Some(0)));
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([0, 1]), Some(1), Some(1)));
        // Ctrl+A when both anchor and active are valid and non-zero keeps both.
        list.click(1, false, false);
        list.click(3, false, true);
        list.select_all();
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([0, 1, 2, 3, 4]), Some(1), Some(3)));
        list.move_selection(1, true);
        assert_eq!((list.selected.clone(), list.primary, list.active_row()), (BTreeSet::from([1, 2, 3, 4]), Some(4), Some(4)));
    }

    #[test]
    fn select_all_and_nav_modifier_checks() {
        let ctrl = Modifiers::control();
        let cmd = Modifiers::command();
        // Linux/Windows (secondary = Control).
        assert!(is_select_all_key("a", ctrl, ctrl));
        assert!(!is_select_all_key("a", ctrl | Modifiers::super_key(), ctrl));
        assert!(!is_select_all_key("a", ctrl | Modifiers::shift(), ctrl));
        assert!(!is_select_all_key("a", ctrl | Modifiers::alt(), ctrl));
        assert!(!is_select_all_key("a", ctrl | Modifiers::function(), ctrl));
        assert!(!is_select_all_key("a", Modifiers::super_key(), ctrl));
        assert!(!is_select_all_key("a", Modifiers::none(), ctrl));
        assert!(!is_select_all_key("b", ctrl, ctrl));
        // macOS (secondary = Command/platform).
        assert!(is_select_all_key("a", cmd, cmd));
        assert!(!is_select_all_key("a", cmd | ctrl, cmd));
        assert!(!is_select_all_key("a", cmd | Modifiers::shift(), cmd));
        assert!(!is_select_all_key("a", cmd | Modifiers::function(), cmd));
        assert!(!is_select_all_key("a", ctrl, cmd));
        // Navigation keys allow Shift and macOS's Fn flag, but reject Control, Alt and Cmd/Super.
        assert!(is_nav_modifiers(Modifiers::none()));
        assert!(is_nav_modifiers(Modifiers::shift()));
        assert!(is_nav_modifiers(Modifiers::function()));
        assert!(is_nav_modifiers(Modifiers::function() | Modifiers::shift()));
        assert!(!is_nav_modifiers(ctrl));
        assert!(!is_nav_modifiers(Modifiers::alt()));
        assert!(!is_nav_modifiers(cmd));
        assert!(!is_nav_modifiers(cmd | Modifiers::function()));
        assert!(!is_nav_modifiers(ctrl | Modifiers::shift()));
    }
}
