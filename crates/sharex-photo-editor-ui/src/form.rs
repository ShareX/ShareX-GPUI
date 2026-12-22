//! `DialogBuilder`'s form kit (`UI/Dialogs/DialogBuilder.cs`: `Form`, `AddRow`, `AddFull`, `Number`, `SliderNumber`,
//! `Combo`), for the editor's dialogs: a view of labelled rows, made in
//! the dialog's window (the body [`crate::dialogs::show`] asks for), whose values the caller reads from the cells it
//! passed in once the dialog closes.
//!
//! A row's control is a number box (`NumericUpDown`), a slider with its number box, a check box, a combo box, a text box,
//! or any element. Changes run the row's listeners and the form's (`ValueChanged`, `Form.Changed`), which may set other
//! rows ([`FormView::set_decimal`]).

use sharex_ui::border::ScaledBorder;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gpui::component::input::{InputEvent, InputState};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, Pixels, Render, SharedString,
    Styled, Subscription, Window, div, px,
};
use sharex_theme::photo_editor::colors as c;
use sharex_ui::hsla;

use crate::controls;
use sharex_ui::text_undo::SetText as _;

/// The grid's column and row spacing (`ColumnSpacing = 10`, `RowSpacing = 8`).
const COLUMN_GAP: f32 = 10.0;
const ROW_GAP: f32 = 8.0;
/// Runs on a change of a row or of the form, with the form to read and set.
pub type Listener = Rc<dyn Fn(&mut FormView, &mut Window, &mut Context<FormView>)>;
/// Draws a row's own element.
pub type Build = Rc<dyn Fn(&mut FormView, &mut Window, &mut Context<FormView>) -> AnyElement>;

/// Where a number box keeps its value: a whole number or the box's decimal
/// (`DialogBuilder.Number`'s `NumericUpDown.Value`), shown with a .NET format string.
#[derive(Clone)]
enum NumberValue {
    Whole(Rc<Cell<i32>>),
    Decimal(Rc<Cell<f64>>, &'static str),
}

impl NumberValue {
    fn get(&self) -> f64 {
        match self {
            NumberValue::Whole(v) => v.get() as f64,
            NumberValue::Decimal(v, _) => v.get(),
        }
    }

    fn set(&self, value: f64) {
        match self {
            NumberValue::Whole(v) => v.set(value as i32),
            NumberValue::Decimal(v, _) => v.set(value),
        }
    }

    /// The value as the box shows it (`FormatString`).
    fn text(&self) -> String {
        match self {
            NumberValue::Whole(v) => v.get().to_string(),
            NumberValue::Decimal(v, format) => crate::options_bar::format_number(v.get(), format),
        }
    }
}

/// A number box: its text, value cell and range.
struct Number {
    input: Entity<InputState>,
    value: NumberValue,
    min: f64,
    max: f64,
    increment: f64,
    width: f32,
    _subscription: Subscription,
}

/// A combo box's items and chosen one, and its drawn width (for its list).
struct Combo {
    items: Vec<SharedString>,
    selected: Rc<Cell<usize>>,
    min_width: f32,
    width: Rc<Cell<f32>>,
}

enum Control {
    Number(Number),
    Slider { number: Number, slider: controls::SliderState, focus: gpui::FocusHandle },
    /// A check box, with its focus handle once drawn (a tab stop).
    Check { label: SharedString, value: Rc<Cell<bool>>, focus: Option<gpui::FocusHandle> },
    Combo(Combo),
    /// A text box at least `height` high (`MinHeight`), else as high as its line, padding and border.
    Text { input: Entity<InputState>, height: f32, _subscription: Subscription },
    Element(Build),
}

struct Row {
    label: Option<SharedString>,
    control: Control,
    listeners: Vec<Listener>,
    /// `IsVisible = false`: the row takes no room, and its label doesn't widen the column.
    hidden: bool,
    /// The label's measured width, once measured.
    label_width: Option<f32>,
    /// `IsEnabled = false`: a check row's label dims and takes no click, a combo row's box takes no click or key.
    disabled: bool,
    /// The label column the row's label is in: 0 is the form's, another a nested `Form()`'s (`AddFull(form, inner)`),
    /// as wide as its own widest label.
    section: usize,
    /// Other room above the row than the form's spacing (a control stacked with the form, `StackPanel { Spacing }`).
    gap_before: Option<f32>,
    /// The rows above are a panel of their own, which this row follows: their height rounds up before the gap.
    after_panel: bool,
}

/// An image a form row shows that is made again from time to time: a replaced one leaves the window's sprite atlas at
/// the row's next draw ([`FormImage::release`]), and the form's owner drops the last one with the form
/// ([`FormView::release_images`]).
#[derive(Default)]
pub struct FormImage {
    current: Option<Arc<gpui::RenderImage>>,
    retired: Vec<Arc<gpui::RenderImage>>,
}

impl FormImage {
    pub fn current(&self) -> Option<Arc<gpui::RenderImage>> {
        self.current.clone()
    }

    /// Shows `image` (or nothing) in place of the one shown.
    pub fn set(&mut self, image: Option<Arc<gpui::RenderImage>>) {
        if let Some(old) = std::mem::replace(&mut self.current, image) {
            self.retired.push(old);
        }
    }

    /// Drops the replaced images from the window's atlas.
    pub fn release(&mut self, window: &mut Window) {
        for image in self.retired.drain(..) {
            let _ = window.drop_image(image);
        }
    }
}

/// The form (`DialogBuilder.Form()`): an `Auto,*` grid, the labels in the first column.
pub struct FormView {
    rows: Vec<Row>,
    changed: Vec<Listener>,
    /// The row whose combo list is open.
    open_combo: Option<usize>,
    /// A box that takes the keyboard when the form first shows, its text left as it is (`box.Focus()`).
    focus_on_open: Option<Entity<InputState>>,
    /// Each label column's width, by section.
    label_widths: Vec<f32>,
    /// The section new rows go in, and the extra room above the next row.
    section: usize,
    next_gap: Option<f32>,
    next_after_panel: bool,
    /// The images its rows show, dropped with the form.
    images: Vec<Rc<RefCell<FormImage>>>,
    /// The window's shortcuts, which a closed combo's keys go to first (a form in the editor's window).
    shortcuts: Option<Shortcuts>,
    /// Each row's height as laid out last frame, by row index (a hidden row keeps its last one), for where the rows and
    /// their labels go at 125% and 150%.
    heights: sharex_ui::layout_round::Measured,
    /// The form's own width as laid out last frame, for where Avalonia's `Grid` ends the control column at 125%.
    width: sharex_ui::layout_round::Measured,
    /// The sections that are a nested `Form()` added whole to the form's own grid (`AddFull(form, inner)`), as wide as
    /// its two columns; the others are as wide as the form (a `Form()` beside it in a `StackPanel`).
    nested: Vec<usize>,
    /// The sections whose control column ends at the form's end (see [`FormView::column_to_form_end`]).
    to_end: Vec<usize>,
}

/// Runs a key as the window's shortcut, true when it was one.
pub type Shortcuts = Rc<dyn Fn(&gpui::KeyDownEvent, &mut Window, &mut App) -> bool>;

impl FormView {
    /// A form filled by `build`, in the dialog's window.
    pub fn build(window: &mut Window, cx: &mut App, build: impl FnOnce(&mut FormView, &mut Window, &mut Context<FormView>)) -> Entity<FormView> {
        cx.new(|cx| {
            let mut form = FormView { rows: Vec::new(), changed: Vec::new(), open_combo: None, focus_on_open: None, label_widths: Vec::new(), section: 0, next_gap: None, next_after_panel: false, images: Vec::new(), shortcuts: None, heights: Default::default(), width: Default::default(), nested: Vec::new(), to_end: Vec::new() };
            build(&mut form, window, cx);
            form
        })
    }

    fn number_state(&mut self, value: &NumberValue, min: f64, max: f64, window: &mut Window, cx: &mut Context<FormView>) -> (Entity<InputState>, Subscription) {
        value.set(value.get().clamp(min, max));
        let input = cx.new(|cx| InputState::new(window, cx).default_value(value.text()));
        let index = self.rows.len();
        let subscription = cx.subscribe_in(&input, window, move |form: &mut FormView, input, e: &InputEvent, window, cx| match e {
            // Text that is a number takes the value, kept in the range (`NumericUpDown` coerces it).
            InputEvent::Change => {
                // Text that is a number in the range is the value; other text (C#'s decimal parse takes no NaN or
                // infinity, `NumericUpDown` no value out of its range) leaves it.
                if let Some(n) = form.parse_number(index, input.read(cx).value().trim()) {
                    form.take_number(index, n, false, window, cx);
                }
            }
            // `OnLostFocus` shows the value again over text that wasn't one, or was out of the range.
            InputEvent::Blur => {
                if let Some(number) = form.number_at(index) {
                    let shown = number.value.text();
                    if input.read(cx).value().trim() != shown {
                        input.set_text(shown, window, cx);
                    }
                }
                cx.notify();
            }
            _ => {}
        });
        (input, subscription)
    }

    /// `AddRow(label, DialogBuilder.Number(min, max, value, increment, format))`: the editor's number box, 90 wide
    /// without a spinner (the editor's theme hides it), holding a decimal shown with the .NET `format` (`"0"`,
    /// `"0.##"`, `"0.00"`). Returns the row.
    #[allow(clippy::too_many_arguments)]
    pub fn decimal(&mut self, label: impl Into<SharedString>, min: f64, max: f64, value: Rc<Cell<f64>>, increment: f64, format: &'static str, window: &mut Window, cx: &mut Context<FormView>) -> usize {
        let value = NumberValue::Decimal(value, format);
        let (input, subscription) = self.number_state(&value, min, max, window, cx);
        self.push(Some(label.into()), Control::Number(Number { input, value, min, max, increment, width: 90.0, _subscription: subscription }))
    }

    /// `AddRow(label, SliderNumber(min, max, value))`: a slider (at least 100, 6 in) and a 58 wide number box, 8 apart,
    /// kept in step. The value is taken with `(int)v`, as the `DialogBuilder.SliderNumber` callers that cut it off do
    /// (Export As's qualities, New Guide Layout's columns and rows): typed fractions are cut off.
    #[allow(clippy::too_many_arguments)]
    pub fn slider_truncating(&mut self, label: impl Into<SharedString>, min: i32, max: i32, value: Rc<Cell<i32>>, window: &mut Window, cx: &mut Context<FormView>) -> usize {
        let value = NumberValue::Whole(value);
        let (min, max) = (min as f64, max as f64);
        let (input, subscription) = self.number_state(&value, min, max, window, cx);
        let number = Number { input, value, min, max, increment: 1.0, width: 58.0, _subscription: subscription };
        let focus = cx.focus_handle().tab_stop(true);
        self.push(Some(label.into()), Control::Slider { number, slider: Default::default(), focus })
    }

    /// `AddRow(label, DialogBuilder.SliderNumber(min, max, value, changed, step, format))` whose value is the box's
    /// decimal, as the callers that keep `v` (or `(float)v`) take it: the slider moves in `step`s (`Math.Round(v)`,
    /// or to the nearest `step` below 1), the box shows the .NET `format` and takes typed fractions as they are.
    #[allow(clippy::too_many_arguments)]
    pub fn slider_decimal(&mut self, label: impl Into<SharedString>, min: f64, max: f64, value: Rc<Cell<f64>>, step: f64, format: &'static str, window: &mut Window, cx: &mut Context<FormView>) -> usize {
        let value = NumberValue::Decimal(value, format);
        let (input, subscription) = self.number_state(&value, min, max, window, cx);
        let number = Number { input, value, min, max, increment: step, width: 58.0, _subscription: subscription };
        let focus = cx.focus_handle().tab_stop(true);
        self.push(Some(label.into()), Control::Slider { number, slider: Default::default(), focus })
    }

    /// Number row `row`'s box takes the keyboard when the form first shows (`AttachedToVisualTree += box.Focus()`).
    pub fn focus_on_open(&mut self, row: usize) {
        if let Some(number) = self.number_at(row) {
            self.focus_on_open = Some(number.input.clone());
        }
    }

    /// `AddFull(CheckBox)`.
    pub fn check(&mut self, label: impl Into<SharedString>, value: Rc<Cell<bool>>) -> usize {
        self.push(None, Control::Check { label: label.into(), value, focus: None })
    }

    /// `AddRow(label, Combo(items, selected))`: at least 160 wide, stretched over the column.
    pub fn combo(&mut self, label: impl Into<SharedString>, items: Vec<SharedString>, selected: Rc<Cell<usize>>) -> usize {
        selected.set(selected.get().min(items.len().saturating_sub(1)));
        self.push(Some(label.into()), Control::Combo(Combo { items, selected, min_width: 160.0, width: Rc::new(Cell::new(0.0)) }))
    }

    /// `AddRow(label, new TextBox())` in the Photo editor's dialogs: the theme's box, 22 high (`MinHeight`), which
    /// doesn't take the keyboard when the dialog opens.
    pub fn text_field(&mut self, label: impl Into<SharedString>, value: Rc<RefCell<String>>, window: &mut Window, cx: &mut Context<FormView>) -> usize {
        self.text_box(label, value, 22.0, window, cx)
    }

    fn text_box(&mut self, label: impl Into<SharedString>, value: Rc<RefCell<String>>, height: f32, window: &mut Window, cx: &mut Context<FormView>) -> usize {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(value.borrow().clone()));
        let index = self.rows.len();
        let subscription = cx.subscribe_in(&input, window, move |form: &mut FormView, input, e: &InputEvent, window, cx| {
            if let InputEvent::Change = e {
                *value.borrow_mut() = input.read(cx).value().to_string();
                form.changed_row(index, window, cx);
            }
        });
        self.push(Some(label.into()), Control::Text { input, height, _subscription: subscription })
    }

    /// `AddRow(label, control)` with an element of the caller's.
    pub fn row(&mut self, label: impl Into<SharedString>, build: impl Fn(&mut FormView, &mut Window, &mut Context<FormView>) -> AnyElement + 'static) -> usize {
        self.push(Some(label.into()), Control::Element(Rc::new(build)))
    }

    /// `AddFull(control)` with an element of the caller's.
    pub fn full(&mut self, build: impl Fn(&mut FormView, &mut Window, &mut Context<FormView>) -> AnyElement + 'static) -> usize {
        self.push(None, Control::Element(Rc::new(build)))
    }

    fn push(&mut self, label: Option<SharedString>, control: Control) -> usize {
        let gap_before = std::mem::take(&mut self.next_gap);
        let after_panel = std::mem::take(&mut self.next_after_panel);
        self.rows.push(Row { label, control, listeners: Vec::new(), hidden: false, disabled: false, label_width: None, section: self.section, gap_before, after_panel });
        self.rows.len() - 1
    }

    /// The label column the next rows' labels go in: 0 is the form's own, another a `Form()` of its own beside it (in a
    /// `StackPanel` with it), its column as wide as its own widest label.
    pub fn section(&mut self, section: usize) {
        self.section = section;
    }

    /// [`section`](Self::section) for a nested `Form()` added whole to the form's own grid (`AddFull(form, inner)`): it
    /// is as wide as the grid's two columns and the spacing, which at 125% can be a device pixel more than the form.
    pub fn nested_section(&mut self, section: usize) {
        self.section = section;
        if !self.nested.contains(&section) {
            self.nested.push(section);
        }
    }

    /// Ends the control column of the current section at the form's end, where the reference ends it, instead of where
    /// [`sharex_ui::layout_round::auto_star`] puts it at 125%: Match Color's statistics form, whose combos end at the
    /// form's end in the reference (measured, #1407) while its other forms end a device pixel inside it as the replay
    /// gives; not traced further.
    pub fn column_to_form_end(&mut self) {
        if !self.to_end.contains(&self.section) {
            self.to_end.push(self.section);
        }
    }

    /// `gap` above the next row instead of the form's row spacing (a control in a `StackPanel` with the form).
    pub fn gap_before_next(&mut self, gap: f32) {
        self.next_gap = Some(gap);
    }

    /// [`gap_before_next`](Self::gap_before_next) where the rows made so far are a panel of their own that the next row
    /// follows in an outer `StackPanel` (the Preview check under an adjustment's editor): Avalonia rounds that panel's
    /// height up before it adds the gap.
    pub fn panel_gap_before_next(&mut self, gap: f32) {
        self.next_gap = Some(gap);
        self.next_after_panel = true;
    }

    /// `gap` above row `row` instead of the form's row spacing.
    pub fn set_gap_before(&mut self, row: usize, gap: f32) {
        if let Some(r) = self.rows.get_mut(row) {
            r.gap_before = Some(gap);
        }
    }

    /// Sets text row `row`'s box (`box.Text = text`) without a change event; the caller keeps its own copy.
    pub fn set_text(&mut self, row: usize, text: String, window: &mut Window, cx: &mut Context<FormView>) {
        if let Some(Control::Text { input, .. }) = self.rows.get(row).map(|r| &r.control) {
            input.set_text(text, window, cx);
            cx.notify();
        }
    }

    /// Shows or hides row `row` (`IsVisible`); a hidden row takes no room.
    pub fn set_visible(&mut self, row: usize, visible: bool, cx: &mut Context<FormView>) {
        if let Some(r) = self.rows.get_mut(row)
            && r.hidden == visible
        {
            r.hidden = !visible;
            cx.notify();
        }
    }

    /// Enables or disables row `row` (`IsEnabled`); a disabled combo's list closes.
    pub fn set_enabled(&mut self, row: usize, enabled: bool, cx: &mut Context<FormView>) {
        if let Some(r) = self.rows.get_mut(row)
            && r.disabled == enabled
        {
            r.disabled = !enabled;
            if !enabled && self.open_combo == Some(row) {
                self.open_combo = None;
            }
            cx.notify();
        }
    }

    /// Combo row `row`'s items made again, the first chosen (a new `Combo(items, null)` in the row's place); no change
    /// runs.
    pub fn set_items(&mut self, row: usize, items: Vec<SharedString>, cx: &mut Context<FormView>) {
        if let Some(Control::Combo(combo)) = self.rows.get_mut(row).map(|r| &mut r.control) {
            combo.items = items;
            combo.selected.set(0);
            if self.open_combo == Some(row) {
                self.open_combo = None;
            }
            cx.notify();
        }
    }

    /// In the editor's window: a closed combo's keys are the window's shortcuts first, as the editor's own combos'
    /// (`OnKeyDownTunnel`), so a letter runs its command rather than finding an item.
    pub fn shortcuts_first(&mut self, shortcuts: Shortcuts) {
        self.shortcuts = Some(shortcuts);
    }

    /// Closes an open combo list (the form is no longer shown).
    pub fn close_lists(&mut self, cx: &mut Context<FormView>) {
        if self.open_combo.take().is_some() {
            cx.notify();
        }
    }

    /// `IsTextInput` in the form: one of its number or text boxes has the keyboard, or a combo's list is open.
    pub fn typing(&self, window: &Window, cx: &App) -> bool {
        self.open_combo.is_some()
            || self.rows.iter().any(|r| match &r.control {
                Control::Number(n) | Control::Slider { number: n, .. } => n.input.read(cx).focus_handle(cx).is_focused(window),
                Control::Text { input, .. } => input.read(cx).focus_handle(cx).is_focused(window),
                _ => false,
            })
    }

    /// Keeps `image` to be dropped with the form ([`FormView::release_images`]).
    pub fn keep_image(&mut self, image: Rc<RefCell<FormImage>>) {
        self.images.push(image);
    }

    /// The form's images out of the window's atlas, for an owner that drops the form while its window stays (the
    /// Properties panel); a dialog's go with its window.
    pub fn release_images(&self, window: &mut Window) {
        for image in &self.images {
            let mut image = image.borrow_mut();
            image.set(None);
            image.release(window);
        }
    }

    /// Runs `f` when row `row` changes (`ValueChanged`, `IsCheckedChanged`, `SelectionChanged`).
    pub fn on_change(&mut self, row: usize, f: impl Fn(&mut FormView, &mut Window, &mut Context<FormView>) + 'static) {
        if let Some(r) = self.rows.get_mut(row) {
            r.listeners.push(Rc::new(f));
        }
    }

    /// Runs `f` when any row changes (`Form.Changed`).
    pub fn on_any_change(&mut self, f: impl Fn(&mut FormView, &mut Window, &mut Context<FormView>) + 'static) {
        self.changed.push(Rc::new(f));
    }

    fn number_at(&self, row: usize) -> Option<&Number> {
        match &self.rows.get(row)?.control {
            Control::Number(n) | Control::Slider { number: n, .. } => Some(n),
            _ => None,
        }
    }

    /// Text as number row `row`'s value: a finite number within its range; a whole-number row's without its fraction.
    fn parse_number(&self, row: usize, text: &str) -> Option<f64> {
        let number = self.number_at(row)?;
        let n = text.parse::<f64>().ok().filter(|n| n.is_finite())?;
        if n < number.min || n > number.max {
            return None;
        }
        if matches!(number.value, NumberValue::Decimal(..)) {
            return Some(n);
        }
        // `(int)v` cuts a fraction off.
        Some(n.trunc())
    }

    /// A number row's value as the box holds it.
    pub fn decimal_value(&self, row: usize) -> f64 {
        self.number_at(row).map_or(0.0, |n| n.value.get())
    }

    /// Sets a decimal number row (`box.Value = v`), kept in its range; a change runs its listeners.
    pub fn set_decimal(&mut self, row: usize, value: f64, window: &mut Window, cx: &mut Context<FormView>) {
        self.take_number(row, value, true, window, cx);
    }

    /// `Minimum` and `Maximum` of number row `row`: its value is kept in the new range, which is a change when it
    /// moves it.
    pub fn set_range(&mut self, row: usize, min: f64, max: f64, window: &mut Window, cx: &mut Context<FormView>) {
        let Some(Control::Number(number) | Control::Slider { number, .. }) = self.rows.get_mut(row).map(|r| &mut r.control) else { return };
        number.min = min;
        number.max = max;
        let value = number.value.get();
        if value < min || value > max {
            self.take_number(row, value, true, window, cx);
        }
    }

    /// A number row takes `value` (clamped): its cell, its text when `show` (or when it was set from elsewhere), and
    /// its listeners when it changed.
    fn take_number(&mut self, row: usize, value: f64, show: bool, window: &mut Window, cx: &mut Context<FormView>) {
        let Some(number) = self.number_at(row) else { return };
        let value = value.clamp(number.min, number.max);
        let changed = number.value.get() != value;
        number.value.set(value);
        if show {
            let (input, text) = (number.input.clone(), number.value.text());
            input.set_text(text, window, cx);
        }
        if changed {
            self.changed_row(row, window, cx);
        }
        cx.notify();
    }

    /// Row `row` changed: its listeners, then the form's.
    fn changed_row(&mut self, row: usize, window: &mut Window, cx: &mut Context<FormView>) {
        let listeners: Vec<Listener> = self.rows.get(row).map(|r| r.listeners.clone()).unwrap_or_default();
        for f in listeners {
            f(self, window, cx);
        }
        for f in self.changed.clone() {
            f(self, window, cx);
        }
        cx.notify();
    }

    /// A number box's spin by its increment (Up, Down, or the wheel while it has the keyboard).
    fn spin(&mut self, row: usize, up: bool, window: &mut Window, cx: &mut Context<FormView>) {
        let Some(number) = self.number_at(row) else { return };
        let delta = if up { number.increment } else { -number.increment };
        // `decimal` adds exactly: 0.1 steps don't drift.
        let next = ((number.value.get() + delta) * 1e9).round() / 1e9;
        self.take_number(row, next, true, window, cx);
    }

    /// Picks item `i` of combo row `row` (a change when it's another item) and closes its list.
    fn pick(&mut self, row: usize, i: usize, window: &mut Window, cx: &mut Context<FormView>) {
        self.open_combo = None;
        if let Some(Control::Combo(combo)) = self.rows.get(row).map(|r| &r.control)
            && combo.selected.get() != i
        {
            combo.selected.set(i);
            self.changed_row(row, window, cx);
        }
        cx.notify();
    }

    /// The width of the labels' column: the widest label.
    fn measure_labels(&mut self, window: &mut Window) {
        let size = window.text_style().font_size.to_pixels(window.rem_size());
        let font = window.text_style().font();
        let sections = self.rows.iter().map(|r| r.section + 1).max().unwrap_or(1);
        let mut widest = vec![0.0f32; sections];
        for row in self.rows.iter_mut().filter(|r| !r.hidden) {
            let Some(label) = row.label.clone() else { continue };
            let width = *row.label_width.get_or_insert_with(|| label_width(label, &font, size, window));
            widest[row.section] = widest[row.section].max(width);
        }
        // Each column is as wide as its widest label, rounded up to whole device pixels (layout rounding).
        let scale = window.scale_factor();
        self.label_widths = widest.into_iter().map(|w| sharex_ui::layout_round::round_up(w, scale)).collect();
    }

    fn control(&mut self, index: usize, window: &mut Window, cx: &mut Context<FormView>) -> AnyElement {
        let id = |kind: &str| SharedString::from(format!("form-{kind}-{index}"));
        let enabled = !self.rows[index].disabled;
        if let Control::Check { focus: focus @ None, .. } = &mut self.rows[index].control {
            *focus = Some(cx.focus_handle().tab_stop(true));
        }
        match &self.rows[index].control {
            Control::Number(number) => number_box(index, number, window, cx).into_any_element(),
            Control::Slider { number, slider, focus } => {
                let value = number.value.get() as f32;
                let (min, max, step) = (number.min as f32, number.max as f32, number.increment);
                let view = cx.entity().downgrade();
                let slider = controls::slider(id("slider"), focus, slider, value, min, max, move |v, window, cx| {
                    let _ = view.update(cx, |form, cx| form.take_number(index, slider_step(v as f64, step), true, window, cx));
                }, cx);
                // `SliderNumber`'s `*,Auto` grid stretches over the column.
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().min_w(px(100.0)).ml(px(6.0)).child(slider))
                    .child(number_box(index, number, window, cx))
                    .into_any_element()
            }
            Control::Check { label, value, focus } => {
                let (label, checked, value) = (label.clone(), value.get(), value.clone());
                let view = cx.entity().downgrade();
                let palette = crate::controls::editor_palette(cx);
                // A tab stop with Fluent's focus adorner, toggled by Space or Enter (a click on their release); a
                // disabled one takes no focus.
                let check = if enabled {
                    controls::check_box(id("check"), label, checked, move |now, window, cx| {
                        value.set(now);
                        let _ = view.update(cx, |form, cx| form.changed_row(index, window, cx));
                    })
                } else {
                    controls::check_box_disabled(id("check"), label, checked)
                };
                // Fluent's `CheckBox` is at least 32 high in a form, the box centred: its focus adorner (and where a
                // press takes) is the whole 32, 6 above and below the box (#1407).
                let check = check.min_h(controls::up(32.0));
                // Disabled, it tracks no focus: its handle is a tab stop.
                let check = match focus {
                    Some(focus) if enabled => sharex_ui::focus::tab_stop(check.track_focus(focus), true, &palette),
                    _ => check,
                };
                div().min_h(controls::up(32.0)).flex().items_center().child(check).into_any_element()
            }
            Control::Combo(combo) => {
                // `DialogBuilder.Combo`: the editor's `ComboBox` with its list under it (`combo_list`), at least 160
                // wide, stretched over the column.
                let selected = combo.selected.get();
                let spec = crate::combo_list::Combo {
                    key: id("combo"),
                    items: combo.items.clone(),
                    selected: Some(selected),
                    text: combo.items.get(selected).cloned().unwrap_or_default(),
                    open: self.open_combo == Some(index),
                    enabled,
                    min_width: combo.min_width,
                };
                let width = combo.width.clone();
                let view = cx.entity().downgrade();
                let set_open: crate::combo_list::SetOpen = Rc::new({
                    let view = view.clone();
                    move |open, _, cx| {
                        let _ = view.update(cx, |form, cx| {
                            form.open_combo = open.then_some(index);
                            cx.notify();
                        });
                    }
                });
                let select: crate::combo_list::Select = Rc::new(move |i, window, cx| {
                    let _ = view.update(cx, |form, cx| form.pick(index, i, window, cx));
                });
                let open = self.open_combo == Some(index);
                let shortcuts = self.shortcuts.clone();
                crate::combo_list::combo(spec, width, set_open, select, window, cx)
                    .flex_1()
                    .when_some(shortcuts.filter(|_| !open), |d, shortcuts| {
                        d.capture_key_down(move |e: &gpui::KeyDownEvent, window, cx| {
                            if shortcuts(e, window, cx) {
                                cx.stop_propagation();
                            }
                        })
                    })
                    .into_any_element()
            }
            Control::Text { input, height, .. } => {
                // Fluent's `TextBox`: 20 high as the prompt draws it (or the theme's 22), a 1px outline, a 2px accent
                // one with the keyboard; at 125% and 150% its border, padding and line each rounded.
                let focused = input.read(cx).focus_handle(cx).is_focused(window);
                let accent = crate::controls::accent_border(cx);
                let line_height = sharex_ui::Theme::get(cx).line_height;
                div()
                    .w_full()
                    .h(px(controls::text_box_height(*height, 12.0, line_height, window.scale_factor())))
                    .rounded(px(2.0))
                    .bg(hsla(c::FIELD))
                    .text_color(hsla(c::TEXT))
                    .flex()
                    .items_center()
                    .map(|d| if focused { d.scaled_border(2.0).border_color(hsla(accent)).px(px(4.0)) } else { d.scaled_border(1.0).border_color(hsla(c::FIELD_BORDER)).px(px(5.0)) })
                    .child(sharex_ui::text_menu::input(
                        gpui::component::Sizable::with_size(sharex_ui::fields::input(input), gpui::component::Size::XSmall).h(px(16.0)),
                        input,
                    ))
                    .into_any_element()
            }
            Control::Element(build) => {
                let build = build.clone();
                build(self, window, cx)
            }
        }
    }
}

/// A shared value a dialog's fields and its OK action both reach.
pub(crate) fn cell<T>(value: T) -> Rc<Cell<T>> {
    Rc::new(Cell::new(value))
}

/// `SliderNumber`'s slider value: `Math.Round(v)` (half to even) for steps of 1 or more, else the nearest `step`.
pub(crate) fn slider_step(v: f64, step: f64) -> f64 {
    if step >= 1.0 { v.round_ties_even() } else { (v / step).round_ties_even() * step }
}

/// A label's width as Avalonia measures it: the sum of HarfBuzz's unhinted advances, which cosmic-text's shaping gives
/// too. DirectWrite's (GPUI's) are a fraction wider, enough to round a column up a pixel more than the reference's.
/// Where cosmic-text doesn't have the font it falls back to another and is far off; GPUI's width stays then.
fn label_width(label: SharedString, font: &gpui::Font, size: Pixels, window: &mut Window) -> f32 {
    let run = gpui::TextRun { len: label.len(), font: font.clone(), color: gpui::black(), background_color: None, underline: None, strikethrough: None };
    let gpui_width = f32::from(window.text_system().shape_line(label.clone(), size, &[run], None).width);
    let bold = font.weight >= gpui::FontWeight::SEMIBOLD;
    let spec = sharex_render::text::TextSpec { text: &label, family: &font.family, size: f32::from(size), bold, italic: false };
    let shaped = sharex_render::text::engine().lock().ok().map(|mut e| e.measure(&spec).0);
    match shaped {
        Some(w) if (w - gpui_width).abs() <= 1.5 => w,
        _ => gpui_width,
    }
}

/// `NumericUpDown` in the editor's theme: the field, 22 high, `width` wide, the text 5 in, without a spinner.
fn number_box(index: usize, number: &Number, window: &mut Window, cx: &mut Context<FormView>) -> gpui::Stateful<gpui::Div> {
    // `NumericUpDown`: leaving it or Enter writes its text back, which clears its undo steps.
    sharex_ui::text_undo::number_box(&number.input, cx);
    let focus = number.input.read(cx).focus_handle(cx);
    controls::field(&focus, window, cx)
        .id(SharedString::from(format!("form-number-{index}")))
        .flex_none()
        .w(controls::up(number.width))
        .h(controls::up(22.0))
        // The text 6 from the outer edge as `NumericUpDown` rounds it: 8 device pixels at 125%.
        .pl(controls::text_inset(6.0))
        // Focused, its outline takes the field's fill, not a text box's accent (measured on the reference at 100%, 125%
        // and 150%: #262626 all round, #454545 without the focus, #1407).
        .when(focus.is_focused(window), |d| d.border_color(hsla(c::FIELD)))
        .overflow_hidden()
        // Up and Down spin before the input's own keys; Enter over text that isn't a value puts the value back and goes
        // no further, as `NumericUpDown` handles it when its commit fails, so the dialog's OK doesn't take it.
        .capture_key_down(cx.listener(move |form, e: &gpui::KeyDownEvent, window, cx| {
            let up = match e.keystroke.key.as_str() {
                "up" => true,
                "down" => false,
                "enter" => {
                    let Some(number) = form.number_at(index) else { return };
                    let input = number.input.clone();
                    let shown = number.value.text();
                    if form.parse_number(index, input.read(cx).value().trim()).is_none() {
                        cx.stop_propagation();
                        input.set_text(shown, window, cx);
                    }
                    return;
                }
                _ => return,
            };
            cx.stop_propagation();
            form.spin(index, up, window, cx);
        }))
        .on_scroll(cx.listener(move |form, e: &gpui::ScrollEvent, window, cx| {
            let focused = form.number_at(index).is_some_and(|n| n.input.read(cx).focus_handle(cx).is_focused(window));
            let (_, dy) = sharex_ui::wheel::notches(e.delta, e.modifiers.shift);
            if focused && dy != 0.0 {
                cx.stop_propagation();
                form.spin(index, dy > 0.0, window, cx);
            }
        }))
        .child(
            div().flex_1().min_w_0().child(sharex_ui::text_menu::input(
                gpui::component::Sizable::with_size(sharex_ui::fields::input(&number.input), gpui::component::Size::XSmall),
                &number.input,
            )),
        )
}

impl Render for FormView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        if let Some(input) = self.focus_on_open.take() {
            input.update(cx, |s, cx| s.focus(window, cx));
        }
        self.measure_labels(window);
        let label_widths = self.label_widths.clone();
        let scale = window.scale_factor();
        // A label's `TextBlock`: one line, its height rounded up to device pixels.
        let label_height = sharex_ui::layout_round::round_up(12.0 * sharex_ui::Theme::get(cx).line_height, scale);
        let shown: Vec<usize> = (0..self.rows.len()).filter(|i| !self.rows[*i].hidden).collect();
        // The room above each shown row (the grid's spacing, or a stack's for a control stacked with the form), and with
        // the heights laid out last frame where each row starts and what the panel leaves under the last one.
        let spacings: Vec<f32> = shown.iter().enumerate().map(|(k, i)| if k == 0 { 0.0 } else { self.rows[*i].gap_before.unwrap_or(ROW_GAP) }).collect();
        // By row, not by place: a row hidden or shown (Export As's Lossless check) doesn't lend its height to the next.
        let heights: Option<Vec<f32>> = shown.iter().map(|i| self.heights.size(*i)).collect();
        let after_panel: Vec<bool> = shown.iter().map(|i| self.rows[*i].after_panel).collect();
        let placed = heights.as_deref().map(|h| row_offsets(h, &spacings, &after_panel, scale));
        // Each label column's grid, from the form's width laid out last frame: where its control column starts and how
        // wide it is, as Avalonia's `Grid` arranges an `Auto,*` grid. At 125% that column ends a device pixel before
        // or after the form's end by the label column's width, where a flex row ends at it (#1407).
        let form_width = self.width.size(0);
        let own = |section: usize, available: f32| sharex_ui::layout_round::auto_star(label_widths.get(section).copied().unwrap_or(0.0), COLUMN_GAP, available, scale);
        let grids: Vec<Option<sharex_ui::layout_round::AutoStar>> = (0..label_widths.len())
            .map(|section| {
                let width = form_width?;
                let available = if self.nested.contains(&section) { own(0, width).span } else { width };
                Some(own(section, available))
            })
            .collect();
        let rows: Vec<AnyElement> = shown
            .into_iter()
            .enumerate()
            .map(|(k, i)| {
                let control = self.control(i, window, cx);
                let gap = placed.as_ref().map_or(spacings[k], |(gaps, _, _)| gaps[k]);
                let row_start = placed.as_ref().map(|(_, starts, _)| starts[k]);
                let height = heights.as_ref().map(|h| h[k]);
                let row = match self.rows[i].label.clone() {
                    Some(label) => {
                        let section = self.rows[i].section;
                        let label_width = label_widths.get(section).copied().unwrap_or(0.0);
                        // The control's column starts after the label's and the spacing, the origin rounded (halves to
                        // even): at 125% 10px is 12 or 13 device pixels by the label column's width. It ends where the
                        // grid ends it, which can be a device pixel inside the form or past it.
                        let (column_gap, column_end) = match grids.get(section).copied().flatten().zip(form_width) {
                            Some((grid, width)) => (grid.start - label_width, if self.to_end.contains(&section) { 0.0 } else { width - grid.start - grid.width }),
                            None => (sharex_ui::layout_round::margin_at(label_width, COLUMN_GAP, scale), 0.0),
                        };
                        // The label is centred in its row (`VerticalAlignment.Center`), its origin rounded from the row's
                        // start, as Avalonia arranges it: at 150% 4.5 device pixels is 4 in one row and 5 in the next.
                        // Until the rows are measured, flex centres it.
                        let label = div().flex_none().w(px(label_width)).whitespace_nowrap().child(label);
                        let label = match row_start.zip(height) {
                            Some((s, h)) => label.self_start().mt(px(sharex_ui::layout_round::margin_at(s, ((h - label_height) / 2.0).max(0.0), scale))),
                            None => label,
                        };
                        div()
                            .relative()
                            .flex()
                            .items_center()
                            .child(label)
                            .child(div().flex_1().min_w_0().ml(px(column_gap)).mr(px(column_end)).flex().child(control))
                            .child(self.heights.probe(i, false))
                            .into_any_element()
                    }
                    None => div().relative().flex().child(control).child(self.heights.probe(i, false)).into_any_element(),
                };
                if gap != 0.0 { div().mt(px(gap)).child(row).into_any_element() } else { row }
            })
            .collect();
        let trailing = placed.as_ref().map_or(0.0, |(_, _, trailing)| *trailing);
        div().relative().flex().flex_col().pb(px(trailing)).children(rows).child(self.width.probe(0, true))
    }
}

/// Where a form's rows go at `scale`, as Avalonia arranges a panel's children: each row's slot starts at the sum of the
/// rows' heights (whole device pixels) and the spacings before it, unrounded, and its origin rounds to the nearest
/// device pixel (halves to even); the panel is as high as that sum rounded up. So at 125% a 6px spacing (7.5 device
/// pixels) after a 322 pixel plot is 7 or 8 by what came before it, and a 10px one leaves a device pixel more under the
/// last row now and then (#1087). Returns the gap to author above each row (0 above the first), each row's start, and
/// the room under the last row. A row `after_panel` follows the rows above it as a panel of their own, whose height
/// rounds up first. At 100% the gaps are the spacings and nothing is left under.
fn row_offsets(heights: &[f32], spacings: &[f32], after_panel: &[bool], scale: f32) -> (Vec<f32>, Vec<f32>, f32) {
    let s = f64::from(scale);
    let (mut offset, mut end) = (0.0_f64, 0.0_f64);
    let (mut gaps, mut starts) = (Vec::with_capacity(heights.len()), Vec::with_capacity(heights.len()));
    for (k, height) in heights.iter().enumerate() {
        let device = (f64::from(*height) * s).round();
        if after_panel.get(k).copied().unwrap_or(false) {
            offset = round_up_device(offset * s).max(end) / s;
        }
        offset += f64::from(spacings.get(k).copied().unwrap_or(0.0));
        let origin = if k == 0 { 0.0 } else { (offset * s).round_ties_even() };
        gaps.push(((origin - end) / s) as f32);
        starts.push((origin / s) as f32);
        end = origin + device;
        offset += device / s;
    }
    (gaps, starts, ((round_up_device(offset * s).max(end) - end) / s) as f32)
}

/// A desired size of `device` pixels rounded up to whole ones, past `f64` noise.
fn round_up_device(device: f64) -> f64 {
    if (device - device.round()).abs() < 1e-3 { device.round() } else { device.ceil() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replaced_form_image_waits_to_leave_the_atlas() {
        let image = || Arc::new(gpui::RenderImage::new([image::Frame::new(image::RgbaImage::new(1, 1))]));
        let mut shown = FormImage::default();
        shown.set(Some(image()));
        assert!(shown.retired.is_empty());
        shown.set(Some(image()));
        shown.set(None);
        assert!(shown.current().is_none());
        assert_eq!(shown.retired.len(), 2);
    }

    /// `row_offsets` in device pixels: the gaps, the starts and the room under the last row.
    fn device(heights: &[f32], spacings: &[f32], scale: f32) -> (Vec<f32>, Vec<f32>, f32) {
        let logical: Vec<f32> = heights.iter().map(|h| h / scale).collect();
        let (gaps, starts, trailing) = row_offsets(&logical, spacings, &[], scale);
        let d = |v: f32| (v * scale * 1000.0).round() / 1000.0;
        (gaps.into_iter().map(d).collect(), starts.into_iter().map(d).collect(), d(trailing))
    }

    #[test]
    fn rows_round_their_origins_from_the_unrounded_sum() {
        // Curves at 125%, as measured on the reference: the 28 device pixel channel row, the 322 pixel plot and the
        // hint, 6 apart (7.5): the plot at 35.5 -> 36, the hint at 22.4 + 6 + 257.6 + 6 = 292, 365 exactly, 7 under it.
        assert_eq!(device(&[28.0, 322.0, 20.0], &[0.0, 6.0, 6.0], 1.25), (vec![0.0, 8.0, 7.0], vec![0.0, 36.0, 365.0], 0.0));
        // Hue/Saturation's Preview check 10 (12.5) under a 174 pixel editor: at 186.5 -> 186, and the panel 226.5 high
        // rounds up to 227, a device pixel under the 40 pixel check.
        assert_eq!(device(&[174.0, 40.0], &[0.0, 10.0], 1.25), (vec![0.0, 12.0], vec![0.0, 186.0], 1.0));
        // The grid's 8px spacing is whole device pixels at 125% and 150%: rows as they are.
        assert_eq!(device(&[28.0, 28.0, 28.0], &[0.0, 8.0, 8.0], 1.25), (vec![0.0, 10.0, 10.0], vec![0.0, 38.0, 76.0], 0.0));
        assert_eq!(device(&[33.0, 33.0], &[0.0, 8.0], 1.5), (vec![0.0, 12.0], vec![0.0, 45.0], 0.0));
        // A row after a panel of its own starts from that panel's rounded-up height: 28 and 25 device pixels 6 apart end at
        // 60.5, a panel 61 high, and 18 under it is 83.5 -> 84; added on unrounded, 18 is 83.
        let rows = [28.0 / 1.25, 25.0 / 1.25, 40.0 / 1.25];
        let gap = |after: &[bool]| (row_offsets(&rows, &[0.0, 6.0, 18.0], after, 1.25).0[2] * 1.25).round();
        assert_eq!(gap(&[false, false, true]), 23.0);
        assert_eq!(gap(&[]), 22.0);
        // At 100% nothing moves.
        assert_eq!(row_offsets(&[22.0, 32.0, 22.0], &[0.0, 8.0, 10.0], &[], 1.0), (vec![0.0, 8.0, 10.0], vec![0.0, 30.0, 72.0], 0.0));
    }

    #[test]
    fn a_text_box_is_its_rounded_parts_or_its_minimum() {
        let d = |v: f32, s: f32| (v * s * 1000.0).round() / 1000.0;
        // Segoe UI 12 at 1.33: 15.96. The prompt's box: 20 at 100%, 24 device pixels at 125% and 32 at 150%.
        assert_eq!(controls::text_box_height(0.0, 12.0, 1.33, 1.0), 20.0);
        assert_eq!(d(controls::text_box_height(0.0, 12.0, 1.33, 1.25), 1.25), 24.0);
        assert_eq!(d(controls::text_box_height(0.0, 12.0, 1.33, 1.5), 1.5), 32.0);
        // The theme's 22px `MinHeight` wins: 28 and 33.
        assert_eq!(d(controls::text_box_height(22.0, 12.0, 1.33, 1.25), 1.25), 28.0);
        assert_eq!(d(controls::text_box_height(22.0, 12.0, 1.33, 1.5), 1.5), 33.0);
    }
}
