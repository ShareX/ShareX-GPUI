//! The Clipboard viewer (`ShareX.Tools/Tools/ClipboardViewer`): the formats on the clipboard in a list, the text or
//! image of the selected one beside it, Refresh and Clear. A new window each time (`ToolsIntegration`); it reads the
//! clipboard when it opens.
//!
//! The listing and the previews are plain functions over a [`ClipboardSnapshot`], tested with fake clipboard data.
//! The system clipboard is read through arboard, which gives text, HTML, an image and a file list, so those are the
//! formats listed (D049).

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use gpui::component::input::{Textarea, TextareaState};
use gpui::component::Sizable as _;
use gpui::{
    div, prelude::FluentBuilder, px, size, App, AppContext, ClickEvent, Context, Entity, FocusHandle, FontWeight,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Render, RenderImage, SharedString, StatefulInteractiveElement,
    Styled, Task, Window,
};
use image::RgbaImage;
use sharex_icons::app as i;
use sharex_l10n::{tools as t, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::{hsla, icon, Theme};
use sharex_tools::ocr::LINE_ENDING;
use std::path::PathBuf;
use std::sync::Arc;

use crate::comparison_slider::ComparisonSlider;
use sharex_ui::text_undo::SetText as _;

/// `TextBox.preview-text`: Consolas at the `TextBox`'s 14px. Its lines are the font's 16.4px apart (measured on the
/// reference: eleven lines span 180px).
const PREVIEW_TEXT_SIZE: f32 = 14.0;
const PREVIEW_LINE_HEIGHT: f32 = 16.4;
/// The box's `Padding="12"`, less the input's own inset ([`gpui::component::Size::XSmall`]).
const PREVIEW_TEXT_PADDING_X: f32 = 8.0;
const PREVIEW_TEXT_PADDING_Y: f32 = 12.0;
/// A format's icon: the window's 14px `FontSize` (`IconPresenter` sizes to it).
const LIST_ICON_SIZE: f32 = 14.0;
/// A format's name: Segoe UI 13px is 17.3px a line, which Avalonia rounds up, so an item is 8 + 18 + 8 high.
const LIST_LINE_HEIGHT: f32 = 18.0;

/// Fluent's `ListBoxItem` backgrounds unselected: none at rest, `SystemListLowColor` (the base colour at 0x19) with the
/// pointer over it and `SystemListMediumColor` (0x33) pressed. The selected fields aren't drawn from here: ShareX gives
/// a selected item the accent gradient in every state, which the list paints itself.
pub(crate) fn list_box_item_brushes(p: &Palette) -> sharex_theme::ListItemBrushes {
    sharex_theme::ListItemBrushes {
        rest: Rgba8::TRANSPARENT,
        pointer_over: Rgba8 { a: 0x19, ..p.text_strong },
        pressed: p.list_medium(),
        selected: p.accent_start,
        selected_pointer_over: p.accent_start,
        selected_pressed: p.accent_start,
    }
}

/// The text on the clipboard (`ClipboardDataFormats.UnicodeText`).
pub const FORMAT_TEXT: &str = "UnicodeText";
/// Copied files (`ClipboardDataFormats.FileDrop`).
pub const FORMAT_FILES: &str = "FileDrop";
/// An image (`ClipboardDataFormats.Bitmap`).
pub const FORMAT_IMAGE: &str = "Bitmap";
/// HTML (`ClipboardDataFormats.Html`).
pub const FORMAT_HTML: &str = "HTML Format";

/// What is on the clipboard, as the formats the viewer can read.
#[derive(Clone, Default)]
pub struct ClipboardSnapshot {
    pub text: Option<String>,
    pub html: Option<String>,
    pub image: Option<Arc<RgbaImage>>,
    pub files: Vec<PathBuf>,
}

/// What a format shows (`ClipboardViewerPreview`).
#[derive(Clone)]
pub enum Preview {
    Text(String),
    Image(Arc<RgbaImage>),
}

impl ClipboardSnapshot {
    /// `ClipboardViewerData.Formats`: the formats present, in the order the viewer lists them.
    pub fn formats(&self) -> Vec<&'static str> {
        let mut formats = Vec::new();
        if !self.files.is_empty() {
            formats.push(FORMAT_FILES);
        }
        if self.text.is_some() {
            formats.push(FORMAT_TEXT);
        }
        if self.html.is_some() {
            formats.push(FORMAT_HTML);
        }
        if self.image.is_some() {
            formats.push(FORMAT_IMAGE);
        }
        formats
    }

    /// `ClipboardViewerData.GetPreview`: files one path to a line (joined by `Environment.NewLine`), an image as
    /// itself, anything else as text. A format that is not there previews as empty text.
    pub fn preview(&self, format: &str) -> Preview {
        let text = match format {
            FORMAT_FILES if !self.files.is_empty() => self.files.iter().map(|f| f.to_string_lossy()).collect::<Vec<_>>().join(LINE_ENDING),
            FORMAT_TEXT => self.text.clone().unwrap_or_default(),
            FORMAT_HTML => self.html.clone().unwrap_or_default(),
            FORMAT_IMAGE => match &self.image {
                Some(image) => return Preview::Image(image.clone()),
                None => String::new(),
            },
            _ => String::new(),
        };
        Preview::Text(text)
    }
}

/// One read of the clipboard: `Ok(None)` when the format is not there, `Err` when the system refused.
pub type ReadResult<T> = Result<Option<T>, String>;

/// The clipboard as the viewer reads it, so a test can give it fake data.
pub trait ClipboardReader {
    fn text(&mut self) -> ReadResult<String>;
    fn html(&mut self) -> ReadResult<String>;
    fn image(&mut self) -> ReadResult<RgbaImage>;
    fn files(&mut self) -> ReadResult<Vec<PathBuf>>;
}

/// `ClipboardViewerData.Capture`: every format that reads. One that fails is left out (`AvaloniaClipboard.Capture`
/// logs it and goes on); when none of them reads, the clipboard cannot be used and the reason is returned.
pub fn capture(reader: &mut dyn ClipboardReader) -> Result<ClipboardSnapshot, String> {
    let mut snapshot = ClipboardSnapshot::default();
    let mut errors = Vec::new();
    let mut note = |e: String| {
        log::warn!("Unable to read a clipboard format: {e}");
        errors.push(e);
    };
    match reader.files() {
        Ok(files) => snapshot.files = files.unwrap_or_default(),
        Err(e) => note(e),
    }
    match reader.text() {
        Ok(text) => snapshot.text = text,
        Err(e) => note(e),
    }
    // Windows reports an unknown error, not "not available", for HTML when there is none: that is no failure.
    match reader.html() {
        Ok(html) => snapshot.html = html,
        Err(e) => log::debug!("No clipboard HTML: {e}"),
    }
    match reader.image() {
        Ok(image) => snapshot.image = image.map(Arc::new),
        Err(e) => note(e),
    }
    // Files, text and image all failing means the clipboard itself cannot be read.
    if errors.len() == 3 {
        return Err(errors.swap_remove(0));
    }
    Ok(snapshot)
}

/// The format to select after a read: the one wanted when the clipboard still has it, else the first.
pub fn next_selection(formats: &[&'static str], wanted: Option<&str>) -> Option<&'static str> {
    formats.iter().copied().find(|f| Some(*f) == wanted).or_else(|| formats.first().copied())
}

/// `FormatCountText`.
pub fn format_count_text(count: usize) -> String {
    if count == 1 {
        tr(t::ClipboardViewerViewModel_One_format).to_string()
    } else {
        tr(t::ClipboardViewerViewModel_Format_count).replace("{0}", &count.to_string())
    }
}

/// `PreviewDetails` of a text: .NET counts UTF-16 units.
pub fn text_details(text: &str) -> String {
    tr(t::ClipboardViewerViewModel_Text_details).replace("{0:N0}", &sharex_core::locale::number(text.encode_utf16().count() as i64))
}

/// `PreviewDetails` of an image.
pub fn image_details(width: u32, height: u32) -> String {
    tr(t::ClipboardViewerViewModel_Image_details).replace("{0}", &width.to_string()).replace("{1}", &height.to_string())
}

/// A message of the resx: its `\n` is a line break.
fn message(key: sharex_l10n::Key, argument: &str) -> String {
    tr(key).replace("\\n", "\n").replace("{0}", argument)
}

/// The viewer's reader of the system clipboard.
struct SystemClipboard(arboard::Clipboard);

fn read<T>(result: Result<T, arboard::Error>) -> ReadResult<T> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(arboard::Error::ContentNotAvailable) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

/// An image from the clipboard's pixels: an error when they do not fit the size.
fn rgba_image(width: usize, height: usize, bytes: Vec<u8>) -> Result<RgbaImage, String> {
    RgbaImage::from_raw(width as u32, height as u32, bytes).ok_or_else(|| "the image data does not match its size".to_string())
}

impl ClipboardReader for SystemClipboard {
    fn text(&mut self) -> ReadResult<String> {
        read(self.0.get_text())
    }

    fn html(&mut self) -> ReadResult<String> {
        read(self.0.get().html())
    }

    fn image(&mut self) -> ReadResult<RgbaImage> {
        if let Some(image) = sharex_core::clipboard_read::image_blocking() {
            return Ok(Some(image));
        }
        // None, or what kept it from being read.
        read(self.0.get_image())?.map(|d| rgba_image(d.width, d.height, d.bytes.into_owned())).transpose()
    }

    fn files(&mut self) -> ReadResult<Vec<PathBuf>> {
        Ok(read(self.0.get().file_list())?.filter(|f| !f.is_empty()))
    }
}

/// Reads the system clipboard.
fn capture_system() -> Result<ClipboardSnapshot, String> {
    let clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    capture(&mut SystemClipboard(clipboard))
}

/// `ClipboardHelpers.Clear`.
fn clear_system() {
    if let Err(e) = sharex_core::clipboard::clear() {
        log::warn!("clearing the clipboard failed: {e}");
    }
}

/// Opens a Clipboard viewer.
pub fn show(cx: &mut App) {
    // 900x580, MinWidth 720, MinHeight 460, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(900.0), px(580.0)), cx);
    let title = SharedString::from(tr(t::ClipboardViewerWindow_ShareX_Clipboard_Viewer));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(720.0), px(460.0))),
        is_resizable: true,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        let view = cx.new(|cx| ClipboardViewerWindow::new(window, cx));
        view.update(cx, |v, cx| v.refresh(window, cx));
        view
    });
    sharex_ui::open_detached(opened, "clipboard viewer", cx);
}

/// One read for the worker, which does them one at a time in the order they were asked.
struct Request {
    clear_first: bool,
    reply: async_channel::Sender<Result<ClipboardRead, String>>,
}

/// A read clipboard with its image already made drawable, so selecting the image copies nothing on the UI thread.
struct ClipboardRead {
    snapshot: ClipboardSnapshot,
    render: Option<Arc<RenderImage>>,
}

impl ClipboardRead {
    /// Runs on the worker: the BGRA copy of a large image is the slow part.
    fn new(snapshot: ClipboardSnapshot) -> Self {
        let render = snapshot.image.as_deref().map(crate::image_preview::preview_texture);
        Self { snapshot, render }
    }
}

/// The preview of the selected format as the window holds it.
enum Shown {
    None,
    Text,
    /// The image, for the image viewer; the slider draws it.
    Image { image: Arc<RgbaImage> },
}

pub struct ClipboardViewerWindow {
    snapshot: Option<ClipboardSnapshot>,
    /// The snapshot's image as GPUI draws it, made off the UI thread.
    render: Option<Arc<RenderImage>>,
    formats: Vec<&'static str>,
    selected: Option<&'static str>,
    shown: Shown,
    details: String,
    empty_message: String,
    text: Entity<TextareaState>,
    /// `ImageComparisonSlider`, holding the selected image as `LeftImage`.
    slider: Entity<ComparisonSlider>,
    list_scroll: gpui::ScrollHandle,
    /// The format to select when the next read applies.
    wanted: Option<&'static str>,
    generation: u64,
    requests: async_channel::Sender<Request>,
    _read: Option<Task<()>>,
    _worker: Task<()>,
    focus: FocusHandle,
}

impl ClipboardViewerWindow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = cx.new(|cx| sharex_ui::scroll_bar::text_area(TextareaState::new(window, cx).soft_wrap(false)));
        let (requests, queue) = async_channel::unbounded::<Request>();
        let worker = cx.background_executor().spawn(async move {
            while let Ok(request) = queue.recv().await {
                let clear_first = request.clear_first;
                let read = sharex_ui::large_stack::spawn_fallible("clipboard-viewer-read", move || {
                    if clear_first {
                        clear_system();
                    }
                    capture_system().map(ClipboardRead::new)
                })
                .await;
                let _ = request.reply.send(read).await;
            }
        });
        Self {
            wanted: None,
            generation: 0,
            requests,
            _worker: worker,
            snapshot: None,
            render: None,
            formats: Vec::new(),
            selected: None,
            shown: Shown::None,
            details: tr(t::ClipboardViewerViewModel_Select_format).to_string(),
            empty_message: tr(t::ClipboardViewerViewModel_Clipboard_empty).to_string(),
            text,
            slider: cx.new(|_| ComparisonSlider::new()),
            list_scroll: gpui::ScrollHandle::new(),
            _read: None,
            focus: sharex_ui::focus::initial_focus(window, cx),
        }
    }

    /// `Refresh`: reads the clipboard again (off the UI thread) and keeps the selected format when it is still there.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reload(false, window, cx);
    }

    fn reload(&mut self, clear_first: bool, window: &mut Window, cx: &mut Context<Self>) {
        // A format chosen while an earlier read is pending stays wanted until a read applies.
        if let Some(selected) = self.selected {
            self.wanted = Some(selected);
        }
        self.select(None, window, cx);
        self.generation += 1;
        let generation = self.generation;
        let (reply, receiver) = async_channel::bounded::<Result<ClipboardRead, String>>(1);
        let _ = self.requests.try_send(Request { clear_first, reply });
        self._read = Some(cx.spawn_in(window, async move |this, cx| {
            if let Ok(result) = receiver.recv().await {
                // Only the newest request applies; the older ones were read in order before it.
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.generation == generation {
                        this.loaded(result, window, cx);
                    }
                });
            }
        }));
    }

    fn loaded(&mut self, result: Result<ClipboardRead, String>, window: &mut Window, cx: &mut Context<Self>) {
        match result {
            Ok(ClipboardRead { snapshot, render }) => {
                self.formats = snapshot.formats();
                self.snapshot = Some(snapshot);
                self.render = render;
                self.empty_message = tr(t::ClipboardViewerViewModel_Clipboard_empty).to_string();
                // A format clicked while the read was pending wins over the one wanted before it.
                let next = next_selection(&self.formats, self.selected.or(self.wanted));
                self.wanted = None;
                self.select(next, window, cx);
            }
            Err(e) => {
                self.snapshot = None;
                self.render = None;
                self.formats.clear();
                self.wanted = None;
                self.empty_message = message(t::ClipboardViewerViewModel_Unable_read_clipboard, &e);
                self.select(None, window, cx);
            }
        }
        cx.notify();
    }

    /// `OnSelectedFormatChanged`.
    fn select(&mut self, format: Option<&'static str>, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = format;
        self.shown = Shown::None;
        let mut shown_image = None;
        self.details = tr(t::ClipboardViewerViewModel_Select_format).to_string();
        self.text.set_text(String::new(), window, cx);
        if let (Some(format), Some(snapshot)) = (format, &self.snapshot) {
            self.empty_message = tr(t::ClipboardViewerViewModel_No_previewable_content).to_string();
            match snapshot.preview(format) {
                Preview::Image(image) => {
                    self.details = image_details(image.width(), image.height());
                    // Made on the worker with the read ([`ClipboardRead::new`]); only the handles are cloned here.
                    if let Some(render) = self.render.clone() {
                        shown_image = Some((render, image.dimensions()));
                        self.shown = Shown::Image { image };
                    }
                }
                Preview::Text(text) => {
                    self.details = text_details(&text);
                    if !text.is_empty() {
                        self.shown = Shown::Text;
                    }
                    self.text.set_text(text, window, cx);
                }
            }
        }
        self.slider.update(cx, |s, cx| s.set_left(shown_image, cx));
        cx.notify();
    }

    /// `ClearClipboard`.
    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reload(true, window, cx);
    }

    /// `TextBlock.section-heading`.
    fn heading(text: impl Into<SharedString>, p: &Palette) -> gpui::Div {
        div().text_size(px(15.0)).text_color(hsla(p.text)).child(text.into())
    }

    /// `Border.tool-panel`.
    fn tool_panel(p: &Palette) -> gpui::Div {
        crate::tool_style::panel(p).p(px(12.0))
    }

    /// The empty state of a panel: an icon over a line of text.
    fn notice(key: &'static str, icon_size: f32, text: impl Into<SharedString>, p: &Palette) -> gpui::Div {
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(if icon_size > 40.0 { 10.0 } else { 8.0 }))
            .child(icon(key, icon_size, p.text_secondary))
            .child(div().max_w(px(360.0)).text_center().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(sharex_ui::line_text::wrapping(text)))
    }

    fn formats_panel(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let selected = self.selected.and_then(|s| self.formats.iter().position(|f| *f == s));
        let count = self.formats.len();
        let focus = sharex_ui::focus::list_focus("clipboard-formats", window, cx);
        let ring = sharex_ui::focus::keyboard_focused(&focus, window, cx);
        let (view, to) = (cx.entity().downgrade(), self.list_scroll.clone());
        let pick = move |n: usize, window: &mut Window, cx: &mut App| {
            to.scroll_to_item(n);
            let _ = view.update(cx, |v, cx| {
                let format = v.formats.get(n).copied();
                v.select(format, window, cx);
            });
        };
        let current = sharex_ui::focus::keyboard_item(selected, count);
        let list_focused = focus.is_focused(window);
        let brushes = list_box_item_brushes(p);
        let pointer = sharex_ui::list_item::pointer("clipboard-formats", |k| k.parse::<usize>().is_ok_and(|i| i < count), window, cx);
        let rows = sharex_ui::a11y::list_box(div().id("clipboard-formats"), count).track_scroll(&self.list_scroll);
        let mut rows = sharex_ui::focus::list_keys(rows, &focus, count, current, sharex_ui::focus::ListKind::Vertical, pick)
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col();
        for (index, format) in self.formats.iter().copied().enumerate() {
            let is_selected = selected == Some(index);
            let focus = focus.clone();
            let a11y = sharex_ui::a11y::OptionA11y::new(format, index, is_selected, is_selected && list_focused);
            let key = SharedString::from(index.to_string());
            rows = rows.child(
                // `ListBoxItem` with Padding 10,8 holding the text icon and the name 10 apart: square, Fluent's fills
                // unselected, and selected ShareX's accent fill outlined inside in `Accent.Border`.
                sharex_ui::focus::list_item(a11y.apply(div().id(("clipboard-format", index))))
                    .map(|d| {
                        let view = cx.entity().downgrade();
                        sharex_ui::focus::select_on_press(d, &focus, index, selected, move |window, cx| {
                            let _ = view.update(cx, |v, cx| v.select(Some(format), window, cx));
                        })
                    })
                    .relative()
                    .flex_none()
                    .px(px(10.0))
                    .py(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .map(|d| {
                        if is_selected {
                            sharex_ui::list_item::track(d.bg(sharex_ui::accent_gradient(p)), key, &pointer)
                                .child(div().absolute().inset_0().scaled_border(1.0).border_color(hsla(p.accent_border)))
                        } else {
                            sharex_ui::list_item::item(d, &brushes, false, key, &pointer, window, cx)
                        }
                    })
                    // The icon takes the window's 14px `FontSize`; the template's `TextBlock` keeps ShareX's 13px, Normal,
                    // in `Text.Secondary`, one 18px line (Avalonia rounds Segoe UI's 17.3 up).
                    .child(icon(i::FILE_TEXT, LIST_ICON_SIZE, if is_selected { p.accent_foreground } else { p.text_secondary }).on_accent(is_selected))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .line_height(px(LIST_LINE_HEIGHT))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(hsla(if is_selected { p.accent_foreground } else { p.text_secondary }))
                            .child(format),
                    )
                    .when(ring && current == Some(index), |d| d.child(sharex_ui::combo::focus_ring(p))),
            );
        }
        let rows = rows.child(sharex_ui::list_item::exit_tracker(&pointer));
        let list = div()
            .flex_1()
            .min_h_0()
            .relative()
            // Fluent's `ListBox` background, `SystemChromeMediumLowColor`.
            .bg(hsla(if p.is_dark() { Rgba8::rgb(0x2B2B2B) } else { Rgba8::rgb(0xF2F2F2) }))
            .child(rows.vertical_scroll_bar(&self.list_scroll, cx))
            .when(count == 0, |d| d.child(Self::notice(i::CLIPBOARD_CLEAR, 40.0, tr(t::ClipboardViewerWindow_No_formats), p)));
        Self::tool_panel(p)
            .w(px(250.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().flex_1().child(Self::heading(tr(t::ClipboardViewerWindow_Formats), p)))
                    .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(format_count_text(count))),
            )
            .child(list)
    }

    /// A `Button` of the preview header: an icon and its label 8 apart. The icon takes the button's 13px `FontSize`;
    /// the label is a `TextBlock`, so it is in the theme font (not the button's Inter), Normal.
    fn header_button(id: &'static str, key: &'static str, label: &'static str, enabled: bool, font: &'static str, p: &Palette) -> gpui::Stateful<gpui::Div> {
        sharex_ui::a11y::name(sharex_ui::dialog::button_for(id, sharex_ui::controls::ButtonContent::TextBlock, enabled, p), label)
            .gap(px(8.0))
            .child(sharex_ui::controls::button_icon(key, 13.0, false, enabled, p))
            .child(div().text_font(font).font_weight(FontWeight::NORMAL).child(label))
    }

    fn preview_panel(&self, p: &Palette, cx: &mut Context<Self>) -> gpui::Div {
        let font = Theme::get(cx).font_family;
        let title = self.selected.map_or_else(|| tr(t::ClipboardViewerViewModel_Clipboard_content).to_string(), str::to_string);
        let has_formats = !self.formats.is_empty();
        let header = div()
            .m(px(12.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(Self::heading(title, p).overflow_hidden().whitespace_nowrap().text_ellipsis())
                    .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(self.details.clone())),
            )
            .child(Self::header_button("clipboard-refresh", i::REFRESH, tr(t::ClipboardViewerWindow_Refresh), true, font, p).on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.refresh(window, cx))))
            .child(
                Self::header_button("clipboard-clear", i::TRASH, tr(t::ClipboardViewerWindow_Clear), has_formats, font, p)
                    .when(has_formats, |d| d.on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.clear(window, cx)))),
            );

        let mut body = div().flex_1().min_h_0().relative();
        match &self.shown {
            Shown::Text => {
                body = body.child(
                    // `TextBox.preview-text`: a ShareX `TextBox` (its own 1px border, the pointer-over fill and the 2px
                    // focused border) stretched over the frame, read-only, Consolas at the `TextBox`'s 14px, padding 12,
                    // no wrapping.
                    sharex_ui::fields::text_box_for(&gpui::Focusable::focus_handle(&self.text, cx), true, p)
                        .size_full()
                        .items_start()
                        .px(px(PREVIEW_TEXT_PADDING_X))
                        .py(px(PREVIEW_TEXT_PADDING_Y))
                        .text_font(sharex_ui::fonts::monospace())
                        .text_size(px(PREVIEW_TEXT_SIZE))
                        .child(
                            sharex_ui::text_area::clipped(gpui::component::Size::XSmall, sharex_ui::text_menu::textarea(Textarea::new(&self.text)
                                .appearance(false)
                                .aria_label(tr(t::ClipboardViewerViewModel_Clipboard_content))
                                .readonly(true)
                                .with_size(gpui::component::Size::XSmall)
                                .text_size(px(PREVIEW_TEXT_SIZE))
                                .line_height(px(PREVIEW_LINE_HEIGHT))
                                .h_full(), &self.text)),
                        ),
                );
            }
            Shown::Image { image } => {
                // `ImageComparisonSlider` with only `LeftImage`: the image on the checkerboard, no cursor of its own. A
                // left press opens the image in the viewer (`OnImagePointerPressed`).
                let (image, name) = (image.clone(), self.selected.map(str::to_string));
                body = body.child(
                    div()
                        .id("clipboard-image")
                        .size_full()
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            let (image, name) = (image.clone(), name.clone());
                            cx.defer(move |cx| crate::image_viewer::show_image(image, name, cx));
                        })
                        .child(self.slider.clone()),
                );
            }
            Shown::None => {
                body = body.child(Self::notice(i::CLIPBOARD_LIST, 48.0, self.empty_message.clone(), p));
            }
        }
        div().flex_1().min_w_0().child(
            Self::tool_panel(p).p_0().size_full().overflow_hidden().flex().flex_col().child(header).child(
                // `Margin="12,0,12,12"`, a 1px border, radius 4.
                div().flex_1().min_h_0().mx(px(12.0)).mb(px(12.0)).scaled_border(1.0).border_color(hsla(p.border)).rounded(px(4.0)).overflow_hidden().flex().flex_col().child(body),
            ),
        )
    }
}

impl Render for ClipboardViewerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        div()
            .id("clipboard-viewer")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            .child(div().size_full().p(px(16.0)).flex().gap(px(12.0)).child(self.formats_panel(&p, window, cx)).child(self.preview_panel(&p, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clipboard with fixed contents; `fail` makes the named formats fail like a refused read.
    #[derive(Default)]
    struct Fake {
        text: Option<String>,
        html: Option<String>,
        image: Option<RgbaImage>,
        files: Vec<PathBuf>,
        fail: Vec<&'static str>,
    }

    impl Fake {
        fn check(&self, name: &str) -> Result<(), String> {
            if self.fail.contains(&name) {
                Err(format!("{name} refused"))
            } else {
                Ok(())
            }
        }
    }

    impl ClipboardReader for Fake {
        fn text(&mut self) -> ReadResult<String> {
            self.check("text").map(|_| self.text.clone())
        }
        fn html(&mut self) -> ReadResult<String> {
            self.check("html").map(|_| self.html.clone())
        }
        fn image(&mut self) -> ReadResult<RgbaImage> {
            self.check("image").map(|_| self.image.clone())
        }
        fn files(&mut self) -> ReadResult<Vec<PathBuf>> {
            self.check("files").map(|_| Some(self.files.clone()).filter(|f| !f.is_empty()))
        }
    }

    fn text_of(preview: Preview) -> String {
        match preview {
            Preview::Text(t) => t,
            Preview::Image(_) => panic!("expected text"),
        }
    }

    #[test]
    fn an_empty_clipboard_lists_no_formats() {
        let snapshot = capture(&mut Fake::default()).unwrap();
        assert!(snapshot.formats().is_empty());
    }

    #[test]
    fn every_format_present_is_listed_in_order() {
        let mut fake = Fake {
            text: Some("hi".into()),
            html: Some("<b>hi</b>".into()),
            image: Some(RgbaImage::new(2, 1)),
            files: vec![PathBuf::from("/a/b.txt")],
            ..Default::default()
        };
        let snapshot = capture(&mut fake).unwrap();
        assert_eq!(snapshot.formats(), [FORMAT_FILES, FORMAT_TEXT, FORMAT_HTML, FORMAT_IMAGE]);
        fake.text = None;
        fake.files.clear();
        assert_eq!(capture(&mut fake).unwrap().formats(), [FORMAT_HTML, FORMAT_IMAGE]);
    }

    #[test]
    fn text_html_and_files_preview_as_text() {
        let snapshot = capture(&mut Fake {
            text: Some("line 1\nline 2".into()),
            html: Some("<p>x</p>".into()),
            files: vec![PathBuf::from("/a/one.png"), PathBuf::from("/a/two.png")],
            ..Default::default()
        })
        .unwrap();
        assert_eq!(text_of(snapshot.preview(FORMAT_TEXT)), "line 1\nline 2");
        assert_eq!(text_of(snapshot.preview(FORMAT_HTML)), "<p>x</p>");
        assert_eq!(text_of(snapshot.preview(FORMAT_FILES)), format!("/a/one.png{LINE_ENDING}/a/two.png"));
    }

    #[test]
    fn an_image_previews_as_the_image() {
        let mut image = RgbaImage::new(3, 2);
        image.put_pixel(1, 1, image::Rgba([1, 2, 3, 4]));
        let snapshot = capture(&mut Fake { image: Some(image), ..Default::default() }).unwrap();
        match snapshot.preview(FORMAT_IMAGE) {
            Preview::Image(i) => {
                assert_eq!((i.width(), i.height()), (3, 2));
                assert_eq!(i.get_pixel(1, 1).0, [1, 2, 3, 4]);
            }
            Preview::Text(_) => panic!("expected an image"),
        }
    }

    #[test]
    fn a_read_image_is_made_drawable_with_the_read() {
        let mut image = RgbaImage::new(2, 1);
        image.put_pixel(1, 0, image::Rgba([1, 2, 3, 4]));
        let read = ClipboardRead::new(capture(&mut Fake { image: Some(image), ..Default::default() }).unwrap());
        let render = read.render.expect("the image is drawable");
        assert_eq!(&render.as_bytes(0).unwrap()[4..], &[3, 2, 1, 4], "BGRA for GPUI");
        // Selecting the image shares the snapshot's pixels instead of copying them.
        match read.snapshot.preview(FORMAT_IMAGE) {
            Preview::Image(i) => assert!(Arc::ptr_eq(&i, read.snapshot.image.as_ref().unwrap())),
            Preview::Text(_) => panic!("expected an image"),
        }
        let text_only = ClipboardRead::new(capture(&mut Fake { text: Some("x".into()), ..Default::default() }).unwrap());
        assert!(text_only.render.is_none());
    }

    #[test]
    fn a_format_that_is_not_there_previews_as_empty_text() {
        let snapshot = capture(&mut Fake { text: Some("x".into()), ..Default::default() }).unwrap();
        assert_eq!(text_of(snapshot.preview(FORMAT_IMAGE)), "");
        assert_eq!(text_of(snapshot.preview(FORMAT_FILES)), "");
        assert_eq!(text_of(snapshot.preview("Nothing")), "");
    }

    #[test]
    fn a_format_that_fails_to_read_is_left_out() {
        let snapshot = capture(&mut Fake { text: Some("x".into()), image: Some(RgbaImage::new(1, 1)), fail: vec!["image"], ..Default::default() }).unwrap();
        assert_eq!(snapshot.formats(), [FORMAT_TEXT]);
    }

    #[test]
    fn a_clipboard_that_cannot_be_read_at_all_is_an_error() {
        let result = capture(&mut Fake { fail: vec!["text", "html", "image", "files"], ..Default::default() });
        assert_eq!(result.err().as_deref(), Some("files refused"));
    }

    #[test]
    fn the_format_count_and_details_read_like_the_reference() {
        assert_eq!(format_count_text(1), "1 format");
        assert_eq!(format_count_text(0), "0 formats");
        assert_eq!(format_count_text(4), "4 formats");
        assert_eq!(text_details("12345"), "Text  |  5 characters");
        assert_eq!(text_details(&"a".repeat(1234567)), format!("Text  |  {} characters", sharex_core::locale::number(1234567)));
        // A character outside the basic plane is two UTF-16 units, as in .NET.
        assert_eq!(text_details("\u{1F600}"), "Text  |  2 characters");
        assert_eq!(image_details(640, 480), "Image  |  640 × 480 px");
    }

    #[test]
    fn the_next_selection_keeps_the_wanted_format_else_the_first() {
        let formats = [FORMAT_FILES, FORMAT_TEXT, FORMAT_IMAGE];
        assert_eq!(next_selection(&formats, Some(FORMAT_TEXT)), Some(FORMAT_TEXT));
        assert_eq!(next_selection(&formats, Some(FORMAT_HTML)), Some(FORMAT_FILES));
        assert_eq!(next_selection(&formats, None), Some(FORMAT_FILES));
        assert_eq!(next_selection(&[], Some(FORMAT_TEXT)), None);
    }

    #[test]
    fn a_missing_format_reads_as_none_and_other_errors_fail() {
        assert_eq!(read::<u8>(Ok(7)), Ok(Some(7)));
        assert_eq!(read::<u8>(Err(arboard::Error::ContentNotAvailable)), Ok(None));
        assert!(read::<u8>(Err(arboard::Error::Unknown { description: "x".into() })).is_err());
    }

    #[test]
    fn image_pixels_must_fit_their_size() {
        assert_eq!(rgba_image(2, 1, vec![0; 8]).unwrap().dimensions(), (2, 1));
        assert!(rgba_image(2, 2, vec![0; 8]).is_err());
    }

    #[test]
    fn a_missing_html_format_is_no_failure() {
        // Windows fails the HTML read when there is none; the other formats still list.
        let snapshot = capture(&mut Fake { text: Some("x".into()), fail: vec!["html"], ..Default::default() }).unwrap();
        assert_eq!(snapshot.formats(), [FORMAT_TEXT]);
        // Without files, text and image the clipboard is unreadable, whatever HTML says.
        assert!(capture(&mut Fake { fail: vec!["files", "text", "image"], ..Default::default() }).is_err());
        assert!(capture(&mut Fake { fail: vec!["html"], ..Default::default() }).unwrap().formats().is_empty());
    }

    #[test]
    fn the_error_message_breaks_the_line() {
        assert_eq!(message(t::ClipboardViewerViewModel_Unable_read_clipboard, "boom"), "Unable to read the clipboard\nboom");
    }

    /// D049: on every platform the viewer lists only the four formats arboard reads, in this order.
    #[test]
    fn the_viewer_lists_the_formats_arboard_reads() {
        let all = capture(&mut Fake {
            text: Some("x".into()),
            html: Some("y".into()),
            image: Some(RgbaImage::new(1, 1)),
            files: vec![PathBuf::from("/a")],
            ..Default::default()
        })
        .unwrap();
        assert_eq!(all.formats(), ["FileDrop", "UnicodeText", "HTML Format", "Bitmap"]);
    }
}
