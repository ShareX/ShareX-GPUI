//! The Image watermark window (`ShareX.Tools/Tools/ImageWatermark/ImageWatermarkWindow.axaml` and
//! `ImageWatermarkViewModel`): a list of images on the left, the watermark and output options in the middle, a live
//! preview of the selected image with the watermark on the right, and Apply watermark below. The watermarking itself
//! is `sharex_tools::image_watermark`.
//!
//! Clicking the preview opens it in the image viewer (`OnPreviewPointerPressed`, TL-28).

use crate::image_resizer_window::ListKey;
use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::tool_style::{path_text, section_heading, tool_panel};
use crate::image_converter_window::{preview_size_text, slider_value};
use crate::image_resizer_window::{cut_label, drop_hint, image_bounds, image_count_text, paint_checkerboard, row_label, ImageList};
use gpui::component::input::{Input, InputEvent, InputState};
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, relative, size, Animation, AnimationExt, AnyElement, App, AppContext, Bounds,
    ClickEvent, Context, Corners, Entity, ExternalPaths, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Pixels, Render, RenderImage, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use sharex_icons::app as i;
use sharex_l10n::{tools as s, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_tools::image_watermark::{
    self as watermark, ImageWatermarkOptions, ImageWatermarkOutputFormat as Format, ImageWatermarkPosition as Position,
    ImageWatermarkType as WatermarkType,
};
use sharex_ui::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerKind};
use sharex_ui::text_undo::SetText as _;

/// The text and background colors' picker: `ColorPicker` with `IsAlphaEnabled="False" IsAlphaVisible="False"`
/// (`ImageWatermarkWindow.axaml:102`, `:170`).
const COLOR_PICKER: ColorPickerKind = ColorPickerKind::ColorPickerOpaque;
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::{dialog, fields, flyout::dismiss_layer, form::combo_list, hsla, icon, slider::Slider, Theme};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// `ToolsIntegration.ShowImageWatermarkWindow`: opens a new, empty window.
pub fn show(cx: &mut App) {
    // Width 1220, Height 700, MinWidth 1000, MinHeight 600, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(1220.0), px(700.0)), cx);
    let title = SharedString::from(tr(s::ImageWatermarkWindow_Image_watermark));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(1000.0), px(600.0))),
        is_resizable: true,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|cx| ImageWatermarkWindow::new(window, cx))
    });
    sharex_ui::open_detached(opened, "Image watermark window", cx);
}

/// `OutputFormatOptions`, in `ImageWatermarkOutputFormat` order.
pub const OUTPUT_FORMATS: [&str; 2] = ["PNG", "JPEG"];

/// A typed `NumericUpDown` value (`FormatString="0"`): the whole number, clamped to the box's range; text that is not
/// a number keeps the last value.
pub fn parse_number(text: &str, min: i32, max: i32) -> Option<i32> {
    let value = text.trim().parse::<f64>().ok().filter(|v| v.is_finite())?;
    Some(value.round().clamp(f64::from(min), f64::from(max)) as i32)
}

/// A rotation slider's value as the whole degree shown beside it (`Slider Minimum="-180" Maximum="180"`,
/// `StringFormat={}{0:0}°`).
pub fn rotation_value(value: f32) -> i32 {
    value.round().clamp(-180.0, 180.0) as i32
}

/// The preview: the image and its size in pixels.
struct Preview {
    image: Arc<RenderImage>,
    /// The decoded preview, for the image viewer.
    source: Arc<image::RgbaImage>,
    width: u32,
    height: u32,
}

/// The combo boxes of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Combo {
    Type,
    Position,
    Format,
}

impl Combo {
    fn id(self) -> &'static str {
        match self {
            Combo::Type => "watermark-type",
            Combo::Position => "watermark-position",
            Combo::Format => "watermark-format",
        }
    }

    /// The label in front of the combo box, which names it for screen readers (D034).
    fn label(self) -> &'static str {
        tr(match self {
            Combo::Type => s::ImageWatermarkWindow_Watermark_type,
            Combo::Position => s::ImageWatermarkWindow_Position,
            Combo::Format => s::DirectoryIndexerWindow_Output_format,
        })
    }

    /// The items, as the view model's option lists give them.
    fn items(self) -> Vec<SharedString> {
        let keys: &[sharex_l10n::Key] = match self {
            // `WatermarkTypeOptions`.
            Combo::Type => &[s::DirectoryIndexerViewModel_Text, s::AnalyzeImageWindow_Image],
            // `PositionOptions`.
            Combo::Position => &[
                s::PinToScreenOptionsViewModel_Top_left,
                s::PinToScreenOptionsViewModel_Top_center,
                s::PinToScreenOptionsViewModel_Top_right,
                s::PinToScreenOptionsViewModel_Middle_left,
                s::PinToScreenOptionsViewModel_Center,
                s::PinToScreenOptionsViewModel_Middle_right,
                s::PinToScreenOptionsViewModel_Bottom_left,
                s::PinToScreenOptionsViewModel_Bottom_center,
                s::PinToScreenOptionsViewModel_Bottom_right,
            ],
            Combo::Format => return OUTPUT_FORMATS.iter().map(|f| SharedString::from(*f)).collect(),
        };
        keys.iter().map(|k| SharedString::from(tr(*k))).collect()
    }

    fn selected(self, w: &ImageWatermarkWindow) -> usize {
        match self {
            Combo::Type => WatermarkType::ALL.iter().position(|t| *t == w.options.watermark_type).unwrap_or(0),
            Combo::Position => Position::ALL.iter().position(|p| *p == w.options.position).unwrap_or(0),
            Combo::Format => usize::from(w.format == Format::Jpeg),
        }
    }
}

/// The two number boxes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Number {
    /// `TextSize`: `Minimum="1" Maximum="500"`.
    TextSize,
    /// `Margin`: `Minimum="0" Maximum="10000"`.
    Margin,
}

impl Number {
    fn range(self) -> (i32, i32) {
        match self {
            Number::TextSize => (1, 500),
            Number::Margin => (0, 10_000),
        }
    }

    fn id(self) -> &'static str {
        match self {
            Number::TextSize => "watermark-text-size",
            Number::Margin => "watermark-margin",
        }
    }

    fn label(self) -> &'static str {
        tr(match self {
            Number::TextSize => s::ImageWatermarkWindow_Font_size,
            Number::Margin => s::ImageWatermarkWindow_Margin,
        })
    }
}

/// The two colour pickers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Picker {
    Text,
    Background,
}

impl Picker {
    fn key(self) -> &'static str {
        match self {
            Picker::Text => "watermark-text-color",
            Picker::Background => "watermark-background",
        }
    }
}

pub struct ImageWatermarkWindow {
    list: ImageList,
    options: ImageWatermarkOptions,
    watermark_image: String,
    format: Format,
    quality: u8,
    background: Rgba8,
    output_folder: String,
    text_input: Entity<InputState>,
    text_size_input: Entity<InputState>,
    margin_input: Entity<InputState>,
    file_name_input: Entity<InputState>,
    open_combo: Option<Combo>,
    picker: Option<(Picker, Entity<ColorPicker>, Subscription)>,
    preview: Option<Preview>,
    preview_size: String,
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

impl ImageWatermarkWindow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // `WatermarkText` starts as the localized "Watermark".
        let text = tr(s::ImageWatermarkWindow_Watermark);
        let options = ImageWatermarkOptions { text: text.to_string(), ..Default::default() };
        let text_input = cx.new(|cx| InputState::new(window, cx).default_value(text));
        let text_size_input = cx.new(|cx| InputState::new(window, cx).default_value(format!("{}", options.text_size)));
        let margin_input = cx.new(|cx| InputState::new(window, cx).default_value(options.margin.to_string()));
        sharex_ui::text_undo::number_box(&text_size_input, cx);
        sharex_ui::text_undo::number_box(&margin_input, cx);
        let file_name_input = cx.new(|cx| InputState::new(window, cx).default_value(watermark::DEFAULT_OUTPUT_FILE_NAME));
        let subscriptions = vec![
            // `OnWatermarkTextChanged`: `NotifyOptionsChanged`.
            cx.subscribe_in(&text_input, window, |this: &mut Self, state, e: &InputEvent, window, cx| {
                if let InputEvent::Change = e {
                    let text = state.read(cx).value().to_string();
                    this.update_options(|o| o.text = text, window, cx);
                }
            }),
            cx.subscribe_in(&text_size_input, window, |this: &mut Self, state, e: &InputEvent, window, cx| this.number_event(Number::TextSize, state, e, window, cx)),
            cx.subscribe_in(&margin_input, window, |this: &mut Self, state, e: &InputEvent, window, cx| this.number_event(Number::Margin, state, e, window, cx)),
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
            options,
            watermark_image: String::new(),
            format: Format::default(),
            quality: watermark::DEFAULT_JPEG_QUALITY,
            background: Rgba8::WHITE,
            output_folder: String::new(),
            text_input,
            text_size_input,
            margin_input,
            file_name_input,
            open_combo: None,
            picker: None,
            preview: None,
            preview_size: String::new(),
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

    fn number(&self, number: Number) -> i32 {
        match number {
            Number::TextSize => self.options.text_size.round() as i32,
            Number::Margin => self.options.margin,
        }
    }

    fn set_number(&mut self, number: Number, value: i32, window: &mut Window, cx: &mut Context<Self>) {
        self.update_options(
            |o| match number {
                Number::TextSize => o.text_size = value as f32,
                Number::Margin => o.margin = value,
            },
            window,
            cx,
        );
    }

    fn number_input(&self, number: Number) -> Entity<InputState> {
        match number {
            Number::TextSize => self.text_size_input.clone(),
            Number::Margin => self.margin_input.clone(),
        }
    }

    /// A number box changed: a valid number takes effect as it is typed; on Enter or leaving the box the text shows
    /// the value in use again, as `NumericUpDown` does when it commits.
    fn number_event(&mut self, number: Number, state: &Entity<InputState>, e: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (min, max) = number.range();
        match e {
            InputEvent::Change => {
                if let Some(v) = parse_number(&state.read(cx).value(), min, max)
                    && v != self.number(number)
                {
                    self.set_number(number, v, window, cx);
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } | InputEvent::Blur => {
                let value = self.number(number).to_string();
                state.set_text_if_changed(value, window, cx);
            }
            _ => {}
        }
    }

    /// A spinner button: steps the value in use and shows it in the box.
    fn step_number(&mut self, number: Number, delta: i32, window: &mut Window, cx: &mut Context<Self>) {
        let (min, max) = number.range();
        let current = self.number(number);
        let value = current.saturating_add(delta).clamp(min, max);
        self.number_input(number).set_text(value.to_string(), window, cx);
        if value != current {
            self.set_number(number, value, window, cx);
        }
        cx.notify();
    }

    fn file_name(&self, cx: &App) -> String {
        self.file_name_input.read(cx).value().to_string()
    }

    /// `CanApply`.
    fn can_apply(&self, cx: &App) -> bool {
        !self.busy
            && watermark::can_apply(!self.list.images.is_empty(), &self.options, Path::new(&self.watermark_image), Path::new(&self.output_folder), &self.file_name(cx))
    }

    fn background_color(&self) -> image::Rgba<u8> {
        image::Rgba([self.background.r, self.background.g, self.background.b, 255])
    }

    /// `AddFiles`: the output folder starts as the folder of the first image added.
    fn add_files(&mut self, files: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let added = self.list.add(files);
        if self.output_folder.is_empty()
            && let Some(first) = added.first()
        {
            self.output_folder = watermark::default_output_folder(first).to_string_lossy().into_owned();
        }
        self.options_changed(window, cx);
    }

    /// `NotifyCollectionChanged` and `NotifyOptionsChanged`: clear the message and refresh the preview.
    fn options_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.message.clear();
        self.refresh_preview(window, cx);
        cx.notify();
    }

    fn update_options(&mut self, f: impl FnOnce(&mut ImageWatermarkOptions), window: &mut Window, cx: &mut Context<Self>) {
        let before = self.options.clone();
        f(&mut self.options);
        if self.options != before {
            self.options_changed(window, cx);
        }
    }

    fn set_preview(&mut self, preview: Option<Preview>, window: &mut Window) {
        if let Some(old) = std::mem::replace(&mut self.preview, preview) {
            let _ = window.drop_image(old.image);
        }
    }

    /// `QueuePreviewRefresh`: after 100ms without another change, watermarks the selected image, capped at 1600
    /// pixels, off the UI thread, and shows the encoded result. A newer refresh replaces the pending one; a failure
    /// clears the preview and its size.
    fn refresh_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.preview_version += 1;
        let version = self.preview_version;
        let Some(file) = self.list.preview_file().filter(|f| f.is_file()).map(Path::to_path_buf) else {
            self.preview_task = None;
            self.set_preview(None, window);
            self.preview_size.clear();
            self.preview_loading = false;
            return;
        };
        self.preview_loading = true;
        let options = self.options.clone();
        let watermark_image = PathBuf::from(&self.watermark_image);
        let (format, quality, background) = (self.format, self.quality, self.background_color());
        self.preview_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            let result = sharex_ui::large_stack::spawn_fallible("image-watermark-preview", move || {
                let preview = watermark::create_preview(&file, &watermark_image, &options, format, quality, background)?;
                let size = preview_size_text(preview.width, preview.height);
                if preview.data.is_empty() {
                    return anyhow::Ok((None, size));
                }
                let image = image::load_from_memory(&preview.data)?.into_rgba8();
                let (w, h) = image.dimensions();
                let render = sharex_editor::surface::render_image(&image, 0, 0, w, h);
                Ok((Some(Preview { image: render, source: Arc::new(image), width: w, height: h }), size))
            })
            .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.preview_version != version {
                    return;
                }
                match result {
                    Ok((preview, size)) => {
                        this.set_preview(preview, window);
                        this.preview_size = size;
                    }
                    Err(e) => {
                        this.set_preview(None, window);
                        this.preview_size.clear();
                        log::warn!("failed to create the watermark preview: {e:#}");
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
        self.options_changed(window, cx);
    }

    /// `BrowseWatermarkImageAsync`: one image file, as the watermark.
    fn browse_watermark_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = sharex_ui::open_dialog::prompt_for_paths(sharex_ui::open_dialog::OpenOptions::file().file_types(sharex_ui::open_dialog::image_all_types()).title(tr(s::IconConverterViewModel_Select_image_dialog)), cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await
                && let Some(file) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.watermark_image = file.to_string_lossy().into_owned();
                    this.options_changed(window, cx);
                });
            }
        })
        .detach();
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

    /// `ApplyAsync`: watermarks every image off the UI thread, then opens the folder of the first output file. A
    /// failure shows its message under the options.
    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_apply(cx) {
            return;
        }
        let images = self.list.images.clone();
        let options = self.options.clone();
        let watermark_image = PathBuf::from(&self.watermark_image);
        let (format, quality, background) = (self.format, self.quality, self.background_color());
        let folder = PathBuf::from(&self.output_folder);
        let file_name = self.file_name(cx);
        self.busy = true;
        self.message.clear();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = sharex_ui::large_stack::spawn_fallible("image-watermark", move || {
                watermark::watermark_images(&images, &watermark_image, &options, format, quality, background, &folder, &file_name)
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
                        log::warn!("failed to watermark images: {e:#}");
                        this.message = format!("{e:#}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_combo(&mut self, combo: Combo, e: &ClickEvent, cx: &mut Context<Self>) {
        if sharex_ui::dismiss::just_closed(combo.id(), e) {
            return;
        }
        self.picker = None;
        self.open_combo = if self.open_combo == Some(combo) { None } else { Some(combo) };
        cx.notify();
    }

    fn select(&mut self, combo: Combo, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.open_combo = None;
        match combo {
            Combo::Type => self.update_options(|o| o.watermark_type = WatermarkType::from_index(index), window, cx),
            Combo::Position => self.update_options(|o| o.position = Position::from_index(index), window, cx),
            Combo::Format => {
                let format = if index == 1 { Format::Jpeg } else { Format::Png };
                if format != self.format {
                    self.format = format;
                    self.options_changed(window, cx);
                }
            }
        }
        cx.notify();
    }

    fn picker_color(&self, picker: Picker) -> Rgba8 {
        match picker {
            Picker::Text => {
                let [r, g, b, _] = self.options.text_color.0;
                Rgba8 { r, g, b, a: 255 }
            }
            Picker::Background => Rgba8 { a: 255, ..self.background },
        }
    }

    fn toggle_picker(&mut self, which: Picker, e: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if sharex_ui::dismiss::just_closed(which.key(), e) {
            return;
        }
        self.open_combo = None;
        if let Some((open, _, _)) = self.picker.take()
            && open == which
        {
            cx.notify();
            return;
        }
        let picker = cx.new(|cx| ColorPicker::new(self.picker_color(which), window, cx).kind(COLOR_PICKER));
        let subscription = cx.subscribe_in(&picker, window, move |this: &mut Self, _, e: &ColorPickerEvent, window, cx| {
            if let ColorPickerEvent::Changed(c) = *e {
                // `IsAlphaEnabled="False"`: the colour is always opaque.
                match which {
                    Picker::Text => this.update_options(|o| o.text_color = image::Rgba([c.r, c.g, c.b, 255]), window, cx),
                    Picker::Background => {
                        let color = Rgba8 { r: c.r, g: c.g, b: c.b, a: 255 };
                        if color != this.background {
                            this.background = color;
                            this.options_changed(window, cx);
                        }
                    }
                }
            }
        });
        self.picker = Some((which, picker, subscription));
        cx.notify();
    }

    fn combo(&self, combo: Combo, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let id = combo.id();
        let items = combo.items();
        let selected = combo.selected(self);
        let text = items.get(selected).cloned();
        // `ComboBox` left in the `*` column, as wide as its selected item (SemiBold) and the chevron (measured: 73px
        // for "Text", 125 for "Bottom right").
        let button = sharex_ui::a11y::name(crate::analyze_image_window::auto_combo(id, text, "", p, window, cx), combo.label())
            .on_click(cx.listener(move |this, e, _, cx| this.toggle_combo(combo, e, cx)));
        let select = std::rc::Rc::new(fields::by_value(cx, move |this: &mut Self, index: usize, window, cx| this.select(combo, index, window, cx)));
        let set_open = fields::by_value(cx, move |this: &mut Self, open: bool, _, cx| {
            if open {
                this.picker = None;
                this.open_combo = Some(combo);
            } else if this.open_combo == Some(combo) {
                this.open_combo = None;
            }
            cx.notify();
        });
        let keys = ComboKeys::new(self.open_combo == Some(combo), items.clone(), Some(selected), set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        });
        let (button, list_keys) = combo::attach(id, button, keys, p, window, cx);
        let mut el = div().relative().flex_1().min_w_0().flex().child(button);
        if self.open_combo == Some(combo) {
            let list = combo_list(SharedString::from(format!("{id}-list")), items, selected, 120.0, list_keys, p, move |i, w, cx| select(i, w, cx));
            // Kept inside the window, as Avalonia's popup moves to stay on screen.
            el = sharex_ui::combo::with_drop_down(el, list, 3);
        }
        el
    }

    /// A `NumericUpDown`: the number box with the two spinner buttons side by side on the right.
    fn numeric(&self, number: Number, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let id = number.id();
        let state = self.number_input(number);
        let step = |delta: i32| cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| this.step_number(number, delta, window, cx));
        // A button stops at its end of the range (`SetValidSpinDirection`).
        let ((min, max), value) = (number.range(), self.number(number));
        let (can_up, can_down) = (value < max, value > min);
        fields::text_box(p)
            .flex_1()
            .h(px(40.0))
            .pr(px(0.0))
            .child(div().flex_1().min_w_0().mr(px(6.0)).child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(&state).appearance(false).px_0().text_center(), number.label()), &state)))
            .child(
                sharex_ui::text_menu::keeps_press(div().h_full().flex())
                    .child(sharex_ui::form::spin_button(SharedString::from(format!("{id}-up")), true, can_up, p, step(1)))
                    .child(sharex_ui::form::spin_button(SharedString::from(format!("{id}-down")), false, can_down, p, step(-1))),
            )
    }

    /// A `Grid ColumnDefinitions="110,*,Auto"` row: the label, a slider in the `*` column and its value.
    #[allow(clippy::too_many_arguments)]
    fn slider_row(&self, id: &'static str, label: &'static str, value: f32, (min, max): (f32, f32), text: String, set: fn(&mut Self, f32, &mut Window, &mut Context<Self>), p: &Palette, cx: &mut Context<Self>) -> gpui::Div {
        let slider = Slider::new(id, value, min, max)
            .name(label)
            // The `*` column of the 360px panel beside the 40px value column (measured: 155), and Fluent's horizontal
            // slider height, as on the Image resizer.
            .width(155.0)
            .height(50.0)
            // Fluent's own track here: 2px, white at 40% on dark (measured #7C7C7C on the panel).
            .track(sharex_ui::slider::fluent_track(p))
            .track_height(2.0)
            .on_change(fields::by_value(cx, move |this: &mut Self, v: f32, window, cx| set(this, v, window, cx)));
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(cut_label(label, 110.0, p))
            .child(div().flex_1().child(slider))
            .child(div().min_w(px(40.0)).flex_none().child(text))
    }

    /// Avalonia's `ColorPicker` button: 64x32 in Fluent's `SystemControlBackgroundBaseLowBrush`, the colour in a 2px
    /// inset on the left and a chevron on the right, as on the Image resizer.
    fn color_button(&self, which: Picker, name: &'static str, p: &Palette, cx: &mut Context<Self>) -> gpui::Div {
        let base_low = if p.is_dark() { Rgba8::argb(0x33FFFFFF) } else { Rgba8::argb(0x33000000) };
        let color_value = self.picker_color(which);
        let mut color = div().relative().child(
            // A `Button` named after the row's label (D034).
            sharex_ui::a11y::button(div().id(which.key()), name)
                .w(px(64.0))
                .h(px(32.0))
                .p(px(2.0))
                .rounded(px(4.0))
                .bg(hsla(base_low))
                .flex()
                .items_center()
                .cursor_pointer()
                .child(div().w(px(29.0)).h_full().rounded_l(px(2.0)).bg(hsla(color_value)))
                .child(div().flex_1().flex().justify_center().child(icon(i::CHEVRON_DOWN, 16.0, p.text)))
                .on_click(cx.listener(move |this, e, window, cx| this.toggle_picker(which, e, window, cx)))
                .map(|d| sharex_ui::focus::tab_stop(d, true, p)),
        );
        if let Some((open, picker, _)) = &self.picker
            && *open == which
        {
            // Kept on screen, as Avalonia's flyout moves to stay on screen.
            color = color.child(
                div().absolute().top(px(36.0)).left_0().child(
                    sharex_ui::dismiss::popup(gpui::anchored().snap_to_window_with_margin(px(4.0)).child(
                        div()
                            .id(SharedString::from(format!("{}-popup", which.key())))
                            .occlude()
                            .bg(hsla(p.control_background))
                            .scaled_border(1.0)
                            .border_color(hsla(p.border))
                            .rounded(px(4.0))
                            .p(px(8.0))
                            .child(picker.clone()),
                    ))
                    .with_priority(3),
                ),
            );
        }
        color
    }

    /// The middle column: the Watermark panel, the Output panel and the message, in a `ScrollViewer`.
    fn options_column(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let o = &self.options;
        let row = |label: &'static str, control: AnyElement| div().flex().items_center().gap(px(10.0)).child(cut_label(label, 110.0, p)).child(control);

        let mut watermark_panel = tool_panel(p)
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(section_heading(tr(s::ImageWatermarkWindow_Watermark), p))
            .child(row(Combo::Type.label(), self.combo(Combo::Type, p, window, cx).into_any_element()));
        match o.watermark_type {
            WatermarkType::Text => {
                let text = tr(s::DirectoryIndexerViewModel_Text);
                watermark_panel = watermark_panel
                    .child(row(text, fields::text_box(p).flex_1().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(fields::input(&self.text_input), text), &self.text_input)).into_any_element()))
                    .child(row(Number::TextSize.label(), self.numeric(Number::TextSize, p, cx).into_any_element()))
                    .child(row(tr(s::MonitorTestWindow_Color), self.color_button(Picker::Text, tr(s::MonitorTestWindow_Color), p, cx).into_any_element()));
            }
            WatermarkType::Image => {
                let image_label = tr(s::AnalyzeImageWindow_Image);
                watermark_panel = watermark_panel
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(cut_label(image_label, 110.0, p))
                            .child(path_text(self.watermark_image.clone(), p).flex_1())
                            .child(
                                sharex_ui::a11y::name(dialog::button("watermark-image-browse", p), tr(s::ImageThumbnailerWindow_Browse))
                                    .child(tr(s::ImageThumbnailerWindow_Browse))
                                    .on_click(cx.listener(|this, _, window, cx| this.browse_watermark_image(window, cx))),
                            ),
                    )
                    .child(self.slider_row(
                        "watermark-scale",
                        tr(s::ImageWatermarkWindow_Scale),
                        o.image_scale as f32,
                        (1.0, 100.0),
                        format!("{}%", o.image_scale),
                        |this, v, window, cx| this.update_options(|o| o.image_scale = i32::from(slider_value(v)).max(1), window, cx),
                        p,
                        cx,
                    ));
            }
        }
        watermark_panel = watermark_panel
            .child(row(Combo::Position.label(), self.combo(Combo::Position, p, window, cx).into_any_element()))
            .child(row(Number::Margin.label(), self.numeric(Number::Margin, p, cx).into_any_element()))
            .child(self.slider_row(
                "watermark-opacity",
                tr(s::InspectWindowWindow_Opacity),
                o.opacity as f32,
                (0.0, 100.0),
                format!("{}%", o.opacity),
                |this, v, window, cx| this.update_options(|o| o.opacity = i32::from(slider_value(v)), window, cx),
                p,
                cx,
            ))
            .child(self.slider_row(
                "watermark-rotation",
                tr(s::ImageWatermarkWindow_Rotation),
                o.rotation,
                (-180.0, 180.0),
                format!("{}°", o.rotation.round() as i32),
                |this, v, window, cx| this.update_options(|o| o.rotation = rotation_value(v) as f32, window, cx),
                p,
                cx,
            ));

        let mut output = tool_panel(p)
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(section_heading(tr(s::ImageThumbnailerWindow_Output), p))
            .child(row(Combo::Format.label(), self.combo(Combo::Format, p, window, cx).into_any_element()));
        if self.format == Format::Jpeg {
            let quality = self.quality;
            output = output
                .child(self.slider_row(
                    "watermark-quality",
                    tr(s::ImageThumbnailerWindow_JPEG_quality),
                    f32::from(quality),
                    (0.0, 100.0),
                    format!("{quality}%"),
                    |this, v, window, cx| {
                        let v = slider_value(v);
                        if v != this.quality {
                            this.quality = v;
                            this.options_changed(window, cx);
                        }
                    },
                    p,
                    cx,
                ))
                .child(row(
                    tr(s::PinToScreenOptionsWindow_Background_color),
                    self.color_button(Picker::Background, tr(s::PinToScreenOptionsWindow_Background_color), p, cx).into_any_element(),
                ));
        }
        let file_name_label = tr(s::ImageThumbnailerWindow_File_name_template);
        output = output
            .child(row_label(file_name_label, p).min_h(px(18.0)))
            .child(fields::text_box(p).child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(fields::input(&self.file_name_input), file_name_label), &self.file_name_input)))
            .child(
                div().flex().items_center().gap(px(8.0)).child(path_text(self.output_folder.clone(), p).flex_1()).child(
                    sharex_ui::a11y::name(dialog::button("watermark-browse", p), tr(s::ImageThumbnailerWindow_Browse))
                        .child(tr(s::ImageThumbnailerWindow_Browse))
                        .on_click(cx.listener(|this, _, window, cx| this.browse_output_folder(window, cx))),
                ),
            );

        // `ScrollViewer HorizontalScrollBarVisibility="Disabled"` around the options.
        let options_scroll = sharex_ui::focus::keyed_scroll("watermark-options", window, cx);
        div().w(px(360.0)).flex_none().min_h_0().child(
            sharex_ui::focus::scroll_viewer(div(), &options_scroll)
                .id("watermark-options")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&options_scroll)
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(watermark_panel)
                .child(output)
                .when(!self.message.trim().is_empty(), |d| {
                    d.child(tool_panel(p).child(div().font_weight(FontWeight::SEMIBOLD).text_color(hsla(p.text_secondary)).child(sharex_ui::line_text::wrapping(self.message.clone()))))
                })
                .vertical_scroll_bar(&options_scroll, cx),
        )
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

    /// The left column: Add, Remove, the count and the `ListBox` of images.
    fn image_list(&self, p: &Palette, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hover = hsla(p.control_background_hover);
        let focused = sharex_ui::focus::keyboard_focused(&self.list_focus, window, cx);
        let active = self.list.active_row();
        // A `ListBox` of the files for screen readers, each named after its path as the C# `ListBoxItem`s are.
        let mut rows = sharex_ui::a11y::list_box(div().id("watermark-images"), self.list.images.len())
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
                    .apply(div().id(("watermark-image", index))).map(sharex_ui::focus::list_item)
                    .relative()
                    .flex_none()
                    .pl(px(16.0))
                    .pr(px(16.0))
                    .pt(px(12.0))
                    .pb(px(16.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    // The template's ColumnSpacing="10".
                    .gap(px(10.0))
                    .when(selected, |d| d.bg(sharex_ui::accent_gradient(p)))
                    .when(!selected, |d| d.hover(move |s| s.bg(hover)))
                    .child(icon(i::IMAGE, 14.0, if selected { p.accent_foreground } else { p.text_secondary }))
                    // A ListBoxItem's text is Normal (measured).
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(FontWeight::NORMAL).text_color(hsla(fg)).child(name))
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
        div().w(px(340.0)).flex_none().min_h_0().child(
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
                            sharex_ui::a11y::name(dialog::button_for("watermark-add", sharex_ui::controls::ButtonContent::TextBlock, true, p), tr(s::ImageThumbnailerWindow_Add))
                                .child(sharex_ui::fields::icon_label(8.0, |size| sharex_ui::controls::button_icon(i::PLUS, size, false, true, p), sharex_ui::fields::button_text_block(tr(s::ImageThumbnailerWindow_Add), cx)))
                                .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                        )
                        .child(
                            sharex_ui::a11y::name(sharex_ui::controls::button_frame("watermark-remove", p, false, !can_remove), tr(sharex_l10n::main::AccessibleName_Remove))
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
                        // Fluent's `ListBox` background, `SystemChromeMediumLowColor`.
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

    /// The right column: the previewed file's path and size over the preview, scaled down only.
    fn preview_panel(&self, p: &Palette) -> impl IntoElement {
        let path = self.list.preview_file().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        let mut body = div().flex_1().min_h_0().relative();
        if self.preview_loading {
            // `ProgressBar IsIndeterminate="True" Height="4"` over the top of the preview.
            body = body.child(
                div().absolute().top_0().left_0().right_0().h(px(4.0)).overflow_hidden().child(
                    div().absolute().top_0().h_full().w(relative(0.4)).bg(sharex_ui::accent_gradient(p)).with_animation(
                        "watermark-preview-loading",
                        Animation::new(Duration::from_millis(1500)).repeat(),
                        |d, t| d.left(relative(-0.4 + 1.4 * t)),
                    ),
                ),
            );
        }
        if let Some(preview) = &self.preview {
            let (image, w, h) = (preview.image.clone(), preview.width as f32, preview.height as f32);
            // `OnPreviewPointerPressed`: the preview in the image viewer, named after the previewed file.
            let (source, name) = (preview.source.clone(), Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned()));
            body = body.child(
                div()
                    .id("watermark-preview-viewer")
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
                        .child(div().text_color(hsla(p.text_secondary)).child(self.preview_size.clone())),
                )
                .child(body),
        )
    }
}

impl Render for ImageWatermarkWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let can_apply = self.can_apply(cx);
        if !self.focus.contains_focused(window, cx) && window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        div()
            .id("image-watermark")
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
                    .child(self.options_column(&p, window, cx))
                    .child(self.preview_panel(&p)),
            )
            .child(
                div().flex().justify_end().child(
                    sharex_ui::a11y::name(sharex_ui::controls::button_frame("watermark-apply", &p, false, !can_apply), tr(s::ImageWatermarkWindow_Apply_watermark))
                        .min_h(px(40.0))
                        .px(px(10.0))
                        .py(px(6.0))
                        .flex()
                        .items_center()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(hsla(sharex_ui::controls::button_text(sharex_ui::controls::ButtonContent::TextBlock, can_apply, &p).rest))
                        .child(sharex_ui::fields::icon_label(8.0, |size| sharex_ui::controls::button_icon(i::STAMP, size, false, can_apply, &p), sharex_ui::fields::button_text_block(tr(s::ImageWatermarkWindow_Apply_watermark), cx)))
                        .when(can_apply, |d| d.on_click(cx.listener(|this, _, window, cx| this.apply(window, cx)))),
                ),
            )
            .when(self.open_combo.is_some() || self.picker.is_some(), |d| {
                let e = cx.entity().downgrade();
                d.child(dismiss_layer(sharex_ui::dismiss::Kind::Popup, move |w, cx| {
                    let _ = e.update(cx, |v, cx| {
                        let key = match (v.open_combo, &v.picker) {
                            (Some(combo), _) => combo.id(),
                            (None, Some((which, _, _))) => which.key(),
                            (None, None) => "",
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

    #[test]
    fn color_pickers_have_no_alpha_and_no_eyedropper() {
        assert!(!COLOR_PICKER.has_alpha() && !COLOR_PICKER.has_eyedropper());
    }

    #[test]
    fn combos_list_the_view_model_options() {
        assert_eq!(Combo::Type.items().len(), 2);
        assert_eq!(Combo::Position.items().len(), 9);
        assert_eq!(Combo::Format.items(), vec![SharedString::from("PNG"), SharedString::from("JPEG")]);
        assert_eq!(Combo::Type.items()[0].as_ref(), tr(s::DirectoryIndexerViewModel_Text));
        assert_eq!(Combo::Position.items()[8].as_ref(), tr(s::PinToScreenOptionsViewModel_Bottom_right));
        // The positions are in `ImageWatermarkPosition` order, so an index maps straight to the enum.
        assert_eq!(Position::from_index(8), Position::BottomRight);
    }

    #[test]
    fn each_combo_and_number_box_is_named_after_its_label() {
        assert_eq!(Combo::Type.label(), tr(s::ImageWatermarkWindow_Watermark_type));
        assert_eq!(Combo::Position.label(), tr(s::ImageWatermarkWindow_Position));
        assert_eq!(Combo::Format.label(), tr(s::DirectoryIndexerWindow_Output_format));
        assert_eq!(Number::TextSize.label(), tr(s::ImageWatermarkWindow_Font_size));
        assert_eq!(Number::Margin.label(), tr(s::ImageWatermarkWindow_Margin));
    }

    #[test]
    fn number_boxes_clamp_to_their_ranges() {
        let (min, max) = Number::TextSize.range();
        assert_eq!(parse_number("48", min, max), Some(48));
        assert_eq!(parse_number(" 12.6 ", min, max), Some(13));
        assert_eq!(parse_number("0", min, max), Some(1));
        assert_eq!(parse_number("900", min, max), Some(500));
        assert_eq!(parse_number("abc", min, max), None);
        assert_eq!(parse_number("", min, max), None);
        let (min, max) = Number::Margin.range();
        assert_eq!(parse_number("-5", min, max), Some(0));
        assert_eq!(parse_number("20000", min, max), Some(10_000));
    }

    #[test]
    fn rotation_is_whole_degrees_in_range() {
        assert_eq!(rotation_value(44.6), 45);
        assert_eq!(rotation_value(-179.7), -180);
        assert_eq!(rotation_value(200.0), 180);
    }
}
