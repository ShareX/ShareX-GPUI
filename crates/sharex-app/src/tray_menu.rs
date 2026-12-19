//! The tray menu (`MainWindow.ShowTrayMenu`): ShareX's compact menu opened at the pointer, below it
//! (`PlacementMode.BottomEdgeAlignedLeft`) or above it when there is no room, in one transparent popup window over
//! the monitor's work area (where the system keeps C#'s popups, clear of the taskbar), so submenus open inside the same
//! window as smoothly as in the main window. The menu closes when an
//! item is chosen, on Escape, on a click outside it (also on another monitor) or when another window becomes active.
//! What an item starts that reads the screen waits for the menu to leave it first ([`after_menu_gone`]), as C#'s native
//! tray menu is gone before its command runs and ours is a window of our own.
//!
//! Each menu gets its own window, removed when it closes. Creating it is most of the time it takes to open the menu,
//! about 15 ms in a release build (measured), short enough not to keep a hidden window around between menus. On
//! Wayland, where neither the pointer's place nor a window's is known, the window is a layer surface over the whole
//! output and the menu opens where the surface first reports the pointer ([`ask_for_pointer`]).
//!
//! On Windows and X11 the window takes the pointer only over the menu and its submenus ([`ShownRegion`]: the window
//! region, X11's input shape), so a press beside the menu goes to the window under it, as a C# `ContextMenu` is a popup
//! of its own and passes its closing press on (#1410); the press closes the menu too ([`watch_outside_clicks`], and the
//! activation going to the other window). On X11 without a compositing manager the window also shows only the menu,
//! as its transparent pixels showed black over the whole work area there (#1411). On Wayland the press only closes the
//! menu (`sharex_ui::native::set_shown_region` says why).

use gpui::{
    div, point, px, size, App, AppContext, Bounds, Context, DisplayId, Entity, Global, InteractiveElement, IntoElement,
    KeyDownEvent, MouseMoveEvent, ParentElement, Pixels, Point, Render, Styled, Window, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowKind, WindowOptions,
};
use sharex_ui::flyout::{dismiss_layer, FlyoutEntry, FlyoutMenu};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// How long a menu that closed for one of its items may still be on screen: its window goes after the click's own
/// event, and the compositor drops it a little later (the wait the screen color picker has too).
const MENU_GONE: Duration = Duration::from_millis(150);

/// A parent window and window-local position to anchor a context menu to on Wayland (#1434).
#[derive(Clone, Copy, Debug)]
pub(crate) struct MenuAnchor {
    pub parent: gpui::AnyWindowHandle,
    pub position: Point<Pixels>,
    pub scale: f32,
}

/// How the menu's window is made and what becomes of it when the menu closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuWindow {
    /// A popup of its own for each menu, removed when it closes.
    Fresh,
    /// Wayland with layer-shell: like [`MenuWindow::Fresh`], over the whole output, the menu at the pointer.
    Overlay,
    /// Wayland with a parent surface: a grabbing `xdg_popup` anchored to the parent (#1434).
    Anchored,
}

impl MenuWindow {
    fn of(os: &str, wayland: bool, layer_shell_refused: bool, has_anchor: bool) -> Self {
        if os == "linux" && wayland {
            if has_anchor {
                Self::Anchored
            } else if !layer_shell_refused {
                Self::Overlay
            } else {
                Self::Fresh
            }
        } else {
            Self::Fresh
        }
    }

    fn current(has_anchor: bool) -> Self {
        Self::of(std::env::consts::OS, wayland_session(), LAYER_SHELL_REFUSED.load(Ordering::Relaxed), has_anchor)
    }
}

/// Set when the compositor turns down a layer surface (GNOME), so later menus go straight to a popup.
static LAYER_SHELL_REFUSED: AtomicBool = AtomicBool::new(false);

/// How often an overlay asks for the pointer, and how long each ask stays, before the menu opens at the position the
/// caller gave.
const POINTER_ASKS: u32 = 4;
const POINTER_ASK: Duration = Duration::from_millis(100);

struct TrayMenuWindow {
    /// The open menu; none while the window is hidden, so it never shows a stale menu when shown again.
    menu: Option<Entity<FlyoutMenu>>,
    /// The pointer, in the window's coordinates.
    position: Point<Pixels>,
    /// An overlay that has not reported the pointer yet: the menu is not drawn until [`TrayMenuWindow::position`] is
    /// the pointer, or the wait for it ends.
    awaiting_pointer: bool,
    /// Whether this window is a Wayland `xdg_popup` sized to the menu itself (#1434).
    anchored: bool,
    /// The last logical size requested for an anchored popup (resized as submenus open/close).
    popup_size: Rc<Cell<gpui::Size<Pixels>>>,
    /// The last Wayland input region set on an anchored popup (used when a submenu opens).
    input_panels: Rc<RefCell<Option<Vec<Bounds<Pixels>>>>>,
    focus: gpui::FocusHandle,
    /// The region the window was last cut to (Windows, X11).
    shown: Rc<RefCell<Option<ShownRegion>>>,
    _activation: gpui::Subscription,
}

/// The part of a menu window that takes the pointer (Windows, X11) and, on X11 without a compositing manager, the only
/// part it shows: the menu's panels, each one's rectangle in device pixels from the window's top left and its corner
/// radius in device pixels.
type ShownRegion = Vec<(crate::sys::DesktopRect, f32)>;

#[derive(Default)]
struct TrayMenuGlobal {
    window: Option<WindowHandle<TrayMenuWindow>>,
    open: bool,
    /// Whether the open menu's window shows only its panels (Windows, X11): a press outside them is outside the menu.
    shaped: bool,
    /// How many menus were opened: a watch for presses outside one menu ends when the next one opens.
    opened: u64,
    /// The windows there were when the menu closed itself for an item (or on Escape), so the ones the item opens can
    /// be brought to the front; `None` when it closed any other way, which opens nothing.
    windows_before: Option<Vec<gpui::WindowId>>,
    /// When a menu last closed itself for an item, for what that item reads from the screen.
    item_closed: Option<Instant>,
}
impl Global for TrayMenuGlobal {}

impl Render for TrayMenuWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let Some(menu) = self.menu.clone() else { return div().id("tray-menu-window") };
        let root = div()
            .id("tray-menu-window")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .on_key_down(|e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    close(cx);
                }
            });
        if self.awaiting_pointer {
            // A surface that appears under the pointer reports it as a move.
            return root.on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| this.place_menu(Some(e.position), cx)));
        }
        if self.anchored {
            let size_cell = self.popup_size.clone();
            let input_panels = self.input_panels.clone();
            let resize_menu = menu.clone();
            return root
                .flex()
                .flex_col()
                .items_start()
                .child(menu)
                .child(
                    gpui::canvas(|_, _, _| {}, move |_, _, window, cx| sync_anchored_popup(&resize_menu, &size_cell, &input_panels, window, cx))
                        .absolute()
                        .size_0(),
                );
        }
        let shown = self.shown.clone();
        let shape_menu = menu.clone();
        root.child(dismiss_layer(sharex_ui::dismiss::Kind::ContextMenu, |_, cx| close(cx)))
            .child(
                // The default fit mode flips the menu above the pointer when it does not fit below.
                gpui::deferred(gpui::anchored().position(self.position).child(menu)).with_priority(3),
            )
            // Painted after every level of the menu was laid out in this frame (deferred draws are laid out first).
            .child(gpui::canvas(|_, _, _| {}, move |_, _, window, cx| show_only_menu(&shape_menu, &shown, window, cx)).absolute().size_0())
    }
}

/// Keeps an anchored Wayland popup sized to the menu and any open submenus, and cuts its input region to the open
/// panels when a submenu creates transparent space around the root panel (#1434).
fn sync_anchored_popup(
    menu: &Entity<FlyoutMenu>,
    last_size: &Cell<gpui::Size<Pixels>>,
    last_input: &RefCell<Option<Vec<Bounds<Pixels>>>>,
    window: &mut Window,
    cx: &mut App,
) {
    let scale = window.scale_factor();
    let needed = menu.read(cx).popup_size(scale, cx);
    if needed != last_size.get() {
        last_size.set(needed);
        window.defer(cx, move |window, _| window.resize(needed));
    }
    let panels = menu.read(cx).panels(scale, cx);
    let region = (panels.len() > 1).then(|| panels.into_iter().map(|p| p.bounds).collect::<Vec<_>>());
    if *last_input.borrow() != region {
        window.set_input_region(region.as_deref());
        *last_input.borrow_mut() = region;
    }
}

/// Cuts the window to the menu's panels as they are in this frame, when they changed. A frame without them (none was
/// laid out yet) leaves the window as it is.
fn show_only_menu(menu: &Entity<FlyoutMenu>, shown: &RefCell<Option<ShownRegion>>, window: &mut Window, cx: &mut App) {
    if !passes_closing_press(std::env::consts::OS, wayland_session()) {
        return;
    }
    let scale = window.scale_factor();
    let panels = menu.read(cx).panels(scale, cx);
    let region = shown_region(&panels, scale);
    if region.is_empty() || shown.borrow().as_ref() == Some(&region) || !sharex_ui::native::set_shown_region(window, &region, cx) {
        return;
    }
    *shown.borrow_mut() = Some(region);
    cx.default_global::<TrayMenuGlobal>().shaped = true;
}

/// Whether the press that closes the menu goes on to the window under it, as a C# `ContextMenu`'s does: on Windows and
/// X11, where the window is cut to the menu and the press is still seen ([`watch_outside_clicks`], the activation). Not
/// on Wayland, where a client hears nothing of a press on another client's surface, so a menu that let it through would
/// stay open; there the press only closes the menu, as Wayland's own popups do (#1434). Not on
/// macOS yet, where the window can't be cut.
fn passes_closing_press(os: &str, wayland: bool) -> bool {
    match os {
        "windows" => true,
        "linux" | "freebsd" => !wayland,
        _ => false,
    }
}

fn wayland_session() -> bool {
    sharex_region::overlay::session_is_wayland(std::env::var("WAYLAND_DISPLAY").ok().as_deref())
}

/// The panels in device pixels, each one's edges out to the pixels it touches.
fn shown_region(panels: &[sharex_ui::flyout::Panel], scale: f32) -> ShownRegion {
    panels
        .iter()
        .map(|p| {
            let b = p.bounds;
            let (left, top) = ((f32::from(b.origin.x) * scale).floor() as i32, (f32::from(b.origin.y) * scale).floor() as i32);
            let (right, bottom) = ((f32::from(b.right()) * scale).ceil() as i32, (f32::from(b.bottom()) * scale).ceil() as i32);
            ((left, top, right - left, bottom - top), p.radius * scale)
        })
        .collect()
}

impl TrayMenuWindow {
    /// Ends the wait for the pointer: the menu opens at it, or without one where the caller put it.
    fn place_menu(&mut self, pointer: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.awaiting_pointer) {
            return;
        }
        if let Some(p) = pointer {
            self.position = p;
        }
        cx.notify();
    }
}

/// Closes the menu (after the current event, since the click may come from the menu itself) and removes its window.
///
/// A clicked item closes the menu before it runs, and what it runs may open a window. GPUI draws a new window's first
/// frame with the menu's window still the one being updated, so the text boxes that frame makes are recorded as made
/// in the menu's window, and GPUI panics ("window not found") when that window is gone before it tells their
/// observers. The window is therefore removed in a second deferral, queued after everything the item did.
pub fn close(cx: &mut App) {
    cx.defer(|cx| cx.defer(close_now));
}

/// Closes the `opened`th menu unless a newer menu has replaced it.
fn close_if_opened(opened: u64, cx: &mut App) {
    cx.defer(move |cx| {
        cx.defer(move |cx| {
            if cx.default_global::<TrayMenuGlobal>().opened == opened {
                close_now(cx);
            }
        });
    });
}

/// Cleans up global state when the compositor closes an anchored popup directly (Wayland `xdg_popup.popup_done`).
fn on_window_released(opened: u64, cx: &mut App) {
    let global = cx.default_global::<TrayMenuGlobal>();
    if global.opened == opened {
        global.open = false;
        global.window = None;
        sharex_ui::dismiss::clear_window_mouse_down_hook(cx);
    }
}

fn close_now(cx: &mut App) {
    sharex_ui::dismiss::clear_window_mouse_down_hook(cx);
    let global = cx.default_global::<TrayMenuGlobal>();
    if !std::mem::take(&mut global.open) {
        return;
    }
    let before = global.windows_before.take();
    let Some(handle) = global.window.take() else { return };
    if let Some(before) = before {
        // GPUI opens a window on a later turn of the main thread: this task, queued after the item's windows, finds
        // them open.
        let menu = handle.window_id();
        cx.spawn(async move |cx| cx.update(|cx| bring_new_windows_forward(&before, Some(menu), cx))).detach();
    }
    let _ = handle.update(cx, |view, window, _| {
        view.menu = None;
        window.remove_window();
    });
}

/// Brings the windows the menu's item opened (those not in `before`, other than the menu's own `menu` window) to the
/// front where the system leaves them behind ([`crate::sys::bring_opened_windows_forward`]: macOS, where the tray icon
/// and its menu don't activate ShareX, so Application settings... picked over the Finder opened behind it). A window
/// opened minimized or without the focus (Scrolling capture's, a toast) is left as it is.
fn bring_new_windows_forward(before: &[gpui::WindowId], menu: Option<gpui::WindowId>, cx: &mut App) {
    let opened: Vec<_> = cx
        .windows()
        .into_iter()
        .filter(|w| Some(w.window_id()) != menu && !before.contains(&w.window_id()) && !crate::platform::opened_without_focus(w.window_id(), cx))
        .collect();
    if !opened.is_empty() {
        crate::sys::bring_opened_windows_forward(&opened, cx);
    }
}

/// What the menu's own `on_close` does: the item clicked (or Escape) closes the menu before it runs, so the windows
/// there are now are the ones the item didn't open, and [`close`] closes the menu.
fn close_for_item(cx: &mut App) {
    let windows = cx.windows().iter().map(|w| w.window_id()).collect();
    let global = cx.default_global::<TrayMenuGlobal>();
    if global.open {
        global.windows_before = Some(windows);
        global.item_closed = Some(Instant::now());
    }
    close(cx);
}

/// What is left at `now` of the wait for a menu that closed for an item at `closed`; `None` when there is nothing to
/// wait for, as for a hotkey.
fn left_to_wait(closed: Option<Instant>, now: Instant) -> Option<Duration> {
    MENU_GONE.checked_sub(now.saturating_duration_since(closed?)).filter(|left| !left.is_zero())
}

/// How long a screenshot taken now would still have the menu in it (#1593).
pub(crate) fn time_to_leave(cx: &mut App) -> Option<Duration> {
    left_to_wait(cx.default_global::<TrayMenuGlobal>().item_closed, Instant::now())
}

/// Runs `read`, which takes a screenshot as it starts, once the menu that started it has left the screen: at once when
/// no menu just closed (a hotkey, a button). A window it opens after a wait is brought to the front as the ones an item
/// opens at once are.
pub(crate) fn after_menu_gone(cx: &mut App, read: impl FnOnce(&mut App) + 'static) {
    let Some(left) = time_to_leave(cx) else { return read(cx) };
    cx.spawn(async move |cx| {
        cx.background_executor().timer(left).await;
        let before: Vec<_> = cx.update(|cx| {
            let before = cx.windows().iter().map(|w| w.window_id()).collect();
            read(cx);
            before
        });
        cx.update(|cx| bring_new_windows_forward(&before, None, cx));
    })
    .detach();
}

/// Whether the tray menu or a context menu from [`show_context_menu`] is open.
pub(crate) fn is_open(cx: &mut App) -> bool {
    cx.default_global::<TrayMenuGlobal>().open
}

/// Creates the menu window over `bounds`, the menu to open at `at` in it, once GPUI has opened it.
async fn create_window(
    bounds: Bounds<Pixels>,
    at: Point<Pixels>,
    display: Option<DisplayId>,
    anchor: Option<MenuAnchor>,
    popup_size: gpui::Size<Pixels>,
    opened: u64,
    cx: &mut gpui::AsyncApp,
) -> Option<(WindowHandle<TrayMenuWindow>, MenuWindow)> {
    let mut how = MenuWindow::current(anchor.is_some());
    let window_bounds = if how == MenuWindow::Anchored { Bounds::new(point(px(0.0), px(0.0)), popup_size) } else { bounds };
    let window_display = if how == MenuWindow::Anchored { None } else { display };
    let mut result = cx.update(|cx| open_menu_window(how, window_bounds, at, window_display, anchor, opened, cx)).await;
    if how == MenuWindow::Anchored && result.is_err() {
        log::warn!("anchored popup menu failed, falling back to non-anchored window");
        how = MenuWindow::current(false);
        result = cx.update(|cx| open_menu_window(how, bounds, at, display, None, opened, cx)).await;
    }
    if how == MenuWindow::Overlay && result.as_ref().is_err_and(sharex_region::overlay::layer_shell_unsupported) {
        log::warn!("the compositor has no layer-shell; menus open in a popup window from now on");
        LAYER_SHELL_REFUSED.store(true, Ordering::Relaxed);
        how = MenuWindow::Fresh;
        result = cx.update(|cx| open_menu_window(how, bounds, at, display, None, opened, cx)).await;
    }
    match result {
        Ok(handle) => Some((handle, how)),
        Err(e) => {
            log::error!("creating the tray menu window failed: {e:#}");
            None
        }
    }
}

/// Wayland `xdg_popup` options for a context menu anchored to `parent` at `position` (#1434).
fn anchored_popup_options(parent: gpui::AnyWindowHandle, position: Point<Pixels>) -> gpui::popup::PopupOptions {
    use gpui::popup::{PopupAnchor, PopupConstraintAdjustment, PopupGravity, PopupOptions};
    PopupOptions {
        parent,
        anchor_rect: Bounds::new(position, size(px(1.0), px(1.0))),
        anchor: PopupAnchor::TopLeft,
        gravity: PopupGravity::BottomRight,
        constraint_adjustment: PopupConstraintAdjustment::FLIP_X
            | PopupConstraintAdjustment::FLIP_Y
            | PopupConstraintAdjustment::SLIDE_X
            | PopupConstraintAdjustment::SLIDE_Y,
        offset: point(px(0.0), px(0.0)),
        grab: true,
    }
}

#[cfg(target_os = "linux")]
fn window_kind(how: MenuWindow, anchor: Option<MenuAnchor>) -> WindowKind {
    use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
    match how {
        MenuWindow::Anchored => match anchor {
            Some(a) => WindowKind::AnchoredPopup(anchored_popup_options(a.parent, a.position)),
            None => WindowKind::PopUp,
        },
        MenuWindow::Overlay => WindowKind::LayerShell(LayerShellOptions {
            namespace: "sharex-menu".into(),
            layer: Layer::Overlay,
            anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            // Over panels too, so a click on one closes the menu.
            exclusive_zone: Some(px(-1.0)),
            exclusive_edge: None,
            margin: None,
            // For Escape.
            keyboard_interactivity: KeyboardInteractivity::Exclusive,
        }),
        MenuWindow::Fresh => WindowKind::PopUp,
    }
}

/// `WindowKind::LayerShell` only exists in GPUI on Linux.
#[cfg(not(target_os = "linux"))]
fn window_kind(how: MenuWindow, anchor: Option<MenuAnchor>) -> WindowKind {
    match (how, anchor) {
        (MenuWindow::Anchored, Some(a)) => WindowKind::AnchoredPopup(anchored_popup_options(a.parent, a.position)),
        _ => WindowKind::PopUp,
    }
}

fn open_menu_window(
    how: MenuWindow,
    bounds: Bounds<Pixels>,
    at: Point<Pixels>,
    display: Option<DisplayId>,
    anchor: Option<MenuAnchor>,
    opened: u64,
    cx: &mut App,
) -> gpui::Task<anyhow::Result<WindowHandle<TrayMenuWindow>>> {
    if how == MenuWindow::Fresh {
        // X11: only the pixel under the pointer shows until the menu is drawn and the window cut to it
        // ([`show_only_menu`]).
        sharex_ui::native::note_unshown_window(bounds, at);
    }
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id: display,
        titlebar: None,
        focus: true,
        show: true,
        kind: window_kind(how, anchor),
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        // A plain popup: no Windows frame or border around the transparent window.
        crate::platform::make_menu_popup(window, false, None, cx);
        cx.new(|cx| {
            cx.on_release(move |_, cx| on_window_released(opened, cx)).detach();
            let activation = cx.observe_window_activation(window, |_, window, cx| {
                // Only the window of the open menu closes it: one removed for the next menu does not.
                let this = window.window_handle().window_id();
                if !window.is_window_active() && cx.default_global::<TrayMenuGlobal>().window.is_some_and(|h| h.window_id() == this) {
                    close(cx);
                }
            });
            let awaiting_pointer = how == MenuWindow::Overlay;
            if awaiting_pointer {
                wait_for_pointer(cx);
            }
            TrayMenuWindow {
                menu: None,
                position: point(px(0.0), px(0.0)),
                awaiting_pointer,
                anchored: how == MenuWindow::Anchored,
                popup_size: Rc::new(Cell::new(bounds.size)),
                input_panels: Default::default(),
                focus: cx.focus_handle(),
                shown: Default::default(),
                _activation: activation,
            }
        })
    })
}

/// Asks for the pointer until the overlay has it, then gives up and opens the menu where the caller put it.
fn wait_for_pointer(cx: &mut Context<TrayMenuWindow>) {
    cx.spawn(async move |this, cx| {
        for _ in 0..POINTER_ASKS {
            // The overlay is on screen first.
            cx.background_executor().timer(POINTER_ASK).await;
            if !this.update(cx, |view, _| view.awaiting_pointer).unwrap_or(false) {
                return;
            }
            let asked = match cx.update(ask_for_pointer) {
                Some(asking) => asking.await.ok(),
                None => None,
            };
            cx.background_executor().timer(POINTER_ASK).await;
            if let Some(asked) = asked {
                let _ = asked.update(cx, |_, window, _| window.remove_window());
            }
        }
        let _ = this.update(cx, |view, cx| view.place_menu(None, cx));
    })
    .detach();
}

/// Sway tells a surface that appears under a still pointer where it is only once the pointer moves or another surface
/// appears, so one appears: 1x1, empty, without input, and the caller removes it again.
#[cfg(target_os = "linux")]
fn ask_for_pointer(cx: &mut App) -> Option<gpui::Task<anyhow::Result<WindowHandle<gpui::Empty>>>> {
    use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.0), px(0.0)), size(px(1.0), px(1.0))))),
        titlebar: None,
        focus: false,
        kind: WindowKind::LayerShell(LayerShellOptions {
            namespace: "sharex-menu-pointer".into(),
            layer: Layer::Overlay,
            anchor: Anchor::TOP | Anchor::LEFT,
            exclusive_zone: None,
            exclusive_edge: None,
            margin: None,
            keyboard_interactivity: KeyboardInteractivity::None,
        }),
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    Some(cx.open_window(options, |window, cx| {
        window.set_input_region(Some(&[]));
        cx.new(|_| gpui::Empty)
    }))
}

#[cfg(not(target_os = "linux"))]
fn ask_for_pointer(_cx: &mut App) -> Option<gpui::Task<anyhow::Result<WindowHandle<gpui::Empty>>>> {
    None
}

/// Opens the tray menu at a desktop pixel position, or closes it when it is open (`ToggleTrayMenu`).
pub fn show(physical: (i32, i32), cx: &mut App) {
    if is_open(cx) {
        close(cx);
        return;
    }
    let menu = cx.new(|_| FlyoutMenu::new("tray-menu", crate::menus::tray_menu, |_, cx| close_for_item(cx)).to_window_edges());
    let Some(place) = place_at(physical) else { return };
    open_menu(place, None, menu.clone(), cx);
    // `TrayAutoExpandCaptureMenu`: the first item's submenu (Capture) opens with the menu.
    if crate::state::AppState::get(cx).config.tray_auto_expand_capture_menu
        && let Some(index) = first_item(&crate::menus::tray_menu(cx))
    {
        menu.update(cx, |menu, cx| menu.open_submenu(index, cx));
    }
}

/// The first item of a menu, past any separators (`menu.Items.OfType<MenuItem>().FirstOrDefault()`).
fn first_item(entries: &[FlyoutEntry]) -> Option<usize> {
    entries.iter().position(|e| matches!(e, FlyoutEntry::Item(_)))
}

/// Opens a `ContextMenu` style menu in the same popup window, for windows too small to hold their own context menu
/// (the Actions toolbar), at a desktop pixel position, or where the monitors cannot be read (Wayland without
/// XWayland) at `fallback`: a GPUI display's bounds and the position in them. It closes like the tray menu.
pub fn show_context_menu(
    physical: Option<(i32, i32)>,
    fallback: Option<(Bounds<Pixels>, Point<Pixels>)>,
    anchor: Option<MenuAnchor>,
    source: impl Fn(&App) -> Vec<FlyoutEntry> + 'static,
    cx: &mut App,
) {
    let place = physical
        .and_then(place_at)
        .or_else(|| fallback.map(|(bounds, local)| (bounds, local, None)))
        .or_else(|| anchor.map(|a| (Bounds::new(point(px(0.0), px(0.0)), size(px(1.0), px(1.0))), a.position, None)));
    let anchored = MenuWindow::current(anchor.is_some()) == MenuWindow::Anchored;
    let menu = cx.new(|_| {
        let m = FlyoutMenu::context("context-menu", source, |_, cx| close_for_item(cx)).to_window_edges();
        if anchored { m.in_own_window() } else { m }
    });
    if let Some(place) = place {
        open_menu(place, anchor, menu, cx);
    }
}

/// Opens a tray icon's own `NativeMenu` at a desktop pixel position, as Avalonia's Windows tray shows it: a
/// `MenuFlyoutPresenter` ([`FlyoutMenu::menu_flyout`]) in a popup at the pointer. It closes like the tray menu.
#[cfg(any(windows, target_os = "macos"))]
pub fn show_tray_icon_menu(physical: (i32, i32), source: impl Fn(&App) -> Vec<FlyoutEntry> + 'static, cx: &mut App) {
    let menu = cx.new(|_| FlyoutMenu::menu_flyout("tray-icon-menu", source, |_, cx| close_for_item(cx)).to_window_edges());
    if let Some(place) = place_at(physical) {
        open_menu(place, None, menu, cx);
    }
}

/// Draws the open menu again, after what its entries show changed.
#[cfg(any(windows, target_os = "macos"))]
pub fn refresh(cx: &mut App) {
    if !is_open(cx) {
        return;
    }
    if let Some(handle) = cx.default_global::<TrayMenuGlobal>().window {
        let _ = handle.update(cx, |_, _, cx| cx.notify());
    }
}

/// Where the menu window goes: its logical bounds, the menu position in them, and the monitor in desktop pixels.
type MenuPlace = (Bounds<Pixels>, Point<Pixels>, Option<crate::sys::DesktopRect>);

/// The menu window over the work area of the monitor under a desktop pixel position: its logical bounds, the position
/// in them, and the work area in desktop pixels. C#'s tray menus are popups the system keeps inside the work area,
/// clear of the taskbar (#999).
fn place_at(physical: (i32, i32)) -> Option<MenuPlace> {
    let monitors = sharex_region::overlay::gpui_monitors().unwrap_or_default();
    let monitor = monitors.iter().find(|m| m.bounds.contains(physical.0, physical.1)).or(monitors.first())?;
    let bounds = (monitor.bounds.x, monitor.bounds.y, monitor.bounds.width as i32, monitor.bounds.height as i32);
    let work = crate::sys::monitor_work_areas().into_iter().find(|(b, _)| *b == bounds).map_or(bounds, |(_, w)| w);
    Some(work_area_place(physical, bounds, monitor.logical, crate::notification::desktop_scale(monitor), work))
}

/// [`place_at`] for a monitor at `bounds` in desktop pixels and `logical` in global logical coordinates, `scale` device
/// pixels a logical pixel, whose work area is `work`.
fn work_area_place(physical: (i32, i32), bounds: crate::sys::DesktopRect, logical: (f32, f32, f32, f32), scale: f32, work: crate::sys::DesktopRect) -> MenuPlace {
    let to_logical = |v: i32| v as f32 / scale;
    let origin = point(px(logical.0 + to_logical(work.0 - bounds.0)), px(logical.1 + to_logical(work.1 - bounds.1)));
    let local = point(px(to_logical(physical.0 - work.0)), px(to_logical(physical.1 - work.1)));
    (Bounds::new(origin, size(px(to_logical(work.2)), px(to_logical(work.3)))), local, Some(work))
}

fn open_menu((bounds, local, physical_rect): MenuPlace, anchor: Option<MenuAnchor>, menu: Entity<FlyoutMenu>, cx: &mut App) {
    // A menu still open goes, and the new one gets a window at its own place.
    sharex_ui::dismiss::clear_window_mouse_down_hook(cx);
    if let Some(old) = cx.default_global::<TrayMenuGlobal>().window.take() {
        let _ = old.update(cx, |_, window, _| window.remove_window());
    }
    // A caller that gave a display's bounds gets the window on that display; otherwise the system chooses.
    let display = physical_rect.is_none().then(|| cx.displays().into_iter().find(|d| d.bounds() == bounds).map(|d| d.id())).flatten();
    let popup_size = if MenuWindow::current(anchor.is_some()) == MenuWindow::Anchored { anchor.map_or(bounds.size, |a| menu.read(cx).popup_size(a.scale, cx)) } else { bounds.size };
    // The menu counts as open from now on, while its window opens, so the next toggle closes it rather than opening a
    // second one.
    let global = cx.default_global::<TrayMenuGlobal>();
    global.shaped = false;
    global.open = true;
    global.windows_before = None;
    global.opened += 1;
    let opened = global.opened;
    cx.spawn(async move |cx| {
        let created = create_window(bounds, local, display, anchor, popup_size, opened, cx).await;
        cx.update(|cx| show_in_window(created, opened, menu, (bounds, local, physical_rect), cx));
    })
    .detach();
}

/// Shows the `opened`th menu in its new window, or removes the window when the menu was closed, or another opened,
/// while the window was opening.
fn show_in_window(
    created: Option<(WindowHandle<TrayMenuWindow>, MenuWindow)>,
    opened: u64,
    menu: Entity<FlyoutMenu>,
    (bounds, local, physical_rect): MenuPlace,
    cx: &mut App,
) {
    let global = cx.default_global::<TrayMenuGlobal>();
    let current = global.open && global.opened == opened;
    let Some((handle, how)) = created else {
        if current {
            global.open = false;
        }
        return;
    };
    if !current {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
        return;
    }
    global.window = Some(handle);
    let shown = handle.update(cx, |view, window, cx| {
        view.menu = Some(menu);
        view.position = local;
        cx.notify();
        // Over the monitor under the pointer, in front, with the keyboard focus for Escape; without desktop pixels,
        // where it is. On Windows that happens after this event (below).
        let native = crate::platform::native_handle(window);
        if native == 0 && how != MenuWindow::Anchored {
            match physical_rect {
                Some(rect) => crate::platform::show_popup(window, rect, cx),
                None => {
                    crate::platform::set_window_visible(window, true, cx);
                    window.activate_window();
                }
            }
        }
        let focus = view.focus.clone();
        window.focus(&focus, cx);
        native
    });
    let Ok(native) = shown else {
        // The window is gone (closed by the system); make a new one next time.
        let global = cx.default_global::<TrayMenuGlobal>();
        global.window = None;
        global.open = false;
        return;
    };
    if how == MenuWindow::Anchored {
        // Wayland `xdg_popup.grab` dismisses on presses to other apps (`popup_done`), while presses on ShareX's
        // own windows reach those windows directly; close this menu without consuming the press (#1434).
        let menu_id = handle.window_id();
        sharex_ui::dismiss::set_window_mouse_down_hook(
            move |clicked: gpui::AnyWindowHandle, cx: &mut App| {
                if clicked.window_id() != menu_id {
                    close_if_opened(opened, cx);
                }
            },
            cx,
        );
        return;
    }
    if native != 0 {
        // Moving the window onto another monitor waits until this event is done (`sys::show_popup_at`), and is
        // skipped when the menu was closed meanwhile.
        cx.spawn(async move |cx| {
            if cx.update(is_open) {
                crate::sys::show_popup_at(native, physical_rect, true);
            }
        })
        .detach();
    }
    watch_outside_clicks(bounds, opened, cx);
}

/// Closes the menu opened as the `opened`th one when a mouse button goes down outside it: outside its window (on another
/// monitor, or on the taskbar of its own), and once the window shows only the menu, outside what it shows, as the
/// system's own hit test finds it (it follows the window region or X shape), where the press goes on to the window
/// under it (#1410). Before that the window's own dismiss layer takes such a press. Windows and X11, where the buttons
/// are read; the press ends the watch either way.
fn watch_outside_clicks(bounds: Bounds<Pixels>, opened: u64, cx: &mut App) {
    cx.spawn(async move |cx| {
        let mut was_down = crate::platform::any_mouse_button_down();
        loop {
            cx.background_executor().timer(Duration::from_millis(15)).await;
            let current = cx.update(|cx| is_open(cx) && cx.default_global::<TrayMenuGlobal>().opened == opened);
            if !current {
                break;
            }
            let down = crate::platform::any_mouse_button_down();
            if down && !was_down {
                let target = cx.update(|cx| {
                    let menu = cx.default_global::<TrayMenuGlobal>();
                    let window = menu.window.filter(|_| menu.shaped)?;
                    window.update(cx, |_, window, _| sharex_ui::native::hit_target(window)).ok().flatten()
                });
                // Asked with the app no longer borrowed: Windows' hit test calls into the menu's window.
                let over_shown = target.and_then(sharex_ui::native::pointer_over);
                let inside = over_shown.unwrap_or_else(|| {
                    sharex_capture::cursor_position().or_else(sharex_ui::native::pointer_position).and_then(to_logical).is_none_or(|p| bounds.contains(&p))
                });
                if !inside {
                    cx.update(close);
                    break;
                }
            }
            was_down = down;
        }
    })
    .detach();
}

/// Desktop pixels to global logical coordinates through the monitor under the point.
fn to_logical(physical: (i32, i32)) -> Option<Point<Pixels>> {
    let monitors = sharex_region::overlay::gpui_monitors().unwrap_or_default();
    let monitor = monitors.iter().find(|m| m.bounds.contains(physical.0, physical.1)).or(monitors.first())?;
    let (lx, ly, _, _) = monitor.logical;
    let scale = crate::notification::desktop_scale(monitor);
    Some(point(px(lx + (physical.0 - monitor.bounds.x) as f32 / scale), px(ly + (physical.1 - monitor.bounds.y) as f32 / scale)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_read_waits_only_while_a_menu_just_closed() {
        let closed = Instant::now();
        // No menu closed for an item: a hotkey reads the screen at once.
        assert_eq!(left_to_wait(None, closed), None);
        // From the menu's item it waits for the rest of the time the menu may take to go.
        assert_eq!(left_to_wait(Some(closed), closed), Some(MENU_GONE));
        assert_eq!(left_to_wait(Some(closed), closed + MENU_GONE / 3), Some(MENU_GONE - MENU_GONE / 3));
        // Once it has gone there is nothing to wait for, so a later hotkey is not slower.
        assert_eq!(left_to_wait(Some(closed), closed + MENU_GONE), None);
        assert_eq!(left_to_wait(Some(closed), closed + MENU_GONE * 10), None);
    }

    #[test]
    fn the_first_item_is_past_any_separators() {
        let capture = || FlyoutEntry::parent("Capture", "", |_| Vec::new());
        assert_eq!(first_item(&[capture(), FlyoutEntry::Separator]), Some(0));
        assert_eq!(first_item(&[FlyoutEntry::Separator, capture()]), Some(1));
        assert_eq!(first_item(&[FlyoutEntry::Separator]), None);
    }

    #[test]
    fn the_shown_region_covers_the_pixels_each_panel_touches() {
        let panel = |x: f32, y: f32, w: f32, h: f32, radius: f32| sharex_ui::flyout::Panel { bounds: Bounds::new(point(px(x), px(y)), size(px(w), px(h))), radius };
        assert_eq!(shown_region(&[panel(100.0, 50.0, 200.0, 300.0, 6.0)], 1.0), vec![((100, 50, 200, 300), 6.0)]);
        // At 125%, edges between pixels go out to the pixel they touch; the radius scales too.
        assert_eq!(shown_region(&[panel(10.5, 3.0, 100.0, 20.1, 8.0)], 1.25), vec![((13, 3, 126, 26), 10.0)]);
    }

    #[test]
    fn the_closing_press_goes_on_except_on_wayland() {
        // #1410: on Windows and X11 the press beside the menu reaches the window under it.
        assert!(passes_closing_press("windows", false));
        assert!(passes_closing_press("linux", false));
        // Wayland: nothing would close the menu after it (D154).
        assert!(!passes_closing_press("linux", true));
        assert!(!passes_closing_press("macos", false));
    }

    #[test]
    fn each_menu_gets_a_window_of_its_own() {
        assert_eq!(MenuWindow::of("windows", false, false, false), MenuWindow::Fresh);
        assert_eq!(MenuWindow::of("windows", false, false, true), MenuWindow::Fresh);
        assert_eq!(MenuWindow::of("linux", true, false, false), MenuWindow::Overlay);
        assert_eq!(MenuWindow::of("linux", true, true, false), MenuWindow::Fresh);
        assert_eq!(MenuWindow::of("linux", true, false, true), MenuWindow::Anchored);
        assert_eq!(MenuWindow::of("linux", true, true, true), MenuWindow::Anchored);
        assert_eq!(MenuWindow::of("linux", false, false, false), MenuWindow::Fresh);
        assert_eq!(MenuWindow::of("linux", false, false, true), MenuWindow::Fresh);
        assert_eq!(MenuWindow::of("macos", false, false, false), MenuWindow::Fresh);
        assert_eq!(MenuWindow::of("macos", false, false, true), MenuWindow::Fresh);
    }

    #[test]
    fn wayland_context_menu_popup_grabs_and_flips_at_the_pointer() {
        use gpui::popup::{PopupAnchor, PopupConstraintAdjustment, PopupGravity};
        let parent: gpui::AnyWindowHandle = gpui::WindowHandle::<TrayMenuWindow>::new(gpui::WindowId::from(1u64)).into();
        let opts = anchored_popup_options(parent, point(px(42.0), px(18.0)));
        assert_eq!(opts.parent, parent);
        assert_eq!(opts.anchor_rect, Bounds::new(point(px(42.0), px(18.0)), size(px(1.0), px(1.0))));
        assert_eq!(opts.anchor, PopupAnchor::TopLeft);
        assert_eq!(opts.gravity, PopupGravity::BottomRight);
        assert_eq!(
            opts.constraint_adjustment,
            PopupConstraintAdjustment::FLIP_X
                | PopupConstraintAdjustment::FLIP_Y
                | PopupConstraintAdjustment::SLIDE_X
                | PopupConstraintAdjustment::SLIDE_Y,
        );
        assert!(opts.grab);
    }

    #[test]
    fn the_menu_window_covers_the_work_area_not_the_taskbar() {
        // 1920x1080 at 100% with a 48px taskbar at the bottom, the tray icon on the taskbar (#999).
        let (bounds, local, rect) = work_area_place((1800, 1060), (0, 0, 1920, 1080), (0.0, 0.0, 1920.0, 1080.0), 1.0, (0, 0, 1920, 1032));
        assert_eq!(bounds, Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1032.0))));
        assert_eq!(local, point(px(1800.0), px(1060.0)));
        assert_eq!(rect, Some((0, 0, 1920, 1032)));
        // A taskbar at the top of a 150% monitor right of the primary: the window starts below it.
        let (bounds, local, _) = work_area_place((2000, 100), (1920, 0, 2880, 1620), (1920.0, 0.0, 1920.0, 1080.0), 1.5, (1920, 72, 2880, 1548));
        assert_eq!(bounds, Bounds::new(point(px(1920.0), px(48.0)), size(px(1920.0), px(1032.0))));
        assert_eq!(local, point(px(80.0 / 1.5), px(28.0 / 1.5)));
    }
}
