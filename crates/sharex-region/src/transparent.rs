//! Transparent region capture (`RegionCaptureTransparentWindow`): a rectangle drawn over the live desktop, which is
//! captured after the selection windows close. One transparent window covers each monitor.

use crate::overlay::{layer_shell_unsupported, overlay_open_order, overlay_style, overlay_takes_keys, overlay_window_options, OverlayStyle};
use gpui::{
    canvas, div, fill, point, px, size, AnyWindowHandle, App, AppContext, Bounds, Context, CursorStyle, DispatchPhase,
    Entity, FocusHandle, HitboxBehavior, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, Styled, Window,
    WindowBackgroundAppearance, WindowHandle, WindowOptions,
};
use sharex_capture::{MonitorInfo, PixelRect};
use sharex_theme::Rgba8;
use sharex_ui::hsla;
use std::collections::HashMap;

/// Removes the selection windows and calls `then` once they are gone, which is when the screen can be captured
/// without them (#1511). `Window::remove_window` only starts it: GPUI on macOS closes the native window on a later
/// turn of the main loop, after the update that removed it, and that close fades the window out (a pop-up has AppKit's
/// utility window animation), so a capture that follows at once, or 50 ms later as C#'s `CaptureDelay` has it, found the
/// selection's outline still on screen. So the windows' close animation is turned off first, and `then` runs from a
/// task queued after the close, on a later turn, so that the close has run when it does.
fn remove_windows_then(handles: Vec<AnyWindowHandle>, cx: &mut App, then: impl FnOnce(&mut App) + 'static) {
    for h in handles {
        let _ = h.update(cx, |_, window, _| {
            sharex_ui::native::close_without_animation(window);
            window.remove_window();
        });
    }
    cx.spawn(async move |cx| {
        cx.update(then);
    })
    .detach();
}

/// `MinimumRectangleSize`: the selection must be wider and taller than this.
const MINIMUM_SIZE: u32 = 5;

type Done = Box<dyn FnOnce(Option<PixelRect>, &mut App)>;

struct TransparentSelection {
    screen: PixelRect,
    monitors: Vec<MonitorInfo>,
    /// Which monitor each window covers.
    slots: HashMap<gpui::WindowId, (usize, AnyWindowHandle)>,
    start: (i32, i32),
    end: (i32, i32),
    selecting: bool,
    suppress_right_release: bool,
    lock_cursor: bool,
    focus: FocusHandle,
    /// The keyboard the selection took on X11, to give back as it closes.
    keyboard: Option<sharex_ui::native::TakenKeyboard>,
    /// Ends the selection when one of its windows is closed another way (Alt+F4, the compositor).
    close_watch: Option<gpui::Subscription>,
    done: Option<Done>,
}

impl TransparentSelection {
    /// Desktop pixels per window point on a monitor ([`MonitorInfo::pixels_per_point`]): the monitor's scale factor
    /// when `logical` is just the rounded scaled width (as on X11 at fractional scales), else its bounds over its
    /// logical size (as on mixed-scale Wayland and macOS).
    fn pixels_per_point(&self, monitor: usize) -> f32 {
        self.monitors[monitor].pixels_per_point()
    }

    /// `ToScreenPixel`: the desktop pixel under a window point, clamped to the screen.
    fn to_screen(&self, window: &Window, p: Point<Pixels>) -> Option<(i32, i32)> {
        let (monitor, _) = self.slots.get(&window.window_handle().window_id())?;
        let m = self.monitors[*monitor].bounds;
        let s = self.pixels_per_point(*monitor);
        let x = m.x + (f32::from(p.x) * s + 0.001).floor() as i32;
        let y = m.y + (f32::from(p.y) * s + 0.001).floor() as i32;
        Some((x.clamp(self.screen.x, self.screen.right() - 1), y.clamp(self.screen.y, self.screen.bottom() - 1)))
    }

    /// `CaptureHelpers.CreateRectangle`: both corner pixels included.
    fn selection(&self) -> PixelRect {
        let (a, b) = (self.start, self.end);
        PixelRect { x: a.0.min(b.0), y: a.1.min(b.1), width: (a.0 - b.0).unsigned_abs() + 1, height: (a.1 - b.1).unsigned_abs() + 1 }
    }

    fn is_valid(r: &PixelRect) -> bool {
        r.width > MINIMUM_SIZE && r.height > MINIMUM_SIZE
    }

    fn complete(&mut self, result: Option<PixelRect>, cx: &mut Context<Self>) {
        let Some(done) = self.done.take() else { return };
        self.selecting = false;
        self.close_watch.take();
        if let Some(keyboard) = self.keyboard.take() {
            keyboard.give_back();
        }
        if self.lock_cursor {
            sharex_capture::clip_cursor(None);
        }
        let handles: Vec<AnyWindowHandle> = self.slots.values().map(|(_, h)| *h).collect();
        cx.notify();
        // No frame is drawn before this runs (`defer` runs when the update ends), so the cleared overlay is not painted
        // first: what takes the outline off the screen is the windows' removal, which `then` waits for.
        cx.defer(move |cx| remove_windows_then(handles, cx, move |cx| done(result, cx)));
    }

    fn on_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if let Some(keyboard) = &mut self.keyboard {
            keyboard.move_to(window);
        }
        let Some(p) = self.to_screen(window, e.position) else { return };
        match e.button {
            MouseButton::Left => {
                self.start = p;
                self.end = p;
                self.selecting = true;
                self.suppress_right_release = false;
            }
            // Right click while the left button is held cancels the selection being drawn; releasing the right
            // button afterwards must not also cancel the capture.
            MouseButton::Right if self.selecting => {
                self.selecting = false;
                self.suppress_right_release = true;
            }
            _ => {}
        }
        cx.notify();
    }

    fn on_mouse_move(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.selecting {
            if let Some(p) = self.to_screen(window, e.position) {
                self.end = p;
                cx.notify();
            }
        }
    }

    fn on_mouse_up(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e.button {
            MouseButton::Left => {
                if self.selecting {
                    if let Some(p) = self.to_screen(window, e.position) {
                        self.end = p;
                    }
                    let r = self.selection();
                    if Self::is_valid(&r) {
                        return self.complete(Some(r), cx);
                    }
                }
                self.selecting = false;
            }
            MouseButton::Right => {
                if self.suppress_right_release {
                    self.suppress_right_release = false;
                } else if self.selecting {
                    self.selecting = false;
                } else {
                    return self.complete(None, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.key == "escape" {
            self.complete(None, cx);
        }
    }
}

impl Render for TransparentSelection {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let entity: Entity<Self> = cx.entity();
        let slot = self.slots.get(&window.window_handle().window_id()).map(|(m, _)| *m);
        let s = slot.map_or(window.scale_factor(), |m| self.pixels_per_point(m));
        let monitor = slot.map(|m| self.monitors[m].bounds);
        // The selection in this window's pixels.
        let selection = monitor.filter(|_| self.selecting && Self::is_valid(&self.selection())).and_then(|m| {
            let r = self.selection();
            r.intersect(&m)?;
            Some(Bounds::new(point(px((r.x - m.x) as f32 / s), px((r.y - m.y) as f32 / s)), size(px(r.width as f32 / s), px(r.height as f32 / s))))
        });
        let surface = canvas(
            move |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                // Fully transparent pixels let clicks through to the windows below, so keep an invisible alpha of 1.
                window.paint_quad(fill(bounds, hsla(Rgba8::BLACK.with_alpha(1))));
                if let Some(sel) = selection {
                    paint_selection(sel, s, window);
                }
                window.set_cursor_style(CursorStyle::Crosshair, &hitbox);
                let v = entity.clone();
                let hb = hitbox.clone();
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && hb.is_hovered(window) {
                        v.update(cx, |this, cx| this.on_mouse_down(e, window, cx));
                    }
                });
                let v = entity.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        v.update(cx, |this, cx| this.on_mouse_move(e, window, cx));
                    }
                });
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
        div().id("transparent-selection").track_focus(&self.focus).on_key_down(cx.listener(Self::on_key_down)).size_full().relative().child(surface)
    }
}

/// `SelectionSurface`: a white line with black dashes, one physical pixel wide, on pixel centers.
fn paint_selection(b: Bounds<Pixels>, s: f32, window: &mut Window) {
    let one = px(1.0 / s);
    let (l, t) = (b.origin.x, b.origin.y);
    let (r, btm) = (b.origin.x + b.size.width - one, b.origin.y + b.size.height - one);
    let white = hsla(Rgba8::WHITE);
    let black = hsla(Rgba8::BLACK);
    window.paint_quad(fill(Bounds::new(point(l, t), size(b.size.width, one)), white));
    window.paint_quad(fill(Bounds::new(point(l, btm), size(b.size.width, one)), white));
    window.paint_quad(fill(Bounds::new(point(l, t), size(one, b.size.height)), white));
    window.paint_quad(fill(Bounds::new(point(r, t), size(one, b.size.height)), white));
    let mut dashes = |horizontal: bool, start: Point<Pixels>, length: f32| {
        let mut d = 0.0;
        while d < length {
            let len = 5.0f32.min(length - d);
            let rect = if horizontal {
                Bounds::new(point(start.x + px(d / s), start.y), size(px(len / s), one))
            } else {
                Bounds::new(point(start.x, start.y + px(d / s)), size(one, px(len / s)))
            };
            window.paint_quad(fill(rect, black));
            d += 10.0;
        }
    };
    let (wd, hd) = (f32::from(b.size.width) * s, f32::from(b.size.height) * s);
    dashes(true, point(l, t), wd);
    dashes(true, point(l, btm), wd);
    dashes(false, point(l, t), hd);
    dashes(false, point(r, t), hd);
}

/// Lets the user draw a rectangle over the live desktop within `screen` (desktop pixels) and calls `done` with it, or
/// `None` when cancelled, after the selection windows close (`SelectTransparentRegionAsync`). With `lock_cursor` the
/// pointer cannot leave `screen` (active monitor mode).
pub fn select_transparent_region(screen: PixelRect, lock_cursor: bool, cx: &mut App, done: impl FnOnce(Option<PixelRect>, &mut App) + 'static) -> anyhow::Result<()> {
    let mut monitors: Vec<MonitorInfo> = sharex_capture::monitors()?.into_iter().filter(|m| m.bounds.intersect(&screen).is_some()).collect();
    crate::overlay::monitors_in_gpui_units(&mut monitors, cx);
    let pointer = sharex_capture::cursor_position();
    let focused = pointer.and_then(|(x, y)| monitors.iter().position(|m| m.bounds.contains(x, y))).unwrap_or(0);
    if lock_cursor {
        sharex_capture::clip_cursor(Some(screen));
    }
    let state = cx.new(|cx| TransparentSelection {
        screen,
        monitors: monitors.clone(),
        slots: HashMap::new(),
        start: (0, 0),
        end: (0, 0),
        selecting: false,
        suppress_right_release: false,
        lock_cursor,
        focus: cx.focus_handle(),
        keyboard: None,
        close_watch: None,
        done: Some(Box::new(done)),
    });
    // Each monitor's display as Region Capture pairs them: by output name first, as GPUI can report every Wayland
    // output at 0,0 and an output at a fractional scale at another size.
    let displays = cx.displays();
    let matched = crate::overlay::match_monitors(&monitors, &displays);
    let wayland = crate::overlay::session_is_wayland(std::env::var("WAYLAND_DISPLAY").ok().as_deref());
    let x_screens = crate::overlay::displays_are_x_screens(std::env::consts::OS, wayland);
    let mut style = overlay_style(std::env::consts::OS, wayland);
    // Each window: its monitor, the bounds of a window and of a layer surface (the output's logical size), its display.
    let overlays: Vec<_> = overlay_open_order(style, monitors.len(), focused)
        .into_iter()
        .map(|index| {
            let monitor = &monitors[index];
            let display = matched[index].map(|i| &displays[i]);
            let (x, y, w, h) = monitor.logical;
            let layer_bounds = Bounds::new(point(px(x), px(y)), size(px(w.max(1.0)), px(h.max(1.0))));
            (index, crate::overlay::overlay_bounds(monitor.logical, display.map(|d| d.bounds()), x_screens), layer_bounds, display.map(|d| d.id()))
        })
        .collect();
    let open = move |s: Entity<TransparentSelection>, style: OverlayStyle, index: usize, bounds: Bounds<Pixels>, display: Option<gpui::DisplayId>, cx: &mut App| -> gpui::Task<anyhow::Result<WindowHandle<TransparentSelection>>> {
        let options = WindowOptions { window_background: WindowBackgroundAppearance::Transparent, ..overlay_window_options(style, bounds, display, index == focused) };
        cx.open_window(options, move |window, cx| {
            // The slot before the window's first frame, which GPUI draws as it opens.
            let any = window.window_handle();
            s.update(cx, |st, _| {
                st.slots.insert(any.window_id(), (index, any));
            });
            window.set_window_title(&format!("ShareX - {}", sharex_l10n::tr(sharex_l10n::helpers::HotkeyType_RectangleTransparent)));
            // macOS: the whole display, menu bar included, not the part below it (#1505).
            sharex_ui::native::cover_screen(window, cx);
            if overlay_takes_keys(style, index == focused) {
                let focus = s.read(cx).focus.clone();
                window.focus(&focus, cx);
            }
            if index == focused {
                sharex_ui::native::bring_overlay_forward(window, cx);
                // X11: an override-redirect window gets no keyboard from the window manager (Escape).
                let keyboard = sharex_ui::native::take_overlay_keyboard(window, cx);
                s.update(cx, |st, _| st.keyboard = keyboard);
            }
            s.clone()
        })
    };
    // GPUI opens the windows asynchronously; each joins the selection as it opens.
    cx.spawn(async move |cx| {
        for (position, (index, bounds, layer_bounds, display)) in overlays.into_iter().enumerate() {
            let mut opened = cx.update(|cx| open(state.clone(), style, index, if style == OverlayStyle::LayerShell { layer_bounds } else { bounds }, display, cx)).await;
            if let Err(e) = &opened
                && style == OverlayStyle::LayerShell
                && position == 0
                && layer_shell_unsupported(e)
            {
                // A compositor without wlr-layer-shell (GNOME): normal windows, as Region Capture falls back to.
                log::warn!("layer-shell overlay unavailable ({e}); falling back to normal windows");
                style = OverlayStyle::Windowed;
                opened = cx.update(|cx| open(state.clone(), style, index, bounds, display, cx)).await;
            }
            let go_on = cx.update(|cx| match opened {
                // The selection ended before this window opened.
                Ok(handle) if state.read(cx).done.is_none() => {
                    state.update(cx, |st, _| {
                        st.slots.remove(&handle.window_id());
                        if let Some(keyboard) = st.keyboard.take() {
                            keyboard.give_back();
                        }
                    });
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                    false
                }
                Ok(_) => true,
                // The windows already open close, and `done` hears that nothing was selected.
                Err(e) => {
                    log::error!("transparent region selection failed: {e:#}");
                    state.update(cx, |st, cx| st.complete(None, cx));
                    false
                }
            });
            if !go_on {
                return;
            }
        }
        cx.update(|cx| {
            // As Region Capture: after the windows are open, and `complete` drops it before it closes them itself.
            let watched = state.downgrade();
            let subscription = cx.on_window_closed(move |cx, id| {
                let _ = watched.update(cx, |st, cx| {
                    if st.done.is_some() && st.slots.contains_key(&id) {
                        st.complete(None, cx);
                    }
                });
            });
            state.update(cx, |st, _| {
                if st.done.is_some() {
                    st.close_watch = Some(subscription);
                }
            });
        });
    })
    .detach();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    /// #1511: the capture is started from `then`, which must find the windows gone, and not run inside the update that
    /// removes them.
    #[gpui::test]
    fn the_capture_waits_until_the_selection_windows_are_gone(cx: &mut gpui::TestAppContext) {
        cx.update(gpui::init);
        let windows: Vec<AnyWindowHandle> = (0..2).map(|_| cx.add_window(|_, _| gpui::EmptyView).into()).collect();
        assert_eq!(cx.update(|cx| cx.windows().len()), 2);
        let seen = Rc::new(RefCell::new(None));
        let called_inside = Rc::new(Cell::new(true));
        cx.update(|cx| {
            let record = seen.clone();
            remove_windows_then(windows, cx, move |cx| *record.borrow_mut() = Some(cx.windows().len()));
            called_inside.set(seen.borrow().is_some());
        });
        assert!(!called_inside.get(), "then must not run inside the update that removes the windows");
        cx.run_until_parked();
        assert_eq!(*seen.borrow(), Some(0), "then runs once, with no selection window left");
    }
}
