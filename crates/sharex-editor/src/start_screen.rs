//! The start screen (`StartScreenDialogView`), shown when the editor opens without an image: create a new image, open
//! a file, load from the clipboard or a URL, exit, or open a recent file.

use crate::view::{EditorView, Modal};
use gpui::component::input::{Input, InputState};
use gpui::{div, prelude::FluentBuilder, px, AnyElement, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window};
use sharex_l10n::{image_editor as s, tr};
use sharex_theme::Palette;
use sharex_ui::scroll_bar::ScrollBarExt as _;
use sharex_ui::{hsla, icon};
use std::path::PathBuf;
use std::sync::Arc;

/// The URL box's placeholder (`PlaceholderText`, not translated in the C# view either).
const URL_PLACEHOLDER: &str = "https://example.com/image.png";

/// Downloads a URL for "Load image from URL". The host provides it, so the editor itself has no HTTP client (Region
/// Capture, which uses this crate, must not depend on one).
pub type FetchUrl = Arc<dyn Fn(&str) -> anyhow::Result<Vec<u8>> + Send + Sync>;

#[derive(Default)]
pub(crate) struct StartScreen {
    url: Option<Entity<InputState>>,
    loading: bool,
    /// The image being downloaded: Cancel, or leaving the start screen, drops it, so it can't replace the image later.
    download: Option<gpui::Task<()>>,
    status: Option<String>,
    /// The recent files' `ScrollViewer`.
    scroll: gpui::ScrollHandle,
}

/// Whether `text` is an http or https URL (`StartScreenDialogViewModel.SubmitUrl`).
pub fn is_web_url(text: &str) -> bool {
    let t = text.trim().to_ascii_lowercase();
    (t.starts_with("http://") || t.starts_with("https://")) && t.len() > "https://".len()
}

/// The image on the clipboard.
pub(crate) fn clipboard_image(clipboard: &mut arboard::Clipboard) -> Option<image::RgbaImage> {
    let image = clipboard.get_image().ok()?;
    image::RgbaImage::from_raw(image.width as u32, image.height as u32, image.bytes.into_owned())
}

/// The first image file that reads among the files copied to the clipboard. The list is another program's: a network
/// share, a pipe or a device is not opened (#883).
pub(crate) fn clipboard_image_file(clipboard: &mut arboard::Clipboard) -> Option<(image::RgbaImage, PathBuf)> {
    let files = clipboard.get().file_list().ok()?;
    files
        .into_iter()
        .filter(|f| sharex_core::files::is_image_file(f) && sharex_core::clipboard_read::clipboard_file_is_readable(f))
        .find_map(|f| sharex_imaging::load_image(&f).ok().map(|image| (image, f)))
}

impl EditorView {
    /// Shows the start screen (`OnStartScreenRequested`).
    pub(crate) fn open_start_screen(&mut self, cx: &mut Context<Self>) {
        self.modal = Some(Modal::StartScreen(StartScreen::default()));
        cx.notify();
    }

    fn start_screen_mut(&mut self) -> Option<&mut StartScreen> {
        match &mut self.modal {
            Some(Modal::StartScreen(s)) => Some(s),
            _ => None,
        }
    }

    pub(crate) fn start_screen_open(&self) -> bool {
        matches!(self.modal, Some(Modal::StartScreen(_)))
    }

    pub(crate) fn start_status(&mut self, text: String, cx: &mut Context<Self>) {
        if let Some(s) = self.start_screen_mut() {
            s.status = Some(text);
            s.loading = false;
            s.download = None;
        }
        cx.notify();
    }

    /// Load image from clipboard (`OnLoadFromClipboardRequested`).
    fn start_from_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let copied = arboard::Clipboard::new().ok().and_then(|mut c| clipboard_image(&mut c).map(|i| (i, None)).or_else(|| clipboard_image_file(&mut c).map(|(i, p)| (i, Some(p)))));
        match copied {
            Some((image, path)) => {
                self.modal = None;
                self.load(image, path, window, cx);
            }
            None => self.start_status(tr(s::EditorView_ClipboardDoesNotContainImage).to_string(), cx),
        }
    }

    /// Load image from URL: shows the URL box, filled with a URL from the clipboard (`PrepareStartScreenUrlInputAsync`).
    fn start_show_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let clip = arboard::Clipboard::new().and_then(|mut c| c.get_text()).ok().filter(|t| is_web_url(t)).map(|t| t.trim().to_string()).unwrap_or_default();
        let state = cx.new(|cx| InputState::new(window, cx).default_value(clip));
        state.update(cx, |st, cx| st.focus(window, cx));
        if let Some(s) = self.start_screen_mut() {
            s.url = Some(state);
            s.status = None;
            s.loading = false;
            s.download = None;
        }
        cx.notify();
    }

    /// Load: downloads the image on a background thread (`OnLoadFromUrlRequested`).
    fn start_submit_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // One download at a time (`CanSubmitUrl`).
        let Some(url) = self.start_screen_mut().filter(|s| !s.loading).and_then(|s| s.url.clone()).map(|u| u.read(cx).value().trim().to_string()) else { return };
        if !is_web_url(&url) {
            self.start_status(tr(s::StartScreenDialogView_InvalidURL).to_string(), cx);
            return;
        }
        // A host that gives no downloader: the failure names the URL rather than an untranslated reason.
        let Some(fetch) = self.config.fetch_url.clone() else {
            self.start_status(tr(s::EditorView_FailedToDownloadImageFormat).replace("{0}", &url), cx);
            return;
        };
        let download = cx.spawn_in(window, async move |this, cx| {
            let result = sharex_ui::large_stack::spawn_fallible("editor-start-url", move || {
                let bytes = fetch(&url)?;
                let reader = image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format()?;
                anyhow::Ok(sharex_imaging::decode_oriented(reader, sharex_imaging::rotate_by_exif_orientation()))
            })
            .await;
            let _ = this.update_in(cx, |v, window, cx| match result {
                Ok(Ok(img)) => {
                    v.modal = None;
                    v.load(img, None, window, cx);
                }
                Ok(Err(_)) => v.start_status(tr(s::EditorView_UrlDoesNotPointToValidImage).to_string(), cx),
                Err(e) => v.start_status(tr(s::EditorView_FailedToDownloadImageFormat).replace("{0}", &e.to_string()), cx),
            });
        });
        if let Some(s) = self.start_screen_mut() {
            s.loading = true;
            s.status = None;
            s.download = Some(download);
        }
        cx.notify();
    }

    /// A recent file: opens it, or says it is gone and drops it (`OnLoadRecentFileRequested`).
    fn start_open_recent(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !path.exists() {
            let text = path.to_string_lossy().into_owned();
            self.editor.options.recent_image_files.retain(|p| *p != text);
            self.start_status(tr(s::EditorView_FileNoLongerExistsFormat).replace("{0}", &text), cx);
            return;
        }
        if let Some(s) = self.start_screen_mut() {
            s.loading = true;
            s.status = None;
        }
        cx.notify();
        self.open_file(path, window, cx);
    }

    /// `StartScreenDialogView`: 750px; actions on the left (350px), recent files on the right.
    pub(crate) fn start_screen_dialog(&self, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Some(Modal::StartScreen(st)) = &self.modal else { return None };
        let hover = hsla(p.control_background_hover);
        let action = |id: &'static str, icon_key: &'static str, label: sharex_l10n::Key| {
            div()
                .id(id)
                .h(px(42.0))
                .px(px(12.0))
                .flex()
                .items_center()
                .gap(px(12.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(hsla(p.border))
                .bg(hsla(p.control_background))
                .hover(move |s| s.bg(hover))
                .cursor_pointer()
                .child(icon(icon_key, 18.0, p.text))
                .child(tr(label))
        };
        let small_button = |id: &'static str, label: sharex_l10n::Key| {
            div().id(id).h(px(32.0)).px(px(18.0)).flex().items_center().rounded(px(4.0)).border_1().border_color(hsla(p.border)).bg(hsla(p.control_background)).hover(move |s| s.bg(hover)).cursor_pointer().child(tr(label))
        };

        let mut left = div().w(px(350.0)).p(px(14.0)).flex().flex_col().gap(px(6.0));
        if let Some(status) = &st.status {
            left = left.child(
                div()
                    .mb(px(4.0))
                    .p(px(12.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(hsla(p.task_cancel_border))
                    .bg(hsla(p.task_cancel_background))
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(icon(sharex_icons::app::CIRCLE_X, 18.0, p.text))
                    .child(div().flex_1().min_w_0().child(sharex_ui::line_text::wrapping(status.clone()))),
            );
        }
        left = left
            .child(action("start-new", sharex_icons::app::IMAGE_ADD, s::StartScreenDialogView_CreateNewImage).on_click(cx.listener(|this, _, window, cx| {
                this.modal = None;
                this.open_new_image_dialog(window, cx);
            })))
            .child(action("start-open", sharex_icons::app::FOLDER_OPEN, s::StartScreenDialogView_OpenImageFile).on_click(cx.listener(|this, _, window, cx| {
                this.modal = None;
                cx.notify();
                this.open(window, cx);
            })))
            .child(action("start-clipboard", sharex_icons::app::CLIPBOARD_PASTE, s::StartScreenDialogView_LoadImageFromClipboard).on_click(cx.listener(|this, _, window, cx| this.start_from_clipboard(window, cx))))
            .child(action("start-url", sharex_icons::app::LINK, s::StartScreenDialogView_LoadImageFromURL).on_click(cx.listener(|this, _, window, cx| this.start_show_url(window, cx))));
        if let Some(url) = &st.url {
            let loading = st.loading;
            left = left.child(
                div()
                    .my(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        sharex_ui::form::text_box_frame_for(&gpui::Focusable::focus_handle(url, cx), !loading, p)
                            .relative()
                            .child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(url).appearance(false).px_0(), URL_PLACEHOLDER), url))
                            .children(sharex_ui::fields::watermark(url, URL_PLACEHOLDER, 8.0, cx)),
                    )
                    .when(loading, |d| d.child(div().h(px(4.0)).rounded(px(2.0)).bg(sharex_ui::accent_gradient(p))))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(6.0))
                            .child(small_button("start-url-load", s::StartScreenDialogView_Load).on_click(cx.listener(|this, _, window, cx| this.start_submit_url(window, cx))))
                            .child(small_button("start-url-cancel", s::StartScreenDialogView_Cancel).on_click(cx.listener(|this, _, _, cx| {
                                if let Some(s) = this.start_screen_mut() {
                                    s.url = None;
                                    s.loading = false;
                                    s.download = None;
                                }
                                cx.notify();
                            }))),
                    ),
            );
        }
        // New from screenshot, when the host can capture (`CanCaptureRegion`, `CanCaptureFullscreen`).
        if self.config.services.capture_region.is_some() {
            left = left.child(action("start-region", sharex_icons::app::REGION, s::EditorView_NewFromScreenshotRegionEllipsis).on_click(cx.listener(|this, _, window, cx| this.new_from_screenshot(true, window, cx))));
        }
        if self.config.services.capture_fullscreen.is_some() {
            left = left.child(action("start-fullscreen", sharex_icons::app::FULLSCREEN, s::EditorView_NewFromScreenshotFullScreen).on_click(cx.listener(|this, _, window, cx| this.new_from_screenshot(false, window, cx))));
        }
        left = left.child(action("start-exit", sharex_icons::app::EXIT, s::StartScreenDialogView_Exit).on_click(cx.listener(|this, _, window, cx| {
            this.modal = None;
            this.request_close(window, cx);
        })));

        let recent = self.editor.options.recent_image_files.clone();
        // The paths shaped in the 12px UI font, to trim them.
        let font = sharex_ui::fonts::font(sharex_ui::Theme::get(cx).font_family);
        let shaper = sharex_ui::fonts::Shaper::new(cx);
        let mut list = div().flex().flex_col().gap(px(4.0));
        if recent.is_empty() {
            list = list.child(
                div().p(px(12.0)).rounded(px(4.0)).border_1().border_color(hsla(p.border)).bg(hsla(p.background_popup)).text_color(hsla(p.text_secondary)).child(sharex_ui::line_text::wrapping(tr(s::StartScreenDialogView_NoRecentImageFiles))),
            );
        }
        for (i, path) in recent.into_iter().enumerate() {
            let tip: gpui::SharedString = path.clone().into();
            // The row is 750 - 350 wide, less the border, its 14px margins and the button's padding and border.
            let shown = sharex_ui::fonts::leading_ellipsis(&path, 343.0, |t| shaper.width(t, &font, 12.0));
            let target = PathBuf::from(&path);
            list = list.child(
                div()
                    .id(("start-recent", i))
                    .h(px(36.0))
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(hsla(p.border))
                    .bg(hsla(p.control_background))
                    .hover(move |s| s.bg(hover))
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .tooltip(move |w, cx| sharex_ui::tooltip::Tooltip::view(tip.clone(), w, cx))
                    .child(shown)
                    .on_click(cx.listener(move |this, _, window, cx| this.start_open_recent(target.clone(), window, cx))),
            );
        }
        let right = div()
            .flex_1()
            .min_w_0()
            .border_l_1()
            .border_color(hsla(p.border))
            .flex()
            .flex_col()
            .child(
                div()
                    .mx(px(14.0))
                    .mt(px(14.0))
                    .mb(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(icon(sharex_icons::app::HISTORY, 14.0, p.text_secondary))
                    .child(div().text_size(px(12.0)).text_color(hsla(p.text_secondary)).child(tr(s::StartScreenDialogView_RecentFiles))),
            )
            // The recent files' `ScrollViewer`: vertical bar `Auto`, a wheel notch 50px.
            .child(
                div()
                    .id("start-recent-list")
                    .mx(px(14.0))
                    .mb(px(14.0))
                    .overflow_y_scroll()
                    .track_scroll(&st.scroll)
                    .child(list)
                    .vertical_scroll_bar(&st.scroll, cx),
            );

        let dialog = div()
            .id("start-screen")
            // A file dropped on the start screen is opened, as there is no image to insert it in yet (`OnDrop`).
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
                let paths = paths.paths();
                if let Some(path) = paths.iter().find(|p| sharex_core::files::is_image_file(p)).or(paths.first()) {
                    this.start_open_recent(path.clone(), window, cx);
                }
            }))
            .w(px(750.0))
            .bg(hsla(p.background_panel))
            .border_1()
            .border_color(hsla(p.border))
            .rounded(px(4.0))
            .overflow_hidden()
            // ShareX declares `BoxShadow="0 8 24 0 #50000000"`, but it does not show around the dialog in the modal host, so
            // there is none here either.
            .flex()
            .flex_col()
            .child(
                div()
                    .bg(hsla(p.background_toolbar))
                    .border_b_1()
                    .border_color(hsla(p.border))
                    .px(px(14.0))
                    .py(px(8.0))
                    .flex()
                    .items_center()
                    // The title is a TextBlock, so the global style makes it semibold.
                    .child(div().flex_1().text_size(px(15.0)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr(s::StartScreenDialogView_Title)))
                    .child(
                        // `Button.toolbar-button`, 32 x 32: the standard button frame.
                        sharex_ui::a11y::name(sharex_ui::controls::button_frame("start-close", p, false, false), tr(sharex_l10n::main::ActionsToolbarWindow_Close))
                            .size(px(32.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .child(icon(sharex_icons::app::CLOSE, 16.0, p.text))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.modal = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(div().flex().child(left).child(right));
        Some(sharex_ui::dialog::modal(dialog, p, |_, _| {}).into_any_element())
    }
}

impl EditorView {
    /// Enter on the start screen loads the URL when its box is open.
    pub(crate) fn start_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.start_screen_mut().is_some_and(|s| s.url.is_some() && !s.loading) {
            self.start_submit_url(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_urls() {
        assert!(is_web_url("https://example.com/a.png"));
        assert!(is_web_url(" HTTP://x.y "));
        assert!(!is_web_url("ftp://x.y/a.png"));
        assert!(!is_web_url("https://"));
        assert!(!is_web_url("C:\\a.png"));
    }
}
