//! How the Photo editor's main menu bar answers the keyboard, measured on the C# editors (#871): Alt shows the access
//! keys, a bare Alt tap gives the menu bar the keyboard, Alt and a letter opens that header's menu, the arrows move
//! along the headers, Down or Enter opens one, and Escape closes.
//!
//! The editor's own key handler comes first, as the C# window's does: a key it takes never reaches the menu bar (the
//! Photo editor's Eyedropper spring takes Alt with a painting tool). The caller says so with the `handled` arguments.
//!
//! No window here: events go in, the window carries out the [`Request`]s that come out, and draws the headers from
//! [`MenuKeys::look`] and [`MenuKeys::underlines`].

/// Where the keyboard focus is, as far as the menu bar is concerned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    /// Somewhere else in the window (the canvas, a text box...).
    Elsewhere,
    /// On a header of the menu bar.
    Header(usize),
    /// In an open menu: keys from there aren't the window's.
    Popup,
}

/// What the window has to do after an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// Open the menu under a header (closing any other), with its first item highlighted when `first` is set (a menu
    /// opened from the keyboard has the keyboard in it). Sent again for the menu already open: highlight its first
    /// item.
    Open { index: usize, first: bool },
    /// Close the open menu.
    Close,
    /// Give the menu bar the keyboard focus.
    FocusBar,
    /// Remember what has the keyboard focus now, to give it back later.
    SaveFocus,
    /// Give the keyboard focus back to what was remembered (if it is still there).
    RestoreFocus,
}

/// How a header is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// Plainly (the pointer may still be over it).
    Normal,
    /// Selected: the pointer-over fill and white text; with the focus ring when it got the keyboard from an access key
    /// several headers share.
    Selected { adorner: bool },
    /// Its menu is open.
    Open,
}

/// A key that reached the menu bar: the window's own handler didn't take it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Enter,
    Escape,
}

impl Key {
    /// The menu bar key for a GPUI key name, or none for a key it doesn't answer.
    pub fn from_name(name: &str) -> Option<Key> {
        Some(match name {
            "left" => Key::Left,
            "right" => Key::Right,
            "up" => Key::Up,
            "down" => Key::Down,
            "home" => Key::Home,
            "end" => Key::End,
            "pageup" => Key::PageUp,
            "pagedown" => Key::PageDown,
            "enter" => Key::Enter,
            "escape" => Key::Escape,
            _ => return None,
        })
    }
}

/// The menu bar's keyboard state: whether it is in use, which header is selected, open or has the keyboard, and what
/// Alt has done so far.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuKeys {
    /// How many headers the bar has.
    headers: usize,
    /// Entered from the keyboard, or with a header's menu open.
    in_use: bool,
    /// The selected header.
    selected: Option<usize>,
    /// Whether the selected header shows the focus ring while it has the keyboard.
    ring: bool,
    focus: Focus,
    /// The header whose menu is open.
    open: Option<usize>,
    /// Alt is down.
    alt_held: bool,
    /// The next Alt release does nothing.
    skip_release: bool,
    /// `skip_release` as it was before a key arrived with Alt held, to put back if the window takes that key.
    saved_skip: Option<bool>,
    /// An Alt press showed the access keys, and its release may put the bar in use.
    access_mode: bool,
    /// The access keys are underlined.
    underlined: bool,
    /// Where the focus was when Alt started the access-key mode.
    remembered: Option<Focus>,
}

impl MenuKeys {
    /// The state of a menu bar with `headers` headers, nothing in use.
    pub fn new(headers: usize) -> Self {
        Self {
            headers,
            in_use: false,
            selected: None,
            ring: false,
            focus: Focus::Elsewhere,
            open: None,
            alt_held: false,
            skip_release: false,
            saved_skip: None,
            access_mode: false,
            underlined: false,
            remembered: None,
        }
    }

    /// Whether the access keys are underlined.
    pub fn underlines(&self) -> bool {
        self.underlined
    }

    /// How header `index` is drawn.
    pub fn look(&self, index: usize) -> Look {
        if self.open == Some(index) {
            Look::Open
        } else if self.selected == Some(index) {
            Look::Selected { adorner: self.ring && self.focus == Focus::Header(index) }
        } else {
            Look::Normal
        }
    }

    /// Where the keyboard focus is.
    pub fn focus(&self) -> Focus {
        self.focus
    }

    /// Whether the menu bar has the keyboard (a header has it, not an open menu).
    pub fn has_keyboard(&self) -> bool {
        matches!(self.focus, Focus::Header(_))
    }

    /// The header whose menu is open.
    pub fn submenu(&self) -> Option<usize> {
        self.open
    }

    /// Whether the menu bar is in use: entered from the keyboard, or with a menu open.
    #[cfg(test)]
    pub fn is_open(&self) -> bool {
        self.in_use
    }

    /// The headers are gone (full screen hides the title bar): everything stops, and a header with the keyboard gives
    /// it back. Asks for nothing once there is nothing left to stop.
    pub fn hidden(&mut self) -> Vec<Request> {
        let mut out = Vec::new();
        self.end_use(&mut out);
        self.underlined = false;
        self.access_mode = false;
        if self.has_keyboard() {
            self.focus = Focus::Elsewhere;
            out.push(Request::RestoreFocus);
        }
        out
    }

    /// Alt went down. `handled`: the window's own handler took it.
    pub fn alt_down(&mut self, handled: bool) -> Vec<Request> {
        let mut out = Vec::new();
        if handled || self.focus == Focus::Popup {
            return out;
        }
        self.alt_held = true;
        if !self.in_use {
            self.remembered = Some(self.focus);
            out.push(Request::SaveFocus);
            self.access_mode = true;
            self.underlined = true;
            return out;
        }
        // A second Alt ends the mode and gives the focus back.
        self.end_use(&mut out);
        self.access_mode = false;
        self.underlined = false;
        self.skip_release = true;
        match self.remembered.take() {
            Some(Focus::Header(i)) => self.select(i, false, &mut out),
            Some(back) if back != self.focus => {
                self.focus = back;
                out.push(Request::RestoreFocus);
            }
            _ => {}
        }
        out
    }

    /// Alt went up while `other_modifiers` (Ctrl, Shift or the Windows key) may still be held. `handled`: the window's
    /// own handler took it.
    pub fn alt_up(&mut self, handled: bool, other_modifiers: bool) -> Vec<Request> {
        let mut out = Vec::new();
        if handled {
            return out;
        }
        self.alt_held = false;
        if self.skip_release {
            self.skip_release = false;
        } else if self.access_mode && !other_modifiers {
            self.start_use(&mut out);
        }
        out
    }

    /// A key other than Alt went down, before the window's handler sees it (Ctrl, Shift and the Windows key too). While
    /// Alt is held it makes the Alt release do nothing, unless the window's handler takes the key
    /// ([`Self::window_took_key`]).
    pub fn key_down(&mut self) {
        self.saved_skip = None;
        if self.focus == Focus::Popup || !self.alt_held {
            return;
        }
        self.saved_skip = Some(self.skip_release);
        self.skip_release = true;
    }

    /// The window's own handler took the key [`Self::key_down`] was told of, so the menu bar never saw it.
    pub fn window_took_key(&mut self) {
        if let Some(skip) = self.saved_skip.take() {
            self.skip_release = skip;
        }
    }

    /// Ctrl, Shift or the Windows key went up while Alt may be held.
    pub fn modifier_up(&mut self) {
        if self.alt_held {
            self.skip_release = true;
        }
    }

    /// A pointer press anywhere in the window, before anything handles it: it hides the underlines, and one outside the
    /// menu bar and its open menu (`in_menu` false) ends the menu bar's use and takes the keyboard from it.
    pub fn pointer_down(&mut self, in_menu: bool) -> Vec<Request> {
        let mut out = Vec::new();
        if self.access_mode {
            self.underlined = false;
        }
        if !in_menu {
            self.end_use(&mut out);
            self.focus_lost();
        }
        out
    }

    /// A left press on header `index`: it gets the keyboard; its menu opens, or closes when it is the one open.
    pub fn header_pressed(&mut self, index: usize) -> Vec<Request> {
        let mut out = Vec::new();
        if self.open == Some(index) {
            self.end_use(&mut out);
            self.press_focus(index, &mut out);
        } else {
            self.press_focus(index, &mut out);
            self.open_menu(index, false, &mut out);
        }
        out
    }

    /// The pointer moved onto header `index`: while another menu is open, this header's opens instead; while the menu
    /// bar is in use, it is selected and takes the keyboard.
    pub fn header_entered(&mut self, index: usize) -> Vec<Request> {
        let mut out = Vec::new();
        match self.open {
            Some(open) if open != index => {
                self.select(index, false, &mut out);
                self.open_menu(index, false, &mut out);
            }
            Some(_) => {}
            None if self.in_use => self.select(index, false, &mut out),
            None => {}
        }
        out
    }

    /// The pointer left header `index`: with the menu bar not in use, its selection goes.
    pub fn header_left(&mut self, index: usize) {
        if !self.in_use && self.selected == Some(index) {
            self.selected = None;
        }
    }

    /// The open menu closed by itself (an item ran, or it was dismissed). The keyboard it had goes back.
    pub fn menu_closed(&mut self) -> Vec<Request> {
        let mut out = Vec::new();
        let had_keyboard = self.focus == Focus::Popup;
        // The window has already dropped it: no `Close`.
        self.open = None;
        self.end_use(&mut out);
        if had_keyboard {
            out.push(Request::RestoreFocus);
        }
        out
    }

    /// An item of the open menu has the keyboard now (a key or the pointer moved it there in the menu itself): keys
    /// from there aren't the window's.
    pub fn menu_row_focused(&mut self) {
        if self.open.is_some() {
            self.focus = Focus::Popup;
        }
    }

    /// The window lost the activation: the menu closes, and a header with the keyboard keeps it.
    pub fn deactivated(&mut self) -> Vec<Request> {
        let mut out = Vec::new();
        self.end_use(&mut out);
        out
    }

    /// The keyboard focus moved off the menu bar by other means (a press on a text box, a dialog opening...).
    pub fn focus_lost(&mut self) {
        if !self.has_keyboard() {
            return;
        }
        self.focus = Focus::Elsewhere;
        self.ring = false;
        if !self.in_use {
            self.selected = None;
        }
    }

    /// A key that reached the menu bar while a header has the keyboard. Returns whether it was taken.
    pub fn key(&mut self, key: Key) -> (bool, Vec<Request>) {
        let mut out = Vec::new();
        let Focus::Header(index) = self.focus else { return (false, out) };
        let taken = self.header_key(index, key, &mut out);
        (taken, out)
    }

    /// A key the open menu passed on to the menu bar (the menu's `menu_bar` hook). `from_row`: an item of the menu had
    /// the keyboard (opened from the keyboard, or pointed at); otherwise its header has it (opened by a press).
    pub fn menu_key(&mut self, key: Key, from_row: bool) -> Vec<Request> {
        let mut out = Vec::new();
        let Some(index) = self.open else { return out };
        if !from_row {
            self.focus = Focus::Header(index);
            self.header_key(index, key, &mut out);
            // The header keeps the keyboard the closed menu had.
            if out.last() == Some(&Request::Close) {
                out.push(Request::FocusBar);
            }
            return out;
        }
        match key {
            Key::Escape => {
                self.open = None;
                out.push(Request::Close);
                self.select(index, false, &mut out);
                if !out.contains(&Request::FocusBar) {
                    out.push(Request::FocusBar);
                }
            }
            Key::Left | Key::Right => {
                let next = self.neighbour(index, key == Key::Left);
                self.open_menu(next, true, &mut out);
            }
            _ => {}
        }
        out
    }

    /// An access key, after the window's own handler and the focused control: it counts with Alt (and not Ctrl), or
    /// with the menu bar in use. `matches` are the headers whose access key it is. Returns whether it was taken.
    pub fn access_key(&mut self, alt: bool, ctrl: bool, matches: &[usize]) -> (bool, Vec<Request>) {
        let mut out = Vec::new();
        let counts = self.in_use || (alt && !ctrl);
        if self.focus == Focus::Popup || !counts {
            return (false, out);
        }
        match matches {
            [] => return (false, out),
            [only] => self.open_menu(*only, true, &mut out),
            [first, ..] => {
                // Each press of a shared key moves on to the next header that has it.
                let next = match self.focus {
                    Focus::Header(f) => matches.iter().position(|&m| m == f).and_then(|at| matches.get(at + 1)),
                    _ => None,
                };
                self.select(*next.unwrap_or(first), true, &mut out);
            }
        }
        (true, out)
    }

    /// Stops using the menu bar: the open menu closes, nothing stays selected, and a popup with the keyboard loses it.
    fn end_use(&mut self, out: &mut Vec<Request>) {
        if !self.in_use {
            return;
        }
        if self.open.take().is_some() {
            out.push(Request::Close);
        }
        self.in_use = false;
        self.selected = None;
        self.underlined = false;
        if self.focus == Focus::Popup {
            self.focus = Focus::Elsewhere;
        }
    }

    /// Puts the menu bar in use on its first header.
    fn start_use(&mut self, out: &mut Vec<Request>) {
        if self.in_use {
            return;
        }
        self.in_use = true;
        if self.headers > 0 {
            self.select(0, false, out);
        }
    }

    /// Selects header `index` from the keyboard, giving it the keyboard focus.
    fn select(&mut self, index: usize, ring: bool, out: &mut Vec<Request>) {
        self.selected = Some(index);
        self.ring = ring;
        self.take_focus(index, out);
    }

    /// A press gives header `index` the keyboard focus, without the focus ring.
    fn press_focus(&mut self, index: usize, out: &mut Vec<Request>) {
        self.ring = false;
        self.take_focus(index, out);
    }

    fn take_focus(&mut self, index: usize, out: &mut Vec<Request>) {
        if self.focus != Focus::Header(index) {
            self.focus = Focus::Header(index);
            out.push(Request::FocusBar);
        }
    }

    /// Opens header `index`'s menu; `first` gives its first item the keyboard.
    fn open_menu(&mut self, index: usize, first: bool, out: &mut Vec<Request>) {
        self.in_use = true;
        self.selected = Some(index);
        self.open = Some(index);
        self.ring = false;
        if first {
            self.focus = Focus::Popup;
        }
        out.push(Request::Open { index, first });
    }

    /// The header beside `index`, wrapping around the ends.
    fn neighbour(&self, index: usize, left: bool) -> usize {
        let n = self.headers.max(1);
        if left { (index + n - 1) % n } else { (index + 1) % n }
    }

    /// `key` answered on header `index`, which has the keyboard. Returns whether it was taken.
    fn header_key(&mut self, index: usize, key: Key, out: &mut Vec<Request>) -> bool {
        match key {
            Key::Up | Key::Down | Key::Enter => {
                self.open_menu(index, true, out);
                true
            }
            Key::Left if self.open == Some(index) => {
                self.open = None;
                out.push(Request::Close);
                false
            }
            Key::Escape => {
                self.end_use(out);
                true
            }
            Key::Left | Key::Right | Key::Home | Key::End => {
                let target = match key {
                    Key::Left => self.neighbour(index, true),
                    Key::Right => self.neighbour(index, false),
                    Key::Home => 0,
                    _ => self.headers.saturating_sub(1),
                };
                let follow = self.open == Some(index) && target != index;
                self.select(target, false, out);
                if follow {
                    self.open_menu(target, true, out);
                }
                true
            }
            Key::PageUp | Key::PageDown => false,
        }
    }
}

// ---------------------------------------------------------------------------------------------- the window's side

use gpui::{AnyElement, App, Context, FocusHandle, IntoElement, Modifiers, WeakFocusHandle, Window, px};

/// What a window with the editors' menu bar keeps for its keyboard: the state, the menu bar's focus handle, the focus
/// to give back, and the modifiers last seen (GPUI reports Alt, Ctrl, Shift and the Windows key as changes of
/// modifiers, not as keys).
pub struct MenuBarKeyboard {
    pub keys: MenuKeys,
    pub focus: FocusHandle,
    restore: Option<WeakFocusHandle>,
    modifiers: Modifiers,
    active: bool,
    /// [`crate::dialogs::opened`] when last seen.
    dialogs: u64,
}

/// A change of modifiers, as the separate key events C# gets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModifierChange {
    /// Alt went down (`Some(true)`) or up.
    pub alt: Option<bool>,
    /// Ctrl, Shift or the Windows key went down.
    pub others_down: bool,
    /// Ctrl, Shift or the Windows key went up.
    pub others_up: bool,
    /// Ctrl, Shift or the Windows key is held now.
    pub others_held: bool,
}

impl ModifierChange {
    pub fn between(before: Modifiers, now: Modifiers) -> Self {
        let others = |m: Modifiers| [m.control, m.shift, m.platform];
        let (b, n) = (others(before), others(now));
        Self {
            alt: (before.alt != now.alt).then_some(now.alt),
            others_down: b.iter().zip(n).any(|(b, n)| !*b && n),
            others_up: b.iter().zip(n).any(|(b, n)| *b && !n),
            others_held: n.iter().any(|h| *h),
        }
    }
}

impl MenuBarKeyboard {
    pub fn new<T>(headers: usize, cx: &mut Context<T>) -> Self {
        Self { keys: MenuKeys::new(headers), focus: cx.focus_handle(), restore: None, modifiers: Modifiers::default(), active: true, dialogs: crate::dialogs::opened() }
    }

    /// The modifiers now: what changed since the last time.
    pub fn modifiers(&mut self, now: Modifiers) -> ModifierChange {
        let change = ModifierChange::between(self.modifiers, now);
        self.modifiers = now;
        change
    }

    /// Whether the window's activation changed to inactive since the last call.
    pub fn deactivated(&mut self, window: &Window) -> bool {
        let active = window.is_window_active();
        let lost = self.active && !active;
        self.active = active;
        lost
    }

    /// Whether an editor dialog or a system file dialog opened since the last call ([`crate::dialogs::opened`]).
    pub fn dialog_opened(&mut self) -> bool {
        let opened = crate::dialogs::opened();
        let changed = opened != self.dialogs;
        self.dialogs = opened;
        changed
    }
}

/// The window that has the menu bar: it opens and closes the menus the state asks for.
pub trait MenuBarHost: Sized + 'static {
    fn menu_bar_keyboard(&mut self) -> &mut MenuBarKeyboard;
    /// Opens the menu under header `index` now, replacing any open one, with its first enabled item highlighted when
    /// `first` is set.
    fn show_menu(&mut self, index: usize, first: bool, window: &mut Window, cx: &mut Context<Self>);
    /// Drops the open menu.
    fn hide_menu(&mut self, cx: &mut Context<Self>);
    /// The window's own focus handle, which takes the keyboard when nothing remembered can.
    fn root_focus(&self) -> FocusHandle;
}

/// Does what the state asked for.
pub fn apply<H: MenuBarHost>(host: &mut H, requests: Vec<Request>, window: &mut Window, cx: &mut Context<H>) {
    // The state may have changed without asking for anything (Escape ends the menu bar's use): redraw either way.
    for request in requests {
        match request {
            Request::Open { index, first } => host.show_menu(index, first, window, cx),
            Request::Close => host.hide_menu(cx),
            Request::FocusBar => {
                let focus = host.menu_bar_keyboard().focus.clone();
                window.focus(&focus, cx);
            }
            Request::SaveFocus => {
                let focused = window.focused(cx).map(|f| f.downgrade());
                host.menu_bar_keyboard().restore = focused;
            }
            Request::RestoreFocus => {
                let saved = host.menu_bar_keyboard().restore.take().and_then(|f| f.upgrade());
                let bar = host.menu_bar_keyboard().focus.clone();
                // Nothing to go back to: the window takes it from the menu bar.
                let target = saved.filter(|f| *f != bar).unwrap_or_else(|| host.root_focus());
                window.focus(&target, cx);
            }
        }
    }
    cx.notify();
}

/// The state's view of where the keyboard went, before a frame is drawn: the menu bar lost it to something else (a
/// press on a text box, a dialog), or the window was deactivated.
pub fn sync<H: MenuBarHost>(host: &mut H, window: &mut Window, cx: &mut Context<H>) {
    let kb = host.menu_bar_keyboard();
    // A dialog that opens over the window closes the menu as deactivation does: the C# menu closes when Ctrl+N,
    // Ctrl+O or Ctrl+Shift+S open their dialog with it open (#1216), and a system dialog doesn't take the activation
    // from the window every time here (not on a desktop without a foreground window).
    if kb.deactivated(window) | kb.dialog_opened() {
        let requests = kb.keys.deactivated();
        apply(host, requests, window, cx);
    }
    let kb = host.menu_bar_keyboard();
    if kb.keys.has_keyboard() && kb.keys.submenu().is_none() && !kb.focus.is_focused(window) {
        kb.keys.focus_lost();
    }
}

/// Tells the state whether the open menu's own items have the keyboard, before a key or Alt is handled.
pub fn sync_menu_focus<H: MenuBarHost>(host: &mut H, menu: Option<&gpui::Entity<sharex_ui::flyout::FlyoutMenu>>, cx: &App) {
    if menu.is_some_and(|m| m.read(cx).row_focused()) {
        host.menu_bar_keyboard().keys.menu_row_focused();
    }
}

/// A header's label: its access key underlined while the access keys show (`AccessText`). The underline is drawn
/// here rather than as the text's underline: GPUI puts that 1px lower than Avalonia does (measured: the glyphs on the
/// same rows, Avalonia's underline on the second row under the baseline, GPUI's on the third). It spans the key's
/// advance, from where the shaped text before it ends.
pub fn header_label(text: &str, underlines: bool, color: sharex_theme::Rgba8, window: &Window, cx: &App) -> AnyElement {
    use gpui::{InteractiveElement as _, ParentElement as _, Styled as _};
    let (shown, at) = crate::window::access_text(text);
    let range = at.filter(|_| underlines).and_then(|at| {
        let start = shown.char_indices().nth(at)?.0;
        let len = shown[start..].chars().next()?.len_utf8();
        Some(start..start + len)
    });
    let Some(range) = range else { return shown.into_any_element() };
    let family = sharex_ui::Theme::get(cx).font_family;
    let width = |s: &str| -> f32 {
        if s.is_empty() {
            return 0.0;
        }
        let run = gpui::TextRun { len: s.len(), font: sharex_ui::fonts::font(family), color: gpui::black(), background_color: None, underline: None, strikethrough: None };
        f32::from(window.text_system().layout_line(s, px(sharex_theme::photo_editor::metrics::FONT_SIZE), &[run], None).width)
    };
    let (before, through) = (width(&shown[..range.start]), width(&shown[..range.end]));
    gpui::div()
        .id("access-text")
        .relative()
        .child(shown)
        .child(gpui::div().absolute().left(px(before)).w(px(through - before)).bottom(px(UNDERLINE_ABOVE_BOTTOM)).h(px(1.0)).bg(sharex_ui::hsla(color)))
        .into_any_element()
}

/// How far the access key's underline is above the bottom of the label's line box (16px for the 12px text).
const UNDERLINE_ABOVE_BOTTOM: f32 = 1.0;

/// A header's fill and text colour for its look (`None`: the bar's).
pub fn header_colors(look: Look) -> (Option<sharex_theme::Rgba8>, sharex_theme::Rgba8) {
    use sharex_theme::photo_editor::colors as c;
    match look {
        Look::Normal => (None, c::TEXT),
        Look::Selected { .. } => (Some(c::MENU_SELECTED), c::MENU_SELECTED_TEXT),
        Look::Open => (Some(c::HOVER), c::MENU_SELECTED_TEXT),
    }
}

/// The headers whose access key is `key` (a GPUI key name), in order.
pub fn access_matches(key: &str, headers: &[&str]) -> Vec<usize> {
    let mut chars = key.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else { return Vec::new() };
    headers
        .iter()
        .enumerate()
        .filter(|(_, h)| {
            let (text, at) = crate::window::access_text(h);
            at.and_then(|at| text.chars().nth(at)).is_some_and(|k| k.to_lowercase().eq(c.to_lowercase()))
        })
        .map(|(i, _)| i)
        .collect()
}

/// The keys of a menu's `menu_bar` hook as the state's.
pub fn bar_key(key: sharex_ui::flyout::BarKey) -> Key {
    use sharex_ui::flyout::BarKey as B;
    match key {
        B::Left => Key::Left,
        B::Right => Key::Right,
        B::Home => Key::Home,
        B::End => Key::End,
        B::PageUp => Key::PageUp,
        B::PageDown => Key::PageDown,
        B::Escape => Key::Escape,
    }
}

/// The hook for a menu bar's open menu: the key goes to the window's state after the menu's own update.
pub fn menu_hook<H: MenuBarHost>(view: gpui::WeakEntity<H>, handle: gpui::AnyWindowHandle) -> impl Fn(sharex_ui::flyout::BarKey, bool, &mut Window, &mut App) + 'static {
    move |key, from_row, _, cx| {
        let view = view.clone();
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                let _ = view.update(cx, |v, cx| {
                    let requests = v.menu_bar_keyboard().keys.menu_key(bar_key(key), from_row);
                    apply(v, requests, window, cx);
                });
            });
        });
    }
}

/// Whether an open main menu keeps `keystroke` to itself, so that the window's tools and commands don't hear it.
///
/// The C# editors' main menu sends every key through the window's tunnel handler first, whether it was opened with a
/// click or with Alt and its access key, and the menu stays open: Ctrl+S saves, Ctrl+Z undoes, a tool's letter
/// selects the tool and Tab toggles the panels (measured on both editors, #1216). A command that opens a dialog closes
/// the menu as the dialog opens. Here the main menu keeps its navigation keys (#872): Up, Down, Left, Right, Home, End,
/// Page Up, Page Down, Enter, Escape and Space, with Shift too (the menu takes Shift+Down as Down), but not with Ctrl,
/// Alt or the platform key, which are the window's shortcuts. Tab isn't decided here: it is a focus action, which the
/// window takes with the main menu open.
pub fn main_menu_keeps(keystroke: &gpui::Keystroke) -> bool {
    let m = &keystroke.modifiers;
    let navigation = matches!(keystroke.key.as_str(), "up" | "down" | "left" | "right" | "home" | "end" | "pageup" | "pagedown" | "enter" | "escape" | "space");
    navigation && !(m.control || m.alt || m.platform)
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: usize = 9;

    fn k(s: &'static str) -> gpui::Keystroke {
        gpui::Keystroke::parse(s).unwrap()
    }

    #[test]
    fn the_main_menu_gives_the_window_its_shortcuts_and_keeps_its_navigation_keys() {
        // Shortcuts, tool letters and Alt keys: the window first, as C#'s tunnel handler (#1216).
        for key in ["ctrl-s", "ctrl-shift-s", "ctrl-z", "ctrl-y", "ctrl-a", "ctrl-c", "ctrl-x", "ctrl-v", "ctrl-n", "ctrl-o", "b", "v", "shift-m", "alt-left", "ctrl-down", "ctrl-tab", "f12", "delete"] {
            assert!(!main_menu_keeps(&k(key)), "{key}");
        }
        // Navigation keys, also with Shift: the menu's alone (#872).
        for key in ["up", "down", "left", "right", "home", "end", "pageup", "pagedown", "enter", "escape", "space", "shift-down", "shift-enter"] {
            assert!(main_menu_keeps(&k(key)), "{key}");
        }
    }

    /// The Photo editor command a key runs with the main menu open and the default shortcuts, as `main_menu_key`
    /// routes it: none when the menu keeps the key.
    fn photo_command(key: &'static str) -> Option<&'static str> {
        let k = k(key);
        if main_menu_keeps(&k) {
            return None;
        }
        let m = &k.modifiers;
        crate::commands::find(&k.key, m.control, m.shift, m.alt, m.platform, &Default::default()).map(|c| c.id.as_str())
    }

    #[test]
    fn the_photo_editors_shortcuts_run_with_the_main_menu_open() {
        // Each measured on the C# editor with the File menu open (#1216).
        let runs = [("ctrl-s", "file.save"), ("ctrl-shift-s", "file.saveAs"), ("ctrl-z", "edit.undo"), ("ctrl-y", "edit.redo"), ("ctrl-a", "select.all"), ("ctrl-c", "edit.copy"), ("ctrl-x", "edit.cut"), ("ctrl-v", "edit.paste"), ("ctrl-n", "file.new"), ("ctrl-o", "file.open")];
        for (key, id) in runs {
            assert_eq!(photo_command(key), Some(id), "{key}");
        }
        // The menu's own keys run nothing in the window.
        for key in ["down", "enter", "escape", "space"] {
            assert_eq!(photo_command(key), None, "{key}");
        }
    }

    #[test]
    fn modifier_changes_come_out_as_the_keys_csharp_gets() {
        let m = |alt, control, shift| Modifiers { alt, control, shift, ..Default::default() };
        assert_eq!(ModifierChange::between(m(false, false, false), m(true, false, false)).alt, Some(true));
        let c = ModifierChange::between(m(true, false, false), m(true, true, false));
        assert_eq!((c.alt, c.others_down, c.others_up, c.others_held), (None, true, false, true));
        let c = ModifierChange::between(m(true, true, false), m(false, true, false));
        assert_eq!((c.alt, c.others_held), (Some(false), true));
        let c = ModifierChange::between(m(true, true, false), m(true, false, false));
        assert!(c.others_up && !c.others_held);
    }

    #[test]
    fn access_keys_match_every_header_that_has_them() {
        let headers = ["_File", "_Edit", "_Type", "Fil_ter", "_View"];
        assert_eq!(access_matches("t", &headers), vec![2, 3]);
        assert_eq!(access_matches("F", &headers), vec![0]);
        assert_eq!(access_matches("q", &headers), Vec::<usize>::new());
        assert_eq!(access_matches("ff", &headers), Vec::<usize>::new());
    }

    fn tap(m: &mut MenuKeys) -> Vec<Request> {
        let mut out = m.alt_down(false);
        out.extend(m.alt_up(false, false));
        out
    }

    #[test]
    fn a_bare_alt_tap_selects_the_first_header_and_shows_the_access_keys() {
        let mut m = MenuKeys::new(N);
        let out = m.alt_down(false);
        assert_eq!(out, vec![Request::SaveFocus]);
        assert!(m.underlines());
        assert_eq!(m.look(0), Look::Normal);
        assert_eq!(m.alt_up(false, false), vec![Request::FocusBar]);
        assert_eq!(m.look(0), Look::Selected { adorner: false });
        assert!(m.is_open() && m.has_keyboard() && m.underlines());
    }

    #[test]
    fn arrows_home_and_end_move_along_the_headers_and_wrap() {
        let mut m = MenuKeys::new(N);
        tap(&mut m);
        assert!(m.key(Key::Left).0);
        assert_eq!(m.look(8), Look::Selected { adorner: false });
        m.key(Key::Right);
        assert_eq!(m.focus(), Focus::Header(0));
        m.key(Key::Right);
        m.key(Key::Right);
        m.key(Key::Home);
        assert_eq!(m.focus(), Focus::Header(0));
        m.key(Key::End);
        assert_eq!(m.focus(), Focus::Header(8));
        // Page Up and Page Down do nothing; the mode stays.
        assert!(!m.key(Key::PageDown).0);
        assert_eq!(m.focus(), Focus::Header(8));
    }

    #[test]
    fn down_up_and_enter_open_the_header_with_its_first_item() {
        for key in [Key::Down, Key::Up, Key::Enter] {
            let mut m = MenuKeys::new(N);
            tap(&mut m);
            m.key(Key::Right);
            let (taken, out) = m.key(key);
            assert!(taken);
            assert_eq!(out, vec![Request::Open { index: 1, first: true }]);
            assert_eq!(m.look(1), Look::Open);
            assert_eq!(m.focus(), Focus::Popup);
        }
    }

    #[test]
    fn escape_ends_the_mode_but_the_header_keeps_the_keyboard() {
        let mut m = MenuKeys::new(N);
        tap(&mut m);
        assert_eq!(m.key(Key::Escape), (true, vec![]));
        assert!(!m.is_open() && !m.underlines());
        assert_eq!(m.look(0), Look::Normal);
        assert_eq!(m.focus(), Focus::Header(0));
        // A later Right selects the next header again, without the access keys.
        m.key(Key::Right);
        assert_eq!(m.look(1), Look::Selected { adorner: false });
        assert!(!m.underlines());
        // Escape with the menu bar not in use leaves the selection (`Menu.Close` returns early).
        m.key(Key::Escape);
        assert_eq!(m.look(1), Look::Selected { adorner: false });
    }

    #[test]
    fn a_second_tap_ends_the_mode_and_gives_the_focus_back() {
        let mut m = MenuKeys::new(N);
        tap(&mut m);
        m.key(Key::Right);
        let out = m.alt_down(false);
        assert_eq!(out, vec![Request::RestoreFocus]);
        assert!(m.alt_up(false, false).is_empty());
        assert!(!m.is_open() && !m.underlines());
        assert_eq!(m.focus(), Focus::Elsewhere);
        assert_eq!(m.look(1), Look::Normal);
    }

    #[test]
    fn re_entering_from_a_header_starts_on_the_first_header() {
        let mut m = MenuKeys::new(N);
        tap(&mut m);
        m.key(Key::Escape);
        m.key(Key::Right);
        tap(&mut m);
        assert_eq!(m.look(0), Look::Selected { adorner: false });
        assert_eq!(m.look(1), Look::Normal);
    }

    #[test]
    fn another_key_or_modifier_while_alt_is_held_cancels_the_tap_but_leaves_the_underlines() {
        let mut m = MenuKeys::new(N);
        m.alt_down(false);
        m.key_down();
        assert!(m.alt_up(false, false).is_empty());
        assert!(!m.is_open());
        assert!(m.underlines());
        // Ctrl pressed and released while Alt is held.
        let mut m = MenuKeys::new(N);
        m.alt_down(false);
        m.key_down();
        m.modifier_up();
        assert!(m.alt_up(false, false).is_empty());
        assert!(m.underlines());
        // A press hides them.
        m.pointer_down(false);
        assert!(!m.underlines());
        // Alt released with Shift still held.
        let mut m = MenuKeys::new(N);
        m.alt_down(false);
        assert!(m.alt_up(false, true).is_empty());
        assert!(!m.is_open());
    }

    #[test]
    fn a_key_the_window_takes_while_alt_is_held_doesnt_cancel_the_tap() {
        let mut m = MenuKeys::new(N);
        m.alt_down(false);
        m.key_down();
        m.window_took_key();
        m.alt_up(false, false);
        assert!(m.is_open());
    }

    #[test]
    fn a_press_while_alt_is_held_hides_the_underlines_and_the_release_still_selects() {
        let mut m = MenuKeys::new(N);
        m.alt_down(false);
        m.pointer_down(false);
        assert!(!m.underlines());
        m.alt_up(false, false);
        assert_eq!(m.look(0), Look::Selected { adorner: false });
        assert!(!m.underlines());
    }

    #[test]
    fn alt_the_window_takes_never_reaches_the_menu() {
        // The Photo editor's spring: both the press and the release are the window's.
        let mut m = MenuKeys::new(N);
        assert!(m.alt_down(true).is_empty());
        assert!(m.alt_up(true, false).is_empty());
        assert!(!m.is_open() && !m.underlines());
        // A window that takes only the release: the press shows the underlines, the release is the window's.
        let mut m = MenuKeys::new(N);
        m.alt_down(false);
        assert!(m.alt_up(true, false).is_empty());
        assert!(!m.is_open());
        assert!(m.underlines());
    }

    #[test]
    fn a_press_outside_ends_the_mode_and_takes_the_focus() {
        let mut m = MenuKeys::new(N);
        tap(&mut m);
        m.pointer_down(false);
        assert!(!m.is_open());
        assert_eq!(m.focus(), Focus::Elsewhere);
        assert!(!m.key(Key::Right).0);
        // A header selected after the mode ended loses its selection too.
        let mut m = MenuKeys::new(N);
        tap(&mut m);
        m.key(Key::Escape);
        m.key(Key::Right);
        m.pointer_down(false);
        assert_eq!(m.look(1), Look::Normal);
    }

    #[test]
    fn letters_open_menus_with_alt_or_in_the_mode() {
        let mut m = MenuKeys::new(N);
        assert!(!m.access_key(false, false, &[0]).0);
        assert!(!m.access_key(true, true, &[0]).0);
        let (taken, out) = m.access_key(true, false, &[1]);
        assert!(taken);
        assert_eq!(out, vec![Request::Open { index: 1, first: true }]);
        // In the mode, without Alt.
        let mut m = MenuKeys::new(N);
        tap(&mut m);
        assert_eq!(m.access_key(false, false, &[2]).1, vec![Request::Open { index: 2, first: true }]);
        // Not from inside an open menu.
        assert!(!m.access_key(true, false, &[3]).0);
        assert_eq!(m.submenu(), Some(2));
    }

    #[test]
    fn a_shared_access_key_focuses_the_headers_in_turn_with_the_adorner() {
        let mut m = MenuKeys::new(N);
        m.alt_down(false);
        m.key_down();
        assert!(m.access_key(true, false, &[4, 6]).0);
        assert_eq!(m.look(4), Look::Selected { adorner: true });
        assert_eq!(m.submenu(), None);
        m.key_down();
        m.access_key(true, false, &[4, 6]);
        assert_eq!(m.look(6), Look::Selected { adorner: true });
        assert_eq!(m.look(4), Look::Normal);
        assert!(m.alt_up(false, false).is_empty());
        // Enter opens it.
        assert_eq!(m.key(Key::Enter).1, vec![Request::Open { index: 6, first: true }]);
    }

    #[test]
    fn alt_closes_a_menu_a_press_opened_but_not_one_opened_from_the_keyboard() {
        let mut m = MenuKeys::new(N);
        m.header_pressed(0);
        assert_eq!(m.submenu(), Some(0));
        assert_eq!(m.focus(), Focus::Header(0));
        let out = m.alt_down(false);
        assert!(out.contains(&Request::Close));
        assert_eq!(m.submenu(), None);
        assert!(m.alt_up(false, false).is_empty());
        assert!(!m.is_open());
        // From the keyboard the menu keeps it.
        let mut m = MenuKeys::new(N);
        tap(&mut m);
        m.key(Key::Down);
        assert!(m.alt_down(false).is_empty());
        assert!(m.alt_up(false, false).is_empty());
        assert_eq!(m.submenu(), Some(0));
    }

    #[test]
    fn keys_an_open_menu_passes_on() {
        // Escape in a menu opened from the keyboard: back on its header, the mode stays.
        let mut m = MenuKeys::new(N);
        tap(&mut m);
        m.key(Key::Enter);
        let out = m.menu_key(Key::Escape, true);
        assert_eq!(out, vec![Request::Close, Request::FocusBar]);
        assert_eq!(m.look(0), Look::Selected { adorner: false });
        assert!(m.is_open() && m.has_keyboard());
        // Left and Right go to the neighbour's menu with its first item.
        m.key(Key::Down);
        assert_eq!(m.menu_key(Key::Left, true), vec![Request::Open { index: 8, first: true }]);
        assert_eq!(m.menu_key(Key::Right, true), vec![Request::Open { index: 0, first: true }]);
        // A menu a press opened: Right moves on, Escape closes everything and the header keeps the keyboard.
        let mut m = MenuKeys::new(N);
        m.header_pressed(1);
        assert_eq!(m.menu_key(Key::Right, false), vec![Request::FocusBar, Request::Open { index: 2, first: true }]);
        let mut m = MenuKeys::new(N);
        m.header_pressed(1);
        assert_eq!(m.menu_key(Key::Escape, false), vec![Request::Close, Request::FocusBar]);
        assert!(!m.is_open());
        assert_eq!(m.focus(), Focus::Header(1));
        // Left closes a pressed menu and stays on its header.
        let mut m = MenuKeys::new(N);
        m.header_pressed(1);
        assert_eq!(m.menu_key(Key::Left, false), vec![Request::Close, Request::FocusBar]);
        assert_eq!(m.submenu(), None);
        assert_eq!(m.look(1), Look::Selected { adorner: false });
    }

    #[test]
    fn the_pointer_switches_open_menus_and_follows_in_the_mode() {
        let mut m = MenuKeys::new(N);
        m.header_pressed(0);
        assert_eq!(m.header_entered(3), vec![Request::FocusBar, Request::Open { index: 3, first: false }]);
        assert_eq!(m.submenu(), Some(3));
        assert_eq!(m.focus(), Focus::Header(3));
        // In the mode the header pointed at is selected and takes the keyboard: Down opens it.
        let mut m = MenuKeys::new(N);
        tap(&mut m);
        m.header_entered(2);
        assert_eq!(m.look(2), Look::Selected { adorner: false });
        assert_eq!(m.focus(), Focus::Header(2));
        m.header_left(2);
        assert_eq!(m.look(2), Look::Selected { adorner: false });
        assert_eq!(m.key(Key::Down).1, vec![Request::Open { index: 2, first: true }]);
    }

    #[test]
    fn an_item_of_a_pressed_menu_taking_the_keyboard_keeps_alt_from_closing_it() {
        let mut m = MenuKeys::new(N);
        m.header_pressed(0);
        m.menu_row_focused();
        assert!(m.alt_down(false).is_empty());
        assert_eq!(m.submenu(), Some(0));
        assert!(!m.has_keyboard());
        // Nothing open: nothing to focus.
        let mut m = MenuKeys::new(N);
        m.menu_row_focused();
        assert_eq!(m.focus(), Focus::Elsewhere);
    }

    #[test]
    fn an_item_run_closes_everything_and_gives_the_keyboard_back() {
        let mut m = MenuKeys::new(N);
        tap(&mut m);
        m.key(Key::Down);
        assert_eq!(m.menu_closed(), vec![Request::RestoreFocus]);
        assert!(!m.is_open() && !m.underlines());
        assert_eq!(m.focus(), Focus::Elsewhere);
    }

    #[test]
    fn deactivation_closes_the_menu_and_the_header_keeps_the_keyboard() {
        let mut m = MenuKeys::new(N);
        tap(&mut m);
        m.deactivated();
        assert!(!m.is_open() && !m.underlines());
        assert_eq!(m.focus(), Focus::Header(0));
    }

    #[test]
    fn a_hidden_menu_bar_lets_everything_go() {
        let mut m = MenuKeys::new(N);
        tap(&mut m);
        assert_eq!(m.hidden(), vec![Request::RestoreFocus]);
        assert!(!m.is_open() && !m.underlines() && !m.has_keyboard());
    }
}
