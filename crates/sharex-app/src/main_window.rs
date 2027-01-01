//! The main window (`MainWindow.axaml`): a 38px title bar with the theme, always on top and caption buttons, the
//! navigation panel on the left, and the tasks (or the hotkey panel when there are none) on the right.

mod combine;
mod drop;
mod preview;
mod selection;
mod task_bar;
mod task_list;
pub(crate) use task_list::{size_string, size_string_with};
pub(crate) mod task_menu;
pub(crate) mod thumbnails;

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use sharex_ui::tooltip::TooltipExt as _;
use crate::menus::{self, NavAction};
use crate::state::AppState;
use gpui::{
    div, img, prelude::FluentBuilder, px, size, AnyElement, App, AppContext, Context, DispatchPhase, DragMoveEvent, Entity, ExternalPaths, FontWeight, Global,
    ImageSource, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseUpEvent, ParentElement,
    Render, RenderImage, SharedString, StatefulInteractiveElement, Styled, TitlebarOptions, Window, WindowBounds, WindowControlArea, WindowHandle,
    WindowOptions,
};
use sharex_core::TaskViewMode;
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr};
use sharex_ui::dismiss::Kind as DismissKind;
use sharex_ui::flyout::{dismiss_layer, FlyoutMenu};
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::tool_grid::ToolGrid;
use sharex_ui::{hsla, icon, Theme};
use std::rc::Rc;
use std::sync::Arc;

/// The open navigation flyout: a menu, or the Tools grid.
enum NavFlyout {
    Menu(Entity<FlyoutMenu>),
    Grid(Entity<ToolGrid>),
}

impl NavFlyout {
    fn view(&self) -> gpui::AnyView {
        match self {
            NavFlyout::Menu(m) => m.clone().into(),
            NavFlyout::Grid(g) => g.clone().into(),
        }
    }
}

const TITLE_BAR_HEIGHT: f32 = 38.0;
const WINDOW_WIDTH: f32 = 900.0;

/// The open main window.
#[derive(Default)]
struct MainWindowGlobal {
    handle: Option<WindowHandle<MainWindow>>,
    /// Hidden for a capture started from it.
    hidden_for_capture: bool,
    /// The view of a window closed to the tray ([`CLOSES_TO_TRAY`]), for the window that opens next.
    closed_view: Option<ClosedView>,
    /// The xdg-activation token of a second launch that has to open the window ([`show_with_activation_token`]).
    activation_token: Option<String>,
}

/// What the window opened after one closed to the tray takes over from it, as a hidden window would still have it. Its
/// size and position come from the settings, and the tasks are the app's.
struct ClosedView {
    maximized: bool,
    topmost: bool,
    filter: task_bar::TaskFilter,
    search: String,
}

/// Whether closing to the tray closes the main window. On Linux a window can't be hidden: a minimized one keeps its
/// taskbar entry, and Hyprland ignores the request.
const CLOSES_TO_TRAY: bool = cfg!(all(unix, not(target_os = "macos")));

impl Global for MainWindowGlobal {}

/// The main window, while it is open (even hidden in the tray; not while it is closed to it, [`CLOSES_TO_TRAY`]).
fn main_window(cx: &App) -> Option<WindowHandle<MainWindow>> {
    cx.try_global::<MainWindowGlobal>().and_then(|g| g.handle)
}

pub struct MainWindow {
    flyout: Option<(usize, NavFlyout)>,
    message: Option<SharedString>,
    message_version: u64,
    /// The task thumbnail view: decoded thumbnails, the hover animation and the layout.
    thumbnails: thumbnails::ThumbnailView,
    /// The task list view: column widths, row cells and the scroll position.
    task_list: task_list::TaskListView,
    /// The bar above the tasks: the search and the view buttons.
    task_bar: task_bar::TaskBar,
    /// The selected tasks, which both views share.
    selection: selection::TaskSelection,
    /// The image preview beside the list view.
    preview: preview::PreviewPane,
    /// The open context menu (of the tasks or of the area beside them), where it was opened.
    task_area_menu: Option<(task_menu::MenuPlace, Entity<FlyoutMenu>)>,
    /// What the task menu keeps between uses.
    task_menu: task_menu::TaskMenuState,
    /// The right button went down beside the tasks, so its release opens the area's menu.
    task_area_right_press: bool,
    /// A right press on a task card or row, whose release opens that task's menu. A press a popup's dismiss layer took
    /// never sets it, so its release opens nothing, as Avalonia's overlay keeps the pointer it pressed.
    task_right_press: bool,
    /// The keyboard focus of the task area (`ThumbnailPanel`).
    focus: gpui::FocusHandle,
    /// The window's own focus, while nothing in it has the focus: GPUI only gives keys to the focused element and
    /// its parents, and the reference window gets its keys (`OnWindowKeyDown`) wherever the focus is.
    window_focus: gpui::FocusHandle,
    /// The files being dragged over the window, from the first drag move until the drag ends.
    dragged_files: Option<ExternalPaths>,
    /// What the window's own drop target has over the window (`drop`), until it leaves or drops.
    dropping: Option<sharex_ui::drop_target::DropKind>,
    /// The thumbnail that shows the combine drop zones during the window's own file drag.
    combine: combine::CombineDrag,
    topmost: bool,
    /// The window's `MinHeight`: the height that fits the navigation when it was last set ([`fitting_height`]).
    min_height: f32,
    /// The window's normal placement as last sampled, where only sampling gives it (X11, `x11_sampled`).
    placement: sharex_ui::window_place::TrackedPlacement,
    x11_sampled: bool,
}

/// `RestoreWindowBounds`' client size: the remembered one (`MainFormSize`, unless empty) no smaller than the window's
/// minimum, or the default width with the height that fits the navigation (`ConfigureWindowHeightFromNavigation`).
fn opening_size(remember: bool, saved: (i32, i32), fitting_height: f32) -> (f32, f32) {
    if remember && saved != (0, 0) {
        ((saved.0 as f32).max(MIN_WIDTH), (saved.1 as f32).max(fitting_height))
    } else {
        (WINDOW_WIDTH, fitting_height)
    }
}

impl MainWindow {
    /// Takes over what a window closed to the tray showed.
    fn restore(&mut self, closed: ClosedView, window: &mut Window, cx: &mut Context<Self>) {
        self.topmost = closed.topmost;
        if closed.topmost {
            crate::platform::set_topmost(window, true);
        }
        self.task_bar.restore(closed.filter, &closed.search, window, cx);
    }

    /// `SaveWindowBounds`: the position and client size of the window while it is neither maximized nor minimized,
    /// kept in `MainFormPosition` and `MainFormSize` whether or not they are used, as ShareX keeps them.
    fn remember_bounds(&mut self, window: &Window, cx: &mut App) {
        let normal = if self.x11_sampled {
            // X11: the last normal placement seen, as the window manager's maximize can come before its state says so.
            self.placement.sample(window);
            self.placement.to_save().0.map(|(position, (width, height))| {
                // The client area's size, without the frame the window draws on Linux (`own_frame`).
                let client = sharex_ui::own_frame::client_size(size(px(width as f32), px(height as f32)));
                (position, (f32::from(client.width) as i32, f32::from(client.height) as i32))
            })
        } else {
            normal_bounds(window)
        };
        store_bounds(normal, cx);
    }
}

/// The window's position and client size while it is neither maximized, full screen nor minimized. The position is
/// the frame's top left corner in desktop pixels on Windows and X11, as Avalonia keeps `Position`, which is where the
/// window opens again; elsewhere GPUI's origin. The size is the client area's, without the frame the window draws on
/// Linux (`own_frame`), as Avalonia keeps `ClientSize`.
fn normal_bounds(window: &Window) -> Option<sharex_ui::window_place::SavedNormal> {
    let round = |v: gpui::Pixels| f32::from(v).round() as i32;
    if sharex_ui::native::wm_places_windows(window) {
        return sharex_ui::window_place::normal_placement(window).map(|(position, size)| {
            let size = sharex_ui::own_frame::client_size(size);
            (position, (round(size.width), round(size.height)))
        });
    }
    if window.is_maximized() || window.is_fullscreen() || crate::sys::is_minimized(crate::platform::native_handle(window)) {
        return None;
    }
    let origin = window.bounds().origin;
    let position = sharex_ui::window_place::remembered_frame_position(window).unwrap_or((round(origin.x), round(origin.y)));
    // The frame as it is drawn now: none on a window the compositor tiles (sway draws its own there).
    let client = sharex_ui::own_frame::content_size(window);
    Some((position, (round(client.width), round(client.height))))
}

/// Keeps a normal placement in `MainFormPosition` and `MainFormSize`. A position of (0,0), which is all a Wayland
/// window knows of its place and means none (`Point.IsEmpty`), leaves the remembered one.
fn store_bounds(normal: Option<sharex_ui::window_place::SavedNormal>, cx: &mut App) {
    let Some(((x, y), (width, height))) = normal else { return };
    let config = &AppState::get(cx).config;
    let position = if (x, y) == (0, 0) { config.main_form_position } else { sharex_core::drawing::DPoint { x, y } };
    let size = sharex_core::drawing::DSize { width, height };
    if config.main_form_position != position || config.main_form_size != size {
        let config = &mut AppState::get_mut(cx).config;
        config.main_form_position = position;
        config.main_form_size = size;
    }
}

/// `ApplicationInfo.Title` with "Rust" after the name, so the port is easy to tell from the C# ShareX, and the version
/// from `Cargo.toml` (`[workspace.package] version`, which a release bumps): `ShareX Rust 0.3.1 Dev Portable`, and
/// with developer mode on the build and whether ShareX runs elevated after it:
/// `ShareX Rust 0.3.1 Dev Portable (Debug, Admin)`.
pub fn title(cx: &App) -> String {
    let state = AppState::get(cx);
    let base = title_for(state.paths.portable);
    if state.config.dev_mode { dev_mode_title(&base, crate::sys::display::is_elevated()) } else { base }
}

/// `ApplicationInfo.Build`: the kind of build this is (`ShareXBuild`). The port has no Steam or Microsoft Store build.
pub(crate) fn build_name() -> &'static str {
    if cfg!(debug_assertions) { "Debug" } else { "Release" }
}

/// The title developer mode shows: the build, and `Admin` when ShareX runs elevated.
fn dev_mode_title(base: &str, elevated: bool) -> String {
    let mut info = build_name().to_string();
    if elevated {
        info.push_str(", Admin");
    }
    format!("{base} ({info})")
}

/// `ApplicationInfo.Dev`: whether this is a dev build, which the title and the startup log say. Every build is one
/// unless it is built with `SHAREX_DEV=false`. While ShareX is in beta, releases keep the flag too: the release
/// workflow no longer sets `SHAREX_DEV=false` for a release tag (the step is commented out in `release.yml`).
pub(crate) const DEV: bool = is_dev(option_env!("SHAREX_DEV"));

/// Whether a build with `SHAREX_DEV` set to `value` is a dev build: unless it is `false`.
const fn is_dev(value: Option<&str>) -> bool {
    match value {
        Some(value) => !matches!(value.as_bytes(), b"false"),
        None => true,
    }
}

/// The name and version part of [`title`], without what developer mode adds (`ApplicationInfo.Name` and
/// `VersionText`); also the title before the app state exists.
pub(crate) fn title_for(portable: bool) -> String {
    title_with(DEV, portable)
}

fn title_with(dev: bool, portable: bool) -> String {
    let mut t = format!("ShareX Rust {}", env!("CARGO_PKG_VERSION"));
    if dev {
        t.push_str(" Dev");
    }
    if portable {
        t.push_str(" Portable");
    }
    t
}

/// The navigation panel's parts: its margins, the buttons and the 5px separators, with the sidebar spacing `d`.
fn navigation_parts(d: &sharex_theme::Density, cx: &App) -> f32 {
    let n = menus::navigation(cx).len();
    d.nav_panel_margin.top + d.nav_panel_margin.bottom + n as f32 * d.nav_button_height + 4.0 * 5.0
}

/// `ConfigureWindowHeightFromNavigation` at `scale`, for navigation parts `parts` pixels high: the navigation's
/// measured height up to a whole pixel, the title bar and the 1px frame above and below, as a client area that
/// Avalonia truncates to whole device pixels. The reference's measure comes out 7 device pixels taller than the parts
/// (`7 / scale`): matched by measurement, the window is 703, 702, 701 and 700 pixels high at 100%, 125%, 150% and 175%
/// (575 down to 572 with the compact sidebar), where the parts are 656 (528).
fn reference_height(parts: f32, scale: f32) -> f32 {
    let navigation = (parts + 7.0 / scale).ceil();
    let device = (navigation + TITLE_BAR_HEIGHT + 2.0) * scale;
    // `(int)` of the device height; the epsilon keeps a whole product (700 x 1.75) whole through `f32` noise.
    (device + 1e-3).floor() / scale
}

/// `MinWidth` of the main window.
const MIN_WIDTH: f32 = 760.0;

/// The window's content height that fits the navigation (its `MinHeight`) on a display at `scale`.
fn fitting_height(d: &sharex_theme::Density, scale: f32, cx: &App) -> f32 {
    reference_height(navigation_parts(d, cx), scale)
}

/// `MainWindow.OnSpacingChanged`: a window sized to fit the navigation follows the sidebar spacing, and one now
/// shorter than the navigation grows to fit it (its `MinHeight` rises).
pub fn spacing_changed(old: &sharex_theme::Density, cx: &mut App) {
    let Some(handle) = main_window(cx) else { return };
    let _ = handle.update(cx, |this, window, cx| {
        let scale = window.scale_factor();
        if fitting_height(old, scale, cx) == fitting_height(&Theme::get(cx).density, scale, cx) {
            return;
        }
        let after = fitting_height(&Theme::get(cx).density, scale, cx);
        // The client area's, inside the frame the window draws on Linux (`own_frame`).
        let viewport = window.viewport_size();
        let ring = sharex_ui::own_frame::ring(window);
        let height = f32::from(sharex_ui::own_frame::content_size(window).height);
        // `Math.Abs(Height - MinHeight) < 1`: against the minimum it was given, whatever scale that was at.
        let fits_navigation = (height - this.min_height).abs() < 1.0;
        // `MinHeight` follows the spacing too; before the resize, which the old minimum would clamp.
        this.min_height = after;
        sharex_ui::set_min_size(window, MIN_WIDTH, after);
        if !sharex_ui::size_to_content::is_compositor_sized(window) && (fits_navigation || height < after) {
            sharex_ui::native::resize_window(window, size(viewport.width, px(after + 2.0 * ring)));
        }
    });
}

/// The size of a sidebar section's picture in the Vivid icon pack: the grid it is drawn on, so its lines are sharp.
const NAV_PICTURE_SIZE: f32 = 24.0;

/// A navigation button (`Button.nav-button` with `MainWindow.CreateNavigationContent`): the accent icon in a 20px
/// column, or the section's picture in the Vivid icon pack (smaller in a button too short for it), the label, and a
/// chevron for sections that open a menu. Sizes follow the sidebar spacing; the height is rounded up to device pixels at
/// `scale`, as Avalonia rounds the button's `Height` (38 at 125%, not 37.5).
pub(crate) fn nav_button(id: impl Into<gpui::ElementId>, section: &menus::NavSection, scale: f32, cx: &App) -> gpui::Stateful<gpui::Div> {
    let theme = Theme::get(cx);
    let (p, d) = (&theme.palette, &theme.density);
    use sharex_ui::layout_round::{center, round, round_up};
    let hover = hsla(p.control_background_hover);
    let height = round_up(d.nav_button_height, scale);
    let (top, bottom) = (round(d.nav_button_padding.top, scale), round(d.nav_button_padding.bottom, scale));
    // The content `Grid` (the icon and the label's `TextBlock` line, each rounded up to device pixels) centred in
    // the button as Avalonia centres it, then each of them centred in the grid: at 150% the grid is 7 device pixels
    // below the padding and the icon 1 more, where GPUI's flex centring puts the label at 6 and the icon at 7.
    let label = section.label;
    let is_menu = matches!(section.action, NavAction::Menu(_) | NavAction::Grid(_));
    let (section_icon, size, column) = if theme.icon_pack == sharex_icons::IconPack::Vivid {
        let size = NAV_PICTURE_SIZE.min(d.nav_button_height - 4.0);
        (icon(section.picture, size, sharex_theme::Rgba8::WHITE), size, NAV_PICTURE_SIZE)
    } else {
        (icon(section.icon, 16.0, p.accent_icon), 16.0, 20.0)
    };
    let icon_size = round_up(size, scale);
    let line = round_up(13.0 * theme.line_height, scale);
    let grid = icon_size.max(line);
    let grid_top = center(height - top - bottom, grid, scale);
    let icon_top = grid_top + center(grid, icon_size, scale);
    let label_top = grid_top + center(grid, line, scale);
    let chevron_size = round_up(14.0, scale);
    let chevron_top = grid_top + center(grid, chevron_size, scale);
    // A `Button` named after its label, as the C# navigation buttons are, also for the entries that open a menu.
    sharex_ui::a11y::button(div().id(id), label)
        .relative()
        .h(px(height))
        .pl(px(d.nav_button_padding.left))
        .pr(px(d.nav_button_padding.right))
        .pt(px(top))
        .pb(px(bottom))
        .rounded(px(4.0))
        .flex()
        .items_center()
        .hover(move |s| s.bg(hover))
        .child(div().w(px(column)).h(px(icon_size)).self_start().mt(px(icon_top)).flex().items_center().justify_center().child(section_icon))
        .child(
            div()
                .flex_1()
                .self_start()
                .mt(px(label_top))
                .h(px(line))
                .ml(px(d.nav_label_margin.left))
                .mr(px(d.nav_label_margin.right))
                .whitespace_nowrap()
                .text_color(hsla(p.text_secondary))
                .child(label),
        )
        .when(is_menu, |d| {
            d.child(div().ml(px(5.0)).h(px(chevron_size)).self_start().mt(px(chevron_top)).flex().items_center().opacity(0.7).child(icon(i::CHEVRON_RIGHT, 14.0, p.accent_icon)))
        })
}

/// The navigation separator (`Separator`, margin 5,2, 1px high), its lengths rounded to device pixels at `scale` as
/// Avalonia rounds them: at 125% and 150% the line is 2 device pixels (#1080).
pub(crate) fn nav_separator(scale: f32, cx: &App) -> gpui::Div {
    use sharex_ui::layout_round::{round, round_up};
    div().mx(px(round(5.0, scale))).my(px(round(2.0, scale))).h(px(round_up(1.0, scale))).bg(hsla(Theme::get(cx).palette.separator))
}

pub fn open(cx: &mut App) -> anyhow::Result<()> {
    cx.default_global::<MainWindowGlobal>();
    if let Some(handle) = cx.global::<MainWindowGlobal>().handle
        && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return Ok(());
    }
    // A request while the window is opening shows it as `show` does, once it is open: from the tray it unhides,
    // brings it forward and puts it back on a screen, which waiting for the window to exist makes possible.
    let Some(opening) = sharex_ui::single_window::begin_with("main window", cx, |_: &WindowHandle<MainWindow>, cx| {
        if let Err(e) = show(cx) {
            log::error!("{e:#}");
        }
    }) else {
        return Ok(());
    };
    let closed_view = cx.global_mut::<MainWindowGlobal>().closed_view.take();
    // A silent start has no window to observe the system's colors with until now.
    crate::theme::system_colors_changed(cx);
    // At the scale of the display it opens on, where that is known before it opens; at 100% otherwise.
    let scale = sharex_ui::window_place::display_scale(None, cx).unwrap_or(1.0);
    let height = fitting_height(&Theme::get(cx).density, scale, cx);
    // `RestoreWindowBounds`: the remembered size and position, when they are kept and the position is on a screen.
    let config = &AppState::get(cx).config;
    let saved_size = config.main_form_size;
    // A window closed to the tray comes back as it was, whether or not the next start would.
    let reopening = closed_view.is_some();
    let remember_size = reopening || config.remember_main_form_size;
    let (width, opening_height) = opening_size(remember_size, (saved_size.width, saved_size.height), height);
    // On Linux the window draws its frame around the client area the settings keep (`own_frame`).
    let client = sharex_ui::own_frame::outer_size(size(px(width), px(opening_height)));
    let saved_position = (reopening || config.remember_main_form_position).then_some((config.main_form_position.x, config.main_form_position.y));
    let bounds = saved_position
        .and_then(|position| sharex_ui::window_place::at_saved_frame_position_with_own_title_bar(position, client, cx))
        .unwrap_or_else(|| sharex_ui::window_place::centered_with_own_title_bar(None, client, cx));
    let maximized = closed_view.as_ref().is_some_and(|v| v.maximized);
    let mut options = WindowOptions {
        window_bounds: Some(if maximized { sharex_ui::window_place::maximized(bounds) } else { WindowBounds::Windowed(bounds) }),
        titlebar: Some(TitlebarOptions { title: Some(crate::progress_ui::shown_title(cx).into()), appears_transparent: true, traffic_light_position: None }),
        window_min_size: Some(size(px(MIN_WIDTH), px(height))),
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    sharex_ui::own_frame::apply(&mut options);
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&crate::progress_ui::shown_title(cx));
        // Kept as the window opens, so a second request after it finds it open.
        cx.global_mut::<MainWindowGlobal>().handle = window.window_handle().downcast::<MainWindow>();
        window.on_window_should_close(cx, closing);
        let task_list = task_list::TaskListView::new(&AppState::get(cx).config.task_list_view_column_widths);
        // The system's light or dark preference, on every system; it changes while the window is hidden too.
        let view = cx.new(|cx| {
            cx.observe_window_appearance(window, |_, _, cx| crate::theme::system_colors_changed(cx)).detach();
            // Back from the tray or a capture (or the taskbar): the icon pack prompt goes back on it (#1618).
            cx.observe_window_activation(window, |_, window, _| {
                if window.is_window_active() {
                    sharex_ui::native::restore_modeless_dialogs(window);
                }
            })
            .detach();
            // `ThumbnailPanel` is `Focusable`: a tab stop, and Tab into it puts the keyboard on a task.
            let focus = cx.focus_handle().tab_stop(true);
            cx.on_focus(&focus, window, |this: &mut MainWindow, window, cx| this.task_panel_got_focus(window, cx)).detach();
            let task_bar = task_bar::TaskBar::new(window, cx);
            MainWindow {
                flyout: None,
                message: None,
                message_version: 0,
                thumbnails: Default::default(),
                task_list,
                task_bar,
                selection: Default::default(),
                preview: Default::default(),
                task_area_menu: None,
                task_menu: Default::default(),
                task_area_right_press: false,
                task_right_press: false,
                focus,
                window_focus: cx.focus_handle(),
                dragged_files: None,
                dropping: None,
                combine: Default::default(),
                topmost: false,
                min_height: height,
                placement: sharex_ui::window_place::TrackedPlacement::opening(maximized),
                x11_sampled: false,
            }
        });
        // `SaveWindowBounds` on `PositionChanged` and `Resized`, on the next frame: a maximize can move the window
        // before its state says so.
        view.update(cx, |this, cx| {
            this.x11_sampled = sharex_ui::native::wm_places_windows(window);
            // A window opening maximized may not say so yet; its size is not the normal one to keep.
            if !maximized {
                this.remember_bounds(window, cx);
            }
            cx.observe_window_bounds(window, |_, window, cx| {
                cx.on_next_frame(window, |this: &mut MainWindow, window, cx| this.remember_bounds(window, cx));
            })
            .detach();
            if let Some(closed) = closed_view {
                this.restore(closed, window, cx);
            }
        });
        view
    });
    // GPUI opens the window asynchronously; a window that could not open is logged here, not returned.
    opening.when_open(opened, cx, |opened, cx| match opened {
        Ok(handle) => {
            drop::register(handle, cx);
            if let Some(token) = cx.global_mut::<MainWindowGlobal>().activation_token.take() {
                let _ = handle.update(cx, |_, window, _| {
                    // Never the token itself in the log: it is the compositor's.
                    let sent = sharex_ui::native::activate_with_token(window, &token);
                    log::debug!("main window: activation with the second launch's token {}", if sent { "sent" } else { "not sent" });
                    window.activate_window();
                });
            }
            crate::icon_pack_prompt::main_window_opened(cx);
        }
        Err(e) => log::error!("opening the main window failed: {e:#}"),
    });
    Ok(())
}

/// `OnClosing`: with the tray icon the window hides (`FirstTimeMinimizeToTray`), on Linux by closing it
/// ([`CLOSES_TO_TRAY`]); without it ShareX exits. Returns whether the window goes.
fn closing(window: &mut Window, cx: &mut App) -> bool {
    // `HideToTray` and `OnClosed`: `SaveWindowBounds` once more, for a move the next frame hasn't kept yet.
    store_bounds(normal_bounds(window), cx);
    if crate::tray::is_active(cx) {
        if CLOSES_TO_TRAY {
            keep_for_next_window(window, cx);
        } else {
            crate::platform::set_window_visible(window, false, cx);
            // Hidden, not closed, so the trim after a close is scheduled here.
            crate::idle_trim::schedule(cx);
        }
        let state = AppState::get_mut(cx);
        if state.config.first_time_minimize_to_tray {
            state.config.first_time_minimize_to_tray = false;
            state.save();
            cx.defer(|cx| crate::notification::show_tip(tr(m::ShareXIsMinimizedToTheSystemTray), "ShareX", Some(8000), cx));
        }
        CLOSES_TO_TRAY
    } else if crate::screen_recording::manager::is_recording_active(cx) || crate::unsaved::any(cx) {
        // `OnClosing` cancels the close and posts `ForceClose`, which asks about the recording and unsaved changes.
        cx.defer(crate::force_close);
        false
    } else {
        crate::exit(cx);
        true
    }
}

/// Keeps the view of the window that is about to close to the tray and forgets its handle, so that whatever shows the
/// main window next opens one ([`open`]).
fn keep_for_next_window(window: &mut Window, cx: &mut App) {
    let closed = window.root::<MainWindow>().flatten().map(|view| {
        let view = view.read(cx);
        let (filter, search) = view.task_bar.kept(cx);
        ClosedView { maximized: sharex_ui::window_place::is_maximized(window), topmost: view.topmost, filter, search }
    });
    let global = cx.default_global::<MainWindowGlobal>();
    global.handle = None;
    global.closed_view = closed;
}

/// The maximize button's tooltip names what a click does now: Restore while the window is maximized, else Maximize.
fn maximize_tip(maximized: bool) -> sharex_l10n::Key {
    if maximized {
        m::MainWindow_Restore
    } else {
        m::MainWindow_Maximize
    }
}

/// `Close()`: the caption's close button and Escape, as the system's close does it ([`closing`]).
fn close(window: &mut Window, cx: &mut App) {
    if closing(window, cx) {
        window.remove_window();
    }
}

/// Whether the main window is open (it may be hidden in the tray).
pub fn is_open(cx: &App) -> bool {
    main_window(cx).is_some()
}

/// A window rectangle in desktop pixels (x, y, width, height).
pub type Rect = (i32, i32, i32, i32);

/// The main window as the owner of a window shown over it, and its rectangle (on X11 too, from the X server, and on macOS
/// from GPUI, [`crate::platform::owner_rect`]). The owner is `None` where the system has no owner to give a window
/// (Wayland), but the rectangle still centres the window over it.
pub fn owner(cx: &mut App) -> Option<(Option<crate::platform::Owner>, Option<Rect>)> {
    let handle = main_window(cx)?;
    handle.update(cx, |_, window, _| (crate::platform::placed_owner(window), crate::platform::owner_rect(window))).ok()
}

/// Brings the main window to the front, showing it again from the tray, opening it if needed (`OpenMainWindow`).
pub fn activate(cx: &mut App) {
    if let Err(e) = show(cx) {
        log::error!("{e:#}");
    }
}

/// Redraws the main window after the tasks or settings changed.
pub fn refresh(cx: &mut App) {
    // The task list may have changed (`UpdateProgressUI`).
    crate::progress_ui::update(cx);
    if let Some(handle) = main_window(cx) {
        let _ = handle.update(cx, |_, _, cx| cx.notify());
    }
}

/// The pixel density to keep fallback thumbnails at: the main window's when higher, and at least 200% so a window
/// opened later or moved to a high-DPI monitor stays sharp (`AnimatedImagePreview` uses `2x` for the same reason).
pub(crate) fn thumbnail_scale(cx: &mut App) -> f32 {
    let handle = main_window(cx);
    handle.and_then(|h| h.update(cx, |_, window, _| window.scale_factor()).ok()).unwrap_or(2.0).max(2.0)
}

/// Sets the main window's title, in its title bar and for the system (`MainWindow.SetTitle`).
pub fn set_title(text: &str, cx: &mut App) {
    if let Some(handle) = main_window(cx) {
        let _ = handle.update(cx, |_, window, cx| {
            window.set_window_title(text);
            cx.notify();
        });
    }
}

/// The display the main window is on while it is shown (`mainWindow is { IsVisible: true }` in
/// `DesktopServices.PlaceOnMainWindowScreen`); `None` while it is hidden to the tray or closed. Not from inside the
/// main window's own update, which can't read it.
pub fn visible_display(cx: &mut App) -> Option<gpui::DisplayId> {
    let handle = main_window(cx)?;
    handle
        .update(cx, |_, window, cx| crate::sys::is_visible(crate::platform::native_handle(window)).then(|| window.display(cx).map(|d| d.id())).flatten())
        .ok()
        .flatten()
}

/// [`visible_display`] with, on X11, the monitor the main window is on (`Screens.ScreenFromTopLevel(mainWindow)`):
/// `None` while it is hidden, there also while it is minimized.
pub fn visible_screen(cx: &mut App) -> Option<sharex_ui::window_place::TargetScreen> {
    let handle = main_window(cx)?;
    handle
        .update(cx, |_, window, cx| {
            if !crate::sys::is_visible(crate::platform::native_handle(window)) {
                return None;
            }
            sharex_ui::window_place::screen_of(window, cx).filter(|s| s.display.is_some() || s.monitor.is_some())
        })
        .ok()
        .flatten()
}

/// The main window, while it is open (even hidden in the tray), as the owner of a window shown over it.
pub fn handle(cx: &App) -> Option<gpui::AnyWindowHandle> {
    main_window(cx).map(Into::into)
}

/// The main window's native handle (`TaskbarManager.MainWindowHandle`), while it is open, even hidden in the tray.
pub fn native_handle(cx: &mut App) -> Option<isize> {
    let handle = main_window(cx)?;
    handle.update(cx, |_, window, _| crate::platform::native_handle(window)).ok().filter(|&h| h != 0)
}

/// Shows a short message in the main window.
pub fn show_message(text: &str, cx: &mut App) {
    let Some(handle) = main_window(cx) else {
        // An upload error's whole report can land here: log its first line with URLs cut to their host.
        log::info!("{}", sharex_uploaders::http::log_line(text));
        return;
    };
    let text = SharedString::from(text.to_string());
    let _ = handle.update(cx, |v, _, cx| {
        v.message = Some(text);
        v.message_version += 1;
        let version = v.message_version;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(3)).await;
            let _ = this.update(cx, |v, cx| {
                if v.message_version == version {
                    v.message = None;
                    cx.notify();
                }
            });
        })
        .detach();
    });
}

/// Brings the main window to the front, showing it again when it is hidden to the tray, and opens it when there is
/// none (`MainWindowIntegration.Activate`). A second launch of ShareX does this in the running instance.
pub fn show(cx: &mut App) -> anyhow::Result<()> {
    show_with_activation_token(None, cx)
}

/// Shows the main window when it is hidden in the tray, without taking the keyboard, or opens it when there is none. A
/// minimized one stays minimized.
pub fn show_if_hidden(cx: &mut App) {
    match main_window(cx) {
        Some(handle) => {
            if native_handle(cx).is_some_and(|h| !crate::sys::is_visible(h)) {
                let _ = handle.update(cx, |_, window, cx| {
                    recentre_if_off_screen(window, cx);
                    crate::platform::set_window_visible(window, true, cx)
                });
            }
        }
        None => {
            if let Err(e) = open(cx) {
                log::error!("opening the main window failed: {e:#}");
            }
        }
    }
}

// The activation tokens `show_with_activation_token` was asked with, in order, for the tests of the forwarding path.
#[cfg(test)]
thread_local! {
    pub(crate) static SHOWN_WITH_TOKEN: std::cell::RefCell<Vec<Option<String>>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// [`show`] for a launch that has an xdg-activation token (#1427): a second launch on Wayland got one from the compositor
/// (`XDG_ACTIVATION_TOKEN`) and sent it over the single instance channel, and the running instance, which has no input of
/// its own to ask with, passes it to the window before it activates it. Without a token, or where the platform has no such
/// hook, this is [`show`], and the usual activation stays as the fallback.
pub fn show_with_activation_token(activation_token: Option<&str>, cx: &mut App) -> anyhow::Result<()> {
    #[cfg(test)]
    SHOWN_WITH_TOKEN.with_borrow_mut(|shown| shown.push(activation_token.map(str::to_string)));
    if let Some(handle) = main_window(cx) {
        let base_title = title(cx);
        let token_sent = handle.update(cx, |_, window, cx| {
            show_on_screen(window, cx);
            let sent = if let Some(token) = activation_token {
                // After the window is shown, so a window hidden to the tray does not spend the token unmapped. Never the
                // token itself in the log: it is the compositor's.
                let sent = sharex_ui::native::activate_with_token(window, token);
                log::debug!("main window: activation with the second launch's token {}", if sent { "sent" } else { "not sent" });
                sent
            } else {
                false
            };
            window.activate_window();
            sent
        });
        if let Ok(token_sent) = token_sent {
            if !token_sent {
                // Tray menu clicks and tokenless launches have no xdg-activation token on Wayland, so Hyprland can
                // ignore activate_window when the window is on another workspace or behind other windows.
                crate::platform::focus_own_main_window_in_compositor(base_title, cx);
            }
            return Ok(());
        }
    }
    if let Some(token) = activation_token {
        cx.default_global::<MainWindowGlobal>().activation_token = Some(token.to_string());
    }
    open(cx)
}

/// Shows a window hidden in the tray again, restored when it is minimized ([`crate::platform::show_window`]), on a screen
/// ([`recentre_if_off_screen`]).
pub(crate) fn show_on_screen(window: &mut Window, cx: &mut App) {
    if !sharex_ui::native::is_minimized(window) {
        recentre_if_off_screen(window, cx);
        return crate::platform::show_window(window, cx);
    }
    // Windows says where a minimized window goes only once it is back, which happens right after this update.
    crate::platform::show_window(window, cx);
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        let _ = handle.update(cx, |_, window, cx| recentre_if_off_screen(window, cx));
    })
    .detach();
}

/// `ShowAndActivate`: a window that is on no screen any more (sleep or a display change can leave a hidden window
/// where no monitor is) is centred on the work area of the monitor under the pointer first (`CenterOnActiveScreen`).
/// Where a window's place can't be read (Wayland, and on Windows while it is minimized) it stays where it is.
fn recentre_if_off_screen(window: &mut Window, cx: &mut App) {
    if sharex_ui::native::is_minimized(window) {
        return;
    }
    let Some(rect) = crate::platform::placed_window_rect(window) else { return };
    let monitors = sharex_capture::monitors().unwrap_or_default();
    let work_areas = crate::sys::monitor_work_areas();
    let areas: Vec<(Rect, bool)> = monitors
        .iter()
        .map(|m| {
            let bounds = (m.bounds.x, m.bounds.y, m.bounds.width as i32, m.bounds.height as i32);
            (work_areas.iter().find(|(b, _)| *b == bounds).map_or(bounds, |(_, w)| *w), m.primary)
        })
        .collect();
    if let Some((x, y)) = recentred(rect, &areas, sharex_capture::cursor_position()) {
        crate::platform::set_placed_window_rect(window, (x, y, rect.2, rect.3), cx);
    }
}

/// Where a window at `rect` (desktop pixels) goes when it meets none of the monitors' work `areas` (each with whether it
/// is the primary one): centred in the one under `pointer`, else in the primary one (`Screens.ScreenFromPoint(...) ??
/// Screens.Primary`). `None` keeps it where it is: on a screen, or no screen known.
fn recentred(rect: Rect, areas: &[(Rect, bool)], pointer: Option<(i32, i32)>) -> Option<(i32, i32)> {
    let meets = |&(a, _): &(Rect, bool)| rect.0 < a.0 + a.2 && a.0 < rect.0 + rect.2 && rect.1 < a.1 + a.3 && a.1 < rect.1 + rect.3;
    if areas.is_empty() || areas.iter().any(meets) {
        return None;
    }
    let under = |(px, py): (i32, i32)| areas.iter().find(|(a, _)| px >= a.0 && py >= a.1 && px < a.0 + a.2 && py < a.1 + a.3);
    let (area, _) = pointer.and_then(under).or_else(|| areas.iter().find(|(_, primary)| *primary))?;
    Some(sharex_ui::window_place::center_rect(*area, (rect.2, rect.3)))
}

/// How long [`hide_for_capture_after_frame`] waits for the main window's frame before it hides the window anyway.
const FLYOUT_FRAME_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

/// [`hide_for_capture`] once the main window has presented a frame without the flyout the capture was picked from
/// (its Capture menu). GPUI Fast shows a flyout as a popup window of its own and hides that window only when the main
/// window presents a frame without it, so a main window hidden at once left the flyout on the screen, in the capture
/// and under Region Capture. C# hides the window in the click, menu and all. Whether it was hidden.
pub async fn hide_for_capture_after_frame(cx: &mut gpui::AsyncApp) -> bool {
    if !frame_without_flyout(cx).await {
        return false;
    }
    cx.update(hide_for_capture)
}

/// Waits until the main window has presented a frame without the flyout a capture was picked from, or for
/// [`FLYOUT_FRAME_WAIT`] at most: also for a capture of the main window itself, which is not hidden
/// (`AllowAutoHideForm`) and would otherwise be captured with the flyout over it. `false` without a main window.
pub async fn frame_without_flyout(cx: &mut gpui::AsyncApp) -> bool {
    let Some(handle) = cx.update(|cx| main_window(cx)) else { return false };
    let presented = Rc::new(std::cell::Cell::new(false));
    let flag = presented.clone();
    // Next-frame callbacks run before that frame is drawn: the second one runs once the first frame, drawn without
    // the flyout, has been presented.
    let waiting = handle
        .update(cx, |_, window, _| {
            window.refresh();
            window.on_next_frame(move |window, _| window.on_next_frame(move |_, _| flag.set(true)));
        })
        .is_ok();
    let started = std::time::Instant::now();
    while waiting && !presented.get() && started.elapsed() < FLYOUT_FRAME_WAIT {
        cx.background_executor().timer(std::time::Duration::from_millis(5)).await;
    }
    true
}

/// Hides the main window while capturing (`CaptureBase` with `autoHideForm`); returns whether it was visible.
pub fn hide_for_capture(cx: &mut App) -> bool {
    let Some(handle) = main_window(cx) else { return false };
    let hidden = handle.update(cx, |_, window, cx| crate::platform::set_window_visible(window, false, cx)).unwrap_or(false);
    if hidden {
        cx.global_mut::<MainWindowGlobal>().hidden_for_capture = true;
    }
    hidden
}

/// Shows the main window [`hide_for_capture`] hid, once. With `activate` it is also brought to the front, as
/// `CaptureBase` does once the capture is done (`MainWindowIntegration.Activate`); without it, it is only shown again,
/// for Region Capture, whose overlay opens right after and takes the keyboard.
pub fn restore_after_capture(activate: bool, cx: &mut App) {
    let Some(g) = cx.try_global::<MainWindowGlobal>() else { return };
    if !g.hidden_for_capture {
        return;
    }
    let handle = g.handle;
    cx.global_mut::<MainWindowGlobal>().hidden_for_capture = false;
    if let Some(handle) = handle {
        let _ = handle.update(cx, |_, window, cx| {
            if activate {
                // Both happen right after this update, in this order, before any window the capture's after capture
                // tasks open (the Quick task menu, the After capture window), which then comes in front of it.
                crate::platform::show_window(window, cx);
                window.activate_window();
            } else {
                crate::platform::set_window_visible(window, true, cx);
            }
        });
    }
}

impl MainWindow {
    fn open_flyout(&mut self, index: usize, cx: &mut Context<Self>) {
        let sections = menus::navigation(cx);
        let entity = cx.entity();
        let close = move |_: &mut Window, cx: &mut App| {
            entity.update(cx, |v, cx| {
                v.flyout = None;
                cx.notify();
            })
        };
        let flyout = match sections.into_iter().nth(index).map(|s| s.action) {
            Some(NavAction::Menu(build)) => NavFlyout::Menu(cx.new(|_| FlyoutMenu::new(format!("nav-menu-{index}"), move |cx| build(cx), close))),
            // `Flyout.tool-grid-flyout`: corner radius 8.
            Some(NavAction::Grid(source)) => NavFlyout::Grid(cx.new(|_| ToolGrid::new(source, 8.0, Rc::new(close)))),
            _ => return,
        };
        self.flyout = Some((index, flyout));
        cx.notify();
    }

    fn title_icon(&self, window: &Window) -> Option<Arc<RenderImage>> {
        crate::app_icon::render_image((20.0 * window.scale_factor()).round() as u32)
    }

    fn title_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = Theme::get(cx).palette.clone();
        let maximized = window.is_maximized();
        let is_dark = p.is_dark();
        // `Height="38"` on the bar and `Width="46" Height="38"` on its buttons, rounded up to device pixels as Avalonia
        // rounds a size (48 and 58 at 125%, where GPUI would cut them to 47 and 57).
        let scale = window.scale_factor();
        let bar_height = sharex_ui::layout_round::round_up(TITLE_BAR_HEIGHT, scale);
        let caption_width = sharex_ui::layout_round::round_up(46.0, scale);
        // Each is a `Button` named as the C# app names it (`AutomationProperties.Name`).
        let caption = |id: &'static str, name: &'static str, area: Option<WindowControlArea>| {
            let mut b = sharex_ui::a11y::button(div().id(id).group(sharex_ui::controls::BUTTON_GROUP), name).w(px(caption_width)).h(px(bar_height)).flex().items_center().justify_center();
            if let Some(a) = area {
                b = b.window_control_area(a);
            }
            sharex_ui::focus::tab_stop(b, true, &p)
        };
        let hover = hsla(p.control_background_hover);
        let show_caption_buttons = !cfg!(target_os = "macos");
        div()
            .id("title-bar")
            .h(px(bar_height))
            .flex_none()
            .flex()
            .items_center()
            .bg(hsla(p.background_toolbar))
            .scaled_border_b(1.0)
            .border_color(hsla(p.separator))
            .child(
                // Only the icon and title area drags the window; a drag area under the buttons would take their clicks.
                // On Linux the window moves itself (`own_frame`).
                sharex_ui::own_frame::drag_area(div().id("title-drag"))
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .pl(px(if cfg!(target_os = "macos") { 80.0 } else { 14.0 }))
                    .pr(px(12.0))
                    .children(self.title_icon(window).map(|icon| img(ImageSource::Render(icon)).size(px(20.0))))
                    // GPUI places the centered line 1px lower than Avalonia.
                    .child(div().mt(px(-1.0)).text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(hsla(p.text)).child(crate::progress_ui::shown_title(cx))),
            )
            .child(
                // `ToolTip.Tip="{Binding ThemeToggleText}"`. ShareX gives the other caption buttons no tooltip; here each
                // has one, as their glyphs alone don't say what they do (D286).
                caption("theme-toggle", tr(if is_dark { m::ApplicationSettingsWindow_Dark } else { m::ApplicationSettingsWindow_Light }), None)
                    .button_tip(tr(if is_dark { m::ApplicationSettingsWindow_Dark } else { m::ApplicationSettingsWindow_Light }))
                    .hover(move |s| s.bg(hover))
                    .child(sharex_ui::controls::button_icon(if is_dark { i::CAPTION_MOON } else { i::CAPTION_SUN }, 16.0, false, true, &p))
                    .on_click(cx.listener(|_, _, _, cx| crate::theme::toggle(cx))),
            )
            .child(
                caption("topmost", tr(m::MainWindow_AlwaysOnTop), None)
                    .button_tip(tr(m::MainWindow_AlwaysOnTop))
                    .hover(move |s| s.bg(hover))
                    .child(sharex_ui::controls::button_icon(if self.topmost { i::CAPTION_UNPIN } else { i::CAPTION_PIN }, 16.0, false, true, &p))
                    .on_click(cx.listener(|v, _, window, cx| {
                        v.topmost = !v.topmost;
                        // `Topmost`: on X11 too (`_NET_WM_STATE_ABOVE`), as Avalonia sets it there. Wayland has no
                        // request for it.
                        crate::platform::set_topmost(window, v.topmost);
                        cx.notify();
                    })),
            )
            .when(show_caption_buttons, |d| {
                d.child(
                    caption("minimize", tr(m::MainWindow_Minimize), Some(WindowControlArea::Min))
                        .button_tip(tr(m::MainWindow_Minimize))
                        .hover(move |s| s.bg(hover))
                        .child(sharex_ui::controls::button_icon(i::CAPTION_MINIMIZE, 16.0, false, true, &p))
                        .on_click(|_, window, _| window.minimize_window()),
                )
                .child(
                    caption("maximize", tr(m::MainWindow_MaximizeOrRestore), Some(WindowControlArea::Max))
                        .button_tip(tr(maximize_tip(maximized)))
                        .hover(move |s| s.bg(hover))
                        .child(sharex_ui::controls::button_icon(if maximized { i::CAPTION_RESTORE } else { i::CAPTION_MAXIMIZE }, 16.0, false, true, &p))
                        .on_click(|_, window, _| window.zoom_window()),
                )
                .child(
                    caption("close", tr(m::ActionsToolbarWindow_Close), Some(WindowControlArea::Close))
                        .button_tip(tr(m::ActionsToolbarWindow_Close))
                        .when(!maximized, |d| d.rounded_tr(px(7.0)))
                        .hover(|s| s.bg(hsla(sharex_theme::Rgba8::rgb(0xC42B1C))))
                        // ShareX sets `Foreground="White"` on the hovered button, but Fluent's content presenter setter
                        // wins: measured on the reference, the glyph is 255 on the red in the dark theme and 0 in the
                        // light one (#514).
                        .child(sharex_ui::controls::button_icon(i::CAPTION_CLOSE, 16.0, false, true, &p))
                        .on_click(|_, window, cx| close(window, cx)),
                )
            })
    }

    fn navigation(&mut self, scroll: gpui::ScrollHandle, scale: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = Theme::get(cx);
        let (p, d) = (theme.palette.clone(), theme.density.clone());
        let sections = menus::navigation(cx);
        // `ShareX.Density.Nav.PanelMargin`, rounded to device pixels as Avalonia rounds a margin.
        let round = |v: f32| px(sharex_ui::layout_round::round(v, scale));
        let mut panel = div()
            .flex()
            .flex_col()
            .pl(round(d.nav_panel_margin.left))
            .pt(round(d.nav_panel_margin.top))
            .pr(round(d.nav_panel_margin.right))
            .pb(round(d.nav_panel_margin.bottom));
        for (index, section) in sections.into_iter().enumerate() {
            if menus::nav_separator_before(&section) {
                panel = panel.child(nav_separator(scale, cx));
            }
            let p = Theme::get(cx).palette.clone();
            let mut button = sharex_ui::focus::tab_stop(nav_button(("nav", index), &section, scale, cx), true, &p);
            match section.action {
                NavAction::Command(run) => {
                    button = button.on_click(cx.listener(move |v, _, _, cx| {
                        v.flyout = None;
                        run(cx);
                        cx.notify();
                    }));
                }
                NavAction::Menu(_) | NavAction::Grid(_) => {
                    button = button.on_click(cx.listener(move |v, _, _, cx| {
                        if v.flyout.as_ref().is_some_and(|(i, _)| *i == index) {
                            v.flyout = None;
                            cx.notify();
                        } else {
                            v.open_flyout(index, cx);
                        }
                    }));
                }
            }
            let mut wrapper = div().relative().child(button);
            if let Some((open_index, menu)) = &self.flyout
                && *open_index == index
            {
                // `PlacementMode.RightEdgeAlignedTop`: the menu's top-left at the button's top-right, past the
                // window where it doesn't fit in it, as Avalonia's popup is a window of its own.
                // A menu closes itself on a press the window doesn't see; the Tools grid closes with its dismiss layer.
                let placed = gpui::anchored().snap_to_window_with_margin(px(4.0)).child(menu.view());
                wrapper = wrapper.child(div().absolute().top_0().right_0().child(sharex_ui::dismiss::popup(placed).with_priority(3)));
            }
            panel = panel.child(wrapper);
        }
        sharex_ui::focus::scroll_viewer(div(), &scroll)
            .id("navigation")
            .flex_none()
            .min_w(px(d.nav_min_width))
            .h_full()
            .bg(hsla(p.background_toolbar))
            .scaled_border_r(1.0)
            .border_color(hsla(p.border))
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .text_size(px(13.0))
            .child(panel)
            .vertical_scroll_bar(&scroll, cx)
    }

    /// `Border.hotkey-panel`: the configured hotkeys, shown until there are tasks.
    fn hotkey_panel(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let scroll = sharex_ui::focus::keyed_scroll("hotkey-tips", window, cx);
        let p = Theme::get(cx).palette.clone();
        let state = AppState::get(cx);
        // The hotkey column is as wide as the widest hotkey (`SharedSizeGroup="HotkeyTipHotkey"`), at least 155px.
        let font = gpui::Font { weight: FontWeight::SEMIBOLD, ..sharex_ui::fonts::font(sharex_ui::fonts::monospace()) };
        let hotkey_width = state
            .hotkeys
            .hotkeys
            .iter()
            .filter(|h| h.hotkey_info.is_valid())
            .map(|h| {
                let text = SharedString::from(h.hotkey_info.display());
                let run = gpui::TextRun { len: text.len(), font: font.clone(), color: hsla(p.text), background_color: None, underline: None, strikethrough: None };
                f32::from(window.text_system().shape_line(text, px(13.0), &[run], None).width).ceil()
            })
            .fold(155.0f32, f32::max);
        let mut rows = div().flex().flex_col();
        for (index, h) in state.hotkeys.hotkeys.iter().enumerate().filter(|(_, h)| h.hotkey_info.is_valid()) {
            let registered = crate::hotkeys::is_registered(index, &h.hotkey_info, cx);
            rows = rows.child(
                div()
                    .scaled_border_t(1.0)
                    .border_color(hsla(p.border))
                    .px(px(6.0))
                    .py(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        // An IconPresenter with FontSize 17 measures 18px high, which sets the row height.
                        div()
                            .w(px(24.0))
                            .h(px(18.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(if registered { i::CIRCLE_CHECK } else { i::CIRCLE_X }, 17.0, if registered { p.accent_icon } else { sharex_theme::Rgba8::rgb(0xC65F5F) })),
                    )
                    .child(
                        div()
                            .w(px(hotkey_width))
                            .text_font(sharex_ui::fonts::monospace())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hsla(p.text_secondary))
                            .child(h.hotkey_info.display()),
                    )
                    // Cut with an ellipsis (`TextTrimming="CharacterEllipsis"`), with no tooltip.
                    .child(div().flex_1().min_w_0().whitespace_nowrap().overflow_hidden().text_ellipsis().text_color(hsla(p.text_secondary)).child(h.task_settings.display_name())),
            );
        }
        div().size_full().p(px(28.0)).flex().items_center().justify_center().child(
            div()
                .w_full()
                .max_w(px(530.0))
                .max_h(px(430.0))
                .bg(hsla(p.background_panel))
                .scaled_border(1.0)
                .border_color(hsla(p.border))
                .rounded(px(8.0))
                .p(px(18.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .h(px(26.0))
                        .flex()
                        .justify_center()
                        .items_center()
                        .gap(px(9.0))
                        .child(icon(i::KEYBOARD, 22.0, p.accent_icon))
                        .child(div().text_size(px(19.0)).font_weight(FontWeight::SEMIBOLD).text_color(hsla(p.text)).child(tr(m::MainWindow_ShareXHotkeys))),
                )
                // `TextWrapping="Wrap"`, centred: a long translation takes a second line.
                .child(div().mx(px(8.0)).mb(px(8.0)).min_h(px(18.0)).text_center().text_color(hsla(p.text_secondary)).child(sharex_ui::line_text::wrapping(tr(m::MainWindow_HotkeyHint))))
                // `ScrollViewer Grid.Row="2"`: many hotkeys scroll inside the panel.
                .child(sharex_ui::focus::scroll_viewer(div(), &scroll).id("hotkey-tips").min_h_0().overflow_y_scroll().track_scroll(&scroll).child(rows).vertical_scroll_bar(&scroll, cx)),
        )
    }

    /// `Border.DropOverlay`: covers the navigation panel and the tasks while files or text are dragged over the window.
    /// It takes no clicks (`IsHitTestVisible="False"`).
    fn drop_overlay(kind: sharex_ui::drop_target::DropKind, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = Theme::get(cx).palette.clone();
        let (title, description) = drop::overlay_text(kind);
        div()
            .absolute()
            .inset_0()
            .bg(hsla(p.overlay_modal))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(440.0))
                    .p(px(32.0))
                    .bg(hsla(p.background_panel))
                    .scaled_border(2.0)
                    .border_color(hsla(p.accent_border))
                    .rounded(px(12.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(12.0))
                    .child(icon(i::UPLOAD, 48.0, p.accent_icon))
                    // TextBlocks are SemiBold by default in the ShareX theme; the description sets Normal.
                    .child(
                        div()
                            .text_size(px(22.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hsla(p.text))
                            .text_center()
                            .child(title),
                    )
                    // The reference lays this line out 2px taller than the theme's line height; matched by measurement.
                    .child(
                        div()
                            .line_height(px(19.0))
                            .text_color(hsla(p.text_secondary))
                            .text_center()
                            .child(sharex_ui::line_text::wrapping(description)),
                    ),
            )
    }
}

/// Whether the tasks show as a list (`IsListView`), else as thumbnails.
fn is_list_view(cx: &App) -> bool {
    AppState::get(cx).config.task_view_mode == TaskViewMode::ListView
}

/// `SwitchTaskViewMode`: shows the tasks the other way and saves the choice.
fn switch_task_view_mode(cx: &mut App) {
    let state = AppState::get_mut(cx);
    state.config.task_view_mode = if state.config.task_view_mode == TaskViewMode::ListView { TaskViewMode::ThumbnailView } else { TaskViewMode::ListView };
    state.save();
    // After the menu's click: GPUI cannot update the window while it dispatches that window's event.
    cx.defer(refresh);
}

/// `ClearTasks`: stops the running uploads and removes every task (`TaskManager.Remove`).
fn clear_tasks(cx: &mut App) {
    crate::upload::stop_all(cx);
    let busy = AppState::get(cx).tasks.iter().any(|t| crate::tasks::is_busy(t.status));
    AppState::get_mut(cx).tasks.clear();
    crate::recent_tasks::clear(cx);
    cx.defer(refresh);
    // As in `remove_tasks`: a task waiting in a dialog frees its slot here.
    if busy {
        cx.defer(crate::tasks::task_completed);
    }
}

impl MainWindow {
    /// Arrow keys, Home and End with the keyboard focus in the task area (`OnThumbnailPanelKeyDown`), and the context
    /// menu key and Shift+F10, which open the task menu (not in the C# app, #444).
    fn task_area_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        // Cmd on macOS, as Ctrl elsewhere. An open menu takes the keys, and a dialog over the window all of them.
        if k.modifiers.control || k.modifiers.alt || k.modifiers.platform || self.task_area_menu.is_some() || crate::message_box::blocks(window.window_handle(), cx) {
            return;
        }
        if sharex_ui::keys::opens_menu(k) {
            // Handled, so Windows doesn't also start its menu mode for F10.
            self.open_menu_from_key(window, cx);
            cx.stop_propagation();
            return;
        }
        let Some(key) = selection::NavKey::from_key(&k.key) else { return };
        if is_list_view(cx) {
            self.list_key(key, k.modifiers.shift, cx);
        } else {
            self.thumbnail_key(key, k.modifiers.shift, cx);
        }
    }

    /// `OnThumbnailPanelGotFocus`: Tab into the task area selects the last selected task, or the first, brings it into
    /// view and puts the keyboard focus on it.
    fn task_panel_got_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !sharex_ui::focus::keyboard_focused(&self.focus, window, cx) {
            return;
        }
        let ids = self.ordered_ids(cx);
        let Some(&id) = self.selection.selection.selected().last().or(ids.first()) else { return };
        let Some(index) = ids.iter().position(|&x| x == id) else { return };
        if !self.selection.selection.is_selected(id) {
            self.selection.selection.press(&ids, index, false, false);
        }
        self.selection.keyboard_focus = Some(id);
        if is_list_view(cx) {
            self.reveal_list_task(index);
        } else {
            self.reveal_thumbnail_task(index);
        }
        cx.notify();
    }

    /// `ThumbnailPanel`: the tasks as a list or as thumbnails, with the hotkey panel over them while there are none. It
    /// takes the keyboard focus, and a press beside the tasks clears the selection.
    fn task_area(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let list = is_list_view(cx);
        let empty = AppState::get(cx).tasks.is_empty();
        let view: Option<AnyElement> = if list {
            Some(self.list_with_preview(window, cx).into_any_element())
        } else if empty {
            None
        } else {
            Some(self.thumbnail_view(window, cx).into_any_element())
        };
        let hotkeys = empty.then(|| div().absolute().inset_0().child(self.hotkey_panel(window, cx)));
        // Tasks, but the search shows none of them.
        let no_match = (!empty && self.is_searching(cx) && self.shown_indices(cx).is_empty()).then(|| {
            let p = Theme::get(cx).palette.clone();
            sharex_ui::fields::empty_state(i::SEARCH, 42.0, p.text_secondary, tr(m::MainWindow_NoMatchingTasks), &p)
        });
        self.task_menu.start_frame();
        sharex_ui::a11y::focus_container(div().id("task-panel"))
            .size_full()
            .relative()
            .child(self.task_menu.panel_recorder())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| this.task_area_key_down(e, window, cx)))
            // `OnMainContentPointerPressed`: a press beside the tasks clears the selection.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus, cx);
                    this.selection.selection.press_empty();
                    this.selection.keyboard_focus = None;
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    this.selection.keyboard_focus = None;
                    this.task_area_right_press = true;
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, e: &MouseUpEvent, window, cx| {
                    this.task_right_press = false;
                    if std::mem::take(&mut this.task_area_right_press) {
                        this.open_task_area_menu(task_menu::MenuPlace::At(e.position), window, cx);
                    }
                }),
            )
            // Released outside the task area: no menu, and no later release opens one.
            .on_mouse_up_out(MouseButton::Right, cx.listener(|this, _, _, _| {
                this.task_area_right_press = false;
                this.task_right_press = false;
            }))
            .children(view)
            .children(no_match)
            .children(hotkeys)
    }
}

/// Whether a modal dialog is open over the window, which then takes no drop.
fn drop_blocked(window: &Window, cx: &App) -> bool {
    window.has_active_prompt() || crate::message_box::blocks(window.window_handle(), cx)
}

/// `UploadManager.DragDropUpload` for files and folders dropped on the main window, with the default task settings. It
/// runs after the drop event: the upload may open a confirmation window, which GPUI cannot open while it is
/// dispatching that window's event.
fn upload_dropped(paths: &ExternalPaths, cx: &mut App) {
    let files = paths.paths().to_vec();
    if files.is_empty() {
        return;
    }
    cx.defer(move |cx| {
        let task = AppState::get(cx).default_task_settings();
        crate::upload_jobs::upload_files(files, task, cx);
    });
}

/// `Border#WindowFrame`'s thickness: 1, or none while the window is maximized, so the caption buttons reach the screen's
/// edge (`OnPropertyChanged` on `WindowState`). `MinHeight` keeps the 1px frame either way, as in C#.
fn frame_border(maximized: bool) -> f32 {
    if maximized { 0.0 } else { 1.0 }
}

impl Render for MainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let title_bar = self.title_bar(window, cx);
        let navigation = self.navigation(sharex_ui::focus::keyed_scroll("navigation", window, cx), window.scale_factor(), cx);
        if is_list_view(cx) {
            self.release_thumbnails();
        } else {
            // The thumbnail view has no preview: let its images go.
            self.sync_preview(window, cx);
        }
        self.sync_tasks(window, cx);
        let task_bar = self.task_bar(window, cx);
        let content = self.task_area(window, cx);
        // After the thumbnail view has set how many cards fit in a row.
        self.follow_new_task(cx);
        let task_area_menu = self.task_area_menu.clone();
        // The drag ended (dropped, or left the window): GPUI clears it and redraws.
        if self.dragged_files.is_some() && !cx.has_active_drag() {
            self.dragged_files = None;
        }
        let drop_overlay = self.drop_overlay_kind();
        let entity = cx.entity();
        if window.focused(cx).is_none() {
            window.focus(&self.window_focus, cx);
        }
        // The frame the window draws on Linux (`own_frame`), its grips idle while a message box blocks the window.
        let resizable = !crate::message_box::blocks(window.window_handle(), cx);
        let main = div()
            .id("main-window")
            .track_focus(&self.window_focus)
            .map(sharex_ui::focus::tab_navigation)
            .on_key_down(cx.listener(|v, e: &KeyDownEvent, window, cx| v.window_key_down(e, window, cx)))
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .scaled_border(frame_border(window.is_maximized()))
            .border_color(hsla(p.border))
            // A list column being resized follows every pointer move and release the window gets, wherever the pointer
            // is, as the `Thumb` that captures the pointer does. Registered on every frame, so the press that starts a
            // drag needs no redraw first.
            .child(sharex_ui::pointer::on_move(cx, DispatchPhase::Bubble, |v: &mut Self, e, window, cx| {
                v.list_column_drag(e, cx);
                v.preview_resize_drag(e, cx);
                v.task_file_drag(e, window, cx);
            }))
            .child(sharex_ui::pointer::on_release(cx, DispatchPhase::Bubble, |v: &mut Self, _, _, cx| {
                v.end_list_column_drag(cx);
                v.end_preview_resize(cx);
                v.selection.file_drag.cancel();
            }))
            // The title bar sits right inside the frame's 1px border (`Border#WindowFrame`), as in the reference.
            .child(title_bar)
            // `DragDrop.AllowDrop` is on the whole window, title bar included. Drag moves reach this listener whatever
            // the last input was, so the overlay follows them rather than GPUI's hover state.
            // The paths are taken on every move, so a drop always gets the drag that is over the window now. A drag with no
            // files (X11 sends one for a link) shows nothing, as `UpdateDropOverlay` does, and so does any drag while the
            // window shows a prompt, which ShareX's modal dialogs block.
            .on_drag_move::<ExternalPaths>(cx.listener(|v, e: &DragMoveEvent<ExternalPaths>, window, cx| {
                // On macOS, X11 and Wayland the window's own drag of a task's file comes back as a GPUI file drag: the
                // combine drop zones (on Windows the drop target reports it, `DropEvent::OwnOver`).
                if cfg!(any(target_os = "linux", target_os = "freebsd", target_os = "macos")) && selection::own_file_drag(window) {
                    v.own_drag_over(e.event.position, cx);
                }
                let blocked = drop_blocked(window, cx);
                let paths = e.drag(cx);
                let files = (!paths.paths().is_empty() && !blocked && !selection::own_file_drag(window)).then_some(paths);
                if v.dragged_files.as_ref() == files {
                    return;
                }
                let files = files.cloned();
                if v.dragged_files.is_some() != files.is_some() {
                    // An open flyout would cover the overlay, and its dismiss layer would hide the window from the drag.
                    if files.is_some() {
                        v.flyout = None;
                        v.task_area_menu = None;
                    }
                    cx.notify();
                }
                v.dragged_files = files;
            }))
            // GPUI keeps one drag for the whole app, so another ShareX window can take it before this one redraws.
            .on_file_drop_exit(cx.listener(|v, _, _, cx| {
                if v.dragged_files.take().is_some() {
                    cx.notify();
                }
                v.clear_combine(cx);
            }))
            .on_drop(cx.listener(|v, paths: &ExternalPaths, window, cx| {
                v.dragged_files = None;
                if !drop_blocked(window, cx) && !selection::own_file_drag(window) {
                    upload_dropped(paths, cx);
                } else if cfg!(any(target_os = "linux", target_os = "freebsd", target_os = "macos")) && selection::own_file_drag(window) {
                    v.own_drag_drop(window.mouse_position(), cx);
                }
                cx.notify();
            }))
            // A file drag never presses a button, so a press while one seems to be over the window means it is stale (X11
            // can start one from a file list that arrives after the drag left). Drop it so the release uploads nothing.
            .capture_any_mouse_down(cx.listener(|v, e: &MouseDownEvent, window, cx| {
                v.preview_window_press();
                // A right press starts over: one whose release went missing (a left click while it was held) opens nothing.
                if e.button == MouseButton::Right {
                    v.task_right_press = false;
                }
                if v.dragged_files.take().is_some() {
                    cx.stop_active_drag(window);
                    cx.notify();
                }
            }))
            // GPUI only hands a drop to a hovered element, and nothing is hovered after a key press: a file drag is not
            // mouse input. Those drops arrive here instead.
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|v, _, window, cx| {
                    if let Some(paths) = v.dragged_files.take() {
                        if cx.stop_active_drag(window) && !drop_blocked(window, cx) {
                            upload_dropped(&paths, cx);
                            cx.stop_propagation();
                        }
                        cx.notify();
                    }
                }),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .min_h_0()
                    .relative()
                    .child(navigation)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .children(task_bar)
                            .child(div().flex_1().min_h_0().relative().child(content)),
                    )
                    .when_some(drop_overlay, |d, kind| d.child(Self::drop_overlay(kind, cx))),
            )
            // The navigation menus are `ContextMenu`s, which let the press that closes them through (a click on another
            // menu button opens its menu); the Tools grid is a `Flyout`, which doesn't.
            .when_some(self.flyout.as_ref().map(|(_, f)| match f {
                NavFlyout::Menu(_) => DismissKind::ContextMenu,
                NavFlyout::Grid(_) => DismissKind::Popup,
            }), |d, kind| {
                let entity = entity.clone();
                d.child(dismiss_layer(kind, move |_, cx| {
                    entity.update(cx, |v, cx| {
                        v.flyout = None;
                        // The press the layer took never reaches the window's own listener, which starts a right press over.
                        v.task_right_press = false;
                        cx.notify();
                    })
                }))
            })
            // `PlacementMode.Pointer`: the menu's top-left at the pointer; from the keyboard, below the task. A
            // `ContextMenu`: a right press on another task closes it and selects that task, and its release opens that
            // task's menu.
            .when_some(task_area_menu, |d, (place, menu)| {
                d.child(dismiss_layer(DismissKind::ContextMenu, move |_, cx| {
                    entity.update(cx, |v, cx| {
                        v.task_area_menu = None;
                        cx.notify();
                    })
                }))
                .child(sharex_ui::dismiss::popup(place.apply(gpui::anchored()).snap_to_window_with_margin(px(4.0)).child(menu)).with_priority(3))
            })
            .children(self.message.clone().map(|text| {
                div().absolute().bottom(px(20.0)).left_0().right_0().flex().justify_center().child(
                    div()
                        .bg(hsla(p.background_popup))
                        .scaled_border(1.0)
                        .border_color(hsla(p.border))
                        .rounded(px(8.0))
                        .px(px(14.0))
                        .py(px(10.0))
                        .child(text),
                )
            }))
            // A message box over the window, where the system does not disable it: the window takes no clicks.
            .children(crate::message_box::owner_blocker(window.window_handle(), cx));
        sharex_ui::own_frame::frame(window, resizable, main)
    }
}

#[cfg(test)]
mod title_tests {
    use super::{build_name, dev_mode_title, is_dev, title_with};

    #[test]
    fn developer_mode_adds_the_build_and_admin() {
        let v = env!("CARGO_PKG_VERSION");
        let base = title_with(true, true);
        assert_eq!(base, format!("ShareX Rust {v} Dev Portable"));
        assert_eq!(dev_mode_title(&base, false), format!("ShareX Rust {v} Dev Portable ({})", build_name()));
        assert_eq!(dev_mode_title(&title_with(true, false), true), format!("ShareX Rust {v} Dev ({}, Admin)", build_name()));
    }

    #[test]
    fn a_release_build_has_no_dev_in_the_title() {
        let v = env!("CARGO_PKG_VERSION");
        assert_eq!(title_with(false, false), format!("ShareX Rust {v}"));
        assert_eq!(title_with(false, true), format!("ShareX Rust {v} Portable"));
    }

    #[test]
    fn only_sharex_dev_false_makes_a_release_build() {
        assert!(is_dev(None));
        assert!(is_dev(Some("")));
        assert!(is_dev(Some("true")));
        assert!(!is_dev(Some("false")));
    }
}

#[cfg(test)]
mod caption_tests {
    use super::maximize_tip;
    use sharex_l10n::{main as m, tr};

    #[test]
    fn the_maximize_tip_follows_the_window_state() {
        assert_eq!(tr(maximize_tip(false)), tr(m::MainWindow_Maximize));
        assert_eq!(tr(maximize_tip(true)), tr(m::MainWindow_Restore));
    }
}

#[cfg(test)]
mod height_tests {
    use super::{frame_border, opening_size, recentred, reference_height, MIN_WIDTH, WINDOW_WIDTH};

    #[test]
    fn the_frame_has_no_border_while_maximized() {
        // `WindowFrame.BorderThickness = new Thickness(IsWindowMaximized ? 0 : WindowFrameThickness)`.
        assert_eq!(frame_border(false), 1.0);
        assert_eq!(frame_border(true), 0.0);
    }

    #[test]
    fn a_window_on_no_screen_is_centred_on_the_pointers_monitor() {
        // Two monitors' work areas, the second the primary, with a taskbar at the bottom of each.
        let areas = [((0, 0, 1920, 1040), false), ((1920, 0, 2560, 1400), true)];
        // On a screen, even partly: stays.
        assert_eq!(recentred((100, 100, 916, 711), &areas, Some((10, 10))), None);
        assert_eq!(recentred((-900, 100, 916, 711), &areas, Some((10, 10))), None);
        // Under the taskbar only, or where a monitor went: centred on the pointer's monitor, else the primary.
        assert_eq!(recentred((100, 1040, 916, 711), &areas, Some((10, 10))), Some((502, 164)));
        assert_eq!(recentred((5000, 100, 916, 711), &areas, Some((2000, 10))), Some((1920 + 822, 344)));
        assert_eq!(recentred((5000, 100, 916, 711), &areas, None), Some((1920 + 822, 344)));
        // No monitors known: left alone.
        assert_eq!(recentred((5000, 100, 916, 711), &[], None), None);
    }

    #[test]
    fn the_window_opens_at_its_remembered_size_no_smaller_than_its_minimum() {
        // Not remembered, or never saved (`Size.IsEmpty`): the default width and the navigation's height.
        assert_eq!(opening_size(false, (1200, 900), 703.0), (WINDOW_WIDTH, 703.0));
        assert_eq!(opening_size(true, (0, 0), 703.0), (WINDOW_WIDTH, 703.0));
        assert_eq!(opening_size(true, (1200, 900), 703.0), (1200.0, 900.0));
        // `Math.Max(MinWidth, ...)` and `Math.Max(MinHeight, ...)`.
        assert_eq!(opening_size(true, (500, 400), 703.0), (MIN_WIDTH, 703.0));
    }

    #[test]
    fn the_window_height_follows_the_reference_measure_at_each_scale() {
        // Client heights the C# window opens at (Tesseract, `SHAREX_DEBUG_SCALE_FACTOR`), default and compact sidebar.
        for (parts, expected) in [(656.0, [703, 877, 1051, 1225]), (528.0, [575, 717, 859, 1001])] {
            for (scale, device) in [1.0, 1.25, 1.5, 1.75].into_iter().zip(expected) {
                assert_eq!((reference_height(parts, scale) * scale).round() as i32, device, "{parts} at {scale}");
            }
        }
    }
}

#[cfg(test)]
mod close_to_tray_tests {
    use super::*;
    use gpui::TestAppContext;
    use sharex_core::paths::AppPaths;

    #[gpui::test]
    fn a_window_closed_to_the_tray_opens_again_as_it_was(cx: &mut TestAppContext) {
        let dir = crate::test_support::temp_dir("close-to-tray");
        cx.update(|cx| {
            gpui::init(cx);
            sharex_ui::Theme::init(cx, sharex_theme::ThemeKind::Dark);
            let mut state = AppState::load(AppPaths { personal_folder: dir.to_path_buf(), portable: false, sandbox: true });
            // The size and position come back even when the next start would not use them.
            state.config.remember_main_form_size = false;
            state.config.remember_main_form_position = false;
            cx.set_global(state);
            open(cx).unwrap();
        });
        cx.run_until_parked();
        let first = cx.update(|cx| main_window(cx)).expect("the window is open");
        first
            .update(cx, |view, window, cx| {
                view.topmost = true;
                view.task_bar.restore(task_bar::TaskFilter::Images, "Shot", window, cx);
            })
            .unwrap();

        // What `closing` does with a tray icon, which tests don't have.
        cx.update_window(first.into(), |_, window, cx| {
            keep_for_next_window(window, cx);
            window.remove_window();
        })
        .unwrap();
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
        assert!(!cx.update(|cx| is_open(cx)));

        cx.update(show).unwrap();
        cx.run_until_parked();
        let second = cx.update(|cx| main_window(cx)).expect("a window is open again");
        assert_ne!(second.window_id(), first.window_id());
        second
            .update(cx, |view, _, cx| {
                assert!(view.topmost);
                assert_eq!(view.task_bar.kept(cx), (task_bar::TaskFilter::Images, "Shot".to_string()));
            })
            .unwrap();
    }
}
