//! Avalonia 12.1.6's `DatePicker` with Fluent's template: a button showing the day, month and year, which opens a
//! flyout (`DatePickerPresenter`) with a column for each, a highlight band over the selected row, and accept and
//! dismiss buttons. The flyout edits a copy of the date; only accepting it changes the picker.
//!
//! - The parts are in the order of the region's short date pattern (`DatePicker.SetGrid`), with Fluent's star widths
//!   78, 138 and 78.
//! - Closed: the picker is one tab stop. Enter or Space opens the flyout, which takes the keyboard on its first column.
//! - Open: Up and Down move the focused column one row, PageUp and PageDown four; the day and month columns wrap and
//!   the year column (1 to 9999) stops at its ends. Home and End do nothing. Tab and Shift+Tab cycle through the
//!   columns and the two buttons. Enter accepts (or dismisses, on the dismiss button), Space presses a focused button,
//!   Esc dismisses and gives the keyboard back to the picker.
//! - The mouse wheel over a column moves it a row per step; clicking a row selects it; hovering a column shows its
//!   up and down buttons. Clicking outside the flyout closes it without a change.
//!
//! Fluent's focus rectangle marks the focused picker, column or button only after the keyboard moved the focus there
//! (`:focus-visible`).
//!
//! Screen readers see the open flyout as a node holding the focus, with a `ListBox` per column whose options are the
//! values drawn, each knowing its place among all the column's values; the band's row is selected, and in the column
//! with the keyboard it claims the focus, so stepping the column reads the new value.

use crate::border::ScaledBorder;
use crate::fonts::TextFont as _;
use crate::{combo, hsla, vector::{svg_hex, vector}};
use gpui::{
    div, prelude::FluentBuilder, px, App, ElementId, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, ScrollDelta, ScrollEvent, SharedString, StatefulInteractiveElement, Styled, Window,
};
use sharex_theme::{approach, Palette, Rgba8};
use std::rc::Rc;

/// The years the picker offers (`DatePicker.MinYear` and `MaxYear` default to `DateTimeOffset.MinValue` and
/// `MaxValue`).
pub const MIN_YEAR: i32 = 1;
pub const MAX_YEAR: i32 = 9999;

/// `DatePickerThemeMinWidth`; the picker is left-aligned, so it is that wide.
const WIDTH: f32 = 296.0;
/// The closed picker's height in ShareX (measured).
const HEIGHT: f32 = 40.0;
/// `DatePickerPresenter.MaxHeight`.
const FLYOUT_HEIGHT: f32 = 398.0;
/// `DatePickerFlyoutPresenterItemHeight` and `HighlightHeight`.
const ITEM_HEIGHT: f32 = 40.0;
/// `DatePickerFlyoutPresenterAcceptDismissHostGridHeight`.
const BUTTONS_HEIGHT: f32 = 41.0;
/// The columns' height: the flyout less its 1px border and the button row.
const COLUMNS_HEIGHT: f32 = FLYOUT_HEIGHT - 2.0 - BUTTONS_HEIGHT;
/// The band's top in the columns: centred, (355 - 40) / 2 = 157.5, which Avalonia's layout rounds to 158 (measured).
const BAND_TOP: f32 = 158.0;
/// Rows drawn above and below the selected one; the outermost are cut by the flyout's edges.
const ROWS: i32 = 4;
/// The flyout's top relative to the picker's: `GetOffsetForPopup` + 5 below the picker (measured 154px above it).
const FLYOUT_TOP: f32 = -154.0;
/// `FluentDateTimePickerUpButton` and `DownButton`.
const SPIN_HEIGHT: f32 = 22.0;
/// `OverlayCornerRadius`.
const FLYOUT_RADIUS: f32 = 5.0;

/// A calendar date. The picker keeps it valid: the month is 1 to 12 and the day fits the month.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ymd {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl Ymd {
    /// The date, with each part clamped into range.
    pub fn new(year: i32, month: u32, day: u32) -> Self {
        let year = year.clamp(MIN_YEAR, MAX_YEAR);
        let month = month.clamp(1, 12);
        Self { year, month, day: day.clamp(1, days_in_month(year, month)) }
    }

    fn get(self, field: Field) -> i32 {
        match field {
            Field::Day => self.day as i32,
            Field::Month => self.month as i32,
            Field::Year => self.year,
        }
    }

    /// The date with `field` set to `value`. A new month or year keeps the day if it fits and otherwise takes the
    /// month's last day (`DatePickerPresenter.OnMonthChanged` and `OnYearChanged`).
    fn with(self, field: Field, value: i32) -> Self {
        match field {
            Field::Day => Self::new(self.year, self.month, value.max(1) as u32),
            Field::Month => Self::new(self.year, value.clamp(1, 12) as u32, self.day),
            Field::Year => Self::new(value, self.month, self.day),
        }
    }

    /// The date with `field` moved `rows` rows: the day and month wrap around, the year stops at its ends
    /// (`DateTimePickerPanel.ShouldLoop`).
    fn step(self, field: Field, rows: i32) -> Self {
        let (min, max) = range(field, self);
        let value = self.get(field);
        let value = if field.wraps() { min + (value - min + rows).rem_euclid(max - min + 1) } else { (value + rows).clamp(min, max) };
        self.with(field, value)
    }
}

/// A part of the date.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Day,
    Month,
    Year,
}

impl Field {
    fn wraps(self) -> bool {
        self != Field::Year
    }
}

/// The values a column offers for `date`.
fn range(field: Field, date: Ymd) -> (i32, i32) {
    match field {
        Field::Day => (1, days_in_month(date.year, date.month) as i32),
        Field::Month => (1, 12),
        Field::Year => (MIN_YEAR, MAX_YEAR),
    }
}

/// The number of days in `month` of `year` (Gregorian).
pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// The parts in the order of a short date pattern (`DatePicker.SetGrid`): by where the first `m`, `y` and `d` are,
/// ignoring case. A pattern without one of them puts it last.
pub fn field_order(pattern: &str) -> [Field; 3] {
    let lower = pattern.to_ascii_lowercase();
    let mut fields = [(Field::Month, lower.find('m')), (Field::Year, lower.find('y')), (Field::Day, lower.find('d'))];
    fields.sort_by_key(|(_, at)| at.unwrap_or(usize::MAX));
    fields.map(|(f, _)| f)
}

/// The widths of the three parts inside the picker's border and two 1px spacers: Fluent's stars 78, 138 (the month)
/// and 78 shared out, with the pixels left over by rounding down given to the largest remainders, the earliest part
/// first, which gives the measured 78, 137 and 77 for day, month and year.
fn part_widths(order: [Field; 3]) -> [f32; 3] {
    let space = WIDTH - 2.0 - 2.0;
    let stars = order.map(|f| if f == Field::Month { 138.0 } else { 78.0 });
    let total: f32 = stars.iter().sum();
    let exact = stars.map(|s| s * space / total);
    let mut widths = exact.map(f32::floor);
    let mut left = (space - widths.iter().sum::<f32>()).round() as usize;
    let mut by_remainder = [0, 1, 2];
    by_remainder.sort_by(|&a, &b| (exact[b] - widths[b]).total_cmp(&(exact[a] - widths[a])).then(a.cmp(&b)));
    for i in by_remainder {
        if left == 0 {
            break;
        }
        widths[i] += 1.0;
        left -= 1;
    }
    widths
}

/// What has the keyboard in the open flyout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Column(usize),
    Accept,
    Dismiss,
}

/// The flyout's tab order (`SetTabOrder`), which cycles (`KeyboardNavigationMode.Cycle`).
const CYCLE: [Target; 5] = [Target::Column(0), Target::Column(1), Target::Column(2), Target::Accept, Target::Dismiss];

impl Target {
    fn next(self, back: bool) -> Self {
        let i = CYCLE.iter().position(|&t| t == self).unwrap_or(0);
        CYCLE[if back { (i + CYCLE.len() - 1) % CYCLE.len() } else { (i + 1) % CYCLE.len() }]
    }
}

/// What a key does in the open flyout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FlyoutAction {
    /// Move a column this many rows.
    Step(usize, i32),
    /// Move the keyboard to another part, with the focus rectangle.
    Focus(Target),
    Accept,
    Dismiss,
}

/// What `key` does in the flyout while `target` has the keyboard. `None` means nothing.
fn flyout_key(key: &str, shift: bool, target: Target) -> Option<FlyoutAction> {
    match (key, target) {
        ("escape", _) => Some(FlyoutAction::Dismiss),
        ("tab", _) => Some(FlyoutAction::Focus(target.next(shift))),
        // A focused button takes Enter as a click before the presenter's own Enter, which accepts.
        ("enter" | "space", Target::Dismiss) => Some(FlyoutAction::Dismiss),
        ("enter", _) | ("space", Target::Accept) => Some(FlyoutAction::Accept),
        // `DateTimePickerPanel.OnKeyDown`.
        ("up", Target::Column(c)) => Some(FlyoutAction::Step(c, -1)),
        ("down", Target::Column(c)) => Some(FlyoutAction::Step(c, 1)),
        ("pageup", Target::Column(c)) => Some(FlyoutAction::Step(c, -4)),
        ("pagedown", Target::Column(c)) => Some(FlyoutAction::Step(c, 4)),
        _ => None,
    }
}

/// Turns wheel deltas into rows. A line step (a mouse wheel notch, however many lines the system scrolls per
/// notch) moves one row, as Avalonia's logical scrolling moves one `ScrollSize` per notch; pixel steps (touchpads)
/// add up to a row per item height. `pending` keeps the part of a row not moved yet. Rows go down for a negative
/// delta.
fn wheel_rows(pending: &mut f32, delta: ScrollDelta) -> i32 {
    match delta {
        ScrollDelta::Lines(d) | ScrollDelta::Pages(d) => {
            *pending = 0.0;
            if d.y < 0.0 {
                1
            } else if d.y > 0.0 {
                -1
            } else {
                0
            }
        }
        ScrollDelta::Pixels(d) => {
            *pending -= f32::from(d.y) / ITEM_HEIGHT;
            let rows = pending.trunc();
            *pending -= rows;
            rows as i32
        }
    }
}

/// The flyout's state while it is open, kept across frames.
#[derive(Clone, Debug)]
struct Flyout {
    /// The date being edited (`_syncDate`).
    draft: Ymd,
    target: Target,
    /// The keyboard moved the focus in the flyout, so the focus rectangle shows.
    ring: bool,
    wheel: [f32; 3],
}

/// The keyboard state of one date picker, kept by [`state`].
pub struct DatePickerState {
    focus: FocusHandle,
    flyout_focus: FocusHandle,
    flyout: Option<Flyout>,
    /// The picker's focus came from a click or from the flyout, so it has no focus rectangle.
    quiet: bool,
}

fn state(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> Entity<DatePickerState> {
    window.use_keyed_state(id, cx, |_, cx| DatePickerState {
        focus: cx.focus_handle().tab_stop(true),
        flyout_focus: cx.focus_handle(),
        flyout: None,
        quiet: false,
    })
}

/// The key context of the open flyout, whose Tab bindings are deeper than the window `Root`'s.
const CONTEXT: &str = "ShareXDatePicker";

struct Bound;
impl gpui::Global for Bound {}

/// Binds Tab and Shift+Tab in the open flyout, once.
pub fn init(cx: &mut App) {
    if cx.has_global::<Bound>() {
        return;
    }
    cx.bind_keys([
        gpui::KeyBinding::new("tab", combo::FocusNextControl, Some(CONTEXT)),
        gpui::KeyBinding::new("shift-tab", combo::FocusPreviousControl, Some(CONTEXT)),
    ]);
    cx.set_global(Bound);
}

/// Opens (`true`) or closes the flyout.
pub type OnOpen = Rc<dyn Fn(bool, &mut Window, &mut App)>;
/// Takes the accepted date.
pub type OnDate = Rc<dyn Fn(Ymd, &mut Window, &mut App)>;

/// What a date picker's call site knows and does.
pub struct DatePicker {
    pub date: Ymd,
    pub open: bool,
    /// The parts' order, from [`field_order`].
    pub order: [Field; 3],
    /// The month names, January first (`MonthFormat` `MMMM`).
    pub month_names: Rc<[SharedString; 12]>,
    pub set_open: OnOpen,
    /// Takes the date when the flyout is accepted.
    pub on_accept: OnDate,
}

/// What screen readers read for the closed picker: Avalonia's `PART_FlyoutButton` is a `Button` named after its first
/// part's text alone ("26"); this one is named after the whole date it shows, in its order.
fn button_name(order: [Field; 3], date: Ymd, month_names: &[SharedString; 12]) -> String {
    let part = |f: Field| match f {
        Field::Day => date.day.to_string(),
        Field::Month => month_names[date.month as usize - 1].to_string(),
        Field::Year => format!("{:04}", date.year),
    };
    order.into_iter().map(part).collect::<Vec<_>>().join(" ")
}

/// The date picker `id`: the closed button, and the flyout over it while `picker.open`. The call site closes the
/// flyout for a click outside it (with a dismiss layer), which changes nothing.
pub fn date_picker(id: impl Into<ElementId>, picker: DatePicker, p: &Palette, window: &mut Window, cx: &mut App) -> gpui::AnyElement {
    let id = id.into();
    let state = state(id.clone(), window, cx);
    let picker = Rc::new(picker);
    sync(&state, &picker, window, cx);
    let s = state.read(cx);
    let focused = s.focus.is_focused(window);
    if !focused && s.quiet {
        state.update(cx, |s, _| s.quiet = false);
    }
    let s = state.read(cx);
    let ring = focused && !s.quiet && !picker.open;
    let focus = s.focus.clone();
    let ring = ring && crate::focus::keyboard_focused(&focus, window, cx);
    let widths = part_widths(picker.order);
    let text = |f: Field| -> SharedString {
        match f {
            Field::Day => picker.date.day.to_string().into(),
            Field::Month => picker.month_names[picker.date.month as usize - 1].clone(),
            Field::Year => format!("{:04}", picker.date.year).into(),
        }
    };
    let hover_bg = hsla(p.control_background_hover);
    let hover_border = hsla(p.border);
    let spacer = hsla(spacer_color(p));
    let mut button = crate::a11y::button(div().id(id), button_name(picker.order, picker.date, &picker.month_names))
        .track_focus(&focus)
        .child(crate::focus::reveal(&focus))
        .relative()
        .flex()
        .w(px(WIDTH))
        .h(px(HEIGHT))
        .rounded(px(4.0))
        .scaled_border(1.0)
        .border_color(hsla(base(p, 0x99)))
        .bg(hsla(alt(p, 0x66)))
        .when(!picker.open, |d| d.hover(move |st| st.bg(hover_bg).border_color(hover_border)))
        .cursor_pointer()
        .font_weight(gpui::FontWeight::NORMAL)
        .text_color(hsla(p.text));
    for (i, f) in picker.order.into_iter().enumerate() {
        if i > 0 {
            button = button.child(div().w(px(1.0)).h_full().bg(spacer));
        }
        button = button.child(
            div()
                .w(px(widths[i]))
                .h_full()
                .flex()
                .items_center()
                .when(f == Field::Month, |d| d.pl(px(9.0)))
                .when(f != Field::Month, |d| d.justify_center())
                .child(text(f)),
        );
    }
    let (on_click, on_mouse, on_key) = (picker.clone(), state.clone(), picker.clone());
    let button = button
        .when(ring, |d| d.child(combo::focus_ring(p)))
        .on_any_mouse_down(move |_, _, cx| {
            on_mouse.update(cx, |s, cx| {
                if !s.quiet {
                    s.quiet = true;
                    cx.notify();
                }
            })
        })
        .on_click(move |_, window, cx| (on_click.set_open)(!on_click.open, window, cx))
        .on_key_down(move |e: &KeyDownEvent, window, cx| {
            let picker = &on_key;
            let m = e.keystroke.modifiers;
            // The flyout button is a `Button`: Enter and Space click it.
            if !picker.open && !m.control && !m.alt && !m.platform && matches!(e.keystroke.key.as_str(), "enter" | "space") {
                (picker.set_open)(true, window, cx);
                cx.stop_propagation();
            }
        });
    div()
        .relative()
        .child(button)
        .when(picker.open, |d| d.child(flyout(&state, &picker, widths, p, window, cx)))
        .into_any_element()
}

/// Follows the call site's open state: opening starts a flyout on the picker's date with the keyboard on its first
/// column (`OnFlyoutButtonClicked`, `SetInitialFocus`); closing it any other way than with Esc or the dismiss button,
/// which give the picker the keyboard, leaves nothing focused, as Avalonia does when the focused flyout goes.
fn sync(state: &Entity<DatePickerState>, picker: &DatePicker, window: &mut Window, cx: &mut App) {
    let (opened, flyout_focus) = state.update(cx, |s, _| {
        let was_open = s.flyout.is_some();
        if picker.open && !was_open {
            // Avalonia keeps a dismissed flyout's draft when the picker's date did not change in between (spec gap
            // #298); this starts from the picker's date every time.
            s.flyout = Some(Flyout { draft: picker.date, target: Target::Column(0), ring: false, wheel: [0.0; 3] });
        } else if !picker.open && was_open {
            s.flyout = None;
        }
        (picker.open && !was_open, s.flyout_focus.clone())
    });
    if opened {
        window.focus(&flyout_focus, cx);
    } else if !picker.open && flyout_focus.is_focused(window) {
        window.blur(cx);
    }
}

/// Fluent's base color (white in the dark theme, black in the light one) at `alpha`: `SystemControlForegroundBaseMedium`
/// (0x99) is the picker's border (`DatePickerButtonBorderBrush`, measured #A5A5A5) and `BaseLow` (0x33) its spacers.
fn base(p: &Palette, alpha: u8) -> Rgba8 {
    let v = if p.is_dark() { 0xFF } else { 0x00 };
    Rgba8 { r: v, g: v, b: v, a: alpha }
}

/// Fluent's alt color (black in the dark theme, white in the light one) at `alpha`: `SystemControlBackgroundAltMediumLow`
/// (0x66) is the picker's background (`DatePickerButtonBackground`, measured #171717 over the panel's #272727). Under
/// the pointer ShareX's button style gives it the control hover background and border instead.
fn alt(p: &Palette, alpha: u8) -> Rgba8 {
    let v = if p.is_dark() { 0x00 } else { 0xFF };
    Rgba8 { r: v, g: v, b: v, a: alpha }
}

/// `DatePickerSpacerFill` and `DatePickerFlyoutPresenterSpacerFill`, `SystemControlForegroundBaseLowBrush` (measured
/// #454545 over the picker and #555555 over the flyout).
fn spacer_color(p: &Palette) -> Rgba8 {
    base(p, 0x33)
}

/// `SystemControlHighlightListAccentLowBrush`, which ShareX sets to the accent at 60% over the background
/// (`ThemeManager`); measured #1677AA over the flyout's #2B2B2B with the accent #09AAFF.
fn band_color(p: &Palette) -> Rgba8 {
    approach(p.background_menu, p.accent_start, 0.6)
}

/// `SystemControlTransientBorderBrush`: black at 36% in the dark theme and 14% in the light one.
pub(crate) fn flyout_border(p: &Palette) -> Rgba8 {
    Rgba8 { r: 0, g: 0, b: 0, a: if p.is_dark() { 0x5C } else { 0x24 } }
}

fn flyout(state: &Entity<DatePickerState>, picker: &Rc<DatePicker>, widths: [f32; 3], p: &Palette, window: &mut Window, cx: &mut App) -> gpui::AnyElement {
    let s = state.read(cx);
    let Some(f) = s.flyout.clone() else { return div().into_any_element() };
    let flyout_focused = s.flyout_focus.is_focused(window);
    let ring_on = |t: Target| f.ring && f.target == t && flyout_focused;
    let spacer = hsla(spacer_color(p));
    let mut columns = div()
        .relative()
        .flex()
        .h(px(COLUMNS_HEIGHT))
        .child(div().absolute().left_0().right_0().top(px(BAND_TOP)).h(px(ITEM_HEIGHT)).bg(hsla(band_color(p))));
    for (c, field) in picker.order.into_iter().enumerate() {
        if c > 0 {
            columns = columns.child(div().relative().w(px(1.0)).h_full().bg(spacer));
        }
        columns = columns.child(column(state, picker, &f, c, field, widths[c], ring_on(Target::Column(c)), f.target == Target::Column(c), p));
    }
    let buttons = div()
        .flex()
        .h(px(BUTTONS_HEIGHT))
        .child(flyout_button(state, picker, Target::Accept, ring_on(Target::Accept), p))
        .child(flyout_button(state, picker, Target::Dismiss, ring_on(Target::Dismiss), p));
    let on_key = (state.clone(), picker.clone());
    let on_next = (state.clone(), picker.clone());
    let on_prev = (state.clone(), picker.clone());
    let body = crate::a11y::focus_container(div().id("date-flyout"))
        .track_focus(&s.flyout_focus)
        .key_context(CONTEXT)
        .occlude()
        .w(px(WIDTH))
        .h(px(FLYOUT_HEIGHT))
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(px(FLYOUT_RADIUS))
        .scaled_border(1.0)
        .border_color(hsla(flyout_border(p)))
        .bg(hsla(p.background_menu))
        // The items are drawn in the window's font (measured: Segoe UI SemiBold at 13px on Windows).
        .text_font(crate::Theme::get(cx).font_family)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_size(px(sharex_theme::fonts::DEFAULT_SIZE))
        .child(columns)
        .child(buttons)
        .on_key_down(move |e: &KeyDownEvent, window, cx| {
            let (state, picker) = &on_key;
            let m = e.keystroke.modifiers;
            if m.control || m.alt || m.platform {
                return;
            }
            if let Some(action) = flyout_key(e.keystroke.key.as_str(), m.shift, target_of(state, cx)) {
                apply(state, picker, action, window, cx);
                cx.stop_propagation();
            }
        })
        .on_action(move |_: &combo::FocusNextControl, window, cx| {
            let (state, picker) = &on_next;
            apply(state, picker, FlyoutAction::Focus(target_of(state, cx).next(false)), window, cx);
        })
        .on_action(move |_: &combo::FocusPreviousControl, window, cx| {
            let (state, picker) = &on_prev;
            apply(state, picker, FlyoutAction::Focus(target_of(state, cx).next(true)), window, cx);
        });
    // Anchored at the picker's top-left corner, and kept on the screen as the popup slides in Avalonia: past the
    // window's edge where it doesn't fit in it ([`crate::dismiss::popup`]).
    let flyout = crate::dismiss::popup(gpui::anchored().offset(gpui::point(px(0.0), px(FLYOUT_TOP))).snap_to_window().child(body)).with_priority(2);
    div().absolute().top_0().left_0().child(flyout).into_any_element()
}

fn target_of(state: &Entity<DatePickerState>, cx: &App) -> Target {
    state.read(cx).flyout.as_ref().map_or(Target::Column(0), |f| f.target)
}

fn apply(state: &Entity<DatePickerState>, picker: &DatePicker, action: FlyoutAction, window: &mut Window, cx: &mut App) {
    match action {
        FlyoutAction::Step(c, rows) => state.update(cx, |s, cx| {
            if let Some(f) = s.flyout.as_mut() {
                f.draft = f.draft.step(picker.order[c], rows);
                cx.notify();
            }
        }),
        FlyoutAction::Focus(target) => state.update(cx, |s, cx| {
            if let Some(f) = s.flyout.as_mut() {
                f.target = target;
                f.ring = true;
                cx.notify();
            }
        }),
        FlyoutAction::Accept => {
            let draft = state.read(cx).flyout.as_ref().map(|f| f.draft);
            (picker.set_open)(false, window, cx);
            if let Some(date) = draft {
                (picker.on_accept)(date, window, cx);
            }
        }
        FlyoutAction::Dismiss => {
            // `OnDismissPicker` gives the picker the focus, without `:focus-visible`.
            let focus = state.update(cx, |s, _| {
                s.quiet = true;
                s.focus.clone()
            });
            (picker.set_open)(false, window, cx);
            window.focus(&focus, cx);
        }
    }
}

/// One column of the flyout: the rows around the draft's value, with the up and down buttons on hover. `keyboard`
/// is whether the column has the keyboard.
#[allow(clippy::too_many_arguments)]
fn column(state: &Entity<DatePickerState>, picker: &Rc<DatePicker>, f: &Flyout, c: usize, field: Field, width: f32, ring: bool, keyboard: bool, p: &Palette) -> impl IntoElement {
    let (min, max) = range(field, f.draft);
    let value = f.draft.get(field);
    let group: SharedString = format!("date-column-{c}").into();
    let mut col = crate::a11y::list_box(div().id(("date-column", c)), (max - min + 1) as usize).group(group.clone()).relative().w(px(width)).h_full().overflow_hidden();
    for row in -ROWS..=ROWS {
        let v = if field.wraps() { Some(min + (value - min + row).rem_euclid(max - min + 1)) } else { Some(value + row).filter(|v| (min..=max).contains(v)) };
        let Some(v) = v else { continue };
        let text: SharedString = match field {
            Field::Day => v.to_string().into(),
            Field::Month => picker.month_names[v as usize - 1].clone(),
            Field::Year => format!("{v:04}").into(),
        };
        let on_click = (state.clone(), picker.clone());
        let a11y = row_a11y(text.clone(), v, min, row, keyboard);
        col = col.child(
            // Keyed by value, so a step moves the focus and the selection to another node, which screen readers
            // announce; a column's drawn values are all different (at least 12 values, or no wrapping, for 9 rows).
            a11y.apply(div().id(("date-row", v as usize)))
                .absolute()
                .left_0()
                .right_0()
                .top(px(BAND_TOP + row as f32 * ITEM_HEIGHT))
                .h(px(ITEM_HEIGHT))
                // `DatePickerFlyoutPresenterItemPadding` 0,3,0,6; the month column's `MonthItem` 9,3,0,6, left-aligned.
                .pt(px(3.0))
                .pb(px(6.0))
                .flex()
                .items_center()
                .when(field == Field::Month, |d| d.pl(px(9.0)))
                .when(field != Field::Month, |d| d.justify_center())
                .text_color(hsla(p.text))
                .child(text)
                // The selected row is not hit-testable; clicking another selects it (`OnItemTapped`).
                .when(row != 0, |d| {
                    d.on_click(move |_, _, cx| {
                        let (state, picker) = &on_click;
                        state.update(cx, |s, cx| {
                            if let Some(f) = s.flyout.as_mut() {
                                f.draft = f.draft.with(picker.order[c], v);
                                cx.notify();
                            }
                        });
                    })
                }),
        );
    }
    let on_wheel = (state.clone(), picker.clone());
    let on_press = state.clone();
    col.child(spin_button(state, picker, c, true, &group, p))
        .child(spin_button(state, picker, c, false, &group, p))
        .when(ring, |d| d.child(combo::focus_ring(p)))
        // A press in a column focuses its selector (the up and down buttons are not focusable and keep it).
        .on_any_mouse_down(move |_, _, cx| {
            on_press.update(cx, |s, cx| {
                if let Some(f) = s.flyout.as_mut() {
                    f.target = Target::Column(c);
                    f.ring = false;
                    cx.notify();
                }
            })
        })
        .on_scroll(move |e: &ScrollEvent, _, cx| {
            let (state, picker) = &on_wheel;
            state.update(cx, |s, cx| {
                if let Some(f) = s.flyout.as_mut() {
                    let rows = wheel_rows(&mut f.wheel[c], e.delta);
                    if rows != 0 {
                        f.draft = f.draft.step(picker.order[c], rows);
                        cx.notify();
                    }
                }
            });
            cx.stop_propagation();
        })
}

/// What a column's row of value `v` reports: its place among the column's values from `min`, selected on the band
/// (`row` 0), where it also claims the focus while the column has the keyboard.
fn row_a11y(text: SharedString, v: i32, min: i32, row: i32, keyboard: bool) -> crate::a11y::OptionA11y {
    crate::a11y::OptionA11y::new(text, (v - min) as usize, row == 0, row == 0 && keyboard)
}

/// `FluentDateTimePickerUpButton` or `DownButton`: 22px at the column's top or bottom, shown while the pointer is
/// over the column, not focusable, moving it a row up or down, again and again while it is held
/// ([`crate::hold_repeat`]).
fn spin_button(state: &Entity<DatePickerState>, picker: &Rc<DatePicker>, c: usize, up: bool, group: &SharedString, p: &Palette) -> impl IntoElement {
    // `SystemControlBackgroundChromeMediumLowBrush`, and `SystemControlHighlightListLowBrush` (the base color at 10%)
    // under the pointer.
    let bg = hsla(p.background_menu);
    let hover = hsla(base(p, 0x19));
    let chevron = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='5' viewBox='-0.5 -0.5 19 10'><path d='{}' fill='none' stroke='{}' stroke-width='1'/></svg>",
        if up { "M 0,9 L 9,0 L 18,9" } else { "M 0,0 L 9,9 L 18,0" },
        svg_hex(p.text)
    );
    let (state, picker) = (state.clone(), picker.clone());
    let step = std::rc::Rc::new(move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
        state.update(cx, |s, cx| {
            if let Some(f) = s.flyout.as_mut() {
                f.draft = f.draft.step(picker.order[c], if up { -1 } else { 1 });
                cx.notify();
            }
        });
    });
    div()
        .id(if up { ("date-up", c) } else { ("date-down", c) })
        .absolute()
        .left_0()
        .right_0()
        .when(up, |d| d.top_0())
        .when(!up, |d| d.bottom_0())
        .h(px(SPIN_HEIGHT))
        .flex()
        .items_center()
        .justify_center()
        .invisible()
        .group_hover(group.clone(), |s| s.visible())
        .bg(bg)
        .hover(move |s| s.bg(hover))
        .child(vector(chevron, 10.0, 5.0))
        .child(crate::hold_repeat::hold_repeat(Some(step.clone())))
        .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
            step(&gpui::ClickEvent::default(), window, cx);
            cx.stop_propagation();
        })
}

/// The accept (check mark) and dismiss (cross) glyphs, and the bottom-right corner of each path's bounds widened by
/// half its 0.75px stroke, which is the size Avalonia gives a `Path` without stretching.
const ACCEPT_PATH: (&str, f32, f32) = ("M0.5,8.5 5,13.5 15.5,3", 15.875, 13.875);
const DISMISS_PATH: (&str, f32, f32) = ("M2,2 14,14 M2,14 14,2", 14.375, 14.375);

/// Where a glyph of `size` sits in a button of `button` pixels: centred on whole pixels. Rounding the top up puts
/// resvg's thin strokes on the rows Avalonia's Skia lights (measured: the cross's lines on rows 16 to 27 of the
/// row and columns 68 to 79 of the dismiss button).
fn glyph_origin(button: (f32, f32), size: (f32, f32)) -> (f32, f32) {
    (((button.0 - size.0) / 2.0).round(), ((button.1 - size.1) / 2.0).ceil())
}

/// The name of the accept (check mark) or dismiss (cross) button for screen readers.
fn flyout_button_name(accept: bool) -> SharedString {
    sharex_l10n::tr(if accept { sharex_l10n::main::AccessibleName_Accept } else { sharex_l10n::main::AccessibleName_Dismiss }).into()
}

/// The accept (check mark) or dismiss (cross) button: half the row each, ShareX's button background, with the
/// glyph's 0.75px stroke in the text color.
fn flyout_button(state: &Entity<DatePickerState>, picker: &Rc<DatePicker>, target: Target, ring: bool, p: &Palette) -> impl IntoElement {
    let accept = target == Target::Accept;
    let hover = hsla(p.control_background_hover);
    let (path, w, h) = if accept { ACCEPT_PATH } else { DISMISS_PATH };
    let glyph = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='16' height='16' viewBox='0 0 16 16'><path d='{path}' fill='none' stroke='{}' stroke-width='0.75' stroke-linecap='round'/></svg>",
        svg_hex(p.text)
    );
    let (left, top) = glyph_origin(((WIDTH - 2.0) / 2.0, BUTTONS_HEIGHT), (w, h));
    let on_click = (state.clone(), picker.clone());
    // Avalonia's `PART_AcceptButton` and `PART_DismissButton` show only a glyph and have no name; these have one (#511).
    crate::a11y::button(div().id(if accept { "date-accept" } else { "date-dismiss" }), flyout_button_name(accept))
        .relative()
        .flex_1()
        .h_full()
        .bg(hsla(p.control_background))
        .hover(move |s| s.bg(hover))
        .child(div().absolute().left(px(left)).top(px(top)).child(vector(glyph, 16.0, 16.0)))
        .when(ring, |d| d.child(combo::focus_ring(p)))
        .on_click(move |_, window, cx| {
            let (state, picker) = &on_click;
            apply(state, picker, if accept { FlyoutAction::Accept } else { FlyoutAction::Dismiss }, window, cx);
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DMY: [Field; 3] = [Field::Day, Field::Month, Field::Year];

    #[test]
    fn the_flyout_buttons_have_names() {
        let (accept, dismiss) = (flyout_button_name(true), flyout_button_name(false));
        assert!(!accept.is_empty() && !dismiss.is_empty());
        assert_ne!(accept, dismiss);
    }

    #[test]
    fn the_closed_picker_is_named_after_the_whole_date() {
        let months: [SharedString; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"].map(SharedString::from);
        assert_eq!(button_name(DMY, Ymd::new(2026, 11, 26), &months), "26 November 2026");
        assert_eq!(button_name([Field::Month, Field::Day, Field::Year], Ymd::new(987, 2, 3), &months), "February 3 0987");
    }

    #[test]
    fn the_parts_follow_the_short_date_pattern() {
        assert_eq!(field_order("dd-MM-yyyy"), DMY);
        assert_eq!(field_order("M/d/yyyy"), [Field::Month, Field::Day, Field::Year]);
        assert_eq!(field_order("yyyy-MM-dd"), [Field::Year, Field::Month, Field::Day]);
        assert_eq!(field_order("d. MMMM yyyy"), DMY);
        // Without a year it comes last.
        assert_eq!(field_order("dd/MM"), DMY);
    }

    #[test]
    fn the_part_widths_match_the_measured_picker() {
        assert_eq!(part_widths(DMY), [78.0, 137.0, 77.0]);
        assert_eq!(part_widths([Field::Year, Field::Month, Field::Day]), [78.0, 137.0, 77.0]);
        assert_eq!(part_widths([Field::Month, Field::Day, Field::Year]), [137.0, 78.0, 77.0]);
    }

    #[test]
    fn days_and_months_wrap_and_years_stop() {
        let d = Ymd::new(2026, 11, 24);
        assert_eq!(d.step(Field::Day, 1), Ymd::new(2026, 11, 25));
        assert_eq!(Ymd::new(2026, 11, 30).step(Field::Day, 1), Ymd::new(2026, 11, 1));
        assert_eq!(Ymd::new(2026, 11, 1).step(Field::Day, -1), Ymd::new(2026, 11, 30));
        // The month wraps without changing the year.
        assert_eq!(d.step(Field::Month, 2), Ymd::new(2026, 1, 24));
        assert_eq!(Ymd::new(2026, 1, 24).step(Field::Month, -4), Ymd::new(2026, 9, 24));
        assert_eq!(d.step(Field::Year, 4), Ymd::new(2030, 11, 24));
        assert_eq!(Ymd::new(9998, 1, 1).step(Field::Year, 4), Ymd::new(9999, 1, 1));
        assert_eq!(Ymd::new(2, 1, 1).step(Field::Year, -4), Ymd::new(1, 1, 1));
    }

    #[test]
    fn a_shorter_month_or_a_common_year_takes_the_last_day() {
        assert_eq!(Ymd::new(2026, 1, 31).step(Field::Month, 1), Ymd::new(2026, 2, 28));
        assert_eq!(Ymd::new(2024, 2, 29).step(Field::Year, 1), Ymd::new(2025, 2, 28));
        assert_eq!(Ymd::new(2024, 2, 29).step(Field::Year, 4), Ymd::new(2028, 2, 29));
        // The day column wraps within the month it is in.
        assert_eq!(Ymd::new(2025, 2, 28).step(Field::Day, 1), Ymd::new(2025, 2, 1));
        assert_eq!(Ymd::new(2026, 3, 31).with(Field::Month, 4), Ymd::new(2026, 4, 30));
        assert_eq!(days_in_month(1900, 2), 28);
        assert_eq!(days_in_month(2000, 2), 29);
        assert_eq!(Ymd::new(0, 13, 40), Ymd::new(1, 12, 31));
    }

    #[test]
    fn the_glyphs_sit_where_they_are_measured() {
        let button = ((WIDTH - 2.0) / 2.0, BUTTONS_HEIGHT);
        assert_eq!(glyph_origin(button, (DISMISS_PATH.1, DISMISS_PATH.2)), (66.0, 14.0));
        assert_eq!(glyph_origin(button, (ACCEPT_PATH.1, ACCEPT_PATH.2)), (66.0, 14.0));
    }

    #[test]
    fn the_band_row_is_selected_and_has_the_keyboard_in_the_focused_column() {
        let band = row_a11y("26".into(), 26, 1, 0, true);
        assert_eq!((band.name.as_ref(), band.index, band.selected, band.focused), ("26", 25, true, true));
        // In a column without the keyboard the band's row is selected but claims nothing.
        let other = row_a11y("November".into(), 11, 1, 0, false);
        assert_eq!((other.index, other.selected, other.focused), (10, true, false));
        let above = row_a11y("2025".into(), 2025, MIN_YEAR, -1, true);
        assert_eq!((above.index, above.selected, above.focused), (2024, false, false));
    }

    #[test]
    fn keys_in_the_flyout() {
        let col = Target::Column(1);
        assert_eq!(flyout_key("down", false, col), Some(FlyoutAction::Step(1, 1)));
        assert_eq!(flyout_key("up", false, col), Some(FlyoutAction::Step(1, -1)));
        assert_eq!(flyout_key("pagedown", false, col), Some(FlyoutAction::Step(1, 4)));
        assert_eq!(flyout_key("pageup", false, col), Some(FlyoutAction::Step(1, -4)));
        for key in ["home", "end", "left", "right", "space", "a"] {
            assert_eq!(flyout_key(key, false, col), None, "{key}");
        }
        assert_eq!(flyout_key("enter", false, col), Some(FlyoutAction::Accept));
        assert_eq!(flyout_key("escape", false, col), Some(FlyoutAction::Dismiss));
        // The buttons take Enter and Space as clicks, and no arrows.
        assert_eq!(flyout_key("enter", false, Target::Dismiss), Some(FlyoutAction::Dismiss));
        assert_eq!(flyout_key("space", false, Target::Dismiss), Some(FlyoutAction::Dismiss));
        assert_eq!(flyout_key("space", false, Target::Accept), Some(FlyoutAction::Accept));
        assert_eq!(flyout_key("enter", false, Target::Accept), Some(FlyoutAction::Accept));
        assert_eq!(flyout_key("down", false, Target::Accept), None);
    }

    #[test]
    fn tab_cycles_through_the_columns_and_buttons() {
        let mut t = Target::Column(0);
        let mut seen = vec![];
        for _ in 0..5 {
            let Some(FlyoutAction::Focus(next)) = flyout_key("tab", false, t) else { panic!("tab") };
            seen.push(next);
            t = next;
        }
        assert_eq!(seen, [Target::Column(1), Target::Column(2), Target::Accept, Target::Dismiss, Target::Column(0)]);
        assert_eq!(flyout_key("tab", true, Target::Column(0)), Some(FlyoutAction::Focus(Target::Dismiss)));
    }

    #[test]
    fn a_wheel_notch_moves_one_row_and_pixels_add_up() {
        let mut pending = 0.0;
        assert_eq!(wheel_rows(&mut pending, ScrollDelta::Lines(gpui::point(0.0, -3.0))), 1);
        assert_eq!(wheel_rows(&mut pending, ScrollDelta::Lines(gpui::point(0.0, 1.0))), -1);
        assert_eq!(wheel_rows(&mut pending, ScrollDelta::Pixels(gpui::point(px(0.0), px(-30.0)))), 0);
        assert_eq!(wheel_rows(&mut pending, ScrollDelta::Pixels(gpui::point(px(0.0), px(-30.0)))), 1);
        assert_eq!(wheel_rows(&mut pending, ScrollDelta::Pixels(gpui::point(px(0.0), px(100.0)))), -2);
    }

    fn over_rgba(c: Rgba8, bg: Rgba8) -> Rgba8 {
        approach(bg, Rgba8 { a: 0xFF, ..c }, c.a as f32 / 255.0)
    }

    #[test]
    fn the_band_and_spacers_match_the_measured_flyout() {
        let p = Palette::dark();
        let band = band_color(&p);
        // Measured #1677AA; `approach` rounds the red channel up where Skia's blend truncates it.
        assert_eq!((band.r, band.g, band.b), (0x17, 0x77, 0xAA));
        let over = |c: Rgba8, bg: Rgba8| {
            let o = approach(bg, Rgba8 { a: 0xFF, ..c }, c.a as f32 / 255.0);
            (o.r, o.g, o.b)
        };
        assert_eq!(over(spacer_color(&p), p.background_menu), (0x55, 0x55, 0x55));
        // The closed picker over the advanced filters panel (#272727).
        let panel = Rgba8::rgb(0x272727);
        let bg = Rgba8 { a: 0xFF, ..over_rgba(alt(&p, 0x66), panel) };
        assert_eq!((bg.r, bg.g, bg.b), (0x17, 0x17, 0x17));
        assert_eq!(over(spacer_color(&p), bg), (0x45, 0x45, 0x45));
    }
}
