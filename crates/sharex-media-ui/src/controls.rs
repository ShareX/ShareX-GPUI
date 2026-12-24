//! The editor's small controls, in the dense look the Photo editor has: its colours, sizes and tooltips.

use gpui::{
    div, px, prelude::FluentBuilder, AnyElement, App, ClickEvent, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Window,
};
use sharex_photo_editor_ui::chrome::tooltip_style;
use sharex_theme::photo_editor::colors as c;
use sharex_theme::{Palette, Rgba8};
use sharex_ui::border::ScaledBorder;
use sharex_ui::tooltip::TooltipExt as _;
use sharex_ui::{hsla, icon, slider::Slider, Theme};
use std::rc::Rc;

pub use sharex_photo_editor_ui::controls::vsep;

/// The strip a panel's title is on.
pub const STRIP: Rgba8 = Rgba8::rgb(0x282828);
/// The height of that strip, and of a section's header.
pub const STRIP_HEIGHT: f32 = 26.0;

/// The editor's palette: dark whatever ShareX's theme is, with ShareX's accent.
pub fn palette(cx: &App) -> Palette {
    sharex_theme::photo_editor::palette(&Theme::get(cx).palette)
}

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A quiet button of the bars: an icon that lights up under the pointer.
#[derive(IntoElement)]
pub struct ToolButton {
    id: ElementId,
    icon: &'static str,
    tip: SharedString,
    enabled: bool,
    active: bool,
    size: (f32, f32),
    icon_size: f32,
    on_click: Click,
}

pub fn tool_button(id: impl Into<ElementId>, icon: &'static str, tip: impl Into<SharedString>, enabled: bool, active: bool, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> ToolButton {
    ToolButton { id: id.into(), icon, tip: tip.into(), enabled, active, size: (28.0, 24.0), icon_size: 16.0, on_click: Box::new(on_click) }
}

impl ToolButton {
    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.size = (width, height);
        self
    }

    pub fn icon_size(mut self, size: f32) -> Self {
        self.icon_size = size;
        self
    }
}

impl RenderOnce for ToolButton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let (enabled, active) = (self.enabled, self.active);
        let button = sharex_ui::a11y::button(div().id(self.id), self.tip.clone())
            .flex_none()
            .w(px(self.size.0))
            .h(px(self.size.1))
            .rounded(px(3.0))
            .flex()
            .items_center()
            .justify_center()
            .when(active, |d| d.bg(hsla(c::SELECTED)))
            .when(enabled && !active, |d| d.hover(|s| s.bg(hsla(c::HOVER))))
            .when(enabled, |d| d.active(|s| s.bg(hsla(c::PRESSED))))
            .child(icon(self.icon, self.icon_size, if !enabled { c::TEXT_DISABLED } else if active { c::WHITE } else { c::TEXT }));
        let button = if enabled { button.tip_styled(self.tip, tooltip_style()) } else { sharex_ui::a11y::help_text(button, self.tip) };
        let button = sharex_ui::focus::tab_stop(button, enabled, &palette(cx));
        if enabled { button.on_click(self.on_click) } else { button }
    }
}

/// The button of what the window is for, in ShareX's accent.
pub fn accent_button(id: &'static str, name: &'static str, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    let button = sharex_ui::a11y::button(div().id(id), name)
        .flex_none()
        .h(px(22.0))
        .px(px(12.0))
        .gap(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .whitespace_nowrap()
        .rounded(px(3.0))
        .bg(sharex_ui::accent_gradient(p))
        .text_color(hsla(p.accent_foreground))
        .font_weight(FontWeight::SEMIBOLD)
        .when(!enabled, |d| d.opacity(0.35))
        .when(enabled, |d| d.hover(|s| s.opacity(0.88)));
    sharex_ui::focus::tab_stop(button, enabled, p)
}

/// Room on the right of a list, which with the margin of what is in it keeps the scroll bar beside that, also when the bar
/// widens under the pointer. It is there without a bar too, so nothing moves when one comes.
const BAR_ROOM: f32 = 8.0;
/// The space between a list and its bar.
const BAR_GAP: f32 = 2.0;

/// `list` in the rest of a panel, with a scroll bar when it is longer. `id` names it: every bar keeps its state by it.
pub fn scrolled(id: &'static str, list: gpui::Stateful<gpui::Div>, scroll: &gpui::ScrollHandle, cx: &App) -> impl IntoElement {
    use sharex_ui::scroll_bar::{reserve, reserved_width};
    let list = list.flex_1().min_w_0().h_full().overflow_y_scroll().track_scroll(scroll);
    // The bar is drawn over the list's own right end, so the room is inside the list. A bar that always is wide gets a
    // column of its own while there is one.
    let list = if Theme::get(cx).always_expand_scroll_bars { reserve(list.pr(px(BAR_GAP)), scroll, cx) } else { list.pr(px(BAR_ROOM + BAR_GAP)) };
    div().id(id).relative().flex_1().min_h_0().w_full().flex().child(list).child(sharex_ui::scroll_bar::vertical(scroll).reserved_in_layout(reserved_width(scroll, cx) > 0.0))
}

/// The strip above a panel with its name, as the only tab, and what is on its right.
pub fn panel_strip(title: impl Into<SharedString>, trailing: Option<AnyElement>) -> gpui::Div {
    div()
        .flex_none()
        .h(px(STRIP_HEIGHT))
        .bg(hsla(STRIP))
        .flex()
        .items_center()
        .child(div().h_full().px(px(10.0)).flex().items_center().bg(hsla(c::CHROME)).text_color(hsla(c::WHITE)).font_weight(FontWeight::SEMIBOLD).child(title.into()))
        .child(div().flex_1())
        .children(trailing)
}

/// A group of properties under a header that folds it.
#[derive(IntoElement)]
pub struct Section {
    id: &'static str,
    title: SharedString,
    trailing: Option<AnyElement>,
    open: bool,
    toggle: Rc<dyn Fn(&mut Window, &mut App)>,
    body: Vec<AnyElement>,
}

impl Section {
    pub fn new(id: &'static str, title: impl Into<SharedString>, open: bool, toggle: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self { id, title: title.into(), trailing: None, open, toggle: Rc::new(toggle), body: Vec::new() }
    }

    /// Something on the right of the header.
    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing = Some(element.into_any_element());
        self
    }
}

impl ParentElement for Section {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body.extend(elements);
    }
}

impl RenderOnce for Section {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let (open, toggle) = (self.open, self.toggle);
        let header = sharex_ui::a11y::button(div().id(self.id), self.title.clone())
            .flex_1()
            .min_w_0()
            .h_full()
            .pl(px(6.0))
            .flex()
            .items_center()
            .gap(px(4.0))
            .cursor_pointer()
            .child(icon(if open { sharex_icons::app::CHEVRON_DOWN } else { sharex_icons::app::CHEVRON_RIGHT }, 12.0, c::TEXT_DIM))
            .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(FontWeight::SEMIBOLD).text_color(hsla(c::HEADER_TEXT)).child(self.title));
        let header = sharex_ui::focus::tab_stop(header, true, &palette(cx)).on_click(move |_, window, cx| toggle(window, cx));
        div()
            .flex_none()
            .flex()
            .flex_col()
            .scaled_border_b(1.0)
            .border_color(hsla(c::GUTTER))
            .child(div().h(px(STRIP_HEIGHT + 2.0)).pr(px(6.0)).flex().items_center().hover(|s| s.bg(hsla(Rgba8::rgb(0x373737)))).child(header).children(self.trailing))
            .when(open && !self.body.is_empty(), |d| d.child(div().px(px(10.0)).pt(px(2.0)).pb(px(10.0)).flex().flex_col().gap(px(4.0)).children(self.body)))
    }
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

pub fn slider(id: &'static str, label: &'static str, value: f64, range: (f64, f64), step: f64, rest: f64, text: String) -> Slide {
    Slide { id, label: label.into(), value, range, step, rest, text }
}

/// The width of the names in front of the sliders.
const LABEL_WIDTH: f32 = 92.0;

/// A slider on one line: its name, the slider and its value.
pub fn slide(s: Slide, on_change: impl Fn(f64, &mut Window, &mut App) + 'static, on_commit: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
    let on_change = Rc::new(on_change);
    let on_commit = Rc::new(on_commit);
    let (change, commit, rest) = (on_change.clone(), on_commit.clone(), s.rest);
    let changed = s.value != s.rest;
    div()
        .h(px(24.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(
            div()
                .id(SharedString::from(format!("{}-label", s.id)))
                .flex_none()
                .w(px(LABEL_WIDTH))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_color(hsla(if changed { c::TEXT } else { c::TEXT_DIM }))
                .when(changed, |d| d.cursor_pointer())
                // The whole name too, as it may be cut.
                .tip_styled(if changed { format!("{}\n{}", s.label, sharex_l10n::tr(sharex_l10n::video_editor::DoubleClickToReset)) } else { s.label.to_string() }, tooltip_style())
                .on_click(move |e, w, cx| {
                    if e.click_count() == 2 {
                        change(rest, w, cx);
                        commit(w, cx);
                    }
                })
                .child(s.label.clone()),
        )
        .child(
            Slider::new(s.id, s.value as f32, s.range.0 as f32, s.range.1 as f32)
                .compact()
                .step(s.step as f32)
                .small_change(s.step as f32)
                .large_change(s.step as f32 * 10.0)
                .fill()
                .name(s.label)
                .on_change(move |v, w, cx| on_change(f64::from(v), w, cx))
                .on_commit(move |w, cx| on_commit(w, cx)),
        )
        .child(div().debug_selector(|| "ve-value".into()).flex_none().w(px(46.0)).text_right().whitespace_nowrap().child(s.text))
}

/// A row with a name on the left and a control on the right.
pub fn row(label: impl IntoElement, control: impl IntoElement) -> gpui::Div {
    div().min_h(px(24.0)).flex().items_center().justify_between().gap(px(8.0)).child(div().flex_1().min_w_0().text_color(hsla(c::TEXT_DIM)).child(label)).child(control)
}

/// A check box with its name.
pub fn check_row(id: &'static str, label: &'static str, on: bool, enabled: bool, p: &Palette, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> gpui::Div {
    use sharex_photo_editor_ui::controls::{check_box, check_box_disabled};
    let boxed = if enabled {
        sharex_ui::focus::tab_stop(check_box(id, label, on, move |_, window, cx| on_click(&ClickEvent::default(), window, cx)), true, p)
    } else {
        check_box_disabled(id, label, on)
    };
    div().min_h(px(24.0)).flex().items_center().child(boxed)
}
