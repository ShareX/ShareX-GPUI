//! The Print window (`ShareX.HelpersLib/Presentation/Print/PrintWindow.axaml`, `PrintWindowIntegration`) and its
//! preview (`PrintPreviewWindow`).
//!
//! The Print window: a heading band with the printer tile, then a panel with the margin (a number box, 0 to 1000) and
//! the four placement options ("Allow image to enlarge" and "Center image position" only with "Auto scale image"),
//! and Preview, Print ("Print..." when the system's print dialog follows) and Cancel. 470 wide, sized to its content,
//! not resizable, centred on its visible owner as a modal dialog (`ShowDialog(owner)`, `CenterOwner`), or on the
//! screen without one (`CenterScreen`). Each change is stored at once (the reference edits the settings object itself).
//! Print closes the window and prints; Enter prints, Escape cancels.
//!
//! The preview: the page as it will print (on the default printer's sheet, or 8.5 x 11 inches without a printer) on a
//! dim gray background, under a row with the page arrows, the page number, Print and Close. 850 by 900, at least 400
//! by 300.

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use crate::print::{render_image_page, PrintSettings};
use crate::state::AppState;
use gpui::component::input::{Input, InputEvent, InputState};
use gpui::{
    canvas, div, prelude::FluentBuilder, Focusable, px, size, AnyWindowHandle, App, AppContext, Bounds, ClickEvent, Context, Corners, Entity, FocusHandle, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Render, RenderImage, ScrollEvent, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window,
};
use image::RgbaImage;
use sharex_icons::app as i;
use sharex_l10n::{helpers as h, tr};
use sharex_theme::{Palette, Rgba8};
use sharex_ui::controls::ButtonContent;
use sharex_ui::size_to_content::{fit_window, measure, Fit, Placement};
use sharex_ui::window_place::OwnerPlace;
use sharex_ui::{hsla, icon, Theme};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use sharex_ui::text_undo::SetText as _;

const MIN_MARGIN: i32 = 0;
const MAX_MARGIN: i32 = 1000;

/// A margin typed in the box: a whole number from 0 to 1000, or nothing (the last value stays).
pub fn parse_margin(text: &str) -> Option<i32> {
    let value = text.trim().parse::<f64>().ok()?;
    (value.is_finite() && (f64::from(MIN_MARGIN)..=f64::from(MAX_MARGIN)).contains(&value)).then_some(value as i32)
}

/// The window a Print window is the modal dialog of (`ShowDialog(owner)`), with what placing it over the owner needs.
struct Owner {
    /// The owner's rectangle and display ([`sharex_ui::window_place::owner_place`]).
    place: OwnerPlace,
    native: isize,
    platform: Option<crate::platform::Owner>,
}

/// Counts how many Print windows currently hold a given owner disabled, so two Print windows over the same owner
/// keep it disabled until the last one closes.
#[derive(Default)]
struct OwnerLocks(Vec<(isize, usize)>);

impl OwnerLocks {
    fn acquire(&mut self, native: isize, set_enabled: impl FnOnce(isize, bool)) {
        if native == 0 {
            return;
        }
        if let Some((_, count)) = self.0.iter_mut().find(|(h, _)| *h == native) {
            *count += 1;
        } else {
            self.0.push((native, 1));
            set_enabled(native, false);
        }
    }

    fn release(&mut self, native: isize, set_enabled: impl FnOnce(isize, bool)) {
        if native == 0 {
            return;
        }
        if let Some(pos) = self.0.iter().position(|(h, _)| *h == native) {
            self.0[pos].1 -= 1;
            if self.0[pos].1 == 0 {
                self.0.swap_remove(pos);
                set_enabled(native, true);
            }
        }
    }
}

thread_local! {
    static OWNER_LOCKS: RefCell<OwnerLocks> = RefCell::new(OwnerLocks::default());
}

/// Keeps the owner disabled while the Print window is open (`ShowDialog` disables its owner; elsewhere than Windows
/// the owner ignores input itself) and gives its input back once, whichever way the window closes: Cancel, Escape, the
/// caption's close button, Print, or the window going away.
pub(crate) struct OwnerLock {
    native: isize,
    held: Cell<bool>,
}

impl OwnerLock {
    fn new(native: isize) -> Rc<Self> {
        Rc::new(Self { native, held: Cell::new(false) })
    }

    /// Disables the owner, once the Print window is open.
    fn hold(&self) {
        if !self.held.replace(true) {
            OWNER_LOCKS.with(|locks| {
                locks.borrow_mut().acquire(self.native, |h, on| {
                    sharex_ui::native::set_window_enabled(h, on);
                });
            });
        }
    }

    /// The owner takes input again before the Print window goes, so Windows activates it. Returns whether this lock
    /// was held.
    fn release(&self) -> bool {
        let was_held = self.held.replace(false);
        if was_held {
            OWNER_LOCKS.with(|locks| {
                locks.borrow_mut().release(self.native, |h, on| {
                    sharex_ui::native::set_window_enabled(h, on);
                });
            });
        }
        was_held
    }
}

impl Drop for OwnerLock {
    fn drop(&mut self) {
        self.release();
    }
}

/// `CenterOwner` over a visible owner, else `CenterScreen` (`owner is { IsVisible: true }` in
/// `PrintWindowIntegration.ShowCore`).
fn placement(owner: Option<&OwnerPlace>) -> Placement {
    match owner {
        Some((rect, _)) => Placement::CenterOwner(*rect),
        None => Placement::CenterScreen,
    }
}

/// The owner as a Print window's owner: only while it is shown (a main window hidden in the tray, or closed, is none).
fn visible_owner(handle: AnyWindowHandle, cx: &mut App) -> Option<Owner> {
    handle
        .update(cx, |_, window, cx| {
            let native = crate::platform::native_handle(window);
            crate::sys::is_visible(native).then(|| Owner {
                place: sharex_ui::window_place::owner_place(window, cx),
                native,
                platform: crate::platform::owner(window),
            })
        })
        .ok()
        .flatten()
}

/// `PrintWindowIntegration.Show(image, settings, previewOnly, owner)`: the Print window for `image`; with
/// `preview_only` its Print button is off. With a visible `owner` it is the owner's modal dialog, centred on it
/// (`ShowDialog(owner)`, `CenterOwner`: the task's Print has the main window, [`crate::main_window::handle`];
/// Application settings' Image print settings has the Application settings window); without one it is centred on the
/// screen (`CenterScreen`). It opens after the current update, so that a caller inside the owner's own update (a
/// button's click) still gets it as the owner.
pub fn show(image: Arc<RgbaImage>, settings: PrintSettings, preview_only: bool, owner: Option<AnyWindowHandle>, cx: &mut App) {
    cx.defer(move |cx| {
        let owner = owner.and_then(|handle| visible_owner(handle, cx));
        open(image, settings, preview_only, owner, cx);
    });
}

fn open(image: Arc<RgbaImage>, settings: PrintSettings, preview_only: bool, owner: Option<Owner>, cx: &mut App) {
    let place = owner.as_ref().map(|o| o.place);
    let (owner_rect, display) = place.unwrap_or((None, None));
    // Tall enough for the content at 100% and 150%: the header (about 70), the panel (about 250) and the buttons (about
    // 54) come to about 374. 380 left a 6 px margin, too thin for any extra line. On Wayland a non-resizable window is
    // not resized later, so the buttons clipped (Linux, S1 bug 7); 400 leaves room.
    let bounds = sharex_ui::window_place::centered_on_owner(owner_rect, display, size(px(470.0), px(400.0)), cx);
    let placement = placement(place.as_ref());
    let title = SharedString::from(tr(h::PrintWindow_Title));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        is_resizable: false,
        display_id: display,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let lock = owner.as_ref().map(|o| OwnerLock::new(o.native));
    let (view_lock, closing_lock) = (lock.clone(), lock.clone());
    let platform_owner = owner.as_ref().and_then(|o| o.platform);
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        if let Some(platform_owner) = platform_owner {
            crate::platform::set_owner(window, platform_owner);
        }
        // The caption's close button too.
        window.on_window_should_close(cx, move |_, _| {
            if let Some(lock) = &closing_lock {
                lock.release();
            }
            true
        });
        window.activate_window();
        cx.new(|cx| PrintWindow::new(image, settings, preview_only, placement, view_lock, window, cx))
    });
    sharex_ui::when_open(opened, cx, move |opened, cx| match opened {
        // Not when the window closed again before this ran: its close released nothing, and the owner would stay
        // disabled.
        Ok(handle) => {
            if let Some(lock) = &lock
                && handle.update(cx, |_, _, _| ()).is_ok()
            {
                lock.hold();
            }
        }
        Err(e) => log::error!("opening the Print window failed: {e:#}"),
    });
}

pub struct PrintWindow {
    image: Arc<RgbaImage>,
    settings: PrintSettings,
    preview_only: bool,
    placement: Placement,
    /// Keeps the owner disabled while this window is open.
    owner_lock: Option<Rc<OwnerLock>>,
    /// The print dialog is open.
    printing: bool,
    margin: Entity<InputState>,
    focus: FocusHandle,
    fit: Rc<RefCell<Fit>>,
    height: Rc<Cell<f32>>,
    _subscription: Subscription,
}

impl PrintWindow {
    fn new(
        image: Arc<RgbaImage>,
        settings: PrintSettings,
        preview_only: bool,
        placement: Placement,
        owner_lock: Option<Rc<OwnerLock>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let margin = cx.new(|cx| InputState::new(window, cx).default_value(settings.margin.to_string()));
        sharex_ui::text_undo::number_box(&margin, cx);
        let subscription = cx.subscribe_in(&margin, window, |this: &mut Self, input, e: &InputEvent, window, cx| match e {
            // `OnMarginChanged`: a valid number takes effect as it is typed.
            InputEvent::Change => {
                if let Some(v) = parse_margin(&input.read(cx).value()) {
                    this.settings.margin = v;
                    this.store(cx);
                }
            }
            InputEvent::PressEnter { .. } | InputEvent::Blur => {
                let value = this.settings.margin.to_string();
                input.set_text_if_changed(value, window, cx);
            }
            _ => {}
        });
        Self { image, settings, preview_only, placement, owner_lock, printing: false, margin, focus: sharex_ui::focus::initial_focus(window, cx), fit: Rc::default(), height: Rc::default(), _subscription: subscription }
    }

    fn store(&self, cx: &mut App) {
        self.settings.store_options(&mut AppState::get_mut(cx).config);
    }

    fn step_margin(&mut self, delta: i32, window: &mut Window, cx: &mut Context<Self>) {
        let v = (self.settings.margin + delta).clamp(MIN_MARGIN, MAX_MARGIN);
        self.settings.margin = v;
        self.margin.set_text(v.to_string(), window, cx);
        self.store(cx);
        cx.notify();
    }

    /// `OnPrintClick`: the window takes no input while the print dialog it owns is open (`RunNativeDialog`), then
    /// closes.
    fn print(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.preview_only || self.printing {
            return;
        }
        self.printing = true;
        let (image, settings) = (self.image.clone(), self.settings.clone());
        let native = crate::platform::native_handle(window);
        sharex_ui::native::set_window_enabled(native, false);
        let handle = window.window_handle();
        let owner_lock = self.owner_lock.clone();
        cx.defer(move |cx| {
            crate::print::print_then(image, settings, (native != 0).then_some(native), move |cx| {
                sharex_ui::native::set_window_enabled(native, true);
                // The owner takes input again before this window goes.
                if let Some(lock) = &owner_lock {
                    lock.release();
                }
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            }, cx)
        });
    }

    /// Closes the window, the owner taking input again first.
    fn close(&self, window: &mut Window) {
        if let Some(lock) = &self.owner_lock {
            lock.release();
        }
        window.remove_window();
    }

    /// `OnPreviewClick`.
    fn preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        show_preview(self.image.clone(), self.settings.clone(), sharex_ui::window_place::owner_place(window, cx), cx);
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e.keystroke.key.as_str() {
            "enter" => {
                self.print(window, cx);
                cx.stop_propagation();
            }
            "escape" => {
                if !self.printing {
                    self.close(window);
                }
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn header(&self, p: &Palette, cx: &App) -> impl IntoElement {
        let scale = sharex_ui::border::scale();
        let (lines, gap, lines_height) = header_lines(Theme::get(cx).line_height, scale);
        div()
            .bg(hsla(p.background_toolbar))
            .px(px(round(18.0, scale)))
            .py(px(round(12.0, scale)))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(div().size(px(40.0)).flex_none().rounded(px(6.0)).bg(hsla(p.background_panel)).flex().items_center().justify_center().child(icon(i::PRINTER, 20.0, p.accent_icon)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h(px(lines_height))
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(19.0)).line_height(px(lines[0])).text_color(hsla(p.accent_text)).child(tr(h::PrintWindow_Heading)))
                    .child(div().mt(px(gap)).line_height(px(lines[1])).font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(tr(h::PrintWindow_Description))),
            )
    }

    /// The `NumericUpDown` (130 wide, the number centred; ShareX's `MinHeight="40"` wins over its `Height="34"`) with its two
    /// spinner buttons.
    fn margin_box(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let value = self.settings.margin;
        let step = |delta: i32| cx.listener(move |this, _: &ClickEvent, window, cx| this.step_margin(delta, window, cx));
        let (can_up, can_down) = (value < MAX_MARGIN, value > MIN_MARGIN);
        let focused = self.margin.read(cx).focus_handle(cx).contains_focused(window, cx);
        sharex_ui::fields::text_box(p)
            .w(px(130.0))
            .flex_none()
            .h(px(sharex_ui::layout_round::round_up(40.0, sharex_ui::border::scale())))
            .pr(px(0.0))
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                let delta = match e.keystroke.key.as_str() {
                    "up" => 1,
                    "down" => -1,
                    _ => return,
                };
                cx.stop_propagation();
                this.step_margin(delta, window, cx);
            }))
            .when(focused, |d| {
                d.on_scroll(cx.listener(|this, e: &ScrollEvent, window, cx| {
                    let dy = e.delta.pixel_delta(px(16.0)).y;
                    if dy != px(0.0) {
                        this.step_margin(if dy > px(0.0) { 1 } else { -1 }, window, cx);
                    }
                }))
            })
            .child(div().flex_1().min_w_0().mr(px(8.0)).child(sharex_ui::text_menu::input(sharex_ui::a11y::text_input(Input::new(&self.margin).appearance(false).px_0(), tr(h::PrintWindow_Margin)).text_center(), &self.margin)))
            .child(
                sharex_ui::text_menu::keeps_press(div().h_full().flex())
                    .child(sharex_ui::form::spin_button("print-margin-up", true, can_up, p, step(1)))
                    .child(sharex_ui::form::spin_button("print-margin-down", false, can_down, p, step(-1))),
            )
    }

    /// A `CheckBox.print-option` (Regular, margin 0,1), indented 24 for the options under "Auto scale image".
    #[allow(clippy::too_many_arguments)]
    fn option(&self, id: &'static str, label: &'static str, checked: bool, enabled: bool, indent: bool, p: &Palette, cx: &mut Context<Self>, set: fn(&mut PrintSettings, bool)) -> gpui::Stateful<gpui::Div> {
        let this = cx.entity().downgrade();
        sharex_ui::form::check_box(id, label, checked, enabled, p, move |on, _, cx| {
            let _ = this.update(cx, |v, cx| {
                set(&mut v.settings, on);
                v.store(cx);
                cx.notify();
            });
        })
        // Its 0,1 margin is in [`option_stack`]'s places.
        .my(px(0.0))
        .when(indent, |d| d.ml(px(24.0)))
    }
}

/// The header's two lines (`StackPanel Spacing="1"`): their heights, each a `TextBlock` line rounded up to whole device
/// pixels, the gap before the description (its origin from the unrounded sum, halves to even) and the stack's height,
/// rounded up as a whole (#1436).
fn header_lines(lh: f32, scale: f32) -> ([f32; 2], f32, f32) {
    let lines = [sharex_ui::size_to_content::text_block_line(19.0, lh), sharex_ui::size_to_content::text_block_line(13.0, lh)];
    let (gaps, height) = sharex_ui::layout_round::stack(&lines, 1.0, scale);
    (lines, gaps[0], height)
}

/// The header's height: its padding (12, to the nearest device pixel) around the taller of the 40px icon panel and
/// the lines.
fn header_height(lh: f32, scale: f32) -> f32 {
    2.0 * round(12.0, scale) + header_lines(lh, scale).2.max(sharex_ui::layout_round::round_up(40.0, scale))
}

/// The options panel's `StackPanel Spacing="6"`, as Avalonia lays it out (#1436): each child's desired height is its
/// content rounded up plus its margins rounded on their own (the margin row's 0,0,0,3, a check box's 0,1), each slot
/// starts at the unrounded sum of those and the spacings, and `ArrangeCore` rounds the slot's start plus the child's
/// unrounded top margin (halves to even). So at 150% the check boxes are 62, 60 and 62 device pixels apart, where flex
/// gaps of 9 with 1.5px margins gave 59 each, and at 125% the first starts 63 down. `children` are (content height,
/// top margin, bottom margin) in logical pixels. Returns each child's top in device pixels and the panel's height.
fn option_stack(children: &[(f32, f32, f32)], spacing: f32, scale: f32) -> (Vec<f32>, f32) {
    use sharex_ui::layout_round::round_up;
    let s = f64::from(scale);
    let device = |v: f32| (f64::from(v) * s).round();
    let (mut offset, mut tops) = (0.0_f64, Vec::with_capacity(children.len()));
    let mut last = 0.0;
    for (i, (content, top, bottom)) in children.iter().enumerate() {
        let size = device(round_up(*content, scale)) + device(round(*top, scale)) + device(round(*bottom, scale));
        if i > 0 {
            offset += last / s + f64::from(spacing);
        }
        tops.push(((offset * s + f64::from(*top) * s).round_ties_even()) as f32);
        last = size;
    }
    let raw = (offset + last / s) * s;
    let extent = if (raw - raw.round()).abs() < 1e-3 { raw.round() } else { raw.ceil() };
    (tops, extent as f32)
}

/// A margin, padding or spacing to the nearest device pixel (`layout_round::round`).
fn round(value: f32, scale: f32) -> f32 {
    sharex_ui::layout_round::round(value, scale)
}

/// A `Button.compact` of this window: 36 high, at least 92 wide, padding 14,5.
fn compact(id: &'static str, label: SharedString, content: ButtonContent, enabled: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    sharex_ui::a11y::name(sharex_ui::dialog::button_for(id, content, enabled, p), label.clone()).min_h(px(36.0)).h(px(36.0)).min_w(px(92.0)).px(px(14.0)).py(px(5.0)).child(label)
}

impl Render for PrintWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let s = self.settings.clone();
        let print_label: SharedString = if s.show_print_dialog { format!("{}...", tr(h::PrintForm_LoadSettings_Print)).into() } else { tr(h::PrintForm_LoadSettings_Print).into() };

        // As Avalonia rounds it at 125% and 150% (#1436): `NumericUpDown`'s `MinHeight="40"` over its `Height="34"`, the
        // panel's origin from the header's height plus 14 (halves to even) while both its margins come off its height
        // rounded on their own, the border and paddings to the nearest device pixel, the options at [`option_stack`]'s
        // places and the buttons' 18 bottom margin to the nearest device pixel: 470 high at 125% and 570 at 150%.
        let scale = window.scale_factor();
        let number = sharex_ui::layout_round::round_up(40.0, scale);
        let check = sharex_ui::layout_round::round_up(32.0, scale);
        let (tops, extent) = option_stack(&[(number, 0.0, 3.0), (check, 1.0, 1.0), (check, 1.0, 1.0), (check, 1.0, 1.0), (check, 1.0, 1.0)], 6.0, scale);
        let heights = [number, check, check, check, check];
        // Each child's top from where the one before it ends, and what the panel's height leaves after the last.
        let gap = |i: usize| (tops[i] - if i == 0 { 0.0 } else { tops[i - 1] + heights[i - 1] * scale }) / scale;
        let trailing = (extent - tops[4] - check * scale) / scale;
        let margin_row = div()
            .mt(px(gap(0)))
            .h(px(number))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(div().font_weight(FontWeight::NORMAL).child(tr(h::PrintWindow_Margin)))
            .child(self.margin_box(&p, window, cx))
            .child(div().font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(tr(h::PrintWindow_Pixels)));
        let header_h = header_height(theme.line_height, scale);
        let panel_top = sharex_ui::layout_round::margin_at(header_h, 14.0, scale);
        let panel = div()
            .mx(px(round(18.0, scale)))
            .mt(px(panel_top))
            .mb(px(round(12.0, scale) + round(14.0, scale) - panel_top))
            .px(px(round(14.0, scale)))
            .py(px(round(12.0, scale)))
            .bg(hsla(p.background_panel))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(6.0))
            .flex()
            .flex_col()
            .pb(px(round(12.0, scale) + trailing))
            .child(margin_row)
            .child(self.option("print-auto-rotate", tr(h::PrintWindow_Auto_rotate_image), s.auto_rotate_image, true, false, &p, cx, |s, v| s.auto_rotate_image = v).mt(px(gap(1))))
            .child(self.option("print-auto-scale", tr(h::PrintWindow_Auto_scale_image), s.auto_scale_image, true, false, &p, cx, |s, v| s.auto_scale_image = v).mt(px(gap(2))))
            // `UpdateScaleDependentOptions`.
            .child(self.option("print-enlarge", tr(h::PrintWindow_Allow_image_to_enlarge), s.allow_enlarge_image, s.auto_scale_image, true, &p, cx, |s, v| s.allow_enlarge_image = v).mt(px(gap(3))))
            .child(self.option("print-center", tr(h::PrintWindow_Center_image_position), s.center_image, s.auto_scale_image, true, &p, cx, |s, v| s.center_image = v).mt(px(gap(4))));
        let buttons = div()
            .mx(px(round(18.0, scale)))
            .mb(px(round(18.0, scale)))
            .flex()
            .gap(px(7.0))
            .child(compact("print-preview", tr(h::PrintWindow_Preview).into(), ButtonContent::Text, true, &p).on_click(cx.listener(|this, _, window, cx| this.preview(window, cx))))
            .child(div().flex_1())
            .child(compact("print-print", print_label, ButtonContent::Primary, !self.preview_only, &p).when(!self.preview_only, |d| d.on_click(cx.listener(|this, _, window, cx| this.print(window, cx)))))
            .child(compact("print-cancel", tr(h::MyMessageBox_MyMessageBox_Cancel).into(), ButtonContent::Text, true, &p).on_click(cx.listener(|this, _, window, _| this.close(window))));

        let height = self.height.clone();
        let placement = self.placement;
        let fit = self.fit.clone();
        div()
            .id("print-window")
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
                    .relative()
                    .flex()
                    .flex_col()
                    .child(measure(self.height.clone()))
                    .child(self.header(&p, cx))
                    .child(panel)
                    .child(buttons)
                    .child(
                        canvas(
                            move |_, window, _| {
                                let h = height.get();
                                let fit = fit.clone();
                                if h > 0.0 && fit.borrow().needs(h, window) {
                                    window.on_next_frame(move |window, cx| fit_window(&fit, h, placement, window, cx));
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    ),
            )
    }
}

/// `PrintHelper.ShowPreview`: the page on the default printer's sheet.
pub fn show_preview(image: Arc<RgbaImage>, settings: PrintSettings, owner: sharex_ui::window_place::OwnerPlace, cx: &mut App) {
    let work = sharex_ui::large_stack::spawn_opt("print-preview", {
        let (image, settings) = (image.clone(), settings.clone());
        move || {
            let page = crate::sys::print::default_page_size().unwrap_or((850, 1100));
            let rendered = render_image_page(&image, page, &settings);
            let size = rendered.dimensions();
            Some((sharex_ui::to_render_image(rendered), size))
        }
    });
    cx.spawn(async move |cx| {
        if let Some((page, page_size)) = work.await {
            cx.update(|cx| open_preview(image, settings, page, page_size, owner, cx));
        }
    })
    .detach();
}

fn open_preview(image: Arc<RgbaImage>, settings: PrintSettings, page: Arc<RenderImage>, page_size: (u32, u32), owner: sharex_ui::window_place::OwnerPlace, cx: &mut App) {
    // `CenterOwner` over the Print window, the active window when Preview is clicked (`DesktopServices.GetWindow`).
    let bounds = sharex_ui::window_place::centered_on_owner(owner.0, owner.1, size(px(850.0), px(900.0)), cx);
    let title = SharedString::from(tr(h::PrintWindow_Preview).trim_end_matches('.').to_string());
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(size(px(400.0), px(300.0))),
        display_id: owner.1,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|_| PrintPreview { image, settings, page, size: page_size })
    });
    sharex_ui::open_detached(opened, "print preview", cx);
}

pub struct PrintPreview {
    image: Arc<RgbaImage>,
    settings: PrintSettings,
    page: Arc<RenderImage>,
    size: (u32, u32),
}

impl Render for PrintPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let button = |id: &'static str, label: SharedString, enabled: bool| {
            sharex_ui::a11y::name(sharex_ui::dialog::button_for(id, ButtonContent::Text, enabled, &p), label.clone()).min_h(px(32.0)).h(px(32.0)).px(px(11.0)).child(label)
        };
        let page = self.page.clone();
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        // A single image page: the arrows are off (`HasMore` is false).
        let row = div()
            .m(px(8.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(button("preview-previous", "←".into(), false))
            .child(div().font_weight(FontWeight::NORMAL).child("1"))
            .child(button("preview-next", "→".into(), false))
            .child(button("preview-print", tr(h::PrintForm_LoadSettings_Print).into(), true).on_click(cx.listener(|this, _, window, cx| {
                let (image, settings) = (this.image.clone(), this.settings.clone());
                window.remove_window();
                cx.defer(move |cx| crate::print::print(image, settings, cx));
            })))
            .child(button("preview-close", tr(h::OutputBoxWindow_Close).into(), true).on_click(|_, window, _| window.remove_window()));
        let surface = canvas(
            |_, _, _| (),
            move |bounds: Bounds<Pixels>, _, window: &mut Window, _: &mut App| {
                let target = crate::after_upload_window::uniform(bounds, w, h);
                let _ = window.paint_image(target, target, Corners::default(), page, 0, false);
            },
        )
        .size_full();
        div()
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .flex()
            .flex_col()
            .child(row)
            // `Border Background="DimGray" Padding="12"`.
            .child(div().flex_1().min_h_0().bg(hsla(Rgba8::rgb(0x696969))).p(px(12.0)).child(surface))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_options_sit_where_avalonia_rounds_them() {
        use sharex_ui::layout_round::round_up;
        let at = |scale: f32| {
            let (number, check) = (round_up(40.0, scale), round_up(32.0, scale));
            option_stack(&[(number, 0.0, 3.0), (check, 1.0, 1.0), (check, 1.0, 1.0), (check, 1.0, 1.0), (check, 1.0, 1.0)], 6.0, scale)
        };
        // Measured on the reference (#1436): the check boxes' tops under the panel's padding, and its content height.
        assert_eq!(at(1.0), (vec![0.0, 50.0, 90.0, 130.0, 170.0], 203.0));
        assert_eq!(at(1.25), (vec![0.0, 63.0, 112.0, 162.0, 211.0], 252.0));
        assert_eq!(at(1.5), (vec![0.0, 74.0, 136.0, 196.0, 258.0], 308.0));
    }

    #[test]
    fn a_visible_owner_centres_it_and_no_owner_centres_on_the_screen() {
        let owner: OwnerPlace = (Some((100, 50, 800, 600)), None);
        assert!(matches!(placement(Some(&owner)), Placement::CenterOwner(Some((100, 50, 800, 600)))));
        // An owner whose rectangle isn't known (Linux, macOS) is still the owner.
        assert!(matches!(placement(Some(&(None, None))), Placement::CenterOwner(None)));
        assert!(matches!(placement(None), Placement::CenterScreen));
    }

    #[test]
    fn the_owner_is_released_once_however_the_window_closes() {
        let lock = OwnerLock::new(0);
        // Not held until the window is open: a failed open leaves the owner alone.
        assert!(!lock.release());
        lock.hold();
        lock.hold();
        assert!(lock.release());
        // Cancel, then the window going away.
        assert!(!lock.release());
        lock.hold();
        let closing = lock.clone();
        drop(lock);
        assert!(closing.release());
    }

    #[test]
    fn stacked_print_windows_keep_their_shared_owner_disabled_until_the_last_closes() {
        let mut locks = OwnerLocks::default();
        let mut events = Vec::new();
        // Zero handle is a no-op.
        locks.acquire(0, |h, on| events.push((h, on)));
        locks.release(0, |h, on| events.push((h, on)));
        assert!(events.is_empty());

        // First dialog disables the owner; second keeps it disabled; another owner is independent.
        locks.acquire(100, |h, on| events.push((h, on)));
        locks.acquire(100, |h, on| events.push((h, on)));
        locks.acquire(200, |h, on| events.push((h, on)));
        assert_eq!(events, vec![(100, false), (200, false)]);

        // First dialog closes: owner 100 stays disabled until the second closes.
        locks.release(100, |h, on| events.push((h, on)));
        assert_eq!(events, vec![(100, false), (200, false)]);

        locks.release(200, |h, on| events.push((h, on)));
        locks.release(100, |h, on| events.push((h, on)));
        assert_eq!(events, vec![(100, false), (200, false), (200, true), (100, true)]);

        // Extra release is a no-op.
        locks.release(100, |h, on| events.push((h, on)));
        assert_eq!(events.len(), 4);
    }

    #[test]
    fn the_margin_box_takes_whole_numbers_from_0_to_1000() {
        assert_eq!(parse_margin("12"), Some(12));
        assert_eq!(parse_margin(" 0 "), Some(0));
        assert_eq!(parse_margin("1000"), Some(1000));
        assert_eq!(parse_margin("1001"), None);
        assert_eq!(parse_margin("-1"), None);
        assert_eq!(parse_margin("abc"), None);
        assert_eq!(parse_margin("7.9"), Some(7));
    }
}
