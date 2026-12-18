//! Form pieces of ShareX's tool windows: text boxes, combo boxes, buttons, empty states and the checkered background.

use crate::border::ScaledBorder;
use crate::fonts::TextFont as _;
use gpui::{
    div, fill, point, prelude::FluentBuilder, px, size, App, Bounds, ElementId, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, Styled, Window,
};
use sharex_theme::{Palette, Rgba8};
use crate::controls::{button_frame, button_icon, button_text, text_button_frame, ButtonContent};
use crate::{content_text, hsla, icon};

/// `ShareX.Brush.Checkered`: 30px tiles of 15px squares from the element's top-left corner.
pub fn checkered(base: Rgba8, alt: Rgba8) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds: Bounds<gpui::Pixels>, _, window: &mut Window, _: &mut App| paint_checkered(bounds, bounds.origin, base, alt, window),
    )
    .absolute()
    .inset_0()
}

/// Fills `bounds` with `ShareX.Brush.Checkered` (`base`, with 15px `alt` squares on the diagonal) whose tiles start at
/// `origin`. A brush fills a `Border`'s background under its border, so its tiles start at the border's outer edge,
/// one border width before an absolute child's bounds.
pub fn paint_checkered(bounds: Bounds<gpui::Pixels>, origin: gpui::Point<gpui::Pixels>, base: Rgba8, alt: Rgba8, window: &mut Window) {
    window.paint_quad(fill(bounds, hsla(base)));
    for cell in checkered_cells(bounds, origin) {
        window.paint_quad(fill(cell, hsla(alt)));
    }
}

/// [`paint_checkered`] from `bounds`' top-left corner, inside a rounded `Border` whose inner corners have `radius`: the
/// squares at the corners are rounded with them, so nothing shows past the border's arcs.
pub fn paint_checkered_rounded(bounds: Bounds<gpui::Pixels>, radius: gpui::Pixels, base: Rgba8, alt: Rgba8, window: &mut Window) {
    let none = gpui::transparent_black();
    window.paint_quad(gpui::quad(bounds, gpui::Corners::all(radius), hsla(base), gpui::Edges::default(), none, gpui::BorderStyle::Solid));
    for cell in checkered_cells(bounds, bounds.origin) {
        let corners = cell_corners(cell, bounds, radius);
        window.paint_quad(gpui::quad(cell, corners, hsla(alt), gpui::Edges::default(), none, gpui::BorderStyle::Solid));
    }
}

/// The corner radii of a checkered square: `radius` on each corner it shares with `bounds`, none elsewhere.
fn cell_corners(cell: Bounds<gpui::Pixels>, bounds: Bounds<gpui::Pixels>, radius: gpui::Pixels) -> gpui::Corners<gpui::Pixels> {
    let (left, top) = (cell.left() == bounds.left(), cell.top() == bounds.top());
    let (right, bottom) = (cell.right() == bounds.right(), cell.bottom() == bounds.bottom());
    let r = |on: bool| if on { radius } else { px(0.0) };
    gpui::Corners { top_left: r(top && left), top_right: r(top && right), bottom_right: r(bottom && right), bottom_left: r(bottom && left) }
}

/// The `alt` squares of [`paint_checkered`] inside `bounds`: 15px, the first at `origin`, every other one along a row
/// and a column, cut to `bounds`.
fn checkered_cells(bounds: Bounds<gpui::Pixels>, origin: gpui::Point<gpui::Pixels>) -> Vec<Bounds<gpui::Pixels>> {
    const CELL: f32 = 15.0;
    let (ox, oy) = (f32::from(origin.x), f32::from(origin.y));
    let first_col = ((f32::from(bounds.origin.x) - ox) / CELL).floor() as i32;
    let first_row = ((f32::from(bounds.origin.y) - oy) / CELL).floor() as i32;
    let last_col = ((f32::from(bounds.right()) - ox) / CELL).ceil() as i32;
    let last_row = ((f32::from(bounds.bottom()) - oy) / CELL).ceil() as i32;
    let mut cells = Vec::new();
    for y in first_row..last_row {
        for x in first_col..last_col {
            if (x + y).rem_euclid(2) == 0 {
                cells.push(Bounds::new(point(px(ox + x as f32 * CELL), px(oy + y as f32 * CELL)), size(px(CELL), px(CELL))).intersect(&bounds));
            }
        }
    }
    cells
}

/// A toolbar `Button` with an icon and a `TextBlock` (spacing 8), 40px tall; `active` draws the accent fill. The icon
/// follows the button's state ([`button_icon`]) and the `TextBlock` keeps its colour ([`ButtonContent::TextBlock`]).
pub fn toolbar_button(id: impl Into<ElementId>, icon_key: &'static str, label: impl Into<SharedString>, active: bool, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    let text = if active && enabled { p.accent_foreground } else { button_text(ButtonContent::TextBlock, enabled, p).rest };
    let label: SharedString = label.into();
    crate::a11y::name(button_frame(id, p, active, !enabled), label.clone())
        .h(px(40.0))
        .px(px(10.0))
        .flex()
        .items_center()
        .font_weight(FontWeight::NORMAL)
        .text_color(hsla(text))
        .child(icon_label(8.0, |size| button_icon(icon_key, size, active && enabled, enabled, p), crate::rounded_text::rounded_text(label)))
}

/// A `TextBlock` inside a `Button`: the `TextBlock` style's font (`ShareX.FontFamily.Default`, not the Inter of a
/// button's own text content), Normal as `Button TextBlock` sets it (the global `TextBlock` style is SemiBold), and as
/// wide as Avalonia lays it out ([`crate::rounded_text::rounded_text`]). Its line comes from [`icon_label`].
pub fn button_text_block(text: impl Into<SharedString>, cx: &App) -> gpui::Div {
    let theme = crate::Theme::get(cx);
    div().text_font(theme.font_family).font_weight(FontWeight::NORMAL).child(crate::rounded_text::rounded_text(text))
}

/// `child`, a line `line` high, centred in a ShareX `Button` `height` pixels high (padding 10,6, a 1px border) where
/// Avalonia's `ContentPresenter` puts it ([`crate::layout_round::content_offset`]), where GPUI's flex centring can be a
/// pixel off: a 17 device pixel icon in a 40px button at 125% is 17 below the button's top in C#, 16 with flex
/// centring (#1116). It fills the button's content box (the height less the padding and border, each rounded as
/// Avalonia rounds them), which the button's flex centring places exactly, and puts `child` at the offset in it.
pub fn button_content(height: f32, line: f32, child: impl IntoElement) -> gpui::Div {
    let scale = crate::border::scale();
    let outer = crate::layout_round::round_up(height, scale);
    let inset = crate::border::width_at(1.0, scale) + crate::layout_round::round(6.0, scale);
    let top = crate::layout_round::content_offset(outer, line, inset, scale) - inset;
    // A flex column, so the child's top margin never collapses into a block parent's.
    div().h(px(outer - 2.0 * inset)).flex().flex_col().child(div().mt(px(top)).child(child))
}

/// A `Button` `height` high holding only an `IconPresenter` of `FontSize="{size}"` ([`button_content`]): the icon at
/// its box's rounded size ([`icon_slot`]).
pub fn icon_only(height: f32, size: f32, icon: impl FnOnce(f32) -> crate::Icon) -> gpui::Div {
    let slot = crate::layout_round::round_up(size, crate::border::scale());
    button_content(height, slot, icon(slot))
}

/// The font size of a ShareX `Button` (`ControlStyles.axaml`), which its `IconPresenter` and `TextBlock` inherit.
pub const BUTTON_FONT_SIZE: f32 = 13.0;

/// A button's `IconPresenter` and `TextBlock` in a `StackPanel Orientation="Horizontal" Spacing="{spacing}"`, at the
/// button's font size ([`BUTTON_FONT_SIZE`]): [`icon_slot`], then `label` [`icon_spacing`] after it. `icon` makes the
/// icon at the size it is given (the box's, see [`icon_slot`]). Give `label` as [`crate::rounded_text::rounded_text`]
/// (or a `TextBlock` element as wide as Avalonia lays it out) so whatever follows lines up too.
pub fn icon_label(spacing: f32, icon: impl FnOnce(f32) -> crate::Icon, label: impl IntoElement) -> gpui::Div {
    icon_label_sized(BUTTON_FONT_SIZE, crate::form::text_block_line_scaled(BUTTON_FONT_SIZE), spacing, icon, label)
}

/// [`icon_label`] with an `IconPresenter` of `FontSize="{size}"` beside a text line `line` high (in logical pixels, as
/// Avalonia rounds it: [`crate::form::text_block_line_scaled`]).
pub fn icon_label_sized(size: f32, line: f32, spacing: f32, icon: impl FnOnce(f32) -> crate::Icon, label: impl IntoElement) -> gpui::Div {
    let (gap, trailing) = icon_spacing_and_trailing(size, spacing, crate::border::scale());
    div()
        .flex()
        .items_center()
        .child(icon_slot(size, line, icon))
        // The `TextBlock`'s line as Avalonia rounds it, whatever line the button's own content style sets.
        .child(div().ml(px(gap)).mr(px(trailing)).line_height(px(line)).child(label))
}

/// Where an `IconPresenter` of `FontSize="{size}"` sits beside text on a line `line` high: its box is `size` square
/// (`MeasureOverride`), rounded up to device pixels as every desired size is, and centred on the line the Avalonia way
/// (`VerticalAlignment="Center"`, [`crate::layout_round::center`]). The icon is drawn to fill that box (`Render` draws
/// into `Bounds`), so `icon` gets the rounded size. For a button's 13: 13, 17 and 20 device pixels at 100%, 125% and
/// 150%, 3 pixels down the 22 pixel line at 125%. A 14px icon drawn from the top left, as we used to, put the ink a
/// pixel wide at 100% and 150% and a pixel high at 125% (#1087, #1103).
pub fn icon_slot(size: f32, line: f32, icon: impl FnOnce(f32) -> crate::Icon) -> gpui::Div {
    let scale = crate::border::scale();
    let slot = crate::layout_round::round_up(size, scale);
    let line = line.max(slot);
    div()
        .relative()
        .flex_none()
        .w(px(slot))
        .h(px(line))
        .child(div().absolute().left_0().top(px(crate::layout_round::center(line, slot, scale))).child(icon(slot)))
}

/// The gap a horizontal `StackPanel`'s `Spacing` leaves after an [`icon_slot`] of `size`: Avalonia rounds the next
/// child's origin (the rounded box plus the spacing, in doubles) halves to even, not the spacing on its own. A 7px
/// spacing after a 13 box is 9 device pixels at 125% and 11 at 150% (13.333333333333334 + 7 is 30.500000000000004
/// device pixels, which rounds up); a 6px one after a 15 box is 7 at 125% (19 + 7.5 = 26.5 rounds to 26), where the
/// spacing rounded alone would be 8.
pub fn icon_spacing(size: f32, spacing: f32) -> f32 {
    icon_spacing_and_trailing(size, spacing, crate::border::scale()).0
}

/// [`icon_spacing`], and the room the `StackPanel` keeps after its last child: it measures the box, the spacing and
/// the text's (whole device pixel) width unrounded and rounds the sum up, while it arranges the text at the rounded
/// origin. So after a 15 box and a 6px spacing at 125% the panel is a device pixel wider than the text's end (26.5
/// rounds up to 27, down to 26), and the button with it.
fn icon_spacing_and_trailing(size: f32, spacing: f32, scale: f32) -> (f32, f32) {
    let scale = f64::from(scale);
    let slot_device = (f64::from(crate::layout_round::round_up(size, scale as f32)) * scale).round();
    // As Avalonia holds them: the rounded box in logical pixels, plus the spacing, back in device pixels.
    let start = (slot_device / scale + f64::from(spacing)) * scale;
    let origin = start.round_ties_even();
    // `RoundLayoutValueUp` cuts to 8 decimal places before the ceiling.
    let extent = ((start * 1e8).round() / 1e8).ceil();
    (((origin - slot_device) / scale) as f32, ((extent - origin) / scale) as f32)
}

/// A `Button` with a string label (height 40, padding 10,6), its text in the colour of each state
/// ([`ButtonContent::Text`]).
pub fn text_button(id: impl Into<ElementId>, label: impl Into<SharedString>, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    let label: SharedString = label.into();
    content_text(crate::a11y::name(text_button_frame(id, ButtonContent::Text, enabled, p), label.clone()))
        .h(px(40.0))
        .px(px(10.0))
        .flex()
        .items_center()
        .justify_center()
        .font_weight(FontWeight::NORMAL)
        .child(label)
}

/// A `TextBox` frame (min height 40, padding 8,6) holding a text input.
pub fn text_box(p: &Palette) -> gpui::Div {
    text_box_with(true, p)
}

/// [`text_box`], disabled when `enabled` is false: ShareX's `TextBox:disabled` draws `Control.Background.Disabled` and
/// keeps the text in `ShareX.Brush.Text.Secondary`, with no opacity (measured on the reference's Directory indexer,
/// #504: 216 dark, 78 light), and takes no pointer. Its padding and border send a press to the input inside
/// ([`crate::text_menu::frame`]).
pub fn text_box_with(enabled: bool, p: &Palette) -> gpui::Div {
    let hover = hsla(p.control_background_hover);
    content_text(div())
        .min_h(px(40.0))
        .px(px(8.0))
        .flex()
        .items_center()
        .rounded(px(4.0))
        .scaled_border(1.0)
        .border_color(hsla(p.border))
        .bg(hsla(if enabled { p.control_background } else { p.control_background_disabled }))
        .when(enabled, |d| d.hover(move |s| s.bg(hover)))
        .font_weight(FontWeight::NORMAL)
        .text_color(hsla(if enabled { p.text } else { p.text_secondary }))
        .child(crate::text_menu::frame(enabled))
}

/// [`text_box_with`] around the text input whose focus handle is `focus`, with a focused `TextBox`'s look
/// ([`crate::form::focused_text_box`]). [`text_box`] and [`text_box_with`] are the frame without it, for a box that
/// holds no input. Add the input and the frame's other children after it.
pub fn text_box_for(focus: &gpui::FocusHandle, enabled: bool, p: &Palette) -> gpui::Div {
    text_box_with(enabled, p).child(crate::form::focused_text_box(focus, enabled, p))
}

/// An editable `ComboBox` (`IsEditable`): a [`text_box`]-sized frame whose fill, hover, border and text part are
/// painted by [`crate::form::edit_combo_frame`] ([`crate::form::edit_combo_look`]), so the text part can cover the
/// border left of the drop-down column while the input whose focus handle is `focus` has the focus or the pointer is
/// over that part. Add the input and an [`crate::form::EDIT_COMBO_DROP_WIDTH`] drop-down column (border included)
/// after it.
pub fn edit_combo_box(focus: &gpui::FocusHandle, p: &Palette) -> gpui::Div {
    content_text(div())
        .min_h(px(40.0))
        .px(px(8.0))
        .flex()
        .items_center()
        .rounded(px(4.0))
        // Laid out as the text box's 1px border; the frame element paints it.
        .scaled_border(1.0)
        .border_color(gpui::transparent_black())
        .font_weight(FontWeight::NORMAL)
        .text_color(hsla(p.text))
        .child(crate::text_menu::combo_frame(crate::form::EDIT_COMBO_DROP_WIDTH))
        .child(crate::form::edit_combo_frame(focus, p))
}

/// The width an [`edit_combo_box`] asks for when no width is set: Fluent's `ComboBox` is `HorizontalAlignment="Left"`,
/// so it is as wide as its `TextBox`, which is as wide as its text (its placeholder while the text is empty) plus
/// the padding of 8 on each side and at least Fluent's `TextControlThemeMinWidth` of 64, followed by the 32px
/// drop-down column. `text_width` is [`content_text_width`] of the text, or [`watermark_text_width`] of the
/// placeholder while the text is empty. Give the box no more than the room it has (`max_w_full`), as Avalonia's `*`
/// column does.
pub fn edit_combo_width(text_width: f32) -> f32 {
    (text_width.ceil() + 16.0).max(64.0) + crate::form::EDIT_COMBO_DROP_WIDTH
}

/// How wide `text` is as typed in a text box or an editable combo, rounded up to whole pixels as Avalonia's layout
/// rounding rounds a desired size up. A `TextBox` keeps Avalonia's default font, Inter 14 Regular: ShareX's 13 is
/// set on `TextBlock`s only.
pub fn content_text_width(text: &str, window: &Window) -> f32 {
    text_width(text, crate::fonts::INTER, FontWeight::NORMAL, 14.0, window)
}

/// How wide a text box's placeholder ([`watermark`]) is, rounded up like [`content_text_width`]. The placeholder is
/// a `TextBlock`, so ShareX's `TextBlock` style draws it in the theme font, SemiBold, not in the text's Inter.
pub fn watermark_text_width(text: &str, window: &Window, cx: &App) -> f32 {
    text_width(text, crate::Theme::get(cx).font_family, FontWeight::SEMIBOLD, 13.0, window)
}

/// How wide `text` is in `family` at `weight` and `size`, rounded up to whole pixels.
pub fn text_width(text: &str, family: &'static str, weight: FontWeight, size: f32, window: &Window) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let font = gpui::Font { weight, ..crate::fonts::font(family) };
    let run = gpui::TextRun { len: text.len(), font, color: gpui::black(), background_color: None, underline: None, strikethrough: None };
    f32::from(window.text_system().layout_line(text, px(size), &[run], None).width).ceil()
}

/// Goes over the input of a disabled [`text_box_with`] to take the pointer, as a disabled control does. GPUI Kit's
/// `Input` draws a disabled input's text at half opacity, where ShareX's `TextBox:disabled` keeps it at full strength,
/// so a disabled text box makes its input read-only (`Input::readonly`) under this instead of disabling it, and skips
/// it in tab navigation ([`crate::focus::skip_input`]). The wheel still reaches the scroll viewer behind it.
pub fn disabled_input_cover() -> gpui::Div {
    div().absolute().inset_0().block_mouse_except_scroll()
}

/// A `ComboBox` (height 40, padding 12,7 with the chevron in a 38px column) showing `text`, or the placeholder as
/// Fluent's template draws its `PlaceholderTextBlock`: `ComboBoxPlaceHolderForeground` (`BaseHigh`, the strong text
/// color) at `TextControlPlaceholderOpacity` (0.5). On the dark control background that reads 150, where the text is
/// 216.
///
/// The selected item is SemiBold, as the C# box shows it through the same `TextBlock` its list does
/// ([`crate::form::combo_item_weight`]); a combo whose C# template sets another weight sets it on the box. The
/// placeholder is Normal whatever the box's weight (ShareX's `ComboBox /template/ TextBlock#PlaceholderTextBlock`).
pub fn combo(id: impl Into<ElementId>, text: Option<SharedString>, placeholder: &'static str, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    let hover = hsla(p.control_background_hover);
    div()
        .id(id)
        .h(px(40.0))
        .pl(px(8.0))
        .flex()
        .items_center()
        .rounded(px(4.0))
        .scaled_border(1.0)
        .border_color(hsla(p.border))
        .bg(hsla(if enabled { p.control_background } else { p.control_background_disabled }))
        .when(enabled, |d| d.hover(move |s| s.bg(hover)).cursor_pointer())
        .font_weight(crate::form::combo_item_weight(None))
        .child(match text {
            Some(t) => div().flex_1().whitespace_nowrap().overflow_hidden().text_color(hsla(p.text)).child(t),
            None => div().flex_1().whitespace_nowrap().overflow_hidden().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_strong)).opacity(0.5).child(placeholder),
        })
        .child(div().w(px(38.0)).flex().justify_center().child(icon(sharex_icons::app::CHEVRON_DOWN, 14.0, p.text)))
}

/// A centered empty state: a large icon above a line of secondary text.
pub fn empty_state(icon_key: &'static str, size: f32, color: Rgba8, text: impl Into<SharedString>, p: &Palette) -> gpui::Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .child(icon(icon_key, size, color))
        .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(crate::line_text::wrapping(text)))
}

/// Adapts a view callback to the `Fn(T, &mut Window, &mut App)` callbacks of the form controls.
pub fn by_value<T: 'static, V: 'static>(
    cx: &mut gpui::Context<V>,
    f: impl Fn(&mut V, T, &mut Window, &mut gpui::Context<V>) + 'static,
) -> impl Fn(T, &mut Window, &mut App) + 'static {
    let entity = cx.entity().downgrade();
    move |value, window, cx| {
        let _ = entity.update(cx, |this, cx| f(this, value, window, cx));
    }
}

/// A `TextBox` watermark, shown while the text box is empty: Fluent's `PART_Watermark` is a `TextBlock`, so it is
/// drawn in the TextBlock font (`ShareX.FontFamily.Default` SemiBold) while typed text is Inter.
/// Place it over the input, in a `relative` parent, `inset` pixels left of where the input's text starts. Inputs
/// that use it have no placeholder of their own: when the input is drawn through [`crate::text_menu::input`], the text
/// reaches assistive technology as the input's placeholder, as C#'s watermark does (UI Automation `HelpText`).
pub fn watermark(state: &gpui::Entity<gpui::component::input::InputState>, text: impl Into<SharedString>, inset: f32, cx: &App) -> Option<gpui::Div> {
    let text = text.into();
    crate::a11y::note_watermark(state.entity_id(), text.clone());
    (state.read(cx).text().len() == 0).then(|| watermark_text(text, cx).absolute().inset_0().pl(px(inset)).flex().items_center())
}

/// A [`watermark`] centred over a centred text box (`HorizontalContentAlignment="Center"`, a `NumericUpDown`'s box),
/// from the parent's left edge to its right. Avalonia centres a line only while it fits (`TextLine` offsets it by half
/// the free width, and none when there is none), so in a box narrower than the text it starts at the left and the end
/// is cut off, as it is here: the text sits between auto margins, which are never below zero, and the rest is clipped.
pub fn watermark_centred(state: &gpui::Entity<gpui::component::input::InputState>, text: impl Into<SharedString>, cx: &App) -> Option<gpui::Div> {
    let text = text.into();
    crate::a11y::note_watermark(state.entity_id(), text.clone());
    (state.read(cx).text().len() == 0).then(|| {
        watermark_style(div(), cx).absolute().inset_0().flex().items_center().child(div().flex_none().mx_auto().child(text))
    })
}

/// The watermark of a multi-line text box, at its top left (`TextareaState` has the same `value`). It is drawn only:
/// GPUI Kit's `Textarea` builds its input inside its own render, so nothing can hand the text to its node.
pub fn textarea_watermark(state: &gpui::Entity<gpui::component::input::TextareaState>, text: impl Into<SharedString>, left: f32, top: f32, cx: &App) -> Option<gpui::Div> {
    (state.read(cx).text().len() == 0).then(|| watermark_text(text, cx).absolute().inset_0().pl(px(left)).pt(px(top)))
}

fn watermark_text(text: impl Into<SharedString>, cx: &App) -> gpui::Div {
    watermark_style(div(), cx).child(text.into())
}

fn watermark_style(element: gpui::Div, cx: &App) -> gpui::Div {
    let theme = crate::Theme::get(cx);
    element
        .text_font(theme.font_family)
        .line_height(gpui::relative(theme.line_height))
        .text_size(px(13.0))
        .font_weight(FontWeight::SEMIBOLD)
        // `TextControlPlaceholderForeground` under the watermark's half opacity.
        .text_color(hsla(theme.palette.placeholder()))
        .whitespace_nowrap()
        .overflow_hidden()
}

/// A text input for a `text_box` frame, without its own padding (the frame has the `TextBox` padding). Name it after
/// its label with [`crate::a11y::text_input`].
pub fn input(state: &gpui::Entity<gpui::component::input::InputState>) -> gpui::component::input::Input {
    gpui::component::input::Input::new(state).appearance(false).px_0()
}

#[cfg(test)]
mod tests {
    use super::{cell_corners, checkered_cells, edit_combo_width, icon_spacing_and_trailing};
    use gpui::{point, px, size, Bounds};

    #[test]
    fn only_the_squares_at_the_corners_are_rounded() {
        // 45 by 30: squares at (0,0), (30,0) and (15,15); (0,0) holds the top-left corner, (30,0) the top-right one.
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(45.0), px(30.0)));
        let radii: Vec<[f32; 4]> = checkered_cells(bounds, bounds.origin)
            .into_iter()
            .map(|c| {
                let k = cell_corners(c, bounds, px(5.0));
                [k.top_left, k.top_right, k.bottom_right, k.bottom_left].map(f32::from)
            })
            .collect();
        assert_eq!(radii, vec![[5.0, 0.0, 0.0, 0.0], [0.0, 5.0, 0.0, 0.0], [0.0, 0.0, 0.0, 0.0]]);
    }

    #[test]
    fn checkered_tiles_start_at_the_border_edge_and_are_cut_to_the_bounds() {
        // The Image effects preview: a 1px border, so the tiles start one pixel before the canvas. Measured on the C#
        // window (#1470): the first square runs from the border's pixel to 14px inside it, the next starts 15 later.
        let bounds = Bounds::new(point(px(101.0), px(51.0)), size(px(40.0), px(20.0)));
        let cells = checkered_cells(bounds, point(px(100.0), px(50.0)));
        let rects: Vec<(f32, f32, f32, f32)> =
            cells.iter().map(|b| (f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height))).collect();
        assert_eq!(
            rects,
            vec![
                (101.0, 51.0, 14.0, 14.0),
                (130.0, 51.0, 11.0, 14.0),
                (115.0, 65.0, 15.0, 6.0),
            ]
        );
    }

    #[test]
    fn checkered_tiles_from_the_bounds_corner_start_with_a_whole_square() {
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(30.0), px(30.0)));
        let cells = checkered_cells(bounds, bounds.origin);
        assert_eq!(cells, vec![Bounds::new(point(px(0.0), px(0.0)), size(px(15.0), px(15.0))), Bounds::new(point(px(15.0), px(15.0)), size(px(15.0), px(15.0)))]);
    }

    /// Device pixels of the gap after the icon box and the room after the text, at `scale`.
    fn device(size: f32, spacing: f32, scale: f32) -> (f32, f32) {
        let (gap, trailing) = icon_spacing_and_trailing(size, spacing, scale);
        ((gap * scale).round(), (trailing * scale).round())
    }

    // Measured on the reference: History's 8 after a 13 box is 8, 10 and 12 device pixels at 100%, 125% and 150%
    // (#1087); Debug log's 7 is 7, 9 and 11 (the label at 81 after the icon at 50 at 150%, #1103).
    #[test]
    fn the_label_origin_after_an_icon_rounds_as_avalonia_does_in_doubles() {
        assert_eq!(device(13.0, 8.0, 1.0), (8.0, 0.0));
        assert_eq!(device(13.0, 8.0, 1.25), (10.0, 0.0));
        assert_eq!(device(13.0, 8.0, 1.5), (12.0, 0.0));
        assert_eq!(device(13.0, 7.0, 1.0), (7.0, 0.0));
        assert_eq!(device(13.0, 7.0, 1.25), (9.0, 0.0));
        assert_eq!(device(13.0, 7.0, 1.5), (11.0, 0.0));
    }

    // A 15 box and a 6px spacing at 125%: 19 + 7.5 = 26.5 device pixels, arranged at 26 and measured as 27.
    #[test]
    fn a_half_pixel_origin_leaves_room_after_the_text() {
        assert_eq!(device(15.0, 6.0, 1.25), (7.0, 1.0));
        assert_eq!(device(15.0, 6.0, 1.0), (6.0, 0.0));
        assert_eq!(device(15.0, 6.0, 1.5), (9.0, 0.0));
    }

    // Measured on the C# History window's Host combo at 100%: the "All hosts" placeholder (Segoe UI
    // SemiBold 13, 51px) gives 99, "i.imgur.com" (Inter 14, 76px) 124, a 292px typed host 340, and "ab" the 96 minimum.
    #[test]
    fn an_editable_combo_is_as_wide_as_its_text_with_a_minimum() {
        assert_eq!(edit_combo_width(51.0), 99.0);
        assert_eq!(edit_combo_width(76.0), 124.0);
        assert_eq!(edit_combo_width(292.0), 340.0);
        assert_eq!(edit_combo_width(14.0), 96.0);
        assert_eq!(edit_combo_width(0.0), 96.0);
    }

    #[test]
    fn a_fractional_text_width_rounds_up_like_avalonia_layout_rounding() {
        assert_eq!(edit_combo_width(50.2), 99.0);
        assert_eq!(edit_combo_width(48.01), 97.0);
    }
}
