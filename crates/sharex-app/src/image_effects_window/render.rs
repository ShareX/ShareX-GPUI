//! The window's layout (`ImageEffectsWindow.axaml`): the Presets and Effects panels (320 wide), the options panel
//! (360), the preview, and the button row.

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use sharex_ui::tooltip::TooltipExt as _;
use super::{ComboId, EffectsModel, ImageEffectsWindow, Mode, IMAGE_EFFECTS_PAGE};
use crate::tool_style::{section_heading, tool_panel};
use crate::image_resizer_window::image_bounds;
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, relative, size, Animation, AnimationExt, App, Bounds, ClickEvent, Context, Corners,
    ExternalPaths, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Render, SharedString,
    StatefulInteractiveElement, Styled, Window,
};
use sharex_icons::app as i;
use sharex_l10n::{image_effects as s, tr};
use sharex_theme::Palette;
use sharex_ui::combo;
use sharex_ui::flyout::dismiss_layer;
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::{dialog, fields, hsla, Theme};
use std::time::Duration;

/// `Button.picker-button`: 36 x 36 with a 16px icon, named after its tooltip.
fn picker_button(id: &'static str, icon_key: &'static str, tip: &'static str, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    let tip_text = SharedString::from(tip);
    sharex_ui::a11y::name(picker_frame(id, enabled, p), tip)
        .size(px(36.0))
        .flex()
        .items_center()
        .justify_center()
        .child(sharex_ui::controls::button_icon(icon_key, 16.0, false, enabled, p))
        .button_tip_if_enabled(enabled, tip_text)
}

/// The frame of a `Button.picker-button` (`ControlStyles.axaml`): no border, and no background until hovered or
/// pressed, which show `Control.Background.Disabled`. Disabled, it takes `Button:disabled`'s 35% opacity, but its
/// presenter stays transparent: measured on the C# window with no preset selected (#1474), the disabled buttons show
/// the panel behind them and only their icons dim.
fn picker_frame(id: &'static str, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    if !enabled {
        return sharex_ui::controls::button_frame(id, p, false, true).bg(gpui::transparent_black());
    }
    let fill = hsla(p.control_background_disabled);
    let frame = div()
        .id(id)
        .group(sharex_ui::controls::BUTTON_GROUP)
        .role(gpui::Role::Button)
        .flex_none()
        .rounded(px(4.0))
        .hover(move |s| s.bg(fill))
        .active(move |s| s.bg(fill));
    sharex_ui::focus::tab_stop(frame, true, p)
}

/// The gaps Avalonia's `Grid` leaves between rows `sizes` high with `RowSpacing="10"` at the window's scale
/// ([`sharex_ui::layout_round::grid_columns`]).
fn row_gaps(sizes: &[f32]) -> Vec<f32> {
    sharex_ui::layout_round::grid_columns(sizes, 10.0, sharex_ui::border::scale()).0
}

/// A bottom button: an icon and its text.
fn bar_button(id: &'static str, icon_key: &'static str, text: &'static str, p: &Palette, cx: &App) -> gpui::Stateful<gpui::Div> {
    bar_button_if(id, icon_key, text, true, p, cx)
}

/// [`bar_button`], disabled when `enabled` is false.
fn bar_button_if(id: &'static str, icon_key: &'static str, text: &'static str, enabled: bool, p: &Palette, cx: &App) -> gpui::Stateful<gpui::Div> {
    sharex_ui::a11y::name(dialog::button_for(id, sharex_ui::controls::ButtonContent::TextBlock, enabled, p), text)
        .child(fields::icon_label(8.0, |size| sharex_ui::controls::button_icon(icon_key, size, false, enabled, p), fields::button_text_block(text, cx)))
}

impl ImageEffectsWindow {
    /// The Presets panel: the heading and its five buttons, the preset combo box and the name box.
    fn presets_panel(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let items: Vec<SharedString> = self.model.presets.iter().map(|p| SharedString::from(super::preset_display_name(p))).collect();
        let selected = self.model.selected_preset();
        // `IsEnabled="{Binding HasSelectedPreset}"`: all but New preset, and the name box.
        let has_preset = self.model.has_preset();
        // Moving drops the selection (`EffectsModel`), which clears the list and the name box.
        let moved = |direction: i32| cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| this.preset_command(|m| m.move_preset(direction), window, cx));
        let preset_button = |id: &'static str, key: &'static str, tip: &'static str| picker_button(id, key, tip, has_preset, p);
        // `RowDefinitions="Auto,Auto,Auto" RowSpacing="10"`: the 36px heading row, the combo box and the name box,
        // each 40, placed where Avalonia's `Grid` rounds them (13 and 12 device pixels apart at 125%).
        let gaps = row_gaps(&[36.0, 40.0, 40.0]);
        tool_panel(p)
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    // `ColumnDefinitions="*,Auto,Auto,Auto,Auto,Auto"`: a heading wider than what the buttons leave
                    // (German "Voreinstellungen") is cut at the first button, which keep their place in the panel.
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(section_heading(tr(s::ImageEffectsWindow_Presets), p)))
                    .child(
                        picker_button("effects-preset-new", i::PLUS, tr(s::ImageEffectsWindow_New_preset), true, p)
                            .on_click(cx.listener(|this, _, window, cx| this.preset_command(EffectsModel::new_preset, window, cx))),
                    )
                    .child(
                        preset_button("effects-preset-remove", i::MINUS, tr(s::ImageEffectsWindow_Remove_preset))
                            .when(has_preset, |d| d.on_click(cx.listener(|this, _, window, cx| this.preset_command(EffectsModel::remove_preset, window, cx)))),
                    )
                    .child(
                        preset_button("effects-preset-duplicate", i::COPY, tr(s::ImageEffectsWindow_Duplicate_preset))
                            .when(has_preset, |d| d.on_click(cx.listener(|this, _, window, cx| this.preset_command(EffectsModel::duplicate_preset, window, cx)))),
                    )
                    .child(preset_button("effects-preset-up", i::ARROW_UP, tr(s::ImageEffectsWindow_Move_up)).when(has_preset, |d| d.on_click(moved(-1))))
                    .child(preset_button("effects-preset-down", i::ARROW_DOWN, tr(s::ImageEffectsWindow_Move_down)).when(has_preset, |d| d.on_click(moved(1)))),
            )
            .child(div().mt(px(gaps[0])).child(self.combo_box(ComboId::Preset, items, selected, tr(s::ImageEffectsWindow_Presets), 290.0, p, window, cx)))
            .child(
                fields::text_box_with(has_preset, p)
                    .mt(px(gaps[1]))
                    .relative()
                    .child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(fields::input(&self.preset_name).disabled(!has_preset), tr(s::ImageEffectsWindow_Preset_name)), &self.preset_name))
                    .children(fields::watermark(&self.preset_name, tr(s::ImageEffectsWindow_Preset_name), 8.0, cx)),
            )
    }

    fn on_list_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.model.effects().len();
        if count == 0 || e.keystroke.modifiers.modified() {
            return;
        }
        let current = self.model.selected_effect_index();
        if e.keystroke.key == "space" && current.is_some() {
            // The item's check box toggles with Space.
            if let Some(effect) = self.model.effect_mut() {
                let on = effect.enabled();
                effect.set_enabled(!on);
            }
            self.options_changed(window, cx);
            cx.stop_propagation();
            return;
        }
        let Some(target) = sharex_ui::focus::list_step(&e.keystroke.key, false, count, current) else { return };
        if current != Some(target) {
            sharex_ui::focus::moved_without_adorner(window, cx);
        }
        self.select_effect(target, window, cx);
        self.list_scroll.scroll_to_item(target);
        cx.stop_propagation();
    }

    /// The Effects panel: the heading and Refresh preview, the custom name box, the list and its six buttons.
    fn effects_panel(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let hover = hsla(p.control_background_hover);
        let focused = sharex_ui::focus::keyboard_focused(&self.list_focus, window, cx);
        let selected = self.model.selected_effect_index();
        let effects = self.model.effects();
        let mut rows = sharex_ui::a11y::list_box(div().id("effects-list"), effects.len())
            .map(|d| sharex_ui::focus::list_area(d, &self.list_focus))
            .track_scroll(&self.list_scroll)
            .on_key_down(cx.listener(Self::on_list_key_down))
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col();
        for (index, effect) in effects.iter().enumerate() {
            let is_selected = selected == Some(index);
            let name = effect.display_name();
            let enabled = effect.enabled();
            let view = cx.entity().downgrade();
            rows = rows.child(
                // `ListBox.compact ListBoxItem`: padding 4,0, at least 32 high; a check box and the name.
                sharex_ui::a11y::OptionA11y::new(name.clone(), index, is_selected, is_selected && focused)
                    .apply(div().id(("effects-item", index)))
                    .map(sharex_ui::focus::list_item)
                    .relative()
                    .flex_none()
                    .min_h(px(32.0))
                    .px(px(4.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when(is_selected, |d| d.bg(sharex_ui::accent_gradient(p)))
                    .when(!is_selected, |d| d.hover(move |s| s.bg(hover)))
                    .child(sharex_ui::form::check_box(("effects-enabled", index), name.clone(), enabled, true, p, move |on, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            if let Some(effect) = this.model.preset_mut().and_then(|p| p.effects.get_mut(index)) {
                                effect.set_enabled(on);
                            }
                            this.options_changed(window, cx);
                        });
                    // In the item template the check box has no margin: it is the item's 32px high (UIA 28 x 32).
                    }).my(px(0.0)).max_w(px(28.0)).overflow_hidden())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(hsla(if is_selected { p.accent_foreground } else { p.text }))
                            .child(name),
                    )
                    // `ShareX.BoxShadow.Accent.Outline`: the selected fill is outlined inside in `Accent.Border` (as the
                    // settings tree draws it), under the focus ring.
                    .when(is_selected, |d| d.child(div().absolute().inset_0().rounded(px(4.0)).scaled_border(1.0).border_color(hsla(p.accent_border))))
                    .when(focused && is_selected, |d| d.child(combo::focus_ring(p)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        if this.model.selected_effect_index() != Some(index) {
                            sharex_ui::focus::moved_without_adorner(window, cx);
                        }
                        window.focus(&this.list_focus, cx);
                        this.select_effect(index, window, cx);
                    })),
            );
        }
        let has_effect = selected.is_some();
        // `IsEnabled="{Binding HasSelectedPreset}"` on Add effect and Clear effects.
        let has_preset = self.model.has_preset();
        let mut add = div().relative().flex_1().child(
            picker_button("effects-add", i::PLUS, tr(s::ImageEffectsWindow_Add_effect), has_preset, p).when(has_preset, |d| {
                d.on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
                    if sharex_ui::dismiss::just_closed("effects-add-menu", e) {
                        return;
                    }
                    this.open_combo = None;
                    this.picker = None;
                    this.close_gradient(window, cx);
                    this.open_add_menu(window, cx);
                }))
            }),
        );
        if let Some(menu) = &self.add_menu {
            // `PlacementMode.BottomEdgeAlignedLeft`.
            add = add.child(div().absolute().top(px(40.0)).left_0().child(sharex_ui::dismiss::popup(gpui::anchored().snap_to_window_with_margin(px(4.0)).child(menu.clone())).with_priority(3)));
        }
        // Six `*` columns, each with a 36px button at its left (a `Button` is left aligned, not stretched).
        let effect_button = |id: &'static str, key: &'static str, tip: &'static str, f: fn(&mut EffectsModel)| {
            div().flex_1().child(
                picker_button(id, key, tip, has_effect, p).when(has_effect, |d| d.on_click(cx.listener(move |this, _, window, cx| this.command(f, window, cx)))),
            )
        };
        // `RowDefinitions="Auto,Auto,*,Auto" RowSpacing="10"`: the heading row and the name box placed as Avalonia's
        // `Grid` rounds them; the list starts 96 down, a whole device pixel at every scale.
        let gaps = row_gaps(&[36.0, 40.0, 0.0]);
        tool_panel(p)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div().flex().items_center().child(div().flex_1().child(section_heading(tr(s::ImageEffectsWindow_Effects), p))).child(
                    picker_button("effects-refresh", i::REFRESH, tr(s::ImageEffectsWindow_Refresh_preview), true, p)
                        .on_click(cx.listener(|this, _, window, cx| this.queue_preview(window, cx))),
                ),
            )
            .child(
                fields::text_box_with(has_effect, p)
                    .mt(px(gaps[0]))
                    .relative()
                    .child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(fields::input(&self.effect_name).disabled(!has_effect), tr(s::ImageEffectsWindow_Custom_effect_name)), &self.effect_name))
                    .children(fields::watermark(&self.effect_name, tr(s::ImageEffectsWindow_Custom_effect_name), 8.0, cx)),
            )
            .child(
                div()
                    .mt(px(gaps[1]))
                    .flex_1()
                    .min_h_0()
                    .relative()
                    // The `ListBox`'s own background, measured on the C# window as `Background.Menu` in both themes
                    // (#2B2B2B dark, #F2F2F2 light).
                    .bg(hsla(p.background_menu))
                    .child(rows.vertical_scroll_bar(&self.list_scroll, cx))
                    .when(focused && selected.is_none(), |d| d.child(combo::focus_ring(p))),
            )
            .child(
                div()
                    .mt(px(10.0))
                    .flex()
                    .gap(px(4.0))
                    .child(add)
                    .child(effect_button("effects-remove", i::MINUS, tr(s::ImageEffectsWindow_Remove_effect), EffectsModel::remove_effect))
                    .child(effect_button("effects-duplicate", i::COPY, tr(s::ImageEffectsWindow_Duplicate_effect), EffectsModel::duplicate_effect))
                    .child(effect_button("effects-up", i::ARROW_UP, tr(s::ImageEffectsWindow_Move_up), |m| m.move_effect(-1)))
                    .child(effect_button("effects-down", i::ARROW_DOWN, tr(s::ImageEffectsWindow_Move_down), |m| m.move_effect(1)))
                    .child(div().flex_1().child(
                        picker_button("effects-clear", i::ERASER, tr(s::ImageEffectsWindow_Clear_effects), has_preset, p)
                            .when(has_preset, |d| d.on_click(cx.listener(|this, _, window, cx| this.ask_clear(window, cx)))),
                    )),
            )
    }

    /// The preview: the image scaled down to fit (`Stretch="Uniform" StretchDirection="DownOnly"`) over the
    /// checkerboard, the busy bar along the top and the error at the bottom right.
    fn preview_panel(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div()
            .id("effects-preview")
            .size_full()
            .relative()
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(4.0))
            .overflow_hidden()
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.open_preview(cx)));
        // The `Border`'s `ShareX.Brush.Checkered` background, shown with or without an image. Its tiles start at the
        // border's outer edge, one border width before this canvas.
        let (base, alt) = (p.checker_base, p.checker_alt);
        let image = self.preview.as_ref().map(|preview| (preview.image.clone(), preview.width as f32, preview.height as f32));
        body = body.child(
            canvas(
                |_, _, _| (),
                move |bounds: Bounds<Pixels>, _, window: &mut Window, _: &mut App| {
                    let border = px(sharex_ui::border::width_at(1.0, window.scale_factor()));
                    fields::paint_checkered(bounds, point(bounds.origin.x - border, bounds.origin.y - border), base, alt, window);
                    if let Some((image, w, h)) = &image {
                        let (w, h) = (*w, *h);
                        let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                        // Down only: never larger than the image.
                        let (x, y, iw, ih) = if w <= bw && h <= bh {
                            (f32::from(bounds.origin.x) + (bw - w) / 2.0, f32::from(bounds.origin.y) + (bh - h) / 2.0, w, h)
                        } else {
                            image_bounds(f32::from(bounds.origin.x), f32::from(bounds.origin.y), bw, bh, w, h)
                        };
                        let target = Bounds::new(point(px(x), px(y)), size(px(iw), px(ih)));
                        let _ = window.paint_image(target, target, Corners::default(), image.clone(), 0, false);
                    }
                },
            )
            .absolute()
            .inset_0(),
        );
        if self.busy {
            body = body.child(
                div().absolute().top_0().left_0().right_0().h(px(4.0)).overflow_hidden().child(
                    div().absolute().top_0().h_full().w(relative(0.4)).bg(sharex_ui::accent_gradient(p)).with_animation(
                        "effects-preview-busy",
                        Animation::new(Duration::from_millis(1500)).repeat(),
                        |d, t| d.left(relative(-0.4 + 1.4 * t)),
                    ),
                ),
            );
        }
        if !self.error.trim().is_empty() {
            body = body.child(
                div()
                    .absolute()
                    .right(px(8.0))
                    .bottom(px(8.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(4.0))
                    .bg(hsla(p.background_panel))
                    .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.task_cancel_border)).child(self.error.clone())),
            );
        }
        div().flex_1().min_w_0().min_h_0().child(body)
    }

    /// The bottom row: Open image and Load from clipboard (Tool mode), Package preset and Image effects page on the
    /// left; Save image and Upload image (Tool mode) or Continue (Editor mode), and Close or Cancel on the right.
    fn bottom_bar(&self, p: &Palette, cx: &mut Context<Self>) -> gpui::Div {
        let tool = self.mode == Mode::Tool;
        let close_text = if self.mode == Mode::Editor { tr(s::ImageEffectsWindow_Cancel) } else { tr(s::ImageEffectsWindow_Close) };
        let mut bar = div().flex().items_center().gap(px(8.0));
        if tool {
            bar = bar
                .child(bar_button("effects-open", i::FOLDER_OPEN, tr(s::ImageEffectsWindow_Open_image), p, cx).on_click(cx.listener(|this, _, window, cx| this.load_file(window, cx))))
                .child(
                    bar_button("effects-clipboard", i::CLIPBOARD_PASTE, tr(s::ImageEffectsWindow_Load_from_clipboard), p, cx)
                        .on_click(cx.listener(|this, _, window, cx| this.load_clipboard(window, cx))),
                );
        }
        bar = bar
            .child(
                bar_button_if("effects-package", i::PACKAGE, tr(s::ImageEffectsWindow_Package_preset), self.model.has_preset(), p, cx)
                    .when(self.model.has_preset(), |d| d.on_click(cx.listener(|this, _, window, cx| this.package(window, cx)))),
            )
            .child(bar_button("effects-help", i::EXTERNAL_LINK, tr(s::ImageEffectsWindow_Image_effects_page), p, cx).on_click(|_, _, _| sharex_core::shell::open_url(IMAGE_EFFECTS_PAGE)))
            .child(div().flex_1());
        if tool {
            bar = bar
                .child(bar_button("effects-save", i::SAVE, tr(s::ImageEffectsWindow_Save_image), p, cx).on_click(cx.listener(|this, _, window, cx| this.save(window, cx))))
                .child(bar_button("effects-upload", i::UPLOAD, tr(s::ImageEffectsWindow_Upload_image), p, cx).on_click(cx.listener(|this, _, window, cx| this.upload(window, cx))));
        }
        if self.mode == Mode::Editor {
            bar = bar.child(
                sharex_ui::a11y::name(dialog::button("effects-continue", p), tr(s::ImageEffectsWindow_Continue))
                    .track_focus(&self.continue_focus)
                    .child(tr(s::ImageEffectsWindow_Continue))
                    .on_click(cx.listener(|this, _, window, cx| this.close(true, window, cx))),
            );
        }
        bar.child(sharex_ui::a11y::name(dialog::button("effects-close", p), close_text).child(close_text).on_click(cx.listener(|this, _, window, cx| this.close(false, window, cx))))
    }
}

impl Render for ImageEffectsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        if !self.focus.contains_focused(window, cx) && window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        self.reload_if_changed(window, cx);
        let popups_open = self.open_combo.is_some() || self.picker.is_some() || self.gradient.is_some();
        div()
            .id("image-effects")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .relative()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                // `ColumnDefinitions="320,360,*"`.
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap(px(12.0))
                    .child(
                        div()
                            .w(px(320.0))
                            .flex_none()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .gap(px(12.0))
                            .child(self.presets_panel(&p, window, cx))
                            .child(self.effects_panel(&p, window, cx)),
                    )
                    .child(div().w(px(360.0)).flex_none().min_h_0().child(tool_panel(&p).size_full().child(self.options_panel(&p, window, cx))))
                    .child(self.preview_panel(&p, cx)),
            )
            .child(self.bottom_bar(&p, cx))
            // The Add effect menu is a `ContextMenu` (`OnAddEffectClick`): the press that closes it goes on.
            .when(self.add_menu.is_some(), |d| {
                let e = cx.entity().downgrade();
                d.child(dismiss_layer(sharex_ui::dismiss::Kind::ContextMenu, move |_, cx| {
                    let _ = e.update(cx, |v, cx| {
                        v.add_menu = None;
                        cx.notify();
                    });
                }))
            })
            .when(popups_open, |d| {
                let e = cx.entity().downgrade();
                d.child(dismiss_layer(sharex_ui::dismiss::Kind::Popup, move |w, cx| {
                    let _ = e.update(cx, |v, cx| {
                        let key = match (&v.open_combo, &v.picker, &v.gradient) {
                            (Some(combo), _, _) => combo.id().to_string(),
                            (None, Some(open), _) => match open.stop {
                                None => format!("effects-color-{}", open.row),
                                Some(i) => format!("effects-stop-{}-{i}", open.row),
                            },
                            (None, None, Some(g)) => format!("effects-gradient-{}", g.row),
                            _ => String::new(),
                        };
                        sharex_ui::dismiss::closed_by_press(key, w.mouse_position());
                        // One level at a time: a combo box or a picker in the gradient editor closes first.
                        if v.open_combo.is_some() {
                            v.open_combo = None;
                        } else if v.picker.is_some() {
                            v.picker = None;
                        } else {
                            v.close_gradient(w, cx);
                        }
                        cx.notify();
                    });
                }))
            })
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| this.on_drop(paths, window, cx)))
    }
}
