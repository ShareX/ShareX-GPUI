//! The transparent windows over every monitor that the Ruler and the Screen color picker draw in: opening them, telling
//! which monitor and desktop pixel a point in one is, and closing them together.

use gpui::{point, px, size, AnyWindowHandle, App, Bounds, Context, Entity, FocusHandle, Pixels, Render, Window, WindowBackgroundAppearance, WindowHandle, WindowId};
use sharex_capture::MonitorInfo;
use sharex_region::overlay::{
    displays_are_x_screens, image_scale, layer_shell_unsupported, match_monitors, monitors_in_gpui_units, overlay_bounds, overlay_open_order, overlay_style,
    overlay_takes_keys, overlay_window_options, on_wayland, OverlayStyle,
};
use std::collections::HashMap;

/// The windows of one overlay, which its view keeps.
pub(crate) struct OverlayWindows {
    pub monitors: Vec<MonitorInfo>,
    pub focus: FocusHandle,
    /// Which monitor each window covers.
    slots: HashMap<WindowId, (usize, AnyWindowHandle)>,
    closing: bool,
    /// Tells the view when a window closes by itself.
    close_watch: Option<gpui::Subscription>,
    /// A Wayland layer surface is in use: window points map to capture pixels through the window's real size.
    layer: bool,
    /// The keyboard the focused window took on X11, given back as the overlay closes.
    keyboard: Option<sharex_ui::native::TakenKeyboard>,
}

impl OverlayWindows {
    /// No windows yet ([`open`]) for `monitors` as the capture crate gives them.
    pub fn new(mut monitors: Vec<MonitorInfo>, cx: &mut App) -> Self {
        monitors_in_gpui_units(&mut monitors, cx);
        Self { monitors, focus: cx.focus_handle(), slots: HashMap::new(), closing: false, close_watch: None, layer: false, keyboard: None }
    }

    /// The monitor `window` covers.
    pub fn monitor(&self, window: &Window) -> Option<usize> {
        self.slots.get(&window.window_handle().window_id()).map(|(monitor, _)| *monitor)
    }

    /// Capture pixels per window point in `window`, which covers `monitor`. A layer surface is sized by the compositor,
    /// so it is the real viewport that counts, as in Region Capture; elsewhere the monitor's own scale.
    pub fn scale(&self, window: &Window, monitor: usize) -> f32 {
        if self.layer { image_scale(window, self.monitors[monitor].bounds.width) } else { self.monitors[monitor].pixels_per_point() }
    }

    /// `ToScreen`: the desktop pixel under a window point.
    pub fn to_screen(&self, window: &Window, p: gpui::Point<Pixels>) -> Option<(i32, i32)> {
        let monitor = self.monitor(window)?;
        let b = self.monitors[monitor].bounds;
        let s = self.scale(window, monitor);
        Some((b.x + (f32::from(p.x) * s + 0.001).floor() as i32, b.y + (f32::from(p.y) * s + 0.001).floor() as i32))
    }

    /// Closes every window once the current update ends, after `before`, and gives the keyboard back. False when it was
    /// closing already.
    pub fn close(&mut self, before: impl FnOnce(&mut App) + 'static, cx: &mut App) -> bool {
        if std::mem::replace(&mut self.closing, true) {
            return false;
        }
        // Nothing left to watch.
        self.close_watch = None;
        let handles: Vec<AnyWindowHandle> = self.slots.values().map(|(_, h)| *h).collect();
        let keyboard = self.keyboard.take();
        cx.defer(move |cx| {
            before(cx);
            for h in handles {
                let _ = h.update(cx, |_, window, _| window.remove_window());
            }
            if let Some(keyboard) = keyboard {
                keyboard.give_back();
            }
        });
        true
    }
}

/// A view drawn in [`OverlayWindows`].
pub(crate) trait OverlayView: Render {
    /// The overlay's name in the log.
    const NAME: &'static str;

    fn windows(&mut self) -> &mut OverlayWindows;
    /// Closes the overlay ([`OverlayWindows::close`]): one of its windows closed by itself, or could not open.
    fn cancel(&mut self, cx: &mut Context<Self>);
    /// A window could not open, for more than the log.
    fn open_failed(_: &anyhow::Error, _: &mut App) {}
}

/// Where one of the windows opens.
struct Overlay {
    /// Its monitor.
    index: usize,
    bounds: Bounds<Pixels>,
    /// The bounds of a layer surface.
    layer_bounds: Bounds<Pixels>,
    display_id: Option<gpui::DisplayId>,
    /// Whether it is the one under the pointer, which takes the keyboard.
    focus: bool,
}

/// The size a layer surface asks for: the monitor's logical rectangle (never 0x0).
pub(crate) fn layer_bounds(m: &MonitorInfo) -> Bounds<Pixels> {
    let (x, y, w, h) = m.logical;
    Bounds::new(point(px(x), px(y)), size(px(w.max(1.0)), px(h.max(1.0))))
}

fn open_window<V: OverlayView>(style: OverlayStyle, o: &Overlay, title: &'static str, view: &Entity<V>, cx: &mut App) -> gpui::Task<anyhow::Result<WindowHandle<V>>> {
    let mut options = overlay_window_options(style, if style == OverlayStyle::LayerShell { o.layer_bounds } else { o.bounds }, o.display_id, o.focus);
    options.window_background = WindowBackgroundAppearance::Transparent;
    let v = view.clone();
    let (focus, index) = (o.focus, o.index);
    cx.open_window(options, move |window, cx| {
        // The slot before the window's first frame, which GPUI draws as it opens: without it that frame has nothing to
        // draw and nothing asks for the next.
        let any = window.window_handle();
        v.update(cx, |v, _| {
            v.windows().slots.insert(any.window_id(), (index, any));
        });
        // macOS: the whole display, menu bar included, not the part below it (#1505).
        sharex_ui::native::cover_screen(window, cx);
        window.set_window_title(title);
        if overlay_takes_keys(style, focus) {
            let handle = v.update(cx, |v, _| v.windows().focus.clone());
            window.focus(&handle, cx);
        }
        if focus {
            let keyboard = sharex_ui::native::take_overlay_keyboard(window, cx);
            v.update(cx, |v, _| v.windows().keyboard = keyboard);
        }
        v.clone()
    })
}

/// A window joined the overlay as it opened; one that opened after the overlay closed (Escape on a window already open,
/// or a failed open) closes again, with the keyboard it may have taken. A failed open closes the overlay. False once it
/// is closing.
fn joined<V: OverlayView>(opened: anyhow::Result<WindowHandle<V>>, view: &Entity<V>, cx: &mut App) -> bool {
    match opened {
        Ok(handle) if view.update(cx, |v, _| v.windows().closing) => {
            let keyboard = view.update(cx, |v, _| {
                v.windows().slots.remove(&handle.window_id());
                v.windows().keyboard.take()
            });
            if let Some(keyboard) = keyboard {
                keyboard.give_back();
            }
            let _ = handle.update(cx, |_, window, _| window.remove_window());
            false
        }
        Ok(_) => true,
        Err(e) => {
            log::error!("{}: {e:#}", V::NAME);
            V::open_failed(&e, cx);
            view.update(cx, |v, cx| v.cancel(cx));
            false
        }
    }
}

/// Opens a window titled `title` over each of the view's monitors, all drawn by `view`.
pub(crate) fn open<V: OverlayView>(view: Entity<V>, title: &'static str, cx: &mut App) {
    let monitors = view.update(cx, |v, _| v.windows().monitors.clone());
    let pointer = sharex_capture::cursor_position();
    let focused = pointer.and_then(|(x, y)| monitors.iter().position(|m| m.bounds.contains(x, y))).unwrap_or(0);
    let wayland = on_wayland();
    let mut style = overlay_style(std::env::consts::OS, wayland);
    let x_screens = displays_are_x_screens(std::env::consts::OS, wayland);
    view.update(cx, |v, _| v.windows().layer = style == OverlayStyle::LayerShell);
    let displays = cx.displays();
    let matched = match_monitors(&monitors, &displays);
    let overlays: Vec<Overlay> = overlay_open_order(style, monitors.len(), focused)
        .into_iter()
        .map(|index| {
            let monitor = &monitors[index];
            let display = matched[index].map(|i| &displays[i]);
            let bounds = overlay_bounds(monitor.logical, display.map(|d| d.bounds()), x_screens);
            Overlay { index, bounds, layer_bounds: layer_bounds(monitor), display_id: display.map(|d| d.id()), focus: index == focused }
        })
        .collect();
    // GPUI opens a window asynchronously. The first opens alone, as it shows whether layer surfaces work here; the others
    // then open together.
    cx.spawn(async move |cx| {
        let mut overlays = overlays.into_iter();
        let Some(first) = overlays.next() else { return };
        let mut opened = cx.update(|cx| open_window(style, &first, title, &view, cx)).await;
        if let Err(e) = &opened
            && style == OverlayStyle::LayerShell
            && layer_shell_unsupported(e)
        {
            // A compositor without wlr-layer-shell (GNOME): normal windows over each monitor.
            log::warn!("{}: layer-shell overlay unavailable ({e}); falling back to normal windows", V::NAME);
            style = OverlayStyle::Windowed;
            opened = cx
                .update(|cx| {
                    view.update(cx, |v, _| v.windows().layer = false);
                    open_window(style, &first, title, &view, cx)
                })
                .await;
        }
        if !cx.update(|cx| joined(opened, &view, cx)) {
            return;
        }
        let rest: Vec<_> = cx.update(|cx| overlays.map(|o| open_window(style, &o, title, &view, cx)).collect());
        // Every task is awaited, so that a window that opened after the overlay closed is closed too.
        for task in rest {
            let opened = task.await;
            cx.update(|cx| joined(opened, &view, cx));
        }
        cx.update(|cx| {
            // A compositor can close one layer surface by itself (monitor unplugged, session locked); the other windows
            // would be left stranded, so the whole overlay closes. `close` sets `closing` first, so its own closes are
            // ignored.
            let watched = view.downgrade();
            let subscription = cx.on_window_closed(move |cx, id| {
                let _ = watched.update(cx, |v, cx| {
                    let windows = v.windows();
                    if !windows.closing && windows.slots.contains_key(&id) {
                        v.cancel(cx);
                    }
                });
            });
            view.update(cx, |v, _| v.windows().close_watch = Some(subscription));
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixels_per_point_follows_the_capture() {
        let monitor = |width: u32, logical_width: f32, scale_factor: f32| MonitorInfo { id: 0,
            name: String::new(),
            primary: false,
            bounds: sharex_capture::PixelRect { x: 0, y: 0, width, height: 100 },
            scale_factor,
            logical: (0.0, 0.0, logical_width, 100.0),
        };
        assert_eq!(monitor(3000, 2000.0, 1.5).pixels_per_point(), 1.5);
        // macOS captures a 1x display next to a Retina one at 2x.
        assert_eq!(monitor(3840, 1920.0, 1.0).pixels_per_point(), 2.0);
    }

    #[test]
    fn layer_bounds_use_logical_size_and_never_empty() {
        let m = MonitorInfo { id: 0, name: String::new(), primary: true, bounds: sharex_capture::PixelRect { x: 0, y: 0, width: 3840, height: 2160 }, scale_factor: 1.25, logical: (0.0, 0.0, 3072.0, 1728.0) };
        assert_eq!(m.pixels_per_point(), 1.25);
        let b = layer_bounds(&m);
        assert_eq!((f32::from(b.size.width), f32::from(b.size.height)), (3072.0, 1728.0));
        let empty = MonitorInfo { id: 0, logical: (0.0, 0.0, 0.0, 0.0), ..m };
        let b = layer_bounds(&empty);
        assert_eq!((f32::from(b.size.width), f32::from(b.size.height)), (1.0, 1.0));
    }
}
