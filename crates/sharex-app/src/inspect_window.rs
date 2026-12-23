//! The Inspect window (`ShareX.Tools/Tools/InspectWindow/InspectWindowWindow.axaml`): pick a window or a control on
//! screen, or choose a window from the list, to see its handle, title, class, process, rectangles and styles; a
//! top-level window's always-on-top and opacity can be changed. Every call opens a new window
//! (`ToolsIntegration.ShowInspectWindowWindow`).
//!
//! Other applications' windows are read on Windows, macOS and X11 (see `sharex_tools::inspect_window`), as
//! sharex-session's plan for the window list says. A Wayland session has no backend yet, so the window opens there with
//! an empty list and without the Pick buttons (D153).

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::tool_style::panel;
use crate::platform;
use gpui::component::input::{Textarea, TextareaState};
use gpui::component::Sizable as _;
use gpui::{
    canvas, div, fill, img, point, prelude::FluentBuilder, px, size, AnyWindowHandle, App, AppContext, Bounds, Context,
    DispatchPhase, Entity, FocusHandle, FontWeight, HitboxBehavior, ImageSource, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseUpEvent, ParentElement, Render, RenderImage, SharedString, StatefulInteractiveElement, Styled, Task, TitlebarOptions,
    Window, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions,
};
use sharex_capture::{MonitorInfo, PixelRect};
use sharex_session::{Backend, Feature, Overrides, SessionProfile};
use sharex_icons::app as i;
use sharex_l10n::{tools as t, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_tools::inspect_window::{self as iw, Handle, ListedWindow, StyleRows, WindowDetails};
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::fields::{by_value, combo, toolbar_button};
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::{hsla, icon, Theme};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

/// `InspectWindowProperty`: a label and its read-only value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Property {
    pub name: &'static str,
    pub value: String,
    pub multiline: bool,
}

/// The properties `UpdateWindowInfo` lists, in order: the ten of a Win32 window; on X11 the instance name after the
/// class name, and the window type and state atoms in place of the styles; on macOS no styles (D141, D153).
pub fn properties(d: &WindowDetails) -> Vec<Property> {
    properties_for(d, iw::style_rows())
}

fn properties_for(d: &WindowDetails, rows: StyleRows) -> Vec<Property> {
    let rectangle_format = tr(t::InspectWindowViewModel_Rectangle_format);
    let p = |name, value: String| Property { name: tr(name), value, multiline: false };
    let lines = |name, value: String| Property { name: tr(name), value, multiline: true };
    let mut list = vec![
        p(t::InspectWindowViewModel_Window_handle, iw::format_handle(d.handle)),
        p(t::InspectWindowViewModel_Window_title, d.title.clone()),
        p(t::InspectWindowViewModel_Class_name, d.class_name.clone()),
    ];
    if rows == StyleRows::X11 {
        list.push(p(t::InspectWindowViewModel_Instance_name, d.instance_name.clone()));
    }
    list.extend([
        p(t::InspectWindowViewModel_Process_name, d.process_name.clone()),
        p(t::InspectWindowViewModel_Process_file_name, d.process_file_name.clone()),
        p(t::InspectWindowViewModel_Process_identifier, d.process_id.map(|id| id.to_string()).unwrap_or_default()),
        p(t::InspectWindowViewModel_Window_rectangle, iw::format_rectangle(d.rectangle, rectangle_format)),
        p(t::InspectWindowViewModel_Client_rectangle, iw::format_rectangle(d.client_rectangle, rectangle_format)),
    ]);
    match rows {
        StyleRows::Win32 => list.extend([
            lines(t::InspectWindowViewModel_Window_styles, iw::format_window_styles(d.style)),
            lines(t::InspectWindowViewModel_Extended_window_styles, iw::format_window_styles(d.ex_style)),
        ]),
        StyleRows::X11 => list.extend([
            lines(t::InspectWindowViewModel_Window_type, d.window_types.join("\n")),
            lines(t::InspectWindowViewModel_Window_state, d.window_states.join("\n")),
        ]),
        StyleRows::None => {}
    }
    list
}

/// `ClipboardText`: each property's name and value on two lines, a blank line between properties.
pub fn clipboard_text(properties: &[Property]) -> String {
    properties.iter().map(|p| format!("{}\n{}", p.name, p.value)).collect::<Vec<_>>().join("\n\n")
}

/// `SelectedTitle`.
pub fn selected_title(d: &WindowDetails) -> String {
    if d.title.trim().is_empty() { tr(t::InspectWindowViewModel_Untitled_window).to_string() } else { d.title.clone() }
}

/// `SelectedSubtitle`: the process and class names, or whichever of them is known.
pub fn selected_subtitle(d: &WindowDetails) -> String {
    match (d.process_name.trim().is_empty(), d.class_name.trim().is_empty()) {
        (true, _) => d.class_name.clone(),
        (false, true) => d.process_name.clone(),
        (false, false) => format!("{}  |  {}", d.process_name, d.class_name),
    }
}

/// Opens an Inspect window.
pub fn show(cx: &mut App) {
    // 940x650, MinWidth 800, MinHeight 540, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(940.0), px(650.0)), cx);
    let title = SharedString::from(tr(t::InspectWindowWindow_ShareX_Inspect_Window));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(800.0), px(540.0))),
        is_resizable: true,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        cx.new(|cx| {
            let mut this = InspectWindow {
                own_handle: platform::system_handle(window),
                lists_windows: lists_windows(),
                windows: Vec::new(),
                list_load: None,
                jobs: VecDeque::new(),
                working: false,
                selected: None,
                picking: false,
                list_open: false,
                shown: None,
                target: None,
                focus,
            };
            // `SetIgnoredWindowHandle` loads the list once at the start, so the closed list takes Down and typing.
            this.reload_window_list(window, cx);
            this
        })
    });
    sharex_ui::open_detached(opened, "Inspect window", cx);
}

/// The Select window list's key for `sharex_ui::dismiss`.
const LIST_POPUP: &str = "InspectWindowList";

/// A row of the Select window list, with its icon ready to draw.
struct ListItem {
    window: ListedWindow,
    icon: Option<Arc<RenderImage>>,
}

/// A property with the read-only text box that shows its value.
struct PropertyView {
    property: Property,
    text: Entity<TextareaState>,
}

/// The inspected window or control.
struct Target {
    handle: Handle,
    is_top_level: bool,
    title: String,
    subtitle: String,
    icon: Option<Arc<RenderImage>>,
    properties: Vec<PropertyView>,
    is_top_most: bool,
    /// The opacity in percent (`Opacity`).
    opacity: f32,
}

pub struct InspectWindow {
    /// This window, left out of the list and never inspected (`_ignoredWindowHandle`).
    own_handle: Handle,
    /// Whether this session can read other applications' windows ([`lists_windows`]).
    lists_windows: bool,
    windows: Vec<ListItem>,
    /// Reads the list in the background; dropped (cancelled) when a new read starts.
    list_load: Option<Task<()>>,
    /// The reads and changes of windows still to run in the background ([`queue_job`]), and whether one is running.
    jobs: VecDeque<Job>,
    working: bool,
    /// The window the last read was asked for, and whether it is a top-level window: Refresh reads it again, and a read
    /// of another window that ends later isn't shown.
    selected: Option<(Handle, bool)>,
    /// Whether a pick runs: a second click on Pick window, while this window is still on screen (a window manager that
    /// doesn't minimize it), starts no second set of pickers.
    picking: bool,
    list_open: bool,
    /// The row of the list the shown window was picked from: the list shows it while closed. C#'s `SelectWindow` clears
    /// `SelectedListItem` inside its own change, which the `ComboBox` ignores, so it keeps showing the row until the
    /// list reloads (it opens again) or a pick selects another window.
    shown: Option<usize>,
    target: Option<Target>,
    focus: FocusHandle,
}

fn render_image(image: &image::RgbaImage) -> Arc<RenderImage> {
    sharex_editor::surface::render_image(image, 0, 0, image.width(), image.height())
}

impl InspectWindow {
    /// `ReloadWindowList`, at the start and when the list opens. The windows and their icons are read in the background, because asking
    /// a busy window for its icon can wait up to a second.
    fn reload_window_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_window_list(window);
        if !self.lists_windows {
            return;
        }
        let own_handle = self.own_handle;
        let listed = sharex_ui::large_stack::spawn("inspect-windows", move || iw::visible_windows(own_handle));
        self.list_load = Some(cx.spawn_in(window, async move |this, cx| {
            let listed = listed.await.unwrap_or_else(|e| {
                log::error!("{e}");
                Vec::new()
            });
            let _ = this.update_in(cx, |this, window, cx| {
                this.clear_window_list(window);
                this.windows = listed
                    .into_iter()
                    .map(|w| {
                        let icon = w.icon.as_ref().map(render_image);
                        ListItem { window: w, icon }
                    })
                    .collect();
                cx.notify();
            });
        }));
    }

    fn clear_window_list(&mut self, window: &mut Window) {
        self.shown = None;
        for item in self.windows.drain(..) {
            if let Some(icon) = item.icon {
                let _ = window.drop_image(icon);
            }
        }
    }

    fn toggle_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list_open = !self.list_open;
        if self.list_open {
            self.reload_window_list(window, cx);
        }
        cx.notify();
    }

    /// `SelectWindow`: whether it selected the window.
    fn select_window(&mut self, handle: Handle, is_top_level: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if handle == 0 || handle == self.own_handle || !self.lists_windows {
            return false;
        }
        self.update_window_info(handle, is_top_level, window, cx);
        true
    }

    /// The list's row `index` was picked: its window is selected and the closed list shows the row.
    fn select_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(handle) = self.windows.get(index).map(|w| w.window.handle) else { return };
        if self.select_window(handle, true, window, cx) {
            self.shown = Some(index);
        }
    }

    /// `UpdateWindowInfo`: reads the window again and shows it. The window is read in the background: on X11 every
    /// property is a round trip to the X server, and the icon can be megabytes.
    fn update_window_info(&mut self, handle: Handle, is_top_level: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Some((handle, is_top_level));
        self.run(Job::Read { handle, is_top_level }, window, cx);
        // The settings of the window shown hide until this read lands (`settings`).
        cx.notify();
    }

    /// Queues `job` and starts the background worker that runs the queue in order, unless it is running.
    fn run(&mut self, job: Job, window: &mut Window, cx: &mut Context<Self>) {
        queue_job(&mut self.jobs, job);
        if self.working {
            return;
        }
        self.working = true;
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(Some(job)) = this.update(cx, |this, _| {
                let job = this.jobs.pop_front();
                this.working = job.is_some();
                job
            }) {
                match job {
                    Job::Read { handle, is_top_level } => {
                        let Ok((d, icon)) = sharex_ui::large_stack::spawn("inspect-window-details", move || (iw::details(handle), iw::icon(handle))).await else {
                            continue;
                        };
                        let _ = this.update_in(cx, |this, window, cx| {
                            if this.selected.is_some_and(|(h, _)| h == handle) {
                                this.show_window_info(handle, is_top_level, &d, icon, window, cx);
                            }
                        });
                    }
                    Job::TopMost(handle, value) => {
                        if let Err(e) = cx.background_executor().spawn(async move { iw::set_top_most(handle, value) }).await {
                            log::warn!("Failed to change window topmost state: {e:#}");
                        }
                        // ShareX ignores what `SetWindowPos` returns and shows the window's state either way.
                        let _ = this.update_in(cx, |this, window, cx| {
                            if this.selected.is_some_and(|(h, _)| h == handle) {
                                this.refresh(window, cx);
                            }
                        });
                    }
                    Job::Opacity(handle, percent) => {
                        let alpha = iw::opacity_alpha(percent);
                        if let Err(e) = cx.background_executor().spawn(async move { iw::set_opacity(handle, alpha) }).await {
                            log::warn!("Failed to change window opacity: {e:#}");
                        }
                    }
                }
            }
        })
        .detach();
    }

    fn show_window_info(
        &mut self,
        handle: Handle,
        is_top_level: bool,
        d: &WindowDetails,
        icon: Option<image::RgbaImage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(old) = self.target.take().and_then(|t| t.icon) {
            let _ = window.drop_image(old);
        }
        let (top_most, opacity) = waiting_changes(&self.jobs, handle);
        let properties = properties(d)
            .into_iter()
            .map(|property| {
                let value = property.value.clone();
                let text = cx.new(|cx| sharex_ui::scroll_bar::text_area(TextareaState::new(window, cx).soft_wrap(false).default_value(value)));
                PropertyView { property, text }
            })
            .collect();
        self.target = Some(Target {
            handle,
            is_top_level,
            title: selected_title(d),
            subtitle: selected_subtitle(d),
            icon: icon.as_ref().map(render_image),
            properties,
            // A change still waiting shows as asked: it lands after this read.
            is_top_most: top_most.unwrap_or(d.top_most),
            opacity: opacity.unwrap_or_else(|| iw::opacity_percent(d.opacity)),
        });
        cx.notify();
    }

    /// `Refresh`: the window selected last, which may not be the one shown yet while its read is waiting.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((handle, is_top_level)) = self.selected {
            self.update_window_info(handle, is_top_level, window, cx);
        }
    }

    /// Whether `target` is the window selected last (its read has ended).
    fn shows_selected(&self, target: &Target) -> bool {
        self.selected == Some((target.handle, target.is_top_level))
    }

    /// The shown target when it is `handle`, a top-level window, and the window selected last: the one whose settings
    /// a control drawn for `handle` may change.
    fn settings_target(&mut self, handle: Handle) -> Option<&mut Target> {
        let selected = self.selected;
        self.target.as_mut().filter(|t| t.handle == handle && t.is_top_level && selected == Some((t.handle, t.is_top_level)))
    }

    /// `OnIsTopMostChanged` for the window the switch was drawn for, in the background: on X11 the window manager takes
    /// a moment to change the state.
    fn set_top_most(&mut self, handle: Handle, value: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.settings_target(handle) else { return };
        t.is_top_most = value;
        self.run(Job::TopMost(handle, value), window, cx);
        cx.notify();
    }

    /// `OnOpacityChanged` for the window the slider was drawn for, in the background.
    fn set_opacity(&mut self, handle: Handle, value: f32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.settings_target(handle) else { return };
        t.opacity = value;
        self.run(Job::Opacity(handle, value), window, cx);
        cx.notify();
    }

    fn copy_all(&self) {
        let Some(t) = &self.target else { return };
        let properties: Vec<Property> = t.properties.iter().map(|p| p.property.clone()).collect();
        if let Err(e) = crate::tasks::copy_text(&clipboard_text(&properties)) {
            log::warn!("copying the window information failed: {e:#}");
        }
    }

    /// `StartPicking`: hides this window and covers every screen with a picker; a click selects what is under it.
    fn start_picking(&mut self, top_level: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.picking {
            return;
        }
        self.picking = true;
        self.list_open = false;
        let this = cx.entity().downgrade();
        let own = window.window_handle();
        let ignored = self.own_handle;
        platform::set_window_visible(window, false, cx);
        let instruction = tr(if top_level { t::InspectWindowPickerOverlay_Click_window } else { t::InspectWindowPickerOverlay_Click_control });
        // `CompletePicking` and `CancelPicking`: the pickers are hidden by then, so the point finds the window below. It
        // is looked for in the background, as the details are.
        let done = move |point: Option<(i32, i32)>, cx: &mut App| {
            let found = cx.background_executor().spawn(async move { point.map_or(0, |(x, y)| iw::window_at_point(x, y, top_level, ignored)) });
            cx.spawn(async move |cx| {
                let handle = found.await;
                cx.update(|cx| {
                    let _ = own.update(cx, |_, window, cx| {
                        platform::set_window_visible(window, true, cx);
                        window.activate_window();
                        if let Some(this) = this.upgrade() {
                            this.update(cx, |this, cx| {
                                this.picking = false;
                                if this.select_window(handle, top_level, window, cx) {
                                    this.shown = None;
                                }
                            });
                        }
                    });
                });
            })
            .detach();
        };
        // Without a compositor the pickers' shade would hide the screen (their transparent pixels are drawn opaque), so
        // they draw a capture of it under the shade. The capture waits for the windows the Inspect window covered to
        // draw themselves again: without a compositor the X server keeps no copy of them.
        if sharex_ui::native::transparent_windows() {
            cx.defer(move |cx| pick_point(instruction, None, cx, done));
            return;
        }
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(BACKDROP_DELAY).await;
            let screens = sharex_ui::large_stack::spawn("inspect-backdrop", backdrop_screens).await.ok();
            // No pickers for an Inspect window closed meanwhile (a window manager that doesn't minimize it leaves it
            // on screen, where it can be closed).
            if cx.update(|cx| own.update(cx, |_, _, _| ()).is_ok()) {
                cx.update(|cx| pick_point(instruction, screens, cx, done));
            }
        })
        .detach();
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.key == "escape" && self.list_open {
            self.list_open = false;
            cx.notify();
            cx.stop_propagation();
        }
    }

    /// The top bar: Pick window, Pick control (where there are controls to pick) and the Select window list.
    fn toolbar(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // `SelectWindow` clears `SelectedListItem`, so the list never has a selection.
        let names: Vec<SharedString> = self.windows.iter().map(|w| SharedString::from(w.window.display_name())).collect();
        let set_open = by_value(cx, |this: &mut Self, open: bool, window, cx| {
            if open != this.list_open {
                this.toggle_list(window, cx);
            }
        });
        // Selecting leaves the list as it is: Enter closes it through `set_open`, and typing keeps it open with its
        // rows.
        let select = by_value(cx, move |this: &mut Self, index: usize, window, cx| this.select_row(index, window, cx));
        let keys = ComboKeys::new(self.list_open, names, None, set_open, select);
        // Named after its watermark, as it has no label (D034).
        let trigger = match self.shown.and_then(|i| self.windows.get(i)) {
            Some(item) => shown_combo(item, p),
            None => combo("inspect-window-list", None, tr(t::InspectWindowWindow_Select_window), true, p),
        };
        let trigger = sharex_ui::a11y::name(trigger, tr(t::InspectWindowWindow_Select_window)).on_click(cx.listener(|this, e, window, cx| {
            // The press that closed the list (outside it) must not open it again.
            if !this.list_open && sharex_ui::dismiss::just_closed(LIST_POPUP, e) {
                return;
            }
            this.toggle_list(window, cx)
        }));
        let (trigger, list_keys) = combo::attach("inspect-window-list", trigger, keys, p, window, cx);
        // A `ComboBox` keeps its default `HorizontalAlignment.Left`, so it is as wide as its watermark; its drop-down is
        // as wide as its widest row, at least the box's width, centred under it (`PlacementMode.Bottom`).
        let mut list = div().relative().flex_none().child(trigger);
        if self.list_open {
            list = list.child(
                div()
                    .absolute()
                    .top(px(42.0))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(sharex_ui::dismiss::popup(self.window_list(p, list_keys, cx)).with_priority(3)),
            );
        }
        panel(p)
            .p(px(12.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            // Not where this session can't read other applications' windows (Wayland, D153).
            .when(self.lists_windows, |bar| {
                bar.child(
                    toolbar_button("pick-window", i::REGION, tr(t::InspectWindowWindow_Pick_window), false, true, p)
                        .on_click(cx.listener(|this, _, window, cx| this.start_picking(true, window, cx))),
                )
            })
            // Not where there are no controls to pick inside a window (X11, D153).
            .when(self.lists_windows && iw::can_pick_controls(), |bar| {
                bar.child(
                    toolbar_button("pick-control", i::POINTER, tr(t::InspectWindowWindow_Pick_control), false, true, p)
                        .on_click(cx.listener(|this, _, window, cx| this.start_picking(false, window, cx))),
                )
            })
            .child(list)
    }

    /// The open drop-down of the Select window list: each window's 20px icon (or the window glyph) and its name.
    fn window_list(&self, p: &Palette, keys: combo::ListKeys, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let hover = hsla(p.control_background_hover);
        // The rows are the scrolling element's own children, so the keyboard highlight can scroll to them.
        let mut rows = div().id("inspect-window-list-popup").track_scroll(&keys.scroll).flex().flex_col();
        for (index, item) in self.windows.iter().enumerate() {
            let glyph = match &item.icon {
                Some(image) => img(ImageSource::Render(image.clone())).size(px(20.0)).into_any_element(),
                None => icon(i::WINDOW, 14.0, p.text_secondary).into_any_element(),
            };
            rows = rows.child(
                div()
                    .id(("inspect-window-item", index))
                    .relative()
                    .flex_none()
                    // `ComboBoxItem`: padding 10,8 and no space between the rows (36px apart, measured), 16px in
                    // from the drop-down's edge.
                    .mx(px(5.0))
                    // The list's 4px top padding (see below).
                    .when(index == 0, |d| d.mt(px(4.0)))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(hsla(p.text))
                    .hover(move |s| s.bg(hover))
                    .child(div().size(px(20.0)).flex_none().flex().items_center().justify_center().child(glyph))
                    .child(div().min_w_0().truncate().child(item.window.display_name()))
                    .when(keys.ring && keys.highlight == Some(index), |d| d.child(combo::focus_ring(p)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.list_open = false;
                        this.select_row(index, window, cx);
                    })),
            );
        }
        // The border is the frame's, and the 4px above the rows is the first row's margin: GPUI counts a scrolling
        // element's border and top padding into what it can scroll once more, which let four rows scroll by a few
        // pixels and showed a bar.
        let rows = rows
            .vertical_scroll_bar(&keys.scroll, cx)
            // `MaxDropDownHeight`, less the border.
            .max_h(px(198.0))
            .overflow_y_scroll()
            .pb(px(4.0));
        div()
            .occlude()
            .on_mouse_down_out(cx.listener(|this, e: &MouseDownEvent, _, cx| {
                // Only a left press can reach the combo's click, which must then leave the list closed.
                if e.button == MouseButton::Left {
                    sharex_ui::dismiss::closed_by_press(LIST_POPUP, e.position);
                }
                this.list_open = false;
                cx.notify();
            }))
            .flex_none()
            .min_w_full()
            .bg(hsla(p.background_menu))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(4.0))
            // No shadow: C#'s `ComboBox` popup sets no `BoxShadow`, as `form::combo_list` (#1751).
            .child(rows)
    }

    /// The selected target's card: icon, title, subtitle and the Window or Control badge.
    fn summary(&self, p: &Palette) -> impl IntoElement + use<> {
        let (title, subtitle) = match &self.target {
            Some(t) => (t.title.clone(), t.subtitle.clone()),
            None => (tr(t::InspectWindowViewModel_No_target_selected).to_string(), tr(t::InspectWindowViewModel_Pick_target).to_string()),
        };
        let glyph = match self.target.as_ref().and_then(|t| t.icon.clone()) {
            Some(image) => img(ImageSource::Render(image)).size(px(16.0)).into_any_element(),
            None => icon(i::WINDOW, 16.0, p.text_secondary).into_any_element(),
        };
        let badge = self.target.as_ref().map(|t| {
            div()
                .bg(hsla(p.control_background))
                .scaled_border(1.0)
                .border_color(hsla(p.border))
                .rounded(px(4.0))
                .px(px(7.0))
                .py(px(3.0))
                // Avalonia rounds the line up: the badge is 26px high (measured).
                .line_height(px(18.0))
                .font_weight(FontWeight::NORMAL)
                .child(tr(if t.is_top_level { t::InspectWindowViewModel_Window } else { t::InspectWindowViewModel_Control }))
        });
        panel(p)
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().size(px(16.0)).flex_none().flex().items_center().justify_center().child(glyph))
                    .child(section_heading(title).min_w_0().line_clamp(3)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(5.0))
                    .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(subtitle))
                    .children(badge),
            )
    }

    /// Window settings, for a top-level window: Always on top and Opacity. Not where they can't change another
    /// application's window (macOS, #1138).
    fn settings(&self, p: &Palette, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        // Not while another window's read is waiting: the settings would change the window shown, not the one selected.
        let t = self.target.as_ref().filter(|t| t.is_top_level && iw::can_change_windows() && self.shows_selected(t))?;
        let (handle, top_most, opacity) = (t.handle, t.is_top_most, t.opacity);
        // Each control changes the window it was drawn for, which a later frame may no longer show.
        let on_opacity = sharex_ui::fields::by_value(cx, move |this: &mut Self, v: f32, window, cx| this.set_opacity(handle, v, window, cx));
        Some(
            panel(p)
                .p(px(16.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(section_heading(tr(t::InspectWindowWindow_Window_settings).to_string()))
                .child(
                    // `ToggleSwitch` with the same On and Off content beside the switch.
                    // Keyed by the window, so a press on one window's switch ends when another is shown.
                    sharex_ui::form::switch_with_content(
                        ("always-on-top", handle as u64),
                        tr(t::InspectWindowWindow_Always_on_top),
                        // SemiBold, as the C# switch draws its content (measured), whatever its `FontWeight`.
                        div().font_weight(FontWeight::SEMIBOLD).child(tr(t::InspectWindowWindow_Always_on_top)),
                        top_most,
                        true,
                        p,
                        cx.listener(move |this, _, window, cx| this.set_top_most(handle, !top_most, window, cx)),
                    ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                // The row is 18px high in the C# window (measured).
                                .h(px(18.0))
                                .flex()
                                .items_center()
                                .font_weight(FontWeight::NORMAL)
                                .child(div().flex_1().text_color(hsla(p.text_secondary)).child(tr(t::InspectWindowWindow_Opacity)))
                                .child(format!("{opacity:.0}%")),
                        )
                        // Fluent's horizontal slider: 50px high with its own 2px track, as on the Image watermark window.
                        .child(
                            // Keyed by the window, so a drag on one window's slider ends when another is shown.
                            sharex_ui::slider::Slider::new(("opacity", handle as u64), opacity, 10.0, 100.0)
                                .name(tr(t::InspectWindowWindow_Opacity))
                                .step(10.0)
                                .width(266.0)
                                .height(50.0)
                                .track(sharex_ui::slider::fluent_track(p))
                                .track_height(2.0)
                                .on_change(on_opacity),
                        ),
                ),
        )
    }

    /// Window information: the header with Copy all and Refresh, then the properties or the empty state.
    fn information(&self, theme: &Theme, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = &theme.palette;
        let has_selection = self.target.is_some();
        let header = div()
            .m(px(12.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(section_heading(tr(t::InspectWindowWindow_Window_information).to_string()).flex_1())
            .child(
                toolbar_button("copy-all", i::COPY, tr(t::InspectWindowWindow_Copy_all), false, has_selection, p)
                    .when(has_selection, |b| b.on_click(cx.listener(|this, _, _, _| this.copy_all()))),
            )
            .child(
                toolbar_button("refresh", i::REFRESH, tr(t::InspectWindowWindow_Refresh), false, has_selection, p)
                    .when(has_selection, |b| b.on_click(cx.listener(|this, _, window, cx| this.refresh(window, cx)))),
            );
        let details_scroll = sharex_ui::focus::keyed_scroll("inspect-window-details", window, cx);
        let app: &App = cx;
        let body = match &self.target {
            Some(target) => div()
                .id("inspect-window-details")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&details_scroll)
                .flex()
                .flex_col()
                .children(target.properties.iter().map(|view| detail(view, theme, app)))
                .vertical_scroll_bar(&details_scroll, cx)
                .into_any_element(),
            None => div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .child(icon(i::INSPECT_WINDOW, 48.0, p.text_secondary))
                .child(
                    div()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(hsla(p.text_secondary))
                        .child(tr(t::InspectWindowWindow_Pick_a_target_to_inspect_its_window_properties)),
                )
                .into_any_element(),
        };
        panel(p)
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(header)
            .child(div().flex_1().min_h_0().mx(px(12.0)).mb(px(12.0)).child(body))
    }
}

/// `TextBlock.section-heading`: 15px.
fn section_heading(text: String) -> gpui::Div {
    div().text_size(px(15.0)).child(text)
}

/// Consolas 13 lines in the value boxes.
const VALUE_LINE_HEIGHT: f32 = 15.0;

/// The closed Select window list showing the row it was picked from: the row's 20px icon (or the window glyph) and
/// name as in the list (`ItemTemplate`, `ColumnSpacing` 8), in the box `fields::combo` draws.
fn shown_combo(item: &ListItem, p: &Palette) -> gpui::Stateful<gpui::Div> {
    let hover = hsla(p.control_background_hover);
    let glyph = match &item.icon {
        Some(image) => img(ImageSource::Render(image.clone())).size(px(20.0)).into_any_element(),
        None => icon(i::WINDOW, 14.0, p.text_secondary).into_any_element(),
    };
    div()
        .id("inspect-window-list")
        .h(px(40.0))
        .pl(px(8.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .rounded(px(4.0))
        .scaled_border(1.0)
        .border_color(hsla(p.border))
        .bg(hsla(p.control_background))
        .hover(move |s| s.bg(hover))
        .cursor_pointer()
        .font_weight(FontWeight::NORMAL)
        .text_color(hsla(p.text))
        .child(div().size(px(20.0)).flex_none().flex().items_center().justify_center().child(glyph))
        .child(div().whitespace_nowrap().child(item.window.display_name()))
        .child(div().w(px(38.0)).flex_none().flex().justify_center().child(icon(i::CHEVRON_DOWN, 14.0, p.text)))
}

/// One property: its `row-label` name above a read-only `TextBox.detail-value` (Consolas, padding 10,8, min height
/// 40), 5 apart, 10 below.
fn detail(view: &PropertyView, theme: &Theme, cx: &App) -> impl IntoElement {
    let p = &theme.palette;
    let lines = if view.property.multiline { view.property.value.lines().count().max(1) } else { 1 };
    let text_height = lines as f32 * VALUE_LINE_HEIGHT;
    div()
        .mb(px(10.0))
        .flex()
        .flex_col()
        .gap(px(5.0))
        // The label's row is 18px high in the C# window (the rows are 73px apart, measured).
        .child(div().h(px(18.0)).font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(view.property.name))
        .child(
            // The extra-small textarea pads its text 4 left and right, so 6 more makes ShareX's 10.
            div()
                .min_h(px(40.0))
                .px(px(6.0))
                .py(px(8.0))
                .flex()
                .when(!view.property.multiline, |d| d.items_center())
                .bg(hsla(p.control_background))
                .scaled_border(1.0)
                .border_color(hsla(p.border))
                .rounded(px(4.0))
                .text_font(crate::main_window::monospace_font())
                .text_size(px(13.0))
                .font_weight(FontWeight::NORMAL)
                .text_color(hsla(p.text))
                .child(sharex_ui::text_menu::frame(true))
                .child(sharex_ui::form::focused_text_box(&gpui::Focusable::focus_handle(&view.text, cx), true, p))
                .child(
                    div().w_full().h(px(text_height)).child(
                        sharex_ui::text_area::clipped(gpui::component::Size::XSmall, sharex_ui::text_menu::textarea(Textarea::new(&view.text)
                            .appearance(false)
                            // Named after the property above it (D034).
                            .aria_label(view.property.name)
                            .readonly(true)
                            .with_size(gpui::component::Size::XSmall)
                            .text_size(px(13.0))
                            .line_height(px(VALUE_LINE_HEIGHT))
                            .h_full(), &view.text)),
                    ),
                ),
        )
}

impl Render for InspectWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let settings = self.settings(&p, cx);
        div()
            .id("inspect-window")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .child(
                div()
                    .size_full()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(self.toolbar(&p, window, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .gap(px(12.0))
                            .child(div().w(px(300.0)).flex_none().flex().flex_col().gap(px(12.0)).child(self.summary(&p)).children(settings))
                            .child(self.information(&theme, window, cx)),
                    ),
            )
    }
}

/// Whether this session can read other applications' windows: sharex-session's plan for the window list (R003 §6
/// rule 4) starts with the system's own API (Windows, macOS) or X11's EWMH lists. A Wayland session has no backend
/// yet, even when ShareX runs under XWayland, whose lists miss every Wayland window.
fn lists_windows() -> bool {
    let plan = sharex_session::plan(&SessionProfile::detect(), &Overrides::from_process());
    lists_windows_with(plan.get(Feature::WindowList).first().copied())
}

/// [`lists_windows`] for the plan's first window list backend.
fn lists_windows_with(first: Option<Backend>) -> bool {
    matches!(first, Some(Backend::Native | Backend::X11Ewmh))
}

/// How long the pickers wait, without a compositor, for the windows the Inspect window covered to draw themselves
/// again before the screen is captured for their backdrop (estimated: a redraw after an expose takes a frame or two).
const BACKDROP_DELAY: Duration = Duration::from_millis(150);

/// A read or a change of a window, which the Inspect window runs in the background one at a time, in order: a change
/// lands before a later read, and two changes land in the order they were asked.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Job {
    Read { handle: Handle, is_top_level: bool },
    TopMost(Handle, bool),
    /// The opacity in percent.
    Opacity(Handle, f32),
}

/// Adds `job` to the waiting `jobs`. A read replaces any read still waiting and goes last, after every change asked
/// before it. A change replaces the same change of the same window still waiting, where that one is, so a slider drag
/// writes only its latest value and keeps its place before a read asked after it.
fn queue_job(jobs: &mut VecDeque<Job>, job: Job) {
    let same = |j: &Job| match (j, &job) {
        (Job::Read { .. }, Job::Read { .. }) => true,
        (Job::TopMost(a, _), Job::TopMost(b, _)) | (Job::Opacity(a, _), Job::Opacity(b, _)) => a == b,
        _ => false,
    };
    match job {
        Job::Read { .. } => {
            jobs.retain(|j| !same(j));
            jobs.push_back(job);
        }
        Job::TopMost(..) | Job::Opacity(..) => match jobs.iter_mut().find(|j| same(j)) {
            Some(waiting) => *waiting = job,
            None => jobs.push_back(job),
        },
    }
}

/// The always-on-top state and opacity still waiting to be written to `handle`, which a read shows in place of what
/// it read.
fn waiting_changes(jobs: &VecDeque<Job>, handle: Handle) -> (Option<bool>, Option<f32>) {
    let mut changes = (None, None);
    for job in jobs {
        match *job {
            Job::TopMost(h, value) if h == handle => changes.0 = Some(value),
            Job::Opacity(h, percent) if h == handle => changes.1 = Some(percent),
            _ => {}
        }
    }
    changes
}

/// The monitors and each one's capture, for pickers that draw the screen under their shade, read and converted in
/// the background.
type PickerScreens = anyhow::Result<(Vec<MonitorInfo>, Vec<Option<Arc<RenderImage>>>)>;

/// [`PickerScreens`]: the monitors at the system's own bounds, and the desktop captured once and cut per monitor.
fn backdrop_screens() -> PickerScreens {
    let monitors = picker_monitors()?;
    let screen = bounding_rect(monitors.iter().map(|m| m.bounds)).and_then(|rect| match sharex_capture::capture_rect(rect) {
        Ok(image) => Some((rect, image)),
        Err(e) => {
            log::warn!("capturing the screen for the window picker failed: {e:#}");
            None
        }
    });
    let backdrops = monitors.iter().map(|m| screen.as_ref().and_then(|s| crop_monitor(s, m.bounds)).as_ref().map(render_image)).collect();
    Ok((monitors, backdrops))
}

/// The monitors the pickers cover, at the system's own bounds where it has them apart from the capture crate's (X11's
/// RandR), so a picker covers its whole monitor and its backdrop starts at the monitor's first column.
fn picker_monitors() -> anyhow::Result<Vec<MonitorInfo>> {
    let mut monitors = sharex_capture::monitors()?;
    if let Some(exact) = sharex_ui::native::exact_monitor_rects() {
        for m in &mut monitors {
            m.bounds = snap_to_exact(m.bounds, &exact);
        }
    }
    Ok(monitors)
}

/// `bounds` replaced by the system's rectangle for the same monitor (x, y, width, height), where one is within the few
/// pixels the capture crate's rounding through a fractional scale can be off by.
fn snap_to_exact(bounds: PixelRect, exact: &[(i32, i32, i32, i32)]) -> PixelRect {
    const SLACK: i32 = 3;
    let near = |a: i32, b: i32| (a - b).abs() <= SLACK;
    exact
        .iter()
        .find(|&&(x, y, w, h)| near(x, bounds.x) && near(y, bounds.y) && near(w, bounds.width as i32) && near(h, bounds.height as i32))
        .map_or(bounds, |&(x, y, w, h)| PixelRect { x, y, width: w.max(0) as u32, height: h.max(0) as u32 })
}

/// The smallest rectangle around every one of `rects`.
fn bounding_rect(rects: impl Iterator<Item = PixelRect>) -> Option<PixelRect> {
    let (left, top, right, bottom) = rects
        .filter(|r| r.width > 0 && r.height > 0)
        .map(|r| (r.x, r.y, r.x + r.width as i32, r.y + r.height as i32))
        .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))?;
    Some(PixelRect { x: left, y: top, width: (right - left) as u32, height: (bottom - top) as u32 })
}

/// The part of the desktop capture `screen` (its rectangle and image) that `monitor` shows, as large as the monitor. A
/// monitor the capture covers only in part (at a fractional scale the capture can place a monitor a pixel off) gets
/// that part at its place, and the rest stays transparent; one it doesn't cover at all gets none.
fn crop_monitor(screen: &(PixelRect, image::RgbaImage), monitor: PixelRect) -> Option<image::RgbaImage> {
    let (rect, image) = screen;
    let left = monitor.x.max(rect.x);
    let top = monitor.y.max(rect.y);
    let right = (monitor.x + monitor.width as i32).min(rect.x + image.width() as i32);
    let bottom = (monitor.y + monitor.height as i32).min(rect.y + image.height() as i32);
    if right <= left || bottom <= top {
        return None;
    }
    let part = image::imageops::crop_imm(image, (left - rect.x) as u32, (top - rect.y) as u32, (right - left) as u32, (bottom - top) as u32).to_image();
    if part.dimensions() == (monitor.width, monitor.height) {
        return Some(part);
    }
    let mut whole = image::RgbaImage::new(monitor.width, monitor.height);
    image::imageops::replace(&mut whole, &part, i64::from(left - monitor.x), i64::from(top - monitor.y));
    Some(whole)
}

/// Called with the picked desktop pixel, or `None` when picking was cancelled.
type PickDone = Box<dyn FnOnce(Option<(i32, i32)>, &mut App)>;

/// `InspectWindowPickerOverlay`, one per screen: a light shade with the instruction at the top, over which a left
/// click picks the point under the pointer and a right click or Esc cancels.
struct Picker {
    monitors: Vec<MonitorInfo>,
    /// Which monitor each window covers.
    slots: HashMap<gpui::WindowId, (usize, AnyWindowHandle)>,
    instruction: &'static str,
    focus: FocusHandle,
    done: Option<PickDone>,
    /// Each monitor's capture, drawn under the shade where windows can't be transparent (X11 without a compositor).
    backdrops: Vec<Option<Arc<RenderImage>>>,
    /// The keyboard the focused picker took on X11 (an override-redirect window nobody gives it, so Esc would reach the
    /// window that had it, the main window, whose Esc closes it), given back as the pickers close.
    keyboard: Option<sharex_ui::native::TakenKeyboard>,
    /// Ends the pick when the system closes one of the pickers.
    close_watch: Option<gpui::Subscription>,
}

/// The overlay's shade: the window and its grid each paint `#19000000`.
const SHADE_ALPHA: u8 = 48;

impl Picker {
    /// The desktop pixel under a point of one of the overlays: the event's point from the overlay's origin, which on
    /// X11 the X server tells (the overlay is moved onto its monitor's corner as it opens, as GPUI opens it 2 pixels to
    /// the right), and elsewhere is its monitor's.
    fn to_screen(&self, window: &Window, p: gpui::Point<gpui::Pixels>) -> Option<(i32, i32)> {
        let (monitor, _) = self.slots.get(&window.window_handle().window_id())?;
        let m = self.monitors[*monitor].bounds;
        let (x, y) = sharex_ui::native::window_origin(window).unwrap_or((m.x, m.y));
        let s = window.scale_factor();
        Some((x + (f32::from(p.x) * s).round() as i32, y + (f32::from(p.y) * s).round() as i32))
    }

    /// Hides and closes every overlay, then reports the point.
    fn complete(&mut self, point: Option<(i32, i32)>, cx: &mut Context<Self>) {
        let Some(done) = self.done.take() else { return };
        let handles: Vec<AnyWindowHandle> = self.slots.values().map(|(_, h)| *h).collect();
        let keyboard = self.keyboard.take();
        cx.defer(move |cx| {
            for h in handles {
                let _ = h.update(cx, |_, window, _| {
                    // At once: `done` reads the window under the point right after.
                    platform::hide_window_now(window);
                    window.remove_window();
                });
            }
            if let Some(keyboard) = keyboard {
                keyboard.give_back();
            }
            done(point, cx);
        });
    }

    fn on_mouse_up(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e.button {
            MouseButton::Left => {
                let point = self.to_screen(window, e.position);
                self.complete(point, cx);
            }
            MouseButton::Right => self.complete(None, cx),
            _ => {}
        }
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.key == "escape" {
            self.complete(None, cx);
        }
    }
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let entity = cx.entity();
        let backdrop = self
            .slots
            .get(&window.window_handle().window_id())
            .and_then(|(monitor, _)| self.backdrops.get(*monitor).cloned().flatten())
            .map(|image| img(ImageSource::Render(image)).absolute().inset_0().size_full());
        let surface = canvas(
            move |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                window.paint_quad(fill(bounds, hsla(Rgba8::BLACK.with_alpha(SHADE_ALPHA))));
                // `StandardCursorType.Cross`: the picker keeps the system crosshair.
                window.set_cursor_style(sharex_ui::cursor::system_crosshair(), &hitbox);
                let v = entity;
                window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        v.update(cx, |this, cx| this.on_mouse_up(e, window, cx));
                    }
                });
            },
        )
        .absolute()
        .inset_0();
        div()
            .id("inspect-window-picker")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .relative()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::NORMAL)
            .text_color(hsla(p.text))
            .children(backdrop)
            .child(surface)
            .child(
                div().absolute().top(px(16.0)).left_0().right_0().flex().justify_center().child(
                    panel(&p)
                        .px(px(18.0))
                        .py(px(12.0))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        // The icon sets no `Foreground`, so it takes the window's: Fluent's white on dark, black on
                        // light (measured 255 beside the 216 text).
                        .child(icon(i::CROSSHAIR, 20.0, if p.is_dark() { Rgba8::rgb(0xFFFFFF) } else { Rgba8::rgb(0x000000) }))
                        .child(self.instruction),
                ),
            )
    }
}

/// Covers every screen with a picker and calls `done` with the clicked desktop pixel, or `None` when cancelled,
/// once the pickers are hidden. When the pickers cannot be opened, `done` gets `None` right away. `screens` are the
/// monitors with a capture of each for the pickers to draw under their shade, where windows can't be transparent;
/// without them the monitors are read here.
fn pick_point(
    instruction: &'static str,
    screens: Option<PickerScreens>,
    cx: &mut App,
    done: impl FnOnce(Option<(i32, i32)>, &mut App) + 'static,
) {
    let screens = screens.unwrap_or_else(|| picker_monitors().map(|m| {
        let none = vec![None; m.len()];
        (m, none)
    }));
    let (mut monitors, backdrops) = match screens {
        Ok((m, b)) if !m.is_empty() => (m, b),
        Ok(_) => return done(None, cx),
        Err(e) => {
            log::error!("opening the window picker failed: {e:#}");
            return done(None, cx);
        }
    };
    sharex_region::overlay::monitors_in_gpui_units(&mut monitors, cx);
    let pointer = sharex_capture::cursor_position();
    let focused = pointer.and_then(|(x, y)| monitors.iter().position(|m| m.bounds.contains(x, y))).unwrap_or(0);
    let state = cx.new(|cx| Picker {
        monitors: monitors.clone(),
        slots: HashMap::new(),
        instruction,
        focus: cx.focus_handle(),
        done: Some(Box::new(done)),
        backdrops,
        keyboard: None,
        close_watch: None,
    });
    let displays = cx.displays();
    let mut opening = Vec::new();
    for (index, monitor) in monitors.iter().enumerate() {
        let (x, y, w, h) = monitor.logical;
        let display = displays.iter().find(|d| {
            let b = d.bounds();
            (f32::from(b.origin.x) - x).abs() < 2.0 && (f32::from(b.origin.y) - y).abs() < 2.0 && (f32::from(b.size.width) - w).abs() < 2.0 && (f32::from(b.size.height) - h).abs() < 2.0
        });
        let bounds = display.map(|d| d.bounds()).unwrap_or_else(|| Bounds::new(point(px(x), px(y)), size(px(w), px(h))));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            focus: index == focused,
            show: true,
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            display_id: display.map(|d| d.id()),
            window_background: WindowBackgroundAppearance::Transparent,
            app_id: Some("ShareX".into()),
            ..Default::default()
        };
        let s = state.clone();
        let task: gpui::Task<anyhow::Result<WindowHandle<Picker>>> = cx.open_window(options, move |window, cx| {
            // The slot before the window's first frame, which GPUI draws as it opens: without it that frame has no
            // backdrop and nothing asks for the next.
            let any = window.window_handle();
            s.update(cx, |st, _| {
                st.slots.insert(any.window_id(), (index, any));
            });
            let rect = monitor_rect(&s, index, cx);
            platform::make_menu_popup(window, index == focused, Some(rect), cx);
            sharex_ui::native::place_popup_exactly(window, rect);
            if index == focused {
                let focus = s.read(cx).focus.clone();
                window.focus(&focus, cx);
                let keyboard = sharex_ui::native::take_overlay_keyboard(window, cx);
                s.update(cx, |st, _| st.keyboard = keyboard);
            }
            s.clone()
        });
        opening.push(task);
    }
    // GPUI opens the windows asynchronously; each joins the picker as it opens.
    cx.spawn(async move |cx| {
        for task in opening {
            let opened = task.await;
            cx.update(|cx| match opened {
                // The pick ended before this window opened: it goes, with the keyboard it may have taken.
                Ok(handle) if state.read(cx).done.is_none() => {
                    let keyboard = state.update(cx, |st, _| {
                        st.slots.remove(&handle.window_id());
                        st.keyboard.take()
                    });
                    if let Some(keyboard) = keyboard {
                        keyboard.give_back();
                    }
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                }
                Ok(_) => {}
                Err(e) => {
                    // Close the pickers already open and give the Inspect window back.
                    log::error!("opening the window picker failed: {e:#}");
                    state.update(cx, |st, cx| st.complete(None, cx));
                }
            });
        }
        cx.update(|cx| {
            // The system can close one picker by itself (Alt+F4, monitor unplugged): the pick is cancelled, or the
            // Inspect window would stay hidden. `complete` takes `done` first, so its own closes are ignored.
            let watched = state.downgrade();
            let subscription = cx.on_window_closed(move |cx, id| {
                let _ = watched.update(cx, |st, cx| {
                    if st.slots.contains_key(&id) {
                        st.complete(None, cx);
                    }
                });
            });
            state.update(cx, |st, _| st.close_watch = Some(subscription));
        });
    })
    .detach();
}

/// A monitor's desktop rectangle as `make_menu_popup` takes it.
fn monitor_rect(state: &Entity<Picker>, index: usize, cx: &App) -> (i32, i32, i32, i32) {
    let b = state.read(cx).monitors[index].bounds;
    (b.x, b.y, b.width as i32, b.height as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_tools::inspect_window::Rect;

    fn notepad() -> WindowDetails {
        WindowDetails {
            handle: 0x2A0F12,
            title: "Untitled - Notepad".into(),
            class_name: "Notepad".into(),
            process_name: "notepad".into(),
            process_file_name: "notepad.exe".into(),
            process_id: Some(4242),
            rectangle: Rect { x: 100, y: 50, width: 800, height: 600 },
            client_rectangle: Rect::default(),
            style: 0x16CF_0000,
            ex_style: 0x0000_0100,
            top_most: false,
            opacity: 255,
            ..Default::default()
        }
    }

    #[test]
    fn lists_the_ten_properties() {
        let list = properties_for(&notepad(), StyleRows::Win32);
        let names: Vec<&str> = list.iter().map(|p| p.name).collect();
        assert_eq!(
            names,
            [
                "Window handle",
                "Window title",
                "Class name",
                "Process name",
                "Process file name",
                "Process identifier",
                "Window rectangle",
                "Client rectangle",
                "Window styles",
                "Extended window styles"
            ]
        );
        assert_eq!(list[0].value, "0x002A0F12");
        assert_eq!(list[5].value, "4242");
        assert_eq!(list[6].value, "X: 100  Y: 50  |  Width: 800  Height: 600");
        assert_eq!(list[7].value, "");
        assert!(list[8].multiline && list[9].multiline && !list[0].multiline);
        assert_eq!(list[9].value, "WS_EX_WINDOWEDGE");
    }

    #[test]
    fn lists_an_x11_windows_class_instance_type_and_state() {
        let d = WindowDetails {
            handle: 0x0040_000A,
            title: "xterm".into(),
            class_name: "XTerm".into(),
            instance_name: "xterm".into(),
            process_name: "xterm".into(),
            process_file_name: "xterm".into(),
            process_id: Some(4242),
            rectangle: Rect { x: 9, y: 26, width: 484, height: 316 },
            client_rectangle: Rect { x: 10, y: 48, width: 482, height: 293 },
            window_types: vec!["_NET_WM_WINDOW_TYPE_NORMAL".into()],
            window_states: vec!["_NET_WM_STATE_ABOVE".into(), "_NET_WM_STATE_FOCUSED".into()],
            opacity: 255,
            ..Default::default()
        };
        let list = properties_for(&d, StyleRows::X11);
        let rows: Vec<(&str, &str, bool)> = list.iter().map(|p| (p.name, p.value.as_str(), p.multiline)).collect();
        assert_eq!(
            rows,
            [
                ("Window handle", "0x0040000A", false),
                ("Window title", "xterm", false),
                ("Class name", "XTerm", false),
                ("Instance name", "xterm", false),
                ("Process name", "xterm", false),
                ("Process file name", "xterm", false),
                ("Process identifier", "4242", false),
                ("Window rectangle", "X: 9  Y: 26  |  Width: 484  Height: 316", false),
                ("Client rectangle", "X: 10  Y: 48  |  Width: 482  Height: 293", false),
                ("Window type", "_NET_WM_WINDOW_TYPE_NORMAL", true),
                ("Window state", "_NET_WM_STATE_ABOVE\n_NET_WM_STATE_FOCUSED", true),
            ]
        );
        assert!(clipboard_text(&list).ends_with("Window state\n_NET_WM_STATE_ABOVE\n_NET_WM_STATE_FOCUSED"));
        // macOS: no style rows at all.
        let mac: Vec<&str> = properties_for(&notepad(), StyleRows::None).iter().map(|p| p.name).collect();
        assert_eq!(mac.len(), 8);
        assert_eq!(mac.last(), Some(&"Client rectangle"));
    }

    #[test]
    fn copies_names_and_values() {
        let list = vec![
            Property { name: "Window handle", value: "0x00000010".into(), multiline: false },
            Property { name: "Window styles", value: "WS_POPUP\nWS_VISIBLE".into(), multiline: true },
        ];
        assert_eq!(clipboard_text(&list), "Window handle\n0x00000010\n\nWindow styles\nWS_POPUP\nWS_VISIBLE");
    }

    #[test]
    fn titles_and_subtitles() {
        let mut d = notepad();
        assert_eq!(selected_title(&d), "Untitled - Notepad");
        assert_eq!(selected_subtitle(&d), "notepad  |  Notepad");
        d.title = " ".into();
        assert_eq!(selected_title(&d), "Untitled window");
        d.process_name.clear();
        assert_eq!(selected_subtitle(&d), "Notepad");
        d.process_name = "notepad".into();
        d.class_name.clear();
        assert_eq!(selected_subtitle(&d), "notepad");
    }

    /// The first window list backend sharex-session plans for a session with these variables.
    fn first_backend(os: sharex_session::Os, vars: &[(&str, &str)]) -> Option<Backend> {
        let env = sharex_session::Environment {
            variables: vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            ..Default::default()
        };
        let profile = SessionProfile::from_environment(os, &env);
        sharex_session::plan(&profile, &Overrides::default()).get(Feature::WindowList).first().copied()
    }

    #[test]
    fn lists_windows_where_the_session_plans_a_window_list() {
        use sharex_session::Os;
        assert!(lists_windows_with(first_backend(Os::Windows, &[])));
        assert!(lists_windows_with(first_backend(Os::MacOs, &[])));
        assert!(lists_windows_with(first_backend(Os::Linux, &[("XDG_SESSION_TYPE", "x11"), ("DISPLAY", ":0")])));
        assert!(!lists_windows_with(first_backend(Os::Linux, &[("XDG_SESSION_TYPE", "wayland"), ("WAYLAND_DISPLAY", "wayland-0"), ("DISPLAY", ":0")])));
        // ShareX under XWayland (no WAYLAND_DISPLAY) in a Wayland session: its X server lists only the X clients.
        assert!(!lists_windows_with(first_backend(Os::Linux, &[("XDG_SESSION_TYPE", "wayland"), ("DISPLAY", ":0")])));
        assert!(!lists_windows_with(None));
    }

    #[test]
    fn crops_each_monitor_out_of_the_desktop_capture() {
        let left = PixelRect { x: -1920, y: 120, width: 1920, height: 1080 };
        let right = PixelRect { x: 0, y: 0, width: 2560, height: 1440 };
        let all = bounding_rect([left, right].into_iter()).unwrap();
        assert_eq!(all, PixelRect { x: -1920, y: 0, width: 4480, height: 1440 });
        assert_eq!(bounding_rect(std::iter::empty()), None);
        let mut image = image::RgbaImage::new(all.width, all.height);
        image.put_pixel(0, 120, image::Rgba([1, 2, 3, 255]));
        image.put_pixel(1920, 0, image::Rgba([4, 5, 6, 255]));
        image.put_pixel(1920, 1439, image::Rgba([7, 8, 9, 255]));
        let screen = (all, image);
        let l = crop_monitor(&screen, left).unwrap();
        assert_eq!((l.width(), l.height(), l.get_pixel(0, 0).0), (1920, 1080, [1, 2, 3, 255]));
        let r = crop_monitor(&screen, right).unwrap();
        assert_eq!((r.width(), r.height(), r.get_pixel(0, 0).0), (2560, 1440, [4, 5, 6, 255]));
        // A monitor the capture doesn't cover has no backdrop.
        assert_eq!(crop_monitor(&screen, PixelRect { x: 2560, y: 0, width: 100, height: 100 }), None);
        // One the capture ends a row short of keeps the rows it has, at their place.
        let low = crop_monitor(&screen, PixelRect { x: 0, y: 1, width: 2560, height: 1440 }).unwrap();
        assert_eq!((low.width(), low.height()), (2560, 1440));
        assert_eq!(low.get_pixel(0, 1438).0, [7, 8, 9, 255]);
        assert_eq!(low.get_pixel(0, 1439).0, [0, 0, 0, 0]);
    }

    #[test]
    fn runs_changes_in_order_before_later_reads() {
        let (a, b) = (0xA, 0xB);
        let read = |handle| Job::Read { handle, is_top_level: true };
        let mut jobs = VecDeque::new();
        // On, then off before the first ran: one change, the last one, where the first was.
        queue_job(&mut jobs, Job::TopMost(a, true));
        queue_job(&mut jobs, read(a));
        queue_job(&mut jobs, Job::TopMost(a, false));
        assert_eq!(jobs, [Job::TopMost(a, false), read(a)]);
        // A slider drag writes its latest value; another window's opacity keeps its own place.
        queue_job(&mut jobs, Job::Opacity(a, 80.0));
        queue_job(&mut jobs, Job::Opacity(b, 40.0));
        queue_job(&mut jobs, Job::Opacity(a, 60.0));
        assert_eq!(jobs, [Job::TopMost(a, false), read(a), Job::Opacity(a, 60.0), Job::Opacity(b, 40.0)]);
        // A new read replaces the waiting one and runs after every change asked before it.
        queue_job(&mut jobs, read(b));
        assert_eq!(jobs, [Job::TopMost(a, false), Job::Opacity(a, 60.0), Job::Opacity(b, 40.0), read(b)]);
        // What a read shows for `a` while its changes still wait.
        assert_eq!(waiting_changes(&jobs, a), (Some(false), Some(60.0)));
        assert_eq!(waiting_changes(&jobs, 0xC), (None, None));
    }

    #[test]
    fn snaps_monitors_to_the_systems_bounds() {
        // Two 2560px monitors at 150%: the capture crate gets 2559 for the second's x and width.
        let exact = [(0, 0, 2560, 1440), (2560, 0, 2560, 1440)];
        let second = PixelRect { x: 2559, y: 0, width: 2559, height: 1440 };
        assert_eq!(snap_to_exact(second, &exact), PixelRect { x: 2560, y: 0, width: 2560, height: 1440 });
        // A monitor the system doesn't list nearby keeps its bounds.
        let other = PixelRect { x: 5120, y: 0, width: 1920, height: 1080 };
        assert_eq!(snap_to_exact(other, &exact), other);
    }
}
