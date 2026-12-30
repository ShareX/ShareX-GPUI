//! The font family picker popup (`FontFamilyPickerDropdown`): a search box over the installed fonts, each shown in its
//! own font. Enter picks the first match; Escape clears the search, or closes the popup when it is empty.

use gpui::component::input::{Input, InputEvent, InputState};
use gpui::{
    div, prelude::FluentBuilder, px, uniform_list, AppContext, Context, Entity, EventEmitter, Focusable, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    UniformListScrollHandle, Window,
};
use sharex_l10n::{image_editor as s, tr};
use sharex_ui::{hsla, Theme};
use sharex_ui::text_undo::SetText as _;

#[derive(Clone, Debug, PartialEq)]
pub enum FontPickerEvent {
    Selected(String),
    Close,
}

pub struct FontFamilyPicker {
    search: Entity<InputState>,
    selected: String,
    /// Indexes into the font list that match the search.
    matches: Vec<usize>,
    scroll: UniformListScrollHandle,
    _subscription: Subscription,
}

impl EventEmitter<FontPickerEvent> for FontFamilyPicker {}

/// Whether `family` matches `query`, ignoring case, spaces and punctuation, so "segoeui" matches "Segoe UI"
/// (`CompareOptions.IgnoreCase | IgnoreSymbols`).
pub fn matches_search(family: &str, query: &str) -> bool {
    let fold = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let q = fold(query);
    q.is_empty() || fold(family).contains(&q)
}

impl FontFamilyPicker {
    pub fn new(selected: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx));
        let sub = cx.subscribe(&search, |this: &mut Self, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                this.filter(cx);
            }
        });
        let focus = search.focus_handle(cx);
        window.focus(&focus, cx);
        // The list opens at its top, as in ShareX.
        let mut picker = Self { search, selected, matches: Vec::new(), scroll: UniformListScrollHandle::new(), _subscription: sub };
        picker.filter(cx);
        picker
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().to_string();
        self.matches = sharex_render::text::font_families().iter().enumerate().filter(|(_, f)| matches_search(f, &query)).map(|(i, _)| i).collect();
        self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
        cx.notify();
    }

    /// Whether the search box has the keyboard focus, so typed keys are not editor hotkeys.
    pub fn is_typing(&self, window: &Window, cx: &gpui::App) -> bool {
        self.search.read(cx).focus_handle(cx).is_focused(window)
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e.keystroke.key.as_str() {
            "enter" => {
                if let Some(&i) = self.matches.first() {
                    cx.emit(FontPickerEvent::Selected(sharex_render::text::font_families()[i].clone()));
                }
                cx.stop_propagation();
            }
            "escape" => {
                if self.search.read(cx).value().is_empty() {
                    cx.emit(FontPickerEvent::Close);
                } else {
                    self.search.set_text("", window, cx);
                }
                cx.stop_propagation();
            }
            _ => {}
        }
    }
}

impl Render for FontFamilyPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let p = Theme::get(cx).palette.clone();
        let entity = cx.entity();
        let matches = self.matches.clone();
        let selected = self.selected.clone();
        let hover = hsla(p.control_background_disabled);
        let lp = p.clone();
        let list = uniform_list("font-families", matches.len(), move |range, _window, _cx| {
            let p = &lp;
            range
                .map(|n| {
                    let family = sharex_render::text::font_families()[matches[n]].clone();
                    let active = family == selected;
                    let e = entity.clone();
                    let name: SharedString = family.clone().into();
                    let tip = name.clone();
                    // A `Button.picker-button` named after its font, in the `ItemsControl`'s `List`.
                    sharex_ui::a11y::button(div().id(("font", n)), name.clone())
                        .w_full()
                        .h(px(32.0))
                        .px(px(8.0))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(px(14.0))
                        .when(sharex_render::text::family_draws_own_name(&family), |d| d.font_family(name.clone()))
                        .text_color(hsla(if active { p.accent_foreground } else { p.text }))
                        .when(active, |d| d.bg(sharex_ui::accent_gradient(p)))
                        .when(!active, move |d| d.hover(move |s| s.bg(hover)))
                        .tooltip(move |window, cx| sharex_ui::tooltip::Tooltip::view(tip.clone(), window, cx))
                        .child(name)
                        .on_click(move |_, _, cx| e.update(cx, |_, cx| cx.emit(FontPickerEvent::Selected(family.clone()))))
                })
                .collect()
        })
        .track_scroll(&self.scroll)
        .h(px((self.matches.len() as f32 * 32.0).min(360.0)));
        div()
            .id("font-family-picker")
            // `Width="260"` on the popup border, which pads 8 and has a 1px border.
            .w(px(260.0 - 18.0))
            .flex()
            .flex_col()
            .on_key_down(cx.listener(Self::on_key_down))
            .child(
                sharex_ui::form::text_box_frame_for(&gpui::Focusable::focus_handle(&self.search, cx), true, &p)
                    .relative()
                    .mb(px(4.0))
                    .h(px(40.0))
                    .px(px(8.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(&self.search).appearance(false).px_0(), tr(s::FontFamilyPickerDropdown_SearchfontsEllipsis)), &self.search))
                    .children(sharex_ui::fields::watermark(&self.search, tr(s::FontFamilyPickerDropdown_SearchfontsEllipsis), 8.0, cx)),
            )
            .when(self.matches.is_empty(), |d| {
                d.child(div().mx(px(8.0)).my(px(6.0)).text_size(px(12.0)).text_color(hsla(p.text_secondary)).child(tr(s::FontFamilyPickerDropdown_Nomatchingfonts)))
            })
            // `FontFamilyScrollViewer`: vertical bar `Auto`, a wheel notch 50px.
            .child(sharex_ui::a11y::list(div().id("font-family-list")).relative().child(list).child(sharex_ui::scroll_bar::vertical(&self.scroll)))
    }
}

/// The sizes the font size picker offers (`GetDefaultFontSizes`).
pub const FONT_SIZES: [f32; 12] = [10.0, 13.0, 16.0, 20.0, 24.0, 30.0, 48.0, 72.0, 96.0, 144.0, 216.0, 288.0];

/// A typed font size (`TryParseFontSize`): "36", "36.5" or "36 pt", clamped to 1 to 1000 and rounded to a tenth.
pub fn parse_font_size(text: &str) -> Option<f32> {
    let mut value = text.trim();
    if value.len() >= 2 && value.is_char_boundary(value.len() - 2) && value[value.len() - 2..].eq_ignore_ascii_case("pt") {
        value = value[..value.len() - 2].trim_end();
    }
    let parsed: f32 = value.replace(',', ".").parse().ok()?;
    if !parsed.is_finite() || parsed <= 0.0 {
        return None;
    }
    Some((parsed.clamp(1.0, 1000.0) * 10.0).round() / 10.0)
}

#[derive(Clone, Debug, PartialEq)]
pub enum FontSizeEvent {
    Selected(f32),
    Close,
}

/// The font size picker popup (`FontSizePickerDropdown`): a box for a custom size, focused with its text selected when
/// the popup opens (Enter applies it), over the list of sizes.
pub struct FontSizePicker {
    input: Entity<InputState>,
    selected: f32,
    _subscription: Subscription,
}

impl EventEmitter<FontSizeEvent> for FontSizePicker {}

impl FontSizePicker {
    pub fn new(selected: f32, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(format!("{selected}")));
        let sub = cx.subscribe_in(&input, window, |this: &mut Self, input, e: &InputEvent, window, cx| match e {
            InputEvent::PressEnter { .. } => match parse_font_size(&input.read(cx).value()) {
                Some(size) => cx.emit(FontSizeEvent::Selected(size)),
                None => {
                    // Not a size: back to the current one, selected.
                    let text = format!("{}", this.selected);
                    input.set_text(text, window, cx);
                    input.update(cx, |s, cx| s.select_all(window, cx));
                }
            },
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        let s = input.clone();
        window.on_next_frame(move |window, cx| {
            s.update(cx, |s, cx| {
                s.focus(window, cx);
                s.select_all(window, cx);
            });
        });
        Self { input, selected, _subscription: sub }
    }

    /// Whether the size box has the keyboard focus, so typed keys are not editor hotkeys.
    pub fn is_typing(&self, window: &Window, cx: &gpui::App) -> bool {
        self.input.read(cx).focus_handle(cx).is_focused(window)
    }
}

impl Render for FontSizePicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let p = Theme::get(cx).palette.clone();
        let hover = hsla(p.control_background_disabled);
        // The box centers its text (`HorizontalContentAlignment="Center"`), so the input starts where centered text would.
        let value = self.input.read(cx).value().to_string();
        let font = gpui::font(Theme::get(cx).font_family);
        let run = gpui::TextRun { len: value.len(), font, color: gpui::black(), background_color: None, underline: None, strikethrough: None };
        let text_width = f32::from(window.text_system().layout_line(&value, px(12.0), &[run], None).width);
        // 70 wide with a 1px border and 8px padding.
        let inner = 70.0 - 2.0 - 16.0;
        let indent = ((inner - text_width) / 2.0).floor().max(0.0);
        let entity = cx.entity();
        let mut list = div().flex().flex_col();
        for (i, size) in FONT_SIZES.into_iter().enumerate() {
            let active = size == self.selected;
            let e = entity.clone();
            list = list.child(
                sharex_ui::a11y::button(div().id(("font-size-option", i)), size.to_string())
                    .min_w(px(50.0))
                    .h(px(32.0))
                    .px(px(8.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.0))
                    .text_color(hsla(if active { p.accent_foreground } else { p.text }))
                    .when(active, |d| d.bg(sharex_ui::accent_gradient(&p)))
                    .when(!active, move |d| d.hover(move |s| s.bg(hover)))
                    .child(format!("{size} pt"))
                    .on_click(move |_, _, cx| e.update(cx, |_, cx| cx.emit(FontSizeEvent::Selected(size)))),
            );
        }
        div()
            .id("font-size-picker")
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|_, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    cx.emit(FontSizeEvent::Close);
                    cx.stop_propagation();
                }
            }))
            .child(
                sharex_ui::form::text_box_frame_for(&gpui::Focusable::focus_handle(&self.input, cx), true, &p)
                    .w(px(70.0))
                    .mb(px(4.0))
                    .self_center()
                    .text_size(px(12.0))
                    .child(div().pl(px(indent)).flex_1().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(&self.input), tr(s::AnnotationToolbar_Fontsize)).appearance(false).px_0().text_size(px(12.0)), &self.input))),
            )
            .child(list)
    }
}

#[cfg(test)]
mod tests {
    use super::{matches_search, parse_font_size};

    #[test]
    fn typed_font_sizes() {
        assert_eq!(parse_font_size("36"), Some(36.0));
        assert_eq!(parse_font_size(" 36.54 pt"), Some(36.5));
        assert_eq!(parse_font_size("36PT"), Some(36.0));
        assert_eq!(parse_font_size("5000"), Some(1000.0));
        assert_eq!(parse_font_size("0"), None);
        assert_eq!(parse_font_size("abc"), None);
    }

    #[test]
    fn search_ignores_case_spaces_and_symbols() {
        assert!(matches_search("Segoe UI", "segoeui"));
        assert!(matches_search("Segoe UI", "UI"));
        assert!(matches_search("Times New Roman", ""));
        assert!(matches_search("Fira Code", "fira-co"));
        assert!(!matches_search("Arial", "segoe"));
    }
}
