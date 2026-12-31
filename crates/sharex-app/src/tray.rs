//! The tray icon (`TrayIconService`). Left click runs `TrayLeftClickAction` (or `TrayLeftDoubleClickAction` on a
//! double click), middle click `TrayMiddleClickAction`, right click opens the tray menu.
//!
//! On Windows the tray menu is ShareX's own compact menu in a popup window at the pointer, as in ShareX. On macOS
//! and Linux, like ShareX's Avalonia `TrayIcon`, it is a native menu built from the same entries.

use crate::state::AppState;
use gpui::{App, Global};
use sharex_core::HotkeyType;
use std::time::{Duration, Instant};

#[cfg(any(windows, target_os = "macos"))]
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

struct Tray {
    #[cfg(any(windows, target_os = "macos"))]
    icon: TrayIcon,
    #[cfg(all(unix, not(target_os = "macos")))]
    handle: ksni::blocking::Handle<linux::ShareXTray>,
    /// The upload percentage the icon shows, or -1 for the ShareX icon (`lastIconStatus`).
    progress: i32,
    /// A left click waiting for a possible second click.
    pending_click: Option<Instant>,
    /// The button-up of a double click's second click arrives as one more click; it is ignored until then.
    ignore_clicks_until: Option<Instant>,
}

impl Global for Tray {}

/// The tray icon image, at the size the tray draws (`WindowsTrayIcon.SetIcon`): the icon has a small frame of its own,
/// which is sharper than a larger one shrunk by Windows.
fn icon_rgba() -> Option<(Vec<u8>, u32, u32)> {
    let image = crate::app_icon::image(tray_image_size())?;
    let (w, h) = image.dimensions();
    Some((image.into_raw(), w, h))
}

/// ShareX's blue, the upload percentage's fill (`Color.FromArgb(16, 116, 193)` in `TaskManager.UpdateTrayIcon`).
const UPLOAD_PROGRESS_FILL: (u8, u8, u8) = (16, 116, 193);

/// A tray icon showing a percentage, filled with `fill` from the bottom (`Helpers.GetProgressIconBytes`).
pub(crate) fn progress_icon(percentage: i32, (w, h): (u32, u32), fill: (u8, u8, u8)) -> Option<(Vec<u8>, u32, u32)> {
    use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, PremultipliedColorU8, Rect, Stroke, Transform};
    let percentage = percentage.clamp(0, 100);
    let mut pixmap = Pixmap::new(w, h)?;
    pixmap.fill(Color::from_rgba8(39, 39, 39, 255));
    let (r, g, b) = fill;
    let height = (h as f32 * (percentage as f32 / 100.0)) as u32;
    let mut paint = Paint::default();
    paint.anti_alias = true;
    if let Some(rect) = Rect::from_xywh(0.0, (h - height) as f32, w as f32, height as f32) {
        paint.set_color_rgba8(r, g, b, 255);
        pixmap.fill_rect(rect, &paint, Transform::identity(), None);
    }
    if height > 0 && height < h {
        // `ColorHelpers.LighterColor(color, 0.3f)`.
        let lighter = |c: u8| (c as f32 + (255.0 - c as f32) * 0.3) as u8;
        paint.set_color_rgba8(lighter(r), lighter(g), lighter(b), 255);
        let top = (h - height) as f32;
        let mut pb = PathBuilder::new();
        pb.move_to(0.0, top);
        pb.line_to((w - 1) as f32, top);
        if let Some(line) = pb.finish() {
            pixmap.stroke_path(&line, &paint, &Stroke { width: 1.0, ..Stroke::default() }, Transform::identity(), None);
        }
    }
    // Arial 10pt, its ink centered, at most 99 so it fits.
    let label = percentage.min(99).to_string();
    let spec = sharex_render::text::TextSpec { text: &label, family: "Arial", size: 10.0 * 96.0 / 72.0, bold: false, italic: false };
    let outline = sharex_render::text::engine().outline(&spec, None, sharex_render::text::LineAlign::Left);
    if let Some(path) = outline.path {
        let bounds = path.bounds();
        let x = ((w as f32 - bounds.width()) / 2.0 - bounds.left()).round();
        let y = ((h as f32 - bounds.height()) / 2.0 - bounds.top()).round();
        paint.set_color_rgba8(255, 255, 255, 255);
        pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::from_translate(x, y), None);
    }
    let pixels = pixmap.pixels_mut();
    for i in [0, w - 1, (h - 1) * w, h * w - 1] {
        pixels[i as usize] = PremultipliedColorU8::TRANSPARENT;
    }
    let rgba = pixmap.pixels().iter().flat_map(|p| {
        let c = p.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    });
    Some((rgba.collect(), w, h))
}

/// Shows the average upload percentage (`None` when no task works, see [`crate::progress_ui`]) on the tray icon,
/// and the ShareX icon again after (`TaskManager.UpdateTrayIcon`), when `TrayIconProgressEnabled` is on.
pub fn update_progress(average: Option<f64>, cx: &mut App) {
    if !cx.has_global::<Tray>() {
        return;
    }
    // `(int)averageProgress`.
    let progress = match average {
        Some(average) if AppState::get(cx).config.tray_icon_progress_enabled => average as i32,
        _ => -1,
    };
    let tray = cx.global_mut::<Tray>();
    if tray.progress == progress {
        return;
    }
    tray.progress = progress;
    if progress < 0 {
        set_icon(icon_rgba(), cx);
        return;
    }
    // Drawn off the main thread: the first text loads the system fonts.
    let size = crate::platform::small_icon_size();
    let icon = sharex_ui::large_stack::spawn_opt("tray-progress-icon", move || progress_icon(progress, size, UPLOAD_PROGRESS_FILL));
    cx.spawn(async move |cx| {
        let icon = icon.await;
        cx.update(|cx| {
            // A newer percentage may have taken over meanwhile.
            if cx.try_global::<Tray>().is_some_and(|t| t.progress == progress) {
                set_icon(icon, cx);
            }
        });
    })
    .detach();
}

fn set_icon(rgba: Option<(Vec<u8>, u32, u32)>, cx: &mut App) {
    let Some((rgba, w, h)) = rgba else { return };
    #[cfg(any(windows, target_os = "macos"))]
    {
        let result = tray_icon::Icon::from_rgba(rgba, w, h).map_err(|e| e.to_string());
        if let Err(e) = result.and_then(|icon| cx.global::<Tray>().icon.set_icon(Some(icon)).map_err(|e| e.to_string())) {
            log::error!("tray icon: {e}");
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        linux::set_icon(&cx.global::<Tray>().handle, linux::ksni_icon(&rgba, w, h), cx);
    }
}

/// Shows the ShareX icon again after `UseWhiteShareXIcon` changed (`MainForm.UpdateTrayIcon`); an upload
/// percentage keeps showing until the uploads end.
pub fn refresh_icon(cx: &mut App) {
    if cx.try_global::<Tray>().is_some_and(|t| t.progress < 0) {
        set_icon(icon_rgba(), cx);
    }
}

/// Sets the tray icon's tooltip, which follows the main window's title (`MainWindowIntegration.SetTitle` sets
/// `ToolTipText`). On Linux that is the StatusNotifierItem's title and tooltip.
pub fn set_tooltip(text: &str, cx: &mut App) {
    let Some(tray) = cx.try_global::<Tray>() else { return };
    #[cfg(any(windows, target_os = "macos"))]
    {
        if let Err(e) = tray.icon.set_tooltip(Some(text)) {
            log::error!("tray tooltip: {e}");
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        linux::set_title(&tray.handle, text.to_string(), cx);
    }
}

/// Whether the tray icon is shown (closing the main window then hides it instead of exiting). On Linux that needs a
/// StatusNotifierWatcher too: without one nobody could bring the hidden window back.
pub fn is_active(cx: &App) -> bool {
    #[cfg(all(unix, not(target_os = "macos")))]
    if !linux::online() {
        return false;
    }
    cx.has_global::<Tray>()
}

/// Shows the tray icon while `ShowTray` is on, also when that changes (`MainWindowIntegration.SetTrayVisible`).
pub fn init(cx: &mut App) {
    let mut shown = AppState::get(cx).config.show_tray;
    if shown {
        create(cx);
    }
    cx.observe_global::<AppState>(move |cx| {
        let show = AppState::get(cx).config.show_tray;
        if show == shown {
            return;
        }
        shown = show;
        if show {
            create(cx);
            // The percentage of the uploads that run now.
            crate::progress_ui::update(cx);
        } else {
            remove(cx);
        }
    })
    .detach();
}

/// Takes the tray icon away. A main window hidden in the tray is shown again, as nothing else could bring it back.
fn remove(cx: &mut App) {
    if !cx.has_global::<Tray>() {
        return;
    }
    let tray = cx.remove_global::<Tray>();
    #[cfg(all(unix, not(target_os = "macos")))]
    drop(tray.handle.shutdown());
    drop(tray);
    crate::main_window::show_if_hidden(cx);
}

fn create(cx: &mut App) {
    let title = crate::progress_ui::shown_title(cx);
    #[cfg(any(windows, target_os = "macos"))]
    {
        let Some((rgba, w, h)) = icon_rgba() else { return };
        let icon = match tray_icon::Icon::from_rgba(rgba, w, h) {
            Ok(i) => i,
            Err(e) => {
                log::error!("tray icon: {e}");
                return;
            }
        };
        let tray = TrayIconBuilder::new().with_icon(icon).with_tooltip(&title).with_menu_on_left_click(false).build();
        match tray {
            Ok(tray) => cx.set_global(Tray { icon: tray, progress: -1, pending_click: None, ignore_clicks_until: None }),
            Err(e) => {
                log::error!("creating the tray icon failed: {e}");
                return;
            }
        }
        listen(cx);
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        linux::init(title, cx);
    }
}

/// Starts taking the tray icons' events, once: they arrive through a channel the moment they happen, instead of
/// being polled. One handler serves ShareX's icon and the tools' icons ([`ToolTrayIcon`]), told apart by their id.
#[cfg(any(windows, target_os = "macos"))]
fn listen(cx: &mut App) {
    struct Listening;
    impl Global for Listening {}
    if cx.has_global::<Listening>() {
        return;
    }
    cx.set_global(Listening);
    let (sender, receiver) = async_channel::unbounded();
    TrayIconEvent::set_event_handler(Some(move |event| {
        let _ = sender.try_send(event);
    }));
    cx.spawn(async move |cx| {
        while let Ok(event) = receiver.recv().await {
            cx.update(|cx| on_event(event, cx));
        }
    })
    .detach();
}

/// What a click on each tool's tray icon does, by the icon's id.
#[derive(Default)]
struct ToolClicks(std::collections::HashMap<String, std::rc::Rc<dyn Fn(&mut App)>>);

impl Global for ToolClicks {}

/// The entries of a tool tray icon's menu, built when it opens.
pub type ToolMenu = std::rc::Rc<dyn Fn(&App) -> Vec<sharex_ui::flyout::FlyoutEntry>>;

/// The menus of the tools' tray icons that have one, by the icon's id.
#[derive(Default)]
struct ToolMenus(std::collections::HashMap<String, ToolMenu>);

impl Global for ToolMenus {}

#[cfg(any(windows, target_os = "macos"))]
fn on_event(event: TrayIconEvent, cx: &mut App) {
    // A tool's icon: `TrayIcon.Clicked` is a left click; a right click opens its `Menu`, if it has one.
    let click = cx.try_global::<ToolClicks>().and_then(|t| t.0.get(&event.id().0).cloned());
    if let Some(click) = click {
        match event {
            TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } => click(cx),
            TrayIconEvent::Click { button: MouseButton::Right, button_state: MouseButtonState::Up, position, ref id, .. } => {
                if let Some(menu) = cx.try_global::<ToolMenus>().and_then(|m| m.0.get(&id.0).cloned()) {
                    crate::tray_menu::show_tray_icon_menu((position.x as i32, position.y as i32), move |cx| menu(cx), cx);
                }
            }
            _ => {}
        }
        return;
    }
    if !cx.has_global::<Tray>() {
        return;
    }
    match event {
        TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } => left_click(cx),
        TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } => left_double_click(cx),
        TrayIconEvent::Click { button: MouseButton::Middle, button_state: MouseButtonState::Up, .. } => {
            let job = AppState::get(cx).config.tray_middle_click_action;
            crate::jobs::execute_job(job, None, cx);
        }
        TrayIconEvent::Click { button: MouseButton::Right, button_state: MouseButtonState::Up, position, .. } => {
            crate::tray_menu::show((position.x as i32, position.y as i32), cx);
        }
        _ => {}
    }
}

fn left_click(cx: &mut App) {
    if cx.has_global::<Tray>() && cx.global::<Tray>().ignore_clicks_until.is_some_and(|t| Instant::now() < t) {
        cx.global_mut::<Tray>().ignore_clicks_until = None;
        return;
    }
    let config = &AppState::get(cx).config;
    if config.tray_left_double_click_action == HotkeyType::None {
        let job = config.tray_left_click_action;
        crate::jobs::execute_job(job, None, cx);
    } else if cx.has_global::<Tray>() {
        // Wait for the double click time to tell a single click from a double click.
        let at = Instant::now();
        cx.global_mut::<Tray>().pending_click = Some(at);
        cx.spawn(async move |cx| {
            cx.background_executor().timer(double_click_time()).await;
            cx.update(|cx| check_single_click(at, cx));
        })
        .detach();
    }
}

/// Whether a left click is the second of a double click: one is waiting for it and there is a double click action.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn completes_double_click(first_click_waiting: bool, double_click_action: HotkeyType) -> bool {
    first_click_waiting && double_click_action != HotkeyType::None
}

/// A left click from a host that reports no double clicks (a StatusNotifierItem only says "activated"): the second one
/// within the double click time is the double click, as `DesktopTrayIconService.OnMouseUp` counts them.
#[cfg(all(unix, not(target_os = "macos")))]
fn left_click_counting(cx: &mut App) {
    let job = AppState::get(cx).config.tray_left_double_click_action;
    let waiting = cx.has_global::<Tray>() && cx.global::<Tray>().pending_click.is_some();
    if completes_double_click(waiting, job) {
        cx.global_mut::<Tray>().pending_click = None;
        crate::jobs::execute_job(job, None, cx);
    } else {
        left_click(cx);
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn left_double_click(cx: &mut App) {
    if cx.has_global::<Tray>() {
        let tray = cx.global_mut::<Tray>();
        tray.pending_click = None;
        tray.ignore_clicks_until = Some(Instant::now() + double_click_time());
    }
    let job = AppState::get(cx).config.tray_left_double_click_action;
    crate::jobs::execute_job(job, None, cx);
}

fn check_single_click(at: Instant, cx: &mut App) {
    if !cx.has_global::<Tray>() {
        return;
    }
    // A double click or a newer click took it over.
    if cx.global::<Tray>().pending_click == Some(at) {
        cx.global_mut::<Tray>().pending_click = None;
        let job = AppState::get(cx).config.tray_left_click_action;
        crate::jobs::execute_job(job, None, cx);
    }
}

fn double_click_time() -> Duration {
    #[cfg(windows)]
    {
        unsafe extern "system" {
            fn GetDoubleClickTime() -> u32;
        }
        Duration::from_millis(unsafe { GetDoubleClickTime() } as u64)
    }
    #[cfg(not(windows))]
    {
        Duration::from_millis(500)
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod linux {
    //! StatusNotifierItem tray through `ksni`, with a native D-Bus menu built from the tray menu entries.

    use super::*;
    use sharex_ui::flyout::{FlyoutEntry, Toggle};
    use std::sync::mpsc;

    /// A menu entry without closures, so the tray thread can hold it.
    #[derive(Clone)]
    pub struct Node {
        label: String,
        enabled: bool,
        checked: Option<bool>,
        id: usize,
        children: Vec<Node>,
        separator: bool,
        /// The item's icon as PNG, empty for none.
        icon: Vec<u8>,
    }

    pub struct ShareXTray {
        title: String,
        icon: Option<ksni::Icon>,
        menu: Vec<Node>,
        /// The generation of `menu` ([`build_menu`]).
        menu_generation: u64,
        events: async_channel::Sender<TrayMessage>,
    }

    pub enum TrayMessage {
        Activate,
        SecondaryActivate,
        /// An item of the menu of that generation was chosen.
        Menu(u64, usize),
        /// The host is about to show the menu: build it now and send it back (`NativeMenu.Opening`).
        Refresh(mpsc::Sender<(u64, Vec<Node>)>),
    }

    /// Whether a StatusNotifierWatcher is there to show the icons. `ksni` tells us when it goes and comes back.
    static WATCHER_ONLINE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

    /// Whether a tray host is showing the icon; with none (no panel, or one that has not started yet) closing the
    /// window must not hide ShareX into a tray nobody can see.
    pub fn online() -> bool {
        WATCHER_ONLINE.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(super) fn watcher_gone(reason: &ksni::OfflineReason) {
        if WATCHER_ONLINE.swap(false, std::sync::atomic::Ordering::Relaxed) {
            log::warn!("no StatusNotifierWatcher ({reason:?}): the tray icon shows up when a tray host starts");
        }
    }

    pub(super) fn watcher_back() {
        if !WATCHER_ONLINE.swap(true, std::sync::atomic::Ordering::Relaxed) {
            log::info!("a StatusNotifierWatcher is there: the tray icon is shown");
        }
    }

    /// The actions of the newest few menus, by generation: the host may still show an older one when a refresh came
    /// too late for the tray thread.
    #[derive(Default)]
    pub(super) struct Actions(pub(super) std::collections::VecDeque<(u64, Vec<sharex_ui::flyout::Action>)>);
    impl Global for Actions {}

    impl Actions {
        pub(super) fn get(&self, generation: u64, id: usize) -> Option<sharex_ui::flyout::Action> {
            self.0.iter().find(|(g, _)| *g == generation)?.1.get(id).cloned()
        }
    }

    fn convert(entries: Vec<FlyoutEntry>, actions: &mut Vec<sharex_ui::flyout::Action>, cx: &App) -> Vec<Node> {
        entries
            .into_iter()
            .map(|e| match e {
                FlyoutEntry::Separator => Node { label: String::new(), enabled: false, checked: None, id: 0, children: Vec::new(), separator: true, icon: Vec::new() },
                FlyoutEntry::Item(item) => {
                    let id = actions.len();
                    if let Some(a) = item.action.clone() {
                        actions.push(a);
                    } else {
                        actions.push(std::rc::Rc::new(|_| {}));
                    }
                    let children = match &item.children {
                        Some(sharex_ui::flyout::SubmenuSource::Menu(b)) => convert(b(cx), actions, cx),
                        Some(sharex_ui::flyout::SubmenuSource::Grid(g)) => convert(sharex_ui::tool_grid::as_menu(g, cx), actions, cx),
                        None => Vec::new(),
                    };
                    let checked = match item.toggle {
                        Toggle::CheckBox(c) | Toggle::Radio(c) => Some(c),
                        Toggle::None => None,
                    };
                    // In a dbusmenu label an underscore makes the next character the access key; two are one.
                    Node { label: item.label.replace('_', "__"), enabled: item.enabled, checked, id, children, separator: false, icon: Vec::new() }
                }
            })
            .collect()
    }

    /// A tray whose menu items report their id when chosen.
    pub trait MenuSink: ksni::Tray {
        fn menu_chosen(&mut self, id: usize);
    }

    impl MenuSink for ShareXTray {
        fn menu_chosen(&mut self, id: usize) {
            let _ = self.events.try_send(TrayMessage::Menu(self.menu_generation, id));
        }
    }

    fn to_ksni<T: MenuSink>(nodes: &[Node]) -> Vec<ksni::MenuItem<T>> {
        nodes
            .iter()
            .map(|n| {
                if n.separator {
                    return ksni::MenuItem::Separator;
                }
                if !n.children.is_empty() {
                    return ksni::menu::SubMenu { label: n.label.clone(), enabled: n.enabled, submenu: to_ksni(&n.children), ..Default::default() }.into();
                }
                let id = n.id;
                match n.checked {
                    Some(checked) => ksni::menu::CheckmarkItem {
                        label: n.label.clone(),
                        enabled: n.enabled,
                        checked,
                        activate: Box::new(move |t: &mut T| t.menu_chosen(id)),
                        ..Default::default()
                    }
                    .into(),
                    None => ksni::menu::StandardItem {
                        label: n.label.clone(),
                        enabled: n.enabled,
                        icon_data: n.icon.clone(),
                        activate: Box::new(move |t: &mut T| t.menu_chosen(id)),
                        ..Default::default()
                    }
                    .into(),
                }
            })
            .collect()
    }

    impl ksni::Tray for ShareXTray {
        fn id(&self) -> String {
            "ShareX".into()
        }

        fn title(&self) -> String {
            self.title.clone()
        }

        /// Avalonia's `SetToolTipText` sets the title and the tooltip, which some hosts show on hover.
        fn tool_tip(&self) -> ksni::ToolTip {
            ksni::ToolTip { title: self.title.clone(), ..Default::default() }
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            self.icon.clone().into_iter().collect()
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            let _ = self.events.try_send(TrayMessage::Activate);
        }

        fn secondary_activate(&mut self, _x: i32, _y: i32) {
            let _ = self.events.try_send(TrayMessage::SecondaryActivate);
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            to_ksni(&self.menu)
        }

        /// C# builds the native menu when it opens (`Menu.Opening`), so the window list, the check marks and the
        /// "Disable hotkeys" label are current. The main thread builds it; if it does not answer in time the
        /// menu the host has already stays.
        fn menu_about_to_show(&mut self) {
            let (reply, nodes) = mpsc::channel();
            if self.events.try_send(TrayMessage::Refresh(reply)).is_ok()
                && let Ok((generation, nodes)) = nodes.recv_timeout(Duration::from_millis(400))
            {
                self.menu = nodes;
                self.menu_generation = generation;
            }
        }

        fn watcher_online(&self) {
            watcher_back();
        }

        fn watcher_offline(&self, reason: ksni::OfflineReason) -> bool {
            watcher_gone(&reason);
            true
        }
    }

    /// Builds the menu and keeps its actions under a new generation, which the menu carries, so an item runs the
    /// action of the menu it was chosen from.
    fn build_menu(cx: &mut App) -> (u64, Vec<Node>) {
        static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let generation = GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let mut actions = Vec::new();
        let entries = crate::menus::tray_menu(cx);
        let nodes = convert(entries, &mut actions, cx);
        let kept = &mut cx.default_global::<Actions>().0;
        kept.push_back((generation, actions));
        if kept.len() > 4 {
            kept.pop_front();
        }
        (generation, nodes)
    }

    /// An RGBA image as a StatusNotifierItem pixmap: ARGB32 in network byte order.
    pub fn ksni_icon(rgba: &[u8], w: u32, h: u32) -> ksni::Icon {
        let data = rgba.chunks(4).flat_map(|p| [p[3], p[0], p[1], p[2]]).collect();
        ksni::Icon { width: w as i32, height: h as i32, data }
    }

    /// Sets the tray icon off the main thread, which `update` blocks until the tray service has sent it over
    /// D-Bus. Every update applies the newest icon, so the last one wins whatever order they run in.
    pub fn set_icon(handle: &ksni::blocking::Handle<ShareXTray>, icon: ksni::Icon, cx: &App) {
        static LATEST: std::sync::Mutex<Option<ksni::Icon>> = std::sync::Mutex::new(None);
        *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = Some(icon);
        let handle = handle.clone();
        cx.background_executor()
            .spawn(async move {
                handle.update(|t: &mut ShareXTray| t.icon = LATEST.lock().unwrap_or_else(|e| e.into_inner()).clone());
            })
            .detach();
    }

    /// Sets the tray's title off the main thread, the newest one winning, as [`set_icon`] does.
    pub fn set_title(handle: &ksni::blocking::Handle<ShareXTray>, title: String, cx: &App) {
        static LATEST: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
        *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = title;
        let handle = handle.clone();
        cx.background_executor()
            .spawn(async move {
                handle.update(|t: &mut ShareXTray| t.title = LATEST.lock().unwrap_or_else(|e| e.into_inner()).clone());
            })
            .detach();
    }

    /// What a tool's tray icon shows; the tray thread copies the newest of it, so the last change wins whatever
    /// order the updates run in.
    #[derive(Clone)]
    pub struct ToolTrayLatest {
        pub title: String,
        pub icon: ksni::Icon,
        pub menu: Vec<Node>,
    }

    /// A tool's tray icon ([`super::ToolTrayIcon`]): an icon, a tooltip and a menu; activating it is a click.
    pub struct ToolTray {
        id: &'static str,
        shown: ToolTrayLatest,
        events: async_channel::Sender<ToolMessage>,
    }

    pub enum ToolMessage {
        Activate,
        Menu(usize),
    }

    impl MenuSink for ToolTray {
        fn menu_chosen(&mut self, id: usize) {
            let _ = self.events.try_send(ToolMessage::Menu(id));
        }
    }

    impl ksni::Tray for ToolTray {
        fn id(&self) -> String {
            format!("sharex-{}", self.id)
        }

        fn title(&self) -> String {
            self.shown.title.clone()
        }

        fn tool_tip(&self) -> ksni::ToolTip {
            ksni::ToolTip { title: self.shown.title.clone(), ..Default::default() }
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            vec![self.shown.icon.clone()]
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            let _ = self.events.try_send(ToolMessage::Activate);
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            to_ksni(&self.shown.menu)
        }
    }

    /// The actions of the tools' tray menus, by the icon's id.
    #[derive(Default)]
    struct ToolActions(std::collections::HashMap<&'static str, Vec<sharex_ui::flyout::Action>>);
    impl Global for ToolActions {}

    /// A tool's tray menu as menu nodes, with their icons (the recording's `SetTrayMenuIcon`; ShareX's own tray menu
    /// has none, as in C#'s `BuildNativeMenu`); their actions are kept for when one is chosen.
    pub fn tool_menu(id: &'static str, entries: Vec<FlyoutEntry>, cx: &mut App) -> Vec<Node> {
        let icons: Vec<Vec<u8>> = entries
            .iter()
            .map(|e| match e {
                FlyoutEntry::Item(sharex_ui::flyout::FlyoutItem { icon: sharex_ui::flyout::EntryIcon::Key(key), .. }) => {
                    let theme = sharex_ui::Theme::get(cx);
                    menu_icon_png(key, theme.icon_pack, theme.palette.is_dark())
                }
                _ => Vec::new(),
            })
            .collect();
        let mut actions = Vec::new();
        let mut nodes = convert(entries, &mut actions, cx);
        for (node, icon) in nodes.iter_mut().zip(icons) {
            node.icon = icon;
        }
        cx.default_global::<ToolActions>().0.insert(id, actions);
        nodes
    }

    /// A menu item's icon as dbusmenu `icon-data`: the app icon at 16px, white in the dark theme and black in the light
    /// one (`SetTrayMenuIcon`, `TrayIconImage.CreateImage`), as PNG.
    pub(super) fn menu_icon_png(key: &str, pack: sharex_icons::IconPack, dark: bool) -> Vec<u8> {
        let color = if dark { [255, 255, 255, 255] } else { [0, 0, 0, 255] };
        let Some(bitmap) = sharex_icons::rasterize(key, pack, dark, color, 16) else { return Vec::new() };
        let Some(image) = image::RgbaImage::from_raw(bitmap.width, bitmap.height, bitmap.rgba) else { return Vec::new() };
        let mut png = std::io::Cursor::new(Vec::new());
        match image.write_to(&mut png, image::ImageFormat::Png) {
            Ok(()) => png.into_inner(),
            Err(_) => Vec::new(),
        }
    }

    /// Changes what a tool's tray icon shows, sent off the main thread as [`set_icon`] does.
    pub fn update_tool(
        handle: &ksni::blocking::Handle<ToolTray>,
        latest: &std::sync::Arc<std::sync::Mutex<ToolTrayLatest>>,
        change: impl FnOnce(&mut ToolTrayLatest),
        cx: &App,
    ) {
        change(&mut latest.lock().unwrap_or_else(|e| e.into_inner()));
        let (handle, latest) = (handle.clone(), latest.clone());
        cx.background_executor()
            .spawn(async move {
                handle.update(move |t: &mut ToolTray| t.shown = latest.lock().unwrap_or_else(|e| e.into_inner()).clone());
            })
            .detach();
    }

    #[allow(clippy::type_complexity)]
    pub fn spawn_tool(
        id: &'static str,
        title: String,
        icon: ksni::Icon,
        menu: Vec<Node>,
        cx: &mut App,
    ) -> Option<(ksni::blocking::Handle<ToolTray>, std::sync::Arc<std::sync::Mutex<ToolTrayLatest>>)> {
        use ksni::blocking::TrayMethods;
        let (tx, rx) = async_channel::unbounded();
        let shown = ToolTrayLatest { title, icon, menu };
        let latest = std::sync::Arc::new(std::sync::Mutex::new(shown.clone()));
        // Without a watcher this fails, so the caller keeps its window (Auto capture hides it only into a visible icon).
        let handle = ToolTray { id, shown, events: tx }.spawn().map_err(|e| log::error!("creating the {id} tray icon failed: {e}")).ok()?;
        let alive = handle.clone();
        // Ends when the tray service lets go of the tool's tray.
        cx.spawn(async move |cx| {
            while let Ok(message) = rx.recv().await {
                if alive.is_closed() {
                    break;
                }
                cx.update(|cx| match message {
                    ToolMessage::Activate => {
                        let click = cx.try_global::<super::ToolClicks>().and_then(|t| t.0.get(id).cloned());
                        if let Some(click) = click {
                            click(cx);
                        }
                    }
                    ToolMessage::Menu(index) => {
                        let action = cx.try_global::<ToolActions>().and_then(|a| a.0.get(id)?.get(index).cloned());
                        if let Some(action) = action {
                            cx.defer(move |cx| action(cx));
                        }
                    }
                });
            }
        })
        .detach();
        Some((handle, latest))
    }

    pub fn init(title: String, cx: &mut App) {
        use ksni::blocking::TrayMethods;
        let icon = icon_rgba().map(|(rgba, w, h)| ksni_icon(&rgba, w, h));
        let (tx, rx) = async_channel::unbounded();
        let (menu_generation, menu) = build_menu(cx);
        let tray = ShareXTray { title, icon, menu, menu_generation, events: tx };
        // With no StatusNotifierWatcher yet (a panel that starts after ShareX does at login) the icon waits for one
        // instead of never appearing.
        let handle = match tray.assume_sni_available(true).spawn() {
            Ok(h) => h,
            Err(e) => {
                log::error!("creating the tray icon failed: {e}");
                return;
            }
        };
        cx.set_global(Tray { handle: handle.clone(), progress: -1, pending_click: None, ignore_clicks_until: None });
        cx.spawn(async move |cx| {
            while let Ok(message) = rx.recv().await {
                cx.update(|cx| match message {
                    TrayMessage::Refresh(reply) => {
                        let (generation, nodes) = build_menu(cx);
                        // The tray gave up waiting: nothing shows this menu, so its actions must not push out the
                        // ones of the menu that is shown.
                        if reply.send((generation, nodes)).is_err() {
                            cx.global_mut::<Actions>().0.retain(|(g, _)| *g != generation);
                        }
                    }
                    TrayMessage::Activate => left_click_counting(cx),
                    TrayMessage::SecondaryActivate => {
                        let job = AppState::get(cx).config.tray_middle_click_action;
                        crate::jobs::execute_job(job, None, cx);
                    }
                    TrayMessage::Menu(generation, id) => {
                        let action = cx.try_global::<Actions>().and_then(|a| a.get(generation, id));
                        if let Some(action) = action {
                            cx.defer(move |cx| action(cx));
                        }
                    }
                });
            }
        })
        .detach();
    }
}

/// A tool's own tray icon next to ShareX's: Auto capture's while it is hidden in the tray, the screen recording's
/// while it records (their `TrayIcon`s, drawn with `TrayIconImage` from an app icon). A left click runs `on_click`, a
/// right click opens its menu if it has one. Dropping it removes the icon. An app icon it shows is drawn again when
/// the tray's mode changes ([`TrayMode`]).
pub struct ToolTrayIcon {
    icon: std::rc::Rc<ToolIcon>,
    _mode: gpui::Subscription,
}

/// The icon of a [`ToolTrayIcon`].
pub struct ToolIcon {
    #[cfg(any(windows, target_os = "macos"))]
    icon: TrayIcon,
    #[cfg(all(unix, not(target_os = "macos")))]
    id: &'static str,
    #[cfg(all(unix, not(target_os = "macos")))]
    handle: ksni::blocking::Handle<linux::ToolTray>,
    #[cfg(all(unix, not(target_os = "macos")))]
    latest: std::sync::Arc<std::sync::Mutex<linux::ToolTrayLatest>>,
    /// The app icon shown, to draw again for another mode; `None` while it shows another image (a percentage).
    app_icon: std::cell::RefCell<Option<AppIcon>>,
    /// The tray's mode ([`light_tray`]) the app icon was drawn for; `None` for a template image, which the menu bar
    /// colours itself.
    drawn_for: std::cell::Cell<Option<bool>>,
}

#[cfg(all(unix, not(target_os = "macos")))]
impl Drop for ToolIcon {
    fn drop(&mut self) {
        let handle = self.handle.clone();
        std::thread::spawn(move || {
            handle.shutdown().wait();
        });
    }
}

impl std::ops::Deref for ToolTrayIcon {
    type Target = ToolIcon;
    fn deref(&self) -> &ToolIcon {
        &self.icon
    }
}

/// An RGBA image and its size.
pub type TrayImage = (Vec<u8>, u32, u32);

/// An app icon for a tray: its key, and its colour or `None` for the tray's own (white or black).
#[derive(Clone, PartialEq)]
struct AppIcon {
    key: String,
    color: Option<[u8; 4]>,
}

/// The size, in pixels, an app icon is drawn at for a tray: on Windows the small icon size, the image the system
/// picks from `TrayIconImage`'s multi-size icon; elsewhere 32px, which the host scales to its panel.
pub fn tray_image_size() -> u32 {
    if cfg!(windows) { crate::platform::small_icon_size().0 } else { 32 }
}

/// Whether the tray's icons are drawn black (`TrayIconImage.GetThemeIconColor`): on Windows when the taskbar is light
/// (`SystemUsesLightTheme`), on macOS when the system's mode is (not the theme ShareX gives its windows), elsewhere
/// when the system theme is. On macOS an icon in the tray's own colour is a template image instead
/// ([`is_template`]), which the menu bar colours for its own look.
fn light_tray(cx: &App) -> bool {
    crate::sys::light_taskbar()
        .unwrap_or_else(|| matches!(cx.window_appearance(), gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight))
}

/// Set each time the system's mode or colours may have changed ([`system_mode_changed`]): each tool's tray icon then
/// draws its app icon again if the tray's mode is no longer the one it was drawn for ([`needs_redraw`]).
pub struct TrayMode;
impl Global for TrayMode {}

/// Called when the system's light or dark mode or colours may have changed: the tools' tray icons drawn for another
/// mode are drawn again for this one (#1582). ShareX's own icon is the same in both.
pub fn system_mode_changed(cx: &mut App) {
    cx.set_global(TrayMode);
}

/// Whether an icon drawn for the tray's mode `drawn_for` (`None`: a template image) is drawn again in mode `light`.
fn needs_redraw(drawn_for: Option<bool>, light: bool) -> bool {
    drawn_for.is_some_and(|drawn| drawn != light)
}

/// Whether an app icon goes to the tray as a template image: where the system colours tray templates
/// (`sys::TRAY_TEMPLATES`, macOS), an icon in the tray's own colour from the modern pack (one colour). The menu bar draws
/// a template image in the colour of its own look, which can differ from the system's mode (it follows the wallpaper
/// under it), and draws it again when that changes (#1581). The vivid and legacy packs' icons have colours of their own,
/// and a template would keep only their outline.
fn is_template(color: Option<[u8; 4]>, cx: &App) -> bool {
    template_icon(crate::sys::TRAY_TEMPLATES, color, sharex_ui::Theme::get(cx).icon_pack)
}

/// [`is_template`] where the system has tray templates (`templates`) or not.
fn template_icon(templates: bool, color: Option<[u8; 4]>, pack: sharex_icons::IconPack) -> bool {
    templates && color.is_none() && pack == sharex_icons::IconPack::Modern
}

/// An app icon drawn for a tray in `color`, or in the tray's icon colour, white or black (`TrayIconImage`), and the
/// tray's mode it was drawn for, or `None` for a template image ([`is_template`]), drawn black.
fn draw_app_icon(key: &str, color: Option<[u8; 4]>, cx: &App) -> Option<(TrayImage, Option<bool>)> {
    let template = is_template(color, cx);
    let drawn_for = (!template).then(|| light_tray(cx));
    let light = drawn_for.unwrap_or(true);
    let asked = color;
    let color = color.unwrap_or(if light { [0, 0, 0, 255] } else { [255, 255, 255, 255] });
    let pack = tray_icon_pack(sharex_ui::Theme::get(cx).icon_pack, asked);
    let bitmap = sharex_icons::rasterize(key, pack, !light, color, tray_image_size())?;
    Some(((bitmap.rgba, bitmap.width, bitmap.height), drawn_for))
}

/// The pack a tray's app icon is drawn from when the theme's is `pack`, in a colour of its caller's or not. A vivid
/// picture has colours of its own, which would hide one that says something, such as the recording's red.
fn tray_icon_pack(pack: sharex_icons::IconPack, color: Option<[u8; 4]>) -> sharex_icons::IconPack {
    use sharex_icons::IconPack;
    if color.is_some() && pack == IconPack::Vivid { IconPack::Modern } else { pack }
}

impl ToolTrayIcon {
    /// Shows a tray icon `id` (one per tool) drawing the app icon `icon`, with `tooltip`.
    pub fn new(id: &'static str, icon: &str, tooltip: &str, on_click: impl Fn(&mut App) + 'static, cx: &mut App) -> Option<Self> {
        Self::with_app_icon(id, icon, None, tooltip, on_click, None, cx)
    }

    /// Shows a tray icon `id` drawing the app icon `key` in `color` ([`draw_app_icon`]), with `tooltip`, and `menu`
    /// on a right click.
    pub fn with_app_icon(
        id: &'static str,
        key: &str,
        color: Option<[u8; 4]>,
        tooltip: &str,
        on_click: impl Fn(&mut App) + 'static,
        menu: Option<ToolMenu>,
        cx: &mut App,
    ) -> Option<Self> {
        let (image, drawn_for) = draw_app_icon(key, color, cx)?;
        let icon = Self::create(id, image, drawn_for.is_none(), tooltip, on_click, menu, cx)?;
        *icon.app_icon.borrow_mut() = Some(AppIcon { key: key.to_owned(), color });
        icon.drawn_for.set(drawn_for);
        Some(icon)
    }

    fn create(
        id: &'static str,
        (rgba, w, h): TrayImage,
        template: bool,
        tooltip: &str,
        on_click: impl Fn(&mut App) + 'static,
        menu: Option<ToolMenu>,
        cx: &mut App,
    ) -> Option<Self> {
        cx.default_global::<ToolClicks>().0.insert(id.to_owned(), std::rc::Rc::new(on_click));
        match &menu {
            Some(menu) => cx.default_global::<ToolMenus>().0.insert(id.to_owned(), menu.clone()),
            None => cx.default_global::<ToolMenus>().0.remove(id),
        };
        #[cfg(any(windows, target_os = "macos"))]
        let icon = {
            let image = tray_icon::Icon::from_rgba(rgba, w, h).map_err(|e| log::error!("tool tray icon: {e}")).ok()?;
            let icon = crate::sys::tray_icon_builder(TrayIconBuilder::new().with_id(id), image, template)
                .with_tooltip(tooltip)
                .with_menu_on_left_click(false)
                .build()
                .map_err(|e| log::error!("creating the {id} tray icon failed: {e}"))
                .ok()?;
            listen(cx);
            ToolIcon { icon, app_icon: Default::default(), drawn_for: Default::default() }
        };
        #[cfg(all(unix, not(target_os = "macos")))]
        let icon = {
            let _ = template;
            let nodes = menu.map(|m| linux::tool_menu(id, m(cx), cx)).unwrap_or_default();
            let (handle, latest) = linux::spawn_tool(id, tooltip.to_owned(), linux::ksni_icon(&rgba, w, h), nodes, cx)?;
            ToolIcon { id, handle, latest, app_icon: Default::default(), drawn_for: Default::default() }
        };
        let icon = std::rc::Rc::new(icon);
        let weak = std::rc::Rc::downgrade(&icon);
        let mode = cx.observe_global::<TrayMode>(move |cx| {
            if let Some(icon) = weak.upgrade() {
                icon.redraw(cx);
            }
        });
        Some(Self { icon, _mode: mode })
    }
}

impl ToolIcon {
    /// Shows the app icon `key` in `color` ([`draw_app_icon`]) instead, drawn again when the tray's mode changes.
    pub fn set_app_icon(&self, key: &str, color: Option<[u8; 4]>, cx: &App) {
        let wanted = AppIcon { key: key.to_owned(), color };
        if let Some((image, drawn_for)) = draw_app_icon(key, color, cx) {
            self.show(image, drawn_for.is_none(), cx);
            *self.app_icon.borrow_mut() = Some(wanted);
            self.drawn_for.set(drawn_for);
        }
    }

    /// Shows `image` instead.
    pub fn set_image(&self, image: TrayImage, cx: &App) {
        self.app_icon.borrow_mut().take();
        self.drawn_for.set(None);
        self.show(image, false, cx);
    }

    /// Draws the app icon it shows again if it was drawn for another mode of the tray than the one now.
    fn redraw(&self, cx: &App) {
        if !needs_redraw(self.drawn_for.get(), light_tray(cx)) {
            return;
        }
        let Some(shown) = self.app_icon.borrow().clone() else { return };
        if let Some((image, drawn_for)) = draw_app_icon(&shown.key, shown.color, cx) {
            self.show(image, drawn_for.is_none(), cx);
            self.drawn_for.set(drawn_for);
        }
    }

    fn show(&self, (rgba, w, h): TrayImage, template: bool, cx: &App) {
        #[cfg(any(windows, target_os = "macos"))]
        {
            let _ = cx;
            let result = tray_icon::Icon::from_rgba(rgba, w, h).map_err(|e| e.to_string());
            let result = result.and_then(|icon| crate::sys::set_tray_icon(&self.icon, icon, template).map_err(|e| e.to_string()));
            if let Err(e) = result {
                log::error!("tool tray icon: {e}");
            }
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let _ = template;
            let icon = linux::ksni_icon(&rgba, w, h);
            linux::update_tool(&self.handle, &self.latest, |l| l.icon = icon, cx);
        }
    }

    /// Sets the tooltip (on Linux the StatusNotifierItem's title and tooltip).
    pub fn set_tooltip(&self, text: &str, cx: &App) {
        #[cfg(any(windows, target_os = "macos"))]
        {
            let _ = cx;
            if let Err(e) = self.icon.set_tooltip(Some(text)) {
                log::error!("tool tray tooltip: {e}");
            }
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let title = text.to_owned();
            linux::update_tool(&self.handle, &self.latest, |l| l.title = title, cx);
        }
    }

    /// Builds the menu again after what it shows changed. On Windows and macOS an open menu is drawn again (it reads
    /// its entries as it draws); a StatusNotifierItem host reads the menu ShareX last sent.
    pub fn refresh_menu(&self, cx: &mut App) {
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let Some(menu) = cx.try_global::<ToolMenus>().and_then(|m| m.0.get(self.id).cloned()) else { return };
            let nodes = linux::tool_menu(self.id, menu(cx), cx);
            linux::update_tool(&self.handle, &self.latest, |l| l.menu = nodes, cx);
        }
        #[cfg(any(windows, target_os = "macos"))]
        crate::tray_menu::refresh(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On macOS a tool's tray icon in the tray's own colour is a template image, which the menu bar colours for its
    /// look (D173); one with a colour of its own, a vivid or legacy pack icon, or any icon elsewhere is drawn as it is.
    #[test]
    fn a_tool_tray_icon_in_the_tray_colour_is_a_template_on_macos() {
        use sharex_icons::IconPack;
        assert!(template_icon(true, None, IconPack::Modern));
        assert!(!template_icon(true, Some([255, 0, 0, 255]), IconPack::Modern));
        assert!(!template_icon(true, None, IconPack::Vivid));
        assert!(!template_icon(true, None, IconPack::Legacy));
        assert!(!template_icon(false, None, IconPack::Modern));
    }

    /// With the default, vivid, pack the recording's tray icon still comes out red while recording and gold while
    /// waiting or paused.
    #[test]
    fn the_recording_tray_icon_keeps_its_state_colour() {
        use crate::screen_recording::record_tray::{GOLD, RED, RecordTrayImage};
        use sharex_icons::IconPack;
        for (image, expected) in [(RecordTrayImage::Video, RED), (RecordTrayImage::VideoOff, GOLD)] {
            let (key, color) = image.app_icon().unwrap();
            for pack in [IconPack::Vivid, IconPack::Modern] {
                let bitmap = sharex_icons::rasterize(key, tray_icon_pack(pack, color), false, color.unwrap(), 32).unwrap();
                let solid: Vec<_> = bitmap.rgba.chunks(4).filter(|p| p[3] == 255).collect();
                assert!(!solid.is_empty(), "{image:?} {pack:?}");
                assert!(solid.iter().all(|p| p[..3] == expected[..3]), "{image:?} {pack:?}");
            }
        }
    }

    /// Without a colour of its caller's, a tray icon keeps the pack's picture.
    #[test]
    fn a_tray_icon_without_a_colour_keeps_its_pack() {
        use sharex_icons::IconPack;
        for pack in [IconPack::Vivid, IconPack::Legacy, IconPack::Modern] {
            assert_eq!(tray_icon_pack(pack, None), pack);
        }
    }

    /// A tool's tray icon is drawn again only when the tray's mode is no longer the one it was drawn for, so a change
    /// it missed and then a change back still leave it right, and a template image (`None`) is never drawn again.
    #[test]
    fn a_tool_tray_icon_is_drawn_again_only_for_another_mode() {
        assert!(needs_redraw(Some(true), false));
        assert!(needs_redraw(Some(false), true));
        assert!(!needs_redraw(Some(true), true));
        assert!(!needs_redraw(Some(false), false));
        assert!(!needs_redraw(None, false));
        assert!(!needs_redraw(None, true));
    }

    #[test]
    fn a_second_click_is_a_double_click_only_with_a_double_click_action() {
        assert!(completes_double_click(true, HotkeyType::OpenMainWindow));
        assert!(!completes_double_click(false, HotkeyType::OpenMainWindow));
        assert!(!completes_double_click(true, HotkeyType::None));
    }

    /// An item runs the action of the menu it came from, also when a newer menu has been built since.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_menu_item_finds_the_actions_of_its_own_generation() {
        let action: sharex_ui::flyout::Action = std::rc::Rc::new(|_| {});
        let actions = linux::Actions([(1, vec![action.clone()]), (2, Vec::new())].into());
        assert!(actions.get(1, 0).is_some());
        assert!(actions.get(2, 0).is_none());
        assert!(actions.get(3, 0).is_none());
    }

    /// Closing the main window hides it into the tray only while a StatusNotifierWatcher shows the icon.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn the_tray_counts_as_shown_only_while_a_watcher_is_there() {
        assert!(linux::online());
        linux::watcher_gone(&ksni::OfflineReason::No);
        assert!(!linux::online());
        linux::watcher_back();
        assert!(linux::online());
    }

    #[test]
    fn progress_icon_fills_from_the_bottom() {
        let (rgba, w, h) = progress_icon(50, (16, 16), UPLOAD_PROGRESS_FILL).unwrap();
        assert_eq!((w, h, rgba.len()), (16, 16, 16 * 16 * 4));
        let px = |x: u32, y: u32| {
            let i = ((y * w + x) * 4) as usize;
            [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
        };
        // Rounded corners.
        for (x, y) in [(0, 0), (15, 0), (0, 15), (15, 15)] {
            assert_eq!(px(x, y)[3], 0);
        }
        // Background above, ShareX blue below the 8px bar's top edge.
        assert_eq!(px(1, 1), [39, 39, 39, 255]);
        assert_eq!(px(1, 14), [16, 116, 193, 255]);
        // 0% and 100% have no edge line and do not panic.
        assert_eq!(progress_icon(0, (16, 16), UPLOAD_PROGRESS_FILL).unwrap().0[(16 + 1) * 4 * 14..][..4], [39, 39, 39, 255]);
        assert!(progress_icon(100, (24, 24), UPLOAD_PROGRESS_FILL).is_some());
        // The recording's encoding fill.
        let (rgba, _, _) = progress_icon(50, (16, 16), (140, 0, 36)).unwrap();
        assert_eq!(rgba[(14 * 16 + 1) * 4..][..4], [140, 0, 36, 255]);
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn tool_menu_icons_are_16px_pngs_in_the_theme_colour() {
        for (dark, ink) in [(true, [255, 255, 255]), (false, [0, 0, 0])] {
            let png = linux::menu_icon_png(sharex_icons::app::STOP, sharex_icons::IconPack::Modern, dark);
            let image = image::load_from_memory_with_format(&png, image::ImageFormat::Png).unwrap().into_rgba8();
            assert_eq!(image.dimensions(), (16, 16));
            assert!(image.pixels().any(|p| p[3] == 255 && p.0[..3] == ink));
        }
    }
}
