//! `ToolbarControl`: the vertical toolbar on the left. The columns toggle, the tool groups in sections (a flyout of
//! the group's tools on a right press or a press held 450 ms), Edit Toolbar, the foreground and background colours
//! with their switch and default buttons, Quick Mask and Screen Mode.

use sharex_ui::border::ScaledBorder;
use std::time::Duration;

use gpui::{
    anchored, canvas, div, fill, point, prelude::FluentBuilder, px, size, AnyElement, AppContext, Bounds, Context, Entity,
    InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window,
};
use sharex_icons::photo_editor as icons;
use sharex_l10n::{photo_editor as s, tr};
use sharex_photo_editor::tools::ToolId;
use sharex_theme::photo_editor::colors as c;
use sharex_theme::Rgba8;
use sharex_ui::scroll_bar::ScrollBarExt as _;
use sharex_ui::{hsla, icon};

use crate::window::{defer_in, BarTip, PhotoEditorWindow};

/// A tool button's cell (`ButtonWidth`, `ButtonHeight`: the wrap panel's item size) and the button in it.
const CELL: (f32, f32) = (34.0, 31.0);
const BUTTON: (f32, f32) = (32.0, 29.0);
/// The small buttons (`SmallButton`: `ButtonWidth - 2` by 28).
const SMALL_BUTTON: (f32, f32) = (32.0, 28.0);
/// The blank gap between sections in one column (`Separator`).
const SECTION_GAP: f32 = 9.0;
/// The colour widget (`ColorWidgetWidth`, 45 high, 4 above and below).
const COLOR_WIDGET: (f32, f32) = (46.0, 45.0);
/// The corner triangle of a group with a flyout (`Color.FromRgb(0xB8, 0xB8, 0xB8)`).
const GROUP_MARK: Rgba8 = Rgba8::rgb(0xB8B8B8);
/// The swatches' outline (`SwatchOutline`) and the default colours icon's outline.
const SWATCH_OUTLINE: Rgba8 = Rgba8::rgb(0x181818);
const DEFAULT_ICON_OUTLINE: Rgba8 = Rgba8::rgb(0xB6B6B6);

/// The open flyout (by group) and the held-press timer.
#[derive(Default)]
pub(crate) struct ToolbarState {
    flyout: Option<(usize, Entity<sharex_ui::flyout::FlyoutMenu>)>,
    hold: Option<gpui::Task<()>>,
}

/// The toolbar's width (`ApplyColumns`): two columns of cells plus 8, or one column wide enough for the colour widget.
pub(crate) fn toolbar_width(two_columns: bool) -> f32 {
    if two_columns { CELL.0 * 2.0 + 8.0 } else { (CELL.0 + 6.0).max(COLOR_WIDGET.0 + 2.0) }
}

/// `IconMap.ForTool`.
pub(crate) fn tool_icon(id: ToolId) -> &'static str {
    match id {
        ToolId::Move => icons::MOVE,
        ToolId::Artboard => icons::ARTBOARD,
        ToolId::RectangularMarquee => icons::RECTANGULAR_MARQUEE,
        ToolId::EllipticalMarquee => icons::ELLIPTICAL_MARQUEE,
        ToolId::SingleRowMarquee => icons::SINGLE_ROW_MARQUEE,
        ToolId::SingleColumnMarquee => icons::SINGLE_COLUMN_MARQUEE,
        ToolId::Lasso => icons::LASSO,
        ToolId::PolygonalLasso => icons::POLYGONAL_LASSO,
        ToolId::MagneticLasso => icons::MAGNETIC_LASSO,
        ToolId::ObjectSelection => icons::OBJECT_SELECTION,
        ToolId::QuickSelection => icons::QUICK_SELECTION,
        ToolId::MagicWand => icons::MAGIC_WAND,
        ToolId::SelectionBrush => icons::SELECTION_BRUSH,
        ToolId::Crop => icons::CROP,
        ToolId::PerspectiveCrop => icons::PERSPECTIVE_CROP,
        ToolId::Slice => icons::SLICE,
        ToolId::SliceSelect => icons::SLICE_SELECT,
        ToolId::Frame => icons::FRAME,
        ToolId::Eyedropper => icons::EYEDROPPER,
        ToolId::ColorSampler => icons::COLOR_SAMPLER,
        ToolId::Ruler => icons::RULER,
        ToolId::Note => icons::NOTE,
        ToolId::Count => icons::COUNT,
        ToolId::SpotHealingBrush => icons::SPOT_HEALING_BRUSH,
        ToolId::HealingBrush => icons::HEALING_BRUSH,
        ToolId::Patch => icons::PATCH,
        ToolId::ContentAwareMove => icons::CONTENT_AWARE_MOVE,
        ToolId::RedEye => icons::RED_EYE,
        ToolId::Remove => icons::REMOVE,
        ToolId::Brush => icons::BRUSH,
        ToolId::Pencil => icons::PENCIL,
        ToolId::ColorReplacement => icons::COLOR_REPLACEMENT,
        ToolId::MixerBrush => icons::MIXER_BRUSH,
        ToolId::AdjustmentBrush => icons::ADJUSTMENT_BRUSH,
        ToolId::CloneStamp => icons::CLONE_STAMP,
        ToolId::PatternStamp => icons::PATTERN_STAMP,
        ToolId::HistoryBrush => icons::HISTORY_BRUSH,
        ToolId::ArtHistoryBrush => icons::ART_HISTORY_BRUSH,
        ToolId::Eraser => icons::ERASER,
        ToolId::BackgroundEraser => icons::BACKGROUND_ERASER,
        ToolId::MagicEraser => icons::MAGIC_ERASER,
        ToolId::Gradient => icons::GRADIENT,
        ToolId::PaintBucket => icons::PAINT_BUCKET,
        ToolId::Blur => icons::BLUR,
        ToolId::Sharpen => icons::SHARPEN,
        ToolId::Smudge => icons::SMUDGE,
        ToolId::Dodge => icons::DODGE,
        ToolId::Burn => icons::BURN,
        ToolId::Sponge => icons::SPONGE,
        ToolId::Pen => icons::PEN,
        ToolId::FreeformPen => icons::FREEFORM_PEN,
        ToolId::CurvaturePen => icons::CURVATURE_PEN,
        ToolId::AddAnchorPoint => icons::ADD_ANCHOR_POINT,
        ToolId::DeleteAnchorPoint => icons::DELETE_ANCHOR_POINT,
        ToolId::ConvertPoint => icons::CONVERT_POINT,
        ToolId::HorizontalType => icons::HORIZONTAL_TYPE,
        ToolId::VerticalType => icons::VERTICAL_TYPE,
        ToolId::HorizontalTypeMask => icons::HORIZONTAL_TYPE_MASK,
        ToolId::VerticalTypeMask => icons::VERTICAL_TYPE_MASK,
        ToolId::PathSelection => icons::PATH_SELECTION,
        ToolId::DirectSelection => icons::DIRECT_SELECTION,
        ToolId::Rectangle => icons::RECTANGLE,
        ToolId::Ellipse => icons::ELLIPSE,
        ToolId::Triangle => icons::TRIANGLE,
        ToolId::Polygon => icons::POLYGON,
        ToolId::Line => icons::LINE,
        ToolId::CustomShape => icons::CUSTOM_SHAPE,
        ToolId::Hand => icons::HAND,
        ToolId::RotateView => icons::ROTATE_VIEW,
        ToolId::Zoom => icons::ZOOM,
        ToolId::FreeTransform => icons::FREE_TRANSFORM,
    }
}

/// `SectionOf`: the toolbar's sections by a group's first tool (selection and measuring, retouching and painting,
/// drawing and type, navigation).
pub(crate) fn section_of(first: ToolId) -> u8 {
    use ToolId::*;
    match first {
        SpotHealingBrush | Remove | HealingBrush | Patch | ContentAwareMove | RedEye | Brush | Pencil | ColorReplacement | MixerBrush
        | AdjustmentBrush | CloneStamp | PatternStamp | HistoryBrush | ArtHistoryBrush | Eraser | BackgroundEraser | MagicEraser | Gradient
        | PaintBucket | Blur | Sharpen | Smudge | Dodge | Burn | Sponge => 1,
        Pen | FreeformPen | CurvaturePen | AddAnchorPoint | DeleteAnchorPoint | ConvertPoint | HorizontalType | VerticalType
        | HorizontalTypeMask | VerticalTypeMask | PathSelection | DirectSelection | Rectangle | Ellipse | Triangle | Polygon | Line
        | CustomShape => 2,
        Hand | RotateView | Zoom => 3,
        _ => 0,
    }
}

/// The groups split into sections (`Rebuild`): two columns flow on in one section, so a section with an odd number
/// of tools leaves no empty cell; one column starts a section where `SectionOf` changes.
pub(crate) fn sections(firsts: &[ToolId], two_columns: bool) -> Vec<std::ops::Range<usize>> {
    let mut out: Vec<std::ops::Range<usize>> = Vec::new();
    let mut last = None;
    for (i, &first) in firsts.iter().enumerate() {
        let section = if two_columns { 0 } else { section_of(first) };
        match out.last_mut() {
            Some(r) if last == Some(section) => r.end = i + 1,
            _ => out.push(i..i + 1),
        }
        last = Some(section);
    }
    out
}

/// A tool's name with its shortcut letter after it, as the tooltip shows it.
fn tool_title(name: &str, id: ToolId) -> String {
    match sharex_photo_editor::tools::shortcut(id) {
        Some(key) => format!("{name} ({key})"),
        None => name.to_owned(),
    }
}

impl PhotoEditorWindow {
    /// The toolbar: its width comes from the caller (`ApplyColumns`); it scrolls with its scroll bar hidden.
    pub(crate) fn toolbar(&mut self, width: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let bar_scroll = sharex_ui::focus::keyed_scroll("pe-toolbar", window, cx);
        let two = self.settings.toolbar_two_columns;
        let tip = tr(if two { s::ToolbarControl_CollapseTip } else { s::ToolbarControl_ExpandTip }).to_owned();
        // A `Button.icon` (6,2 padding, the 12px icon on the left) stretched in a 2,1 padded border, 4 above the tools.
        let toggle = div().px(px(2.0)).py(px(1.0)).mb(px(4.0)).child(
            sharex_ui::a11y::button(div().id("pe-toolbar-columns"), tip.clone())
                .w_full()
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(3.0))
                .hover(|s| s.bg(hsla(c::HOVER)))
                .bar_tip(tip)
                .on_click(cx.listener(|v, _, window, cx| {
                    if !v.tools.busy {
                        v.execute("window.toolsTwoColumns", window, cx);
                    }
                }))
                .child(icon(if two { icons::TOOLBAR_COLLAPSE } else { icons::TOOLBAR_EXPAND }, 12.0, c::TEXT)),
        );
        let (groups, active) = self.tool_groups();
        let firsts: Vec<ToolId> = groups.iter().map(|g| g.tools[0].0).collect();
        let mut buttons: Vec<Option<AnyElement>> = groups.iter().enumerate().map(|(i, g)| Some(self.tool_button(i, g, active, cx))).collect();
        let columns = if two { 2.0 } else { 1.0 };
        let body = div().flex().flex_col().items_center().children(sections(&firsts, two).into_iter().enumerate().map(|(i, range)| {
            div()
                .when(i > 0, |d| d.mt(px(SECTION_GAP)))
                .w(px(CELL.0 * columns))
                .flex()
                .flex_wrap()
                .children(range.filter_map(|g| buttons[g].take()))
        }));
        let quick_mask = self.active_doc().is_some_and(|d| d.quick_mask);
        div()
            .id("pe-toolbar")
            .flex_none()
            .w(px(width))
            .h_full()
            .bg(hsla(c::CHROME))
            .overflow_y_scroll()
            .track_scroll(&bar_scroll)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .pb(px(6.0))
                    .child(toggle)
                    .child(body)
                    .child(self.small_button("pe-edit-toolbar", icons::EDIT_TOOLBAR, tr(s::ToolbarControl_EditToolbarEllipsis), false, "edit.toolbar", cx))
                    .child(self.color_widget(cx))
                    .child(self.small_button("pe-quick-mask", icons::QUICK_MASK, tr(s::ToolbarControl_QuickMaskTip), quick_mask, "select.quickMask", cx))
                    .child(self.small_button("pe-screen-mode", icons::SCREEN_MODE, tr(s::ToolbarControl_ScreenModeTip), false, "view.screenMode", cx)),
            )
            // `VerticalScrollBarVisibility = Hidden`: no bar, the wheel 50px a notch.
            .wheel_step(&bar_scroll)
    }

    /// `SmallButton`: a 20px icon in a 32 by 28 `Button.tool`, centred, that runs `command`.
    fn small_button(&mut self, id: &'static str, glyph: &'static str, tip: &str, checked: bool, command: &'static str, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tip = tip.to_owned();
        sharex_ui::a11y::button(div().id(id), tip.clone())
            .self_center()
            .w(px(SMALL_BUTTON.0))
            .h(px(SMALL_BUTTON.1))
            .rounded(px(3.0))
            .flex()
            .items_center()
            .justify_center()
            .when(checked, |d| d.bg(hsla(c::SELECTED)))
            .when(!checked, |d| d.hover(|s| s.bg(hsla(c::HOVER))))
            .bar_tip(tip)
            .on_click(cx.listener(move |v, _, window, cx| {
                if v.can_execute(command) {
                    v.execute(command, window, cx);
                }
            }))
            .child(icon(glyph, 20.0, c::TEXT))
    }

    /// `CreateToolButton`: the group's current tool (20px icon) in a 32 by 29 `Button.tool`, the corner mark when the
    /// group has more tools, checked while one of them is active. A click selects it; a right press, or a press held
    /// 450 ms, opens the group's flyout.
    fn tool_button(&mut self, index: usize, group: &crate::tool_host::ToolbarGroup, active: ToolId, cx: &mut Context<Self>) -> AnyElement {
        let current = group.current;
        let checked = group.tools.iter().any(|(id, _)| *id == active);
        let several = group.tools.len() > 1;
        let name = group.tools.iter().find(|(id, _)| *id == current).map_or("", |(_, n)| *n);
        let title = tool_title(name, current);
        let hint = group.hint.to_owned();
        let open = self.toolbar.flyout.as_ref().filter(|(i, _)| *i == index).map(|(_, m)| m.clone());
        let anchor = sharex_ui::tooltip::TipAnchor::default();
        let mark = several.then(|| {
            // "M3 0 H4 V4 H0 V3 H1 V2 H2 V1 H3 Z", 3 in from the bottom right.
            canvas(
                |_, _, _| (),
                |bounds, _, window, _| {
                    let o = bounds.origin;
                    for (row, from) in [(0.0, 3.0), (1.0, 2.0), (2.0, 1.0), (3.0, 0.0)] {
                        let b = Bounds::new(point(o.x + px(from), o.y + px(row)), size(px(4.0 - from), px(1.0)));
                        window.paint_quad(fill(b, hsla(GROUP_MARK)));
                    }
                },
            )
            .absolute()
            .right(px(3.0))
            .bottom(px(3.0))
            .size(px(4.0))
        });
        let button = sharex_ui::a11y::button(div().id(("pe-tool", index)), name.to_owned())
            .relative()
            .w(px(BUTTON.0))
            .h(px(BUTTON.1))
            .rounded(px(3.0))
            .flex()
            .items_center()
            .justify_center()
            .when(checked, |d| d.bg(hsla(c::SELECTED)))
            .when(!checked, |d| d.hover(|s| s.bg(hsla(c::HOVER))))
            // `UpdateTip`: the name and shortcut over the hint, `Placement="Right"`, after Avalonia's delay.
            .when(!crate::window::bar_tips_hidden(), |d| {
                let (title, hint, style) = (SharedString::from(title), SharedString::from(hint), crate::window::tooltip_style());
                d.tooltip(sharex_ui::tooltip::right_of(&anchor, move |_, cx| sharex_ui::tooltip::titled_body(title.clone(), hint.clone(), &style, cx)))
                    .tooltip_show_delay(sharex_ui::tooltip::SHOW_DELAY)
            })
            .on_click(cx.listener(move |v, _, window, cx| {
                v.toolbar.hold = None;
                if v.toolbar.flyout.is_none() {
                    v.select_tool(current, window, cx);
                }
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |v, _, window, cx| {
                v.open_tool_flyout(index, window, cx);
                cx.stop_propagation();
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(move |v, _, window, cx| {
                // `holdTimer`: held 450 ms, the flyout opens.
                v.toolbar.hold = Some(cx.spawn_in(window, async move |w, cx| {
                    cx.background_executor().timer(Duration::from_millis(450)).await;
                    let _ = w.update_in(cx, |v, window, cx| v.open_tool_flyout(index, window, cx));
                }));
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|v, _, _, _| v.toolbar.hold = None))
            // The button has the pointer from the press on (C# captures it), so a release anywhere stops the hold.
            .on_mouse_up_out(MouseButton::Left, cx.listener(|v, _, _, _| v.toolbar.hold = None))
            .child(icon(tool_icon(current), 20.0, c::TEXT))
            .children(mark)
            .child(anchor.tracker());
        div()
            .relative()
            .w(px(CELL.0))
            .h(px(CELL.1))
            .flex()
            .items_center()
            .justify_center()
            .child(button)
            .when_some(open, |d, menu| {
                // `PlacementMode.RightEdgeAlignedTop` on the button, which is centred in its cell.
                d.child(div().absolute().top(px((CELL.1 - BUTTON.1) / 2.0)).left(px((CELL.0 + BUTTON.0) / 2.0)).child(sharex_ui::dismiss::popup(anchored().snap_to_window_with_margin(px(4.0)).child(menu)).with_priority(4)))
            })
            .into_any_element()
    }

    /// `ShowFlyout`: the group's tools with their icons and shortcuts, the current one marked.
    fn open_tool_flyout(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.toolbar.hold = None;
        if self.tools.busy {
            return;
        }
        let (groups, _) = self.tool_groups();
        let Some(group) = groups.into_iter().nth(index) else { return };
        if group.tools.len() < 2 {
            return;
        }
        let current = group.current;
        let tools = group.tools;
        let weak = cx.entity().downgrade();
        let close = weak.clone();
        let handle = window.window_handle();
        let look = tool_flyout_look(cx);
        let menu = cx.new(move |_| {
            sharex_ui::flyout::FlyoutMenu::new(
                "pe-tool-flyout",
                move |_| {
                    tools
                        .iter()
                        .map(|&(tool, name)| {
                            let weak = weak.clone();
                            let key = sharex_photo_editor::tools::shortcut(tool).map(|k| k.to_string()).unwrap_or_default();
                            sharex_ui::flyout::FlyoutEntry::item(name, tool_icon(tool), move |cx| {
                                // The menu's window is being updated while the item runs.
                                defer_in(&weak, handle, cx, move |v, window, cx| {
                                    v.toolbar.flyout = None;
                                    v.select_tool(tool, window, cx);
                                });
                            })
                            .gesture(key)
                            .toggle(sharex_ui::flyout::Toggle::Radio(tool == current))
                        })
                        .collect()
                },
                move |_, cx| {
                    let _ = close.update(cx, |v, cx| {
                        v.toolbar.flyout = None;
                        cx.notify();
                    });
                },
            )
            .look(look)
            .priority(4)
            // `ShowAt` focuses the flyout's first item, which shows highlighted.
            .focused(0)
        });
        self.toolbar.flyout = Some((index, menu));
        cx.notify();
    }

    /// Whether a tool group's flyout is open.
    pub(crate) fn toolbar_flyout_open(&self) -> bool {
        self.toolbar.flyout.is_some()
    }

    /// The layer under the open tool flyout: a press outside closes it and goes no further (`Popup` light dismiss).
    pub(crate) fn toolbar_flyout_layer(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        self.toolbar.flyout.as_ref()?;
        let view = cx.entity().downgrade();
        Some(sharex_ui::flyout::dismiss_layer(sharex_ui::dismiss::Kind::Popup, move |_, cx| {
            let _ = view.update(cx, |v, cx| {
                v.toolbar.flyout = None;
                cx.notify();
            });
        }))
    }

    /// `BuildColorWidget`: the background swatch at (17, 17) under the foreground one at (2, 1), the switch arrow at the
    /// top right and the default colours at the bottom left, in a 46 by 45 box.
    fn color_widget(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (fg, bg) = (self.foreground, self.background);
        div()
            .relative()
            .self_center()
            .my(px(4.0))
            .w(px(COLOR_WIDGET.0))
            .h(px(COLOR_WIDGET.1))
            // A press on a swatch opens the picker (`PointerPressed`, `ColorPickerDialog.ShowAsync`).
            .child(
                swatch("pe-bg-swatch", Rgba8 { r: bg.r, g: bg.g, b: bg.b, a: 255 }, tr(s::ToolbarControl_SetBackgroundColor).to_owned())
                    .absolute()
                    .left(px(17.0))
                    .top(px(17.0))
                    .on_any_mouse_down(cx.listener(move |v, _, window, cx| {
                        cx.stop_propagation();
                        v.pick_color(bg, tr(s::ColorPanel_BackgroundColor), |v, c, _, _| v.set_background(c), window, cx);
                    })),
            )
            .child(
                swatch("pe-fg-swatch", Rgba8 { r: fg.r, g: fg.g, b: fg.b, a: 255 }, tr(s::ToolbarControl_SetForegroundColor).to_owned())
                    .absolute()
                    .left(px(2.0))
                    .top(px(1.0))
                    .on_any_mouse_down(cx.listener(move |v, _, window, cx| {
                        cx.stop_propagation();
                        v.pick_color(fg, tr(s::ColorPanel_ForegroundColor), |v, c, _, _| v.set_foreground(c), window, cx);
                    })),
            )
            .child(
                widget_button("pe-swap-colors", tr(s::ToolbarControl_SwitchColorsTip).to_owned(), (11.0, 11.0), swap_icon())
                    .absolute()
                    .left(px(35.0))
                    .top_0()
                    .on_click(cx.listener(|v, _, window, cx| {
                        if v.can_execute("color.swap") {
                            v.execute("color.swap", window, cx);
                        }
                    })),
            )
            .child(
                widget_button("pe-default-colors", tr(s::ToolbarControl_DefaultColorsTip).to_owned(), (12.0, 12.0), default_colors_icon())
                    .absolute()
                    .left_0()
                    .top(px(33.0))
                    .on_click(cx.listener(|v, _, window, cx| {
                        if v.can_execute("color.reset") {
                            v.execute("color.reset", window, cx);
                        }
                    })),
            )
    }
}

/// The tool flyout's look (`ShowFlyout`: a `MenuFlyout` whose items are a grid of a 10 wide column for the current
/// tool's 5px dot, a 22 wide one for its 16px icon, the name 6 after it and the shortcut 16 after that, at least 220
/// across, in 28 high rows).
fn tool_flyout_look(cx: &gpui::App) -> std::rc::Rc<sharex_ui::flyout::MenuLook> {
    let mut look = (*crate::menu_bar::menu_look(cx)).clone();
    look.item_height = 28.0;
    look.item_margin = (6.0, 2.0);
    look.check_column = 10.0;
    look.check_gap = 0.0;
    look.radio_dot = 5.0;
    look.icon_column = 22.0;
    look.icon_size = 16.0;
    look.icon_gap = 6.0;
    look.gesture_margin = 16.0;
    look.min_width = 278.0;
    look.trailing_space = 24.0;
    // A `MenuFlyout`'s presenter has no padding of its own: the rows start after the 4px scroller margin.
    look.padding_y = 0.0;
    std::rc::Rc::new(look)
}

/// `CreateSwatch`: the colour (22 square, opaque) in a white 1px border inside a dark 1px outline.
fn swatch(id: &'static str, color: Rgba8, tip: String) -> gpui::Stateful<gpui::Div> {
    sharex_ui::a11y::button(div().id(id), tip.clone())
        .scaled_border(1.0)
        .border_color(hsla(SWATCH_OUTLINE))
        .cursor_pointer()
        .bar_tip(tip)
        .child(div().scaled_border(1.0).border_color(hsla(Rgba8::rgb(0xFFFFFF))).child(div().size(px(22.0)).bg(hsla(color))))
}

/// `CreateWidgetButton`: just the glyph, no chrome (`Button.swatch-icon`).
fn widget_button(id: &'static str, tip: String, (w, h): (f32, f32), glyph: AnyElement) -> gpui::Stateful<gpui::Div> {
    sharex_ui::a11y::button(div().id(id), tip.clone()).w(px(w)).h(px(h)).bar_tip(tip).child(glyph)
}

/// `CreateSwapIcon`: two arrow heads and the curve between them on an 11px grid, in the text colour.
fn swap_icon() -> AnyElement {
    canvas(
        |_, _, _| (),
        |bounds, _, window, _| {
            let o = bounds.origin;
            let at = |x: f32, y: f32| point(o.x + px(x), o.y + px(y));
            let mut head = gpui::PathBuilder::fill();
            head.move_to(at(-0.4, 3.0));
            head.line_to(at(3.0, -0.2));
            head.line_to(at(3.0, 6.2));
            head.close();
            head.move_to(at(4.8, 8.0));
            head.line_to(at(11.2, 8.0));
            head.line_to(at(8.0, 11.4));
            head.close();
            if let Ok(path) = head.build() {
                window.paint_path(path, hsla(c::TEXT));
            }
            let mut curve = gpui::PathBuilder::stroke(px(1.8));
            curve.move_to(at(2.5, 3.0));
            curve.line_to(at(5.0, 3.0));
            curve.curve_to(at(8.0, 6.0), at(8.0, 3.0));
            curve.line_to(at(8.0, 8.5));
            if let Ok(path) = curve.build() {
                window.paint_path(path, hsla(c::TEXT));
            }
        },
    )
    .size(px(11.0))
    .into_any_element()
}

/// `CreateDefaultColorsIcon`: a black swatch over a white one sharing a grey outline, on a 12px grid.
fn default_colors_icon() -> AnyElement {
    canvas(
        |_, _, _| (),
        |bounds, _, window, _| {
            let o = bounds.origin;
            let rect = |window: &mut Window, x: f32, y: f32, side: f32, color: Rgba8| {
                window.paint_quad(fill(Bounds::new(point(o.x + px(x), o.y + px(y)), size(px(side), px(side))), hsla(color)));
            };
            rect(window, 0.0, 0.0, 9.0, DEFAULT_ICON_OUTLINE);
            rect(window, 3.0, 3.0, 9.0, DEFAULT_ICON_OUTLINE);
            rect(window, 4.0, 4.0, 7.0, Rgba8::rgb(0x000000));
            rect(window, 5.0, 5.0, 5.0, Rgba8::rgb(0xFFFFFF));
            rect(window, 1.0, 1.0, 7.0, Rgba8::rgb(0x000000));
        },
    )
    .size(px(12.0))
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_photo_editor::tools::default_layout;

    #[test]
    fn toolbar_width_follows_the_columns() {
        assert_eq!(toolbar_width(true), 76.0);
        assert_eq!(toolbar_width(false), 48.0);
    }

    #[test]
    fn one_column_keeps_the_four_sections_and_two_columns_flow_on() {
        let firsts: Vec<ToolId> = default_layout().iter().map(|(_, tools)| tools[0]).collect();
        let one = sections(&firsts, false);
        assert_eq!(one.len(), 4);
        assert_eq!(one.first().map(|r| r.start), Some(0));
        assert_eq!(one.last().map(|r| r.end), Some(firsts.len()));
        assert!(one.windows(2).all(|w| w[0].end == w[1].start));
        assert_eq!(sections(&firsts, true), vec![0..firsts.len()]);
        assert!(sections(&[], false).is_empty());
    }

    #[test]
    fn the_sections_follow_the_first_tool() {
        assert_eq!(section_of(ToolId::Move), 0);
        assert_eq!(section_of(ToolId::Brush), 1);
        assert_eq!(section_of(ToolId::Pen), 2);
        assert_eq!(section_of(ToolId::Zoom), 3);
        // A group a customised layout starts with Free Transform goes with the first section.
        assert_eq!(section_of(ToolId::FreeTransform), 0);
    }
}
