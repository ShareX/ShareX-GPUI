//! The context flyout of every text box: Fluent's `DefaultTextBoxContextFlyout`, which `TextBox`'s theme sets as its
//! `ContextFlyout`, or the ShareX `ContextMenu` of variables a few text boxes set instead (`textBox.ContextMenu = menu`).
//!
//! What the C# app does (Avalonia 12.1.6 and Fluent, decompiled):
//! - The flyout is a `MenuFlyout` (`ShowMode` `Standard`) with Cut, Copy and Paste (`StringTextFlyoutCutText` and the
//!   others, which Avalonia does not translate), no icons, each with its gesture (`TextBox.CutGesture` and the others).
//!   Cut is enabled by `CanCut`, Copy by `CanCopy` and Paste by `CanPaste` (`TextBox.UpdateCommandStates`): Copy needs a
//!   selection in a box that isn't a password box, Cut that and a box that isn't read-only, Paste only a box that isn't
//!   read-only (the clipboard isn't looked at).
//! - A right-click opens it on the release (`Control.OnPointerReleased` raises `ContextRequested`) with its top left at
//!   the pointer (`PlacementMode.Pointer`). `TextBox` handles only the left button, so a right-click moves neither the
//!   caret nor the selection, and `FocusManager` focuses on a left press only, so it leaves the focus where it was
//!   (#648). A box without the focus has no selection (`OnLostFocus` cleared it), so its Cut and Copy are disabled, and
//!   Paste pastes at its caret without focusing it.
//! - The keyboard opens it on the release of the menu key (`OpenContextMenu`), or Shift+F10 on Windows (which the
//!   Windows platform adds; X11 and macOS keep the default), placed against the box (`PlacementMode.Bottom`), for a
//!   `ContextMenu` too.
//! - A disabled box gets no pointer or keyboard input, so it has no flyout.
//!
//! The flyout is drawn in the theme of the window it opens in. The Photo editor and its dialogs apply
//! `PhotoEditorTheme` to their windows, whose `MenuFlyoutPresenter MenuItem` and presenter styles restyle it: 24px rows,
//! 10px of padding, the editor's colours, the accent gradient under the pointer, the gesture 28px after the header in
//! 11px. Measured on the C# Photo editor, on its canvas text box and its Color panel's hex box: 122 by 94 with the
//! items 108 by 24 at 7px from the border and 4px apart (#1241). A window like that gives its look to
//! [`set_flyout_look`]; the flyouts of its text boxes use it, and every other window keeps Fluent's.
//!
//! The name pattern boxes have a code menu instead ([`TextBoxMenu::code_menu`], #616): a `ContextMenu` with
//! `Focusable = false`, `Placement = RightEdgeAlignedTop` and the box as its `PlacementTarget`, opened from the box's
//! `GotFocus` and `PointerReleased` too. Measured on the C# app with posted input: it opens when the box gets the focus
//! (a click or Tab), right of the box with their tops level; a left click on the box closes it and opens it again; a
//! right-click opens it right of the text (the `TextPresenter`, `ContextRequested`'s source); it keeps no focus, so the
//! keys go to the box (arrows move the caret, Escape reaches the window, which closes) and Tab moves on (to the other
//! name pattern box, whose menu replaces it, or to a check box, leaving it open); a change of the text closes it; and
//! an entry inserts its pattern where the selection starts and closes it.
//!
//! GPUI Kit's `Input` and `Textarea` show the operating system's menu from their state's context menu handler, which
//! they set again on every render; only the element's `context_menu` builder replaces it. [`input`] and [`textarea`]
//! wrap a built element: they set that builder to open this flyout instead, and draw it. The wrapper takes no room of
//! its own: its layout is the text box's.
//!
//! The whole `TextBox` takes the pointer, its border and padding too (#630): the padding is a `Margin` on the
//! template's `PART_InnerDockPanel`, inside the `TextBox`. A press there goes to the template's `Border`, which takes
//! the pointer's implicit capture, so `TextBox.OnPointerPressed` skips placing the caret (`!(Pointer.Captured is
//! Border)`): a left press focuses the box (`FocusManager`, left button only) and leaves the caret and selection as
//! they were, a double or triple click too. It still captures the pointer for the text, so a drag that starts there
//! selects from the caret to the point under the pointer, held inside the text (`OnPointerMoved` clamps it to the
//! presenter, and `TextLayout.HitTestPoint` takes the nearest line and character). A right-click opens the flyout at
//! the pointer, focusing nothing and keeping the caret, as on the text. The pointer over the padding is the arrow: only
//! the text's `ScrollContentPresenter` sets the I-beam. (Measured on the reference with posted presses, #630.)
//!
//! A frame built by hand around a GPUI Kit input has none of that: only the input takes the pointer, and a press in
//! the frame gives the focus to a focusable element around it. So every frame holds a [`frame`] (the shared frame
//! builders add it), the input's wrapper inside it finds it while laying out, and a press in the frame outside the
//! input focuses the input; the first move of a drag from there goes to the input as a Shift press at the nearest point
//! of its text ([`point_in_text`]), which selects from the caret to there and lets GPUI Kit go on with the drag. A
//! control inside a frame that isn't part of the text box (a numeric box's spin buttons) keeps its press with
//! [`keeps_press`].

use crate::code_menu::CodeEntry;
use crate::flyout::{FlyoutEntry, FlyoutMenu, MenuLook};
use gpui::base::input::{InputBaseState, InputModeKind};
use gpui::component::input::{Input, InputState, Textarea, TextareaState};
use gpui::{
    point, px, size, AnyElement, App, AppContext as _, AvailableSpace, Bounds, DispatchPhase, Element, ElementId, Entity,
    FocusHandle, Focusable as _, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, InteractiveElement,
    IntoElement, KeyUpEvent, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _,
    Pixels, PlatformInput, Point, RenderOnce, SharedString, Size, Styled, Window,
};
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

/// Above the window's own popups, as the scroll bar menu: the flyout is a popup over everything in the window.
const MENU_PRIORITY: usize = 50;

/// How a window builds the look of its text boxes' Cut, Copy and Paste flyout.
type FlyoutLook = Rc<dyn Fn(&App) -> Rc<MenuLook>>;

thread_local! {
    /// The windows that draw the text box flyout in a look of their own ([`set_flyout_look`]).
    static FLYOUT_LOOKS: RefCell<Vec<(gpui::WindowId, FlyoutLook, bool)>> = const { RefCell::new(Vec::new()) };
}

/// Makes the Cut, Copy and Paste flyout of every text box in `window` use `look`, built when the flyout opens (the
/// theme may have changed since). For a window whose C# theme restyles `MenuFlyoutPresenter` and its `MenuItem`s, as the
/// editors' `PhotoEditorTheme` does; call it where the window is made. Windows that are gone are forgotten.
///
/// `outside_press_drops_focus` is for a window that, like C#'s, leaves the box unfocused when a press outside closes
/// the flyout (Escape and an item still give the box its keyboard back); the window then has to take the keyboard
/// itself. Otherwise the box gets it back whichever way the flyout closes.
pub fn set_flyout_look(window: &Window, cx: &App, outside_press_drops_focus: bool, look: impl Fn(&App) -> Rc<MenuLook> + 'static) {
    let id = window.window_handle().window_id();
    let open: Vec<gpui::WindowId> = cx.windows().iter().map(|w| w.window_id()).collect();
    FLYOUT_LOOKS.with_borrow_mut(|looks| {
        looks.retain(|(w, ..)| *w != id && open.contains(w));
        looks.push((id, Rc::new(look), outside_press_drops_focus));
    });
}

/// Whether a press outside `window`'s flyout leaves its box unfocused ([`set_flyout_look`]).
fn outside_press_drops_focus(window: gpui::WindowId) -> bool {
    FLYOUT_LOOKS.with_borrow(|looks| looks.iter().any(|(w, _, drops)| *w == window && *drops))
}

/// The look the flyouts of `window`'s text boxes are drawn in, if it has one ([`set_flyout_look`]).
fn flyout_look(window: gpui::WindowId, cx: &App) -> Option<Rc<MenuLook>> {
    let build = FLYOUT_LOOKS.with_borrow(|looks| looks.iter().find(|(w, ..)| *w == window).map(|(_, build, _)| build.clone()))?;
    Some(build(cx))
}

/// What a text box is when its flyout opens: what decides which items are enabled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BoxState {
    pub readonly: bool,
    /// A password box (`PasswordChar` set; GPUI's masked input).
    pub password: bool,
    pub has_selection: bool,
}

/// An item of the flyout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Cut,
    Copy,
    Paste,
}

impl Command {
    /// The items in their order.
    pub const ALL: [Command; 3] = [Command::Cut, Command::Copy, Command::Paste];

    /// `StringTextFlyoutCutText`, `StringTextFlyoutCopyText` and `StringTextFlyoutPasteText`, which Avalonia leaves in
    /// English: here in the language of the app's Edit menu.
    pub fn label(self) -> &'static str {
        use sharex_l10n::{photo_editor as s, tr};
        tr(match self {
            Command::Cut => s::EditorCommands_Cut,
            Command::Copy => s::EditorCommands_Copy,
            Command::Paste => s::EditorCommands_Paste,
        })
    }

    /// `TextBox.CutGesture`, `CopyGesture` and `PasteGesture` as the item shows them.
    pub fn gesture(self, mac: bool) -> &'static str {
        match (self, mac) {
            (Command::Cut, false) => "Ctrl+X",
            (Command::Copy, false) => "Ctrl+C",
            (Command::Paste, false) => "Ctrl+V",
            (Command::Cut, true) => "\u{2318}X",
            (Command::Copy, true) => "\u{2318}C",
            (Command::Paste, true) => "\u{2318}V",
        }
    }

    /// `CanCut`, `CanCopy` and `CanPaste` (`TextBox.UpdateCommandStates`).
    pub fn enabled(self, s: BoxState) -> bool {
        let can_copy = !s.password && s.has_selection;
        match self {
            Command::Cut => can_copy && !s.readonly,
            Command::Copy => can_copy,
            Command::Paste => !s.readonly,
        }
    }
}

/// The item the flyout focuses when it opens: the first enabled one (`MenuFlyoutPresenter` focuses its first focusable
/// item; a disabled item can't take the focus). None when every item is disabled.
pub fn first_enabled(s: BoxState) -> Option<usize> {
    Command::ALL.iter().position(|c| c.enabled(s))
}

/// Whether a key release opens the flyout from the keyboard (`OpenContextMenu`): the menu key, or Shift+F10 on
/// Windows.
pub fn opens_from_keyboard(key: &str, m: &gpui::Modifiers, windows: bool) -> bool {
    let none = !m.control && !m.alt && !m.platform && !m.function;
    match key {
        "menu" => none && !m.shift,
        "f10" => windows && none && m.shift,
        _ => false,
    }
}

/// Where a flyout opened from the keyboard goes (`PlacementMode.Bottom`): below the box, centred on it.
pub fn keyboard_position(text_box: Bounds<Pixels>, menu_width: Pixels) -> Point<Pixels> {
    point(text_box.center().x - menu_width / 2.0, text_box.bottom())
}

/// Where a drag from a text box's frame selects to while the pointer is at `pointer`, for a text whose visible area is
/// `text`: the nearest point inside it, as `OnPointerMoved` holds the point inside the presenter and
/// `TextLayout.HitTestPoint` takes the nearest line and the nearest character on it. A point on the right or bottom
/// edge is outside a GPUI hitbox, so it stops half a pixel short of them.
pub fn point_in_text(text: Bounds<Pixels>, pointer: Point<Pixels>) -> Point<Pixels> {
    let nearest = |at: Pixels, start: Pixels, length: Pixels| {
        let (at, start, length) = (f32::from(at), f32::from(start), f32::from(length));
        px(at.clamp(start, start + (length - 0.5).max(0.0)))
    };
    point(nearest(pointer.x, text.origin.x, text.size.width), nearest(pointer.y, text.origin.y, text.size.height))
}

/// The part of a frame that is the text box, for a frame whose inside (within its border) is `inner` and whose
/// border is laid out at `border`: all of it, border included, but the `drop_down` column at its right (an editable
/// combo's, which is the combo's and not its text box's).
pub fn frame_region(inner: Bounds<Pixels>, border: Pixels, drop_down: Pixels) -> Bounds<Pixels> {
    let width = (inner.size.width + border * 2.0 - drop_down).max(px(0.0));
    Bounds::new(inner.origin - point(border, border), size(width, inner.size.height + border * 2.0))
}

/// `PlacementMode.RightEdgeAlignedTop` against `target`, for a menu of size `menu` in `area` that it keeps `margin`
/// from (the screen's work area where the menu is drawn past its window, else the window): right of the target and
/// level with its top. Where it doesn't fit, it goes to the other side
/// (left of the target, or level with its bottom) if that side fits, and is otherwise pushed in from the edge, the top
/// and left edges winning (Avalonia's popup positioner: flip, then slide). Measured on the C# name pattern menus: the
/// menu's left edge on the box's right edge and their tops level, and left of the box, with its right edge on the box's
/// left edge, near the right edge of the screen.
pub fn right_edge_aligned_top(target: Bounds<Pixels>, menu: Size<Pixels>, area: Bounds<Pixels>, margin: Pixels) -> Point<Pixels> {
    let axis = |start: Pixels, flipped: Pixels, length: Pixels, from: Pixels, to: Pixels| {
        let fits = |at: Pixels| at >= from + margin && at + length <= to - margin;
        if fits(start) {
            start
        } else if fits(flipped) {
            flipped
        } else {
            start.min(to - margin - length).max(from + margin)
        }
    };
    point(
        axis(target.right(), target.left() - menu.width, menu.width, area.left(), area.right()),
        axis(target.top(), target.bottom() - menu.height, menu.height, area.top(), area.bottom()),
    )
}

/// Where the flyout opens from.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Origin {
    /// A right-click on the text, released at this point.
    Text(Point<Pixels>),
    /// A right-click in the frame around the text (its border or padding), released at this point.
    Frame(Point<Pixels>),
    /// The menu key, or Shift+F10.
    Keyboard,
    /// The box got the focus, or a left press on it was released (a code menu only).
    Focus,
}

/// Where an open flyout is: its top left, or `RightEdgeAlignedTop` against the box or its text, placed again in each
/// frame as a popup follows its placement target.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    At(Point<Pixels>),
    /// Below these bounds, centred on them ([`keyboard_position`]) with the width the menu is laid out at: a menu is
    /// measured before its first draw at 100% metrics, which away from 100% is off by a pixel or two (#1330).
    Below(Bounds<Pixels>),
    RightOfBox,
    RightOfText,
}

/// Where a flyout opened from `origin` goes. A `ContextMenu` or flyout opens at the pointer for a right-click and
/// against the box (below it) for the keyboard, at `keyboard`. A code menu (`Placement = RightEdgeAlignedTop`) goes
/// right of the box when the box gets the focus or a left press on it is released (`ContextMenu.Open(textBox)`
/// places it against its `PlacementTarget`, the box), and right of what was right-clicked otherwise:
/// `ContextRequested` places it against its source, the text's `TextPresenter` for a right-click on the text, the
/// template's `Border` (the whole box) for one in the padding.
fn place(origin: Origin, code: bool, keyboard: Place) -> Place {
    match origin {
        Origin::Keyboard => keyboard,
        Origin::Text(_) if code => Place::RightOfText,
        Origin::Text(at) | Origin::Frame(at) if !code => Place::At(at),
        Origin::Frame(_) | Origin::Focus => Place::RightOfBox,
        Origin::Text(_) => Place::RightOfText,
    }
}

/// Builds the menu a box shows instead of Cut, Copy and Paste, given the window it opens in.
type Variables = Rc<dyn Fn(gpui::AnyWindowHandle, &App) -> Vec<FlyoutEntry>>;

/// The menu a box shows.
#[derive(Clone)]
enum Kind {
    /// Fluent's Cut, Copy and Paste flyout.
    Flyout,
    /// A ShareX `ContextMenu` of variables ([`TextBoxMenu::variables`]).
    Variables(Variables),
    /// A code menu ([`TextBoxMenu::code_menu`]).
    Code(Rc<Vec<CodeEntry>>),
}

/// Whether a code menu opens when the box gets the focus (`textBox.GotFocus`): not while it is open already, nor for
/// a disabled box (which C# never focuses).
pub fn code_menu_opens_on_focus(gained: bool, open: bool, disabled: bool) -> bool {
    gained && !open && !disabled
}

/// Whether a code menu opens on the release of the left button (`textBox.PointerReleased`): the release of a press
/// that began on the box, wherever it is (`TextBox` captures the pointer on a press, so the release is the box's). Not
/// while the menu is open, nor for a disabled box. A press outside the menu closes it first, so a click on the box
/// closes it and opens it again, as in C#.
pub fn code_menu_opens_on_release(pressed_in_box: bool, open: bool, disabled: bool) -> bool {
    pressed_in_box && !open && !disabled
}

/// Where the caret of a box without the focus is, with `selection` as GPUI Kit kept it: `TextBox.OnLostFocus` cleared
/// the selection (`ClearSelection` puts the caret where the selection started, its anchor), and a box that never had
/// the focus has its caret at the start. So its Cut and Copy are disabled, and Paste and a code menu insert there.
pub fn unfocused_caret(selection: &Selection, ever_focused: bool) -> usize {
    let (range, reversed) = selection;
    match (ever_focused, reversed) {
        (false, _) => 0,
        (true, true) => range.end,
        (true, false) => range.start,
    }
}

/// The caret and selection: the selected range, and whether the caret is at its start.
type Selection = (Range<usize>, bool);

/// A text box as it is now.
#[derive(Clone, Default)]
struct Snapshot {
    state: BoxState,
    disabled: bool,
    selection: Selection,
}

/// What the wrapper needs from the text box's state, whichever kind it is. It holds the state weakly: the state keeps
/// the `context_menu` builder that holds this.
#[derive(Clone)]
struct Target {
    focus: Rc<dyn Fn(&App) -> Option<FocusHandle>>,
    snapshot: Rc<dyn Fn(&App) -> Option<Snapshot>>,
    select: Rc<dyn Fn(Selection, &mut App)>,
    keep_selection: Rc<dyn Fn(Option<FocusHandle>, &mut App)>,
    /// The input's text area, once it has been laid out. It may run past the box's slot on the right
    /// ([`KIT_CARET_ROOM`]): take the visible part with [`Target::text_area_in`].
    text_area: Rc<dyn Fn(&App) -> Option<Bounds<Pixels>>>,
    /// The text.
    value: Rc<dyn Fn(&App) -> Option<SharedString>>,
    /// Inserts text where the selection starts, leaving the selection's text, with the caret after it
    /// (`InsertText` in `TaskSettingsPageBuilder` and `ApplicationSettingsWindow`).
    insert: Rc<dyn Fn(&'static str, &mut Window, &mut App)>,
    entity: gpui::EntityId,
}

impl Target {
    /// The visible text area: the input's text area ([`Target::text_area`]) within `slot`, the box's bounds as laid out
    /// last.
    fn text_area_in(&self, slot: Option<Bounds<Pixels>>, cx: &App) -> Option<Bounds<Pixels>> {
        visible_text_area((self.text_area)(cx), slot)
    }

    fn new<M: InputModeKind>(state: &Entity<InputBaseState<M>>) -> Self {
        let (focus, read, select, keep) = (state.downgrade(), state.downgrade(), state.downgrade(), state.downgrade());
        let (area, value, insert) = (state.downgrade(), state.downgrade(), state.downgrade());
        Target {
            value: Rc::new(move |cx| value.upgrade().map(|s| s.read(cx).value())),
            insert: Rc::new(move |text, window, cx| {
                let _ = insert.update(cx, |s, cx| {
                    let start = s.selected_range().start;
                    s.set_selected_range(start..start, cx);
                    s.insert(text, window, cx);
                });
            }),
            text_area: Rc::new(move |cx| {
                area.upgrade().map(|s| s.read(cx).input_bounds()).filter(|b| b.size.width > px(0.0) && b.size.height > px(0.0))
            }),
            focus: Rc::new(move |cx| focus.upgrade().map(|s| s.read(cx).focus_handle(cx))),
            snapshot: Rc::new(move |cx| {
                read.upgrade().map(|s| {
                    let s = s.read(cx);
                    let range = s.selected_range();
                    let caps = s.context_menu_capabilities();
                    Snapshot {
                        state: BoxState { readonly: caps.is_readonly(), password: caps.is_masked(), has_selection: !range.is_empty() },
                        disabled: caps.is_disabled(),
                        selection: (range, s.is_selection_reversed()),
                    }
                })
            }),
            select: Rc::new(move |(range, reversed), cx| {
                let _ = select.update(cx, |s, cx| s.set_selected_range_with_direction(range, reversed, cx));
            }),
            keep_selection: Rc::new(move |focus, cx| {
                let _ = keep.update(cx, |s, cx| s.set_selection_focus(focus, cx));
            }),
            entity: state.entity_id(),
        }
    }
}

/// An open flyout.
#[derive(Clone)]
struct OpenMenu {
    place: Place,
    menu: Entity<FlyoutMenu>,
    /// A code menu, and the text the box had when it opened: a change of the text closes it (measured on the C#
    /// name pattern boxes: typing, Backspace, Delete and a value set by UI Automation all close it; a caret move
    /// doesn't).
    code: Option<SharedString>,
}

/// The open flyout of one text box, and the caret and selection it had when a right-press began.
#[derive(Default)]
pub struct Slot {
    menu: Option<OpenMenu>,
    pressed: Option<Selection>,
    /// The focus before a right press on the input of a box that didn't have it, which the press leaves there.
    right_press_focus: Option<Option<FocusHandle>>,
    /// Whether the box had the focus in the last frame, and whether it ever had it.
    focused: bool,
    ever_focused: bool,
    /// A left press that began in the box, whose release opens a code menu wherever it is.
    left_press: bool,
    bounds: Option<Bounds<Pixels>>,
    /// The box a flyout opened from the keyboard goes below, when it isn't the input ([`TextBoxMenu::keyboard_anchor`]).
    anchor: Option<Bounds<Pixels>>,
    /// The text box part of the frame the box is in ([`frame_region`]), if it is in one.
    frame: Option<Bounds<Pixels>>,
    /// What of the window the box is drawn in (its scroll viewers' clip), where a press can reach it.
    visible: Option<Bounds<Pixels>>,
    /// A left press in the frame outside the input whose drag hasn't reached the input yet.
    frame_drag: bool,
    /// A right press in the frame outside the input, whose release opens the flyout.
    frame_menu: bool,
    /// Set when a press outside the flyout closed it and left the box unfocused ([`set_flyout_look`]'s
    /// `outside_press_drops_focus`), with the focus that keeps the selection showing since ([`keep_step`]).
    kept: Option<Option<gpui::WeakFocusHandle>>,
}

/// What a box whose flyout was closed by a press outside it ([`Slot::kept`]) does with its selection in a frame.
///
/// `TextBox.OnLostFocus` clears the selection unless the box's own flyout is open, and the flyout took the focus, so
/// the selection is still there after the light dismiss, drawn in the unfocused box (measured on the C# Photo editor's
/// canvas text box: the accent fill and the dark text, as while it has the focus, and still after a key, which goes
/// nowhere). Here it shows through what took the focus after the dismiss (GPUI Kit's selection focus). When the focus
/// moves on from there, C# clears it (measured: a right press on the canvas, which opens the canvas menu); when the box
/// has the focus again, or its flyout opens, the box shows it itself from then on.
#[derive(Clone, Debug, PartialEq)]
enum Keep<F> {
    /// Leave it as it is.
    Same,
    /// Keep it showing through this focus, the one the dismiss left.
    Follow(F),
    /// The box has the focus again, or its flyout opened: stop keeping it.
    Stop,
    /// The focus moved on: stop keeping it, and clear it as `OnLostFocus` does.
    Clear,
}

/// [`Keep`] for a frame: `kept` is [`Slot::kept`], `focused` what has the window's focus.
fn keep_step<F: PartialEq>(kept: Option<&Option<F>>, box_focused: bool, menu_open: bool, focused: Option<F>) -> Keep<F> {
    match (kept, focused) {
        (None, _) => Keep::Same,
        (Some(_), _) if box_focused || menu_open => Keep::Stop,
        // Just dismissed: the window's root takes the focus the flyout had.
        (Some(None), Some(now)) => Keep::Follow(now),
        (Some(None), None) => Keep::Same,
        (Some(Some(last)), Some(now)) if *last == now => Keep::Same,
        (Some(Some(_)), _) => Keep::Clear,
    }
}

thread_local! {
    /// The open code menu of each window (`_activeCodeMenu`): opening another closes it.
    static ACTIVE_CODE_MENU: RefCell<Vec<(gpui::WindowId, gpui::WeakEntity<Slot>, gpui::EntityId)>> = const { RefCell::new(Vec::new()) };
    /// The input (its state's entity) a press or release from its frame is being sent to.
    static FORWARDING: Cell<Option<gpui::EntityId>> = const { Cell::new(None) };
    /// What part of a frame the press being dispatched is on, as the parts inside it mark it ([`keeps_press`],
    /// [`beside_text`]).
    static PART: Cell<Part> = const { Cell::new(Part::Frame) };
    /// The last frame laid out, until the input inside it takes it.
    static OPEN_FRAME: RefCell<Option<OpenFrame>> = const { RefCell::new(None) };
}

/// A [`frame`] laid out and waiting for the input inside it.
struct OpenFrame {
    window: gpui::WindowId,
    region: Bounds<Pixels>,
    link: Rc<RefCell<Option<Link>>>,
}

/// The part of a frame a press is on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    /// Its border or padding, or what is drawn there.
    Frame,
    /// A control that isn't part of the text box ([`keeps_press`]).
    Kept,
    /// Beside the text, where the `TextBox`'s text is wider than the input ([`beside_text`]).
    Text,
}

/// What a frame needs from the input inside it: where the input is, and what a press outside it does. Only a
/// [`FrameTarget`]'s prepaint state holds one.
#[derive(Clone)]
pub struct Link {
    input: Bounds<Pixels>,
    /// Whether a press is on the input but beside its text (GPUI Kit's own padding around the text), which the frame
    /// takes before the input sees it.
    beside: Rc<dyn Fn(&MouseDownEvent, &App) -> bool>,
    press: Rc<dyn Fn(Part, &MouseDownEvent, &mut Window, &mut App)>,
}

/// Keeps a press on a control inside a text box's frame that isn't part of the text box (a numeric box's spin
/// buttons) from going to the text box ([`frame`]).
pub fn keeps_press<E: InteractiveElement>(element: E) -> E {
    element.on_mouse_down(MouseButton::Left, |_, _, _| PART.set(Part::Kept)).on_mouse_down(MouseButton::Right, |_, _, _| PART.set(Part::Kept))
}

/// Marks the room around an input that is narrower than its `TextBox`'s text (a numeric box whose input is as wide as
/// its text, centred in the box, where Avalonia's text fills the box and centres its line): a press there places the
/// caret at the nearest point of the text ([`point_in_text`]), as a press on the text does, and a double or triple
/// click selects as there.
pub fn beside_text<E: InteractiveElement>(element: E) -> E {
    element.on_mouse_down(MouseButton::Left, |_, _, _| PART.set(Part::Text))
}

/// The pointer target of a text box's frame (its border and padding), sending a press there to the input inside it.
/// Add it as the frame's first child, so it lies under the input and the frame's other parts. The frame builders
/// ([`crate::fields::text_box_with`], [`crate::form::text_box_frame`] and the editable combo) add it already; a
/// frame built by hand needs one. A disabled frame's press goes nowhere.
pub fn frame(enabled: bool) -> FrameTarget {
    FrameTarget { enabled, drop_down: 0.0 }
}

/// [`frame`] for an editable combo, whose drop-down column at the right is the combo's.
pub(crate) fn combo_frame(drop_down: f32) -> FrameTarget {
    FrameTarget { enabled: true, drop_down }
}

/// See [`frame`].
pub struct FrameTarget {
    enabled: bool,
    drop_down: f32,
}

impl Element for FrameTarget {
    type RequestLayoutState = ();
    type PrepaintState = (Hitbox, Rc<RefCell<Option<Link>>>);

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let style = crate::element::cover_style();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, _: &mut App) -> Self::PrepaintState {
        // An absolute child is laid out inside its parent's border: the border is the text box's too.
        let border = px(crate::border::width_at(crate::form::TEXT_BOX_BORDER, window.scale_factor()));
        let region = frame_region(bounds, border, px(self.drop_down));
        let hitbox = window.insert_hitbox(region, HitboxBehavior::Normal);
        let link = Rc::new(RefCell::new(None));
        let window_id = window.window_handle().window_id();
        OPEN_FRAME.set(Some(OpenFrame { window: window_id, region, link: link.clone() }));
        (hitbox, link)
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), state: &mut Self::PrepaintState, window: &mut Window, _: &mut App) {
        if !self.enabled {
            return;
        }
        // A press on the input beside its text is padding too, but the input handles it first: GPUI Kit's `Input`
        // has a focus handle of its own around the text, which takes the focus from the editor, and a `Textarea`'s
        // editor pads its text and places the caret for a press there. Taken here, before either, they skip it (both
        // check `default_prevented`). A scroll bar over the text blocks this hitbox, so its presses stay its own.
        let (hitbox, link) = state.clone();
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            PART.set(Part::Frame);
            if FORWARDING.get().is_some() || !hitbox.is_hovered(window) {
                return;
            }
            if link.borrow().as_ref().is_some_and(|link| (link.beside)(e, cx)) {
                window.prevent_default();
            }
        });
        // In the bubble phase this runs after everything drawn over it in the frame (it is the frame's first child):
        // anything focusable takes a press with `prevent_default`, other controls with `keeps_press`. A press on the
        // input beside its text was taken above.
        let (hitbox, link) = state.clone();
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            let part = PART.get();
            if phase != DispatchPhase::Bubble || FORWARDING.get().is_some() || !hitbox.is_hovered(window) || part == Part::Kept {
                return;
            }
            let Some(link) = link.borrow().clone() else { return };
            if !link.input.contains(&e.position) && window.default_prevented() {
                return;
            }
            (link.press)(part, e, window, cx);
        });
    }
}

/// Sends `events` to the window once the event being handled is done (the window's listeners are taken out while it
/// dispatches one), as events for the input whose state is `entity` alone.
fn forward(entity: gpui::EntityId, events: Vec<PlatformInput>, window: &Window, cx: &mut App) {
    window.defer(cx, move |window, cx| {
        FORWARDING.set(Some(entity));
        for event in events {
            window.dispatch_event(event, cx);
        }
        FORWARDING.set(None);
    });
}

/// What carries a drag from the frame into the text, whose area is `text`, when the pointer is at `pointer` with
/// `modifiers` held and `visible` is what of the window the box is drawn in: a Shift press at the top left corner of
/// what shows of the text (clear of a scroll bar at its right or bottom, and inside a scroll viewer that hides part of
/// the box, where a press can reach the text) starts GPUI Kit's drag from the caret, and a move to the nearest point of
/// the text to the pointer selects to there, as the moves after it do (they aren't hit-tested). The move carries the
/// real modifiers, so Shift isn't left held. None when none of the text shows.
pub fn drag_start(text: Bounds<Pixels>, visible: Bounds<Pixels>, pointer: Point<Pixels>, modifiers: gpui::Modifiers) -> Option<(MouseDownEvent, MouseMoveEvent)> {
    let shown = text.intersect(&visible);
    if shown.size.width <= px(0.0) || shown.size.height <= px(0.0) {
        return None;
    }
    let press = MouseDownEvent {
        button: MouseButton::Left,
        position: point_in_text(shown, shown.origin),
        modifiers: gpui::Modifiers { shift: true, ..Default::default() },
        click_count: 1,
        first_mouse: false,
    };
    Some((press, MouseMoveEvent { position: point_in_text(text, pointer), pressed_button: Some(MouseButton::Left), modifiers }))
}

/// What a press in the frame outside the input does. A left press focuses the box and leaves its caret (a double or
/// triple click too), and a drag from there selects; a right press focuses nothing, and its release opens the
/// flyout. Either keeps the focus from going to a focusable element around the box.
fn frame_press(slot: gpui::WeakEntity<Slot>, target: Target, input: Bounds<Pixels>) -> Rc<dyn Fn(Part, &MouseDownEvent, &mut Window, &mut App)> {
    Rc::new(move |part, e, window, cx| {
        if (target.snapshot)(cx).is_none_or(|now| now.disabled) {
            return;
        }
        // A press on the text is GPUI Kit's.
        if target.text_area_in(Some(input), cx).unwrap_or(input).contains(&e.position) {
            return;
        }
        // Beside the text: a left press goes to the input at the nearest point of its text, as if it were on it. A
        // right-click there is the frame's: on the text it also opens the flyout at the pointer and moves nothing.
        if part == Part::Text && e.button == MouseButton::Left {
            window.prevent_default();
            let text = target.text_area_in(Some(input), cx).unwrap_or(input);
            let press = MouseDownEvent { position: point_in_text(text, e.position), ..e.clone() };
            forward(target.entity, vec![PlatformInput::MouseDown(press)], window, cx);
            return;
        }
        match e.button {
            MouseButton::Left => {
                window.prevent_default();
                if let Some(focus) = (target.focus)(cx) {
                    window.focus(&focus, cx);
                }
                let _ = slot.update(cx, |s, _| s.frame_drag = true);
            }
            MouseButton::Right => {
                window.prevent_default();
                // Nothing moved the caret, so there is nothing to put back when the flyout opens.
                let _ = slot.update(cx, |s, _| {
                    s.frame_menu = true;
                    s.pressed = None;
                });
            }
            _ => {}
        }
    })
}

/// An `Input` or a `Textarea` that paints its text in the colour of the box around it: [`inherit_text_color`].
#[derive(IntoElement)]
pub struct InheritedText<E: Styled + IntoElement + 'static>(E);

impl<E: Styled + IntoElement + 'static> RenderOnce for InheritedText<E> {
    fn render(mut self, window: &mut Window, _: &mut App) -> impl IntoElement {
        if self.0.style().text.color.is_none() {
            let inherited = window.text_style().color;
            self.0 = self.0.text_color(inherited);
        }
        self.0
    }
}

/// Since 0.11, GPUI Kit paints an `Input`'s and a `Textarea`'s text in its own theme's foreground
/// (longbridge/gpui-kit#4051). ShareX colours the box around each text box and leaves the kit's theme light, so that
/// text is near black on the dark theme. This gives the element the inherited colour, unless it sets one itself.
/// [`input`] and [`textarea`] do it; a text box built without them needs it.
pub fn inherit_text_color<E: Styled + IntoElement + 'static>(element: E) -> InheritedText<E> {
    InheritedText(element)
}

/// A text box with ShareX's context flyout: [`input`] or [`textarea`].
pub struct TextBoxMenu {
    child: Option<Box<dyn FnOnce(Rc<dyn Fn(&mut Window, &mut App)>) -> AnyElement>>,
    element: Option<AnyElement>,
    target: Target,
    kind: Kind,
    anchor: Option<Rc<dyn Fn() -> Option<Bounds<Pixels>>>>,
}

/// An `Input` with the text box flyout. Its [`crate::fields::watermark`], if it has one, reaches assistive technology
/// as its placeholder ([`WatermarkedInput`]).
pub fn input(input: Input, state: &Entity<InputState>) -> TextBoxMenu {
    let state = state.clone();
    TextBoxMenu::new(Target::new(&state), move |open| {
        let input = input.context_menu(move |menu, window, cx| {
            open(window, cx);
            // The empty native menu isn't shown.
            menu
        });
        WatermarkedInput { input, state }.into_any_element()
    })
}

/// An `Input` that paints its text in the colour of the box around it ([`inherit_text_color`]) and gives its
/// watermark to assistive technology.
///
/// GPUI Kit's `Input` hands its state's placeholder to its accessibility node in its own render, and the state draws
/// that placeholder when it renders after it, in the kit's `muted_foreground`. ShareX draws the watermark itself
/// ([`crate::fields::watermark`]), so the state has no placeholder; this sets the watermark as the placeholder for the
/// `Input`'s render only, and takes it away before the state draws. AccessKit then gives it to UI Automation as the
/// box's `HelpText` while the box is empty, NSAccessibility as its placeholder value and AT-SPI as its
/// `placeholder-text` attribute. Setting a placeholder notifies the state; while the window draws that only marks it
/// dirty for this frame (GPUI's `WindowInvalidator::invalidate_view`), so no other frame follows.
#[derive(IntoElement)]
struct WatermarkedInput {
    input: Input,
    state: Entity<InputState>,
}

impl RenderOnce for WatermarkedInput {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mut input = self.input;
        if input.style().text.color.is_none() {
            input = input.text_color(window.text_style().color);
        }
        input = password_mask(input, self.state.read(cx));
        let watermark = crate::a11y::take_watermark(self.state.entity_id()).filter(|w| !w.is_empty() && self.state.read(cx).text().len() == 0);
        // The `Input` is rendered here whether or not there is a watermark: as a component of its own it would add its
        // own id scope, and the editor's node would change identity when the box empties or fills.
        if let Some(watermark) = &watermark {
            self.state.update(cx, |s, cx| s.set_placeholder(watermark.clone(), window, cx));
        }
        let rtl = gpui::base::LayoutDirection::global(cx).is_rtl();
        let line = window.rem_size() * KIT_LINE_HEIGHT_REMS;
        let short = matches!(input.style().size.height, Some(gpui::Length::Definite(gpui::DefiniteLength::Absolute(h))) if h.to_pixels(window.rem_size()) < line);
        let unpadded = matches!(input.style().padding.right, Some(gpui::DefiniteLength::Absolute(p)) if p.to_pixels(window.rem_size()) == px(0.0));
        let room = caret_room(self.state.read(cx).presentation().is_multi_line(), input.style().text.text_align, rtl, short || !unpadded);
        // The input's width, if it has one of its own, goes to the clip, which takes the input's place.
        let width = if room > 0.0 { input.style().size.width.take() } else { None };
        if room > 0.0 {
            input = input.flex_basis(px(0.0)).flex_grow(1.0).min_w_0().mr(px(-room));
        }
        let element = RenderOnce::render(input, window, cx).into_any_element();
        if watermark.is_some() {
            self.state.update(cx, |s, cx| s.set_placeholder(SharedString::default(), window, cx));
        }
        if room == 0.0 {
            return element;
        }
        let mut clip = gpui::div().flex().overflow_hidden();
        clip.style().size.width = Some(width.unwrap_or_else(|| gpui::relative(1.0).into()));
        clip.child(element).into_any_element()
    }
}

/// GPUI Kit's `RIGHT_MARGIN` (gpui-base 0.12, `input/base/element.rs`): a single-line input with its text on the left
/// keeps its caret this far inside its right edge, and scrolls its text left to make room
/// (`TextElement::layout_cursors`, `element.rs:1499`, and `InputBaseState::scroll_to_with_padding`, `state.rs:3316`).
const KIT_RIGHT_MARGIN: f32 = 10.0;

/// GPUI Kit's caret width (`CURSOR_WIDTH`, `input/base/blink_cursor.rs`).
const KIT_CURSOR_WIDTH: f32 = 1.0;

/// How much wider than its slot a single-line input with its text on the left is laid out, under a clip at the slot's
/// edge ([`WatermarkedInput`]). With GPUI Kit's [`KIT_RIGHT_MARGIN`], a box whose text area is narrower than a
/// character and that margin (the Image combiner's Wrap after and Spacing at the window's size: 12px for the text) had
/// a typed digit scrolled out to the left, a sliver of it showing (#1389), and any box scrolled a text that came
/// within 10px of its right edge though it fitted. A `TextBox` scrolls only when the caret would leave it. With this
/// room the kit's margin ends a caret's width before the slot's edge: a text that fits never scrolls, and a longer one
/// scrolls just enough to show the caret at the edge.
const KIT_CARET_ROOM: f32 = KIT_RIGHT_MARGIN - KIT_CURSOR_WIDTH;

/// GPUI Kit's `Input` line height (`LINE_HEIGHT`, `Rems(1.25)`, gpui-component 0.12 `input/input.rs`).
const KIT_LINE_HEIGHT_REMS: f32 = 1.25;

/// The room ([`KIT_CARET_ROOM`]) an input gets past its slot: only a single-line one with its text on the left
/// (`align`, its start edge when unset: the right one in a right-to-left layout). GPUI Kit keeps no margin for
/// right-aligned text and only the caret's width for centred text, and a multi-line input wraps at its own width. Nor
/// an input the clip would cut (`clipped`): one set shorter than its line (the Photo editor's 16px dialog fields),
/// whose line the kit lets overflow it, or one with padding of its own on the right (the settings search box, the
/// command palette), whose text the kit clips inside that padding. The clip goes by the input's own styles only.
fn caret_room(multi_line: bool, align: Option<gpui::TextAlign>, rtl: bool, clipped: bool) -> f32 {
    let left = match align {
        Some(align) => align == gpui::TextAlign::Left,
        None => !rtl,
    };
    if left && !multi_line && !clipped { KIT_CARET_ROOM } else { 0.0 }
}

/// The part of an input's text area (`text_area`, the kit's own bounds for it) inside its box's `slot`: what shows, as
/// the input can run [`KIT_CARET_ROOM`] past its slot.
fn visible_text_area(text_area: Option<Bounds<Pixels>>, slot: Option<Bounds<Pixels>>) -> Option<Bounds<Pixels>> {
    match (text_area, slot) {
        (Some(text), Some(slot)) => Some(text.intersect(&slot)),
        (text, _) => text,
    }
}

/// A password box with text draws its mask in [`crate::fonts::PASSWORD_MASK`], so each character shows as C#'s `●`
/// where GPUI Kit's masked input draws `•` (#698). Only the font changes: the kit still draws the mask, never the
/// text, and keeps the value from the clipboard and from assistive technology. An empty box keeps its font for the
/// placeholder.
fn password_mask(input: Input, state: &InputState) -> Input {
    if state.presentation().is_masked() && state.text().len() > 0 {
        crate::fonts::TextFont::text_font(input, crate::fonts::PASSWORD_MASK)
    } else {
        input
    }
}

/// A `Textarea` with the text box flyout.
pub fn textarea(textarea: Textarea, state: &Entity<TextareaState>) -> TextBoxMenu {
    TextBoxMenu::new(Target::new(state), move |open| {
        inherit_text_color(textarea.context_menu(move |menu, window, cx| {
            open(window, cx);
            menu
        }))
        .into_any_element()
    })
}

impl TextBoxMenu {
    fn new(target: Target, child: impl FnOnce(Rc<dyn Fn(&mut Window, &mut App)>) -> AnyElement + 'static) -> Self {
        TextBoxMenu { child: Some(Box::new(child)), element: None, target, kind: Kind::Flyout, anchor: None }
    }

    /// Opens the flyout from the keyboard below `anchor`'s box, centred on it, instead of below the input: for a text
    /// box drawn around an input that runs past it (the Photo editor's canvas text box, whose text area has room
    /// outside the box so it never scrolls). `anchor` gives the box's bounds as laid out last, border included.
    pub fn keyboard_anchor(mut self, anchor: impl Fn() -> Option<Bounds<Pixels>> + 'static) -> Self {
        self.anchor = Some(Rc::new(anchor));
        self
    }

    /// Shows this menu instead of Cut, Copy and Paste: a ShareX `ContextMenu` of variables set as the box's
    /// `ContextMenu` in C#. Its items insert their text themselves; they get the window the menu opened in.
    pub fn variables(mut self, entries: impl Fn(gpui::AnyWindowHandle, &App) -> Vec<FlyoutEntry> + 'static) -> Self {
        self.kind = Kind::Variables(Rc::new(entries));
        self
    }

    /// Shows a code menu instead of Cut, Copy and Paste: the variables `entries` in a ShareX `ContextMenu`, each as
    /// `"{pattern} - {description}"`, in a submenu per category (`TaskSettingsPageBuilder.CodeMenuText`,
    /// `ApplicationSettingsWindow.AttachFilenamePatternMenu`). It opens right of the box (`RightEdgeAlignedTop`) when
    /// the box gets the focus and when a left press on it is released, as well as from a right-click and the
    /// keyboard; it never takes the focus (`Focusable = false`), so the keys go on to the box, and a change of the text
    /// closes it. An entry inserts its pattern where the selection starts and gives the box the focus (`InsertText`).
    pub fn code_menu(mut self, entries: Vec<CodeEntry>) -> Self {
        self.kind = Kind::Code(Rc::new(entries));
        self
    }
}

/// The entries of a code menu: a submenu per category, the entries without one at the root, each inserting its
/// pattern with `insert`.
fn code_entries(entries: &[CodeEntry], insert: Rc<dyn Fn(&'static str, &mut App)>) -> Vec<FlyoutEntry> {
    let item = |e: &CodeEntry| {
        let (insert, pattern) = (insert.clone(), e.pattern);
        FlyoutEntry::item(crate::code_menu::header(e), "", move |cx| insert(pattern, cx))
    };
    crate::code_menu::groups(entries)
        .into_iter()
        .flat_map(|(category, group)| match category {
            Some(category) => {
                let items: Vec<FlyoutEntry> = group.iter().map(item).collect();
                vec![FlyoutEntry::parent(sharex_l10n::tr(category), "", move |_| items.clone())]
            }
            None => group.iter().map(item).collect(),
        })
        .collect()
}

/// Closes the flyout in `slot`, and redraws `view`, which draws it.
fn close(slot: &gpui::WeakEntity<Slot>, view: gpui::EntityId, cx: &mut App) {
    let _ = slot.update(cx, |s, _| s.menu = None);
    cx.notify(view);
}

/// Opens the flyout of `target` from `origin`.
fn open(slot: &Entity<Slot>, target: &Target, kind: &Kind, origin: Origin, view: gpui::EntityId, window: &mut Window, cx: &mut App) {
    // A right-press moved the caret to the pointer, or collapsed a selection it was outside of; `TextBox` leaves both.
    if let Origin::Text(_) = origin
        && let Some(selection) = slot.update(cx, |s, _| s.pressed.take())
        && (target.snapshot)(cx).is_some_and(|now| now.selection != selection)
    {
        (target.select)(selection, cx);
    }
    let Some(own) = (target.focus)(cx) else { return };
    // A box without the focus has no selection in C#, and its caret where the selection started.
    let had_focus = own.is_focused(window);
    if !had_focus && let Some(now) = (target.snapshot)(cx) {
        let caret = unfocused_caret(&now.selection, slot.read(cx).ever_focused);
        if now.selection != (caret..caret, false) {
            (target.select)((caret..caret, false), cx);
        }
    }
    let Some(now) = (target.snapshot)(cx) else { return };
    let weak = slot.downgrade();
    let on_close = {
        let weak = weak.clone();
        move |_: &mut Window, cx: &mut App| close(&weak, view, cx)
    };
    let id = gpui::SharedString::from(format!("text-box-menu-{}", target.entity.as_u64()));
    let handle = window.window_handle();
    // What has the focus now, which a command run on a box without it leaves there.
    let previous = window.focused(cx).filter(|_| !had_focus);
    let menu = match kind {
        Kind::Variables(entries) => {
            let entries = entries.clone();
            cx.new(|_| FlyoutMenu::context(id, move |cx| entries(handle, cx), on_close).priority(MENU_PRIORITY))
        }
        Kind::Code(entries) => {
            // `InsertText`, once the click is handled: the box gets the focus, which opens no menu (C#'s is still open
            // when the box takes it). A box that lost the focus while its menu stayed open (Tab) kept its selection:
            // `OnLostFocus` leaves it while the box's `ContextMenu` is open.
            let (target, weak) = (target.clone(), weak.clone());
            let insert: Rc<dyn Fn(&'static str, &mut App)> = Rc::new(move |pattern, cx| {
                let (target, weak) = (target.clone(), weak.clone());
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        // GPUI Kit's insert doesn't check that the box is enabled.
                        if (target.snapshot)(cx).is_none_or(|now| now.disabled) {
                            return;
                        }
                        (target.insert)(pattern, window, cx);
                        let _ = weak.update(cx, |s, _| s.focused = true);
                        if let Some(focus) = (target.focus)(cx) {
                            window.focus(&focus, cx);
                        }
                    });
                });
            });
            let entries = code_entries(entries, insert);
            cx.new(|_| FlyoutMenu::context(id, move |_| entries.clone(), on_close).unfocusable().priority(MENU_PRIORITY))
        }
        Kind::Flyout => {
            let state = now.state;
            let mac = cx.platform_info().is_mac();
            let entries: Vec<FlyoutEntry> = Command::ALL
                .iter()
                .map(|&command| {
                    let (focus, previous) = (own.clone(), previous.clone());
                    FlyoutEntry::item(command.label(), "", move |cx| run(command, focus.clone(), (!had_focus).then(|| previous.clone()), handle, cx))
                        .enabled(command.enabled(state))
                        .gesture(command.gesture(mac))
                })
                .collect();
            let first = first_enabled(state);
            let look = flyout_look(handle.window_id(), cx);
            cx.new(|_| {
                let menu = FlyoutMenu::menu_flyout(id, move |_| entries.clone(), on_close).priority(MENU_PRIORITY);
                let menu = match look {
                    Some(look) => menu.look(look),
                    None => menu,
                };
                match first {
                    Some(index) => menu.focused(index),
                    None => menu,
                }
            })
        }
    };
    let code = matches!(kind, Kind::Code(_));
    if code {
        // `_activeCodeMenu`: the window's other code menu closes.
        let window_id = handle.window_id();
        let others: Vec<(gpui::WeakEntity<Slot>, gpui::EntityId)> = ACTIVE_CODE_MENU.with_borrow_mut(|active| {
            let (same, rest): (Vec<_>, Vec<_>) = active.drain(..).partition(|(w, _, _)| *w == window_id);
            *active = rest.into_iter().filter(|(_, s, _)| s.upgrade().is_some()).collect();
            active.push((window_id, weak.clone(), view));
            same.into_iter().filter(|(_, s, _)| s.entity_id() != weak.entity_id()).map(|(_, s, v)| (s, v)).collect()
        });
        for (other, other_view) in others {
            close(&other, other_view, cx);
        }
    } else {
        // The menu takes the keyboard now, so the text box sees where the focus went and keeps its selection showing
        // while the menu has it (as `TextBox.OnLostFocus` keeps it while its flyout is open). A box without the focus
        // (a right-click doesn't give it one) shows none.
        menu.update(cx, |menu, cx| menu.take_focus(window, cx));
        let menu_focus = window.focused(cx).filter(|f| had_focus && *f != own);
        (target.keep_selection)(menu_focus, cx);
    }
    let keyboard = {
        // Below the box, its frame when it has one (a centred text area is shorter than its box), centred on the
        // input (a numeric box's frame holds its spin buttons too).
        let s = slot.read(cx);
        let anchor = s.anchor.or(match (s.bounds, s.frame) {
            (Some(input), Some(frame)) => Some(Bounds::from_corners(point(input.left(), frame.top()), point(input.right(), frame.bottom()))),
            (input, frame) => input.or(frame),
        });
        anchor.map_or_else(|| Place::At(window.mouse_position()), Place::Below)
    };
    let open = OpenMenu { place: place(origin, code, keyboard), menu, code: if code { (target.value)(cx) } else { None } };
    slot.update(cx, |s, _| s.menu = Some(open));
    cx.notify(view);
}

/// Runs an item on the text box once the click is handled (menu actions get no window), as its own key would: the box
/// takes the focus for it. A box that had the focus gets it back, as the flyout gives it back when it closes; for one
/// that didn't, it goes back to what had it (`restore`), as a C# flyout's command runs on its box without focusing it.
fn run(command: Command, focus: FocusHandle, restore: Option<Option<FocusHandle>>, handle: gpui::AnyWindowHandle, cx: &mut App) {
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, cx| {
            window.focus(&focus, cx);
            let action: Box<dyn gpui::Action> = match command {
                Command::Cut => Box::new(gpui::base::input::Cut),
                Command::Copy => Box::new(gpui::base::input::Copy),
                Command::Paste => Box::new(gpui::base::input::Paste),
            };
            // The action goes to what has the focus now, once this is done.
            window.dispatch_action(action, cx);
            match restore {
                Some(Some(previous)) => window.focus(&previous, cx),
                Some(None) => window.blur(cx),
                None => {}
            }
        });
    });
}

/// Where an open flyout is in this frame, for a menu of size `menu`: a point, and the menu's corner or edge placed on
/// it (its top left, or the middle of its top edge below a box). A code menu follows its box.
/// Where the menu goes, for a box at `frame` (its frame, else its bounds) whose text is at `text_area`, in `area`
/// ([`right_edge_aligned_top`]).
fn menu_position(place: Place, frame: Option<Bounds<Pixels>>, text_area: Option<Bounds<Pixels>>, menu: Size<Pixels>, area: Bounds<Pixels>) -> (Point<Pixels>, gpui::Anchor) {
    let target = match place {
        Place::At(at) => return (at, gpui::Anchor::TopLeft),
        // GPUI centres it on the point with the width it lays it out at, in the same frame.
        Place::Below(target) => return (keyboard_position(target, px(0.0)), gpui::Anchor::TopCenter),
        Place::RightOfBox => frame,
        Place::RightOfText => text_area.or(frame),
    };
    let Some(target) = target else { return (point(px(0.0), px(0.0)), gpui::Anchor::TopLeft) };
    // A menu taller than its area scrolls, 4px from its edges.
    let menu = size(menu.width, menu.height.min(area.size.height - px(8.0)));
    (right_edge_aligned_top(target, menu, area, px(4.0)), gpui::Anchor::TopLeft)
}

/// Where a menu goes in the area it may take ([`menu_position`]).
type PlaceMenu = Box<dyn FnOnce(Bounds<Pixels>) -> (Point<Pixels>, gpui::Anchor)>;

/// The open menu placed by `place` in the area it may take, known only as the layer it is drawn in prepaints: the
/// screen's work area where it is drawn past its window ([`crate::dismiss::beyond_window_area`]), else the window.
struct PlacedMenu {
    place: Option<PlaceMenu>,
    menu: Entity<FlyoutMenu>,
    element: Option<AnyElement>,
}

impl Element for PlacedMenu {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (gpui::LayoutId, ()) {
        (window.request_layout(crate::element::absolute_style(), [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        let area = crate::dismiss::beyond_window_area(window).unwrap_or_else(|| Bounds::new(point(px(0.0), px(0.0)), window.viewport_size()));
        let Some(place) = self.place.take() else { return };
        let (position, anchor) = place(area);
        // Flipped or pushed in where it doesn't fit, as a popup is.
        let mut element = gpui::anchored().position(position).anchor(anchor).snap_to_window_with_margin(px(4.0)).child(self.menu.clone()).into_any_element();
        element.prepaint_as_root(point(px(0.0), px(0.0)), size(AvailableSpace::MinContent, AvailableSpace::MinContent), window, cx);
        self.element = Some(element);
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        if let Some(element) = self.element.as_mut() {
            element.paint(window, cx);
        }
    }
}

/// The open flyout, over a window-wide layer ([`crate::dismiss::window_layer`]) that closes it on a press of any button
/// outside it, as the scroll bar menu draws its own. The Cut, Copy and Paste flyout is a `MenuFlyout`, whose layer takes
/// the press. A variables or code menu is a ShareX `ContextMenu`, which lets it through
/// (`OverlayDismissEventPassThrough`): a click on another box focuses it, a right-click on one opens its menu, and a
/// click on a code menu's own box closes the menu and opens it again.
fn menu_layer(place: PlaceMenu, open: &OpenMenu, slot: gpui::WeakEntity<Slot>, view: gpui::EntityId, context_menu: bool, window: &Window) -> AnyElement {
    let kind = if context_menu { crate::dismiss::Kind::ContextMenu } else { crate::dismiss::Kind::Popup };
    let menu = open.menu.clone();
    let drops_focus = !context_menu && outside_press_drops_focus(window.window_handle().window_id());
    gpui::div()
        .child(crate::dismiss::window_layer("text-box-menu-dismiss", kind, MENU_PRIORITY - 1, window.viewport_size(), move |_, cx| {
            // In a window that asked for it ([`set_flyout_look`]) a press outside the Cut, Copy and Paste flyout
            // closes it without giving the box its keyboard back (a `MenuFlyout`'s light dismiss); Escape and an
            // item do. A `ContextMenu` lets the press through, which focuses what it is on.
            if drops_focus {
                menu.read(cx).forget_focus_to_give_back();
                // The selection the flyout kept showing stays ([`Keep`]).
                let _ = slot.update(cx, |s, _| s.kept = Some(None));
            }
            close(&slot, view, cx)
        }))
        // Placed in the screen it is on, past the window where it can be.
        .child(crate::dismiss::popup(PlacedMenu { place: Some(place), menu: open.menu.clone(), element: None }).with_priority(MENU_PRIORITY))
        .into_any_element()
}

pub struct Prepaint {
    slot: Entity<Slot>,
    /// Where a press is on the box (its frame, or the input without one) and on its input, as GPUI hit-tests it:
    /// not where a menu or a scroll viewer's clip covers it.
    box_hitbox: Hitbox,
    input_hitbox: Hitbox,
    layer: Option<AnyElement>,
}

impl Element for TextBoxMenu {
    type RequestLayoutState = Entity<Slot>;
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        Some(ElementId::NamedInteger("sharex-text-box-menu".into(), self.target.entity.as_u64()))
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, Entity<Slot>) {
        let slot = window.use_state(cx, |_, _| Slot::default());
        let view = window.current_view();
        let (weak, target, kind) = (slot.downgrade(), self.target.clone(), self.kind.clone());
        let open_menu: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(move |window, cx| {
            let Some(slot) = weak.upgrade() else { return };
            open(&slot, &target, &kind, Origin::Text(window.mouse_position()), view, window, cx);
        });
        let build = self.child.take().expect("a text box is laid out once");
        let mut element = build(open_menu);
        // The text box's own layout: the wrapper adds nothing to it.
        let layout_id = element.request_layout(window, cx);
        self.element = Some(element);
        (layout_id, slot)
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, slot: &mut Entity<Slot>, window: &mut Window, cx: &mut App) -> Prepaint {
        if let Some(element) = &mut self.element {
            element.prepaint(window, cx);
        }
        // The frame laid out last, if this box is inside it, sends its presses here.
        let window_id = window.window_handle().window_id();
        let frame = OPEN_FRAME.with_borrow_mut(|open| match open {
            Some(f) if f.window == window_id && f.region.contains(&bounds.center()) => open.take(),
            _ => None,
        });
        // The part of the input that shows: a text area that runs past a clip (`text_area::clipped_wrapping`, a
        // `wrap_room`) takes no presses there, so they are the frame's, as presses in the C# padding are (#1636).
        let shown = bounds.intersect(&window.content_mask().bounds);
        let frame = frame.map(|f| {
            let (target, input) = (self.target.clone(), shown);
            let beside = Rc::new(move |e: &MouseDownEvent, cx: &App| {
                matches!(e.button, MouseButton::Left | MouseButton::Right)
                    && input.contains(&e.position)
                    && !target.text_area_in(Some(input), cx).unwrap_or(input).contains(&e.position)
                    && (target.snapshot)(cx).is_some_and(|now| !now.disabled)
            });
            *f.link.borrow_mut() = Some(Link { input: shown, beside, press: frame_press(slot.downgrade(), self.target.clone(), shown) });
            f.region
        });
        let anchor = self.anchor.as_ref().and_then(|anchor| anchor());
        slot.update(cx, |s, _| {
            s.bounds = Some(bounds);
            s.anchor = anchor;
            s.frame = frame;
            s.visible = Some(window.content_mask().bounds);
        });
        // They take nothing from the input's own hitboxes (`Normal` doesn't block what is under it).
        let box_hitbox = window.insert_hitbox(frame.unwrap_or(bounds), HitboxBehavior::Normal);
        let input_hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let view = window.current_view();
        let focused = (self.target.focus)(cx).is_some_and(|f| f.is_focused(window));
        let gained = slot.update(cx, |s, _| {
            let gained = focused && !s.focused;
            s.focused = focused;
            s.ever_focused |= focused;
            gained
        });
        let disabled = (self.target.snapshot)(cx).is_none_or(|s| s.disabled);
        // A box disabled with its menu open (its check box turned off from the keyboard) closes it: a disabled
        // control has no menu, and its commands would still write to it.
        if disabled && slot.read(cx).menu.is_some() {
            slot.update(cx, |s, _| s.menu = None);
        }
        // A menu that still has the focus is the flyout going, until the root takes the focus from it.
        let now = window.focused(cx).filter(|_| !crate::flyout::has_focus(window));
        let step = {
            let s = slot.read(cx);
            keep_step(s.kept.as_ref(), focused, s.menu.is_some(), now.as_ref().map(FocusHandle::downgrade))
        };
        // The input's state changes after this draw: a notification sent while the window draws only marks the view
        // dirty (`WindowInvalidator::invalidate_view`), so its observers, such as the selected text's colour
        // (`text_selection`), wouldn't hear of it.
        let target = self.target.clone();
        match step {
            Keep::Same => {}
            Keep::Stop => {
                // An opening flyout set its own selection focus.
                let menu_open = slot.update(cx, |s, _| {
                    s.kept = None;
                    s.menu.is_some()
                });
                if !menu_open {
                    window.defer(cx, move |_, cx| (target.keep_selection)(None, cx));
                }
            }
            Keep::Follow(weak) => {
                slot.update(cx, |s, _| s.kept = Some(Some(weak)));
                window.defer(cx, move |_, cx| (target.keep_selection)(now, cx));
            }
            Keep::Clear => {
                let ever_focused = slot.update(cx, |s, _| {
                    s.kept = None;
                    s.ever_focused
                });
                window.defer(cx, move |_, cx| {
                    (target.keep_selection)(None, cx);
                    if let Some(now) = (target.snapshot)(cx) {
                        let caret = unfocused_caret(&now.selection, ever_focused);
                        (target.select)((caret..caret, false), cx);
                    }
                });
            }
        }
        if let Kind::Code(_) = &self.kind {
            // A change of the text closes the code menu, and the box getting the focus opens it (`GotFocus`), however
            // it gets it. The menu never takes the focus, so it can't take it from the box and open again.
            let now = (self.target.value)(cx);
            if slot.read(cx).menu.as_ref().is_some_and(|m| m.code.is_some() && m.code != now) {
                slot.update(cx, |s, _| s.menu = None);
            }
            if code_menu_opens_on_focus(gained, slot.read(cx).menu.is_some(), disabled) {
                open(slot, &self.target, &self.kind, Origin::Focus, view, window, cx);
            }
        }
        let layer = slot.read(cx).menu.clone().map(|open| {
            let menu_size = open.menu.read(cx).size(cx);
            let text_area = self.target.text_area_in(slot.read(cx).bounds, cx);
            let (place, frame) = (open.place, slot.read(cx).frame.or(slot.read(cx).bounds));
            let position = move |area| menu_position(place, frame, text_area, menu_size, area);
            let context_menu = !matches!(self.kind, Kind::Flyout);
            let mut layer = menu_layer(Box::new(position), &open, slot.downgrade(), view, context_menu, window);
            layer.prepaint_as_root(point(px(0.0), px(0.0)), size(AvailableSpace::MinContent, AvailableSpace::MinContent), window, cx);
            layer
        });
        Prepaint { slot: slot.clone(), box_hitbox, input_hitbox, layer }
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut Entity<Slot>, p: &mut Prepaint, window: &mut Window, cx: &mut App) {
        // The listeners go first, on this element's dispatch node: painting a child moves the active node into it,
        // where the text box's focus path doesn't pass.
        let view = window.current_view();
        // Before the text box handles a right-press (it moves the caret there, or collapses a selection the press is
        // outside of), keep the caret and selection to put back when the flyout opens, and what has the focus: GPUI
        // Kit focuses the box on any press, Avalonia's `FocusManager` on a left one only.
        // A press while the flyout is open goes to its dismiss layer, not to the text box. Every press sets what it
        // keeps, so nothing is left from a press whose bubble phase never came.
        let (slot, target, box_hitbox, input_hitbox) = (p.slot.downgrade(), self.target.clone(), p.box_hitbox.clone(), p.input_hitbox.clone());
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture || FORWARDING.get().is_some() {
                return;
            }
            let Some(now) = (target.snapshot)(cx) else { return };
            let (on_box, on_input) = (box_hitbox.is_hovered(window), input_hitbox.is_hovered(window) && !now.disabled);
            let focus = window.focused(cx);
            let own = (target.focus)(cx).is_some_and(|f| f.is_focused(window));
            let _ = slot.update(cx, |s, _| match e.button {
                MouseButton::Left => s.left_press = on_box && !now.disabled,
                MouseButton::Right => {
                    if on_input && s.menu.is_none() {
                        s.pressed = Some(now.selection);
                    }
                    s.right_press_focus = (on_input && !own).then_some(focus);
                }
                _ => {}
            });
        });
        // After the text box handled it (bubble listeners run in the reverse order), a right press leaves the focus
        // where it was.
        let (slot, target) = (p.slot.downgrade(), self.target.clone());
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || e.button != MouseButton::Right {
                return;
            }
            let Ok(Some(before)) = slot.update(cx, |s, _| s.right_press_focus.take()) else { return };
            if (target.focus)(cx).is_some_and(|f| f.is_focused(window)) && window.focused(cx) != before {
                match before {
                    Some(focus) => window.focus(&focus, cx),
                    None => window.blur(cx),
                }
            }
        });
        let (slot, target, kind) = (p.slot.downgrade(), self.target.clone(), self.kind.clone());
        window.on_key_event(move |e: &KeyUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !opens_from_keyboard(&e.keystroke.key, &e.keystroke.modifiers, cx.platform_info().os == gpui::OperatingSystem::Windows) || !(target.focus)(cx).is_some_and(|f| f.is_focused(window)) {
                return;
            }
            // A box disabled while it has the focus keeps it, but takes no input.
            if (target.snapshot)(cx).is_none_or(|now| now.disabled) {
                return;
            }
            let Some(slot) = slot.upgrade() else { return };
            if slot.read(cx).menu.is_some() {
                return;
            }
            cx.stop_propagation();
            open(&slot, &target, &kind, Origin::Keyboard, view, window, cx);
        });
        // A press sent here from the frame is the input's alone: what is around the box saw the real one. In the
        // bubble phase this runs after the input's own listeners.
        let entity = self.target.entity;
        window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble && FORWARDING.get() == Some(entity) {
                cx.stop_propagation();
            }
        });
        // The first move of a drag from the frame takes it into the text; GPUI Kit follows the rest.
        let (slot, target) = (p.slot.downgrade(), self.target.clone());
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture || FORWARDING.get().is_some() {
                return;
            }
            let Some(slot) = slot.upgrade() else { return };
            if !slot.read(cx).frame_drag {
                return;
            }
            slot.update(cx, |s, _| s.frame_drag = false);
            if e.pressed_button != Some(MouseButton::Left) || !(target.focus)(cx).is_some_and(|f| f.is_focused(window)) {
                return;
            }
            let bounds = slot.read(cx).bounds;
            let Some(text) = target.text_area_in(bounds, cx).or(bounds) else { return };
            let visible = slot.read(cx).visible.unwrap_or(text);
            let Some((press, to)) = drag_start(text, visible, e.position, e.modifiers) else { return };
            forward(target.entity, vec![PlatformInput::MouseDown(press), PlatformInput::MouseMove(to)], window, cx);
        });
        // The release of a press in the frame outside the input, wherever it is (Avalonia's `TextBox` captures the
        // pointer on a press): a right one over the frame opens the flyout at the pointer. A code menu also opens on the
        // release of a left press that began on the box, wherever it is (`textBox.PointerReleased`).
        let (slot, target, kind) = (p.slot.downgrade(), self.target.clone(), self.kind.clone());
        window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture || FORWARDING.get().is_some() {
                return;
            }
            let Some(slot) = slot.upgrade() else { return };
            match e.button {
                MouseButton::Left => {
                    let pressed = slot.update(cx, |s, _| {
                        s.frame_drag = false;
                        std::mem::take(&mut s.left_press)
                    });
                    if let Kind::Code(_) = &kind {
                        let disabled = (target.snapshot)(cx).is_none_or(|now| now.disabled);
                        if code_menu_opens_on_release(pressed, slot.read(cx).menu.is_some(), disabled) {
                            open(&slot, &target, &kind, Origin::Focus, view, window, cx);
                        }
                    }
                }
                MouseButton::Right if slot.update(cx, |s, _| std::mem::take(&mut s.frame_menu)) => {
                    if slot.read(cx).frame.is_some_and(|f| f.contains(&e.position)) && slot.read(cx).menu.is_none() {
                        open(&slot, &target, &kind, Origin::Frame(e.position), view, window, cx);
                    }
                }
                _ => {}
            }
        });
        if let Some(element) = &mut self.element {
            element.paint(window, cx);
        }
        if let Some(layer) = &mut p.layer {
            layer.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(readonly: bool, password: bool, has_selection: bool) -> BoxState {
        BoxState { readonly, password, has_selection }
    }

    fn enabled(s: BoxState) -> [bool; 3] {
        Command::ALL.map(|c| c.enabled(s))
    }

    #[test]
    fn the_items_are_cut_copy_and_paste_with_their_gestures() {
        assert_eq!(Command::ALL.map(Command::label), ["Cut", "Copy", "Paste"]);
        assert_eq!(Command::ALL.map(|c| c.gesture(false)), ["Ctrl+X", "Ctrl+C", "Ctrl+V"]);
        assert_eq!(Command::ALL.map(|c| c.gesture(true)), ["\u{2318}X", "\u{2318}C", "\u{2318}V"]);
    }

    #[test]
    fn an_editable_box_cuts_and_copies_a_selection_and_always_pastes() {
        assert_eq!(enabled(state(false, false, true)), [true, true, true]);
        // Nothing selected: only Paste, whatever is on the clipboard.
        assert_eq!(enabled(state(false, false, false)), [false, false, true]);
    }

    #[test]
    fn a_read_only_box_only_copies() {
        assert_eq!(enabled(state(true, false, true)), [false, true, false]);
        assert_eq!(enabled(state(true, false, false)), [false, false, false]);
    }

    #[test]
    fn a_password_box_only_pastes() {
        assert_eq!(enabled(state(false, true, true)), [false, false, true]);
        assert_eq!(enabled(state(true, true, true)), [false, false, false]);
    }

    #[test]
    fn the_flyout_is_cut_copy_and_paste_with_cut_and_copy_off_while_nothing_is_selected() {
        // The editors' flyout has the same entries and states as Fluent's (122 by 94 in the C# Photo editor, with the
        // gestures shown): nothing selected, only Paste is on; a selection turns Cut and Copy on.
        let items = |s: BoxState| Command::ALL.map(|c| (c.label(), c.gesture(false), c.enabled(s)));
        assert_eq!(items(state(false, false, false)), [("Cut", "Ctrl+X", false), ("Copy", "Ctrl+C", false), ("Paste", "Ctrl+V", true)]);
        assert_eq!(items(state(false, false, true)), [("Cut", "Ctrl+X", true), ("Copy", "Ctrl+C", true), ("Paste", "Ctrl+V", true)]);
    }

    #[gpui::test]
    fn a_window_draws_its_flyout_in_the_look_it_registered(cx: &mut gpui::TestAppContext) {
        let look = |_: &App| {
            let mut look = (*any_look()).clone();
            look.item_height = 24.0;
            Rc::new(look)
        };
        let a = cx.add_window(|_, _| gpui::Empty);
        let b = cx.add_window(|_, _| gpui::Empty);
        let (first, second) = cx.update(|cx| {
            a.update(cx, |_, window, cx| set_flyout_look(window, cx, false, look)).unwrap();
            b.update(cx, |_, window, cx| set_flyout_look(window, cx, true, look)).unwrap();
            (a.window_id(), b.window_id())
        });
        let third = cx.add_window(|_, _| gpui::Empty).window_id();
        cx.update(|cx| {
            assert_eq!(flyout_look(first, cx).map(|l| l.item_height), Some(24.0));
            // A window that asked for it leaves its box unfocused after a press outside the flyout; the other doesn't.
            assert!(!outside_press_drops_focus(first));
            assert!(outside_press_drops_focus(second));
            // A window with no registration keeps Fluent's flyout and its focus give-back.
            assert!(flyout_look(third, cx).is_none());
            assert!(!outside_press_drops_focus(third));
        });
    }

    /// A password box with text draws its dots in the mask font (C#'s `●`, #698); an empty one keeps its font for the
    /// placeholder, and a box that isn't a password never gets it.
    #[gpui::test]
    fn a_password_box_with_text_draws_its_mask_in_the_mask_font(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            gpui::init(cx);
            crate::Theme::init(cx, sharex_theme::ThemeKind::Dark);
        });
        let window = cx.add_window(|_, _| gpui::Empty);
        window
            .update(cx, |_, window, cx| {
                let family = |masked: bool, text: &str, window: &mut Window, cx: &mut App| {
                    let state = cx.new(|cx| InputState::new(window, cx).masked(masked).default_value(text.to_string()));
                    let mut input = password_mask(Input::new(&state), state.read(cx));
                    input.style().text.font_family.clone()
                };
                assert_eq!(family(true, "secret", window, cx), Some(crate::fonts::PASSWORD_MASK.into()));
                assert_eq!(family(true, "", window, cx), None);
                assert_eq!(family(false, "secret", window, cx), None);
            })
            .unwrap();
    }

    /// Any look: the test only checks which window gets it.
    fn any_look() -> Rc<MenuLook> {
        let palette = sharex_theme::Palette::dark();
        let c = sharex_theme::Rgba8::rgb(0x2B2B2B);
        Rc::new(MenuLook {
            palette,
            background: c,
            border: c,
            radius: 5.0,
            padding_y: 0.0,
            font_family: "Segoe UI",
            label_font_family: None,
            text_size: 12.0,
            line_height: 1.2,
            item_height: 34.0,
            item_padding_x: 10.0,
            item_radius: 0.0,
            text: c,
            disabled: c,
            hover_accent: true,
            check: c,
            check_column: 16.0,
            check_gap: 8.0,
            check_column_when_checked: false,
            icon_column: 0.0,
            icon_size: 16.0,
            icon_gap: 0.0,
            item_margin: (6.0, 2.0),
            radio_dot: 8.0,
            min_width: 0.0,
            trailing_space: 0.0,
            gesture: c,
            gesture_size: 11.0,
            gesture_margin: 28.0,
            chevron_column: 20.0,
            chevron_center: 4.0,
            chevron_size: 12.0,
            separator: c,
            separator_margin_x: 0.0,
            separator_margin_y: 3.0,
        })
    }

    #[test]
    fn the_first_enabled_item_takes_the_focus() {
        assert_eq!(first_enabled(state(false, false, true)), Some(0));
        assert_eq!(first_enabled(state(false, false, false)), Some(2));
        assert_eq!(first_enabled(state(true, false, true)), Some(1));
        assert_eq!(first_enabled(state(true, false, false)), None);
    }

    #[test]
    fn the_menu_key_opens_it_and_shift_f10_on_windows() {
        let m = |shift, control| gpui::Modifiers { shift, control, ..Default::default() };
        for windows in [true, false] {
            assert!(opens_from_keyboard("menu", &m(false, false), windows));
            assert!(!opens_from_keyboard("f10", &m(false, false), windows));
            assert!(!opens_from_keyboard("f10", &m(true, true), windows));
            assert!(!opens_from_keyboard("menu", &m(true, false), windows));
            assert!(!opens_from_keyboard("a", &m(false, false), windows));
        }
        assert!(opens_from_keyboard("f10", &m(true, false), true));
        assert!(!opens_from_keyboard("f10", &m(true, false), false));
    }

    #[test]
    fn from_the_keyboard_it_opens_below_the_box_centred_on_it() {
        let b = Bounds::new(point(px(100.0), px(50.0)), size(px(200.0), px(32.0)));
        assert_eq!(keyboard_position(b, px(120.0)), point(px(140.0), px(82.0)));
    }

    // The C# Task settings' capture name pattern box: 430x32 at (479, 111) in a 950x720 window; its menu of five
    // categories is 168x184.
    fn name_box() -> Bounds<Pixels> {
        Bounds::new(point(px(479.0), px(111.0)), size(px(430.0), px(32.0)))
    }
    fn menu() -> Size<Pixels> {
        size(px(168.0), px(184.0))
    }

    #[test]
    fn a_code_menu_opens_right_of_its_box_level_with_its_top() {
        let screen = Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1080.0)));
        assert_eq!(right_edge_aligned_top(name_box(), menu(), screen, px(4.0)), point(px(909.0), px(111.0)));
        // Past the window, on a screen that starts left of it and above it.
        let around = Bounds::new(point(px(-300.0), px(-200.0)), size(px(1920.0), px(1080.0)));
        assert_eq!(right_edge_aligned_top(name_box(), menu(), around, px(4.0)), point(px(909.0), px(111.0)));
        // Near the screen's right edge, left of the box.
        let left = Bounds::new(point(px(-900.0), px(-200.0)), size(px(1920.0), px(1080.0)));
        assert_eq!(right_edge_aligned_top(name_box(), menu(), left, px(4.0)), point(px(311.0), px(111.0)));
    }

    #[test]
    fn without_room_on_the_right_it_opens_left_of_the_box() {
        // In the window, as near the right edge of the screen in C#: its right edge on the box's left edge.
        let window = Bounds::new(point(px(0.0), px(0.0)), size(px(950.0), px(720.0)));
        assert_eq!(right_edge_aligned_top(name_box(), menu(), window, px(4.0)), point(px(311.0), px(111.0)));
    }

    #[test]
    fn without_room_below_it_is_level_with_the_box_bottom() {
        let low = Bounds::new(point(px(479.0), px(600.0)), size(px(430.0), px(32.0)));
        let window = Bounds::new(point(px(0.0), px(0.0)), size(px(1400.0), px(720.0)));
        assert_eq!(right_edge_aligned_top(low, menu(), window, px(4.0)), point(px(909.0), px(632.0 - 184.0)));
    }

    #[test]
    fn without_room_on_either_side_it_is_pushed_in_from_the_edge() {
        let wide = Bounds::new(point(px(20.0), px(111.0)), size(px(900.0), px(32.0)));
        let window = Bounds::new(point(px(0.0), px(0.0)), size(px(950.0), px(720.0)));
        // Neither right of the box nor left of it fits: the menu slides in to 4px from the right edge.
        assert_eq!(right_edge_aligned_top(wide, menu(), window, px(4.0)).x, px(950.0 - 4.0 - 168.0));
        // A menu wider than the window keeps to the left edge.
        let huge = size(px(1000.0), px(184.0));
        assert_eq!(right_edge_aligned_top(wide, huge, window, px(4.0)).x, px(4.0));
    }

    #[test]
    fn where_each_menu_opens_from() {
        let at = point(px(10.0), px(20.0));
        let keys = Place::Below(Bounds::new(point(px(1.0), px(2.0)), size(px(30.0), px(20.0))));
        // Cut, Copy and Paste, and the variables menus: at the pointer, or below the box for the keyboard.
        assert_eq!(place(Origin::Text(at), false, keys), Place::At(at));
        assert_eq!(place(Origin::Frame(at), false, keys), Place::At(at));
        assert_eq!(place(Origin::Keyboard, false, keys), keys);
        // A code menu: right of the box for the focus and a left click or a right-click in the padding, right of the
        // text for a right-click on it, below the box for the keyboard.
        assert_eq!(place(Origin::Focus, true, keys), Place::RightOfBox);
        assert_eq!(place(Origin::Frame(at), true, keys), Place::RightOfBox);
        assert_eq!(place(Origin::Text(at), true, keys), Place::RightOfText);
        assert_eq!(place(Origin::Keyboard, true, keys), keys);
    }

    #[test]
    fn from_the_keyboard_it_is_centred_on_the_width_it_is_laid_out_at() {
        // #1330: at 125% the canvas text box's flyout measures 126 wide before its first draw and lays out at 124; it
        // is centred on the box with the width it has (box 561 to 891 in device pixels, measured).
        let b = Bounds::new(point(px(448.8), px(400.0)), size(px(264.0), px(40.0)));
        let viewport = Bounds::new(point(px(0.0), px(0.0)), size(px(1200.0), px(800.0)));
        // GPUI centres it on the box's bottom centre with the width it lays it out at, whatever it was measured at.
        for width in [126.0, 124.0] {
            let (p, anchor) = menu_position(Place::Below(b), None, None, size(px(width), px(94.0)), viewport);
            assert_eq!((p, anchor), (point(b.center().x, b.bottom()), gpui::Anchor::TopCenter));
        }
    }

    #[test]
    fn a_code_menu_opens_when_its_box_gets_the_focus() {
        assert!(code_menu_opens_on_focus(true, false, false));
        // Keeping the focus, or getting it back while the menu is open (an entry inserted from it), opens nothing.
        assert!(!code_menu_opens_on_focus(false, false, false));
        assert!(!code_menu_opens_on_focus(true, true, false));
        assert!(!code_menu_opens_on_focus(true, false, true));
    }

    #[test]
    fn a_code_menu_opens_on_the_release_of_a_press_on_its_box() {
        // Over the box or not: a drag that began in the box ends with the pointer captured by it.
        assert!(code_menu_opens_on_release(true, false, false));
        // A press elsewhere (another box, a menu over this one) released over the box is that control's.
        assert!(!code_menu_opens_on_release(false, false, false));
        // Open already (the release of the press that focused the box), or disabled.
        assert!(!code_menu_opens_on_release(true, true, false));
        assert!(!code_menu_opens_on_release(true, false, true));
    }

    #[test]
    fn a_box_without_the_focus_has_its_caret_where_its_selection_started() {
        // `ClearSelection` on `LostFocus`: the anchor, which is the end of a selection made backwards.
        assert_eq!(unfocused_caret(&(2..5, false), true), 2);
        assert_eq!(unfocused_caret(&(2..5, true), true), 5);
        assert_eq!(unfocused_caret(&(4..4, false), true), 4);
        // A box that never had the focus has its caret at the start, whatever GPUI Kit placed.
        assert_eq!(unfocused_caret(&(7..7, false), false), 0);
        // So Cut and Copy are disabled on it and Paste isn't.
        let s = BoxState { readonly: false, password: false, has_selection: false };
        assert_eq!(enabled(s), [false, false, true]);
    }

    #[test]
    fn a_light_dismissed_flyout_leaves_the_selection_showing_until_the_box_has_the_focus() {
        // A box whose flyout wasn't light-dismissed keeps nothing.
        assert_eq!(keep_step::<u8>(None, false, false, Some(1)), Keep::Same);
        // Just dismissed: once the window's root has the focus the flyout had, the selection shows through it, also
        // while keys go there.
        assert_eq!(keep_step::<u8>(Some(&None), false, false, None), Keep::Same);
        assert_eq!(keep_step(Some(&None), false, false, Some(1)), Keep::Follow(1));
        assert_eq!(keep_step(Some(&Some(1)), false, false, Some(1)), Keep::Same);
        // The focus moves on (the canvas menu opens): cleared, as `OnLostFocus` clears it.
        assert_eq!(keep_step(Some(&Some(1)), false, false, Some(2)), Keep::Clear);
        assert_eq!(keep_step(Some(&Some(1)), false, false, None), Keep::Clear);
        // The box has the focus again, or its flyout opened: it shows its selection itself from now on.
        assert_eq!(keep_step(Some(&Some(2)), true, false, Some(3)), Keep::Stop);
        assert_eq!(keep_step(Some(&Some(2)), false, true, Some(4)), Keep::Stop);
        assert_eq!(keep_step::<u8>(Some(&None), true, false, None), Keep::Stop);
    }

    // A `TextBox.form-control` at (100, 50), 200x40 with its 1px border: the single-line text area is 8 in from the
    // inside of the border and 18 tall in the middle.
    fn text() -> Bounds<Pixels> {
        Bounds::new(point(px(109.0), px(61.0)), size(px(182.0), px(18.0)))
    }

    #[test]
    fn a_point_left_or_right_of_the_text_is_that_end_of_its_line() {
        // In the left padding, level with the text: its first character.
        assert_eq!(point_in_text(text(), point(px(103.0), px(70.0))), point(px(109.0), px(70.0)));
        // In the right padding: its end, inside the text area's hitbox.
        assert_eq!(point_in_text(text(), point(px(296.0), px(70.0))), point(px(290.5), px(70.0)));
        assert!(text().contains(&point_in_text(text(), point(px(296.0), px(70.0)))));
    }

    #[test]
    fn a_point_above_or_below_the_text_keeps_its_x() {
        // Above the line, as `TextLayout.HitTestPoint` takes the first line and the character nearest the x.
        assert_eq!(point_in_text(text(), point(px(150.0), px(52.0))), point(px(150.0), px(61.0)));
        // Below it, the last line.
        assert_eq!(point_in_text(text(), point(px(150.0), px(88.0))), point(px(150.0), px(78.5)));
        // In a corner, the nearest corner of the text.
        assert_eq!(point_in_text(text(), point(px(101.0), px(51.0))), point(px(109.0), px(61.0)));
    }

    #[test]
    fn a_drag_from_the_frame_selects_from_the_caret_to_the_nearest_point_of_the_text() {
        let held = gpui::Modifiers { control: true, ..Default::default() };
        let window = Bounds::new(point(px(0.0), px(0.0)), size(px(800.0), px(600.0)));
        let (press, to) = drag_start(text(), window, point(px(320.0), px(95.0)), held).unwrap();
        // Shift extends the selection from the caret instead of placing it; one click, so no word or line selection;
        // at the text's top left, clear of a scroll bar at its right or bottom edge.
        assert!(press.modifiers.shift && !press.modifiers.alt && !press.modifiers.control);
        assert_eq!((press.button, press.click_count, press.position), (MouseButton::Left, 1, point(px(109.0), px(61.0))));
        // Out of the left padding, then down and right past the box: held inside the text, as `OnPointerMoved`
        // clamps the point to the presenter, with the modifiers really held.
        assert_eq!((to.position, to.pressed_button, to.modifiers), (point(px(290.5), px(78.5)), Some(MouseButton::Left), held));
    }

    #[test]
    fn a_drag_from_a_box_partly_scrolled_out_of_view_starts_where_its_text_shows() {
        // A multi-line box whose top 40px are above its scroll viewer's clip, which starts at y=100.
        let text = Bounds::new(point(px(109.0), px(60.0)), size(px(182.0), px(200.0)));
        let viewer = Bounds::new(point(px(0.0), px(100.0)), size(px(800.0), px(400.0)));
        let (press, to) = drag_start(text, viewer, point(px(103.0), px(150.0)), gpui::Modifiers::default()).unwrap();
        assert_eq!(press.position, point(px(109.0), px(100.0)));
        assert!(viewer.contains(&press.position) && text.contains(&press.position));
        assert_eq!(to.position, point(px(109.0), px(150.0)));
        // Scrolled right out of view: no drag.
        let gone = Bounds::new(point(px(0.0), px(300.0)), size(px(800.0), px(100.0)));
        assert!(drag_start(text, gone, point(px(103.0), px(150.0)), gpui::Modifiers::default()).is_none());
    }

    #[test]
    fn a_point_on_the_text_stays_where_it_is() {
        let at = point(px(200.0), px(65.0));
        assert_eq!(point_in_text(text(), at), at);
    }

    #[test]
    fn an_empty_text_area_takes_every_point_to_its_origin() {
        let empty = Bounds::new(point(px(10.0), px(10.0)), size(px(0.0), px(0.0)));
        assert_eq!(point_in_text(empty, point(px(40.0), px(2.0))), point(px(10.0), px(10.0)));
    }

    /// Only a single-line input with its text on the left gets room past its slot (#1389): GPUI Kit keeps its caret
    /// margin for that one only.
    #[test]
    fn only_a_single_line_input_with_left_text_gets_caret_room() {
        use gpui::TextAlign::{Center, Left, Right};
        assert_eq!(caret_room(false, None, false, false), 9.0);
        assert_eq!(caret_room(false, Some(Left), false, false), 9.0);
        assert_eq!(caret_room(false, Some(Left), true, false), 9.0);
        // Unset, the text starts on the right in a right-to-left layout.
        assert_eq!(caret_room(false, None, true, false), 0.0);
        assert_eq!(caret_room(false, Some(Right), false, false), 0.0);
        assert_eq!(caret_room(false, Some(Center), false, false), 0.0);
        assert_eq!(caret_room(true, None, false, false), 0.0);
        // An input shorter than its line, or padded on the right, keeps the kit's own clip.
        assert_eq!(caret_room(false, None, false, true), 0.0);
    }

    /// The text area of an input with room runs past its slot; what shows, and takes presses as text, is the part
    /// inside the slot.
    #[test]
    fn the_visible_text_area_stops_at_the_slot() {
        let slot = Bounds::new(point(px(100.0), px(50.0)), size(px(12.0), px(20.0)));
        let text = Bounds::new(point(px(100.0), px(50.0)), size(px(21.0), px(20.0)));
        assert_eq!(visible_text_area(Some(text), Some(slot)), Some(slot));
        // Without room, or before the box is laid out, it is the input's own.
        assert_eq!(visible_text_area(Some(slot), Some(slot)), Some(slot));
        assert_eq!(visible_text_area(Some(text), None), Some(text));
        assert_eq!(visible_text_area(None, Some(slot)), None);
    }

    #[test]
    fn the_frame_is_the_text_box_border_included() {
        // Laid out inside a 1px border.
        let inner = Bounds::new(point(px(101.0), px(51.0)), size(px(198.0), px(38.0)));
        assert_eq!(frame_region(inner, px(1.0), px(0.0)), Bounds::new(point(px(100.0), px(50.0)), size(px(200.0), px(40.0))));
    }

    #[test]
    fn an_editable_combo_leaves_its_drop_down_column_out() {
        // `ColumnDefinitions="*,32"` over the whole combo, border included.
        let inner = Bounds::new(point(px(101.0), px(51.0)), size(px(198.0), px(38.0)));
        assert_eq!(frame_region(inner, px(1.0), px(32.0)), Bounds::new(point(px(100.0), px(50.0)), size(px(168.0), px(40.0))));
        // Never negative.
        assert_eq!(frame_region(Bounds::new(inner.origin, size(px(10.0), px(38.0))), px(1.0), px(32.0)).size.width, px(0.0));
    }
}
