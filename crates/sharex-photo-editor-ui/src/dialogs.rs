//! The editor's own dialogs (`UI/Dialogs/DialogBuilder.cs`): small modal windows in the editor's theme, owned by the
//! editor window, which takes no input while one is open. `ConfirmAsync` asks a question with up to three answers,
//! `ShowMessageAsync` says something, and `ShowAsync` puts a form between the title bar and OK and Cancel.
//!
//! Each opens after the current update over its owner, centred on it and as tall as its content, and calls back once
//! with the answer when it closes, however it closes (the window's close button and Escape cancel).

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use gpui::prelude::FluentBuilder;
use gpui::{
    div, px, AnyElement, AnyView, AnyWindowHandle, App, AppContext, Context, FocusHandle, FontWeight, Global, IntoElement, KeyDownEvent,
    ParentElement, Render, SharedString, Styled, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use gpui::{InteractiveElement, StatefulInteractiveElement};
use sharex_l10n::{photo_editor as s, tr};
use sharex_theme::photo_editor::colors as c;
use sharex_ui::native;
use sharex_ui::size_to_content::{fit_window_size, measure, measure_width, Fit, Placement};
use sharex_ui::{hsla, Theme};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

type OnClosed = Box<dyn FnOnce(Option<bool>, &mut App)>;
/// Makes a form's view in the dialog's own window (its inputs belong to that window: focus, the caret).
type Build = Box<dyn FnOnce(&mut Window, &mut App) -> AnyView>;

/// The editor dialogs open now, by their owner: the owner takes no input meanwhile, also where the system doesn't
/// disable it (Linux, macOS).
#[derive(Default)]
struct OpenDialogs(Vec<(AnyWindowHandle, AnyWindowHandle)>);

impl Global for OpenDialogs {}

thread_local! {
    /// How many editor dialogs opened this run: a drag that started before one opened ends with it, as a disabled
    /// owner loses the pointer on Windows.
    static OPENED: Cell<u64> = const { Cell::new(0) };
    /// The owners whose dialog is being opened: blocked already, before the dialog's window exists.
    static OPENING: RefCell<Vec<AnyWindowHandle>> = const { RefCell::new(Vec::new()) };
}

/// The number of editor dialogs opened so far ([`OPENED`]).
pub fn opened() -> u64 {
    OPENED.with(Cell::get)
}

/// Counts a system dialog (a file picker) as opened: it takes the pointer from its owner too, so a drag under way
/// there ends ([`opened`]).
pub fn system_dialog_opened() {
    OPENED.with(|o| o.set(o.get() + 1));
}

/// Whether an editor dialog over `owner` is open.
pub fn blocks(owner: AnyWindowHandle, cx: &App) -> bool {
    OPENING.with(|o| o.borrow().contains(&owner)) || cx.try_global::<OpenDialogs>().is_some_and(|d| d.0.iter().any(|(o, _)| *o == owner))
}

/// The keystroke guard: no key reaches a window with an editor dialog open over it, as a disabled owner gets none on
/// Windows. It runs before GPUI resolves a key's action, which a key listener can't stop.
struct KeyGuard(#[allow(dead_code)] gpui::Subscription);

impl Global for KeyGuard {}

fn guard_keys(cx: &mut App) {
    if cx.has_global::<KeyGuard>() {
        return;
    }
    let guard = cx.intercept_keystrokes(|_, window, cx| {
        if blocks(window.window_handle(), cx) {
            cx.stop_propagation();
        }
    });
    cx.set_global(KeyGuard(guard));
}

/// The key listener a dialog owner's root takes first: GPUI still runs the first capture listener of a keystroke the
/// guard stopped, so it stops there too.
pub fn stop_keys_while_blocked(_: &gpui::KeyDownEvent, window: &mut Window, cx: &mut App) {
    if blocks(window.window_handle(), cx) {
        cx.stop_propagation();
    }
}

/// The same for key releases, which the guard doesn't see: a release can't finish a keyboard press on a control
/// (a button's Space) while a dialog is open over it.
pub fn stop_key_ups_while_blocked(_: &gpui::KeyUpEvent, window: &mut Window, cx: &mut App) {
    if blocks(window.window_handle(), cx) {
        cx.stop_propagation();
    }
}

/// Brings the dialog open over `owner` to the front, if there is one: the top one, when that dialog has one of its
/// own open (a colour picker over the gradient editor).
fn activate_dialog_over(owner: AnyWindowHandle, cx: &mut App) {
    let over = |w: AnyWindowHandle, cx: &App| cx.try_global::<OpenDialogs>().and_then(|d| d.0.iter().find(|(o, _)| *o == w).map(|d| d.1));
    let Some(mut dialog) = over(owner, cx) else { return };
    // Bounded by the number of dialogs open, in case of a cycle.
    for _ in 0..cx.try_global::<OpenDialogs>().map_or(0, |d| d.0.len()) {
        match over(dialog, cx) {
            Some(top) => dialog = top,
            None => break,
        }
    }
    cx.defer(move |cx| {
        let _ = dialog.update(cx, |_, w, _| w.activate_window());
    });
}

/// Over a window with an editor dialog open: a layer that takes every press and brings the dialog to the front, as a
/// press on a disabled owner does on Windows.
pub fn owner_blocker(owner: AnyWindowHandle, cx: &App) -> Option<AnyElement> {
    if !blocks(owner, cx) {
        return None;
    }
    Some(
        div()
            .id("pe-dialog-owner-blocker")
            .absolute()
            .inset_0()
            .occlude()
            // Drawn last, so its text input is the window's: an input method's text, which comes outside key
            // dispatch, goes nowhere instead of into the owner's focused box, which keeps the focus.
            .child(gpui::canvas(|_, _, _| (), |_, _, window, cx| {
                if let Some(focus) = window.focused(cx) {
                    window.handle_input(&focus, NoTextInput, cx);
                }
            }).absolute().inset_0())
            .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| {
                cx.stop_propagation();
                // The dialog open at the press (none while its window is still being opened).
                activate_dialog_over(owner, cx);
            })
            .into_any_element(),
    )
}

/// The text input of a window with a dialog open over it: it takes no text.
struct NoTextInput;

impl gpui::InputHandler for NoTextInput {
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut App) -> Option<gpui::UTF16Selection> {
        None
    }
    fn marked_text_range(&mut self, _: &mut Window, _: &mut App) -> Option<std::ops::Range<usize>> {
        None
    }
    fn text_for_range(&mut self, _: std::ops::Range<usize>, _: &mut Option<std::ops::Range<usize>>, _: &mut Window, _: &mut App) -> Option<String> {
        None
    }
    fn replace_text_in_range(&mut self, _: Option<std::ops::Range<usize>>, _: &str, _: &mut Window, _: &mut App) {}
    fn replace_and_mark_text_in_range(&mut self, _: Option<std::ops::Range<usize>>, _: &str, _: Option<std::ops::Range<usize>>, _: &mut Window, _: &mut App) {}
    fn unmark_text(&mut self, _: &mut Window, _: &mut App) {}
    fn bounds_for_range(&mut self, _: std::ops::Range<usize>, _: &mut Window, _: &mut App) -> Option<gpui::Bounds<gpui::Pixels>> {
        None
    }
    fn character_index_for_point(&mut self, _: gpui::Point<gpui::Pixels>, _: &mut Window, _: &mut App) -> Option<usize> {
        None
    }
    fn accepts_text_input(&mut self, _: &mut Window, _: &mut App) -> bool {
        false
    }
}

fn forget(dialog: AnyWindowHandle, cx: &mut App) {
    if cx.has_global::<OpenDialogs>() {
        cx.global_mut::<OpenDialogs>().0.retain(|(_, w)| *w != dialog);
    }
}

/// What the dialog shows.
enum Body {
    /// `ConfirmAsync`: the text, then Yes (the default), No and, when shown, Cancel.
    Confirm { text: String, yes: String, no: String, cancel: bool },
    /// `ShowMessageAsync`: the text and OK, which also cancels.
    Message { text: String },
    /// `ShowAsync`: the form, then its extra buttons, OK (the default) and Cancel; with `auto_width` the window is as
    /// wide as they are (`DialogBuilder.AutoWidth`).
    Form { content: AnyView, ok: String, extra: Vec<ExtraButton>, auto_width: bool },
}

/// What an extra button does, in the dialog's window.
pub type ExtraAction = Rc<dyn Fn(&mut Window, &mut App)>;

/// One of `ShowAsync`'s `extraButtons`: a secondary button before OK, with what it does.
#[derive(Clone)]
pub struct ExtraButton {
    pub text: String,
    pub on_click: ExtraAction,
    /// A plain `Button` (the editor's: 24 high, its border, radius 4), else a `secondary` one (Cancel's pill).
    pub plain: bool,
}

/// A dialog's body before its window is open (a form is made in that window).
enum Spec {
    Ready(Body),
    Form { build: Build, ok: String, extra: Vec<ExtraButton>, auto_width: bool },
}

impl Spec {
    fn body(self, window: &mut Window, cx: &mut App) -> Body {
        match self {
            Spec::Ready(body) => body,
            Spec::Form { build, ok, extra, auto_width } => Body::Form { content: build(window, cx), ok, extra, auto_width },
        }
    }
}

impl Body {
    /// The buttons, left to right: the text, whether it's the primary (default) one, and the answer it gives.
    fn buttons(&self) -> Vec<(String, bool, Option<bool>)> {
        match self {
            Body::Confirm { yes, no, cancel, .. } => {
                let mut b = vec![(yes.clone(), true, Some(true)), (no.clone(), false, Some(false))];
                if *cancel {
                    b.push((tr(s::DialogBuilder_Cancel).to_string(), false, None));
                }
                b
            }
            Body::Message { .. } => vec![(tr(s::DialogBuilder_OK).to_string(), true, Some(true))],
            Body::Form { ok, .. } => vec![(ok.clone(), true, Some(true)), (tr(s::DialogBuilder_Cancel).to_string(), false, None)],
        }
    }
}

/// `ConfirmAsync`: `Some(true)` for Yes, `Some(false)` for No, `None` for Cancel or the window closed.
pub fn confirm(owner: AnyWindowHandle, title: String, text: String, yes: Option<String>, no: Option<String>, cancel: bool, on_closed: impl FnOnce(Option<bool>, &mut App) + 'static, cx: &mut App) {
    let body = Body::Confirm {
        text,
        yes: yes.unwrap_or_else(|| tr(s::DialogBuilder_Yes).to_string()),
        no: no.unwrap_or_else(|| tr(s::DialogBuilder_No).to_string()),
        cancel,
    };
    open(owner, title, 460.0, Spec::Ready(body), Box::new(on_closed), cx);
}

/// `ShowMessageAsync`.
pub fn message(owner: AnyWindowHandle, title: String, text: String, on_closed: impl FnOnce(&mut App) + 'static, cx: &mut App) {
    open(owner, title, 440.0, Spec::Ready(Body::Message { text }), Box::new(move |_, cx| on_closed(cx)), cx);
}

/// `ShowAsync`: the form `build` makes (in the dialog's window), `width` wide, with OK (`ok`, else "OK") and Cancel;
/// `true` when OK was pressed.
pub fn show(
    owner: AnyWindowHandle,
    title: String,
    build: impl FnOnce(&mut Window, &mut App) -> AnyView + 'static,
    width: f32,
    ok: Option<String>,
    on_closed: impl FnOnce(bool, &mut App) + 'static,
    cx: &mut App,
) {
    show_with(owner, title, build, width, ok, Vec::new(), on_closed, cx);
}

/// [`show`] with `ShowAsync`'s `extraButtons`, before OK.
#[allow(clippy::too_many_arguments)]
pub fn show_with(
    owner: AnyWindowHandle,
    title: String,
    build: impl FnOnce(&mut Window, &mut App) -> AnyView + 'static,
    width: f32,
    ok: Option<String>,
    extra: Vec<ExtraButton>,
    on_closed: impl FnOnce(bool, &mut App) + 'static,
    cx: &mut App,
) {
    let spec = Spec::Form { build: Box::new(build), ok: ok.unwrap_or_else(|| tr(s::DialogBuilder_OK).to_string()), extra, auto_width: false };
    open(owner, title, width, spec, Box::new(move |answer, cx| on_closed(answer == Some(true), cx)), cx);
}

/// [`show`] with `DialogBuilder.AutoWidth` (`SizeToContent.WidthAndHeight`): the window as wide as the form or the
/// buttons, whichever is wider, and following it as it changes (the colour picker's web colour warning). `width` is the
/// window's width until the form has been measured. The form is measured as wide as it lays out in a window no wider
/// than it, so it should be one that can't get narrower (the picker: fixed widths and text that doesn't wrap).
pub fn show_auto_width(
    owner: AnyWindowHandle,
    title: String,
    build: impl FnOnce(&mut Window, &mut App) -> AnyView + 'static,
    width: f32,
    on_closed: impl FnOnce(bool, &mut App) + 'static,
    cx: &mut App,
) {
    let spec = Spec::Form { build: Box::new(build), ok: tr(s::DialogBuilder_OK).to_string(), extra: Vec::new(), auto_width: true };
    open(owner, title, width, spec, Box::new(move |answer, cx| on_closed(answer == Some(true), cx)), cx);
}

/// `PromptAsync` (single line): `label` over a text box holding `initial`, which has the keyboard with its text
/// selected, 400 wide; the text when OK was pressed, else `None`.
pub fn prompt(owner: AnyWindowHandle, title: String, label: String, initial: String, on_closed: impl FnOnce(Option<String>, &mut App) + 'static, cx: &mut App) {
    prompt_with(owner, title, label, initial, false, on_closed, cx);
}

/// [`prompt`] for a name; nothing happens when it is left empty.
pub fn prompt_name(owner: AnyWindowHandle, title: &str, initial: String, on_name: impl FnOnce(String, &mut App) + 'static, cx: &mut App) {
    let named = move |name: Option<String>, cx: &mut App| {
        if let Some(name) = name.filter(|n| !n.trim().is_empty()) {
            on_name(name, cx);
        }
    };
    prompt(owner, title.to_string(), tr(s::EditorCommands_NameColon).to_string(), initial, named, cx);
}

/// [`prompt`], or with `multiline` its box taking new lines (`AcceptsReturn`), wrapping and at least 100 high (the
/// Note tool's text).
pub fn prompt_with(
    owner: AnyWindowHandle,
    title: String,
    label: String,
    initial: String,
    multiline: bool,
    on_closed: impl FnOnce(Option<String>, &mut App) + 'static,
    cx: &mut App,
) {
    let text = Rc::new(RefCell::new(initial.clone()));
    let for_form = text.clone();
    show(
        owner,
        title,
        move |window, cx| PromptForm::new(label, initial, for_form, multiline, window, cx).into(),
        400.0,
        None,
        move |ok, cx| on_closed(ok.then(|| text.borrow().clone()), cx),
        cx,
    );
}

/// The prompt's form: a `StackPanel` 8 apart with the label and the `TextBox` (at least 22 high, padding 5,1).
struct PromptForm {
    label: String,
    input: gpui::Entity<gpui::component::input::InputState>,
    /// The multi-line box, when the prompt takes new lines.
    area: Option<gpui::Entity<gpui::component::input::TextareaState>>,
    focused: bool,
    _change: gpui::Subscription,
}

impl PromptForm {
    fn new(label: String, initial: String, text: Rc<RefCell<String>>, multiline: bool, window: &mut Window, cx: &mut App) -> gpui::Entity<Self> {
        cx.new(|cx| {
            let input = cx.new(|cx| gpui::component::input::InputState::new(window, cx).default_value(initial.clone()));
            let area = multiline.then(|| {
                cx.new(|cx| sharex_ui::text_area::centred(gpui::component::input::TextareaState::new(window, cx).soft_wrap(true), cx).default_value(initial))
            });
            let change = match &area {
                Some(area) => cx.subscribe_in(area, window, move |_, area, e: &gpui::component::input::InputEvent, _, cx| {
                    if let gpui::component::input::InputEvent::Change = e {
                        *text.borrow_mut() = area.read(cx).value().to_string();
                    }
                }),
                None => cx.subscribe_in(&input, window, move |_, input, e: &gpui::component::input::InputEvent, _, cx| {
                    if let gpui::component::input::InputEvent::Change = e {
                        *text.borrow_mut() = input.read(cx).value().to_string();
                    }
                }),
            };
            PromptForm { label, input, area, focused: false, _change: change }
        })
    }
}

impl Render for PromptForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        // `AttachedToVisualTree`: `Focus()` and `SelectAll()`.
        if !std::mem::replace(&mut self.focused, true) {
            match &self.area {
                Some(area) => area.update(cx, |s, cx| {
                    s.focus(window, cx);
                    s.select_all(window, cx);
                }),
                None => self.input.update(cx, |s, cx| {
                    s.focus(window, cx);
                    s.select_all(window, cx);
                }),
            }
        }
        let accent = crate::controls::accent_border(cx);
        if let Some(area) = &self.area {
            // `MinHeight = 100`, wrapping, the lines in the box's middle (ShareX's `TextBox`).
            let focused = gpui::Focusable::focus_handle(area.read(cx), cx).is_focused(window);
            // Above and below the lines: the box's room, where a press places the caret at the nearest point of the
            // text (`TextLayout.HitTestPoint`), as `sharex_ui::text_area::text_area_box` does; a press in the padding
            // gives the box the keyboard and leaves the caret.
            let inset = gpui::component::Size::XSmall.input_px();
            let room = move || sharex_ui::text_menu::beside_text(div().flex_1().flex_basis(px(0.0)).mx(inset).cursor_text());
            // The focused 2px outline is the 1px border and a ring just inside it, so the box is laid out with a 1px
            // border either way, as `text_menu::frame` takes it for its press target. The 2px rounds as a whole (3
            // device pixels at 150%, #1407), so the ring is what it adds to the rounded 1px.
            let scale = window.scale_factor();
            let ring = px(sharex_ui::border::width_at(2.0, scale) - sharex_ui::border::width_at(1.0, scale));
            let field = div()
                .w_full()
                .min_h(crate::controls::up(100.0))
                .rounded(px(2.0))
                .bg(hsla(c::FIELD))
                .text_color(hsla(c::TEXT))
                .flex()
                .scaled_border(1.0)
                .border_color(hsla(if focused { accent } else { c::FIELD_BORDER }))
                .px(px(5.0))
                .py(px(2.0))
                .relative()
                .when(focused, |d| d.child(div().absolute().inset_0().rounded(px(1.0)).border(ring).border_color(hsla(accent))))
                .child(sharex_ui::text_menu::frame(true))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .self_stretch()
                        .flex()
                        .flex_col()
                        .child(room())
                        // The `TextBox`'s lines are the font's own spacing (Segoe UI 12: 15.96, measured 16 apart on
                        // the reference at 100%), where GPUI Kit's `Input` sets 1.25rem (20) before the caller's style.
                        .child(div().flex_none().w_full().child(sharex_ui::text_area::wrap_room(area, sharex_ui::text_menu::textarea(
                            gpui::component::Sizable::with_size(gpui::component::input::Textarea::new(area).appearance(false), gpui::component::Size::XSmall).w_full().line_height(gpui::relative(Theme::get(cx).line_height)),
                            area,
                        ), cx)))
                        .child(room()),
                );
            return div().flex().flex_col().gap(px(8.0)).child(self.label.clone()).child(field);
        }
        // The `TextBox`: 20 high (12px text, padding 5,1, a 1px outline), Fluent's 2px accent outline while it has
        // the keyboard, measured on the reference at 100%; at 125% and 150% its parts each rounded (24 and 32 high).
        let focused = gpui::Focusable::focus_handle(self.input.read(cx), cx).is_focused(window);
        let field = div()
            .w_full()
            .h(px(crate::controls::text_box_height(0.0, 12.0, Theme::get(cx).line_height, window.scale_factor())))
            .rounded(px(2.0))
            .bg(hsla(c::FIELD))
            .text_color(hsla(c::TEXT))
            .flex()
            .items_center()
            .map(|d| if focused { d.scaled_border(2.0).border_color(hsla(accent)).px(px(4.0)) } else { d.scaled_border(1.0).border_color(hsla(c::FIELD_BORDER)).px(px(5.0)) })
            .child(sharex_ui::text_menu::input(
                gpui::component::Sizable::with_size(sharex_ui::fields::input(&self.input), gpui::component::Size::XSmall).h(px(16.0)),
                &self.input,
            ));
        div().flex().flex_col().gap(px(8.0)).child(self.label.clone()).child(field)
    }
}

/// `CreateWindow` + `ShowDialog(owner)`, after the current update.
fn open(owner: AnyWindowHandle, title: String, width: f32, body: Spec, on_closed: OnClosed, cx: &mut App) {
    cx.defer(move |cx| {
        let pending = Rc::new(RefCell::new(Some((body, on_closed))));
        let for_owner = pending.clone();
        let _ = owner.update(cx, |_, window, cx| {
            if let Some((body, on_closed)) = for_owner.borrow_mut().take() {
                open_over(window, title, width, body, on_closed, cx);
            }
        });
        // The owner went: nothing to ask.
        if let Some((_, on_closed)) = pending.borrow_mut().take() {
            on_closed(None, cx);
        }
    });
}

fn open_over(owner: &mut Window, title: String, width: f32, body: Spec, on_closed: OnClosed, cx: &mut App) {
    let owner_handle = owner.window_handle();
    let platform = native::owner(owner);
    let owner_native = native::native_handle(owner);
    let owner_rect = native::owner_rect(owner);
    let display = owner.display(cx).map(|d| d.id());
    let bounds = sharex_ui::window_place::centered_on_owner(owner_rect, display, gpui::size(px(width), px(140.0)), cx);
    let caption = SharedString::from(title);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id: display,
        titlebar: Some(TitlebarOptions { title: Some(caption.clone()), appears_transparent: false, traffic_light_position: None }),
        // `CanResize = false` for a dialog sized to its content.
        is_resizable: false,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let pending: Rc<RefCell<Option<OnClosed>>> = Rc::new(RefCell::new(Some(on_closed)));
    let for_window = pending.clone();
    // Blocked before the dialog's window exists (it may take the keyboard as it opens), and drawn with its blocker
    // now, whose text input then is the owner's: an input method's text on its way goes nowhere.
    OPENING.with(|o| o.borrow_mut().push(owner_handle));
    owner.draw(cx).clear(cx);
    let opened = cx.open_window(options, move |window, cx| {
        window.set_window_title(&caption);
        // `DialogBuilder` applies `PhotoEditorTheme` to the dialog: its text boxes' flyout is the editor's.
        sharex_ui::text_menu::set_flyout_look(window, cx, false, crate::menu_bar::text_box_flyout_look);
        // `ShowInTaskbar = false`, owned by the editor.
        if let Some(platform) = platform {
            native::set_owner(window, platform);
        }
        native::hide_from_taskbar(window);
        let on_closed = for_window.borrow_mut().take();
        let body = body.body(window, cx);
        let view = cx.new(|cx| DialogView::new(body, owner_handle, owner_rect, on_closed, cx));
        view.update(cx, |v, cx| v.root = Some(sharex_ui::focus::initial_focus(window, cx)));
        let weak = view.downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            // With a dialog of its own open (a colour picker over the gradient editor), it stays: that one comes to
            // the front instead, as a disabled owner's close does nothing on Windows.
            let handle = window.window_handle();
            if blocks(handle, cx) {
                activate_dialog_over(handle, cx);
                return false;
            }
            let front = in_front(window);
            weak.update(cx, |v, cx| v.closing(front, cx)).unwrap_or(true)
        });
        view
    });
    sharex_ui::when_open(opened, cx, move |opened, cx| {
        OPENING.with(|o| {
            let mut o = o.borrow_mut();
            if let Some(i) = o.iter().position(|w| *w == owner_handle) {
                o.remove(i);
            }
        });
        let handle = match opened {
            Ok(handle) => handle,
            Err(e) => {
                log::error!("opening the Photo editor's dialog failed: {e:#}");
                // Drawn again without the blocker it was drawn with to open, before the next press.
                let _ = owner_handle.update(cx, |_, owner, cx| owner.draw(cx).clear(cx));
                if let Some(on_closed) = pending.borrow_mut().take() {
                    cx.defer(move |cx| on_closed(None, cx));
                }
                return;
            }
        };
        // `ShowDialog(owner)`: the owner takes no input until the dialog closes.
        if native::set_window_enabled(owner_native, false) {
            let _ = handle.update(cx, |v, _, _| v.disabled_owner = Some(owner_native));
        }
        OPENED.with(|o| o.set(o.get() + 1));
        let dialog: AnyWindowHandle = handle.into();
        let _ = handle.update(cx, |v, _, _| v.window = Some(dialog));
        cx.default_global::<OpenDialogs>().0.push((owner_handle, dialog));
        guard_keys(cx);
    });
}

/// A dialog window's view.
pub struct DialogView {
    body: Body,
    on_closed: Option<OnClosed>,
    owner: AnyWindowHandle,
    owner_rect: Option<(i32, i32, i32, i32)>,
    /// The owner's native handle while this dialog keeps it disabled.
    disabled_owner: Option<isize>,
    root: Option<FocusHandle>,
    /// This dialog's window, in [`OpenDialogs`] while it's open.
    window: Option<AnyWindowHandle>,
    fit: Rc<RefCell<Fit>>,
    height: Rc<Cell<f32>>,
    /// The form's and the buttons' widths, measured for a form with `auto_width`.
    widths: (Rc<Cell<f32>>, Rc<Cell<f32>>),
}

impl DialogView {
    fn new(body: Body, owner: AnyWindowHandle, owner_rect: Option<(i32, i32, i32, i32)>, on_closed: Option<OnClosed>, cx: &mut Context<Self>) -> Self {
        // Gone without an answer (ShareX quits): the owner takes input again and the caller still hears.
        cx.on_release(|view, cx| {
            if let Some(dialog) = view.window.take() {
                forget(dialog, cx);
            }
            view.release_owner(cx);
            let _ = view.owner.update(cx, |_, w, _| w.refresh());
            if let Some(on_closed) = view.on_closed.take() {
                cx.defer(move |cx| on_closed(None, cx));
            }
        })
        .detach();
        DialogView { body, on_closed, owner, owner_rect, disabled_owner: None, root: None, window: None, fit: Rc::default(), height: Rc::default(), widths: Default::default() }
    }

    /// Enables the owner again once no other editor dialog is open over it (two error messages from one Open, say):
    /// the last one to close does it. Call it after [`forget`].
    fn release_owner(&mut self, cx: &App) {
        if let Some(native) = self.disabled_owner.take()
            && !blocks(self.owner, cx)
        {
            native::set_window_enabled(native, true);
        }
    }

    /// Records the answer, frees the owner, closes the window and calls back after this event, the owner active
    /// again first: what the answer starts (the system's save dialog) belongs to the active window, and this one is
    /// only taken down later.
    fn answer(&mut self, answer: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(on_closed) = self.on_closed.take() else { return };
        let front = in_front(window);
        self.hand_back(on_closed, answer, front, cx);
        window.remove_window();
    }

    fn hand_back(&mut self, on_closed: OnClosed, answer: Option<bool>, front: bool, cx: &mut Context<Self>) {
        // The owner takes the foreground only from the dialog itself, as Windows gives it back when a modal dialog
        // closes; a dialog closed while another program is in front leaves it there.
        if let Some(dialog) = self.window.take() {
            forget(dialog, cx);
        }
        self.release_owner(cx);
        let owner = self.owner;
        // Drawn without its blocker before it takes the keyboard back, so its own text input is in place again (or
        // with the blocker, for another dialog still open over it).
        let _ = owner.update(cx, |_, w, cx| w.draw(cx).clear(cx));
        if front {
            // Another dialog still open over the owner comes to the front instead.
            if blocks(owner, cx) {
                activate_dialog_over(owner, cx);
            } else {
                let _ = owner.update(cx, |_, w, _| w.activate_window());
            }
        }
        cx.defer(move |cx| on_closed(answer, cx));
    }

    /// The window's close button: as Cancel (`ConfirmAsync` and `ShowAsync` give no answer then).
    fn closing(&mut self, front: bool, cx: &mut Context<Self>) -> bool {
        if let Some(on_closed) = self.on_closed.take() {
            self.hand_back(on_closed, None, front, cx);
        }
        true
    }

    /// The default button's answer.
    fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = self.body.buttons().iter().find(|b| b.1).map(|b| b.2).unwrap_or(None);
        self.answer(answer, window, cx);
    }

    /// Enter presses the default button (`IsDefault`) unless a focused button takes it; Escape cancels (`IsCancel`,
    /// and `ShowAsync`'s own Escape).
    fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A dialog of this dialog's own (the colour picker over a form) has the keys; this one takes none meanwhile.
        if blocks(window.window_handle(), cx) {
            cx.stop_propagation();
            return;
        }
        let m = &e.keystroke.modifiers;
        if m.control || m.alt || m.platform {
            return;
        }
        match e.keystroke.key.as_str() {
            "enter" => {
                cx.stop_propagation();
                self.accept(window, cx);
            }
            "escape" => {
                cx.stop_propagation();
                // `ShowMessageAsync`'s OK is also the cancel button.
                let answer = if matches!(self.body, Body::Message { .. }) { Some(true) } else { None };
                self.answer(answer, window, cx);
            }
            _ => {}
        }
    }
}

/// A dialog button (`Button.primary` / `Button.secondary`): a pill 30 high (radius 15), 16,3 padding, at least 80 wide,
/// SemiBold text; the primary one in the accent with its border and foreground, the secondary one outlined 2px in
/// #8F8F8F (#C8C8C8 under the pointer).
pub fn pill_button(id: impl Into<gpui::ElementId>, text: String, primary: bool, cx: &App) -> gpui::Stateful<gpui::Div> {
    let theme = Theme::get(cx);
    let p = sharex_theme::photo_editor::palette(&theme.palette);
    let base = sharex_ui::a11y::button(div().id(id), text.clone())
        .min_w(crate::controls::up(80.0))
        .min_h(crate::controls::up(30.0))
        .px(px(16.0))
        .py(px(3.0))
        .rounded(px(15.0))
        .flex()
        .items_center()
        .justify_center()
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap();
    if primary {
        base.bg(sharex_ui::accent_gradient(&p))
            .scaled_border(1.0)
            .border_color(hsla(p.accent_border))
            .text_color(hsla(p.accent_foreground))
            .hover(|s| s.bg(hsla(p.accent_start)))
            .child(text)
    } else {
        base.scaled_border(2.0).border_color(hsla(c::SECONDARY_BORDER)).text_color(hsla(c::TEXT)).hover(|s| s.border_color(hsla(c::SECONDARY_BORDER_HOVER))).child(text)
    }
}

impl Render for DialogView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = sharex_theme::photo_editor::palette(&theme.palette);
        let line_height = theme.line_height;
        let (height, fit) = (self.height.clone(), self.fit.clone());
        let auto_width = matches!(self.body, Body::Form { auto_width: true, .. });
        let (form_width, buttons_width) = self.widths.clone();
        let scale = window.scale_factor();
        let placement = Placement::CenterOwner(self.owner_rect);
        let buttons = self.body.buttons().into_iter().enumerate().map(|(i, (text, primary, answer))| {
            let button = pill_button(("pe-dialog-button", i), text, primary, cx).on_click(cx.listener(move |v, _, window, cx| v.answer(answer, window, cx)));
            sharex_ui::focus::tab_stop(button, true, &p)
        });
        let extra: Vec<AnyElement> = match &self.body {
            Body::Form { extra, .. } => extra
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    let on_click = b.on_click.clone();
                    let button = if b.plain {
                        // A plain `Button` (the editor's: 24 high, its border, radius 4; measured).
                        crate::controls::button(SharedString::from(format!("pe-dialog-extra-{i}")), b.text.clone(), None).self_center()
                    } else {
                        pill_button(("pe-dialog-extra", i), b.text.clone(), false, cx)
                    }
                    .on_click(move |_, window, cx| on_click(window, cx));
                    sharex_ui::focus::tab_stop(button, true, &p).into_any_element()
                })
                .collect(),
            _ => Vec::new(),
        };
        let buttons = div().flex().justify_end().gap(px(8.0)).children(extra).children(buttons);
        // `ConfirmAsync` and `ShowMessageAsync`: Margin 16, the text wrapping, then the buttons, 14 or 12 apart.
        // `ShowAsync`: a DockPanel with Margin 16, the buttons docked at the bottom 12 below the form.
        let content = match &self.body {
            Body::Confirm { text, .. } => div().p(px(16.0)).flex().flex_col().gap(px(14.0)).child(div().child(sharex_ui::line_text::wrapping(text.clone()))).child(buttons),
            Body::Message { text } => div().p(px(16.0)).flex().flex_col().gap(px(12.0)).child(div().child(sharex_ui::line_text::wrapping(text.clone()))).child(buttons),
            // `AutoWidth`: the form and the buttons each measured at their own width (the buttons still at the right).
            Body::Form { content, auto_width: true, .. } => div()
                .p(px(16.0))
                .flex()
                .flex_col()
                .child(div().self_start().relative().child(content.clone()).child(measure_width(form_width.clone())))
                .child(buttons.self_end().relative().mt(px(12.0)).child(measure_width(buttons_width.clone()))),
            Body::Form { content, .. } => div().p(px(16.0)).flex().flex_col().child(content.clone()).child(buttons.mt(px(12.0))),
        };
        sharex_ui::focus::tab_navigation(div().id("pe-dialog").capture_key_down(stop_keys_while_blocked).capture_key_up(stop_key_ups_while_blocked))
            .when_some(self.root.clone(), |d, root| d.track_focus(&root))
            .size_full()
            .bg(hsla(c::CHROME))
            .text_font(theme.font_family)
            .text_size(px(12.0))
            .line_height(gpui::relative(line_height))
            .text_color(hsla(c::TEXT))
            .on_key_down(cx.listener(|v, e: &KeyDownEvent, window, cx| v.key_down(e, window, cx)))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .child(measure(self.height.clone()))
                    .child(content)
                    .children(owner_blocker(window.window_handle(), cx))
                    .child(
                        gpui::canvas(
                            move |_, window, _| {
                                let h = height.get();
                                let fit = fit.clone();
                                // The wider of the form and the buttons, in the 16 margin, in whole device pixels.
                                let w = auto_width.then(|| sharex_ui::layout_round::round_up(form_width.get().max(buttons_width.get()) + 32.0, scale));
                                if h > 0.0 && fit.borrow().needs_size(w, h, window) {
                                    window.on_next_frame(move |window, cx| fit_window_size(&fit, w, h, placement, window, cx));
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

/// Whether the dialog is the window in front: the system's foreground window where that is known (Windows), else the
/// window GPUI takes as active. Only then does closing it give the foreground to its owner.
fn in_front(window: &Window) -> bool {
    native::is_foreground(native::native_handle(window)).unwrap_or_else(|| window.is_window_active())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirm_has_yes_no_and_cancel_with_yes_the_default() {
        let body = Body::Confirm { text: String::new(), yes: "Save".into(), no: "Don't Save".into(), cancel: true };
        let b = body.buttons();
        assert_eq!(b.iter().map(|b| (b.1, b.2)).collect::<Vec<_>>(), vec![(true, Some(true)), (false, Some(false)), (false, None)]);
        let without = Body::Confirm { text: String::new(), yes: "Yes".into(), no: "No".into(), cancel: false };
        assert_eq!(without.buttons().len(), 2);
    }
}
