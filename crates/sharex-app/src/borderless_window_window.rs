//! The Borderless window tool (`ShareX.Tools/Tools/BorderlessWindow/BorderlessWindowWindow.axaml`,
//! `BorderlessWindowViewModel`): a window picked from the list or typed by its title, made borderless and sized to its
//! monitor, or put back. The window calls are `sharex_tools::borderless_window`, on Windows only as in ShareX.

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::tool_style::{section_heading, tool_panel};
use crate::state::AppState;
use gpui::component::input::{Input, InputEvent, InputState};
use gpui::{
    div, img, prelude::FluentBuilder, px, size, App, AppContext, Context, Entity, FocusHandle, FontWeight, ImageSource,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, ParentElement, Render, RenderImage, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window,
};
use sharex_core::settings::{BorderlessWindowSettings, TaskSettings};
use sharex_icons::app as i;
use sharex_l10n::{tools as t, tr};
use sharex_theme::Palette;
use sharex_tools::borderless_window as bw;
use sharex_tools::inspect_window::{self as iw, Handle, ListedWindow};
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::controls::button_icon;
use sharex_ui::fields::by_value;
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::{dialog, fields, form, hsla, icon, Theme};
use std::sync::Arc;
use sharex_ui::text_undo::SetText as _;

const LIST_POPUP: &str = "BorderlessWindowList";

/// `TaskHelpers.OpenBorderlessWindow`: the window, with the task's tools settings.
pub fn show(task: &TaskSettings, cx: &mut App) {
    let settings = task.tools().borderless_window_settings;
    let task = task.clone();
    // Width 580 (MinWidth 520), the height of its content, not resizable, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(580.0), px(360.0)), cx);
    let title = SharedString::from(tr(t::BorderlessWindowWindow_ShareX_Borderless_Window));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        is_resizable: false,
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        let own: Handle = crate::platform::system_handle(window);
        cx.new(|cx| {
            let text = if settings.remember_window_title { settings.window_title.clone() } else { String::new() };
            let title_box = cx.new(|cx| InputState::new(window, cx).default_value(text));
            let sub = cx.subscribe(&title_box, |this: &mut BorderlessWindow, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    // `OnWindowTitleChanged`.
                    this.error.clear();
                    cx.notify();
                }
            });
            let mut this = BorderlessWindow { settings, task, own, windows: Vec::new(), list_load: None, list_open: false, selected: None, title_box, error: String::new(), focus: sharex_ui::focus::initial_focus(window, cx), _sub: sub };
            this.reload(window, cx);
            this
        })
    });
    sharex_ui::open_detached(opened, "Borderless window tool", cx);
}

/// `MakeActiveWindowBorderless`: the foreground window, with the task's Keep taskbar visible, or the error box
/// (`Exception.ShowError`) when that fails, as for a window of a program run as administrator, which the C# app doesn't
/// notice.
pub fn toggle_active_window(task: &TaskSettings, cx: &mut App) {
    let Some(backend) = bw::backend() else {
        log::warn!("making a window borderless is not available on this platform");
        return;
    };
    let h = bw::foreground_window();
    if h > 0 {
        match bw::manager().toggle(backend, h, task.tools().borderless_window_settings.exclude_taskbar_area) {
            // `MakeActiveWindowBorderless`: the ActionCompleted sound after the toggle.
            Ok(_) => crate::sound::play(sharex_core::NotificationSound::ActionCompleted, task),
            Err(e) => {
                log::error!("making the active window borderless failed: {e:#}");
                crate::message_box::show_over_active(crate::message_box::MessageBox::error(format!("{e:#}")), |_, _, _| {}, cx);
            }
        }
    }
}

struct Item {
    window: ListedWindow,
    icon: Option<Arc<RenderImage>>,
}

pub struct BorderlessWindow {
    settings: BorderlessWindowSettings,
    /// The task it was opened for: whose tools settings are edited, and its sound after a toggle.
    task: TaskSettings,
    own: Handle,
    windows: Vec<Item>,
    list_load: Option<Task<()>>,
    list_open: bool,
    /// `SelectedWindow`'s name.
    selected: Option<SharedString>,
    title_box: Entity<InputState>,
    /// `ErrorMessage`.
    error: String,
    focus: FocusHandle,
    _sub: Subscription,
}

impl BorderlessWindow {
    /// `ReloadWindowList`: at the start and when the list opens, read in the background (icons can be slow).
    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let own = self.own;
        // Only where Toggle can change a window (`bw::backend`, Windows): elsewhere (TL-07 n/a) the list would offer
        // windows it can't make borderless.
        let can_toggle = bw::backend().is_some();
        let listed = sharex_ui::large_stack::spawn("borderless-windows", move || if can_toggle { iw::visible_windows(own) } else { Vec::new() });
        self.list_load = Some(cx.spawn_in(window, async move |this, cx| {
            let listed = listed.await.unwrap_or_else(|e| {
                log::error!("{e}");
                Vec::new()
            });
            let _ = this.update_in(cx, |this, window, cx| {
                for item in this.windows.drain(..) {
                    if let Some(icon) = item.icon {
                        let _ = window.drop_image(icon);
                    }
                }
                this.windows = listed
                    .into_iter()
                    .map(|w| {
                        let icon = w.icon.as_ref().map(|image| sharex_editor::surface::render_image(image, 0, 0, image.width(), image.height()));
                        Item { window: w, icon }
                    })
                    .collect();
                this.selected = None;
                cx.notify();
            });
        }));
    }

    /// `OnSelectedWindowChanged`: the window's title goes into the box.
    fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.windows.get(index) else { return };
        self.selected = Some(item.window.display_name().into());
        let title = item.window.title.clone();
        self.title_box.set_text(title, window, cx);
        self.error.clear();
        self.list_open = false;
        cx.notify();
    }

    fn title(&self, cx: &App) -> String {
        self.title_box.read(cx).value().trim().to_string()
    }

    /// `SaveOptions`, into the tools settings the task uses (`ToolsSettingsReference`).
    fn save(&mut self, cx: &mut Context<Self>) {
        let settings = self.settings.clone();
        let tools = AppState::get_mut(cx).tools_owner_mut(&self.task).tools_settings.get_or_insert_with(Default::default);
        tools.borderless_window_settings = settings;
        cx.notify();
    }

    /// `Toggle`.
    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.title(cx);
        if title.is_empty() {
            return;
        }
        let result = match bw::backend() {
            Some(backend) => bw::manager().toggle_title(backend, &title, self.settings.exclude_taskbar_area),
            None => Err(anyhow::anyhow!("not available on this platform")),
        };
        match result {
            Ok(false) => self.error = tr(t::BorderlessWindowViewModel_Window_not_found).to_string(),
            Ok(true) => {
                self.settings.window_title = if self.settings.remember_window_title { title } else { String::new() };
                self.save(cx);
                self.error.clear();
                crate::sound::play(sharex_core::NotificationSound::ActionCompleted, &self.task);
                if self.settings.auto_close_window {
                    window.remove_window();
                    return;
                }
            }
            Err(e) => {
                log::warn!("failed to toggle borderless window state: {e:#}");
                self.error = tr(t::BorderlessWindowViewModel_Unable_to_toggle).replace("{0}", &sharex_core::text::sentence(&e.to_string()));
            }
        }
        cx.notify();
    }

    fn window_list(&self, p: &Palette, keys: combo::ListKeys, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let hover = hsla(p.control_background_hover);
        let mut rows = div().id("borderless-window-list-popup").track_scroll(&keys.scroll).flex().flex_col();
        for (index, item) in self.windows.iter().enumerate() {
            // `Image Width="16" Height="16"`, or the window glyph.
            let glyph = match &item.icon {
                Some(image) => img(ImageSource::Render(image.clone())).size(px(16.0)).into_any_element(),
                None => icon(i::WINDOW, 14.0, p.text_secondary).into_any_element(),
            };
            rows = rows.child(
                sharex_ui::a11y::OptionA11y::new(item.window.display_name(), index, false, keys.highlight == Some(index)).apply(div().id(("borderless-window-item", index)))
                    .relative()
                    .flex_none()
                    .mx(px(4.0))
                    .my(px(1.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(hsla(p.text))
                    .hover(move |s| s.bg(hover))
                    .child(div().size(px(16.0)).flex_none().flex().items_center().justify_center().child(glyph))
                    .child(div().min_w_0().truncate().child(item.window.display_name()))
                    .when(keys.ring && keys.highlight == Some(index), |d| d.child(combo::focus_ring(p)))
                    .on_click(cx.listener(move |this, _, window, cx| this.select(index, window, cx))),
            );
        }
        rows.vertical_scroll_bar_inside_border(&keys.scroll, 1.0, cx)
            .occlude()
            .on_mouse_down_out(cx.listener(|this, e: &MouseDownEvent, _, cx| {
                if e.button == MouseButton::Left {
                    sharex_ui::dismiss::closed_by_press(LIST_POPUP, e.position);
                }
                this.list_open = false;
                cx.notify();
            }))
            .min_w_full()
            .max_h(px(200.0))
            .overflow_y_scroll()
            .py(px(4.0))
            .bg(hsla(p.background_menu))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(6.0))
    }

    fn combo(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let names: Vec<SharedString> = self.windows.iter().map(|w| SharedString::from(w.window.display_name())).collect();
        let set_open = by_value(cx, |this: &mut Self, open: bool, window, cx| {
            if open != this.list_open {
                this.list_open = open;
                if open {
                    this.reload(window, cx);
                }
                cx.notify();
            }
        });
        let select = by_value(cx, |this: &mut Self, index: usize, window, cx| this.select(index, window, cx));
        let keys = ComboKeys::new(self.list_open, names, None, set_open, select);
        // `HorizontalAlignment` left: as wide as the selected window's name or the placeholder, plus 46px (measured: 130px
        // for "Select window"), the chevron 15.5px in from the right; the placeholder in #969696 (measured).
        let text = self.selected.clone().unwrap_or_else(|| tr(t::BorderlessWindowWindow_Select_window).into());
        let width = fields::watermark_text_width(&text, window, cx) + 46.0;
        let hover = hsla(p.control_background_hover);
        let trigger_box = div()
            .id("borderless-window-list")
            .h(px(40.0))
            .w(px(width))
            .max_w_full()
            .pl(px(8.0))
            .flex()
            .items_center()
            .rounded(px(4.0))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .bg(hsla(p.control_background))
            .hover(move |s| s.bg(hover))
            .cursor_pointer()
            .font_weight(FontWeight::NORMAL)
            .child(div().flex_1().min_w_0().truncate().text_color(hsla(if self.selected.is_some() { p.text } else { sharex_theme::Rgba8::rgb(0x969696) })).child(text))
            .child(div().w(px(30.0)).flex_none().flex().justify_center().child(icon(i::CHEVRON_DOWN, 14.0, p.text)));
        let trigger = sharex_ui::a11y::name(trigger_box, tr(t::BorderlessWindowWindow_Window_list))
            .on_click(cx.listener(|this, e, window, cx| {
                if !this.list_open && sharex_ui::dismiss::just_closed(LIST_POPUP, e) {
                    return;
                }
                // `DropDownOpened`: the list is read again.
                this.list_open = !this.list_open;
                if this.list_open {
                    this.reload(window, cx);
                }
                cx.notify();
            }));
        let (trigger, list_keys) = combo::attach("borderless-window-list", trigger, keys, p, window, cx);
        // The drop-down is as wide as its widest row, at least the box's width, centred under it (`PlacementMode.Bottom`).
        let mut el = div().relative().min_w_0().flex().child(trigger);
        if self.list_open {
            el = combo::with_drop_down(el, self.window_list(p, list_keys, cx), 3);
        }
        div().flex_1().min_w_0().flex().child(el)
    }

    /// A `*,Auto` row of text and a `ToggleSwitch` without its On and Off text, which keeps its 12px content margin.
    fn switch_row(&self, id: &'static str, label: &'static str, on: bool, f: fn(&mut BorderlessWindowSettings, bool), p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        form::switch_row(
            id,
            label,
            on,
            true,
            p,
            cx.listener(move |this, _, _, cx| {
                f(&mut this.settings, !on);
                this.save(cx);
            }),
        )
    }
}

/// `TextBlock.row-label` in the 100px column.
fn row_label(text: &'static str, p: &Palette) -> gpui::Div {
    div().w(px(100.0)).flex_none().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(text)
}

impl Render for BorderlessWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let can_toggle = !self.title(cx).is_empty();
        let title_box = fields::text_box(&p)
            .flex_1()
            .min_w_0()
            .h(px(44.0))
            .relative()
            .child(form::focused_text_box(&gpui::Focusable::focus_handle(&self.title_box, cx), true, &p))
            .child(div().flex_1().min_w_0().child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(&self.title_box).appearance(false).px_0(), tr(t::BorderlessWindowWindow_Window_title)), &self.title_box)))
            .children(fields::watermark(&self.title_box, tr(t::BorderlessWindowWindow_Enter_a_window_title_manually), 8.0, cx));
        let window_panel = tool_panel(&p)
            .flex()
            .flex_col()
            .child(section_heading(tr(t::BorderlessWindowWindow_Window), &p).mb(px(10.0)))
            .child(div().flex().items_center().gap(px(10.0)).child(row_label(tr(t::BorderlessWindowWindow_Window_list), &p)).child(self.combo(&p, window, cx)))
            .child(div().mt(px(10.0)).flex().items_center().gap(px(10.0)).child(row_label(tr(t::BorderlessWindowWindow_Window_title), &p)).child(title_box))
            .when(!self.error.is_empty(), |d| {
                d.child(div().ml(px(110.0)).mt(px(8.0)).font_weight(FontWeight::NORMAL).text_color(hsla(p.task_cancel_border)).child(sharex_ui::line_text::wrapping(self.error.clone())))
            });
        let s = &self.settings;
        let options_panel = tool_panel(&p)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(section_heading(tr(t::BorderlessWindowWindow_Options), &p))
            .child(self.switch_row("borderless-remember", tr(t::BorderlessWindowWindow_Remember_window_title), s.remember_window_title, |s, v| s.remember_window_title = v, &p, cx))
            .child(self.switch_row("borderless-auto-close", tr(t::BorderlessWindowWindow_Close_after_toggling), s.auto_close_window, |s, v| s.auto_close_window = v, &p, cx))
            .child(self.switch_row("borderless-keep-taskbar", tr(t::BorderlessWindowWindow_Keep_taskbar_visible), s.exclude_taskbar_area, |s, v| s.exclude_taskbar_area = v, &p, cx));
        let label = tr(t::BorderlessWindowWindow_Toggle_borderless);
        let toggle = sharex_ui::a11y::name(sharex_ui::controls::button_frame("borderless-toggle", &p, false, !can_toggle), label)
            .min_h(px(32.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(button_icon(i::RESIZE, 16.0, false, can_toggle, &p))
            .child(label)
            .when(can_toggle, |d| d.on_click(cx.listener(|this, _, window, cx| this.toggle(window, cx))));
        div()
            .id("borderless-window")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && this.list_open {
                    this.list_open = false;
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            .child(
                div()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(window_panel)
                    .child(options_panel)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            // `ColumnDefinitions="*,Auto"`, the hint not wrapped: a long one (German) is cut at the
                            // button, which always keeps its own width.
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(hsla(p.text_secondary))
                                    .child(tr(t::BorderlessWindowWindow_Toggle_again_to_restore_the_original_border_and_window_size)),
                            )
                            .child(toggle),
                    )
                    .child(dialog::size_to_content()),
            )
    }
}
