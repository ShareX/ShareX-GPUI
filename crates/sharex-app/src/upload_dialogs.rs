//! The upload dialogs: Shorten URL (`ShortenURLWindow`), URL upload (`URLUploadWindow`), Text upload
//! (`TextUploadWindow`) and the clipboard content viewer (`ClipboardUploadWindow`). They share one layout: a
//! toolbar-colored header with an icon tile, a card holding the input or preview, and Cancel and the action button.

use crate::migration_report::{card, close};
use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::image_preview::{image_preview, PreviewImage};
use crate::state::AppState;
use gpui::component::Sizable as _;
use gpui::component::input::{InputEvent, InputState, Position, RopeExt, Textarea, TextareaState};
use gpui::{
    div, prelude::FluentBuilder, px, AnyElement, App, AppContext, Context, Entity, FocusHandle, FontWeight, Global,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Window, WindowHandle,
};
use sharex_core::settings::TaskSettings;
use sharex_icons::app as i;
use sharex_l10n::{helpers as h, main as m, tr, uploaders as u};
use sharex_theme::{Palette, Rgba8};
use sharex_ui::controls::{text_button_frame, ButtonContent};
use sharex_ui::fields::{input, watermark};
use sharex_ui::form::check_box;
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::{accent_gradient, content_text, hsla, icon, Theme};
use sharex_uploaders::config::YouTubeVideoPrivacy;
use sharex_uploaders::{EmailPromptResult, InstancePickerOption, InstancePickerPrompt, Interaction, YouTubeVideoOptions};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    ShortenUrl,
    UploadUrl,
    Text,
    Clipboard,
}

/// What the clipboard held when the content viewer opened (`ClipboardUploadWindow.LoadClipboardContent`).
enum ClipboardContent {
    Image(PreviewImage),
    Text(String),
    Files(Vec<PathBuf>),
    Empty,
}

struct UploadDialog {
    kind: Kind,
    task: TaskSettings,
    /// The URL text box.
    url: Option<Entity<InputState>>,
    /// The text to upload, or the clipboard text preview.
    text: Option<Entity<TextareaState>>,
    clipboard: ClipboardContent,
    show_dont_show_again: bool,
    dont_show_again: bool,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    /// The Actions toolbar's job, which lasts until the dialog closes (`await ShowAsync()`).
    _done: Option<crate::jobs::JobDone>,
    /// Takes the text instead of the dialog uploading it ([`ask_upload_text`]).
    answer: Option<TextAnswer>,
}

type TextAnswer = Box<dyn FnOnce(Option<String>, &mut App)>;

/// The open clipboard content viewer; showing it again activates it (`ClipboardUploadWindowIntegration`).
#[derive(Default)]
struct ClipboardWindow(Option<WindowHandle<UploadDialog>>);
impl Global for ClipboardWindow {}

/// `UploadManager.ShowShortenURLDialog`: the URL to shorten, filled in from the clipboard when it holds one.
pub fn show_shorten_url(task: TaskSettings, cx: &mut App) {
    open(Kind::ShortenUrl, task, false, None, cx);
}

/// `UploadManager.UploadURL`: a URL to download and upload, filled in from the clipboard when it holds one.
pub fn show_url_upload(task: TaskSettings, cx: &mut App) {
    open(Kind::UploadUrl, task, false, None, cx);
}

/// `UploadManager.ShowTextUploadDialog`: text to upload, filled in with the clipboard text.
pub fn show_text_upload(task: TaskSettings, cx: &mut App) {
    open(Kind::Text, task, false, None, cx);
}

/// `TextUploadWindow.ShowAsync(content)`: the Text upload dialog holding `content`, for a caller that uploads the text
/// itself. `done` gets the text on Upload, and `None` on Cancel or closing the dialog.
pub fn ask_upload_text(content: String, done: impl FnOnce(Option<String>, &mut App) + 'static, cx: &mut App) {
    let task = AppState::get(cx).default_task_settings();
    open_asking(Kind::Text, task, false, None, Some((content, Box::new(done))), cx);
}

/// The Shorten URL, URL upload or Text upload dialog for `job`, holding `done` until it closes, however it closes.
pub fn show_for_job(job: sharex_core::HotkeyType, task: TaskSettings, done: crate::jobs::JobDone, cx: &mut App) {
    use sharex_core::HotkeyType as H;
    let kind = match job {
        H::ShortenURL => Kind::ShortenUrl,
        H::UploadURL => Kind::UploadUrl,
        H::UploadText => Kind::Text,
        _ => return,
    };
    open(kind, task, false, Some(done), cx);
}

/// `UploadManager.ClipboardUploadWithContentViewer`: a preview of the clipboard before uploading it.
pub fn show_clipboard_upload(task: TaskSettings, cx: &mut App) {
    open(Kind::Clipboard, task, false, None, cx);
}

/// `UploadManager.ClipboardUploadMainWindow`: the content viewer while `ShowClipboardContentViewer` is on (with
/// "Don't show this window again"), otherwise the clipboard is uploaded directly.
pub fn clipboard_upload_main_window(task: TaskSettings, cx: &mut App) {
    if AppState::get(cx).config.show_clipboard_content_viewer {
        open(Kind::Clipboard, task, true, None, cx);
    } else {
        crate::upload_jobs::clipboard_upload(task, cx);
    }
}

/// What the Shorten URL, URL upload and Text upload dialogs run when their action button is used.
#[derive(Debug, PartialEq, Eq)]
enum Submission {
    /// `UploadManager.ShortenURL`.
    Shorten(String),
    /// `UploadManager.DownloadAndUploadFile`.
    DownloadAndUpload(String),
    /// `UploadManager.UploadText(content, taskSettings)`.
    UploadText(String),
}

/// The URL the URL dialogs start with: the clipboard text, trimmed, when `URLHelpers.IsValidURL` accepts it.
fn initial_url(clipboard: Option<&str>) -> Option<String> {
    clipboard.map(str::trim).filter(|t| crate::upload_jobs::is_url(t)).map(str::to_string)
}

/// `URLInputValidation.IsSupported` on the trimmed box: whether the action button is enabled.
fn url_is_submittable(input: &str) -> bool {
    crate::upload_jobs::is_supported_url(input.trim())
}

/// The validation message shows for a non-empty, unsupported URL.
fn url_shows_validation(input: &str) -> bool {
    let t = input.trim();
    !t.is_empty() && !crate::upload_jobs::is_supported_url(t)
}

/// What a dialog submits, or `None` when nothing is run (an invalid URL, empty text). The URL is trimmed; the text
/// is kept as typed, as `OnUploadClick` does, and only empty text is dropped (`!string.IsNullOrEmpty`). Text from
/// the dialog skips `TextCustom` (`UploadText(content, taskSettings)` leaves `allowCustomText` false).
fn submission(kind: Kind, input: &str) -> Option<Submission> {
    match kind {
        Kind::ShortenUrl => url_is_submittable(input).then(|| Submission::Shorten(input.trim().to_string())),
        Kind::UploadUrl => url_is_submittable(input).then(|| Submission::DownloadAndUpload(input.trim().to_string())),
        Kind::Text => (!input.is_empty()).then(|| Submission::UploadText(input.to_string())),
        Kind::Clipboard => None,
    }
}

fn run_submission(s: Submission, task: TaskSettings, cx: &mut App) {
    match s {
        Submission::Shorten(url) => crate::upload_jobs::shorten_url(url, task, cx),
        Submission::DownloadAndUpload(url) => crate::upload_jobs::download_and_upload_file(url, task, cx),
        Submission::UploadText(text) => crate::upload_jobs::upload_text(text, task, false, cx),
    }
}

fn title(kind: Kind) -> String {
    match kind {
        Kind::ShortenUrl => tr(m::ShortenURLWindow_Title).to_string(),
        Kind::UploadUrl => tr(m::URLUploadWindow_Title).to_string(),
        Kind::Text => tr(u::TextUploadWindow_ShareX_Text_upload).to_string(),
        Kind::Clipboard => format!("ShareX - {}", tr(m::ClipboardUploadWindow_ClipboardUpload)),
    }
}

fn clipboard_text() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok().filter(|t| !t.is_empty())
}

fn read_clipboard() -> ClipboardContent {
    let Ok(mut clipboard) = arboard::Clipboard::new() else { return ClipboardContent::Empty };
    if let Ok(data) = clipboard.get_image() {
        if let Some(image) = image::RgbaImage::from_raw(data.width as u32, data.height as u32, data.bytes.into_owned()) {
            return ClipboardContent::Image(PreviewImage::new(Arc::new(image)));
        }
    }
    if let Some(text) = clipboard_text() {
        return ClipboardContent::Text(text);
    }
    match clipboard.get().file_list() {
        Ok(files) if !files.is_empty() => ClipboardContent::Files(files),
        _ => ClipboardContent::Empty,
    }
}

fn open(kind: Kind, task: TaskSettings, show_dont_show_again: bool, done: Option<crate::jobs::JobDone>, cx: &mut App) {
    open_asking(kind, task, show_dont_show_again, done, None, cx);
}

/// [`open`], with `ask`: the text a Text dialog starts with and who takes it back.
fn open_asking(kind: Kind, task: TaskSettings, show_dont_show_again: bool, done: Option<crate::jobs::JobDone>, ask: Option<(String, TextAnswer)>, cx: &mut App) {
    if kind == Kind::Clipboard {
        if let Some(handle) = cx.default_global::<ClipboardWindow>().0 {
            if handle.update(cx, |_, w, _| w.activate_window()).is_ok() {
                return;
            }
        }
    }
    // The content viewer exists once: a request while it is opening brings it forward once it is open.
    let opening = if kind == Kind::Clipboard {
        let Some(opening) = sharex_ui::single_window::begin("clipboard upload dialog", cx) else { return };
        Some(opening)
    } else {
        None
    };
    // Width, initial height and whether the window can be resized (`SizeToContent="Height"` for the URL windows).
    let (width, height, resizable) = match kind {
        Kind::ShortenUrl => (620.0, 231.0, false),
        Kind::UploadUrl => (620.0, 237.0, false),
        Kind::Text => (680.0, 560.0, true),
        Kind::Clipboard => (620.0, 500.0, true),
    };
    let bounds = sharex_ui::window_place::centered(None, gpui::size(px(width), px(height)), cx);
    let title = SharedString::from(title(kind));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(gpui::size(px(480.0), px(if resizable { 380.0 } else { 100.0 }))),
        is_resizable: resizable,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let result = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        // Kept as the window opens, so that a second request finds it.
        if kind == Kind::Clipboard {
            cx.set_global(ClipboardWindow(window.window_handle().downcast::<UploadDialog>()));
        }
        let (content, answer) = ask.unzip();
        cx.new(|cx| {
            // However the window closes without Upload, the caller hears of it.
            if answer.is_some() {
                cx.on_release(|this: &mut UploadDialog, cx: &mut App| {
                    if let Some(answer) = this.answer.take() {
                        answer(None, cx);
                    }
                })
                .detach();
            }
            UploadDialog { _done: done, answer, ..UploadDialog::new(kind, task, show_dont_show_again, content, window, cx) }
        })
    });
    match opening {
        Some(opening) => opening.detached(result, "upload dialog", cx),
        None => sharex_ui::open_detached(result, "upload dialog", cx),
    }
}

impl UploadDialog {
    fn new(kind: Kind, task: TaskSettings, show_dont_show_again: bool, content: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subs = Vec::new();
        let mut url = None;
        let mut text = None;
        let mut clipboard = ClipboardContent::Empty;
        match kind {
            Kind::ShortenUrl | Kind::UploadUrl => {
                // `URLHelpers.IsValidURL` decides whether the clipboard text is taken.
                let initial = initial_url(clipboard_text().as_deref());
                let state = cx.new(|cx| InputState::new(window, cx).default_value(initial.clone().unwrap_or_default()));
                subs.push(cx.subscribe_in(&state, window, |this: &mut Self, _, e: &InputEvent, window, cx| match e {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => this.submit(window, cx),
                    _ => {}
                }));
                let s = state.clone();
                let select = initial.is_some();
                window.on_next_frame(move |window, cx| {
                    s.update(cx, |s, cx| {
                        s.focus(window, cx);
                        if select {
                            s.select_all(window, cx);
                        }
                    });
                });
                url = Some(state);
            }
            Kind::Text => {
                // The caller's text, else the clipboard's.
                let initial = content.filter(|c| !c.is_empty()).or_else(clipboard_text);
                let state = cx.new(|cx| sharex_ui::scroll_bar::text_area(TextareaState::new(window, cx).soft_wrap(false).default_value(initial.clone().unwrap_or_default())));
                subs.push(cx.subscribe(&state, |_: &mut Self, _, e: &InputEvent, cx| {
                    if matches!(e, InputEvent::Change) {
                        cx.notify();
                    }
                }));
                let s = state.clone();
                let select = initial.is_some();
                window.on_next_frame(move |window, cx| {
                    s.update(cx, |s, cx| {
                        s.focus(window, cx);
                        if select {
                            s.select_all(window, cx);
                        }
                    });
                });
                text = Some(state);
            }
            Kind::Clipboard => {
                clipboard = read_clipboard();
                if let ClipboardContent::Text(t) = &clipboard {
                    let value = t.clone();
                    text = Some(cx.new(|cx| sharex_ui::scroll_bar::text_area(TextareaState::new(window, cx).soft_wrap(false).default_value(value))));
                }
            }
        }
        if kind == Kind::Clipboard {
            // However the window closes: forget it, and apply "Don't show this window again".
            cx.on_release(|this: &mut Self, cx: &mut App| {
                cx.set_global(ClipboardWindow(None));
                if this.show_dont_show_again {
                    AppState::get_mut(cx).config.show_clipboard_content_viewer = !this.dont_show_again;
                }
            })
            .detach();
        }
        let focus = cx.focus_handle();
        if kind == Kind::Clipboard {
            window.focus(&focus, cx);
        }
        Self { kind, task, url, text, clipboard, show_dont_show_again, dont_show_again: false, focus, _subs: subs, _done: None, answer: None }
    }

    fn url_value(&self, cx: &App) -> String {
        self.url.as_ref().map(|s| s.read(cx).value().trim().to_string()).unwrap_or_default()
    }

    fn can_submit(&self, cx: &App) -> bool {
        match self.kind {
            Kind::ShortenUrl | Kind::UploadUrl => url_is_submittable(&self.url_value(cx)),
            Kind::Text => true,
            Kind::Clipboard => !matches!(self.clipboard, ClipboardContent::Empty),
        }
    }

    /// The action button: runs the upload with the entered content and closes the window.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_submit(cx) {
            return;
        }
        let task = self.task.clone();
        match self.kind {
            Kind::ShortenUrl | Kind::UploadUrl => {
                if let Some(sub) = submission(self.kind, &self.url_value(cx)) {
                    cx.defer(move |cx| run_submission(sub, task, cx));
                }
            }
            Kind::Text => {
                let content = self.text.as_ref().map(|s| s.read(cx).value().to_string()).unwrap_or_default();
                if let Some(answer) = self.answer.take() {
                    cx.defer(move |cx| answer(Some(content), cx));
                } else if let Some(sub) = submission(Kind::Text, &content) {
                    cx.defer(move |cx| run_submission(sub, task, cx));
                }
            }
            Kind::Clipboard => match std::mem::replace(&mut self.clipboard, ClipboardContent::Empty) {
                ClipboardContent::Image(image) => cx.defer(move |cx| crate::upload_jobs::process_image_upload(Arc::unwrap_or_clone(image.into_source()), task, cx)),
                ClipboardContent::Text(text) => cx.defer(move |cx| crate::upload_jobs::process_text_upload(text, task, cx)),
                ClipboardContent::Files(files) => cx.defer(move |cx| crate::upload_jobs::upload_files(files, task, cx)),
                ClipboardContent::Empty => {}
            },
        }
        close(window, cx);
    }

    fn header(&self, p: &Palette, cx: &App) -> impl IntoElement {
        let line_height = Theme::get(cx).line_height;
        let (icon_key, heading, subtitle): (&str, &str, Option<SharedString>) = match self.kind {
            Kind::ShortenUrl => (i::SHORT_LINK, tr(m::ShortenURLWindow_Heading), None),
            Kind::UploadUrl => (i::LINK, tr(m::URLUploadWindow_Heading), Some(tr(m::URLUploadWindow_Prompt).into())),
            Kind::Text => (i::FILE_TEXT, tr(u::TextUploadWindow_Text_upload), Some(tr(u::TextUploadWindow_Enter_or_paste_the_text_you_want_to_upload).into())),
            Kind::Clipboard => (i::CLIPBOARD, tr(m::ClipboardUploadWindow_ClipboardUpload), Some(self.clipboard_summary(cx).into())),
        };
        let (subtitle_gap, text_height) = header_text_stack(subtitle.is_some(), line_height, sharex_ui::border::scale());
        div()
            .flex_none()
            .bg(hsla(p.background_toolbar))
            .px(px(18.0))
            .py(px(12.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(div().size(px(40.0)).flex_none().rounded(px(6.0)).bg(hsla(p.background_panel)).flex().items_center().justify_center().child(icon(icon_key, 20.0, p.accent_icon)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(text_height))
                    .flex()
                    .flex_col()
                    .child(div().h(line_box(19.0, line_height)).pt(px(1.0)).text_size(px(19.0)).text_color(hsla(p.accent_text)).child(heading))
                    .children(subtitle.map(|s| div().mt(px(subtitle_gap)).h(line_box(13.0, line_height)).text_color(hsla(p.text_secondary)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(s))),
            )
    }

    fn clipboard_summary(&self, _cx: &App) -> String {
        match &self.clipboard {
            ClipboardContent::Image(image) => {
                let (w, h) = image.source().dimensions();
                tr(m::ClipboardUploadWindow_ImageSummary).replace("{0}", &w.to_string()).replace("{1}", &h.to_string())
            }
            ClipboardContent::Text(text) => tr(m::ClipboardUploadWindow_TextSummary).replace("{0}", &text.encode_utf16().count().to_string()),
            ClipboardContent::Files(files) => tr(m::ClipboardUploadWindow_FileSummary).replace("{0}", &files.len().to_string()),
            ClipboardContent::Empty => tr(m::ClipboardUploadWindow_Empty).to_string(),
        }
    }

    /// `Border.input-card` with the URL text box and its validation message.
    fn url_card(&self, p: &Palette, cx: &App) -> AnyElement {
        let Some(state) = &self.url else { return div().into_any_element() };
        let value = self.url_value(cx);
        let invalid = url_shows_validation(&value);
        let (label, validation, placeholder) = if self.kind == Kind::ShortenUrl {
            (tr(m::ShortenURLWindow_URL), tr(m::ShortenURLWindow_Validation), "https://example.com/long-url")
        } else {
            (tr(m::URLUploadWindow_URL), tr(m::URLUploadWindow_Validation), "https://example.com/file")
        };
        let hover = hsla(p.control_background_hover);
        let line_height = Theme::get(cx).line_height;
        // `Border.input-card` (padding 12, border 1) around a `StackPanel Spacing="6"`: the label, the 32px text box and
        // the validation line, placed and sized as Avalonia rounds them (#1087).
        let scale = sharex_ui::border::scale();
        let mut rows = vec![line_box_at(13.0, line_height, scale), sharex_ui::layout_round::round_up(32.0, scale)];
        if invalid {
            rows.push(line_box_at(12.0, line_height, scale));
        }
        let (gaps, extent) = sharex_ui::layout_round::stack(&rows, 6.0, scale);
        let gap = |i: usize| px(gaps.get(i).copied().unwrap_or(0.0));
        let (top, bottom) = card_margins(header_height(self.kind == Kind::UploadUrl, line_height, scale), scale);
        let frame = 2.0 * (sharex_ui::layout_round::round(12.0, scale) + sharex_ui::border::width_at(1.0, scale));
        card(p)
            .mt(px(top))
            .mb(px(bottom))
            .h(px(extent + frame))
            .p(px(12.0))
            .flex()
            .flex_col()
            .child(div().h(line_box(13.0, line_height)).child(label))
            .child(
                content_text(div())
                    .mt(gap(0))
                    .h(px(32.0))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .rounded(px(4.0))
                    .scaled_border(1.0)
                    .border_color(hsla(p.border))
                    .bg(hsla(p.control_background))
                    .hover(move |s| s.bg(hover))
                    .font_weight(FontWeight::NORMAL)
                    .child(sharex_ui::text_menu::frame(true))
                    .child(sharex_ui::form::focused_text_box(&gpui::Focusable::focus_handle(state, cx), true, p))
                    .child(div().flex_1().relative().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(input(state), label), state)).children(watermark(state, placeholder, 0.0, cx))),
            )
            .when(invalid, |d| d.child(div().mt(gap(1)).h(line_box(12.0, line_height)).text_size(px(12.0)).font_weight(FontWeight::NORMAL).text_color(hsla(error_text(p))).child(validation)))
            .into_any_element()
    }

    /// The text box filling `Border.editor-card` (`TextBox` padding 12, its template border inside the card's).
    fn text_card(&self, readonly: bool, p: &Palette, cx: &App) -> AnyElement {
        let Some(state) = &self.text else { return div().into_any_element() };
        // Named after the heading above it, as the Error window's text is (D034).
        let name = match self.kind {
            Kind::Clipboard => tr(m::ClipboardUploadWindow_ClipboardUpload),
            _ => tr(u::TextUploadWindow_Text_upload),
        };
        let hover = hsla(p.control_background_hover);
        card(p)
            .flex_1()
            .min_h_0()
            .flex()
            .child(
                // The `TextBox`'s own `Background="Transparent"` and `BorderThickness="0"` outrank ShareX's untriggered
                // `PART_BorderElement` style (a template binding beats a style setter), so at rest the box shows the
                // card through it with no border. Only ShareX's `:pointerover` fill and Fluent's `:focus` border
                // (`TextControlBorderThemeThicknessFocused`, a triggered style) apply. The frame keeps a transparent
                // 1px border, which the focused look grows over as on every text box.
                content_text(div())
                    .flex_1()
                    .min_w_0()
                    .rounded(px(4.0))
                    .scaled_border(1.0)
                    .border_color(gpui::transparent_black())
                    .hover(move |s| s.bg(hover))
                    .child(sharex_ui::text_menu::frame(true))
                    .child(sharex_ui::form::focused_text_box(&gpui::Focusable::focus_handle(state, cx), true, p))
                    // `TextBox` padding 12 with no border, less the transparent border and the textarea's own editor
                    // padding of 10,8.
                    .px(px(1.0))
                    .py(px(3.0))
                    .font_weight(FontWeight::NORMAL)
                    .child(sharex_ui::text_area::clipped(gpui::component::Size::Medium, sharex_ui::text_menu::textarea(Textarea::new(state).appearance(false).aria_label(name).readonly(readonly).h_full(), state))),
            )
            .into_any_element()
    }

    /// `Border.preview-card`: the image on a checkered surface, the text, the file list or the empty message.
    fn clipboard_card(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let files_scroll = sharex_ui::focus::keyed_scroll("clipboard-files", window, cx);
        match &self.clipboard {
            // `OnImagePreviewPressed`; the image's size is in the heading, so no badge.
            ClipboardContent::Image(image) => card(p).flex_1().min_h_0().child(image_preview("clipboard-image", image, p).size_badge(false)).into_any_element(),
            ClipboardContent::Text(_) => self.text_card(true, p, cx),
            ClipboardContent::Files(files) => card(p)
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("clipboard-files")
                        .size_full()
                        .p(px(6.0))
                        .overflow_y_scroll()
                        .track_scroll(&files_scroll)
                        .font_weight(FontWeight::NORMAL)
                        .children(files.iter().map(|f| div().px(px(12.0)).py(px(9.0)).whitespace_nowrap().overflow_hidden().text_ellipsis().child(f.to_string_lossy().into_owned())))
                        .vertical_scroll_bar(&files_scroll, cx),
                )
                .into_any_element(),
            ClipboardContent::Empty => card(p)
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .p(px(24.0))
                .child(div().text_center().text_color(hsla(p.text_secondary)).child(sharex_ui::line_text::wrapping(tr(m::ClipboardUploadWindow_Empty))))
                .into_any_element(),
        }
    }

    fn footer(&self, p: &Palette, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (cancel, action, min_width) = match self.kind {
            Kind::ShortenUrl => (tr(m::ShortenURLWindow_Cancel), tr(m::ShortenURLWindow_Shorten), 96.0),
            Kind::UploadUrl => (tr(m::URLUploadWindow_Cancel), tr(m::URLUploadWindow_Upload), 96.0),
            Kind::Text => (tr(u::TextUploadWindow_Cancel), tr(u::TextUploadWindow_Upload), 96.0),
            Kind::Clipboard => (tr(m::ClipboardUploadWindow_Cancel), tr(m::ClipboardUploadWindow_Upload), 92.0),
        };
        let enabled = self.can_submit(cx);
        let left: Option<AnyElement> = match self.kind {
            Kind::Text => {
                let length = self.text.as_ref().map(|s| s.read(cx).value().encode_utf16().count()).unwrap_or(0);
                let format = if length == 1 { tr(u::TextUploadWindow_Character_count_singular) } else { tr(u::TextUploadWindow_Character_count_plural) };
                let count = format.replace("{0:N0}", &sharex_core::locale::number(length as i64));
                Some(div().text_color(hsla(p.text_secondary)).child(count).into_any_element())
            }
            Kind::Clipboard if self.show_dont_show_again => {
                let entity = cx.entity().downgrade();
                Some(
                    check_box("dont-show-again", tr(m::ClipboardUploadWindow_DontShowAgain), self.dont_show_again, true, p, move |checked, _, cx| {
                        let _ = entity.update(cx, |v, cx| {
                            v.dont_show_again = checked;
                            cx.notify();
                        });
                    })
                    .font_weight(FontWeight::NORMAL)
                    .into_any_element(),
                )
            }
            _ => None,
        };
        // The buttons are a `StackPanel Spacing="7"` aligned right: Avalonia rounds the second button's offset and the
        // panel's width as a whole, so at 150% two 96px buttons are 144 + 10 + 144 in a 299 pixel panel (#1087).
        let scale = window.scale_factor();
        let widths = [button_width(cancel, min_width, scale, window), button_width(action, min_width, scale, window)];
        let (gaps, extent) = sharex_ui::layout_round::stack(&widths, 7.0, scale);
        let gap = gaps.first().copied().unwrap_or(7.0);
        let trailing = (extent - widths[0] - gap - widths[1]).max(0.0);
        div()
            .flex_none()
            .pl(px(sharex_ui::layout_round::round(18.0, scale)))
            .pr(px(sharex_ui::layout_round::round(18.0, scale) + trailing))
            .pb(px(sharex_ui::layout_round::round(18.0, scale)))
            .flex()
            .items_center()
            .child(div().flex_1().min_w_0().mr(px(gap)).flex().children(left))
            .child(content_text(dialog_button("cancel", cancel, min_width, false, true, p)).on_click(|_, window, cx| close(window, cx)))
            .child(content_text(dialog_button("action", action, min_width, true, enabled, p)).ml(px(gap)).when(enabled, |b| b.on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))))
    }
}

/// A [`dialog_button`]'s width as Avalonia measures it: its text in Inter 13 with the padding of 14 and the 1px border on
/// each side, at least `min_width`, rounded up to device pixels.
fn button_width(label: &str, min_width: f32, scale: f32, window: &Window) -> f32 {
    let font = gpui::Font { weight: FontWeight::NORMAL, ..sharex_ui::fonts::font(sharex_ui::fonts::INTER) };
    let run = gpui::TextRun { len: label.len(), font, color: gpui::black(), background_color: None, underline: None, strikethrough: None };
    let text = sharex_ui::layout_round::round_up(f32::from(window.text_system().layout_line(label, px(13.0), &[run], None).width), scale);
    let frame = 2.0 * (sharex_ui::layout_round::round(14.0, scale) + sharex_ui::border::width_at(1.0, scale));
    (text + frame).max(sharex_ui::layout_round::round_up(min_width, scale))
}

/// The height of a one-line `TextBlock`: Avalonia rounds the line height up to whole device pixels, at the scale of the
/// window being drawn.
fn line_box(font_size: f32, line_height: f32) -> gpui::Pixels {
    px(line_box_at(font_size, line_height, sharex_ui::border::scale()))
}

fn line_box_at(font_size: f32, line_height: f32, scale: f32) -> f32 {
    sharex_ui::layout_round::round_up(font_size * line_height, scale)
}

/// The header's `StackPanel Spacing="2"`: the heading (19px) and, where there is one, the subtitle (13px). Returns the
/// gap before the subtitle and the panel's height, which Avalonia rounds as a whole (#1087).
fn header_text_stack(subtitle: bool, line_height: f32, scale: f32) -> (f32, f32) {
    let heading = line_box_at(19.0, line_height, scale);
    let rows = if subtitle { vec![heading, line_box_at(13.0, line_height, scale)] } else { vec![heading] };
    let (gaps, extent) = sharex_ui::layout_round::stack(&rows, 2.0, scale);
    (gaps.first().copied().unwrap_or(0.0), extent)
}

/// The header's height: `Padding="18,12"` around the 40px icon and the text panel, whichever is taller.
fn header_height(subtitle: bool, line_height: f32, scale: f32) -> f32 {
    use sharex_ui::layout_round::{round, round_up};
    2.0 * round(12.0, scale) + round_up(40.0, scale).max(header_text_stack(subtitle, line_height, scale).1)
}

/// The card's `Margin="18,14"` under a header `header` high: Avalonia measures the row with the margins rounded on
/// their own, then places the card at the row's start plus the margin, rounded; the bottom margin is what the row has
/// left. Returns the top and bottom margins (#1087).
fn card_margins(header: f32, scale: f32) -> (f32, f32) {
    let top = sharex_ui::layout_round::margin_at(header, 14.0, scale);
    (top, 2.0 * sharex_ui::layout_round::round(14.0, scale) - top)
}

/// `SystemControlErrorTextForegroundBrush` of the Fluent theme.
fn error_text(p: &Palette) -> Rgba8 {
    if p.is_dark() { Rgba8::rgb(0xFF99A4) } else { Rgba8::rgb(0xC50500) }
}

/// What Enter does when it reaches the prompt window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EnterAction {
    Submit,
    NewLine,
    None,
}

/// Enter in a prompt, as C#'s default button and `TextBox` take it. Without a multi-line box Enter is the default
/// button's (OK, Close). With one (Email, YouTube) a plain Enter has already been taken: a single-line box submits
/// through its own `PressEnter`, the multi-line one inserts a line break. Ctrl+Enter, which GPUI Kit's text area passes
/// on as a submit without inserting anything, is still a line break in the multi-line box (Avalonia's `TextBox` inserts
/// one for Return with any modifier) and the default button elsewhere.
fn enter_action(has_multi_line_box: bool, multi_line_focused: bool, control: bool) -> EnterAction {
    match (has_multi_line_box, multi_line_focused, control) {
        (false, _, _) => EnterAction::Submit,
        (true, true, true) => EnterAction::NewLine,
        (true, false, true) => EnterAction::Submit,
        (true, _, false) => EnterAction::None,
    }
}

/// The rows of a `Grid` with `RowDefinitions="*,Auto"` and `RowSpacing` `spacing`, arranged `available` high, its
/// `Auto` row `auto` high (a whole number of device pixels), as Avalonia 12 lays them out with layout rounding
/// (`Grid.SetFinalSizeMaxDiscrepancy`, then `Layoutable.ArrangeCore`): the star row's height, and the gap to the `Auto`
/// row's origin. When the spacing leaves half a device pixel, the star row rounds (halves to even), comes back a device
/// pixel when the two overshoot, and the `Auto` row's origin rounds on its own: 719 and 13 at 125% in the output box,
/// where an even split would give 720 and 12.
fn star_auto_rows(auto: f32, spacing: f32, available: f32, scale: f32) -> (f32, f32) {
    let s = f64::from(scale);
    let auto = (f64::from(auto) * s).round();
    let spacing = f64::from(spacing) * s;
    let final_size = (f64::from(available) * s).round() - spacing;
    let star = (final_size - auto).max(0.0);
    let mut sizes = [star.round_ties_even(), auto];
    let error = sizes[0] - star;
    let total = sizes[0] + sizes[1];
    if total > final_size + 1e-6 && error > 0.0 {
        // Over: the track rounded up the most gives a device pixel back (the `Auto` one never goes under its content).
        sizes[0] -= 1.0;
    } else if total < final_size - 1e-6 {
        // Under, which only the star row rounding down leaves: it takes the device pixel back.
        sizes[0] += 1.0;
    }
    let origin = (sizes[0] + spacing).round_ties_even();
    ((sizes[0] / s) as f32, ((origin - sizes[0]) / s) as f32)
}

/// The line pitch of the Email message and YouTube description boxes: Inter 13's own line spacing, which Avalonia
/// keeps unrounded in a multi-line `TextBox` (15.73, where the textarea's default would be taller and push the text
/// down).
fn multi_line_height() -> f32 {
    13.0 * sharex_ui::fonts::INTER_LINE_HEIGHT
}

/// A `TextBlock.field-label`: secondary text in the window's SemiBold, 5 above its field, its line rounded up as
/// Avalonia rounds a `TextBlock` (18 at 100%).
fn field_label(text: &'static str, p: &Palette) -> gpui::Div {
    div().flex_none().h(px(sharex_ui::form::text_block_line_scaled(13.0))).text_color(hsla(p.text_secondary)).child(text)
}

/// `Button.compact`: at least `min_width` wide, padding 14,5, 40px tall like ShareX's buttons; the primary one is
/// filled with the accent.
fn dialog_button(id: &'static str, label: &'static str, min_width: f32, primary: bool, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    // `Button.primary`: the accent with `Accent.Border`; disabled, the normal control background at 35% with the accent
    // foreground and border kept. The other buttons hold a string.
    let content = if primary { ButtonContent::Primary } else { ButtonContent::Text };
    // Named after its text.
    sharex_ui::a11y::name(text_button_frame(id, content, enabled, p), label)
        .min_w(px(min_width))
        .h(px(40.0))
        .px(px(sharex_ui::layout_round::round(14.0, sharex_ui::border::scale())))
        .flex()
        .items_center()
        .justify_center()
        .font_weight(FontWeight::NORMAL)
        .child(label)
}

impl Render for UploadDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx);
        let (p, font_family, line_height) = (theme.palette.clone(), theme.font_family, theme.line_height);
        let body = match self.kind {
            Kind::ShortenUrl | Kind::UploadUrl => self.url_card(&p, cx),
            Kind::Text => self.text_card(false, &p, cx),
            Kind::Clipboard => self.clipboard_card(&p, window, cx),
        };
        let fits_content = matches!(self.kind, Kind::ShortenUrl | Kind::UploadUrl);
        let content = div()
            .relative()
            .flex()
            .flex_col()
            .when(!fits_content, |d| d.size_full())
            .child(self.header(&p, cx))
            .child(body)
            .child(self.footer(&p, window, cx))
            .when(fits_content, |d| d.child(sharex_ui::dialog::size_to_content()));
        div()
            .id("upload-dialog")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .text_font(font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| match e.keystroke.key.as_str() {
                "escape" => close(window, cx),
                // `IsDefault` on the action button (the text upload window has none: Enter is a new line).
                "enter" if this.kind == Kind::Clipboard => this.submit(window, cx),
                _ => {}
            }))
            .child(content)
    }
}

/// `InputBoxWindowIntegration.Show(title, inputText, okText, cancelText)` from the UI thread: the input box, then
/// `done` with the text on OK, or `None` on Cancel, on closing it, or when it could not open.
pub fn show_input_box(title: &str, default: &str, ok_text: &'static str, cancel_text: &'static str, done: impl FnOnce(Option<String>, &mut App) + 'static, cx: &mut App) {
    let (reply, answer) = mpsc::sync_channel(1);
    let buttons = Some((ok_text, cancel_text));
    open_prompt(PromptRequest::InputBox { title: title.to_string(), default: default.to_string(), buttons, reply }, cx);
    let wait = cx.background_executor().spawn(async move { answer.recv() });
    cx.spawn(async move |cx| {
        let value = match wait.await {
            Ok(PromptOutcome::Resolved(value)) => value,
            Ok(PromptOutcome::Unavailable) | Err(_) => None,
        };
        cx.update(|cx| done(value, cx));
    })
    .detach();
}

/// Result of a prompt request handled by the foreground UI.
#[derive(Clone, Debug, PartialEq, Eq)]
enum PromptOutcome<T> {
    /// The dialog was shown and resolved by the user (`Some(...)` on OK/submit, `None` on Cancel/close).
    Resolved(T),
    /// A dialog window could not be opened (for example in a headless environment).
    Unavailable,
}

enum PromptRequest {
    InputBox {
        title: String,
        default: String,
        /// The OK and Cancel buttons' text when not OK and Cancel (`InputBoxWindowIntegration.Show(okText, cancelText)`).
        buttons: Option<(&'static str, &'static str)>,
        reply: SyncSender<PromptOutcome<Option<String>>>,
    },
    Select {
        values: Vec<String>,
        reply: SyncSender<PromptOutcome<Option<String>>>,
    },
    OutputBox {
        title: String,
        text: String,
        reply: SyncSender<PromptOutcome<()>>,
    },
    Email {
        to_email: String,
        subject: String,
        body: String,
        reply: SyncSender<PromptOutcome<Option<EmailPromptResult>>>,
    },
    PickInstance {
        prompt: InstancePickerPrompt,
        reply: SyncSender<PromptOutcome<Option<String>>>,
    },
    YouTube {
        options: YouTubeVideoOptions,
        reply: SyncSender<PromptOutcome<Option<YouTubeVideoOptions>>>,
    },
}

/// The visibility list of `YouTubeVideoOptionsWindow` (`GetLocalizedEnumDescriptions<YouTubeVideoPrivacy>`), in the
/// enum's order.
fn youtube_visibility_names() -> Vec<SharedString> {
    YouTubeVideoPrivacy::ALL.iter().map(|v| SharedString::from(sharex_l10n::enum_description("YouTubeVideoPrivacy", v.name(), v.name()))).collect()
}

/// `InputBoxWindow`'s `Width` and `Height`.
const INPUT_BOX_SIZE: (f32, f32) = (520.0, 120.0);
/// `InputBoxWindow`'s `MinWidth`.
const INPUT_BOX_MIN_WIDTH: f32 = 384.0;
/// `InputBoxWindow`'s `MaxWidth`.
const INPUT_BOX_MAX_WIDTH: f32 = 1000.0;

/// `EmailWindow`'s `Width` and `Height`, then `MinWidth` and `MinHeight`.
const EMAIL_SIZE: (f32, f32) = (620.0, 480.0);
const EMAIL_MIN_SIZE: (f32, f32) = (480.0, 360.0);
/// `YouTubeVideoOptionsWindow`'s `Width` and `Height`, then `MinWidth` and `MinHeight`.
const YOUTUBE_SIZE: (f32, f32) = (600.0, 460.0);
const YOUTUBE_MIN_SIZE: (f32, f32) = (500.0, 380.0);
/// `OutputBoxWindow`'s `Width` and `Height`, then `MinWidth` and `MinHeight`.
const OUTPUT_BOX_SIZE: (f32, f32) = (900.0, 650.0);
const OUTPUT_BOX_MIN_SIZE: (f32, f32) = (520.0, 360.0);
/// The `Margin` and `RowSpacing` of the grid of `EmailWindow`, `YouTubeVideoOptionsWindow` and `InputBoxWindow`.
const CARD_GRID: (f32, f32) = (16.0, 12.0);
/// The `Margin` and `RowSpacing` of `OutputBoxWindow`'s grid.
const OUTPUT_GRID: (f32, f32) = (12.0, 10.0);
/// ShareX's `TextBox` and `ComboBox` styles' `MinHeight`.
const TEXT_BOX_HEIGHT: f32 = 40.0;

/// Formats the window title for `InputBoxWindow` (`ShareX - {0}`), using `"Input"` when empty.
fn input_box_display_title(title: &str) -> &str {
    if title.trim().is_empty() { tr(h::InputBoxWindow_Default_title) } else { title }
}

fn input_box_window_title(title: &str) -> String {
    tr(h::InputBoxWindow_Title).replace("{0}", input_box_display_title(title))
}

/// Formats the window title for `OutputBoxWindow` (`ShareX - {0}`), using `"Output"` when empty.
fn output_box_display_title(title: &str) -> &str {
    if title.trim().is_empty() { tr(h::OutputBoxWindow_Default_title) } else { title }
}

fn output_box_window_title(title: &str) -> String {
    tr(h::OutputBoxWindow_Title).replace("{0}", output_box_display_title(title))
}

/// Pure state for an `{inputbox:title|default}` prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
struct InputPromptState {
    title: String,
    default_value: String,
    buttons: Option<(&'static str, &'static str)>,
}

impl InputPromptState {
    fn new(title: &str, default: &str) -> Self {
        Self { title: title.to_string(), default_value: default.to_string(), buttons: None }
    }

    fn display_title(&self) -> &str {
        input_box_display_title(&self.title)
    }

    fn fallback(default: &str) -> Option<String> {
        Some(default.to_string())
    }
}

/// Pure state for a `{select:a|b|c}` prompt (`ParserSelectWindow`): a button per option, and a click on one
/// chooses it.
#[derive(Clone, Debug, PartialEq)]
struct SelectPromptState {
    values: Vec<String>,
    /// Every button is as wide as the widest (`button.Width = maxButtonWidth`), measured when the window opens.
    button_width: f32,
}

impl SelectPromptState {
    /// Filters out empty options, as `ParserSelectWindow` does.
    fn new(values: &[String]) -> Self {
        let values: Vec<String> = values.iter().filter(|v| !v.is_empty()).cloned().collect();
        Self { values, button_width: 0.0 }
    }

    fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// A click (or Enter or Space) on the button at `index` chooses its value (`Select(text)`).
    fn choose(&self, index: usize) -> Option<String> {
        self.values.get(index).cloned()
    }

    /// Closing the window without a click returns `SelectedText`, which starts as the first option.
    fn closed_value(&self) -> Option<String> {
        self.values.first().cloned()
    }

    fn fallback(values: &[String]) -> Option<String> {
        values.iter().find(|v| !v.is_empty()).cloned()
    }
}

/// `ParserSelectWindow.ItemsPerColumn`: the buttons fill columns of ten, left to right.
const SELECT_ITEMS_PER_COLUMN: usize = 10;
/// The global `Button` style's `Height="40"` wins over `Button.parser-option`'s `MinHeight="38"`.
const SELECT_BUTTON_HEIGHT: f32 = 40.0;
/// `Button.parser-option`: `Padding="12,7"`, `FontSize="16"`; the global `Button` style's border is 1.
const SELECT_PADDING_X: f32 = 12.0;
const SELECT_FONT_SIZE: f32 = 16.0;
/// `ColumnsPanel`'s `Spacing="6"` between columns, each column's `Spacing = 6` between buttons, `Margin="8"`.
const SELECT_SPACING: f32 = 6.0;
const SELECT_MARGIN: f32 = 8.0;
/// `MinWidth="200"`, `MinHeight="50"`.
const SELECT_MIN_SIZE: (f32, f32) = (200.0, 50.0);

/// The size of a `ParserSelectWindow` (`SizeToContent="WidthAndHeight"`) and of its buttons.
#[derive(Clone, Copy, Debug, PartialEq)]
struct SelectLayout {
    button_width: f32,
    columns: usize,
    rows: usize,
    width: f32,
    height: f32,
}

/// The layout for options whose text is `text_widths` wide: each button is its text plus padding and border,
/// rounded up (`Math.Ceiling(button.DesiredSize.Width)`), and all take the widest.
fn select_layout(text_widths: &[f32]) -> SelectLayout {
    let count = text_widths.len();
    let columns = count.div_ceil(SELECT_ITEMS_PER_COLUMN);
    let rows = count.min(SELECT_ITEMS_PER_COLUMN);
    let button_width = text_widths.iter().map(|w| (w + 2.0 * (SELECT_PADDING_X + 1.0)).ceil()).fold(0.0, f32::max);
    let span = |n: usize, size: f32| if n == 0 { 0.0 } else { n as f32 * size + (n - 1) as f32 * SELECT_SPACING };
    SelectLayout {
        button_width,
        columns,
        rows,
        width: (2.0 * SELECT_MARGIN + span(columns, button_width)).max(SELECT_MIN_SIZE.0),
        height: (2.0 * SELECT_MARGIN + span(rows, SELECT_BUTTON_HEIGHT)).max(SELECT_MIN_SIZE.1),
    }
}

/// The font of a button's string content, at the option size.
fn select_font() -> gpui::Font {
    gpui::Font { weight: FontWeight::NORMAL, ..sharex_ui::fonts::font(sharex_ui::fonts::INTER) }
}

/// The options' text widths before the window exists, shaped as the window shapes them, to open it centred at the
/// right size; [`PromptDialog::new`] measures them again in the window.
fn select_text_widths_estimate(values: &[String], cx: &App) -> Vec<f32> {
    let shaper = sharex_ui::fonts::Shaper::new(cx);
    let font = select_font();
    values.iter().map(|v| select_text_width(v, |line| shaper.width(line, &font, SELECT_FONT_SIZE))).collect()
}

fn select_text_widths(values: &[String], window: &Window) -> Vec<f32> {
    let measure = |line: &str| {
        let text = SharedString::from(line.to_string());
        let run = gpui::TextRun { len: text.len(), font: select_font(), color: gpui::black(), background_color: None, underline: None, strikethrough: None };
        f32::from(window.text_system().shape_line(text, px(SELECT_FONT_SIZE), &[run], None).width)
    };
    values.iter().map(|v| select_text_width(v, measure)).collect()
}

/// An option's text is as wide as its widest line (a value taken from a response can hold line breaks), measured
/// one line at a time.
fn select_text_width(value: &str, measure: impl Fn(&str) -> f32) -> f32 {
    value.split('\n').map(|line| measure(line.trim_end_matches('\r'))).fold(0.0, f32::max)
}

/// Pure state for the per-upload destination picker (R008 §3.3): the routed instance cannot take the upload, so
/// the user picks a compatible one for this single upload. No row is preselected and no id exists until the user
/// selects one, and there is no fallback: a cancelled or headless picker never sends anywhere.
#[derive(Clone, Debug, PartialEq, Eq)]
struct InstancePickerPromptState {
    file_name: String,
    route_label: String,
    target_name: String,
    reason: String,
    instances: Vec<InstancePickerOption>,
    selected: Option<usize>,
}

impl InstancePickerPromptState {
    fn new(prompt: &InstancePickerPrompt) -> Self {
        Self {
            file_name: prompt.file_name.clone(),
            route_label: prompt.route_label.clone(),
            target_name: prompt.target_name.clone(),
            reason: prompt.reason.clone(),
            instances: prompt.compatible_instances.clone(),
            selected: None,
        }
    }

    fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }

    /// The id of the selected row: `None` while nothing is selected, never a silent default.
    fn selected_id(&self) -> Option<String> {
        self.selected.and_then(|idx| self.instances.get(idx)).map(|instance| instance.id.clone())
    }

    /// Confirming sends to the row the user selected, and to nothing else.
    fn confirm(&self) -> Option<String> {
        self.selected_id()
    }

    /// Cancelling (or closing the window without confirming) never sends to any instance.
    fn cancel(&self) -> Option<String> {
        None
    }

    fn select_index(&mut self, index: usize) {
        if index < self.instances.len() {
            self.selected = Some(index);
        }
    }

    fn move_selection(&mut self, delta: isize) {
        if self.instances.is_empty() {
            return;
        }
        let max = (self.instances.len() - 1) as isize;
        // From no selection either arrow lands on the first row; after that the selection is clamped.
        let next = match self.selected {
            Some(selected) => (selected as isize + delta).clamp(0, max),
            None => 0,
        };
        self.selected = Some(next as usize);
    }
}

/// Custom uploader [`Interaction`] implementation that opens GPUI dialog windows on the foreground thread.
///
/// Calls from a background upload thread block on a oneshot channel while the foreground GPUI loop displays
/// the prompt window. If no foreground loop is running or a window cannot be opened (such as in headless
/// tests), `input_box` falls back to `default` and `select` falls back to the first non-empty option. The
/// per-upload instance picker has no fallback: `pick_instance` returns `None` (nothing is sent) unless the user
/// explicitly confirms one of the offered instances.
pub struct AppInteraction {
    sender: Option<async_channel::Sender<PromptRequest>>,
}

impl AppInteraction {
    /// Creates an [`AppInteraction`] wired to the GPUI foreground loop of `cx`.
    ///
    /// The spawned foreground listener exits automatically once all handles to this `AppInteraction` drop.
    pub fn new(cx: &mut App) -> Self {
        let (tx, rx) = async_channel::unbounded::<PromptRequest>();
        cx.spawn(async move |cx| {
            while let Ok(req) = rx.recv().await {
                cx.update(|cx| open_prompt(req, cx));
            }
        })
        .detach();
        Self { sender: Some(tx) }
    }

    /// Creates a headless [`AppInteraction`] that always resolves via default fallbacks without opening windows.
    pub fn headless() -> Self {
        Self { sender: None }
    }

    #[cfg(test)]
    fn with_sender(sender: async_channel::Sender<PromptRequest>) -> Self {
        Self { sender: Some(sender) }
    }
}

impl Interaction for AppInteraction {
    fn input_box(&self, title: &str, default: &str) -> Option<String> {
        let Some(sender) = &self.sender else {
            return InputPromptState::fallback(default);
        };
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let req = PromptRequest::InputBox { title: title.to_string(), default: default.to_string(), buttons: None, reply: reply_tx };
        if sender.try_send(req).is_err() {
            return InputPromptState::fallback(default);
        }
        match reply_rx.recv() {
            Ok(PromptOutcome::Resolved(value)) => value,
            Ok(PromptOutcome::Unavailable) | Err(_) => InputPromptState::fallback(default),
        }
    }

    fn select(&self, values: &[String]) -> Option<String> {
        let filtered = SelectPromptState::new(values);
        if filtered.is_empty() {
            return None;
        }
        let Some(sender) = &self.sender else {
            return SelectPromptState::fallback(&filtered.values);
        };
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let req = PromptRequest::Select { values: filtered.values.clone(), reply: reply_tx };
        if sender.try_send(req).is_err() {
            return SelectPromptState::fallback(&filtered.values);
        }
        match reply_rx.recv() {
            Ok(PromptOutcome::Resolved(value)) => value,
            Ok(PromptOutcome::Unavailable) | Err(_) => SelectPromptState::fallback(&filtered.values),
        }
    }

    fn output_box(&self, title: &str, text: &str) {
        if text.is_empty() {
            return;
        }
        let Some(sender) = &self.sender else {
            return;
        };
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let req = PromptRequest::OutputBox { title: title.to_string(), text: text.to_string(), reply: reply_tx };
        if sender.try_send(req).is_ok() {
            let _ = reply_rx.recv();
        }
    }

    fn email_dialog(&self, to_email: &str, subject: &str, body: &str) -> Option<EmailPromptResult> {
        let sender = self.sender.as_ref()?;
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let req = PromptRequest::Email {
            to_email: to_email.to_string(),
            subject: subject.to_string(),
            body: body.to_string(),
            reply: reply_tx,
        };
        if sender.try_send(req).is_err() {
            return None;
        }
        match reply_rx.recv() {
            Ok(PromptOutcome::Resolved(value)) => value,
            Ok(PromptOutcome::Unavailable) | Err(_) => None,
        }
    }

    /// The per-upload picker (R008 §3.3). Unlike the other prompts there is no fallback: when no window can be
    /// shown, the upload is never silently redirected to another instance.
    fn pick_instance(&self, prompt: &InstancePickerPrompt) -> Option<String> {
        let state = InstancePickerPromptState::new(prompt);
        if state.is_empty() {
            return None;
        }
        let Some(sender) = &self.sender else {
            return None;
        };
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let req = PromptRequest::PickInstance { prompt: prompt.clone(), reply: reply_tx };
        if sender.try_send(req).is_err() {
            return None;
        }
        match reply_rx.recv() {
            Ok(PromptOutcome::Resolved(value)) => value,
            Ok(PromptOutcome::Unavailable) | Err(_) => None,
        }
    }

    /// `YouTubeVideoOptionsWindowIntegration.Show`: `None` when cancelled or closed. Where no window can be shown the
    /// options go as they are.
    fn youtube_video_options(&self, options: &YouTubeVideoOptions) -> Option<YouTubeVideoOptions> {
        let Some(sender) = &self.sender else {
            return Some(options.clone());
        };
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let req = PromptRequest::YouTube { options: options.clone(), reply: reply_tx };
        if sender.try_send(req).is_err() {
            return Some(options.clone());
        }
        match reply_rx.recv() {
            Ok(PromptOutcome::Resolved(value)) => value,
            Ok(PromptOutcome::Unavailable) | Err(_) => Some(options.clone()),
        }
    }
}

type ReplySlot<T> = Arc<Mutex<Option<SyncSender<PromptOutcome<T>>>>>;

fn send_reply<T>(slot: &ReplySlot<T>, outcome: PromptOutcome<T>) {
    if let Some(tx) = slot.lock().unwrap().take() {
        let _ = tx.send(outcome);
    }
}

enum PromptReply {
    Value(ReplySlot<Option<String>>),
    Ack(ReplySlot<()>),
    Email(ReplySlot<Option<EmailPromptResult>>),
    YouTube(ReplySlot<Option<YouTubeVideoOptions>>),
}

impl PromptReply {
    fn resolve_value(&self, value: Option<String>) {
        if let Self::Value(slot) = self {
            send_reply(slot, PromptOutcome::Resolved(value));
        }
    }

    fn resolve_ack(&self) {
        if let Self::Ack(slot) = self {
            send_reply(slot, PromptOutcome::Resolved(()));
        }
    }

    fn resolve_email(&self, value: Option<EmailPromptResult>) {
        if let Self::Email(slot) = self {
            send_reply(slot, PromptOutcome::Resolved(value));
        }
    }

    fn resolve_youtube(&self, value: Option<YouTubeVideoOptions>) {
        if let Self::YouTube(slot) = self {
            send_reply(slot, PromptOutcome::Resolved(value));
        }
    }

    fn send_unavailable(&self) {
        match self {
            Self::Value(slot) => send_reply(slot, PromptOutcome::Unavailable),
            Self::Ack(slot) => send_reply(slot, PromptOutcome::Unavailable),
            Self::Email(slot) => send_reply(slot, PromptOutcome::Unavailable),
            Self::YouTube(slot) => send_reply(slot, PromptOutcome::Unavailable),
        }
    }

    fn clone_handle(&self) -> Self {
        match self {
            Self::Value(slot) => Self::Value(slot.clone()),
            Self::Ack(slot) => Self::Ack(slot.clone()),
            Self::Email(slot) => Self::Email(slot.clone()),
            Self::YouTube(slot) => Self::YouTube(slot.clone()),
        }
    }
}

enum PromptBody {
    InputBox { state: InputPromptState, input: Entity<InputState> },
    Select(SelectPromptState),
    OutputBox { title: String, text: String, textarea: Entity<TextareaState> },
    Email { to_email: Entity<InputState>, subject: Entity<InputState>, message: Entity<TextareaState> },
    PickInstance(InstancePickerPromptState),
    YouTube { title: Entity<InputState>, description: Entity<TextareaState>, visibility: usize, visibility_open: bool },
}

struct PromptDialog {
    body: PromptBody,
    reply: PromptReply,
    opened: Arc<AtomicBool>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl Drop for PromptDialog {
    fn drop(&mut self) {
        if self.opened.load(Ordering::Acquire) {
            match &self.body {
                // Closed without confirming: no value, and the picker never falls back to another instance.
                PromptBody::InputBox { .. } | PromptBody::PickInstance(_) => self.reply.resolve_value(None),
                // `ParserSelectWindowIntegration` returns `SelectedText` however the window closes.
                PromptBody::Select(select) => self.reply.resolve_value(select.closed_value()),
                PromptBody::OutputBox { .. } => self.reply.resolve_ack(),
                PromptBody::Email { .. } => self.reply.resolve_email(None),
                // `SubmittedResult` stays null unless OK was pressed.
                PromptBody::YouTube { .. } => self.reply.resolve_youtube(None),
            }
        } else {
            self.reply.send_unavailable();
        }
    }
}

fn open_prompt(req: PromptRequest, cx: &mut App) {
    let opened = Arc::new(AtomicBool::new(false));
    let (title, width, height, min_w, min_h, resizable, reply_handle) = match &req {
        PromptRequest::InputBox { title, reply, .. } => {
            // `InputBoxWindow.axaml`: 520 x 120, the width 384 to 1000 and the height fixed (`MinHeight` = `MaxHeight`).
            let (w, h) = INPUT_BOX_SIZE;
            (input_box_window_title(title), w, h, INPUT_BOX_MIN_WIDTH, h, true, PromptReply::Value(Arc::new(Mutex::new(Some(reply.clone())))))
        }
        PromptRequest::Select { values, reply } => {
            // `SizeToContent="WidthAndHeight"`, `CanResize="False"`, `CenterScreen`.
            let layout = select_layout(&select_text_widths_estimate(values, cx));
            let (min_w, min_h) = SELECT_MIN_SIZE;
            (tr(u::ParserSelectWindow_ShareX_Select).to_string(), layout.width, layout.height, min_w, min_h, false, PromptReply::Value(Arc::new(Mutex::new(Some(reply.clone())))))
        }
        PromptRequest::OutputBox { title, reply, .. } => {
            let ((w, h), (min_w, min_h)) = (OUTPUT_BOX_SIZE, OUTPUT_BOX_MIN_SIZE);
            (output_box_window_title(title), w, h, min_w, min_h, true, PromptReply::Ack(Arc::new(Mutex::new(Some(reply.clone())))))
        }
        PromptRequest::Email { reply, .. } => {
            let ((w, h), (min_w, min_h)) = (EMAIL_SIZE, EMAIL_MIN_SIZE);
            (tr(u::EmailWindow_ShareX_Send_email).to_string(), w, h, min_w, min_h, true, PromptReply::Email(Arc::new(Mutex::new(Some(reply.clone())))))
        }
        PromptRequest::YouTube { reply, .. } => {
            // `YouTubeVideoOptionsWindow.axaml`: 600 x 460, at least 500 x 380, resizable.
            let ((w, h), (min_w, min_h)) = (YOUTUBE_SIZE, YOUTUBE_MIN_SIZE);
            (tr(u::YouTubeVideoOptionsWindow_ShareX_YouTube_video_options).to_string(), w, h, min_w, min_h, true, PromptReply::YouTube(Arc::new(Mutex::new(Some(reply.clone())))))
        }
        PromptRequest::PickInstance { prompt, reply } => {
            // The picker shows the file, the route and the reason above the Select-style option list.
            let h = (250.0 + prompt.compatible_instances.len().min(8) as f32 * 38.0).clamp(340.0, 560.0);
            (format!("ShareX - {}", tr(m::InstancePickerWindow_ChooseDestination)), 480.0, h, 360.0, 260.0, true, PromptReply::Value(Arc::new(Mutex::new(Some(reply.clone())))))
        }
    };
    let bounds = sharex_ui::window_place::centered(None, gpui::size(px(width), px(height)), cx);
    let title = SharedString::from(title);
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(gpui::size(px(min_w), px(min_h))),
        is_resizable: resizable,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let reply_for_view = reply_handle.clone_handle();
    let opened_for_view = opened.clone();
    // `ParserSelectWindow` is `Topmost="True"`.
    let topmost = matches!(req, PromptRequest::Select { .. });
    let input_box = matches!(req, PromptRequest::InputBox { .. });
    let result = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        if topmost {
            crate::platform::set_topmost(window, true);
        }
        if input_box {
            // `InputBoxWindow`: `MaxWidth="1000"`, `MaxHeight="120"`, `CanMaximize="False"`, and, shown with no owner,
            // `ShowInTaskbar="False"` (a window without an owner needs a hidden one on Windows) and `Topmost="True"`.
            sharex_ui::set_max_size(window, INPUT_BOX_MAX_WIDTH, INPUT_BOX_SIZE.1);
            sharex_ui::native::disable_maximize(window);
            if let Some(hidden) = sharex_ui::native::hidden_owner() {
                sharex_ui::native::set_owner(window, hidden);
            }
            sharex_ui::native::hide_from_taskbar(window);
            crate::platform::set_topmost(window, true);
        }
        cx.new(|cx| PromptDialog::new(req, reply_for_view, opened_for_view, window, cx))
    });
    sharex_ui::when_open(result, cx, move |result, cx| match result {
        Ok(handle) => {
            opened.store(true, Ordering::Release);
            let _ = handle.update(cx, |_, window, _| window.activate_window());
        }
        Err(e) => {
            log::error!("opening the custom uploader prompt dialog failed: {e:#}");
            reply_handle.send_unavailable();
        }
    });
}

impl PromptDialog {
    fn new(
        req: PromptRequest,
        reply: PromptReply,
        opened: Arc<AtomicBool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut subs = Vec::new();
        let focus = cx.focus_handle();
        let body = match req {
            PromptRequest::InputBox { title, default, buttons, .. } => {
                let state = InputPromptState { buttons, ..InputPromptState::new(&title, &default) };
                let input = cx.new(|cx| InputState::new(window, cx).default_value(default));
                subs.push(cx.subscribe_in(&input, window, |this: &mut Self, _, e: &InputEvent, window, cx| match e {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => this.submit(window, cx),
                    _ => {}
                }));
                let s = input.clone();
                window.on_next_frame(move |window, cx| {
                    s.update(cx, |s, cx| {
                        s.focus(window, cx);
                        s.select_all(window, cx);
                    });
                });
                PromptBody::InputBox { state, input }
            }
            PromptRequest::Select { values, .. } => {
                // No button has the focus when it opens: the first Tab goes to the first one.
                window.focus(&focus, cx);
                let mut state = SelectPromptState::new(&values);
                // Measure the shaped text and fit the window to it, if the estimate it opened at was off.
                let layout = select_layout(&select_text_widths(&state.values, window));
                state.button_width = layout.button_width;
                let size = gpui::size(px(layout.width), px(layout.height));
                let viewport = window.viewport_size();
                if (viewport.width - size.width).abs() > px(0.5) || (viewport.height - size.height).abs() > px(0.5) {
                    window.on_next_frame(move |window, _| window.resize(size));
                }
                PromptBody::Select(state)
            }
            PromptRequest::PickInstance { prompt, .. } => {
                window.focus(&focus, cx);
                PromptBody::PickInstance(InstancePickerPromptState::new(&prompt))
            }
            PromptRequest::OutputBox { title, text, .. } => {
                let textarea = cx.new(|cx| sharex_ui::scroll_bar::text_area(TextareaState::new(window, cx).soft_wrap(false).default_value(text.clone())));
                // `OnOpened`: `OutputTextBox.Focus()`, then `CaretIndex = 0`.
                let t = textarea.clone();
                window.on_next_frame(move |window, cx| {
                    t.update(cx, |s, cx| {
                        s.focus(window, cx);
                        s.set_cursor_position(Position::new(0, 0), window, cx);
                    });
                });
                PromptBody::OutputBox { title, text, textarea }
            }
            PromptRequest::Email { to_email, subject, body, .. } => {
                let to_state = cx.new(|cx| InputState::new(window, cx).default_value(to_email));
                let subject_state = cx.new(|cx| InputState::new(window, cx).default_value(subject));
                let message_state = cx.new(|cx| sharex_ui::scroll_bar::text_area(TextareaState::new(window, cx).soft_wrap(true).default_value(body)));
                subs.push(cx.subscribe_in(&to_state, window, |this: &mut Self, _, e: &InputEvent, window, cx| match e {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => this.submit(window, cx),
                    _ => {}
                }));
                subs.push(cx.subscribe_in(&subject_state, window, |this: &mut Self, _, e: &InputEvent, window, cx| match e {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => this.submit(window, cx),
                    _ => {}
                }));
                subs.push(cx.subscribe(&message_state, |_: &mut Self, _, e: &InputEvent, cx| {
                    if matches!(e, InputEvent::Change) {
                        cx.notify();
                    }
                }));
                // `EmailWindow.OnOpened` focuses `MessageTextBox` with the caret after its text.
                let m = message_state.clone();
                window.on_next_frame(move |window, cx| {
                    m.update(cx, |s, cx| {
                        s.focus(window, cx);
                        let end = s.text().offset_to_position(s.text().len());
                        s.set_cursor_position(end, window, cx);
                    });
                });
                PromptBody::Email { to_email: to_state, subject: subject_state, message: message_state }
            }
            PromptRequest::YouTube { options, .. } => {
                let title = cx.new(|cx| InputState::new(window, cx).default_value(options.title));
                let description = cx.new(|cx| sharex_ui::scroll_bar::text_area(TextareaState::new(window, cx).soft_wrap(true).default_value(options.description)));
                subs.push(cx.subscribe_in(&title, window, |this: &mut Self, _, e: &InputEvent, window, cx| match e {
                    InputEvent::Change => cx.notify(),
                    // OK is the default button (`IsDefault="True"`).
                    InputEvent::PressEnter { .. } => this.submit(window, cx),
                    _ => {}
                }));
                subs.push(cx.subscribe(&description, |_: &mut Self, _, e: &InputEvent, cx| {
                    if matches!(e, InputEvent::Change) {
                        cx.notify();
                    }
                }));
                // `OnOpened`: `TitleTextBox.Focus()` and `SelectAll()`.
                let t = title.clone();
                window.on_next_frame(move |window, cx| {
                    t.update(cx, |s, cx| {
                        s.focus(window, cx);
                        s.select_all(window, cx);
                    });
                });
                PromptBody::YouTube { title, description, visibility: options.visibility.index(), visibility_open: false }
            }
        };
        Self { body, reply, opened, focus, _subs: subs }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.body {
            PromptBody::InputBox { input, .. } => {
                let value = input.read(cx).value().to_string();
                self.reply.resolve_value(Some(value));
            }
            // Only its buttons choose ([`Self::choose`]); it has no default button.
            PromptBody::Select(_) => return,
            PromptBody::PickInstance(picker) => {
                // Only a row the user selected can be confirmed; with no selection there is nothing to send.
                let Some(id) = picker.confirm() else { return };
                self.reply.resolve_value(Some(id));
            }
            PromptBody::OutputBox { .. } => {
                self.reply.resolve_ack();
            }
            PromptBody::Email { to_email, subject, message } => {
                let to = to_email.read(cx).value().to_string();
                let subj = subject.read(cx).value().to_string();
                let body = message.read(cx).value().to_string();
                if AppState::get(cx).uploaders.email_remember_last_to {
                    AppState::get_mut(cx).uploaders.email_last_to = to.clone();
                }
                self.reply.resolve_email(Some(EmailPromptResult {
                    to_email: to,
                    subject: subj,
                    body,
                }));
            }
            PromptBody::YouTube { title, description, visibility, .. } => {
                // `OnConfirmClick`: an index outside the enum is Private.
                let visibility = YouTubeVideoPrivacy::ALL.get(*visibility).copied().unwrap_or(YouTubeVideoPrivacy::Private);
                self.reply.resolve_youtube(Some(YouTubeVideoOptions {
                    title: title.read(cx).value().to_string(),
                    description: description.read(cx).value().to_string(),
                    visibility,
                }));
            }
        }
        close(window, cx);
    }

    /// A click (or Enter or Space) on a `{select:}` option chooses it and closes the window.
    fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let PromptBody::Select(select) = &self.body else { return };
        let Some(value) = select.choose(index) else { return };
        self.reply.resolve_value(Some(value));
        close(window, cx);
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.body {
            PromptBody::InputBox { .. } => self.reply.resolve_value(None),
            // Not reached (it has no Cancel and ignores Escape); as closing it.
            PromptBody::Select(select) => self.reply.resolve_value(select.closed_value()),
            PromptBody::PickInstance(picker) => self.reply.resolve_value(picker.cancel()),
            PromptBody::OutputBox { .. } => self.reply.resolve_ack(),
            PromptBody::Email { .. } => self.reply.resolve_email(None),
            PromptBody::YouTube { .. } => self.reply.resolve_youtube(None),
        }
        close(window, cx);
    }

    /// Whether the prompt has a multi-line text box (the Email message, the YouTube description).
    fn has_multi_line_box(&self) -> bool {
        matches!(self.body, PromptBody::Email { .. } | PromptBody::YouTube { .. })
    }

    fn multi_line_box(&self) -> Option<&Entity<TextareaState>> {
        match &self.body {
            PromptBody::Email { message, .. } => Some(message),
            PromptBody::YouTube { description, .. } => Some(description),
            _ => None,
        }
    }

    fn multi_line_box_focused(&self, window: &Window, cx: &App) -> bool {
        self.multi_line_box().is_some_and(|b| gpui::Focusable::focus_handle(b, cx).is_focused(window))
    }

    /// `TextBox.OnKeyDown` with `AcceptsReturn`: Return inserts `NewLine` over the selection whatever the modifiers.
    fn insert_new_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(b) = self.multi_line_box().cloned() {
            b.update(cx, |s, cx| s.replace("\n", window, cx));
        }
    }

    /// The `Margin` and `RowSpacing` of the window's grid, for the prompts laid out as their C# window is; `None` for
    /// the select prompt (only its buttons) and the destination picker (no C# window).
    fn content_grid(&self) -> Option<(f32, f32)> {
        match self.body {
            PromptBody::Email { .. } | PromptBody::YouTube { .. } | PromptBody::InputBox { .. } => Some(CARD_GRID),
            PromptBody::OutputBox { .. } => Some(OUTPUT_GRID),
            PromptBody::Select(_) | PromptBody::PickInstance(_) => None,
        }
    }

    fn header(&self, p: &Palette, cx: &App) -> impl IntoElement {
        let line_height = Theme::get(cx).line_height;
        let (icon_key, heading): (&str, SharedString) = match &self.body {
            PromptBody::InputBox { state, .. } => (i::EDIT, state.display_title().to_string().into()),
            PromptBody::Select(_) => (i::CLIPBOARD_LIST, tr(u::ParserSelectWindow_ShareX_Select).into()),
            PromptBody::OutputBox { title, .. } => (i::TERMINAL, output_box_display_title(title).to_string().into()),
            PromptBody::Email { .. } => (i::EDIT, tr(u::EmailWindow_ShareX_Send_email).into()),
            PromptBody::PickInstance(_) => (i::UPLOAD, tr(m::InstancePickerWindow_ChooseDestination).into()),
            PromptBody::YouTube { .. } => (i::UPLOAD, tr(u::YouTubeVideoOptionsWindow_ShareX_YouTube_video_options).into()),
        };
        div()
            .flex_none()
            .bg(hsla(p.background_toolbar))
            .px(px(18.0))
            .py(px(12.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(div().size(px(36.0)).flex_none().rounded(px(6.0)).bg(hsla(p.background_panel)).flex().items_center().justify_center().child(icon(icon_key, 18.0, p.accent_icon)))
            .child(div().flex_1().min_w_0().h(line_box(17.0, line_height)).text_size(px(17.0)).text_color(hsla(p.accent_text)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(heading))
    }

    fn body(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let hover = hsla(p.control_background_hover);
        match &self.body {
            // `InputBoxWindow.axaml`: the text box straight on the window's background, `MinHeight="36"`.
            PromptBody::InputBox { input: state, state: prompt } => div()
                .flex_none()
                .child(
                    content_text(div())
                        .h(px(36.0))
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .rounded(px(4.0))
                        .scaled_border(1.0)
                        .border_color(hsla(p.border))
                        .bg(hsla(p.control_background))
                        .hover(move |s| s.bg(hover))
                        .font_weight(FontWeight::NORMAL)
                        .child(sharex_ui::text_menu::frame(true))
                        .child(sharex_ui::form::focused_text_box(&gpui::Focusable::focus_handle(state, cx), true, p))
                        // Named after the title, now only in the title bar (D034).
                        .child(div().flex_1().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(input(state), prompt.display_title().to_string()), state))),
                )
                .into_any_element(),
            PromptBody::Select(select) => {
                // `ColumnsPanel`: columns of ten `Button.parser-option`s, each button a tab stop in column order.
                let mut columns = div().p(px(SELECT_MARGIN)).flex().items_start().gap(px(SELECT_SPACING));
                for (column, values) in select.values.chunks(SELECT_ITEMS_PER_COLUMN).enumerate() {
                    let mut buttons = div().flex_none().flex().flex_col().gap(px(SELECT_SPACING));
                    for (row, value) in values.iter().enumerate() {
                        let idx = column * SELECT_ITEMS_PER_COLUMN + row;
                        // A string `Content`, centred, named after its text.
                        buttons = buttons.child(
                            content_text(sharex_ui::a11y::name(text_button_frame(("select-option", idx), ButtonContent::Text, true, p), value.clone()))
                                .w(px(select.button_width))
                                .h(px(SELECT_BUTTON_HEIGHT))
                                .px(px(SELECT_PADDING_X))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(SELECT_FONT_SIZE))
                                // Avalonia rounds the `TextBlock`'s line up to whole pixels (16px Inter: 19.4 to 20).
                                .line_height(px((SELECT_FONT_SIZE * sharex_ui::fonts::INTER_LINE_HEIGHT).ceil()))
                                .font_weight(FontWeight::NORMAL)
                                // Not clipped: the focus adorner covers the button's border.
                                .whitespace_nowrap()
                                .child(value.clone())
                                .on_click(cx.listener(move |this, _, window, cx| this.choose(idx, window, cx))),
                        );
                    }
                    columns = columns.child(buttons);
                }
                columns.into_any_element()
            }
            PromptBody::PickInstance(picker) => {
                // The file, the route that matched and why its target cannot take the upload.
                let info = div()
                    .flex_none()
                    .p(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().child(picker.file_name.clone()))
                    .child(
                        div()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(hsla(p.text_secondary))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(if picker.route_label.is_empty() { picker.target_name.clone() } else { format!("{} -> {}", picker.route_label, picker.target_name) }),
                    )
                    .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(picker.reason.clone()));
                // One tab stop: Up, Down, Home and End move the selection, Enter takes it.
                let focus = sharex_ui::focus::list_focus("instance-picker-options", window, cx);
                let scroll = sharex_ui::focus::keyed_scroll("instance-picker-options", window, cx);
                let ring = sharex_ui::focus::keyboard_focused(&focus, window, cx);
                let current = sharex_ui::focus::keyboard_item(picker.selected, picker.instances.len());
                let (view, to) = (cx.entity().downgrade(), scroll.clone());
                let pick = move |idx: usize, _: &mut Window, cx: &mut gpui::App| {
                    to.scroll_to_item(idx);
                    let _ = view.update(cx, |this, cx| {
                        if let PromptBody::PickInstance(picker) = &mut this.body {
                            picker.select_index(idx);
                            cx.notify();
                        }
                    });
                };
                let list = sharex_ui::a11y::list_box(div().id("instance-picker-options"), picker.instances.len()).track_scroll(&scroll);
                let mut list = sharex_ui::focus::list_keys(list, &focus, picker.instances.len(), current, sharex_ui::focus::ListKind::Vertical, pick).flex_1().min_h_0().overflow_y_scroll().p(px(6.0)).flex().flex_col().gap(px(2.0));
                for (idx, instance) in picker.instances.iter().enumerate() {
                    let is_selected = picker.selected == Some(idx);
                    let focus = focus.clone();
                    let sub_fg = if is_selected { p.accent_foreground } else { p.text_secondary };
                    list = list.child(
                        sharex_ui::a11y::OptionA11y::new(instance.name.clone(), idx, is_selected, focus.is_focused(window) && current == Some(idx))
                            .apply(content_text(div()).id(("instance-picker-option", idx))).map(sharex_ui::focus::list_item)
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .font_weight(if is_selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                            .text_color(hsla(if is_selected { p.accent_foreground } else { p.text }))
                            .when(is_selected, |d| d.bg(accent_gradient(p)))
                            .when(!is_selected, |d| d.hover(move |s| s.bg(hover)))
                            .overflow_hidden()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .overflow_hidden()
                                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(instance.name.clone()))
                                    .child(
                                        div()
                                            .flex_none()
                                            .font_weight(FontWeight::NORMAL)
                                            .text_color(hsla(sub_fg))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .child(instance.uploader.clone()),
                                    ),
                            )
                            .when(ring && current == Some(idx), |d| d.child(sharex_ui::combo::focus_ring(p)))
                            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                                sharex_ui::focus::list_clicked(&focus, idx, current, window, cx);
                                if let PromptBody::PickInstance(picker) = &mut this.body {
                                    picker.select_index(idx);
                                    cx.notify();
                                    if e.click_count() >= 2 {
                                        this.submit(window, cx);
                                    }
                                }
                            })),
                    );
                }
                card(p).flex_1().min_h_0().flex().flex_col().child(info).child(list.vertical_scroll_bar(&scroll, cx)).into_any_element()
            }
            // `OutputBoxWindow.axaml`: the text box straight on the window's background, filling the row above the buttons.
            PromptBody::OutputBox { textarea, title, .. } => div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .rounded(px(4.0))
                        .scaled_border(1.0)
                        .border_color(hsla(p.border))
                        .bg(hsla(p.control_background))
                        .child(sharex_ui::text_menu::frame(true))
                        .child(sharex_ui::form::focused_text_box(&gpui::Focusable::focus_handle(textarea, cx), true, p))
                        // `Padding="10"`: the extra-small textarea pads its text 4 left and right and 0 above and below.
                        .px(px(6.0))
                        .py(px(10.0))
                        .text_font(crate::main_window::monospace_font())
                        .text_size(px(12.0))
                        .font_weight(FontWeight::NORMAL)
                        // Named after the title, now only in the title bar (D034). Cascadia Mono 12 lines are 14 apart in ShareX.
                        .child(sharex_ui::text_area::clipped(gpui::component::Size::XSmall, sharex_ui::text_menu::textarea(Textarea::new(textarea).appearance(false).aria_label(output_box_display_title(title).to_string()).readonly(true).with_size(gpui::component::Size::XSmall).text_size(px(12.0)).line_height(px(14.0)).h_full(), textarea))),
                )
                .into_any_element(),
            PromptBody::Email { to_email, subject, message } => {
                // `EmailWindow.axaml`: `Border.section-card` (radius 8, padding 16) with To, Subject and Message.
                let field_box = |state: &Entity<InputState>, name: &'static str, placeholder: &'static str, cx: &App| {
                    content_text(div())
                        .h(px(TEXT_BOX_HEIGHT))
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .rounded(px(4.0))
                        .scaled_border(1.0)
                        .border_color(hsla(p.border))
                        .bg(hsla(p.control_background))
                        .hover(move |s| s.bg(hover))
                        .font_weight(FontWeight::NORMAL)
                        .child(sharex_ui::text_menu::frame(true))
                        .child(sharex_ui::form::focused_text_box(&gpui::Focusable::focus_handle(state, cx), true, p))
                        .child(div().flex_1().relative().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(input(state), name), state)).children(watermark(state, placeholder, 0.0, cx)))
                };
                div()
                    .flex_1()
                    .min_h_0()
                    .bg(hsla(p.background_panel))
                    .scaled_border(1.0)
                    .border_color(hsla(p.border))
                    .rounded(px(8.0))
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(field_label(tr(u::EmailWindow_To_email), p))
                            .child(field_box(to_email, tr(u::EmailWindow_To_email), tr(u::EmailWindow_name_example_com), cx)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(field_label(tr(u::EmailWindow_Subject), p))
                            .child(field_box(subject, tr(u::EmailWindow_Subject), tr(u::EmailWindow_Email_subject), cx)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(field_label(tr(u::EmailWindow_Message), p))
                            .child(
                                content_text(div())
                                    .flex_1()
                                    .min_h_0()
                                    .min_w_0()
                                    .rounded(px(4.0))
                                    .scaled_border(1.0)
                                    .border_color(hsla(p.border))
                                    .bg(hsla(p.control_background))
                                    .hover(move |s| s.bg(hover))
                                    .child(sharex_ui::text_menu::frame(true))
                                    .child(sharex_ui::form::focused_text_box(&gpui::Focusable::focus_handle(message, cx), true, p))
                                    // `Padding="9"`, less the textarea's own editor padding of 8,2 at its 16 size (14px text).
                                    .px(px(1.0))
                                    .py(px(7.0))
                                    .font_weight(FontWeight::NORMAL)
                                    .child(sharex_ui::text_area::wrap_room(message, sharex_ui::text_menu::textarea(Textarea::new(message).appearance(false).aria_label(tr(u::EmailWindow_Message)).with_size(gpui::component::Size::Size(px(16.0))).line_height(px(multi_line_height())).h_full(), message), cx)),
                            ),
                    )
                    .into_any_element()
            }
            PromptBody::YouTube { title, description, visibility, visibility_open } => {
                // `YouTubeVideoOptionsWindow.axaml`: `Border.section-card` (radius 8, padding 16) holding Title, the
                // Description filling the rest, and Visibility, 12 apart; each label 5 above its control.
                let label = |text: &'static str| field_label(text, p);
                let title_box = content_text(div())
                    .h(px(TEXT_BOX_HEIGHT))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .rounded(px(4.0))
                    .scaled_border(1.0)
                    .border_color(hsla(p.border))
                    .bg(hsla(p.control_background))
                    .hover(move |s| s.bg(hover))
                    .font_weight(FontWeight::NORMAL)
                    .child(sharex_ui::text_menu::frame(true))
                    .child(sharex_ui::form::focused_text_box(&gpui::Focusable::focus_handle(title, cx), true, p))
                    .child(
                        div()
                            .flex_1()
                            .relative()
                            .child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(input(title), tr(u::YouTubeVideoOptionsWindow_Title)), title))
                            .children(watermark(title, tr(u::YouTubeVideoOptionsWindow_Video_title), 0.0, cx)),
                    );
                let description_box = content_text(div())
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .rounded(px(4.0))
                    .scaled_border(1.0)
                    .border_color(hsla(p.border))
                    .bg(hsla(p.control_background))
                    .hover(move |s| s.bg(hover))
                    .child(sharex_ui::text_menu::frame(true))
                    .child(sharex_ui::form::focused_text_box(&gpui::Focusable::focus_handle(description, cx), true, p))
                    // `Padding="9"`, less the textarea's own editor padding of 8,2 at its 16 size (14px text).
                    .px(px(1.0))
                    .py(px(7.0))
                    .font_weight(FontWeight::NORMAL)
                    .child(sharex_ui::text_area::wrap_room(description, sharex_ui::text_menu::textarea(
                        Textarea::new(description).appearance(false).aria_label(tr(u::YouTubeVideoOptionsWindow_Description)).with_size(gpui::component::Size::Size(px(16.0))).line_height(px(multi_line_height())).h_full(),
                        description,
                    ), cx));
                let visibility_combo = self.visibility_combo(*visibility, *visibility_open, p, window, cx);
                div()
                    .flex_1()
                    .min_h_0()
                    .bg(hsla(p.background_panel))
                    .scaled_border(1.0)
                    .border_color(hsla(p.border))
                    .rounded(px(8.0))
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(div().flex_none().flex().flex_col().gap(px(5.0)).child(label(tr(u::YouTubeVideoOptionsWindow_Title))).child(title_box))
                    .child(div().flex_1().min_h_0().flex().flex_col().gap(px(5.0)).child(label(tr(u::YouTubeVideoOptionsWindow_Description))).child(description_box))
                    .child(div().flex_none().flex().flex_col().gap(px(5.0)).child(label(tr(u::YouTubeVideoOptionsWindow_Visibility))).child(visibility_combo))
                    .into_any_element()
            }
        }
    }

    /// The Visibility `ComboBox`, stretched across the card: ShareX's `ComboBox` style (MinHeight 40, padding 8,6) over
    /// Fluent's template, with its drop-down glyph.
    fn visibility_combo(&self, selected: usize, open: bool, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        use sharex_ui::combo::{self, ComboKeys};
        let names = youtube_visibility_names();
        let select = std::rc::Rc::new(sharex_ui::fields::by_value(cx, |this: &mut Self, index: usize, _, cx| {
            if let PromptBody::YouTube { visibility, visibility_open, .. } = &mut this.body {
                *visibility_open = false;
                if index < YouTubeVideoPrivacy::ALL.len() {
                    *visibility = index;
                }
            }
            cx.notify();
        }));
        let set_open = sharex_ui::fields::by_value(cx, |this: &mut Self, open: bool, _, cx| {
            if let PromptBody::YouTube { visibility_open, .. } = &mut this.body {
                *visibility_open = open;
            }
            cx.notify();
        });
        let nav = combo::state("youtube-visibility", window, cx);
        let keys = ComboKeys::new(open, names.clone(), Some(selected), set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        });
        let trigger = sharex_ui::a11y::name(sharex_ui::form::combo_box("youtube-visibility", names.get(selected).cloned().unwrap_or_default(), 0.0, true, open, p).h(px(TEXT_BOX_HEIGHT)).cursor_pointer(), tr(u::YouTubeVideoOptionsWindow_Visibility))
            .w_full()
            .on_click(cx.listener(|this, e, _, cx| {
                if sharex_ui::dismiss::just_closed("youtube-visibility", e) {
                    return;
                }
                if let PromptBody::YouTube { visibility_open, .. } = &mut this.body {
                    *visibility_open = !*visibility_open;
                }
                cx.notify();
            }));
        let mut el = div().relative().w_full().flex().child(combo::keyboard(trigger, &nav, keys, p, window, cx).flex_1());
        if open {
            let list = sharex_ui::form::combo_list("youtube-visibility-list", names, selected, 200.0, nav.read(cx).list(), p, move |i, w, cx| select(i, w, cx));
            el = sharex_ui::combo::with_drop_down(el, list, 3);
        }
        el.into_any_element()
    }

    fn footer(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let mut row = div().flex_none().px(px(18.0)).pb(px(18.0)).flex().items_center().gap(px(7.0));
        match &self.body {
            PromptBody::InputBox { state, .. } => {
                // `InputBoxWindow.axaml`: right-aligned OK (primary, `IsDefault`) then Cancel (`IsCancel`), `Button.compact`
                // (MinWidth 96), Spacing 7; 40 high like ShareX's other buttons (measured on the C# window: its MinHeight 32
                // doesn't lower them).
                let (ok, cancel) = state.buttons.unwrap_or((tr(h::MyMessageBox_MyMessageBox_OK), tr(h::MyMessageBox_MyMessageBox_Cancel)));
                row = div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(7.0))
                    .child(content_text(dialog_button("ok", ok, 96.0, true, true, p)).on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))))
                    .child(content_text(dialog_button("cancel", cancel, 96.0, false, true, p)).on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx))));
            }
            // Not drawn: `ParserSelectWindow` has no button row.
            PromptBody::Select(_) => {}
            PromptBody::PickInstance(picker) => {
                // Nothing can be uploaded until a row is selected; confirming is always an explicit action.
                let enabled = picker.selected_id().is_some();
                row = row
                    .child(div().flex_1())
                    .child(content_text(dialog_button("cancel", tr(h::MyMessageBox_MyMessageBox_Cancel), 96.0, false, true, p)).on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx))))
                    .child(content_text(dialog_button("upload-selected", tr(m::InstancePickerWindow_UploadToSelected), 96.0, true, enabled, p)).when(enabled, |b| b.on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))));
            }
            PromptBody::OutputBox { text, .. } => {
                // `OutputBoxWindow.axaml`: Copy all (`Button.compact`) left, Close (primary, `IsDefault` and `IsCancel`)
                // right, both 96 wide and 40 high.
                let text = text.clone();
                row = div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .child(content_text(dialog_button("copy-all", tr(h::OutputBoxWindow_Copy_all), 96.0, false, !text.is_empty(), p)).when(!text.is_empty(), |b| {
                        b.on_click(move |_, _, _| {
                            let _ = crate::tasks::copy_text(&text);
                        })
                    }))
                    .child(div().flex_1())
                    .child(content_text(dialog_button("close", tr(h::OutputBoxWindow_Close), 96.0, true, true, p)).on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))));
            }
            PromptBody::Email { .. } => {
                // `EmailWindow.axaml`: right-aligned Send (primary, `IsDefault`) then Cancel (`IsCancel`), `Button.compact`
                // (MinWidth 96), Spacing 7; 40 high, as ShareX's `Button` style's `Height` wins over its MinHeight 32.
                row = div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(7.0))
                    .child(content_text(dialog_button("send", tr(u::EmailWindow_Send), 96.0, true, true, p)).on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))))
                    .child(content_text(dialog_button("cancel", tr(u::EmailWindow_Cancel), 96.0, false, true, p)).on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx))));
            }
            PromptBody::YouTube { .. } => {
                // OK (primary, the default button) then Cancel, right-aligned: `Button.compact` (MinWidth 96), Spacing 7, and
                // 40 high like the Email prompt's.
                row = div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(7.0))
                    .child(content_text(dialog_button("ok", tr(u::YouTubeVideoOptionsWindow_OK), 96.0, true, true, p)).on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))))
                    .child(content_text(dialog_button("cancel", tr(u::YouTubeVideoOptionsWindow_Cancel), 96.0, false, true, p)).on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx))));
            }
        }
        row
    }
}

impl Render for PromptDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx);
        let (p, font_family, line_height) = (theme.palette.clone(), theme.font_family, theme.line_height);
        // `EmailWindow`, `YouTubeVideoOptionsWindow`, `InputBoxWindow` and `OutputBoxWindow` have no banner header: their
        // content (a card, or a text box) and the button row ([`Self::content_grid`]).
        let content = if matches!(self.body, PromptBody::Select(_)) {
            // `ParserSelectWindow` is only its buttons: no header and no Cancel or OK.
            div().relative().size_full().child(self.body(&p, window, cx))
        } else if let Some((margin, spacing)) = self.content_grid() {
            // The window's `Grid`: its `Margin`, then the content and the button row `RowSpacing` apart. The input box's
            // rows are both `Auto`, so they sit at the top of its 120 high window.
            let body = self.body(&p, window, cx);
            let (body, spacing) = if matches!(self.body, PromptBody::OutputBox { .. }) {
                // Its 10px spacing is half a device pixel at 125% and 175%, which Avalonia's grid gives the gap.
                let scale = window.scale_factor();
                let available = f32::from(window.viewport_size().height) - 2.0 * sharex_ui::layout_round::round(margin, scale);
                let (star, gap) = star_auto_rows(sharex_ui::layout_round::round_up(40.0, scale), spacing, available, scale);
                (div().flex_none().h(px(star)).flex().child(body).into_any_element(), gap)
            } else {
                (body, spacing)
            };
            div()
                .relative()
                .size_full()
                .p(px(margin))
                .flex()
                .flex_col()
                .gap(px(spacing))
                .child(body)
                .child(self.footer(&p, cx))
        } else {
            div()
                .relative()
                .flex()
                .flex_col()
                .size_full()
                .child(self.header(&p, cx))
                .child(self.body(&p, window, cx))
                .child(self.footer(&p, cx))
        };
        div()
            .id("custom-prompt-dialog")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .text_font(font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| match e.keystroke.key.as_str() {
                // `ParserSelectWindow` has no Escape handling and no default button: a focused option takes Enter.
                _ if matches!(this.body, PromptBody::Select(_)) => {}
                "escape" => this.cancel(window, cx),
                "enter" => match enter_action(this.has_multi_line_box(), this.multi_line_box_focused(window, cx), e.keystroke.modifiers.control) {
                    EnterAction::Submit => this.submit(window, cx),
                    EnterAction::NewLine => this.insert_new_line(window, cx),
                    EnterAction::None => {}
                },
                "up" => {
                    if let PromptBody::PickInstance(picker) = &mut this.body {
                        picker.move_selection(-1);
                        cx.notify();
                    }
                }
                "down" => {
                    if let PromptBody::PickInstance(picker) = &mut this.body {
                        picker.move_selection(1);
                        cx.notify();
                    }
                }
                _ => {}
            }))
            .child(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_dialogs_start_with_a_valid_clipboard_url_only() {
        assert_eq!(initial_url(Some("  https://example.com/a  \n")), Some("https://example.com/a".into()));
        assert_eq!(initial_url(Some("ftp://example.com/a")), Some("ftp://example.com/a".into()));
        assert_eq!(initial_url(Some("just some text")), None);
        assert_eq!(initial_url(Some("https://has space.com")), None);
        assert_eq!(initial_url(Some("")), None);
        assert_eq!(initial_url(None), None);
    }

    #[test]
    fn url_validation_follows_the_trimmed_box() {
        assert!(url_is_submittable("  https://example.com  "));
        assert!(!url_shows_validation("  https://example.com  "));
        assert!(!url_is_submittable("example.com"));
        assert!(url_shows_validation("example.com"));
        // An empty box disables the button but shows no message.
        assert!(!url_is_submittable("   "));
        assert!(!url_shows_validation("   "));
    }

    #[test]
    fn url_dialogs_pick_their_task_and_trim() {
        assert_eq!(submission(Kind::ShortenUrl, " https://a.io/x "), Some(Submission::Shorten("https://a.io/x".into())));
        assert_eq!(submission(Kind::UploadUrl, "ftp://a.io/f.zip"), Some(Submission::DownloadAndUpload("ftp://a.io/f.zip".into())));
        assert_eq!(submission(Kind::ShortenUrl, "nope"), None);
        assert_eq!(submission(Kind::UploadUrl, ""), None);
    }

    #[test]
    fn text_dialog_keeps_the_text_and_drops_only_empty() {
        assert_eq!(submission(Kind::Text, "  hi\n"), Some(Submission::UploadText("  hi\n".into())));
        assert_eq!(submission(Kind::Text, ""), None);
        assert_eq!(submission(Kind::Clipboard, "x"), None);
    }

    #[test]
    fn input_prompt_titles_and_fallbacks_match_legacy() {
        assert_eq!(input_box_display_title(""), "Input");
        assert_eq!(input_box_display_title("   "), "Input");
        assert_eq!(input_box_display_title("API Key"), "API Key");
        assert_eq!(input_box_window_title(""), "ShareX - Input");
        assert_eq!(input_box_window_title("Token"), "ShareX - Token");
        assert_eq!(InputPromptState::fallback("abc"), Some("abc".to_string()));
        assert_eq!(InputPromptState::fallback(""), Some(String::new()));
    }

    #[test]
    fn ctrl_enter_in_a_multi_line_box_breaks_the_line() {
        // The Email message or YouTube description focused: a line break, never Send or OK.
        assert_eq!(enter_action(true, true, true), EnterAction::NewLine);
        assert_eq!(enter_action(true, true, false), EnterAction::None);
        // Focus elsewhere in those prompts: Ctrl+Enter is the default button, a plain Enter the box's own.
        assert_eq!(enter_action(true, false, true), EnterAction::Submit);
        assert_eq!(enter_action(true, false, false), EnterAction::None);
        // The input and output boxes: Enter is the default button.
        assert_eq!(enter_action(false, false, false), EnterAction::Submit);
        assert_eq!(enter_action(false, false, true), EnterAction::Submit);
    }

    #[test]
    fn output_box_rows_split_like_avalonia() {
        // Measured on the C# output box: the text box ends 13 device pixels above the buttons at 125%, 15 at 150%.
        let device = |(star, gap): (f32, f32), scale: f32| ((star * scale).round(), (gap * scale).round());
        assert_eq!(device(star_auto_rows(40.0, 10.0, 626.0, 1.0), 1.0), (576.0, 10.0));
        assert_eq!(device(star_auto_rows(40.0, 10.0, 782.0 / 1.25, 1.25), 1.25), (719.0, 13.0));
        assert_eq!(device(star_auto_rows(40.0, 10.0, 939.0 / 1.5, 1.5), 1.5), (864.0, 15.0));
    }

    #[test]
    fn output_prompt_titles_match_legacy() {
        assert_eq!(output_box_display_title(""), "Output");
        assert_eq!(output_box_display_title("  "), "Output");
        assert_eq!(output_box_display_title("Result"), "Result");
        assert_eq!(output_box_window_title(""), "ShareX - Output");
        assert_eq!(output_box_window_title("Response"), "ShareX - Response");
    }

    #[test]
    fn select_prompt_click_chooses_and_closing_returns_the_first_option() {
        let values = vec![String::new(), "a.example".into(), String::new(), "b.example".into(), "c.example".into()];
        let state = SelectPromptState::new(&values);
        assert_eq!(state.values, vec!["a.example", "b.example", "c.example"]);
        // A click on a button chooses that button's value.
        assert_eq!(state.choose(1).as_deref(), Some("b.example"));
        assert_eq!(state.choose(2).as_deref(), Some("c.example"));
        assert_eq!(state.choose(99), None);
        // Closing without a click returns `SelectedText`, the first option (measured on the reference: the X gave it).
        assert_eq!(state.closed_value().as_deref(), Some("a.example"));
    }

    #[test]
    fn select_prompt_empty_values_resolve_to_none() {
        let empty = SelectPromptState::new(&[String::new(), String::new()]);
        assert!(empty.is_empty());
        assert_eq!(empty.closed_value(), None);
        assert_eq!(SelectPromptState::fallback(&[String::new()]), None);
    }

    #[test]
    fn select_prompt_layout_matches_the_reference() {
        // The sizes measured on the reference at 100% (client area, buttons from UI Automation). Two options, the
        // widest text 42 wide: a 68px button, and the window at its 200 minimum width.
        let two = select_layout(&[41.2, 33.0]);
        assert_eq!((two.button_width, two.columns, two.rows, two.width, two.height), (68.0, 1, 2, 200.0, 102.0));
        let five = select_layout(&[30.0, 30.0, 40.0, 33.0, 30.0]);
        assert_eq!((five.button_width, five.columns, five.rows, five.width, five.height), (66.0, 1, 5, 200.0, 240.0));
        // 23 options: columns of ten (10, 10, 3), 72 wide, 6 apart.
        let many = select_layout(&[46.0; 23]);
        assert_eq!((many.button_width, many.columns, many.rows, many.width, many.height), (72.0, 3, 10, 244.0, 470.0));
        // A very long option widens every button and the window, which has no maximum.
        let long = select_layout(&[38.0, 737.4, 8.0]);
        assert_eq!((long.button_width, long.columns, long.rows, long.width, long.height), (764.0, 1, 3, 780.0, 148.0));
        // Exactly ten fit one column; the eleventh starts the next.
        assert_eq!(select_layout(&[10.0; 10]).columns, 1);
        assert_eq!(select_layout(&[10.0; 11]).columns, 2);
        assert_eq!(select_layout(&[10.0; 11]).rows, 10);
        // An option with line breaks is measured line by line and takes its widest line.
        let chars = |line: &str| line.chars().count() as f32;
        assert_eq!(select_text_width("ab\r\nabcd\nabc", chars), 4.0);
        assert_eq!(select_text_width("abc", chars), 3.0);
        // One short option: the window keeps its 200x50 minimum width; 8 + 40 + 8 is above the minimum height.
        let one = select_layout(&[8.0]);
        assert_eq!((one.width, one.height), (200.0, 56.0));
    }

    #[test]
    fn headless_interaction_falls_back_cleanly() {
        let interaction = AppInteraction::headless();
        assert_eq!(interaction.input_box("Title", "default_val"), Some("default_val".to_string()));
        assert_eq!(interaction.select(&["first".into(), "second".into()]), Some("first".to_string()));
        assert_eq!(interaction.select(&[]), None);
        assert_eq!(interaction.select(&[String::new()]), None);
        assert_eq!(interaction.email_dialog("a@b.com", "Subj", "Body"), None);
        interaction.output_box("Title", "Body");
    }

    #[test]
    fn disconnected_channel_falls_back_cleanly() {
        let (tx, rx) = async_channel::unbounded();
        drop(rx);
        let interaction = AppInteraction::with_sender(tx);
        assert_eq!(interaction.input_box("Title", "fallback"), Some("fallback".to_string()));
        assert_eq!(interaction.select(&["opt1".into(), "opt2".into()]), Some("opt1".to_string()));
        assert_eq!(interaction.email_dialog("a@b.com", "Subj", "Body"), None);
        interaction.output_box("Title", "Body");
    }

    #[test]
    fn background_channel_handles_youtube_options_ok_cancel_and_unavailable() {
        let asked = YouTubeVideoOptions { title: "clip".into(), description: String::new(), visibility: YouTubeVideoPrivacy::Private };
        // Without a window the options go as they are.
        assert_eq!(AppInteraction::headless().youtube_video_options(&asked), Some(asked.clone()));
        let (tx, rx) = async_channel::unbounded::<PromptRequest>();
        let interaction = Arc::new(AppInteraction::with_sender(tx));
        let worker_interaction = interaction.clone();
        let worker_asked = asked.clone();
        let worker = std::thread::spawn(move || {
            let ok = worker_interaction.youtube_video_options(&worker_asked);
            let cancelled = worker_interaction.youtube_video_options(&worker_asked);
            let unavailable = worker_interaction.youtube_video_options(&worker_asked);
            (ok, cancelled, unavailable)
        });
        let chosen = YouTubeVideoOptions { title: "Edited".into(), description: "About it".into(), visibility: YouTubeVideoPrivacy::Unlisted };
        match rx.recv_blocking().unwrap() {
            PromptRequest::YouTube { options, reply } => {
                assert_eq!(options, asked);
                reply.send(PromptOutcome::Resolved(Some(chosen.clone()))).unwrap();
            }
            _ => panic!("expected YouTube"),
        }
        match rx.recv_blocking().unwrap() {
            PromptRequest::YouTube { reply, .. } => reply.send(PromptOutcome::Resolved(None)).unwrap(),
            _ => panic!("expected YouTube"),
        }
        match rx.recv_blocking().unwrap() {
            PromptRequest::YouTube { reply, .. } => reply.send(PromptOutcome::Unavailable).unwrap(),
            _ => panic!("expected YouTube"),
        }
        let (ok, cancelled, unavailable) = worker.join().unwrap();
        assert_eq!(ok, Some(chosen));
        assert_eq!(cancelled, None);
        assert_eq!(unavailable, Some(asked));
    }

    #[test]
    fn youtube_visibility_lists_the_enum_in_order() {
        let names = youtube_visibility_names();
        assert_eq!(names.len(), YouTubeVideoPrivacy::ALL.len());
        assert_eq!(names[YouTubeVideoPrivacy::Private.index()].as_ref(), tr(u::YouTubeVideoPrivacy_Private));
    }

    #[test]
    fn background_channel_handles_email_submit_cancel_and_unavailable() {
        let (tx, rx) = async_channel::unbounded::<PromptRequest>();
        let interaction = Arc::new(AppInteraction::with_sender(tx));

        let worker_interaction = interaction.clone();
        let worker = std::thread::spawn(move || {
            let sent = worker_interaction.email_dialog("prev@example.com", "Subj", "Body");
            let cancelled = worker_interaction.email_dialog("", "Subj", "Body");
            let unavailable = worker_interaction.email_dialog("", "Subj", "Body");
            (sent, cancelled, unavailable)
        });

        match rx.recv_blocking().unwrap() {
            PromptRequest::Email { to_email, subject, body, reply } => {
                assert_eq!(to_email, "prev@example.com");
                assert_eq!(subject, "Subj");
                assert_eq!(body, "Body");
                reply
                    .send(PromptOutcome::Resolved(Some(EmailPromptResult {
                        to_email: "next@example.com".into(),
                        subject: "Edited".into(),
                        body: "Edited body".into(),
                    })))
                    .unwrap();
            }
            _ => panic!("expected Email"),
        }
        match rx.recv_blocking().unwrap() {
            PromptRequest::Email { reply, .. } => {
                reply.send(PromptOutcome::Resolved(None)).unwrap();
            }
            _ => panic!("expected Email"),
        }
        match rx.recv_blocking().unwrap() {
            PromptRequest::Email { reply, .. } => {
                reply.send(PromptOutcome::Unavailable).unwrap();
            }
            _ => panic!("expected Email"),
        }

        let (sent, cancelled, unavailable) = worker.join().unwrap();
        assert_eq!(
            sent,
            Some(EmailPromptResult {
                to_email: "next@example.com".into(),
                subject: "Edited".into(),
                body: "Edited body".into(),
            })
        );
        assert_eq!(cancelled, None);
        assert_eq!(unavailable, None);
    }

    #[test]
    fn background_channel_handles_submit_cancel_and_unavailable() {
        let (tx, rx) = async_channel::unbounded::<PromptRequest>();
        let interaction = Arc::new(AppInteraction::with_sender(tx));

        let worker_interaction = interaction.clone();
        let worker = std::thread::spawn(move || {
            let a = worker_interaction.input_box("Key", "def");
            let b = worker_interaction.input_box("Key", "def");
            let c = worker_interaction.input_box("Key", "def");
            let d = worker_interaction.select(&["x".into(), "y".into()]);
            let e = worker_interaction.select(&["x".into(), "y".into()]);
            let f = worker_interaction.select(&["x".into(), "y".into()]);
            worker_interaction.output_box("Out", "text");
            worker_interaction.output_box("Out", "");
            (a, b, c, d, e, f)
        });

        // 1. InputBox OK
        match rx.recv_blocking().unwrap() {
            PromptRequest::InputBox { title, default, reply, .. } => {
                assert_eq!(title, "Key");
                assert_eq!(default, "def");
                reply.send(PromptOutcome::Resolved(Some("custom".into()))).unwrap();
            }
            _ => panic!("expected InputBox"),
        }
        // 2. InputBox Cancel -> None
        match rx.recv_blocking().unwrap() {
            PromptRequest::InputBox { reply, .. } => {
                reply.send(PromptOutcome::Resolved(None)).unwrap();
            }
            _ => panic!("expected InputBox"),
        }
        // 3. InputBox Unavailable -> fallback to default
        match rx.recv_blocking().unwrap() {
            PromptRequest::InputBox { reply, .. } => {
                reply.send(PromptOutcome::Unavailable).unwrap();
            }
            _ => panic!("expected InputBox"),
        }
        // 4. Select OK
        match rx.recv_blocking().unwrap() {
            PromptRequest::Select { values, reply } => {
                assert_eq!(values, vec!["x", "y"]);
                reply.send(PromptOutcome::Resolved(Some("y".into()))).unwrap();
            }
            _ => panic!("expected Select"),
        }
        // 5. Select Cancel -> None
        match rx.recv_blocking().unwrap() {
            PromptRequest::Select { reply, .. } => {
                reply.send(PromptOutcome::Resolved(None)).unwrap();
            }
            _ => panic!("expected Select"),
        }
        // 6. Select Unavailable -> fallback to first option
        match rx.recv_blocking().unwrap() {
            PromptRequest::Select { reply, .. } => {
                reply.send(PromptOutcome::Unavailable).unwrap();
            }
            _ => panic!("expected Select"),
        }
        // 7. OutputBox with non-empty text (empty output_box should not send a request)
        match rx.recv_blocking().unwrap() {
            PromptRequest::OutputBox { title, text, reply } => {
                assert_eq!(title, "Out");
                assert_eq!(text, "text");
                reply.send(PromptOutcome::Resolved(())).unwrap();
            }
            _ => panic!("expected OutputBox"),
        }
        assert!(rx.try_recv().is_err());

        let (a, b, c, d, e, f) = worker.join().unwrap();
        assert_eq!(a.as_deref(), Some("custom"));
        assert_eq!(b, None);
        assert_eq!(c.as_deref(), Some("def"));
        assert_eq!(d.as_deref(), Some("y"));
        assert_eq!(e, None);
        assert_eq!(f.as_deref(), Some("x"));
    }

    fn picker_option(id: &str, name: &str, uploader: &str) -> InstancePickerOption {
        InstancePickerOption { id: id.to_string(), name: name.to_string(), uploader: uploader.to_string() }
    }

    fn picker_prompt(instances: &[InstancePickerOption]) -> InstancePickerPrompt {
        InstancePickerPrompt {
            file_name: "clip.mp4".to_string(),
            route_label: "Videos".to_string(),
            target_name: "Broken target".to_string(),
            reason: "its settings are missing".to_string(),
            compatible_instances: instances.to_vec(),
        }
    }

    #[test]
    fn instance_picker_state_stays_unconfirmed_until_a_row_is_selected() {
        let instances = vec![picker_option("id1", "First", "Imgur"), picker_option("id2", "Second", "S3")];
        let mut state = InstancePickerPromptState::new(&picker_prompt(&instances));

        // No row is preselected: confirming or cancelling right away sends nothing, never the first row.
        assert_eq!(state.selected_id(), None);
        assert_eq!(state.confirm(), None);
        assert_eq!(state.cancel(), None);

        // Moving (either direction) or clicking selects a row; confirm then yields that row's id only.
        state.move_selection(-1);
        assert_eq!(state.selected_id().as_deref(), Some("id1"));
        state.move_selection(1);
        assert_eq!(state.confirm().as_deref(), Some("id2"));
        state.move_selection(99);
        assert_eq!(state.confirm().as_deref(), Some("id2"));
        state.move_selection(-99);
        assert_eq!(state.confirm().as_deref(), Some("id1"));

        state.select_index(1);
        assert_eq!(state.confirm().as_deref(), Some("id2"));
        state.select_index(99);
        assert_eq!(state.confirm().as_deref(), Some("id2"));

        // Cancelling never sends anywhere, whatever is selected.
        assert_eq!(state.cancel(), None);
    }

    #[test]
    fn instance_picker_state_empty_list_gives_none() {
        let mut state = InstancePickerPromptState::new(&picker_prompt(&[]));
        assert!(state.is_empty());
        assert_eq!(state.selected_id(), None);
        assert_eq!(state.confirm(), None);
        state.move_selection(1);
        state.select_index(0);
        assert_eq!(state.confirm(), None);
        assert_eq!(state.cancel(), None);
    }

    #[test]
    fn headless_pick_instance_returns_none() {
        let interaction = AppInteraction::headless();
        assert_eq!(interaction.pick_instance(&picker_prompt(&[picker_option("id1", "First", "Imgur")])), None);
        // No compatible instances: still nothing to send.
        assert_eq!(interaction.pick_instance(&picker_prompt(&[])), None);
    }

    #[test]
    fn pick_instance_without_a_foreground_channel_returns_none() {
        let (tx, rx) = async_channel::unbounded();
        drop(rx);
        let interaction = AppInteraction::with_sender(tx);
        assert_eq!(interaction.pick_instance(&picker_prompt(&[picker_option("id1", "First", "Imgur")])), None);
    }

    #[test]
    fn background_channel_pick_instance_requires_an_explicit_confirm() {
        let (tx, rx) = async_channel::unbounded::<PromptRequest>();
        let interaction = Arc::new(AppInteraction::with_sender(tx));

        // An empty compatible list never opens a window: no request is sent at all.
        assert_eq!(interaction.pick_instance(&picker_prompt(&[])), None);
        assert!(rx.try_recv().is_err());

        let instances = vec![picker_option("id1", "First", "Imgur"), picker_option("id2", "Second", "S3")];
        let prompt = picker_prompt(&instances);
        let worker_interaction = interaction.clone();
        let worker = std::thread::spawn(move || {
            let unavailable = worker_interaction.pick_instance(&prompt);
            let dropped = worker_interaction.pick_instance(&prompt);
            let confirmed = worker_interaction.pick_instance(&prompt);
            let cancelled = worker_interaction.pick_instance(&prompt);
            (unavailable, dropped, confirmed, cancelled)
        });

        // 1. No window could be shown -> None.
        match rx.recv_blocking().unwrap() {
            PromptRequest::PickInstance { prompt, reply } => {
                assert_eq!(prompt.file_name, "clip.mp4");
                assert_eq!(prompt.route_label, "Videos");
                assert_eq!(prompt.target_name, "Broken target");
                assert_eq!(prompt.reason, "its settings are missing");
                assert_eq!(prompt.compatible_instances, instances);
                reply.send(PromptOutcome::Unavailable).unwrap();
            }
            _ => panic!("expected PickInstance"),
        }
        // 2. The reply channel is dropped without an answer -> None.
        match rx.recv_blocking().unwrap() {
            PromptRequest::PickInstance { reply, .. } => drop(reply),
            _ => panic!("expected PickInstance"),
        }
        // 3. The user confirmed the selected row -> that row's id.
        match rx.recv_blocking().unwrap() {
            PromptRequest::PickInstance { reply, .. } => {
                reply.send(PromptOutcome::Resolved(Some("id2".into()))).unwrap();
            }
            _ => panic!("expected PickInstance"),
        }
        // 4. Cancel -> None.
        match rx.recv_blocking().unwrap() {
            PromptRequest::PickInstance { reply, .. } => {
                reply.send(PromptOutcome::Resolved(None)).unwrap();
            }
            _ => panic!("expected PickInstance"),
        }

        let (unavailable, dropped, confirmed, cancelled) = worker.join().unwrap();
        assert_eq!(unavailable, None);
        assert_eq!(dropped, None);
        assert_eq!(confirmed.as_deref(), Some("id2"));
        assert_eq!(cancelled, None);
        assert!(rx.try_recv().is_err());
    }
}
