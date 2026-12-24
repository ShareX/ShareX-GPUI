//! Screen color picker (`ShareX.AvaloniaUI.Windows.ScreenColorPickerWindow`): a window over each monitor with the
//! crosshair cursor and, next to the pointer, a preview of the magnified pixels, the color and its info text. A left
//! click picks the color (Ctrl held when the button goes up picks with `FormatCtrl`), a right click or Escape cancels.
//! The windows show a copy of the screen taken when the picker opens, so that videos and animations stand still, and
//! the colors come from the same copy ([`sharex_tools::screen_color_picker`]).
//!
//! Used by the Screen color picker job (`TaskHelpers.OpenScreenColorPicker`: copy the color's text and say so) and by
//! the color pickers' screen button (`ColorPickerPanel.OnScreenColorPickerClick`).

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::screen_overlay::{self, OverlayView, OverlayWindows};
use gpui::{
    canvas, div, point, px, size, App, AppContext, BorderStyle, Bounds, ClipboardItem, Context, Corners,
    DispatchPhase, Entity, FontWeight, Hitbox, HitboxBehavior, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Render,
    RenderImage, SharedString, Styled, Window,
};
use sharex_capture::{PixelRect, Screenshot};
use sharex_core::settings::{ScreenColorPickerOptions, TaskSettings};
use sharex_l10n::{main as m, tr};
use sharex_theme::Rgba8;
use sharex_tools::screen_color_picker::{self as picker, FrozenScreen, PickResult, MAGNIFIER_PIXEL_COUNT};
use sharex_ui::{hsla, Theme};
use std::sync::Arc;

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
    /// The same copy as the windows draw it. Each window has its own textures of them, which close with it.
    tiles: Vec<FrozenTile>,
    options: ScreenColorPickerOptions,
    windows: OverlayWindows,
    /// The desktop pixel under the pointer, once known.
    pointer: Option<(i32, i32)>,
    /// `_currentColor` and the magnifier's pixels at the pointer.
    color: Option<[u8; 3]>,
    magnifier: Vec<[u8; 3]>,
    action: PointerAction,
    done: Option<Done>,
}

impl ScreenColorPicker {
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
        let done = self.done.take();
        // The result is delivered before the windows close: GPUI's Wayland `write_to_clipboard` needs one of the app's
        // windows focused, and closing them first drops that focus before `done` copies.
        let deliver = move |cx: &mut App| {
            cx.default_global::<PickerOpen>().0 = false;
            if let Some(done) = done {
                done(result, cx);
            }
        };
        self.windows.close(deliver, cx);
    }

    fn on_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.windows.to_screen(window, e.position) else { return };
        self.update_picker(p);
        match e.button {
            MouseButton::Left => {
                window.focus(&self.windows.focus, cx);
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
        if !self.windows.focus.is_focused(window) {
            window.focus(&self.windows.focus, cx);
        }
        if let Some(p) = self.windows.to_screen(window, e.position)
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

/// A piece of the screen copy: its place on the desktop and its pixels.
struct FrozenTile {
    area: PixelRect,
    image: Arc<RenderImage>,
}

/// The screen copy whose top-left pixel is at `origin` on the desktop, as images for the windows.
fn frozen_tiles(image: &image::RgbaImage, origin: (i32, i32)) -> Vec<FrozenTile> {
    sharex_editor::surface::tiles(image)
        .into_iter()
        .map(|t| FrozenTile { area: PixelRect { x: origin.0 + t.x as i32, y: origin.1 + t.y as i32, width: t.width, height: t.height }, image: t.image })
        .collect()
}

/// What one window draws over the screen: the preview, when the pointer is on its monitor.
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
        let preview = self.windows.monitor(window).and_then(|monitor| {
            let b = self.windows.monitors[monitor].bounds;
            let (x, y) = self.pointer?;
            let color = self.color?;
            if !b.contains(x, y) {
                return None;
            }
            let scale = self.windows.scale(window, monitor);
            let local = ((x - b.x) as f64 / scale as f64, (y - b.y) as f64 / scale as f64);
            let position = (x, y);
            let text = picker::info_text(&self.options.info_text, color, position);
            let (w, h) = preview_size(measure_info(&text, window, &theme), self.options.show_magnifier);
            let viewport = window.viewport_size();
            let at = picker::preview_position(local, (w as f64, h as f64), (f32::from(viewport.width) as f64, f32::from(viewport.height) as f64));
            Some(Preview { at: (at.0 as f32, at.1 as f32), color, magnifier: self.options.show_magnifier.then(|| self.magnifier.clone()), text })
        });
        let frozen: Vec<(Bounds<Pixels>, Arc<RenderImage>)> =
            self.tiles.iter().filter_map(|t| Some((self.windows.to_window(window, t.area)?, t.image.clone()))).collect();
        let surface = canvas(
            move |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox: Hitbox, window, _| {
                for (b, image) in frozen {
                    let _ = window.paint_image(b, b, Corners::default(), image, 0, false);
                }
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
            .track_focus(&self.windows.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(gpui::black())
            .child(surface)
            .children(preview.map(|p| preview_element(p, &theme, shadow_scale)))
    }
}

impl OverlayView for ScreenColorPicker {
    const NAME: &'static str = "screen color picker";
    const SHOWS_SCREEN: bool = true;

    fn windows(&mut self) -> &mut OverlayWindows {
        &mut self.windows
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.complete(None, cx);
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
    show(screenshot, options, done, cx);
    Ok(())
}

/// Opens the picker over `screenshot`.
fn show(screenshot: Screenshot, options: ScreenColorPickerOptions, done: Done, cx: &mut App) {
    let windows = OverlayWindows::new(screenshot.monitors, cx);
    let tiles = frozen_tiles(&screenshot.image, screenshot.origin);
    let screen = FrozenScreen::new(screenshot.image, screenshot.origin);
    let view = cx.new(|_| {
        let mut this = ScreenColorPicker { screen, tiles, options, windows, pointer: None, color: None, magnifier: Vec::new(), action: PointerAction::None, done: Some(done) };
        // `OnLoaded`: the preview at the pointer straight away.
        if let Some(p) = sharex_capture::cursor_position() {
            this.update_picker(p);
        }
        this
    });
    screen_overlay::open(view, tr(m::ScreenColorPicker), cx);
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
    use sharex_capture::MonitorInfo;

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

    /// A screen of two monitors, the second left of the first and above it, each pixel telling where it is.
    fn screenshot() -> Screenshot {
        let monitor = |id, x, y, width: u32, height: u32| MonitorInfo {
            id,
            name: String::new(),
            primary: x == 0,
            bounds: PixelRect { x, y, width, height },
            scale_factor: 1.0,
            logical: (x as f32, y as f32, width as f32, height as f32),
        };
        Screenshot {
            image: image::RgbaImage::from_fn(700, 250, |x, y| image::Rgba([(x % 256) as u8, y as u8, (x / 256) as u8, 255])),
            bgra: None,
            origin: (-300, -50),
            monitors: vec![monitor(1, 0, 0, 400, 200), monitor(2, -300, -50, 300, 200)],
            windows: Vec::new(),
            pointer: None,
        }
    }

    #[test]
    fn the_windows_show_the_pixels_that_are_picked() {
        let shot = screenshot();
        let tiles = frozen_tiles(&shot.image, shot.origin);
        let screen = FrozenScreen::new(shot.image, shot.origin);
        for (x, y) in [(-300, -50), (-1, 149), (0, 0), (137, 42), (399, 199)] {
            let tile = tiles.iter().find(|t| t.area.contains(x, y)).unwrap();
            let at = ((y - tile.area.y) as usize * tile.area.width as usize + (x - tile.area.x) as usize) * 4;
            let bgra = &tile.image.as_bytes(0).unwrap()[at..at + 4];
            assert_eq!(screen.color_at(x, y), Some([bgra[2], bgra[1], bgra[0]]), "at {x}, {y}");
            assert_eq!(bgra[3], 255);
        }
    }

    #[gpui::test]
    fn the_screen_copy_goes_as_the_picker_closes(cx: &mut gpui::TestAppContext) {
        let result = std::rc::Rc::new(std::cell::RefCell::new(None));
        let delivered = result.clone();
        cx.update(|cx| {
            gpui::init(cx);
            Theme::init(cx, sharex_theme::ThemeKind::Dark);
            show(screenshot(), ScreenColorPickerOptions::default(), Box::new(move |r, _| *delivered.borrow_mut() = Some(r)), cx);
        });
        cx.run_until_parked();
        let windows: Vec<_> = cx.windows().into_iter().map(|w| w.downcast::<ScreenColorPicker>().unwrap()).collect();
        assert_eq!(windows.len(), 2);
        let mut images = Vec::new();
        for w in &windows {
            w.update(cx, |this, window, _| {
                // The monitor's part of the copy is at the window's corner.
                let monitor = this.windows.monitors[this.windows.monitor(window).unwrap()].bounds;
                assert_eq!(this.windows.to_window(window, monitor).unwrap().origin, point(px(0.0), px(0.0)));
                images = this.tiles.iter().map(|t| Arc::downgrade(&t.image)).collect();
            })
            .unwrap();
        }
        assert!(!images.is_empty() && images.iter().all(|i| i.strong_count() > 0));
        windows[0].update(cx, |this, _, cx| this.cancel(cx)).unwrap();
        drop(windows);
        cx.run_until_parked();
        assert_eq!(*result.borrow(), Some(None));
        assert!(cx.windows().is_empty());
        assert!(images.iter().all(|i| i.strong_count() == 0));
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
                            tiles: Vec::new(),
                            options: ScreenColorPickerOptions::default(),
                            windows: OverlayWindows::new(Vec::new(), cx),
                            pointer: None,
                            color: None,
                            magnifier: Vec::new(),
                            action: PointerAction::None,
                            done: Some(Box::new(move |result, cx| {
                                let open = cx.default_global::<PickerOpen>().0;
                                calls_done.borrow_mut().push((result, open));
                            })),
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
