//! The annotation toolbar (`AnnotationToolbar.axaml`): the main row of tools and the tool options row below
//! it. It is generic over its host so the Image Editor and Region Capture share it.

use crate::font_picker::{FontFamilyPicker, FontPickerEvent, FontSizeEvent, FontSizePicker};
use crate::toolbar_items::{ItemKind, ToolbarLayout};
use crate::tools::{self, ToolbarItem};
use gpui::{
    div, AnimationExt as _, prelude::FluentBuilder, px, AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
};
use sharex_annotate::{
    ArrowStyle, BorderStyle, Changes, CursorType, Editor, EditorTool, Kind, Rgba8, StepType, TextAlignment, TextStyle, ToolOptionVisibility,
};
use sharex_l10n::{image_editor as s, tr};
use sharex_ui::dismiss::{popup, Align, Hanging};
use sharex_ui::color_picker::{ColorPicker, ColorPickerEvent};
use sharex_ui::scroll_bar::ScrollBarExt as _;
use sharex_ui::slider::Slider;
use sharex_ui::controls::{button_frame_with, color_swatch, v_separator, DropdownButton, IconButton};
use sharex_ui::menu::{Menu, MenuEntry, MenuStyle};
use sharex_ui::vector::{svg_hex, vector};
use sharex_ui::{hsla, icon, Theme};

/// A popup opened from a toolbar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Popup {
    FileMenu,
    BorderColor,
    FillColor,
    TextColor,
    Width,
    BorderStyle,
    CornerRadius,
    ArrowStyle,
    StepType,
    FontSize,
    StepStart,
    FontFamily,
    CursorType,
    /// The shadow options with the shadow color picker open in them.
    ShadowColor,
    TextAlignment,
    /// The shadow options, opened by right clicking the shadow button.
    Shadow,
    Zoom,
    /// The favorite image effects, opened by right clicking the Image effects button.
    FavoriteEffects,
}

/// The toolbar's density and size: Region Capture's compact toolbar (`AnnotationToolbar:compact`) and its custom
/// button size, which scales the toolbar (`CaptureToolbarScale`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToolbarMetrics {
    pub compact: bool,
    pub scale: f32,
    /// The main toolbar's corner radius: 0,0,4,4 below the top edge, or all corners in the compact toolbar.
    pub all_corners: bool,
}

impl Default for ToolbarMetrics {
    fn default() -> Self {
        Self { compact: false, scale: 1.0, all_corners: false }
    }
}

impl ToolbarMetrics {
    fn s(&self, v: f32) -> f32 {
        v * self.scale
    }

    /// `Button.toolbar-button`: 40, or 28 compact.
    pub fn button(&self) -> f32 {
        self.s(if self.compact { 28.0 } else { 40.0 })
    }

    pub fn icon(&self) -> f32 {
        self.s(if self.compact { 16.0 } else { 20.0 })
    }

    fn padding(&self) -> f32 {
        self.s(if self.compact { 2.0 } else { 4.0 })
    }

    fn gap(&self) -> f32 {
        self.s(if self.compact { 1.0 } else { 4.0 })
    }

    fn radius(&self) -> f32 {
        self.s(if self.compact { 3.0 } else { 4.0 })
    }

    fn min_width(&self, normal: f32) -> f32 {
        if self.compact {
            0.0
        } else {
            self.s(normal)
        }
    }

    fn icon_button(&self, b: IconButton) -> IconButton {
        b.size(self.button()).icon_size(self.icon()).flat(self.compact.then_some(self.s(2.0)))
    }
}

thread_local! {
    /// The metrics of the toolbar being built, for the option pickers' helpers.
    static METRICS: std::cell::Cell<ToolbarMetrics> = std::cell::Cell::new(ToolbarMetrics::default());
}

fn metrics() -> ToolbarMetrics {
    METRICS.with(|m| m.get())
}

/// A toolbar's drop-down button.
trait ToolbarDropdown {
    /// Sizes it for the toolbar being built; `min_width` is its width in the normal toolbar.
    fn toolbar_size(self, min_width: f32) -> Self;
}

impl ToolbarDropdown for DropdownButton {
    fn toolbar_size(self, min_width: f32) -> Self {
        let m = metrics();
        self.height(m.button()).min_width(m.min_width(min_width)).compact(m.compact)
    }
}

/// The color picker of an open color popup, kept by the host while the popup is open.
pub struct OpenColorPicker {
    pub which: Popup,
    pub picker: Entity<ColorPicker>,
    _subscription: Subscription,
}

/// What hosts the toolbar: the Image Editor view or a Region Capture window.
pub trait ToolbarHost: 'static + Sized {
    fn editor(&self) -> &Editor;
    fn editor_mut(&mut self) -> &mut Editor;
    /// The open color popup's picker. Hosts store it and call [`sync_color_picker`] at the start of `render`.
    fn color_picker(&self) -> Option<&OpenColorPicker>;
    fn color_picker_mut(&mut self) -> &mut Option<OpenColorPicker>;
    /// The open font popup's picker, kept like the color picker.
    fn font_picker(&self) -> Option<&OpenFontPicker>;
    fn font_picker_mut(&mut self) -> &mut Option<OpenFontPicker>;
    /// The color picker's screen color picker button: picks a color from the screen for `which`.
    fn pick_screen_color(&mut self, which: Popup, window: &mut Window, cx: &mut Context<Self>) {
        let entity = cx.entity();
        let handle = window.window_handle();
        sharex_ui::color_picker::pick_screen_color(cx, move |color, cx| {
            let Some(color) = color else { return };
            sharex_ui::color_picker::add_recent_color(color, cx);
            let _ = handle.update(cx, |_, window, cx| {
                entity.update(cx, |host, cx| {
                    let changes = apply_color(host, which, color, None);
                    host.apply(changes, window, cx);
                });
            });
        });
    }

    /// Reacts to editor changes (redraw, history, ...).
    fn apply(&mut self, changes: Changes, window: &mut Window, cx: &mut Context<Self>);
    /// The image file `path` picked for the canvas could not be read (already logged). Region capture has nowhere to
    /// show it: a box can open behind its overlay.
    fn image_unreadable(&mut self, _path: &std::path::Path, _cx: &mut Context<Self>) {}
    /// Inserts an image pasted from the clipboard; `path` is the copied file it was read from.
    fn insert_pasted_image(&mut self, image: image::RgbaImage, path: Option<String>, window: &mut Window, cx: &mut Context<Self>);
    /// Pastes the annotation copied last (`PasteInternalShape`).
    fn paste_annotation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let changes = self.editor_mut().paste_annotation();
        self.apply(changes, window, cx);
    }
    /// Moves the pointer by desktop pixels: an arrow key with no selected annotation to move, or during a drag, which
    /// follows the pointer.
    fn move_pointer(&mut self, dx: i32, dy: i32, _window: &Window) {
        sharex_capture::move_cursor_by(dx, dy);
    }
    fn popup(&self) -> Option<Popup>;
    fn set_popup(&mut self, popup: Option<Popup>, cx: &mut Context<Self>);
    /// Opens `popup`, or closes it when it is open.
    fn toggle_popup(&mut self, popup: Popup, cx: &mut Context<Self>) {
        let next = if self.popup() == Some(popup) { None } else { Some(popup) };
        self.set_popup(next, cx);
    }
    /// File menu entries, when the host has a File menu.
    fn file_menu(&self, _cx: &mut Context<Self>) -> Vec<MenuEntry> {
        Vec::new()
    }

    /// The favorite image effects menu of the Image effects button (`CreateFavoriteMenuItems`); empty when there are
    /// none, and then a right click does nothing.
    fn favorite_effects_menu(&self, _cx: &mut Context<Self>) -> Vec<MenuEntry> {
        Vec::new()
    }

    /// Opens or closes the popup with the tool options that don't fit in the toolbar's own row ([`InlineOptions`]).
    fn toggle_tool_options(&mut self, _cx: &mut Context<Self>) {}
    /// A host-specific action for toolbar items that are not tools (canvas size, background, effects).
    fn toolbar_action(&mut self, _item: ToolbarItem, _window: &mut Window, _cx: &mut Context<Self>) {}
    /// A host item (`HostToolbarItemRequested`), such as Region Capture's region shapes.
    fn activate_host_item(&mut self, _id: &'static str, _window: &mut Window, _cx: &mut Context<Self>) {}
    /// The toolbar's items in order, hidden ones included.
    fn toolbar_layout(&self) -> &ToolbarLayout;
    /// The toolbar's density and size.
    fn toolbar_metrics(&self) -> ToolbarMetrics {
        ToolbarMetrics::default()
    }

    /// Whether a tool button shows as active.
    fn is_tool_active(&self, tool: EditorTool) -> bool {
        self.editor().tool == tool
    }

    /// Whether a toolbar item shows as active (`UpdateToolbarActiveStates`).
    fn is_item_active(&self, kind: ItemKind) -> bool {
        kind.tool().is_some_and(|t| self.is_tool_active(t))
    }

    /// Uses a toolbar item, from its button or its hotkey (`ExecuteToolbarItem`).
    fn execute_item(&mut self, kind: ItemKind, window: &mut Window, cx: &mut Context<Self>) {
        match kind {
            ItemKind::Builtin(ToolbarItem::Tool(t)) => self.activate_tool(t, window, cx),
            ItemKind::Builtin(ToolbarItem::File) => self.toggle_popup(Popup::FileMenu, cx),
            ItemKind::Builtin(item) => self.toolbar_action(item, window, cx),
            ItemKind::Host(id) => self.activate_host_item(id, window, cx),
        }
    }

    /// Uses the toolbar item with this hotkey, if there is one (`TrySelectToolForToolbarHotkey`).
    fn try_toolbar_hotkey(&mut self, keystroke: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let kind = self.toolbar_layout().item_for_keystroke_on(&keystroke.key, &keystroke.modifiers, cfg!(target_os = "macos")).map(|i| i.kind);
        match kind {
            Some(kind) => {
                self.execute_item(kind, window, cx);
                true
            }
            None => false,
        }
    }

    /// Activates a tool from its toolbar button or hotkey.
    fn activate_tool(&mut self, tool: EditorTool, window: &mut Window, cx: &mut Context<Self>) {
        let changes = self.editor_mut().set_tool(tool);
        self.set_popup(None, cx);
        self.apply(changes, window, cx);
    }
}

/// Sets the border, fill or text color of the tool (and of the selected annotation) for a color popup. Changes with
/// the same `group` (one open picker) undo as one step.
pub fn apply_color<H: ToolbarHost>(host: &mut H, which: Popup, c: Rgba8, group: Option<u64>) -> Changes {
    let tool = effective_tool(host.editor());
    let e = host.editor_mut();
    let modify = |e: &mut Editor, f: &dyn Fn(&mut sharex_annotate::Annotation)| match group {
        Some(g) => e.modify_selected_coalesced(g, f),
        None => e.modify_selected(f),
    };
    let changes = match which {
        Popup::BorderColor => {
            e.options.set_border_color_for(tool, c);
            modify(e, &|a| a.stroke_color = c)
        }
        Popup::FillColor => {
            e.options.set_fill_color_for(tool, c);
            modify(e, &|a| a.fill_color = c)
        }
        Popup::ShadowColor => {
            e.options.shadow_color = c;
            modify(e, &|a| {
                if let Some(shadow) = &mut a.shadow {
                    shadow.color = c;
                }
            })
        }
        _ => {
            e.options.set_text_color_for(tool, c);
            modify(e, &|a| {
                if let Some(style) = a.text_style_mut() {
                    style.color = c;
                }
            })
        }
    };
    changes | Changes::SELECTION
}

/// Opens the color popup `which` with a picker on `color`. Changes apply live and undo as one step.
fn open_color_picker<H: ToolbarHost>(host: &mut H, which: Popup, color: Rgba8, window: &mut Window, cx: &mut Context<H>) {
    finish_color_picker(host, cx);
    let picker = cx.new(|cx| ColorPicker::new(color, window, cx));
    let group = picker.entity_id().as_u64();
    let subscription = cx.subscribe_in(&picker, window, move |host: &mut H, _, e: &ColorPickerEvent, window, cx| match *e {
        ColorPickerEvent::Changed(c) => {
            let changes = apply_color(host, which, c, Some(group));
            host.apply(changes, window, cx);
        }
        ColorPickerEvent::PickFromScreen => {
            host.set_popup(None, cx);
            finish_color_picker(host, cx);
            host.pick_screen_color(which, window, cx);
        }
    });
    *host.color_picker_mut() = Some(OpenColorPicker { which, picker, _subscription: subscription });
    host.set_popup(Some(which), cx);
}

/// Ends the picker of a color popup that was closed: the color it closed with becomes a recent color
/// (`ColorPickerPanel.OnHostPopupClosed`).
fn finish_color_picker<H: ToolbarHost>(host: &mut H, cx: &mut Context<H>) {
    let Some(open) = host.color_picker_mut().take() else { return };
    sharex_ui::color_picker::remember_picked(&open.picker, cx);
}

/// The picker of the open font family or font size popup, kept by the host while the popup is open.
pub struct OpenFontPicker {
    pub picker: FontPickerView,
    _subscription: Subscription,
}

pub enum FontPickerView {
    Family(Entity<FontFamilyPicker>),
    Size(Entity<FontSizePicker>),
}

impl FontPickerView {
    fn popup(&self) -> Popup {
        match self {
            FontPickerView::Family(_) => Popup::FontFamily,
            FontPickerView::Size(_) => Popup::FontSize,
        }
    }

    fn is_typing(&self, window: &Window, cx: &App) -> bool {
        match self {
            FontPickerView::Family(p) => p.read(cx).is_typing(window, cx),
            FontPickerView::Size(p) => p.read(cx).is_typing(window, cx),
        }
    }

    fn element(&self) -> AnyElement {
        match self {
            FontPickerView::Family(p) => p.clone().into_any_element(),
            FontPickerView::Size(p) => p.clone().into_any_element(),
        }
    }
}

/// Changes the text style of the tool and of the selected text, closing the popup it was picked in.
fn change_text_style<H: ToolbarHost>(host: &mut H, change: impl Fn(&mut TextStyle), window: &mut Window, cx: &mut Context<H>) {
    let tool = effective_tool(host.editor());
    let e = host.editor_mut();
    e.options.update_text_style_for(tool, &change);
    let changes = e.modify_selected(|a| {
        if let Some(style) = a.text_style_mut() {
            change(style);
        }
    });
    host.set_popup(None, cx);
    host.apply(changes | Changes::SELECTION, window, cx);
}

fn open_font_size_picker<H: ToolbarHost>(host: &mut H, size: f32, window: &mut Window, cx: &mut Context<H>) {
    let picker = cx.new(|cx| FontSizePicker::new(size, window, cx));
    let subscription = cx.subscribe_in(&picker, window, move |host: &mut H, _, e: &FontSizeEvent, window, cx| match e {
        FontSizeEvent::Selected(size) => change_text_style(host, |s| s.font_size = *size, window, cx),
        FontSizeEvent::Close => host.set_popup(None, cx),
    });
    *host.font_picker_mut() = Some(OpenFontPicker { picker: FontPickerView::Size(picker), _subscription: subscription });
    host.set_popup(Some(Popup::FontSize), cx);
}

fn open_font_picker<H: ToolbarHost>(host: &mut H, family: String, window: &mut Window, cx: &mut Context<H>) {
    let picker = cx.new(|cx| FontFamilyPicker::new(family, window, cx));
    let subscription = cx.subscribe_in(&picker, window, move |host: &mut H, _, e: &FontPickerEvent, window, cx| {
        match e {
            FontPickerEvent::Selected(family) => change_text_style(host, |s| s.font_family = family.clone(), window, cx),
            FontPickerEvent::Close => host.set_popup(None, cx),
        }
    });
    *host.font_picker_mut() = Some(OpenFontPicker { picker: FontPickerView::Family(picker), _subscription: subscription });
    host.set_popup(Some(Popup::FontFamily), cx);
}

/// Call at the start of the host's `render`: ends the color picker once its popup has closed, however it closed.
pub fn sync_color_picker<H: ToolbarHost>(host: &mut H, cx: &mut Context<H>) {
    if host.font_picker().is_some_and(|o| host.popup() != Some(o.picker.popup())) {
        *host.font_picker_mut() = None;
    }
    let closed = host.color_picker().is_some_and(|o| host.popup() != Some(o.which));
    if closed {
        finish_color_picker(host, cx);
    }
}

/// Whether the open color picker's hex field has the keyboard focus, so keys are not hotkeys.
pub fn is_typing_color<H: ToolbarHost>(host: &H, window: &Window, cx: &App) -> bool {
    host.color_picker().is_some_and(|o| o.picker.read(cx).is_typing(window, cx)) || host.font_picker().is_some_and(|o| o.picker.is_typing(window, cx))
}

/// The click of a button that opens and closes `popup`.
fn toggles<H: ToolbarHost>(popup: Popup) -> impl Fn(&mut H, &gpui::ClickEvent, &mut Window, &mut Context<H>) {
    move |host, _, _, cx| host.toggle_popup(popup, cx)
}

/// The tool options at the end of the main toolbar ([`crate::compact_toolbar`]).
pub struct InlineOptions {
    /// Gets the width of the toolbar's own items.
    pub items_width: std::rc::Rc<std::cell::Cell<f32>>,
    /// The options don't fit: a button opens them in a popup, which is open or not.
    pub overflow: Option<bool>,
}

/// The main toolbar row. `leading` is extra content before the tools (Region Capture's drag handle and
/// region tool). With `inline` the tool options are part of it.
pub fn main_toolbar<H: ToolbarHost>(host: &H, leading: Option<AnyElement>, show_file_menu: bool, inline: Option<InlineOptions>, window: &mut Window, cx: &mut Context<H>) -> impl IntoElement + use<H> {
    let theme = Theme::get(cx).clone();
    let p = &theme.palette;
    let m = host.toolbar_metrics();
    METRICS.with(|c| c.set(m));
    let mut row = div().flex().flex_row().gap(px(m.gap())).items_stretch();
    if let Some(l) = leading {
        row = row.child(l);
    }

    let items: Vec<_> = host.toolbar_layout().visible().cloned().collect();
    for (index, item) in items.into_iter().enumerate() {
        if item.kind == ItemKind::Builtin(ToolbarItem::File) && !show_file_menu {
            continue;
        }
        if item.shows_group_separator() {
            // The group's extra spacer width is split around the line; a blank spacer keeps only the space.
            let (left, right) = item.spacer_margin();
            let mut line = v_separator(p);
            if !item.show_spacer_line {
                line = line.opacity(0.0);
            }
            // The compact toolbar's separators have a 2,3 margin.
            let (mh, mv) = if m.compact { (m.s(2.0), m.s(3.0)) } else { (0.0, 0.0) };
            row = row.child(
                div().flex().flex_none().self_stretch().ml(px(m.s(left as f32) + mh)).mr(px(m.s(right as f32) + mh)).py(px(mv)).child(line),
            );
        }
        match item.kind {
            ItemKind::Builtin(ToolbarItem::File) => {
                let open = host.popup() == Some(Popup::FileMenu);
                let entity = cx.entity();
                let mut wrapper = div().relative().child(
                    // Like the other dropdowns: the chevron turns up, and no hover or tooltip while the menu is open.
                    sharex_ui::a11y::name(button_frame_with("file-menu", p, false, false, !open), tr(s::ToolbarCustomizationItemViewModel_File))
                        .h(px(m.button()))
                        .min_w(px(m.s(if m.compact { 40.0 } else { 54.0 })))
                        .px(px(m.s(if m.compact { 4.0 } else { 6.0 })))
                        .when(m.compact, |d| d.rounded(px(m.s(2.0))))
                        .flex()
                        .items_center()
                        .child(icon(item.icon, m.s(if m.compact { 16.0 } else { 24.0 }), p.text))
                        .child(div().flex_1())
                        .child(icon(if open { sharex_icons::app::CHEVRON_UP } else { sharex_icons::app::CHEVRON_DOWN }, 10.0, p.text_secondary))
                        .when(!open, |d| d.tooltip(tooltip(item.tooltip())))
                        .on_click(cx.listener(toggles::<H>(Popup::FileMenu))),
                );
                if open {
                    let entries = host.file_menu(cx);
                    // Under the button; the menu is a layer of its own that keeps itself on the screen, past the
                    // window's edge where it can ([`Menu`]), as C#'s popup does.
                    wrapper = wrapper.child(div().absolute().top(px(m.button() + 4.0)).left_0().child(
                        Menu::new("file-menu-popup", entries, MenuStyle::Flyout).uniform_padding().on_dismiss(move |_, cx| {
                            entity.update(cx, |h, cx| h.set_popup(None, cx));
                        }),
                    ));
                }
                row = row.child(wrapper);
            }
            kind => {
                let active = host.is_item_active(kind);
                let mut button = m.icon_button(IconButton::new(SharedString::from(format!("tool-{index}")), item.icon)).active(active);
                // No tooltip over the favorites menu, as the other dropdowns hide theirs while open.
                let menu_open = kind == ItemKind::Builtin(ToolbarItem::ImageEffects) && host.popup() == Some(Popup::FavoriteEffects);
                if !menu_open {
                    button = button.tooltip(item.tooltip());
                }
                let button = button.on_click(cx.listener(move |host: &mut H, _, window, cx| host.execute_item(kind, window, cx)));
                if kind == ItemKind::Builtin(ToolbarItem::ImageEffects) {
                    // A right click opens the favorite effects under the button (`FavoriteEffectsMenuRequested`).
                    let mut wrapper = div().relative().child(button).on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(|host: &mut H, _, _, cx| {
                            cx.stop_propagation();
                            if !host.favorite_effects_menu(cx).is_empty() {
                                host.set_popup(Some(Popup::FavoriteEffects), cx);
                            }
                        }),
                    );
                    if host.popup() == Some(Popup::FavoriteEffects) {
                        let entity = cx.entity();
                        let entries = host.favorite_effects_menu(cx);
                        // `PlacementMode.BottomEdgeAlignedLeft`: the menu's top on the button's bottom edge, past the
                        // window's edge where it doesn't fit in it ([`Menu`]).
                        wrapper = wrapper.child(div().absolute().top(px(m.button())).left_0().child(
                            Menu::new("favorite-effects-menu", entries, MenuStyle::Context).uniform_padding().on_dismiss(move |_, cx| {
                                entity.update(cx, |h, cx| h.set_popup(None, cx));
                            }),
                        ));
                    }
                    row = row.child(wrapper);
                } else {
                    row = row.child(button);
                }
            }
        }
    }

    // `Border#MainToolbarBorder`: Background.Toolbar, 1px border, corner radius 0,0,4,4, padding 4; at most as wide as
    // the window, its row scrolling sideways past that ([`scrolling_row`]).
    let radius = px(m.radius());
    let max_width = window.viewport_size().width;
    let mut overflow = None;
    if let Some(inline) = inline {
        let measured = inline.items_width;
        let items = row.on_children_prepainted(move |children, window, _| {
            let width = children.iter().copied().reduce(|a, b| a.union(&b)).map_or(0.0, |b| f32::from(b.size.width));
            if measured.replace(width) != width {
                // Whether the options fit is found out again with it.
                window.on_next_frame(|window, _| window.refresh());
            }
        });
        row = div().flex().flex_row().gap(px(m.gap())).items_stretch().child(items);
        let separator = || div().flex().flex_none().self_stretch().mx(px(m.s(2.0))).py(px(m.s(3.0))).child(v_separator(p));
        if let Some(options) = options_row(host, false, window, cx) {
            match inline.overflow {
                None => row = row.child(separator()).child(options),
                Some(open) => {
                    let tool = tools::item_for_tool(effective_tool(host.editor()));
                    let button = DropdownButton::new("tool-options-overflow", icon(tool.icon, m.icon(), p.accent_icon))
                        .toolbar_size(0.0)
                        .min_width(m.s(40.0))
                        .chevron_margin(4.0, 0.0)
                        .open(open)
                        .tooltip(tr(tool.name))
                        .on_click(cx.listener(|host: &mut H, _, _, cx| host.toggle_tool_options(cx)));
                    // Beside the scrolling row, so it stays in view when that scrolls.
                    overflow = Some(div().flex().flex_none().gap(px(m.gap())).child(separator()).child(button));
                }
            }
        }
    }
    let row = scrolling_row("main-toolbar-row", row, window, cx);
    div()
        .id("main-toolbar")
        .flex()
        .max_w(max_width)
        .occlude()
        .bg(hsla(p.background_toolbar))
        .border_1()
        .border_color(hsla(p.border))
        .rounded_bl(radius)
        .rounded_br(radius)
        .when(m.all_corners, |d| d.rounded_tl(radius).rounded_tr(radius))
        .p(px(m.padding()))
        .child(div().min_w_0().child(row))
        .children(overflow)
}

/// A toolbar's `row` in its sideways `ScrollViewer` (`HorizontalScrollBarVisibility="Auto"`, the vertical bar
/// disabled), as both C# toolbars hold theirs: in a toolbar narrower than its row (a window narrower than the toolbar),
/// the row starts at its left end and scrolls, with Fluent's horizontal bar over its bottom edge, where it was centred
/// and cut off at both ends (#1663). The toolbar's popups are deferred, so the viewer doesn't clip them.
pub(crate) fn scrolling_row(id: &'static str, row: gpui::Div, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
    let scroll = sharex_ui::focus::keyed_scroll(id, window, cx);
    div()
        .id(id)
        .flex()
        .overflow_x_scroll()
        .track_scroll(&scroll)
        .restrict_scroll_to_axis()
        .child(row.flex_none())
        .child(sharex_ui::scroll_bar::horizontal(&scroll))
}

fn tooltip(text: String) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView {
    let text = SharedString::from(text);
    move |window, cx| sharex_ui::tooltip::Tooltip::view(text.clone(), window, cx)
}

thread_local! {
    /// The cursor type list's scroll position, while its popup is open (the toolbar has no window to keep it in).
    static CURSOR_TYPE_SCROLL: gpui::ScrollHandle = gpui::ScrollHandle::new();
}

/// The tool options row, or `None` when the tool has no options.
pub fn options_toolbar<H: ToolbarHost>(host: &H, window: &mut Window, cx: &mut Context<H>) -> Option<impl IntoElement + use<H>> {
    let row = options_row(host, true, window, cx)?;
    let viewport = window.viewport_size();
    let p = Theme::get(cx).palette.clone();
    let m = host.toolbar_metrics();
    // `Border#ToolOptionsBorder`: attached under the main toolbar (margin -1 top), border 1,0,1,1, radius 0,0,4,4,
    // padding 4,0,4,4; at most as wide as the window, its row scrolling sideways past that ([`scrolling_row`]).
    let row = scrolling_row("tool-options-row", row, window, cx);
    Some(
        div()
            .id("tool-options")
            .max_w(viewport.width)
            .occlude()
            .mt(px(-1.0))
            .bg(hsla(p.background_toolbar))
            .border_l_1()
            .border_r_1()
            .border_b_1()
            .border_color(hsla(p.border))
            .rounded_bl(px(m.radius()))
            .rounded_br(px(m.radius()))
            .pl(px(m.padding()))
            .pr(px(m.padding()))
            .pb(px(m.padding()))
            .child(row),
    )
}

/// The controls of the tool options, or `None` when the tool has none. `indicator` puts the active tool's icon before
/// them.
pub(crate) fn options_row<H: ToolbarHost>(host: &H, indicator: bool, window: &mut Window, cx: &mut Context<H>) -> Option<gpui::Div> {
    let viewport = window.viewport_size();
    let theme = Theme::get(cx).clone();
    let p = theme.palette;
    let editor = host.editor();
    let tool = effective_tool(editor);
    let vis = ToolOptionVisibility::for_tool(tool);
    if !vis.any() {
        return None;
    }
    let o = &editor.options;
    let selected = shown_annotation(editor);
    // The selected annotation's own text style, so the controls show and change what it has.
    let text_style = selected.and_then(|a| a.text_style()).cloned().unwrap_or_else(|| o.text_style_for(tool));
    let popup = host.popup();
    let m = host.toolbar_metrics();
    METRICS.with(|c| c.set(m));

    let mut row = div().flex().flex_row().gap(px(m.gap())).items_center();

    // `Border.option-indicator`: the active tool's icon in the accent color.
    if indicator {
        row = row.child(
            div()
                .id("option-indicator")
                .size(px(m.button()))
                .flex()
                .items_center()
                .justify_center()
                .tooltip(tooltip(tr(tools::item_for_tool(tool).name).to_string()))
                .child(icon(tools::item_for_tool(tool).icon, m.s(if m.compact { 16.0 } else { 24.0 }), p.accent_icon)),
        );
    }

    if vis.strength
        && let Some((value, max)) = o.strength_for(tool)
    {
        let value = selected.and_then(effect_strength).unwrap_or(value);
        row = row.child(strength_slider("strength", value, 1.0, max, tr(s::AnnotationToolbar_Effectstrength), &p, cx, set_effect_strength::<H>));
    }

    if vis.border_color {
        let color = selected.map(|a| a.stroke_color).unwrap_or_else(|| o.border_color_for(tool));
        row = row.child(color_dropdown(Popup::BorderColor, "border-color", color, true, false, popup, picker_for(host, Popup::BorderColor), tr(s::AnnotationToolbar_Bordercolor), viewport, &p, cx));
    }
    if vis.fill_color {
        let color = selected.map(|a| a.fill_color).unwrap_or_else(|| o.fill_color_for(tool));
        row = row.child(color_dropdown(Popup::FillColor, "fill-color", color, false, false, popup, picker_for(host, Popup::FillColor), tr(s::AnnotationToolbar_Fillcolor), viewport, &p, cx));
    }
    if vis.text_color {
        let color = selected.and_then(|a| a.text_style()).map(|s| s.color).unwrap_or_else(|| o.text_color_for(tool));
        row = row.child(color_dropdown(Popup::TextColor, "text-color", color, false, true, popup, picker_for(host, Popup::TextColor), tr(s::AnnotationToolbar_Textcolor), viewport, &p, cx));
    }
    if vis.thickness {
        let width = selected.map(|a| a.stroke_width as i32).unwrap_or_else(|| o.thickness_for(tool));
        row = row.child(width_dropdown(width, popup == Some(Popup::Width), viewport, &p, cx));
    }
    if vis.border_style {
        let style = selected.and_then(border_style_of).unwrap_or_else(|| o.border_style_for(tool));
        row = row.child(border_style_dropdown(style, popup == Some(Popup::BorderStyle), viewport, &p, cx));
    }
    if vis.corner_radius {
        let radius = selected
            .and_then(|a| match a.kind {
                Kind::Rectangle { corner_radius, .. } | Kind::SpeechBalloon { corner_radius, .. } => Some(corner_radius as i32),
                _ => None,
            })
            .unwrap_or(o.corner_radius);
        row = row.child(corner_radius_dropdown(radius, popup == Some(Popup::CornerRadius), viewport, &p, cx));
    }
    if vis.font_family {
        // `FontFamilyPickerDropdown`: the family name in its own font, 12px; MinWidth 180, MaxWidth 240.
        let family = text_style.font_family.clone();
        let open = popup == Some(Popup::FontFamily);
        let current = family.clone();
        let mut wrapper = div().relative().child(
            DropdownButton::new(
                "font-family",
                div()
                    .text_size(px(12.0))
                    .text_color(hsla(p.text_secondary))
                    .when(sharex_render::text::family_draws_own_name(&family), |d| {
                        d.font_family(SharedString::from(family.clone()))
                    })
                    .mr(px(6.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(family),
            )
            .toolbar_size(180.0)
            .open(open)
            .tooltip(tr(s::AnnotationToolbar_Fontfamily))
            .on_click(cx.listener(move |host: &mut H, _, window, cx| {
                if host.popup() == Some(Popup::FontFamily) {
                    host.set_popup(None, cx);
                } else {
                    open_font_picker(host, current.clone(), window, cx);
                }
            })),
        );
        if let (true, Some(picker)) = (open, host.font_picker().map(|o| o.picker.element())) {
            wrapper = wrapper.child(popup_panel(picker, viewport, &p, cx));
        }
        row = row.child(wrapper);
    }
    if vis.text_alignment {
        let align = text_style.alignment;
        let icon_key = alignment_icon(align);
        let mut wrapper = div().relative().child(
            DropdownButton::new("text-align", div().mr(px(8.0)).child(icon(icon_key, 18.0, p.text)))
                .toolbar_size(58.0)
                .open(popup == Some(Popup::TextAlignment))
                .tooltip(tr(s::AnnotationToolbar_Horizontalalignment))
                .on_click(cx.listener(toggles::<H>(Popup::TextAlignment))),
        );
        if popup == Some(Popup::TextAlignment) {
            // `TextHorizontalAlignmentPickerDropdown`: a list of the icon (16) and the name (14).
            let mut list = div().flex().flex_col();
            for (i, option) in [TextAlignment::Left, TextAlignment::Center, TextAlignment::Right].into_iter().enumerate() {
                list = list.child(
                    picker_row(("align-option", i), alignment_name(option), 132.0, option == align, &p)
                        .child(div().mr(px(8.0)).child(icon(alignment_icon(option), 16.0, p.text)))
                        .child(div().text_size(px(14.0)).text_color(hsla(p.text)).child(alignment_name(option)))
                        .on_click(cx.listener(move |host: &mut H, _, window, cx| change_text_style(host, |s| s.alignment = option, window, cx))),
                );
            }
            wrapper = wrapper.child(popup_panel(list, viewport, &p, cx));
        }
        row = row.child(wrapper);
    }
    if vis.arrow_style {
        let style = selected
            .and_then(|a| match a.kind {
                Kind::Arrow { style, .. } => Some(style),
                _ => None,
            })
            .unwrap_or(o.arrow_style);
        row = row.child(arrow_style_dropdown(style, popup == Some(Popup::ArrowStyle), viewport, &p, cx));
    }
    if vis.cursor_type {
        // `CursorTypePickerDropdown`: the name (12px, secondary) and a 24px preview; options are 32px tall rows with the
        // name (14px) and the preview.
        let current = o.cursor_type;
        let preview = |t: CursorType| {
            let image = crate::cursors::preview(t, 28);
            div().size(px(24.0)).flex_none().children(image.map(|img| {
                gpui::canvas(|_, _, _| (), move |bounds, _, window, _| {
                    let _ = window.paint_image(bounds, bounds, gpui::Corners::default(), img, 0, false);
                })
                .size_full()
            }))
        };
        let mut wrapper = div().relative().child(
            DropdownButton::new(
                "cursor-type",
                div().flex().items_center().child(div().text_size(px(12.0)).text_color(hsla(p.text_secondary)).mr(px(6.0)).child(crate::cursors::display_name(current))).child(div().mx(px(8.0)).child(preview(current))),
            )
            .toolbar_size(90.0)
            .open(popup == Some(Popup::CursorType))
            .tooltip(tr(s::AnnotationToolbar_Cursortype))
            .on_click(cx.listener(toggles::<H>(Popup::CursorType))),
        );
        if popup == Some(Popup::CursorType) {
            // C# lists the cursors in a plain `ItemsControl`; here the list scrolls once it is 420px tall, with the
            // wheel's 50px step and no bar.
            let scroll = CURSOR_TYPE_SCROLL.with(Clone::clone);
            let mut list = div().id("cursor-type-list").flex().flex_col().max_h(px(420.0)).overflow_y_scroll().track_scroll(&scroll).wheel_step(&scroll);
            for (i, t) in CursorType::ALL.into_iter().enumerate() {
                let name = crate::cursors::display_name(t);
                list = list.child(
                    picker_button(("cursor-type-option", i), name, 136.0, 32.0, t == current, &p)
                        .min_w(px(136.0))
                        .flex_none()
                        .w_full()
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .tooltip(tooltip(name.to_string()))
                        .child(div().flex_1().text_size(px(14.0)).text_color(hsla(if t == current { p.accent_foreground } else { p.text })).child(name))
                        .child(div().ml(px(8.0)).child(preview(t)))
                        .on_click(cx.listener(move |host: &mut H, _, window, cx| {
                            // The selected cursor takes the new image (`ApplySelectedCursorType`).
                            let e = host.editor_mut();
                            e.options.cursor_type = t;
                            let image = e.cursor_image(t);
                            let changes = e.modify_selected(|a| {
                                if a.tool == EditorTool::Cursor
                                    && let (Kind::Image { image: current, .. }, Some(new)) = (&mut a.kind, image.clone())
                                {
                                    let (w, h) = (new.width() as f32, new.height() as f32);
                                    *current = sharex_annotate::SharedImage::new(new);
                                    a.end = sharex_annotate::Point::new(a.start.x + w, a.start.y + h);
                                }
                            });
                            host.set_popup(None, cx);
                            host.apply(changes | Changes::SELECTION, window, cx);
                        })),
                );
            }
            wrapper = wrapper.child(popup_panel(list, viewport, &p, cx));
        }
        row = row.child(wrapper);
    }
    if vis.font_size {
        let size = text_style.font_size;
        let open = popup == Some(Popup::FontSize);
        let mut wrapper = div().relative().child(
            DropdownButton::new("font-size", div().text_size(px(12.0)).text_color(hsla(p.text_secondary)).mr(px(6.0)).child(format!("{size} pt")))
                .toolbar_size(70.0)
                .open(open)
                .tooltip(tr(s::AnnotationToolbar_Fontsize))
                .on_click(cx.listener(move |host: &mut H, _, window, cx| {
                    if host.popup() == Some(Popup::FontSize) {
                        host.set_popup(None, cx);
                    } else {
                        open_font_size_picker(host, size, window, cx);
                    }
                })),
        );
        if let (true, Some(picker)) = (open, host.font_picker().map(|o| o.picker.element())) {
            wrapper = wrapper.child(popup_panel(picker, viewport, &p, cx));
        }
        row = row.child(wrapper);
    }
    if vis.text_style {
        let bold = text_style.bold;
        row = row.child(
            metrics().icon_button(IconButton::new("text-bold", sharex_icons::app::BOLD))
                .active(bold)
                .tooltip(tr(s::AnnotationToolbar_Togglebold))
                .on_click(cx.listener(move |host: &mut H, _, window, cx| change_text_style(host, |s| s.bold = !bold, window, cx))),
        );
    }
    if vis.text_style && tool != EditorTool::Step {
        let italic = text_style.italic;
        row = row.child(
            metrics().icon_button(IconButton::new("text-italic", sharex_icons::app::ITALIC))
                .active(italic)
                .tooltip(tr(s::AnnotationToolbar_Toggleitalic))
                .on_click(cx.listener(move |host: &mut H, _, window, cx| change_text_style(host, |s| s.italic = !italic, window, cx))),
        );
    }
    if vis.step_type {
        // `StepTypePickerDropdown`: the preview text ("1, 2, 3 ..."), and a list of 118px wide, 32px tall options.
        let current = o.step_type;
        let mut wrapper = div().relative().child(
            DropdownButton::new("step-type", div().mr(px(8.0)).text_size(px(12.0)).text_color(hsla(p.text)).child(current.preview_text()))
                .toolbar_size(90.0)
                .open(popup == Some(Popup::StepType))
                .tooltip(tr(s::AnnotationToolbar_Steptype))
                .on_click(cx.listener(toggles::<H>(Popup::StepType))),
        );
        if popup == Some(Popup::StepType) {
            let mut list = div().flex().flex_col();
            for (i, t) in StepType::ALL.into_iter().enumerate() {
                list = list.child(
                    picker_button(("step-type-option", i), t.preview_text(), 118.0, 32.0, t == current, &p)
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .text_size(px(12.0))
                        .text_color(hsla(if t == current { p.accent_foreground } else { p.text }))
                        .child(t.preview_text())
                        .on_click(cx.listener(move |host: &mut H, _, window, cx| {
                            let changes = host.editor_mut().set_step_type(t);
                            host.set_popup(None, cx);
                            host.apply(changes | Changes::SELECTION, window, cx);
                        })),
                );
            }
            wrapper = wrapper.child(popup_panel(list, viewport, &p, cx));
        }
        row = row.child(wrapper);
    }
    if vis.step_start {
        // `NumberPickerDropdown`: the starting number of the next steps, 1 to 10.
        let current = editor.step_start_number;
        let mut wrapper = div().relative().child(
            DropdownButton::new(
                "step-start",
                div().flex().gap(px(4.0)).mr(px(8.0)).text_size(px(12.0)).child(div().text_color(hsla(p.text)).child(current.to_string())).child(div().text_color(hsla(p.text_secondary)).child("...")),
            )
            .toolbar_size(60.0)
            .open(popup == Some(Popup::StepStart))
            .tooltip(tr(s::AnnotationToolbar_Startingnumber))
            .on_click(cx.listener(toggles::<H>(Popup::StepStart))),
        );
        if popup == Some(Popup::StepStart) {
            let mut list = div().flex().flex_col();
            for n in 1..=10 {
                list = list.child(
                    picker_button(("step-start-option", n as usize), n.to_string(), 50.0, 32.0, n == current, &p)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.0))
                        .text_color(hsla(if n == current { p.accent_foreground } else { p.text }))
                        .child(n.to_string())
                        .on_click(cx.listener(move |host: &mut H, _, window, cx| {
                            host.editor_mut().set_step_start_number(n);
                            host.set_popup(None, cx);
                            host.apply(Changes::SELECTION, window, cx);
                        })),
                );
            }
            wrapper = wrapper.child(popup_panel(list, viewport, &p, cx));
        }
        row = row.child(wrapper);
    }
    if vis.spotlight_blur {
        let blur = selected
            .and_then(|a| match a.kind {
                Kind::Spotlight { blur, .. } => Some(blur),
                _ => None,
            })
            .unwrap_or(o.spotlight_blur);
        let m = metrics();
        row = row
            .child(
                div()
                    .id("spotlight-blur-indicator")
                    .size(px(m.button()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(tooltip(tr(s::AnnotationToolbar_Bluramount).to_string()))
                    .child(icon(sharex_icons::image_editor::BLUR, m.s(if m.compact { 16.0 } else { 24.0 }), p.text_secondary)),
            )
            .child(strength_slider("spotlight-blur", blur, 0.0, 200.0, tr(s::AnnotationToolbar_Bluramount), &p, cx, set_spotlight_blur::<H>));
    }
    if vis.effect_ellipse {
        let on = selected
            .and_then(|a| match a.kind {
                Kind::Magnify { ellipse, .. } | Kind::Spotlight { ellipse, .. } => Some(ellipse),
                _ => None,
            })
            .unwrap_or_else(|| o.effect_ellipse_for(tool));
        row = row.child(
            metrics().icon_button(IconButton::new("effect-ellipse", sharex_icons::image_editor::ELLIPSE))
                .active(on)
                .tooltip(tr(s::AnnotationToolbar_Toggleellipseshape))
                .on_click(cx.listener(move |host: &mut H, _, window, cx| {
                    let tool = effective_tool(host.editor());
                    let e = host.editor_mut();
                    match tool {
                        EditorTool::Magnify => e.options.magnifier_ellipse = !on,
                        EditorTool::Spotlight => e.options.spotlight_ellipse = !on,
                        _ => {}
                    }
                    let changes = e.modify_selected(|a| match &mut a.kind {
                        Kind::Magnify { ellipse, .. } | Kind::Spotlight { ellipse, .. } => *ellipse = !on,
                        _ => {}
                    });
                    host.apply(changes | Changes::SELECTION, window, cx);
                })),
        );
    }
    if vis.arrow_rounded_corners {
        let on = selected
            .and_then(|a| match a.kind {
                Kind::Arrow { rounded_corners, .. } => Some(rounded_corners),
                _ => None,
            })
            .unwrap_or(o.arrow_rounded_corners);
        row = row.child(
            metrics().icon_button(IconButton::new("arrow-rounded", sharex_icons::image_effect::ROUNDED_CORNER))
                .active(on)
                .tooltip(tr(s::AnnotationToolbar_Roundedcorners))
                .on_click(cx.listener(move |host: &mut H, _, window, cx| {
                    let e = host.editor_mut();
                    e.options.arrow_rounded_corners = !on;
                    let changes = e.modify_selected(|a| {
                        if let Kind::Arrow { rounded_corners, .. } = &mut a.kind {
                            *rounded_corners = !on;
                        }
                    });
                    host.apply(changes | Changes::SELECTION, window, cx);
                })),
        );
    }
    if vis.freehand_arrow {
        let on = o.freehand_arrow;
        row = row.child(
            metrics().icon_button(IconButton::new("freehand-arrow", sharex_icons::image_editor::ARROW))
                .active(on)
                .tooltip(tr(s::AnnotationToolbar_Freehandarrow))
                .on_click(cx.listener(move |host: &mut H, _, window, cx| {
                    host.editor_mut().options.freehand_arrow = !on;
                    host.apply(Changes::SELECTION, window, cx);
                })),
        );
    }
    // The tail toggle is shared by steps and speech balloons, each remembering its own (`OnSpeechBalloonTailChanged`).
    if vis.speech_balloon_tail {
        let on = selected
            .and_then(|a| match a.kind {
                Kind::Step { tail_enabled, .. } | Kind::SpeechBalloon { tail_enabled, .. } => Some(tail_enabled),
                _ => None,
            })
            .unwrap_or(if tool == EditorTool::SpeechBalloon { o.speech_balloon_tail } else { o.step_tail });
        row = row.child(
            metrics().icon_button(IconButton::new("tail", sharex_icons::app::MESSAGE_CHECK))
                .active(on)
                .tooltip(tr(s::AnnotationToolbar_Toggletail))
                .on_click(cx.listener(move |host: &mut H, _, window, cx| {
                    let e = host.editor_mut();
                    if tool == EditorTool::SpeechBalloon {
                        e.options.speech_balloon_tail = !on;
                    } else {
                        e.options.step_tail = !on;
                    }
                    let changes = e.modify_selected(|a| match &mut a.kind {
                        Kind::Step { tail_enabled, .. } | Kind::SpeechBalloon { tail_enabled, .. } => *tail_enabled = !on,
                        _ => {}
                    });
                    host.apply(changes | Changes::SELECTION, window, cx);
                })),
        );
    }
    if vis.shadow {
        let on = selected.map(|a| a.shadow.is_some()).unwrap_or(o.shadow);
        let entity = cx.entity();
        let mut wrapper = div().relative().child(
            metrics().icon_button(IconButton::new("shadow", sharex_icons::app::THEME))
                .active(on)
                .tooltip(tr(s::AnnotationToolbar_ToggleshadowShadowoptionsRightclick))
                .on_click(cx.listener(move |host: &mut H, _, window, cx| {
                    let e = host.editor_mut();
                    e.options.shadow = !on;
                    let settings = e.options.shadow_settings();
                    let changes = e.modify_selected(|a| a.shadow = (!on).then_some(settings));
                    host.apply(changes | Changes::SELECTION, window, cx);
                }))
                .on_right_click(move |_, cx| {
                    // While the options are open, the dismiss layer under them takes the press instead.
                    entity.update(cx, |host, cx| {
                        let next = if matches!(host.popup(), Some(Popup::Shadow | Popup::ShadowColor)) { None } else { Some(Popup::Shadow) };
                        host.set_popup(next, cx);
                    })
                }),
        );
        if matches!(popup, Some(Popup::Shadow | Popup::ShadowColor)) {
            wrapper = wrapper.child(shadow_options(host, viewport, &p, cx));
        }
        row = row.child(wrapper);
    }
    Some(row)
}

/// The selected annotation the options row shows and changes, or `None` when it shows the tool's own options.
fn shown_annotation(editor: &Editor) -> Option<&sharex_annotate::Annotation> {
    editor.selected().filter(|a| editor.tool == EditorTool::Select || a.tool == editor.tool)
}

/// The tool whose options show: the selected annotation's when the Select tool is active.
pub fn effective_tool(editor: &Editor) -> EditorTool {
    if editor.tool == EditorTool::Select
        && let Some(a) = editor.selected()
    {
        return a.tool;
    }
    editor.tool
}

fn effect_strength(a: &sharex_annotate::Annotation) -> Option<f32> {
    match a.kind {
        Kind::Blur { amount, .. } | Kind::Pixelate { amount, .. } => Some(amount),
        Kind::Magnify { zoom, .. } => Some(zoom),
        Kind::Spotlight { darken_opacity, .. } => Some(darken_opacity as f32 / 255.0 * 100.0),
        _ => None,
    }
}

fn border_style_of(a: &sharex_annotate::Annotation) -> Option<BorderStyle> {
    match a.kind {
        Kind::Rectangle { border_style, .. }
        | Kind::Ellipse { border_style }
        | Kind::Line { border_style, .. }
        | Kind::Freehand { border_style, .. }
        | Kind::Magnify { border_style, .. } => Some(border_style),
        _ => None,
    }
}

/// A popup panel below a dropdown, centered on it (`Placement="Bottom"`, `VerticalOffset="4"`), in the
/// `Border.popup-border popup-surface` style: Control.Background, 1px border, radius 4, padding 8, fading in while it
/// slides down 8px over 0.18 s.
///
/// A press outside only closes it (`IsLightDismissEnabled`, no pass-through): the dismiss layer under it takes the press.
fn popup_panel<H: ToolbarHost>(content: impl IntoElement, viewport: Viewport, p: &sharex_theme::Palette, cx: &mut Context<H>) -> impl IntoElement {
    popup_anchor().child(close_layer("popup-dismiss", viewport, cx)).child(popup_surface(content, p))
}

/// The box a dropdown's popup and dismiss layer hang from: laid over the top of the dropdown's wrapper, so the popup's
/// `top` counts from the button's top edge. A plain `div` there is a block below the button and pushed the popup down
/// by the button's height.
fn popup_anchor() -> gpui::Div {
    div().absolute().top_0().left_0().right_0()
}

/// The window's size, for the dismiss layer under a popup.
type Viewport = gpui::Size<gpui::Pixels>;

/// The dismiss layer under an open toolbar popup ([`sharex_ui::dismiss::window_layer`]): a press anywhere else only
/// closes the popup, as the C# drop-downs' light dismiss does.
fn close_layer<H: ToolbarHost>(id: &'static str, viewport: Viewport, cx: &mut Context<H>) -> gpui::AnyElement {
    let entity = cx.entity().downgrade();
    sharex_ui::dismiss::window_layer(id, sharex_ui::dismiss::Kind::Popup, 1, viewport, move |_, cx| {
        let _ = entity.update(cx, |h, cx| h.set_popup(None, cx));
    })
}

fn popup_surface(content: impl IntoElement, p: &sharex_theme::Palette) -> gpui::Div {
    let content = div()
        .id("popup")
        .occlude()
        .bg(hsla(p.control_background))
        .border_1()
        .border_color(hsla(p.border))
        .rounded(px(4.0))
        .p(px(8.0))
        // No shadow, here or in the other pickers' popups: `Border.popup-surface.open` declares
        // `0 14 28 -14 #66000000`, but C# draws it inside the `Popup`'s own window, which is sized to the border, so none
        // of it shows (measured on Windows, #1751).
        .child(content);
    under_button("popup-open", content)
}

/// `content` centred 4px below the button (`Placement="Bottom"`), which Region Capture draws smaller or larger, fading
/// in while it slides down 8px over 0.18 s.
fn under_button(animation: &'static str, content: impl IntoElement) -> gpui::Div {
    let content = div()
        .relative()
        .child(content)
        .with_animation(animation, gpui::Animation::new(std::time::Duration::from_millis(180)).with_easing(gpui::ease_out_quint()), |d, t| d.top(px(-8.0 + 8.0 * t)).opacity(t));
    Hanging::below(metrics().button(), Align::Center).place(content, |placed| popup(placed).with_priority(1))
}

#[allow(clippy::too_many_arguments)]
fn color_dropdown<H: ToolbarHost>(
    which: Popup,
    id: &'static str,
    color: Rgba8,
    hole: bool,
    text_label: bool,
    popup: Option<Popup>,
    picker: Option<Entity<ColorPicker>>,
    tip: &'static str,
    viewport: Viewport,
    p: &sharex_theme::Palette,
    cx: &mut Context<H>,
) -> impl IntoElement {
    let mut swatch = color_swatch(color, 24.0, 4.0, hole, p);
    if text_label {
        // `UpdateIconForeground`: dark gray on light colors (and on mostly transparent ones, which show the
        // checkerboard), light gray on dark ones.
        let light = color.a < 128 || 0.299 * color.r as f32 + 0.587 * color.g as f32 + 0.114 * color.b as f32 > 128.0;
        let fg = if light { Rgba8::rgb(0x4E4E4E) } else { Rgba8::rgb(0xDEE0E1) };
        swatch = swatch.child(
            div().absolute().inset_0().flex().items_center().justify_center().text_size(px(14.0)).font_weight(gpui::FontWeight::BOLD).text_color(hsla(fg)).child("A"),
        );
    }
    let open = popup == Some(which);
    let mut wrapper = div().relative().child(
        DropdownButton::new(id, div().mr(px(6.0)).child(swatch))
            .toolbar_size(60.0)
            .open(open)
            .tooltip(tip)
            .on_click(cx.listener(move |host: &mut H, _, window, cx| {
                if host.popup() == Some(which) {
                    host.set_popup(None, cx);
                } else {
                    open_color_picker(host, which, color, window, cx);
                }
            })),
    );
    if let (true, Some(picker)) = (open, picker) {
        wrapper = wrapper.child(popup_panel(picker, viewport, p, cx));
    }
    wrapper
}

fn width_dropdown<H: ToolbarHost>(width: i32, open: bool, viewport: Viewport, p: &sharex_theme::Palette, cx: &mut Context<H>) -> impl IntoElement {
    let dot = |w: i32, color: Rgba8| {
        div()
            .size(px(24.0))
            .flex()
            .items_center()
            .justify_center()
            .child(div().size(px(w.clamp(1, 24) as f32)).rounded_full().bg(hsla(color)))
    };
    let mut wrapper = div().relative().child(
        DropdownButton::new("width", div().mr(px(6.0)).child(dot(width, p.text_secondary)))
            .toolbar_size(60.0)
            .open(open)
            .tooltip(tr(s::AnnotationToolbar_Thickness))
            .on_click(cx.listener(toggles::<H>(Popup::Width))),
    );
    if open {
        let mut grid = div().flex().flex_wrap().w(px(5.0 * 32.0));
        for w in [2, 4, 6, 8, 10, 12, 14, 16, 18, 20] {
            grid = grid.child(
                picker_button(("width-option", w as usize), format!("{w} px"), 32.0, 32.0, w == width, p)
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(tooltip(format!("{w} px")))
                    .child(dot(w, p.text_secondary))
                    .on_click(cx.listener(move |host: &mut H, _, window, cx| {
                        let tool = effective_tool(host.editor());
                        let e = host.editor_mut();
                        e.options.set_thickness_for(tool, w);
                        let changes = e.modify_selected(|a| a.stroke_width = w as f32);
                        host.set_popup(None, cx);
                        host.apply(changes | Changes::SELECTION, window, cx);
                    })),
            );
        }
        wrapper = wrapper.child(popup_panel(grid, viewport, p, cx));
    }
    wrapper
}

/// `Button.picker-button`: transparent, `Control.Background.Disabled` while hovered, accent when active.
/// Screen readers read `name` and whether it is the chosen one.
fn picker_option(id: impl Into<gpui::ElementId>, name: impl Into<SharedString>, active: bool, p: &sharex_theme::Palette) -> gpui::Stateful<gpui::Div> {
    let hover = hsla(p.control_background_disabled);
    sharex_ui::a11y::ControlA11y::radio_button(name, active)
        .apply(div().id(id))
        .rounded(px(4.0))
        .when(active, |d| d.bg(sharex_ui::accent_gradient(p)))
        .when(!active, move |d| d.hover(move |s| s.bg(hover)))
}

/// A [`picker_option`] of a fixed size.
fn picker_button(id: impl Into<gpui::ElementId>, name: impl Into<SharedString>, w: f32, h: f32, active: bool, p: &sharex_theme::Palette) -> gpui::Stateful<gpui::Div> {
    picker_option(id, name, active, p).w(px(w)).h(px(h))
}

/// A row of a list picker ([`picker_option`] with `MinWidth`, `Height="32"`, `Padding="8,0"`): rows stretch to the
/// widest one.
fn picker_row(id: impl Into<gpui::ElementId>, name: impl Into<SharedString>, min_width: f32, active: bool, p: &sharex_theme::Palette) -> gpui::Stateful<gpui::Div> {
    picker_option(id, name, active, p).min_w(px(min_width)).h(px(32.0)).px(px(8.0)).flex().items_center()
}

/// The arrow style preview (`ArrowStylePreviewGeometryConverter`): a 36 x 14 arrow from (2, 7) to (34, 7), stroked
/// 1.75 with round caps and joins, its heads also filled.
fn arrow_svg(style: ArrowStyle, color: Rgba8) -> String {
    let (filled, open) = sharex_render::shapes::arrow_preview_paths(style, sharex_annotate::Point::new(2.0, 7.0), sharex_annotate::Point::new(34.0, 7.0), 1.75);
    let c = svg_hex(color);
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 36 14\" width=\"36\" height=\"14\"><g stroke=\"{c}\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"{open}\" fill=\"none\"/><path d=\"{filled}\" fill=\"{c}\"/></g></svg>"
    )
}

fn dash_svg(style: BorderStyle, color: Rgba8) -> String {
    // `BorderStylePreviewDashArrayConverter`: the dash pattern in stroke widths, on a 36x14 path M 2,7 L 34,7.
    let dash: Vec<String> = style.dash_pattern().iter().map(|d| format!("{}", d * 1.75)).collect();
    let dash_attr = if dash.is_empty() { String::new() } else { format!(" stroke-dasharray=\"{}\"", dash.join(" ")) };
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 36 14\" width=\"36\" height=\"14\"><path d=\"M 2,7 L 34,7\" stroke=\"{}\" stroke-width=\"1.75\" stroke-linecap=\"butt\"{dash_attr}/></svg>",
        svg_hex(color)
    )
}

fn border_style_name(style: BorderStyle) -> &'static str {
    tr(match style {
        BorderStyle::Solid => s::BorderStyleDisplayConverter_Solid,
        BorderStyle::Dash => s::BorderStyleDisplayConverter_Dash,
        BorderStyle::Dot => s::BorderStyleDisplayConverter_Dot,
        BorderStyle::DashDot => s::BorderStyleDisplayConverter_DashDot,
        BorderStyle::DashDotDot => s::BorderStyleDisplayConverter_DashDotDot,
    })
}

fn border_style_dropdown<H: ToolbarHost>(style: BorderStyle, open: bool, viewport: Viewport, p: &sharex_theme::Palette, cx: &mut Context<H>) -> impl IntoElement {
    let content = div()
        .flex()
        .items_center()
        .child(div().text_size(px(12.0)).text_color(hsla(p.text_secondary)).mr(px(6.0)).child(border_style_name(style)))
        .child(div().mx(px(8.0)).child(vector(dash_svg(style, p.text_secondary), 36.0, 14.0)));
    let mut wrapper = div().relative().child(
        DropdownButton::new("border-style", content)
            .toolbar_size(92.0)
            .open(open)
            .tooltip(tr(s::AnnotationToolbar_Borderstyle))
            .on_click(cx.listener(toggles::<H>(Popup::BorderStyle))),
    );
    if open {
        let mut list = div().flex().flex_col();
        for (i, option) in BorderStyle::ALL.into_iter().enumerate() {
            list = list.child(
                picker_row(("border-style-option", i), border_style_name(option), 132.0, option == style, p)
                    .tooltip(tooltip(border_style_name(option).to_string()))
                    .child(div().flex_1().text_size(px(14.0)).text_color(hsla(p.text)).child(border_style_name(option)))
                    .child(div().ml(px(16.0)).child(vector(dash_svg(option, p.text), 36.0, 14.0)))
                    .on_click(cx.listener(move |host: &mut H, _, window, cx| {
                        let tool = effective_tool(host.editor());
                        let e = host.editor_mut();
                        e.options.set_border_style_for(tool, option);
                        let changes = e.modify_selected(|a| match &mut a.kind {
                            Kind::Rectangle { border_style, .. }
                            | Kind::Ellipse { border_style }
                            | Kind::Line { border_style, .. }
                            | Kind::Freehand { border_style, .. }
                            | Kind::Magnify { border_style, .. } => *border_style = option,
                            _ => {}
                        });
                        host.set_popup(None, cx);
                        host.apply(changes | Changes::SELECTION, window, cx);
                    })),
            );
        }
        wrapper = wrapper.child(popup_panel(list, viewport, p, cx));
    }
    wrapper
}

fn corner_svg(radius: i32, color: Rgba8) -> String {
    // `CornerRadiusPreviewGeometryConverter` with size 20, stroked 2.5 with round joins, centered in 24.
    let size = 20.0;
    let r = (radius as f32).clamp(0.0, size);
    let d = if r <= 0.01 {
        format!("M 0,{size} L 0,0 L {size},0")
    } else {
        format!("M 0,{size} L 0,{r} A {r},{r} 0 0 1 {r},0 L {size},0")
    };
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"-2 -2 24 24\" width=\"24\" height=\"24\"><path d=\"{d}\" fill=\"none\" stroke=\"{}\" stroke-width=\"2.5\" stroke-linejoin=\"round\"/></svg>",
        svg_hex(color)
    )
}

fn corner_radius_dropdown<H: ToolbarHost>(radius: i32, open: bool, viewport: Viewport, p: &sharex_theme::Palette, cx: &mut Context<H>) -> impl IntoElement {
    let mut wrapper = div().relative().child(
        DropdownButton::new("corner-radius", div().mr(px(6.0)).child(vector(corner_svg(radius, p.text_secondary), 24.0, 24.0)))
            .toolbar_size(60.0)
            .open(open)
            .tooltip(tr(s::AnnotationToolbar_Cornerradius))
            .on_click(cx.listener(toggles::<H>(Popup::CornerRadius))),
    );
    if open {
        let mut grid = div().flex().flex_wrap().w(px(5.0 * 36.0));
        for r in [0, 2, 4, 6, 8, 10, 15, 20, 25, 30] {
            grid = grid.child(
                picker_button(("corner-option", r as usize), format!("{r} px"), 36.0, 36.0, r == radius, p)
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(tooltip(format!("{r} px")))
                    .child(vector(corner_svg(r, p.text_secondary), 24.0, 24.0))
                    .on_click(cx.listener(move |host: &mut H, _, window, cx| {
                        let e = host.editor_mut();
                        e.options.corner_radius = r;
                        let changes = e.modify_selected(|a| {
                            if let Kind::Rectangle { corner_radius, .. } | Kind::SpeechBalloon { corner_radius, .. } = &mut a.kind {
                                *corner_radius = r as f32;
                            }
                        });
                        host.set_popup(None, cx);
                        host.apply(changes | Changes::SELECTION, window, cx);
                    })),
            );
        }
        wrapper = wrapper.child(popup_panel(grid, viewport, p, cx));
    }
    wrapper
}

fn arrow_style_name(style: ArrowStyle) -> &'static str {
    // `ArrowStyleDisplayNameConverter`.
    tr(match style {
        ArrowStyle::Classic => s::ArrowStyleDisplayNameConverter_Classic,
        ArrowStyle::Modern => s::ArrowStyleDisplayNameConverter_Modern,
        ArrowStyle::Double => s::ArrowStyleDisplayNameConverter_Double,
        ArrowStyle::Basic => s::ArrowStyleDisplayNameConverter_Basic,
        ArrowStyle::Line => s::ArrowStyleDisplayNameConverter_Line,
    })
}

fn arrow_style_dropdown<H: ToolbarHost>(style: ArrowStyle, open: bool, viewport: Viewport, p: &sharex_theme::Palette, cx: &mut Context<H>) -> impl IntoElement {
    let mut wrapper = div().relative().child(
        DropdownButton::new(
            "arrow-style",
            div()
                .flex()
                .items_center()
                .child(div().text_size(px(12.0)).text_color(hsla(p.text_secondary)).mr(px(6.0)).child(arrow_style_name(style)))
                .child(div().mx(px(8.0)).child(vector(arrow_svg(style, p.text_secondary), 36.0, 14.0))),
        )
            .toolbar_size(80.0)
            .open(open)
            .tooltip(tr(s::AnnotationToolbar_Arrowstyle))
            .on_click(cx.listener(toggles::<H>(Popup::ArrowStyle))),
    );
    if open {
        let mut list = div().flex().flex_col();
        // `BuildAvailableArrowStyles` order.
        for (i, option) in [ArrowStyle::Classic, ArrowStyle::Double, ArrowStyle::Modern, ArrowStyle::Basic, ArrowStyle::Line].into_iter().enumerate() {
            list = list.child(
                picker_row(("arrow-style-option", i), arrow_style_name(option), 122.0, option == style, p)
                    .tooltip(tooltip(arrow_style_name(option).to_string()))
                    .child(div().flex_1().text_size(px(14.0)).text_color(hsla(p.text)).child(arrow_style_name(option)))
                    .child(div().ml(px(8.0)).child(vector(arrow_svg(option, p.text), 36.0, 14.0)))
                    .on_click(cx.listener(move |host: &mut H, _, window, cx| {
                        let e = host.editor_mut();
                        e.options.arrow_style = option;
                        let changes = e.modify_selected(|a| {
                            if let Kind::Arrow { style, curve, .. } = &mut a.kind {
                                *style = option;
                                if option == ArrowStyle::Modern {
                                    curve.activated = false;
                                }
                            }
                        });
                        host.set_popup(None, cx);
                        host.apply(changes | Changes::SELECTION, window, cx);
                    })),
            );
        }
        wrapper = wrapper.child(popup_panel(list, viewport, p, cx));
    }
    wrapper
}

/// Undo groups of the option sliders: dragging one undoes as one step.
const STRENGTH_GROUP: u64 = u64::MAX - 1;
const SPOTLIGHT_BLUR_GROUP: u64 = u64::MAX - 2;
const SHADOW_GROUP: u64 = u64::MAX - 3;

/// `StrengthSlider`: the value (24px wide, 12px, `Text.Secondary`) and a 120px slider snapping to whole numbers.
fn strength_slider<H: ToolbarHost>(
    id: &'static str,
    value: f32,
    min: f32,
    max: f32,
    tip: &'static str,
    p: &sharex_theme::Palette,
    cx: &mut Context<H>,
    on_change: impl Fn(&mut H, f32, &mut Window, &mut Context<H>) + 'static,
) -> impl IntoElement {
    let entity = cx.entity();
    let commit = entity.clone();
    let m = metrics();
    div()
        .id(id)
        .h(px(m.button()))
        .flex()
        .items_center()
        .tooltip(tooltip(tip.to_string()))
        .child(div().w(px(24.0)).mr(px(5.0)).text_center().text_size(px(12.0)).text_color(hsla(p.text_secondary)).child(format!("{}", value.round() as i32)))
        .child(
            Slider::new(SharedString::from(format!("{id}-slider")), value, min, max)
                .name(tip)
                .width(120.0)
                .height(m.button())
                .track(p.control_background_disabled)
                .on_change(move |v, window, cx| {
                    entity.update(cx, |host, cx| on_change(host, v, window, cx));
                })
                .on_commit(move |_, cx| commit.update(cx, |host, _| host.editor_mut().end_coalesce())),
        )
        .child(div().w(px(4.0)))
}

/// The effect strength of the tool and of the selected annotation (`ApplySelectedEffectStrength`).
fn set_effect_strength<H: ToolbarHost>(host: &mut H, v: f32, window: &mut Window, cx: &mut Context<H>) {
    let tool = effective_tool(host.editor());
    let e = host.editor_mut();
    e.options.set_strength_for(tool, v);
    let changes = e.modify_selected_coalesced(STRENGTH_GROUP, |a| match &mut a.kind {
        Kind::Blur { amount, .. } | Kind::Pixelate { amount, .. } => *amount = v,
        Kind::Magnify { zoom, .. } => *zoom = v,
        Kind::Spotlight { darken_opacity, .. } => *darken_opacity = sharex_annotate::spotlight_opacity(v),
        _ => {}
    });
    host.apply(changes | Changes::SELECTION, window, cx);
}

/// The spotlight blur of the tool and of the selected spotlight (`ApplySelectedSpotlightBlur`).
fn set_spotlight_blur<H: ToolbarHost>(host: &mut H, v: f32, window: &mut Window, cx: &mut Context<H>) {
    let e = host.editor_mut();
    e.options.spotlight_blur = v;
    let changes = e.modify_selected_coalesced(SPOTLIGHT_BLUR_GROUP, |a| {
        if let Kind::Spotlight { blur, .. } = &mut a.kind {
            *blur = v;
        }
    });
    host.apply(changes | Changes::SELECTION, window, cx);
}

/// Changes a shadow setting of the tool, and the same setting of the selected annotation when it has a shadow
/// (`ApplySelectedShadowSettings`).
pub(crate) fn set_shadow<H: ToolbarHost>(host: &mut H, f: impl Fn(&mut sharex_annotate::EditorOptions), window: &mut Window, cx: &mut Context<H>) {
    let e = host.editor_mut();
    f(&mut e.options);
    let mut own = e.options.clone();
    let changes = e.modify_selected_coalesced(SHADOW_GROUP, |a| {
        if let Some(shadow) = &mut a.shadow {
            own.set_shadow_settings(*shadow);
            f(&mut own);
            *shadow = own.shadow_settings();
        }
    });
    host.apply(changes | Changes::SELECTION, window, cx);
}

fn alignment_name(align: TextAlignment) -> &'static str {
    // `TextHorizontalAlignmentHelper.GetDisplayName`.
    tr(match align {
        TextAlignment::Left => s::TextHorizontalAlignmentHelper_Left,
        TextAlignment::Center => s::TextHorizontalAlignmentHelper_Center,
        TextAlignment::Right => s::TextHorizontalAlignmentHelper_Right,
    })
}

fn alignment_icon(align: TextAlignment) -> &'static str {
    match align {
        TextAlignment::Left => sharex_icons::app::ALIGN_LEFT,
        TextAlignment::Center => sharex_icons::app::ALIGN_CENTER,
        TextAlignment::Right => sharex_icons::app::ALIGN_RIGHT,
    }
}

fn picker_for<H: ToolbarHost>(host: &H, which: Popup) -> Option<Entity<ColorPicker>> {
    host.color_picker().filter(|o| o.which == which).map(|o| o.picker.clone())
}

/// `ShadowOptionsPopup`: color, blur, opacity and offsets of the shadow, in a 240px panel (`Background.Panel`,
/// radius 8, padding 10).
fn shadow_options<H: ToolbarHost>(host: &H, viewport: Viewport, p: &sharex_theme::Palette, cx: &mut Context<H>) -> impl IntoElement {
    let mut o = host.editor().options.clone();
    if let Some(shadow) = shown_annotation(host.editor()).and_then(|a| a.shadow) {
        o.set_shadow_settings(shadow);
    }
    let color_open = host.popup() == Some(Popup::ShadowColor);
    let shadow_color = o.shadow_color;
    let capsule = |text: String| {
        div().px(px(6.0)).py(px(3.0)).rounded(px(4.0)).bg(hsla(p.accent_start)).text_color(hsla(p.accent_foreground)).child(text)
    };
    let slider_row = |id: &'static str, label: &'static str, value: f64, min: f32, max: f32, step: f32, text: String, set: fn(&mut sharex_annotate::EditorOptions, f64), cx: &mut Context<H>| {
        let entity = cx.entity();
        let commit = entity.clone();
        div()
            .flex()
            .flex_col()
            .child(div().flex().items_center().child(div().flex_1().child(label)).child(capsule(text)))
            .child(
                Slider::new(id, value as f32, min, max)
                    .step(step)
                    .width(218.0)
                    .height(52.0)
                    .track(p.control_background_disabled)
                    .on_change(move |v, window, cx| {
                        entity.update(cx, |host, cx| set_shadow(host, |o| set(o, v as f64), window, cx));
                    })
                    .on_commit(move |_, cx| commit.update(cx, |host, _| host.editor_mut().end_coalesce())),
            )
    };
    let swatch = color_swatch(shadow_color, 24.0, 4.0, false, p);
    let color_button = DropdownButton::new("shadow-color", div().mr(px(6.0)).child(swatch))
        .open(color_open)
        .tooltip(tr(s::AnnotationToolbar_Shadowcolor))
        .on_click(cx.listener(move |host: &mut H, _, window, cx| {
            if host.popup() == Some(Popup::ShadowColor) {
                host.set_popup(Some(Popup::Shadow), cx);
            } else {
                open_color_picker(host, Popup::ShadowColor, shadow_color, window, cx);
            }
        }));
    let mut panel = div()
        .id("shadow-options")
        .occlude()
        .min_w(px(240.0))
        .bg(hsla(p.background_panel))
        .border_1()
        .border_color(hsla(p.border))
        .rounded(px(8.0))
        .p(px(10.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        // The popup's text is 14px semibold, as the toolbar it opens from sets.
        .text_size(px(14.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(hsla(p.text))
        .child(div().text_size(px(16.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(hsla(p.accent_text)).child(tr(s::AnnotationToolbar_Shadow)))
        .child(div().flex().items_center().gap(px(8.0)).mb(px(8.0)).child(div().w(px(90.0)).child(tr(s::AnnotationToolbar_Color))).child(div().flex_1()).child(color_button));
    if let Some(picker) = picker_for(host, Popup::ShadowColor) {
        panel = panel.child(picker);
    }
    let panel = panel
        .child(slider_row("shadow-blur", tr(s::AnnotationToolbar_Blur), o.shadow_blur_radius, 0.0, 200.0, 1.0, format!("{:.0} px", o.shadow_blur_radius), |o, v| o.shadow_blur_radius = v.max(0.0), cx))
        .child(slider_row("shadow-opacity", tr(s::AnnotationToolbar_Opacity), o.shadow_opacity, 0.0, 1.0, 0.01, format!("{:.0}%", o.shadow_opacity * 100.0), |o, v| o.shadow_opacity = v, cx))
        .child(slider_row("shadow-offset-x", tr(s::AnnotationToolbar_OffsetX), o.shadow_offset_x, -200.0, 200.0, 1.0, format!("{:.0} px", o.shadow_offset_x), |o, v| o.shadow_offset_x = v, cx))
        .child(slider_row("shadow-offset-y", tr(s::AnnotationToolbar_OffsetY), o.shadow_offset_y, -200.0, 200.0, 1.0, format!("{:.0} px", o.shadow_offset_y), |o, v| o.shadow_offset_y = v, cx));
    popup_anchor().child(close_layer("shadow-dismiss", viewport, cx)).child(under_button("shadow-options-open", panel))
}
