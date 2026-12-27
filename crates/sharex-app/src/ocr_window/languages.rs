//! The OCR window's offer to download the script models that are not installed ([`crate::ocr_models`]): a quiet line
//! above the options when text may have been missed, which can be dismissed for good, and a button beside "Result"
//! that opens it at any time. Nothing is downloaded without a click.

use super::*;
use crate::ocr_models::{self, Download, Downloads};
use serde_json::Value;
use sharex_ocr::DownloadableModel;
use std::sync::atomic::Ordering;

/// The setting that remembers the line was dismissed.
const DISMISSED: &str = "OcrModelsHintDismissed";

pub(super) struct Languages {
    /// The models that could be downloaded.
    missing: Vec<&'static DownloadableModel>,
    /// Opened with the button.
    open: bool,
    /// A download was asked for in this window, so its image is read again when a model arrives.
    asked: bool,
    installed: u64,
}

impl Languages {
    pub(super) fn new(window: &mut Window, cx: &mut Context<OcrWindow>) -> (Self, Subscription) {
        // Made here, once: later reads must not take the global for writing, which tells its observers to draw again.
        let installed = cx.default_global::<Downloads>().installed;
        let downloads = cx.observe_global_in::<Downloads>(window, OcrWindow::downloads_changed);
        let mut languages = Self { missing: Vec::new(), open: false, asked: false, installed };
        languages.refresh(cx);
        (languages, downloads)
    }

    /// Looks for the models again: after a reading or a download.
    pub(super) fn refresh(&mut self, cx: &App) {
        let paths = &AppState::get(cx).paths;
        // The sandbox writes nothing.
        self.missing = if paths.sandbox { Vec::new() } else { sharex_ocr::missing_models(&paths.models_folder()) };
    }
}

fn name(model: &DownloadableModel) -> &'static str {
    if model.name == sharex_ocr::KOREAN_MODEL.name { tr(t::OCRWindow_Korean) } else { tr(t::OCRWindow_Russian_and_other_Cyrillic) }
}

fn name_and_size(model: &DownloadableModel) -> String {
    tr(t::OCRWindow_Language_and_size).replace("{0}", name(model)).replace("{1}", &(model.size() / 1_000_000).to_string())
}

impl OcrWindow {
    fn downloads_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let installed = cx.global::<Downloads>().installed;
        if installed != self.languages.installed {
            self.languages.installed = installed;
            self.languages.refresh(cx);
            // Read the same image again, unless there was nothing left to find in a window that did not ask, or the
            // user has changed the text.
            let wanted = self.languages.asked || self.result.as_ref().is_none_or(|result| result.may_miss_text);
            if wanted && !self.text_edited(cx) {
                self.recognize(window, cx);
            }
            // Answered once nothing this window could have asked for still runs.
            let downloads = cx.global::<Downloads>();
            if !self.languages.missing.iter().any(|model| matches!(downloads.get(model), Some(Download::Running { .. }))) {
                self.languages.asked = false;
            }
        }
        cx.notify();
    }

    /// Whether the last reading calls for the line, and it was never dismissed.
    fn download_hint(&self, cx: &App) -> bool {
        self.result.as_ref().is_some_and(|result| result.may_miss_text) && !AppState::get(cx).config.other_bool(DISMISSED, false)
    }

    /// The button beside "Result", while there is something to download.
    pub(super) fn download_entry(&mut self, cx: &mut Context<Self>) -> Option<sharex_ui::controls::IconButton> {
        (!self.languages.missing.is_empty()).then(|| {
            icon_button("ocr-languages", i::DOWNLOAD, tr(t::OCRWindow_Download_more_languages), true).on_click(cx.listener(|this, _, _, cx| {
                this.languages.open = !this.languages.open;
                cx.notify();
            }))
        })
    }

    fn dismiss_downloads(&mut self, cx: &mut Context<Self>) {
        if self.download_hint(cx) {
            AppState::get_mut(cx).config.set_other(DISMISSED, Value::Bool(true));
        }
        self.languages.open = false;
        cx.default_global::<Downloads>().clear_failures();
        cx.notify();
    }

    fn download(&mut self, model: &'static DownloadableModel, cx: &mut Context<Self>) {
        self.languages.asked = true;
        ocr_models::start(model, cx);
        cx.notify();
    }

    pub(super) fn downloads_strip(&mut self, p: &Palette, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if self.languages.missing.is_empty() {
            return None;
        }
        let hint = self.download_hint(cx);
        let downloads = cx.global::<Downloads>();
        if !(hint || self.languages.open || !downloads.is_empty()) {
            return None;
        }
        let message = if hint { tr(t::OCRWindow_Some_text_may_be_missing) } else { tr(t::OCRWindow_Download_more_languages) };
        // A download that runs is stopped with its own button, so the line stays while one does.
        let running = self.languages.missing.iter().any(|model| matches!(cx.global::<Downloads>().get(model), Some(Download::Running { .. })));
        let header = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(div().flex_1().min_w_0().child(sharex_ui::line_text::wrapping(message)))
            .when(!running, |d| {
                d.child(icon_button("ocr-dismiss-languages", i::CLOSE, tr(t::OCRWindow_Dismiss), true).on_click(cx.listener(|this, _, _, cx| this.dismiss_downloads(cx))))
            });
        let rows: Vec<_> = self.languages.missing.clone().into_iter().enumerate().map(|(index, model)| self.download_row(index, model, p, cx)).collect();
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .px(px(18.0))
                .py(px(10.0))
                .scaled_border_t(1.0)
                .border_color(hsla(p.separator))
                .font_weight(FontWeight::NORMAL)
                .text_color(hsla(p.text_secondary))
                .child(header)
                .children(rows),
        )
    }

    fn download_row(&mut self, index: usize, model: &'static DownloadableModel, p: &Palette, cx: &mut Context<Self>) -> gpui::AnyElement {
        match cx.global::<Downloads>().get(model) {
            Some(Download::Running { received, .. }) => {
                let percent = received.load(Ordering::Relaxed) as f32 * 100.0 / model.size() as f32;
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(sharex_ui::line_text::wrapping(tr(t::OCRWindow_Downloading_language).replace("{0}", name(model))))
                            .child(Progress::new(("ocr-download-progress", index)).value(percent).color(hsla(p.accent_text)).h(px(5.0))),
                    )
                    .child(language_button(("ocr-cancel-download", index), tr(t::OCRWindow_Cancel).into(), p).on_click(cx.listener(move |_, _, _, cx| {
                        ocr_models::cancel(model, cx);
                        cx.notify();
                    })))
                    .into_any_element()
            }
            Some(Download::Failed) => div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().min_w_0().child(sharex_ui::line_text::wrapping(tr(t::OCRWindow_Language_download_failed).replace("{0}", name(model)))))
                    .child(language_button(("ocr-retry-download", index), tr(t::OCRWindow_Retry).into(), p).on_click(cx.listener(move |this, _, _, cx| this.download(model, cx))))
                    .into_any_element(),
            None => div()
                .flex()
                .child(language_button(("ocr-download", index), name_and_size(model).into(), p).on_click(cx.listener(move |this, _, _, cx| this.download(model, cx))))
                .into_any_element(),
        }
    }
}

fn language_button(id: (&'static str, usize), label: SharedString, p: &Palette) -> gpui::Stateful<gpui::Div> {
    sharex_ui::a11y::name(dialog::button(id, p), label.clone()).flex_none().min_h(px(32.0)).child(label)
}
