//! The OCR window's "Retry scan in" control: reads the image again trusting that it is in the chosen language, whose
//! script model ([`crate::ocr_models`]) is downloaded first when it is not there. Nothing is downloaded without a click.

use super::*;
use crate::ocr_models::{self, Download, Downloads};
use serde_json::Value;
use sharex_ocr::{CYRILLIC_MODEL, DownloadableModel, KOREAN_MODEL};
use std::sync::atomic::Ordering;

/// The setting that remembers the language chosen last.
const CHOICE: &str = "OcrRetryLanguage";

struct Language {
    code: &'static str,
    /// In the language itself and in English, so it reads the same whatever ShareX is set to (as ShareX's own language
    /// list is).
    name: &'static str,
    model: &'static DownloadableModel,
}

const fn cyrillic(code: &'static str, name: &'static str) -> Language {
    Language { code, name, model: &CYRILLIC_MODEL }
}

/// The languages a model can be chosen for (PaddleOCR's PP-OCRv5 lists), the common ones first. A language of another
/// script is one more line here, with its model.
const LANGUAGES: [Language; 34] = [
    cyrillic("ru", "Русский (Russian)"),
    cyrillic("uk", "Українська (Ukrainian)"),
    cyrillic("be", "Беларуская (Belarusian)"),
    cyrillic("bg", "Български (Bulgarian)"),
    cyrillic("sr", "Српски (Serbian, Cyrillic)"),
    cyrillic("mk", "Македонски (Macedonian)"),
    cyrillic("mo", "Молдовеняскэ (Moldovan)"),
    cyrillic("mn", "Монгол (Mongolian)"),
    cyrillic("kk", "Қазақша (Kazakh)"),
    cyrillic("ky", "Кыргызча (Kyrgyz)"),
    cyrillic("tg", "Тоҷикӣ (Tajik)"),
    Language { code: "ko", name: "한국어 (Korean)", model: &KOREAN_MODEL },
    // Under "More".
    cyrillic("tt", "Татарча (Tatar)"),
    cyrillic("ba", "Башҡортса (Bashkir)"),
    cyrillic("cv", "Чӑвашла (Chuvash)"),
    cyrillic("chm", "Марий (Mari)"),
    cyrillic("udm", "Удмурт (Udmurt)"),
    cyrillic("kv", "Коми (Komi)"),
    cyrillic("os", "Ирон (Ossetian)"),
    cyrillic("ce", "Нохчийн (Chechen)"),
    cyrillic("inh", "ГӀалгӀай (Ingush)"),
    cyrillic("av", "Авар (Avar)"),
    cyrillic("dar", "Дарган (Dargin)"),
    cyrillic("lbe", "Лакку (Lak)"),
    cyrillic("lez", "Лезги (Lezgin)"),
    cyrillic("tab", "Табасаран (Tabasaran)"),
    cyrillic("kbd", "Къэбэрдей (Kabardian)"),
    cyrillic("ady", "Адыгэ (Adyghe)"),
    cyrillic("ab", "Аԥсуа (Abkhazian)"),
    cyrillic("bua", "Буряад (Buryat)"),
    cyrillic("xal", "Хальмг (Kalmyk)"),
    cyrillic("tyv", "Тыва (Tuvan)"),
    cyrillic("sah", "Саха (Sakha)"),
    cyrillic("kaa", "Қарақалпақ (Karakalpak)"),
];

/// How many of [`LANGUAGES`] are listed before "More" is chosen.
const COMMON: usize = 12;

/// The language to offer: the one chosen last, else the first of ShareX's and the system's language that is listed,
/// else Russian.
fn preferred(saved: &str, shown_in: &str, system: &str) -> usize {
    let listed = |code: &str| LANGUAGES.iter().position(|language| language.code == code);
    let primary = |culture: &str| culture.split(['-', '_']).next().unwrap_or_default().to_ascii_lowercase();
    listed(saved).or_else(|| listed(&primary(shown_in))).or_else(|| listed(&primary(system))).unwrap_or(0)
}

pub(super) struct Languages {
    selected: usize,
    pub(super) open: bool,
    /// The whole list was asked for.
    more: bool,
    /// A download a click here asked for: the language to read the image in when its model arrives, and the text then.
    waiting: Option<(usize, String)>,
    /// The model the text shown was read with by request.
    pub(super) trusted: Option<&'static DownloadableModel>,
    missing: Vec<&'static DownloadableModel>,
    installed: u64,
}

impl Languages {
    pub(super) fn new(window: &mut Window, cx: &mut Context<OcrWindow>) -> (Self, Subscription) {
        // Made here, once: later reads must not take the global for writing, which tells its observers to draw again.
        let installed = cx.default_global::<Downloads>().installed;
        let downloads = cx.observe_global_in::<Downloads>(window, OcrWindow::downloads_changed);
        let saved = AppState::get(cx).config.other_str(CHOICE);
        let selected = preferred(&saved, sharex_l10n::language(), &crate::sys::system_language());
        let mut languages = Self { selected, open: false, more: false, waiting: None, trusted: None, missing: Vec::new(), installed };
        languages.refresh(cx);
        (languages, downloads)
    }

    /// Looks for the models again: after a reading or a download.
    pub(super) fn refresh(&mut self, cx: &App) {
        self.missing = sharex_ocr::missing_models(&AppState::get(cx).paths.models_folder());
    }

    /// The window has another image, which a download asked for before is not for.
    pub(super) fn image_replaced(&mut self) {
        self.waiting = None;
    }

    fn is_missing(&self, model: &DownloadableModel) -> bool {
        self.missing.iter().any(|missing| missing.name == model.name)
    }

    /// A retry in a language: the model to read with now, or none when it has to be downloaded first and is waited
    /// for. Either way a retry asked for before is over, so its download can't replace this one's text later.
    fn ask(&mut self, index: usize, text: String) -> Option<&'static DownloadableModel> {
        let model = LANGUAGES[index].model;
        let missing = self.is_missing(model);
        self.waiting = missing.then_some((index, text));
        (!missing).then_some(model)
    }
}

impl OcrWindow {
    fn downloads_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let installed = cx.global::<Downloads>().installed;
        if installed != self.languages.installed {
            self.languages.installed = installed;
            self.languages.refresh(cx);
            match self.languages.waiting.take() {
                // Edits made since the click are not overwritten: "Retry" is there, and asks.
                Some((index, text)) if !self.languages.is_missing(LANGUAGES[index].model) => {
                    if !self.text_edited(cx) || self.text.read(cx).value().as_ref() == text {
                        self.recognize_in(Some(LANGUAGES[index].model), window, cx);
                    }
                }
                // A model another window downloaded: read again, unless there was nothing left to find or the user has
                // changed the text.
                waiting => {
                    self.languages.waiting = waiting;
                    if self.result.as_ref().is_none_or(|result| result.may_miss_text) && !self.text_edited(cx) {
                        self.recognize_in(self.languages.trusted, window, cx);
                    }
                }
            }
        }
        // A download that was cancelled or failed is not waited for.
        if let Some((index, _)) = &self.languages.waiting
            && !matches!(cx.global::<Downloads>().get(LANGUAGES[*index].model), Some(Download::Running { .. }))
        {
            self.languages.waiting = None;
        }
        cx.notify();
    }

    /// The button: reads the image in the chosen language, after its download when the model is missing. Edited text is
    /// replaced only when the user agrees.
    fn retry_scan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.text_edited(cx) {
            return self.retry_scan_now(window, cx);
        }
        let question = sharex_ui::message_box::MessageBox::new(tr(t::OCRWindow_Replace_edited_text), "ShareX", sharex_ui::message_box::Buttons::YesNo)
            .icon(sharex_ui::message_box::Icon::Question);
        let (view, handle) = (cx.entity().downgrade(), window.window_handle());
        crate::message_box::show_over_active(
            question,
            move |answer, _, cx| {
                if answer == sharex_ui::message_box::DialogResult::Yes {
                    let _ = handle.update(cx, |_, window, cx| view.update(cx, |this, cx| this.retry_scan_now(window, cx)));
                }
            },
            cx,
        );
    }

    fn retry_scan_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.languages.selected;
        let text = self.text.read(cx).value().to_string();
        self.languages.refresh(cx);
        match self.languages.ask(index, text) {
            Some(model) => self.recognize_in(Some(model), window, cx),
            None if !AppState::get(cx).paths.sandbox => ocr_models::start(LANGUAGES[index].model, cx),
            None => {}
        }
        cx.notify();
    }

    fn language_combo(&mut self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let id = "ocr-language";
        let selected = self.languages.selected;
        let all = self.languages.more || selected >= COMMON;
        let mut names: Vec<SharedString> = LANGUAGES[..if all { LANGUAGES.len() } else { COMMON }].iter().map(|l| l.name.into()).collect();
        if !all {
            names.push(tr(t::OCRWindow_More).into());
        }
        let open = self.languages.open;
        let select = Rc::new(fields::by_value(cx, move |this: &mut Self, index: usize, _, cx| {
            if !all && index == COMMON {
                // The list stays open, now with every language.
                this.languages.more = true;
                this.languages.open = true;
            } else {
                this.languages.open = false;
                this.languages.selected = index;
                AppState::get_mut(cx).config.set_other(CHOICE, Value::String(LANGUAGES[index].code.into()));
            }
            cx.notify();
        }));
        let set_open = fields::by_value(cx, |this: &mut Self, open: bool, _, cx| {
            this.languages.open = open;
            cx.notify();
        });
        let nav = combo::state(id, window, cx);
        let keys = ComboKeys::new(open, names.clone(), Some(selected), set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        });
        let trigger = sharex_ui::a11y::name(fields::combo(id, Some(LANGUAGES[selected].name.into()), "", true, p), tr(t::OCRWindow_Retry_scan_in))
            .font_weight(FontWeight::SEMIBOLD)
            .on_click(cx.listener(move |this, e, _, cx| {
                if sharex_ui::dismiss::just_closed(id, e) {
                    return;
                }
                this.languages.open = !this.languages.open;
                cx.notify();
            }));
        let mut el = div().relative().flex_1().min_w(px(170.0)).flex().child(combo::keyboard(trigger, &nav, keys, p, window, cx).flex_1().min_w_0());
        if open {
            let list = form::combo_list(format!("{id}-list"), names, selected, 240.0, nav.read(cx).list(), p, move |i, w, cx| select(i, w, cx));
            el = sharex_ui::combo::with_drop_down(el, list, 3);
        }
        el.into_any_element()
    }

    /// The control under the text, with the download it asked for.
    pub(super) fn retry_strip(&mut self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let model = LANGUAGES[self.languages.selected].model;
        let name = LANGUAGES[self.languages.selected].name;
        let missing = self.languages.is_missing(model);
        let download = cx.global::<Downloads>().get(model);
        let running = match download {
            Some(Download::Running { received, .. }) => Some(received.load(Ordering::Relaxed) as f32 * 100.0 / model.size() as f32),
            _ => None,
        };
        let failed = matches!(download, Some(Download::Failed));
        let hint = !self.busy && self.result.as_ref().is_some_and(|result| result.may_miss_text);
        // The sandbox writes nothing, so it can't download.
        let enabled = !self.busy && !(missing && AppState::get(cx).paths.sandbox);
        let label: SharedString = if missing {
            tr(t::OCRWindow_Download_and_retry).replace("{0}", &(model.size() / 1_000_000).to_string()).into()
        } else {
            tr(t::OCRWindow_Retry).into()
        };
        let button = running.is_none().then(|| {
            sharex_ui::a11y::name(dialog::button_for("ocr-retry-scan", ButtonContent::Text, enabled, p), label.clone())
                .flex_grow(1.0)
                .child(label)
                .when(enabled, |d| d.on_click(cx.listener(|this, _, w, cx| this.retry_scan(w, cx))))
        });
        let row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(div().flex_none().child(tr(t::OCRWindow_Retry_scan_in)))
            .child(self.language_combo(p, window, cx))
            .children(button);
        let progress = running.map(|percent| {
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
                        .child(sharex_ui::line_text::wrapping(tr(t::OCRWindow_Downloading_language).replace("{0}", name)))
                        .child(Progress::new("ocr-download-progress").value(percent).color(hsla(p.accent_text)).h(px(5.0))),
                )
                .child(
                    sharex_ui::a11y::name(dialog::button("ocr-cancel-download", p), tr(t::OCRWindow_Cancel))
                        .flex_none()
                        .child(tr(t::OCRWindow_Cancel))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            ocr_models::cancel(model, cx);
                            cx.notify();
                        })),
                )
        });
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
            .when(hint, |d| d.child(sharex_ui::line_text::wrapping(tr(t::OCRWindow_Try_another_language))))
            .when(failed, |d| d.child(sharex_ui::line_text::wrapping(tr(t::OCRWindow_Language_download_failed).replace("{0}", name))))
            .child(row)
            .children(progress)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_offered_first() {
        let code = |saved, shown_in, system| LANGUAGES[preferred(saved, shown_in, system)].code;
        assert_eq!(code("", "en", "en-US"), "ru");
        assert_eq!(code("", "uk", "en-US"), "uk");
        assert_eq!(code("", "en", "ko-KR"), "ko");
        assert_eq!(code("", "ko-KR", "uk-UA"), "ko");
        // Romanian is written with Latin letters, not the Cyrillic of Moldovan.
        assert_eq!(code("", "ro", "ro-RO"), "ru");
        // The one chosen last wins, and one no longer listed is ignored.
        assert_eq!(code("kk", "uk", "uk-UA"), "kk");
        assert_eq!(code("zz", "en", "bg-BG"), "bg");
    }

    #[test]
    fn a_newer_retry_replaces_the_one_waiting_for_a_download() {
        let at = |code| LANGUAGES.iter().position(|language| language.code == code).unwrap();
        let mut languages =
            Languages { selected: 0, open: false, more: false, waiting: None, trusted: None, missing: vec![&KOREAN_MODEL], installed: 0 };
        assert!(languages.ask(at("ko"), "text".into()).is_none());
        assert_eq!(languages.waiting, Some((at("ko"), "text".into())));
        assert_eq!(languages.ask(at("ru"), "text".into()).map(|model| model.name), Some(CYRILLIC_MODEL.name));
        assert_eq!(languages.waiting, None);
    }

    #[test]
    fn every_language_is_listed_once() {
        let codes: std::collections::HashSet<_> = LANGUAGES.iter().map(|language| language.code).collect();
        assert_eq!(codes.len(), LANGUAGES.len());
        assert_eq!(LANGUAGES[COMMON - 1].code, "ko");
    }
}
