//! Form controls in ShareX's style (`ShareX.Avalonia/Theming/ControlStyles.axaml`): check box, combo box, text box,
//! numeric up-down and buttons.

use crate::border::ScaledBorder;
use crate::controls::{text_button_frame, ButtonContent, StateText};
use crate::{accent_gradient, content_text, hsla, icon, Theme};
use gpui::{
    div, prelude::FluentBuilder, px, AnyElement, App, BorderStyle, Bounds, Corners, DispatchPhase, Edges, Element, ElementId, FocusHandle,
    FontWeight, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, InteractiveElement, IntoElement, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, SharedString, StatefulInteractiveElement, Styled, Window,
};
use sharex_theme::{Palette, Rgba8};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The label of a `CheckBox`. ShareX's style sets `ShareX.Brush.Text`, which is all an unticked box at rest shows;
/// Fluent's template sets the label's own colour in every other state, over ShareX's: `CheckBoxForegroundChecked`
/// and the `PointerOver` and `Pressed` ones are [`Palette::text_strong`], the `Disabled` ones
/// [`Palette::text_disabled`] (over the `ShareX.Brush.Text.Secondary` ShareX's style sets). A disabled check box
/// takes no pointer.
fn check_box_text(checked: bool, enabled: bool, p: &Palette) -> StateText {
    match (enabled, checked) {
        (false, _) => StateText { rest: p.text_disabled, hover: p.text_disabled },
        (true, true) => StateText { rest: p.text_strong, hover: p.text_strong },
        (true, false) => StateText { rest: p.text, hover: p.text_strong },
    }
}

/// The colour of a check box's check mark, `None` while it is unchecked (Fluent's template hides `CheckGlyph`). Checked
/// and enabled it is the accent's foreground over the accent; ShareX's style leaves the glyph to Fluent otherwise, and
/// Fluent's `CheckBoxCheckGlyphForegroundCheckedDisabled` is white in both themes: `SystemControlHighlightAltChromeWhiteBrush`
/// on dark, `SystemControlForegroundChromeWhiteBrush` on light, both `SystemChromeWhiteColor` (#FFFFFFFF), read from
/// Avalonia 12.1.6's and 12.2.0's Fluent theme. Measured on the reference (Task settings > Image, #975 row 13): the
/// mark peaks at 243 over the disabled box's 56 on dark and 250 over 174 on light. `...IndeterminateDisabled` is the
/// same white, but no ShareX check box is three-state.
fn check_glyph(checked: bool, enabled: bool, p: &Palette) -> Option<Rgba8> {
    match (checked, enabled) {
        (false, _) => None,
        (true, true) => Some(p.accent_foreground),
        (true, false) => Some(Rgba8::argb(0xFFFFFFFF)),
    }
}

/// A `CheckBox` (Fluent): a 20px box with radius 4 (`Control.Background` and a 1px border, the accent with a white
/// check mark when checked) and an 8px gap to the label. `min_height` is 32 in settings (`CheckBox.setting`).
/// The label's colour follows the state ([`check_box_text`]).
///
/// The label is the check box's string content, an `AccessText` in Inter 13, as wide as Avalonia lays it out
/// ([`crate::rounded_text`]). Its weight is Regular, what every settings window's `CheckBox.setting` (and the
/// other window styles that set `FontWeight="Normal"`) asks for; a plain `CheckBox` under ShareX's own `CheckBox`
/// style is SemiBold, so chain `.font_weight(FontWeight::SEMIBOLD)` for one (#575: the History window's filters).
pub fn check_box(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    checked: bool,
    enabled: bool,
    p: &Palette,
    on_toggle: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let label: SharedString = label.into();
    // The label names the check box.
    crate::a11y::name(check_box_with(id, crate::rounded_text::rounded_text(label.clone()), checked, enabled, p, on_toggle), label)
}

/// [`check_box`] with any element as its label (an `AccessText` whose access key is underlined while Alt is held).
/// It is a `CheckBox` for screen readers with its checked state; name it after its text ([`crate::a11y::name`]).
///
/// Fluent's `CheckBox` is `HorizontalAlignment="Left"`, so it is as wide as its box, gap and label, and a click
/// beside the label does nothing (#617). In a flex column GPUI's `align-items: stretch` would make it, and its hit
/// target, as wide as the column, so it takes `align-self: start`; in a flex row it is as wide as its content
/// already, but the same `align-self: start` puts it at the top of the row rather than in the middle, so a row with
/// controls taller than the check box (34 with its margin) chains `.self_center()` after it. A block parent (a `div`
/// that is not `flex`) still stretches it: make that parent `flex`.
pub fn check_box_with(
    id: impl Into<ElementId>,
    label: impl IntoElement,
    checked: bool,
    enabled: bool,
    p: &Palette,
    on_toggle: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let hover = hsla(p.control_background_hover);
    let text = check_box_text(checked, enabled, p);
    let mut boxed = div().size(px(20.0)).flex_none().rounded(px(4.0)).scaled_border(1.0).flex().items_center().justify_center();
    boxed = if checked && enabled {
        boxed.bg(accent_gradient(p)).border_color(hsla(p.accent_border))
    } else {
        // `^:disabled /template/ Border#NormalRectangle`: the disabled background, the check (if any) still shown.
        boxed.bg(hsla(if enabled { p.control_background } else { p.control_background_disabled })).border_color(hsla(p.border))
    };
    let boxed = boxed.when_some(check_glyph(checked, enabled, p), |b, glyph| b.child(icon(sharex_icons::app::CHECK, 14.0, glyph)));
    // The label is the `CheckBox`'s string content, drawn by its `ContentPresenter` in Inter.
    content_text(crate::a11y::check_box(div().id(id), "", checked))
        .self_start()
        .group("check")
        .min_h(px(32.0))
        .my(px(1.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        // The weight most check boxes get: see `check_box`.
        .font_weight(FontWeight::NORMAL)
        .text_color(hsla(text.rest))
        .when(enabled, |d| d.hover(move |s| s.text_color(hsla(text.hover))))
        .child(boxed.when(!checked && enabled, |b| b.group_hover("check", move |s| s.bg(hover))))
        .child(label)
        .when(enabled, |d| d.cursor_pointer().on_click(move |_, w, cx| on_toggle(!checked, w, cx)))
        .map(|d| crate::focus::tab_stop(d, enabled, p))
}

/// A `Button.compact` (settings): height 32, padding 10,4. Its content is a string, so its text takes the colour of
/// each state from Fluent's template ([`crate::controls::button_text`]), and pressing it puts the hover background back.
pub fn compact_button(id: impl Into<ElementId>, label: impl Into<SharedString>, enabled: bool, p: &Palette, on_click: impl Fn(&mut Window, &mut App) + 'static) -> gpui::Stateful<gpui::Div> {
    let label: SharedString = label.into();
    content_text(crate::a11y::name(text_button_frame(id, ButtonContent::Text, enabled, p), label.clone()))
        .h(px(32.0))
        .px(px(10.0))
        .py(px(4.0))
        .flex()
        .items_center()
        .justify_center()
        .child(label)
        .when(enabled, |d| d.on_click(move |_, w, cx| on_click(w, cx)))
}

/// What a `RadioButton` holds, which decides the colour of its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RadioContent {
    /// A string (`Content="..."`): ShareX doesn't style a radio button's foreground, so Fluent's `RadioButtonForeground`
    /// and its `PointerOver` and `Pressed` ([`Palette::text_strong`]) apply, and `…Disabled`
    /// ([`Palette::text_disabled`]) when disabled. Measured on the reference's Color picker (#504): 255 dark, 0 light,
    /// where a label beside it is 216 / 78.
    Text,
    /// An explicit `TextBlock`: the global `TextBlock` style sets `ShareX.Brush.Text.Secondary` in every state.
    TextBlock,
}

/// The text colours of a radio button holding `content`.
pub fn radio_text(content: RadioContent, enabled: bool, p: &Palette) -> StateText {
    match (content, enabled) {
        (RadioContent::Text, true) => StateText::same(p.text_strong),
        (RadioContent::Text, false) => StateText::same(p.text_disabled),
        (RadioContent::TextBlock, _) => StateText::same(p.text_secondary),
    }
}

/// The circle of a Fluent `RadioButton`: 20px with a 1px `SystemBaseMediumColor` ring, the accent border while the
/// element named `group` is hovered (ShareX's `RadioButton:pointerover`); filled with the accent and an 8px
/// `Accent.Foreground` dot when checked.
pub fn radio_glyph(checked: bool, group: &'static str, p: &Palette) -> gpui::Div {
    let ring = div().size(px(20.0)).flex_none().rounded_full().flex().items_center().justify_center();
    if checked {
        return ring.bg(hsla(p.accent_start)).child(div().size(px(8.0)).rounded_full().bg(hsla(p.accent_foreground)));
    }
    let ring_color = if p.is_dark() { Rgba8::argb(0x99FFFFFF) } else { Rgba8::argb(0x99000000) };
    let hover_border = hsla(p.accent_border);
    ring.scaled_border(1.0).border_color(hsla(ring_color)).group_hover(group, move |s| s.border_color(hover_border))
}

/// A Fluent `RadioButton` (`MinHeight` 32): the circle ([`radio_glyph`]) 8px from its content, whose text takes the
/// colour of `content` ([`radio_text`]). It is a `RadioButton` for screen readers named `name`, and a tab stop. Like
/// a `CheckBox` it is left aligned, only as wide as its content (see [`check_box_with`]).
pub fn radio_button(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    content: RadioContent,
    label: impl IntoElement,
    checked: bool,
    p: &Palette,
    on_select: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let text = radio_text(content, true, p);
    crate::a11y::radio_button(div().id(id), name, checked)
        .self_start()
        .group("radio")
        .min_h(px(32.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_color(hsla(text.rest))
        .cursor_pointer()
        .child(radio_glyph(checked, "radio", p))
        .child(label)
        .on_click(move |_, window, cx| on_select(window, cx))
        .map(|d| crate::focus::tab_stop(d, true, p))
}

/// The closed part of a `ComboBox.form-control`: min width 250, height 32, padding 8,4, the selected item in
/// SemiBold and Fluent's drop-down glyph on the right ([`fluent_combo_box_with`]), dimmed when `enabled` is false.
pub fn combo_box(id: impl Into<ElementId>, text: impl Into<SharedString>, min_width: f32, enabled: bool, open: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    combo_box_with(id, None, text, min_width, enabled, open, p)
}

/// [`combo_box`] with `leading` drawn before the text, 8px from it (an `ItemTemplate` with a flag or an icon). It is
/// [`fluent_combo_box_with`] with the form control's padding of 8,4 counted from the outer edge, so a caller that
/// keeps that padding needs nothing more; one that sets its own takes [`combo_border`] off it.
pub fn combo_box_with(
    id: impl Into<ElementId>,
    leading: Option<AnyElement>,
    text: impl Into<SharedString>,
    min_width: f32,
    enabled: bool,
    open: bool,
    p: &Palette,
) -> gpui::Stateful<gpui::Div> {
    fluent_combo_box_with(id, leading, text, min_width, enabled, open, p).px(px(8.0 - combo_border()))
}

/// [`combo_box_with`] drawn as Fluent's `ComboBox` template draws it, which every C# settings window's
/// `ComboBox.form-control` has: the selection in the first column, with the padding round it, and
/// [`drop_down_glyph`] in a 32px column on the right, 10px from the box's edge. The template's grid lies over the
/// border rather than inside it, so its columns and margins count from the outer edge: a caller that sets its own
/// padding takes [`combo_border`] off it (measured on the C# Destination settings: the glyph's ink at x 707..718 and
/// the selection's from 487, in a box from 480 to 728).
pub fn fluent_combo_box_with(
    id: impl Into<ElementId>,
    leading: Option<AnyElement>,
    text: impl Into<SharedString>,
    min_width: f32,
    enabled: bool,
    open: bool,
    p: &Palette,
) -> gpui::Stateful<gpui::Div> {
    combo_frame(id, enabled, open, min_width, p)
        .relative()
        .children(leading)
        .child(div().flex_1().mr(px(DROP_DOWN_COLUMN)).whitespace_nowrap().overflow_hidden().child(text.into()))
        .child(div().absolute().top_0().bottom_0().right(px(DROP_DOWN_GLYPH_RIGHT - combo_border())).flex().items_center().child(drop_down_glyph(enabled, p)))
}

/// The closed combo box's frame: min width `min_width`, height 32, padding 8,4, the selection in SemiBold.
fn combo_frame(id: impl Into<ElementId>, enabled: bool, open: bool, min_width: f32, p: &Palette) -> gpui::Stateful<gpui::Div> {
    let hover = hsla(p.control_background_hover);
    div()
        .id(id)
        .min_w(px(min_width))
        .h(px(32.0))
        .px(px(8.0))
        .py(px(4.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .rounded(px(4.0))
        .scaled_border(1.0)
        .border_color(hsla(p.border))
        .bg(hsla(if enabled { p.control_background } else { p.control_background_disabled }))
        .when(enabled && !open, |d| d.hover(move |s| s.bg(hover)))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(hsla(if enabled { p.text } else { p.text_secondary }))
}

/// A combo box's border.
const COMBO_BORDER: f32 = 1.0;

/// [`COMBO_BORDER`] as the frame's `scaled_border` lays it out at the current window's scale
/// ([`crate::border::width_at`]): what a padding counted from the outer edge takes off.
pub fn combo_border() -> f32 {
    crate::border::width_at(COMBO_BORDER, crate::border::scale())
}

/// The width of Fluent's drop-down column (`ColumnDefinitions="*,32"`).
const DROP_DOWN_COLUMN: f32 = 32.0;
/// `DropDownGlyph`'s `Margin="0,0,10,0"`: its distance from the box's outer edge.
const DROP_DOWN_GLYPH_RIGHT: f32 = 10.0;
/// The glyph's path spans 2010 x 1095 units, stretched to the icon's 12px width.
const DROP_DOWN_GLYPH_HEIGHT: f32 = 12.0 * 1095.0 / 2010.0;

/// Fluent's `ComboBox` drop-down glyph (`PathIcon#DropDownGlyph`, 12px, `Stretch` uniform), centred on the box's
/// height, in `ComboBoxDropDownGlyphForeground` (`SystemBaseMediumHighColor`: the base colour at 80%) or, disabled,
/// `ComboBoxDropDownGlyphForegroundDisabled` (`SystemBaseMediumLowColor`: 40%).
fn drop_down_glyph(enabled: bool, p: &Palette) -> impl IntoElement {
    let (fill, opacity) = drop_down_glyph_fill(enabled, p);
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="19 486 2010 1095"><path fill="{fill}" fill-opacity="{opacity}" d="M1939 486L2029 576L1024 1581L19 576L109 486L1024 1401L1939 486Z"/></svg>"#
    );
    crate::vector::vector(svg, 12.0, DROP_DOWN_GLYPH_HEIGHT)
}

/// The glyph's colour and opacity: Fluent's base colour ([`Palette::text_strong`]) at 80%, or 40% disabled.
fn drop_down_glyph_fill(enabled: bool, p: &Palette) -> (String, f32) {
    (crate::vector::svg_hex(p.text_strong), if enabled { 0.8 } else { 0.4 })
}

/// The weight of a C# combo box's item text, in its list and in its closed box, from the `FontWeight` its
/// `ItemTemplate`'s `TextBlock` sets (`None` when it sets none, or the combo has no template).
///
/// Every item reaches the screen through a `TextBlock`: plain strings, enum values, numbers and records go through
/// Avalonia's default data template (`FuncDataTemplate.Default`, a `TextBlock` showing `ToString()`), a
/// `<ComboBoxItem Content="…"/>` written in XAML does the same, and the closed box shows the selected item with the
/// same template. ShareX's base `TextBlock` style makes all of those SemiBold. Only a template whose `TextBlock` sets
/// its own weight differs: `FontWeight="Normal"` in the Directory indexer, Monitor test, Network monitor, Video
/// thumbnailer, Inspect window and Borderless window, and the Image effects window's preset and option combos.
pub const fn combo_item_weight(template: Option<FontWeight>) -> FontWeight {
    match template {
        Some(weight) => weight,
        None => FontWeight::SEMIBOLD,
    }
}

/// The drop-down list of a combo box (`ComboBoxItem`: padding 10,8, radius 4, the selected item in the accent), its
/// items in SemiBold ([`combo_item_weight`]; [`combo_list_weighted`] for a combo whose C# template sets a weight).
/// `keys` is the keyboard highlight from [`crate::combo::ComboState::list`]: the highlighted item gets Fluent's focus
/// rectangle once the keyboard has moved it, and is scrolled into view.
///
/// Screen readers see a `ListBox` of options named after the items, the selected one selected (Avalonia's
/// `ComboBoxItem` peers). The highlighted item claims the focus, which counts where an element inside the same
/// drop-down holds it (an editable combo's list); a plain combo reports it as its value instead
/// ([`crate::a11y::combo_box`]).
pub fn combo_list(
    id: impl Into<ElementId>,
    items: Vec<SharedString>,
    selected: usize,
    min_width: f32,
    keys: crate::combo::ListKeys,
    p: &Palette,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> AnyElement {
    combo_list_weighted(id, items, selected, min_width, keys, combo_item_weight(None), p, on_select)
}

/// [`combo_list`] with `leading[i]` drawn before item `i`'s text, 8px from it (an `ItemTemplate` with a flag or an
/// icon).
#[allow(clippy::too_many_arguments)]
pub fn combo_list_with(
    id: impl Into<ElementId>,
    items: Vec<SharedString>,
    leading: Option<Vec<Option<AnyElement>>>,
    selected: usize,
    min_width: f32,
    keys: crate::combo::ListKeys,
    p: &Palette,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> AnyElement {
    drop_down_list(id, items, leading, selected, min_width, keys, combo_item_weight(None), ListRows::ComboBox, p, on_select)
}

/// [`combo_list`] with the items in `weight`: `combo_item_weight(Some(FontWeight::NORMAL))` for a C# combo whose
/// `ItemTemplate` sets `FontWeight="Normal"`.
#[allow(clippy::too_many_arguments)]
pub fn combo_list_weighted(
    id: impl Into<ElementId>,
    items: Vec<SharedString>,
    selected: usize,
    min_width: f32,
    keys: crate::combo::ListKeys,
    weight: FontWeight,
    p: &Palette,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> AnyElement {
    drop_down_list(id, items, None, selected, min_width, keys, weight, ListRows::ComboBox, p, on_select)
}

/// The suggestions of an `AutoCompleteBox` (Fluent's template: a `ListBox` of `ListBoxItem`s in a bordered popup), as
/// [`combo_list`] draws a combo box's items: the History search box's process names. The items are strings, so
/// SemiBold `TextBlock`s ([`combo_item_weight`]).
pub fn suggestion_list(
    id: impl Into<ElementId>,
    items: Vec<SharedString>,
    selected: usize,
    min_width: f32,
    keys: crate::combo::ListKeys,
    p: &Palette,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> AnyElement {
    drop_down_list(id, items, None, selected, min_width, keys, combo_item_weight(None), ListRows::ListBox, p, on_select)
}

/// The rows of a drop-down list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ListRows {
    /// A `ComboBox`'s `ComboBoxItem`s: ShareX's padding 10,8 and radius 4, 6px in from the sides and touching each
    /// other, with 6px above the first and below the last. Measured on the reference: 34px apart, the selected one
    /// 34px tall and 6px from the border on every side (a six-item list is 218px: 1 + 6 + 6 * 34 + 6 + 1).
    ComboBox,
    /// An `AutoCompleteBox`'s `ListBoxItem`s: Fluent's padding 12,9,12,12 with square corners, as wide as the popup
    /// (the `ListBox` has a -1,0 margin over its 1px border, `AutoCompleteListPadding`), with 2px above and below
    /// (`AutoCompleteListMargin`). Measured on the reference: 39px apart, the text 12px from the popup's edge.
    ListBox,
}

/// The geometry of a [`ListRows`] list.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ListGeometry {
    /// The padding of each row, left, top, right and bottom, inside its margin.
    padding: [f32; 4],
    /// The space between a row and the popup's sides, inside its 1px border.
    inset: f32,
    /// The space above the first row and below the last, inside the border.
    padding_y: f32,
    /// The rows' corner radius.
    radius: f32,
    /// The popup's maximum height (`ComboBox.MaxDropDownHeight`, `AutoCompleteListMaxHeight`).
    max_height: f32,
}

impl ListRows {
    const fn geometry(self) -> ListGeometry {
        match self {
            ListRows::ComboBox => ListGeometry { padding: [10.0, 8.0, 10.0, 8.0], inset: 6.0, padding_y: 6.0, radius: 4.0, max_height: 504.0 },
            // 12px left of the text from the popup's outer edge: the row starts on the border, 1px out.
            ListRows::ListBox => ListGeometry { padding: [11.0, 9.0, 12.0, 12.0], inset: 0.0, padding_y: 2.0, radius: 0.0, max_height: 374.0 },
        }
    }

    /// How far apart the rows are, for text `size` px high: Avalonia rounds a `TextBlock`'s line up to whole pixels
    /// (Segoe UI 13px: 17.3 to 18), where GPUI keeps the fraction and the rows came out 1px shorter.
    #[cfg(test)]
    fn row_height(self, size: f32) -> f32 {
        let g = self.geometry();
        g.padding[1] + text_block_line(size) + g.padding[3]
    }
}

/// The height of a one-line `TextBlock` of `size` px in ShareX's TextBlock font (`ShareX.FontFamily.Default`):
/// Avalonia measures the line at the font's own spacing and rounds it up to whole pixels.
fn text_block_line(size: f32) -> f32 {
    // A hair under, so a size whose line is a whole number of pixels doesn't round up past it.
    (text_block_line_exact(size) - 0.001).ceil()
}

/// [`text_block_line`] at the scale of the window being drawn ([`crate::border::scale`]), rounded up to whole device
/// pixels as Avalonia rounds a `TextBlock`'s desired height: Segoe UI 13 is 18 at 100% and 26 device pixels at 150%.
pub fn text_block_line_scaled(size: f32) -> f32 {
    crate::layout_round::round_up(text_block_line_exact(size), crate::border::scale())
}

/// A one-line `TextBlock`'s height of `size` px in ShareX's TextBlock font before Avalonia rounds it up: Segoe UI 14
/// is 18.62.
pub fn text_block_line_exact(size: f32) -> f32 {
    size * crate::default_line_height()
}

/// The size of the text in a drop-down list (`ShareX.FontSize.Default`).
const LIST_TEXT_SIZE: f32 = 13.0;

#[allow(clippy::too_many_arguments)]
fn drop_down_list(
    id: impl Into<ElementId>,
    items: Vec<SharedString>,
    leading: Option<Vec<Option<AnyElement>>>,
    selected: usize,
    min_width: f32,
    keys: crate::combo::ListKeys,
    weight: FontWeight,
    rows: ListRows,
    p: &Palette,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let on_select = std::rc::Rc::new(on_select);
    let g = rows.geometry();
    let hover = hsla(match rows {
        ListRows::ComboBox => p.control_background_hover,
        // Fluent's `ListBoxItemBackgroundPointerOver` (`SystemListLowColor`: the base color at 10%); ShareX styles
        // only the selected `ListBoxItem`.
        ListRows::ListBox => sharex_theme::approach(p.background_menu, p.text_strong, 0x19 as f32 / 255.0),
    });
    let line = text_block_line(LIST_TEXT_SIZE);
    let count = items.len();
    // The items are the scrolling element's own children, so `ScrollHandle::scroll_to_item` finds them.
    let mut list = crate::a11y::list_box(div().id(id), count)
        .occlude()
        .track_scroll(&keys.scroll)
        .flex()
        .flex_col();
    let mut leading = leading.map(|l| l.into_iter());
    for (i, item) in items.into_iter().enumerate() {
        let mark = leading.as_mut().and_then(|l| l.next()).flatten();
        let f = on_select.clone();
        let is_selected = i == selected;
        let ring = keys.ring && keys.highlight == Some(i);
        let a11y = crate::a11y::OptionA11y::new(item.clone(), i, is_selected, keys.highlight == Some(i));
        list = list.child(
            a11y.apply(div().id(i))
                .relative()
                // Items keep their height in the scrolling column instead of shrinking to fit it.
                .flex_none()
                .pl(px(g.padding[0]))
                .pt(px(g.padding[1]))
                .pr(px(g.padding[2]))
                .pb(px(g.padding[3]))
                .mx(px(g.inset))
                .rounded(px(g.radius))
                .whitespace_nowrap()
                .text_size(px(LIST_TEXT_SIZE))
                .line_height(px(line))
                .font_weight(weight)
                .text_color(hsla(if is_selected { p.accent_foreground } else { p.text }))
                .when(is_selected, |d| d.bg(accent_gradient(p)))
                .when(!is_selected, |d| d.hover(move |s| s.bg(hover)))
                .when_some(mark, |d, mark| d.flex().items_center().gap(px(8.0)).child(mark))
                .child(item)
                .when(ring, |d| d.child(crate::combo::focus_ring(p)))
                .on_click(move |_, w, cx| f(i, w, cx)),
        );
    }
    // No shadow: Fluent's `ComboBox` popup border sets no `BoxShadow` (measured on screen: nothing changes outside the
    // C# drop-down when it opens), as for the menus (#567).
    list.child(crate::scroll_bar::vertical(&keys.scroll).inside_border(1.0).viewer_padding(g.padding_y))
        .min_w(px(min_width))
        .max_h(px(g.max_height))
        .overflow_y_scroll()
        // A row wider than the window, where the popup is narrowed to it, is clipped at the popup's edge.
        .overflow_x_hidden()
        .py(px(g.padding_y))
        .bg(hsla(p.background_menu))
        .scaled_border(1.0)
        .border_color(hsla(list_border(p)))
        .rounded(px(6.0))
        .into_any_element()
}

/// The border of a drop-down list as it looks on screen. Fluent's `ComboBoxDropDownBorderBrush` and
/// `AutoCompleteBoxSuggestionsListBorderBrush` are `SystemControlTransientBorderBrush`, black at 36% (dark) or 14%
/// (light), over an edge pixel that is half the list's background and half the window under the popup. Measured on the
/// reference's History and Application settings, real screen: #1B1B1B between the list's #2B2B2B and the window's
/// #272727 (dark), #D2D2D3 between #F2F2F2 and #F5F5F7 (light). A GPUI list is drawn over its own background, so it
/// takes those colours, as the menus do (D047).
fn list_border(p: &Palette) -> Rgba8 {
    if p.is_dark() { Rgba8::rgb(0x1B1B1B) } else { Rgba8::rgb(0xD2D2D3) }
}

/// The frame of a `TextBox` around a text input: `Control.Background`, 1px border, radius 4, padding 8,4,
/// height 32 in settings. This is the frame at rest and hovered only; a `TextBox` takes [`text_box_frame_for`], which
/// adds the focused look. Use this one for a `NumericUpDown`, whose focused look ShareX takes off
/// (`NumericUpDown /template/ TextBox:focus` sets the border thickness to 0, so its frame stays 1px: measured on the
/// reference's Upload settings, #521), and for a box that holds no input. Its padding and border send a press to the
/// input inside ([`crate::text_menu::frame`]).
pub fn text_box_frame(enabled: bool, p: &Palette) -> gpui::Div {
    let hover = hsla(p.control_background_hover);
    content_text(div())
        .h(px(32.0))
        .px(px(8.0))
        .flex()
        .items_center()
        .rounded(px(4.0))
        .scaled_border(1.0)
        .border_color(hsla(p.border))
        .bg(hsla(if enabled { p.control_background } else { p.control_background_disabled }))
        .when(enabled, |d| d.hover(move |s| s.bg(hover)))
        .text_color(hsla(if enabled { p.text } else { p.text_secondary }))
        .child(crate::text_menu::frame(enabled))
}

/// The frame of a `TextBox` around the text input whose focus handle is `focus` ([`text_box_frame`] with the focused
/// look, [`focused_text_box`]). Add the input and the frame's other children after it.
pub fn text_box_frame_for(focus: &FocusHandle, enabled: bool, p: &Palette) -> gpui::Div {
    text_box_frame(enabled, p).child(focused_text_box(focus, enabled, p))
}

/// How a `TextBox` looks while its input has the focus, over its rest look: Fluent's focused template sets
/// `TextControlBorderThemeThicknessFocused` (2) on `PART_BorderElement`, and ShareX's `TextBox:focus` sets its
/// `ShareX.Brush.Border` and `Control.Background` there, after its `:pointerover` style, so a focused box under the
/// pointer keeps the rest background.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FocusedTextBox {
    /// The border, drawn inward from the box's edge.
    pub border_width: f32,
    pub border: Rgba8,
    pub background: Rgba8,
}

/// The look of an enabled `TextBox` whose input has the focus, or `None` when it has its rest look (a disabled box
/// can't take the focus). Measured on the reference's Custom uploader settings, History and Application settings
/// (#521): the border is 2px in both themes (31 dark, 229 light) for single-line, multi-line and auto-complete boxes,
/// the fill stays 46 / 245 with the pointer over it, and the text doesn't move.
pub fn focused_text_box_look(focused: bool, enabled: bool, p: &Palette) -> Option<FocusedTextBox> {
    (focused && enabled).then_some(FocusedTextBox { border_width: 2.0, border: p.border, background: p.control_background })
}

/// The focused look of a `TextBox` ([`focused_text_box_look`]) while `focus` has the focus, for a frame built by hand
/// on [`text_box_frame`] or [`crate::fields::text_box`]: add it as the frame's first child, so it is drawn over the
/// frame's background and border and under the input, as `PART_BorderElement` is drawn under the text. It covers the
/// frame's 1px border and grows inward, so nothing in the box moves: Fluent's template places the text by the
/// `TextBox`'s own 1px `BorderThickness`, not the focused border's.
pub fn focused_text_box(focus: &FocusHandle, enabled: bool, p: &Palette) -> impl IntoElement + use<> {
    FocusedBorder { focus: focus.clone(), look: focused_text_box_look(true, enabled, p) }
}

/// A child laid over its text box frame (absolute, inset 0) that paints `look` while `focus` has the focus. Focus
/// changes redraw the window, so it is read when painting.
struct FocusedBorder {
    focus: FocusHandle,
    /// The focused look, `None` for a disabled box.
    look: Option<FocusedTextBox>,
}

impl Element for FocusedBorder {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let style = crate::element::cover_style();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut Window, _: &mut App) {}

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, _: &mut App) {
        let Some(look) = self.look.filter(|_| self.focus.is_focused(window)) else { return };
        // An absolute child is laid out inside its parent's border: grow by the frame's border, as laid out, to cover it.
        let edge = px(crate::border::width_at(TEXT_BOX_BORDER, window.scale_factor()));
        let bounds = bounds.dilate(edge);
        window.paint_quad(gpui::quad(bounds, Corners::all(px(TEXT_BOX_RADIUS)), hsla(look.background), Edges::all(px(crate::border::width_at(look.border_width, window.scale_factor()))), hsla(look.border), BorderStyle::Solid));
    }
}

/// The border and corner radius of a [`text_box_frame`].
pub(crate) const TEXT_BOX_BORDER: f32 = 1.0;
const TEXT_BOX_RADIUS: f32 = 4.0;

/// The width of an editable `ComboBox`'s drop-down column: Fluent's template is a `Grid` with
/// `ColumnDefinitions="*,32"` over the whole combo, border included, with the text box in the first column.
pub const EDIT_COMBO_DROP_WIDTH: f32 = 32.0;

/// How an editable `ComboBox` looks: the combo's own frame (`Border#Background`) and what its text part
/// (`PART_EditableTextBox`) paints over it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EditComboLook {
    /// The combo's fill, under its 1px [`Palette::border`].
    pub background: Rgba8,
    /// The text part's fill, with no border, over the combo's fill and border; `None` when it paints nothing.
    pub text_part: Option<Rgba8>,
}

/// The look of an enabled editable `ComboBox` (the Host filter, the only one ported, is never disabled, so there is
/// no disabled look).
///
/// Fluent's template lays a `Grid` (`ColumnDefinitions="*,32"`) over the whole combo, border included, with the text
/// box in the first column. That `TextBox` has no border (`BorderThickness` 0, `TextControlBorderThemeThicknessFocused`
/// 0) and a transparent background at rest, pointer over and focused, but ShareX's `TextBox:pointerover` and
/// `TextBox:focus` styles set `PART_BorderElement`'s background over that (`Control.Background.Hover`, then
/// `Control.Background`, which comes later and wins when both apply). So in those states the text box fills its
/// column, corners rounded by its own `CornerRadius` 4, over the combo's border on the top, bottom and left, while the
/// combo's own `:pointerover` fill shows in the drop-down column. Measured on the reference's History Host filter
/// (#533), dark / light: at rest the border (31 / 229) shows all round on 46 / 245; with the pointer over the text
/// part it is covered by 58 / 235; focused (also with the pointer over the combo, and while the drop-down is open
/// with the text box focused) by 46 / 245, with 58 / 235 in the drop-down column when the pointer is over the combo.
/// The pointer over the drop-down column alone is the combo's own hover and covers nothing.
pub fn edit_combo_look(focused: bool, over_text_part: bool, over_combo: bool, p: &Palette) -> EditComboLook {
    let text_part = if focused {
        Some(p.control_background)
    } else if over_text_part {
        Some(p.control_background_hover)
    } else {
        None
    };
    EditComboLook {
        background: if over_combo || over_text_part { p.control_background_hover } else { p.control_background },
        text_part,
    }
}

/// Paints an editable `ComboBox` ([`edit_combo_look`]) whose text input has `focus`, for a frame laid out with a
/// transparent 1px border ([`crate::fields::edit_combo_box`]): add it as the frame's first child, so it is drawn
/// under the input and the drop-down column. GPUI draws a div's own border over its children, so the frame can't
/// draw its border itself: the text part has to cover it.
pub fn edit_combo_frame(focus: &FocusHandle, p: &Palette) -> impl IntoElement + use<> {
    EditComboFrame { focus: focus.clone(), palette: p.clone() }
}

/// A child laid over its combo frame (absolute, inset 0). Focus changes redraw the window, and a pointer move that
/// enters or leaves the combo or its text part redraws its view, as a `hover` style does.
struct EditComboFrame {
    focus: FocusHandle,
    palette: Palette,
}

/// The combo's outer box and its text part's, for a frame whose inside (within its border) is `inner` and whose
/// border is laid out at `border`: the text part is the outer box minus the drop-down column.
fn edit_combo_bounds(inner: Bounds<Pixels>, border: Pixels) -> (Bounds<Pixels>, Bounds<Pixels>) {
    (inner.dilate(border), crate::text_menu::frame_region(inner, border, px(EDIT_COMBO_DROP_WIDTH)))
}

impl Element for EditComboFrame {
    type RequestLayoutState = ();
    /// The combo's hitbox and its text part's.
    type PrepaintState = (Hitbox, Hitbox);

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let style = crate::element::cover_style();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, _: &mut App) -> (Hitbox, Hitbox) {
        // An absolute child is laid out inside its parent's border: grow by the frame's border, as laid out.
        let edge = px(crate::border::width_at(TEXT_BOX_BORDER, window.scale_factor()));
        let (outer, part) = edit_combo_bounds(bounds, edge);
        // Plain hitboxes: the input and the drop-down column drawn over them don't hide them, as they are inside the
        // combo (and the input inside the text box) in Avalonia.
        (window.insert_hitbox(outer, HitboxBehavior::Normal), window.insert_hitbox(part, HitboxBehavior::Normal))
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), hitboxes: &mut (Hitbox, Hitbox), window: &mut Window, _: &mut App) {
        let (combo, part) = hitboxes.clone();
        // Under the pointer whatever the last input was: Avalonia keeps `:pointerover` while the text box is typed
        // into, where `Hitbox::is_hovered` turns false after a key until the pointer moves. This hit test skips that
        // check; it also sees through a `BlockMouseExceptScroll` cover, but stops at a `BlockMouse` one, so the open
        // list's dismiss layer (`occlude`) still hides the hover, as the C# combo shows none while its list is open.
        let over = |hitbox: &Hitbox, window: &Window| hitbox.should_handle_scroll(window);
        let hovered = (over(&combo, window), over(&part, window));
        let (combo_hit, part_hit) = (combo.clone(), part.clone());
        let view = window.current_view();
        window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Capture && (over(&combo_hit, window), over(&part_hit, window)) != hovered {
                cx.notify(view);
            }
        });
        let p = &self.palette;
        let look = edit_combo_look(self.focus.is_focused(window), hovered.1, hovered.0, p);
        let radius = Corners::all(px(TEXT_BOX_RADIUS));
        window.paint_quad(gpui::quad(combo.bounds, radius, hsla(look.background), Edges::all(px(crate::border::width_at(TEXT_BOX_BORDER, window.scale_factor()))), hsla(p.border), BorderStyle::Solid));
        if let Some(fill) = look.text_part {
            window.paint_quad(gpui::quad(part.bounds, radius, hsla(fill), Edges::default(), gpui::transparent_black(), BorderStyle::Solid));
        }
    }
}

/// The text input inside a text box frame. The frame's padding places the text, so the input adds none of its own
/// (`TextBox.form-control`: the text starts 1px border + 8px padding in, not GPUI's own 10px more). Name it after its
/// label with [`crate::a11y::text_input`].
pub fn frame_input(state: &gpui::Entity<gpui::component::input::InputState>) -> gpui::component::input::Input {
    gpui::component::input::Input::new(state).appearance(false).px_0().py_0()
}

/// A `TextBox.form-control` in a settings window: [`text_box_frame`] with the settings window spacing
/// (`ShareX.Density.Settings.ControlMinHeight` and `ControlPadding`), without the focused look: for a
/// `NumericUpDown.form-control` (a `TextBox` takes [`settings_text_box_for`]).
pub fn settings_text_box(enabled: bool, p: &Palette, d: &sharex_theme::Density) -> gpui::Div {
    text_box_frame(enabled, p)
        .h(px(d.settings_control_min_height))
        .pl(px(d.settings_control_padding.left))
        .pr(px(d.settings_control_padding.right))
}

/// A `TextBox.form-control` in a settings window around the input whose focus handle is `focus`:
/// [`settings_text_box`] with the focused look ([`focused_text_box`]).
pub fn settings_text_box_for(focus: &FocusHandle, enabled: bool, p: &Palette, d: &sharex_theme::Density) -> gpui::Div {
    settings_text_box(enabled, p, d).child(focused_text_box(focus, enabled, p))
}

/// How the spinner of a `NumericUpDown.form-control` (its `ButtonSpinner`'s two `RepeatButton`s) is painted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NumberSpinnerLook {
    /// The buttons' fill over the box's, `None` when they show the box's own.
    pub fill: Option<Rgba8>,
    /// The chevrons.
    pub glyph: Rgba8,
    /// Whether the box keeps its border round the text part, with the 1px line between the text and the up button.
    pub text_border: bool,
}

/// The spinner of a `NumericUpDown.form-control`, enabled or not. Enabled, the buttons show the box's fill with
/// chevrons in `RepeatButtonForeground` (`SystemBaseHighColor`, [`Palette::text_strong`]). Disabled, Fluent's
/// `RepeatButtonBackgroundDisabled` (`SystemBaseLowColor`, #33 of [`Palette::text_strong`]) lies over the box's
/// disabled fill, with `RepeatButtonForegroundDisabled` ([`Palette::text_disabled`]) chevrons, and the text part loses
/// its border. Measured on the reference's Region capture with a hotkey's capture settings inherited (#722), dark: the
/// text part is 56 to its edges, the buttons 96 with 156 chevrons inside a 31 border on the top, right and bottom and
/// between them, against 46 with 31 borders everywhere when enabled. The value keeps `ShareX.Brush.Text` either way
/// (ShareX's `NumericUpDown /template/ TextBox` sets it).
pub fn number_spinner_look(enabled: bool, p: &Palette) -> NumberSpinnerLook {
    if enabled {
        NumberSpinnerLook { fill: None, glyph: p.text_strong, text_border: true }
    } else {
        NumberSpinnerLook { fill: Some(Rgba8 { a: 0x33, ..p.text_strong }), glyph: p.text_disabled, text_border: false }
    }
}

/// A `NumericUpDown.form-control` in a settings window: [`settings_text_box`] `width` wide and
/// `ShareX.Density.Settings.NumberBoxHeight` high, `input` centred in it and the spinner on the right, two 34px buttons
/// side by side ([`number_spinner_look`]). A disabled box takes no press on its buttons and shows no pointer-over, nor
/// on its text: give it a read-only `input` rather than a disabled one, as ShareX's `NumericUpDown` style keeps a
/// disabled box's text in `ShareX.Brush.Text` (its template's `TextPresenter` foreground outranks `TextBox:disabled`'s),
/// where a disabled input draws its text at half opacity.
///
/// Its spinner buttons can be disabled on their own (`spin`: up, down), as `NumericUpDown` disables a button at its end
/// of the range and both while the typed text isn't a number it takes (`SetValidSpinDirection`): such a button is
/// filled and its chevron dimmed as in a disabled box (measured on the C# app, dark: 88 fill over 46, chevrons about
/// 151), and takes no press. `state` is the text of `input`, for the keyboard and the wheel ([`SpinKeys`]).
#[allow(clippy::too_many_arguments)]
pub fn number_box_spin(
    id: &str,
    enabled: bool,
    spin: (bool, bool),
    width: f32,
    input: impl IntoElement,
    state: &gpui::Entity<gpui::component::input::InputState>,
    up: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    down: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    p: &Palette,
    d: &sharex_theme::Density,
) -> gpui::Div {
    let look = number_spinner_look(enabled, p);
    let (up_on, down_on) = (enabled && spin.0, enabled && spin.1);
    // ShareX's `NumericUpDown /template/ TextBox` style takes the `TextBox`'s padding away, so the value is centred
    // between the border and the spinner, not inside `ControlPadding` (measured on the C# Destination settings, 256 in
    // ImageShack's thumbnail width: x 502..521 in a text part from 481 to 540).
    let frame = settings_text_box(enabled, p, d).w(px(width)).h(px(d.settings_number_box_height)).pl(px(0.0)).pr(px(0.0));
    // The value's line is a pixel lower than GPUI centres it: Avalonia centres the 32px `TextBox` in the box on whole
    // pixels and its 17px line in that, 7.5px down, which layout rounding makes 8, so the line's top is 12px into the
    // 40px box and its baseline at 25.6, drawn at 26; GPUI centres the input's 20px line at 10, baseline 25.1, drawn at
    // 25 (#975 row 12: the reference's "3" at y 336..347 in a box at 321..360, ours at 335..346). Two pixels of padding
    // above move GPUI's centre down one.
    let text = div().flex_1().pt(px(2.0)).when(!enabled, |t| t.capture_any_mouse_down(|_, _, cx| cx.stop_propagation()));
    let spinner = crate::text_menu::keeps_press(div().h_full().flex());
    if look.text_border {
        let (up, down) = (Rc::new(up), Rc::new(down));
        let key = |click: Rc<dyn Fn(&gpui::ClickEvent, &mut Window, &mut App)>| move |e: &gpui::ClickEvent, window: &mut Window, cx: &mut App| click(e, window, cx);
        let frame = frame.spin_keys(state, up_on.then(|| key(up.clone())), down_on.then(|| key(down.clone())));
        let (up, down) = (key(up), key(down));
        let up_button = spin_button(SharedString::from(format!("{id}-up")), true, up_on, p, up);
        let down_button = spin_button(SharedString::from(format!("{id}-down")), false, down_on, p, down);
        return frame.child(text.child(input)).child(spinner.child(up_button).child(down_button));
    }
    // Disabled, the box has neither border nor fill of its own: the text part is a rounded box of the disabled fill
    // as wide as the enabled box's text part and its left border, and the spinner's buttons draw their own borders
    // (measured on the C# Task settings > Image, #975 row 14: the text part 479..540 with 4px corners over the card's
    // background, the spinner's top and bottom border from 540, its fill from 541).
    let frame = frame.border_0().bg(gpui::transparent_black());
    // The frame's border as laid out at the window's scale, for the disabled spinner's own edge.
    let border = crate::border::width_at(TEXT_BOX_BORDER, crate::border::scale());
    let button = |suffix: &str, up: bool| {
        spin_button_node(SharedString::from(format!("{id}-{suffix}")), up)
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .when_some(look.fill, |b, fill| b.bg(hsla(fill)))
            .child(spinner_glyph(up, look.glyph))
    };
    // The frame has no border here: the buttons draw the spinner's own on the top, right and bottom. The chevrons
    // start a pixel in, as in [`spin_button`], so they stay where the enabled box has them.
    let up_button = button("up", true).w(px(34.0 - border)).pl(px(1.0)).scaled_border_t(1.0).scaled_border_b(1.0).border_color(hsla(p.border));
    let down_button = button("down", false).w(px(34.0 + border)).pl(px(1.0)).scaled_border(1.0).border_color(hsla(p.border)).rounded_tr(px(4.0)).rounded_br(px(4.0));
    // The spinner starts a pixel left of the up button, under the text part's last column, with only its top and
    // bottom border there: the text part's rounded corners show the background between them. The buttons' fill lies
    // over the box's disabled fill (96 on dark), which the frame no longer draws.
    let text = text.h_full().flex().flex_col().justify_center().rounded(px(4.0)).bg(hsla(p.control_background_disabled));
    let edge = div().w(px(border)).h_full().flex_none().scaled_border_t(1.0).scaled_border_b(1.0).border_color(hsla(p.border));
    let buttons = div().h_full().flex().rounded_tr(px(4.0)).rounded_br(px(4.0)).bg(hsla(p.control_background_disabled)).child(up_button).child(down_button);
    frame.child(text.child(input)).child(spinner.ml(px(-border)).child(edge).child(buttons))
}

/// The name of a `NumericUpDown`'s spinner button for screen readers: Avalonia's `RepeatButton`s show only a chevron and
/// have no name, so these have one (#511).
pub fn spin_button_name(up: bool) -> SharedString {
    sharex_l10n::tr(if up { sharex_l10n::main::AccessibleName_Increase } else { sharex_l10n::main::AccessibleName_Decrease }).into()
}

/// The element of a spinner button, a `Button` node named [`spin_button_name`].
fn spin_button_node(id: impl Into<gpui::ElementId>, up: bool) -> gpui::Stateful<gpui::Div> {
    crate::a11y::button(div().id(id), spin_button_name(up))
}

/// One of a `NumericUpDown`'s two spinner buttons (Fluent's `ButtonSpinner` `RepeatButton`s) in an enabled box's frame:
/// 34px wide behind a 1px left border in [`Palette::border`], the down button (`up` false) with the box's rounded right
/// corners, and Fluent's 16x8 chevron ([`spinner_glyph`]). `on` is whether it steps: false at its end of the range,
/// while the box's text isn't a number it takes (`SetValidSpinDirection`) or when the box is disabled. An enabled
/// button shows the box's fill with a `RepeatButtonForeground` chevron and Fluent's pointer-over fill, and runs `click`,
/// again and again while it is held ([`crate::hold_repeat`]);
/// one that isn't is filled and dimmed as [`number_spinner_look`] draws a disabled box's buttons and takes no press.
/// Put both in a [`crate::text_menu::keeps_press`] row at the frame's right end, the frame without right padding.
pub fn spin_button(
    id: impl Into<gpui::ElementId>,
    up: bool,
    on: bool,
    p: &Palette,
    click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let look = number_spinner_look(on, p);
    let hover = hsla(p.control_background_hover);
    let click = Rc::new(click);
    let held = crate::hold_repeat::hold_repeat(on.then(|| click.clone() as _));
    // The 16px chevron is centred in the 33px after the button's left border, 8.5px in, which Avalonia's layout
    // rounding puts at 9 (measured: 10px from the border's left edge) and GPUI's at 8: start it a pixel in.
    spin_button_node(id, up)
        .w(px(34.0))
        .h_full()
        .flex_none()
        .pl(px(1.0))
        .scaled_border_l(1.0)
        .border_color(hsla(p.border))
        .when(!up, |b| b.rounded_tr(px(4.0)).rounded_br(px(4.0)))
        .flex()
        .items_center()
        .justify_center()
        .when_some(look.fill, |b, fill| b.bg(hsla(fill)))
        .relative()
        .child(spinner_glyph(up, look.glyph))
        .child(held)
        .when(on, |b| b.hover(move |s| s.bg(hover)).on_click(move |e, window, cx| click(e, window, cx)))
}

/// The keyboard and the wheel of a `NumericUpDown`, for the frame around its input ([`spin_button`] has its buttons).
pub trait SpinKeys: InteractiveElement + Sized {
    /// Up and Down step the box while `input` has the keyboard, and so does the wheel over it, as Avalonia's
    /// `ButtonSpinner` does with or without its buttons shown (`ShowButtonSpinner`). `up` and `down` are the clicks of
    /// those buttons, `None` where the button is disabled: the key and the wheel then do nothing, but stay the box's.
    fn spin_keys(
        self,
        input: &gpui::Entity<gpui::component::input::InputState>,
        up: Option<impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static>,
        down: Option<impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static>,
    ) -> Self {
        let step = Rc::new(move |increase: bool, window: &mut Window, cx: &mut App| {
            let click = gpui::ClickEvent::default();
            match (increase, &up, &down) {
                (true, Some(up), _) => up(&click, window, cx),
                (false, _, Some(down)) => down(&click, window, cx),
                _ => {}
            }
        });
        let wheel = step.clone();
        let input = input.clone();
        self.capture_key_down(move |e, window, cx| {
            let increase = match e.keystroke.key.as_str() {
                "up" => true,
                "down" => false,
                _ => return,
            };
            // Shift and the arrows select the box's text.
            if !e.keystroke.modifiers.modified() {
                cx.stop_propagation();
                step(increase, window, cx);
            }
        })
        .on_scroll(move |e, window, cx| {
            if gpui::Focusable::focus_handle(&input, cx).is_focused(window) {
                cx.stop_propagation();
                match crate::wheel::step(e.delta, e.modifiers.shift) {
                    0 => {}
                    steps => wheel(steps > 0, window, cx),
                }
            }
        })
    }
}

impl<E: InteractiveElement> SpinKeys for E {}

/// Fluent's `ButtonSpinnerIncreaseButtonIcon` (`M0,9 L10,0 20,9 19,10 10,2 1,10 z`) and its decrease twin.
const SPINNER_UP_PATH: [(f32, f32); 6] = [(0.0, 9.0), (10.0, 0.0), (20.0, 9.0), (19.0, 10.0), (10.0, 2.0), (1.0, 10.0)];
const SPINNER_DOWN_PATH: [(f32, f32); 6] = [(0.0, 1.0), (10.0, 10.0), (20.0, 1.0), (19.0, 0.0), (10.0, 8.0), (1.0, 0.0)];

/// A spinner button's chevron as Fluent's `ButtonSpinner` draws it: a 16x8 `PathIcon` (the 20x10 path at 80%) filled
/// in `color`, as a path rather than an icon image, so its strokes come out as heavy as Avalonia's (measured on the C#
/// Destination settings, light: #0E0E0F at the darkest, where the icon image gave #595959).
fn spinner_glyph(up: bool, color: Rgba8) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let (x, y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
            let points = spinner_points(up).map(|(px_, py_)| gpui::point(px(x + px_), px(y + py_)));
            crate::hairline::fill_polygon(window, &points, hsla(color));
        },
    )
    .w(px(16.0))
    .h(px(8.0))
}

/// The chevron's outline in its 16x8 box.
fn spinner_points(up: bool) -> [(f32, f32); 6] {
    (if up { SPINNER_UP_PATH } else { SPINNER_DOWN_PATH }).map(|(x, y)| (x * 0.8, y * 0.8))
}

/// A section title in a settings card (`TextBlock.section-title`: 15px SemiBold, margin 0,4,0,3).
pub fn section_title(text: impl Into<SharedString>, p: &Palette) -> gpui::Div {
    div().mt(px(4.0)).mb(px(3.0)).text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).text_color(hsla(p.text)).child(text.into())
}

/// A hint line (`TextBlock.hint`: 12px, secondary text, wrapping).
pub fn hint(text: impl Into<SharedString>, p: &Palette) -> gpui::Div {
    div().text_size(px(12.0)).text_color(hsla(p.text_secondary)).child(crate::line_text::wrapping(text))
}

/// The theme's palette.
pub fn palette(cx: &App) -> Palette {
    Theme::get(cx).palette.clone()
}

/// The switch of a `ToggleSwitch` alone, for a row that takes the pointer itself: a 40x20 pill (a 1px border when
/// off, the accent when on) with a 10px knob, which slides to its end when the state changes ([`KnobSlide`]). It
/// takes no pointer of its own. A row that is a `ToggleButton` around the switch (the editor's
/// `LabeledToggleSwitch`, whose `side-panel-toggle-row` style gives the switch the row's pointer-over and pressed
/// looks) joins [`SWITCH_GROUP`]; one whose switch only ever shows its rest look (the tool grid's
/// `IsHitTestVisible="False"` switches) doesn't. A disabled switch (`enabled` false) draws Fluent's disabled colours.
/// It keeps its slide and pressed state under the nearest element with an id, which must hold no other switch.
pub fn switch_pill(on: bool, enabled: bool, p: &Palette) -> gpui::Div {
    pill(on, enabled, p, None)
}

/// A `ToggleSwitch` (Fluent) with its header above: a 40x20 pill (1px border when off, the accent when on) with
/// a 10px knob, in a 32px tall row. The header is its string content, an `AccessText` in Inter SemiBold 13 (ShareX's
/// `ToggleSwitch` style), laid out as Avalonia does ([`crate::rounded_text`]); measured on the reference (#575),
/// "Remember search text" is 142x54. Fluent's `ToggleSwitch` is left aligned, so in a column it is as wide as its
/// header, not the column. The knob follows a drag ([`KnobPress`]).
///
/// Only the header's text ([`crate::rounded_text::RoundedText::report_hit_bounds`]) and `SwitchAreaGrid`, the 52x22
/// around the pill, take the pointer (#687): a click on either toggles the switch and focuses it, and the pointer on
/// either gives the pill its pointer-over look. The rest of the control takes no click, focus, look or hand cursor,
/// as the 6px under the header, the 5px rows above and below the switch area, and the column right of it take none
/// in the reference ([`switch_dead_zones`]); the reference hands the pointer there to what is under the control, and
/// this blocks it but the scroll wheel ([`SwitchDeadZones`]), which makes no difference under the History windows'
/// switches. The focus adorner outlines the switch area, as Fluent's `IsTemplateFocusTarget`
/// puts it there, and the screen reader's switch is the whole control, as Avalonia's peer is.
pub fn toggle_switch(
    id: impl Into<ElementId>,
    header: impl Into<SharedString>,
    on: bool,
    p: &Palette,
    on_toggle: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let on_toggle = Rc::new(on_toggle);
    let toggle: SwitchToggle = {
        let on_toggle = on_toggle.clone();
        Rc::new(move |_, w, cx| on_toggle(!on, w, cx))
    };
    let clicks = Rc::new(SwitchClicks::default());
    let pill = drag_pill(on, true, p, toggle.clone(), clicks.clone());
    let header: SharedString = header.into();
    let header_hit = Rc::new(Cell::new(None));
    let a11y_clicks = clicks.clone();
    crate::a11y::switch(div().id(id), header.clone(), on)
        .self_start()
        .flex()
        .flex_col()
        .min_w(px(SWITCH_AREA.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(hsla(p.text))
        // Fluent's `ToggleSwitchTopHeaderMargin` (0,0,0,6) under the 16px header: 54 high in all, as measured.
        .child(
            content_text(div().mb(px(6.0)).flex())
                .child(crate::rounded_text::rounded_text(header).report_hit_bounds(header_hit.clone())),
        )
        // The pill under the template's 6px row, rounded on its own, as [`switch`] places it (#1087).
        .child(div().h(px(SWITCH_PILL.1 + 2.0 * SWITCH_ROW_MARGIN)).child(pill.mt(px(crate::layout_round::round(SWITCH_ROW_MARGIN, crate::border::scale())))))
        // After the header and the pill, whose hitboxes and text it needs, and over the control's own hitbox.
        .child(SwitchDeadZones { header: header_hit })
        // The header takes the pointer too, so pointing at it or pressing it shows the switch's looks.
        .group(SWITCH_GROUP)
        .cursor_pointer()
        .on_click(click_unless_dragged(toggle, clicks))
        // GPUI clicks an element for a screen reader with a press at its centre, which is in no part that takes the
        // pointer here (it's right of the switch area): toggle the switch directly instead, as a key does.
        .on_a11y_action(gpui::AccessibleAction::Click, move |_, w, cx| {
            a11y_clicks.toggled.set(true);
            on_toggle(!on, w, cx)
        })
        .map(|d| crate::focus::tab_stop_ring_on(d, true, p, header_switch_area))
}

/// `SwitchAreaGrid`'s size: the pill and the 12px column after it (empty On and Off content), and the pill's row less
/// its 5px top and bottom margins.
const SWITCH_AREA: (f32, f32) = (SWITCH_PILL.0 + SWITCH_CONTENT_GAP, SWITCH_PILL.1 + 2.0 * (SWITCH_ROW_MARGIN - SWITCH_AREA_MARGIN));

/// Where `SwitchAreaGrid` is in a header [`toggle_switch`] laid out in `control`: at the left of the 32px row at the
/// bottom, 5px down. Measured on the reference's History settings (#687): "Remember window size and position" at
/// 449,347 (230x54) takes clicks in 449..500 by 374..395.
fn header_switch_area(control: Bounds<Pixels>) -> Bounds<Pixels> {
    let top = control.bottom() - px(SWITCH_PILL.1 + 2.0 * SWITCH_ROW_MARGIN - SWITCH_AREA_MARGIN);
    Bounds::new(gpui::point(control.left(), top), gpui::size(px(SWITCH_AREA.0), px(SWITCH_AREA.1)))
}

/// The parts of `control` that don't take the pointer: all of it but the `hits` (each cut to the control), as
/// rectangles in bands from the top down. GPUI hitboxes are rectangles, so the rest of a control that takes the
/// pointer in a few parts of it is covered by these.
pub(crate) fn switch_dead_zones(control: Bounds<Pixels>, hits: &[Bounds<Pixels>]) -> Vec<Bounds<Pixels>> {
    let hits: Vec<Bounds<Pixels>> = hits.iter().map(|h| h.intersect(&control)).filter(|h| h.size.width > px(0.0) && h.size.height > px(0.0)).collect();
    let mut ys: Vec<Pixels> = vec![control.top(), control.bottom()];
    ys.extend(hits.iter().flat_map(|h| [h.top(), h.bottom()]));
    ys.sort();
    ys.dedup();
    let mut zones = Vec::new();
    for band in ys.windows(2) {
        let (top, bottom) = (band[0], band[1]);
        let mut covered: Vec<(Pixels, Pixels)> = hits.iter().filter(|h| h.top() <= top && h.bottom() >= bottom).map(|h| (h.left(), h.right())).collect();
        covered.sort();
        let mut x = control.left();
        for (left, right) in covered.into_iter().chain([(control.right(), control.right())]) {
            if left > x {
                zones.push(Bounds::new(gpui::point(x, top), gpui::size(left - x, bottom - top)));
            }
            x = x.max(right);
        }
    }
    zones
}

/// Laid over a header [`toggle_switch`] (absolute, inset 0): covers the parts of it that don't take the pointer
/// ([`switch_dead_zones`]) with hitboxes that block the pointer but not the scroll wheel, so the control's own hitbox,
/// which GPUI makes as big as the control, isn't hovered or pressed there: no click, no focus, no pointer-over or
/// pressed look, no hand cursor. What is under the control doesn't get the pointer there either (nothing under the
/// History windows' switches takes it).
struct SwitchDeadZones {
    /// Where the header's text takes the pointer, reported by the text's prepaint, which comes before this one.
    header: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl Element for SwitchDeadZones {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let style = crate::element::cover_style();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, _: &mut App) {
        let hits: Vec<Bounds<Pixels>> = self.header.take().into_iter().chain([header_switch_area(bounds)]).collect();
        for zone in switch_dead_zones(bounds, &hits) {
            window.insert_hitbox(zone, HitboxBehavior::BlockMouseExceptScroll);
        }
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), _: &mut Window, _: &mut App) {}
}

/// The GPUI group whose pointer-over and pressed state a switch's pill shows: the part of a switch that takes the
/// pointer (`SwitchAreaGrid` and the header), or a row around [`switch_pill`] that is pressed as a whole. GPUI keeps it
/// pressed until the button comes up, wherever the pointer goes, as Avalonia's pointer capture does, so the pressed
/// look lasts through a drag of the knob.
pub const SWITCH_GROUP: &str = "sharex-switch";

/// Where the pointer is for a switch's look: Fluent's `:pointerover` and `:pressed`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SwitchPointer {
    Rest,
    Over,
    Pressed,
}

/// What fills a switch's track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrackFill {
    /// Nothing: what is under the switch shows through.
    None,
    /// ShareX's accent gradient (`ShareX.Brush.Accent`).
    Accent,
    Color(Rgba8),
}

/// The colours of a switch in one state; the knob is 10x10 in all of them (Avalonia's template doesn't grow it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SwitchLook {
    pub(crate) fill: TrackFill,
    /// The 1px border, if any (an on switch's `ToggleSwitchOnStrokeThickness` is 0).
    pub(crate) border: Option<Rgba8>,
    pub(crate) knob: Rgba8,
}

/// A switch's look (#669). ShareX's style keeps an enabled on switch in the accent colours whatever the pointer does;
/// an off or a disabled one takes Fluent's brushes ([`sharex_theme::ToggleSwitchBrushes`]), and a disabled one has no
/// pointer looks.
pub(crate) fn switch_look(on: bool, enabled: bool, pointer: SwitchPointer, p: &Palette) -> SwitchLook {
    let b = p.toggle_switch();
    match (enabled, on) {
        (true, true) => SwitchLook { fill: TrackFill::Accent, border: None, knob: p.accent_foreground },
        (true, false) => {
            let (border, fill) = match pointer {
                SwitchPointer::Rest => (b.stroke_off, TrackFill::None),
                SwitchPointer::Over => (b.stroke_off_pointer_over, TrackFill::None),
                SwitchPointer::Pressed => (b.stroke_off_pressed, TrackFill::Color(b.fill_off_pressed)),
            };
            SwitchLook { fill, border: Some(border), knob: b.knob_off }
        }
        (false, true) => SwitchLook { fill: TrackFill::Color(b.fill_on_disabled), border: None, knob: b.knob_on_disabled },
        (false, false) => SwitchLook { fill: TrackFill::None, border: Some(b.off_disabled), knob: b.off_disabled },
    }
}

/// The pill of a `ToggleSwitch` without its knob, at rest, and with the looks of [`SWITCH_GROUP`] under the pointer
/// and pressed when they differ.
fn switch_track(on: bool, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    // GPUI keeps the pressed state of an element with an id; the switch it is in has one, so this is unique.
    let track = div().id("switch-track").flex_none().w(px(SWITCH_PILL.0)).h(px(SWITCH_PILL.1)).rounded(px(SWITCH_PILL.1 / 2.0));
    let rest = switch_look(on, enabled, SwitchPointer::Rest, p);
    let track = match rest.fill {
        TrackFill::None => track,
        TrackFill::Accent => track.bg(accent_gradient(p)),
        TrackFill::Color(c) => track.bg(hsla(c)),
    };
    let track = match rest.border {
        Some(c) => track.scaled_border(1.0).border_color(hsla(c)),
        None => track,
    };
    let (over, pressed) = (switch_look(on, enabled, SwitchPointer::Over, p), switch_look(on, enabled, SwitchPointer::Pressed, p));
    let refine = |s: gpui::StyleRefinement, look: SwitchLook| {
        let s = match look.border {
            Some(c) => s.border_color(hsla(c)),
            None => s,
        };
        match look.fill {
            TrackFill::Color(c) => s.bg(hsla(c)),
            _ => s,
        }
    };
    // A group-hover style in every state gives the track a hitbox, and with it the release that ends GPUI's pressed
    // state: an off switch turned on or disabled while pressed (a key toggled it) would otherwise keep that state
    // and show it the next time it is off.
    track
        .group_hover(SWITCH_GROUP, move |s| refine(s, over))
        .when(pressed != rest, |t| t.group_active(SWITCH_GROUP, move |s| refine(s, pressed)))
}

/// What a switch does when its state changes from a click, a key or a drag of its knob.
type SwitchToggle = Rc<dyn Fn(&gpui::ClickEvent, &mut Window, &mut App)>;

/// What a switch's click handler and its knob tell each other between two frames (both are made with the switch).
#[derive(Default)]
struct SwitchClicks {
    /// The knob's release is not a click: set by the knob before the switch's click for that release comes.
    suppress: Cell<bool>,
    /// A key (or a touch tap) toggled the switch while its knob was pressed: the press is over, as the next frame
    /// would see. A new press clears it. A screen reader's click comes as a mouse click, but for a header
    /// [`toggle_switch`], which handles it itself and sets this too.
    toggled: Cell<bool>,
}

/// The switch's click handler: `toggle`, except for the pointer click that ends a drag of the knob
/// (`KnobsPanel_PointerReleased` marks that release handled, so `Button` doesn't click).
fn click_unless_dragged(toggle: SwitchToggle, clicks: Rc<SwitchClicks>) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
    move |e, w, cx| {
        match e {
            gpui::ClickEvent::Mouse(_) if clicks.suppress.replace(false) => return,
            gpui::ClickEvent::Mouse(_) => {}
            _ => clicks.toggled.set(true),
        }
        toggle(e, w, cx)
    }
}

/// The pill of a switch whose knob follows a drag ([`SwitchKnob`]), at rest where the state puts it.
fn drag_pill(on: bool, enabled: bool, p: &Palette, toggle: SwitchToggle, clicks: Rc<SwitchClicks>) -> gpui::Div {
    pill(on, enabled, p, Some((toggle, clicks)))
}

/// The track and the knob; the knob takes a press and a drag only with `drag`.
fn pill(on: bool, enabled: bool, p: &Palette, drag: Option<(SwitchToggle, Rc<SwitchClicks>)>) -> gpui::Div {
    let color = switch_look(on, enabled, SwitchPointer::Rest, p).knob;
    div()
        .flex_none()
        .relative()
        .w(px(SWITCH_PILL.0))
        .h(px(SWITCH_PILL.1))
        .child(switch_track(on, enabled, p))
        .child(SwitchKnob { on, enabled, color, drag })
}

/// `KnobTransitions`: a click, a key or any other change of the state moves the knob to its new end over 200 ms
/// (`DoubleTransition` on `Canvas.Left`, `CubicEaseOut`). Measured on the reference (#669): the knob is 4px along 35 ms
/// after a click's release, 12px at 69 ms, 18px at 118 ms and at its end by 170 ms, about 20 ms behind the curve, which
/// is the screen's own delay. A knob let go after a drag goes to its end at once (the drag turns the transition off).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct KnobSlide {
    /// The knob's `Canvas.Left` when the state changed (where it was drawn, so a click during a slide turns it back
    /// from there) and where it goes.
    from: f32,
    to: f32,
    start: Instant,
}

/// How long [`KnobSlide`] takes.
const KNOB_SLIDE: Duration = Duration::from_millis(200);

/// Avalonia's `CubicEaseOut`: `1 - (1 - t)³`.
fn cubic_ease_out(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
}

impl KnobSlide {
    pub(crate) fn new(from: f32, to: f32, start: Instant) -> Self {
        Self { from, to, start }
    }

    /// The knob's left at `now`.
    pub(crate) fn left(&self, now: Instant) -> f32 {
        let t = now.saturating_duration_since(self.start).as_secs_f32() / KNOB_SLIDE.as_secs_f32();
        self.from + (self.to - self.from) * cubic_ease_out(t)
    }

    pub(crate) fn done(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.start) >= KNOB_SLIDE
    }
}

/// `PART_SwitchKnob`'s width: how far `PART_MovingKnobs` travels (its `Canvas.Left`, 0 off and 20 on).
const KNOB_TRAVEL: f32 = 20.0;
/// The knob (`SwitchKnobOn` and `SwitchKnobOff`, 10x10 ellipses in the middle of the 20x20 `PART_MovingKnobs`) and
/// its distance from the pill's left and top edges at rest off.
const KNOB_SIZE: f32 = 10.0;
#[cfg(test)]
const KNOB_INSET: f32 = (SWITCH_PILL.1 - KNOB_SIZE) / 2.0;
/// `KnobsPanel_PointerMoved`: a press on the knob becomes a drag once the pointer is more than this far to either side.
const KNOB_DRAG_THRESHOLD: f32 = 3.0;

/// The knob's `Canvas.Left` at rest: 0 off, [`KNOB_TRAVEL`] on.
fn knob_rest(on: bool) -> f32 {
    if on { KNOB_TRAVEL } else { 0.0 }
}

/// [`on_knob_at`] at 100%.
#[cfg(test)]
fn on_knob(left: f32, point: (f32, f32)) -> bool {
    on_knob_at(left, point, KNOB_INSET, KNOB_SIZE)
}

/// Whether a press at `point`, from the pill's top left, is on the knob at `left`, `size` across and `inset` from the
/// pill's top and left edges as it is painted at the window's scale. `PART_MovingKnobs` has no background, so only its
/// ellipses take the pointer: a press on the track beside the knob is a plain click.
fn on_knob_at(left: f32, point: (f32, f32), inset: f32, size: f32) -> bool {
    let r = size / 2.0;
    let (dx, dy) = (point.0 - (inset + left + r), point.1 - (inset + r));
    dx * dx + dy * dy <= r * r
}

/// A press on a switch's knob, as Avalonia's `ToggleSwitch` follows it (`KnobsPanel_PointerPressed`, `Moved` and
/// `Released`): measured on the reference's Borderless window and History settings (#654).
///
/// - The press starts where the switch's state puts the knob. Moving the pointer more than 3px to either side makes it
///   a drag; up to 3px it stays a click.
/// - While dragging, the knob's left is where it started plus how far the pointer has moved across, kept between 0
///   and 20 (the knob at the track's ends). Vertical movement counts for nothing.
/// - On release, a drag sets the switch on when the knob's left is 10 or more (its centre on the track's right
///   half) and off otherwise, wherever the pointer is let go, so a knob dragged back to where it started changes
///   nothing. A press that never became a drag is a click: it toggles the switch when released over it.
///
/// The track and the knob keep the switch's colours until the release, and the knob goes to its end at once,
/// without the animation a click has (the drag turns `KnobTransitions` off).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct KnobPress {
    /// The switch's state when pressed.
    on: bool,
    /// The pointer's x when pressed.
    press_x: f32,
    dragging: bool,
    /// The knob's `Canvas.Left`.
    left: f32,
}

/// What a release does after a [`KnobPress`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KnobRelease {
    /// The press was a click: the switch toggles if it is released over the switch (`Button.OnPointerReleased`).
    Click,
    /// The press was a drag: the switch is now on or off.
    Set(bool),
}

impl KnobPress {
    pub(crate) fn new(on: bool, press_x: f32) -> Self {
        Self { on, press_x, dragging: false, left: knob_rest(on) }
    }

    /// The pointer moved to `x`; whether the knob moved.
    pub(crate) fn moved(&mut self, x: f32) -> bool {
        let dx = x - self.press_x;
        if !self.dragging && dx.abs() > KNOB_DRAG_THRESHOLD {
            self.dragging = true;
        }
        if !self.dragging {
            return false;
        }
        let left = (knob_rest(self.on) + dx).clamp(0.0, KNOB_TRAVEL);
        std::mem::replace(&mut self.left, left) != left
    }

    /// The pointer moved to `x` with the left button down or, if `button_down` is false, without it: the button came
    /// up where the window couldn't see it (outside it after the capture was lost). That ends the press with no
    /// change, and the knob goes back to where the state puts it; Avalonia would leave it where it was dragged until
    /// the next click (#654). `None` when the press is over, else whether the knob moved.
    pub(crate) fn pointer_moved(&mut self, x: f32, button_down: bool) -> Option<bool> {
        button_down.then(|| self.moved(x))
    }

    pub(crate) fn left(&self) -> f32 {
        self.left
    }

    pub(crate) fn released(&self) -> KnobRelease {
        if self.dragging { KnobRelease::Set(self.left >= KNOB_TRAVEL / 2.0) } else { KnobRelease::Click }
    }
}

/// A whole press on a switch that is `on`: pressed at `press` from the pill's top left, moved across to each x in
/// `path` (in the same space) and released, over the switch or not. The knob's left when released and the switch's
/// state after it.
#[cfg(test)]
pub(crate) fn knob_gesture(on: bool, press: (f32, f32), path: &[f32], released_over_switch: bool) -> (f32, bool) {
    let click = if released_over_switch { !on } else { on };
    if !on_knob(knob_rest(on), press) {
        return (knob_rest(on), click);
    }
    let mut knob = KnobPress::new(on, press.0);
    for &x in path {
        knob.moved(x);
    }
    match knob.released() {
        KnobRelease::Click => (knob.left(), click),
        KnobRelease::Set(state) => (knob.left(), state),
    }
}

/// A press on the knob in progress, and its slide, kept across frames.
struct KnobState {
    press: Option<(KnobPress, MouseDownEvent)>,
    /// A press ended without a change before its release, until the next left press.
    cancelled: bool,
    /// The state the knob was last drawn for (none before the first frame, which doesn't slide).
    shown: Option<bool>,
    /// Where the knob was last drawn.
    drawn_left: f32,
    slide: Option<KnobSlide>,
    /// A drag was let go: the change it makes in the next frame puts the knob at its end at once.
    dropped: bool,
    /// Ends the press when the window stops being active.
    _activation: gpui::Subscription,
}

/// Where a switch that is `on` draws its knob this frame, and its slide after: `state` is what the knob kept, `now`
/// the frame's time. A change of state since the last frame starts a slide from where the knob was drawn, unless a
/// drag was just let go; a drag of the knob puts it where the drag has it (a press that is still a click, the second
/// of a double click, leaves the slide running).
fn knob_frame_left(state: &mut KnobState, on: bool, now: Instant) -> f32 {
    let dropped = std::mem::take(&mut state.dropped);
    if state.shown.is_some_and(|shown| shown != on) {
        state.slide = (!dropped).then(|| KnobSlide::new(state.drawn_left, knob_rest(on), now));
    }
    state.shown = Some(on);
    let drag = state.press.as_ref().filter(|(press, _)| press.dragging).map(|(press, _)| press.left());
    if state.slide.is_some_and(|slide| slide.done(now)) || drag.is_some() {
        state.slide = None;
    }
    let left = match (drag, &state.slide) {
        (Some(left), _) => left,
        (None, Some(slide)) => slide.left(now),
        (None, None) => knob_rest(on),
    };
    state.drawn_left = left;
    left
}

impl KnobState {
    /// Ends the press with no change; whether there was one.
    fn cancel(&mut self) -> bool {
        let pressed = self.press.take().is_some();
        self.cancelled |= pressed;
        pressed
    }
}

/// Whether a left release leaves out the switch's own click (GPUI still clicks the switch the press was on): after a
/// drag, whose release isn't a click, and after a press that ended without a change, as `Button` clicks only while
/// `IsPressed`, which losing the pointer capture clears.
fn release_suppresses_click(released: Option<KnobRelease>, cancelled: bool) -> bool {
    cancelled || matches!(released, Some(KnobRelease::Set(_)))
}

/// The knob of a switch, laid over its 40x20 track. A left press on it starts a [`KnobPress`]; the pointer is
/// followed outside the switch and the window until the button comes up (GPUI captures the mouse while a button is
/// down). The press ends without a change if the button comes up where the window can't see it (the next move has
/// no button down) or the window stops being active, where Avalonia would leave the knob where it was dragged.
/// Without `drag` ([`switch_pill`]) the knob takes no pointer and only slides.
struct SwitchKnob {
    on: bool,
    enabled: bool,
    color: Rgba8,
    drag: Option<(SwitchToggle, Rc<SwitchClicks>)>,
}

/// The knob's frame, from prepaint.
struct KnobFrame {
    state: gpui::Entity<KnobState>,
    pill: Bounds<Pixels>,
    knob: Bounds<Pixels>,
    hitbox: Option<Hitbox>,
}

impl Element for SwitchKnob {
    type RequestLayoutState = ();
    type PrepaintState = KnobFrame;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        // Over the track, whose parent has no border.
        let mut style = crate::element::absolute_style();
        style.inset.top = px(0.0).into();
        style.inset.left = px(0.0).into();
        style.size.width = px(SWITCH_PILL.0).into();
        style.size.height = px(SWITCH_PILL.1).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, pill: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> KnobFrame {
        // Keyed under the switch's own id, which every switch builder gives the element around the pill.
        let state = window.use_keyed_state("switch-knob", cx, |window, cx| KnobState {
            press: None,
            cancelled: false,
            shown: None,
            drawn_left: 0.0,
            slide: None,
            dropped: false,
            _activation: cx.observe_window_activation(window, |s: &mut KnobState, window, cx| {
                if !window.is_window_active() && s.cancel() {
                    cx.notify();
                }
            }),
        });
        let (on, enabled) = (self.on, self.enabled);
        let now = Instant::now();
        // A press made on another state (a key toggled the switch meanwhile), or on a switch now disabled, is over.
        let (left, sliding) = state.update(cx, |s, _| {
            if s.press.as_ref().is_some_and(|(press, _)| press.on != on || !enabled) {
                s.cancel();
            }
            (knob_frame_left(s, on, now), s.slide.is_some())
        });
        if sliding {
            window.request_animation_frame();
        }
        // Avalonia rounds the knob's size up to device pixels and centres it in the pill halves to even: 13 device pixels
        // 6 in at 125%, 15 pixels 8 in at 150% (7.5), where a 10px knob 5px in fell a pixel high there (#1087).
        let scale = window.scale_factor();
        let knob_size = crate::layout_round::round_up(KNOB_SIZE, scale);
        let inset = crate::layout_round::center(SWITCH_PILL.1, knob_size, scale);
        let knob = Bounds::new(pill.origin + gpui::point(px(inset + left), px(inset)), gpui::size(px(knob_size), px(knob_size)));
        // `PART_MovingKnobs`, the 20x20 square around the knob: [`on_knob_at`] decides the circle, edge included, which a
        // 10x10 hitbox would leave out at its right and bottom (a hitbox holds its origin but not its far edges). It
        // stays where a press would start ([`on_knob_at`] tests the knob at rest) while the knob slides.
        let hit_left = if state.read(cx).press.is_some() { left } else { knob_rest(on) };
        let panel = Bounds::new(pill.origin + gpui::point(px(hit_left), px(0.0)), gpui::size(px(SWITCH_PILL.1), px(SWITCH_PILL.1)));
        let hitbox = (enabled && self.drag.is_some()).then(|| window.insert_hitbox(panel, HitboxBehavior::Normal));
        KnobFrame { state, pill, knob, hitbox }
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), frame: &mut KnobFrame, window: &mut Window, _: &mut App) {
        window.paint_quad(gpui::fill(frame.knob, hsla(self.color)).corner_radii(Corners::all(frame.knob.size.height / 2.0)));
        let (Some(hitbox), Some((toggle, clicks))) = (frame.hitbox.clone(), self.drag.clone()) else { return };
        let on = self.on;
        let origin = frame.pill.origin;
        // The knob as painted at this scale ([`KnobFrame::knob`]), for where a press starts a drag.
        let (inset, size) = (f32::from(frame.knob.origin.y - origin.y), f32::from(frame.knob.size.height));
        window.on_mouse_event({
            let (state, clicks) = (frame.state.clone(), clicks.clone());
            move |e: &MouseDownEvent, phase, window, cx| {
                if e.button != MouseButton::Left {
                    return;
                }
                if phase == DispatchPhase::Capture {
                    clicks.toggled.set(false);
                    if state.read(cx).cancelled {
                        state.update(cx, |s, _| s.cancelled = false);
                    }
                    return;
                }
                if !hitbox.is_hovered(window) {
                    return;
                }
                let at = e.position - origin;
                if on_knob_at(knob_rest(on), (f32::from(at.x), f32::from(at.y)), inset, size) {
                    // The switch still takes the press as a click would (focus, and the click if it doesn't become a drag).
                    state.update(cx, |s, _| s.press = Some((KnobPress::new(on, f32::from(e.position.x)), e.clone())));
                }
            }
        });
        // In the capture phase, so the knob follows the pointer whatever is under it.
        window.on_mouse_event({
            let state = frame.state.clone();
            move |e: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture || state.read(cx).press.is_none() {
                    return;
                }
                state.update(cx, |s, cx| {
                    let Some((press, _)) = &mut s.press else { return };
                    match press.pointer_moved(f32::from(e.position.x), e.pressed_button == Some(MouseButton::Left)) {
                        None => {
                            s.cancel();
                            cx.notify();
                        }
                        Some(true) => cx.notify(),
                        Some(false) => {}
                    }
                });
            }
        });
        window.on_mouse_event({
            let state = frame.state.clone();
            move |e: &MouseUpEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || e.button != MouseButton::Left {
                    return;
                }
                let keyed = clicks.toggled.replace(false);
                let (press, cancelled) = state.update(cx, |s, cx| {
                    // A key toggled the switch before the frame that would have ended the press was drawn.
                    if keyed {
                        s.cancel();
                    }
                    let press = s.press.take();
                    if press.is_some() {
                        cx.notify();
                    }
                    (press, std::mem::take(&mut s.cancelled))
                });
                let released = press.as_ref().map(|(press, _)| press.released());
                if matches!(released, Some(KnobRelease::Set(_))) {
                    state.update(cx, |s, _| s.dropped = true);
                }
                // The switch's own click comes after this, in the bubble phase.
                clicks.suppress.set(release_suppresses_click(released, cancelled));
                if let (Some(KnobRelease::Set(state)), Some((_, down))) = (released, press)
                    && state != on
                {
                    toggle(&gpui::ClickEvent::Mouse(gpui::MouseClickEvent { down, up: e.clone() }), window, cx);
                }
            }
        });
    }
}

/// A `ToggleSwitch` with no header, as Fluent's template lays it out: the 40x20 pill, a 12px column, then the On or
/// Off content; rows of 6px above and below the pill make it 32 tall. Only `SwitchAreaGrid` (margin 0,5, all three
/// columns) takes the pointer and is the focus target, so a click in the top or bottom 5px does nothing. Measured on
/// the reference's Borderless window (#643): each switch with empty content is 52x32 and takes clicks in the 52x22
/// in its middle, and the focus adorner outlines that 52x22.
#[derive(Clone, Copy, Debug, PartialEq)]
struct SwitchLayout {
    /// The control: `(width, height)`.
    size: (f32, f32),
    /// The part that takes the pointer and draws the focus adorner, inside the control: `(x, y, width, height)`.
    area: (f32, f32, f32, f32),
}

/// The pill's width, the column between it and the content (`ToggleSwitch`'s second column, `Width="12"`), and
/// the rows above and below it (`ToggleSwitchPreContentMargin` and `PostContentMargin`).
const SWITCH_PILL: (f32, f32) = (40.0, 20.0);
const SWITCH_CONTENT_GAP: f32 = 12.0;
const SWITCH_ROW_MARGIN: f32 = 6.0;
/// `SwitchAreaGrid`'s top and bottom margin.
const SWITCH_AREA_MARGIN: f32 = 5.0;

/// The layout of a header-less `ToggleSwitch` whose On and Off content is `content_width` wide (0 for `""`).
fn switch_layout(content_width: f32) -> SwitchLayout {
    let width = SWITCH_PILL.0 + SWITCH_CONTENT_GAP + content_width;
    let height = SWITCH_PILL.1 + 2.0 * SWITCH_ROW_MARGIN;
    SwitchLayout { size: (width, height), area: (0.0, SWITCH_AREA_MARGIN, width, height - 2.0 * SWITCH_AREA_MARGIN) }
}

/// A `ToggleSwitch` with empty On and Off content (`OnContent="" OffContent=""`), named `name` for screen readers:
/// 52x32, the pill at its left, and only the 52x22 in its middle takes a click or Tab (`SwitchLayout`). Space and
/// Enter toggle it while focused, as a click does, and its knob follows a drag ([`KnobPress`]): `on_click` runs once
/// for a drag that changes the state, on release, and not for one that doesn't. A disabled switch takes none of them
/// and draws Fluent's disabled colours.
///
/// For a row of text with the switch on the right, use [`switch_row`]; this is the switch alone, for a grid cell of
/// its own (the Image effects window's bool options).
pub fn switch(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    on: bool,
    enabled: bool,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Div {
    switch_with(id, name, None, on, enabled, p, on_click)
}

/// A `ToggleSwitch` whose On and Off content is the same `content` (the Inspect window's Always on top): the pill, the
/// 12px column and the content, as wide as they are (Fluent's switch is left aligned), 32 tall. The pill, the gap
/// and the content all take a click, in the 22px tall band in the middle (`SwitchLayout`); the knob follows a drag,
/// as [`switch`]'s does.
pub fn switch_with_content(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    content: impl IntoElement,
    on: bool,
    enabled: bool,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Div {
    switch_with(id, name, Some(content.into_any_element()), on, enabled, p, on_click)
}

fn switch_with(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    content: Option<AnyElement>,
    on: bool,
    enabled: bool,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Div {
    let layout = switch_layout(0.0);
    let (_, top, empty_width, area_height) = layout.area;
    let toggle: SwitchToggle = Rc::new(on_click);
    let clicks = Rc::new(SwitchClicks::default());
    // The pill is in the template Grid's middle row, under a 6px row that Avalonia rounds on its own (halves to even):
    // 8 device pixels down at 125%, 9 at 150%, where centring it in the 22px area under its 5px margin gave 7 and 8
    // (#1087). The area keeps its own rounded margin.
    let scale = crate::border::scale();
    let pill_top = crate::layout_round::round(SWITCH_ROW_MARGIN, scale) - crate::layout_round::round(top, scale);
    let pill = div()
        .flex_none()
        .h(px(area_height))
        .mr(px(SWITCH_CONTENT_GAP))
        .child(drag_pill(on, enabled, p, toggle.clone(), clicks.clone()).mt(px(pill_top)));
    let area = crate::a11y::switch(div().id(id), name, on)
        .flex_none()
        .h(px(area_height))
        .flex()
        .items_center()
        .group(SWITCH_GROUP)
        .child(pill)
        .map(|d| match content {
            Some(content) => d.child(content),
            None => d.w(px(empty_width)),
        })
        .when(enabled, |d| d.cursor_pointer().on_click(click_unless_dragged(toggle, clicks)))
        .map(|d| crate::focus::tab_stop(d, enabled, p));
    div().flex_none().h(px(layout.size.1)).pt(px(crate::layout_round::round(top, scale))).flex().child(area)
}

/// A `*,Auto` row of normal text and a `ToggleSwitch` with empty On and Off content on the right (`<Grid
/// ColumnDefinitions="*,Auto">` with a `TextBlock` and the switch: the tool windows' options). The text is a label
/// of its own and takes no click; only the switch does ([`switch`]), and the switch is named after the text for
/// screen readers, where the C# one has no name (D034). The row is as tall as the switch, 32, or the text if taller.
pub fn switch_row(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    enabled: bool,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Div {
    let label: SharedString = label.into();
    div()
        .flex()
        .items_center()
        .child(div().flex_1().min_w_0().font_weight(FontWeight::NORMAL).child(label.clone()))
        .child(switch(id, label, on, enabled, p, on_click))
}

/// [`switch_row`] in a row `row` high (a `MinHeight` rounded up to device pixels), with the text (one line of
/// `text_size`) and the switch each centred in it as Avalonia centres them, halves to even in its own arithmetic
/// ([`crate::layout_round::center`]): at 125% the 40 device pixel switch goes 1 pixel down a 43 pixel row, where GPUI's
/// flex centring left it at the top (OCR's options, #1087).
#[allow(clippy::too_many_arguments)]
pub fn switch_row_in(
    row: f32,
    text_size: f32,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    enabled: bool,
    p: &Palette,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::Div {
    let label: SharedString = label.into();
    let scale = crate::border::scale();
    let line = text_block_line_scaled(text_size);
    let switch_height = crate::layout_round::round_up(switch_layout(0.0).size.1, scale);
    let center = |child: f32| px(crate::layout_round::center(row, child, scale));
    div()
        .flex()
        .items_start()
        .h(px(row))
        // `TextTrimming="CharacterEllipsis"`: one line, cut with an ellipsis.
        .child(div().flex_1().min_w_0().h(px(line)).mt(center(line)).font_weight(FontWeight::NORMAL).truncate().child(label.clone()))
        .child(switch(id, label, on, enabled, p, on_click).mt(center(switch_height)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_focused_text_box_draws_a_2px_border_and_keeps_its_rest_background() {
        // Measured on the reference (#521): the Request URL box in the Custom uploader settings is 1px of 31 on 46 at
        // rest, 58 hovered, and 2px of 31 on 46 focused, hovered or not (dark); 229 on 245, 235 and 2px (light).
        let dark = Palette::dark();
        assert_eq!(
            focused_text_box_look(true, true, &dark),
            Some(FocusedTextBox { border_width: 2.0, border: Rgba8::rgb(0x1F1F1F), background: Rgba8::rgb(0x2E2E2E) })
        );
        let light = Palette::light();
        let look = focused_text_box_look(true, true, &light).unwrap();
        assert_eq!((look.border_width, look.border, look.background), (2.0, light.border, light.control_background));
        assert_ne!(look.background, light.control_background_hover);
    }

    #[test]
    fn the_focused_border_covers_the_frames_border_as_gpui_lays_it_out() {
        // The frame's `scaled_border(1.0)` is whole device pixels, halves to even as Avalonia rounds it: 1 at 100% and
        // 125%, 2 at 150%, 175%, 200% and 250%. The focused border grows by that much, so it covers the frame's edge
        // and no more.
        for (scale, device) in [(1.0, 1.0), (1.25, 1.0), (1.5, 2.0), (1.75, 2.0), (2.0, 2.0), (2.5, 2.0), (3.0, 3.0)] {
            assert!((crate::border::width_at(1.0, scale) * scale - device).abs() < 1e-5, "{scale}");
        }
    }

    #[test]
    fn an_editable_combos_text_part_covers_the_border_while_focused_or_under_the_pointer() {
        // Measured on the reference's History Host filter (#533), dark: the left edge is 31 at rest, 58 with the
        // pointer over the text part, 46 focused (pointer over it or not), and the drop-down column 46 at rest and
        // 58 with the pointer over the combo; light: 229, 235, 245, and 245 / 235.
        let dark = Palette::dark();
        let (rest, hover) = (Rgba8::rgb(0x2E2E2E), Rgba8::rgb(0x3A3A3A));
        let look = |focused, part, combo| edit_combo_look(focused, part, combo, &dark);
        assert_eq!(look(false, false, false), EditComboLook { background: rest, text_part: None });
        assert_eq!(look(false, false, true), EditComboLook { background: hover, text_part: None });
        assert_eq!(look(false, true, true), EditComboLook { background: hover, text_part: Some(hover) });
        assert_eq!(look(true, false, false), EditComboLook { background: rest, text_part: Some(rest) });
        assert_eq!(look(true, true, true), EditComboLook { background: hover, text_part: Some(rest) });
        assert_eq!(look(true, false, true), EditComboLook { background: hover, text_part: Some(rest) });
        let light = Palette::light();
        let (rest, hover) = (Rgba8::rgb(0xF5F5F7), Rgba8::rgb(0xEBEBEF));
        assert_eq!(edit_combo_look(false, false, false, &light), EditComboLook { background: rest, text_part: None });
        assert_eq!(edit_combo_look(false, true, true, &light), EditComboLook { background: hover, text_part: Some(hover) });
        assert_eq!(edit_combo_look(true, true, true, &light), EditComboLook { background: hover, text_part: Some(rest) });
    }

    #[test]
    fn an_editable_combos_text_part_spans_the_combo_but_the_drop_down_column() {
        // The reference's Host combo is 99 x 40 with the text part over its first 67 columns, border included.
        let inner = Bounds::new(gpui::point(px(11.0), px(21.0)), gpui::size(px(97.0), px(38.0)));
        let (outer, part) = edit_combo_bounds(inner, px(1.0));
        assert_eq!(outer, Bounds::new(gpui::point(px(10.0), px(20.0)), gpui::size(px(99.0), px(40.0))));
        assert_eq!(part, Bounds::new(gpui::point(px(10.0), px(20.0)), gpui::size(px(67.0), px(40.0))));
        // A combo narrower than the drop-down column has no text part.
        let narrow = Bounds::new(gpui::point(px(0.0), px(0.0)), gpui::size(px(20.0), px(38.0)));
        assert_eq!(edit_combo_bounds(narrow, px(1.0)).1.size.width, px(0.0));
    }

    #[test]
    fn an_unfocused_or_disabled_text_box_keeps_its_rest_look() {
        for p in [Palette::dark(), Palette::light()] {
            assert_eq!(focused_text_box_look(false, true, &p), None);
            assert_eq!(focused_text_box_look(false, false, &p), None);
            // GPUI keeps a disabled input focusable; Avalonia doesn't focus a disabled `TextBox`.
            assert_eq!(focused_text_box_look(true, false, &p), None);
        }
    }

    #[test]
    fn check_boxes_and_radio_buttons_keep_to_their_content_instead_of_stretching() {
        // Fluent's `CheckBox` and `RadioButton` are `HorizontalAlignment="Left"`: measured on the reference (#617),
        // Show tray icon is 119 wide in a 648px settings card, so a click beside the label does nothing. The builders
        // set no width and no growth, and `align-self: start` keeps a flex column from stretching them.
        let p = Palette::dark();
        let mut check = check_box("c", "Show tray icon", false, true, &p, |_, _, _| {});
        let mut radio = radio_button("r", "Horizontal", RadioContent::Text, div().child("Horizontal"), false, &p, |_, _| {});
        for style in [check.style(), radio.style()] {
            assert_eq!(style.align_self, Some(gpui::AlignSelf::Start));
            assert_eq!(style.flex_grow, None);
            assert_eq!(style.size.width, None);
        }
        // A caller can still centre one in a row with taller controls.
        let mut centred = check_box("c2", "Type", false, true, &p, |_, _, _| {}).self_center();
        assert_eq!(centred.style().align_self, Some(gpui::AlignSelf::Center));
    }

    #[test]
    fn a_ticked_check_box_draws_its_label_in_fluents_checked_foreground() {
        let p = Palette::dark();
        // Measured on the reference's Integration page (#499): 216,218,219 unticked, white ticked.
        assert_eq!(check_box_text(false, true, &p), StateText { rest: Rgba8::rgb(0xD8DADB), hover: Rgba8::WHITE });
        assert_eq!(check_box_text(true, true, &p), StateText { rest: Rgba8::WHITE, hover: Rgba8::WHITE });
        let light = Palette::light();
        assert_eq!(check_box_text(false, true, &light), StateText { rest: Rgba8::rgb(0x4E4E4E), hover: Rgba8::BLACK });
        assert_eq!(check_box_text(true, true, &light), StateText { rest: Rgba8::BLACK, hover: Rgba8::BLACK });
    }

    #[test]
    fn a_disabled_number_box_fills_its_spinner_with_fluents_disabled_brushes() {
        // Measured on the reference's Region capture, dark (#722): enabled, the buttons show the box's 46; disabled,
        // 96 over the box's 56, with 156 chevrons (anti-aliased) and no border round the text. Enabled chevrons are
        // the base colour, brighter than the text: #F3F3F3 at their brightest on dark and #0E0E0F at their darkest on
        // light, where the text is #D8DADB and #4E4E4E (the C# Destination settings, #975).
        let over = |c: Rgba8, bg: u8| (bg as f32 + (c.r as f32 - bg as f32) * c.a as f32 / 255.0).round() as u8;
        let p = Palette::dark();
        assert_eq!(number_spinner_look(true, &p), NumberSpinnerLook { fill: None, glyph: p.text_strong, text_border: true });
        let off = number_spinner_look(false, &p);
        assert!(!off.text_border);
        let fill = off.fill.expect("a disabled spinner is filled");
        assert_eq!(over(fill, p.control_background_disabled.r), 96);
        assert!(over(off.glyph, 96).abs_diff(156) <= 4);
        // Light: the same brushes over black.
        let light = number_spinner_look(false, &Palette::light());
        assert_eq!((light.fill.map(|f| (f.r, f.a)), light.glyph), (Some((0, 0x33)), Palette::light().text_disabled));
    }

    #[test]
    fn a_check_mark_is_fluents_white_when_disabled_in_both_themes() {
        for p in [Palette::dark(), Palette::light()] {
            assert_eq!(check_glyph(false, true, &p), None);
            assert_eq!(check_glyph(false, false, &p), None);
            assert_eq!(check_glyph(true, true, &p), Some(p.accent_foreground));
            // #975 row 13: it was #87FFFFFF on dark, 155 over 56 where the reference draws 243.
            assert_eq!(check_glyph(true, false, &p), Some(Rgba8::argb(0xFFFFFFFF)));
        }
    }

    #[test]
    fn a_disabled_check_box_keeps_fluents_disabled_foreground_ticked_or_not() {
        for p in [Palette::dark(), Palette::light()] {
            let disabled = StateText { rest: p.text_disabled, hover: p.text_disabled };
            assert_eq!(check_box_text(false, false, &p), disabled);
            assert_eq!(check_box_text(true, false, &p), disabled);
        }
        assert_eq!(Palette::dark().text_disabled, Rgba8::argb(0x66FFFFFF));
        assert_eq!(Palette::light().text_disabled, Rgba8::argb(0x66000000));
    }

    #[test]
    fn a_radio_button_with_a_string_draws_fluents_radio_foreground_and_a_text_block_keeps_the_secondary_text() {
        // Measured on the reference's Color picker (#504): "Recent colors" is 255 dark and 0 light.
        assert_eq!(radio_text(RadioContent::Text, true, &Palette::dark()), StateText::same(Rgba8::WHITE));
        assert_eq!(radio_text(RadioContent::Text, true, &Palette::light()), StateText::same(Rgba8::BLACK));
        assert_eq!(radio_text(RadioContent::Text, false, &Palette::dark()), StateText::same(Rgba8::argb(0x66FFFFFF)));
        for p in [Palette::dark(), Palette::light()] {
            assert_eq!(radio_text(RadioContent::TextBlock, true, &p), StateText::same(p.text_secondary));
            assert_eq!(radio_text(RadioContent::TextBlock, false, &p), StateText::same(p.text_secondary));
        }
    }

    #[test]
    fn a_switch_without_content_is_52_by_32_and_takes_clicks_only_in_the_22_in_its_middle() {
        // Measured on the reference's Borderless window (#643): each switch is 52x32 at x 499; posted clicks 0 to 4px
        // from its top or bottom edge, on the text and 1px right of it do nothing, and the focus adorner outlines
        // 52x22 from 5px down.
        let layout = switch_layout(0.0);
        assert_eq!(layout.size, (52.0, 32.0));
        assert_eq!(layout.area, (0.0, 5.0, 52.0, 22.0));
        // With content, the pill, the 12px column and the content all take a click, in the same band.
        let layout = switch_layout(90.0);
        assert_eq!(layout.size, (142.0, 32.0));
        assert_eq!(layout.area, (0.0, 5.0, 142.0, 22.0));
    }

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(gpui::point(px(x), px(y)), gpui::size(px(w), px(h)))
    }

    /// Whether a press at the pixel `(x, y)` reaches a header switch laid out in `control` whose header text takes
    /// the pointer in `header`: it is in the control and in none of its dead zones.
    fn header_switch_takes(control: Bounds<Pixels>, header: Bounds<Pixels>, (x, y): (f32, f32)) -> bool {
        let at = gpui::point(px(x), px(y));
        control.contains(&at) && !switch_dead_zones(control, &[header, header_switch_area(control)]).iter().any(|z| z.contains(&at))
    }

    #[test]
    fn a_header_switch_takes_clicks_on_its_header_text_and_its_switch_area_only() {
        // Measured on the reference's History settings, light (#687): "Remember window size and position" is 230x54
        // at 449,347 with posted clicks. Its header's ink takes rows 3 to 15 of its 16px line (`text_hit_rows`: the
        // baseline at 12.73, so its top at 2.73), the switch area 449..500 by 374..395.
        let control = bounds(449.0, 347.0, 230.0, 54.0);
        let header = bounds(449.0, 347.0 + 2.729, 230.0, 16.0 - 2.729);
        assert_eq!(header_switch_area(control), bounds(449.0, 374.0, 52.0, 22.0));
        let takes = [(469.0, 385.0), (495.0, 385.0), (500.0, 385.0), (449.0, 385.0), (449.0, 355.0), (678.0, 355.0), (500.0, 350.0), (500.0, 362.0), (470.0, 374.0), (470.0, 395.0)];
        for at in takes {
            assert!(header_switch_takes(control, header, at), "{at:?} takes the click");
        }
        // Right of the switch area on its row (the issue's x 420 for a pill at 291), left of the control, above the
        // ink, in the 6px under the header, and in the 5px rows above and below the switch area.
        let passes = [
            (501.0, 385.0),
            (503.0, 385.0),
            (600.0, 385.0),
            (676.0, 385.0),
            (448.0, 385.0),
            (448.0, 355.0),
            (500.0, 347.0),
            (500.0, 349.0),
            (500.0, 363.0),
            (500.0, 366.0),
            (500.0, 368.0),
            (470.0, 372.0),
            (470.0, 373.0),
            (470.0, 396.0),
            (470.0, 398.0),
        ];
        for at in passes {
            assert!(!header_switch_takes(control, header, at), "{at:?} passes the click on");
        }
    }

    #[test]
    fn the_dead_zones_and_the_hits_tile_the_control() {
        // "Remember search text": 142x54, its ink in rows 3 to 13, so the header's last two rows pass the pointer too.
        let control = bounds(449.0, 279.0, 142.0, 54.0);
        let hits = [bounds(449.0, 281.729, 142.0, 11.0), header_switch_area(control)];
        let zones = switch_dead_zones(control, &hits);
        let area = |b: &Bounds<Pixels>| f32::from(b.size.width).max(0.0) * f32::from(b.size.height).max(0.0);
        let total: f32 = zones.iter().chain(&hits).map(area).sum();
        assert!((total - area(&control)).abs() < 1e-2, "{total}");
        for (i, a) in zones.iter().chain(&hits).enumerate() {
            for b in zones.iter().chain(&hits).skip(i + 1) {
                assert_eq!(area(&a.intersect(b)), 0.0, "{a:?} overlaps {b:?}");
            }
        }
        // A hit that spills out of the control is cut to it; with none, the whole control passes the pointer on.
        assert_eq!(switch_dead_zones(control, &[]), vec![control]);
        assert_eq!(switch_dead_zones(control, &[bounds(400.0, 200.0, 400.0, 400.0)]), vec![]);
    }

    // Points below are from the pill's top left. Measured on the reference's Borderless window (pill at x 499) and
    // History settings (x 449) with posted presses, moves and releases, dark and light (#654).
    const OFF_KNOB: (f32, f32) = (10.0, 10.0);
    const ON_KNOB: (f32, f32) = (30.0, 10.0);

    #[test]
    fn a_knob_dragged_and_let_go_sets_the_switch_by_where_the_knob_is() {
        // The three drags from #654: an on knob dragged further right stays on; dragged from the right to the left it
        // turns off; an off knob dragged right and let go 50px past the switch (outside it) turns on.
        assert_eq!(knob_gesture(true, ON_KNOB, &[36.0, 46.0], true), (20.0, true));
        assert_eq!(knob_gesture(true, ON_KNOB, &[21.0, 11.0, 1.0], true), (0.0, false));
        assert_eq!(knob_gesture(false, OFF_KNOB, &[21.0, 41.0, 81.0], false), (20.0, true));
        // Dragged away and back to where it started: no change, and no click either.
        assert_eq!(knob_gesture(false, OFF_KNOB, &[26.0, 10.0], true), (0.0, false));
        assert_eq!(knob_gesture(true, ON_KNOB, &[46.0, 30.0], true), (20.0, true));
        // Dragged off to the left, outside the window: off.
        assert_eq!(knob_gesture(true, ON_KNOB, &[-494.0], false), (0.0, false));
    }

    #[test]
    fn the_knob_follows_the_pointer_between_the_tracks_ends() {
        // Off knob pressed at its centre: 11px right puts it at 11 (drawn from pill x 16); 31px is past the end (20).
        let mut off = KnobPress::new(false, 509.0);
        assert!(off.moved(520.0));
        assert_eq!(off.left(), 11.0);
        assert!(off.moved(540.0));
        assert_eq!(off.left(), 20.0);
        assert!(!off.moved(580.0), "kept at the end");
        // On knob: 9px left is 11, 19px left is 1, 29px left is past the start (0).
        let mut on = KnobPress::new(true, 529.0);
        for (x, left) in [(520.0, 11.0), (510.0, 1.0), (500.0, 0.0)] {
            on.moved(x);
            assert_eq!(on.left(), left, "{x}");
        }
        assert_eq!(on.released(), KnobRelease::Set(false));
    }

    #[test]
    fn a_press_that_moves_3px_or_less_is_a_click() {
        // 3px is a click (the switch toggles when released over it, and doesn't when released elsewhere); 4px is a
        // drag that leaves the knob at 4, which is off.
        let mut press = KnobPress::new(false, 509.0);
        assert!(!press.moved(512.0));
        assert!(!press.moved(506.0));
        assert_eq!((press.left(), press.released()), (0.0, KnobRelease::Click));
        assert_eq!(knob_gesture(false, OFF_KNOB, &[13.0], true), (0.0, true));
        assert_eq!(knob_gesture(false, OFF_KNOB, &[13.0], false), (0.0, false));
        assert_eq!(knob_gesture(false, OFF_KNOB, &[14.0], true), (4.0, false));
        // A press that never moves across (only up or down) is a click too.
        assert_eq!(knob_gesture(true, ON_KNOB, &[30.0, 30.0], true), (20.0, false));
    }

    #[test]
    fn a_drag_turns_the_switch_on_from_the_tracks_middle() {
        // The knob's left 10 (its centre on the track's middle) is on; 9 is off.
        assert_eq!(knob_gesture(false, OFF_KNOB, &[20.0], true), (10.0, true));
        assert_eq!(knob_gesture(false, OFF_KNOB, &[19.0], true), (9.0, false));
        assert_eq!(knob_gesture(true, ON_KNOB, &[20.0], true), (10.0, true));
        assert_eq!(knob_gesture(true, ON_KNOB, &[19.0], true), (9.0, false));
    }

    #[test]
    fn only_a_press_on_the_knob_starts_a_drag() {
        // The knob is a 10px circle; a press on the track beside it is a click, however far it then moves: off,
        // pressed 3px right of the knob and dragged left, it turns on when released over the switch.
        // At 125% the knob is painted 13 device pixels across, 6 in: a press at (8, 17) device pixels is on it.
        assert!(on_knob_at(0.0, (8.0 / 1.25, 17.0 / 1.25), 6.0 / 1.25, 13.0 / 1.25));
        assert!(!on_knob(0.0, (8.0 / 1.25, 17.0 / 1.25)));
        assert!(on_knob(0.0, (15.0, 10.0)));
        assert!(on_knob(0.0, (10.0, 5.0)));
        assert!(!on_knob(0.0, (18.0, 10.0)));
        assert!(!on_knob(0.0, (14.0, 14.0)), "the circle's corner");
        assert!(on_knob(20.0, ON_KNOB));
        assert!(!on_knob(20.0, OFF_KNOB));
        assert_eq!(knob_gesture(false, (18.0, 10.0), &[6.0], true), (0.0, true));
        assert_eq!(knob_gesture(false, (15.0, 10.0), &[6.0], true), (0.0, false));
        // Pressed on the track and released outside the switch: nothing.
        assert_eq!(knob_gesture(false, (31.0, 10.0), &[101.0], false), (0.0, false));
    }

    #[test]
    fn a_press_ends_without_a_change_when_the_button_comes_up_unseen() {
        // Dragged to 11, then a move with no button down: the release happened where the window couldn't see it.
        let mut press = KnobPress::new(false, 509.0);
        assert_eq!(press.pointer_moved(520.0, true), Some(true));
        assert_eq!(press.left(), 11.0);
        assert_eq!(press.pointer_moved(530.0, false), None);
        // The knob then draws at rest again (no press), and nothing changed.
        assert_eq!(knob_rest(false), 0.0);
    }

    #[test]
    fn a_release_clicks_the_switch_only_after_a_press_that_stayed_a_click() {
        assert!(!release_suppresses_click(Some(KnobRelease::Click), false));
        assert!(!release_suppresses_click(None, false), "a press on the track, or no press on this switch");
        assert!(release_suppresses_click(Some(KnobRelease::Set(true)), false));
        assert!(release_suppresses_click(Some(KnobRelease::Set(false)), false), "a drag back to where it started");
        // A drag that ended when the window stopped being active, or a key toggled the switch meanwhile: the release
        // over the switch afterwards isn't a click either.
        assert!(release_suppresses_click(None, true));
    }

    #[test]
    fn the_knob_sits_5px_in_from_the_pills_ends() {
        // Measured: off, the knob covers pill x 5 to 15; on, 25 to 35; 5px down in the 20px pill.
        assert_eq!((KNOB_INSET + knob_rest(false), KNOB_INSET + knob_rest(false) + KNOB_SIZE), (5.0, 15.0));
        assert_eq!((KNOB_INSET + knob_rest(true), KNOB_INSET + knob_rest(true) + KNOB_SIZE), (25.0, 35.0));
        assert_eq!(KNOB_INSET, 5.0);
    }

    /// The grey `c` shows over the grey `bg`.
    fn over(c: Rgba8, bg: u8) -> u8 {
        (bg as f32 + (c.r as f32 - bg as f32) * c.a as f32 / 255.0).round() as u8
    }

    /// A look as greys over `bg`: border, fill (the background where there is none) and knob.
    fn greys(look: SwitchLook, bg: u8) -> (Option<u8>, u8, u8) {
        let fill = match look.fill {
            TrackFill::None => bg,
            TrackFill::Color(c) => over(c, bg),
            TrackFill::Accent => panic!("an accent track"),
        };
        (look.border.map(|c| over(c, bg)), fill, over(look.knob, fill))
    }

    #[test]
    fn an_off_switch_shows_fluents_pointer_over_and_pressed_colours() {
        // Measured on the reference's Borderless window (#669), border / fill / knob over its 36 and 253.
        let dark = Palette::dark();
        let look = |pointer| greys(switch_look(false, true, pointer, &dark), 36);
        assert_eq!(look(SwitchPointer::Rest), (Some(167), 36, 255));
        assert_eq!(look(SwitchPointer::Over), (Some(211), 36, 255));
        assert_eq!(look(SwitchPointer::Pressed), (Some(255), 124, 255));
        let light = Palette::light();
        let look = |pointer| greys(switch_look(false, true, pointer, &light), 253);
        assert_eq!(look(SwitchPointer::Rest), (Some(101), 253, 0));
        assert_eq!(look(SwitchPointer::Over), (Some(51), 253, 0));
        assert_eq!(look(SwitchPointer::Pressed), (Some(0), 152, 0));
    }

    #[test]
    fn an_on_switch_keeps_the_accent_and_a_disabled_one_has_no_pointer_looks() {
        for p in [Palette::dark(), Palette::light()] {
            let on = switch_look(true, true, SwitchPointer::Rest, &p);
            assert_eq!(on, SwitchLook { fill: TrackFill::Accent, border: None, knob: p.accent_foreground });
            for pointer in [SwitchPointer::Over, SwitchPointer::Pressed] {
                assert_eq!(switch_look(true, true, pointer, &p), on);
                assert_eq!(switch_look(true, false, pointer, &p), switch_look(true, false, SwitchPointer::Rest, &p));
                assert_eq!(switch_look(false, false, pointer, &p), switch_look(false, false, SwitchPointer::Rest, &p));
            }
        }
        // The Directory indexer's "Limit paths to root folder" (#669): off 124 / 124 dark and 152 / 152 light, no
        // fill; on, no border, the track 80 and the knob 115 dark, 202 and 162 light.
        let rest = |on, p: &Palette, bg| greys(switch_look(on, false, SwitchPointer::Rest, p), bg);
        assert_eq!(rest(false, &Palette::dark(), 36), (Some(124), 36, 124));
        assert_eq!(rest(false, &Palette::light(), 253), (Some(152), 253, 152));
        assert_eq!(rest(true, &Palette::dark(), 36), (None, 80, 115));
        assert_eq!(rest(true, &Palette::light(), 253), (None, 202, 162));
    }

    #[test]
    fn a_click_slides_the_knob_over_200ms_easing_out() {
        let t0 = Instant::now();
        let slide = KnobSlide::new(0.0, 20.0, t0);
        let at = |ms: u64| slide.left(t0 + Duration::from_millis(ms));
        assert_eq!(at(0), 0.0);
        // `CubicEaseOut`: about a third of the way at 30 ms (the issue's measurement), most of it by 100 ms.
        assert!((at(30) - 7.71).abs() < 0.01, "{}", at(30));
        assert!((at(100) - 17.5).abs() < 0.01, "{}", at(100));
        assert_eq!(at(200), 20.0);
        assert_eq!(at(500), 20.0);
        assert!(!slide.done(t0 + Duration::from_millis(199)) && slide.done(t0 + Duration::from_millis(200)));
        // The reference's frames (#669), each about 20 ms behind the curve: 4px at 35 ms, 12 at 69, 18 at 118.
        for (ms, px) in [(35, 4.0), (69, 12.0), (118, 18.0)] {
            assert!((at(ms - 20) - px).abs() < 1.0, "{ms} ms: {} against {px}", at(ms - 20));
        }
    }

    fn knob_state() -> KnobState {
        KnobState { press: None, cancelled: false, shown: None, drawn_left: 0.0, slide: None, dropped: false, _activation: gpui::Subscription::new(|| {}) }
    }

    #[test]
    fn the_knob_slides_after_a_change_but_not_on_the_first_frame_or_after_a_drag() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut s = knob_state();
        // First drawn on: at its end, no slide.
        assert_eq!(knob_frame_left(&mut s, true, t0), 20.0);
        assert!(s.slide.is_none());
        // Clicked off: it slides from 20 to 0.
        assert_eq!(knob_frame_left(&mut s, false, ms(10)), 20.0);
        let mid = knob_frame_left(&mut s, false, ms(40));
        assert!(mid > 0.0 && mid < 20.0, "{mid}");
        // Clicked on again mid-way: it turns back from where it was drawn.
        assert_eq!(knob_frame_left(&mut s, true, ms(41)), mid);
        assert_eq!(knob_frame_left(&mut s, true, ms(241)), 20.0);
        assert!(s.slide.is_none());
        // A drag let go that turns it off: at its end at once.
        s.dropped = true;
        assert_eq!(knob_frame_left(&mut s, false, ms(300)), 0.0);
        assert!(s.slide.is_none());
        // The flag lasts one frame only: a later click slides again.
        assert_eq!(knob_frame_left(&mut s, false, ms(310)), 0.0);
        assert_eq!(knob_frame_left(&mut s, true, ms(320)), 0.0);
        assert!(s.slide.is_some());
        // A press on the knob at its new end mid-slide (a double click) leaves the slide running until it is a drag;
        // the drag then puts the knob where it has it, ending the slide.
        let down = MouseDownEvent { button: MouseButton::Left, position: gpui::point(px(529.0), px(10.0)), modifiers: Default::default(), click_count: 2, first_mouse: false };
        s.press = Some((KnobPress::new(true, 529.0), down.clone()));
        let pressed = knob_frame_left(&mut s, true, ms(330));
        assert!(pressed > 0.0 && pressed < 20.0 && s.slide.is_some(), "{pressed}");
        let mut press = KnobPress::new(true, 529.0);
        press.moved(520.0);
        s.press = Some((press, down));
        assert_eq!(knob_frame_left(&mut s, true, ms(340)), 11.0);
        assert!(s.slide.is_none());
    }

    #[test]
    fn combo_items_are_semibold_unless_the_template_sets_a_weight() {
        // Strings, enums, numbers, `ComboBoxItem`s in XAML and templates without a weight: a SemiBold `TextBlock`.
        assert_eq!(combo_item_weight(None), FontWeight::SEMIBOLD);
        // The Directory indexer, Monitor test, Network monitor and Image effects templates.
        assert_eq!(combo_item_weight(Some(FontWeight::NORMAL)), FontWeight::NORMAL);
    }

    #[test]
    fn rows_are_as_far_apart_as_the_reference_draws_them() {
        let line = text_block_line(13.0);
        if crate::default_font_family() == "Segoe UI" {
            // Measured on the reference (Windows, 100%): 34px for `ComboBoxItem`s, 39 for the History suggestions.
            assert_eq!(line, 18.0);
            assert_eq!(ListRows::ComboBox.row_height(13.0), 34.0);
            assert_eq!(ListRows::ListBox.row_height(13.0), 39.0);
        } else {
            // Inter: 13 * 2478 / 2048 = 15.7, rounded up.
            assert_eq!(line, 16.0);
            assert_eq!(ListRows::ComboBox.row_height(13.0), 32.0);
        }
    }

    #[test]
    fn a_whole_pixel_line_is_not_rounded_up_past_itself() {
        // 2048 / 2724 * 18 is exactly 18px of Segoe UI line, or a hair over in floating point.
        let spacing = if crate::default_font_family() == "Segoe UI" { 2724.0 / 2048.0 } else { crate::fonts::INTER_LINE_HEIGHT };
        assert_eq!(text_block_line(18.0 / spacing), 18.0);
    }

    #[test]
    fn the_list_border_is_the_transient_border_measured_on_screen() {
        assert_eq!(list_border(&Palette::dark()), Rgba8::rgb(0x1B1B1B));
        assert_eq!(list_border(&Palette::light()), Rgba8::rgb(0xD2D2D3));
    }

    #[test]
    fn the_drop_down_glyph_is_fluents_12px_chevron_in_the_base_colour_at_80_or_40_percent() {
        let (dark, light) = (Palette::dark(), Palette::light());
        assert_eq!(drop_down_glyph_fill(true, &dark), ("#ffffff".to_string(), 0.8));
        assert_eq!(drop_down_glyph_fill(true, &light), ("#000000".to_string(), 0.8));
        assert_eq!(drop_down_glyph_fill(false, &dark), ("#ffffff".to_string(), 0.4));
        assert_eq!(drop_down_glyph_fill(false, &light), ("#000000".to_string(), 0.4));
    }

    #[test]
    fn the_spinner_buttons_have_names() {
        let (up, down) = (spin_button_name(true), spin_button_name(false));
        assert!(!up.is_empty() && !down.is_empty());
        assert_ne!(up, down);
    }

    #[test]
    fn spinner_chevrons_are_fluents_paths_scaled_into_16_by_8() {
        assert_eq!(spinner_points(true)[1], (8.0, 0.0));
        assert_eq!(spinner_points(true)[3], (15.2, 8.0));
        assert_eq!(spinner_points(false)[1], (8.0, 8.0));
        let xs = spinner_points(false).map(|p| p.0);
        assert_eq!(xs.iter().copied().fold(f32::MAX, f32::min), 0.0);
        assert_eq!(xs.iter().copied().fold(f32::MIN, f32::max), 16.0);
    }

    #[test]
    fn combo_lists_are_capped_as_fluent_caps_them() {
        assert_eq!(ListRows::ComboBox.geometry().max_height, 504.0);
        assert_eq!(ListRows::ListBox.geometry().max_height, 374.0);
    }
}
