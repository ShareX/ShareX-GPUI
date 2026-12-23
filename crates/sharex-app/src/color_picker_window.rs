//! The Color picker window (`ShareX.HelpersLib.ColorPickerWindow`, `AdvancedColorPickerControl`), opened by Tools >
//! Color picker and its hotkey (`TaskHelpers.ShowColorPickerDialog`): the color box and slider in six modes, the color
//! as name, hex, decimal, RGBA, CMYK and HSB, the current and previous colors, Copy, the recent or standard palette,
//! and picking from the screen or the clipboard. The logic is `sharex_tools::color_picker` and
//! `sharex_imaging::color_convert`.

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use sharex_ui::tooltip::TooltipExt as _;
use crate::tool_style::tool_panel;
use crate::state::AppState;
use gpui::component::input::{Input, InputEvent, InputState};
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, size, App, AppContext, BorderStyle, Bounds, ClickEvent, Context, Corners, DispatchPhase, Entity,
    FocusHandle, FontWeight, Hitbox, HitboxBehavior, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, Render, RenderImage, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
};
use sharex_core::settings::{ScreenColorPickerOptions, TaskSettings};
use sharex_icons::app as i;
use sharex_imaging::color::color_name;
use sharex_imaging::color_convert::{self as cc, Cmyk, ColorFormat, Hsb};
use sharex_l10n::{helpers as h, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_tools::color_picker::{self as model, DrawStyle};
use sharex_ui::color_picker::RecentColors;
use sharex_ui::controls::button_icon;
use sharex_ui::flyout::{FlyoutEntry, FlyoutMenu};
use sharex_ui::{combo, dialog, fields, form, hsla, icon, Theme};
use std::sync::Arc;
use sharex_ui::text_undo::SetText as _;

/// `AdvancedColorPickerControl Width="342" Height="300"`.
const AREA_WIDTH: f32 = 342.0;
const AREA_HEIGHT: f32 = 300.0;
/// The box and slider border (`Color.FromRgb(95, 95, 95)`).
const AREA_BORDER: Rgba8 = Rgba8::rgb(0x5F5F5F);

/// `TaskHelpers.ShowColorPickerDialog`: a new Color picker window with the task's options.
pub fn show(task: &TaskSettings, cx: &mut App) {
    let tools = task.tools();
    let task = task.clone();
    let recent_selected = tools.color_picker_options.recent_colors_selected;
    let screen_options = tools.screen_color_picker_options;
    // Width 790, SizeToContent height, not resizable, CenterScreen.
    let bounds = sharex_ui::window_place::centered(None, size(px(790.0), px(620.0)), cx);
    let title = SharedString::from(tr(h::ColorPickerWindow_Title));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        is_resizable: false,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|cx| ColorPickerWindow::new(task, recent_selected, screen_options, window, cx))
    });
    sharex_ui::open_detached(opened, "color picker", cx);
}

/// The text boxes, in the order `SetColor` fills them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Name,
    Hex,
    Decimal,
    Red,
    Green,
    Blue,
    Alpha,
    Cyan,
    Magenta,
    Yellow,
    Key,
    Hue,
    Saturation,
    Brightness,
}

impl Field {
    const ALL: [Field; 14] = [
        Field::Name,
        Field::Hex,
        Field::Decimal,
        Field::Red,
        Field::Green,
        Field::Blue,
        Field::Alpha,
        Field::Cyan,
        Field::Magenta,
        Field::Yellow,
        Field::Key,
        Field::Hue,
        Field::Saturation,
        Field::Brightness,
    ];

    /// A `NumericUpDown`'s `Maximum` (all have `Minimum="0"`); `None` for the two text boxes.
    fn maximum(self) -> Option<i64> {
        match self {
            Field::Name | Field::Hex => None,
            Field::Decimal => Some(16_777_215),
            Field::Red | Field::Green | Field::Blue | Field::Alpha => Some(255),
            Field::Hue => Some(360),
            _ => Some(100),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Field::Name => tr(h::ColorPickerWindow_Color_name),
            Field::Hex => tr(h::ColorPickerWindow_Hex),
            Field::Decimal => tr(h::ColorPickerWindow_Decimal),
            Field::Red => tr(h::ColorPickerWindow_Red),
            Field::Green => tr(h::ColorPickerWindow_Green),
            Field::Blue => tr(h::ColorPickerWindow_Blue),
            Field::Alpha => tr(h::ColorPickerWindow_Alpha),
            Field::Cyan => tr(h::ColorPickerWindow_Cyan_percent),
            Field::Magenta => tr(h::ColorPickerWindow_Magenta_percent),
            Field::Yellow => tr(h::ColorPickerWindow_Yellow_percent),
            Field::Key => tr(h::ColorPickerWindow_Key_percent),
            Field::Hue => tr(h::ColorPickerWindow_Hue_degrees),
            Field::Saturation => tr(h::ColorPickerWindow_Saturation_percent),
            Field::Brightness => tr(h::ColorPickerWindow_Brightness_percent),
        }
    }
}

/// What each box shows for a color (`SetColor`): rounded with .NET's `Math.Round`.
fn field_text(field: Field, c: [u8; 4]) -> String {
    let hsb = Hsb::from_rgba(c);
    let cmyk = Cmyk::from_rgba(c).percent();
    let round = |v: f64| (v.round_ties_even() as i64).to_string();
    match field {
        Field::Name => color_name([c[0], c[1], c[2]]),
        Field::Hex => format!("#{}", cc::to_hex(c, ColorFormat::Rgb)),
        Field::Decimal => cc::to_decimal(c, ColorFormat::Rgb).to_string(),
        Field::Red => c[0].to_string(),
        Field::Green => c[1].to_string(),
        Field::Blue => c[2].to_string(),
        Field::Alpha => c[3].to_string(),
        Field::Cyan => round(cmyk[0]),
        Field::Magenta => round(cmyk[1]),
        Field::Yellow => round(cmyk[2]),
        Field::Key => round(cmyk[3]),
        Field::Hue => round(hsb.hue360()),
        Field::Saturation => round(hsb.saturation100()),
        Field::Brightness => round(hsb.brightness100()),
    }
}

/// A `NumericUpDown`'s value from its text: a whole number, kept inside 0..`maximum`; `None` while it is not a number.
pub(crate) fn parse_number(text: &str, maximum: i64) -> Option<i64> {
    let t = text.trim();
    let v = t.parse::<i64>().ok().or_else(|| t.parse::<f64>().ok().filter(|v| v.is_finite()).map(|v| v.round_ties_even() as i64))?;
    Some(v.clamp(0, maximum))
}

/// The hex box (`OnHexTextChanged`): eight digits as RGBA, otherwise RGB.
pub(crate) fn parse_hex_box(text: &str) -> Option<[u8; 4]> {
    let t = text.trim();
    let format = if t.trim_start_matches('#').len() == 8 { ColorFormat::Rgba } else { ColorFormat::Rgb };
    cc::from_hex(t, format)
}

/// The color the boxes give after `changed` was edited, from the boxes' values (`OnRgbValueChanged`,
/// `OnHsbValueChanged`, `OnCmykValueChanged`, `OnDecimalValueChanged`, `OnHexTextChanged`).
fn color_from_fields(changed: Field, value: impl Fn(Field) -> i64, hex: &str) -> Option<[u8; 4]> {
    let byte = |f: Field| value(f).clamp(0, 255) as u8;
    let int = |f: Field| value(f) as i32;
    match changed {
        Field::Name => None,
        Field::Hex => parse_hex_box(hex),
        Field::Decimal => Some(cc::from_decimal(int(Field::Decimal))),
        Field::Red | Field::Green | Field::Blue | Field::Alpha => Some([byte(Field::Red), byte(Field::Green), byte(Field::Blue), byte(Field::Alpha)]),
        Field::Hue | Field::Saturation | Field::Brightness => {
            Some(Hsb::from_degrees(int(Field::Hue), int(Field::Saturation), int(Field::Brightness), byte(Field::Alpha)).to_rgba())
        }
        Field::Cyan | Field::Magenta | Field::Yellow | Field::Key => {
            Some(Cmyk::from_percent(int(Field::Cyan), int(Field::Magenta), int(Field::Yellow), int(Field::Key), byte(Field::Alpha)).to_rgba())
        }
    }
}

/// `Copy`'s menu items: their label and the text they copy.
fn copy_text(item: usize, c: [u8; 4]) -> String {
    let hsb = Hsb::from_rgba(c);
    let cmyk = Cmyk::from_rgba(c).percent();
    let d = cc::one_decimal;
    match item {
        0 => cc::all_details(c),
        1 => format!("{}, {}, {}", c[0], c[1], c[2]),
        2 => format!("#{}", cc::to_hex(c, ColorFormat::Rgb)),
        3 => format!("{}°, {}%, {}%", d(hsb.hue360()), d(hsb.saturation100()), d(hsb.brightness100())),
        4 => format!("{}%, {}%, {}%, {}%", d(cmyk[0]), d(cmyk[1]), d(cmyk[2]), d(cmyk[3])),
        _ => cc::to_decimal(c, ColorFormat::Rgb).to_string(),
    }
}

fn rgba8(c: [u8; 4]) -> Rgba8 {
    Rgba8 { r: c[0], g: c[1], b: c[2], a: c[3] }
}

fn from_rgba8(c: Rgba8) -> [u8; 4] {
    [c.r, c.g, c.b, c.a]
}

/// `HelpersOptions.RecentColors`.
fn recent_colors(cx: &App) -> Vec<[u8; 4]> {
    sharex_ui::color_picker::recent_colors(cx).into_iter().map(from_rgba8).collect()
}

/// `AddRecentColor`.
fn add_recent_color(c: [u8; 4], cx: &mut App) {
    let mut colors = recent_colors(cx);
    model::add_recent_color(&mut colors, c);
    cx.set_global(RecentColors(colors.into_iter().map(rgba8).collect()));
}

/// The box and slider images for one color and draw style.
struct AreaImages {
    key: (DrawStyle, [u8; 4]),
    color_box: Arc<RenderImage>,
    slider: Arc<RenderImage>,
}

fn render_image(width: u32, height: u32, rgba: Vec<u8>) -> Arc<RenderImage> {
    sharex_ui::to_render_image(image::RgbaImage::from_raw(width, height, rgba).unwrap_or_else(|| image::RgbaImage::new(1, 1)))
}

pub struct ColorPickerWindow {
    /// The task it was opened for.
    task: TaskSettings,
    color: [u8; 4],
    previous: [u8; 4],
    has_previous: bool,
    style: DrawStyle,
    mode_open: bool,
    recent_selected: bool,
    screen_options: ScreenColorPickerOptions,
    inputs: Vec<(Field, Entity<InputState>)>,
    copy_menu: Option<Entity<FlyoutMenu>>,
    area: Option<AreaImages>,
    /// Area images replaced since the last render, freed from the sprite atlas at the next one: a drag makes a new pair
    /// on every move.
    stale: Vec<Arc<RenderImage>>,
    /// A press on the box (`false`) or the slider (`true`) being dragged.
    drag: Option<bool>,
    /// The palette panel's two rows (the radio buttons and the colors), for the Grid's `RowSpacing="10"` (#1087).
    palette_rows: sharex_ui::layout_round::Measured,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl ColorPickerWindow {
    fn new(task: TaskSettings, recent_selected: bool, screen_options: ScreenColorPickerOptions, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut inputs = Vec::new();
        let mut subscriptions = Vec::new();
        for field in Field::ALL {
            let state = cx.new(|cx| InputState::new(window, cx));
            // The name and the hex code are `TextBox`es; every other box is a `NumericUpDown`.
            if !matches!(field, Field::Name | Field::Hex) {
                sharex_ui::text_undo::number_box(&state, cx);
            }
            subscriptions.push(cx.subscribe_in(&state, window, move |this: &mut Self, _, e: &InputEvent, window, cx| {
                // `InputState::set_value` emits no Change, so the window's own writes don't come back here
                // (`_updatingControls` in C#).
                if matches!(e, InputEvent::Change) {
                    this.field_changed(field, window, cx);
                }
                // A box shows the color's value again when it loses the focus, as `NumericUpDown` does.
                if matches!(e, InputEvent::Blur) && field != Field::Name {
                    this.sync_fields(None, window, cx);
                }
            }));
            inputs.push((field, state));
        }
        let mut this = Self {
            task,
            color: [255, 0, 0, 255],
            previous: [255, 0, 0, 255],
            has_previous: false,
            style: DrawStyle::Hue,
            mode_open: false,
            recent_selected,
            screen_options,
            inputs,
            copy_menu: None,
            area: None,
            stale: Vec::new(),
            drag: None,
            palette_rows: Default::default(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.sync_fields(None, window, cx);
        // `OnOpened`: a color on the clipboard becomes the current one, red the previous one.
        if let Some(c) = cx.read_from_clipboard().and_then(|i| i.text()).and_then(|t| cc::parse_color(&t)) {
            this.previous = this.color;
            this.has_previous = true;
            this.set_color(c, window, cx);
        }
        window.focus(&this.focus, cx);
        // Closing adds the color to the recent colors (`Closed`).
        let closing = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            if let Some(this) = closing.upgrade() {
                let c = this.read(cx).color;
                add_recent_color(c, cx);
            }
            true
        });
        this
    }

    fn input(&self, field: Field) -> &Entity<InputState> {
        &self.inputs.iter().find(|(f, _)| *f == field).expect("every field has a box").1
    }

    fn text(&self, field: Field, cx: &App) -> String {
        self.input(field).read(cx).value().to_string()
    }

    /// `SetColor`: the color, every box and the previews.
    fn set_color(&mut self, color: [u8; 4], window: &mut Window, cx: &mut Context<Self>) {
        self.color = color;
        self.sync_fields(None, window, cx);
        cx.notify();
    }

    /// Shows the color in every box but `except`, the one being typed in.
    fn sync_fields(&mut self, except: Option<Field>, window: &mut Window, cx: &mut Context<Self>) {
        for (field, state) in self.inputs.clone() {
            if Some(field) == except {
                continue;
            }
            let text = field_text(field, self.color);
            state.set_text_if_changed(text, window, cx);
        }
    }

    fn field_changed(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        let value = |f: Field| -> i64 {
            let max = f.maximum().unwrap_or(0);
            parse_number(&self.text(f, cx), max).unwrap_or(0)
        };
        // A box that does not hold a number keeps the color as it is, as `NumericUpDown` keeps its value.
        if let Some(max) = field.maximum()
            && parse_number(&self.text(field, cx), max).is_none()
        {
            return;
        }
        if let Some(c) = color_from_fields(field, value, &self.text(Field::Hex, cx)) {
            self.color = c;
            self.sync_fields(Some(field), window, cx);
            cx.notify();
        }
    }

    /// A color picked from the palette, the screen or the clipboard: the current one becomes the previous one.
    fn pick(&mut self, color: [u8; 4], window: &mut Window, cx: &mut Context<Self>) {
        self.previous = self.color;
        self.has_previous = true;
        self.set_color(color, window, cx);
    }

    /// `OnPreviousColorPressed`: swaps the current and previous colors.
    fn swap_previous(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_previous {
            return;
        }
        let old = self.color;
        self.set_color(self.previous, window, cx);
        self.previous = old;
    }

    /// `OnClipboardClick`.
    fn pick_from_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(c) = cx.read_from_clipboard().and_then(|i| i.text()).and_then(|t| cc::parse_color(&t)) {
            self.pick(c, window, cx);
        }
    }

    /// `OnPickScreenClick`: the window is minimized while the screen color picker is open, then the color is taken
    /// and added to the recent colors.
    fn pick_from_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.minimize_window();
        let handle = window.window_handle();
        let view = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            // `await Task.Delay(250)`.
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            cx.update(|cx| {
                let options = view.upgrade().map(|v| v.read(cx).screen_options.clone()).unwrap_or_default();
                crate::screen_color_picker::pick(options, cx, move |result, cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        window.activate_window();
                        let _ = view.update(cx, |this, cx| {
                            if let Some(r) = result {
                                let [r, g, b] = r.color;
                                this.pick([r, g, b, 255], window, cx);
                                add_recent_color(this.color, cx);
                            }
                        });
                    });
                });
            });
        })
        .detach();
    }

    fn set_palette(&mut self, recent: bool, cx: &mut Context<Self>) {
        self.recent_selected = recent;
        // `_options.RecentColorsSelected`: kept in the Color picker options the task uses (`ToolsSettingsReference`).
        let tools = AppState::get_mut(cx).tools_owner_mut(&self.task).tools_settings.get_or_insert_with(Default::default);
        tools.color_picker_options.recent_colors_selected = recent;
        cx.notify();
    }

    fn copy(&mut self, item: usize, cx: &mut Context<Self>) {
        self.copy_menu = None;
        // `CopyAsync`.
        add_recent_color(self.color, cx);
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_text(item, self.color)));
        cx.notify();
    }

    fn open_copy_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let close = view.clone();
        let labels = [
            h::ColorPickerWindow_Copy_all_details,
            h::ColorPickerWindow_Copy_RGB,
            h::ColorPickerWindow_Copy_hexadecimal,
            h::ColorPickerWindow_Copy_HSB,
            h::ColorPickerWindow_Copy_CMYK,
            h::ColorPickerWindow_Copy_decimal,
        ];
        let menu = cx.new(|_| {
            // `Button.Flyout`: a `MenuFlyout`.
            FlyoutMenu::menu_flyout(
                "color-picker-copy-menu",
                move |_| {
                    labels
                        .iter()
                        .enumerate()
                        .map(|(item, key)| {
                            let view = view.clone();
                            FlyoutEntry::item(tr(*key), "", move |cx| {
                                let _ = view.update(cx, |this, cx| this.copy(item, cx));
                            })
                        })
                        .collect()
                },
                move |_, cx| {
                    let _ = close.update(cx, |this, cx| {
                        this.copy_menu = None;
                        cx.notify();
                    });
                },
            )
        });
        let _ = window;
        self.copy_menu = Some(menu);
        cx.notify();
    }

    /// `UpdateFromPointer`, with the point in the control's coordinates.
    fn area_pointer(&mut self, slider: bool, p: (f64, f64), window: &mut Window, cx: &mut Context<Self>) {
        let c = model::color_at(self.style, slider, p, (f64::from(AREA_WIDTH), f64::from(AREA_HEIGHT)), self.color);
        if c != self.color {
            self.set_color(c, window, cx);
        }
    }

    fn area_images(&mut self) -> (Arc<RenderImage>, Arc<RenderImage>) {
        let key = (self.style, self.color);
        if self.area.as_ref().map(|a| a.key) != Some(key) {
            let ((_, bw), (_, sw)) = model::regions(f64::from(AREA_WIDTH));
            let (bw, sw, h) = (bw.round() as u32, sw.round() as u32, AREA_HEIGHT as u32);
            let color_box = render_image(bw, h, model::render(self.style, false, bw, h, self.color));
            let slider = render_image(sw, h, model::render(self.style, true, sw, h, self.color));
            if let Some(old) = self.area.replace(AreaImages { key, color_box, slider }) {
                self.stale.extend([old.color_box, old.slider]);
            }
        }
        let a = self.area.as_ref().expect("just made");
        (a.color_box.clone(), a.slider.clone())
    }

    /// `AdvancedColorPickerControl`.
    fn area(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let (color_box, slider_image) = self.area_images();
        let (style, color) = (self.style, self.color);
        let entity = cx.entity();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds: Bounds<Pixels>, hitbox: Hitbox, window, cx| {
                let o = bounds.origin;
                let ((bx, bw), (sx, sw)) = model::regions(f64::from(AREA_WIDTH));
                let h = AREA_HEIGHT;
                let rect = |x: f64, y: f32, w: f64, hh: f32| Bounds::new(point(o.x + px(x as f32), o.y + px(y)), size(px(w as f32), px(hh)));
                let box_rect = rect(bx, 0.0, bw, h);
                let slider_rect = rect(sx, 0.0, sw, h);
                let _ = window.paint_image(box_rect, box_rect, Corners::default(), color_box.clone(), 0, false);
                let _ = window.paint_image(slider_rect, slider_rect, Corners::default(), slider_image.clone(), 0, false);
                // `DrawRectangle(null, border, box)`: a 1px pen centred on the edges, which Avalonia antialiases into
                // two half-covered pixels (measured: #414141 outside over the panel, half over the colors inside).
                for r in [box_rect, slider_rect] {
                    let outer = Bounds::new(point(r.origin.x - px(1.0), r.origin.y - px(1.0)), size(r.size.width + px(2.0), r.size.height + px(2.0)));
                    window.paint_quad(gpui::quad(outer, px(0.0), gpui::transparent_black(), px(2.0), hsla(AREA_BORDER.with_alpha(128)), BorderStyle::Solid));
                }
                // The box marker: a circle of radius 6, a 3px black pen under a 1.5px white one.
                let (mx, my) = model::box_point(style, (f64::from(AREA_WIDTH), f64::from(h)), color);
                let ring = |radius: f32, width: f32, c: Rgba8, window: &mut Window| {
                    let r = radius + width / 2.0;
                    let b = Bounds::new(point(o.x + px(mx as f32 - r), o.y + px(my as f32 - r)), size(px(2.0 * r), px(2.0 * r)));
                    window.paint_quad(gpui::quad(b, px(r), gpui::transparent_black(), px(width), hsla(c), BorderStyle::Solid));
                };
                ring(6.0, 3.0, Rgba8::BLACK, window);
                ring(6.0, 1.5, Rgba8::WHITE, window);
                // The slider marker: (slider.X - 3, y - 5, width + 6, 10), the same two pens (3px, 1px). Centred on whole
                // pixels, Avalonia antialiases them over half pixels: the black pen covers two pixels fully and one
                // half on each side, and the white one half of the two in the middle, which come out grey.
                let sy = model::slider_y(style, f64::from(h), color).round() as f32;
                let band = |grow: f32, width: f32, c: Rgba8, window: &mut Window| {
                    let b = Bounds::new(point(o.x + px(sx as f32 - 3.0 - grow), o.y + px(sy - 5.0 - grow)), size(px(sw as f32 + 6.0 + 2.0 * grow), px(10.0 + 2.0 * grow)));
                    window.paint_quad(gpui::quad(b, px(0.0), gpui::transparent_black(), px(width), hsla(c), BorderStyle::Solid));
                };
                band(2.0, 1.0, Rgba8::BLACK.with_alpha(128), window);
                band(1.0, 2.0, Rgba8::BLACK, window);
                band(1.0, 2.0, Rgba8::WHITE.with_alpha(128), window);
                band(-1.0, 1.0, Rgba8::BLACK.with_alpha(128), window);
                // The pointer, captured while a press drags (`e.Pointer.Capture(this)`).
                let local = move |p: gpui::Point<Pixels>| (f64::from(f32::from(p.x - o.x)), f64::from(f32::from(p.y - o.y)));
                let v = entity.clone();
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || e.button != MouseButton::Left || !hitbox.is_hovered(window) {
                        return;
                    }
                    let p = local(e.position);
                    let in_box = p.0 >= bx && p.0 < bx + bw && p.1 >= 0.0 && p.1 < f64::from(h);
                    let in_slider = p.0 >= sx && p.0 < sx + sw && p.1 >= 0.0 && p.1 < f64::from(h);
                    if !in_box && !in_slider {
                        return;
                    }
                    v.update(cx, |this, cx| {
                        this.drag = Some(in_slider);
                        this.area_pointer(in_slider, p, window, cx);
                    });
                    cx.stop_propagation();
                });
                let v = entity.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    v.update(cx, |this, cx| {
                        if let Some(slider) = this.drag {
                            if e.pressed_button == Some(MouseButton::Left) {
                                this.area_pointer(slider, local(e.position), window, cx);
                            } else {
                                this.drag = None;
                            }
                        }
                    });
                });
                let v = entity;
                window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || e.button != MouseButton::Left {
                        return;
                    }
                    v.update(cx, |this, cx| {
                        if let Some(slider) = this.drag.take() {
                            this.area_pointer(slider, local(e.position), window, cx);
                        }
                    });
                });
                let _ = cx;
            },
        )
        .w(px(AREA_WIDTH))
        .h(px(AREA_HEIGHT))
        .flex_none()
    }

    fn mode_combo(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let names: Vec<SharedString> = [
            h::ColorPickerWindow_Hue,
            h::ColorPickerWindow_Saturation,
            h::ColorPickerWindow_Brightness,
            h::ColorPickerWindow_Red,
            h::ColorPickerWindow_Green,
            h::ColorPickerWindow_Blue,
        ]
        .iter()
        .map(|k| SharedString::from(tr(*k)))
        .collect();
        let selected = DrawStyle::ALL.iter().position(|s| *s == self.style).unwrap_or(0);
        let select = std::rc::Rc::new(fields::by_value(cx, |this: &mut Self, index: usize, _, cx| {
            this.mode_open = false;
            this.style = DrawStyle::from_index(index);
            cx.notify();
        }));
        let set_open = fields::by_value(cx, |this: &mut Self, open: bool, _, cx| {
            this.mode_open = open;
            cx.notify();
        });
        let nav = combo::state("color-mode", window, cx);
        let keys = combo::ComboKeys::new(self.mode_open, names.clone(), Some(selected), set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        });
        // The `ComboBox` keeps its content's width (the selected item in SemiBold), left in its `*` column.
        let text_width = fields::watermark_text_width(names.get(selected).map(|n| n.as_ref()).unwrap_or(""), window, cx);
        // Measured on the C# window: 48px wider than the text, the chevron's centre 15.5px in from the right edge.
        let hover = hsla(p.control_background_hover);
        let combo_box = div()
            .id("color-mode")
            .h(px(40.0))
            .w(px(text_width + 48.0))
            .pl(px(8.0))
            .flex()
            .items_center()
            .rounded(px(4.0))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .bg(hsla(p.control_background))
            .hover(move |s| s.bg(hover))
            .cursor_pointer()
            .font_weight(FontWeight::SEMIBOLD)
            .child(div().flex_1().whitespace_nowrap().overflow_hidden().text_color(hsla(p.text)).child(names.get(selected).cloned().unwrap_or_default()))
            .child(div().w(px(30.0)).flex().justify_center().child(icon(i::CHEVRON_DOWN, 14.0, p.text)));
        let trigger = sharex_ui::a11y::name(combo_box, tr(h::ColorPickerWindow_Color_mode))
            .on_click(cx.listener(|this, e, _, cx| {
                if sharex_ui::dismiss::just_closed("color-mode", e) {
                    return;
                }
                this.mode_open = !this.mode_open;
                cx.notify();
            }));
        let mut el = div().relative().flex_none().flex().child(combo::keyboard(trigger, &nav, keys, p, window, cx));
        if self.mode_open {
            let list = form::combo_list("color-mode-list", names, selected, 290.0, nav.read(cx).list(), p, move |i, w, cx| select(i, w, cx));
            el = sharex_ui::combo::with_drop_down(el, list, 3);
        }
        el.into_any_element()
    }

    /// A label over its box (`StackPanel Spacing="4"`), both centred.
    fn field(&self, field: Field, l: &Layout, p: &Palette, cx: &App) -> gpui::Div {
        let state = self.input(field);
        let readonly = field == Field::Name;
        let frame = fields::text_box(p).w_full().relative().child(form::focused_text_box(&gpui::Focusable::focus_handle(state, cx), true, p));
        if readonly {
            sharex_ui::focus::skip_input(state, true, cx);
        }
        let input = sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(state).appearance(false).px_0().text_center(), field.label()).readonly(readonly), state);
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(l.field_gap))
            .child(label(field.label(), l))
            .child(frame.child(div().flex_1().min_w_0().child(input)))
    }

    /// A row of the right panel `height` high, its fields at the top (`StackPanel`s stretched by the Grid).
    fn fields_row(&self, fields: &[Field], height: f32, l: &Layout, p: &Palette, cx: &App) -> gpui::Div {
        div().h(px(height)).flex().items_start().gap(px(8.0)).children(fields.iter().map(|f| self.field(*f, l, p, cx)))
    }

    /// The Current and Previous previews: 40 high on the small checkerboard, rounded 4.
    fn preview(&self, id: &'static str, label: &'static str, color: Option<[u8; 4]>, l: &Layout, p: &Palette, cx: &mut Context<Self>) -> gpui::Div {
        let base = p.checker_base;
        let alt = p.checker_alt;
        let frame = div()
            .id(id)
            .h(px(40.0))
            .relative()
            .rounded(px(4.0))
            .overflow_hidden()
            .child(
                canvas(
                    |_, _, _| {},
                    move |b: Bounds<Pixels>, _, window, _| {
                        window.paint_quad(gpui::fill(b, hsla(base)));
                        let cols = (f32::from(b.size.width) / 4.0).ceil() as i32;
                        let rows = (f32::from(b.size.height) / 4.0).ceil() as i32;
                        for y in 0..rows {
                            for x in 0..cols {
                                if (x + y) % 2 == 0 {
                                    let cell = Bounds::new(point(b.origin.x + px(x as f32 * 4.0), b.origin.y + px(y as f32 * 4.0)), size(px(4.0), px(4.0))).intersect(&b);
                                    window.paint_quad(gpui::fill(cell, hsla(alt)));
                                }
                            }
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .when_some(color, |d, c| d.child(div().absolute().inset_0().rounded(px(4.0)).bg(hsla(rgba8(c)))))
            .child(div().absolute().inset_0().rounded(px(4.0)).scaled_border(1.0).border_color(hsla(p.border)))
            .when(id == "color-previous", |d| {
                d.on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.swap_previous(window, cx)))
            });
        div().flex_1().min_w_0().flex().flex_col().gap(px(l.field_gap)).child(self::label(label, l)).child(frame)
    }

    fn palette_panel(&self, p: &Palette, cx: &mut Context<Self>) -> gpui::Div {
        let colors: Vec<[u8; 4]> = if self.recent_selected {
            recent_colors(cx)
        } else {
            cc::STANDARD_COLORS.iter().map(|c| [c[0], c[1], c[2], 255]).collect()
        };
        let radio = |id: &'static str, key, recent: bool, cx: &mut Context<Self>| {
            let label = tr(key);
            // A string `Content`: Avalonia's default font, Inter 14 Regular.
            form::radio_button(id, label, form::RadioContent::Text, div().text_font(sharex_ui::fonts::INTER).text_size(px(14.0)).font_weight(FontWeight::NORMAL).child(label), self.recent_selected == recent, p, {
                let view = cx.entity().downgrade();
                move |_, cx| {
                    let _ = view.update(cx, |this, cx| this.set_palette(recent, cx));
                }
            })
        };
        let swatches = div().flex().flex_wrap().children(colors.into_iter().take(model::RECENT_COLORS_MAX).enumerate().map(|(n, c)| {
            div()
                .id(("palette-color", n))
                .size(px(21.0))
                .p(px(1.0))
                .child(div().size(px(19.0)).rounded(px(3.0)).bg(hsla(rgba8(c))))
                .on_click(cx.listener(move |this, _, window, cx| this.pick(c, window, cx)))
        }));
        let radios = div().flex().gap(px(8.0)).child(radio("palette-recent", h::ColorPickerWindow_Recent_colors, true, cx)).child(radio(
            "palette-standard",
            h::ColorPickerWindow_Standard_colors,
            false,
            cx,
        ));
        // `RowSpacing="10"`: at 125% the colors start at 52.5, which Avalonia rounds to 52, and the panel's desired
        // height up to 53 (#1087).
        let rows = self.palette_rows.column(vec![radios.into_any_element(), swatches.into_any_element()], 10.0, false, sharex_ui::border::scale());
        tool_panel(p).w(px(370.0)).flex().flex_col().children(rows)
    }

    fn icon_button(&self, id: &'static str, key: &'static str, tip: &'static str, p: &Palette, on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::a11y::name(sharex_ui::controls::button_frame(id, p, false, false), tip)
            .w(px(38.0))
            .h(px(40.0))
            .px(px(8.0))
            .py(px(4.0))
            .flex()
            .items_center()
            .justify_center()
            .child(button_icon(key, 16.0, false, true, p))
            .button_tip(tip)
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| on_click(this, window, cx)))
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // `OnKeyDown`: Escape closes the window, unless a list or menu is open and takes it.
        if e.keystroke.key == "escape" && !self.mode_open && self.copy_menu.is_none() {
            cx.stop_propagation();
            add_recent_color(self.color, cx);
            window.remove_window();
        }
    }
}

/// A label over a box (`TextBlock FontWeight="Normal"`, centred), one text line high.
fn label(text: &'static str, l: &Layout) -> gpui::Div {
    div().w_full().h(px(l.label)).text_center().font_weight(FontWeight::NORMAL).child(text)
}

/// The two panels' rows as Avalonia lays them out at a scale (#1087), in logical pixels. Each panel is a `Grid` of `Auto`
/// rows in a `tool-panel`, and the two sit side by side in one row, so the shorter one is stretched to the taller one's
/// height and its `Grid` hands the difference to its rows a device pixel each ([`sharex_ui::layout_round::grid_tracks`]).
/// At 100% the right panel's rows are 62 (an 18px label, 4, a 40px box) and the left panel is 4px taller, so the first
/// four rows are 63 and the last 62, 72px apart with `RowSpacing="9"`.
#[derive(Debug, PartialEq)]
struct Layout {
    /// A label's height: one text line, rounded up to device pixels.
    label: f32,
    /// Between a label and its box (`Spacing="4"`, from the label's rounded end).
    field_gap: f32,
    /// The left panel's rows (the color area, the color mode) and the gap between them.
    left_rows: [f32; 2],
    left_gap: f32,
    /// The right panel's five rows and the gaps before rows 1 to 4.
    right_rows: [f32; 5],
    right_gaps: Vec<f32>,
}

impl Layout {
    fn new(label: f32, scale: f32) -> Self {
        use sharex_ui::layout_round::{grid_tracks, stack};
        let (field_gaps, field) = stack(&[label, 40.0], 4.0, scale);
        // `RowDefinitions="Auto,Auto" RowSpacing="10"`: the 300px area, the 40px color mode row.
        let left = [AREA_HEIGHT, 40.0];
        let (_, left_height) = stack(&left, 10.0, scale);
        // `RowSpacing="9"`: four rows of fields, then Current, Previous and Copy, each a label over 40px.
        let right = [field; 5];
        let (_, right_height) = stack(&right, 9.0, scale);
        let height = left_height.max(right_height);
        let left_rows = grid_tracks(&left, height - 10.0, scale);
        let right_rows = grid_tracks(&right, height - 4.0 * 9.0, scale);
        let (left_gaps, _) = stack(&left_rows, 10.0, scale);
        let (right_gaps, _) = stack(&right_rows, 9.0, scale);
        Self {
            label,
            field_gap: field_gaps[0],
            left_rows: [left_rows[0], left_rows[1]],
            left_gap: left_gaps[0],
            right_rows: [right_rows[0], right_rows[1], right_rows[2], right_rows[3], right_rows[4]],
            right_gaps,
        }
    }
}

impl Render for ColorPickerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        for image in self.stale.drain(..) {
            let _ = window.drop_image(image);
        }
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();

        let l = Layout::new(form::text_block_line_scaled(13.0), window.scale_factor());
        let left = tool_panel(&p)
            .w(px(370.0))
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(l.left_gap))
            .child(div().h(px(l.left_rows[0])).flex().items_center().child(self.area(cx)))
            .child(
                div()
                    .w_full()
                    .h(px(l.left_rows[1]))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(div().font_weight(FontWeight::NORMAL).child(tr(h::ColorPickerWindow_Color_mode)))
                    .child(self.mode_combo(&p, window, cx)),
            );

        let mut copy = div().relative().flex_1().min_w_0().flex().flex_col().justify_end().child(
            sharex_ui::a11y::name(sharex_ui::controls::button_frame("color-copy", &p, false, false), tr(h::ColorPickerWindow_Copy))
                .h(px(40.0))
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(button_icon(i::COPY, 16.0, false, true, &p))
                .child(div().font_weight(FontWeight::NORMAL).child(tr(h::ColorPickerWindow_Copy)))
                .child(icon(i::CHEVRON_DOWN, 11.0, p.text_secondary))
                .on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
                    if sharex_ui::dismiss::just_closed("color-picker-copy-menu", e) {
                        return;
                    }
                    this.open_copy_menu(window, cx);
                })),
        );
        if let Some(menu) = &self.copy_menu {
            // `Placement="BottomEdgeAlignedRight"`.
            copy = copy.child(div().absolute().top(px(l.right_rows[4] + 2.0)).right_0().child(sharex_ui::dismiss::popup(gpui::anchored().anchor(gpui::Anchor::TopRight).snap_to_window_with_margin(px(4.0)).child(menu.clone())).with_priority(3)));
        }

        let (r, g) = (&l.right_rows, &l.right_gaps);
        let right = tool_panel(&p)
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(self.fields_row(&[Field::Name, Field::Hex, Field::Decimal], r[0], &l, &p, cx))
            .child(self.fields_row(&[Field::Red, Field::Green, Field::Blue, Field::Alpha], r[1], &l, &p, cx).mt(px(g[0])))
            .child(self.fields_row(&[Field::Cyan, Field::Magenta, Field::Yellow, Field::Key], r[2], &l, &p, cx).mt(px(g[1])))
            .child(self.fields_row(&[Field::Hue, Field::Saturation, Field::Brightness], r[3], &l, &p, cx).mt(px(g[2])))
            .child(
                div()
                    .h(px(r[4]))
                    .mt(px(g[3]))
                    .flex()
                    .gap(px(8.0))
                    .child(self.preview("color-current", tr(h::ColorPickerWindow_Current), Some(self.color), &l, &p, cx))
                    .child(self.preview("color-previous", tr(h::ColorPickerWindow_Previous), self.has_previous.then_some(self.previous), &l, &p, cx))
                    .child(copy),
            );

        let buttons = div()
            .flex()
            .items_end()
            .gap(px(8.0))
            .child(self.icon_button("pick-screen", i::SCREEN_COLOR_PICKER, tr(h::ColorPickerWindow_Pick_from_screen), &p, |this, w, cx| this.pick_from_screen(w, cx), cx))
            .child(self.icon_button("pick-clipboard", i::CLIPBOARD_PASTE, tr(h::ColorPickerWindow_Pick_from_clipboard), &p, |this, w, cx| this.pick_from_clipboard(w, cx), cx));

        div()
            .id("color-picker")
            .track_focus(&self.focus)
            .map(sharex_ui::focus::tab_navigation)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(hsla(p.text_secondary))
            .bg(hsla(p.background_main))
            // The Copy menu is a `MenuFlyout`: a press outside it only closes it.
            .when(self.copy_menu.is_some(), |d| {
                let view = cx.entity().downgrade();
                d.child(sharex_ui::flyout::dismiss_layer(sharex_ui::dismiss::Kind::Popup, move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.copy_menu = None;
                        cx.notify();
                    });
                }))
            })
            .child(
                div()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(div().flex().gap(px(12.0)).child(left).child(right))
                    .child(div().flex().justify_between().items_end().child(self.palette_panel(&p, cx)).child(buttons))
                    .child(dialog::size_to_content()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_show_the_color_as_set_color_does() {
        let c = [255, 128, 0, 200];
        assert_eq!(field_text(Field::Hex, c), "#FF8000");
        assert_eq!(field_text(Field::Decimal, c), "16744448");
        assert_eq!(field_text(Field::Alpha, c), "200");
        assert_eq!(field_text(Field::Hue, c), "30");
        assert_eq!(field_text(Field::Magenta, c), "50");
        assert_eq!(field_text(Field::Name, c), "Dark orange");
    }

    #[test]
    fn number_boxes_clamp_and_skip_text() {
        assert_eq!(parse_number("300", 255), Some(255));
        assert_eq!(parse_number(" 12 ", 255), Some(12));
        assert_eq!(parse_number("-4", 100), Some(0));
        assert_eq!(parse_number("", 100), None);
        assert_eq!(parse_number("abc", 100), None);
    }

    #[test]
    fn the_hex_box_reads_rgb_or_rgba() {
        assert_eq!(parse_hex_box("#FF8000"), Some([255, 128, 0, 255]));
        assert_eq!(parse_hex_box("FF800080"), Some([255, 128, 0, 128]));
        assert_eq!(parse_hex_box("#FF80"), None);
    }

    #[test]
    fn edited_boxes_give_the_color() {
        let values = |f: Field| match f {
            Field::Red => 10,
            Field::Green => 20,
            Field::Blue => 30,
            Field::Alpha => 40,
            Field::Hue => 0,
            Field::Saturation => 100,
            Field::Brightness => 100,
            Field::Cyan | Field::Magenta | Field::Yellow => 0,
            Field::Key => 100,
            Field::Decimal => 0x010203,
            _ => 0,
        };
        assert_eq!(color_from_fields(Field::Green, values, ""), Some([10, 20, 30, 40]));
        assert_eq!(color_from_fields(Field::Hue, values, ""), Some([255, 0, 0, 40]));
        assert_eq!(color_from_fields(Field::Key, values, ""), Some([0, 0, 0, 40]));
        assert_eq!(color_from_fields(Field::Decimal, values, ""), Some([1, 2, 3, 255]));
        assert_eq!(color_from_fields(Field::Hex, values, "#0A141E"), Some([10, 20, 30, 255]));
        assert_eq!(color_from_fields(Field::Name, values, ""), None);
    }

    #[test]
    fn rows_are_where_avalonia_puts_them() {
        // The reference's right panel at 100%, 125% and 150% (UI Automation, #1087): the rows' tops from the first, in
        // device pixels, and their heights. The label line is Segoe UI 13's 17.29px, rounded up.
        let check = |scale: f32, tops: [f32; 5], rows: [f32; 5], label: f32| {
            let l = Layout::new(sharex_ui::layout_round::round_up(13.0 * 2724.0 / 2048.0, scale), scale);
            let dp = |v: f32| (v * scale * 1000.0).round() / 1000.0;
            assert_eq!(dp(l.label), label);
            assert_eq!(l.right_rows.map(dp), rows);
            let mut top = 0.0;
            let mut got = vec![0.0];
            for (row, gap) in l.right_rows.iter().zip(&l.right_gaps) {
                top += row + gap;
                got.push(dp(top));
            }
            assert_eq!(got, tops.to_vec());
        };
        check(1.0, [0.0, 72.0, 144.0, 216.0, 288.0], [63.0, 63.0, 63.0, 63.0, 62.0], 18.0);
        check(1.25, [0.0, 89.0, 178.0, 268.0, 357.0], [78.0; 5], 22.0);
        check(1.5, [0.0, 106.0, 213.0, 320.0, 426.0], [93.0; 5], 26.0);
        // The left panel keeps its 300 + 10 + 40 at every scale; at 125% the 12.5 gap rounds to 12 and the panel's
        // height up to 438.
        let l = Layout::new(22.0 / 1.25, 1.25);
        assert_eq!((l.left_gap * 1.25 * 1000.0).round() / 1000.0, 12.0);
    }

    #[test]
    fn copy_menu_texts() {
        let c = [255, 128, 0, 255];
        assert_eq!(copy_text(1, c), "255, 128, 0");
        assert_eq!(copy_text(2, c), "#FF8000");
        assert_eq!(copy_text(3, c), "30.1°, 100.0%, 100.0%");
        assert_eq!(copy_text(4, c), "0.0%, 49.8%, 100.0%, 0.0%");
        assert_eq!(copy_text(5, c), "16744448");
    }
}
