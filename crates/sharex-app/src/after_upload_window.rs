//! The After upload window (`ShareX/Presentation/AfterUpload/AfterUploadWindow.axaml`): shown after an upload when
//! the After upload task "Show After upload window" is on. It lists the result in every link format that has a value
//! (`CreateFormats`), with a "Custom" group for the clipboard content formats when the URL is an image, shows the
//! image beside the list, and copies, opens and closes from the buttons below.
//!
//! Each finished upload opens its own window (`AfterUploadWindowIntegration.Show`), centred on the screen, without
//! taking the focus (`ShowActivated="False"`). With `AutoCloseAfterUploadForm` it closes itself after 60 seconds.
//!
//! A left press on the preview shows its image in the image viewer (`ImageViewerWindowIntegration.ShowImage`).

use crate::tool_style::panel_card;
use sharex_ui::fonts::TextFont as _;
use sharex_ui::tooltip::TooltipExt as _;
use crate::image_preview::{image_preview, PreviewImage};
use crate::tasks::TaskItem;
use gpui::{
    div, point, prelude::FluentBuilder, px, relative, size, App, AppContext, Bounds, ClickEvent, Context, Entity,
    FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, Point,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Task, TitlebarOptions, Window, WindowBounds,
    WindowOptions,
};
use sharex_core::name_parser::NameParser;
use sharex_core::settings::ClipboardFormat;
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr, uploaders as u};
use sharex_theme::Palette;
use sharex_ui::controls::IconButton;
use sharex_ui::flyout::FlyoutMenu;
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::{accent_gradient, hsla, icon, Theme};
use sharex_uploaders::DataKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// `Width="940" Height="580" MinWidth="760" MinHeight="460"`.
const WINDOW_SIZE: (f32, f32) = (940.0, 580.0);
const MIN_SIZE: (f32, f32) = (760.0, 460.0);
/// The `DispatcherTimer` of `AutoCloseAfterUploadForm`.
const AUTO_CLOSE: Duration = Duration::from_secs(60);
/// The largest image the preview downloads (the history window's limit).
const MAX_PREVIEW_BYTES: usize = 64 * 1024 * 1024;

/// `LinkFormatEnum`, in its order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LinkFormat {
    Url,
    ForumImage,
    HtmlImage,
    WikiImage,
    ShortenedUrl,
    ForumLinkedImage,
    HtmlLinkedImage,
    WikiLinkedImage,
    ThumbnailUrl,
    LocalFilePath,
    LocalFilePathUri,
}

impl LinkFormat {
    const ALL: [Self; 11] = [
        Self::Url,
        Self::ForumImage,
        Self::HtmlImage,
        Self::WikiImage,
        Self::ShortenedUrl,
        Self::ForumLinkedImage,
        Self::HtmlLinkedImage,
        Self::WikiLinkedImage,
        Self::ThumbnailUrl,
        Self::LocalFilePath,
        Self::LocalFilePathUri,
    ];

    /// `IsImageFormat`: left out when the URL is not an image.
    fn is_image(self) -> bool {
        matches!(self, Self::HtmlImage | Self::HtmlLinkedImage | Self::ForumImage | Self::ForumLinkedImage | Self::WikiImage | Self::WikiLinkedImage)
    }

    /// `GetFormatGroup`.
    fn group(self) -> &'static str {
        match self {
            Self::ForumImage | Self::ForumLinkedImage => tr(m::AfterUploadWindow_GroupForums),
            Self::HtmlImage | Self::HtmlLinkedImage => "HTML",
            Self::WikiImage | Self::WikiLinkedImage => "Wiki",
            Self::LocalFilePath | Self::LocalFilePathUri => tr(m::AfterUploadWindow_GroupLocal),
            _ => tr(m::AfterUploadWindow_GroupLinks),
        }
    }

    /// `GetLocalizedDescription`.
    fn description(self) -> &'static str {
        tr(match self {
            Self::Url => u::LinkFormatEnum_URL,
            Self::ForumImage => u::LinkFormatEnum_ForumImage,
            Self::HtmlImage => u::LinkFormatEnum_HTMLImage,
            Self::WikiImage => u::LinkFormatEnum_WikiImage,
            Self::ShortenedUrl => u::LinkFormatEnum_ShortenedURL,
            Self::ForumLinkedImage => u::LinkFormatEnum_ForumLinkedImage,
            Self::HtmlLinkedImage => u::LinkFormatEnum_HTMLLinkedImage,
            Self::WikiLinkedImage => u::LinkFormatEnum_WikiLinkedImage,
            Self::ThumbnailUrl => u::LinkFormatEnum_ThumbnailURL,
            Self::LocalFilePath => u::LinkFormatEnum_LocalFilePath,
            Self::LocalFilePathUri => u::LinkFormatEnum_LocalFilePathUri,
        })
    }
}

/// A row of the list (`AfterUploadFormatItem`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormatItem {
    pub group: String,
    pub description: String,
    pub text: String,
}

/// What the formats are made from: the finished task and its upload time (`Info.UploadDuration`).
pub struct UploadInfo<'a> {
    pub task: &'a TaskItem,
    pub upload_ms: Option<u128>,
}

impl UploadInfo<'_> {
    fn parse(&self, parser: &mut NameParser, format: &str) -> String {
        crate::upload_info::parse(parser, format, self.task, self.upload_ms)
    }

    fn url(&self) -> &str {
        self.task.url.as_deref().unwrap_or_default()
    }

    /// `GetURLByType`.
    fn text(&self, format: LinkFormat, parser: &mut NameParser, exists: &dyn Fn(&Path) -> bool) -> String {
        use crate::upload_info::pattern as p;
        let path = self.task.file_path.as_deref();
        match format {
            LinkFormat::Url => self.url().to_string(),
            LinkFormat::ShortenedUrl => self.task.shortened_url.clone().unwrap_or_default(),
            LinkFormat::ForumImage => self.parse(parser, p::FORUM_IMAGE),
            LinkFormat::HtmlImage => self.parse(parser, p::HTML_IMAGE),
            LinkFormat::WikiImage => self.parse(parser, p::WIKI_IMAGE),
            LinkFormat::ForumLinkedImage => self.parse(parser, p::FORUM_LINKED_IMAGE),
            LinkFormat::HtmlLinkedImage => self.parse(parser, p::HTML_LINKED_IMAGE),
            LinkFormat::WikiLinkedImage => self.parse(parser, p::WIKI_LINKED_IMAGE),
            LinkFormat::ThumbnailUrl => self.task.thumbnail_url.clone().unwrap_or_default(),
            LinkFormat::LocalFilePath => path.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
            // `GetLocalFilePathAsUri`: only for a file that exists.
            LinkFormat::LocalFilePathUri => path.filter(|p| !p.as_os_str().is_empty() && exists(p)).map(file_uri).unwrap_or_default(),
        }
    }
}

/// `CreateFormats`: every link format with a value, in `LinkFormatEnum` order, the image ones only for an image URL,
/// then for an image URL one "Custom" row per clipboard content format (its description, the format parsed). A
/// format whose text is empty is left out (`AddFormat`). `parser` is the window's own `UploadInfoParser`.
pub fn create_formats(info: &UploadInfo, custom: &[ClipboardFormat], parser: &mut NameParser, exists: &dyn Fn(&Path) -> bool) -> Vec<FormatItem> {
    let mut formats = Vec::new();
    let image_url = crate::upload_info::is_image_url(info.url());
    let mut add = |group: &str, description: &str, text: String| {
        if !text.is_empty() {
            formats.push(FormatItem { group: group.to_string(), description: description.to_string(), text });
        }
    };
    for format in LinkFormat::ALL {
        if !image_url && format.is_image() {
            continue;
        }
        add(format.group(), format.description(), info.text(format, parser, exists));
    }
    if image_url {
        for format in custom {
            add(tr(m::AfterUploadWindow_GroupCustom), &format.description, info.parse(parser, &format.format));
        }
    }
    formats
}

/// `new Uri(filePath).AbsoluteUri` for a local file: `file:///C:/a%20b.png`, `file://server/share/a.png` for a UNC
/// path, `file:///home/a.png` on Linux and macOS. Other characters are escaped as UTF-8, keeping the ones .NET keeps
/// (checked with .NET 10: `c#1%2[3]{4}^5` becomes `c%231%252[3]%7B4%7D%5E5`).
pub fn file_uri(path: &Path) -> String {
    let text = path.to_string_lossy();
    // Windows paths use `\`; elsewhere it is an ordinary file name character.
    let text = if std::path::MAIN_SEPARATOR == '\\' { text.replace('\\', "/") } else { text.into_owned() };
    let (prefix, rest) = match text.strip_prefix("//") {
        // A UNC path: the server becomes the URI's host.
        Some(unc) => ("file://", unc.to_string()),
        None if text.starts_with('/') => ("file://", text),
        None => ("file:///", text),
    };
    let mut out = String::from(prefix);
    for b in rest.bytes() {
        let keep = b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@/[]".contains(&b);
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `ResultText`: the URL, else the file name.
pub fn result_text(task: &TaskItem) -> String {
    task.url.clone().filter(|u| !u.is_empty()).unwrap_or_else(|| task.file_name.clone())
}

/// The window title: "ShareX - After upload - " and the file path when the file exists, else the file name.
pub fn title(task: &TaskItem, exists: &dyn Fn(&Path) -> bool) -> String {
    let name = task
        .file_path
        .as_deref()
        .filter(|p| !p.as_os_str().is_empty() && exists(p))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| task.file_name.clone());
    format!("{} - {name}", tr(m::AfterUploadWindow_Title))
}

/// `CopySelectedFormat`: the selected row's text, else the first row's, when it is not empty.
pub fn selected_text(formats: &[FormatItem], selected: Option<usize>) -> Option<&str> {
    selected.and_then(|i| formats.get(i)).or_else(|| formats.first()).map(|f| f.text.as_str()).filter(|t| !t.is_empty())
}

/// Where the preview image comes from first (`LoadInitialPreview`): an image task's image file when it exists, else
/// the captured image. A file that fails to load leaves no preview, as in the reference.
#[derive(Clone, Debug, PartialEq)]
pub enum InitialPreview {
    File(PathBuf),
    Captured,
    None,
}

pub fn initial_preview(task: &TaskItem, exists: &dyn Fn(&Path) -> bool) -> InitialPreview {
    if task.data_kind != DataKind::Image {
        return InitialPreview::None;
    }
    match task.file_path.as_deref().filter(|p| !p.as_os_str().is_empty() && exists(p) && sharex_core::files::is_image_file(p)) {
        Some(p) => InitialPreview::File(p.to_path_buf()),
        None if task.image.is_some() => InitialPreview::Captured,
        None => InitialPreview::None,
    }
}

/// `OnOpened`: an image task with a URL downloads it when it has no preview yet.
pub fn downloads_preview(task: &TaskItem) -> bool {
    task.data_kind == DataKind::Image && task.url.as_deref().is_some_and(|u| !u.is_empty())
}

/// `AfterUploadWindowIntegration.Show`: opens a new After upload window for a finished upload, without taking the
/// focus. `upload_ms` is the upload time, for `$uploadtime` in the custom formats.
pub fn show(task: TaskItem, upload_ms: Option<u128>, auto_close: bool, cx: &mut App) {
    let exists = |p: &Path| p.is_file();
    let custom = crate::state::AppState::get(cx).config.clipboard_content_formats.clone();
    let mut parser = crate::upload_info::new_parser();
    let formats = create_formats(&UploadInfo { task: &task, upload_ms }, &custom, &mut parser, &exists);
    let title = SharedString::from(title(&task, &exists));
    let bounds = sharex_ui::window_place::centered(None, size(px(WINDOW_SIZE.0), px(WINDOW_SIZE.1)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(MIN_SIZE.0), px(MIN_SIZE.1))),
        // `ShowActivated="False"`.
        focus: false,
        is_resizable: true,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        crate::platform::note_opened_without_focus(window, cx);
        window.set_window_title(&title);
        cx.new(|cx| AfterUploadWindow::new(task, formats, auto_close, window, cx))
    });
    sharex_ui::open_detached(opened, "After upload window", cx);
}

pub struct AfterUploadWindow {
    task: TaskItem,
    formats: Vec<FormatItem>,
    /// `FormatList.SelectedIndex`: the first row to start with.
    selected: Option<usize>,
    file_exists: bool,
    preview: Option<PreviewImage>,
    menu: Option<(Point<Pixels>, Entity<FlyoutMenu>)>,
    focus: FocusHandle,
    list_focus: FocusHandle,
    list_scroll: ScrollHandle,
    _load: Option<Task<()>>,
    _auto_close: Option<Task<()>>,
}

impl AfterUploadWindow {
    fn new(task: TaskItem, formats: Vec<FormatItem>, auto_close: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let exists = |p: &Path| p.is_file();
        let file_exists = task.file_path.as_deref().is_some_and(|p| !p.as_os_str().is_empty() && exists(p));
        let selected = (!formats.is_empty()).then_some(0);
        let mut this = Self {
            formats,
            selected,
            file_exists,
            preview: None,
            menu: None,
            focus: cx.focus_handle(),
            list_focus: cx.focus_handle().tab_stop(true),
            list_scroll: ScrollHandle::new(),
            _load: None,
            // `OnOpened`: the timer starts with the window.
            _auto_close: auto_close.then(|| {
                cx.spawn_in(window, async move |_, cx| {
                    cx.background_executor().timer(AUTO_CLOSE).await;
                    let _ = cx.update(|window, _| window.remove_window());
                })
            }),
            task,
        };
        this.load_preview(window, cx);
        this
    }

    /// `LoadInitialPreview`, then `LoadRemotePreviewAsync` when there is none: decoded or downloaded off the UI
    /// thread.
    fn load_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let exists = |p: &Path| p.is_file();
        let initial = initial_preview(&self.task, &exists);
        let captured = self.task.image.clone();
        let url = self.task.url.clone().unwrap_or_default();
        // `OnOpened` downloads the URL when there is still no preview, also after a file that failed to load.
        let download = downloads_preview(&self.task);
        if initial == InitialPreview::None && !download {
            return;
        }
        let proxy = crate::upload::job_proxy(&crate::state::AppState::get(cx).config);
        self._load = Some(cx.spawn_in(window, async move |this, cx| {
            let loaded = sharex_ui::large_stack::spawn_opt("after-upload-preview", move || {
                let image = match initial {
                    InitialPreview::File(path) => match sharex_imaging::load_image(&path) {
                        Ok(i) => Some(Arc::new(i)),
                        Err(e) => {
                            log::warn!("cannot load {} for the After upload window: {e}", path.display());
                            None
                        }
                    },
                    InitialPreview::Captured => captured,
                    InitialPreview::None => None,
                };
                // `WebHelpers.DownloadImageAsync`: an image the URL returns. The decoder turns away anything else.
                let image = image.or_else(|| {
                    if !download {
                        return None;
                    }
                    let job = sharex_uploaders::Job { proxy, ..Default::default() };
                    let bytes = sharex_uploaders::http::download_bytes(&job, &url, MAX_PREVIEW_BYTES).map_err(|e| log::warn!("downloading the After upload preview failed: {}", sharex_uploaders::http::log_line(&format!("{e:#}")))).ok()?;
                    image::load_from_memory(&bytes).ok().map(|i| Arc::new(i.into_rgba8()))
                });
                image.map(PreviewImage::new)
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.preview = loaded;
                cx.notify();
            });
        }));
    }

    fn copy_image(&self) {
        if let Some(preview) = &self.preview {
            preview.copy_to_clipboard();
        }
    }

    fn copy_selected(&self) {
        if let Some(text) = selected_text(&self.formats, self.selected)
            && let Err(e) = sharex_core::clipboard::copy_text(text)
        {
            log::error!("{e:#}");
        }
    }

    fn open_link(&self) {
        if let Some(url) = self.task.url.as_deref().filter(|u| !u.is_empty()) {
            sharex_core::shell::open_url(url);
        }
    }

    fn open_file(&self, cx: &mut App) {
        if let Some(path) = &self.task.file_path {
            crate::tasks::open_file(path, cx);
        }
    }

    fn open_folder(&self, cx: &mut App) {
        if let Some(path) = &self.task.file_path {
            crate::tasks::open_folder_with_file(path, cx);
        }
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selected = Some(index);
        self.list_scroll.scroll_to_item(index);
        cx.notify();
    }

    /// The `ListBox`'s keys: Up, Down, Home and End move the selection.
    fn on_list_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = e.keystroke.modifiers;
        if self.formats.is_empty() || m.control || m.alt || m.platform || m.shift {
            return;
        }
        let Some(target) = sharex_ui::focus::list_step(&e.keystroke.key, false, self.formats.len(), self.selected) else { return };
        // `ListBox` moves the focus to the next item with the arrow keys, without the focus adorner (`Focus()`).
        if self.selected != Some(target) {
            sharex_ui::focus::moved_without_adorner(window, cx);
        }
        self.select(target, cx);
        cx.stop_propagation();
    }

    /// `Image.ContextMenu`: Copy preview image.
    fn open_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let menu = crate::image_preview::preview_menu("after-upload-preview-menu", tr(m::AfterUploadWindow_CopyPreviewImage), cx.entity().downgrade(), |v| v.preview.as_ref(), |v| v.menu = None, cx);
        self.menu = Some((position, menu));
        cx.notify();
    }

    fn header(&self, p: &Palette) -> impl IntoElement {
        // As Avalonia rounds it (#1436): the paddings to the nearest device pixel (halves to even), each line up to
        // whole device pixels, and the subtitle's origin from the unrounded sum with the 2px spacing.
        let scale = sharex_ui::border::scale();
        let (title_line, url_line) = (sharex_ui::form::text_block_line_scaled(19.0), sharex_ui::form::text_block_line_scaled(13.0));
        let (line_gaps, lines_height) = sharex_ui::layout_round::stack(&[title_line, url_line], 2.0, scale);
        div()
            .flex_none()
            .bg(hsla(p.background_toolbar))
            .px(px(sharex_ui::layout_round::round(18.0, scale)))
            .py(px(sharex_ui::layout_round::round(12.0, scale)))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                crate::tool_style::header_icon_tile(i::CIRCLE_CHECK, p),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .min_h(px(lines_height))
                    // Avalonia rounds each line up to whole pixels: 25.3 to 26 and 17.3 to 18 at 100%.
                    .child(div().text_size(px(19.0)).line_height(px(title_line)).text_color(hsla(p.accent_text)).child(tr(m::AfterUploadWindow_UploadComplete)))
                    .child(div().mt(px(line_gaps[0])).line_height(px(url_line)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(result_text(&self.task))),
            )
    }

    /// `pointer` tracks the pointer over the formats, keyed by index as the item elements are.
    fn format_list(&self, p: &Palette, pointer: &Entity<sharex_ui::list_item::ListPointer>, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = sharex_ui::focus::keyboard_focused(&self.list_focus, window, cx);
        let mut rows = sharex_ui::a11y::list_box(div().id("after-upload-formats"), self.formats.len())
            .map(|d| sharex_ui::focus::list_area(d, &self.list_focus))
            .track_scroll(&self.list_scroll)
            .on_key_down(cx.listener(Self::on_list_key_down))
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col();
        // As Avalonia rounds an item (#1436): its margin and padding to the nearest device pixel (halves to even), each
        // line up to whole device pixels and the two lines' `StackPanel` (spacing 1) up as a whole, so an item is 48,
        // 61 and 72 device pixels apart at 100%, 125% and 150% (58 and 70 here before).
        let scale = window.scale_factor();
        let round = |v: f32| sharex_ui::layout_round::round(v, scale);
        let (group_line, description_line) = (sharex_ui::form::text_block_line_scaled(11.0), sharex_ui::form::text_block_line_scaled(13.0));
        let (line_gaps, lines_height) = sharex_ui::layout_round::stack(&[group_line, description_line], 1.0, scale);
        for (index, item) in self.formats.iter().enumerate() {
            let selected = self.selected == Some(index);
            let fg = hsla(if selected { p.accent_foreground } else { p.text_secondary });
            let text = SharedString::from(item.text.clone());
            rows = rows.child(
                sharex_ui::a11y::OptionA11y::new(format!("{} {}", item.group, item.description), index, selected, selected)
                    .description(text.clone())
                    .apply(div().id(("after-upload-format", index))).map(sharex_ui::focus::list_item)
                    .relative()
                    .flex_none()
                    .my(px(round(1.0)))
                    .px(px(round(8.0)))
                    .py(px(round(6.0)))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .text_color(fg)
                    .when(selected, |d| d.bg(accent_gradient(p)))
                    // `ListBoxItem:pointerover` takes `Control.Background.Hover` and `:selected` the accent; the window's
                    // styles win over Fluent's pressed fill, and a press selects at once.
                    .map(|d| sharex_ui::list_item::hover_fill_clickable(d, SharedString::from(index.to_string()), (!selected).then_some(p.control_background_hover), pointer, window, cx))
                    .child(
                        div()
                            .w(px(130.0))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .min_h(px(lines_height))
                            .child(div().text_size(px(11.0)).line_height(px(group_line)).opacity(0.8).child(item.group.clone()))
                            .child(div().mt(px(line_gaps[0])).line_height(px(description_line)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(item.description.clone())),
                    )
                    .child(
                        div()
                            .id(("after-upload-format-text", index))
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_font(crate::main_window::monospace_font())
                            .text_size(px(12.0))
                            .tip(text)
                            .child(item.text.clone()),
                    )
                    .when(focused && selected, |d| d.child(sharex_ui::combo::focus_ring(p)))
                    // The `ListBox` selects as the button goes down; another item takes the focus from the pointer,
                    // without the focus rectangle.
                    .map(|d| {
                        let view = cx.entity().downgrade();
                        sharex_ui::focus::select_on_press(d, &self.list_focus, index, self.selected, move |_, cx| {
                            let _ = view.update(cx, |this, cx| this.select(index, cx));
                        })
                    })
                    // `OnFormatDoubleTapped`, on the second press as Avalonia raises `DoubleTapped` (#763). The first press
                    // already selected the row.
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &gpui::MouseDownEvent, _, _| {
                        if e.click_count == 2 {
                            this.copy_selected();
                        }
                    })),
            );
        }
        let rows = rows.child(sharex_ui::list_item::exit_tracker(pointer));
        panel_card(p)
            .flex_1()
            .min_w_0()
            .min_h_0()
            .p(px(8.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex_none()
                    .bg(hsla(p.background_toolbar))
                    .rounded(px(6.0))
                    .px(px(10.0))
                    .py(px(7.0))
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(icon(i::LINK, 16.0, p.accent_icon))
                    .child(div().line_height(px(sharex_ui::form::text_block_line_scaled(13.0))).child(tr(m::AfterUploadWindow_ClipboardFormats))),
            )
            // `ScrollViewer.VerticalScrollBarVisibility="Auto"`.
            .child(div().flex_1().min_h_0().relative().child(rows.vertical_scroll_bar(&self.list_scroll, cx)))
    }

    fn preview_panel(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = panel_card(p).id("after-upload-preview").w(px(380.0)).flex_none().relative().overflow_hidden();
        match &self.preview {
            Some(preview) => {
                let entity = cx.entity().downgrade();
                panel.child(image_preview("after-upload-image", preview, p).on_menu(move |position, _, cx| {
                    let _ = entity.update(cx, |this, cx| this.open_menu(position, cx));
                }))
            }
            // `EmptyPreview`.
            None => panel.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.0))
                    .child(div().opacity(0.45).child(icon(i::LINK, 48.0, p.text_secondary)))
                    .child(tr(m::AfterUploadWindow_NoPreview)),
            ),
        }
    }

    fn buttons(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let url = self.task.url.as_deref().is_some_and(|u| !u.is_empty());
        let button = |id: &'static str, key: &'static str, tip: &'static str, enabled: bool| IconButton::new(id, key).icon_size(15.0).tooltip(tip).disabled(!enabled);
        let entity = cx.entity().downgrade();
        let run = {
            let entity = entity.clone();
            move |f: fn(&Self)| {
                let entity = entity.clone();
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    let _ = entity.update(cx, |v, _| f(v));
                }
            }
        };
        // The ones that may show a message box, which needs the app.
        let run_cx = move |f: fn(&Self, &mut App)| {
            let entity = entity.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                let _ = entity.update(cx, |v, cx| f(v, cx));
            }
        };
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(button("after-upload-copy-image", i::IMAGE, tr(m::AfterUploadWindow_CopyImage), self.preview.is_some()).on_click(run(Self::copy_image)))
            .child(button("after-upload-copy-link", i::COPY, tr(m::AfterUploadWindow_CopySelectedFormat), !self.formats.is_empty()).on_click(run(Self::copy_selected)))
            .child(button("after-upload-open-link", i::EXTERNAL_LINK, tr(m::AfterUploadWindow_OpenLink), url).on_click(run(Self::open_link)))
            .child(button("after-upload-open-file", i::FILE, tr(m::AfterUploadWindow_OpenFile), self.file_exists).on_click(run_cx(Self::open_file)))
            .child(button("after-upload-open-folder", i::FOLDER, tr(m::AfterUploadWindow_OpenContainingFolder), self.file_exists).on_click(run_cx(Self::open_folder)))
            .child(div().flex_1())
            .child(
                sharex_ui::a11y::name(sharex_ui::dialog::button("after-upload-close", p), tr(m::AfterUploadWindow_Close))
                    .h(px(40.0))
                    .min_w(px(96.0))
                    .px(px(12.0))
                    .py(px(5.0))
                    .child(tr(m::AfterUploadWindow_Close))
                    .on_click(|_, window, _| window.remove_window()),
            )
    }
}

/// `Stretch="Uniform"`: the largest rectangle with the image's aspect ratio inside `area`, centred.
pub fn uniform(area: Bounds<Pixels>, width: f32, height: f32) -> Bounds<Pixels> {
    let (aw, ah) = (f32::from(area.size.width).max(0.0), f32::from(area.size.height).max(0.0));
    if width <= 0.0 || height <= 0.0 {
        return Bounds::new(area.origin, size(px(0.0), px(0.0)));
    }
    let scale = (aw / width).min(ah / height);
    let (w, h) = (width * scale, height * scale);
    Bounds::new(area.origin + point(px((aw - w) / 2.0), px((ah - h) / 2.0)), size(px(w), px(h)))
}

impl Render for AfterUploadWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let format_count = self.formats.len();
        let formats_pointer = sharex_ui::list_item::pointer("after-upload-formats", |k| k.parse::<usize>().is_ok_and(|i| i < format_count), window, cx);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let menu = self.menu.clone();
        // Something in the window holds GPUI's focus, so Escape and Tab reach it once the window is activated.
        if !self.focus.contains_focused(window, cx) && window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        div()
            .id("after-upload")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            // The Close button's `IsCancel`: Escape closes the window.
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() {
                    if this.menu.take().is_some() {
                        cx.notify();
                    } else {
                        window.remove_window();
                    }
                }
            }))
            .size_full()
            .relative()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(relative(theme.line_height))
            // The window's `TextBlock`s: SemiBold in the secondary text color.
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            .flex()
            .flex_col()
            .child(self.header(&p))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    // `Margin="18,14,18,18"`, each side to the nearest device pixel (halves to even): 18 at 125% (#1436).
                    .pt(px(sharex_ui::layout_round::round(14.0, window.scale_factor())))
                    .px(px(sharex_ui::layout_round::round(18.0, window.scale_factor())))
                    .pb(px(sharex_ui::layout_round::round(18.0, window.scale_factor())))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(div().flex_1().min_h_0().flex().gap(px(14.0)).child(self.format_list(&p, &formats_pointer, window, cx)).child(self.preview_panel(&p, cx)))
                    .child(self.buttons(&p, cx)),
            )
            // A `ContextMenu`: a press outside it closes it and goes on to what is under it.
            .when_some(menu, |d, (position, menu)| {
                let view = cx.entity().downgrade();
                d.child(sharex_ui::flyout::dismiss_layer(sharex_ui::dismiss::Kind::ContextMenu, move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.menu = None;
                        cx.notify();
                    });
                }))
                .child(sharex_ui::dismiss::popup(gpui::anchored().position(position).snap_to_window_with_margin(px(4.0)).child(menu)).with_priority(3))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_core::TaskStatus;

    fn task(url: &str) -> TaskItem {
        TaskItem {
            url: (!url.is_empty()).then(|| url.to_string()),
            ..TaskItem::new(1, "shot.png".into(), Some(PathBuf::from("/shots/2026/shot.png")), DataKind::Image, TaskStatus::Completed, None)
        }
    }

    fn formats(t: &TaskItem, upload_ms: Option<u128>, custom: &[ClipboardFormat], exists: bool) -> Vec<FormatItem> {
        let mut parser = crate::upload_info::new_parser();
        create_formats(&UploadInfo { task: t, upload_ms }, custom, &mut parser, &move |_| exists)
    }

    fn shape(items: &[FormatItem]) -> Vec<String> {
        items.iter().map(|f| format!("{}|{}|{}", f.group, f.description, f.text)).collect()
    }

    #[test]
    fn an_image_url_lists_every_link_format_in_the_reference_order() {
        let t = task("https://h/x.png");
        let file_uri = file_uri(Path::new("/shots/2026/shot.png"));
        assert_eq!(
            shape(&formats(&t, None, &[], true)),
            vec![
                "Links|Full URL|https://h/x.png".to_string(),
                "Forums|Full Image for Forums|[img]https://h/x.png[/img]".into(),
                "HTML|Full Image as HTML|<img src=\"https://h/x.png\">".into(),
                "Wiki|Full Image for Wiki|[https://h/x.png]".into(),
                // No thumbnail URL: the linked formats keep an empty `$thumbnailurl`, as in the reference.
                "Forums|Linked Thumbnail for Forums|[url=https://h/x.png][img][/img][/url]".into(),
                "HTML|Linked Thumbnail as HTML|<a href=\"https://h/x.png\"><img src=\"\"></a>".into(),
                "Wiki|Linked Thumbnail for Wiki|[https://h/x.png ]".into(),
                format!("Local|Local File path|{}", Path::new("/shots/2026/shot.png").display()),
                format!("Local|Local File path as URI|{file_uri}"),
            ]
        );
    }

    #[test]
    fn a_shortened_thumbnail_url_and_no_file() {
        let mut t = task("https://h/x.jpg");
        t.shortened_url = Some("https://s/1".into());
        t.thumbnail_url = Some("https://h/t.jpg".into());
        t.deletion_url = Some("https://h/delete".into());
        let items = formats(&t, None, &[], false);
        let descriptions: Vec<&str> = items.iter().map(|f| f.description.as_str()).collect();
        assert_eq!(
            descriptions,
            vec![
                "Full URL",
                "Full Image for Forums",
                "Full Image as HTML",
                "Full Image for Wiki",
                "Shortened URL",
                "Linked Thumbnail for Forums",
                "Linked Thumbnail as HTML",
                "Linked Thumbnail for Wiki",
                "Thumbnail",
                // The file path is listed even when the file is gone; its URI only for a file that exists.
                "Local File path",
            ]
        );
        assert_eq!(items[4].text, "https://s/1");
        assert_eq!(items[6].text, "<a href=\"https://h/x.jpg\"><img src=\"https://h/t.jpg\"></a>");
        assert_eq!(items[8].text, "https://h/t.jpg");
        // The deletion URL has no format of its own.
        assert!(items.iter().all(|f| f.text != "https://h/delete"));
    }

    #[test]
    fn a_text_or_other_file_shows_no_image_formats_and_no_custom_group() {
        let mut t = task("https://h/notes.txt");
        t.file_name = "notes.txt".into();
        t.file_path = None;
        t.data_kind = DataKind::Text;
        let custom = [ClipboardFormat::new("Markdown", "[$filename]($url)")];
        assert_eq!(shape(&formats(&t, None, &custom, true)), vec!["Links|Full URL|https://h/notes.txt".to_string()]);
        // A URL without an extension is not an image either.
        assert_eq!(formats(&task("https://h/abc"), None, &[], false).len(), 2);
    }

    #[test]
    fn custom_formats_for_an_image_url() {
        let t = task("https://h/x.png");
        let custom = [
            ClipboardFormat::new("Markdown", "[$filename]($url)"),
            ClipboardFormat::new("Empty", String::new()),
            ClipboardFormat::new("Time", "$uploadtime ms"),
            ClipboardFormat::new("Literal", "%n %i"),
            ClipboardFormat::new("Count", "%i"),
        ];
        let items = formats(&t, Some(1234), &custom, false);
        let custom: Vec<String> = shape(&items).into_iter().filter(|s| s.starts_with("Custom|")).collect();
        assert_eq!(
            custom,
            vec![
                "Custom|Markdown|[shot.png](https://h/x.png)".to_string(),
                // An empty format gives no row.
                "Custom|Time|1234 ms".into(),
                // `Default` parser: `%n` stays; `%i` counts across the window's rows.
                "Custom|Literal|%n 1".into(),
                "Custom|Count|2".into(),
            ]
        );
        // Without an upload time `$uploadtime` stays.
        let items = formats(&t, None, &[ClipboardFormat::new("Time", "$uploadtime")], false);
        assert_eq!(items.last().unwrap().text, "$uploadtime");
    }

    #[test]
    fn file_uris_escape_like_dotnet() {
        assert_eq!(file_uri(Path::new("/home/u/a b#1%.png")), "file:///home/u/a%20b%231%25.png");
        assert_eq!(file_uri(Path::new("/home/u/ä.png")), "file:///home/u/%C3%A4.png");
        // What .NET 10's `Uri` gives for the same names.
        assert_eq!(file_uri(Path::new("/c#1%2[3]{4}^5`6;7=8@9!0~&+,$'()ä€.png")), "file:///c%231%252[3]%7B4%7D%5E5%606;7=8@9!0~&+,$'()%C3%A4%E2%82%AC.png");
        if std::path::MAIN_SEPARATOR == '\\' {
            assert_eq!(file_uri(Path::new(r"C:\Shots\a b.png")), "file:///C:/Shots/a%20b.png");
            assert_eq!(file_uri(Path::new(r"\\server\share\x y#.png")), "file://server/share/x%20y%23.png");
        }
    }

    #[test]
    fn title_result_text_and_selection() {
        let t = task("https://h/x.png");
        assert_eq!(title(&t, &|_| false), "ShareX - After upload - shot.png");
        assert_eq!(title(&t, &|_| true), format!("ShareX - After upload - {}", Path::new("/shots/2026/shot.png").display()));
        assert_eq!(result_text(&t), "https://h/x.png");
        assert_eq!(result_text(&task("")), "shot.png");
        let items = formats(&t, None, &[], false);
        assert_eq!(selected_text(&items, Some(2)), Some(items[2].text.as_str()));
        assert_eq!(selected_text(&items, None), Some("https://h/x.png"));
        assert_eq!(selected_text(&items, Some(99)), Some("https://h/x.png"));
        assert_eq!(selected_text(&[], None), None);
    }

    #[test]
    fn the_preview_source() {
        let mut t = task("https://h/x.png");
        assert_eq!(initial_preview(&t, &|_| true), InitialPreview::File(PathBuf::from("/shots/2026/shot.png")));
        assert_eq!(initial_preview(&t, &|_| false), InitialPreview::None);
        assert!(downloads_preview(&t));
        t.image = Some(Arc::new(image::RgbaImage::new(2, 2)));
        assert_eq!(initial_preview(&t, &|_| false), InitialPreview::Captured);
        t.data_kind = DataKind::File;
        assert_eq!(initial_preview(&t, &|_| true), InitialPreview::None);
        assert!(!downloads_preview(&t));
    }

    #[test]
    fn uniform_fits_and_centres_scaling_up_too() {
        let area = Bounds::new(point(px(10.0), px(10.0)), size(px(200.0), px(100.0)));
        let b = uniform(area, 20.0, 20.0);
        assert_eq!((f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height)), (60.0, 10.0, 100.0, 100.0));
        let b = uniform(area, 400.0, 100.0);
        assert_eq!((f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height)), (10.0, 35.0, 200.0, 50.0));
    }
}
