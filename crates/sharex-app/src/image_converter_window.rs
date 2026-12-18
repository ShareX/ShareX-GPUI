//! The Image converter window (`ShareX.Tools/Tools/ImageConverter/ImageConverterWindow.axaml` and
//! `ImageConverterViewModel`): a list of images on the left, the output format and its encoder options in the middle,
//! a live preview of the selected image in the chosen format on the right, and Convert images below. The conversion
//! itself is `sharex_tools::image_converter`.
//!
//! Clicking the preview opens it in the image viewer (`OnPreviewPointerPressed`, TL-28).

use crate::image_resizer_window::ListKey;
use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use sharex_ui::tooltip::TooltipExt as _;
use crate::tool_style::{path_text, section_heading, tool_panel};
use crate::image_resizer_window::{cut_label, drop_hint, image_bounds, image_count_text, paint_checkerboard, row_label, ImageList};
use gpui::component::input::{InputEvent, InputState};
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, relative, size, Animation, AnimationExt, AnyElement, App, AppContext, Bounds,
    ClickEvent, Context, Corners, Entity, ExternalPaths, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Pixels, Render, RenderImage, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use sharex_core::text::enum_description;
use sharex_icons::app as i;
use sharex_l10n::{main as m, tools as s, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_tools::image_converter::{
    self as converter, BmpBitDepth, ConvertOptions, GifQuality, ImageConverterOutputFormat as Format, JpegSubsampling,
    PngBitDepth, PngFilter,
};
use sharex_ui::color_picker::{ColorPicker, ColorPickerEvent};

/// A one-line 13px `TextBlock`'s height: Avalonia rounds its line up to whole device pixels (18 at 100%, 26 device
/// pixels at 150%, where 18px would be 27).
fn text_line() -> f32 {
    sharex_ui::form::text_block_line_scaled(13.0)
}

use crate::image_resizer_window::BACKGROUND_PICKER;
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::{dialog, fields, flyout::dismiss_layer, form, form::combo_list, hsla, icon, slider::Slider, Theme};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// `ToolsIntegration.ShowImageConverterWindow`: opens a new window, with `files` already added (`AddFiles`).
pub fn show(files: Vec<PathBuf>, cx: &mut App) {
    // Width 1180, Height 650, MinWidth 960, MinHeight 560, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(1180.0), px(650.0)), cx);
    let title = SharedString::from(tr(s::ImageConverterWindow_Image_converter));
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
            let mut view = ImageConverterWindow::new(window, cx);
            view.add_files(files, window, cx);
            view
        })
    });
    sharex_ui::open_detached(opened, "Image converter window", cx);
}

/// `OutputFormatOptions`, in `ImageConverterOutputFormat` order.
pub const OUTPUT_FORMATS: [&str; 5] = ["PNG", "JPEG", "WebP", "GIF", "BMP"];

/// `IsJpeg || IsWebp && !WebpLossless`: the Quality slider shows.
pub fn has_quality(options: &ConvertOptions) -> bool {
    options.format == Format::Jpeg || options.format == Format::Webp && !options.webp_lossless
}

/// `IsWebp && WebpLossless`: the WebP compression effort slider shows.
pub fn has_compression_effort(options: &ConvertOptions) -> bool {
    options.format == Format::Webp && options.webp_lossless
}

/// `HasBackgroundColor`: the formats and bit depths that flatten transparency onto the background colour.
pub fn has_background_color(options: &ConvertOptions) -> bool {
    match options.format {
        Format::Jpeg => true,
        Format::Png => options.png_bit_depth != PngBitDepth::Bit32,
        Format::Bmp => options.bmp_bit_depth != BmpBitDepth::Bit32,
        Format::Webp | Format::Gif => false,
    }
}

/// `PreviewSizeText`: the source image's size, or nothing when the preview could not be made.
pub fn preview_size_text(width: u32, height: u32) -> String {
    if width > 0 && height > 0 { format!("{width} × {height}") } else { String::new() }
}

/// A slider's value as the whole number the view model passes on (`Slider Minimum="0" Maximum="100"`).
pub fn slider_value(value: f32) -> u8 {
    value.round().clamp(0.0, 100.0) as u8
}

/// The preview: the image, its size in pixels, and `PreviewSizeText`.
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
    Format,
    PngBitDepth,
    PngCompressionLevel,
    PngFilter,
    BmpBitDepth,
    GifQuality,
    JpegSubsampling,
}

impl Combo {
    fn id(self) -> &'static str {
        match self {
            Combo::Format => "convert-format",
            Combo::PngBitDepth => "convert-png-bit-depth",
            Combo::PngCompressionLevel => "convert-png-compression",
            Combo::PngFilter => "convert-png-filter",
            Combo::BmpBitDepth => "convert-bmp-bit-depth",
            Combo::GifQuality => "convert-gif-quality",
            Combo::JpegSubsampling => "convert-jpeg-subsampling",
        }
    }

    /// The label in front of the combo box, which names it for screen readers (D034).
    fn label(self) -> &'static str {
        tr(match self {
            Combo::Format => s::ImageConverterWindow_OutputFormat,
            Combo::PngBitDepth => s::ImageConverterWindow_PNGBitDepth,
            Combo::PngCompressionLevel => s::ImageConverterWindow_PNGCompressionLevel,
            Combo::PngFilter => s::ImageConverterWindow_PNGFilter,
            Combo::BmpBitDepth => s::ImageConverterWindow_BMPBitDepth,
            Combo::GifQuality => s::ImageConverterWindow_Quality,
            Combo::JpegSubsampling => s::ImageConverterWindow_JPEGSubsampling,
        })
    }

    /// The items, as the view model's option lists give them.
    fn items(self) -> Vec<SharedString> {
        let localized = |type_name: &str, names: &[&'static str]| names.iter().map(|n| SharedString::from(enum_description(type_name, n))).collect();
        match self {
            Combo::Format => OUTPUT_FORMATS.iter().map(|f| SharedString::from(*f)).collect(),
            // `PngBitDepths`: Automatic, Bit32, Bit24 (the enum's Default is not offered).
            Combo::PngBitDepth => localized("PNGBitDepth", &["Automatic", "Bit32", "Bit24"]),
            Combo::PngCompressionLevel => (0..10).map(|n| SharedString::from(n.to_string())).collect(),
            Combo::PngFilter => [
                s::ImageConverterWindow_PNGFilterAutomatic,
                s::ImageConverterWindow_PNGFilterNone,
                s::ImageConverterWindow_PNGFilterSub,
                s::ImageConverterWindow_PNGFilterUp,
                s::ImageConverterWindow_PNGFilterAverage,
                s::ImageConverterWindow_PNGFilterPaeth,
            ]
            .iter()
            .map(|k| SharedString::from(tr(*k)))
            .collect(),
            Combo::BmpBitDepth => localized("BMPBitDepth", &["Automatic", "Bit32", "Bit24"]),
            Combo::GifQuality => localized("GIFQuality", &["Default", "Bit8", "Bit4", "Grayscale", "Adaptive"]),
            Combo::JpegSubsampling => [
                s::ImageConverterWindow_JPEGSubsampling420,
                s::ImageConverterWindow_JPEGSubsampling422,
                s::ImageConverterWindow_JPEGSubsampling444,
            ]
            .iter()
            .map(|k| SharedString::from(tr(*k)))
            .collect(),
        }
    }

    fn selected(self, o: &ConvertOptions) -> usize {
        (match self {
            Combo::Format => o.format.index(),
            Combo::PngBitDepth => o.png_bit_depth.index(),
            Combo::PngCompressionLevel => i64::from(o.png_compression_level.min(9)),
            Combo::PngFilter => o.png_filter.index(),
            Combo::BmpBitDepth => o.bmp_bit_depth.index(),
            Combo::GifQuality => o.gif_quality.index(),
            Combo::JpegSubsampling => o.jpeg_subsampling.index(),
        }) as usize
    }

    fn select(self, o: &mut ConvertOptions, index: usize) {
        let index = index as i64;
        match self {
            Combo::Format => o.format = Format::from_index(index),
            Combo::PngBitDepth => o.png_bit_depth = PngBitDepth::from_index(index),
            Combo::PngCompressionLevel => o.png_compression_level = index.clamp(0, 9) as u8,
            Combo::PngFilter => o.png_filter = PngFilter::from_index(index),
            Combo::BmpBitDepth => o.bmp_bit_depth = BmpBitDepth::from_index(index),
            Combo::GifQuality => o.gif_quality = GifQuality::from_index(index),
            Combo::JpegSubsampling => o.jpeg_subsampling = JpegSubsampling::from_index(index),
        }
    }
}

const BACKGROUND_KEY: &str = "convert-background";

pub struct ImageConverterWindow {
    list: ImageList,
    options: ConvertOptions,
    output_folder: String,
    file_name_input: Entity<InputState>,
    open_combo: Option<Combo>,
    picker: Option<(Entity<ColorPicker>, Subscription)>,
    /// The Output panel's rows, for the Grid's `RowSpacing="10"` (#1087).
    output_rows: sharex_ui::layout_round::Measured,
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

impl ImageConverterWindow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let file_name_input = cx.new(|cx| InputState::new(window, cx).default_value(converter::DEFAULT_OUTPUT_FILE_NAME));
        let subscriptions = vec![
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
            options: ConvertOptions::default(),
            output_folder: String::new(),
            file_name_input,
            open_combo: None,
            picker: None,
            output_rows: Default::default(),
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

    fn file_name(&self, cx: &App) -> String {
        self.file_name_input.read(cx).value().to_string()
    }

    /// `CanConvert`.
    fn can_convert(&self, cx: &App) -> bool {
        !self.busy && converter::can_convert(!self.list.images.is_empty(), Path::new(&self.output_folder), &self.file_name(cx))
    }

    /// `AddFiles`: the output folder starts as the folder of the first image added.
    fn add_files(&mut self, files: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let added = self.list.add(files);
        if self.output_folder.is_empty()
            && let Some(first) = added.first()
        {
            self.output_folder = converter::default_output_folder(first).to_string_lossy().into_owned();
        }
        self.options_changed(window, cx);
    }

    /// `NotifyCollectionChanged` and `NotifyOptionsChanged`: clear the message and refresh the preview.
    fn options_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.message.clear();
        self.refresh_preview(window, cx);
        cx.notify();
    }

    fn update_options(&mut self, f: impl FnOnce(&mut ConvertOptions), window: &mut Window, cx: &mut Context<Self>) {
        let before = self.options;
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

    /// `QueuePreviewRefresh`: after 100ms without another change, encodes the selected image, capped at 1600 pixels,
    /// in the chosen format and options, off the UI thread, and shows the decoded result. A newer refresh replaces the
    /// pending one; a failure clears the preview and its size.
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
        let options = self.options;
        self.preview_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            let result = sharex_ui::large_stack::spawn_fallible("image-converter-preview", move || {
                let preview = converter::create_preview(&file, &options)?;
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
                        log::warn!("failed to create the conversion preview: {e:#}");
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

    /// `ConvertAsync`: converts every image off the UI thread, then opens the folder of the first output file. A
    /// failure shows its message under the options.
    fn convert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_convert(cx) {
            return;
        }
        let images = self.list.images.clone();
        let options = self.options;
        let folder = PathBuf::from(&self.output_folder);
        let file_name = self.file_name(cx);
        self.busy = true;
        self.message.clear();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = sharex_ui::large_stack::spawn_fallible("image-converter", move || converter::convert_images(&images, &options, &folder, &file_name)).await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(files) => {
                        if let Some(first) = files.first() {
                            sharex_core::shell::show_in_explorer(first);
                        }
                    }
                    Err(e) => {
                        log::warn!("failed to convert images: {e:#}");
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

    fn toggle_picker(&mut self, e: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if sharex_ui::dismiss::just_closed(BACKGROUND_KEY, e) {
            return;
        }
        self.open_combo = None;
        if self.picker.take().is_some() {
            cx.notify();
            return;
        }
        let [r, g, b, _] = self.options.background_color.0;
        let picker = cx.new(|cx| ColorPicker::new(Rgba8 { r, g, b, a: 255 }, window, cx).kind(BACKGROUND_PICKER));
        let subscription = cx.subscribe_in(&picker, window, |this: &mut Self, _, e: &ColorPickerEvent, window, cx| {
            if let ColorPickerEvent::Changed(c) = *e {
                // `IsAlphaEnabled="False"`: the color is always opaque.
                this.update_options(|o| o.background_color = image::Rgba([c.r, c.g, c.b, 255]), window, cx);
            }
        });
        self.picker = Some((picker, subscription));
        cx.notify();
    }

    fn combo(&self, combo: Combo, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let id = combo.id();
        let items = combo.items();
        let selected = combo.selected(&self.options);
        let text = items.get(selected).cloned();
        // `ComboBox` (padding 8,6, min height 40, Fluent's `MinWidth` 64) keeps its content's width up to the panel's,
        // the selected item in SemiBold.
        let mut button =
            sharex_ui::a11y::name(fields::combo(id, text, "", true, p), combo.label()).min_w(px(64.0)).max_w_full().font_weight(FontWeight::SEMIBOLD).on_click(cx.listener(move |this, e, _, cx| this.toggle_combo(combo, e, cx)));
        // The combo boxes that share their label's `ToolTip.Tip`.
        let hint = match combo {
            Combo::PngCompressionLevel => Some(tr(s::ImageConverterWindow_PNGCompressionHint)),
            Combo::JpegSubsampling => Some(tr(s::ImageConverterWindow_JPEGSubsamplingHint)),
            _ => None,
        };
        if let Some(hint) = hint {
            button = button.aria_description(hint).tip(hint);
        }
        let select = std::rc::Rc::new(fields::by_value(cx, move |this: &mut Self, index: usize, window, cx| {
            this.open_combo = None;
            this.update_options(|o| combo.select(o, index), window, cx);
            cx.notify();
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
        let keys = ComboKeys::new(self.open_combo == Some(combo), items.clone(), Some(selected), set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        });
        let (button, list_keys) = combo::attach(id, button, keys, p, window, cx);
        let mut el = div().relative().max_w_full().child(button);
        if self.open_combo == Some(combo) {
            let list = combo_list(SharedString::from(format!("{id}-list")), items, selected, 180.0, list_keys, p, move |i, w, cx| select(i, w, cx));
            // Kept inside the window, as Avalonia's popup moves to stay on screen.
            el = sharex_ui::combo::with_drop_down(el, list, 3);
        }
        el
    }

    /// A row label with a tooltip (`ToolTip.Tip`), wrapping in its column like the `TextWrapping="Wrap"` labels.
    fn hint_label(id: &'static str, text: &'static str, hint: &'static str, p: &Palette) -> gpui::Stateful<gpui::Div> {
        row_label(text, p).id(id).tip(hint)
    }

    /// A `Grid ColumnDefinitions="110,*,Auto"` row: the label, a slider in the `*` column and its value.
    fn slider_row(&self, label: AnyElement, id: &'static str, value: u8, text: String, hint: Option<&'static str>, set: fn(&mut ConvertOptions, u8), cx: &mut Context<Self>) -> gpui::Div {
        // Named after its label (D034).
        let name = tr(if id == "convert-effort" { s::ImageConverterWindow_WebPCompressionEffort } else { s::ImageConverterWindow_Quality });
        let slider = Slider::new(id, f32::from(value), 0.0, 100.0)
            .name(name)
            // The `*` column (136px) and Fluent's horizontal slider height, as on the Image resizer.
            .width(136.0)
            .height(50.0)
            .on_change(fields::by_value(cx, move |this: &mut Self, v: f32, window, cx| {
                this.update_options(|o| set(o, slider_value(v)), window, cx);
            }));
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(div().w(px(110.0)).flex_none().child(label))
            .child(
                div()
                    .id(SharedString::from(format!("{id}-slider")))
                    .flex_1()
                    .when_some(hint, |d, hint| d.tip(hint))
                    .child(slider),
            )
            .child(div().min_w(px(40.0)).child(text))
    }

    /// A label above its combo box (the `StackPanel Spacing="8"` of the PNG, BMP, GIF and JPEG options).
    fn stacked(label: AnyElement, combo: impl IntoElement) -> gpui::Div {
        // A one-line TextBlock takes 18px after Avalonia's layout rounding (measured on the reference).
        div().flex().flex_col().items_start().gap(px(8.0)).child(div().min_h(px(text_line())).child(label)).child(combo)
    }

    /// `Grid.Row="2"`: the options of the chosen format.
    fn format_options(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let o = self.options;
        let label = |text: &'static str| row_label(text, p).into_any_element();
        match o.format {
            // One `StackPanel Spacing="8"`: three label and combo pairs.
            Format::Png => div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(Self::stacked(label(tr(s::ImageConverterWindow_PNGBitDepth)), self.combo(Combo::PngBitDepth, p, window, cx)))
                .child(Self::stacked(
                    Self::hint_label("convert-png-compression-label", tr(s::ImageConverterWindow_PNGCompressionLevel), tr(s::ImageConverterWindow_PNGCompressionHint), p).into_any_element(),
                    self.combo(Combo::PngCompressionLevel, p, window, cx),
                ))
                .child(Self::stacked(label(tr(s::ImageConverterWindow_PNGFilter)), self.combo(Combo::PngFilter, p, window, cx))),
            Format::Bmp => Self::stacked(label(tr(s::ImageConverterWindow_BMPBitDepth)), self.combo(Combo::BmpBitDepth, p, window, cx)),
            Format::Gif => Self::stacked(label(tr(s::ImageConverterWindow_Quality)), self.combo(Combo::GifQuality, p, window, cx)),
            Format::Jpeg | Format::Webp => {
                let mut panel = div().flex().flex_col().gap(px(10.0));
                if o.format == Format::Webp {
                    let lossless = o.webp_lossless;
                    let entity = cx.entity().downgrade();
                    let check = form::check_box("convert-webp-lossless", tr(s::ImageConverterWindow_WebPLossless), lossless, true, p, move |checked, window, cx| {
                        let _ = entity.update(cx, |this, cx| this.update_options(|o| o.webp_lossless = checked, window, cx));
                    });
                    // A plain `CheckBox` (`MinHeight` 32, no margin) with its label in the window's SemiBold, as measured
                    // on the reference; the settings pages' check box has a 1px margin and a regular label.
                    panel = panel.child(div().flex().child(check.my(px(0.0)).font_weight(FontWeight::SEMIBOLD)));
                }
                if has_quality(&o) {
                    panel = panel.child(self.slider_row(
                        label(tr(s::ImageConverterWindow_Quality)),
                        "convert-quality",
                        o.quality,
                        format!("{}%", o.quality),
                        None,
                        |o, v| o.quality = v,
                        cx,
                    ));
                }
                if has_compression_effort(&o) {
                    let hint = tr(s::ImageConverterWindow_WebPCompressionEffortHint);
                    panel = panel.child(
                        self.slider_row(
                            Self::hint_label("convert-effort-label", tr(s::ImageConverterWindow_WebPCompressionEffort), hint, p).into_any_element(),
                            "convert-effort",
                            o.webp_compression_effort,
                            o.webp_compression_effort.to_string(),
                            Some(hint),
                            |o, v| o.webp_compression_effort = v,
                            cx,
                        ),
                    );
                }
                panel
            }
        }
    }

    /// Avalonia's `ColorPicker` button: 64x32 in Fluent's `SystemControlBackgroundBaseLowBrush`, the color in a 2px
    /// inset on the left and a chevron on the right, as on the Image resizer.
    fn color_button(&self, p: &Palette, cx: &mut Context<Self>) -> gpui::Div {
        let base_low = if p.is_dark() { Rgba8::argb(0x33FFFFFF) } else { Rgba8::argb(0x33000000) };
        let [r, g, b, _] = self.options.background_color.0;
        let mut color = div().relative().child(
            // A `Button` named after the row's label (D034).
            sharex_ui::a11y::button(div().id(BACKGROUND_KEY), tr(s::ImageConverterWindow_BackgroundColor))
                .w(px(64.0))
                .h(px(32.0))
                .p(px(2.0))
                .rounded(px(4.0))
                .bg(hsla(base_low))
                .flex()
                .items_center()
                .cursor_pointer()
                .child(div().w(px(29.0)).h_full().rounded_l(px(2.0)).bg(hsla(Rgba8 { r, g, b, a: 255 })))
                .child(div().flex_1().flex().justify_center().child(icon(i::CHEVRON_DOWN, 12.0, p.text)))
                .on_click(cx.listener(|this, e, window, cx| this.toggle_picker(e, window, cx)))
                .map(|d| sharex_ui::focus::tab_stop(d, true, p)),
        );
        if let Some((picker, _)) = &self.picker {
            // Kept on screen, as Avalonia's flyout moves to stay on screen.
            color = color.child(
                div().absolute().top(px(36.0)).left_0().child(
                    sharex_ui::dismiss::popup(gpui::anchored().snap_to_window_with_margin(px(4.0)).child(
                        div().id("convert-background-popup").occlude().bg(hsla(p.control_background)).scaled_border(1.0).border_color(hsla(p.border)).rounded(px(4.0)).p(px(8.0)).child(picker.clone()),
                    ))
                    .with_priority(3),
                ),
            );
        }
        color
    }

    fn options_column(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let o = self.options;
        let row = |label: &'static str, control: AnyElement| {
            // "Output format" and "Background color": `row-label`s without wrapping in a `110,*` column, cut at its edge.
            div().flex().items_center().gap(px(10.0)).child(cut_label(label, 110.0, p)).child(control)
        };
        // The Grid's seven rows keep their `RowSpacing="10"` when a row is hidden, so every row is a child here.
        let jpeg_subsampling = if o.format == Format::Jpeg {
            Self::stacked(
                Self::hint_label("convert-jpeg-subsampling-label", tr(s::ImageConverterWindow_JPEGSubsampling), tr(s::ImageConverterWindow_JPEGSubsamplingHint), p).into_any_element(),
                self.combo(Combo::JpegSubsampling, p, window, cx),
            )
        } else {
            div()
        };
        let background = if has_background_color(&o) {
            row(tr(s::ImageConverterWindow_BackgroundColor), self.color_button(p, cx).into_any_element())
        } else {
            div()
        };
        // Avalonia places the Grid's rows at the running sum of their heights and the 10px spacings, rounded, so at 125%
        // (12.5 device pixels) the gaps alternate 13 and 12.
        let rows = vec![
            section_heading(tr(s::ImageThumbnailerWindow_Output), p).into_any_element(),
            row(tr(s::ImageConverterWindow_OutputFormat), self.combo(Combo::Format, p, window, cx).into_any_element()).into_any_element(),
            self.format_options(p, window, cx).into_any_element(),
            jpeg_subsampling.into_any_element(),
            background.into_any_element(),
            row_label(tr(s::ImageConverterWindow_FileNameTemplate), p).min_h(px(text_line())).into_any_element(),
            fields::text_box_for(&gpui::Focusable::focus_handle(&self.file_name_input, cx), true, p)
                .child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(fields::input(&self.file_name_input), tr(s::ImageConverterWindow_FileNameTemplate)), &self.file_name_input))
                .into_any_element(),
        ];
        let output = tool_panel(p).p(px(16.0)).flex().flex_col().children(self.output_rows.column(rows, 10.0, false, window.scale_factor()));
        let folder = tool_panel(p).p(px(16.0)).flex().items_center().gap(px(8.0)).child(path_text(self.output_folder.clone(), p).flex_1()).child(
            sharex_ui::a11y::name(dialog::button("convert-browse", p), tr(s::ImageThumbnailerWindow_Browse))
                .child(tr(s::ImageThumbnailerWindow_Browse))
                .on_click(cx.listener(|this, _, window, cx| this.browse_output_folder(window, cx))),
        );
        // `ScrollViewer HorizontalScrollBarVisibility="Disabled"` around the options.
        let options_scroll = sharex_ui::focus::keyed_scroll("convert-options", window, cx);
        div().w(px(340.0)).flex_none().min_h_0().child(
            sharex_ui::focus::scroll_viewer(div(), &options_scroll)
                .id("convert-options")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&options_scroll)
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(output)
                .child(folder)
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

    fn image_list(&self, p: &Palette, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hover = hsla(p.control_background_hover);
        let focused = sharex_ui::focus::keyboard_focused(&self.list_focus, window, cx);
        let active = self.list.active_row();
        // A `ListBox` of the files for screen readers, each named after its path as the C# `ListBoxItem`s are.
        let mut rows = sharex_ui::a11y::list_box(div().id("convert-images"), self.list.images.len())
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
                    .apply(div().id(("convert-image", index))).map(sharex_ui::focus::list_item)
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
                        this.update_selection(|list| list.click(index, toggle, range), window, cx);
                    })),
            );
        }
        let can_remove = self.list.can_remove();
        div().w(px(360.0)).flex_none().min_h_0().child(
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
                            sharex_ui::a11y::name(dialog::button_for("convert-add", sharex_ui::controls::ButtonContent::TextBlock, true, p), tr(s::ImageThumbnailerWindow_Add))
                                .child(sharex_ui::fields::icon_label(8.0, |size| sharex_ui::controls::button_icon(i::PLUS, size, false, true, p), sharex_ui::fields::button_text_block(tr(s::ImageThumbnailerWindow_Add), cx)))
                                .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                        )
                        .child(
                            sharex_ui::a11y::name(sharex_ui::controls::button_frame("convert-remove", p, false, !can_remove), tr(m::AccessibleName_Remove))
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

    fn preview_panel(&self, p: &Palette) -> impl IntoElement {
        let path = self.list.preview_file().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        let mut body = div().flex_1().min_h_0().relative();
        if self.preview_loading {
            // `ProgressBar IsIndeterminate="True" Height="4"` over the top of the preview.
            body = body.child(
                div().absolute().top_0().left_0().right_0().h(px(4.0)).overflow_hidden().child(
                    div().absolute().top_0().h_full().w(relative(0.4)).bg(sharex_ui::accent_gradient(p)).with_animation(
                        "convert-preview-loading",
                        Animation::new(Duration::from_millis(1500)).repeat(),
                        |d, t| d.left(relative(-0.4 + 1.4 * t)),
                    ),
                ),
            );
        }
        if let Some(preview) = &self.preview {
            let (image, w, h) = (preview.image.clone(), preview.width as f32, preview.height as f32);
            let source = preview.source.clone();
            // `OnPreviewPointerPressed`: the preview in the image viewer, named after the previewed file (`Cursor="Hand"`).
            let name = Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned());
            body = body.child(
                div()
                    .id("convert-preview-viewer")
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

impl Render for ImageConverterWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let can_convert = self.can_convert(cx);
        if !self.focus.contains_focused(window, cx) && window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        div()
            .id("image-converter")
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
                    sharex_ui::a11y::name(sharex_ui::controls::button_frame("convert-run", &p, false, !can_convert), tr(s::ImageConverterWindow_Convert_images))
                        .min_h(px(40.0))
                        .px(px(10.0))
                        .py(px(6.0))
                        .flex()
                        .items_center()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(hsla(sharex_ui::controls::button_text(sharex_ui::controls::ButtonContent::TextBlock, can_convert, &p).rest))
                        .child(sharex_ui::fields::icon_label(8.0, |size| sharex_ui::controls::button_icon(i::REFRESH, size, false, can_convert, &p), sharex_ui::fields::button_text_block(tr(s::ImageConverterWindow_Convert_images), cx)))
                        .when(can_convert, |d| d.on_click(cx.listener(|this, _, window, cx| this.convert(window, cx)))),
                ),
            )
            .when(self.open_combo.is_some() || self.picker.is_some(), |d| {
                let e = cx.entity().downgrade();
                d.child(dismiss_layer(sharex_ui::dismiss::Kind::Popup, move |w, cx| {
                    let _ = e.update(cx, |v, cx| {
                        let key = v.open_combo.map_or(BACKGROUND_KEY, Combo::id);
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
    fn each_combo_is_named_after_its_label() {
        assert_eq!(Combo::Format.label(), tr(s::ImageConverterWindow_OutputFormat));
        assert_eq!(Combo::PngCompressionLevel.label(), tr(s::ImageConverterWindow_PNGCompressionLevel));
        assert_eq!(Combo::GifQuality.label(), tr(s::ImageConverterWindow_Quality));
        assert_eq!(Combo::JpegSubsampling.label(), tr(s::ImageConverterWindow_JPEGSubsampling));
    }

    fn with(format: Format, f: impl FnOnce(&mut ConvertOptions)) -> ConvertOptions {
        let mut o = ConvertOptions { format, ..Default::default() };
        f(&mut o);
        o
    }

    #[test]
    fn quality_shows_for_jpeg_and_lossy_webp_only() {
        assert!(has_quality(&with(Format::Jpeg, |_| {})));
        assert!(has_quality(&with(Format::Webp, |_| {})));
        assert!(!has_quality(&with(Format::Webp, |o| o.webp_lossless = true)));
        for format in [Format::Png, Format::Gif, Format::Bmp] {
            assert!(!has_quality(&with(format, |_| {})));
        }
    }

    #[test]
    fn compression_effort_shows_for_lossless_webp_only() {
        assert!(has_compression_effort(&with(Format::Webp, |o| o.webp_lossless = true)));
        assert!(!has_compression_effort(&with(Format::Webp, |_| {})));
        assert!(!has_compression_effort(&with(Format::Png, |o| o.webp_lossless = true)));
    }

    #[test]
    fn background_color_shows_when_transparency_is_flattened() {
        assert!(has_background_color(&with(Format::Jpeg, |_| {})));
        // PNG: Automatic (the default) and Bit24 flatten, Bit32 keeps alpha.
        assert!(has_background_color(&with(Format::Png, |_| {})));
        assert!(has_background_color(&with(Format::Png, |o| o.png_bit_depth = PngBitDepth::Bit24)));
        assert!(!has_background_color(&with(Format::Png, |o| o.png_bit_depth = PngBitDepth::Bit32)));
        // BMP: Bit24 (the default) and Automatic flatten, Bit32 keeps alpha.
        assert!(has_background_color(&with(Format::Bmp, |_| {})));
        assert!(has_background_color(&with(Format::Bmp, |o| o.bmp_bit_depth = BmpBitDepth::Automatic)));
        assert!(!has_background_color(&with(Format::Bmp, |o| o.bmp_bit_depth = BmpBitDepth::Bit32)));
        assert!(!has_background_color(&with(Format::Webp, |_| {})));
        assert!(!has_background_color(&with(Format::Gif, |_| {})));
    }

    #[test]
    fn combos_list_the_view_model_options_and_round_trip() {
        let o = ConvertOptions::default();
        let expect = [
            (Combo::Format, 5, 0),
            (Combo::PngBitDepth, 3, 0),
            (Combo::PngCompressionLevel, 10, 1),
            (Combo::PngFilter, 6, 0),
            (Combo::BmpBitDepth, 3, 2),
            (Combo::GifQuality, 5, 4),
            (Combo::JpegSubsampling, 3, 0),
        ];
        for (combo, count, default) in expect {
            assert_eq!(combo.items().len(), count, "{combo:?}");
            assert_eq!(combo.selected(&o), default, "{combo:?}");
            for index in 0..count {
                let mut changed = o;
                combo.select(&mut changed, index);
                assert_eq!(combo.selected(&changed), index, "{combo:?} {index}");
            }
        }
        assert_eq!(Combo::Format.items()[2], "WebP");
        assert_eq!(Combo::PngCompressionLevel.items()[9], "9");
        assert_eq!(Combo::GifQuality.items()[4], "Adaptive quantizer 256 colors");
        assert_eq!(Combo::PngBitDepth.items()[1], "32 bit");
    }

    #[test]
    fn preview_size_and_slider_values() {
        assert_eq!(preview_size_text(1920, 1080), "1920 × 1080");
        assert_eq!(preview_size_text(0, 0), "");
        assert_eq!(slider_value(89.6), 90);
        assert_eq!(slider_value(-3.0), 0);
        assert_eq!(slider_value(140.0), 100);
    }
}
