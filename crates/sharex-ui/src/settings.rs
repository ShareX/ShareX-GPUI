//! Settings windows (`ApplicationSettingsWindow`, `TaskSettingsWindow`, ...): a 220px sidebar with a search box
//! and the pages (`SettingsNavigation`), and the selected page: an accent title and cards (`Border.section-card`)
//! of rows. Pages are described as data and rebuilt on every render from the live settings, like ShareX's
//! `TaskSettingsPageBuilder`. Margins, paddings, control heights and title sizes are the
//! `ShareX.Density.Settings.*` values of `Theme::density`, so they follow the Settings windows spacing slider.

use crate::border::ScaledBorder;
use crate::fonts::TextFont as _;
use crate::color_picker::{ColorPicker, ColorPickerEvent};
use crate::combo::{self, ComboKeys};
use crate::dismiss::{popup, Align, Hanging};
use crate::escape::Escape;
use crate::scroll_bar::ScrollBarExt;
use crate::code_menu::CodeEntry;
use crate::numeric::{Decimal, NumberBox};
use crate::settings_nav::{self, TreeKey};
use crate::form::{check_box, compact_button, frame_input, hint, section_title, settings_text_box_for, text_box_frame_for};
use crate::{hsla, icon, Theme};
use gpui::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui::component::Sizable as _;
use gpui::{
    div, prelude::FluentBuilder, px, AnyElement, App, AppContext, Context, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window,
};
use sharex_theme::Rgba8;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use crate::text_undo::SetText as _;

type Get<T> = Rc<dyn Fn(&App) -> T>;
type Set<T> = Rc<dyn Fn(T, &mut App)>;
type Action = Rc<dyn Fn(&mut Window, &mut App)>;
/// What a combo box draws before option `i` ([`Row::leading`]).
pub type Leading = Rc<dyn Fn(usize, &mut Window, &mut App) -> Option<AnyElement>>;
type OnSelect = Rc<dyn Fn(&'static str, &mut App)>;
/// A number box's step up (`true`) or down, as its spinner's buttons do.
type OnStep = Rc<dyn Fn(bool, &mut Window, &mut App)>;
/// A row's content, built on render.
type Build = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// One row of a card.
pub enum Row {
    Check { label: SharedString, get: Get<bool>, set: Set<bool>, enabled: Option<Get<bool>> },
    /// `min_width` is `ComboBox.form-control`'s 250 unless the combo box sets its own `MinWidth`.
    /// `leading`: what an `ItemTemplate` draws before each option's text, 8px from it (the Language list's flags).
    Combo { label: Option<SharedString>, options: Vec<SharedString>, get: Get<usize>, set: Set<usize>, enabled: Option<Get<bool>>, min_width: f32, leading: Option<Leading> },
    /// `code_menu`: the box's variables menu ([`Row::code_menu`]). Without a label the box takes the card's width
    /// (a `TextBox` straight in the card's `StackPanel`).
    Text { label: Option<SharedString>, get: Get<String>, set: Set<String>, password: bool, code_menu: Option<Vec<CodeEntry>>, enabled: Option<Get<bool>> },
    /// A multi-line text box ([`Row::text_area`]).
    TextArea { label: Option<SharedString>, get: Get<String>, set: Set<String>, min_height: f32, enabled: Option<Get<bool>> },
    /// `step`: what a spinner button adds (`Increment`, 1 unless [`Row::step`] sets it). `single`: the setting is a
    /// `float` ([`Row::single`]). `read_back`: the box's binding reads the setting back after a change
    /// ([`Row::read_back`]).
    Number { label: SharedString, min: f64, max: f64, step: Decimal, single: bool, read_back: bool, get: Get<f64>, set: Set<f64>, suffix: Option<SharedString>, enabled: Option<Get<bool>> },
    /// A width and a height on one row ([`Row::size`]): the label, two number boxes with a `×` between them, and a
    /// `Button.compact` after them that resets both ([`Row::reset`]).
    Size { label: SharedString, width: NumberSpec, height: NumberSpec, reset: Option<(SharedString, Action)>, enabled: Option<Get<bool>> },
    /// `Button.compact`s in a row ([`Row::button`], [`Row::buttons`]).
    Buttons { buttons: Vec<(SharedString, Action)>, enabled: Option<Get<bool>> },
    /// A text box with buttons after it (`Grid ColumnDefinitions="*,Auto,Auto"`), like a path with Browse and Open.
    /// The box follows the value when a button changes it. `spacing`: the grid's `ColumnSpacing` (8 unless
    /// [`Row::column_spacing`] sets it). `height`: the box's height when the grid's row is taller than the box
    /// ([`Row::box_height`]).
    TextButtons { get: Get<String>, set: Set<String>, buttons: Vec<(SharedString, Action)>, spacing: f32, height: Option<f32>, enabled: Option<Get<bool>> },
    Hint(SharedString),
    /// A button showing the current value that opens a menu (`TaskMenu`, `TaskFlagsMenu`, `DestinationMenu`).
    Menu { label: Option<SharedString>, icon: Get<&'static str>, text: Get<SharedString>, menu: Rc<dyn Fn(&App) -> Vec<crate::flyout::FlyoutEntry>>, min_width: f32, context: bool, enabled: Option<Get<bool>> },
    /// A color (`ColorPickerDropdown`): a button with a swatch that opens the color picker under it. Changes apply
    /// live.
    Color { label: Option<SharedString>, get: Get<Rgba8>, set: Set<Rgba8>, enabled: Option<Get<bool>> },
    /// A row shown only while `visible` is true (`IsVisible` bindings).
    Visible { visible: Get<bool>, row: Box<Row> },
    /// A row with the text it shows that the settings search can't read from it ([`Row::search_text`]).
    Searched { texts: Vec<SharedString>, row: Box<Row> },
    /// A row with a tooltip on its label and control (`Row(label, editor, tooltip)`: `ToolTip.SetTip` on both).
    /// `when`: the tooltip shows only while it's true ([`Row::tooltip_when`]). `enabled`: whether a row built on render
    /// is enabled, which the row can't say itself ([`Row::tooltip_while_enabled`]).
    Tip { text: SharedString, when: Option<Get<bool>>, enabled: Option<Get<bool>>, row: Box<Row> },
    /// Anything else, built on render.
    Custom(Build),
    /// A label with anything built on render in the control column (`Row(label, control)` with a control the
    /// other rows don't cover, such as a preview `TextBlock`).
    LabeledCustom { label: SharedString, build: Build },
}

/// A number box's setting and its range ([`Row::Size`]).
pub struct NumberSpec {
    pub min: f64,
    pub max: f64,
    /// What a spinner button adds (`Increment`), with the scale a `decimal` keeps (`1.0` shows `151.0` after a step).
    pub step: Decimal,
    /// The setting is a `float` ([`Row::single`]).
    pub single: bool,
    /// The box's binding reads the setting back after a change ([`Row::read_back`]).
    pub read_back: bool,
    pub get: Get<f64>,
    pub set: Set<f64>,
}

/// The text a number box over `value` shows (`NumericUpDown.Text`).
fn number_text(value: f64, min: f64, max: f64, single: bool) -> String {
    let number = NumberBox::new(value, min, max);
    if single { number.single() } else { number }.text()
}

impl NumberSpec {
    /// `NumericUpDown.Increment`'s default, `1.0m`: one digit after the point.
    pub const DEFAULT_INCREMENT: Decimal = Decimal::with_scale(10, 1);

    /// The same spec with a binding that reads the setting back ([`Row::read_back`]).
    pub fn read_back(mut self) -> Self {
        self.read_back = true;
        self
    }

    /// The same spec stepping by Avalonia's default `Increment` ([`Row::default_increment`]).
    pub fn default_increment(mut self) -> Self {
        self.step = Self::DEFAULT_INCREMENT;
        self
    }

    /// The text its box shows now.
    fn text(&self, cx: &App) -> String {
        number_text((self.get)(cx), self.min, self.max, self.single)
    }

    /// An integer setting from `min` to `max`, stepped by 1.
    pub fn new(min: f64, max: f64, get: impl Fn(&App) -> f64 + 'static, set: impl Fn(f64, &mut App) + 'static) -> Self {
        Self { min, max, step: Decimal::whole(1), single: false, read_back: false, get: Rc::new(get), set: Rc::new(set) }
    }
}

impl Row {
    pub fn check(label: impl Into<SharedString>, get: impl Fn(&App) -> bool + 'static, set: impl Fn(bool, &mut App) + 'static) -> Self {
        Row::Check { label: label.into(), get: Rc::new(get), set: Rc::new(set), enabled: None }
    }

    pub fn combo(label: impl Into<SharedString>, options: Vec<SharedString>, get: impl Fn(&App) -> usize + 'static, set: impl Fn(usize, &mut App) + 'static) -> Self {
        Row::Combo { label: Some(label.into()), options, get: Rc::new(get), set: Rc::new(set), enabled: None, min_width: 250.0, leading: None }
    }

    /// A combo box's own `MinWidth` (130 on the Theme page) instead of the form's 250.
    pub fn min_width(self, width: f32) -> Self {
        match self {
            Row::Combo { label, options, get, set, enabled, leading, .. } => Row::Combo { label, options, get, set, enabled, min_width: width, leading },
            r => r,
        }
    }

    /// Draws `leading(i)` before each option of a combo box, in the box and in its list, 8px from the text (an
    /// `ItemTemplate`'s `StackPanel Orientation="Horizontal" Spacing="8"`).
    pub fn leading(self, leading: impl Fn(usize, &mut Window, &mut App) -> Option<AnyElement> + 'static) -> Self {
        match self {
            Row::Combo { label, options, get, set, enabled, min_width, .. } => {
                Row::Combo { label, options, get, set, enabled, min_width, leading: Some(Rc::new(leading)) }
            }
            r => r,
        }
    }

    pub fn text(label: impl Into<SharedString>, get: impl Fn(&App) -> String + 'static, set: impl Fn(String, &mut App) + 'static) -> Self {
        Row::Text { label: Some(label.into()), get: Rc::new(get), set: Rc::new(set), password: false, code_menu: None, enabled: None }
    }

    /// A text box without a label, across the card (a `TextBox` straight in the card's `StackPanel`, such as Region
    /// capture's custom info text under its check box).
    pub fn bare_text(get: impl Fn(&App) -> String + 'static, set: impl Fn(String, &mut App) + 'static) -> Self {
        Row::Text { label: None, get: Rc::new(get), set: Rc::new(set), password: false, code_menu: None, enabled: None }
    }

    /// A multi-line `TextBox.form-control` (`AcceptsReturn`, `TextWrapping = Wrap`, `MinHeight = min_height`): Enter
    /// adds a line, long lines wrap, and with ShareX's `TextBox` style (`VerticalContentAlignment = Center`) the lines
    /// sit in the middle of the box, which grows with them past `min_height` while the page scrolls
    /// ([`crate::text_area::VerticalContent::Center`]).
    pub fn text_area(label: impl Into<SharedString>, min_height: f32, get: impl Fn(&App) -> String + 'static, set: impl Fn(String, &mut App) + 'static) -> Self {
        Row::TextArea { label: Some(label.into()), get: Rc::new(get), set: Rc::new(set), min_height, enabled: None }
    }

    pub fn number(label: impl Into<SharedString>, min: f64, max: f64, get: impl Fn(&App) -> f64 + 'static, set: impl Fn(f64, &mut App) + 'static) -> Self {
        Row::Number { label: label.into(), min, max, step: Decimal::whole(1), single: false, read_back: false, get: Rc::new(get), set: Rc::new(set), suffix: None, enabled: None }
    }

    /// A width and a height on one row (`Grid ColumnDefinitions="180,130,Auto,130,Auto"`: the label, the width's
    /// `NumericUpDown`, a `×` and the height's), such as Application settings' Thumbnail size.
    pub fn size(label: impl Into<SharedString>, width: NumberSpec, height: NumberSpec) -> Self {
        Row::Size { label: label.into(), width, height, reset: None, enabled: None }
    }

    /// A `Button.compact` after a [`Row::size`]'s boxes, labelled `text`, that runs `action` (Reset, which puts both
    /// back to their defaults). The boxes then show what it stored, except one that was emptied while it already held
    /// that value: it stays empty, as C#'s does, since its binding pushes no value that didn't change (D079).
    pub fn reset(self, text: impl Into<SharedString>, action: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        match self {
            Row::Size { label, width, height, enabled, .. } => Row::Size { label, width, height, reset: Some((text.into(), Rc::new(action))), enabled },
            r => r,
        }
    }

    /// A number box's spinner step (`Increment`), as the shortest text of `step` (`0.1`, `5`).
    pub fn step(self, step: f64) -> Self {
        self.step_decimal(Decimal::from_f64(step))
    }

    /// A number box's spinner step as a `decimal`, which keeps its scale: a box stepping by `1.0` shows `151.0` where
    /// one stepping by `1` shows `151`. A `NumericUpDown` that sets no `Increment` takes Avalonia's default of `1.0m`
    /// ([`Row::default_increment`]).
    pub fn step_decimal(self, step: Decimal) -> Self {
        match self {
            Row::Number { label, min, max, single, read_back, get, set, suffix, enabled, .. } => Row::Number { label, min, max, step, single, read_back, get, set, suffix, enabled },
            r => r,
        }
    }

    /// A hint beside a number box, in the same row: a `TextBlock.hint` after the `NumericUpDown` in a
    /// `StackPanel Orientation="Horizontal" Spacing="5"` (Application settings > Upload's "0 disables the limit").
    /// The panel measures the hint at any width, so it stays on one line and isn't cut at the card's edge.
    pub fn suffix(self, text: impl Into<SharedString>) -> Self {
        match self {
            Row::Number { label, min, max, step, single, read_back, get, set, enabled, .. } => {
                Row::Number { label, min, max, step, single, read_back, get, set, suffix: Some(text.into()), enabled }
            }
            r => r,
        }
    }

    /// A number box that sets no `Increment`, so it takes Avalonia's default of `1.0m` and shows `151.0` after a step
    /// from 150 (every `NumericUpDown` in Application settings and Destination settings).
    pub fn default_increment(self) -> Self {
        self.step_decimal(NumberSpec::DEFAULT_INCREMENT)
    }

    /// A number box whose binding reads the setting back after a change (a view-model property such as
    /// `public decimal UploadLimit { get => Settings.UploadLimit; set => SetSetting(...) }`, which raises a change only
    /// when the stored `int` changed): a step that changes it replaces the box's value with the number the setting
    /// holds, so the box shows `13.0` after stepping from 12 and `13` once it is left ([`NumberBox::read_back`]). A
    /// bound value that keeps what it was given (Task and Destination settings) doesn't.
    pub fn read_back(self) -> Self {
        match self {
            Row::Number { label, min, max, step, single, get, set, suffix, enabled, .. } => Row::Number { label, min, max, step, single, read_back: true, get, set, suffix, enabled },
            r => r,
        }
    }

    /// A number box over a `float` setting, whose value the box takes as `(decimal)value` ([`NumberBox::single`]).
    pub fn single(self) -> Self {
        match self {
            Row::Number { label, min, max, step, read_back, get, set, suffix, enabled, .. } => Row::Number { label, min, max, step, single: true, read_back, get, set, suffix, enabled },
            r => r,
        }
    }

    pub fn button(label: impl Into<SharedString>, action: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Row::Buttons { buttons: vec![(label.into(), Rc::new(action))], enabled: None }
    }

    /// Several buttons in a row.
    pub fn buttons(buttons: Vec<(SharedString, Action)>) -> Self {
        Row::Buttons { buttons, enabled: None }
    }

    pub fn text_buttons(get: impl Fn(&App) -> String + 'static, set: impl Fn(String, &mut App) + 'static, buttons: Vec<(SharedString, Action)>) -> Self {
        Row::TextButtons { get: Rc::new(get), set: Rc::new(set), buttons, spacing: 8.0, height: None, enabled: None }
    }

    /// The space between a [`Row::TextButtons`] box and its buttons (the grid's `ColumnSpacing`).
    pub fn column_spacing(self, spacing: f32) -> Self {
        match self {
            Row::TextButtons { get, set, buttons, height, enabled, .. } => Row::TextButtons { get, set, buttons, spacing, height, enabled },
            r => r,
        }
    }

    /// The height of a [`Row::TextButtons`] box, which stretches to the grid's row: 40 where the window leaves its
    /// buttons the global `Button` style's `Height` of 40 (Task settings' `InputWithButton`), with the button centred.
    pub fn box_height(self, height: f32) -> Self {
        match self {
            Row::TextButtons { get, set, buttons, spacing, enabled, .. } => Row::TextButtons { get, set, buttons, spacing, height: Some(height), enabled },
            r => r,
        }
    }

    pub fn hint(text: impl Into<SharedString>) -> Self {
        Row::Hint(text.into())
    }

    /// [`Row::LabeledCustom`].
    pub fn labeled(label: impl Into<SharedString>, build: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        Row::LabeledCustom { label: label.into(), build: Rc::new(build) }
    }

    pub fn menu(
        label: Option<SharedString>,
        icon: impl Fn(&App) -> &'static str + 'static,
        text: impl Fn(&App) -> SharedString + 'static,
        min_width: f32,
        menu: impl Fn(&App) -> Vec<crate::flyout::FlyoutEntry> + 'static,
    ) -> Self {
        Row::Menu { label, icon: Rc::new(icon), text: Rc::new(text), menu: Rc::new(menu), min_width, context: false, enabled: None }
    }

    /// A [`Row::menu`] that opens a plain `ContextMenu` (34px items with padding 12,8, the accent on hover:
    /// [`crate::flyout::FlyoutMenu::context`]) rather than the compact menu of `compact-menu-item`s, as C#'s
    /// `TaskMenu` does. No change for other rows.
    pub fn context_menu(self) -> Self {
        match self {
            Row::Menu { label, icon, text, menu, min_width, enabled, .. } => Row::Menu { label, icon, text, menu, min_width, context: true, enabled },
            row => row,
        }
    }

    pub fn color(label: impl Into<SharedString>, get: impl Fn(&App) -> Rgba8 + 'static, set: impl Fn(Rgba8, &mut App) + 'static) -> Self {
        Row::Color { label: Some(label.into()), get: Rc::new(get), set: Rc::new(set), enabled: None }
    }

    /// Shows the row only while `visible` is true (`IsVisible` bindings).
    pub fn visible_when(self, visible: impl Fn(&App) -> bool + 'static) -> Self {
        Row::Visible { visible: Rc::new(visible), row: Box::new(self) }
    }

    /// Gives a row built on render ([`Row::Custom`], [`Row::LabeledCustom`]) the text it shows (labels, button
    /// text), which the settings search reads as it reads every control's text in the C# card.
    pub fn search_text(self, texts: impl IntoIterator<Item = impl Into<SharedString>>) -> Self {
        Row::Searched { texts: texts.into_iter().map(Into::into).collect(), row: Box::new(self) }
    }

    /// Shows `text` as the row's tooltip ([`Row::Tip`]).
    pub fn tooltip(self, text: impl Into<SharedString>) -> Self {
        Row::Tip { text: text.into(), when: None, enabled: None, row: Box::new(self) }
    }

    /// [`Row::tooltip`] for a row built on render ([`Row::Custom`]) that is enabled only while `enabled` is true: no
    /// tooltip while it is off, but the text stays its help text.
    pub fn tooltip_while_enabled(self, text: impl Into<SharedString>, enabled: impl Fn(&App) -> bool + 'static) -> Self {
        Row::Tip { text: text.into(), when: None, enabled: Some(Rc::new(enabled)), row: Box::new(self) }
    }

    /// [`Row::tooltip`] only while `when` is true (a `ToolTip.Tip` bound to a setting, null otherwise), whether the row
    /// is enabled or not: `BindDisabledTip` (`ToolTip.ShowOnDisabled`) uses it to say why a control is off.
    pub fn tooltip_when(self, text: impl Into<SharedString>, when: impl Fn(&App) -> bool + 'static) -> Self {
        Row::Tip { text: text.into(), when: Some(Rc::new(when)), enabled: None, row: Box::new(self) }
    }

    /// Whether the row's control is enabled now ([`Row::enabled_when`]). Rows built on render count as enabled.
    fn is_enabled(&self, cx: &App) -> bool {
        match self {
            Row::Check { enabled, .. }
            | Row::Combo { enabled, .. }
            | Row::Text { enabled, .. }
            | Row::TextArea { enabled, .. }
            | Row::Number { enabled, .. }
            | Row::Size { enabled, .. }
            | Row::Buttons { enabled, .. }
            | Row::TextButtons { enabled, .. }
            | Row::Menu { enabled, .. }
            | Row::Color { enabled, .. } => enabled.as_ref().is_none_or(|e| e(cx)),
            Row::Tip { enabled: Some(enabled), row, .. } => enabled(cx) && row.is_enabled(cx),
            Row::Visible { row, .. } | Row::Searched { row, .. } | Row::Tip { row, .. } => row.is_enabled(cx),
            _ => true,
        }
    }

    /// Whether the row is a check box, which is only as wide as its content ([`crate::form::check_box_with`]).
    fn is_check(&self) -> bool {
        match self {
            Row::Check { .. } => true,
            Row::Visible { row, .. } | Row::Searched { row, .. } | Row::Tip { row, .. } => row.is_check(),
            _ => false,
        }
    }

    fn is_visible(&self, cx: &App) -> bool {
        match self {
            Row::Visible { visible, row } => visible(cx) && row.is_visible(cx),
            Row::Searched { row, .. } | Row::Tip { row, .. } => row.is_visible(cx),
            _ => true,
        }
    }

    /// Enables the row only while `enabled` is true (`IsEnabled` bindings, and `EnabledCard`, which disables a card's
    /// controls while a hotkey inherits its section). It replaces any condition the row had, so give the whole one.
    /// A disabled row keeps its label's colour: an Avalonia `TextBlock` has no disabled look. Rows built on render
    /// ([`Row::Custom`], [`Row::LabeledCustom`], [`Row::Hint`]) are left as they are.
    pub fn enabled_when(self, enabled: impl Fn(&App) -> bool + 'static) -> Self {
        self.with_enabled(Rc::new(enabled))
    }

    fn with_enabled(self, enabled: Get<bool>) -> Self {
        let e = Some(enabled.clone());
        match self {
            Row::Check { label, get, set, .. } => Row::Check { label, get, set, enabled: e },
            Row::Combo { label, options, get, set, min_width, leading, .. } => Row::Combo { label, options, get, set, enabled: e, min_width, leading },
            Row::Menu { label, icon, text, menu, min_width, context, .. } => Row::Menu { label, icon, text, menu, min_width, context, enabled: e },
            Row::Text { label, get, set, password, code_menu, .. } => Row::Text { label, get, set, password, code_menu, enabled: e },
            Row::TextArea { label, get, set, min_height, .. } => Row::TextArea { label, get, set, min_height, enabled: e },
            Row::Number { label, min, max, step, single, read_back, get, set, suffix, .. } => Row::Number { label, min, max, step, single, read_back, get, set, suffix, enabled: e },
            Row::Size { label, width, height, reset, .. } => Row::Size { label, width, height, reset, enabled: e },
            Row::Buttons { buttons, .. } => Row::Buttons { buttons, enabled: e },
            Row::Color { label, get, set, .. } => Row::Color { label, get, set, enabled: e },
            Row::TextButtons { get, set, buttons, spacing, height, .. } => Row::TextButtons { get, set, buttons, spacing, height, enabled: e },
            Row::Visible { visible, row } => Row::Visible { visible, row: Box::new(row.with_enabled(enabled)) },
            Row::Searched { texts, row } => Row::Searched { texts, row: Box::new(row.with_enabled(enabled)) },
            Row::Tip { text, when, enabled: own, row } => Row::Tip { text, when, enabled: own, row: Box::new(row.with_enabled(enabled)) },
            r => r,
        }
    }

    pub fn password(self) -> Self {
        match self {
            Row::Text { label, get, set, code_menu, enabled, .. } => Row::Text { label, get, set, password: true, code_menu, enabled },
            r => r,
        }
    }

    /// Gives a text box a code menu of `entries` ([`crate::text_menu::TextBoxMenu::code_menu`]): a name pattern box's
    /// variables, which open when the box gets the focus or is clicked.
    pub fn code_menu(self, entries: Vec<CodeEntry>) -> Self {
        match self {
            Row::Text { label, get, set, password, enabled, .. } => Row::Text { label, get, set, password, code_menu: Some(entries), enabled },
            r => r,
        }
    }

    /// The name screen readers read for the row's control: its label, which the C# app leaves unlinked (its combo
    /// boxes, text boxes, sliders and number boxes have no name). A check box is named after its own text.
    pub(crate) fn control_name(&self) -> SharedString {
        match self {
            Row::Check { label, .. } | Row::Number { label, .. } | Row::Size { label, .. } => label.clone(),
            Row::Combo { label, .. } | Row::Text { label, .. } | Row::TextArea { label, .. } | Row::Menu { label, .. } | Row::Color { label, .. } => label.clone().unwrap_or_default(),
            Row::Visible { row, .. } | Row::Searched { row, .. } | Row::Tip { row, .. } => row.control_name(),
            _ => SharedString::default(),
        }
    }

    fn label(&self) -> Option<&str> {
        match self {
            Row::Check { label, .. } | Row::Number { label, .. } | Row::Size { label, .. } | Row::LabeledCustom { label, .. } => Some(label),
            Row::Combo { label, .. } | Row::Text { label, .. } | Row::TextArea { label, .. } | Row::Menu { label, .. } | Row::Color { label, .. } => label.as_deref(),
            Row::Hint(t) => Some(t),
            Row::Visible { row, .. } | Row::Searched { row, .. } | Row::Tip { row, .. } => row.label(),
            _ => None,
        }
    }

    /// The row's text that the settings search reads (`SettingsSearch.GetDisplayedSearchText`: the `Text`, `Content`,
    /// `Header` and `Watermark` of every control, a `TextBox`'s text left out, and the titles of a combo box's items).
    /// So a label, a check box's text, a hint, a button's text and a combo box's options; with `cx`, also the value a
    /// number box shows (`NumericUpDown.Text`) and a menu button's value (its `TextBlock`), which change with the
    /// settings. A tooltip isn't read (`ToolTip.Tip` is none of those properties), nor is a hidden row's visibility:
    /// only an availability container hides text from the search, and the pages leave those rows out instead.
    fn search_texts(&self, cx: Option<&App>, out: &mut Vec<String>) {
        match self {
            Row::Visible { row, .. } | Row::Tip { row, .. } => return row.search_texts(cx, out),
            Row::Searched { texts, row } => {
                out.extend(texts.iter().map(|t| t.to_string()));
                return row.search_texts(cx, out);
            }
            _ => {}
        }
        out.extend(self.label().map(str::to_string));
        match self {
            Row::Combo { options, .. } => out.extend(options.iter().map(|o| o.to_string())),
            Row::Number { min, max, single, get, suffix, .. } => {
                if let Some(cx) = cx {
                    out.push(number_text(get(cx), *min, *max, *single));
                }
                out.extend(suffix.as_ref().map(|s| s.to_string()));
            }
            Row::Size { width, height, reset, .. } => {
                if let Some(cx) = cx {
                    for spec in [width, height] {
                        out.push(spec.text(cx));
                    }
                }
                // The `×` is a `TextBlock` of its own, which C#'s search reads too.
                out.push(CROSS.to_string());
                out.extend(reset.as_ref().map(|(l, _)| l.to_string()));
            }
            Row::Buttons { buttons, .. } | Row::TextButtons { buttons, .. } => out.extend(buttons.iter().map(|(l, _)| l.to_string())),
            Row::Menu { text, .. } => out.extend(cx.map(|cx| text(cx).to_string())),
            _ => {}
        }
    }
}

/// A card with an optional title.
pub struct Card {
    pub title: Option<SharedString>,
    pub rows: Vec<Row>,
    /// Width of the label column of labeled rows (`Grid ColumnDefinitions="190,*"`).
    pub label_width: f32,
    /// Rows straight on the page, without the card's frame (a page's `TextBlock.hint` above its cards).
    pub bare: bool,
    /// Space between the rows (the card's `StackPanel Spacing`, 4 unless the card sets its own).
    pub spacing: f32,
    /// Text of custom rows that the settings search finds (`SettingsSearch` indexes every text in the card).
    pub search_terms: Vec<SharedString>,
    /// A hotkey's "Override ... settings" card (`Border.override-card`) rather than a `section-card`.
    pub override_card: bool,
}

impl Card {
    pub fn new(title: impl Into<SharedString>, rows: Vec<Row>) -> Self {
        Self { title: Some(title.into()), rows, label_width: 190.0, bare: false, spacing: 4.0, search_terms: Vec::new(), override_card: false }
    }

    pub fn untitled(rows: Vec<Row>) -> Self {
        Self { title: None, rows, label_width: 190.0, bare: false, spacing: 4.0, search_terms: Vec::new(), override_card: false }
    }

    /// The card of a hotkey's "Override ... settings" check box (`OverrideCard`, `Border.override-card`): outlined in
    /// `Accent.Border`, with a fixed 12,8 padding that doesn't follow the settings spacing, 8 above the next card.
    pub fn override_card(rows: Vec<Row>) -> Self {
        Self { override_card: true, ..Self::untitled(rows) }
    }

    /// Rows laid out on the page itself, 8px above the next card, with no card around them.
    pub fn bare(rows: Vec<Row>) -> Self {
        Self { bare: true, ..Self::untitled(rows) }
    }

    pub fn label_width(mut self, width: f32) -> Self {
        self.label_width = width;
        self
    }

    /// The space between the rows (`StackPanel Spacing`).
    pub fn spacing(mut self, spacing: f32) -> Self {
        self.spacing = spacing;
        self
    }

    /// Text shown by custom rows, for the settings search.
    pub fn search_terms(mut self, terms: Vec<SharedString>) -> Self {
        self.search_terms = terms;
        self
    }

    /// Whether the card is a search panel (`SettingsSearch.IsPanel`: every `section-card` and `override-card`). Rows
    /// on the page itself ([`Card::bare`], a `TextBlock.hint` above the cards) aren't: the search neither reads nor
    /// hides them.
    fn is_panel(&self) -> bool {
        !self.bare
    }

    /// The card's text that the settings search reads: its title, its rows' text ([`Row::search_texts`]) and the text
    /// of its custom rows. Without `cx`, only the text that doesn't follow the settings' values.
    fn search_texts(&self, cx: Option<&App>) -> Vec<String> {
        let mut out: Vec<String> = self.title.iter().map(|t| t.to_string()).collect();
        for row in &self.rows {
            row.search_texts(cx, &mut out);
        }
        out.extend(self.search_terms.iter().map(|t| t.to_string()));
        out
    }
}

/// Which cards of a page titled `title` a search for `terms` shows, from each card's panel flag and search text
/// (`SettingsSearch.Apply`): a panel shows when every term is in the page title or the panel's text (`Matches(pageTitle
/// + " " + panelSearchText, query)`), with the matcher the page list uses ([`settings_nav::matches_terms`]). So a query
/// that matches the title shows every card, an empty query shows them all, and rows that aren't a panel always show.
/// A card that isn't available (`isAvailable`) isn't on the page at all: the pages leave it out.
fn shown_cards(title: &str, cards: &[(bool, Vec<String>)], terms: &[String]) -> Vec<bool> {
    cards.iter().map(|(panel, texts)| !panel || settings_nav::matches_terms(terms, std::iter::once(title).chain(texts.iter().map(String::as_str)))).collect()
}

/// The margin to author under a page's title row so the first card starts where Avalonia puts it: the title's desired
/// size is its row (the taller of the rounded line and icon, `line` and `icon`) with its bottom `margin` added, rounded
/// up as a whole (`Layoutable.MeasureCore`), where GPUI rounds the margin on its own, half toward zero. At 125% the 14px
/// margin is 17.5 device pixels under a 40 pixel title: the card is 58 below the title's top in the reference, and was 57
/// here (#1436).
fn title_bottom_margin(line: f32, icon: f32, margin: f32, scale: f32) -> f32 {
    let row = line.max(icon);
    crate::layout_round::round_up(row + margin, scale) - row
}

/// Whether a page whose title is `title`, with its panels' search texts `panels`, matches every term: the text the
/// page list searches is the title and the text of every available panel (`UpdateSearchText(string.Join(' ',
/// pageSearchText))`).
fn page_matches(title: &str, panels: &[Vec<String>], terms: &[String]) -> bool {
    settings_nav::matches_terms(terms, std::iter::once(title).chain(panels.iter().flatten().map(String::as_str)))
}

/// What the card filter last decided for the selected page, which stands until the query, the page or what the page
/// offers changes, as the C# window filters only when the query or the selected page changes, or a page asks for it
/// because what it offers changed (`RefreshSettingsSearch` after the image format changes). A change of a value the
/// search reads (a number, a menu's value) doesn't hide the card being edited.
struct CardFilter {
    query: String,
    page: &'static str,
    /// The page's cards' text that doesn't follow the settings' values ([`Card::search_texts`] without `cx`).
    offered: Vec<(bool, Vec<String>)>,
    shown: Vec<bool>,
}

pub struct Page {
    pub id: &'static str,
    /// Nesting in the navigation tree: 0 for top pages, 1 for their children.
    pub level: u8,
    pub icon: &'static str,
    pub title: SharedString,
    pub cards: Vec<Card>,
}

impl Page {
    /// Whether every term of a query ([`settings_nav::terms`]) is in the page's text: its title and the search text of
    /// each of its panels ([`page_matches`]).
    fn matches(&self, terms: &[String], cx: &App) -> bool {
        if terms.is_empty() {
            return true;
        }
        let panels: Vec<Vec<String>> = self.cards.iter().filter(|c| c.is_panel()).map(|c| c.search_texts(Some(cx))).collect();
        page_matches(&self.title, &panels, terms)
    }
}

/// Brings a settings text box into view when it takes the focus.
fn reveal_input(state: &Entity<InputState>, cx: &App) -> impl IntoElement + use<> {
    crate::focus::reveal(&state.read(cx).focus_handle(cx))
}

/// A settings window's contents: rebuilt from `pages` on every render.
pub struct SettingsView {
    pages: Rc<dyn Fn(&App) -> Vec<Page>>,
    selected: &'static str,
    search: Entity<InputState>,
    open_combo: Option<String>,
    /// The menu open from a `Row::Menu`, by row key.
    open_menu: Option<(String, Entity<crate::flyout::FlyoutMenu>)>,
    /// The color picker open from a `Row::Color`, by row key.
    open_color: Option<(String, Entity<ColorPicker>, Subscription)>,
    /// Where each `Row::Color` button was last painted, in window coordinates, so its popup can open below it or,
    /// without room there, above it (Avalonia's `Popup` placement).
    color_buttons: Rc<std::cell::RefCell<HashMap<String, gpui::Bounds<gpui::Pixels>>>>,
    inputs: HashMap<String, (Entity<InputState>, Subscription)>,
    /// The states of the `Row::TextArea` boxes, by row key.
    text_areas: HashMap<String, (Entity<TextareaState>, Subscription)>,
    /// The stored value each `Row::TextButtons` box last showed, by row key.
    synced: HashMap<String, String>,
    /// The value of each `Row::Number` box, by row key.
    numbers: HashMap<String, Rc<RefCell<NumberBox>>>,
    focus: FocusHandle,
    /// Each page's scroll position ([`PageScrolls`]), which a control focused with Tab is brought into view in.
    page_scrolls: PageScrolls,
    _search_subscription: Subscription,
    on_change: Rc<dyn Fn(&mut App)>,
    /// Top margin of section titles: 4 in Application settings, 1 in Task settings.
    pub section_title_top: f32,
    /// The vertical margin of hints ([`Row::Hint`]) and of `Button.compact`s ([`Row::Buttons`]): 0 in Application
    /// settings, 4 in Task settings, whose `TextBlock.hint` and `Button.compact` styles set `Margin="0,4"`.
    pub compact_margin: f32,
    /// The space between [`Row::Buttons`]: 8 in Application settings, 6 in Task settings (`ButtonRow`'s spacing).
    pub button_spacing: f32,
    /// The densities of a window whose styles are fixed numbers rather than `ShareX.Density.Settings.*` resources
    /// (Destination settings), so the settings windows spacing doesn't change it. The theme's when none.
    pub density: Option<sharex_theme::Density>,
    /// The page's `MaxWidth`, without its margin. With it the page is as wide as its widest row up to that width, at the
    /// left (`HorizontalAlignment.Left`), and its cards stretch to that width; without it the cards fill the page.
    pub max_page_width: Option<f32>,
    /// Whether the navigation shows the pages' icons. Without it (`SettingsNavigationItem` made with no icon) only the
    /// page title shows one.
    pub nav_icons: bool,
    /// Runs when a page is picked in the navigation, with its id (`SelectedNavigationItem`'s setter).
    pub on_select: Option<OnSelect>,
    /// The text of the status banner above the pages (`StatusMessage`, `IsVisible="{Binding HasStatusMessage}"`), shown
    /// while it is not empty.
    pub status: Option<Rc<dyn Fn(&App) -> String>>,
    /// How long the window has been busy, while it is (`IsBusy`): the banner shows the indeterminate bar left of its
    /// text for that long.
    pub busy: Option<Rc<dyn Fn(&App) -> Option<std::time::Duration>>>,
    /// The page a pick of each page selects, when it isn't that page (`TaskSettingsViewModel.SelectedNavigationItem`
    /// selects the default task's General and Upload's first child). The list's keyboard stays on the page picked.
    pub redirect: Option<Rc<dyn Fn(&'static str) -> &'static str>>,
    /// The page a search picked, and the search: it stays listed while the search is the same, as the C# window
    /// matches a search once, even if the hook changed the text that matched (`SettingsSearch.Apply`).
    search_pick: Option<(String, &'static str)>,
    /// The parents whose pages are hidden (`IsExpanded` off). Every parent starts expanded in each window.
    collapsed: HashSet<&'static str>,
    /// The page the list's keyboard is on, when it isn't the selected one: a press on a parent's chevron focuses that
    /// parent without selecting it, and the arrow keys go on from there.
    nav_focus: Option<&'static str>,
    /// Whether the list's focus came from a press on a page's row or chevron, which in Avalonia leaves the focus inside
    /// the item rather than on it: the first Left or keypad - on an expanded parent then only focuses it
    /// ([`settings_nav::still_pressed`]). A key that moves to an item, or the list losing the focus, ends it.
    nav_pressed: bool,
    /// Whether the navigation list had the keyboard focus at the last render.
    nav_had_focus: bool,
    /// The page list's focus handle ([`crate::focus::list_focus`]), from the last render.
    nav_handle: Option<FocusHandle>,
    /// The page the list scrolls to on its next render, once the rows it shows are known.
    reveal: Option<&'static str>,
    /// What closing the window runs first (set with [`SettingsView::on_close`]): the caption's close button and
    /// Escape both go through it.
    closing: Option<Closing>,
    /// Which of the selected page's cards the search shows ([`SettingsView::cards_shown`]).
    card_filter: Option<CardFilter>,
    /// The rows of each card whose spacing falls between device pixels, by card key, for the gaps Avalonia's
    /// `StackPanel` leaves ([`crate::layout_round::Measured`]).
    card_rows: HashMap<String, crate::layout_round::Measured>,
}

type Closing = Rc<dyn Fn(&mut Window, &mut App) -> bool>;

/// The scroll position of each page of a settings window. Every C# page is a `ScrollViewer` of its own, made with the
/// window and hidden while another page shows (`TaskSettingsWindow.SelectPage`, the `IsVisible` bindings of
/// `ApplicationSettingsWindow`), so a page opens at the top the first time it shows, and where it was left when it
/// shows again, until the window closes. When the search hides cards, the page is shorter and its offset is clamped to
/// it, and it stays there when they come back, as the `ScrollViewer` coerces its offset: GPUI clamps the handle's offset
/// the same way when it lays the page out.
#[derive(Default)]
struct PageScrolls(HashMap<&'static str, gpui::ScrollHandle>);

impl PageScrolls {
    /// The scroll position of the page `id`: at the top the first time.
    fn page(&mut self, id: &'static str) -> gpui::ScrollHandle {
        self.0.entry(id).or_default().clone()
    }
}

impl SettingsView {
    /// Runs `closing` when the window is asked to close, by its caption's close button, the system or Escape; the
    /// window closes only when it returns true (`on_window_should_close`).
    pub fn on_close(&mut self, window: &mut Window, cx: &App, closing: impl Fn(&mut Window, &mut App) -> bool + 'static) {
        let closing: Closing = Rc::new(closing);
        self.closing = Some(closing.clone());
        window.on_window_should_close(cx, move |window, cx| closing(window, cx));
    }

    /// `OnWindowKeyDown`: Escape closes the open combo box list or menu, then the window, whatever has the focus.
    /// An open color picker doesn't take it: the C# window closes with its color popup open.
    fn key_down(&mut self, e: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // No control has the focus (Enter collapsed the parent of the page the list was on, or a card the search hid
        // took the focus with it): an arrow key goes to the first tab stop, the search box, as Avalonia's keyboard
        // navigation does from no focused element (`TabNavigation.GetNextTab(owner, goDownOnly: true)`, focused with
        // `NavigationMethod.Directional`, so with the adorner).
        if self.focus.is_focused(window) && no_focus_arrow(&e.keystroke.key) {
            crate::focus::advance_directional(window, cx);
            cx.stop_propagation();
            return;
        }
        let popup_open = self.open_combo.is_some() || self.open_menu.is_some();
        // An editor over the page (a clipboard format) is a row's own view, which handles Escape itself.
        match crate::escape::route(&e.keystroke.key, crate::escape::blocked(window, cx), popup_open, false) {
            Escape::ClosePopup => {
                // As a press outside it closes it (the dismiss layer).
                (self.on_change)(cx);
                self.open_combo = None;
                self.open_menu = None;
                cx.notify();
            }
            Escape::CloseWindow => {
                self.close_color_picker(cx);
                let closing = self.closing.clone();
                crate::escape::close_window(window, cx, move |window, cx| closing.is_none_or(|closing| closing(window, cx)));
            }
            Escape::Ignore | Escape::CloseModal => return,
        }
        cx.stop_propagation();
    }

    /// `on_change` runs after every change (to save, refresh menus, ...).
    pub fn new(pages: impl Fn(&App) -> Vec<Page> + 'static, on_change: impl Fn(&mut App) + 'static, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let pages: Rc<dyn Fn(&App) -> Vec<Page>> = Rc::new(pages);
        // The first page with content (the default task settings open on Notifications, not the empty General).
        let all = pages(cx);
        let first = all.iter().find(|p| !p.cards.is_empty()).or(all.first()).map(|p| p.id).unwrap_or("");
        let search = cx.new(|cx| InputState::new(window, cx));
        let sub = cx.subscribe(&search, |view: &mut Self, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                // Each change of the query filters the list again (`QueueFilterUpdate`), expanding parents as it goes.
                view.expand_for_search(cx);
                cx.notify();
            }
        });
        Self {
            pages,
            selected: first,
            search,
            open_combo: None,
            open_menu: None,
            open_color: None,
            color_buttons: Rc::default(),
            inputs: HashMap::new(),
            text_areas: HashMap::new(),
            synced: HashMap::new(),
            numbers: HashMap::new(),
            focus: crate::focus::initial_focus(window, cx),
            page_scrolls: PageScrolls::default(),
            _search_subscription: sub,
            on_change: Rc::new(on_change),
            section_title_top: 4.0,
            compact_margin: 0.0,
            button_spacing: 8.0,
            density: None,
            max_page_width: None,
            nav_icons: true,
            on_select: None,
            status: None,
            busy: None,
            redirect: None,
            search_pick: None,
            collapsed: HashSet::new(),
            nav_focus: None,
            nav_pressed: false,
            nav_had_focus: false,
            nav_handle: None,
            reveal: None,
            closing: None,
            card_filter: None,
            card_rows: HashMap::new(),
        }
    }

    /// The pages, their levels, and which pages the query lists ([`settings_nav::listed`]): a page that matches every
    /// term, or that a search picked while the query is the same ([`SettingsView::search_pick`]), or that has a listed
    /// child.
    fn listed(&self, pages: &[Page], query: &str, cx: &App) -> (Vec<u8>, Vec<bool>) {
        let terms = settings_nav::terms(query);
        let trimmed = query.trim();
        let levels: Vec<u8> = pages.iter().map(|p| p.level).collect();
        let matches: Vec<bool> = pages
            .iter()
            .map(|pg| pg.matches(&terms, cx) || self.search_pick.as_ref().is_some_and(|(q, id)| q == trimmed && *id == pg.id))
            .collect();
        let listed = settings_nav::listed(&levels, &matches);
        (levels, listed)
    }

    /// Which of `page`'s cards the search for `query` shows ([`shown_cards`]), filtered again only when the query, the
    /// page or what the page offers changed since the last time ([`CardFilter`]).
    fn cards_shown(&mut self, page: &Page, query: &str, cx: &App) -> Vec<bool> {
        let offered: Vec<(bool, Vec<String>)> = page.cards.iter().map(|c| (c.is_panel(), c.search_texts(None))).collect();
        if let Some(f) = &self.card_filter
            && f.query == query
            && f.page == page.id
            && f.offered == offered
        {
            return f.shown.clone();
        }
        let texts: Vec<(bool, Vec<String>)> = page.cards.iter().map(|c| (c.is_panel(), c.search_texts(Some(cx)))).collect();
        let shown = shown_cards(&page.title, &texts, &settings_nav::terms(query));
        self.card_filter = Some(CardFilter { query: query.to_string(), page: page.id, offered, shown: shown.clone() });
        shown
    }

    /// Filters the list for the query (`SettingsNavigationItem.ApplyFilter`): a parent with a listed child is
    /// expanded while the query isn't empty. The C# list runs it when the query or the selected page changes.
    fn expand_for_search(&mut self, cx: &App) {
        let query = self.search.read(cx).value().to_string();
        if query.trim().is_empty() {
            return;
        }
        let pages = (self.pages)(cx);
        let (levels, listed) = self.listed(&pages, &query, cx);
        for p in settings_nav::expanded_by_search(&levels, &listed) {
            self.collapsed.remove(pages[p].id);
        }
    }

    /// Collapses or expands the parent `id` (the chevron, Left, Right, Enter, double-click, a screen reader). When the
    /// list's keyboard was on one of the pages it hides, the focus leaves the list, as Avalonia drops the focus of a
    /// control that is hidden.
    fn set_expanded(&mut self, id: &'static str, expanded: bool, window: &mut Window, cx: &mut Context<Self>) {
        if expanded {
            self.collapsed.remove(id);
        } else if self.collapsed.insert(id) {
            let pages = (self.pages)(cx);
            let levels: Vec<u8> = pages.iter().map(|p| p.level).collect();
            let on = self.nav_focus.unwrap_or(self.selected);
            let parent = pages.iter().position(|p| p.id == id);
            let hidden = pages.iter().position(|p| p.id == on).is_some_and(|mut at| {
                while let Some(p) = settings_nav::parent(&levels, at) {
                    if Some(p) == parent {
                        return true;
                    }
                    at = p;
                }
                false
            });
            if hidden && self.nav_handle.as_ref().is_some_and(|h| h.is_focused(window)) {
                self.nav_focus = None;
                window.focus(&self.focus, cx);
            }
        }
        cx.notify();
    }

    pub fn select(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let target = self.redirect.as_ref().map_or(id, |r| r(id));
        let changed = target != self.selected;
        // A page listed by the search when it's picked stays listed as a searched one does, whatever the hook changes.
        // One the search doesn't list (a link to another page) is filtered as usual.
        let search = self.search.read(cx).value().to_string();
        let query = search.trim().to_string();
        let listed = {
            let pages = (self.pages)(cx);
            let (_, listed) = self.listed(&pages, &search, cx);
            pages.iter().position(|p| p.id == target).is_some_and(|i| listed[i])
        };
        self.search_pick = (!query.is_empty() && listed).then_some((query, target));
        self.selected = target;
        self.nav_focus = (target != id).then_some(id);
        self.reveal = Some(id);
        self.open_combo = None;
        self.close_color_picker(cx);
        if let Some(on_select) = self.on_select.clone() {
            on_select(target, cx);
        }
        // A new selected page filters the list again, as the C# list does (`SelectedItem` changed).
        if changed {
            self.expand_for_search(cx);
        }
        cx.notify();
    }

    /// Closes the color picker; the color it closes with becomes a recent color (`ColorPickerPanel.OnHostPopupClosed`).
    fn close_color_picker(&mut self, cx: &mut App) {
        if let Some((_, picker, _)) = self.open_color.take() {
            let (color, original) = {
                let p = picker.read(cx);
                (p.color(), p.original())
            };
            if color != original {
                crate::color_picker::add_recent_color(color, cx);
            }
        }
    }

    fn open_color_picker(&mut self, key: String, color: Rgba8, set: Set<Rgba8>, window: &mut Window, cx: &mut Context<Self>) {
        self.close_color_picker(cx);
        let picker = cx.new(|cx| ColorPicker::new(color, window, cx));
        let on_change = self.on_change.clone();
        let sub = cx.subscribe_in(&picker, window, move |v: &mut Self, _, e: &ColorPickerEvent, _, cx| match *e {
            ColorPickerEvent::Changed(c) => {
                set(c, cx);
                on_change(cx);
                cx.notify();
            }
            ColorPickerEvent::PickFromScreen => {
                v.close_color_picker(cx);
                cx.notify();
                let (set, on_change) = (set.clone(), on_change.clone());
                crate::color_picker::pick_screen_color(cx, move |picked, cx| {
                    if let Some(c) = picked {
                        set(c, cx);
                        on_change(cx);
                        crate::color_picker::add_recent_color(c, cx);
                        cx.refresh_windows();
                    }
                });
            }
        });
        self.open_color = Some((key, picker, sub));
    }

    /// A text input bound to a row, created once and kept while the page shows. `stored` reads the row's value as the
    /// box shows it, so what typing stored counts as shown ([`stored_changed`]).
    /// `on_enter` runs on Enter (a number box's commit).
    #[allow(clippy::too_many_arguments)]
    fn input(&mut self, key: &str, value: String, set: Set<String>, stored: Get<String>, password: bool, on_enter: Option<Rc<dyn Fn()>>, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some((state, _)) = self.inputs.get(key) {
            return state.clone();
        }
        let state = cx.new(|cx| InputState::new(window, cx).default_value(value).masked(password));
        let on_change = self.on_change.clone();
        let k = key.to_string();
        let sub = cx.subscribe(&state, move |view, state, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                let v = state.read(cx).value().to_string();
                set(v, cx);
                typed(&mut view.synced, &k, stored(cx));
                on_change(cx);
                // Rows built from the value (a preview of a typed path) show it as it is typed.
                cx.notify();
            } else if let (InputEvent::PressEnter { .. }, Some(on_enter)) = (e, &on_enter) {
                on_enter();
                cx.notify();
            }
        });
        self.inputs.insert(key.to_string(), (state.clone(), sub));
        state
    }

    /// Whether the box at `key` should show its stored value because it changed since the box last showed it (its
    /// section was turned on, so it shows the hotkey's own value, or another row or window wrote it). While the box is
    /// being edited (focused in the active window) the change waits, so it is applied once the box loses the focus or
    /// its window is deactivated. What typing stores counts as shown ([`typed`]), so a box whose text is stored in
    /// another form (an extension list, a number) isn't rewritten under the caret.
    fn stored_changed(&mut self, key: &str, value: &str, editing: bool) -> bool {
        stored_changed(&mut self.synced, key, value, editing)
    }

    /// The state of a [`Row::TextArea`] box, made on its first render: wrapping, and as tall as its lines so the box
    /// can centre them and grow with them ([`crate::text_area::centred`]).
    fn text_area(&mut self, key: &str, value: String, set: Set<String>, stored: Get<String>, window: &mut Window, cx: &mut Context<Self>) -> Entity<TextareaState> {
        if let Some((state, _)) = self.text_areas.get(key) {
            return state.clone();
        }
        let state = cx.new(|cx| crate::text_area::centred(TextareaState::new(window, cx).soft_wrap(true), cx).default_value(value));
        let on_change = self.on_change.clone();
        let k = key.to_string();
        let sub = cx.subscribe(&state, move |view, state, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                let v = state.read(cx).value().to_string();
                set(v, cx);
                typed(&mut view.synced, &k, stored(cx));
                on_change(cx);
                cx.notify();
            }
        });
        self.text_areas.insert(key.to_string(), (state.clone(), sub));
        state
    }

    /// A `NumericUpDown.form-control` over `spec`'s setting, at `key`, named `name` for screen readers, with `suffix`
    /// after it ([`Row::suffix`]).
    #[allow(clippy::too_many_arguments)]
    fn number_box(&mut self, key: &str, name: SharedString, spec: &NumberSpec, suffix: Option<SharedString>, enabled: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Theme::get(cx).palette.clone();
        let d = self.density.clone().unwrap_or_else(|| Theme::get(cx).density.clone());
        let on_change = self.on_change.clone();
        let NumberSpec { min, max, step: increment, single, read_back, get, set } = spec;
        let value = get(cx);
        let (min, max, increment, single, read_back) = (*min, *max, *increment, *single, *read_back);
        // `NumericUpDown`'s own value beside its text ([`crate::numeric`]).
        let number = self
            .numbers
            .entry(key.to_string())
            .or_insert_with(|| {
                let b = NumberBox::new(value, min, max);
                let b = if single { b.single() } else { b };
                Rc::new(RefCell::new(if read_back { b.read_back() } else { b }))
            })
            .clone();
        let set_text: Set<String> = {
            let (set, get, number) = (set.clone(), get.clone(), number.clone());
            Rc::new(move |text: String, cx: &mut App| {
                let typed = number.borrow_mut().typed(&text);
                if let Some(v) = typed {
                    set(v, cx);
                    number.borrow_mut().stored_here(get(cx));
                }
            })
        };
        let stored: Get<String> = {
            let get = get.clone();
            Rc::new(move |cx: &App| format_number(get(cx)))
        };
        let on_enter: Rc<dyn Fn()> = {
            let number = number.clone();
            Rc::new(move || number.borrow_mut().entered())
        };
        let state = self.input(key, number.borrow().text(), set_text, stored, false, Some(on_enter), window, cx);
        // Leaving it or Enter writes its text back, which clears its undo steps.
        crate::text_undo::number_box(&state, cx);
        // Left (Tab, a click elsewhere, the window deactivated, as Avalonia clears the focus then), the box shows its
        // value, so a number that was refused or written in another form doesn't stay. A change made elsewhere waits
        // while the box is being edited.
        let editing = window.is_window_active() && state.focus_handle(cx).is_focused(window);
        let shown = number.borrow_mut().render(value, editing);
        if let Some(text) = shown
            && state.read(cx).value().as_ref() != text
        {
            state.set_text(text, window, cx);
        }
        crate::focus::skip_input(&state, !enabled, cx);
        let step = |up: bool| {
            let (set, get, number, state) = (set.clone(), get.clone(), number.clone(), state.clone());
            let on_change = on_change.clone();
            move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
                let spun = number.borrow_mut().spin(up, increment);
                let Some((v, text)) = spun else { return };
                set(v, cx);
                // The box shows what it stepped to, even where the setting keeps it in another form, unless its
                // binding reads the setting back ([`NumberBox::spun`]).
                let text = number.borrow_mut().spun(get(cx), text);
                on_change(cx);
                state.set_text(text, window, cx);
            }
        };
        // A `Spinner` with RangeValue for screen readers, as Avalonia's `NumericUpDown`, named after its label; Increment
        // and Decrement step it as the spinner's buttons do, while it is enabled.
        let on_step: OnStep = {
            let (up, down) = (Rc::new(step(true)), Rc::new(step(false)));
            Rc::new(move |increment, window, cx| {
                if !enabled {
                    return;
                }
                let click = gpui::ClickEvent::default();
                if increment { up(&click, window, cx) } else { down(&click, window, cx) }
            })
        };
        let spin = crate::a11y::RangeA11y::new(name.clone(), number.borrow().value().unwrap_or(value), min, max, increment.to_f64());
        let spin_dirs = (number.borrow().can_spin(true), number.borrow().can_spin(false));
        let input = div()
            .child(crate::text_menu::input(crate::a11y::text_input(frame_input(&state), name).text_center().readonly(!enabled), &state))
            .child(reveal_input(&state, cx));
        // `NumericUpDown.form-control`: width 130, height `NumberBoxHeight` (40), a spinner on the right.
        // A press on a button that steps takes the focus into the box, as Avalonia's `NumericUpDown` does: the box
        // that had it is left, and shows its value (a box stepped from 12 shows 13 once another one is stepped).
        let press = |up: bool| {
            let (step, state) = (step(up), state.clone());
            move |e: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
                state.update(cx, |s, cx| s.focus(window, cx));
                step(e, window, cx);
            }
        };
        let number_box = crate::form::number_box_spin(key, enabled, spin_dirs, 130.0, input, press(true), press(false), &p, &d);
        spin.apply(div().id(SharedString::from(format!("{key}-number"))), gpui::Role::SpinButton, on_step)
            .flex()
            .child(with_suffix(number_box.into_any_element(), suffix, &p))
            .into_any_element()
    }

    fn row(&mut self, key: String, row: &Row, label_width: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Theme::get(cx).palette.clone();
        let d = self.density.clone().unwrap_or_else(|| Theme::get(cx).density.clone());
        let control_h = d.settings_control_min_height;
        let on_change = self.on_change.clone();
        // `stretch`: the control fills the rest of the row (a `TextBox` in the grid's `*` column).
        let labeled = |label: &Option<SharedString>, control: AnyElement, stretch: bool| -> AnyElement {
            match label {
                Some(l) => labeled_row(l.clone(), label_width, hsla(p.text), control, stretch),
                None => control,
            }
        };
        match row {
            Row::Check { label, get, set, enabled } => {
                let checked = get(cx);
                let enabled = enabled.as_ref().is_none_or(|e| e(cx));
                let set = set.clone();
                check_box(SharedString::from(key), label.clone(), checked, enabled, &p, move |v, window, cx| {
                    set(v, cx);
                    on_change(cx);
                    // Space clicks the box without an event that redraws the window, and a row may keep its state
                    // outside the settings (the startup entry).
                    window.refresh();
                })
                // `MinHeight` and `Margin="0,1"`, rounded to device pixels as Avalonia rounds them (#1080).
                .min_h(px(crate::layout_round::round_up(d.settings_check_box_min_height, window.scale_factor())))
                .my(px(crate::layout_round::round(1.0, window.scale_factor())))
                .into_any_element()
            }
            Row::Combo { label, options, get, set, enabled, min_width, leading } => {
                let selected = get(cx).min(options.len().saturating_sub(1));
                let enabled = enabled.as_ref().is_none_or(|e| e(cx));
                let open = self.open_combo.as_deref() == Some(key.as_str());
                let text = options.get(selected).cloned().unwrap_or_default();
                let k = key.clone();
                let select = {
                    let set = set.clone();
                    let entity = cx.entity();
                    std::rc::Rc::new(move |i: usize, _: &mut Window, cx: &mut App| {
                        set(i, cx);
                        on_change(cx);
                        entity.update(cx, |v, cx| {
                            v.open_combo = None;
                            cx.notify();
                        });
                    })
                };
                let nav = combo::state(SharedString::from(format!("{key}-box")), window, cx);
                let set_open = {
                    let k = key.clone();
                    crate::fields::by_value(cx, move |v: &mut Self, open: bool, _, cx| {
                        v.open_combo = open.then(|| k.clone());
                        cx.notify();
                    })
                };
                let keys = ComboKeys::new(open, options.clone(), Some(selected), set_open, {
                    let select = select.clone();
                    move |i, w, cx| select(i, w, cx)
                })
                .enabled(enabled);
                let shown = leading.as_ref().and_then(|l| l(selected, window, cx));
                // Fluent's template lays the selection out over the border, not inside it: its padding counts from the
                // outer edge.
                let trigger = crate::form::fluent_combo_box_with(SharedString::from(format!("{key}-box")), shown, text, *min_width, enabled, open, &p)
                    .map(|t| crate::a11y::name(t, row.control_name()))
                    .h(px(control_h))
                    .pl(px(d.settings_control_padding.left - crate::form::combo_border()))
                    .pr(px(d.settings_control_padding.right - crate::form::combo_border()))
                    .when(enabled, |d| {
                    d.on_click(cx.listener(move |v, _, _, cx| {
                        v.open_combo = if v.open_combo.as_deref() == Some(k.as_str()) { None } else { Some(k.clone()) };
                        cx.notify();
                    }))
                });
                let mut wrapper = div().relative().child(combo::keyboard(trigger, &nav, keys, &p, window, cx));
                if open {
                    let marks: Option<Vec<Option<AnyElement>>> = leading.as_ref().map(|l| (0..options.len()).map(|i| l(i, window, cx)).collect());
                    let list = crate::form::combo_list_with(
                        SharedString::from(format!("{key}-list")),
                        options.clone(),
                        marks,
                        selected,
                        *min_width,
                        nav.read(cx).list(),
                        &p,
                        move |i, w, cx| select(i, w, cx),
                    );
                    wrapper = crate::combo::with_drop_down(wrapper, list, 2);
                }
                labeled(label, wrapper.into_any_element(), false)
            }
            Row::Text { label, get, set, password, code_menu, enabled } => {
                let value = get(cx);
                let enabled = enabled.as_ref().is_none_or(|e| e(cx));
                let state = self.input(&key, value.clone(), set.clone(), get.clone(), *password, None, window, cx);
                if self.stored_changed(&key, &value, window.is_window_active() && state.focus_handle(cx).is_focused(window)) && state.read(cx).value().as_ref() != value.as_str() {
                    state.set_text(value, window, cx);
                }
                // A disabled box takes no input and no pointer, so neither its menu nor its variables open, and Tab
                // passes it by.
                crate::focus::skip_input(&state, !enabled, cx);
                let input = crate::text_menu::input(disabled_text(crate::a11y::text_input(frame_input(&state), row.control_name()), enabled, &p), &state);
                let input = match code_menu {
                    Some(entries) => input.code_menu(entries.clone()),
                    None => input,
                };
                let control = takes_no_pointer(settings_text_box_for(&state.focus_handle(cx), enabled, &p, &d), enabled).min_w(px(300.0)).flex_1().child(input).child(reveal_input(&state, cx)).into_any_element();
                labeled(label, div().flex_1().flex().child(control).into_any_element(), true)
            }
            Row::TextArea { label, get, set, min_height, enabled } => {
                let value = get(cx);
                let enabled = enabled.as_ref().is_none_or(|e| e(cx));
                let state = self.text_area(&key, value.clone(), set.clone(), get.clone(), window, cx);
                if self.stored_changed(&key, &value, window.is_window_active() && state.focus_handle(cx).is_focused(window)) && state.read(cx).value().as_ref() != value.as_str() {
                    state.set_text(value, window, cx);
                }
                crate::focus::skip_input(&state, !enabled, cx);
                let size = gpui::component::Size::XSmall;
                // `TextBox` text: Inter 14, at its own line height (ascent and descent), as Avalonia lays the lines.
                let text_area = crate::text_menu::textarea(
                    Textarea::new(&state)
                        .appearance(false)
                        .aria_label(row.control_name())
                        .with_size(size)
                        .text_size(px(14.0))
                        .line_height(px(14.0 * crate::fonts::INTER_LINE_HEIGHT))
                        .disabled(!enabled),
                    &state,
                );
                // The box's padding (`ControlPadding`) less the editor padding GPUI Kit keeps at the text's left and right.
                let px_frame = (d.settings_control_padding.left - f32::from(size.input_px())).max(0.0);
                let control = crate::text_area::text_area_box(&state, crate::text_area::VerticalContent::Center, size, true, enabled, &p, text_area, cx)
                    .min_w(px(300.0))
                    .flex_1()
                    .min_h(px(*min_height))
                    .px(px(px_frame))
                    .py(px(d.settings_control_padding.top))
                    .child(crate::focus::reveal(&state.focus_handle(cx)))
                    .into_any_element();
                labeled(label, div().flex_1().flex().child(control).into_any_element(), true)
            }
            Row::Number { label, min, max, step, single, read_back, get, set, suffix, enabled } => {
                let enabled = enabled.as_ref().is_none_or(|e| e(cx));
                let spec = NumberSpec { min: *min, max: *max, step: *step, single: *single, read_back: *read_back, get: get.clone(), set: set.clone() };
                let control = self.number_box(&key, row.control_name(), &spec, suffix.clone(), enabled, window, cx);
                labeled(&Some(label.clone()), control, false)
            }
            Row::Size { label, width, height, reset, enabled } => {
                let enabled = enabled.as_ref().is_none_or(|e| e(cx));
                let width = self.number_box(&format!("{key}-width"), row.control_name(), width, None, enabled, window, cx);
                let height = self.number_box(&format!("{key}-height"), row.control_name(), height, None, enabled, window, cx);
                let reset = reset.as_ref().map(|(text, action)| {
                    let action = action.clone();
                    let on_change = on_change.clone();
                    button(SharedString::from(format!("{key}-reset")), text.clone(), enabled, &p, &d, move |w, cx| {
                        action(w, cx);
                        on_change(cx);
                        // The boxes show the values the button stored on the next render.
                        w.refresh();
                    })
                    .my(px(self.compact_margin))
                    .into_any_element()
                });
                let theme = Theme::get(cx);
                let cross = crate::fonts::line_width(window.text_system(), CROSS, &gpui::Font { weight: FontWeight::SEMIBOLD, ..crate::fonts::font(theme.font_family) }, theme.font_size);
                let tracks = size_tracks(label_width, cross, window.scale_factor());
                labeled_row(label.clone(), tracks.label, hsla(p.text), size_controls(width, height, reset, tracks, &p), false)
            }
            Row::Buttons { buttons, enabled } => {
                let enabled = enabled.as_ref().is_none_or(|e| e(cx));
                let mut row = div().my(px(self.compact_margin)).flex().gap(px(self.button_spacing));
                for (i, (label, action)) in buttons.iter().enumerate() {
                    let action = action.clone();
                    row = row.child(button(SharedString::from(format!("{key}-{i}")), label.clone(), enabled, &p, &d, move |w, cx| action(w, cx)));
                }
                row.into_any_element()
            }
            Row::TextButtons { get, set, buttons, spacing, height, enabled } => {
                let value = get(cx);
                let enabled = enabled.as_ref().is_none_or(|e| e(cx));
                let state = self.input(&key, value.clone(), set.clone(), get.clone(), false, None, window, cx);
                // A button (Browse) changed the value: show it. Only a change of the stored value counts, so text
                // being composed in the box (IME) is left alone. The value is already stored, and `set_text` sends
                // no change event.
                let synced = self.synced.entry(key.clone()).or_insert_with(|| value.clone());
                if *synced != value {
                    *synced = value.clone();
                    if state.read(cx).value().as_ref() != value.as_str() {
                        state.set_text(value, window, cx);
                    }
                }
                // A disabled box takes no input and no pointer, and Tab passes it by, as a disabled button does.
                crate::focus::skip_input(&state, !enabled, cx);
                let input = crate::text_menu::input(disabled_text(frame_input(&state), enabled, &p), &state);
                let mut row = div().flex().items_center().gap(px(*spacing)).child(takes_no_pointer(settings_text_box_for(&state.focus_handle(cx), enabled, &p, &d), enabled).min_w(px(300.0)).flex_1().when_some(*height, |b, h| b.h(px(h))).child(input).child(reveal_input(&state, cx)));
                for (i, (label, action)) in buttons.iter().enumerate() {
                    let action = action.clone();
                    row = row.child(button(SharedString::from(format!("{key}-{i}")), label.clone(), enabled, &p, &d, move |w, cx| action(w, cx)));
                }
                row.into_any_element()
            }
            Row::Menu { label, icon: get_icon, text, menu, min_width, context, enabled } => {
                let context = *context;
                let enabled = enabled.as_ref().is_none_or(|e| e(cx));
                let fg = if enabled { p.text } else { crate::controls::disabled_foreground(&p) };
                // The value is a `TextBlock`, which keeps its colour when the button is disabled.
                let value_fg = crate::controls::button_text(crate::controls::ButtonContent::TextBlock, enabled, &p).rest;
                let k = key.clone();
                let menu = menu.clone();
                let shown = text(cx);
                // Named after its label, with the value it shows read after it; without a label, after the value.
                let button = crate::controls::button_frame(SharedString::from(format!("{key}-menu")), &p, false, !enabled)
                    .map(|b| match label {
                        Some(l) => crate::a11y::name(b, l.clone()).aria_description(shown.clone()),
                        None => crate::a11y::name(b, shown.clone()),
                    })
                    // `MeasureCore` rounds the `MinWidth` up to device pixels with the rest of the size: 250 is 313 at
                    // 125%, where GPUI would draw 312.5 and put the border and the chevron a pixel left (#1436).
                    .min_w(px(crate::layout_round::round_up(*min_width, window.scale_factor())))
                    // Without a label the button stretches (`TaskFlagsMenu`, `HorizontalAlignment.Stretch`).
                    .when(label.is_none(), |b| b.flex_1())
                    // `Button.form-control`: the base `Button` height (40) with `ControlPadding` (8,4), which follows
                    // the settings windows spacing.
                    .h(px(40.0))
                    .map(|b| crate::flyout::thickness_padding(b, d.settings_control_padding))
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    // `CreateAccentMenuIcon`: a 16px icon in an 18px wide `IconPresenter` (rounded up to whole device
                    // pixels, 23 at 125%), centred in it, then the `ColumnSpacing="7"` before the text, as Avalonia's
                    // `Grid` places that column (#1436).
                    .child({
                        let scale = crate::border::scale();
                        let width = crate::layout_round::round_up(18.0, scale);
                        div()
                            .w(px(width))
                            .mr(px(crate::layout_round::grid_columns(&[width, 0.0], 7.0, scale).0[0] - 7.0))
                            .flex_none()
                            .flex()
                            .justify_center()
                            .child(icon(get_icon(cx), 16.0, if enabled { p.accent_icon } else { fg }))
                    })
                    .child(div().flex_1().whitespace_nowrap().overflow_hidden().font_weight(FontWeight::NORMAL).text_color(hsla(value_fg)).child(shown))
                    .child(crate::controls::button_icon(sharex_icons::app::CHEVRON_DOWN, 14.0, false, enabled, &p))
                    .when(enabled, |d| {
                        d.on_click(cx.listener(move |v, _, _, cx| {
                            if v.open_menu.as_ref().is_some_and(|(open, _)| *open == k) {
                                v.open_menu = None;
                            } else {
                                let entity = cx.entity();
                                let build = menu.clone();
                                let on_change = v.on_change.clone();
                                let flyout = cx.new(|_| {
                                    let on_close = move |_: &mut Window, cx: &mut App| {
                                        on_change(cx);
                                        entity.update(cx, |v, cx| {
                                            v.open_menu = None;
                                            cx.notify();
                                        })
                                    };
                                    let id = format!("{k}-flyout");
                                    if context {
                                        crate::flyout::FlyoutMenu::context(id, move |cx| build(cx), on_close)
                                    } else {
                                        crate::flyout::FlyoutMenu::new(id, move |cx| build(cx), on_close)
                                    }
                                });
                                v.open_menu = Some((k.clone(), flyout));
                            }
                            cx.notify();
                        }))
                    });
                let mut wrapper = div().relative().flex().when(label.is_none(), |w| w.w_full()).child(button);
                if let Some((open, flyout)) = &self.open_menu {
                    if *open == key {
                        wrapper = wrapper.child(Hanging::below(40.0, Align::Left).gap(2.0).place(flyout.clone(), |placed| popup(placed).with_priority(2)));
                    }
                }
                labeled(label, wrapper.into_any_element(), false)
            }
            Row::Color { label, get, set, enabled } => {
                let color = get(cx);
                let enabled = enabled.as_ref().is_none_or(|e| e(cx));
                let mut open = self.open_color.as_ref().is_some_and(|(k, _, _)| *k == key);
                // The row was disabled (a hotkey's override turned off) with its picker open: it closes.
                if open && !enabled {
                    self.close_color_picker(cx);
                    open = false;
                }
                let k = key.clone();
                let (get, set) = (get.clone(), set.clone());
                // `ColorPickerDropdown`: a 24px swatch (radius 4, 6px gap) and a 10px chevron, 62 x 40 as the C# app
                // draws it (its `MinWidth="130"` does not reach the button).
                let button = crate::controls::DropdownButton::new(SharedString::from(format!("{key}-color")), div().mr(px(6.0)).child(crate::controls::color_swatch(color, 24.0, 4.0, false, &p)))
                    .name(row.control_name())
                    .open(open)
                    .disabled(!enabled)
                    .on_click(cx.listener(move |v, _: &gpui::ClickEvent, window, cx| {
                        if v.open_color.as_ref().is_some_and(|(open, _, _)| *open == k) {
                            v.close_color_picker(cx);
                        } else {
                            v.open_color_picker(k.clone(), get(cx), set.clone(), window, cx);
                        }
                        cx.notify();
                    }));
                let buttons = self.color_buttons.clone();
                let k = key.clone();
                // The popup is placed from the bounds of the last paint, so a button that moved (scrolling,
                // resizing) with its popup open asks for one more frame to bring the popup along. `refresh` does
                // nothing while drawing, so the frame is requested for after this one.
                let tracker = gpui::canvas(move |bounds, window, _| {
                    if buttons.borrow_mut().insert(k.clone(), bounds) != Some(bounds) && open {
                        window.request_animation_frame();
                    }
                }, |_, _, _, _| {})
                .absolute()
                .size_full();
                let mut wrapper = div().relative().flex().child(button).child(tracker);
                let anchor = self.color_buttons.borrow().get(&key).copied();
                if let (Some((open_key, picker, _)), Some(anchor)) = (&self.open_color, anchor)
                    && *open_key == key
                {
                    // The `Popup` below the button, or above it without room (`Placement="Bottom"`,
                    // `VerticalOffset` 4): `Background.Panel`, radius 8, padding 4. A press outside it goes to the
                    // page's dismiss layer.
                    wrapper = wrapper.child(
                        div().absolute().top_0().left_0().child(
                            popup(
                                gpui::anchored()
                                    .attach(anchor, gpui::Anchor::BottomLeft)
                                    .offset(gpui::point(px(0.0), px(4.0)))
                                    .snap_to_window_with_margin(px(4.0))
                                    .child(
                                    div()
                                        .id(SharedString::from(format!("{key}-color-popup")))
                                        .occlude()
                                        .bg(hsla(p.background_panel))
                                        .scaled_border(1.0)
                                        .border_color(hsla(p.border))
                                        .rounded(px(8.0))
                                        .p(px(4.0))
                                        .child(picker.clone()),
                                ),
                            )
                            .with_priority(3),
                        ),
                    );
                }
                labeled(label, wrapper.into_any_element(), false)
            }
            Row::Visible { row, .. } | Row::Searched { row, .. } => self.row(key, row, label_width, window, cx),
            this_row @ Row::Tip { text, when, row, .. } => {
                // A bound tip is there only while its condition holds, and then on a disabled row too
                // (`BindDisabledTip`). Otherwise a disabled row shows none (`ToolTip.ShowOnDisabled` is off: a hotkey
                // that inherits a section disables its card) but keeps the text as its help text.
                let set = when.as_ref().is_none_or(|when| when(cx));
                let shown = set && (when.is_some() || this_row.is_enabled(cx));
                // A row with a label puts the tip on the label's text and on its control ([`labeled_row`]), as C# sets
                // it on both, so the gap between them and the rest of the label's column show none.
                let id = SharedString::from(format!("{key}-tip"));
                let tip = Rc::new(RowTip { key: id.clone(), text: text.clone(), shown, taken: std::cell::Cell::new(false) });
                let control = with_row_tip(tip.clone(), || {
                    if set { crate::a11y::with_help(text.clone(), || self.row(key, row, label_width, window, cx)) } else { self.row(key, row, label_width, window, cx) }
                });
                if tip.taken.get() {
                    return control;
                }
                // Without a label (a check box, a row built on render) the tip covers the control. The wrapper stays
                // while the tip is off, so the control keeps its element state when it comes and goes. It is a flex
                // column, so a check box in it keeps its own width (a block would stretch it and its hit target), and
                // takes the check box's width itself, so the tip shows only over it.
                use crate::tooltip::TooltipExt as _;
                // SemiBold: the tip is on the row's label and its control, not on a `Button` (measured on the C#
                // Task settings > Image > PNG compression level: 315 wide, where Regular is narrower).
                div().id(id).flex().flex_col().when(row.is_check(), |d| d.self_start()).when(shown, |d| d.tip(text.clone())).child(control).into_any_element()
            }
            Row::Hint(text) => hint(text.clone(), &p).my(px(self.compact_margin)).into_any_element(),
            Row::Custom(build) => build(window, cx),
            Row::LabeledCustom { label, build } => {
                // The label is a `TextBlock`, which Avalonia makes a whole number of pixels high, rounded up (13px
                // Segoe UI: 17.3 to 18). Beside a line of text rather than a taller control that is the row's height,
                // so the row keeps it below its content, which stays where it is.
                let line = label_line_height(Theme::get(cx).line_height, window.scale_factor());
                div().flex().flex_col().min_h(px(line)).child(labeled(&Some(label.clone()), build(window, cx), true)).into_any_element()
            }
        }
    }
}

/// The tooltip of the row being built ([`Row::Tip`]): the prefix of its elements' ids, its text, whether it shows
/// now, and whether a labeled row took it ([`labeled_row`]).
struct RowTip {
    key: SharedString,
    text: SharedString,
    shown: bool,
    taken: std::cell::Cell<bool>,
}

thread_local! {
    static ROW_TIP: RefCell<Option<Rc<RowTip>>> = const { RefCell::new(None) };
}

/// Builds a row with `tip` as the tooltip its [`labeled_row`] takes, and puts the outer one back after.
fn with_row_tip<R>(tip: Rc<RowTip>, build: impl FnOnce() -> R) -> R {
    /// Puts the outer tip back even if `build` panics.
    struct Restore(Option<Rc<RowTip>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let outer = self.0.take();
            ROW_TIP.with(|t| *t.borrow_mut() = outer);
        }
    }
    let _restore = Restore(ROW_TIP.with(|t| t.replace(Some(tip))));
    build()
}

/// A settings row's label and control as `Row(label, editor)` lays them out: `Grid ColumnDefinitions="210,*"` with a
/// `ColumnSpacing` of 8, the label a `TextBlock` in `FontWeight.Normal`, centred. `stretch`: the control fills the rest
/// of the row (a `TextBox` in the `*` column). For rows built on render too ([`Row::Custom`]).
///
/// A row with a tooltip ([`Row::tooltip`]) shows it over the label's text and over the control only, as C#'s
/// `Row(label, editor, tooltip)` sets `ToolTip.Tip` on the label and the editor (and Destination settings on the row's
/// `Grid`, which has no background, so only its children take the pointer): measured on the reference (#1104), the
/// label takes the pointer only in its text's ink ([`crate::rounded_text::over_ink`]), and the 8px gap, the rest of
/// the label's column and the row right of a combo box show no tip.
///
/// The label stays on one line in its column and is cut at the column's edge ([`row_label`]).
pub fn labeled_row(label: impl Into<SharedString>, label_width: f32, color: gpui::Hsla, control: AnyElement, stretch: bool) -> AnyElement {
    use crate::tooltip::TooltipExt as _;
    let label: SharedString = label.into();
    // One row takes its tip, once.
    let tip = ROW_TIP.with(|t| t.borrow_mut().take());
    let shown = label.clone().into_any_element();
    let text = match &tip {
        Some(tip) if tip.shown => {
            let (id, text) = (SharedString::from(format!("{}-label", tip.key)), tip.text.clone());
            // SemiBold: the tip is on a `TextBlock` and the editor, not on a `Button` (measured on the C# Task settings
            // > Image > PNG compression level: 315 wide, where Regular is narrower).
            crate::rounded_text::over_ink(label, shown, move |size| div().id(id).w(size.width).h(size.height).tip(text).into_any_element()).into_any_element()
        }
        _ => shown.into_any_element(),
    };
    let control = match &tip {
        Some(tip) => {
            tip.taken.set(true);
            // The wrapper stays while the tip is off, so the control keeps its element state when it comes and goes.
            div().id(SharedString::from(format!("{}-control", tip.key))).flex().when(stretch, |d| d.flex_1()).when(tip.shown, |d| d.tip(tip.text.clone())).child(control).into_any_element()
        }
        None => control,
    };
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(row_label(label_width, color).child(text))
        .child(control)
        .into_any_element()
}

/// A number box with its suffix ([`Row::suffix`]) after it: C#'s `StackPanel Orientation="Horizontal" Spacing="5"` of
/// the `NumericUpDown` and a `TextBlock.hint` (`VerticalAlignment="Center"`). A horizontal `StackPanel` measures its
/// children at any width, so the hint keeps its one line however little room the row leaves and runs past the card
/// rather than wrapping or being cut (no translation of Application settings > Upload's hint comes near that).
fn with_suffix(number_box: AnyElement, suffix: Option<SharedString>, p: &sharex_theme::Palette) -> gpui::Div {
    div().flex().items_center().gap(px(5.0)).child(number_box).children(suffix.map(|s| hint(s, p).flex_none().whitespace_nowrap()))
}

/// The sign between a [`Row::Size`]'s boxes.
const CROSS: &str = "×";

/// The columns of a [`Row::Size`]'s `Grid` (`ColumnDefinitions="180,130,Auto,130,Auto"`) as Avalonia arranges them, in
/// logical pixels: the label's, each box's and the `×`'s.
#[derive(Clone, Copy, Debug, PartialEq)]
struct SizeTracks {
    label: f32,
    number: f32,
    cross: f32,
}

/// [`SizeTracks`] for a label column `label_width` wide and a `×` `cross` wide as shaped, at `scale`. The `Grid` has no
/// star column and stretches across the card, so it is arranged wider than its columns, and with layout rounding
/// Avalonia hands the rest out a device pixel per column ([`crate::layout_round::grid_tracks`]): measured at 100%, the
/// label column is 181, each box's 131 (the 130 box at its left) and the `×`'s 11 (its 9.03 rounded up, and one), so
/// the first box is a pixel right of a combo box's in the rows above and the second three pixels right of where the
/// columns' own widths put it. The button's column comes last, so its pixel moves nothing. The card is always far wider
/// than the row, which every column's pixel needs.
fn size_tracks(label_width: f32, cross: f32, scale: f32) -> SizeTracks {
    let cross = crate::layout_round::round_up(cross, scale);
    match crate::layout_round::grid_tracks(&[label_width, 130.0, cross, 130.0], f32::INFINITY, scale)[..] {
        [label, number, cross, _] => SizeTracks { label, number, cross },
        _ => unreachable!("four tracks"),
    }
}

/// The controls of a [`Row::Size`] after its label, in the `Grid`'s columns ([`SizeTracks`]): the width box, a `×`, the
/// height box and the button, 8 apart (`ColumnSpacing`) and centred on the row, each at the left of its column. The `×`
/// is a `TextBlock` with no style of its own, so the global one: SemiBold in `Text.Secondary`.
fn size_controls(width: AnyElement, height: AnyElement, button: Option<AnyElement>, tracks: SizeTracks, p: &sharex_theme::Palette) -> AnyElement {
    let column = |w: f32| div().w(px(w)).flex_none().flex().items_center();
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(column(tracks.number).child(width))
        .child(column(tracks.cross).font_weight(FontWeight::SEMIBOLD).text_color(hsla(p.text_secondary)).whitespace_nowrap().child(CROSS))
        .child(column(tracks.number).child(height))
        .children(button)
        .into_any_element()
}

/// The label column of a settings row, for its label to go in: `width` wide, the label in `FontWeight.Normal`.
///
/// C# lays these labels out as `TextBlock`s with the default `TextWrapping="NoWrap"` and no `TextTrimming`, in a
/// `Grid` column of a fixed width (`Row(label, editor)` in Task and Destination settings, 210; Application settings'
/// grids, 170 to 240). A label longer than its column (German, Arabic and other translations) stays on one line, laid
/// out from the column's left edge and cut hard at its right edge, with no ellipsis and nothing drawn in the gap before
/// the control (measured on the reference at 100% and 150% in English, German and Arabic, #1315, #1334). Right-to-left
/// text keeps its reading order on the line, so the part cut off is its start.
pub fn row_label(width: f32, color: gpui::Hsla) -> gpui::Div {
    div().w(px(width)).flex_none().font_weight(FontWeight::NORMAL).text_color(color).whitespace_nowrap().overflow_hidden()
}

/// A settings `TextBox`'s input while the box is `enabled` or not. A disabled `TextBox` shows its text in
/// `Text.Secondary` (`TextBox:disabled /template/ TextPresenter`), where a disabled input draws its text at half
/// opacity: so a disabled box's input is read-only in that colour, and the box takes no pointer
/// ([`takes_no_pointer`]) and Tab passes it by ([`crate::focus::skip_input`]).
pub fn disabled_text(input: gpui::component::input::Input, enabled: bool, p: &sharex_theme::Palette) -> gpui::component::input::Input {
    if enabled { input } else { input.readonly(true).text_color(hsla(p.text_secondary)) }
}

/// A box that takes no press while it is disabled, so its input neither takes the focus nor opens its menus.
pub fn takes_no_pointer(frame: gpui::Div, enabled: bool) -> gpui::Div {
    frame.when(!enabled, |f| f.capture_any_mouse_down(|_, _, cx| cx.stop_propagation()))
}

/// A `Button.compact` in a settings window: height `ControlMinHeight` (32), padding `ButtonPadding` (10,4).
pub fn settings_button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    p: &sharex_theme::Palette,
    d: &sharex_theme::Density,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    button(id, label, true, p, d, on_click)
}

/// [`settings_button`], enabled or not (a `Button.compact` with an `IsEnabled` binding of its own).
pub fn settings_button_with(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    p: &sharex_theme::Palette,
    d: &sharex_theme::Density,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    button(id, label, enabled, p, d, on_click)
}

/// [`settings_button`], enabled or not.
fn button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
    p: &sharex_theme::Palette,
    d: &sharex_theme::Density,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    crate::flyout::thickness_padding(compact_button(id, label, enabled, p, on_click).h(px(d.settings_control_min_height)), d.settings_button_padding)
}

/// Whether `key` is one Avalonia's `KeyboardNavigationHandler` moves the focus with from no focused element: the four
/// arrow keys, whatever the modifiers. Tab and Shift+Tab get there through the window's tab navigation.
fn no_focus_arrow(key: &str) -> bool {
    matches!(key, "up" | "down" | "left" | "right")
}

/// Typing in the box at `key` stored `stored`: the box shows it, in its own form, so it isn't a change to show.
fn typed(synced: &mut HashMap<String, String>, key: &str, stored: String) {
    synced.insert(key.to_string(), stored);
}

/// [`SettingsView::stored_changed`], over the values each box last showed.
fn stored_changed(synced: &mut HashMap<String, String>, key: &str, value: &str, editing: bool) -> bool {
    let shown = synced.entry(key.to_string()).or_insert_with(|| value.to_string());
    if *shown == value || editing {
        return false;
    }
    *shown = value.to_string();
    true
}

fn format_number(v: f64) -> String {
    if v.fract() == 0.0 { format!("{}", v as i64) } else { format!("{v}") }
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let d = self.density.clone().unwrap_or_else(|| theme.density.clone());
        let search = self.search.read(cx).value().to_string();
        let query = search.trim().to_string();
        let mut pages = (self.pages)(cx);
        let (mut levels, mut listed) = self.listed(&pages, &search, cx);
        // The selected page isn't listed: the first listed page without children is picked, else the first listed. With
        // nothing listed, nothing is selected and no page shows (`SelectedItem` is null).
        if let Some(i) = settings_nav::pick(&levels, &listed, pages.iter().position(|pg| pg.id == self.selected)) {
            let id = pages[i].id;
            // A redirect can select a page the search doesn't list (the default task's Upload to File naming): it
            // shows but stays out of the list, and picking it again changes nothing (the C# setter's same-item return).
            let id = self.redirect.as_ref().map_or(id, |r| r(id));
            if id != self.selected {
                self.selected = id;
                self.nav_focus = None;
                let target_listed = pages.iter().position(|pg| pg.id == id).is_some_and(|j| listed[j]);
                self.search_pick = target_listed.then(|| (query.clone(), id));
                // A search picked the page: it is picked as a click picks it, and built again with what the hook read.
                if let Some(on_select) = self.on_select.clone() {
                    on_select(id, cx);
                    pages = (self.pages)(cx);
                    (levels, listed) = self.listed(&pages, &search, cx);
                }
            }
        } else if !listed.iter().any(|l| *l) {
            self.selected = "";
            self.nav_focus = None;
            self.search_pick = None;
        }
        // The rows: listed pages whose parents are expanded.
        let rows = settings_nav::rows(&levels, &listed, |p| !self.collapsed.contains(pages[p].id));
        let visible: Vec<&Page> = rows.iter().map(|&i| &pages[i]).collect();

        // Sidebar: `Border` padding 8 on `Background.Toolbar`; the search box, `NavSpacing` (10px), then the pages.
        // Items are `NavItemMinHeight` (32) tall with `NavItemMargin` (2,3) around their contents.
        let item = d.settings_nav_item_margin;
        // The `TreeView` is one tab stop; Up, Down, Home and End move the selection, which shows its page, and Left,
        // Right and Enter collapse, expand and move as `TreeViewItem.OnKeyDown` does ([`settings_nav::tree_key`]).
        let focus = crate::focus::list_focus("settings-nav", window, cx);
        self.nav_handle = Some(focus.clone());
        // Tab back into the list goes to the selected page (`TreeView` re-enters on `SelectedItem`), not to the page a
        // chevron press focused before the list lost the focus.
        let nav_focused = focus.is_focused(window);
        if !nav_focused {
            self.nav_focus = None;
            self.nav_pressed = false;
        }
        // Taking the focus (Tab, or a press that focuses the list) brings the item the keyboard is on into view, as the
        // C# `TreeView` brings its focused item into view (#982): the selected page after Tab, a pressed chevron's page.
        if let Some(id) = reveal_on_focus(self.nav_had_focus, nav_focused, self.reveal.is_some(), self.nav_focus, self.selected) {
            self.reveal = Some(id);
        }
        self.nav_had_focus = nav_focused;
        if let Some(n) = self.reveal.take().and_then(|id| visible.iter().position(|pg| pg.id == id)) {
            crate::focus::keyed_scroll("settings-nav", window, cx).scroll_to_item(n);
        }
        let scroll = crate::focus::keyed_scroll("settings-nav", window, cx);
        let ring = crate::focus::keyboard_focused(&focus, window, cx);
        // The keyboard is on the page a chevron press focused, else on the selected page.
        let current = self.nav_focus.and_then(|f| visible.iter().position(|pg| pg.id == f)).or_else(|| visible.iter().position(|pg| pg.id == self.selected));
        let ids: Vec<&'static str> = visible.iter().map(|pg| pg.id).collect();
        let pointer = crate::list_item::pointer("settings-nav", |k| ids.contains(&k), window, cx);
        let view = cx.entity().downgrade();
        let select = {
            let ids = ids.clone();
            move |n: usize, _: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |v, cx| {
                    v.nav_pressed = false;
                    v.select(ids[n], cx);
                });
            }
        };
        let tree_keys = {
            let view = cx.entity().downgrade();
            let (levels, rows) = (levels.clone(), rows.clone());
            let page_ids: Vec<&'static str> = pages.iter().map(|pg| pg.id).collect();
            let collapsed = self.collapsed.clone();
            move |e: &gpui::KeyDownEvent, window: &mut Window, cx: &mut App| {
                let m = e.keystroke.modifiers;
                // Ctrl applies a key to the page's subtree, which in a two-level list does the same.
                if m.shift || m.alt || m.platform || m.function || window.default_prevented() {
                    return;
                }
                let Some(row) = current else { return };
                // The numeric keypad's operators by their own names, as Avalonia tells `Key.Add` from `Key.OemPlus`.
                let key = crate::sys::keypad_operator(&e.keystroke.key).unwrap_or(e.keystroke.key.as_str());
                let action = view.update(cx, |v, cx| {
                    let action = settings_nav::tree_key(key, &levels, rows[row], v.nav_pressed, |p| !collapsed.contains(page_ids[p]));
                    v.nav_pressed = settings_nav::still_pressed(v.nav_pressed, action);
                    match action {
                        TreeKey::Collapse(p) => v.set_expanded(page_ids[p], false, window, cx),
                        TreeKey::Expand(p) => v.set_expanded(page_ids[p], true, window, cx),
                        TreeKey::Focus(p) => {
                            v.select(page_ids[p], cx);
                            crate::focus::moved_by_keyboard(window, cx);
                        }
                        TreeKey::Down => {
                            if let Some(&p) = rows.get(row + 1) {
                                v.select(page_ids[p], cx);
                                crate::focus::moved_by_keyboard(window, cx);
                            }
                        }
                        TreeKey::None => {}
                    }
                    action
                });
                let Ok(action) = action else { return };
                if action != TreeKey::None {
                    cx.stop_propagation();
                }
            }
        };
        let nav = div().id("settings-nav").role(gpui::Role::Tree).track_scroll(&scroll).on_key_down(tree_keys);
        let mut nav = crate::focus::list_keys(nav, &focus, visible.len(), current, crate::focus::ListKind::Tree, select).flex_1().overflow_y_scroll().flex().flex_col();
        let brushes = p.tree_view_item();
        for (n, page) in visible.iter().enumerate() {
            let selected = page.id == self.selected;
            let keyboard = Some(n) == current;
            let id = page.id;
            let focus = focus.clone();
            // `TreeViewItem`: `PART_Header` is indented 16px a level (`TreeViewItemIndent`), and its content starts after
            // the chevron's column, 12 + 12 + 12 wide; a parent shows its chevron, even while a search lists none of its
            // children (`:empty` follows `ItemCount`).
            let indent = TREE_CHEVRON_COLUMN + 16.0 * page.level as f32;
            let is_parent = settings_nav::has_children(&levels, rows[n]);
            let expanded = !self.collapsed.contains(id);
            // The chevron is filled with `TreeViewItemForeground` (`SystemControlForegroundBaseHighBrush`), which ShareX
            // leaves alone: the base colour in every state, not the item's text colour (measured, #697).
            let chevron = p.text_strong;
            // A `TreeItem` named after the page, selected while it shows; a parent reports whether it is expanded and
            // takes Expand and Collapse (`TreeViewItemAutomationPeer`'s `IExpandCollapseProvider`).
            let tree_item = div()
                .id(SharedString::from(format!("nav-{id}")))
                .role(gpui::Role::TreeItem)
                .aria_label(page.title.clone())
                .aria_selected(selected)
                .when(is_parent, |d| {
                    let (open, close) = (cx.entity().downgrade(), cx.entity().downgrade());
                    d.aria_expanded(expanded)
                        .on_a11y_action(gpui::AccessibleAction::Expand, move |_, window, cx| {
                            let _ = open.update(cx, |v, cx| v.set_expanded(id, true, window, cx));
                        })
                        .on_a11y_action(gpui::AccessibleAction::Collapse, move |_, window, cx| {
                            let _ = close.update(cx, |v, cx| v.set_expanded(id, false, window, cx));
                        })
                })
                .when(focus.is_focused(window) && keyboard, |d| d.aria_active_descendant());
            nav = nav.child(
                crate::focus::list_item(tree_item)
                    .min_h(px(d.settings_nav_item_min_height))
                    .map(|d| {
                        let (top, bottom) = tree_item_margins(usize::from(page.level), visible.get(n + 1).map(|next| usize::from(next.level)), window.scale_factor());
                        d.mt(px(top)).mb(px(bottom))
                    })
                    .rounded(px(4.0))
                    .flex()
                    .items_center()
                    .relative()
                    // `TreeViewItemBackground*` at rest, with the pointer over it and pressed; selected, the solid accent
                    // fill, not the gradient.
                    .map(|d| crate::list_item::item(crate::flyout::thickness_padding(d, item), &brushes, selected, id.into(), &pointer, window, cx))
                    // Selected, the fill is outlined inside in `Accent.Border` (`ShareX.BoxShadow.Accent.Outline`, which
                    // shows when the fill is close to the background). A child rather than a border, so the focus ring
                    // drawn after it covers it, as Avalonia's adorner covers the item: GPUI paints a border over children.
                    .when(selected, |d| d.child(div().absolute().inset_0().rounded(px(4.0)).scaled_border(1.0).border_color(hsla(p.accent_border))))
                    .when(is_parent, |d| {
                        let view = cx.entity().downgrade();
                        let toggle = cx.entity().downgrade();
                        let focus = focus.clone();
                        d.child(tree_chevron(chevron, expanded)).child(
                            // `PART_ExpandCollapseChevron`, a 12px `ToggleButton` that isn't focusable: a press focuses the
                            // item without selecting it (the button handles the press), and the click toggles it.
                            div()
                                .absolute()
                                .left(px(TREE_CHEVRON_MARGIN))
                                .top_0()
                                .bottom_0()
                                .flex()
                                .items_center()
                                .child(
                                    div()
                                        .id(SharedString::from(format!("nav-{id}-chevron")))
                                        .size(px(TREE_CHEVRON_SIZE))
                                        .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                                            window.prevent_default();
                                            crate::focus::list_clicked(&focus, n, current, window, cx);
                                            crate::focus::moved_without_adorner(window, cx);
                                            let _ = view.update(cx, |v, cx| {
                                                v.nav_focus = Some(id);
                                                v.nav_pressed = true;
                                                cx.notify();
                                            });
                                        })
                                        .on_click(move |_, window, cx| {
                                            let _ = toggle.update(cx, |v, cx| v.set_expanded(id, v.collapsed.contains(id), window, cx));
                                        }),
                                ),
                        )
                    })
                    .map(|d| {
                        if !self.nav_icons {
                            d.child(div().w(px(indent)).flex_none())
                        } else {
                            // `IconPresenter Width="20" Margin="0,0,6,0"` in an `Auto` column: `MeasureCore` rounds the
                            // margin on its own, so the title starts 8 device pixels after the icon at 125%, not 7.5
                            // (#1436).
                            let margin = crate::layout_round::round(6.0, window.scale_factor());
                            d.child(div().w(px(20.0)).mr(px(margin)).ml(px(indent)).flex().justify_center().child(icon(page.icon, 16.0, if selected { p.accent_foreground } else { p.accent_icon })))
                        }
                    })
                    .child(div().flex_1().whitespace_nowrap().overflow_hidden().text_color(hsla(if selected { p.accent_foreground } else { p.text })).child(page.title.clone()))
                    .when(ring && keyboard, |d| d.child(crate::combo::focus_ring_over_bars(&p)))
                    // A left press on the row leaves the focus inside the item ([`SettingsView::nav_pressed`]), which
                    // ends the item's adorner, even on the item the keyboard was on (`NavigationMethod.Pointer`). One on
                    // the chevron does the same itself, having prevented the default.
                    .map(|d| {
                        let view = cx.entity().downgrade();
                        d.on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                            if !window.default_prevented() {
                                crate::focus::moved_without_adorner(window, cx);
                                let _ = view.update(cx, |v, _| v.nav_pressed = true);
                            }
                        })
                    })
                    // A double-click on the header toggles a parent (`OnHeaderDoubleTapped`), after the first press
                    // selected it.
                    .when(is_parent, |d| {
                        let view = cx.entity().downgrade();
                        d.on_mouse_down(gpui::MouseButton::Left, move |e, window, cx| {
                            if e.click_count == 2 && !window.default_prevented() {
                                let _ = view.update(cx, |v, cx| v.set_expanded(id, v.collapsed.contains(id), window, cx));
                            }
                        })
                    })
                    .map(|d| {
                        let view = cx.entity().downgrade();
                        crate::focus::select_on_press(d, &focus, n, current, move |_, cx| {
                            let _ = view.update(cx, |v, cx| v.select(id, cx));
                        })
                    }),
            );
        }
        // The last item's bottom margins count towards how far the list scrolls, as in the C# `TreeView` (#982); a
        // scroll container leaves out its last child's margin, so a child of no height after it takes it in.
        let nav = nav.child(div().flex_none().h(px(0.0)));
        let sidebar = div()
            .w(px(220.0))
            .flex_none()
            .h_full()
            .p(px(8.0))
            .bg(hsla(p.background_toolbar))
            .scaled_border_r(1.0)
            .border_color(hsla(p.border))
            .flex()
            .flex_col()
            .gap(px(d.settings_nav_spacing))
            // The search icon sits 8px in, over the text box whose text starts 30px in (`SearchPadding` 30,8,8,8). Its
            // height follows the padding's top and bottom, but ShareX's `TextBox` style keeps it at least 40 tall
            // (`MinHeight`), whatever the spacing.
            .child(
                text_box_frame_for(&self.search.focus_handle(cx), true, &p)
                    .relative()
                    .h(px((24.0 + d.settings_search_padding.top + d.settings_search_padding.bottom).max(40.0)))
                    // The text starts `SearchPadding`'s 30px in, rounded to device pixels on its own as Avalonia rounds a
                    // padding (38 at 125%, not 37.5, #1436). The input's own 9px comes after this, and GPUI rounds it
                    // on its own, half toward zero (13 at 150%), so this is the rest.
                    .pl(px({
                        let scale = window.scale_factor();
                        let input = (9.0 * scale - 0.5).ceil() / scale;
                        crate::layout_round::round(30.0, scale) - input
                    }))
                    .font_weight(FontWeight::NORMAL)
                    .child(div().absolute().left(px(7.0)).top_0().bottom_0().flex().items_center().child(icon(sharex_icons::app::SEARCH, 16.0, p.text)))
                    .child(
                        div()
                            .flex_1()
                            .relative()
                            .child(crate::text_menu::input(crate::a11y::text_input(Input::new(&self.search).appearance(false), sharex_l10n::tr(sharex_l10n::ui::SettingsNavigation_Search_settings)), &self.search))
                            // The input's own padding comes before its text; 9px lines the watermark up with the reference.
                            .children(crate::fields::watermark(&self.search, sharex_l10n::tr(sharex_l10n::ui::SettingsNavigation_Search_settings), 9.0, cx)),
                    ),
            )
            .child(nav.child(crate::list_item::exit_tracker(&pointer)).vertical_scroll_bar(&scroll, cx));

        // The page: `PageMargin` (28,24,28,32); the title (`PageTitleFontSize` 24px SemiBold accent, `PageTitleIconSize`
        // 22px icon, spacing 9) then `PageTitleMargin` (14px).
        let mut content = div().flex().flex_col().map(|c| crate::flyout::thickness_padding(c, d.settings_page_margin));
        if let Some(page) = pages.iter().find(|pg| pg.id == self.selected) {
            let scale = window.scale_factor();
            let title_line = crate::layout_round::round_up(d.settings_page_title_font_size * theme.line_height, scale);
            // `Grid ColumnDefinitions="Auto,*" ColumnSpacing="9"`: the icon's column is its size rounded up to device
            // pixels (28 at 125%), and the title's column starts where the `Grid` rounds it after the spacing (#1436).
            let icon_width = crate::layout_round::round_up(d.settings_page_title_icon_size, scale);
            let title_gap = crate::layout_round::grid_columns(&[icon_width, 0.0], 9.0, scale).0[0];
            content = content.child(
                div()
                    .mb(px(title_bottom_margin(title_line, icon_width, d.settings_page_title_margin.bottom, scale)))
                    .flex()
                    .items_center()
                    .child(div().w(px(icon_width)).mr(px(title_gap)).flex_none().flex().justify_center().child(icon(page.icon, d.settings_page_title_icon_size, p.accent_icon)))
                    .child(
                        div()
                            .text_size(px(d.settings_page_title_font_size))
                            // Avalonia rounds a TextBlock's line height up to whole device pixels (19px: 25.3 -> 26).
                            .line_height(px(title_line))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hsla(p.accent_text))
                            .child(page.title.clone()),
                    ),
            );
            // The cards the search leaves (`panel.IsVisible`). A hidden card that held the focus takes it away with it
            // (Avalonia's `Focus(null)` when a focused control is hidden; here the root's focus-lost fallback), and
            // closes its open popup.
            let shown = self.cards_shown(page, &search, cx);
            for (ci, card) in page.cards.iter().enumerate() {
                if !shown[ci] {
                    let prefix = format!("{}-{ci}-", page.id);
                    if self.open_color.as_ref().is_some_and(|(k, _, _)| k.starts_with(&prefix)) {
                        self.close_color_picker(cx);
                    }
                    if self.open_combo.as_ref().is_some_and(|k| k.starts_with(&prefix)) {
                        self.open_combo = None;
                    }
                    if self.open_menu.as_ref().is_some_and(|(k, _)| k.starts_with(&prefix)) {
                        self.open_menu = None;
                    }
                    continue;
                }
                let mut children: Vec<AnyElement> = Vec::new();
                if let Some(t) = &card.title {
                    let size = d.settings_section_title_font_size;
                    children.push(section_title(t.clone(), &p).mt(px(crate::layout_round::round(self.section_title_top, window.scale_factor()))).text_size(px(size)).line_height(px(crate::layout_round::round_up(size * theme.line_height, window.scale_factor()))).into_any_element());
                }
                for (ri, row) in card.rows.iter().enumerate() {
                    let key = format!("{}-{ci}-{ri}", page.id);
                    if !row.is_visible(cx) {
                        // A color row hidden while its picker is open (its follow-the-system box was checked)
                        // closes the picker, so it does not come back with the row.
                        if self.open_color.as_ref().is_some_and(|(k, _, _)| *k == key) {
                            self.close_color_picker(cx);
                        }
                        continue;
                    }
                    children.push(self.row(key, row, card.label_width, window, cx).into_any_element());
                }
                // A spacing between device pixels (the Tray actions card's 6 at 125%): Avalonia's `StackPanel` rounds
                // each child's start, not each gap, so the gaps come from the rows' measured heights (#1123).
                let scale = window.scale_factor();
                let spacing = card.spacing * scale;
                let body = if (spacing - spacing.round()).abs() > 1e-3 {
                    let rows = self.card_rows.entry(format!("{}-{ci}", page.id)).or_default().clone();
                    let gaps = rows.gaps(children.len(), card.spacing, scale);
                    div().flex().flex_col().children(children.into_iter().enumerate().map(|(i, child)| {
                        let gap = if i == 0 { 0.0 } else { gaps.get(i - 1).copied().unwrap_or(card.spacing) };
                        div().relative().flex().flex_col().mt(px(gap)).child(child).child(rows.probe(i, false))
                    }))
                } else {
                    div().flex().flex_col().gap(px(card.spacing)).children(children)
                };
                content = content.child(if card.bare {
                    div().mb(px(8.0)).child(body)
                } else if card.override_card {
                    div().mb(px(8.0)).px(px(12.0)).py(px(8.0)).bg(hsla(p.background_panel)).scaled_border(1.0).border_color(hsla(p.accent_border)).rounded(px(6.0)).child(body)
                } else {
                    crate::flyout::thickness_padding(div().mb(px(d.settings_card_margin.bottom)), d.settings_card_padding).bg(hsla(p.background_panel)).scaled_border(1.0).border_color(hsla(p.border)).rounded(px(6.0)).child(body)
                });
            }
        }
        // Inputs of other pages are dropped so they rebuild from the settings when shown again.
        let prefix = format!("{}-", self.selected);
        self.inputs.retain(|k, _| k.starts_with(&prefix));
        self.text_areas.retain(|k, _| k.starts_with(&prefix));
        self.synced.retain(|k, _| k.starts_with(&prefix));
        self.numbers.retain(|k, _| k.starts_with(&prefix));

        let page_scroll = self.page_scrolls.page(self.selected);
        // The bar keeps its state (a drag, the space an always-expanded bar took) for each page, as each C# page has its
        // own `ScrollViewer`, and lays the page out again when the space it kept for an always-expanded bar is wrong
        // (shown for the first time, or shown again after a resize while it was hidden).
        let page_bar = crate::scroll_bar::vertical(&page_scroll)
            .id(SharedString::from(format!("settings-page-bar-{}", self.selected)))
            .reserved_in_layout(crate::scroll_bar::reserved_width(&page_scroll, cx) > 0.0);
        let entity = cx.entity();
        // The window's focus, before Tab moves it to a control, needs a node of its own.
        crate::a11y::focus_container(div().id("settings"))
            .track_focus(&self.focus)
            .map(crate::focus::tab_navigation)
            // A bubbling handler, as `OnWindowKeyDown`: an open combo box or menu, or an editor over the page, that
            // has the focus takes Escape first.
            .on_key_down(cx.listener(Self::key_down))
            .size_full()
            .relative()
            .flex()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            // Before the body: deferred layers of the same priority stack in the order they are laid out, so the open
            // list or menu in the body stays above the layer that closes it.
            .when(self.open_combo.is_some() || self.open_menu.is_some() || self.open_color.is_some(), |d| {
                let on_change = self.on_change.clone();
                // A row's menu is a `ContextMenu`, which lets the press through; a combo box's drop-down and a color
                // row's `Popup` don't.
                let kind = if self.open_menu.is_some() { crate::dismiss::Kind::ContextMenu } else { crate::dismiss::Kind::Popup };
                d.child(crate::flyout::dismiss_layer(kind, move |_, cx| {
                    on_change(cx);
                    entity.update(cx, |v, cx| {
                        v.open_combo = None;
                        v.open_menu = None;
                        if v.open_color.is_some() {
                            v.close_color_picker(cx);
                        }
                        cx.notify();
                    })
                }))
            })
            .child(sidebar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .children(self.status.as_ref().map(|s| s(cx)).filter(|t| !t.trim().is_empty()).map(|text| {
                        let busy = self.busy.as_ref().and_then(|b| b(cx));
                        status_banner(text, busy, &p, window)
                    }))
                    .child(
                        crate::focus::scroll_viewer(div(), &page_scroll)
                            .id("settings-page")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&page_scroll)
                            .child(match self.max_page_width {
                                // `MaxWidth` is the page's content; the margin is outside it. `HorizontalAlignment.Left`:
                                // the page is as wide as its widest row, up to that width, and the cards stretch to it.
                                Some(width) => div()
                                    .flex()
                                    .items_start()
                                    .child(content.min_w_0().max_w(px(width + d.settings_page_margin.left + d.settings_page_margin.right))),
                                None => content,
                            })
                            .map(|d| crate::scroll_bar::reserve(d, &page_scroll, cx))
                            .child(page_bar),
                    ),
            )
            // A message box over the window, where the system does not disable it: the window takes no clicks.
            .children(crate::message_box::owner_blocker(window.window_handle(), cx))
    }
}

/// The status banner above a settings window's pages (`Border Margin="20,10,20,0" Padding="12,8"` in
/// `Control.Background` with a 1px border and radius 5). Inside, a `Grid ColumnDefinitions="Auto,*" ColumnSpacing="8"`:
/// the indeterminate `ProgressBar` (18 high, centred) while `busy`, and the `TextBlock`, Normal and wrapping. The
/// spacing stays when the bar is hidden, so the text always starts 8 in.
fn status_banner(text: String, busy: Option<std::time::Duration>, p: &sharex_theme::Palette, window: &mut Window) -> AnyElement {
    let bar = busy.map(|elapsed| div().flex_none().self_center().child(crate::progress::indeterminate_bar(elapsed, 18.0, p, window)));
    div()
        .mx(px(20.0))
        .mt(px(10.0))
        .px(px(12.0))
        .py(px(8.0))
        .bg(hsla(p.control_background))
        .scaled_border(1.0)
        .border_color(hsla(p.border))
        .rounded(px(5.0))
        .font_weight(FontWeight::NORMAL)
        .text_color(hsla(p.text))
        .flex()
        .children(bar)
        .child(div().flex_1().min_w_0().ml(px(8.0)).child(crate::line_text::wrapping(text)))
        .into_any_element()
}

/// `MinHeight` of a settings window.
const SETTINGS_MIN_HEIGHT: f32 = 600.0;

/// Opens a settings window (`WindowStartupLocation.CenterScreen`, 950x720, normal title bar). Its width, and its
/// minimum width, is `ShareX.Density.Settings.WindowWidth` (950 at the default spacing). The window opens
/// asynchronously ([`crate::when_open`]).
pub fn open_settings_window(
    title: &str,
    pages: impl Fn(&App) -> Vec<Page> + 'static,
    on_change: impl Fn(&mut App) + 'static,
    cx: &mut App,
) -> gpui::Task<anyhow::Result<gpui::WindowHandle<SettingsView>>> {
    let width = Theme::get(cx).density.settings_window_width;
    let bounds = crate::window_place::centered(None, gpui::size(px(width), px(720.0)), cx);
    let title = SharedString::from(title.to_string());
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(gpui::size(px(width), px(SETTINGS_MIN_HEIGHT))),
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        cx.new(|cx| SettingsView::new(pages, on_change, window, cx))
    })
}

/// Follows a change of the settings windows spacing in an open settings window (`Width` and `MinWidth` are
/// `DynamicResource ShareX.Density.Settings.WindowWidth`): its width and its minimum width move to the new value. GPUI
/// takes the minimum size only when a window opens, so [`crate::set_min_size`] changes it (Windows only: elsewhere the
/// window cannot shrink below the width it opened with until it is opened again).
pub fn follow_window_width(handle: gpui::WindowHandle<SettingsView>, old: &sharex_theme::Density, cx: &mut App) {
    let width = Theme::get(cx).density.settings_window_width;
    if width == old.settings_window_width {
        return;
    }
    let _ = handle.update(cx, |_, window, _| {
        // Before the resize, which the old minimum would clamp.
        crate::set_min_size(window, width, SETTINGS_MIN_HEIGHT);
        if !window.is_maximized() && !window.is_fullscreen() {
            let viewport = window.viewport_size();
            window.resize(gpui::size(px(width), viewport.height));
        }
    });
}

/// Fluent's `TreeViewItemExpandedChevronPathData` (`M0,1 L10,10 20,1 19,0 10,8 1,0 Z`): a down chevron.
const TREE_CHEVRON_EXPANDED: [(f32, f32); 6] = [(0.0, 1.0), (10.0, 10.0), (20.0, 1.0), (19.0, 0.0), (10.0, 8.0), (1.0, 0.0)];
/// Fluent's `TreeViewItemCollapsedChevronPathData` (`M 1,0 10,10 l -9,10 -1,-1 L 8,10 -0,1 Z`): a right chevron,
/// 10 x 20.
const TREE_CHEVRON_COLLAPSED: [(f32, f32); 6] = [(1.0, 0.0), (10.0, 10.0), (1.0, 20.0), (0.0, 19.0), (8.0, 10.0), (0.0, 1.0)];
/// `TreeViewItemExpandCollapseChevronSize`: the toggle's width and height.
const TREE_CHEVRON_SIZE: f32 = 12.0;
/// `TreeViewItemExpandCollapseChevronMargin` (12,0,12,0) around the toggle.
const TREE_CHEVRON_MARGIN: f32 = 12.0;
/// Where a level-0 item's content starts: the chevron's column, as wide on an item without children.
const TREE_CHEVRON_COLUMN: f32 = TREE_CHEVRON_MARGIN + TREE_CHEVRON_SIZE + TREE_CHEVRON_MARGIN;

/// The page the navigation list brings into view at this render: when it has just taken the focus and no other page is
/// already to be brought into view, the page the keyboard is on (`focused`, a page a chevron press focused) or else the
/// selected page.
fn reveal_on_focus(had_focus: bool, has_focus: bool, pending: bool, focused: Option<&'static str>, selected: &'static str) -> Option<&'static str> {
    (has_focus && !had_focus && !pending).then(|| focused.unwrap_or(selected))
}

use crate::layout_round::round as layout_round;

/// The height of a row label, a 13px `TextBlock` in a font whose lines are `line_height` times its size: Avalonia rounds
/// a `TextBlock`'s line up to whole device pixels at `scale`.
fn label_line_height(line_height: f32, scale: f32) -> f32 {
    crate::layout_round::round_up(13.0 * line_height, scale)
}

/// The top and bottom margins of an item at `level` followed by one at `next` (`None` at the end), at `scale` device
/// pixels a pixel. Each `TreeViewItem` has `Margin` 0,1 around its header and its children, so a parent's bottom margin
/// comes after its last child: 1px from a parent to its first child, 2 between siblings, 3 from a last child to the next
/// parent. Avalonia rounds each item's margin to device pixels on its own, so the margins a row ends add up rounded.
fn tree_item_margins(level: usize, next: Option<usize>, scale: f32) -> (f32, f32) {
    let next = next.unwrap_or(0);
    let unit = layout_round(1.0, scale);
    let ends = if next > level { 0 } else { 1 + level - next };
    (unit, ends as f32 * unit)
}

/// The chevron's outline in the toggle whose top left corner is `origin`, at `device` device pixels a pixel: the
/// `Path` has `Stretch="Uniform"` and is centred, so the expanded path's 20 x 10 bounds are scaled to 12 x 6 in the
/// 12px square (the collapsed one's 10 x 20 to 6 x 12), centred as Avalonia arranges it: the path's 6px side rounded
/// up to device pixels (a desired size), then its offset rounded.
fn tree_chevron_points(origin: (f32, f32), device: f32, expanded: bool) -> [(f32, f32); 6] {
    let scale = TREE_CHEVRON_SIZE / 20.0;
    let short = (10.0 * scale * device).ceil() / device;
    let offset = layout_round((TREE_CHEVRON_SIZE - short) / 2.0, device);
    if expanded {
        TREE_CHEVRON_EXPANDED.map(|(x, y)| (origin.0 + x * scale, origin.1 + offset + y * scale))
    } else {
        TREE_CHEVRON_COLLAPSED.map(|(x, y)| (origin.0 + offset + x * scale, origin.1 + y * scale))
    }
}

/// How far below the item's top the toggle is, in an item `height` tall at `scale` device pixels a pixel: centred, and
/// rounded to device pixels as Avalonia's layout rounding does (`Math.Round`, halves to even).
fn tree_chevron_top(height: f32, scale: f32) -> f32 {
    layout_round((height - TREE_CHEVRON_SIZE) / 2.0, scale)
}

/// A tree item's chevron (`PART_ExpandCollapseChevron`), down while `expanded`, right while collapsed, filled in
/// `color`: the toggle is 12px from the item's left edge and centred on its height.
fn tree_chevron(color: Rgba8, expanded: bool) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let x = f32::from(bounds.origin.x);
            let scale = window.scale_factor();
            let y = f32::from(bounds.origin.y) + tree_chevron_top(f32::from(bounds.size.height), scale);
            let pts = tree_chevron_points((x, y), scale, expanded).map(|(x, y)| gpui::point(px(x), px(y)));
            let mut path = gpui::PathBuilder::fill();
            path.add_polygon(&pts, true);
            if let Ok(path) = path.build() {
                window.paint_path(path, hsla(color));
            }
        },
    )
    .absolute()
    .left(px(TREE_CHEVRON_MARGIN))
    .top_0()
    .bottom_0()
    .w(px(TREE_CHEVRON_SIZE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_card_starts_under_the_titles_rounded_height_and_margin() {
        let device = |scale: f32| {
            let line = crate::layout_round::round_up(24.0 * (2724.0 / 2048.0), scale);
            let icon = crate::layout_round::round_up(22.0, scale);
            ((line.max(icon) + title_bottom_margin(line, icon, 14.0, scale)) * scale).round()
        };
        // Measured on Destination settings (#1436): the card's top edge is 46, 58 and 69 device pixels under the
        // title's top at 100%, 125% and 150% (32 + 14, 40 + 17.5 rounded up, 48 + 21).
        assert_eq!(device(1.0), 46.0);
        assert_eq!(device(1.25), 58.0);
        assert_eq!(device(1.5), 69.0);
    }

    #[gpui::test]
    fn a_row_tooltip_sees_whether_the_row_inside_it_is_enabled(cx: &mut gpui::TestAppContext) {
        let check = || Row::check("Check", |_| false, |_, _| {});
        cx.update(|cx| {
            // A card that a hotkey inherits disables its rows after their tooltips are attached.
            let off = check().tooltip("Tip").enabled_when(|_| false);
            assert!(!off.is_enabled(cx) && off.is_check());
            assert!(check().tooltip("Tip").is_enabled(cx));
            let combo = Row::combo("Combo", vec![], |_| 0, |_, _| {}).tooltip("Tip").enabled_when(|_| false);
            assert!(!combo.is_enabled(cx) && !combo.is_check());
            // A row built on render says through its tooltip when it is enabled.
            let custom = || Row::Custom(Rc::new(|_, _| div().into_any_element()));
            assert!(!custom().tooltip_while_enabled("Tip", |_| false).is_enabled(cx));
            assert!(custom().tooltip_while_enabled("Tip", |_| true).is_enabled(cx));
        });
    }

    fn row_tip(shown: bool) -> Rc<RowTip> {
        Rc::new(RowTip { key: "k-tip".into(), text: "Tip".into(), shown, taken: std::cell::Cell::new(false) })
    }

    #[test]
    fn a_labeled_row_takes_its_rows_tooltip_once() {
        // C# sets the tip on the label and the editor (#1104): the labeled row takes it, so the row isn't wrapped.
        let tip = row_tip(true);
        with_row_tip(tip.clone(), || {
            let _ = labeled_row("Label", 210.0, gpui::black(), div().into_any_element(), false);
            // A second labeled row built in the same scope gets none.
            assert!(ROW_TIP.with(|t| t.borrow().is_none()));
        });
        assert!(tip.taken.get());
        // A tip that is off is taken too: the control keeps its wrapper, so its element state stays.
        let off = row_tip(false);
        with_row_tip(off.clone(), || labeled_row("Label", 210.0, gpui::black(), div().into_any_element(), true));
        assert!(off.taken.get());
    }

    /// One labeled row with `label` in a column `width` wide, framed so its bounds can be read.
    struct OneRow(&'static str, f32);

    impl Render for OneRow {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            crate::border::set_scale(window);
            let control = div().debug_selector(|| "control".into()).w(px(100.0)).h(px(4.0)).into_any_element();
            div().w(px(600.0)).child(div().debug_selector(|| "row".into()).child(labeled_row(self.0, self.1, gpui::black(), control, false)))
        }
    }

    /// The row's height and where its control starts.
    fn row_bounds(label: &'static str, width: f32, cx: &mut gpui::TestAppContext) -> (gpui::Pixels, gpui::Pixels) {
        let (_, cx) = cx.add_window_view(|_, _| OneRow(label, width));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let row = cx.debug_bounds("row").expect("the row is drawn");
        let control = cx.debug_bounds("control").expect("the control is drawn");
        (row.size.height, control.origin.x - row.origin.x)
    }

    #[gpui::test]
    fn a_label_longer_than_its_column_stays_on_one_line_and_is_cut(cx: &mut gpui::TestAppContext) {
        // Labels that overflow C#'s `Row(label, editor)` column (210) or an Application settings grid's, where C#
        // keeps them on one line and cuts them at the column's edge (#1334): Task settings in German, Destination
        // settings in Arabic, Application settings' Tray actions (220, #1315).
        let (one, control_x) = row_bounds("Label:", 210.0, cx);
        for (label, width) in [
            ("Größe der Symbolleistenschaltflächen (Pixel):", 210.0),
            ("البريد الإلكتروني / اسم المستخدم:", 210.0),
            ("On tray icon double left click, with a label far longer than its column:", 220.0),
        ] {
            let (height, x) = row_bounds(label, width, cx);
            assert_eq!(height, one, "{label:?} takes one line");
            // The column keeps its width, so the control starts where it does beside a short label.
            assert_eq!(x, control_x + px(width - 210.0), "{label:?} keeps its column");
        }
    }

    /// A 130x40 number box with `suffix` after it, in a row `width` wide.
    struct Suffixed(Option<&'static str>, f32);

    impl Render for Suffixed {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            crate::border::set_scale(window);
            let number_box = div().w(px(130.0)).h(px(40.0)).into_any_element();
            let p = sharex_theme::Palette::dark();
            div().w(px(self.1)).flex().items_start().child(with_suffix(number_box, self.0.map(SharedString::from), &p).debug_selector(|| "suffixed".into()))
        }
    }

    fn suffixed_size(suffix: Option<&'static str>, width: f32, cx: &mut gpui::TestAppContext) -> gpui::Size<gpui::Pixels> {
        let (_, cx) = cx.add_window_view(|_, _| Suffixed(suffix, width));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.debug_bounds("suffixed").expect("the box is drawn").size
    }

    #[gpui::test]
    fn a_number_boxs_suffix_is_beside_it_on_one_line(cx: &mut gpui::TestAppContext) {
        // Application settings > Upload (#1347): the hint is 5px after the box, in the box's row.
        let alone = suffixed_size(None, 600.0, cx);
        assert_eq!((alone.width, alone.height), (px(130.0), px(40.0)));
        assert_eq!(suffixed_size(Some(""), 600.0, cx).width, px(135.0));
        // A hint longer than the row leaves keeps its one line and its width, as in C#'s horizontal `StackPanel`.
        let long = "0 deaktiviert das Limit, with far more words than the 200px row has room for";
        let wide = suffixed_size(Some(long), 2000.0, cx);
        assert!(wide.width > px(300.0), "the hint is measured: {wide:?}");
        assert_eq!(suffixed_size(Some(long), 200.0, cx), wide);
        assert_eq!(wide.height, px(40.0), "the hint doesn't make the row taller");
    }

    #[gpui::test]
    fn a_suffix_goes_on_a_number_row_and_the_search_reads_it(cx: &mut gpui::TestAppContext) {
        let number = Row::number("Simultaneous upload limit:", 0.0, 25.0, |_| 0.0, |_, _| {}).suffix("0 disables the limit");
        assert!(matches!(&number, Row::Number { suffix: Some(s), .. } if s == "0 disables the limit"));
        // The search reads every text in the C# card, the hint beside the box too.
        let mut texts = Vec::new();
        cx.update(|cx| number.search_texts(Some(cx), &mut texts));
        assert!(texts.iter().any(|t| t == "0 disables the limit"), "{texts:?}");
        // Other rows have no suffix and stay as they are.
        assert!(matches!(Row::check("Check", |_| false, |_, _| {}).suffix("x"), Row::Check { .. }));
    }

    /// [`size_controls`] with 130x40 boxes and, with `button`, a 60x32 one.
    struct Sized(bool);

    impl Render for Sized {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            crate::border::set_scale(window);
            let number_box = || div().w(px(130.0)).h(px(40.0)).flex_none().into_any_element();
            let button = self.0.then(|| div().w(px(60.0)).h(px(32.0)).flex_none().into_any_element());
            let p = sharex_theme::Palette::dark();
            let tracks = SizeTracks { label: 181.0, number: 131.0, cross: 11.0 };
            div().w(px(600.0)).flex().items_start().child(div().debug_selector(|| "sized".into()).child(size_controls(number_box(), number_box(), button, tracks, &p)))
        }
    }

    fn sized_size(button: bool, cx: &mut gpui::TestAppContext) -> gpui::Size<gpui::Pixels> {
        let (_, cx) = cx.add_window_view(|_, _| Sized(button));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.debug_bounds("sized").expect("the row is drawn").size
    }

    #[gpui::test]
    fn a_size_rows_boxes_cross_and_button_are_on_one_line(cx: &mut gpui::TestAppContext) {
        // Application settings > Thumbnail size (#1357): `Grid ColumnDefinitions="180,130,Auto,130,Auto"
        // ColumnSpacing="8"` after the label, all as tall as the boxes.
        // Each box's column is 131 and the ×'s 11 (`size_tracks`), 8 apart.
        let plain = sized_size(false, cx);
        assert_eq!(plain, gpui::size(px(131.0 + 8.0 + 11.0 + 8.0 + 131.0), px(40.0)), "one line");
        let with_button = sized_size(true, cx);
        assert_eq!(with_button, gpui::size(plain.width + px(8.0 + 60.0), px(40.0)), "the button follows 8 after the height box's column");
    }

    #[test]
    fn a_number_boxs_step_keeps_its_scale() {
        // A box steps by 1 unless its row says more: Task settings pass `increment = 1`, a `NumericUpDown` that sets
        // none takes Avalonia's `1.0m` ([`Row::default_increment`]), and `step(0.1)` is the text `0.1` (#1371).
        let step = |row: Row| match row {
            Row::Number { step, .. } => step.to_string(),
            _ => panic!("a number row"),
        };
        let number = || Row::number("n", 0.0, 10.0, |_| 0.0, |_, _| {});
        assert_eq!(step(number()), "1");
        assert_eq!(step(number().default_increment()), "1.0");
        assert_eq!(step(number().step(0.1)), "0.1");
        assert_eq!(step(number().step(5.0)), "5");
        assert_eq!(step(number().step_decimal(Decimal::with_scale(250, 2))), "2.50");
        // The setting that suffix, single and disabling rebuild keeps it.
        assert_eq!(step(number().default_increment().suffix("s").single().enabled_when(|_| true)), "1.0");
        assert_eq!(NumberSpec::new(0.0, 1.0, |_| 0.0, |_, _| {}).step.to_string(), "1");
        assert_eq!(NumberSpec::new(0.0, 1.0, |_| 0.0, |_, _| {}).default_increment().step.to_string(), "1.0");
    }

    #[test]
    fn a_size_rows_columns_each_get_a_device_pixel_as_avalonias_stretched_grid_gives_them() {
        // Measured on the C# Thumbnail size row at 100% (#1357): label 181, boxes 131, the × (Segoe UI SemiBold 13px,
        // 9.03 wide) 11.
        assert_eq!(size_tracks(180.0, 9.03, 1.0), SizeTracks { label: 181.0, number: 131.0, cross: 11.0 });
        // At 125%: 225 + 1, 162.5 (to even 162) + 1 and 11.29 (up to 12) + 1 device pixels.
        let t = size_tracks(180.0, 9.03, 1.25);
        for (got, device) in [(t.label, 226.0), (t.number, 163.0), (t.cross, 13.0)] {
            assert!((got * 1.25 - device).abs() < 1e-3, "{t:?}");
        }
    }

    #[gpui::test]
    fn a_size_rows_reset_its_search_text_and_its_enabled_state(cx: &mut gpui::TestAppContext) {
        let spec = |v: f64| NumberSpec::new(50.0, 500.0, move |_| v, |_, _| {});
        let row = Row::size("Thumbnail size:", spec(200.0), spec(150.0)).reset("Reset", |_, _| {});
        assert!(matches!(&row, Row::Size { reset: Some((r, _)), .. } if r == "Reset"));
        // The search reads the label, both boxes' values, the × and the button, as C#'s reads every text in the card.
        let mut texts = Vec::new();
        cx.update(|cx| row.search_texts(Some(cx), &mut texts));
        assert_eq!(texts, ["Thumbnail size:", "200", "150", "×", "Reset"]);
        // Without `cx`, only the text that doesn't follow the settings.
        texts.clear();
        row.search_texts(None, &mut texts);
        assert_eq!(texts, ["Thumbnail size:", "×", "Reset"]);
        assert_eq!(row.control_name(), "Thumbnail size:");
        let row = row.enabled_when(|_| false);
        cx.update(|cx| assert!(!row.is_enabled(cx)));
        // Other rows take no reset button.
        assert!(matches!(Row::number("n", 0.0, 1.0, |_| 0.0, |_, _| {}).reset("Reset", |_, _| {}), Row::Number { .. }));
    }

    #[test]
    fn a_row_without_a_label_leaves_its_tooltip_to_the_rows_wrapper() {
        let tip = row_tip(true);
        with_row_tip(tip.clone(), || ());
        assert!(!tip.taken.get());
        // Labeled rows outside a tipped row take nothing, and the outer scope comes back after an inner one.
        assert!(ROW_TIP.with(|t| t.borrow().is_none()));
        let outer = row_tip(true);
        with_row_tip(outer.clone(), || {
            with_row_tip(row_tip(true), || ());
            assert!(ROW_TIP.with(|t| t.borrow().as_ref().is_some_and(|t| Rc::ptr_eq(t, &outer))));
        });
    }

    #[test]
    fn a_label_beside_a_line_of_text_is_as_tall_as_avalonias_rounded_text_block() {
        // Segoe UI 13px: 17.29 rounded up (the destination settings' Status rows, measured 18 in the C# app).
        assert_eq!(label_line_height(2724.0 / 2048.0, 1.0), 18.0);
        // Inter 13px: 15.73.
        assert_eq!(label_line_height(1.21, 1.0), 16.0);
        // At 150% the Segoe UI line is 25.94 device pixels, 26 rounded up: 17.33, not 18.
        assert_eq!(label_line_height(2724.0 / 2048.0, 1.5) * 1.5, 26.0);
    }

    #[test]
    fn a_stored_value_that_changed_while_its_box_was_edited_is_shown_once_the_box_is_left() {
        let mut synced = HashMap::new();
        assert!(!stored_changed(&mut synced, "k", "a", false), "the first render shows the value it made the box with");
        assert!(!stored_changed(&mut synced, "k", "b", true), "no change while the box is being edited");
        assert!(stored_changed(&mut synced, "k", "b", false), "the change waits until the box is left");
        assert!(!stored_changed(&mut synced, "k", "b", false));
        assert!(stored_changed(&mut synced, "k", "c", false), "a box that isn't being edited shows a change at once");
        // Typing `jpg,` in an extension list stores `jpg`: leaving the box doesn't rewrite it.
        stored_changed(&mut synced, "ext", "jpg, png", false);
        typed(&mut synced, "ext", "jpg".into());
        assert!(!stored_changed(&mut synced, "ext", "jpg", false));
    }

    #[test]
    fn the_tree_chevron_fills_the_12px_toggle_as_fluents_uniform_path_does() {
        let pts = tree_chevron_points((12.0, 10.0), 1.0, true);
        let bounds = pts.iter().fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |(a, b, c, d), &(x, y)| (a.min(x), b.min(y), c.max(x), d.max(y)));
        // 20 x 10 scaled to 12 x 6, centred vertically in the square at (12, 10); the tip at the middle of the bottom.
        assert_eq!(bounds, (12.0, 13.0, 24.0, 19.0));
        assert_eq!(pts[1], (18.0, 19.0));
        // At 150% the 3px offset is 4.5 device pixels, which Avalonia arranges at 4.
        assert_eq!(tree_chevron_points((0.0, 0.0), 1.5, true)[3].1, 4.0 / 1.5);
        // At 225% the path is 13.5 device pixels tall, laid out as 14, so it sits (27 - 14) / 2 = 6.5, rounded to 6, down.
        assert_eq!(tree_chevron_points((0.0, 0.0), 2.25, true)[3].1, 6.0 / 2.25);
        // Collapsed: 10 x 20 scaled to 6 x 12, centred across the square, the tip at the middle of the right side.
        let pts = tree_chevron_points((12.0, 10.0), 1.0, false);
        let bounds = pts.iter().fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |(a, b, c, d), &(x, y)| (a.min(x), b.min(y), c.max(x), d.max(y)));
        assert_eq!(bounds, (15.0, 10.0, 21.0, 22.0));
        assert_eq!(pts[1], (21.0, 16.0));
        // The toggle is centred on the item and rounded as Avalonia rounds: halves go to even.
        assert_eq!(tree_chevron_top(32.0, 1.0), 10.0);
        assert_eq!(tree_chevron_top(29.0, 1.0), 8.0);
        assert_eq!(tree_chevron_top(31.0, 1.0), 10.0);
        assert_eq!(tree_chevron_top(30.0, 1.5), 14.0 / 1.5);
        // A level-0 item's content starts after the 12 + 12 + 12 chevron column.
        assert_eq!(TREE_CHEVRON_COLUMN, 36.0);
    }

    #[test]
    fn a_parents_margin_comes_after_its_children() {
        // General, Notifications, Image, Effects, Thumbnail, Capture (Task settings).
        let levels = [0, 1, 0, 1, 1, 0];
        let margins = |n: usize| tree_item_margins(levels[n], levels.get(n + 1).copied(), 1.0);
        let gaps: Vec<f32> = (0..levels.len() - 1).map(|n| margins(n).1 + margins(n + 1).0).collect();
        assert_eq!(gaps, [1.0, 3.0, 1.0, 2.0, 3.0]);
        // A flat list (Application settings): 2px between items, 1 at either end.
        assert_eq!(tree_item_margins(0, Some(0), 1.0), (1.0, 1.0));
        assert_eq!(tree_item_margins(0, None, 1.0), (1.0, 1.0));
        // The last child closes its parent too.
        assert_eq!(tree_item_margins(1, None, 1.0), (1.0, 2.0));
        // At 175% each 1px margin is 2 device pixels, so a last child's gap to the next parent is 6, not 5.25 rounded.
        let (child_bottom, parent_top) = (tree_item_margins(1, Some(0), 1.75).1, tree_item_margins(0, None, 1.75).0);
        assert_eq!(((child_bottom + parent_top) * 1.75).round(), 6.0);
    }

    #[test]
    fn each_page_keeps_its_own_scroll_position_while_the_window_is_open() {
        let mut scrolls = PageScrolls::default();
        // Region capture, scrolled down.
        scrolls.page("region").set_offset(gpui::point(px(0.0), px(-900.0)));
        // Advanced, the first time: at the top, not where Region capture was left.
        assert_eq!(scrolls.page("advanced").offset(), gpui::point(px(0.0), px(0.0)));
        scrolls.page("advanced").set_offset(gpui::point(px(0.0), px(-120.0)));
        // Back to Region capture: where it was left. Then Advanced again: where that was left.
        assert_eq!(scrolls.page("region").offset().y, px(-900.0));
        assert_eq!(scrolls.page("advanced").offset().y, px(-120.0));
        // A window opened again starts every page at the top.
        let mut reopened = PageScrolls::default();
        assert_eq!(reopened.page("region").offset().y, px(0.0));
    }

    #[test]
    fn with_no_focus_only_the_arrow_keys_move_to_the_search_box() {
        for key in ["up", "down", "left", "right"] {
            assert!(no_focus_arrow(key), "{key}");
        }
        // Tab goes through the tab navigation; the rest do nothing there.
        for key in ["tab", "enter", "space", "home", "end", "pageup", "pagedown", "escape", "a", "add"] {
            assert!(!no_focus_arrow(key), "{key}");
        }
    }

    /// Region capture in Task settings, cut down: three cards and a page hint above them.
    fn region_capture() -> (&'static str, Vec<Card>) {
        let cards = vec![
            Card::bare(vec![Row::hint("Settings for the region capture tool")]),
            Card::new("Mouse actions", vec![Row::combo("Right click:", vec!["Cancel capture".into(), "Remove shape".into()], |_| 0, |_, _| {})]),
            Card::new("Information and magnifier", vec![Row::check("Show magnifier", |_| true, |_, _| {}), Row::number("Magnifier pixel count", 1.0, 35.0, |_| 15.0, |_, _| {})]),
            Card::new("Advanced", vec![Row::button("Reset", |_, _| {}), Row::text("Custom info text", |_| "secret value".into(), |_, _| {}).visible_when(|_| false)]),
            Card::new("Sounds", vec![Row::Custom(Rc::new(|_, _| div().into_any_element())).search_text(["Use custom capture sound", "..."])]),
        ];
        ("Region capture", cards)
    }

    fn texts(cards: &[Card]) -> Vec<(bool, Vec<String>)> {
        cards.iter().map(|c| (c.is_panel(), c.search_texts(None))).collect()
    }

    fn shown(query: &str) -> Vec<bool> {
        let (title, cards) = region_capture();
        shown_cards(title, &texts(&cards), &settings_nav::terms(query))
    }

    #[test]
    fn a_search_shows_the_cards_whose_text_with_the_page_title_has_every_term() {
        // The bare hint isn't a panel: it always shows.
        assert_eq!(shown("region magnifier"), [true, false, true, false, false]);
        assert_eq!(shown("magnifier"), [true, false, true, false, false]);
        // Two terms in one card, in any order, either case.
        assert_eq!(shown("PIXEL show"), [true, false, true, false, false]);
        // A combo box's options and a button's text are searched.
        assert_eq!(shown("remove shape"), [true, true, false, false, false]);
        assert_eq!(shown("reset"), [true, false, false, true, false]);
        // A hidden row's label still is, but a text box's text isn't.
        assert_eq!(shown("custom info"), [true, false, false, true, false]);
        assert_eq!(shown("secret"), [true, false, false, false, false]);
        // The page title alone: every card. An empty query: every card.
        assert_eq!(shown("capture"), [true; 5]);
        assert_eq!(shown("  "), [true; 5]);
        // The terms are in two different cards: the page matches, but no card does.
        assert_eq!(shown("magnifier reset"), [true, false, false, false, false]);
        // Nothing matches.
        assert_eq!(shown("clipboard"), [true, false, false, false, false]);
        // A custom row's text, given with `search_text`: the check box and its "..." button.
        assert_eq!(shown("capture sound"), [true, false, false, false, true]);
        assert_eq!(shown("..."), [true, false, false, false, true]);
    }

    #[test]
    fn the_page_list_and_the_cards_agree_on_every_query() {
        let (title, cards) = region_capture();
        let texts = texts(&cards);
        let panels: Vec<Vec<String>> = texts.iter().filter(|(panel, _)| *panel).map(|(_, t)| t.clone()).collect();
        for query in ["capture sound", "region magnifier", "magnifier", "PIXEL show", "remove shape", "reset", "capture", "", "magnifier reset", "clipboard", "settings for", "ion cap", "35"] {
            let terms = settings_nav::terms(query);
            let listed = page_matches(title, &panels, &terms);
            let shown = shown_cards(title, &texts, &terms);
            // A card the search shows lists its page, and a page the title alone matches shows every card.
            let panel_shown = shown.iter().zip(&texts).any(|(s, (panel, _))| *s && *panel);
            assert!(!panel_shown || listed, "{query:?} shows a card of a page it doesn't list");
            if settings_nav::matches_terms(&terms, std::iter::once(title)) {
                assert!(shown.iter().all(|s| *s), "{query:?} matches the title but hides a card");
            }
            // A query of one term lists the page exactly when it shows one of its panels.
            if terms.len() == 1 {
                assert_eq!(listed, panel_shown, "{query:?}");
            }
        }
        // The page hint isn't searched: "settings for" lists nothing.
        assert!(!page_matches(title, &panels, &settings_nav::terms("settings for")));
    }

    #[test]
    fn the_text_that_follows_the_values_is_read_only_with_the_settings() {
        let (_, cards) = region_capture();
        // Without the settings the number box's value isn't read: "35" (its maximum) and "15" (its value) aren't there.
        assert!(!cards[2].search_texts(None).iter().any(|t| t.contains("15") || t.contains("35")));
        assert_eq!(cards[2].search_texts(None), ["Information and magnifier", "Show magnifier", "Magnifier pixel count"]);
        assert_eq!(cards[3].search_texts(None), ["Advanced", "Reset", "Custom info text"]);
    }

    #[test]
    fn a_settings_control_is_named_after_its_label() {
        let combo = Row::combo("Language:", vec!["English".into()], |_| 0, |_, _| {});
        assert_eq!(combo.control_name().as_ref(), "Language:");
        let text = Row::text("Browser path", |_| String::new(), |_, _| {});
        assert_eq!(text.control_name().as_ref(), "Browser path");
        let number = Row::number("Drop window size", 1.0, 100.0, |_| 1.0, |_, _| {});
        assert_eq!(number.control_name().as_ref(), "Drop window size");
        // A hidden-when row keeps its control's name; a row without a label has none.
        let shown = Row::check("Show tray icon", |_| true, |_, _| {}).visible_when(|_| true);
        assert_eq!(shown.control_name().as_ref(), "Show tray icon");
        assert_eq!(Row::text_buttons(|_| String::new(), |_, _| {}, Vec::new()).control_name().as_ref(), "");
        assert_eq!(Row::hint("A hint").control_name().as_ref(), "");
    }

    #[test]
    fn the_list_brings_the_selected_page_into_view_when_it_takes_the_focus() {
        assert_eq!(reveal_on_focus(false, true, false, None, "imgur"), Some("imgur"), "Tab into the list: the selected page");
        // A press on a parent's chevron focuses that page, which is under the pointer: the list doesn't jump away.
        assert_eq!(reveal_on_focus(false, true, false, Some("text"), "imgur"), Some("text"));
        assert_eq!(reveal_on_focus(true, true, false, None, "imgur"), None, "while it keeps the focus the user scrolls freely");
        assert_eq!(reveal_on_focus(false, false, false, None, "imgur"), None);
        assert_eq!(reveal_on_focus(false, true, true, None, "imgur"), None, "a page already being revealed wins");
    }
}
