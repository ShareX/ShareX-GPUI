//! The editor's small controls.

use gpui::{div, px, prelude::FluentBuilder, App, ClickEvent, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window};
use sharex_theme::Palette;
use sharex_ui::controls::IconButton;
use sharex_ui::{hsla, slider::Slider};
use sharex_ui::tooltip::TooltipExt as _;

/// A quiet button of the bars: an icon that lights up under the pointer.
pub fn tool_button(id: &'static str, icon: &'static str, tip: impl Into<SharedString>, enabled: bool, active: bool, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> IconButton {
    let button = IconButton::new(id, icon).icon_size(16.0).size(30.0).flat(Some(5.0)).active(active).disabled(!enabled).tooltip(tip);
    if enabled { button.on_click(on_click) } else { button }
}

/// A heading of the properties.
pub fn heading(text: impl Into<SharedString>, p: &Palette) -> gpui::Div {
    div().text_size(px(12.0)).font_weight(FontWeight::SEMIBOLD).text_color(hsla(p.text)).child(text.into())
}

/// A group of properties under one another, on a card of its own.
pub fn card(p: &Palette) -> gpui::Div {
    use sharex_ui::border::ScaledBorder;
    div().flex_none().flex().flex_col().gap(px(6.0)).p(px(12.0)).rounded(px(6.0)).bg(hsla(p.background_panel)).scaled_border(1.0).border_color(hsla(p.border))
}

/// What a property's slider does.
pub struct Slide {
    pub id: &'static str,
    pub label: SharedString,
    pub value: f64,
    pub range: (f64, f64),
    pub step: f64,
    /// The value a double click on the label goes back to.
    pub rest: f64,
    /// The value as text.
    pub text: String,
}

/// A slider with its name and value above it.
pub fn slide(s: Slide, on_change: impl Fn(f64, &mut Window, &mut App) + 'static, on_commit: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
    let on_change = std::rc::Rc::new(on_change);
    let on_commit = std::rc::Rc::new(on_commit);
    let (change, commit, rest) = (on_change.clone(), on_commit.clone(), s.rest);
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .id(SharedString::from(format!("{}-label", s.id)))
                .flex()
                .justify_between()
                .when(s.value != s.rest, |d| d.cursor_pointer().tip(sharex_l10n::tr(sharex_l10n::video_editor::DoubleClickToReset)))
                .on_click(move |e, w, cx| {
                    if e.click_count() == 2 {
                        change(rest, w, cx);
                        commit(w, cx);
                    }
                })
                .child(s.label.clone())
                .child(s.text),
        )
        .child(
            Slider::new(s.id, s.value as f32, s.range.0 as f32, s.range.1 as f32)
                .step(s.step as f32)
                .small_change(s.step as f32)
                .large_change(s.step as f32 * 10.0)
                .height(24.0)
                .fill()
                .name(s.label)
                .on_change(move |v, w, cx| on_change(f64::from(v), w, cx))
                .on_commit(move |w, cx| on_commit(w, cx)),
        )
}

/// A row with a name on the left and a control on the right.
pub fn row(label: impl IntoElement, control: impl IntoElement) -> gpui::Div {
    div().flex().items_center().justify_between().gap(px(8.0)).child(div().flex_1().min_w_0().child(label)).child(control)
}
