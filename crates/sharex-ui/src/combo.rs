//! Keyboard handling shared by every combo box, as Avalonia 12.1.6's `ComboBox` does it (non-editable, the default
//! `WrapSelection = false` and `IsTextSearchEnabled = true`).
//!
//! - Closed: Enter, Space, F4 or Alt+Up/Down opens the list. Up and Down select the previous or next item at once,
//!   stopping at the ends. Home, End, PageUp and PageDown do nothing.
//! - Open: the selected item has the keyboard highlight. Up, Down, Home and End move it, stopping at the ends, and
//!   scroll it into view. PageUp and PageDown scroll the list by a page and leave the highlight where it is (the
//!   list's `ScrollViewer` takes them; seen on the reference with real keys: the next Down goes on from the old
//!   highlight). Enter or Space selects the highlighted item and closes the list. Esc, F4 or
//!   Alt+Up/Down closes it without changing the selection.
//! - Tab and Shift+Tab close the list and move the focus on.
//! - Typing selects the first item that starts with what was typed in the last second, ignoring case, and leaves
//!   the list open or closed as it was.
//! - The mouse wheel over a focused, closed combo selects the next item (down) or the previous one, stopping at the
//!   ends; over an open one it does nothing (`ComboBox.OnPointerWheelChanged`).
//! - A press of any button outside the open list closes it and goes no further, the combo's own one too, which leaves
//!   it closed (the drop-down `Popup`'s light dismiss, [`crate::dismiss::Kind::Popup`]).
//!
//! Screen readers see the closed part as a `ComboBox`, expanded while the list is open, whose value is the selected
//! item, or the highlighted one while the list is open (`crate::a11y::combo_box`).
//!
//! A keyboard-focused combo is drawn with Fluent's focus highlight (the accent at 60% over the control's
//! background), and the highlighted item with Fluent's focus rectangle once the keyboard has moved it. Neither shows
//! after a click, as in Avalonia, where they belong to `:focus-visible`.

use crate::border::ScaledBorder;
use crate::hsla;
use gpui::{
    div, prelude::FluentBuilder, px, App, Bounds, ElementId, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Pixels, ScrollDelta, ScrollEvent, ScrollHandle, SharedString, Styled, Window,
};
use sharex_theme::{approach, Palette, Rgba8};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The key context of a focused combo box.
pub(crate) const CONTEXT: &str = "ShareXCombo";

/// Tab and Shift+Tab, which the window binds (`crate::focus`); a combo handles them on its own trigger.
pub use crate::focus::{FocusNextControl, FocusPreviousControl};

/// How long typed text keeps adding to the search (`SelectingItemsControl`'s one-second `DispatcherTimer`).
const TEXT_SEARCH_TIMEOUT: Duration = Duration::from_secs(1);

/// The modifier keys that change what a key does to a combo.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub alt: bool,
    pub shift: bool,
}

/// What a key does to a combo box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    /// Open the list.
    Open,
    /// Close the list and keep the selection.
    Close,
    /// Select this item; the list stays closed (Up and Down on a closed combo).
    Select(usize),
    /// Select this item and close the list (Enter or Space on the highlighted item).
    Commit(usize),
    /// Move the keyboard highlight in the open list.
    Highlight(usize),
    /// Scroll the open list a page down (`true`) or up.
    Page(bool),
    /// Close the list if it is open and move the focus to the next control, or the previous one when `back`.
    Tab { back: bool },
    /// The key is the combo's, but there is nothing to do (Enter or Space with nothing highlighted).
    Ignore,
}

/// What `key` does to a combo with `count` items. `highlight` is the highlighted item while the list is open.
/// `None` means the key is not the combo's.
pub(crate) fn key_action(key: &str, mods: Mods, open: bool, selected: Option<usize>, highlight: Option<usize>, count: usize) -> Option<Action> {
    let toggle = if open { Action::Close } else { Action::Open };
    match key {
        // `ComboBox.OnKeyDown`: F4 without Alt, or Alt with Up or Down, toggles the list.
        "f4" if !mods.alt => return Some(toggle),
        "up" | "down" if mods.alt => return Some(toggle),
        "tab" => return Some(Action::Tab { back: mods.shift }),
        _ => {}
    }
    if !open {
        return match key {
            "enter" | "space" => Some(Action::Open),
            // `SelectNext` and `SelectPrevious` with `WrapSelection` off: nothing past either end.
            "down" => {
                let next = selected.map_or(0, |s| s + 1);
                (next < count).then_some(Action::Select(next))
            }
            "up" => selected.filter(|&s| s > 0 && s <= count).map(|s| Action::Select(s - 1)),
            _ => None,
        };
    }
    let highlight = highlight.filter(|&h| h < count);
    match (key, highlight) {
        ("escape", _) => Some(Action::Close),
        // `ListBoxItem.OnKeyDown` selects the focused item, and `ComboBox.UpdateSelectionFromEvent` closes the list.
        ("enter" | "space", Some(h)) => Some(Action::Commit(h)),
        ("enter" | "space", None) => Some(Action::Ignore),
        // With nothing selected the combo itself keeps the focus, and Up or Down moves it to the first item.
        ("up" | "down", None) => (count > 0).then_some(Action::Highlight(0)),
        // `ItemsControl.OnKeyDown` moves the focus between items (`VirtualizingStackPanel.GetControl`, no wrap).
        ("up", Some(h)) => (h > 0).then(|| Action::Highlight(h - 1)),
        ("down", Some(h)) => (h + 1 < count).then(|| Action::Highlight(h + 1)),
        ("pagedown", _) => Some(Action::Page(true)),
        ("pageup", _) => Some(Action::Page(false)),
        ("home", Some(_)) => Some(Action::Highlight(0)),
        ("end", Some(_)) => Some(Action::Highlight(count - 1)),
        // A vertical panel answers Left and Right with the same item, which it focuses again from the keyboard.
        ("left" | "right", Some(h)) => Some(Action::Highlight(h)),
        _ => None,
    }
}

/// What a wheel step over a combo does (`ComboBox.OnPointerWheelChanged`). `dy` is the step's vertical delta, negative
/// for down, and `None` means the step is not the combo's and scrolls what is under it.
/// - Closed and focused: down selects the next item and anything else the previous one, stopping at the ends, where
///   the step is left to the parent.
/// - Open: the step is swallowed, so the window does not scroll under the list.
/// - Closed and not focused: nothing.
fn wheel_action(dx: f32, dy: f32, shift: bool, open: bool, focused: bool, selected: Option<usize>, count: usize) -> Option<Action> {
    if open {
        return Some(Action::Ignore);
    }
    // Avalonia raises no event without a delta; GPUI also sends empty ones at the ends of touchpad gestures.
    if !focused || (dx == 0.0 && dy == 0.0) {
        return None;
    }
    // GPUI turns Shift+wheel into a sideways step (on Windows), where Avalonia keeps the wheel's vertical delta.
    let dy = if dy == 0.0 && shift { dx } else { dy };
    let key = if dy < 0.0 { "down" } else { "up" };
    key_action(key, Mods::default(), false, selected, None, count)
}

/// Type-to-select (`SelectingItemsControl.OnTextInput`): typed text adds to the search term until a second passes
/// without typing, and the first item that starts with the term, ignoring case, is selected.
#[derive(Clone, Debug, Default)]
pub(crate) struct TextSearch {
    term: String,
    last: Option<Instant>,
}

impl TextSearch {
    /// Adds `text` typed at `now` and returns the item to select, if one matches.
    pub(crate) fn push(&mut self, text: &str, now: Instant, items: &[SharedString]) -> Option<usize> {
        if self.last.is_some_and(|last| now.duration_since(last) >= TEXT_SEARCH_TIMEOUT) {
            self.term.clear();
        }
        self.term.push_str(text);
        self.last = Some(now);
        find(items, &self.term)
    }

    /// The text typed so far.
    #[cfg(test)]
    fn term(&self) -> &str {
        &self.term
    }
}

/// The first item that starts with `term`, ignoring case (`StringComparison.OrdinalIgnoreCase`).
fn find(items: &[SharedString], term: &str) -> Option<usize> {
    if term.is_empty() {
        return None;
    }
    items.iter().position(|item| starts_with_ignore_case(item, term))
}

/// `string.StartsWith(term, StringComparison.OrdinalIgnoreCase)`: characters compared after Unicode's simple
/// (one-to-one) upper-case mapping.
fn starts_with_ignore_case(text: &str, term: &str) -> bool {
    let mut text = text.chars();
    term.chars().all(|t| text.next().is_some_and(|c| simple_upper(c) == simple_upper(t)))
}

/// Unicode's simple upper case of `c`. `char::to_uppercase` gives the full mapping; where that is longer than one
/// character, the simple mapping is the character itself, except for the Greek letters with ypogegrammeni, whose
/// simple upper case is the matching letter with prosgegrammeni (UnicodeData.txt).
pub(crate) fn simple_upper(c: char) -> char {
    // .NET's ordinal casing leaves the dotless i and the long s as they are, so they match neither I nor S.
    if matches!(c, '\u{131}' | '\u{17F}') {
        return c;
    }
    let mut upper = c.to_uppercase();
    if let (Some(one), None) = (upper.next(), upper.next()) {
        return one;
    }
    let to = match c as u32 {
        u @ (0x1F80..=0x1F87 | 0x1F90..=0x1F97 | 0x1FA0..=0x1FA7) => u + 8,
        0x1FB3 => 0x1FBC,
        0x1FC3 => 0x1FCC,
        0x1FF3 => 0x1FFC,
        _ => return c,
    };
    char::from_u32(to).unwrap_or(c)
}

/// The text a key types, for the search: none with Control, Alt, the platform key or Fn held, and none for Space,
/// which opens the list instead.
pub(crate) fn typed_text(e: &KeyDownEvent) -> Option<&str> {
    let m = e.keystroke.modifiers;
    if m.control || m.alt || m.platform || m.function {
        return None;
    }
    e.keystroke.key_char.as_deref().filter(|t| !t.is_empty() && !t.chars().all(char::is_whitespace) && !t.chars().any(char::is_control))
}

/// The keyboard state of one combo box that lasts from frame to frame.
#[derive(Clone, Debug, Default)]
struct Nav {
    /// The highlighted item while the list is open.
    highlight: Option<usize>,
    /// The keyboard moved the highlight, so it is drawn (Avalonia focuses the selected item on opening without
    /// `:focus-visible`, and an arrow key focuses the next one with it).
    ring: bool,
    /// The focus came from a click or from the list, so the combo has no focus highlight (`:focus-visible` is off).
    quiet: bool,
    was_open: bool,
    search: TextSearch,
    /// The item the wheel selected since the call site last drew the combo, so a second step in the same frame
    /// moves on from it.
    wheel_selected: Option<usize>,
}

impl Nav {
    /// Follows the call site's open state: on opening, the selected item gets the highlight (`ComboBox`'s
    /// `TryFocusSelectedItem`); on closing, the highlight goes. Returns the item to scroll into view.
    fn sync(&mut self, open: bool, selected: Option<usize>, count: usize) -> Option<usize> {
        let mut scroll = None;
        if open && !self.was_open {
            self.highlight = selected.filter(|&s| s < count);
            self.ring = false;
            self.quiet = true;
            scroll = self.highlight;
        } else if !open {
            self.highlight = None;
            self.ring = false;
        }
        self.was_open = open;
        scroll
    }
}

/// The keyboard state of one combo box, kept across frames by [`state`].
pub struct ComboState {
    focus: FocusHandle,
    scroll: ScrollHandle,
    nav: Nav,
}

impl ComboState {
    /// The highlight to draw in the open list.
    pub fn list(&self) -> ListKeys {
        ListKeys { highlight: self.nav.highlight, ring: self.nav.ring, scroll: self.scroll.clone() }
    }
}

/// The keyboard highlight of an open list, for [`crate::form::combo_list`].
#[derive(Clone, Default)]
pub struct ListKeys {
    pub highlight: Option<usize>,
    pub ring: bool,
    pub scroll: ScrollHandle,
}

/// The keyboard state of the combo `id`, kept while the combo is drawn in consecutive frames.
pub fn state(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> Entity<ComboState> {
    window.use_keyed_state(id, cx, |_, cx| ComboState { focus: cx.focus_handle().tab_stop(true), scroll: ScrollHandle::new(), nav: Nav::default() })
}

/// Opens (`true`) or closes a combo's list.
pub type OnOpen = Rc<dyn Fn(bool, &mut Window, &mut App)>;
/// Selects an item of a combo (its list's click handler).
pub type OnSelect = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// What a combo box's call site knows: whether it is open and enabled, its items and selection, and how to open,
/// close and select. `select` may close the list (it is usually the list's `on_select`) or leave it open.
pub struct ComboKeys {
    pub open: bool,
    pub enabled: bool,
    pub items: Vec<SharedString>,
    pub selected: Option<usize>,
    pub set_open: OnOpen,
    pub select: OnSelect,
}

impl ComboKeys {
    pub fn new(
        open: bool,
        items: Vec<SharedString>,
        selected: Option<usize>,
        set_open: impl Fn(bool, &mut Window, &mut App) + 'static,
        select: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self { open, enabled: true, items, selected, set_open: Rc::new(set_open), select: Rc::new(select) }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// [`state`] and [`keyboard`] in one: the closed part with the keyboard, and the highlight for the open list.
pub fn attach(
    id: impl Into<ElementId>,
    trigger: gpui::Stateful<gpui::Div>,
    keys: ComboKeys,
    p: &Palette,
    window: &mut Window,
    cx: &mut App,
) -> (gpui::Stateful<gpui::Div>, ListKeys) {
    let state = state(id, window, cx);
    let trigger = keyboard(trigger, &state, keys, p, window, cx);
    let list = state.read(cx).list();
    (trigger, list)
}

/// Gives a combo box's closed part (`form::combo_box` or `fields::combo`) the keyboard: it takes the focus, handles
/// the keys above and draws the focus highlight. `p` is the palette the trigger was drawn with. Read the list's
/// highlight ([`ComboState::list`]) after this, which updates it when the list opens.
pub fn keyboard(mut trigger: gpui::Stateful<gpui::Div>, state: &Entity<ComboState>, keys: ComboKeys, p: &Palette, window: &mut Window, cx: &mut App) -> gpui::Stateful<gpui::Div> {
    let count = keys.items.len();
    // The trigger's corner radius, for the focus highlight's border when it draws that itself.
    let radius = trigger.style().corner_radii.top_left.map_or(px(0.0), |r| r.to_pixels(window.rem_size()));
    // Under the list (drawn deferred at priority 3 by the call site), over the rest of the window.
    let dismiss = keys.open.then(|| {
        let set_open = keys.set_open.clone();
        crate::dismiss::window_layer("combo-dismiss", crate::dismiss::Kind::Popup, 2, window.viewport_size(), move |w, cx| set_open(false, w, cx))
    });
    let focused = state.update(cx, |s, _| {
        if let Some(i) = s.nav.sync(keys.open, keys.selected, count) {
            s.scroll.scroll_to_item(i);
        }
        s.nav.wheel_selected = None;
        let focused = s.focus.is_focused(window);
        if !focused {
            s.nav.quiet = false;
        }
        focused
    });
    // A `ComboBox` node; the drop-down list is drawn deferred, outside it, so the highlight is its value while open.
    let value = crate::a11y::combo_value(&keys.items, keys.selected, state.read(cx).nav.highlight, keys.open);
    let trigger = crate::a11y::combo_box(trigger, value, keys.open).children(dismiss);
    if !keys.enabled {
        return trigger;
    }
    let focus = state.read(cx).focus.clone();
    // Avalonia's `:focus-visible`: on for focus from the keyboard (Tab), off for a click, for focus from code and
    // after the list, and it stays while the pointer moves.
    let highlight_fill = focused && !keys.open && !state.read(cx).nav.quiet && crate::focus::keyboard_focused(&focus, window, cx);
    let on_mouse = state.clone();
    let on_key = state.clone();
    let keys = Rc::new(keys);
    let (next, previous, wheel) = (keys.clone(), keys.clone(), keys.clone());
    let (wheel_focus, wheel_state) = (focus.clone(), state.clone());
    trigger
        .track_focus(&focus)
        .child(crate::focus::reveal(&focus))
        .key_context(CONTEXT)
        // Any button focuses the element, and none of them is keyboard focus.
        .on_any_mouse_down(move |_, _, cx| {
            on_mouse.update(cx, |s, cx| {
                if !s.nav.quiet {
                    s.nav.quiet = true;
                    cx.notify();
                }
            })
        })
        // The capture phase runs before the element's own Enter and Space click, so a key that opens the list
        // cannot also toggle it through the call site's `on_click`.
        .capture_key_down(move |e: &KeyDownEvent, window, cx| handle_key(e, &on_key, &keys, window, cx))
        // Tab is a window binding (`crate::focus`); the combo is deeper than the window, so it sees it first.
        .on_action(move |_: &FocusNextControl, window, cx| tab(false, &next, window, cx))
        .on_action(move |_: &FocusPreviousControl, window, cx| tab(true, &previous, window, cx))
        .on_scroll(move |e: &ScrollEvent, window, cx| {
            let (mut dx, mut dy) = match e.delta {
                ScrollDelta::Pixels(d) => (f32::from(d.x), f32::from(d.y)),
                ScrollDelta::Lines(d) | ScrollDelta::Pages(d) => (d.x, d.y),
            };
            // The small movements of a touchpad select nothing before they add up to a notch.
            if !wheel.open && wheel_focus.is_focused(window) && (dx, dy) != (0.0, 0.0) {
                (dx, dy) = (0.0, crate::wheel::step(e.delta, e.modifiers.shift) as f32);
                if dy == 0.0 {
                    return cx.stop_propagation();
                }
            }
            let selected = wheel_state.read(cx).nav.wheel_selected.or(wheel.selected);
            match wheel_action(dx, dy, e.modifiers.shift, wheel.open, wheel_focus.is_focused(window), selected, wheel.items.len()) {
                Some(Action::Select(i)) => {
                    wheel_state.update(cx, |s, _| s.nav.wheel_selected = Some(i));
                    (wheel.select)(i, window, cx);
                    cx.stop_propagation();
                }
                Some(_) => cx.stop_propagation(),
                None => {}
            }
        })
        // Only the base style: setting `hover` a second time on the trigger hangs the window when it repaints
        // focused (seen on Windows), so under the pointer the call site's hover color shows instead.
        .when(highlight_fill, |d| {
            let (fill, border) = focus_fill(p);
            let scale = window.scale_factor();
            if split_focus_border(scale) {
                // The highlight's background covers the inner half of the border whole: the outer rows stay the
                // border's colour, the inner ones take the accent at 60% over it. GPUI paints a border over the
                // children, so the trigger's goes clear and a child draws both halves.
                let width = crate::border::width_at(1.0, scale);
                let (outer, inner) = (p.border, approach(p.border, p.accent_start, FOCUS_FILL_OPACITY));
                d.bg(hsla(fill)).border_color(gpui::transparent_black()).child(split_border(outer, inner, width, radius))
            } else {
                d.bg(hsla(fill)).border_color(hsla(border))
            }
        })
}

/// Whether Fluent's focus highlight covers whole device rows of a closed combo's 1px border at `scale`. Its
/// `HighlightBackground` is a `Border` over the combo's own with the same thickness, a clear border and
/// `BackgroundSizing.CenterBorder`, so its fill starts half the border's rounded thickness in: half a device pixel at
/// 100% and 125% (a 1 pixel border, which it covers half strongly, [`focus_fill`]), one whole device pixel at 150%
/// (a 2 pixel border: one row of the border's own colour, one of the accent at 60% over it; measured on the reference's
/// Photo editor dialogs, #45 and #2182B5 round the fill, #1407).
fn split_focus_border(scale: f32) -> bool {
    let device = (crate::border::width_at(1.0, scale) * scale).round() as i32;
    device >= 2 && device % 2 == 0
}

/// The two halves of a focused combo's border, `width` thick (whole device pixels) round its parent's padding box,
/// `outer` outside and `inner` inside.
fn split_border(outer: Rgba8, inner: Rgba8, width: f32, radius: Pixels) -> impl IntoElement {
    let half = width / 2.0;
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            window.paint_quad(gpui::quad(bounds, radius, gpui::transparent_black(), px(width), hsla(outer), gpui::BorderStyle::Solid));
            let inside = bounds.dilate(px(-half));
            window.paint_quad(gpui::quad(inside, if radius > px(half) { radius - px(half) } else { px(0.0) }, gpui::transparent_black(), px(half), hsla(inner), gpui::BorderStyle::Solid));
        },
    )
    .absolute()
    .top(px(-width))
    .left(px(-width))
    .right(px(-width))
    .bottom(px(-width))
}

/// Fluent's `ComboBoxBackgroundUnfocused` is the accent at 60% (`SystemControlHighlightListAccentLowBrush`); ShareX
/// replaces that brush but not this one. Measured on the C# app: #1778AB over #2E2E2E with the accent #09AAFF.
const FOCUS_FILL_OPACITY: f32 = 0.6;

/// The focus highlight of a closed combo: its fill, and its border, which the highlight's background covers to the
/// middle of the 1px line (`BackgroundSizing.CenterBorder`), so half as strongly (measured #184962 over #1F1F1F).
fn focus_fill(p: &Palette) -> (Rgba8, Rgba8) {
    (approach(p.control_background, p.accent_start, FOCUS_FILL_OPACITY), approach(p.border, p.accent_start, FOCUS_FILL_OPACITY / 2.0))
}

fn handle_key(e: &KeyDownEvent, state: &Entity<ComboState>, keys: &ComboKeys, window: &mut Window, cx: &mut App) {
    let m = e.keystroke.modifiers;
    let (highlight, selected) = (state.read(cx).nav.highlight, keys.selected);
    let action = key_action(e.keystroke.key.as_str(), Mods { alt: m.alt, shift: m.shift }, keys.open, selected, highlight, keys.items.len());
    let Some(action) = action else {
        if let Some(text) = typed_text(e) {
            let found = state.update(cx, |s, _| s.nav.search.push(text, Instant::now(), &keys.items));
            if let Some(i) = found.filter(|&i| Some(i) != selected) {
                (keys.select)(i, window, cx);
                if keys.open {
                    // Setting `SelectedIndex` leaves the list open, but `select` is the list's click handler, and
                    // `TryFocusSelectedItem` moves the focus to the new item and scrolls to it.
                    (keys.set_open)(true, window, cx);
                    state.update(cx, |s, cx| {
                        if s.nav.highlight != Some(i) {
                            s.nav.highlight = Some(i);
                            s.nav.ring = false;
                        }
                        s.scroll.scroll_to_item(i);
                        cx.notify();
                    });
                }
            }
            cx.stop_propagation();
        }
        return;
    };
    cx.stop_propagation();
    match action {
        Action::Open => (keys.set_open)(true, window, cx),
        Action::Close => {
            (keys.set_open)(false, window, cx);
        }
        Action::Select(i) => (keys.select)(i, window, cx),
        Action::Commit(i) => {
            (keys.select)(i, window, cx);
            (keys.set_open)(false, window, cx);
        }
        Action::Highlight(i) => state.update(cx, |s, cx| {
            s.nav.highlight = Some(i);
            s.nav.ring = true;
            s.scroll.scroll_to_item(i);
            cx.notify();
        }),
        Action::Page(down) => state.update(cx, |s, cx| {
            page(&s.scroll, down, window.scale_factor());
            cx.notify();
        }),
        Action::Tab { back } => tab(back, keys, window, cx),
        Action::Ignore => {}
    }
}

/// The border of a [`crate::form::combo_list`], inside which its `ScrollViewer` pages.
const LIST_BORDER: f32 = 1.0;

/// Scrolls an open list a page down or up (`ScrollViewer.PageDown`), leaving its highlight where it is, in a window
/// at `scale`.
pub(crate) fn page(scroll: &ScrollHandle, down: bool, scale: f32) {
    let page = scroll.bounds().size.height - px(2.0 * crate::border::width_at(LIST_BORDER, scale));
    let y = page_offset(scroll.offset().y, scroll.max_offset().y, page, down);
    scroll.set_offset(gpui::point(scroll.offset().x, y));
}

/// The scroll offset (GPUI's: 0 at the top, `-max` at the end) after a page down or up of `page`, stopping at the ends
/// (`ScrollViewer.PageDown`: the viewport's height).
fn page_offset(offset: Pixels, max: Pixels, page: Pixels, down: bool) -> Pixels {
    let y = if down { offset - page } else { offset + page };
    y.clamp(-max.max(px(0.0)), px(0.0))
}

/// `ComboBox.OnKeyDown` closes an open list on Tab, and the window moves the focus on.
fn tab(back: bool, keys: &ComboKeys, window: &mut Window, cx: &mut App) {
    if keys.open {
        (keys.set_open)(false, window, cx);
    }
    crate::focus::advance(back, window, cx);
    cx.stop_propagation();
}

/// Fluent's focus rectangle over a highlighted item: 2px `SystemControlFocusVisualPrimaryBrush` outside 1px
/// `SystemControlFocusVisualSecondaryBrush`, inside the item's bounds with square corners. Measured on the C# app in
/// the dark theme (#FFFFFF, then #111111 over #2B2B2B, so black at 60%); the light theme's black and white at 60%
/// are Fluent's light resources, not measured.
pub fn focus_ring(p: &Palette) -> impl IntoElement {
    let (primary, secondary) = crate::focus::focus_colors(p);
    div()
        .absolute()
        .inset_0()
        .scaled_border(2.0)
        .border_color(hsla(primary))
        .child(div().size_full().scaled_border(1.0).border_color(hsla(secondary)))
}

/// [`focus_ring`] over its item, drawn after the rest of the window yet clipped where the item is: Avalonia draws its
/// focus adorner in the adorner layer, over the thin scroll bar that lies over the item's right edge, and clips it to
/// the item's scroll viewer, so a half scrolled-out item's rectangle stops at the list's edge (measured on the C#
/// Destination settings' list, #982: over the bar at the list's start, middle and end; cut at its top when scrolled).
/// Make it a child of the item, which is `relative`.
pub fn focus_ring_over_bars(p: &Palette) -> impl IntoElement {
    OverBars { palette: p.clone() }
}

/// Above the window's own content, its scroll bars included, as the window's other focus rings
/// (`focus::FocusMark`), and below its popups.
const OVER_BARS_PRIORITY: usize = 0;

struct OverBars {
    palette: Palette,
}

impl gpui::Element for OverBars {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, window: &mut Window, cx: &mut App) -> (gpui::LayoutId, ()) {
        // As large as the item, and nothing drawn in its place.
        let style = crate::element::cover_style();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        let mut ring = div().relative().w(bounds.size.width).h(bounds.size.height).child(focus_ring(&self.palette)).into_any_element();
        ring.layout_as_root(bounds.size.into(), window, cx);
        // The clip in force here is the list's: the ring keeps it when it is drawn later.
        let mask = window.content_mask();
        window.defer_draw(ring, bounds.origin, OVER_BARS_PRIORITY, Some(mask));
    }

    fn paint(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), _: &mut Window, _: &mut App) {}
}

/// Where an open drop-down goes, in window coordinates, for a box at `anchor` and a list of `size` in `area`: the
/// screen's work area when the list is drawn past its window ([`crate::dismiss::popup`]), else the window. Fluent's
/// `ComboBox` popup is `Placement="Bottom"` with Avalonia's default constraint adjustment
/// (`ManagedPopupPositioner.Calculate`, Avalonia 12.2.0):
/// - centred under the box (anchor and gravity `Bottom`), its top on the box's bottom edge;
/// - slid sideways into the bounds where it sticks out;
/// - flipped above the box when it doesn't fit below and does fit above; otherwise slid up into the bounds, over the
///   box, as far as it has to;
/// - never past the bounds' top (a list taller than the bounds is made as tall as them, [`with_drop_down`]).
///
/// The reference's bounds are the screen's work area, since its popup is a window of its own; where GPUI Fast can't
/// draw the list past its window (macOS, Wayland's own placement aside), the window's are used.
///
/// The popup window goes to the whole device pixel at or before that point (`ManagedPopupPositionerPopupImplHelper.
/// MoveAndResize` makes a `PixelPoint` with `(int)`), so a list centred at a half pixel lands on the pixel to its left
/// or above it, at `scale` device pixels a pixel: GPUI would round it the other way (#975 row 11: a 403px list under
/// a 250px box at x 479 is at 402 in C#).
pub fn place_drop_down(anchor: Bounds<Pixels>, size: gpui::Size<Pixels>, area: Bounds<Pixels>, scale: f32) -> gpui::Point<Pixels> {
    let (w, h) = (size.width, size.height);
    let mut x = anchor.origin.x + (anchor.size.width - w) / 2.0;
    x = x.max(area.left());
    if x + w > area.right() {
        x = (area.right() - w).max(area.left());
    }
    let mut y = anchor.bottom();
    if y + h > area.bottom() {
        let above = anchor.top() - h;
        if above >= area.top() {
            y = above;
        }
    }
    if y + h > area.bottom() {
        y = area.bottom() - h;
    }
    gpui::point(popup_pixel(x, scale), popup_pixel(y.max(area.top()), scale))
}

/// `v` on the whole device pixel at or before it, as Avalonia places a popup window (see [`place_drop_down`]). A
/// position GPUI laid out on a whole device pixel can come back a hair under it at a fractional scale (98 at 150% is
/// 65.333336 pixels, 97.99999 again), so a thousandth of a pixel is allowed for before dropping the fraction.
fn popup_pixel(v: Pixels, scale: f32) -> Pixels {
    px((f32::from(v) * scale + 1e-3).floor() / scale)
}

/// Makes an element that wraps a drop-down's scrolling list able to shrink to the window ([`with_drop_down`]): a flex
/// column with no minimum height, so the list inside it (a scrolling element, whose minimum height is 0) takes what is
/// left.
pub fn shrinkable<E: gpui::Styled>(wrapper: E) -> E {
    wrapper.flex().flex_col().min_h_0().min_w_0()
}

/// Adds a combo box's open `list` to `wrapper`, the element that holds the closed box as its first child: the list is
/// placed as the reference places it ([`place_drop_down`]) from the box's bounds, and drawn at `priority` past the
/// window where it doesn't fit in it ([`crate::dismiss::popup`]). It is at least as wide as `wrapper` (Fluent binds the
/// popup's `MinWidth` to the combo's width: keep the wrapper as wide as the box) and at most as tall and as wide as the
/// screen's work area, or the window where it is drawn in it (`ManagedPopupPositioner`'s `ResizeY` and `ResizeX`). A
/// caller that wraps the scrolling list in an element of its own makes that wrapper a flex column that can shrink
/// ([`shrinkable`]), so the list inside it is shortened too (#758).
pub fn with_drop_down(wrapper: gpui::Div, list: impl IntoElement, priority: usize) -> gpui::Div {
    let anchor = Rc::new(std::cell::Cell::new(None));
    let seen = anchor.clone();
    wrapper
        .on_children_prepainted(move |children, _, _| seen.set(children.first().copied()))
        .child(crate::dismiss::popup(DropDown { list: Some(list.into_any_element()), child: None, anchor }).with_priority(priority))
}

struct DropDown {
    list: Option<gpui::AnyElement>,
    child: Option<gpui::AnyElement>,
    /// The closed box's bounds, as its parent prepainted it this frame (before this deferred list).
    anchor: Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
}

/// The area a drop-down went by when it was last drawn, kept from frame to frame: the screen's work area once it is
/// drawn past its window (`Window::beyond_window_area`, known only as it prepaints), else `None` for the window.
#[derive(Clone, Copy, Default)]
struct DropDownRoom(Option<Bounds<Pixels>>);

impl gpui::Element for DropDown {
    type RequestLayoutState = gpui::LayoutId;
    /// Where the list was placed, in window coordinates.
    type PrepaintState = Bounds<Pixels>;

    fn id(&self) -> Option<ElementId> {
        Some("drop-down".into())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, id: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, window: &mut Window, cx: &mut App) -> (gpui::LayoutId, gpui::LayoutId) {
        let list = self.list.take().unwrap_or_else(|| div().into_any_element());
        // A flex column, so the list (a scrolling element, whose automatic minimum height is 0) shrinks to the area it
        // went by in the last frame: the screen past the window, else the window.
        let room = id.and_then(|id| window.with_element_state::<DropDownRoom, _>(id, |state, _| { let state = state.unwrap_or_default(); (state.0, state) }));
        let viewport = room.map_or(window.viewport_size(), |room| room.size);
        let mut child = div()
            .absolute()
            .top_0()
            .left_0()
            .min_w(gpui::relative(1.0))
            .max_w(viewport.width)
            .max_h(viewport.height)
            .flex()
            .flex_col()
            .child(list)
            .into_any_element();
        let child_id = child.request_layout(window, cx);
        self.child = Some(child);
        let style = crate::element::cover_style();
        (window.request_layout(style, [child_id], cx), child_id)
    }

    fn prepaint(&mut self, id: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, bounds: Bounds<Pixels>, child_id: &mut gpui::LayoutId, window: &mut Window, cx: &mut App) -> Bounds<Pixels> {
        let Some(child) = self.child.as_mut() else { return Bounds::default() };
        // Drawn past the window, the list goes by the screen; a change lays it out again, as tall as that allows.
        let room = crate::dismiss::beyond_window_area(window);
        if let Some(id) = id {
            let was = window.with_element_state::<DropDownRoom, _>(id, |state, _| (state.unwrap_or_default().0, DropDownRoom(room)));
            if was != room {
                window.defer(cx, |window, _| window.refresh());
            }
        }
        let laid_out = window.layout_bounds(*child_id);
        let anchor = self.anchor.get().unwrap_or(bounds);
        let area = room.unwrap_or_else(|| Bounds::new(gpui::Point::default(), window.viewport_size()));
        let target = place_drop_down(anchor, laid_out.size, area, window.scale_factor());
        let offset = window.pixel_snap_point(target - laid_out.origin);
        // Read where the list is under the offset, as it lays itself out: the scroll offset around it and this one are
        // snapped together there, which can differ by a device pixel from snapping them one at a time.
        window.with_element_offset(offset, |window| {
            let placed = window.layout_bounds(*child_id);
            child.prepaint(window, cx);
            placed
        })
    }

    fn paint(&mut self, _: Option<&gpui::GlobalElementId>, _: Option<&gpui::InspectorElementId>, _: Bounds<Pixels>, _: &mut gpui::LayoutId, placed: &mut Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        // A left press on the list stops once its rows have had it, as a menu stops one on itself. Where the list is
        // drawn past the window, the press comes at a point outside the client area, which the dismiss layer's
        // listener under it would take for a press on the title bar or frame and close the list before the click
        // (`crate::dismiss::closes_on_frame_press`). Registered before the list, so it runs after the rows bubble.
        let placed = *placed;
        window.on_mouse_event(move |e: &gpui::MouseDownEvent, phase, _, cx| {
            if phase == gpui::DispatchPhase::Bubble && e.button == gpui::MouseButton::Left && placed.contains(&e.position) {
                cx.stop_propagation();
            }
        });
        if let Some(child) = self.child.as_mut() {
            child.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::StatefulInteractiveElement as _;

    const NONE: Mods = Mods { alt: false, shift: false };
    const ALT: Mods = Mods { alt: true, shift: false };
    const SHIFT: Mods = Mods { alt: false, shift: true };

    fn closed(key: &str, selected: Option<usize>) -> Option<Action> {
        key_action(key, NONE, false, selected, None, 6)
    }

    fn open(key: &str, highlight: Option<usize>) -> Option<Action> {
        key_action(key, NONE, true, Some(3), highlight, 6)
    }

    #[test]
    fn enter_space_f4_and_alt_arrows_open_a_closed_combo() {
        for key in ["enter", "space", "f4"] {
            assert_eq!(closed(key, Some(3)), Some(Action::Open), "{key}");
        }
        assert_eq!(key_action("down", ALT, false, Some(3), None, 6), Some(Action::Open));
        assert_eq!(key_action("up", ALT, false, Some(3), None, 6), Some(Action::Open));
        // Alt+F4 is the window's.
        assert_eq!(key_action("f4", ALT, false, Some(3), None, 6), None);
    }

    #[test]
    fn arrows_on_a_closed_combo_select_without_wrapping() {
        assert_eq!(closed("down", Some(3)), Some(Action::Select(4)));
        assert_eq!(closed("up", Some(3)), Some(Action::Select(2)));
        assert_eq!(closed("down", Some(5)), None);
        assert_eq!(closed("up", Some(0)), None);
        // Nothing selected: Down selects the first item, Up nothing.
        assert_eq!(closed("down", None), Some(Action::Select(0)));
        assert_eq!(closed("up", None), None);
        assert_eq!(key_action("down", NONE, false, None, None, 0), None);
    }

    #[test]
    fn home_end_and_page_keys_do_nothing_on_a_closed_combo() {
        for key in ["home", "end", "pageup", "pagedown", "escape", "left", "right"] {
            assert_eq!(closed(key, Some(3)), None, "{key}");
        }
    }

    #[test]
    fn arrows_home_and_end_move_the_highlight_in_an_open_list() {
        assert_eq!(open("down", Some(3)), Some(Action::Highlight(4)));
        assert_eq!(open("up", Some(3)), Some(Action::Highlight(2)));
        assert_eq!(open("home", Some(3)), Some(Action::Highlight(0)));
        assert_eq!(open("end", Some(3)), Some(Action::Highlight(5)));
        assert_eq!(open("down", Some(5)), None);
        assert_eq!(open("up", Some(0)), None);
        assert_eq!(open("left", Some(2)), Some(Action::Highlight(2)));
        // A page of the list's `ScrollViewer`, which leaves the highlight where it is.
        assert_eq!(open("pageup", Some(3)), Some(Action::Page(false)));
        assert_eq!(open("pagedown", Some(3)), Some(Action::Page(true)));
        assert_eq!(open("pagedown", None), Some(Action::Page(true)));
    }

    #[test]
    fn a_page_scrolls_by_the_viewport_and_stops_at_the_ends() {
        let (max, page) = (px(1000.0), px(502.0));
        assert_eq!(page_offset(px(0.0), max, page, true), px(-502.0));
        assert_eq!(page_offset(px(-502.0), max, page, true), px(-1000.0));
        assert_eq!(page_offset(px(-1000.0), max, page, false), px(-498.0));
        assert_eq!(page_offset(px(-100.0), max, page, false), px(0.0));
        // A list that fits doesn't move.
        assert_eq!(page_offset(px(0.0), px(0.0), page, true), px(0.0));
    }

    fn b(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(gpui::point(px(x), px(y)), gpui::size(px(w), px(h)))
    }

    fn at(anchor: Bounds<Pixels>, w: f32, h: f32) -> (f32, f32) {
        at_scale(anchor, w, h, 1.0)
    }

    fn at_scale(anchor: Bounds<Pixels>, w: f32, h: f32, scale: f32) -> (f32, f32) {
        let p = place_drop_down(anchor, gpui::size(px(w), px(h)), b(0.0, 0.0, 966.0, 759.0), scale);
        (f32::from(p.x), f32::from(p.y))
    }

    #[test]
    fn a_drop_down_centred_at_a_half_pixel_goes_to_the_pixel_before_it() {
        // Task settings > Image > GIF quality (#975 row 11): a 403px list under the 250px box at 479 is centred at
        // 402.5; the reference's popup is at 402, where GPUI would round to 403.
        assert_eq!(at(b(479.0, 147.0, 250.0, 32.0), 403.0, 184.0), (402.0, 179.0));
        // Truncated, not rounded to even: 403.5 goes to 403 as well.
        assert_eq!(at(b(480.0, 147.0, 250.0, 32.0), 403.0, 184.0), (403.0, 179.0));
        // At 150% the half pixel is 0.75 device pixels: 402.5 * 1.5 = 603.75, so device pixel 603, 402 logical (the box's
        // bottom, 178, is a whole device pixel there, 267, as GPUI's layout makes it).
        assert_eq!(at_scale(b(479.0, 146.0, 250.0, 32.0), 403.0, 184.0, 1.5), (402.0, 178.0));
        // At 125%, 402.5 is device pixel 503.125, so 503 (402.4 logical).
        let (x, _) = at_scale(b(479.0, 147.0, 250.0, 32.0), 403.0, 184.0, 1.25);
        assert!((x - 402.4).abs() < 1e-3, "{x}");
        // A box laid out on whole device pixels at 150% stays on them: its bottom at device pixel 98 is 65.333336
        // pixels, which `* 1.5` gives back as 97.99999; the list still starts at 98, not 97.
        let (_, y) = at_scale(b(479.0 * 2.0 / 3.0, 50.0 / 1.5, 250.0, 32.0), 250.0, 184.0, 1.5);
        assert_eq!((y * 1.5).round(), 98.0, "{y}");
        assert!((y * 1.5 - 98.0).abs() < 1e-3, "{y}");
    }

    #[test]
    fn a_drop_down_no_wider_than_its_box_and_one_slid_to_the_edge_stay_on_whole_pixels() {
        // A list as wide as the box (Fluent's `MinWidth`) starts at the box.
        assert_eq!(at(b(479.0, 147.0, 250.0, 32.0), 250.0, 184.0), (479.0, 179.0));
        // At the window's right edge: slid in to end on the edge, 966 - 403.
        assert_eq!(at(b(800.0, 147.0, 151.0, 32.0), 403.0, 184.0), (563.0, 179.0));
    }

    #[test]
    fn a_drop_down_opens_on_the_box_s_bottom_edge_centred_on_it() {
        // Application settings' Language box (measured on the reference: the list's top is the row under the box).
        assert_eq!(at(b(467.0, 145.0, 250.0, 32.0), 250.0, 504.0), (467.0, 177.0));
        // Wider than the box: centred, sticking out on both sides (the History Host list, #706).
        assert_eq!(at(b(400.0, 100.0, 100.0, 40.0), 200.0, 100.0), (350.0, 140.0));
    }

    #[test]
    fn a_drop_down_slides_sideways_into_the_window() {
        assert_eq!(at(b(0.0, 100.0, 100.0, 40.0), 300.0, 100.0), (0.0, 140.0));
        assert_eq!(at(b(900.0, 100.0, 60.0, 40.0), 300.0, 100.0), (666.0, 140.0));
    }

    #[test]
    fn a_drop_down_flips_above_only_when_it_fits_there() {
        // No room below, room above: above the box, its bottom on the box's top.
        assert_eq!(at(b(100.0, 600.0, 200.0, 32.0), 200.0, 300.0), (100.0, 300.0));
        // No room on either side: below, slid up over the box until its bottom is the window's.
        assert_eq!(at(b(100.0, 400.0, 200.0, 32.0), 200.0, 504.0), (100.0, 255.0));
        // Room below: below, even with more room above.
        assert_eq!(at(b(100.0, 500.0, 200.0, 32.0), 200.0, 200.0), (100.0, 532.0));
    }

    #[test]
    fn a_drop_down_taller_than_the_window_starts_at_its_top() {
        assert_eq!(at(b(100.0, 300.0, 200.0, 32.0), 200.0, 900.0), (100.0, 0.0));
    }

    #[test]
    fn an_open_list_with_nothing_highlighted_starts_at_the_first_item() {
        assert_eq!(open("down", None), Some(Action::Highlight(0)));
        assert_eq!(open("up", None), Some(Action::Highlight(0)));
        assert_eq!(open("home", None), None);
        assert_eq!(open("enter", None), Some(Action::Ignore));
    }

    #[test]
    fn enter_or_space_commits_the_highlight_and_escape_f4_or_alt_arrows_close() {
        assert_eq!(open("enter", Some(1)), Some(Action::Commit(1)));
        assert_eq!(open("space", Some(1)), Some(Action::Commit(1)));
        assert_eq!(open("escape", Some(1)), Some(Action::Close));
        assert_eq!(open("f4", Some(1)), Some(Action::Close));
        assert_eq!(key_action("down", ALT, true, Some(3), Some(1), 6), Some(Action::Close));
        assert_eq!(key_action("up", ALT, true, Some(3), Some(1), 6), Some(Action::Close));
    }

    #[test]
    fn tab_moves_the_focus_open_or_closed() {
        assert_eq!(closed("tab", Some(3)), Some(Action::Tab { back: false }));
        assert_eq!(key_action("tab", SHIFT, true, Some(3), Some(1), 6), Some(Action::Tab { back: true }));
    }

    #[test]
    fn the_wheel_selects_on_a_focused_closed_combo_without_wrapping() {
        assert_eq!(wheel_action(0.0, -1.0, false, false, true, Some(3), 6), Some(Action::Select(4)));
        assert_eq!(wheel_action(0.0, 1.0, false, false, true, Some(3), 6), Some(Action::Select(2)));
        // Pixel steps from a touchpad count the same, one item each.
        assert_eq!(wheel_action(0.0, -0.5, false, false, true, Some(3), 6), Some(Action::Select(4)));
        // At either end the step is the parent's.
        assert_eq!(wheel_action(0.0, -1.0, false, false, true, Some(5), 6), None);
        assert_eq!(wheel_action(0.0, 1.0, false, false, true, Some(0), 6), None);
        assert_eq!(wheel_action(0.0, -1.0, false, false, true, None, 6), Some(Action::Select(0)));
        assert_eq!(wheel_action(0.0, 1.0, false, false, true, None, 6), None);
        // `Delta.Y < 0` is the only test, so a sideways step selects the previous item.
        assert_eq!(wheel_action(1.0, 0.0, false, false, true, Some(3), 6), Some(Action::Select(2)));
        assert_eq!(wheel_action(0.0, 0.0, false, false, true, Some(3), 6), None);
        // Shift+wheel down arrives sideways and still selects the next item.
        assert_eq!(wheel_action(-3.0, 0.0, true, false, true, Some(3), 6), Some(Action::Select(4)));
    }

    #[test]
    fn the_wheel_does_nothing_unfocused_and_is_swallowed_open() {
        assert_eq!(wheel_action(0.0, -1.0, false, false, false, Some(3), 6), None);
        assert_eq!(wheel_action(0.0, -1.0, false, true, true, Some(3), 6), Some(Action::Ignore));
        assert_eq!(wheel_action(0.0, -1.0, false, true, false, Some(3), 6), Some(Action::Ignore));
    }

    #[test]
    fn a_highlight_past_the_items_is_ignored() {
        assert_eq!(key_action("enter", NONE, true, None, Some(9), 3), Some(Action::Ignore));
        assert_eq!(key_action("down", NONE, true, None, Some(9), 3), Some(Action::Highlight(0)));
    }

    fn items(names: &[&'static str]) -> Vec<SharedString> {
        names.iter().map(|n| SharedString::from(*n)).collect()
    }

    #[test]
    fn typing_selects_the_first_item_starting_with_the_term() {
        let items = items(&["CRC-32", "MD5", "SHA-1", "SHA-256", "SHA-384", "SHA-512"]);
        let t0 = Instant::now();
        let mut search = TextSearch::default();
        assert_eq!(search.push("s", t0, &items), Some(2));
        assert_eq!(search.push("h", t0 + Duration::from_millis(300), &items), Some(2));
        assert_eq!(search.push("a-3", t0 + Duration::from_millis(600), &items), Some(4));
        assert_eq!(search.term(), "sha-3");
        // A term that matches nothing selects nothing and keeps growing until the pause.
        assert_eq!(search.push("x", t0 + Duration::from_millis(900), &items), None);
        assert_eq!(search.term(), "sha-3x");
        // A second without typing starts a new term.
        assert_eq!(search.push("m", t0 + Duration::from_millis(1900), &items), Some(1));
        assert_eq!(search.term(), "m");
    }

    #[test]
    fn the_same_letter_twice_searches_for_both() {
        let items = items(&["Alpha", "Avocado", "Aardvark"]);
        let t0 = Instant::now();
        let mut search = TextSearch::default();
        assert_eq!(search.push("a", t0, &items), Some(0));
        assert_eq!(search.push("a", t0, &items), Some(2));
    }

    #[test]
    fn search_ignores_case_one_character_at_a_time() {
        assert!(starts_with_ignore_case("Ärger", "är"));
        assert!(starts_with_ignore_case("png", "PN"));
        assert!(!starts_with_ignore_case("PN", "png"));
        // ß has no one-character upper case, so it only matches itself.
        assert!(starts_with_ignore_case("Straße", "STRAß"));
        // Simple upper case, as .NET's ordinal comparison uses: ᾀ pairs with ᾈ, but the Kelvin sign is not K and
        // ß is not ẞ.
        assert!(starts_with_ignore_case("ᾀx", "ᾈ"));
        assert!(starts_with_ignore_case("ᾳ", "ᾼ"));
        assert!(!starts_with_ignore_case("\u{212A}elvin", "k"));
        assert!(!starts_with_ignore_case("\u{1E9E}", "ß"));
        assert!(!starts_with_ignore_case("Image", "\u{131}"));
        assert!(!starts_with_ignore_case("Save", "\u{17F}"));
        assert!(!starts_with_ignore_case("Straße", "STRASS"));
        assert_eq!(find(&items(&["a"]), ""), None);
    }

    #[test]
    fn the_focus_fill_matches_the_measured_reference() {
        let (fill, border) = focus_fill(&Palette::dark());
        // Measured #1778AB and #184962; `approach` rounds the red channel up where Skia's blend truncates it.
        assert_eq!((fill.r, fill.g, fill.b), (0x18, 0x78, 0xAB));
        assert_eq!((border.r, border.g, border.b), (0x18, 0x49, 0x62));
    }

    #[test]
    fn opening_highlights_the_selected_item_without_the_ring() {
        let mut s = Nav::default();
        assert_eq!(s.sync(true, Some(2), 6), Some(2));
        assert_eq!((s.highlight, s.ring, s.quiet), (Some(2), false, true));
        // Staying open keeps a moved highlight.
        s.highlight = Some(4);
        s.ring = true;
        assert_eq!(s.sync(true, Some(2), 6), None);
        assert_eq!((s.highlight, s.ring), (Some(4), true));
        s.sync(false, Some(2), 6);
        assert_eq!((s.highlight, s.ring), (None, false));
        // A selection past the items highlights nothing.
        assert_eq!(s.sync(true, Some(9), 6), None);
        assert_eq!(s.highlight, None);
    }

    /// A window with a 100px box near its bottom and, while open, its 300px drop-down over a dismiss layer that closes
    /// it, as the app's combo boxes draw them.
    struct DropDownHost {
        open: Rc<std::cell::Cell<bool>>,
        clicked: Rc<std::cell::Cell<bool>>,
    }

    impl gpui::Render for DropDownHost {
        fn render(&mut self, window: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            crate::border::set_scale(window);
            let open = self.open.clone();
            let mut root = div().size_full();
            let mut combo = div().absolute().left(px(50.0)).top(px(90.0)).w(px(100.0)).child(div().h(px(20.0)));
            if open.get() {
                let clicked = self.clicked.clone();
                let list = div()
                    .id("drop-down-list")
                    .debug_selector(|| "drop-down-list".into())
                    .h(px(300.0))
                    .bg(gpui::white())
                    .occlude()
                    .on_click(move |_, _, _| clicked.set(true));
                combo = with_drop_down(combo, list, 3);
                root = root.child(crate::dismiss::layer(crate::dismiss::Kind::Popup, 2, move |window, _| {
                    open.set(false);
                    window.refresh();
                }));
            }
            root.child(combo)
        }
    }

    /// A drop-down taller than the room under its box in a small window opens under the box past the window's bottom
    /// edge, where the screen has room, as C#'s popup does (D071); a press the window can't see closes it through its
    /// dismiss layer.
    #[gpui::test]
    fn a_drop_down_opens_past_a_small_window_and_closes_on_a_press_elsewhere(cx: &mut gpui::TestAppContext) {
        let open = Rc::new(std::cell::Cell::new(true));
        let host_open = open.clone();
        let window = cx.open_window(gpui::size(px(200.0), px(120.0)), move |_, _| DropDownHost { open: host_open, clicked: Rc::default() });
        let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
        // The screen around the window, which starts 500px in from its left and top.
        cx.update(|window, _| window.simulate_popup_room(Some(Bounds::new(gpui::point(px(-500.0), px(-500.0)), gpui::size(px(1920.0), px(1080.0))))));
        for _ in 0..2 {
            window.update(&mut cx, |_, _, cx| cx.notify()).unwrap();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
        }
        let list = cx.debug_bounds("drop-down-list").expect("the list is drawn");
        assert_eq!(list.origin, gpui::point(px(50.0), px(110.0)), "under the box: {list:?}");
        assert_eq!(list.size.height, px(300.0), "as tall as it is, past the window: {list:?}");
        cx.simulate_mouse_down(gpui::point(px(-1_000_000.0), px(-1_000_000.0)), gpui::MouseButton::Left, gpui::Modifiers::none());
        assert!(!open.get(), "a press outside the window closes the drop-down");
    }

    /// A click on the part of a drop-down drawn past its window, where the press comes at a point outside the client
    /// area as a press on the title bar or frame does, reaches the list instead of closing it ("None" over the
    /// Application settings' title bar).
    #[gpui::test]
    fn a_click_on_a_drop_down_past_the_window_reaches_it(cx: &mut gpui::TestAppContext) {
        let open = Rc::new(std::cell::Cell::new(true));
        let clicked = Rc::new(std::cell::Cell::new(false));
        let (host_open, host_clicked) = (open.clone(), clicked.clone());
        let window = cx.open_window(gpui::size(px(200.0), px(120.0)), move |_, _| DropDownHost { open: host_open, clicked: host_clicked });
        let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
        cx.update(|window, _| window.simulate_popup_room(Some(Bounds::new(gpui::point(px(-500.0), px(-500.0)), gpui::size(px(1920.0), px(1080.0))))));
        for _ in 0..2 {
            window.update(&mut cx, |_, _, cx| cx.notify()).unwrap();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
        }
        // In the list, under the window's bottom edge.
        let at = gpui::point(px(60.0), px(200.0));
        cx.simulate_mouse_move(at, None, gpui::Modifiers::none());
        cx.simulate_mouse_down(at, gpui::MouseButton::Left, gpui::Modifiers::none());
        assert!(open.get(), "a press on the list past the window leaves it open");
        cx.simulate_mouse_up(at, gpui::MouseButton::Left, gpui::Modifiers::none());
        assert!(clicked.get(), "the click reaches the list");
        // Beside the list, also outside the window: a press on the frame still closes it.
        cx.simulate_mouse_down(gpui::point(px(180.0), px(200.0)), gpui::MouseButton::Left, gpui::Modifiers::none());
        assert!(!open.get(), "a press on the frame beside the list closes it");
    }
}
