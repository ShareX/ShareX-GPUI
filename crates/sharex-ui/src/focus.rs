//! Keyboard focus between a window's controls, as Avalonia 12.1.6 moves it (`KeyboardNavigationHandler`,
//! `TabNavigation`):
//!
//! - Tab moves the focus to the next control in layout order, Shift+Tab to the previous one. A window is a `Cycle`
//!   container (`TopLevel` overrides `KeyboardNavigation.TabNavigation`), so the focus wraps around at either end.
//! - A control is a tab stop while it is focusable, visible and enabled (`TabNavigation.IsTabStop`), so disabled
//!   controls and the controls of hidden pages are skipped.
//! - While an in-window modal is open ([`modal_scope`]), Tab stays inside it, as it stays inside a modal dialog.
//! - Text boxes don't take Tab: none of ShareX's sets `AcceptsTab`, so Tab leaves single-line and multi-line text
//!   boxes alike.
//! - A single-line text box that Tab or Shift+Tab moves the focus to selects all its text (`TextBox.OnGotFocus`), so
//!   typing replaces it; a multi-line one keeps its caret ([`tabbed`]).
//! - A focused button, check box or toggle switch answers Enter and Space, and the window's own Enter (a dialog's OK)
//!   does not see them. In a window without [`tab_navigation`] (the editor and the other windows that keep their
//!   own keys) Enter and Space stay the window's, as before.
//! - The focus adorner (Fluent's: a square 2px `SystemControlFocusVisualPrimaryBrush` border over the control's edge
//!   with a 1px `SystemControlFocusVisualSecondaryBrush` border inside it, `SystemControlFocusVisualMargin` 0) shows on
//!   a control the keyboard moved the focus to: Tab, Shift+Tab or the arrow keys in a tree ([`moved_by_keyboard`]); a
//!   `ListBox`'s arrow keys focus the next item without it. That is Avalonia's `:focus-visible`, which `InputElement`
//!   sets when the focus arrives with `NavigationMethod.Tab` or `Directional` and clears when the focus leaves. A
//!   click, focus from code and focus restored to a window never show it, and later key presses and mouse moves don't
//!   change it.
//! - The adorner sits in Avalonia's adorner layer, above the control's content, so it is painted after everything
//!   else here, clipped to the control's scroll viewer. Text boxes and combo boxes have no adorner (their Fluent
//!   themes set `FocusAdorner` to null); a combo shows its own highlight (`crate::combo`) and a text box its caret.
//! - A focused control comes into view in its scroll viewer ([`scroll_viewer`]), as `ScrollViewer.OnGotFocus`
//!   brings it there (`BringIntoViewOnFocusChange`).
//! - When the focused control is removed, the window's root takes the focus back ([`initial_focus`]), so Tab goes
//!   on from the first control, as it does in Avalonia once `ClearFocusOnElementRemoved` has cleared the focus.
//! - A press on empty space, a label or a scroll bar doesn't move the focus: Avalonia focuses only a focusable
//!   control under the pointer, so a text box keeps its caret and selectable text its selection
//!   ([`tab_navigation`]). The root takes the focus from a press only while no control has it.
//! - A press on a list's or a tree's empty area doesn't move the focus either: `ListBox` and `TreeView` aren't
//!   focusable, only their items are ([`list_area`], [`list_item`]).
//!
//! GPUI keeps the order: every focusable element registers in paint order, which is the layout order, and
//! `Window::focus_next` wraps. A window takes part by putting [`tab_navigation`] on its root element; controls
//! built with this crate's helpers are tab stops already, and a control built by hand becomes one with
//! [`tab_stop`]. A disabled text input stays focusable in GPUI, so its owner marks it with [`skip_input`].

use crate::hsla;
use gpui::component::input::InputState;
use gpui::{
    px, AnyWindowHandle, App, AvailableSpace, BorderStyle, Bounds, BoxShadow, Context, Corners, Div, Edges, Element,
    ElementId, Entity, FocusHandle, Focusable, Global, GlobalElementId, InspectorElementId, InteractiveElement,
    IntoElement, KeyDownEvent, LayoutId, MouseButton, MouseDownEvent, ParentElement, Pixels, Point, ScrollHandle,
    StatefulInteractiveElement, Styled, WeakEntity, WeakFocusHandle, Window,
};
use sharex_theme::{Palette, Rgba8};
use std::cell::RefCell;

gpui::actions!(sharex_focus, [FocusNextControl, FocusPreviousControl, WindowTabNavigation, InModal]);

struct Bound;
impl Global for Bound {}

/// Binds Tab and Shift+Tab, once. Call it after GPUI Kit's own bindings (`gpui::init`): the bindings have no
/// context, which ranks them with the deepest one, and being added later puts them ahead of a text input's
/// indent. A view that doesn't handle the actions (a window without [`tab_navigation`]) lets Tab fall through to
/// the bindings it had before.
pub fn init(cx: &mut App) {
    if cx.has_global::<Bound>() {
        return;
    }
    cx.bind_keys([gpui::KeyBinding::new("tab", FocusNextControl, None), gpui::KeyBinding::new("shift-tab", FocusPreviousControl, None)]);
    cx.set_global(Bound);
    cx.set_global(Skipped::default());
    cx.set_global(KeyboardFocus::default());
    cx.set_global(TextBoxes::default());
    cx.observe_new(|s: &mut InputState, _, cx| {
        let entry = (s.focus_handle(cx).downgrade(), cx.weak_entity());
        let boxes = &mut cx.default_global::<TextBoxes>().0;
        // Dropped boxes leave the list here.
        boxes.retain(|(h, b)| h.upgrade().is_some() && b.upgrade().is_some());
        boxes.push(entry);
    })
    .detach();
}

/// Puts Tab and Shift+Tab on a window: add it to the window's root element.
///
/// It also keeps a press that reaches the root past every control from moving the focus there. Avalonia focuses the
/// nearest focusable, enabled and visible element under the pointer and nothing else
/// (`FocusManager.OnPreviewPointerEventHandler`), so a press on empty space, a label or a scroll bar keeps the focus:
/// a text box keeps its caret and selectable text its selection. GPUI would focus the root. The root still takes
/// the focus when no control in the window has it (none is focused, or the focused one is gone), because GPUI sends
/// keys to no element of a window without focus, and Tab must work from there.
pub fn tab_navigation<E: InteractiveElement>(element: E) -> E {
    element
        // Never dispatched: it marks the window for `takes_part`. A combo handles `FocusNextControl` on its own
        // trigger, so that action can't tell whether the window takes part.
        .on_action(|_: &WindowTabNavigation, _, _| {})
        .on_action(|_: &FocusNextControl, window, cx| advance(false, window, cx))
        .on_action(|_: &FocusPreviousControl, window, cx| advance(true, window, cx))
        // Bubble listeners run in reverse order: this runs after the controls under the pointer (one of which may
        // have taken the focus) and before the root's own focus listener, which GPUI registers before it and skips
        // once the default is prevented. With no focus, or a focused control that is no longer drawn, the action
        // isn't available (GPUI looks it up from the window's top node), so the root takes the focus.
        .capture_any_mouse_down(|_, window, cx| {
            crate::dismiss::notify_window_mouse_down(window.window_handle(), cx);
        })
        .on_any_mouse_down(|_, window, cx| {
            if takes_part(window, cx) {
                window.prevent_default();
            }
        })
}

/// Marks an in-window modal's root (the scrim and what is on it): while one is open, Tab and Shift+Tab move the
/// focus between its controls only, and the controls behind it are out of the tab order.
pub fn modal_scope<E: InteractiveElement + ParentElement>(element: E) -> E {
    // Never dispatched either: `advance` asks whether a control is inside an element that handles it.
    element.on_action(|_: &InModal, _, _| {}).child(Probe(ProbeKind::Modal))
}

/// Marks a popup drawn deferred at `priority` (`gpui::deferred(..).with_priority(priority)`) that has tab stops, so
/// their focus adorners are painted over it. Call it on the popup's `div()` before adding its children (it adds the
/// first one).
pub fn layer(priority: usize, element: Div) -> Div {
    element.child(Probe(ProbeKind::Layer(priority))).on_children_prepainted(|_, _, _| {
        LAYERS.with(|l| l.borrow_mut().pop());
    })
}

/// Moves the focus to the next tab stop, or the previous one when `back`, past the inputs marked with
/// [`skip_input`] and, while a [`modal_scope`] has tab stops, past everything outside it. It wraps around at the
/// ends. The control it lands on shows the focus adorner.
///
/// In a window without [`tab_navigation`] (only a combo box's Tab gets here) the focus moves between text inputs
/// and combo boxes only, as it did before the window-wide order: that window's buttons don't answer the keyboard.
///
/// This is Tab's move (`NavigationMethod.Tab`), so a single-line text box it lands on selects all its text
/// ([`tabbed`]).
pub fn advance(back: bool, window: &mut Window, cx: &mut App) {
    if step(back, window, cx) {
        select_text_box(window, cx);
    }
}

/// Moves the focus to the first tab stop with an arrow key, from a window where no control has it
/// (`NavigationMethod.Directional`): the adorner shows, but a text box keeps its caret.
pub(crate) fn advance_directional(window: &mut Window, cx: &mut App) {
    step(false, window, cx);
}

/// Tab's move, and whether the focus moved.
fn step(back: bool, window: &mut Window, cx: &mut App) -> bool {
    let start = window.focused(cx);
    let takes_part = takes_part(window, cx);
    let order = cycle(
        start.clone(),
        |window: &mut Window, cx: &mut App| {
            if back {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
            window.focused(cx)
        },
        window,
        cx,
    );
    let skipped = |handle: &FocusHandle| {
        cx.try_global::<Skipped>().is_some_and(|s| s.contains(handle))
            || (!takes_part
                && !window.is_action_available_in(&gpui::component::input::MoveLeft, handle, cx)
                && !window.is_action_available_in(&FocusNextControl, handle, cx))
    };
    let in_modal = |handle: &FocusHandle| window.is_action_available_in(&InModal, handle, cx);
    let pick = choose(start.as_ref(), &order, skipped, in_modal);
    match pick.or(start.clone()) {
        Some(handle) => window.focus(&handle, cx),
        None => window.blur(cx),
    }
    let moved = window.focused(cx) != start;
    if moved {
        moved_by_keyboard(window, cx);
    }
    moved
}

/// The tab stops in order after `start`, stepping with `step` until the focus comes back to one it has been on
/// (`Window::focus_next` wraps). `start` is not in the list.
fn cycle<C, W, S>(start: Option<S>, mut step: impl FnMut(&mut W, &mut C) -> Option<S>, w: &mut W, cx: &mut C) -> Vec<S>
where
    S: PartialEq + Clone,
{
    let mut order = Vec::new();
    loop {
        match step(w, cx) {
            Some(s) if Some(&s) != start.as_ref() && !order.contains(&s) => order.push(s),
            _ => return order,
        }
    }
}

/// Where Tab goes from `start`: the first stop in `order` that isn't skipped. While a modal has stops (the focus
/// is in one, or one of the stops is), only stops inside a modal count.
fn choose<S: Clone>(start: Option<&S>, order: &[S], skipped: impl Fn(&S) -> bool, in_modal: impl Fn(&S) -> bool) -> Option<S> {
    let modal = start.is_some_and(&in_modal) || order.iter().any(|s| !skipped(s) && in_modal(s));
    order.iter().find(|s| !skipped(s) && (!modal || in_modal(s))).cloned()
}

/// The text inputs that are disabled, which GPUI still treats as tab stops. Inputs are marked while they are
/// drawn, from `&App`, so the list is behind a `RefCell`.
#[derive(Default)]
struct Skipped(RefCell<Vec<WeakFocusHandle>>);

impl Global for Skipped {}

impl Skipped {
    fn contains(&self, handle: &FocusHandle) -> bool {
        self.0.borrow().iter().any(|h| h == handle)
    }

    fn set(&self, handle: &FocusHandle, skip: bool) {
        let mut list = self.0.borrow_mut();
        // Dropped inputs leave the list here too.
        list.retain(|h| h.upgrade().is_some() && h != handle);
        if skip {
            list.push(handle.downgrade());
        }
    }
}

/// Takes a text input out of the tab order while `disabled`, as Avalonia skips a disabled `TextBox`. Call it
/// whenever the input is drawn with `Input::disabled(disabled)`.
pub fn skip_input<T: Focusable>(state: &Entity<T>, disabled: bool, cx: &App) {
    let Some(skipped) = cx.try_global::<Skipped>() else { return };
    let handle = state.read(cx).focus_handle(cx);
    if disabled || skipped.contains(&handle) {
        skipped.set(&handle, disabled);
    }
}

/// The control the keyboard moved the focus to last (Avalonia's `:focus-visible`), with its window. There is one
/// for the whole app, as Avalonia has one focused element: focus moving to another window clears it.
#[derive(Default)]
struct KeyboardFocus(Option<(AnyWindowHandle, WeakFocusHandle)>);

impl Global for KeyboardFocus {}

/// The keyboard moved the focus to the focused control (Tab, or an arrow key in a tree or the main window's tasks):
/// it shows the focus adorner until the focus moves again. A control that keeps one focus handle and moves inside it
/// with the arrow keys calls it for each move where Avalonia focuses with `NavigationMethod.Directional`.
pub fn moved_by_keyboard(window: &mut Window, cx: &mut App) {
    let mark = window.focused(cx).map(|f| (window.window_handle(), f.downgrade()));
    cx.default_global::<KeyboardFocus>().0 = mark;
    window.refresh();
}

/// Tab or Shift+Tab moved the focus to the focused control, in a window that moves it itself (`window.focus_next`)
/// rather than with [`advance`]: it shows the focus adorner ([`moved_by_keyboard`]), and a single-line text box
/// selects all its text.
pub fn tabbed(window: &mut Window, cx: &mut App) {
    moved_by_keyboard(window, cx);
    select_text_box(window, cx);
}

/// Every single-line text box (GPUI Kit's `InputState`; a `Textarea` is another type), by its focus handle, so Tab
/// can find the box it lands on. GPUI Kit learns which input has the focus only when the box is drawn again, which a
/// key typed straight after the Tab can come before.
#[derive(Default)]
struct TextBoxes(Vec<(WeakFocusHandle, WeakEntity<InputState>)>);

impl Global for TextBoxes {}

/// Selects all the text of the focused single-line text box, as `TextBox.OnGotFocus` does when the focus comes from
/// Tab or Shift+Tab (`NavigationMethod.Tab && !AcceptsReturn`, with text to select). Avalonia's `NumericUpDown` and
/// editable `ComboBox` hold such a box, so number boxes and edit combos do it too. A multi-line box, a box focused by a
/// click, by code or by an access key, and one an arrow key reached (`Directional`) keep the caret where it was.
fn select_text_box(window: &mut Window, cx: &mut App) {
    let Some(focused) = window.focused(cx) else { return };
    let Some(boxes) = cx.try_global::<TextBoxes>() else { return };
    let Some(state) = boxes.0.iter().find(|(h, _)| *h == focused).and_then(|(_, b)| b.upgrade()) else { return };
    state.update(cx, |s, cx| {
        if !s.value().is_empty() {
            s.select_all(window, cx);
        }
    });
}

/// The focus moved inside a control that keeps one focus handle, but not by keyboard navigation, so the adorner goes:
/// a click on another item of a list (`NavigationMethod.Pointer`), or a `ListBox`'s arrow keys, which focus the next
/// `ListBoxItem` with `NavigationMethod.Unspecified` (`SelectingItemsControl.MoveSelection` calls `Focus()`). Other
/// focus changes clear it on their own.
pub fn moved_without_adorner(window: &mut Window, cx: &mut App) {
    let here = window.window_handle();
    let state = cx.default_global::<KeyboardFocus>();
    if state.0.as_ref().is_some_and(|(w, _)| *w == here) {
        state.0 = None;
        window.refresh();
    }
}

/// Whether `handle` is focused and got the focus from the keyboard, so its control shows the focus adorner. For a
/// control that draws its own adorner (a list's focused item, a combo's highlight).
pub fn keyboard_focused(handle: &FocusHandle, window: &Window, cx: &mut App) -> bool {
    let adorned = &mut cx.default_global::<SelfAdorned>().0;
    adorned.retain(|h| h.upgrade().is_some());
    if !adorned.iter().any(|h| h == handle) {
        adorned.push(handle.downgrade());
    }
    marked(window, cx).is_some_and(|f| f == *handle)
}

/// The controls that draw their own focus adorner ([`keyboard_focused`]): a list, a combo, the task area. While one
/// of them has the focus, the tab stops inside it (a list row's buttons) show none.
#[derive(Default)]
struct SelfAdorned(Vec<WeakFocusHandle>);

impl Global for SelfAdorned {}

/// The focus handle of a list that is one tab stop, kept across frames under `id` (unique in its view). Avalonia's
/// `ListBox`, `TreeView` and a `ListBox` of tab headers are `KeyboardNavigation.TabNavigation="Once"`: Tab enters
/// the list on its selected item and leaves it on the next Tab; the arrow keys move between the items.
pub fn list_focus(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> FocusHandle {
    window.use_keyed_state(id, cx, |_, cx| cx.focus_handle().tab_stop(true)).read(cx).clone()
}

/// The scroll position of a list that is one tab stop, kept across frames under `id`: track it on the list and
/// scroll to the item the keyboard moves to (`ScrollHandle::scroll_to_item`), as `ListBox` brings its focused item
/// into view.
pub fn keyed_scroll(id: &str, window: &mut Window, cx: &mut App) -> ScrollHandle {
    window.use_keyed_state(gpui::SharedString::from(format!("{id}-scroll")), cx, |_, _| ScrollHandle::new()).read(cx).clone()
}

/// The kind of list [`list_keys`] makes: which arrow keys it takes, and whether they keep the focus adorner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKind {
    /// A `ListBox`: Up and Down. The arrow keys move the focus without the adorner.
    Vertical,
    /// A `ListBox` of tab headers in a horizontal panel: Left and Right, without the adorner.
    Horizontal,
    /// A `TreeView`: Up and Down, and the item they move to shows the adorner (`NavigationMethod.Directional`).
    Tree,
}

/// Makes `element` a list that is one tab stop with `handle` ([`list_focus`]): the arrow keys of its `kind`, Home and
/// End move to another of its `count` items, from `active`, stopping at the ends, and call `select` with it. Draw the
/// focus adorner on the item at `active` while [`keyboard_focused`] is true for `handle`: after Tab, and in a tree
/// after the arrow keys too. Mark each item with [`list_item`], so that a press on it focuses the list
/// ([`list_area`]).
pub fn list_keys<E: InteractiveElement>(
    element: E,
    handle: &FocusHandle,
    count: usize,
    active: Option<usize>,
    kind: ListKind,
    select: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> E {
    list_area(element, handle).on_key_down(move |e: &KeyDownEvent, window, cx| {
        // A window that took the key first (a hotkey being captured) keeps it.
        if e.keystroke.modifiers.modified() || window.default_prevented() {
            return;
        }
        let Some(next) = list_step(e.keystroke.key.as_str(), kind == ListKind::Horizontal, count, active) else { return };
        cx.stop_propagation();
        if Some(next) != active {
            select(next, window, cx);
            if kind == ListKind::Tree {
                moved_by_keyboard(window, cx);
            } else {
                moved_without_adorner(window, cx);
            }
        }
    })
}

/// Makes `element` the part of a list or tree that holds its focus `handle` (one tab stop for the whole list), whose
/// items are marked with [`list_item`]. A press on an item gives the list the focus, as a press on a `ListBoxItem`
/// or `TreeViewItem` focuses it. A press anywhere else in it (below the last item, between items, on its scroll bar)
/// leaves the focus where it is: `ListBox` and `TreeView` aren't focusable themselves, and Avalonia focuses only a
/// focusable element under the pointer (`FocusManager.OnPreviewPointerEventHandler`), so a text box keeps its caret.
/// While no control in the window has the focus (none is focused, or the focused one is no longer drawn), the list
/// still takes it, so the keyboard has somewhere to go, as the window's root does ([`tab_navigation`]).
///
/// [`list_keys`] calls it; a list that handles its own keys calls it instead of `track_focus`.
pub fn list_area<E: InteractiveElement>(element: E, handle: &FocusHandle) -> E {
    // The press starts unmarked on the way down (capture), an item marks it on the way back up, and the list reads
    // it after its items: bubble listeners run in reverse order, and a parent registers its listeners before its
    // children. This one runs before the list's own focus listener, which GPUI registered before it and skips once
    // the default is prevented.
    element
        .track_focus(handle)
        .capture_any_mouse_down(|_, _, _| ITEM_PRESS.set(false))
        .on_any_mouse_down(|_, window, cx| {
            if !press_focuses_list(ITEM_PRESS.take(), takes_part(window, cx)) {
                window.prevent_default();
            }
        })
}

/// Marks `element` as an item of a [`list_area`]: a press on it gives the list the focus. A control inside the item
/// that takes the focus itself (a row's button) still does.
pub fn list_item<E: InteractiveElement>(element: E) -> E {
    element.on_any_mouse_down(|_, _, _| ITEM_PRESS.set(true))
}

/// Whether a press inside a list gives it the focus: a press on an item does, a press elsewhere in it only while
/// no control in a window with [`tab_navigation`] has the focus (`focused`: one that is drawn has it).
fn press_focuses_list(on_item: bool, focused: bool) -> bool {
    on_item || !focused
}

thread_local! {
    /// Whether the press a [`list_area`] is handling landed on one of its [`list_item`]s.
    static ITEM_PRESS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Where a key moves the keyboard in a list of `count` items from `active` (`SelectingItemsControl` with
/// `WrapSelection` off): one item along the list's direction, or to either end. `None` for a key the list leaves
/// alone; with nothing active, any of them goes to the first item.
pub fn list_step(key: &str, horizontal: bool, count: usize, active: Option<usize>) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let (back, on) = if horizontal { ("left", "right") } else { ("up", "down") };
    match (key, active) {
        ("home", _) => Some(0),
        ("end", _) => Some(last),
        (k, None) if k == back || k == on => Some(0),
        (k, Some(i)) if k == back => Some(i.saturating_sub(1).min(last)),
        (k, Some(i)) if k == on => Some((i + 1).min(last)),
        _ => None,
    }
}

/// The item the keyboard is on in a list whose selection is `selected`: Tab into a list with nothing selected focuses
/// its first item (`TabOnceActiveElement` falls back to the first container), without selecting it.
pub fn keyboard_item(selected: Option<usize>, count: usize) -> Option<usize> {
    selected.or((count > 0).then_some(0))
}

/// A click on item `index` of a list with `handle` ([`list_focus`]), whose keyboard item is `active`: the list takes
/// the focus, and another item takes it without the focus adorner (`NavigationMethod.Pointer`).
pub fn list_clicked(handle: &FocusHandle, index: usize, active: Option<usize>, window: &mut Window, cx: &mut App) {
    if active != Some(index) {
        moved_without_adorner(window, cx);
    }
    window.focus(handle, cx);
}

/// What a mouse press on an item of a `ListBox` or `TreeView` does, by button. The item selects as the button goes
/// down, not when it comes up (`ItemSelectionEventTriggers.ShouldTriggerSelection`: the left and right buttons of a
/// mouse select on `PointerPressed`), and only the left button moves the focus (`FocusManager` focuses on a left
/// press). The middle and other buttons do neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ItemPress {
    select: bool,
    focus: bool,
}

/// [`ItemPress`] for a press of `button`.
fn item_press(button: MouseButton) -> ItemPress {
    match button {
        MouseButton::Left => ItemPress { select: true, focus: true },
        MouseButton::Right => ItemPress { select: true, focus: false },
        _ => ItemPress { select: false, focus: false },
    }
}

/// Makes `element`, item `index` of a list with `handle` ([`list_focus`]) whose keyboard item is `active`, select as a
/// `ListBoxItem` or `TreeViewItem` does with a mouse: a left press gives the list the focus
/// ([`list_clicked`]) and calls `select`, a right press calls `select` and leaves the focus where it is, and other
/// buttons do nothing. The release does nothing, so a press that drags off the item has still selected it. A left press
/// that a focusable control in the item took (a button: GPUI focuses it and prevents the default, as its parents
/// would otherwise take the focus) is the control's, as Avalonia's `Button` handles it, and selects nothing. A screen
/// reader's click selects the item without moving the focus, as UI Automation's `Select` does.
pub fn select_on_press<E: StatefulInteractiveElement>(
    element: E,
    handle: &FocusHandle,
    index: usize,
    active: Option<usize>,
    select: impl Fn(&mut Window, &mut App) + 'static,
) -> E {
    let select = std::rc::Rc::new(select);
    let on_press = select.clone();
    let handle = handle.clone();
    element
        .on_any_mouse_down(move |e: &MouseDownEvent, window, cx| {
            let press = item_press(e.button);
            if press.focus && window.default_prevented() {
                return;
            }
            if press.focus {
                list_clicked(&handle, index, active, window, cx);
            } else {
                // Keeps the list from taking the focus: GPUI focuses it on any button, after this listener.
                window.prevent_default();
            }
            if press.select {
                on_press(window, cx);
            }
        })
        .on_a11y_action(gpui::AccessibleAction::Click, move |_, window, cx| select(window, cx))
}

/// The focused handle if the keyboard moved the focus to it. Drops the mark once the focus has moved some other
/// way: a click or code focused something else in its window, or another window took the focus.
fn marked(window: &Window, cx: &mut App) -> Option<FocusHandle> {
    let here = window.window_handle();
    let focused = window.focused(cx);
    let active = window.is_window_active();
    let state = cx.default_global::<KeyboardFocus>();
    let (keep, hit) = mark_state(state.0.as_ref().map(|(w, h)| (*w == here, focused.as_ref().is_some_and(|f| h == f))), active);
    if !keep {
        state.0 = None;
    }
    if hit { focused } else { None }
}

/// What happens to the mark, given whether it is in this window and on its focused control (`None`: no mark) and
/// whether this window is active: whether it stays, and whether it marks this window's focused control.
fn mark_state(mark: Option<(bool, bool)>, active: bool) -> (bool, bool) {
    match mark {
        None => (true, false),
        Some((true, true)) => (true, true),
        // The focus moved in its window without the keyboard.
        Some((true, false)) => (false, false),
        // Another window is active, so the focus moved there (Avalonia's `KeyboardDevice` follows it).
        Some((false, _)) => (!active, false),
    }
}

/// Makes a clickable control a tab stop while `enabled`: it takes the focus from Tab or a click, shows Fluent's
/// focus adorner while focused from the keyboard, comes into view when focused, and Enter and Space click it.
///
/// A disabled control is not a tab stop and a click doesn't focus it, but it stays focusable: a button that
/// disables itself when pressed (Split, Check, Run while they work) keeps the focus, without the adorner, so Tab
/// goes on from it. GPUI would otherwise leave the window with a focus that is no longer drawn, where Tab finds
/// no window to handle it.
///
/// Enter and Space click the control only in a window with [`tab_navigation`]; elsewhere they go on to the window
/// (the editor's Enter continues its task even after a toolbar button was clicked).
pub fn tab_stop<E>(element: E, enabled: bool, p: &Palette) -> E
where
    E: StatefulInteractiveElement + Styled + ParentElement,
{
    tab_stop_with(element, enabled, p, None)
}

/// [`tab_stop`] for a control whose adorner outlines one part of it, Fluent's `IsTemplateFocusTarget` (a
/// `ToggleSwitch`'s `SwitchAreaGrid`, under its header): `ring` gives that part's bounds from the control's. The
/// whole control still comes into view when it takes the focus, as Avalonia brings the focused control into view.
pub(crate) fn tab_stop_ring_on<E>(element: E, enabled: bool, p: &Palette, ring: fn(Bounds<Pixels>) -> Bounds<Pixels>) -> E
where
    E: StatefulInteractiveElement + Styled + ParentElement,
{
    tab_stop_with(element, enabled, p, Some(ring))
}

fn tab_stop_with<E>(element: E, enabled: bool, p: &Palette, ring: Option<fn(Bounds<Pixels>) -> Bounds<Pixels>>) -> E
where
    E: StatefulInteractiveElement + Styled + ParentElement,
{
    let mut element = element.tab_index(0);
    if !enabled {
        return element
            .tab_stop(false)
            .capture_any_mouse_down(|_, window, cx| {
                if takes_part(window, cx) {
                    window.prevent_default();
                }
            })
            .capture_key_down(|e: &KeyDownEvent, window, _| {
                if is_activation_key(e) {
                    window.prevent_default();
                }
            });
    }
    // The adorner covers the control's edge, border included; an absolute child is placed inside the border.
    let border = element.style().border_widths.clone();
    let width = |w: Option<gpui::AbsoluteLength>| match w {
        Some(gpui::AbsoluteLength::Pixels(w)) => w,
        _ => px(0.0),
    };
    let outset = Edges { top: width(border.top), right: width(border.right), bottom: width(border.bottom), left: width(border.left) };
    element
        .child(FocusMark { target: None, colors: Some(focus_colors(p)), outset, ring })
        // Before GPUI's key-down listener, which runs in the bubble phase and skips a prevented key.
        .capture_key_down(|e: &KeyDownEvent, window, cx| {
            if is_activation_key(e) && !takes_part(window, cx) {
                window.prevent_default();
            }
        })
        // GPUI clicks the element when Enter or Space is released after being pressed on it. Its key-down listener
        // comes before this one, so stopping the key here keeps it from the window (a dialog's Enter) only.
        // A window that took the key first (`Window::prevent_default` while it captures a hotkey) gets it back.
        .on_key_down(|e: &KeyDownEvent, window, cx| {
            if is_activation_key(e) && !window.default_prevented() {
                cx.stop_propagation();
            }
        })
}

/// The focus adorner for a control that tracks `handle` itself (a slider), while the keyboard focused it. Add it
/// as a child of the control; it also brings the control into view when it takes the focus.
pub fn adorner_for(handle: &FocusHandle, p: &Palette) -> impl IntoElement + use<> {
    FocusMark { target: Some(handle.clone()), colors: Some(focus_colors(p)), outset: Edges::default(), ring: None }
}

/// The focus adorner for a focusable element without a border whose focus handle GPUI made (`tab_index`), such as
/// a selectable text block. Add it as a child; it also brings the element into view when it takes the focus.
pub fn adorner(p: &Palette) -> impl IntoElement + use<> {
    FocusMark { target: None, colors: Some(focus_colors(p)), outset: Edges::default(), ring: None }
}

/// Brings the control into view in its [`scroll_viewer`] when `handle` takes the focus, for a focusable control
/// without the adorner (a text box, a combo box). Add it as a child of the control.
pub fn reveal(handle: &FocusHandle) -> impl IntoElement + use<> {
    FocusMark { target: Some(handle.clone()), colors: None, outset: Edges::default(), ring: None }
}

/// A view's focus handle, focused: for a window's root, so that Tab has a window to start from (with nothing
/// focused, GPUI dispatches keys to no element of the view). [`keep_focus`] keeps the window focused.
pub fn initial_focus<T: 'static>(window: &mut Window, cx: &mut Context<T>) -> FocusHandle {
    let handle = cx.focus_handle();
    window.focus(&handle, cx);
    keep_focus(&handle, window, cx);
    handle
}

/// When the focused control goes from the window, `root` takes the focus back, so Tab and the window's shortcuts still
/// work; when a menu that had the focus goes, the focus goes back to what the menu took it from
/// ([`crate::flyout::focus_to_give_back`]).
pub fn keep_focus<T: 'static>(root: &FocusHandle, window: &mut Window, cx: &mut Context<T>) {
    let root = root.clone();
    cx.on_focus_lost(window, move |_, window, cx| match crate::flyout::focus_to_give_back(window, cx).filter(|f| root.contains(f, window)) {
        Some(target) => {
            window.focus(&target, cx);
            // GPUI draws no frame for a focus moved here, and only a frame gives the box its text input back.
            window.defer(cx, |window, _| window.refresh());
        }
        None => window.focus(&root, cx),
    })
    .detach();
}

/// Makes `element` a scroll viewer that brings a focused control into view, scrolling as little as it can
/// (`ScrollContentPresenter.BringDescendantIntoView`). Call it on the scroll container's `div()` before adding its
/// children (it adds the first one), then give it an id, `overflow_y_scroll` and `track_scroll(scroll)`.
pub fn scroll_viewer(element: Div, scroll: &ScrollHandle) -> Div {
    element.child(Probe(ProbeKind::Viewer(scroll.clone()))).on_children_prepainted(|_, _, _| {
        VIEWERS.with(|v| v.borrow_mut().pop());
    })
}

thread_local! {
    /// The scroll viewers whose children are being prepainted, innermost last.
    static VIEWERS: RefCell<Vec<ScrollHandle>> = const { RefCell::new(Vec::new()) };
    /// The priorities of the deferred popups ([`layer`]) whose children are being prepainted, innermost last.
    static LAYERS: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    /// Whether an in-window modal ([`modal_scope`]) was prepainted after the focused control's adorner.
    static MODAL_DRAWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The scroll offset that brings `target` into `viewport` with the least movement; the top (left) edge wins when
/// the target is larger than the viewport. Offsets are negative, down to `-max`.
fn reveal_offset(viewport: Bounds<Pixels>, target: Bounds<Pixels>, offset: Point<Pixels>, max: Point<Pixels>) -> Point<Pixels> {
    let axis = |start: Pixels, len: Pixels, t_start: Pixels, t_len: Pixels, offset: Pixels, max: Pixels| {
        let (end, t_end) = (start + len, t_start + t_len);
        let moved = if t_start < start {
            offset + (start - t_start)
        } else if t_end > end {
            offset - (t_end - end).min(t_start - start)
        } else {
            offset
        };
        moved.clamp(-max, px(0.0))
    };
    Point {
        x: axis(viewport.origin.x, viewport.size.width, target.origin.x, target.size.width, offset.x, max.x),
        y: axis(viewport.origin.y, viewport.size.height, target.origin.y, target.size.height, offset.y, max.y),
    }
}

/// What a [`Probe`] records when it is prepainted.
enum ProbeKind {
    /// A scroll viewer, put on [`VIEWERS`] before its other children are prepainted.
    Viewer(ScrollHandle),
    /// A deferred popup's priority, put on [`LAYERS`] likewise.
    Layer(usize),
    /// An in-window modal is drawn in this frame.
    Modal,
}

/// A zero-size first child that records where its parent is while the parent's children are prepainted.
struct Probe(ProbeKind);

impl Element for Probe {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let style = crate::element::absolute_style();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut Window, _: &mut App) {
        match &self.0 {
            ProbeKind::Viewer(scroll) => VIEWERS.with(|v| v.borrow_mut().push(scroll.clone())),
            ProbeKind::Layer(priority) => LAYERS.with(|l| l.borrow_mut().push(*priority)),
            ProbeKind::Modal => MODAL_DRAWN.set(true),
        }
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), _: &mut Window, _: &mut App) {}
}

/// A child laid over its control (absolute, inset 0) that draws the focus adorner on top of the control while the
/// keyboard focused it, and brings the control into view when it takes the focus.
///
/// Without a `target` it stands for its parent, a control whose focus handle GPUI made: it registers a handle of
/// its own on its node, and its parent is focused when the focused tab stop contains that node. Inside a control
/// that draws its own adorner ([`SelfAdorned`], a list whose rows hold buttons) it shows nothing.
struct FocusMark {
    target: Option<FocusHandle>,
    colors: Option<(Rgba8, Rgba8)>,
    /// The control's border, which the adorner covers too.
    outset: Edges<Pixels>,
    /// The part of the control the adorner outlines, from the control's bounds (border included); all of it if `None`.
    ring: Option<fn(Bounds<Pixels>) -> Bounds<Pixels>>,
}

/// The control last brought into view in each window, so that a control comes into view once each time it takes
/// the focus, and the user can scroll away from it.
#[derive(Default)]
struct Revealed(Vec<(AnyWindowHandle, WeakFocusHandle)>);

impl Global for Revealed {}

/// Whether the control behind `key` has just taken the focus in this window, so it should come into view.
fn arrived(key: &FocusHandle, focused: bool, window: &Window, cx: &mut App) -> bool {
    let here = window.window_handle();
    let list = &mut cx.default_global::<Revealed>().0;
    list.retain(|(_, h)| h.upgrade().is_some());
    let at = list.iter().position(|(w, _)| *w == here);
    let current = at.is_some_and(|i| list[i].1 == *key);
    match (focused, current, at) {
        (true, false, Some(i)) => list[i].1 = key.downgrade(),
        (true, false, None) => list.push((here, key.downgrade())),
        (false, true, Some(i)) => {
            list.remove(i);
        }
        _ => {}
    }
    focused && !current
}

impl Element for FocusMark {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        // Only a mark that stands for its parent keeps state (its own handle), under its parent's id.
        self.target.is_none().then(|| "sharex-focus-adorner".into())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let style = crate::element::cover_style();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(&mut self, id: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        let (key, focused) = match &self.target {
            Some(target) => (target.clone(), target.is_focused(window)),
            None => {
                let Some(id) = id else { return };
                let own = window.with_element_state::<FocusHandle, _>(id, |own, _| {
                    let own = own.unwrap_or_else(|| cx.focus_handle());
                    (own.clone(), own)
                });
                window.set_focus_handle(&own, cx);
                let focused = own.within_focused(window, cx)
                    && window.focused(cx).is_some_and(|f| f.tab_stop && !cx.try_global::<SelfAdorned>().is_some_and(|a| a.0.iter().any(|h| *h == f)));
                (own, focused)
            }
        };
        if arrived(&key, focused, window, cx) {
            bring_into_view(bounds, window);
        }
        // Every mark checks the keyboard mark, so a focus change by click or code drops it in the frame it happens.
        let by_keyboard = marked(window, cx).is_some();
        let Some((primary, secondary)) = self.colors else { return };
        if !focused || !by_keyboard {
            return;
        }
        let o = self.outset;
        let bounds = Bounds::new(bounds.origin - gpui::point(o.left, o.top), gpui::size(bounds.size.width + o.left + o.right, bounds.size.height + o.top + o.bottom));
        let bounds = self.ring.map_or(bounds, |ring| ring(bounds));
        // A modal over the control hides its adorner, as the overlay covers Avalonia's adorner layer. The modal is
        // prepainted after the control (it is drawn over the window), and the adorner is painted after both.
        let in_modal = window.focused(cx).is_some_and(|f| window.is_action_available_in(&InModal, &f, cx));
        if !in_modal {
            MODAL_DRAWN.set(false);
        }
        // Painted after the whole window (the adorner layer), over the popup the control is in but under the
        // popups above it, and clipped as the control is.
        let mut ring = gpui::canvas(|_, _, _| {}, move |b, _, window, _| {
            if in_modal || !MODAL_DRAWN.get() {
                paint_adorner(b, primary, secondary, window);
            }
        })
        .w(bounds.size.width)
        .h(bounds.size.height)
        .into_any_element();
        ring.layout_as_root(bounds.size.map(AvailableSpace::Definite), window, cx);
        let priority = LAYERS.with(|l| l.borrow().last().copied()).unwrap_or(0);
        window.defer_draw(ring, bounds.origin, priority, Some(window.content_mask()));
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), _: &mut Window, _: &mut App) {}
}

/// Scrolls the innermost scroll viewer being prepainted so that `bounds` is in view, from the next frame.
pub(crate) fn bring_into_view(bounds: Bounds<Pixels>, window: &mut Window) {
    let Some(scroll) = VIEWERS.with(|v| v.borrow().last().cloned()) else { return };
    let offset = reveal_offset(scroll.bounds(), bounds, scroll.offset(), scroll.max_offset());
    if offset != scroll.offset() {
        scroll.set_offset(offset);
        window.on_next_frame(|window, _| window.refresh());
    }
}

/// Fluent's adorner over `bounds`: 2px of the primary brush at the edge, 1px of the secondary one inside it, with
/// square corners (the adorner has no corner radius and covers the control's rounded ones). Both are `Border`s, so
/// their widths round as a `BorderThickness` does ([`crate::border::width_at`]): 3 and 2 device pixels at 150%
/// (measured on the reference's Hash checker Browse button, #1080).
fn paint_adorner(bounds: Bounds<Pixels>, primary: Rgba8, secondary: Rgba8, window: &mut Window) {
    let clear = gpui::transparent_black();
    let scale = window.scale_factor();
    let (outer, inner_width) = (px(crate::border::width_at(2.0, scale)), px(crate::border::width_at(1.0, scale)));
    window.paint_quad(gpui::quad(bounds, Corners::default(), clear, Edges::all(outer), hsla(primary), BorderStyle::Solid));
    let inner = Bounds::new(bounds.origin + gpui::point(outer, outer), gpui::size((bounds.size.width - outer * 2.0).max(px(0.0)), (bounds.size.height - outer * 2.0).max(px(0.0))));
    window.paint_quad(gpui::quad(inner, Corners::default(), clear, Edges::all(inner_width), hsla(secondary), BorderStyle::Solid));
}

/// Whether the focused control is in a window with [`tab_navigation`].
fn takes_part(window: &Window, cx: &App) -> bool {
    window.is_action_available(&WindowTabNavigation, cx)
}

fn is_activation_key(e: &KeyDownEvent) -> bool {
    matches!(e.keystroke.key.as_str(), "enter" | "space") && !e.keystroke.modifiers.modified()
}

/// The adorner as a style, for an element whose keyboard focus GPUI doesn't track (a menu's highlighted item): the
/// element's square corners, its border in the primary brush, and two inset rings inside it. Nothing changes size,
/// so the layout stays put.
pub(crate) fn adorner_style(s: gpui::StyleRefinement, primary: Rgba8, secondary: Rgba8) -> gpui::StyleRefinement {
    let ring = |color: Rgba8, width: f32| BoxShadow { color: hsla(color), offset: gpui::point(px(0.0), px(0.0)), blur_radius: px(0.0), spread_radius: px(width), inset: true };
    s.rounded(px(0.0)).border_color(hsla(primary)).shadow(vec![ring(secondary, 3.0), ring(primary, 2.0)])
}

/// The focus adorner on an element whose keyboard focus GPUI doesn't track (a menu's highlighted item).
pub fn adorn<E: Styled>(mut element: E, primary: Rgba8, secondary: Rgba8) -> E {
    let style = std::mem::take(element.style());
    *element.style() = adorner_style(style, primary, secondary);
    element
}

/// `SystemControlFocusVisualPrimaryBrush` and `SystemControlFocusVisualSecondaryBrush`. Measured on the C# app in
/// the dark theme (#FFFFFF, then #111111 over #2B2B2B, so black at 60%); the light theme's black and white at 60%
/// are Fluent's light resources, not measured.
pub fn focus_colors(p: &Palette) -> (Rgba8, Rgba8) {
    if p.is_dark() {
        (Rgba8::rgb(0xFFFFFF), Rgba8::argb(0x99000000))
    } else {
        (Rgba8::rgb(0x000000), Rgba8::argb(0x99FFFFFF))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Steps through `order` from `start` (wrapping, like `Window::focus_next`) and returns where Tab lands.
    fn land_in(order: &[u32], start: Option<u32>, back: bool, skip: &[u32], modal: &[u32]) -> Option<u32> {
        let mut at = start;
        let after = cycle(
            start,
            |_: &mut (), _: &mut ()| {
                if order.is_empty() {
                    return at;
                }
                let i = match at.and_then(|a| order.iter().position(|&o| o == a)) {
                    Some(i) if back => (i + order.len() - 1) % order.len(),
                    Some(i) => (i + 1) % order.len(),
                    None if back => order.len() - 1,
                    None => 0,
                };
                at = Some(order[i]);
                at
            },
            &mut (),
            &mut (),
        );
        choose(start.as_ref(), &after, |s| skip.contains(s), |s| modal.contains(s)).or(start)
    }

    fn land(order: &[u32], start: Option<u32>, back: bool, skip: &[u32]) -> Option<u32> {
        land_in(order, start, back, skip, &[])
    }

    #[test]
    fn tab_moves_to_the_next_stop_and_wraps() {
        assert_eq!(land(&[1, 2, 3], Some(1), false, &[]), Some(2));
        assert_eq!(land(&[1, 2, 3], Some(3), false, &[]), Some(1));
        assert_eq!(land(&[1, 2, 3], Some(1), true, &[]), Some(3));
        assert_eq!(land(&[1, 2, 3], Some(2), true, &[]), Some(1));
    }

    #[test]
    fn with_nothing_focused_tab_starts_at_either_end() {
        assert_eq!(land(&[1, 2, 3], None, false, &[]), Some(1));
        assert_eq!(land(&[1, 2, 3], None, true, &[]), Some(3));
    }

    #[test]
    fn disabled_inputs_are_skipped_in_both_directions() {
        assert_eq!(land(&[1, 2, 3, 4], Some(1), false, &[2, 3]), Some(4));
        assert_eq!(land(&[1, 2, 3, 4], Some(4), true, &[2, 3]), Some(1));
        assert_eq!(land(&[1, 2, 3], Some(2), false, &[3]), Some(1));
    }

    #[test]
    fn the_focus_stays_put_when_only_skipped_stops_are_left() {
        assert_eq!(land(&[1, 2, 3], Some(1), false, &[2, 3]), Some(1));
        assert_eq!(land(&[2, 3], None, false, &[2, 3]), None);
        assert_eq!(land(&[], None, false, &[]), None);
        assert_eq!(land(&[], Some(7), false, &[]), Some(7));
    }

    #[test]
    fn an_open_modal_keeps_tab_inside_it() {
        // 1 and 2 are behind the scrim, 3 and 4 on the modal.
        let modal = [3, 4];
        assert_eq!(land_in(&[1, 2, 3, 4], Some(4), false, &[], &modal), Some(3));
        assert_eq!(land_in(&[1, 2, 3, 4], Some(3), true, &[], &modal), Some(4));
        // The focus is still behind the scrim (the button that opened it): Tab goes into the modal.
        assert_eq!(land_in(&[1, 2, 3, 4], Some(1), false, &[], &modal), Some(3));
        assert_eq!(land_in(&[1, 2, 3, 4], Some(1), true, &[], &modal), Some(4));
        // A modal whose only stop is focused keeps it.
        assert_eq!(land_in(&[1, 2, 3], Some(3), false, &[], &[3]), Some(3));
        // A modal without stops that can take the focus doesn't hold Tab.
        assert_eq!(land_in(&[1, 2, 3], Some(1), false, &[3], &[3]), Some(2));
    }

    #[test]
    fn the_arrow_keys_move_along_a_list_without_wrapping() {
        assert_eq!(list_step("down", false, 4, Some(1)), Some(2));
        assert_eq!(list_step("up", false, 4, Some(1)), Some(0));
        assert_eq!(list_step("down", false, 4, Some(3)), Some(3));
        assert_eq!(list_step("up", false, 4, Some(0)), Some(0));
        assert_eq!(list_step("home", false, 4, Some(2)), Some(0));
        assert_eq!(list_step("end", false, 4, Some(0)), Some(3));
        // Nothing selected yet: the first item.
        assert_eq!(list_step("down", false, 4, None), Some(0));
        assert_eq!(list_step("up", false, 4, None), Some(0));
        // A strip of tab headers goes with Left and Right; a list leaves those to the window.
        assert_eq!(list_step("right", true, 3, Some(0)), Some(1));
        assert_eq!(list_step("left", true, 3, Some(1)), Some(0));
        assert_eq!(list_step("down", true, 3, Some(0)), None);
        assert_eq!(list_step("right", false, 3, Some(0)), None);
        assert_eq!(list_step("down", false, 0, None), None);
        assert_eq!(list_step("space", false, 3, Some(0)), None);
        // With nothing selected the keyboard is on the first item, so Down goes to the second.
        assert_eq!(keyboard_item(None, 3), Some(0));
        assert_eq!(keyboard_item(Some(2), 3), Some(2));
        assert_eq!(keyboard_item(None, 0), None);
        assert_eq!(list_step("down", false, 3, keyboard_item(None, 3)), Some(1));
    }

    #[test]
    fn only_a_press_on_an_item_focuses_a_list() {
        // An item: the list takes the focus, from a text box or from nothing.
        assert!(press_focuses_list(true, true));
        assert!(press_focuses_list(true, false));
        // The empty area: the focused control keeps it.
        assert!(!press_focuses_list(false, true));
        // Nothing has the focus: the list takes it, so the keyboard reaches the window.
        assert!(press_focuses_list(false, false));
    }

    #[test]
    fn only_keyboard_navigation_marks_a_control() {
        // No mark: nothing shows the adorner, and nothing changes.
        assert_eq!(mark_state(None, true), (true, false));
        // The marked control still has the focus: it shows the adorner, whatever keys or mouse moves came since.
        assert_eq!(mark_state(Some((true, true)), true), (true, true));
        assert_eq!(mark_state(Some((true, true)), false), (true, true));
        // A click or code moved the focus in that window: the mark goes, and doesn't come back with the focus.
        assert_eq!(mark_state(Some((true, false)), true), (false, false));
        // Another window drawn while the marked one is active keeps the mark; an active other window drops it.
        assert_eq!(mark_state(Some((false, false)), false), (true, false));
        assert_eq!(mark_state(Some((false, false)), true), (false, false));
    }

    fn b(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(gpui::point(px(x), px(y)), gpui::size(px(w), px(h)))
    }

    #[test]
    fn a_focused_control_comes_into_view_with_the_least_scrolling() {
        let viewport = b(0.0, 100.0, 400.0, 300.0);
        let max = gpui::point(px(0.0), px(1000.0));
        let at = |y: f32| gpui::point(px(0.0), px(y));
        // Already in view: nothing moves.
        assert_eq!(reveal_offset(viewport, b(10.0, 150.0, 100.0, 32.0), at(-40.0), max), at(-40.0));
        // Below: scrolled until its bottom edge meets the viewport's.
        assert_eq!(reveal_offset(viewport, b(10.0, 420.0, 100.0, 32.0), at(-40.0), max), at(-92.0));
        // Above: scrolled until its top edge meets the viewport's.
        assert_eq!(reveal_offset(viewport, b(10.0, 60.0, 100.0, 32.0), at(-100.0), max), at(-60.0));
        // Taller than the viewport: its top edge wins.
        assert_eq!(reveal_offset(viewport, b(10.0, 200.0, 100.0, 500.0), at(0.0), max), at(-100.0));
        // Never past the ends.
        assert_eq!(reveal_offset(viewport, b(10.0, 90.0, 100.0, 32.0), at(-5.0), max), at(0.0));
        assert_eq!(reveal_offset(viewport, b(10.0, 1600.0, 100.0, 32.0), at(0.0), max), at(-1000.0));
    }

    #[test]
    fn only_unmodified_enter_and_space_activate() {
        let key = |s: &'static str| KeyDownEvent { keystroke: gpui::Keystroke::parse(s).unwrap(), is_held: false, prefer_character_input: false };
        assert!(is_activation_key(&key("enter")));
        assert!(is_activation_key(&key("space")));
        assert!(!is_activation_key(&key("ctrl-enter")));
        assert!(!is_activation_key(&key("shift-space")));
        assert!(!is_activation_key(&key("tab")));
    }

    #[test]
    fn the_adorner_brushes_follow_the_theme() {
        assert_eq!(focus_colors(&Palette::get(sharex_theme::ThemeKind::Dark)), (Rgba8::rgb(0xFFFFFF), Rgba8::argb(0x99000000)));
        assert_eq!(focus_colors(&Palette::get(sharex_theme::ThemeKind::Light)), (Rgba8::rgb(0x000000), Rgba8::argb(0x99FFFFFF)));
    }

    #[test]
    fn a_list_item_selects_on_a_left_or_right_press_and_only_the_left_focuses() {
        assert_eq!(item_press(MouseButton::Left), ItemPress { select: true, focus: true });
        assert_eq!(item_press(MouseButton::Right), ItemPress { select: true, focus: false });
        assert_eq!(item_press(MouseButton::Middle), ItemPress { select: false, focus: false });
        assert_eq!(item_press(MouseButton::Navigate(gpui::NavigationDirection::Back)), ItemPress { select: false, focus: false });
    }
}
