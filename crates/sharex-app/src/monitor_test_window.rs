//! The Monitor test window (`ShareX.Tools/Tools/MonitorTest/MonitorTestWindow.axaml` and `MonitorTestPatternControl`):
//! a borderless, topmost window over the monitor under the pointer that fills it with a test pattern, with the
//! controls panel at the top: the five modes and each mode's settings. The patterns are `sharex_tools::monitor_test`.
//!
//! A left click on the pattern or Space shows or hides the panel, a right click or Escape closes the window, Left and
//! Right change the mode, and in Motion the mouse wheel changes the speed by 50 px/s.

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use sharex_ui::tooltip::TooltipExt as _;
use gpui::{
    canvas, div, fill, point, prelude::FluentBuilder, px, relative, size, AnyElement, App, AppContext, Bounds, Context, Corners, Entity,
    FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseUpEvent, ParentElement, Pixels, Render,
    RenderImage, ScrollEvent, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
};
use sharex_capture::MonitorInfo;
use sharex_icons::app as i;
use sharex_region::overlay::{layer_shell_unsupported, overlay_style, overlay_window_options, session_is_wayland, OverlayStyle};
use sharex_l10n::{tools as s, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_tools::monitor_test::{self as mt, GradientDirection, ImageKey, Mode, MonitorTest, MotionDirection, Pattern};
use sharex_ui::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerKind};

/// The picker of a color: a `ColorView` in a `Button.Flyout` (`MonitorTestWindow.axaml:136`, `:182`, `:196`), which has
/// no eyedropper. The gradient colors keep their alpha. `RgbColor`'s setter drops it, so the RGB picker has no alpha
/// bar either (a difference from C#, whose bar snaps back to opaque).
fn picker_kind(target: ColorTarget) -> ColorPickerKind {
    match target {
        ColorTarget::Rgb => ColorPickerKind::FlyoutViewOpaque,
        ColorTarget::GradientStart | ColorTarget::GradientEnd => ColorPickerKind::FlyoutView,
    }
}
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::{fields, form::combo_list_weighted, hsla, slider::Slider, Theme};
use std::sync::Arc;
use std::time::Instant;

/// `Border Width="720" Padding="16"`: the panel's width, and the width inside its border and padding.
const PANEL_WIDTH: f32 = 720.0;
const PANEL_CONTENT_WIDTH: f32 = PANEL_WIDTH - 2.0 - 2.0 * 16.0;
/// The setting rows' columns (`ColumnDefinitions="96,*,52"`, `ColumnSpacing="12"`); Motion's value column is 76.
const LABEL_WIDTH: f32 = 96.0;
const VALUE_WIDTH: f32 = 52.0;
const SPEED_VALUE_WIDTH: f32 = 76.0;
const COLUMN_SPACING: f32 = 12.0;
/// The mode buttons' widths (`ColumnDefinitions="*,*,*,*,*"`, `ColumnSpacing="8"`): 130.8 each, which Avalonia's
/// layout rounding makes 130, 131, 131, 131 and 131 (measured on the reference at 100%).
const MODE_BUTTON_WIDTHS: [f32; 5] = [130.0, 131.0, 131.0, 131.0, 131.0];

/// `MonitorTestWindow.OnOpened`: the monitor under the pointer, else the primary monitor, else the first.
pub fn pick_monitor(monitors: &[MonitorInfo], pointer: Option<(i32, i32)>) -> Option<usize> {
    pointer
        .and_then(|(x, y)| monitors.iter().position(|m| m.bounds.contains(x, y)))
        .or_else(|| monitors.iter().position(|m| m.primary))
        .or_else(|| (!monitors.is_empty()).then_some(0))
}

/// `ToolsIntegration.ShowMonitorTestWindow`: opens the window over the monitor under the pointer.
pub fn show(cx: &mut App) {
    let mut monitors = sharex_capture::monitors().unwrap_or_default();
    sharex_region::overlay::monitors_in_gpui_units(&mut monitors, cx);
    let picked = pick_monitor(&monitors, sharex_capture::cursor_position());
    let monitor = picked.map(|index| &monitors[index]);
    let displays = cx.displays();
    // A monitor no display matches keeps its own bounds; with no monitor at all, the primary display. All monitors
    // are matched together so that, with a fractional scale on Wayland (where `wl_output` bounds differ from the
    // logical rectangles), the pairing by origin and rank still picks this monitor's own output.
    let display = match monitor {
        Some(_) => {
            let matched = sharex_region::overlay::match_monitors(&monitors, &displays);
            matched.get(picked.unwrap_or(0)).copied().flatten().map(|i| displays[i].clone())
        }
        None => cx.primary_display(),
    };
    let wayland = session_is_wayland(std::env::var("WAYLAND_DISPLAY").ok().as_deref());
    // On X11 the display is the whole X screen; the window still takes the monitor's own rect (#1432).
    let x_screens = sharex_region::overlay::displays_are_x_screens(std::env::consts::OS, wayland);
    let bounds = match (&display, monitor) {
        (_, Some(m)) => sharex_region::overlay::overlay_bounds(m.logical, display.as_ref().map(|d| d.bounds()), x_screens),
        (Some(d), None) => d.bounds(),
        (None, None) => Bounds::new(point(px(0.0), px(0.0)), size(px(1280.0), px(720.0))),
    };
    let style = overlay_style(std::env::consts::OS, wayland);
    // A layer surface covers the output's logical size (never 0x0). Without a monitor the display's own bounds stand in.
    let layer_bounds = monitor.map_or(bounds, |m| {
        let (x, y, w, h) = m.logical;
        Bounds::new(point(px(x), px(y)), size(px(w.max(1.0)), px(h.max(1.0))))
    });
    let title = SharedString::from(tr(s::MonitorTestWindow_ShareX_Monitor_Test));
    let display_id = display.map(|d| d.id());
    // `WindowDecorations="None"`, `ShowInTaskbar="False"`, `CanResize="False"`, `Topmost="True"`, sized to the monitor.
    // On Wayland a layer-shell surface (exclusive keyboard: it is the only window); elsewhere, and where the compositor
    // has no layer-shell, the same popup as before.
    let open = move |style: OverlayStyle, cx: &mut App| {
        let options = overlay_window_options(style, if style == OverlayStyle::LayerShell { layer_bounds } else { bounds }, display_id, true);
        let title = title.clone();
        cx.open_window(options, move |window, cx| {
            // macOS: the whole display, menu bar included, not the part below it (#1505).
            sharex_ui::native::cover_screen(window, cx);
            window.set_window_title(&title);
            let view = cx.new(|cx| MonitorTestWindow::new(window, cx));
            // `Activate(); Focus();`
            window.activate_window();
            let focus = view.read(cx).focus.clone();
            window.focus(&focus, cx);
            let keyboard = sharex_ui::native::take_overlay_keyboard(window, cx);
            view.update(cx, |v, _| v.keyboard = keyboard);
            view
        })
    };
    // GPUI opens the window asynchronously, so the fallback waits for the first answer.
    let opening = open(style, cx);
    cx.spawn(async move |cx| {
        let opened = match opening.await {
            Err(e) if style == OverlayStyle::LayerShell && layer_shell_unsupported(&e) => {
                log::warn!("Monitor test: layer-shell overlay unavailable ({e}); falling back to a normal window");
                cx.update(|cx| open(OverlayStyle::Windowed, cx)).await
            }
            other => other,
        };
        // The only window: if the compositor closes the layer surface, the view and its subscriptions drop with it.
        if let Err(e) = opened {
            log::error!("opening the Monitor test window failed: {e:#}");
        }
    })
    .detach();
}

/// The combo boxes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Combo {
    GradientDirection,
    Pattern,
    MotionDirection,
}

impl Combo {
    fn id(self) -> &'static str {
        match self {
            Combo::GradientDirection => "monitor-gradient-direction",
            Combo::Pattern => "monitor-pattern",
            Combo::MotionDirection => "monitor-motion-direction",
        }
    }
}

/// The color buttons, each with a `ColorView` flyout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColorTarget {
    Rgb,
    GradientStart,
    GradientEnd,
}

impl ColorTarget {
    fn id(self) -> &'static str {
        match self {
            ColorTarget::Rgb => "monitor-rgb-color",
            ColorTarget::GradientStart => "monitor-gradient-start",
            ColorTarget::GradientEnd => "monitor-gradient-end",
        }
    }
}

/// `LocalizedDisplayConverter` for the three option lists.
fn gradient_direction_name(d: GradientDirection) -> &'static str {
    match d {
        GradientDirection::Horizontal => tr(s::LocalizedDisplayConverter_Horizontal),
        GradientDirection::Vertical => tr(s::LocalizedDisplayConverter_Vertical),
        GradientDirection::ForwardDiagonal => tr(s::LocalizedDisplayConverter_Forward_diagonal),
        GradientDirection::BackwardDiagonal => tr(s::LocalizedDisplayConverter_Backward_diagonal),
    }
}

fn pattern_name(p: Pattern) -> &'static str {
    match p {
        Pattern::HorizontalLines => tr(s::LocalizedDisplayConverter_Horizontal_lines),
        Pattern::VerticalLines => tr(s::LocalizedDisplayConverter_Vertical_lines),
        Pattern::Checkerboard => tr(s::LocalizedDisplayConverter_Checkerboard),
    }
}

fn motion_direction_name(d: MotionDirection) -> &'static str {
    match d {
        MotionDirection::VerticalBars => tr(s::LocalizedDisplayConverter_Vertical_bars),
        MotionDirection::HorizontalBars => tr(s::LocalizedDisplayConverter_Horizontal_bars),
    }
}

fn rgba8(c: mt::Rgba) -> Rgba8 {
    Rgba8 { r: c[0], g: c[1], b: c[2], a: c[3] }
}

/// A slider row's label, value, range and value column.
struct SliderRow {
    id: &'static str,
    label: &'static str,
    value: f64,
    min: f64,
    max: f64,
    /// Shown after the value (`{0:0} px/s`).
    unit: Option<&'static str>,
    value_width: f32,
}

impl SliderRow {
    /// Brightness, Red, Green or Blue: 0 to 255.
    fn channel(id: &'static str, label: &'static str, value: f64) -> Self {
        Self { id, label, value, min: 0.0, max: mt::CHANNEL_MAX, unit: None, value_width: VALUE_WIDTH }
    }
}

/// A rendered Gradient or Pattern image and what it was rendered for.
struct Rendered {
    key: ImageKey,
    size: (u32, u32),
    image: Arc<RenderImage>,
}

/// Whether two image keys are for the same mode, so an older image can stand in while the new one renders.
fn same_mode(a: &ImageKey, b: &ImageKey) -> bool {
    matches!((a, b), (ImageKey::Gradient { .. }, ImageKey::Gradient { .. }) | (ImageKey::Pattern { .. }, ImageKey::Pattern { .. }))
}

/// Renders `key` at `size` as GPUI's BGRA image, off the UI thread.
fn render_image(key: ImageKey, size: (u32, u32)) -> Arc<RenderImage> {
    sharex_ui::to_render_image(key.render(size.0, size.1))
}

pub struct MonitorTestWindow {
    test: MonitorTest,
    /// `ControlsVisible`.
    controls_visible: bool,
    focus: FocusHandle,
    open_combo: Option<Combo>,
    picker: Option<(ColorTarget, Entity<ColorPicker>, Subscription)>,
    /// `_motionOffset` and when it last moved (`_lastElapsed`).
    motion_offset: f64,
    motion_last: Option<Instant>,
    image: Option<Rendered>,
    /// Whether an image is being rendered; one at a time.
    rendering: bool,
    /// The mouse button pressed on the pattern, so its release acts (`InitialPressMouseButton`).
    surface_press: Option<MouseButton>,
    /// The keyboard the window took on X11, given back as it closes.
    keyboard: Option<sharex_ui::native::TakenKeyboard>,
    _focus_lost: Subscription,
}

impl Drop for MonitorTestWindow {
    fn drop(&mut self) {
        if let Some(keyboard) = self.keyboard.take() {
            keyboard.give_back();
        }
    }
}

impl MonitorTestWindow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // When the focused control goes away (a combo box or picker of another mode), the keys come back to the window.
        let focus_lost = cx.on_focus_lost(window, |this: &mut Self, window, cx| window.focus(&this.focus, cx));
        Self {
            test: MonitorTest::default(),
            controls_visible: true,
            focus: cx.focus_handle(),
            open_combo: None,
            picker: None,
            motion_offset: 0.0,
            motion_last: None,
            image: None,
            rendering: false,
            surface_press: None,
            keyboard: None,
            _focus_lost: focus_lost,
        }
    }

    /// `SelectedMode`'s setter and `UpdateAnimationState`: entering Motion starts the bars from the beginning.
    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if mode == self.test.mode {
            return;
        }
        self.test.mode = mode;
        self.open_combo = None;
        self.picker = None;
        if mode == Mode::Motion {
            self.motion_offset = 0.0;
            self.motion_last = Some(Instant::now());
        } else {
            self.motion_last = None;
        }
        cx.notify();
    }

    fn toggle_controls(&mut self, cx: &mut Context<Self>) {
        self.controls_visible = !self.controls_visible;
        self.open_combo = None;
        self.picker = None;
        cx.notify();
    }

    /// `OnAnimationTick`, once a frame while in Motion.
    fn advance_motion(&mut self, window: &mut Window) {
        if self.test.mode != Mode::Motion {
            return;
        }
        let now = Instant::now();
        if let Some(last) = self.motion_last {
            self.motion_offset = mt::advance_motion(self.motion_offset, now.duration_since(last).as_secs_f64(), self.test.motion_speed);
        }
        self.motion_last = Some(now);
        window.request_animation_frame();
    }

    /// Starts rendering the Gradient or Pattern image the window needs, unless it has it or is already rendering one.
    /// When that finishes, the next render checks again, so a quick run of changes renders only the latest.
    fn ensure_image(&mut self, device: (u32, u32), scale: f64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.test.image_key(scale) else { return };
        if self.rendering || device.0 == 0 || device.1 == 0 {
            return;
        }
        if self.image.as_ref().is_some_and(|r| r.key == key && r.size == device) {
            return;
        }
        self.rendering = true;
        cx.spawn_in(window, async move |this, cx| {
            let outcome = sharex_ui::large_stack::spawn("monitor-test-render", move || render_image(key, device)).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.rendering = false;
                match outcome {
                    Ok(image) => {
                        if let Some(old) = this.image.replace(Rendered { key, size: device, image }) {
                            let _ = window.drop_image(old.image);
                        }
                    }
                    Err(e) => log::error!("{e}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_combo(&mut self, combo: Combo, cx: &mut Context<Self>) {
        self.picker = None;
        self.open_combo = if self.open_combo == Some(combo) { None } else { Some(combo) };
        cx.notify();
    }

    fn select(&mut self, combo: Combo, index: usize, cx: &mut Context<Self>) {
        self.open_combo = None;
        match combo {
            Combo::GradientDirection => self.test.gradient_direction = GradientDirection::ALL[index.min(GradientDirection::ALL.len() - 1)],
            Combo::Pattern => self.test.pattern = Pattern::ALL[index.min(Pattern::ALL.len() - 1)],
            Combo::MotionDirection => self.test.motion_direction = MotionDirection::ALL[index.min(MotionDirection::ALL.len() - 1)],
        }
        cx.notify();
    }

    fn color(&self, target: ColorTarget) -> mt::Rgba {
        match target {
            ColorTarget::Rgb => self.test.rgb_color(),
            ColorTarget::GradientStart => self.test.gradient_start,
            ColorTarget::GradientEnd => self.test.gradient_end,
        }
    }

    fn toggle_picker(&mut self, target: ColorTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.open_combo = None;
        // A combo box that kept the focus would take the keys behind the picker.
        window.focus(&self.focus, cx);
        if self.picker.take().is_some_and(|(open, _, _)| open == target) {
            cx.notify();
            return;
        }
        let color = rgba8(self.color(target));
        let picker = cx.new(|cx| ColorPicker::new(color, window, cx).kind(picker_kind(target)));
        let subscription = cx.subscribe_in(&picker, window, move |this: &mut Self, _, e: &ColorPickerEvent, _, cx| {
            if let ColorPickerEvent::Changed(c) = *e {
                let c = [c.r, c.g, c.b, c.a];
                match target {
                    // `RgbColor`'s setter takes the red, green and blue only.
                    ColorTarget::Rgb => this.test.set_rgb_color(c),
                    ColorTarget::GradientStart => this.test.gradient_start = c,
                    ColorTarget::GradientEnd => this.test.gradient_end = c,
                }
                cx.notify();
            }
        });
        self.picker = Some((target, picker, subscription));
        cx.notify();
    }

    /// A press outside an open list or picker: closes it, and the press goes no further.
    fn light_dismiss(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.surface_press = None;
        self.close_popups(cx);
        cx.stop_propagation();
    }

    fn close_popups(&mut self, cx: &mut Context<Self>) {
        if self.open_combo.take().is_some() | self.picker.take().is_some() {
            cx.notify();
        }
    }

    /// `OnKeyDown`: Escape closes, Space shows or hides the panel, Left and Right change the mode. With a color
    /// picker open, Escape closes the picker and the other keys are the picker's.
    fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if k.modifiers.control || k.modifiers.alt || k.modifiers.platform || k.modifiers.function {
            return;
        }
        if self.picker.is_some() {
            if k.key == "escape" {
                self.close_popups(cx);
                cx.stop_propagation();
            }
            return;
        }
        match k.key.as_str() {
            "escape" => window.remove_window(),
            "space" => self.toggle_controls(cx),
            "left" => self.set_mode(self.test.mode.relative(-1), cx),
            "right" => self.set_mode(self.test.mode.relative(1), cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// A combo box as wide as its selected item, with its list below it.
    fn combo(&self, combo: Combo, items: Vec<SharedString>, selected: usize, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let open = self.open_combo == Some(combo);
        let text = items.get(selected).cloned();
        let select = std::rc::Rc::new(fields::by_value(cx, move |this: &mut Self, index: usize, _, cx| this.select(combo, index, cx)));
        let set_open = fields::by_value(cx, move |this: &mut Self, open: bool, _, cx| {
            if open {
                this.picker = None;
                this.open_combo = Some(combo);
            } else if this.open_combo == Some(combo) {
                this.open_combo = None;
            }
            cx.notify();
        });
        let nav = combo::state(combo.id(), window, cx);
        let keys = ComboKeys::new(open, items.clone(), Some(selected), set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        });
        // Named after the label in front of it (D034).
        let name = tr(if combo == Combo::Pattern { s::MonitorTestWindow_Pattern } else { s::MonitorTestWindow_Direction });
        // The reference's `ItemTemplate` sets `FontWeight="Normal"`, in the box and in the list.
        let trigger = sharex_ui::a11y::name(fields::combo(combo.id(), text, "", true, p).font_weight(gpui::FontWeight::NORMAL), name).on_click(cx.listener(move |this, _, _, cx| this.toggle_combo(combo, cx)));
        let mut el = div().relative().child(combo::keyboard(trigger, &nav, keys, p, window, cx));
        if open {
            let list = combo_list_weighted((combo.id(), 1usize), items, selected, 180.0, nav.read(cx).list(), gpui::FontWeight::NORMAL, p,move |i, w, cx| select(i, w, cx));
            el = sharex_ui::combo::with_drop_down(el, list, 3);
        }
        // `ComboBox` keeps its content's width, on the left of its cell.
        div().flex().child(el).into_any_element()
    }

    /// `Button.color-button`: the color in a 24px rounded square and its `#RRGGBB`, with the picker below it.
    fn color_button(&self, target: ColorTarget, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let color = self.color(target);
        let mut el = div().relative().w_full().child(
            // Named after the color it shows, the button's text.
            sharex_ui::a11y::name(sharex_ui::controls::button_frame(target.id(), p, false, false), mt::hex(color))
                .w_full()
                .h(px(40.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(div().flex_none().size(px(24.0)).rounded(px(4.0)).scaled_border(1.0).border_color(hsla(p.border)).bg(hsla(rgba8([color[0], color[1], color[2], color[3]]))))
                .child(div().font_weight(FontWeight::NORMAL).child(mt::hex(color)))
                .on_click(cx.listener(move |this, _, window, cx| this.toggle_picker(target, window, cx))),
        );
        if let Some((open, picker, _)) = &self.picker
            && *open == target
        {
            // The light dismiss below is this window's own, so a press the window cannot see closes the picker here.
            let view = cx.entity().downgrade();
            el = el.child(
                // `Placement="Bottom"`, kept on screen as a flyout is (as in the Image converter).
                div().absolute().top(px(44.0)).left_0().child(
                    sharex_ui::dismiss::popup_closed_by(
                        gpui::anchored().snap_to_window_with_margin(px(4.0)).child(
                            div().id(SharedString::from(format!("{}-popup", target.id()))).occlude().bg(hsla(p.control_background)).scaled_border(1.0).border_color(hsla(p.border)).rounded(px(4.0)).p(px(8.0)).child(picker.clone()),
                        ),
                        move |_, cx| {
                            let _ = view.update(cx, |this, cx| this.close_popups(cx));
                        },
                    )
                    .with_priority(3),
                ),
            );
        }
        el.into_any_element()
    }

    /// A Slider row: the label, the slider and its value (`StringFormat={}{0:0}`).
    fn slider_row(&self, row: SliderRow, p: &Palette, cx: &mut Context<Self>, set: impl Fn(&mut MonitorTest, f64) + 'static) -> AnyElement {
        let slider_width = PANEL_CONTENT_WIDTH - LABEL_WIDTH - row.value_width - 2.0 * COLUMN_SPACING;
        // Avalonia's `Slider` without `IsSnapToTickEnabled` moves smoothly, so no step. Fluent's horizontal slider is 50
        // tall (measured on the reference: the rows are 58 apart with `RowSpacing="8"`), with a 2px track in
        // `SliderTrackFill` (`SystemControlForegroundBaseMediumLowBrush`, #7C7C7C over the dark panel).
        let track = if p.is_dark() { Rgba8::argb(0x66FFFFFF) } else { Rgba8::argb(0x66000000) };
        let slider = Slider::new(row.id, row.value as f32, row.min as f32, row.max as f32)
            .name(row.label)
            .step(0.0)
            .width(slider_width)
            .height(50.0)
            .track(track)
            .track_height(2.0)
            .on_change(fields::by_value(
            cx,
            move |this: &mut Self, v: f32, _, cx| {
                set(&mut this.test, f64::from(v));
                cx.notify();
            },
        ));
        let text = match row.unit {
            Some(unit) => format!("{} {unit}", mt::format_value(row.value)),
            None => mt::format_value(row.value),
        };
        div()
            .flex()
            .items_center()
            .gap(px(COLUMN_SPACING))
            .child(row_label(row.label, p).w(px(LABEL_WIDTH)).flex_none())
            .child(div().flex_none().child(slider))
            // `TextBlock.option-value`: right aligned, normal weight.
            .child(div().w(px(row.value_width)).flex_none().flex().justify_end().font_weight(FontWeight::NORMAL).child(text))
            .into_any_element()
    }

    /// A row with a label and a control spanning the rest.
    fn control_row(label: &'static str, control: AnyElement, p: &Palette) -> AnyElement {
        div().flex().items_center().gap(px(COLUMN_SPACING)).child(row_label(label, p).w(px(LABEL_WIDTH)).flex_none()).child(div().flex_1().min_w_0().child(control)).into_any_element()
    }

    /// The settings of the selected mode, under the mode buttons.
    fn settings(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.test;
        let rows = div().flex().flex_col().gap(px(8.0));
        match t.mode {
            Mode::Grayscale => self.slider_row(SliderRow::channel("monitor-gray", tr(s::MonitorTestWindow_Brightness), t.gray), p, cx, |t, v| t.gray = v),
            Mode::Rgb => rows
                .child(Self::control_row(tr(s::MonitorTestWindow_Color), self.color_button(ColorTarget::Rgb, p, cx), p))
                .child(self.slider_row(SliderRow::channel("monitor-red", tr(s::MonitorTestWindow_Red), t.red), p, cx, |t, v| t.red = v))
                .child(self.slider_row(SliderRow::channel("monitor-green", tr(s::MonitorTestWindow_Green), t.green), p, cx, |t, v| t.green = v))
                .child(self.slider_row(SliderRow::channel("monitor-blue", tr(s::MonitorTestWindow_Blue), t.blue), p, cx, |t, v| t.blue = v))
                .into_any_element(),
            Mode::Gradient => {
                let items = GradientDirection::ALL.iter().map(|d| SharedString::from(gradient_direction_name(*d))).collect();
                let selected = GradientDirection::ALL.iter().position(|d| *d == t.gradient_direction).unwrap_or(0);
                rows.child(Self::control_row(tr(s::MonitorTestWindow_Direction), self.combo(Combo::GradientDirection, items, selected, p, window, cx), p))
                    .child(Self::control_row(
                        tr(s::MonitorTestWindow_Colors),
                        div()
                            .flex()
                            .gap(px(8.0))
                            .child(div().flex_1().min_w_0().child(self.color_button(ColorTarget::GradientStart, p, cx)))
                            .child(div().flex_1().min_w_0().child(self.color_button(ColorTarget::GradientEnd, p, cx)))
                            .into_any_element(),
                        p,
                    ))
                    .into_any_element()
            }
            Mode::Pattern => {
                let items = Pattern::ALL.iter().map(|d| SharedString::from(pattern_name(*d))).collect();
                let selected = Pattern::ALL.iter().position(|d| *d == t.pattern).unwrap_or(0);
                rows.child(Self::control_row(tr(s::MonitorTestWindow_Pattern), self.combo(Combo::Pattern, items, selected, p, window, cx), p))
                    .child(self.slider_row(
                        SliderRow {
                            id: "monitor-pattern-size",
                            label: tr(s::MonitorTestWindow_Cell_size),
                            value: t.pattern_size,
                            min: mt::PATTERN_SIZE_MIN,
                            max: mt::PATTERN_SIZE_MAX,
                            unit: None,
                            value_width: VALUE_WIDTH,
                        },
                        p,
                        cx,
                        |t, v| t.pattern_size = v,
                    ))
                    .into_any_element()
            }
            Mode::Motion => {
                let items = MotionDirection::ALL.iter().map(|d| SharedString::from(motion_direction_name(*d))).collect();
                let selected = MotionDirection::ALL.iter().position(|d| *d == t.motion_direction).unwrap_or(0);
                rows.child(Self::control_row(tr(s::MonitorTestWindow_Direction), self.combo(Combo::MotionDirection, items, selected, p, window, cx), p))
                    .child(self.slider_row(
                        SliderRow {
                            id: "monitor-motion-speed",
                            label: tr(s::MonitorTestWindow_Speed),
                            value: t.motion_speed,
                            min: mt::MOTION_SPEED_MIN,
                            max: mt::MOTION_SPEED_MAX,
                            unit: Some("px/s"),
                            value_width: SPEED_VALUE_WIDTH,
                        },
                        p,
                        cx,
                        |t, v| t.motion_speed = v,
                    ))
                    .into_any_element()
            }
        }
    }

    /// The controls panel (`Border.tool-panel`, 720 wide, 16 from the top, centered).
    fn panel(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mode_button = |id: &'static str, mode: Mode, icon_key: &'static str, label: &'static str, cx: &mut Context<Self>| {
            let active = self.test.mode == mode;
            let fg = if active { p.accent_foreground } else { p.text };
            let index = Mode::ALL.iter().position(|m| *m == mode).unwrap_or(0);
            sharex_ui::a11y::name(sharex_ui::controls::button_frame(id, p, active, false), label)
                .w(px(MODE_BUTTON_WIDTHS[index]))
                .flex_none()
                .h(px(40.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .justify_center()
                .text_color(hsla(fg))
                .child(sharex_ui::fields::icon_label(
                    7.0,
                    |size| sharex_ui::controls::button_icon(icon_key, size, active, true, p),
                    div().font_weight(FontWeight::NORMAL).child(sharex_ui::rounded_text::rounded_text(label)),
                ))
                .on_click(cx.listener(move |this, _, _, cx| this.set_mode(mode, cx)))
        };
        let close = sharex_ui::a11y::name(sharex_ui::controls::button_frame("monitor-close", p, false, false), tr(s::MonitorTestWindow_Close))
            .h(px(40.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .child(sharex_ui::controls::button_icon(i::CLOSE, 13.0, false, true, p))
            .button_tip(tr(s::MonitorTestWindow_Close))
            .on_click(cx.listener(|_, _, window, _| window.remove_window()));
        div()
            .id("monitor-panel")
            .occlude()
            .w(px(PANEL_WIDTH))
            .bg(hsla(p.background_panel))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(4.0))
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(div().text_size(px(15.0)).text_color(hsla(p.text)).child(tr(s::MonitorTestWindow_Monitor_test)))
                            .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(tr(s::MonitorTestWindow_Choose_a_test_pattern_and_adjust_its_properties))),
                    )
                    .child(close),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(mode_button("monitor-mode-grayscale", Mode::Grayscale, i::CONTRAST, tr(s::MonitorTestWindow_Grayscale), cx))
                    .child(mode_button("monitor-mode-rgb", Mode::Rgb, i::PALETTE, tr(s::MonitorTestWindow_RGB), cx))
                    .child(mode_button("monitor-mode-gradient", Mode::Gradient, i::BLEND, tr(s::MonitorTestWindow_Gradient), cx))
                    .child(mode_button("monitor-mode-pattern", Mode::Pattern, i::GRID, tr(s::MonitorTestWindow_Pattern), cx))
                    .child(mode_button("monitor-mode-motion", Mode::Motion, i::MOVE_HORIZONTAL, tr(s::MonitorTestWindow_Motion), cx)),
            )
            .child(div().scaled_border_t(1.0).border_color(hsla(p.border)).pt(px(12.0)).child(self.settings(p, window, cx)))
            // The panel keeps its clicks and the wheel from the pattern (`OnControlsPointer*`); a press here also ends a
            // press that began on the pattern, so its release does not act.
            .capture_any_mouse_down(cx.listener(|this, _, _, _| this.surface_press = None))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
    }

    /// Paints the pattern over `bounds`.
    fn paint_pattern(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let t = &self.test;
        if let Some(c) = t.solid_color() {
            window.paint_quad(fill(bounds, hsla(rgba8(c))));
            return;
        }
        match t.mode {
            Mode::Motion => {
                window.paint_quad(fill(bounds, hsla(Rgba8::WHITE)));
                let black = hsla(Rgba8::BLACK);
                let bar = mt::MOTION_BAR_SIZE as f32;
                let (x0, y0, w, h) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y), f32::from(bounds.size.width), f32::from(bounds.size.height));
                match t.motion_direction {
                    MotionDirection::VerticalBars => {
                        for start in mt::motion_bar_starts(self.motion_offset, f64::from(w)) {
                            let r = Bounds::new(point(px(x0 + start as f32), px(y0)), size(px(bar), px(h))).intersect(&bounds);
                            window.paint_quad(fill(r, black));
                        }
                    }
                    MotionDirection::HorizontalBars => {
                        for start in mt::motion_bar_starts(self.motion_offset, f64::from(h)) {
                            let r = Bounds::new(point(px(x0), px(y0 + start as f32)), size(px(w), px(bar))).intersect(&bounds);
                            window.paint_quad(fill(r, black));
                        }
                    }
                }
            }
            _ => {
                let key = t.image_key(f64::from(window.scale_factor()));
                if let (Some(key), Some(r)) = (key, &self.image)
                    && same_mode(&key, &r.key)
                {
                    let _ = window.paint_image(bounds, bounds, Corners::default(), r.image.clone(), 0, false);
                }
            }
        }
    }
}

/// `TextBlock.row-label`: normal weight in the secondary text color.
fn row_label(text: &'static str, p: &Palette) -> gpui::Div {
    div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(text)
}

impl Render for MonitorTestWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let scale = window.scale_factor();
        let viewport = window.viewport_size();
        let device = ((f32::from(viewport.width) * scale).round() as u32, (f32::from(viewport.height) * scale).round() as u32);
        self.ensure_image(device, f64::from(scale), window, cx);
        self.advance_motion(window);
        if !self.focus.contains_focused(window, cx) && window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        let entity = cx.entity();
        let pattern = canvas(|_, _, _| (), move |bounds, _, window: &mut Window, cx: &mut App| entity.read(cx).paint_pattern(bounds, window)).absolute().inset_0();
        div()
            .id("monitor-test")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .relative()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text))
            // `Grid Background="Black"`.
            .bg(hsla(Rgba8::BLACK))
            .on_key_down(cx.listener(Self::key_down))
            // `OnSurfacePointerReleased`: the release of a button pressed on the pattern.
            .on_any_mouse_down(cx.listener(|this, e: &MouseDownEvent, _, _| this.surface_press = Some(e.button)))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if this.surface_press.take() == Some(MouseButton::Left) {
                        this.toggle_controls(cx);
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, _: &MouseUpEvent, window, _| {
                    if this.surface_press.take() == Some(MouseButton::Right) {
                        window.remove_window();
                    }
                }),
            )
            // `OnSurfacePointerWheelChanged`: in Motion, the wheel changes the speed.
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                if this.test.mode == Mode::Motion {
                    let dy = f32::from(e.delta.pixel_delta(px(16.0)).y);
                    this.test.motion_speed = mt::wheel_speed(this.test.motion_speed, f64::from(dy));
                    cx.notify();
                }
            }))
            .child(pattern)
            .when(self.controls_visible, |d| d.child(div().absolute().top(px(16.0)).left_0().right_0().flex().justify_center().child(self.panel(&p, window, cx))))
            // Light dismiss: a press of any button outside an open list or picker closes it and goes no further, so it
            // neither reaches the pattern nor clicks what is under it.
            .when(self.open_combo.is_some() || self.picker.is_some(), |d| {
                d.child(
                    gpui::deferred(
                        div()
                            .id("monitor-dismiss")
                            .absolute()
                            .inset_0()
                            .occlude()
                            .on_any_mouse_down(cx.listener(Self::light_dismiss)),
                    )
                    .with_priority(2),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_capture::PixelRect;

    #[test]
    fn pickers_are_color_views_without_an_eyedropper() {
        for target in [ColorTarget::Rgb, ColorTarget::GradientStart, ColorTarget::GradientEnd] {
            let kind = picker_kind(target);
            assert!(!kind.has_eyedropper() && kind.in_button_flyout(), "{target:?}");
            // Only the RGB color drops its alpha.
            assert_eq!(kind.has_alpha(), target != ColorTarget::Rgb, "{target:?}");
        }
    }

    fn monitor(x: i32, primary: bool) -> MonitorInfo {
        MonitorInfo { id: 0, name: String::new(), primary, bounds: PixelRect { x, y: 0, width: 100, height: 100 }, scale_factor: 1.0, logical: (x as f32, 0.0, 100.0, 100.0) }
    }

    /// What `show` picks for monitor `index`, with displays that have no uuid.
    fn display_index(monitors: &[MonitorInfo], index: usize, displays: &[(f32, f32, f32, f32)]) -> Option<usize> {
        let rects: Vec<(f32, f32, f32, f32)> = monitors.iter().map(|m| m.logical).collect();
        let names: Vec<&str> = monitors.iter().map(|m| m.name.as_str()).collect();
        sharex_region::overlay::match_displays_named(&rects, &names, displays, &vec![None; displays.len()]).get(index).copied().flatten()
    }

    #[test]
    fn a_fractional_scale_monitor_gets_its_own_display() {
        // Two monitors at 1.25: logical 1536x864 and 2048x1152, but wl_output reports 1920x1080 and 2560x1440 at
        // other origins. The second monitor must get the second display, not the first one that is closer in size.
        let mut a = monitor(0, false);
        a.logical = (0.0, 0.0, 1536.0, 864.0);
        let mut b = monitor(1536, true);
        b.logical = (1536.0, 0.0, 2048.0, 1152.0);
        let displays = [(0.0, 0.0, 1920.0, 1080.0), (1920.0, 0.0, 2560.0, 1440.0)];
        assert_eq!(display_index(&[a.clone(), b.clone()], 0, &displays), Some(0));
        assert_eq!(display_index(&[a, b], 1, &displays), Some(1));
    }

    #[test]
    fn the_monitor_under_the_pointer_wins_then_the_primary() {
        let monitors = [monitor(0, false), monitor(100, true), monitor(200, false)];
        assert_eq!(pick_monitor(&monitors, Some((250, 50))), Some(2));
        assert_eq!(pick_monitor(&monitors, Some((5, 5))), Some(0));
        assert_eq!(pick_monitor(&monitors, Some((900, 50))), Some(1));
        assert_eq!(pick_monitor(&monitors, None), Some(1));
        assert_eq!(pick_monitor(&[monitor(0, false), monitor(100, false)], None), Some(0));
        assert_eq!(pick_monitor(&[], Some((0, 0))), None);
    }

    #[test]
    fn the_option_lists_have_a_name_for_every_value() {
        assert!(GradientDirection::ALL.iter().all(|d| !gradient_direction_name(*d).is_empty()));
        assert!(Pattern::ALL.iter().all(|p| !pattern_name(*p).is_empty()));
        assert!(MotionDirection::ALL.iter().all(|d| !motion_direction_name(*d).is_empty()));
        assert_eq!(gradient_direction_name(GradientDirection::ForwardDiagonal), "Forward diagonal");
    }

    #[test]
    fn stand_in_images_must_be_for_the_same_mode() {
        let gradient = ImageKey::Gradient { start: mt::WHITE, end: mt::BLACK, direction: GradientDirection::Vertical };
        let other_gradient = ImageKey::Gradient { start: mt::BLACK, end: mt::WHITE, direction: GradientDirection::Horizontal };
        let pattern = ImageKey::Pattern { pattern: Pattern::Checkerboard, cell: 3 };
        assert!(same_mode(&gradient, &other_gradient));
        assert!(!same_mode(&gradient, &pattern));
    }

    #[test]
    fn images_are_bgra_for_gpui() {
        let key = ImageKey::Gradient { start: [255, 0, 0, 255], end: [255, 0, 0, 255], direction: GradientDirection::Vertical };
        let image = render_image(key, (2, 1));
        let bytes = image.as_bytes(0).unwrap();
        assert_eq!(&bytes[..4], &[0, 0, 255, 255]);
    }
}
