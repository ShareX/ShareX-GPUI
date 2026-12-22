//! ShareX's own message box (`ShareX.Avalonia/Controls/MessageBox.axaml`, `MessageBoxWindow`): every
//! `MessageBox.Show` of the app goes through it rather than GPUI's `window.prompt`, which on Windows is the system's task
//! dialog and elsewhere GPUI's own prompt. It also has the optional check box under the message ("Don't remind me
//! again", `MessageBox.Show(text, caption, buttons, checkBoxText, out bool)`), and works before any other window is open
//! (the personal folder errors at startup).
//!
//! As in the reference:
//!
//! - A 480 wide window that sizes to its content (`SizeToContent="Height"`) and can't be resized; the message (and the
//!   icon, when there is one) above a toolbar-colored footer with the check box on the left and the buttons on the
//!   right, in `GetButtonDefinitions`'s order, with the default button in the accent color.
//! - It opens as the modal dialog of its owner (`ShowDialog(owner)`), centred on it: Windows disables the owner while
//!   it is open, as Avalonia does, and elsewhere the owner ignores input itself (see [`blocks`] and
//!   [`owner_blocker`]). Without an owner it is centred on the screen and, on Windows, macOS and X11, on top of everything. [`show_over_active`]
//!   takes the active window as the owner, as `MessageBox.Show` without one does (`FindOwner`). On Windows no box has a
//!   taskbar button (`ShowInTaskbar="False"`) and one without an owner is on top: it belongs to a hidden window, as in
//!   Avalonia. On X11 it is off the taskbar and, without an owner, on top too, as Avalonia's X11 backend asks
//!   (`_NET_WM_STATE_SKIP_TASKBAR`, `_ABOVE`, #1658), keeping its title bar. On macOS and Wayland the box is a normal
//!   window with a taskbar button (the Dock on macOS); it is on top on macOS, and not on Wayland (D048).
//! - The default button has the focus (without the focus adorner, as a focus set from code has none) and Enter presses
//!   it; Escape and the window's close button answer the cancel result (`GetCancelResult`) and do nothing when the
//!   buttons have none (Yes/No, Abort/Retry/Ignore). Alt plus the first letter or digit of a button or of the check
//!   box presses it (`WithAccessKey`); the letters are underlined once Alt has been pressed, until the next click.
//! - `on_closed` runs once, however the box goes, or at once when it can't open, so whatever waits on it goes on.

use crate::border::ScaledBorder;
use crate::fonts::TextFont as _;
use crate::native;
use crate::scroll_bar::ScrollBarExt;
use crate::size_to_content::{fit_window, measure, Fit, Placement};
use crate::{hsla, icon, Theme};
use gpui::{
    div, px, AnyElement, AnyWindowHandle, App, AppContext, Bounds, Context, FocusHandle,
    FontWeight, Global, HighlightStyle, InteractiveElement, IntoElement, KeyDownEvent, ModifiersChangedEvent,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, StyledText, TitlebarOptions,
    UnderlineStyle, WeakEntity, Window, WindowBounds, WindowOptions,
};
use sharex_icons::app as i;
use sharex_l10n::{ui as a, tr, Key};
use sharex_theme::Rgba8;
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

/// `DialogResult`: the button that closed the box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogResult {
    None,
    Ok,
    Cancel,
    Abort,
    Retry,
    Ignore,
    Yes,
    No,
    TryAgain,
    Continue,
}

/// `MessageBoxButtons`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Buttons {
    #[default]
    Ok,
    OkCancel,
    AbortRetryIgnore,
    YesNoCancel,
    YesNo,
    RetryCancel,
    CancelTryContinue,
}

impl Buttons {
    /// `GetButtonDefinitions`: the buttons from left to right, with their text.
    pub fn definitions(self) -> &'static [(DialogResult, Key)] {
        use DialogResult as R;
        match self {
            Buttons::Ok => &[(R::Ok, a::MessageBox_OK)],
            Buttons::OkCancel => &[(R::Ok, a::MessageBox_OK), (R::Cancel, a::MessageBox_Cancel)],
            Buttons::AbortRetryIgnore => &[(R::Abort, a::MessageBox_Abort), (R::Retry, a::MessageBox_Retry), (R::Ignore, a::MessageBox_Ignore)],
            Buttons::YesNoCancel => &[(R::Yes, a::MessageBox_Yes), (R::No, a::MessageBox_No), (R::Cancel, a::MessageBox_Cancel)],
            Buttons::YesNo => &[(R::Yes, a::MessageBox_Yes), (R::No, a::MessageBox_No)],
            Buttons::RetryCancel => &[(R::Retry, a::MessageBox_Retry), (R::Cancel, a::MessageBox_Cancel)],
            Buttons::CancelTryContinue => &[(R::Cancel, a::MessageBox_Cancel), (R::TryAgain, a::MessageBox_Try_again), (R::Continue, a::MessageBox_Continue)],
        }
    }

    /// `GetCancelResult`: what Escape and closing the window answer. `None` when they do nothing.
    pub fn cancel_result(self) -> DialogResult {
        match self {
            Buttons::Ok => DialogResult::Ok,
            Buttons::OkCancel | Buttons::YesNoCancel | Buttons::RetryCancel | Buttons::CancelTryContinue => DialogResult::Cancel,
            Buttons::YesNo | Buttons::AbortRetryIgnore => DialogResult::None,
        }
    }
}

/// `MessageBoxIcon`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Icon {
    #[default]
    None,
    Error,
    Question,
    Warning,
    Information,
}

impl Icon {
    /// `ConfigureIcon`: the icon and its color (the accent icon color when `None`), or nothing.
    fn look(self) -> Option<(&'static str, Option<Rgba8>)> {
        match self {
            Icon::None => None,
            Icon::Error => Some((i::CIRCLE_X, Some(Rgba8::rgb(0xEF4444)))),
            Icon::Question => Some((i::HELP, None)),
            Icon::Warning => Some((i::WARNING, Some(Rgba8::rgb(0xF59E0B)))),
            Icon::Information => Some((i::INFO, None)),
        }
    }
}

/// What a message box shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MessageBox {
    pub text: String,
    pub caption: String,
    pub buttons: Buttons,
    pub icon: Icon,
    /// `MessageBoxDefaultButton`: 0 for `Button1`. Past the last button it is the last one.
    pub default_button: usize,
    /// The check box under the message (`checkBoxText`). None or empty shows no check box.
    pub check_box: Option<String>,
}

impl MessageBox {
    pub fn new(text: impl Into<String>, caption: impl Into<String>, buttons: Buttons) -> Self {
        Self { text: text.into(), caption: caption.into(), buttons, ..Default::default() }
    }

    /// `Exception.ShowError`: the error's text in an OK box with the error icon, captioned "ShareX - Error".
    pub fn error(text: impl Into<String>) -> Self {
        Self::new(text, format!("ShareX - {}", tr(sharex_l10n::helpers::Error)), Buttons::Ok).icon(Icon::Error)
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = icon;
        self
    }

    pub fn default_button(mut self, index: usize) -> Self {
        self.default_button = index;
        self
    }

    pub fn check_box(mut self, text: impl Into<String>) -> Self {
        self.check_box = Some(text.into());
        self
    }

    /// The check box's text, when it has one.
    fn check_box_text(&self) -> Option<&str> {
        self.check_box.as_deref().filter(|t| !t.is_empty())
    }

    /// The index of the default button (`Math.Min((int)defaultButton, buttonDefinitions.Length - 1)`).
    pub fn default_index(&self) -> usize {
        self.default_button.min(self.buttons.definitions().len() - 1)
    }

    /// What a key does in the box: Enter presses the default button (`IsDefault`), Escape answers the cancel result
    /// when there is one (`IsCancel`), and Alt with the access key of the check box or a button presses it. The check
    /// box comes first in the window, so it wins a letter it shares with a button. With Ctrl (Cmd) a key does nothing.
    pub fn key_action(&self, key: &str, alt: bool, ctrl: bool) -> Option<KeyAction> {
        if ctrl {
            return None;
        }
        match key {
            "enter" if !alt => Some(KeyAction::Answer(self.buttons.definitions()[self.default_index()].0)),
            "escape" if !alt => close_answer(self.buttons).map(KeyAction::Answer),
            _ if alt => {
                let mut chars = key.chars();
                let (Some(c), None) = (chars.next(), chars.next()) else { return None };
                let matches = |text: &str| access_key(text).is_some_and(|r| text[r].chars().flat_map(char::to_lowercase).eq(c.to_lowercase()));
                if self.check_box_text().is_some_and(matches) {
                    return Some(KeyAction::Toggle);
                }
                self.buttons.definitions().iter().find(|(_, label)| matches(tr(*label))).map(|(result, _)| KeyAction::Answer(*result))
            }
            _ => None,
        }
    }
}

/// What a key press does in the box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    /// Presses the button with this result.
    Answer(DialogResult),
    /// Ticks or clears the check box.
    Toggle,
}

/// `WithAccessKey`: the first letter or digit, which Alt plus that key presses.
pub fn access_key(text: &str) -> Option<Range<usize>> {
    text.char_indices().find(|(_, c)| c.is_alphanumeric()).map(|(i, c)| i..i + c.len_utf8())
}

/// What closing the box with its close button (or Alt+F4) answers, or `None` when it stays open (`OnClosing`).
pub fn close_answer(buttons: Buttons) -> Option<DialogResult> {
    let cancel = buttons.cancel_result();
    (cancel != DialogResult::None).then_some(cancel)
}

/// An open box, by the window it belongs to.
struct OpenBox {
    owner: Option<AnyWindowHandle>,
    window: AnyWindowHandle,
    view: WeakEntity<MessageBoxView>,
    /// The system disabled the owner (Windows), so it takes no input without the app's help.
    owner_disabled: bool,
}

#[derive(Default)]
struct OpenBoxes(Vec<OpenBox>);
impl Global for OpenBoxes {}

/// The open boxes that still wait for an answer.
fn open_boxes(cx: &App) -> impl Iterator<Item = &OpenBox> {
    cx.try_global::<OpenBoxes>().into_iter().flat_map(|b| b.0.iter()).filter(|b| b.view.upgrade().is_some_and(|v| v.read(cx).on_closed.is_some()))
}

/// Whether a box is open over `owner`, which then takes no keys (`ShowDialog` disables its owner).
pub fn blocks(owner: AnyWindowHandle, cx: &App) -> bool {
    open_boxes(cx).any(|b| b.owner == Some(owner))
}

/// Over a window with a box open, where the system did not disable it: a layer that takes every click (and drop),
/// and brings the box to the front instead, as a click on a disabled owner does on Windows.
pub fn owner_blocker(owner: AnyWindowHandle, cx: &App) -> Option<AnyElement> {
    let window = open_boxes(cx).find(|b| b.owner == Some(owner) && !b.owner_disabled)?.window;
    Some(
        div()
            .id("message-box-owner-blocker")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| {
                cx.stop_propagation();
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, w, _| w.activate_window());
                });
            })
            .into_any_element(),
    )
}

type OnClosed = Box<dyn FnOnce(DialogResult, bool, &mut App)>;

/// What `FileHelpers.OpenFile` and `OpenFolderWithFile` show for a file that is gone: "File does not exist:" and the
/// path, an information box captioned "ShareX".
pub fn file_not_exist_box(path: &std::path::Path) -> MessageBox {
    let text = format!("{}
{}", sharex_l10n::tr(sharex_l10n::helpers::Helpers_OpenFile_File_not_exist_), path.display());
    MessageBox::new(text, "ShareX", Buttons::Ok).icon(Icon::Information)
}

/// `FileHelpers.OpenFile` and `OpenFolderWithFile`: runs `open` with `path` when the file exists, else says it does
/// not. Returns whether it opened.
pub fn with_existing_file(path: &std::path::Path, open: impl FnOnce(&std::path::Path), cx: &mut App) -> bool {
    if path.is_file() {
        open(path);
        true
    } else {
        show(file_not_exist_box(path), None, |_, _, _| {}, cx);
        false
    }
}

/// `MessageBox.Show(text, caption, MessageBoxButtons.OK, MessageBoxIcon.Error)` with no owner window: centred on the
/// screen and on top (on Windows, macOS and X11). `on_closed` runs once when the box closes, however it closes, or at once when it can't open, so
/// whatever waits on it (the rest of the startup) always goes on.
pub fn show_error(text: String, caption: String, on_closed: impl FnOnce(&mut App) + 'static, cx: &mut App) {
    show(MessageBox::new(text, caption, Buttons::Ok).icon(Icon::Error), None, move |_, _, cx| on_closed(cx), cx);
}

/// `MessageBox.Show` without an owner: the owner is the active window (`FindOwner`: the last active, visible window
/// that is not a message box), or there is none and the box is centred on the screen and, on Windows, macOS and X11, on top. For code that runs
/// outside any window (a job, a setting's setter); a window's own code passes itself to [`show`].
pub fn show_over_active(mb: MessageBox, on_closed: impl FnOnce(DialogResult, bool, &mut App) + 'static, cx: &mut App) {
    let owner = cx.active_window().filter(|w| !open_boxes(cx).any(|b| b.window == *w));
    show_over(owner, mb, on_closed, cx);
}

/// [`show`] over the window `owner`, or without an owner when there is none or it has closed. It opens after the
/// current update, so that a caller inside the owner's own update (a button's click) still gets it as the owner.
pub fn show_over(owner: Option<AnyWindowHandle>, mb: MessageBox, on_closed: impl FnOnce(DialogResult, bool, &mut App) + 'static, cx: &mut App) {
    cx.defer(move |cx| {
        let pending = Rc::new(RefCell::new(Some((mb, Box::new(on_closed) as OnClosed))));
        if let Some(owner) = owner {
            let for_owner = pending.clone();
            let _ = owner.update(cx, |_, window, cx| {
                if let Some((mb, on_closed)) = for_owner.borrow_mut().take() {
                    show(mb, Some(window), on_closed, cx);
                }
            });
        }
        let left = pending.borrow_mut().take();
        if let Some((mb, on_closed)) = left {
            show(mb, None, on_closed, cx);
        }
    });
}

/// `MessageBox.Show`: opens the box over `owner` as its modal dialog, or centred on the screen and, on Windows, macOS and X11, on top of
/// everything without one. `on_closed` gets the answer and whether the check box was ticked, after the box closed
/// (`DialogResult::None` when it went without an answer or could not open).
pub fn show(mb: MessageBox, owner: Option<&mut Window>, on_closed: impl FnOnce(DialogResult, bool, &mut App) + 'static, cx: &mut App) {
    let owner = owner.map(|w| Owner {
        handle: w.window_handle(),
        platform: native::owner(w),
        native: native::native_handle(w),
        rect: native::owner_rect(w),
        display: w.display(cx).map(|d| d.id()),
    });
    let display = owner.as_ref().and_then(|o| o.display);
    // `Width="480"`; the height follows the content once it is laid out.
    let bounds = crate::window_place::centered_on_owner(owner.as_ref().and_then(|o| o.rect), display, gpui::size(px(480.0), px(160.0)), cx);
    let caption = SharedString::from(mb.caption.clone());
    let options = window_options(bounds, display, caption.clone());
    let owner_info = owner.as_ref().map(|o| (o.handle, o.platform, o.rect));
    let pending: Rc<RefCell<Option<OnClosed>>> = Rc::new(RefCell::new(Some(Box::new(on_closed))));
    let for_window = pending.clone();
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&caption);
        // The owner first, then `ShowInTaskbar="False"` (Windows and X11), which the taskbar reads while the window is
        // hidden. Without an owner Windows lists a window on the taskbar, so a hidden one owns it (Avalonia's
        // `OffscreenParentWindow`).
        match owner_info {
            Some((_, Some(platform), _)) => native::set_owner(window, platform),
            Some(_) => {}
            None => {
                if let Some(hidden) = native::hidden_owner() {
                    native::set_owner(window, hidden);
                }
            }
        }
        native::hide_from_taskbar(window);
        // `WindowStartupLocation.CenterScreen` and `Topmost` (on top on Windows, macOS and X11, not on Wayland, D048), so nothing hides it (startup waits on it).
        // Activated, also where the C# box opens without the foreground (D227): GPUI shows the window before its owner and
        // `Topmost` are set, so a box left inactive opened behind the active window, with no taskbar button to find it by.
        if owner_info.is_none() {
            native::set_topmost(window, true);
            window.activate_window();
        }
        let on_closed = for_window.borrow_mut().take();
        let view = cx.new(|cx| MessageBoxView::new(mb, owner_info.map(|(h, _, r)| (h, r)), on_closed, cx));
        let focus = view.read(cx).buttons[view.read(cx).mb.default_index()].clone();
        window.focus(&focus, cx);
        let weak = view.downgrade();
        window.on_window_should_close(cx, move |_, cx| weak.update(cx, |v, cx| v.closing(cx)).unwrap_or(true));
        view
    });
    crate::when_open(opened, cx, move |opened, cx| {
        let handle = match opened {
            Ok(handle) => handle,
            Err(e) => {
                log::error!("opening the message box failed: {e:#}");
                if let Some(on_closed) = pending.borrow_mut().take() {
                    on_closed(DialogResult::None, false, cx);
                }
                return;
            }
        };
        // `ShowDialog(owner)`: the owner takes no input until the box closes.
        let owner_disabled = owner.as_ref().is_some_and(|o| native::set_window_enabled(o.native, false));
        let Ok(view) = handle.update(cx, |view, _, cx| {
            if owner_disabled {
                view.disabled_owner = owner.as_ref().map(|o| o.native);
            }
            cx.entity().downgrade()
        }) else {
            // Answered before this ran, by a key typed while the box was opening: the owner takes input again.
            if owner_disabled && let Some(owner) = &owner {
                native::set_window_enabled(owner.native, true);
            }
            return;
        };
        let entry = OpenBox { owner: owner.map(|o| o.handle), window: handle.into(), view, owner_disabled };
        let boxes = &mut cx.default_global::<OpenBoxes>().0;
        boxes.retain(|b| b.view.upgrade().is_some());
        boxes.push(entry);
    });
}

/// The box's window. Always a normal window with a title bar, on every platform (D048): GPUI has no window kind that is
/// on top and off the taskbar without losing the title bar (`PopUp`) or needing a parent (`Dialog`, `Floating`), so
/// Windows and X11 get both through [`native`], macOS the floating level alone, and Wayland, which has no request for
/// either, neither. The taskbar button stays the way back to a startup box there when no other window is open.
fn window_options(bounds: Bounds<gpui::Pixels>, display: Option<gpui::DisplayId>, caption: SharedString) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id: display,
        titlebar: Some(TitlebarOptions { title: Some(caption), appears_transparent: false, traffic_light_position: None }),
        // `CanResize="False"`: no resize border and no maximize button; the minimize button stays.
        is_resizable: false,
        app_id: Some("ShareX".into()),
        ..Default::default()
    }
}

/// The window a box belongs to.
struct Owner {
    handle: AnyWindowHandle,
    platform: Option<native::Owner>,
    native: isize,
    rect: Option<(i32, i32, i32, i32)>,
    display: Option<gpui::DisplayId>,
}

pub struct MessageBoxView {
    mb: MessageBox,
    checked: bool,
    /// The buttons' focus, left to right.
    buttons: Vec<FocusHandle>,
    /// Until the box is answered.
    on_closed: Option<OnClosed>,
    owner: Option<AnyWindowHandle>,
    owner_rect: Option<(i32, i32, i32, i32)>,
    /// The owner's native handle while the system keeps it disabled for this box.
    disabled_owner: Option<isize>,
    /// The access keys are underlined (after Alt was pressed, until the next click).
    show_access_keys: bool,
    fit: Rc<RefCell<Fit>>,
    height: Rc<Cell<f32>>,
}

impl MessageBoxView {
    fn new(mb: MessageBox, owner: Option<(AnyWindowHandle, Option<(i32, i32, i32, i32)>)>, on_closed: Option<OnClosed>, cx: &mut Context<Self>) -> Self {
        // The view goes with its window. Gone without an answer (ShareX quits): the owner takes input again, and
        // what waits on the box still runs, after the window is gone.
        cx.on_release(|view, cx| {
            view.release_owner();
            if let Some(on_closed) = view.on_closed.take() {
                let checked = view.checked;
                cx.defer(move |cx| on_closed(DialogResult::None, checked, cx));
            }
        })
        .detach();
        // Tab stops, as the elements' own handles are: an explicit handle keeps its own flag.
        let buttons = mb.buttons.definitions().iter().map(|_| cx.focus_handle().tab_stop(true)).collect();
        Self {
            mb,
            checked: false,
            buttons,
            on_closed,
            owner: owner.map(|(h, _)| h),
            owner_rect: owner.and_then(|(_, r)| r),
            disabled_owner: None,
            show_access_keys: false,
            fit: Rc::default(),
            height: Rc::default(),
        }
    }

    /// Lets the owner take input again: before the box goes, so that Windows gives the owner the focus back.
    fn release_owner(&mut self) {
        if let Some(native) = self.disabled_owner.take() {
            native::set_window_enabled(native, true);
        }
    }

    /// Records the answer, frees the owner and runs `on_closed` after this event. False when already answered.
    fn answer(&mut self, result: DialogResult, cx: &mut Context<Self>) -> bool {
        let Some(on_closed) = self.on_closed.take() else { return false };
        let natively = self.disabled_owner.is_some();
        self.release_owner();
        let checked = self.checked;
        let owner = self.owner;
        cx.defer(move |cx| {
            // Where the system did not disable the owner, it does not hand it the focus back either.
            if !natively {
                if let Some(owner) = owner {
                    let _ = owner.update(cx, |_, w, _| w.activate_window());
                }
            }
            on_closed(result, checked, cx);
        });
        true
    }

    /// A button: answers and closes the box.
    fn press(&mut self, result: DialogResult, window: &mut Window, cx: &mut Context<Self>) {
        if self.answer(result, cx) {
            window.remove_window();
        }
    }

    /// The window's close button or Alt+F4 (`OnClosing`): closes with the cancel result, or not at all.
    fn closing(&mut self, cx: &mut Context<Self>) -> bool {
        if self.on_closed.is_none() {
            return true;
        }
        match close_answer(self.mb.buttons) {
            Some(result) => self.answer(result, cx),
            None => false,
        }
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        self.checked = !self.checked;
        cx.notify();
    }

    fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = &e.keystroke.modifiers;
        let Some(action) = self.mb.key_action(&e.keystroke.key, m.alt, m.control || m.platform) else { return };
        cx.stop_propagation();
        match action {
            KeyAction::Answer(result) => self.press(result, window, cx),
            KeyAction::Toggle => self.toggle(cx),
        }
    }

    /// An `AccessText`: the label, with its access key underlined while access keys show.
    fn access_text(&self, text: &str) -> AnyElement {
        match access_key(text).filter(|_| self.show_access_keys) {
            Some(range) => StyledText::new(text.to_string())
                .with_highlights([(range, HighlightStyle { underline: Some(UnderlineStyle { thickness: px(1.0), color: None, wavy: false }), ..Default::default() })])
                .into_any_element(),
            None => text.to_string().into_any_element(),
        }
    }
}

impl Render for MessageBoxView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let lh = theme.line_height;
        let height = self.height.clone();
        let fit = self.fit.clone();
        let placement = if self.owner.is_some() { Placement::CenterOwner(self.owner_rect) } else { Placement::CenterScreen };
        // Margins, paddings and spacings rounded to device pixels as Avalonia rounds them (22px at 125% is 28, not 27).
        let scale = window.scale_factor();
        let r = |v: f32| px(crate::layout_round::round(v, scale));

        // The message: `Margin="22,22,22,20"`, the 48px icon square (radius 8, `Background.Panel`, a 24px icon) in an
        // `Auto` column 16px before the text, which keeps the spacing when the icon is hidden. The 14px text is
        // centred on the icon. `MaxHeight="420"`, then it scrolls.
        let icon_square = self.mb.icon.look().map(|(key, color)| {
            div().size(px(48.0)).flex_none().rounded(px(8.0)).bg(hsla(p.background_panel)).flex().items_center().justify_center().child(icon(key, 24.0, color.unwrap_or(p.accent_icon)))
        });
        let message = div().id("message-box-scroll").max_h(px(420.0)).overflow_y_scroll().child(
            div()
                .pl(r(22.0))
                .pr(r(22.0))
                .pt(r(22.0))
                .pb(r(20.0))
                .flex()
                .gap(r(16.0))
                .child(div().flex_none().children(icon_square))
                .child(
                    // A `SelectableTextBlock` ([`crate::selectable_text`]): a tab stop (after the buttons, before the
                    // check box) with Fluent's focus adorner over its bounds, a `Text` node for screen readers as the
                    // C# `MessageText` is, and the text can be selected and copied. Enter there still presses the
                    // default button. Its lines are the font's own line height apart (no `LineHeight`), unrounded:
                    // 18.62px for Segoe UI, not 19.
                    crate::selectable_text::selectable_text_exact_lines("message-box-text", self.mb.text.clone(), window, cx)
                        .text_size(px(14.0))
                        .line_height(px(14.0 * lh))
                        .flex_1()
                        .min_w_0()
                        .self_center()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(hsla(p.text)),
                ),
        );
        let scroll = crate::focus::keyed_scroll("message-box", window, cx);
        let message = message.track_scroll(&scroll).vertical_scroll_bar(&scroll, cx);

        // The footer: `Background.Toolbar` with a 1px top border, padding 14,12; the check box (8px in) on the left
        // and the buttons (MinWidth 88, Height 36, 8 apart) on the right.
        let entity = cx.entity().downgrade();
        let check = self.mb.check_box_text().map(|text| {
            let entity = entity.clone();
            let check = crate::form::check_box_with("message-box-check", self.access_text(text), self.checked, true, &p, move |_, _, cx| {
                let _ = entity.update(cx, |v, cx| v.toggle(cx));
            });
            crate::a11y::name(check, text.to_string()).ml(r(8.0))
        });
        let default = self.mb.default_index();
        let buttons = self.mb.buttons.definitions().iter().enumerate().map(|(index, (result, label))| {
            let result = *result;
            let active = index == default;
            // The default button has ShareX's `.active` look in every state; the others hold a string.
            let frame = if active {
                crate::controls::button_frame(("message-box-button", index), &p, true, false).text_color(hsla(p.accent_foreground))
            } else {
                crate::controls::text_button_frame(("message-box-button", index), crate::controls::ButtonContent::Text, true, &p)
            };
            crate::a11y::name(frame, tr(*label))
                .track_focus(&self.buttons[index])
                .min_w(px(88.0))
                .h(px(36.0))
                .px(px(10.0))
                .py(px(6.0))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.0))
                .font_weight(FontWeight::NORMAL)
                .child(self.access_text(tr(*label)))
                .on_click(cx.listener(move |v, _, window, cx| v.press(result, window, cx)))
        });
        let footer = div()
            .bg(hsla(p.background_toolbar))
            .scaled_border_t(1.0)
            .border_color(hsla(p.border))
            .px(r(14.0))
            .py(r(12.0))
            .flex()
            .items_center()
            .gap(r(12.0))
            .child(div().flex_1().min_w_0().flex().items_center().children(check))
            .child(div().flex_none().flex().gap(r(8.0)).children(buttons));

        crate::focus::tab_navigation(div().id("message-box"))
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(lh))
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .on_key_down(cx.listener(|v, e: &KeyDownEvent, window, cx| v.key_down(e, window, cx)))
            .on_modifiers_changed(cx.listener(|v, e: &ModifiersChangedEvent, _, cx| {
                if e.modifiers.alt && !v.show_access_keys {
                    v.show_access_keys = true;
                    cx.notify();
                }
            }))
            .on_any_mouse_down(cx.listener(|v, _, _, cx| {
                if std::mem::take(&mut v.show_access_keys) {
                    cx.notify();
                }
            }))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .child(measure(self.height.clone()))
                    .child(message)
                    .child(footer)
                    .child(
                        gpui::canvas(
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_file_is_named_in_an_information_box() {
        let mb = file_not_exist_box(std::path::Path::new("C:/gone/a.png"));
        assert_eq!(mb.text, "File does not exist:
C:/gone/a.png");
        assert_eq!((mb.caption.as_str(), mb.buttons, mb.icon), ("ShareX", Buttons::Ok, Icon::Information));
    }

    fn yes_no() -> MessageBox {
        MessageBox::new("Do you really want to delete this file?", "ShareX - File delete confirmation", Buttons::YesNo).check_box("Don't remind me again")
    }

    #[test]
    fn the_box_is_a_normal_window_with_a_title_bar() {
        let bounds = Bounds::new(gpui::point(px(0.0), px(0.0)), gpui::size(px(480.0), px(160.0)));
        let options = window_options(bounds, None, "ShareX - Error".into());
        assert_eq!(options.kind, gpui::WindowKind::Normal);
        assert!(options.titlebar.is_some() && !options.is_resizable);
    }

    #[test]
    fn show_error_is_an_ok_box_with_the_error_icon() {
        let mb = MessageBox::error("boom");
        assert_eq!((mb.text.as_str(), mb.caption.as_str(), mb.buttons, mb.icon, mb.default_index()), ("boom", "ShareX - Error", Buttons::Ok, Icon::Error, 0));
    }

    #[test]
    fn buttons_in_the_reference_order() {
        let results = |b: Buttons| b.definitions().iter().map(|(r, _)| *r).collect::<Vec<_>>();
        use DialogResult as R;
        assert_eq!(results(Buttons::Ok), [R::Ok]);
        assert_eq!(results(Buttons::OkCancel), [R::Ok, R::Cancel]);
        assert_eq!(results(Buttons::AbortRetryIgnore), [R::Abort, R::Retry, R::Ignore]);
        assert_eq!(results(Buttons::YesNoCancel), [R::Yes, R::No, R::Cancel]);
        assert_eq!(results(Buttons::YesNo), [R::Yes, R::No]);
        assert_eq!(results(Buttons::RetryCancel), [R::Retry, R::Cancel]);
        assert_eq!(results(Buttons::CancelTryContinue), [R::Cancel, R::TryAgain, R::Continue]);
        let labels: Vec<_> = Buttons::YesNo.definitions().iter().map(|(_, k)| tr(*k)).collect();
        assert_eq!(labels, ["Yes", "No"]);
    }

    #[test]
    fn escape_and_close_answer_the_cancel_result_or_nothing() {
        assert_eq!(close_answer(Buttons::Ok), Some(DialogResult::Ok));
        assert_eq!(close_answer(Buttons::OkCancel), Some(DialogResult::Cancel));
        assert_eq!(close_answer(Buttons::YesNoCancel), Some(DialogResult::Cancel));
        assert_eq!(close_answer(Buttons::YesNo), None);
        assert_eq!(close_answer(Buttons::AbortRetryIgnore), None);
        assert_eq!(yes_no().key_action("escape", false, false), None);
        let ok_cancel = MessageBox::new("", "", Buttons::OkCancel);
        assert_eq!(ok_cancel.key_action("escape", false, false), Some(KeyAction::Answer(DialogResult::Cancel)));
    }

    #[test]
    fn enter_presses_the_default_button() {
        assert_eq!(yes_no().key_action("enter", false, false), Some(KeyAction::Answer(DialogResult::Yes)));
        assert_eq!(yes_no().default_button(1).key_action("enter", false, false), Some(KeyAction::Answer(DialogResult::No)));
        // Past the last button: the last one.
        assert_eq!(yes_no().default_button(3).default_index(), 1);
        assert_eq!(yes_no().key_action("enter", false, true), None);
    }

    #[test]
    fn alt_and_the_access_key_press_a_button_or_toggle_the_check_box() {
        let mb = yes_no();
        assert_eq!(mb.key_action("y", true, false), Some(KeyAction::Answer(DialogResult::Yes)));
        assert_eq!(mb.key_action("n", true, false), Some(KeyAction::Answer(DialogResult::No)));
        assert_eq!(mb.key_action("d", true, false), Some(KeyAction::Toggle));
        // Without Alt a letter does nothing; a letter that is no access key does nothing either.
        assert_eq!(mb.key_action("n", false, false), None);
        assert_eq!(mb.key_action("x", true, false), None);
        assert_eq!(mb.key_action("f4", true, false), None);
        // Without a check box, its letter is free.
        let plain = MessageBox::new("", "", Buttons::YesNo);
        assert_eq!(plain.key_action("d", true, false), None);
        let empty = MessageBox::new("", "", Buttons::YesNo).check_box("");
        assert_eq!(empty.check_box_text(), None);
    }

    #[test]
    fn the_access_key_is_the_first_letter_or_digit() {
        assert_eq!(access_key("Yes"), Some(0..1));
        assert_eq!(access_key("_Don't"), Some(1..2));
        assert_eq!(access_key("  3 items"), Some(2..3));
        assert_eq!(access_key("Ølfil"), Some(0..2));
        assert_eq!(access_key("..."), None);
        assert_eq!(access_key(""), None);
    }
}
