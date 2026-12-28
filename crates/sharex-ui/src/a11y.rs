//! Screen reader support for a list whose keyboard focus stays on a container while the arrow keys move a focused
//! item inside it, as the main window's tasks do.
//!
//! The C# app moves the real keyboard focus onto the item (`FocusTaskItem`), and the item's automation peer
//! (`TaskTileAutomationPeer`) is a focusable `ListItem` named after it, with no selection pattern. GPUI keeps the
//! focus on one focus handle per view, so the same announcement comes from AccessKit's active descendant instead:
//!
//! - the element that holds the keyboard focus ([`focus_container`]) is a node of its own, so the focus has a place
//!   in the tree (an element with a focus handle but no role leaves screen readers on the window);
//! - the list ([`list`]) is a `List` node between it and the items;
//! - each item ([`list_item`]) is a `ListItem` named after it, and the focused one claims the focus with
//!   `aria_active_descendant`, which GPUI honours only while an ancestor holds the real focus. Each item answers a
//!   screen reader's request to focus it, which also makes it keyboard-focusable in the tree, as the C# items are.
//!
//! Every element needs an id as well (`div().id(..)`): GPUI makes a node only from an element with an id and a role.
//! The tree is built only while an assistive technology asks for it, so the roles cost nothing otherwise.
//!
//! Lists with a selection (the C# app's `ListBox` and `ComboBox` lists) use [`list_box`] and [`OptionA11y`] instead:
//! a `ListBox` whose items are `ListBoxOption`s with a selected state. UI Automation shows them as the `List` with the
//! Selection pattern and the `ListItem`s with the SelectionItem pattern that Avalonia's peers report, and AccessKit
//! announces a newly selected item even while the keyboard focus stays elsewhere (a search box's suggestions). Each
//! option knows its place in the whole list, so "3 of 16" is right when a virtual list draws only the rows in view.
//!
//! GPUI puts a deferred element (a drop-down list, a flyout) under the window in the tree, not under the element that
//! drew it, so an item of a deferred list can claim the focus only from a focus holder inside the same deferred
//! element (the date picker's flyout, an editable combo's list). A plain combo keeps the focus on its closed part,
//! which is why [`combo_box`] also reports the highlighted item as the combo's value while the list is open.
//!
//! AccessKit reports the tree to UI Automation on Windows, NSAccessibility on macOS and AT-SPI on Linux (X11 and
//! Wayland), with the same names. The platforms map the roles their own way: accesskit_macos 0.26 makes a `ListItem`
//! an `AXGroup` inside the `AXList`, and a `ListBoxOption` an `AXStaticText`.
//!
//! The controls ([`ControlA11y`]) are named after their own text, as Avalonia's peers name a `Button`, `CheckBox` or
//! `MenuItem` after its content, and an icon-only button after its tooltip (ShareX's `ControlStyles.axaml` sets
//! `AutomationProperties.Name` from `ToolTip.Tip`). The text itself is drawn without an id, so it is no `Label` node
//! of its own and the name is read once. UI Automation sees them as the C# app's do: a `Button` with Invoke, a
//! `CheckBox` with Toggle, a toggle switch as a `Button` with Toggle (Avalonia's `ToggleButtonAutomationPeer`), a
//! `MenuItem` with Invoke, Toggle (a check mark or a radio dot) or ExpandCollapse (a submenu). A radio button is a
//! `RadioButton` with SelectionItem, which is what AccessKit makes of a checked state on that role. The menus and the
//! toolbar buttons report being disabled (`A11yDisabledExt`); a control built from a frame its caller goes on styling is
//! announced like an enabled one, without a Click action.

use gpui::{AccessibleAction, App, Role, SharedString, StatefulInteractiveElement, Toggled, Window};

/// What a list item reports to assistive technology.
#[derive(Clone, Debug, PartialEq)]
pub struct ListItemA11y {
    pub role: Role,
    /// The name screen readers read out.
    pub name: SharedString,
    /// Whether the item claims the focus of the container that holds the keyboard focus.
    pub focused: bool,
}

impl ListItemA11y {
    /// A `ListItem` named `name`, focused while the arrow keys put the keyboard focus on it. It has no selected
    /// state: `TaskTileAutomationPeer` has no selection pattern either.
    pub fn new(name: impl Into<SharedString>, focused: bool) -> Self {
        Self { role: Role::ListItem, name: name.into(), focused }
    }

    /// Puts the role, the name and the focus claim on `element`, with `on_focus` answering a screen reader's request
    /// to focus the item.
    pub fn apply<E: StatefulInteractiveElement>(self, element: E, mut on_focus: impl FnMut(&mut Window, &mut App) + 'static) -> E {
        let element = element
            .role(self.role)
            .aria_label(self.name)
            .on_a11y_action(AccessibleAction::Focus, move |_, window, cx| on_focus(window, cx));
        if self.focused {
            element.aria_active_descendant()
        } else {
            element
        }
    }
}

/// The role of the element that holds a list's keyboard focus: a plain `Pane`, so the focus has a node to stay on
/// while no item is focused.
pub const FOCUS_CONTAINER_ROLE: Role = Role::Pane;

/// Makes `element`, which tracks the keyboard focus for a list inside it, a node that holds the focus.
pub fn focus_container<E: StatefulInteractiveElement>(element: E) -> E {
    element.role(FOCUS_CONTAINER_ROLE)
}

/// Makes `element` the `List` node that holds the [`list_item`]s.
pub fn list<E: StatefulInteractiveElement>(element: E) -> E {
    element.role(Role::List)
}

/// Makes `element` a `ListItem` named `name`, reported as focused while `focused` (the item the arrow keys moved
/// to). `on_focus` runs when a screen reader asks to focus the item: it should give the item the keyboard focus.
pub fn list_item<E: StatefulInteractiveElement>(
    element: E,
    name: impl Into<SharedString>,
    focused: bool,
    on_focus: impl FnMut(&mut Window, &mut App) + 'static,
) -> E {
    ListItemA11y::new(name, focused).apply(element, on_focus)
}

/// The role of a list with a selection: UI Automation's `List` with the Selection pattern.
const LIST_BOX_ROLE: Role = Role::ListBox;
/// The role of an item of a [`list_box`]: UI Automation's `ListItem`, with the SelectionItem pattern once it has a
/// selected state.
const OPTION_ROLE: Role = Role::ListBoxOption;

/// Makes `element` the `ListBox` node of a list of `count` items. The element can also be the one that holds the
/// keyboard focus, so its items can claim it.
pub fn list_box<E: StatefulInteractiveElement>(element: E, count: usize) -> E {
    element.role(LIST_BOX_ROLE).aria_size_of_set(count)
}

/// What an item of a [`list_box`] reports to assistive technology.
#[derive(Clone, Debug, PartialEq)]
pub struct OptionA11y {
    /// The name screen readers read out.
    pub name: SharedString,
    /// Read after the name, for what the item shows besides it (a hotkey, a format).
    pub description: Option<SharedString>,
    /// The item's place in the whole list, from 0.
    pub index: usize,
    pub selected: bool,
    /// Whether the item claims the focus of the element that holds the keyboard focus: the item the keyboard is on.
    pub focused: bool,
}

impl OptionA11y {
    pub fn new(name: impl Into<SharedString>, index: usize, selected: bool, focused: bool) -> Self {
        Self { name: name.into(), description: None, index, selected, focused }
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        let description = description.into();
        self.description = (!description.is_empty()).then_some(description);
        self
    }

    /// Puts the role, the name, the place in the list, the selected state and the focus claim on `element`.
    pub fn apply<E: StatefulInteractiveElement>(self, element: E) -> E {
        let mut element = element.role(OPTION_ROLE).aria_label(self.name).aria_position_in_set(self.index).aria_selected(self.selected);
        if let Some(description) = self.description {
            element = element.aria_description(description);
        }
        if self.focused {
            element.aria_active_descendant()
        } else {
            element
        }
    }
}

/// Answers a screen reader's request to focus an item (UI Automation's `SetFocus`), which also makes the item
/// keyboard-focusable in the tree. `on_focus` should move the keyboard to the item, leaving the selection alone, as
/// Avalonia does when an item gets the focus from code.
pub fn on_focus_request<E: StatefulInteractiveElement>(element: E, mut on_focus: impl FnMut(&mut Window, &mut App) + 'static) -> E {
    element.on_a11y_action(AccessibleAction::Focus, move |_, window, cx| on_focus(window, cx))
}

/// Answers a screen reader's press of a control that acts as the mouse button goes down, which only `on_click` would
/// answer otherwise.
pub fn on_press_request<E: StatefulInteractiveElement>(element: E, mut on_press: impl FnMut(&mut Window, &mut App) + 'static) -> E {
    element.on_a11y_action(AccessibleAction::Click, move |_, window, cx| on_press(window, cx))
}

/// The value a combo box reports: the highlighted item while its list is open, so moving the highlight is announced
/// from the closed part that keeps the focus, and otherwise the selected item (Avalonia's `ComboBox` value), or none.
pub fn combo_value(items: &[SharedString], selected: Option<usize>, highlight: Option<usize>, open: bool) -> Option<SharedString> {
    let shown = if open { highlight.or(selected) } else { selected };
    shown.and_then(|i| items.get(i)).cloned()
}

/// Makes `element`, the closed part of a combo box, a `ComboBox` node that is expanded while its list is open and
/// reports `value` (see [`combo_value`]), an empty one when nothing is selected, as Avalonia's does.
pub fn combo_box<E: StatefulInteractiveElement>(element: E, value: Option<SharedString>, expanded: bool) -> E {
    element.role(Role::ComboBox).aria_expanded(expanded).aria_value(value.unwrap_or_default())
}

/// AccessKit's checked state.
pub fn toggled(on: bool) -> Toggled {
    if on { Toggled::True } else { Toggled::False }
}

/// A name, or none when it is empty (an empty `aria_label` would hide a name the platform finds elsewhere).
fn non_empty(name: SharedString) -> Option<SharedString> {
    (!name.trim().is_empty()).then_some(name)
}

/// Names `element` (a combo box or a text box after its label, a button after its tooltip), unless `name` is empty.
/// Inside [`with_help`], it also takes that help text.
pub fn name<E: StatefulInteractiveElement>(element: E, name: impl Into<SharedString>) -> E {
    let element = scoped_help(element);
    match non_empty(name.into()) {
        Some(name) => element.aria_label(name),
        None => element,
    }
}

/// Gives `element` `text` as its description, the nearest AccessKit has to the help text Avalonia makes of a control's
/// `ToolTip.Tip` (`AutomationProperties.HelpText`): the accessibility help on macOS, where Avalonia puts `HelpText`
/// too, AT-SPI's description on Linux (X11 and Wayland), and UI Automation's `FullDescription` on Windows. Windows
/// screen readers find C#'s text under `HelpText`, which AccessKit 0.34 fills only from an empty text box's
/// placeholder. A no-op on an element that isn't a node (no id or no role).
pub fn help_text<E: StatefulInteractiveElement>(element: E, text: impl Into<SharedString>) -> E {
    match non_empty(text.into()) {
        Some(text) => element.aria_description(text),
        None => element,
    }
}

thread_local! {
    /// The help text [`with_help`] hands the controls built inside it.
    static SCOPED_HELP: std::cell::RefCell<Option<SharedString>> = const { std::cell::RefCell::new(None) };
}

/// Builds a settings row with a tooltip (`Row(label, editor, tooltip)`, `ToolTip.SetTip` on the editor): the control
/// nodes `build` makes there and then with [`name`], [`check_box`] or [`RangeA11y::apply`] get `text` as their help
/// text: a combo box, a number box, a check box. A control drawn later (a `RenderOnce` button) or one that sets its own
/// description after naming itself doesn't.
pub fn with_help<R>(text: SharedString, build: impl FnOnce() -> R) -> R {
    /// Puts the outer help text back even if `build` panics.
    struct Restore(Option<SharedString>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let outer = self.0.take();
            SCOPED_HELP.with(|h| *h.borrow_mut() = outer);
        }
    }
    let _restore = Restore(SCOPED_HELP.with(|h| h.replace(Some(text))));
    build()
}

fn scoped_help<E: StatefulInteractiveElement>(element: E) -> E {
    match SCOPED_HELP.with(|h| h.borrow().clone()) {
        Some(text) => help_text(element, text),
        None => element,
    }
}

/// What a control reports to assistive technology: its role, its name and its states.
#[derive(Clone, Debug, PartialEq)]
pub struct ControlA11y {
    pub role: Role,
    /// The name screen readers read out: the control's own text, or its tooltip.
    pub name: Option<SharedString>,
    /// A check box's, toggle switch's, radio button's or menu item's checked state.
    pub toggled: Option<bool>,
    /// Whether the submenu (or the list) the control opens is open.
    pub expanded: Option<bool>,
    /// The keyboard shortcut shown beside a menu item.
    pub shortcut: Option<SharedString>,
}

impl ControlA11y {
    pub fn new(role: Role, name: impl Into<SharedString>) -> Self {
        Self { role, name: non_empty(name.into()), toggled: None, expanded: None, shortcut: None }
    }

    /// A `Button` (UIA Button with Invoke).
    pub fn button(name: impl Into<SharedString>) -> Self {
        Self::new(Role::Button, name)
    }

    /// A `CheckBox` (UIA CheckBox with Toggle).
    pub fn check_box(name: impl Into<SharedString>, checked: bool) -> Self {
        Self::new(Role::CheckBox, name).toggled(checked)
    }

    /// A `ToggleSwitch`: a `Switch`, which UIA shows as a Button with Toggle, as Avalonia's peer reports it.
    pub fn switch(name: impl Into<SharedString>, on: bool) -> Self {
        Self::new(Role::Switch, name).toggled(on)
    }

    /// A `RadioButton` (UIA RadioButton with SelectionItem).
    pub fn radio_button(name: impl Into<SharedString>, checked: bool) -> Self {
        Self::new(Role::RadioButton, name).toggled(checked)
    }

    pub fn toggled(mut self, on: bool) -> Self {
        self.toggled = Some(on);
        self
    }

    pub fn expanded(mut self, expanded: bool) -> Self {
        self.expanded = Some(expanded);
        self
    }

    pub fn shortcut(mut self, shortcut: Option<SharedString>) -> Self {
        self.shortcut = shortcut.and_then(non_empty);
        self
    }

    /// Puts the role, the name and the states on `element`.
    pub fn apply<E: StatefulInteractiveElement>(self, element: E) -> E {
        let mut element = element.role(self.role);
        if let Some(name) = self.name {
            element = element.aria_label(name);
        }
        if let Some(on) = self.toggled {
            element = element.aria_toggled(toggled(on));
        }
        if let Some(expanded) = self.expanded {
            element = element.aria_expanded(expanded);
        }
        if let Some(shortcut) = self.shortcut {
            element = element.aria_keyshortcuts(shortcut);
        }
        element
    }
}

/// Makes `element` a `Button` named `name`.
pub fn button<E: StatefulInteractiveElement>(element: E, name: impl Into<SharedString>) -> E {
    ControlA11y::button(name).apply(element)
}

/// Makes `element` a `CheckBox` named `name`, checked or not.
pub fn check_box<E: StatefulInteractiveElement>(element: E, name: impl Into<SharedString>, checked: bool) -> E {
    ControlA11y::check_box(name, checked).apply(scoped_help(element))
}

/// Makes `element` a toggle switch named `name`, on or off.
pub fn switch<E: StatefulInteractiveElement>(element: E, name: impl Into<SharedString>, on: bool) -> E {
    ControlA11y::switch(name, on).apply(element)
}

/// Makes `element` a `RadioButton` named `name`, checked or not.
pub fn radio_button<E: StatefulInteractiveElement>(element: E, name: impl Into<SharedString>, checked: bool) -> E {
    ControlA11y::radio_button(name, checked).apply(element)
}

/// The role of a menu (a `ContextMenu`'s presenter): UIA's `Menu`.
pub const MENU_ROLE: Role = Role::Menu;

/// Makes `element` the `Menu` node that holds a menu's items. The element can also be the one that holds the menu's
/// keyboard focus, so the highlighted item can claim it.
pub fn menu<E: StatefulInteractiveElement>(element: E) -> E {
    element.role(MENU_ROLE)
}

/// What a menu item reports: a `MenuItem` named after its header, with a checked state for a check mark or a radio
/// dot (Avalonia's `MenuItem` peer has Toggle for both), an expanded state when it has a submenu, and its input
/// gesture as the keyboard shortcut.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuItemA11y {
    pub control: ControlA11y,
    /// Whether the item is the keyboard's highlight, which claims the menu's focus.
    pub focused: bool,
}

impl MenuItemA11y {
    /// `checked` is `None` for an item without a check mark or radio dot, `submenu_open` `None` for one without a
    /// submenu.
    pub fn new(name: impl Into<SharedString>, checked: Option<bool>, submenu_open: Option<bool>, shortcut: Option<SharedString>, focused: bool) -> Self {
        let mut control = ControlA11y::new(Role::MenuItem, name).shortcut(shortcut);
        control.toggled = checked;
        control.expanded = submenu_open;
        Self { control, focused }
    }

    pub fn apply<E: StatefulInteractiveElement>(self, element: E) -> E {
        let element = self.control.apply(element);
        if self.focused {
            element.aria_active_descendant()
        } else {
            element
        }
    }
}

/// A slider's value and range, and what a screen reader's Increment and Decrement do (one small change, as the
/// arrow keys).
#[derive(Clone, Debug, PartialEq)]
pub struct RangeA11y {
    pub name: Option<SharedString>,
    pub value: f64,
    pub min: f64,
    pub max: f64,
    pub step: f64,
}

impl RangeA11y {
    pub fn new(name: impl Into<SharedString>, value: f64, min: f64, max: f64, step: f64) -> Self {
        Self { name: non_empty(name.into()), value, min, max, step }
    }

    /// Puts `role` (`Slider`, or `SpinButton` for a number box), the name and the range on `element`, with
    /// `on_step` answering Increment (`true`) and Decrement (`false`).
    pub fn apply<E: StatefulInteractiveElement>(self, element: E, role: Role, on_step: std::rc::Rc<dyn Fn(bool, &mut Window, &mut App)>) -> E {
        let mut element = scoped_help(element)
            .role(role)
            .aria_numeric_value(self.value)
            .aria_min_numeric_value(self.min)
            .aria_max_numeric_value(self.max);
        if self.step > 0.0 {
            element = element.aria_numeric_value_step(self.step);
        }
        if let Some(name) = self.name {
            element = element.aria_label(name);
        }
        let up = on_step.clone();
        element
            .on_a11y_action(AccessibleAction::Increment, move |_, window, cx| up(true, window, cx))
            .on_a11y_action(AccessibleAction::Decrement, move |_, window, cx| on_step(false, window, cx))
    }
}

/// Names a text box after its label. gpui-component's `Input` is already a `TextInput` node (a `PasswordInput` when
/// masked) with its text as the value; without a name it would read its placeholder, and ShareX's text boxes draw
/// their watermark themselves ([`crate::fields::watermark`]), which [`crate::text_menu::input`] hands to the node as
/// its placeholder.
pub fn text_input(input: gpui::component::input::Input, name: impl Into<SharedString>) -> gpui::component::input::Input {
    match non_empty(name.into()) {
        Some(name) => input.aria_label(name),
        None => input,
    }
}

thread_local! {
    /// The watermark each text box drew in the frame being built, by its input state: [`note_watermark`].
    static WATERMARKS: std::cell::RefCell<std::collections::HashMap<gpui::EntityId, SharedString>> = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// Records that the text box of `state` draws `text` as its watermark in this frame. C#'s `TextBox` gives its
/// `PlaceholderText` to UI Automation as the box's `HelpText` (measured on Avalonia 12, #1136); GPUI Kit's `Input` gives
/// its placeholder to AccessKit, which makes it the `HelpText` while the box is empty. The watermark is drawn while the
/// parent view renders, before the box is laid out, so [`crate::text_menu::input`] finds it when it draws the input of
/// the same state in the same frame. A box that draws a watermark of its own instead of [`crate::fields::watermark`]
/// calls this with it while it renders, and draws its input through [`crate::text_menu::input`].
pub fn note_watermark(state: gpui::EntityId, text: SharedString) {
    WATERMARKS.with(|w| w.borrow_mut().insert(state, text));
}

/// The watermark [`note_watermark`] recorded for `state` in this frame, once.
pub(crate) fn take_watermark(state: gpui::EntityId) -> Option<SharedString> {
    WATERMARKS.with(|w| w.borrow_mut().remove(&state))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rows_help_text_reaches_only_the_controls_built_inside_it() {
        let read = || SCOPED_HELP.with(|h| h.borrow().clone());
        assert_eq!(read(), None);
        let inside = with_help("outer".into(), || {
            let nested = with_help("inner".into(), read);
            (read(), nested)
        });
        assert_eq!(inside, (Some("outer".into()), Some("inner".into())));
        assert_eq!(read(), None);
    }

    #[test]
    fn an_option_reports_its_name_place_selection_and_focus() {
        let option = OptionA11y::new("shot.png", 3, true, false);
        assert_eq!((option.name.as_ref(), option.index, option.selected, option.focused), ("shot.png", 3, true, false));
        assert_eq!(option.description, None);
        assert_eq!(OptionA11y::new("a", 0, false, false).description("Ctrl+Shift+4").description.as_deref(), Some("Ctrl+Shift+4"));
        // An empty description is no description.
        assert_eq!(OptionA11y::new("a", 0, false, false).description("").description, None);
    }

    #[test]
    fn a_combo_reports_the_highlight_while_open_and_the_selection_otherwise() {
        let items: Vec<SharedString> = ["File", "Image", "Text"].map(SharedString::from).to_vec();
        assert_eq!(combo_value(&items, Some(0), Some(2), true).as_deref(), Some("Text"));
        assert_eq!(combo_value(&items, Some(0), None, true).as_deref(), Some("File"));
        assert_eq!(combo_value(&items, Some(0), Some(2), false).as_deref(), Some("File"));
        assert_eq!(combo_value(&items, None, None, false), None);
        // A selection past the items, as call sites pass for "none", reports nothing.
        assert_eq!(combo_value(&items, Some(usize::MAX), None, false), None);
    }

    #[test]
    fn controls_take_the_role_and_state_of_the_avalonia_peers() {
        let b = ControlA11y::button("Close");
        assert_eq!((b.role, b.name.as_deref(), b.toggled, b.expanded), (Role::Button, Some("Close"), None, None));
        let c = ControlA11y::check_box("Show tray icon", true);
        assert_eq!((c.role, c.toggled), (Role::CheckBox, Some(true)));
        // A toggle switch is a Button with Toggle on UI Automation (AccessKit's `Switch`).
        let s = ControlA11y::switch("Favorites", false);
        assert_eq!((s.role, s.toggled), (Role::Switch, Some(false)));
        let r = ControlA11y::radio_button("Region", true);
        assert_eq!((r.role, r.toggled), (Role::RadioButton, Some(true)));
    }

    #[test]
    fn an_empty_name_is_no_name() {
        assert_eq!(ControlA11y::button("").name, None);
        assert_eq!(ControlA11y::button("  ").name, None);
        assert_eq!(ControlA11y::button("OK").shortcut(Some("".into())).shortcut, None);
        assert_eq!(RangeA11y::new("", 1.0, 0.0, 2.0, 1.0).name, None);
    }

    #[test]
    fn menu_items_report_their_check_mark_submenu_and_gesture() {
        let plain = MenuItemA11y::new("Fullscreen", None, None, Some("Print Screen".into()), false);
        assert_eq!(plain.control.role, Role::MenuItem);
        assert_eq!((plain.control.toggled, plain.control.expanded), (None, None));
        assert_eq!(plain.control.shortcut.as_deref(), Some("Print Screen"));
        let checked = MenuItemA11y::new("Show cursor", Some(true), None, None, true);
        assert_eq!(checked.control.toggled, Some(true));
        assert!(checked.focused);
        let parent = MenuItemA11y::new("Monitor", None, Some(false), None, false);
        assert_eq!(parent.control.expanded, Some(false));
    }

    #[test]
    fn the_checked_state_maps_to_accesskit() {
        assert_eq!(toggled(true), Toggled::True);
        assert_eq!(toggled(false), Toggled::False);
    }

    #[test]
    fn an_item_is_a_list_item_named_after_it() {
        let item = ListItemA11y::new("shot.png", false);
        assert_eq!(item.role, Role::ListItem);
        assert_eq!(item.name.as_ref(), "shot.png");
        assert!(!item.focused);
    }

    #[test]
    fn only_the_keyboard_focused_item_claims_the_focus() {
        assert!(ListItemA11y::new("a.png", true).focused);
        assert!(!ListItemA11y::new("b.png", false).focused);
    }

    #[test]
    fn the_focus_container_is_not_a_filtered_out_generic_container() {
        // GPUI drops `GenericContainer` nodes, and the active descendant needs a focused node above it.
        assert_ne!(FOCUS_CONTAINER_ROLE, Role::GenericContainer);
    }
}
