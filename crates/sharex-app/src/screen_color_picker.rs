//! Screen color picker (`ShareX.AvaloniaUI.Windows.ScreenColorPickerWindow`): a transparent window over each monitor
//! with the crosshair cursor and, next to the pointer, a preview of the magnified pixels, the color and its info text.
//! A left click picks the color (Ctrl held when the button goes up picks with `FormatCtrl`), a right click or Escape
//! cancels. The colors come from a copy of the screen taken when the picker opens ([`sharex_tools::screen_color_picker`]).
//!
//! Used by the Screen color picker job (`TaskHelpers.OpenScreenColorPicker`: copy the color's text and say so) and by
//! the color pickers' screen button (`ColorPickerPanel.OnScreenColorPickerClick`).

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::ruler::layer_bounds;
use gpui::{
    canvas, div, point, px, size, AnyWindowHandle, App, AppContext, BorderStyle, Bounds, ClipboardItem, Context,
    DispatchPhase, Entity, FocusHandle, FontWeight, Hitbox, HitboxBehavior, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Render,
    SharedString, Styled, Window, WindowBackgroundAppearance, WindowHandle, WindowId,
};
use sharex_capture::MonitorInfo;
use sharex_core::settings::{ScreenColorPickerOptions, TaskSettings};
use sharex_l10n::{main as m, tr};
use sharex_region::overlay::{displays_are_x_screens, image_scale, layer_shell_unsupported, match_monitors, monitors_in_gpui_units, overlay_bounds, overlay_open_order, overlay_style, overlay_takes_keys, overlay_window_options, session_is_wayland, OverlayStyle};
use sharex_theme::Rgba8;
use sharex_tools::screen_color_picker::{self as picker, FrozenScreen, PickResult, MAGNIFIER_PIXEL_COUNT};
use sharex_ui::{hsla, Theme};
use std::collections::HashMap;

/// `MagnifierPanel`: 136 x 136, the image 135 x 135 (9 per screen pixel) in its top-left corner after layout rounding.
const MAGNIFIER_PANEL: f32 = 136.0;
const MAGNIFIER_CELL: f32 = 135.0 / MAGNIFIER_PIXEL_COUNT as f32;
/// The 11 x 11 white frame around the middle pixel, centred in the panel (62.5, rounded to 62).
const CENTER_FRAME: f32 = 11.0;
const CENTER_FRAME_AT: f32 = 62.0;
/// `PickerPreview`: `Padding="8"`, `BorderThickness="1"`, `StackPanel Spacing="8"`.
const PREVIEW_PADDING: f32 = 8.0;
const PREVIEW_SPACING: f32 = 8.0;
/// `ColorPreview` 28 x 28 in a `28,*` grid with `ColumnSpacing="8"`.
const SWATCH: f32 = 28.0;
/// `InfoText`: 14px SemiBold, `MaxWidth="240"`.
const INFO_FONT_SIZE: f32 = 14.0;
const INFO_MAX_WIDTH: f32 = 240.0;

type Done = Box<dyn FnOnce(Option<PickResult>, &mut App)>;

/// `PointerAction`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PointerAction {
    None,
    Select { color: [u8; 3], position: (i32, i32) },
    Cancel,
}

/// The one picker on screen; another request while it is open is cancelled (`_isScreenColorPickerOpen`).
#[derive(Default)]
struct PickerOpen(bool);

impl gpui::Global for PickerOpen {}

struct ScreenColorPicker {
    screen: FrozenScreen,
    options: ScreenColorPickerOptions,
    monitors: Vec<MonitorInfo>,
    /// Which monitor each window covers.
    slots: HashMap<WindowId, (usize, AnyWindowHandle)>,
    focus: FocusHandle,
    /// The desktop pixel under the pointer, once known.
    pointer: Option<(i32, i32)>,
    /// `_currentColor` and the magnifier's pixels at the pointer.
    color: Option<[u8; 3]>,
    magnifier: Vec<[u8; 3]>,
    action: PointerAction,
    done: Option<Done>,
    closing: bool,
    close_watch: Option<gpui::Subscription>,
    /// A Wayland layer surface is in use: window points map to capture pixels through the window's real size.
    layer: bool,
    /// The keyboard the focused window took on X11, given back as the picker closes.
    keyboard: Option<sharex_ui::native::TakenKeyboard>,
}

impl ScreenColorPicker {
    fn window_scale(&self, window: &Window, monitor: usize) -> f32 {
        if self.layer { image_scale(window, self.monitors[monitor].bounds.width) } else { self.monitors[monitor].pixels_per_point() }
    }

    /// The desktop pixel under a window point.
    fn to_screen(&self, window: &Window, p: gpui::Point<Pixels>) -> Option<(i32, i32)> {
        let (monitor, _) = self.slots.get(&window.window_handle().window_id())?;
        let b = self.monitors[*monitor].bounds;
        let s = self.window_scale(window, *monitor);
        Some((b.x + (f32::from(p.x) * s + 0.001).floor() as i32, b.y + (f32::from(p.y) * s + 0.001).floor() as i32))
    }

    /// `UpdatePicker`: the color, magnifier and info text at a desktop pixel.
    fn update_picker(&mut self, p: (i32, i32)) {
        self.pointer = Some(p);
        if self.options.show_magnifier {
            self.magnifier = self.screen.magnifier(p.0, p.1);
            let middle = (MAGNIFIER_PIXEL_COUNT * (MAGNIFIER_PIXEL_COUNT / 2) + MAGNIFIER_PIXEL_COUNT / 2) as usize;
            self.color = self.magnifier.get(middle).copied();
        } else if let Some(c) = self.screen.color_at(p.0, p.1) {
            self.color = Some(c);
        }
    }

    /// `Complete`: hands the result over once and closes every window.
    fn complete(&mut self, result: Option<PickResult>, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.closing, true) {
            return;
        }
        self.close_watch.take();
        let handles: Vec<AnyWindowHandle> = self.slots.values().map(|(_, h)| *h).collect();
        let done = self.done.take();
        let keyboard = self.keyboard.take();
        cx.defer(move |cx| {
            cx.default_global::<PickerOpen>().0 = false;
            // Deliver the result before closing the overlays: GPUI's Wayland `write_to_clipboard` needs one of the
            // app's windows focused, and closing the overlays first drops that focus before `done` copies.
            if let Some(done) = done {
                done(result, cx);
            }
            for h in handles {
                let _ = h.update(cx, |_, window, _| window.remove_window());
            }
            if let Some(keyboard) = keyboard {
                keyboard.give_back();
            }
        });
    }

    fn on_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.to_screen(window, e.position) else { return };
        self.update_picker(p);
        match e.button {
            MouseButton::Left => {
                window.focus(&self.focus, cx);
                self.action = match self.color {
                    Some(color) => PointerAction::Select { color, position: p },
                    None => PointerAction::Cancel,
                };
            }
            MouseButton::Right => self.action = PointerAction::Cancel,
            _ => {}
        }
        cx.notify();
    }

    fn on_mouse_move(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        // With several monitors only the pointer's window should take the keys.
        if !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
        if let Some(p) = self.to_screen(window, e.position)
            && self.pointer != Some(p)
        {
            self.update_picker(p);
            cx.notify();
        }
    }

    fn on_mouse_up(&mut self, e: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        match std::mem::replace(&mut self.action, PointerAction::None) {
            PointerAction::None => {}
            PointerAction::Select { color, position } => {
                // Ctrl elsewhere, Cmd on macOS, where the system turns Ctrl+click into a right click.
                self.complete(Some(PickResult { color, position, control: e.modifiers.secondary(cx) }), cx)
            }
            PointerAction::Cancel => self.complete(None, cx),
        }
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.key == "escape" {
            cx.stop_propagation();
            self.complete(None, cx);
        }
    }
}

/// What one window draws: the preview, when the pointer is on its monitor.
struct Preview {
    /// Top-left corner in window pixels.
    at: (f32, f32),
    color: [u8; 3],
    magnifier: Option<Vec<[u8; 3]>>,
    text: String,
}

/// The size of `InfoText`: its widest line up to `MaxWidth`, and its lines (wrapped ones counted too).
fn measure_info(text: &str, window: &Window, theme: &Theme) -> (f32, f32) {
    let font = gpui::Font { weight: FontWeight::SEMIBOLD, ..sharex_ui::fonts::font(theme.font_family) };
    let line_height = INFO_FONT_SIZE * theme.line_height;
    let mut width: f32 = 0.0;
    let mut lines = 0.0;
    for line in text.split('\n') {
        let line = line.trim_end_matches('\r');
        let w = if line.is_empty() {
            0.0
        } else {
            let run = gpui::TextRun { len: line.len(), font: font.clone(), color: gpui::black(), background_color: None, underline: None, strikethrough: None };
            f32::from(window.text_system().shape_line(SharedString::from(line.to_string()), px(INFO_FONT_SIZE), &[run], None).width)
        };
        width = width.max(w.min(INFO_MAX_WIDTH));
        lines += (w / INFO_MAX_WIDTH).ceil().max(1.0);
    }
    (width.ceil(), lines * line_height)
}

/// The preview's outer size, as Avalonia measures `PickerPreview`.
fn preview_size(text: (f32, f32), magnifier: bool) -> (f32, f32) {
    let row_width = SWATCH + PREVIEW_SPACING + text.0;
    let row_height = SWATCH.max(text.1);
    let (w, h) = if magnifier {
        (MAGNIFIER_PANEL.max(row_width), MAGNIFIER_PANEL + PREVIEW_SPACING + row_height)
    } else {
        (row_width, row_height)
    };
    (w + 2.0 * (PREVIEW_PADDING + 1.0), h + 2.0 * (PREVIEW_PADDING + 1.0))
}

fn rgb(c: [u8; 3]) -> Rgba8 {
    Rgba8 { r: c[0], g: c[1], b: c[2], a: 255 }
}

/// `MagnifierPanel`: the pixels, 9 x 9 each, and the frame around the middle one (`BoxShadow="0 0 0 1 #CC000000"`
/// outside a white 1px border).
fn magnifier_panel(pixels: Vec<[u8; 3]>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            let o = bounds.origin;
            let n = MAGNIFIER_PIXEL_COUNT as usize;
            for (i, c) in pixels.iter().enumerate() {
                let (x, y) = ((i % n) as f32 * MAGNIFIER_CELL, (i / n) as f32 * MAGNIFIER_CELL);
                let cell = Bounds::new(point(o.x + px(x), o.y + px(y)), size(px(MAGNIFIER_CELL), px(MAGNIFIER_CELL)));
                window.paint_quad(gpui::fill(cell, hsla(rgb(*c))));
            }
            let frame = |inset: f32| Bounds::new(point(o.x + px(CENTER_FRAME_AT - inset), o.y + px(CENTER_FRAME_AT - inset)), size(px(CENTER_FRAME + 2.0 * inset), px(CENTER_FRAME + 2.0 * inset)));
            window.paint_quad(gpui::quad(frame(1.0), px(0.0), gpui::transparent_black(), px(1.0), hsla(Rgba8::argb(0xCC000000)), BorderStyle::Solid));
            window.paint_quad(gpui::quad(frame(0.0), px(0.0), gpui::transparent_black(), px(1.0), hsla(Rgba8::WHITE), BorderStyle::Solid));
        },
    )
    .w(px(MAGNIFIER_PANEL))
    .h(px(MAGNIFIER_PANEL))
}

fn preview_element(preview: Preview, theme: &Theme, scale: f32) -> impl IntoElement {
    let p = &theme.palette;
    let row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(PREVIEW_SPACING))
        .child(div().flex_none().size(px(SWATCH)).rounded(px(4.0)).scaled_border(1.0).border_color(hsla(p.border)).bg(hsla(rgb(preview.color))))
        .child(
            div()
                .max_w(px(INFO_MAX_WIDTH))
                .text_size(px(INFO_FONT_SIZE))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(hsla(p.text))
                .child(SharedString::from(preview.text)),
        );
    let mut content = div().flex().flex_col().gap(px(PREVIEW_SPACING));
    if let Some(pixels) = preview.magnifier {
        content = content.child(magnifier_panel(pixels));
    }
    div()
        .absolute()
        .left(px(preview.at.0))
        .top(px(preview.at.1))
        .p(px(PREVIEW_PADDING))
        .rounded(px(8.0))
        .bg(hsla(p.background_main))
        .scaled_border(1.0)
        .border_color(hsla(p.border))
        .shadow(vec![sharex_ui::shadow::from_avalonia(scale, 0.0, 8.0, 24.0, 0.0, Rgba8::argb(0x66000000))])
        .text_font(theme.font_family)
        .line_height(gpui::relative(theme.line_height))
        .child(content.child(row))
}

impl Render for ScreenColorPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let shadow_scale = window.scale_factor();
        let entity: Entity<Self> = cx.entity();
        let theme = Theme::get(cx).clone();
        let preview = self.slots.get(&window.window_handle().window_id()).and_then(|(monitor, _)| {
            let b = self.monitors[*monitor].bounds;
            let (x, y) = self.pointer?;
            let color = self.color?;
            if !b.contains(x, y) {
                return None;
            }
            let scale = self.window_scale(window, *monitor);
            let local = ((x - b.x) as f64 / scale as f64, (y - b.y) as f64 / scale as f64);
            let position = (x, y);
            let text = picker::info_text(&self.options.info_text, color, position);
            let (w, h) = preview_size(measure_info(&text, window, &theme), self.options.show_magnifier);
            let viewport = window.viewport_size();
            let at = picker::preview_position(local, (w as f64, h as f64), (f32::from(viewport.width) as f64, f32::from(viewport.height) as f64));
            Some(Preview { at: (at.0 as f32, at.1 as f32), color, magnifier: self.options.show_magnifier.then(|| self.magnifier.clone()), text })
        });
        let surface = canvas(
            move |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox: Hitbox, window, _| {
                // Fully transparent pixels let clicks through to the windows below, so keep an invisible alpha of 1.
                window.paint_quad(gpui::fill(bounds, hsla(Rgba8::BLACK.with_alpha(1))));
                // `CursorAssetLoader.GetCrosshairCursor`: ShareX's crosshair where the platform layer has it.
                window.set_cursor_style(gpui::CursorStyle::Crosshair, &hitbox);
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
        div()
            .id("screen-color-picker")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .relative()
            .child(surface)
            .children(preview.map(|p| preview_element(p, &theme, shadow_scale)))
    }
}

/// `ScreenColorPickerWindow.PickAsync`: picks a color from the screen; `done` gets `None` when it was cancelled or
/// could not open.
pub fn pick(options: ScreenColorPickerOptions, cx: &mut App, done: impl FnOnce(Option<PickResult>, &mut App) + 'static) {
    if cx.default_global::<PickerOpen>().0 {
        done(None, cx);
        return;
    }
    cx.default_global::<PickerOpen>().0 = true;
    let done: Done = Box::new(done);
    // The menu or popup that started the pick has just been closed and is still on screen until it repaints, so the
    // copy is taken a moment later (C# waits 250ms before a pick from the Color picker window).
    cx.spawn(async move |cx| {
        cx.background_executor().timer(CAPTURE_DELAY).await;
        cx.update(move |cx| {
            if let Err((e, done)) = try_open(options, done, cx) {
                log::error!("screen color picker: {e:#}");
                cx.default_global::<PickerOpen>().0 = false;
                done(None, cx);
            }
        });
    })
    .detach();
}

/// How long the screen copy waits for a closed menu or popup to go.
const CAPTURE_DELAY: std::time::Duration = std::time::Duration::from_millis(150);

fn try_open(options: ScreenColorPickerOptions, done: Done, cx: &mut App) -> Result<(), (anyhow::Error, Done)> {
    let screenshot = match sharex_capture::capture_all() {
        Ok(s) => s,
        Err(e) => return Err((e, done)),
    };
    let mut monitors = screenshot.monitors;
    monitors_in_gpui_units(&mut monitors, cx);
    let screen = FrozenScreen::new(screenshot.image, screenshot.origin);
    let pointer = sharex_capture::cursor_position();
    let focused = pointer.and_then(|(x, y)| monitors.iter().position(|m| m.bounds.contains(x, y))).unwrap_or(0);
    let wayland = session_is_wayland(std::env::var("WAYLAND_DISPLAY").ok().as_deref());
    let mut style = overlay_style(std::env::consts::OS, wayland);
    let x_screens = displays_are_x_screens(std::env::consts::OS, wayland);
    let state = cx.new(|cx| {
        let mut this = ScreenColorPicker {
            screen,
            options,
            monitors: monitors.clone(),
            slots: HashMap::new(),
            focus: cx.focus_handle(),
            pointer: None,
            color: None,
            magnifier: Vec::new(),
            action: PointerAction::None,
            done: Some(done),
            closing: false,
            close_watch: None,
            layer: style == OverlayStyle::LayerShell,
            keyboard: None,
        };
        // `OnLoaded`: the preview at the pointer straight away.
        if let Some(p) = pointer {
            this.update_picker(p);
        }
        this
    });
    let displays = cx.displays();
    let matched = match_monitors(&monitors, &displays);
    let title = tr(m::ScreenColorPicker);
    // Each overlay: its monitor, the bounds of a window and of a layer surface, its display and whether it is the one
    // under the pointer, which takes the keyboard.
    let overlays: Vec<Overlay> = overlay_open_order(style, monitors.len(), focused)
        .into_iter()
        .map(|index| {
            let monitor = &monitors[index];
            let display = matched[index].map(|i| &displays[i]);
            let bounds = overlay_bounds(monitor.logical, display.map(|d| d.bounds()), x_screens);
            Overlay { index, bounds, layer_bounds: layer_bounds(monitor), display_id: display.map(|d| d.id()), focus: index == focused }
        })
        .collect();
    let open = move |style: OverlayStyle, o: &Overlay, state: &Entity<ScreenColorPicker>, cx: &mut App| -> gpui::Task<anyhow::Result<WindowHandle<ScreenColorPicker>>> {
        let mut options = overlay_window_options(style, if style == OverlayStyle::LayerShell { o.layer_bounds } else { o.bounds }, o.display_id, o.focus);
        options.window_background = WindowBackgroundAppearance::Transparent;
        let s = state.clone();
        let (focus, index) = (o.focus, o.index);
        cx.open_window(options, move |window, cx| {
            // The slot before the window's first frame, which GPUI draws as it opens: without it that frame has no
            // preview or magnifier and nothing asks for the next.
            let any = window.window_handle();
            s.update(cx, |st, _| {
                st.slots.insert(any.window_id(), (index, any));
            });
            // macOS: the whole display, menu bar included, not the part below it (#1505).
            sharex_ui::native::cover_screen(window, cx);
            window.set_window_title(title);
            if overlay_takes_keys(style, focus) {
                let handle = s.read(cx).focus.clone();
                window.focus(&handle, cx);
            }
            if focus {
                let keyboard = sharex_ui::native::take_overlay_keyboard(window, cx);
                s.update(cx, |st, _| st.keyboard = keyboard);
            }
            s.clone()
        })
    };
    // An overlay joined the pick as it opened; one that opened after the pick ended (Escape on an overlay already open,
    // or a failed open) closes again, with the keyboard it may have taken. A failed open cancels the pick, so `done`
    // gets `None`. False once it has ended.
    let add = |opened: anyhow::Result<WindowHandle<ScreenColorPicker>>, state: &Entity<ScreenColorPicker>, cx: &mut App| -> bool {
        match opened {
            Ok(handle) if state.read(cx).closing => {
                let keyboard = state.update(cx, |st, _| {
                    st.slots.remove(&handle.window_id());
                    st.keyboard.take()
                });
                if let Some(keyboard) = keyboard {
                    keyboard.give_back();
                }
                let _ = handle.update(cx, |_, window, _| window.remove_window());
                false
            }
            Ok(_) => true,
            Err(e) => {
                log::error!("screen color picker: {e:#}");
                state.update(cx, |st, cx| st.complete(None, cx));
                false
            }
        }
    };
    // GPUI opens a window asynchronously. The first overlay opens alone, as it shows whether layer surfaces work here;
    // the others then open together.
    cx.spawn(async move |cx| {
        let mut overlays = overlays.into_iter();
        let Some(first) = overlays.next() else { return };
        let mut opened = cx.update(|cx| open(style, &first, &state, cx)).await;
        if let Err(e) = &opened
            && style == OverlayStyle::LayerShell
            && layer_shell_unsupported(e)
        {
            // A compositor without wlr-layer-shell (GNOME): normal windows over each monitor.
            log::warn!("screen color picker: layer-shell overlay unavailable ({e}); falling back to normal windows");
            style = OverlayStyle::Windowed;
            opened = cx.update(|cx| {
                state.update(cx, |st, _| st.layer = false);
                open(style, &first, &state, cx)
            })
            .await;
        }
        if !cx.update(|cx| add(opened, &state, cx)) {
            return;
        }
        let rest: Vec<_> = cx.update(|cx| overlays.map(|o| open(style, &o, &state, cx)).collect());
        // Every task is awaited, so that a window that opened after the pick ended is closed too.
        for task in rest {
            let opened = task.await;
            cx.update(|cx| add(opened, &state, cx));
        }
        cx.update(|cx| {
            // A window closed by someone else (a compositor dropping a layer surface) cancels the pick.
            let watched = state.downgrade();
            let subscription = cx.on_window_closed(move |cx, id| {
                let _ = watched.update(cx, |st, cx| {
                    if !st.closing && st.slots.contains_key(&id) {
                        st.complete(None, cx);
                    }
                });
            });
            state.update(cx, |st, _| st.close_watch = Some(subscription));
        });
    })
    .detach();
    Ok(())
}

/// Where one of the picker's overlays opens.
struct Overlay {
    index: usize,
    bounds: Bounds<Pixels>,
    layer_bounds: Bounds<Pixels>,
    display_id: Option<gpui::DisplayId>,
    focus: bool,
}

/// `TaskHelpers.OpenScreenColorPicker`: picks a color with the task's options, copies its text (`Format`, or
/// `FormatCtrl` when Ctrl was held) and shows it in a notification when the task shows them.
pub fn open(task: &TaskSettings, cx: &mut App) {
    let options = task.tools().screen_color_picker_options;
    let general = task.general();
    let task = task.clone();
    let (format, format_ctrl) = (options.format.clone(), options.format_ctrl.clone());
    pick(options, cx, move |result, cx| {
        let Some(text) = result.and_then(|r| picker::copy_text(&format, &format_ctrl, &r)) else { return };
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        crate::sound::play(sharex_core::NotificationSound::ActionCompleted, &task);
        let message = tr(m::TaskHelpers_OpenQuickScreenColorPicker_Copied_to_clipboard___0_).replace("{0}", &text);
        crate::notification::show_task_tip(&general, &message, &crate::notification::sharex_title(tr(m::ScreenColorPicker)), None, cx);
    });
}

/// The color pickers' screen button: the default options (`new ScreenColorPickerWindow()`), the picked color.
pub fn pick_for_color_picker(cx: &mut App, done: impl FnOnce(Option<Rgba8>, &mut App) + 'static) {
    pick(ScreenColorPickerOptions::default(), cx, move |result, cx| done(result.map(|r| rgb(r.color)), cx));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preview_is_sized_as_avalonia_lays_it_out() {
        // The magnifier is wider than a short info row: 136 + 2 * (8 + 1) across, the row of 28 under it.
        assert_eq!(preview_size((60.0, 17.0), true), (154.0, 136.0 + 8.0 + 28.0 + 18.0));
        // A long info text widens it, and a tall one sets the row's height.
        assert_eq!(preview_size((240.0, 51.0), true), (28.0 + 8.0 + 240.0 + 18.0, 136.0 + 8.0 + 51.0 + 18.0));
        // Without the magnifier only the row.
        assert_eq!(preview_size((60.0, 17.0), false), (28.0 + 8.0 + 60.0 + 18.0, 28.0 + 18.0));
    }

    #[test]
    fn the_middle_frame_covers_the_middle_pixel() {
        // The middle pixel is the 8th of 15, 9 pixels each: 63 to 72, inside the frame's 1px border at 62 and 72.
        let middle = (MAGNIFIER_PIXEL_COUNT / 2) as f32 * MAGNIFIER_CELL;
        assert_eq!(middle, CENTER_FRAME_AT + 1.0);
        assert_eq!(middle + MAGNIFIER_CELL, CENTER_FRAME_AT + CENTER_FRAME - 1.0);
    }

    #[test]
    fn complete_delivers_result_once_and_clears_picker_open() {
        for incoming in [
            Some(PickResult { color: [1, 2, 3], position: (10, 20), control: true }),
            None,
        ] {
            let (platform, _) = crate::sys::test_platform::SilentStartupPlatform::new();
            let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let calls_run = calls.clone();

            gpui::Application::with_platform(platform).run(move |cx| {
                cx.spawn(async move |cx| {
                    cx.update(|cx| {
                        cx.default_global::<PickerOpen>().0 = true;
                        let calls_done = calls_run.clone();
                        let picker = cx.new(|cx| ScreenColorPicker {
                            screen: FrozenScreen::new(image::RgbaImage::new(1, 1), (0, 0)),
                            options: ScreenColorPickerOptions::default(),
                            monitors: Vec::new(),
                            slots: HashMap::new(),
                            focus: cx.focus_handle(),
                            pointer: None,
                            color: None,
                            magnifier: Vec::new(),
                            action: PointerAction::None,
                            done: Some(Box::new(move |result, cx| {
                                let open = cx.default_global::<PickerOpen>().0;
                                calls_done.borrow_mut().push((result, open));
                            })),
                            closing: false,
                            close_watch: None,
                            layer: false,
                            keyboard: None,
                        });
                        picker.update(cx, |this, cx| {
                            this.complete(incoming, cx);
                            this.complete(None, cx);
                        });
                    });
                })
                .detach();
            });

            assert_eq!(calls.borrow().as_slice(), &[(incoming, false)]);
        }
    }
}
