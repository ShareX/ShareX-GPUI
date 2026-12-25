//! Buttons and small controls with the ShareX button style:
//! height 40, 1px border, corner radius 4, `Control.Background`, `Control.Background.Hover` while hovered,
//! the accent gradient when active, and 35% opacity when disabled.

use crate::border::ScaledBorder;
use crate::{accent_gradient, hsla, icon, tooltip::TooltipExt, Theme};
use gpui::base::A11yDisabledExt as _;
use gpui::{
    div, prelude::FluentBuilder, px, AnyElement, App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window,
};
use sharex_theme::Rgba8;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
type PlainHandler = Box<dyn Fn(&mut Window, &mut App) + 'static>;

/// A square icon button (`Button.toolbar-button` and the bottom toolbar buttons).
#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon: &'static str,
    icon_size: f32,
    size: f32,
    /// The height when it isn't [`Self::size`].
    height: Option<f32>,
    active: bool,
    /// The compact toolbar style: no background or border until hovered, and this corner radius.
    flat: Option<f32>,
    disabled: bool,
    tooltip: Option<SharedString>,
    /// The name screen readers read out; the tooltip when not set, as ShareX's style names a button after its tooltip.
    name: Option<SharedString>,
    on_click: Option<ClickHandler>,
    on_right_click: Option<PlainHandler>,
}

impl IconButton {
    pub fn new(id: impl Into<ElementId>, icon: &'static str) -> Self {
        Self {
            id: id.into(),
            icon,
            icon_size: 20.0,
            size: 40.0,
            height: None,
            active: false,
            flat: None,
            disabled: false,
            tooltip: None,
            name: None,
            on_click: None,
            on_right_click: None,
        }
    }

    pub fn icon_size(mut self, size: f32) -> Self {
        self.icon_size = size;
        self
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// A height other than its width (a dialog's `Button.icon-button` is 32x30).
    pub fn height(mut self, height: f32) -> Self {
        self.height = Some(height);
        self
    }

    /// The compact toolbar button style (`AnnotationToolbar:compact`): transparent until hovered, `radius` corners.
    pub fn flat(mut self, radius: Option<f32>) -> Self {
        self.flat = radius;
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    /// The name screen readers read out, for a button without a tooltip (`AutomationProperties.Name`).
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }

    pub fn on_right_click(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_right_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = Theme::get(cx).palette.clone();
        let tooltip = self.tooltip.clone();
        let name = self.name.clone().or_else(|| tooltip.clone()).unwrap_or_default();
        let frame = match self.flat {
            Some(radius) if self.active => button_frame(self.id, &p, true, self.disabled).rounded(px(radius)).border_color(gpui::transparent_black()),
            Some(radius) => {
                // Transparent until hovered; built here because `button_frame` sets its own hover style.
                let (hover, border) = (hsla(p.control_background_hover), hsla(p.border));
                let flat = div()
                    .id(self.id)
                    .group(BUTTON_GROUP)
                    .flex_none()
                    .rounded(px(radius))
                    .scaled_border(1.0)
                    .border_color(gpui::transparent_black())
                    .when(self.disabled, |d| d.opacity(0.35))
                    .when(!self.disabled, move |d| d.hover(move |s| s.bg(hover).border_color(border)));
                crate::focus::tab_stop(flat.role(gpui::Role::Button), !self.disabled, &p)
            }
            None => button_frame(self.id, &p, self.active, self.disabled),
        };
        let frame = crate::a11y::name(frame, name);
        // A `Width`/`Height` and the `IconPresenter`'s `FontSize` box are desired sizes, which Avalonia rounds up to
        // device pixels: a 34px button is 43 at 125% (#1116), and the icon fills its box (13 is 17 at 125%, #1103).
        let scale = crate::border::scale();
        let round_up = |v: f32| crate::layout_round::round_up(v, scale);
        let (w, h, slot) = (round_up(self.size), round_up(self.height.unwrap_or(self.size)), round_up(self.icon_size));
        // Centred the Avalonia way ([`crate::layout_round::content_offset`], no padding inside the 1px border): at 150% a
        // 24 device pixel icon in a 51 pixel button is 14 from its edge, where GPUI's flex centring puts it at 13.
        let border = crate::border::width_at(1.0, scale);
        let at = |outer: f32| crate::layout_round::content_offset(outer, slot, border, scale) - border;
        let mut el = frame
            .w(px(w))
            .h(px(h))
            .relative()
            .child(
                div()
                    .absolute()
                    .left(px(at(w)))
                    .top(px(at(h)))
                    .child(button_icon(self.icon, slot, self.active, !self.disabled, &p)),
            )
            // As in `DropdownButton`: toolbars of icon buttons open popups that note the press that closed them.
            .child(crate::dismiss::release_watcher());
        // A disabled control shows no tooltip (`ToolTip.ShowOnDisabled` is off) but keeps its help text. Its text is
        // Regular, as on the C# app's `Button`.
        if let Some(text) = tooltip {
            el = if self.disabled { crate::a11y::help_text(el, text) } else { el.button_tip(text) };
        }
        if !self.disabled {
            if let Some(f) = self.on_click {
                el = el.on_click(move |e, w, cx| f(e, w, cx));
            }
            if let Some(f) = self.on_right_click {
                el = el.on_mouse_down(gpui::MouseButton::Right, move |_, w, cx| {
                    f(w, cx);
                    cx.stop_propagation();
                });
            }
        }
        el.a11y_disabled(self.disabled)
    }
}

/// Fluent's `ButtonForegroundDisabled` ([`sharex_theme::Palette::text_disabled`]), which disabled buttons draw their
/// content in (under the 35% opacity).
pub fn disabled_foreground(p: &sharex_theme::Palette) -> Rgba8 {
    p.text_disabled
}

/// The GPUI group of every ShareX button frame in this module, so that content inside a button can follow its hover
/// and pressed state ([`crate::Icon::hover_color`]). A custom button that holds an icon from [`button_icon`] joins it
/// with `.group(BUTTON_GROUP)`.
pub const BUTTON_GROUP: &str = "sharex-button";

/// The colours of an icon in a button, which has no `Foreground` of its own and so takes the content presenter's
/// (#514): `ShareX.Brush.Text` at rest, Fluent's `ButtonForegroundPointerOver` and `Pressed`
/// ([`sharex_theme::Palette::text_strong`]) while hovered or pressed, and `ButtonForegroundDisabled` under the 35%
/// opacity when disabled, even beside a `TextBlock` that keeps its colour. On an `active` (`.active`, `.primary`)
/// button ShareX sets `Accent.Foreground` on the icon itself, which it keeps in every state. Measured on the reference's
/// Custom uploader settings and main window: 216 to 255 (dark) and 78 to 0 (light), disabled 68 / 217, and 17 on a
/// primary button.
pub fn button_icon_color(active: bool, enabled: bool, p: &sharex_theme::Palette) -> StateText {
    if active {
        StateText::same(p.accent_foreground)
    } else {
        button_text(ButtonContent::Text, enabled, p)
    }
}

/// An icon in a button, in the colour of each of the button's states ([`button_icon_color`]). The button must be in
/// [`BUTTON_GROUP`], as every frame of this module is.
pub fn button_icon(key: &'static str, size: f32, active: bool, enabled: bool, p: &sharex_theme::Palette) -> crate::Icon {
    let color = button_icon_color(active, enabled, p);
    icon(key, size, color.rest).hover_color(color.hover).on_accent(active)
}

/// What a ShareX `Button` holds, which decides the colour of its text in each state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonContent {
    /// A string (`Content="..."`). Fluent's template colours it: ShareX's `ShareX.Brush.Text` at rest,
    /// `ButtonForegroundPointerOver` and `Pressed` ([`sharex_theme::Palette::text_strong`]) while hovered or pressed, and
    /// `ButtonForegroundDisabled` ([`sharex_theme::Palette::text_disabled`]) when disabled.
    Text,
    /// An explicit `TextBlock`, alone or beside an icon. The global `TextBlock` style sets `ShareX.Brush.Text.Secondary`
    /// on it, which wins over the template, so it keeps that colour in every state.
    TextBlock,
    /// `Button.primary`: ShareX sets `ShareX.Brush.Accent.Foreground` on the content in every state, disabled included.
    Primary,
}

/// The text colours of a control whose content changes colour by state: at rest, and while the pointer is over it or
/// pressing it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StateText {
    pub rest: Rgba8,
    pub hover: Rgba8,
}

impl StateText {
    pub fn same(color: Rgba8) -> Self {
        Self { rest: color, hover: color }
    }
}

/// The text colours of a button holding `content`, under the 35% opacity of a disabled button. Measured on the
/// reference (#504): a string goes from 216 to 255 (dark) and 78 to 0 (light) while hovered or pressed, and is 69 /
/// 217 disabled; a `TextBlock` stays 216 / 78 hovered and is 100 / 190 disabled; a disabled primary button keeps its
/// dark accent foreground.
pub fn button_text(content: ButtonContent, enabled: bool, p: &sharex_theme::Palette) -> StateText {
    match (content, enabled) {
        (ButtonContent::Text, true) => StateText { rest: p.text, hover: p.text_strong },
        (ButtonContent::Text, false) => StateText::same(disabled_foreground(p)),
        (ButtonContent::TextBlock, _) => StateText::same(p.text_secondary),
        (ButtonContent::Primary, _) => StateText::same(p.accent_foreground),
    }
}

/// The backgrounds of an enabled button while the pointer is over it and while it is pressed, drawn over its rest fill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StateFill {
    pub hover: Rgba8,
    pub pressed: Rgba8,
}

/// The hover and pressed backgrounds of an enabled button holding `content`. ShareX's `Button:pointerover` sets
/// `Control.Background.Hover` and `Button:pressed` puts `Control.Background` back; `Button.primary` sets
/// `SystemAccentColorLight1` while hovered and `SystemAccentColorDark1` while pressed, both solid, which the theme
/// derives from the accent as the reference does ([`sharex_theme::AccentPalette::fill_light`] and `fill_dark`), so a
/// custom or system accent gets its own shades. Measured on the reference with the default accent (#522): the rest
/// gradient runs from 9,170,255 to 8,153,230, hovered is 34,178,255 and pressed 8,153,230, in both themes.
pub fn button_fill(content: ButtonContent, p: &sharex_theme::Palette) -> StateFill {
    match content {
        ButtonContent::Primary => StateFill { hover: p.accent_light1, pressed: p.accent_dark1 },
        ButtonContent::Text | ButtonContent::TextBlock => StateFill { hover: p.control_background_hover, pressed: p.control_background },
    }
}

/// The colour of an icon in a `ListBoxItem` whose template gives it no `Foreground` (the section tabs of the Custom
/// uploader settings and the Response window, `ListBox.section-navigation`). It takes the item's own foreground:
/// Fluent leaves that at the window's `SystemControlForegroundBaseHighBrush` at rest and sets
/// `SystemControlHighlightAltBaseHighBrush` while hovered or pressed, both `SystemBaseHighColor`
/// ([`sharex_theme::Palette::text_strong`]), and ShareX sets `Accent.Foreground` on a selected item with the accent
/// fill. The item's `TextBlock` takes ShareX's `Text` from the global `TextBlock` style instead, so the icon is
/// brighter than the text beside it. Measured on the reference (#523): 255 beside 216 text (dark), 0 beside 78 (light).
pub fn list_item_icon_color(selected: bool, p: &sharex_theme::Palette) -> Rgba8 {
    if selected {
        p.accent_foreground
    } else {
        p.text_strong
    }
}

/// The frame of a standard ShareX button: background, 1px border, radius 4 and the hover/active/disabled states.
/// Pressing it puts the background back to `Control.Background` (ShareX's `Button:pressed`).
pub fn button_frame(id: impl Into<ElementId>, p: &sharex_theme::Palette, active: bool, disabled: bool) -> gpui::Stateful<gpui::Div> {
    button_frame_with(id, p, active, disabled, true)
}

/// [`button_frame`], with the hover and pressed states only when `hoverable`. An enabled button is a tab stop
/// ([`crate::focus::tab_stop`]).
///
/// It is a `Button` node for screen readers. The frame doesn't know its content, so the caller names it
/// ([`crate::a11y::name`]) unless it uses a helper that does (`form::compact_button`, `fields::text_button`, ...).
pub fn button_frame_with(id: impl Into<ElementId>, p: &sharex_theme::Palette, active: bool, disabled: bool, hoverable: bool) -> gpui::Stateful<gpui::Div> {
    let (hover, pressed) = (hsla(p.control_background_hover), hsla(p.control_background));
    let base = div()
        .id(id)
        .group(BUTTON_GROUP)
        .role(gpui::Role::Button)
        .flex_none()
        .rounded(px(4.0))
        .scaled_border(1.0)
        .border_color(hsla(p.border));
    let base = if active { base.bg(accent_gradient(p)) } else { base.bg(hsla(p.control_background)) };
    // Disabled, Fluent's `ButtonBorderBrushDisabled` (transparent) outranks ShareX's border, which its `Button` style
    // sets without a trigger; a `.primary` button's accent border is class-triggered and stays (`text_button_frame`).
    // Measured on the C# Hash checker's disabled Check button (#1112): no border in either theme.
    let base = base
        .when(disabled, |d| d.border_color(gpui::transparent_black()).opacity(0.35))
        .when(!active && !disabled && hoverable, move |d| d.hover(move |s| s.bg(hover)).active(move |s| s.bg(pressed)));
    crate::focus::tab_stop(base, !disabled, p)
}

/// [`button_frame`] for a button holding `content`, with its text in the colour of each state ([`button_text`]) and
/// its background in the colour of each state ([`button_fill`]): the hover and pressed styles set the background and
/// the text together, because GPUI takes one hover style per element. A primary button has the accent fill while
/// enabled. Put the text in it as a child; an icon beside a `TextBlock` takes `button_text(..).rest`.
pub fn text_button_frame(id: impl Into<ElementId>, content: ButtonContent, enabled: bool, p: &sharex_theme::Palette) -> gpui::Stateful<gpui::Div> {
    let primary = content == ButtonContent::Primary;
    let text = button_text(content, enabled, p);
    let fill = button_fill(content, p);
    let (hover, pressed) = (hsla(fill.hover), hsla(fill.pressed));
    let (rest_text, hover_text) = (hsla(text.rest), hsla(text.hover));
    button_frame_with(id, p, primary && enabled, !enabled, false)
        .text_color(rest_text)
        .when(primary, |d| d.border_color(hsla(p.accent_border)))
        .when(enabled, move |d| d.hover(move |s| s.bg(hover).text_color(hover_text)).active(move |s| s.bg(pressed).text_color(hover_text)))
}

/// A dropdown button: content on the left and a 10px chevron on the right (the picker dropdowns).
#[derive(IntoElement)]
pub struct DropdownButton {
    id: ElementId,
    content: AnyElement,
    min_width: f32,
    height: f32,
    open: bool,
    tooltip: Option<SharedString>,
    /// The name screen readers read out; the tooltip when not set.
    name: Option<SharedString>,
    on_click: Option<ClickHandler>,
    chevron_margin: (f32, f32),
    stretch: bool,
    /// The compact toolbar style: padding 4,0 and corner radius 2.
    compact: bool,
    disabled: bool,
}

impl DropdownButton {
    pub fn new(id: impl Into<ElementId>, content: impl IntoElement) -> Self {
        Self { id: id.into(), content: content.into_any_element(), min_width: 60.0, height: 40.0, open: false, tooltip: None, name: None, on_click: None, chevron_margin: (0.0, 0.0), stretch: false, compact: false, disabled: false }
    }

    pub fn min_width(mut self, w: f32) -> Self {
        self.min_width = w;
        self
    }

    pub fn height(mut self, h: f32) -> Self {
        self.height = h;
        self
    }

    /// Left and right margin of the chevron.
    pub fn chevron_margin(mut self, left: f32, right: f32) -> Self {
        self.chevron_margin = (left, right);
        self
    }

    /// The compact toolbar style (`AnnotationToolbar:compact`): padding 4,0 and corner radius 2.
    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    /// Lets the content fill the space before the chevron (a `*` column).
    pub fn stretch(mut self) -> Self {
        self.stretch = true;
        self
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    /// A disabled button: the disabled look, no pointer-over and no press.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    /// The name screen readers read out, for a button without a tooltip.
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for DropdownButton {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = Theme::get(cx).palette.clone();
        // The chevron turns up while the popup is open (`IconPresenter.dropdown-chevron.open`).
        let chevron = crate::icon(if self.open { sharex_icons::app::CHEVRON_UP } else { sharex_icons::app::CHEVRON_DOWN }, 10.0, p.text_secondary);
        // An open popup takes the pointer, so the button shows neither its hover state nor its tooltip.
        let mut el = button_frame_with(self.id, &p, false, self.disabled, !self.open && !self.disabled)
            .h(px(self.height))
            .min_w(px(self.min_width))
            .px(px(if self.compact { 4.0 } else { 10.0 }))
            .when(self.compact, |d| d.rounded(px(2.0)))
            .flex()
            .items_center()
            .map(|d| if self.stretch { d.child(div().flex_1().flex().child(self.content)) } else { d.child(self.content).child(div().flex_1()) })
            .child(div().ml(px(self.chevron_margin.0)).mr(px(self.chevron_margin.1)).child(chevron))
            // The popups that close on a press outside them without a dismiss layer note the press for their button
            // (`crate::dismiss::closed_by_press`); this forgets it once its release has been handled.
            .child(crate::dismiss::release_watcher());
        if let Some(name) = self.name.clone().or_else(|| self.tooltip.clone()) {
            el = crate::a11y::name(el, name);
        }
        if let Some(text) = self.tooltip {
            el = if self.open || self.disabled { crate::a11y::help_text(el, text) } else { el.tip(text) };
        }
        if let Some(f) = self.on_click.filter(|_| !self.disabled) {
            el = el.on_click(move |e, w, cx| f(e, w, cx));
        }
        el.a11y_disabled(self.disabled)
    }
}

/// `Border.toolbar-separator`: a 1px vertical line in `Separator`.
pub fn v_separator(p: &sharex_theme::Palette) -> gpui::Div {
    div().w(px(1.0)).flex_none().self_stretch().bg(hsla(p.separator))
}

/// A color swatch on the small checkerboard, as in `ColorPickerDropdown`.
pub fn color_swatch(color: Rgba8, size: f32, radius: f32, hole: bool, p: &sharex_theme::Palette) -> gpui::Div {
    let checker = crate::controls::checker(size, 4.0, p.checker_base, p.checker_alt).rounded(px(radius));
    let mut d = div().size(px(size)).flex_none().relative().child(checker).child(
        div().absolute().inset_0().rounded(px(radius)).bg(hsla(color)),
    );
    if hole {
        let inner = size - 10.0;
        d = d.child(
            div().absolute().top(px(5.0)).left(px(5.0)).child(crate::controls::checker(inner, 4.0, p.checker_base, p.checker_alt).rounded(px(2.0))),
        );
    }
    d
}

/// A checkerboard of `cell` px squares (`ShareX.Brush.Checkered.Small`: 4px).
pub fn checker(size: f32, cell: f32, base: Rgba8, alt: Rgba8) -> gpui::Div {
    let n = (size / cell).ceil() as usize;
    let mut rows = div().size(px(size)).overflow_hidden().flex().flex_col().bg(hsla(base));
    for y in 0..n {
        let mut row = div().flex().flex_none().h(px(cell));
        for x in 0..n {
            let c = if (x + y) % 2 == 0 { alt } else { base };
            row = row.child(div().size(px(cell)).flex_none().bg(hsla(c)));
        }
        rows = rows.child(row);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_theme::Palette;

    #[test]
    fn a_button_holding_a_string_takes_fluents_pointer_over_and_disabled_foregrounds() {
        // Measured on the reference (#504): "Browse..." in the Directory indexer and "Add..." in the settings go from
        // 216 to 255 (dark) and 78 to 0 (light) while hovered or pressed.
        let dark = Palette::dark();
        assert_eq!(button_text(ButtonContent::Text, true, &dark), StateText { rest: Rgba8::rgb(0xD8DADB), hover: Rgba8::WHITE });
        assert_eq!(button_text(ButtonContent::Text, false, &dark), StateText::same(Rgba8::argb(0x66FFFFFF)));
        let light = Palette::light();
        assert_eq!(button_text(ButtonContent::Text, true, &light), StateText { rest: Rgba8::rgb(0x4E4E4E), hover: Rgba8::BLACK });
        assert_eq!(button_text(ButtonContent::Text, false, &light), StateText::same(Rgba8::argb(0x66000000)));
    }

    #[test]
    fn a_button_holding_a_text_block_keeps_the_secondary_text_hovered_and_disabled() {
        // Measured on the reference (#504): "Import..." stays 78 hovered (light); a disabled "Generate output" is
        // Text.Secondary under the 35% opacity (100 dark, 190 light), not the disabled foreground (69, 217).
        for p in [Palette::dark(), Palette::light()] {
            assert_eq!(button_text(ButtonContent::TextBlock, true, &p), StateText::same(p.text_secondary));
            assert_eq!(button_text(ButtonContent::TextBlock, false, &p), StateText::same(p.text_secondary));
        }
    }

    #[test]
    fn an_icon_in_a_button_takes_fluents_pointer_over_foreground_even_beside_a_text_block() {
        // Measured on the reference (#514): "Import...", the help and the bottom toolbar buttons in the Custom uploader
        // settings and the main window's caption buttons go from 216 to 255 (dark) and 78 to 0 (light) hovered or
        // pressed, while the "Import..." `TextBlock` stays 216 / 78. A disabled one is 68 dark and 217 light.
        let dark = Palette::dark();
        assert_eq!(button_icon_color(false, true, &dark), StateText { rest: Rgba8::rgb(0xD8DADB), hover: Rgba8::WHITE });
        assert_eq!(button_icon_color(false, true, &dark), button_text(ButtonContent::Text, true, &dark));
        assert_ne!(button_icon_color(false, true, &dark), button_text(ButtonContent::TextBlock, true, &dark));
        let light = Palette::light();
        assert_eq!(button_icon_color(false, true, &light), StateText { rest: Rgba8::rgb(0x4E4E4E), hover: Rgba8::BLACK });
        for p in [dark, light] {
            assert_eq!(button_icon_color(false, false, &p), StateText::same(disabled_foreground(&p)));
        }
    }

    #[test]
    fn an_icon_in_an_active_or_primary_button_keeps_the_accent_foreground() {
        // Measured on the reference (#514): the "New" icon is 17,17,17 at rest, hovered and pressed in both themes.
        // ShareX sets it on the icon itself, which also wins over the disabled foreground.
        for p in [Palette::dark(), Palette::light()] {
            assert_eq!(button_icon_color(true, true, &p), StateText::same(p.accent_foreground));
            assert_eq!(button_icon_color(true, false, &p), StateText::same(p.accent_foreground));
        }
    }

    #[test]
    fn a_primary_button_keeps_the_accent_foreground_when_disabled() {
        // Measured on the reference (#504): a disabled "Test" in the Custom uploader settings draws its text darker
        // than its background in the dark theme, as the dark accent foreground under 35% does.
        for p in [Palette::dark(), Palette::light()] {
            assert_eq!(button_text(ButtonContent::Primary, true, &p), StateText::same(p.accent_foreground));
            assert_eq!(button_text(ButtonContent::Primary, false, &p), StateText::same(p.accent_foreground));
        }
    }

    #[test]
    fn a_primary_button_lightens_when_hovered_and_darkens_when_pressed() {
        // Measured on the reference with the default accent (#522): the "New" button in the Custom uploader settings is
        // 34,178,255 hovered and 8,153,230 pressed, solid, in both themes.
        for p in [Palette::dark(), Palette::light()] {
            assert_eq!(button_fill(ButtonContent::Primary, &p), StateFill { hover: Rgba8::rgb(0x22B2FF), pressed: Rgba8::rgb(0x0899E6) });
        }
    }

    #[test]
    fn a_primary_buttons_hover_and_pressed_fills_follow_the_accent() {
        // `SystemAccentColorLight1` and `Dark1` are derived from the accent, so another accent gets its own shades:
        // 10% toward white and toward black for one whose fill needs no nudge.
        let p = Palette::dark().with_accent(Rgba8::rgb(0x0078D4));
        let fill = button_fill(ButtonContent::Primary, &p);
        assert_eq!(fill, StateFill { hover: p.accent_light1, pressed: p.accent_dark1 });
        assert_eq!(fill.pressed, Rgba8::rgb(0x006CBF));
        assert!(sharex_theme::accent::contrast_ratio(p.accent_foreground, fill.hover) >= sharex_theme::accent::TEXT_CONTRAST);
        assert_ne!(fill.hover, button_fill(ButtonContent::Primary, &Palette::dark()).hover);
    }

    #[test]
    fn other_buttons_take_the_control_hover_background_and_go_back_to_rest_when_pressed() {
        for p in [Palette::dark(), Palette::light()] {
            let fill = StateFill { hover: p.control_background_hover, pressed: p.control_background };
            assert_eq!(button_fill(ButtonContent::Text, &p), fill);
            assert_eq!(button_fill(ButtonContent::TextBlock, &p), fill);
        }
    }

    #[test]
    fn an_icon_in_a_list_item_takes_the_items_foreground_not_the_text_colour() {
        // Measured on the reference (#523): the section tab icons in the Custom uploader settings are 255 (dark) and
        // 0 (light) at rest and hovered, while the tab text beside them is 216 / 78.
        let dark = Palette::dark();
        assert_eq!(list_item_icon_color(false, &dark), Rgba8::WHITE);
        assert_ne!(list_item_icon_color(false, &dark), dark.text);
        let light = Palette::light();
        assert_eq!(list_item_icon_color(false, &light), Rgba8::BLACK);
        for p in [dark, light] {
            assert_eq!(list_item_icon_color(true, &p), p.accent_foreground);
        }
    }
}
