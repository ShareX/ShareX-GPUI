//! The Hotkey settings window (`HotkeySettingsWindow.axaml`): one row per hotkey with its task (picked from a
//! menu grouped by category), an edit button, the hotkey (click, then press the keys) and its registration state.

use sharex_ui::border::DockedTopToolbar as _;
use sharex_ui::border::ScaledBorder;
use sharex_ui::dismiss::{popup, Align, Hanging};
use sharex_ui::fonts::TextFont as _;
use sharex_ui::tooltip::TooltipExt as _;
use crate::state::AppState;
use gpui::{
    div, prelude::FluentBuilder, px, App, AppContext, ClipboardItem, Context, Entity, FocusHandle, Focusable,
    FontWeight, Global, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, WindowHandle,
};
use sharex_core::input_key::{HotkeyInfo, InputKey};
use crate::task_settings::ToastScreen;
use sharex_core::settings::{hotkeys::default_hotkeys, CaptureMonitor, HotkeySettings, TaskSettings};
use sharex_core::{HotkeyCategory, HotkeyType};
use sharex_icons::app as i;
use sharex_l10n::{helpers as h, main as m, tr};
use sharex_theme::Rgba8;
use sharex_ui::controls::button_frame;
use sharex_ui::escape::{self, Escape};
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::flyout::{dismiss_layer, FlyoutEntry, FlyoutMenu, Toggle};
use sharex_ui::{hsla, icon, Theme};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How long after a capture ends the key that ended it can still arrive (see `HotkeySettingsWindow::capture_ended`).
const CAPTURE_KEY_GRACE: Duration = Duration::from_millis(500);
/// `Keys.W`, the key of the close-window shortcut (Cmd+W on macOS) when a capture takes it.
const KEY_W: i32 = 87;

pub struct HotkeySettingsWindow {
    selected: Option<usize>,
    capturing: Option<usize>,
    /// When the last capture ended and the key code that ended it, so that key doesn't also click the focused
    /// capture button.
    capture_ended: Option<(Instant, i32)>,
    /// The key code of the last key the window itself saw during the capture: a capture the Windows key reader ends
    /// with a key the window already had leaves nothing to catch.
    seen_while_capturing: Option<i32>,
    /// The close-window shortcut set a hotkey and its W is still down: its key repeats are swallowed, not taken as a
    /// request to close the window, until W or the shortcut's modifier comes up.
    close_key_held: bool,
    task_menu: Option<(usize, Entity<FlyoutMenu>)>,
    confirm_reset: bool,
    show_snippet: bool,
    snippet_copied: bool,
    focus: FocusHandle,
    /// The language the toolbar was last fitted to, and the window's minimum width for it ([`toolbar_min_width`]).
    language: &'static str,
    min_width: f32,
}

#[derive(Default)]
struct OpenWindow(Option<WindowHandle<HotkeySettingsWindow>>);
impl Global for OpenWindow {}

/// `Width="680"` and `MinWidth="620"`.
const WIDTH: f32 = 680.0;
const MIN_WIDTH: f32 = 620.0;

/// The width `FitMinWidthToToolbar` gives the window for a toolbar whose text buttons' labels are `labels` wide:
/// `Math.Ceiling(Toolbar.DesiredSize.Width + ContentGrid.Margin.Left + ContentGrid.Margin.Right)`.
///
/// A text button (`Button.compact`) is its `StackPanel` (the 13px icon, 7 apart from the label, each rounded up) plus
/// 9px padding and a 1px border either side; the two move buttons are 34 wide. The toolbar's `Grid` has one more column
/// than there are buttons (the empty `*` one before Reset), 6 apart, inside the toolbar's 8px padding and 1px side
/// borders, and the content grid has 10px margins.
///
/// C# measures the toolbar when the window opens, before it has its display's scale, so every length rounds at 100%
/// whatever the scale: German is 744 wide at 100%, 930 device pixels (744 x 1.25) at 125% and 1116 at 150%, measured
/// on the reference (#1286), where rounding at 125% would make it 743.
fn toolbar_required_width(labels: &[f32]) -> f32 {
    // At 100% each label rounds up to a whole pixel and every other length is one already.
    let button = |text: f32| 13.0 + 7.0 + text.ceil() + 2.0 * 9.0 + 2.0 * 1.0;
    let buttons = labels.len() + 2;
    let toolbar = labels.iter().map(|w| button(*w)).sum::<f32>() + 2.0 * 34.0 + 6.0 * buttons as f32 + 2.0 * 8.0 + 2.0 * 1.0;
    toolbar + 2.0 * 10.0
}

/// [`toolbar_required_width`] for the labels the window shows in the current language, and the Wayland snippet button
/// when it has one.
fn toolbar_min_width(cx: &App) -> f32 {
    let shaper = sharex_ui::fonts::Shaper::new(cx);
    let font = sharex_ui::fonts::font(Theme::get(cx).font_family);
    let mut labels = vec![
        tr(m::HotkeySettingsWindow_Add),
        tr(m::HotkeySettingsWindow_Remove),
        tr(m::HotkeySettingsWindow_EditTask),
        tr(m::HotkeySettingsWindow_Duplicate),
        tr(m::HotkeySettingsWindow_ResetWithEllipsis),
    ];
    if crate::hotkeys::wayland_snippet_context(cx).is_some() {
        labels.push(tr(m::HotkeySettingsWindow_Snippet));
    }
    let widths: Vec<f32> = labels.iter().map(|l| shaper.width(l, &font, 13.0)).collect();
    toolbar_required_width(&widths)
}

pub fn open(cx: &mut App) {
    cx.default_global::<OpenWindow>();
    if let Some(handle) = cx.global::<OpenWindow>().0
        && handle.update(cx, |_, w, _| w.activate_window()).is_ok()
    {
        crate::platform::focus_own_window_in_compositor(tr(m::HotkeySettingsWindow_WindowTitle).to_string(), cx);
        return;
    }
    let Some(opening) = sharex_ui::single_window::begin("hotkey settings", cx) else { return };
    // `FitMinWidthToToolbar`: a language whose toolbar is wider than the window (German, Russian, French) raises the
    // minimum width to it, so the window opens that wide and never cuts the toolbar off or wraps it.
    let min_width = toolbar_min_width(cx).max(MIN_WIDTH);
    let bounds = sharex_ui::window_place::centered(None, gpui::size(px(WIDTH.max(min_width)), px(600.0)), cx);
    let title = SharedString::from(tr(m::HotkeySettingsWindow_WindowTitle));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions { title: Some(title.clone()), appears_transparent: false, traffic_light_position: None }),
        window_min_size: Some(gpui::size(px(min_width), px(480.0))),
        app_id: sharex_ui::window_icon::app_id(),
        ..Default::default()
    };
    let result = cx.open_window(options, move |window, cx| {
        // Kept as the window opens, so that a second request finds it open.
        cx.global_mut::<OpenWindow>().0 = window.window_handle().downcast();
        window.set_window_title(&title);
        window.on_window_should_close(cx, closing);
        // The root takes the focus back when the focused control goes (the reset question's buttons), so Escape
        // and Tab still reach the window.
        cx.new(|cx| {
            // Leaving the window ends a capture, as the button losing the focus does in C# (`OnHotkeyLostFocus`): the
            // Windows key reader would take the keys typed in the other window, and the hotkeys stay unregistered. A
            // Cmd released in another app never reaches this window, so it ends the close shortcut's hold too.
            cx.observe_window_activation(window, |v: &mut HotkeySettingsWindow, window, cx| {
                if !window.is_window_active() {
                    v.close_key_held = false;
                    v.stop_capture(None, cx);
                }
            })
            .detach();
            HotkeySettingsWindow { selected: None, capturing: None, capture_ended: None, seen_while_capturing: None, close_key_held: false, task_menu: None, confirm_reset: false, show_snippet: false, snippet_copied: false, focus: sharex_ui::focus::initial_focus(window, cx), language: sharex_l10n::language(), min_width }
        })
    });
    opening.detached(result, "hotkey settings window", cx);
}

/// Closing the window, by its caption's close button or Escape: the hotkeys are registered again and saved.
fn closing(_: &mut Window, cx: &mut App) -> bool {
    crate::hotkeys::register_all(cx);
    crate::watch_folders::sync(cx);
    AppState::get_mut(cx).save();
    crate::main_window::refresh(cx);
    true
}

/// The task menu of a hotkey (`OnTaskSelectorClick`) and of a hotkey's Task settings (`TaskMenu`): None, then a
/// submenu per category, each job a radio item checked when it is the one of `current`. "Capture specific monitor" is a
/// submenu of `screens`, so the job and its monitor are chosen together. `pick` runs with the chosen job and monitor.
pub(crate) fn job_entries(current: Option<&TaskSettings>, screens: &Rc<[ToastScreen]>, pick: impl Fn(HotkeyType, Option<CaptureMonitor>, &mut App) + 'static) -> Vec<FlyoutEntry> {
    let pick = Rc::new(pick);
    let screens = screens.clone();
    let saved = current.and_then(|t| t.capture_monitor.clone());
    let current = current.map(|t| t.job);
    let item = move |job: HotkeyType| {
        let pick = pick.clone();
        let (name, icon) = (sharex_core::text::hotkey_type_description(job), crate::menus::job_icon(job));
        let checked = current == Some(job);
        let entry = if job == HotkeyType::SpecificMonitor {
            let (screens, saved) = (screens.clone(), saved.clone());
            FlyoutEntry::parent(name, icon, move |_| {
                let choices = crate::task_settings::capture_monitor_choices(&screens, saved.as_ref());
                let chosen = checked.then(|| crate::task_settings::capture_monitor_index(&choices, saved.as_ref())).flatten();
                let entry = |(n, choice): (usize, crate::task_settings::CaptureMonitorChoice)| {
                    let pick = pick.clone();
                    FlyoutEntry::item(choice.title, "", move |cx| pick(job, choice.monitor.clone(), cx)).toggle(Toggle::Radio(chosen == Some(n)))
                };
                choices.into_iter().enumerate().map(entry).collect()
            })
        } else {
            FlyoutEntry::item(name, icon, move |cx| pick(job, None, cx))
        };
        entry.toggle(Toggle::Radio(checked))
    };
    let mut entries = vec![item(HotkeyType::None)];
    for category in [HotkeyCategory::Upload, HotkeyCategory::ScreenCapture, HotkeyCategory::ScreenRecord, HotkeyCategory::Tools, HotkeyCategory::Other] {
        // A job this platform can't run (D164) is left out, unless the hotkey already has it.
        let jobs: Vec<HotkeyType> =
            HotkeyType::ALL.iter().copied().filter(|j| j.category() == category && (crate::menus::job_offered(*j) || current == Some(*j))).collect();
        let item = item.clone();
        entries.push(FlyoutEntry::parent(category_name(category), "", move |_| jobs.iter().map(|j| item(*j)).collect()));
    }
    entries
}

/// A task's job, with the monitor it captures: "Capture specific monitor (Monitor 2)".
pub(crate) fn job_title(task: &TaskSettings) -> String {
    let name = sharex_core::text::hotkey_type_description(task.job);
    match task.job {
        HotkeyType::SpecificMonitor => format!("{name} ({})", crate::task_settings::capture_monitor_name(task.capture_monitor.as_ref())),
        _ => name.to_string(),
    }
}

/// The text of a hotkey's row: its description (`TaskSettings.ToString`), else [`job_title`].
fn row_title(task: &TaskSettings) -> String {
    if task.description.is_empty() { job_title(task) } else { task.display_name() }
}

/// `HotkeyType` category names (`EnumExtensions.HotkeyType_Category_*`).
pub(crate) fn category_name(c: HotkeyCategory) -> &'static str {
    match c {
        HotkeyCategory::Upload => tr(h::HotkeyType_Category_Upload),
        HotkeyCategory::ScreenCapture => tr(h::HotkeyType_Category_ScreenCapture),
        HotkeyCategory::ScreenRecord => tr(h::HotkeyType_Category_ScreenRecord),
        HotkeyCategory::Tools => tr(h::HotkeyType_Category_Tools),
        HotkeyCategory::Other => tr(h::HotkeyType_Category_Other),
        HotkeyCategory::None => "",
    }
}

/// `MoveSelected`: moves the hotkey at `index` one place, round from the first to the last and back. Its new place.
fn move_hotkey(list: &mut Vec<HotkeySettings>, index: usize, down: bool) -> usize {
    let len = list.len();
    if index >= len {
        return index;
    }
    let new = (index + if down { 1 } else { len - 1 }) % len;
    let hotkey = list.remove(index);
    list.insert(new, hotkey);
    new
}

fn hotkeys_changed(cx: &mut App) {
    crate::hotkeys::register_all(cx);
    // A hotkey's watch folders belong to it by its place in the list, which Remove, Duplicate and Move change.
    crate::watch_folders::sync(cx);
    crate::main_window::refresh(cx);
}

impl HotkeySettingsWindow {
    fn open_task_menu(&mut self, index: usize, cx: &mut Context<Self>) {
        self.stop_capture(None, cx);
        let entity = cx.entity();
        let close = entity.clone();
        let screens: Rc<[ToastScreen]> = crate::task_settings::toast_screens().into();
        // A plain `ContextMenu` (`OnTaskSelectorClick`), not the main window's compact menus: 34px items with padding
        // 12,8 and the accent on hover (#1436).
        let menu = cx.new(|_| {
            FlyoutMenu::context(
                format!("task-menu-{index}"),
                move |cx| {
                    let current = AppState::get(cx).hotkeys.hotkeys.get(index).map(|h| &h.task_settings);
                    let entity = entity.clone();
                    job_entries(current, &screens, move |job, monitor, cx| {
                        if let Some(h) = AppState::get_mut(cx).hotkeys.hotkeys.get_mut(index) {
                            h.task_settings.job = job;
                            h.task_settings.capture_monitor = monitor;
                        }
                        hotkeys_changed(cx);
                        entity.update(cx, |v, cx| {
                            v.task_menu = None;
                            cx.notify();
                        });
                    })
                },
                move |_, cx| {
                    close.update(cx, |v, cx| {
                        v.task_menu = None;
                        cx.notify();
                    })
                },
            )
        });
        self.task_menu = Some((index, menu));
        cx.notify();
    }

    /// Starts capturing a hotkey for a row (`ToggleCapture`): the hotkeys are unregistered meanwhile so the keys
    /// reach the window, and the pressed keys are read until a key that is not a modifier.
    fn toggle_capture(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selected = Some(index);
        // A click on a row is not the close shortcut's key repeat.
        self.close_key_held = false;
        if self.capturing == Some(index) {
            self.stop_capture(None, cx);
            return;
        }
        self.stop_capture(None, cx);
        self.capturing = Some(index);
        self.seen_while_capturing = None;
        if let Some(h) = AppState::get_mut(cx).hotkeys.hotkeys.get_mut(index) {
            h.hotkey_info = HotkeyInfo::default();
        }
        crate::hotkeys::unregister_all(cx);
        cx.notify();
        #[cfg(windows)]
        let messages = win_keys::KeyMessages::listen();
        #[cfg(windows)]
        cx.spawn(async move |this, cx| {
            let mut previous = win_keys::pressed_key();
            loop {
                cx.background_executor().timer(Duration::from_millis(15)).await;
                let still = this.update(cx, |v, _| v.capturing == Some(index)).unwrap_or(false);
                if !still {
                    break;
                }
                let state = win_keys::modifiers();
                let pressed = win_keys::pressed_key();
                // A key that went down and up between two polls is only in the window's messages.
                let new_key = pressed.filter(|k| Some(*k) != previous).map(|key| (key, state)).or(messages.take());
                previous = pressed;
                let _ = this.update(cx, |v, cx| {
                    if let Some((key, state)) = new_key {
                        // `OnHotkeyKeyDown` checks only the key: Escape clears the hotkey whatever the modifiers.
                        if key == 27 {
                            v.clear_and_stop_capture(Some(key), cx);
                            return;
                        }
                        v.apply_key(index, key, state, cx);
                    } else {
                        v.apply_key(index, 0, state, cx);
                    }
                });
            }
        })
        .detach();
    }

    /// Sets the hotkey from the keys held now; a key that is not a modifier completes it.
    fn apply_key(&mut self, index: usize, key: i32, (ctrl, shift, alt, win): (bool, bool, bool, bool), cx: &mut Context<Self>) {
        let info = HotkeyInfo { hotkey: InputKey::new(key, ctrl, shift, alt), win };
        let Some(current) = AppState::get(cx).hotkeys.hotkeys.get(index).map(|h| h.hotkey_info) else { return };
        // `get_mut` notifies every observer of the app state, so it is taken only for a change: the Windows reader
        // calls this every 15 ms while a hotkey is captured.
        if current != info {
            if let Some(h) = AppState::get_mut(cx).hotkeys.hotkeys.get_mut(index) {
                h.hotkey_info = info;
            }
            cx.notify();
        }
        if info.is_valid() {
            // Only the Windows key reader can end a capture before the window has seen the key.
            self.stop_capture(cfg!(windows).then_some(key), cx);
        }
    }

    /// Whether a key press with key code `code` is the one that ended the last capture, still on its way. Any key
    /// press uses up the check.
    fn take_ending_key(&mut self, code: Option<i32>) -> bool {
        self.capture_ended.take().is_some_and(|(t, key)| t.elapsed() < CAPTURE_KEY_GRACE && code == Some(key))
    }

    /// `ClearAndStopCapture`: Escape leaves the row without a hotkey, even with modifiers held.
    fn clear_and_stop_capture(&mut self, ended_by: Option<i32>, cx: &mut Context<Self>) {
        if let Some(h) = self.capturing.and_then(|index| AppState::get_mut(cx).hotkeys.hotkeys.get_mut(index)) {
            h.hotkey_info = HotkeyInfo::default();
        }
        self.stop_capture(ended_by, cx);
    }

    /// Ends the capture; `ended_by` is the key code that ended it, if a key did.
    fn stop_capture(&mut self, ended_by: Option<i32>, cx: &mut Context<Self>) {
        if let Some(index) = self.capturing.take() {
            self.capture_ended = ended_by.filter(|&key| self.seen_while_capturing != Some(key)).map(|key| (Instant::now(), key));
            if let Some(h) = AppState::get_mut(cx).hotkeys.hotkeys.get_mut(index)
                && h.hotkey_info.is_only_modifiers()
            {
                h.hotkey_info = HotkeyInfo::default();
            }
            hotkeys_changed(cx);
            cx.notify();
        }
    }

    /// `OnWindowKeyDown`: Escape closes the task menu, then the reset question, then the window. While a hotkey is
    /// being captured Escape is the capture's (`OnHotkeyKeyDown` clears the hotkey), and so is a key that just
    /// ended a capture (its default is prevented).
    ///
    /// Without the Windows key reader, the captured keys come from the window too ([`captured_key_code`]).
    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.capturing.is_none() && !window.default_prevented() {
            match escape::route(&e.keystroke.key, escape::blocked(window, cx), self.task_menu.is_some(), self.confirm_reset || self.show_snippet) {
                Escape::Ignore => {}
                Escape::ClosePopup => {
                    self.task_menu = None;
                    cx.notify();
                    return cx.stop_propagation();
                }
                Escape::CloseModal => {
                    if self.confirm_reset {
                        self.confirm_reset = false;
                    } else {
                        self.show_snippet = false;
                        self.snippet_copied = false;
                    }
                    cx.notify();
                    return cx.stop_propagation();
                }
                Escape::CloseWindow => {
                    escape::close_window(window, cx, closing);
                    return cx.stop_propagation();
                }
            }
        }
        let Some(index) = self.capturing else { return };
        let k = &e.keystroke;
        // `ClearAndStopCapture`, whatever the modifiers, also on Windows: the key reader polls and can miss a short
        // press.
        if k.key == "escape" {
            self.clear_and_stop_capture(None, cx);
            return;
        }
        if cfg!(windows) {
            return;
        }
        // GPUI leaves Shift out of a press that types a digit or symbol; the window still knows it is held.
        let shift = k.modifiers.shift || window.modifiers().shift;
        if let Some(code) = captured_key_code(&k.key, shift, is_us_layout(cx.keyboard_layout().id())) {
            self.apply_key(index, code, (k.modifiers.control, shift, k.modifiers.alt, k.modifiers.platform), cx);
        }
    }

    fn toolbar_button(&self, id: &'static str, icon_key: &'static str, label: &'static str, enabled: bool, cx: &mut Context<Self>, action: impl Fn(&mut Self, &mut Context<Self>) + 'static) -> gpui::Stateful<gpui::Div> {
        // `Button.compact` (height 34, padding 9,4), `StackPanel Spacing="7"`: the Actions toolbar editor's button.
        let p = Theme::get(cx).palette.clone();
        crate::actions_toolbar_editor::toolbar_button(id, icon_key, label, enabled, &p).when(enabled, |d| d.on_click(cx.listener(move |v, _, _, cx| action(v, cx))))
    }
}

impl Focusable for HotkeySettingsWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn failed_status_text(reason: Option<&str>) -> String {
    match reason {
        Some(reason) if !reason.trim().is_empty() => {
            tr(m::HotkeySettingsWindow_RegistrationFailedWithReason).replace("{0}", reason.trim())
        }
        _ => tr(m::HotkeySettingsWindow_RegistrationFailed).to_string(),
    }
}

/// What a hotkey row reports to screen readers: an option named after its task, with its hotkey read after it. The
/// C# rows are named after their type (`HotkeySettingsItem`), which tells nothing. The row the
/// keyboard is on claims the focus while the list has it (set by the caller).
fn row_a11y(task: &str, hotkey: &str, index: usize, selected: bool) -> sharex_ui::a11y::OptionA11y {
    sharex_ui::a11y::OptionA11y::new(task.to_string(), index, selected, false).description(hotkey.to_string())
}

/// A row's background: `Border.hotkey-item` takes `hover` selected and with the pointer over it, over the
/// `ListBoxItem`'s Fluent fill, which is `pressed` while a press on the row is held (it shows once the press is dragged
/// off the row; a press on the row itself selects it).
fn row_fill(selected: bool, over: bool, held: bool, hover: Rgba8, pressed: Rgba8) -> Option<Rgba8> {
    if selected || over {
        Some(hover)
    } else if held {
        Some(pressed)
    } else {
        None
    }
}

/// The hotkey button's padding (`Button.hotkey-capture`, 16 each side) and border (ShareX's `Button`, 1 each side).
const HOTKEY_BUTTON_CHROME: f32 = 2.0 * 16.0 + 2.0 * 1.0;
/// The column spacing in a row's hotkey cell and the status icon's width after it.
const HOTKEY_STATUS: f32 = 4.0 + 32.0;

/// How wide the hotkey buttons and the hotkey column are, from the widths of the rows' hotkey texts (as drawn: "Press a
/// hotkey" on the row being recorded) and of the "Hotkey" heading. The buttons share an `Auto` column
/// (`SharedSizeGroup="HotkeyButtonWidth"`), so they're as wide as the widest one (a button has no minimum width). The
/// heading and every row's hotkey cell share another (`HotkeyGroupWidth`); when the heading is the wider, a row's cell
/// keeps its button and status icon at their own widths and the rest of the column stays empty after them. Avalonia
/// rounds each desired width up to whole pixels.
fn hotkey_column_width(texts: impl IntoIterator<Item = f32>, heading: f32) -> (f32, f32) {
    let button = texts.into_iter().map(|w| w.ceil() + HOTKEY_BUTTON_CHROME).fold(None, |m: Option<f32>, w| Some(m.map_or(w, |m| m.max(w))));
    let column = button.map_or(0.0, |b| b + HOTKEY_STATUS).max(heading.ceil());
    (button.unwrap_or(0.0), column)
}

/// How wide `text` is in `family` at `size`, not rounded.
fn text_width(text: &str, family: &'static str, size: f32, window: &Window) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let run = gpui::TextRun { len: text.len(), font: sharex_ui::fonts::font(family), color: gpui::black(), background_color: None, underline: None, strikethrough: None };
    f32::from(window.text_system().layout_line(text, px(size), &[run], None).width)
}

impl Render for HotkeySettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        // The language changed while the window is open (C# relabels it only after a restart): the minimum width
        // follows the new toolbar, and the window widens when it no longer fits.
        if self.language != sharex_l10n::language() {
            self.language = sharex_l10n::language();
            self.min_width = toolbar_min_width(cx).max(MIN_WIDTH);
            let width = self.min_width;
            let viewport = window.viewport_size();
            cx.defer_in(window, move |_, window, _| {
                // Before the resize, which the old minimum would clamp. On X11 and macOS the window keeps
                // the minimum it opened with, and the toolbar wraps while it is narrower (below).
                sharex_ui::set_min_size(window, width, 480.0);
                if viewport.width < px(width) && !sharex_ui::size_to_content::is_compositor_sized(window) {
                    sharex_ui::native::resize_window(window, gpui::size(px(width), viewport.height));
                }
            });
        }
        // Narrower than the toolbar only after a language change on a platform that keeps the opening minimum. The
        // client size can be a device pixel under the logical width (Avalonia truncates it), which still fits.
        let toolbar_wraps = f32::from(window.viewport_size().width) < self.min_width - 1.0;
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let state = AppState::get(cx);
        let hotkeys: Vec<HotkeySettings> = state.hotkeys.hotkeys.clone();
        let disabled = state.config.disable_hotkeys;
        let has_selection = self.selected.is_some_and(|s| s < hotkeys.len());
        let can_move = has_selection && hotkeys.len() > 1;
        let wayland_snippet = crate::hotkeys::wayland_snippet_context(cx);
        let show_trigger_banner = wayland_snippet.as_ref().is_some_and(|ctx| ctx.trigger_only);

        // `ContentGrid`'s rows (toolbar, banner, list) as Avalonia places them at a scale (#1436): the banner's padding
        // rounds to even and its 34px button up, so it is 61 device pixels high at 125% (58 here before), and each row's
        // origin rounds from the unrounded sum of the rows above and the 5px spacings. The hotkey rows round the same way:
        // padding 4,3 to even and the 34px buttons up, 51 device pixels a row at 125% (50 here before).
        let scale = window.scale_factor();
        let round = |v: f32| sharex_ui::layout_round::round(v, scale);
        let button_height = sharex_ui::layout_round::round_up(34.0, scale);
        let grid_rows = window.use_keyed_state("hotkey-settings-rows", cx, |_, _| sharex_ui::layout_round::Measured::default()).read(cx).clone();
        grid_rows.set(2, 0.0);
        let row_gaps = grid_rows.gaps(3, 5.0, scale);

        // Toolbar: `Border.tool-panel.docked-top-toolbar` (padding 8, border 1,0,1,1, radius 0,0,4,4, spacing 6).
        let widths = window.use_keyed_state("hotkey-settings-toolbar", cx, |_, _| sharex_ui::layout_round::Measured::default()).read(cx).clone();
        let toolbar = div()
            .docked_top_toolbar(&p)
            .flex()
            .when(toolbar_wraps, |d| d.flex_wrap())
            .gap(px(6.0))
            // `Grid ColumnSpacing="6"`: each column starts at the widths and spacings before it, rounded.
            .child(div().flex().children(widths.row(
                vec![
                    self.toolbar_button("add", i::PLUS, tr(m::HotkeySettingsWindow_Add), true, cx, |v, cx| {
                        let list = &mut AppState::get_mut(cx).hotkeys.hotkeys;
                        list.push(HotkeySettings::new(HotkeyType::None, InputKey::NONE));
                        v.selected = Some(list.len() - 1);
                        cx.notify();
                    }).into_any_element(),
                    self.toolbar_button("remove", i::TRASH, tr(m::HotkeySettingsWindow_Remove), has_selection, cx, |v, cx| {
                        // A capture follows its row by index, so end it before the rows move (`RemoveSelected`).
                        v.stop_capture(None, cx);
                        if let Some(s) = v.selected.take() {
                            let list = &mut AppState::get_mut(cx).hotkeys.hotkeys;
                            if s < list.len() {
                                list.remove(s);
                            }
                            if !list.is_empty() {
                                v.selected = Some(s.min(list.len() - 1));
                            }
                            hotkeys_changed(cx);
                        }
                        cx.notify();
                    }).into_any_element(),
                    self.toolbar_button("edit", i::SETTINGS, tr(m::HotkeySettingsWindow_EditTask), has_selection, cx, |v, cx| {
                        if let Some(s) = v.selected {
                            crate::task_settings::open_for_hotkey(s, cx);
                        }
                    }).into_any_element(),
                    self.toolbar_button("duplicate", i::DUPLICATE, tr(m::HotkeySettingsWindow_Duplicate), has_selection, cx, |v, cx| {
                        v.stop_capture(None, cx);
                        if let Some(s) = v.selected {
                            let list = &mut AppState::get_mut(cx).hotkeys.hotkeys;
                            if let Some(copy) = list.get(s).map(HotkeySettings::duplicate) {
                                list.insert(s + 1, copy);
                                v.selected = Some(s + 1);
                                // The registrations go by index: the hotkeys below moved down one.
                                hotkeys_changed(cx);
                            }
                        }
                        cx.notify();
                    }).into_any_element(),
                    sharex_ui::controls::IconButton::new("move-up", i::CHEVRON_UP).size(34.0).icon_size(16.0).disabled(!can_move).tooltip(tr(m::HotkeySettingsWindow_MoveUp)).on_click({
                            let e = cx.entity();
                            move |_, _, cx| {
                                e.update(cx, |v, cx| {
                                    v.stop_capture(None, cx);
                                    if let Some(s) = v.selected {
                                        v.selected = Some(move_hotkey(&mut AppState::get_mut(cx).hotkeys.hotkeys, s, false));
                                        // The registrations go by index, so the two keys follow their tasks.
                                        hotkeys_changed(cx);
                                        cx.notify();
                                    }
                                })
                            }
                        }).into_any_element(),
                    sharex_ui::controls::IconButton::new("move-down", i::CHEVRON_DOWN).size(34.0).icon_size(16.0).disabled(!can_move).tooltip(tr(m::HotkeySettingsWindow_MoveDown)).on_click({
                            let e = cx.entity();
                            move |_, _, cx| {
                                e.update(cx, |v, cx| {
                                    v.stop_capture(None, cx);
                                    if let Some(s) = v.selected {
                                        v.selected = Some(move_hotkey(&mut AppState::get_mut(cx).hotkeys.hotkeys, s, true));
                                        hotkeys_changed(cx);
                                        cx.notify();
                                    }
                                })
                            }
                        }).into_any_element(),
                ],
                6.0,
                sharex_ui::border::scale(),
            )))
            // The `*` column before Reset: one more spacing either side of it, so Reset is at least 12 from Move down.
            // The window is never narrower than the whole row ([`toolbar_min_width`]), so it never wraps.
            .child(div().flex_1())
            .when(wayland_snippet.is_some(), |d| {
                d.child(
                    self.toolbar_button("compositor-snippet", i::CODE, tr(m::HotkeySettingsWindow_Snippet), true, cx, |v, cx| {
                        v.show_snippet = !v.show_snippet;
                        v.snippet_copied = false;
                        cx.notify();
                    })
                    .button_tip(tr(m::HotkeySettingsWindow_CompositorHotkeySnippet)),
                )
            })
            .child(self.toolbar_button("reset", i::RESET, tr(m::HotkeySettingsWindow_ResetWithEllipsis), true, cx, |v, cx| {
                v.confirm_reset = true;
                cx.notify();
            }));

        // The hotkey column is as wide as the widest hotkey button, or the heading ([`hotkey_column_width`]).
        let hotkey_texts: Vec<String> = hotkeys
            .iter()
            .enumerate()
            .map(|(index, hk)| if self.capturing == Some(index) { tr(m::HotkeySettingsWindow_PressAHotkey).to_string() } else { hk.hotkey_info.display() })
            .collect();
        let heading = tr(m::HotkeySettingsWindow_Hotkey).to_uppercase();
        let (hotkey_button, hotkey_column) = hotkey_column_width(hotkey_texts.iter().map(|t| text_width(t, theme.font_family, 13.0, window)), text_width(&heading, theme.font_family, 12.0, window));
        let hotkey_trailing = (hotkey_column - hotkey_button - HOTKEY_STATUS).max(0.0);
        // The `ListBox` is one tab stop: the arrow keys move the selection, and the buttons in a row are reached with
        // the pointer, not with Tab (`TabNavigation="Once"`).
        let focus = sharex_ui::focus::list_focus("hotkey-rows", window, cx);
        let scroll = sharex_ui::focus::keyed_scroll("hotkey-rows", window, cx);
        let ring = sharex_ui::focus::keyboard_focused(&focus, window, cx);
        let has_focus = focus.is_focused(window);
        let current = sharex_ui::focus::keyboard_item(self.selected, hotkeys.len());
        let view = cx.entity().downgrade();
        let to = scroll.clone();
        let select = move |n: usize, _: &mut Window, cx: &mut gpui::App| {
            to.scroll_to_item(n);
            let _ = view.update(cx, |v, cx| {
                v.selected = Some(n);
                cx.notify();
            });
        };
        let rows = sharex_ui::a11y::list_box(div().id("hotkey-rows"), hotkeys.len()).track_scroll(&scroll);
        let mut rows = sharex_ui::focus::list_keys(rows, &focus, hotkeys.len(), current, sharex_ui::focus::ListKind::Vertical, select).flex_1().overflow_y_scroll().flex().flex_col();
        // `Border.hotkey-item` takes `Control.Background.Hover` with the pointer over it and selected; the `ListBoxItem`
        // under it keeps Fluent's pressed fill (`list_medium`), which shows when a press on one of the row's buttons is
        // dragged off the row. Keyed by row, as the row elements are.
        let count = hotkeys.len();
        let pointer = sharex_ui::list_item::pointer("hotkey-rows", |k| k.parse::<usize>().is_ok_and(|i| i < count), window, cx);
        let hover = p.control_background_hover;
        let pressed = p.list_medium();
        for (index, hk) in hotkeys.iter().enumerate() {
            let selected = self.selected == Some(index);
            let focus = focus.clone();
            let job = hk.task_settings.job;
            let customized = !hk.task_settings.is_using_default_settings();
            let hotkey_text = hotkey_texts[index].clone();
            let status = crate::hotkeys::status(index, &hk.hotkey_info, job, cx);
            let (status_icon, status_color, status_text) = match status {
                crate::hotkeys::HotkeyStatus::Registered => (i::CIRCLE_CHECK, p.task_continue_border, tr(m::HotkeySettingsWindow_Registered).to_string()),
                crate::hotkeys::HotkeyStatus::Failed => {
                    let reason = crate::hotkeys::failure_reason(index, &hk.hotkey_info, job, cx);
                    (i::CIRCLE_X, p.task_cancel_border, failed_status_text(reason.as_deref()))
                }
                crate::hotkeys::HotkeyStatus::NotConfigured => (i::CIRCLE_DASHED, p.text_secondary, tr(m::HotkeySettingsWindow_NotConfigured).to_string()),
            };
            let title = row_title(&hk.task_settings);
            let task_selector = sharex_ui::a11y::name(button_frame(("task", index), &p, false, false), title.clone())
                .tab_stop(false)
                .flex_1()
                .min_w_0()
                .h(px(button_height))
                .px(px(8.0))
                .py(px(4.0))
                .flex()
                .items_center()
                .gap(px(7.0))
                .child(div().w(px(18.0)).flex().justify_center().child(icon(crate::menus::job_icon(job), 16.0, p.accent_icon)))
                .child(div().flex_1().whitespace_nowrap().overflow_hidden().child(title.clone()))
                .children(customized.then(|| {
                    div().id(("custom-mark", index)).flex().button_tip(tr(m::HotkeySettingsWindow_ThisTaskHasCustomSettings)).child(icon(i::EDIT, 14.0, p.accent_icon))
                }))
                .child(sharex_ui::controls::button_icon(i::CHEVRON_DOWN, 14.0, false, true, &p))
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.selected = Some(index);
                    v.open_task_menu(index, cx);
                }));
            let mut task_cell = div().relative().flex_1().min_w_0().flex().child(task_selector);
            if let Some((open, menu)) = &self.task_menu
                && *open == index
            {
                // `PlacementMode.BottomEdgeAlignedLeft`: flush under the button, at its left edge (#1436; 36px
                // left a 2px gap under the 34px button).
                task_cell = task_cell.child(Hanging::below(button_height, Align::Left).gap(0.0).place(menu.clone(), |placed| popup(placed).with_priority(3)));
            }
            let mut a11y = row_a11y(&title, &hotkey_text, index, selected);
            a11y.focused = has_focus && current == Some(index);
            let key = SharedString::from(index.to_string());
            let (over, held) = sharex_ui::list_item::pointer_at(&key, &pointer, window, cx);
            let view = cx.entity().downgrade();
            rows = rows.child(
                sharex_ui::focus::list_item(a11y.apply(div().id(("row", index))))
                    .relative()
                    .px(px(round(4.0)))
                    .py(px(round(3.0)))
                    .rounded(px(4.0))
                    .when_some(row_fill(selected, over, held, hover, pressed), |d, fill| d.bg(hsla(fill)))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    // The `ListBox` selects as the button goes down; a left press on one of the row's buttons is the
                    // button's (it takes the focus, `select_on_press` leaves it), and its click does what the button
                    // does. The row's pointer tracking still sees it, as the reference's `ListBoxItem` shows it pressed.
                    .map(|d| {
                        sharex_ui::focus::select_on_press(d, &focus, index, current, move |_, cx| {
                            let _ = view.update(cx, |v, cx| {
                                v.selected = Some(index);
                                cx.notify();
                            });
                        })
                    })
                    .child(sharex_ui::list_item::pointer_area(key, &pointer))
                    .child(task_cell)
                    .child(
                        sharex_ui::a11y::name(button_frame(("edit-row", index), &p, false, false), tr(m::HotkeySettingsWindow_EditTaskSettings))
                            .button_tip(tr(m::HotkeySettingsWindow_EditTaskSettings))
                            .tab_stop(false)
                            .size(px(button_height))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(sharex_ui::controls::button_icon(i::EDIT, 17.0, false, true, &p))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.selected = Some(index);
                                crate::task_settings::open_for_hotkey(index, cx);
                            })),
                    )
                    .child(
                        // Recording shows "Press a hotkey" on the button as it is: `Button.hotkey-capture` has no recording look.
                        sharex_ui::a11y::name(button_frame(("hotkey", index), &p, false, false), hotkey_text.clone())
                            .tab_stop(false)
                            .w(px(hotkey_button))
                            .h(px(button_height))
                            .px(px(16.0))
                            .py(px(4.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .whitespace_nowrap()
                            .text_color(hsla(p.text))
                            .child(hotkey_text)
                            .on_click(cx.listener(move |v, _, _, cx| v.toggle_capture(index, cx))),
                    )
                    .child(
                        sharex_ui::a11y::name(div().id(("status", index)), status_text.clone())
                            .w(px(32.0))
                            // The column's room beyond the button and the icon, when the heading is the wider.
                            .mr(px(hotkey_trailing))
                            .h(px(button_height))
                            .flex()
                            .items_center()
                            .justify_center()
                            .tip(SharedString::from(status_text))
                            .child(icon(status_icon, 19.0, status_color)),
                    )
                    .when(ring && current == Some(index), |d| d.child(sharex_ui::combo::focus_ring(&p))),
            );
        }
        let empty = hotkeys.is_empty();
        let list = div()
            .flex_1()
            .min_h_0()
            .p(px(8.0))
            .bg(hsla(p.background_panel))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .rounded(px(4.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .mx(px(4.0))
                    .mb(px(2.0))
                    .flex()
                    .gap(px(6.0))
                    .text_size(px(12.0))
                    .text_color(hsla(p.text_secondary))
                    .child(div().flex_1().child(tr(m::HotkeySettingsWindow_Task).to_uppercase()))
                    .child(div().w(px(hotkey_column)).flex_none().whitespace_nowrap().child(heading)),
            )
            // The list's `Grid.Row="1"`: the rows, and with no hotkey the empty state centred in the same cell, under
            // the column headings rather than over the whole panel.
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(rows.child(sharex_ui::list_item::exit_tracker(&pointer)).vertical_scroll_bar(&scroll, cx))
                    .when(empty, |d| {
                        d.child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap(px(8.0))
                                .child(icon(i::KEYBOARD, 42.0, p.text_secondary))
                                // A `TextBlock` line is rounded up to device pixels (18, not 17, for 13px Segoe UI).
                                .child(
                                    div()
                                        .line_height(px(sharex_ui::layout_round::round_up(theme.font_size * theme.line_height, window.scale_factor())))
                                        .child(tr(m::HotkeySettingsWindow_AddAHotkeyToCreateAWorkflow)),
                                ),
                        )
                    }),
            );

        let entity = cx.entity();
        let entity2 = cx.entity();
        div()
            .id("hotkey-settings")
            .track_focus(&self.focus)
            // While a hotkey is being captured, Tab is a key to capture.
            .when(self.capturing.is_none(), sharex_ui::focus::tab_navigation)
            // `OnHotkeyKeyDown` is a tunnel handler: while capturing, keys reach it before the focused capture
            // button, which would click itself on Enter or Space. The Windows key reader polls, so the key that
            // completes a hotkey can arrive just after the capture ended; that key is the capture's too.
            .capture_key_down(cx.listener(|v, e: &KeyDownEvent, window, _| {
                let code = gpui_key_code(&e.keystroke.key);
                if v.capturing.is_some() {
                    v.seen_while_capturing = code;
                    window.prevent_default();
                } else if v.take_ending_key(code) {
                    window.prevent_default();
                }
            }))
            // Tab is a binding, dispatched before the key listeners: a Tab that ended a capture is not navigation.
            .capture_action(cx.listener(|v, _: &sharex_ui::focus::FocusNextControl, _, cx| {
                if v.take_ending_key(Some(9)) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|v, _: &sharex_ui::focus::FocusPreviousControl, _, cx| {
                if v.take_ending_key(Some(9)) {
                    cx.stop_propagation();
                }
            }))
            // The close-window shortcut (Cmd+W on macOS, #1531) is a binding too: while capturing it is the hotkey
            // being set, and it never reaches the key listeners, so it is applied here. Held down, it repeats after
            // the capture has ended; those repeats are still the hotkey's, not a request to close the window.
            .capture_action(cx.listener(|v, _: &sharex_ui::close_shortcut::CloseWindow, _, cx| {
                match close_shortcut_use(v.capturing, v.close_key_held) {
                    CloseShortcutUse::SetHotkey(index) => {
                        v.seen_while_capturing = Some(KEY_W);
                        v.close_key_held = true;
                        v.apply_key(index, KEY_W, (false, false, false, true), cx);
                    }
                    CloseShortcutUse::Repeat => {}
                    CloseShortcutUse::Close => return,
                }
                cx.stop_propagation();
            }))
            .capture_key_up(cx.listener(|v, e: &gpui::KeyUpEvent, _, _| {
                if e.keystroke.key.eq_ignore_ascii_case("w") {
                    v.close_key_held = false;
                }
            }))
            // AppKit may keep a Cmd shortcut's key-up from the window, so letting go of Cmd ends the hold too.
            .on_modifiers_changed(cx.listener(|v, e: &gpui::ModifiersChangedEvent, _, _| {
                if !e.modifiers.platform && !e.modifiers.control {
                    v.close_key_held = false;
                }
            }))
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .relative()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .child(
                div()
                    .size_full()
                    .px(px(10.0))
                    .pb(px(10.0))
                    .flex()
                    .flex_col()
                    // `RowSpacing="5"`: each row's origin rounds from the unrounded sum (#1436).
                    .child(div().relative().child(toolbar).child(grid_rows.probe(0, false)))
                    // The grid keeps its 5px row spacing around the hidden banner row.
                    .when(!disabled && !show_trigger_banner, |d| d.child(div().relative().mt(px(row_gaps[0])).h(px(0.0)).child(grid_rows.probe(1, false))))
                    .when(disabled, |d| {
                        let entity = cx.entity();
                        d.child(
                            div().relative().mt(px(row_gaps[0])).child(grid_rows.probe(1, false)).child(
                            div()
                                // Padding 8,6 to the nearest device pixel (halves to even), as Avalonia rounds it.
                                .px(px(round(8.0)))
                                .py(px(round(6.0)))
                                .bg(hsla(p.control_background))
                                .scaled_border(1.0)
                                .border_color(hsla(p.task_cancel_border))
                                .rounded(px(4.0))
                                .flex()
                                .items_center()
                                .gap(px(9.0))
                                .child(icon(i::WARNING, 18.0, p.task_cancel_border))
                                .child(div().flex_1().child(tr(m::HotkeySettingsWindow_GlobalHotkeysAreCurrentlyDisabled)))
                                // This window's `Button.compact` is 34 tall with padding 9,4 (the settings windows' is 32, 10,4).
                                .child(
                                    sharex_ui::form::compact_button("enable-hotkeys", tr(m::HotkeySettingsWindow_EnableHotkeys), true, &p, move |_, cx| {
                                        // `EnableHotkeys`: `TaskHelpers.ToggleHotkeys(false)`, which registers them again.
                                        entity.update(cx, |v, cx| v.stop_capture(None, cx));
                                        crate::hotkeys::set_disabled(false, cx);
                                    })
                                    .h(px(button_height))
                                    .px(px(9.0)),
                                ),
                            ),
                        )
                    })
                    .when_some(wayland_snippet.as_ref().filter(|ctx| ctx.trigger_only), |d, ctx| {
                        let e = cx.entity();
                        d.child(
                            // Under the disabled banner when both show: a plain 5px gap, and that banner is the measured row.
                            div().relative().mt(px(if disabled { round(5.0) } else { row_gaps[0] })).when(!disabled, |d| d.child(grid_rows.probe(1, false))).child(
                            div()
                                .id("wayland-trigger-banner")
                                .px(px(round(8.0)))
                                .py(px(round(6.0)))
                                .bg(hsla(p.control_background))
                                .scaled_border(1.0)
                                .border_color(hsla(p.border))
                                .rounded(px(4.0))
                                .flex()
                                .items_center()
                                .gap(px(9.0))
                                .child(icon(i::INFO, 18.0, p.accent_icon))
                                .child(
                                    div()
                                        .flex_1()
                                        .font_weight(FontWeight::NORMAL)
                                        .child(tr(m::HotkeySettingsWindow_GlobalShortcutsUseCompositorBindings).replace("{0}", ctx.compositor.name())),
                                )
                                .child(
                                    sharex_ui::form::compact_button("banner-compositor-snippet", tr(m::HotkeySettingsWindow_CompositorSnippet), true, &p, move |_, cx| {
                                        e.update(cx, |v, cx| {
                                            v.show_snippet = true;
                                            v.snippet_copied = false;
                                            cx.notify();
                                        });
                                    })
                                    .h(px(button_height))
                                    .px(px(9.0)),
                                ),
                            ),
                        )
                    })
                    .child(div().flex_1().min_h_0().mt(px(row_gaps[1])).flex().flex_col().child(list)),
            )
            .when(self.task_menu.is_some(), |d| {
                d.child(dismiss_layer(sharex_ui::dismiss::Kind::ContextMenu, move |_, cx| {
                    entity.update(cx, |v, cx| {
                        v.task_menu = None;
                        cx.notify();
                    })
                }))
            })
            .when(self.confirm_reset, |d| {
                let e1 = entity2.clone();
                let e2 = entity2.clone();
                d.child(
                    sharex_ui::focus::modal_scope(div()).absolute().inset_0().bg(hsla(p.overlay_modal)).flex().items_center().justify_center().child(
                        div()
                            .id("reset-dialog")
                            .occlude()
                            .w(px(390.0))
                            .p(px(18.0))
                            .bg(hsla(p.background_panel))
                            .scaled_border(1.0)
                            .border_color(hsla(p.border))
                            .rounded(px(4.0))
                            .flex()
                            .flex_col()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(icon(i::RESET, 20.0, p.accent_icon))
                                    .child(div().text_size(px(15.0)).child(tr(m::HotkeySettingsWindow_ResetHotkeysQuestion))),
                            )
                            .child(div().font_weight(FontWeight::NORMAL).child(sharex_ui::line_text::wrapping(tr(m::HotkeySettingsWindow_ResetHotkeysDescription))))
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .gap(px(8.0))
                                    .child(sharex_ui::a11y::name(sharex_ui::dialog::button("reset-cancel", &p), tr(m::HotkeySettingsWindow_Cancel)).child(tr(m::HotkeySettingsWindow_Cancel)).on_click(move |_, _, cx| {
                                        e1.update(cx, |v, cx| {
                                            v.confirm_reset = false;
                                            cx.notify();
                                        })
                                    }))
                                    .child(
                                        sharex_ui::a11y::button(div().id("reset-confirm"), tr(m::HotkeySettingsWindow_Reset))
                                            .h(px(40.0))
                                            .px(px(10.0))
                                            .flex()
                                            .items_center()
                                            .rounded(px(4.0))
                                            .bg(hsla(p.task_cancel_background))
                                            .scaled_border(1.0)
                                            .border_color(hsla(p.task_cancel_border))
                                            .text_color(hsla(p.task_foreground))
                                            .hover(|s| s.bg(hsla(p.task_cancel_border)))
                                            .map(|d| sharex_ui::focus::tab_stop(d, true, &p))
                                            .child(tr(m::HotkeySettingsWindow_Reset))
                                            .on_click(move |_, _, cx| {
                                                e2.update(cx, |v, cx| v.stop_capture(None, cx));
                                                AppState::get_mut(cx).hotkeys.hotkeys = default_hotkeys();
                                                hotkeys_changed(cx);
                                                e2.update(cx, |v, cx| {
                                                    v.confirm_reset = false;
                                                    v.selected = None;
                                                    cx.notify();
                                                })
                                            }),
                                    ),
                            ),
                    ),
                )
            })
            .when_some(self.show_snippet.then_some(wayland_snippet).flatten(), |d, ctx| {
                let snippet = crate::hotkey_snippets::build_snippet(&hotkeys, &ctx.compositor);
                let snippet_for_copy = snippet.clone();
                let title = tr(m::HotkeySettingsWindow_CompositorHotkeySnippetFor).replace("{0}", crate::hotkey_snippets::compositor_label(&ctx.compositor));
                let snippet_scroll = sharex_ui::focus::keyed_scroll("hotkey-snippet", window, cx);
                let e_copy = cx.entity();
                let e_close = cx.entity();
                let mut footer = div().flex().items_center().justify_end().gap(px(8.0));
                if self.snippet_copied {
                    footer = footer.child(div().text_size(px(12.0)).font_weight(FontWeight::NORMAL).text_color(hsla(p.text_secondary)).child(tr(m::HotkeySettingsWindow_Copied)));
                }
                d.child(
                    sharex_ui::focus::modal_scope(div()).absolute().inset_0().bg(hsla(p.overlay_modal)).flex().items_center().justify_center().child(
                        div()
                            .id("compositor-snippet-dialog")
                            .occlude()
                            .w(px(560.0))
                            .max_h(px(440.0))
                            .p(px(18.0))
                            .bg(hsla(p.background_panel))
                            .scaled_border(1.0)
                            .border_color(hsla(p.border))
                            .rounded(px(4.0))
                            .flex()
                            .flex_col()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(icon(i::CODE, 20.0, p.accent_icon))
                                    .child(div().text_size(px(15.0)).child(title)),
                            )
                            .child(
                                div()
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(hsla(p.text_secondary))
                                    .child(tr(m::HotkeySettingsWindow_CopyTheseBindings)),
                            )
                            .child(
                                div()
                                    .id("snippet-scroll")
                                    .min_h(px(72.0))
                                    .max_h(px(230.0))
                                    .p(px(10.0))
                                    .bg(hsla(p.control_background))
                                    .scaled_border(1.0)
                                    .border_color(hsla(p.border))
                                    .rounded(px(4.0))
                                    .track_scroll(&snippet_scroll)
                                    .overflow_scroll()
                                    .vertical_scroll_bar(&snippet_scroll, cx)
                                    .child(
                                        div()
                                            .text_font(sharex_ui::fonts::monospace())
                                            .text_size(px(12.0))
                                            .line_height(px(16.0))
                                            .font_weight(FontWeight::NORMAL)
                                            .text_color(hsla(p.text))
                                            .flex()
                                            .flex_col()
                                            .children(snippet.lines().map(|line| {
                                                if line.is_empty() {
                                                    div().h(px(16.0)).into_any_element()
                                                } else {
                                                    div().whitespace_nowrap().child(SharedString::from(line.to_string())).into_any_element()
                                                }
                                            })),
                                    ),
                            )
                            .child(
                                footer
                                    .child(
                                        sharex_ui::a11y::name(sharex_ui::dialog::button("snippet-copy", &p), tr(m::HotkeySettingsWindow_Copy))
                                            .child(tr(m::HotkeySettingsWindow_Copy))
                                            .on_click(move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(snippet_for_copy.clone()));
                                                e_copy.update(cx, |v, cx| {
                                                    v.snippet_copied = true;
                                                    cx.notify();
                                                });
                                            }),
                                    )
                                    .child(
                                        sharex_ui::a11y::name(sharex_ui::dialog::button("snippet-close", &p), tr(m::HotkeySettingsWindow_Close))
                                            .child(tr(m::HotkeySettingsWindow_Close))
                                            .on_click(move |_, _, cx| {
                                                e_close.update(cx, |v, cx| {
                                                    v.show_snippet = false;
                                                    v.snippet_copied = false;
                                                    cx.notify();
                                                });
                                            }),
                                    ),
                            ),
                    ),
                )
            })
    }
}

/// GPUI key names to Windows Forms key codes, for platforms without the Windows key reader.
fn gpui_key_code(key: &str) -> Option<i32> {
    let code = match key {
        "escape" => 27,
        "space" => 32,
        "backspace" => 8,
        "enter" => 13,
        "tab" => 9,
        "up" => 38,
        "down" => 40,
        "left" => 37,
        "right" => 39,
        "home" => 36,
        "end" => 35,
        "pageup" => 33,
        "pagedown" => 34,
        "insert" => 45,
        "delete" => 46,
        // XKB reports Print Screen as Print, or Sys_Req with Alt held.
        "print" | "sys_req" => InputKey::PRINT_SCREEN,
        k if k.len() == 1 => {
            let c = k.chars().next()?.to_ascii_uppercase();
            if c.is_ascii_alphanumeric() { c as i32 } else { return None }
        }
        k if k.starts_with('f') => 111 + k[1..].parse::<i32>().ok().filter(|n| (1..=24).contains(n))?,
        _ => return None,
    };
    Some(code)
}

/// [`gpui_key_code`], and the digit and punctuation keys that GPUI names by the symbol they type: `!` is Shift+1. Which
/// key types a symbol is only known on a US layout. On another one, the punctuation typed without Shift still works on
/// Linux, where hotkeys register by the symbol; macOS registers the key at the symbol's place on a US keyboard.
fn captured_key_code(key: &str, shift: bool, us_layout: bool) -> Option<i32> {
    const SYMBOLS: [(&str, &str, i32); 21] = [
        ("0", ")", 48),
        ("1", "!", 49),
        ("2", "@", 50),
        ("3", "#", 51),
        ("4", "$", 52),
        ("5", "%", 53),
        ("6", "^", 54),
        ("7", "&", 55),
        ("8", "*", 56),
        ("9", "(", 57),
        (";", ":", 186),
        ("=", "+", 187),
        (",", "<", 188),
        ("-", "_", 189),
        (".", ">", 190),
        ("/", "?", 191),
        ("`", "~", 192),
        ("[", "{", 219),
        ("\\", "|", 220),
        ("]", "}", 221),
        ("'", "\"", 222),
    ];
    gpui_key_code(key).or_else(|| {
        if !us_layout && (shift || cfg!(target_os = "macos")) {
            return None;
        }
        SYMBOLS.iter().find(|(plain, shifted, _)| key == if shift { *shifted } else { *plain }).map(|k| k.2)
    })
}

/// Whether a keyboard layout types the symbols of a US keyboard: by its name in XKB (`English (US)` and its variants)
/// or its id on macOS.
fn is_us_layout(id: &str) -> bool {
    id.starts_with("English (US") || matches!(id.strip_prefix("com.apple.keylayout."), Some("US" | "ABC" | "USExtended" | "USInternational-PC"))
}

/// The Windows key reader: the keys held now, polled, and the presses in the window's messages
/// ([`win_keys::KeyMessages`]). Polling alone misses a key that is up again before the next poll. Pause always is (the keyboard sends its press and
/// release together), and so are keys some keyboards send from an Fn layer, often Scroll Lock and Print Screen.
/// GPUI has no name for those three, so its key events don't report them either.
#[cfg(windows)]
mod win_keys {
    use std::cell::Cell;
    use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyState};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION, HHOOK, MSG, PM_REMOVE, WH_GETMESSAGE, WM_KEYDOWN, WM_KEYUP,
        WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    /// `Keys.Cancel`, which Windows reports for Ctrl+Pause.
    const CANCEL: i32 = 3;
    const PAUSE: i32 = 19;

    /// Ctrl, Shift, Alt, Windows.
    type Modifiers = (bool, bool, bool, bool);

    fn down(vk: i32) -> bool {
        (unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000) != 0
    }

    fn modifiers_from(down: impl Fn(i32) -> bool) -> Modifiers {
        (down(0x11), down(0x10), down(0x12), down(0x5B) || down(0x5C))
    }

    pub fn modifiers() -> Modifiers {
        modifiers_from(down)
    }

    /// Whether a key code is a key a hotkey can end with: not a modifier or a mouse button.
    fn is_key(vk: i32) -> bool {
        matches!(vk, 0x08..0xFF) && !matches!(vk, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
    }

    /// The pressed key that is not a modifier or a mouse button.
    pub fn pressed_key() -> Option<i32> {
        (0x08..0xFF).find(|vk| is_key(*vk) && down(*vk))
    }

    thread_local! {
        /// The first key press the hook saw since [`KeyMessages::take`].
        static PRESS: Cell<Option<(i32, Modifiers)>> = const { Cell::new(None) };
    }

    /// The key a keyboard message presses. Key repeats are not presses. Print Screen counts when it comes up: Windows
    /// sends no message when it goes down.
    pub(super) fn message_key(message: u32, vk: i32, lparam: LPARAM) -> Option<i32> {
        let pressed = match message {
            WM_KEYDOWN | WM_SYSKEYDOWN => lparam & (1 << 30) == 0,
            WM_KEYUP | WM_SYSKEYUP => vk == super::InputKey::PRINT_SCREEN,
            _ => false,
        };
        let key = if vk == CANCEL { PAUSE } else { vk };
        // An input method takes the key as `VK_PROCESSKEY` (229), and typed text can come as `VK_PACKET` (231): neither
        // says which key it was.
        (pressed && is_key(key) && !matches!(key, 229 | 231)).then_some(key)
    }

    /// `WH_GETMESSAGE`: sees each message as the thread takes it from its queue.
    unsafe extern "system" fn on_message(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 && wparam as u32 & PM_REMOVE != 0 && lparam != 0 {
            // SAFETY: for `HC_ACTION`, `lparam` points to the message for the length of the call.
            let message = unsafe { &*(lparam as *const MSG) };
            if let Some(key) = message_key(message.message, message.wParam as i32, message.lParam) {
                // The keys as they were at this message, however late it is read.
                let modifiers = modifiers_from(|vk| unsafe { GetKeyState(vk) } < 0);
                let _ = PRESS.try_with(|press| press.set(press.get().or(Some((key, modifiers)))));
            }
        }
        unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
    }

    /// Reads the key presses sent to this thread's windows until it is dropped.
    pub struct KeyMessages(HHOOK);

    impl KeyMessages {
        pub fn listen() -> Self {
            PRESS.set(None);
            // SAFETY: a hook on this thread only, with a procedure that lives as long as the program.
            let hook = unsafe { SetWindowsHookExW(WH_GETMESSAGE, Some(on_message), std::ptr::null_mut(), GetCurrentThreadId()) };
            if hook.is_null() {
                log::warn!("hotkey capture cannot read key messages: {}", std::io::Error::last_os_error());
            }
            Self(hook)
        }

        /// The first key pressed since the last call, with the modifiers held then.
        pub fn take(&self) -> Option<(i32, Modifiers)> {
            PRESS.take()
        }
    }

    impl Drop for KeyMessages {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { UnhookWindowsHookEx(self.0) };
            }
        }
    }
}

/// What the close-window shortcut does in Hotkey settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CloseShortcutUse {
    /// It is the hotkey being set on the row `.0`.
    SetHotkey(usize),
    /// A key repeat of the shortcut that set a hotkey: ignored.
    Repeat,
    /// It closes the window.
    Close,
}

/// [`CloseShortcutUse`] while the row `capturing` takes a hotkey, and with the shortcut that set one still held.
fn close_shortcut_use(capturing: Option<usize>, close_key_held: bool) -> CloseShortcutUse {
    match capturing {
        Some(index) => CloseShortcutUse::SetHotkey(index),
        None if close_key_held => CloseShortcutUse::Repeat,
        None => CloseShortcutUse::Close,
    }
}

#[cfg(test)]
mod tests {
    use super::{close_shortcut_use, hotkey_column_width, row_a11y, row_fill, toolbar_required_width, CloseShortcutUse, row_title, CaptureMonitor, HotkeyType, TaskSettings};
    use sharex_theme::Rgba8;

    #[test]
    fn a_hotkey_moves_round_the_ends() {
        let mut list: Vec<super::HotkeySettings> = (0..3).map(|_| Default::default()).collect();
        let ids: Vec<_> = list.iter().map(|h| h.id()).collect();
        let order = |list: &[super::HotkeySettings]| list.iter().map(|h| ids.iter().position(|id| *id == h.id()).unwrap()).collect::<Vec<_>>();
        assert_eq!(super::move_hotkey(&mut list, 0, false), 2);
        assert_eq!(order(&list), [1, 2, 0]);
        assert_eq!(super::move_hotkey(&mut list, 2, true), 0);
        assert_eq!(order(&list), [0, 1, 2]);
        assert_eq!(super::move_hotkey(&mut list, 0, true), 1);
        assert_eq!(order(&list), [1, 0, 2]);
    }

    #[test]
    fn gpui_captures_print_screen_and_alt_print_screen() {
        for key in ["print", "sys_req"] {
            assert_eq!(super::gpui_key_code(key), Some(super::InputKey::PRINT_SCREEN));
        }
    }

    #[test]
    fn digits_and_punctuation_are_captured_by_the_symbol_they_type() {
        use super::captured_key_code as code;
        assert_eq!((code("1", false, true), code("!", true, true)), (Some(49), Some(49)));
        assert_eq!((code(",", false, true), code("<", true, true)), (Some(188), Some(188)));
        assert_eq!((code("\\", false, true), code("|", true, true)), (Some(220), Some(220)));
        // A symbol a US keyboard types another way is another layout's.
        assert_eq!((code("&", false, true), code("/", true, true)), (None, None));
        // Shift+2 on a German keyboard, and Shift+1 on a French one, which types the digit.
        assert_eq!(code("\"", true, false), None);
        assert_eq!(code("1", true, false), Some(49));
        assert_eq!(code("-", false, false), (!cfg!(target_os = "macos")).then_some(189));
        // Every symbol's key can be registered and has a name.
        for key in ["0", ";", "=", ",", "-", ".", "/", "`", "[", "\\", "]", "'"] {
            let info = super::HotkeyInfo { hotkey: super::InputKey::new(code(key, false, true).unwrap(), true, false, false), win: false };
            assert!(info.is_valid() && !info.display().is_empty(), "{key}");
        }
    }

    #[test]
    fn us_layouts_are_known_by_name() {
        for id in ["English (US)", "English (US, intl., with dead keys)", "com.apple.keylayout.US", "com.apple.keylayout.ABC"] {
            assert!(super::is_us_layout(id), "{id}");
        }
        for id in ["", "German", "English (UK)", "English (Dvorak)", "com.apple.keylayout.British"] {
            assert!(!super::is_us_layout(id), "{id}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn key_messages_give_the_keys_polling_misses() {
        use super::win_keys::message_key;
        use windows_sys::Win32::UI::WindowsAndMessaging::{WM_CHAR, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP};
        let (repeat, up) = (1 << 30, 0b11 << 30);
        assert_eq!(message_key(WM_KEYDOWN, 19, 0), Some(19));
        assert_eq!(message_key(WM_KEYDOWN, 145, 0), Some(145));
        assert_eq!(message_key(WM_SYSKEYDOWN, 145, 0), Some(145));
        // Ctrl+Pause comes as Cancel, and is still the Pause key.
        assert_eq!(message_key(WM_KEYDOWN, 3, 0), Some(19));
        // Print Screen has a message only when it comes up; every other key counts when it goes down.
        assert_eq!(message_key(WM_KEYUP, 44, up), Some(44));
        assert_eq!(message_key(WM_SYSKEYUP, 44, up), Some(44));
        assert_eq!(message_key(WM_KEYUP, 19, up), None);
        // Repeats, modifiers, keys taken by an input method and other messages.
        assert_eq!(message_key(WM_KEYDOWN, 145, repeat), None);
        for vk in [16, 17, 18, 91, 92, 160, 165, 229, 231] {
            assert_eq!(message_key(WM_KEYDOWN, vk, 0), None, "{vk}");
        }
        assert_eq!(message_key(WM_CHAR, 65, 0), None);
    }

    /// A press and release that are both over before anything polls the keyboard.
    #[cfg(windows)]
    #[test]
    fn a_press_already_over_is_read_from_the_messages() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE, PM_REMOVE, WM_KEYDOWN, WM_KEYUP};
        let thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        let mut peek = |remove| unsafe { PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, remove) != 0 };
        // The first call gives the thread its message queue.
        peek(PM_NOREMOVE);
        let messages = super::win_keys::KeyMessages::listen();
        for key in [19, 145] {
            assert_ne!(unsafe { PostThreadMessageW(thread, WM_KEYDOWN, key, 1) }, 0);
            assert_ne!(unsafe { PostThreadMessageW(thread, WM_KEYUP, key, 0b11 << 30) }, 0);
            while peek(PM_REMOVE) {}
            assert_eq!(messages.take().map(|(key, _)| key), Some(key as i32));
            assert_eq!(messages.take(), None);
        }
        // Dropped, it reads no more.
        drop(messages);
        assert_ne!(unsafe { PostThreadMessageW(thread, WM_KEYDOWN, 19, 1) }, 0);
        while peek(PM_REMOVE) {}
        assert_eq!(super::win_keys::KeyMessages::listen().take(), None);
    }

    /// Cmd+W while a row takes a hotkey sets it; held down, its repeats don't close the window until it comes up.
    #[test]
    fn a_held_close_shortcut_that_set_a_hotkey_does_not_close_the_window() {
        assert_eq!(close_shortcut_use(Some(2), false), CloseShortcutUse::SetHotkey(2));
        assert_eq!(close_shortcut_use(Some(2), true), CloseShortcutUse::SetHotkey(2));
        assert_eq!(close_shortcut_use(None, true), CloseShortcutUse::Repeat);
        assert_eq!(close_shortcut_use(None, false), CloseShortcutUse::Close);
    }

    #[test]
    fn the_window_is_as_wide_as_the_toolbar_as_the_reference_measures_it() {
        // German on the reference at 100% (#1286): labels 67, 56, 123, 65 and 85 wide once rounded up make buttons of
        // 107, 96, 163, 105 and 125, and the window opens 744 wide. A label a fraction wide takes the next pixel.
        assert_eq!(toolbar_required_width(&[66.2, 55.9, 122.01, 65.0, 84.5]), 744.0);
        // The Wayland snippet button adds its width and one more spacing.
        assert_eq!(toolbar_required_width(&[67.0, 56.0, 123.0, 65.0, 85.0, 50.0]), 744.0 + 90.0 + 6.0);
    }

    #[test]
    fn a_rows_fill_follows_selection_pointer_and_a_held_press() {
        let (hover, pressed) = (Rgba8::rgb(0x3A3A3A), Rgba8::rgb(0x505050));
        // At rest, with the pointer over it, selected (measured 36 / 58 / 58 on the reference, dark).
        assert_eq!(row_fill(false, false, false, hover, pressed), None);
        assert_eq!(row_fill(false, true, false, hover, pressed), Some(hover));
        assert_eq!(row_fill(true, false, false, hover, pressed), Some(hover));
        // A press on one of its buttons: the pointer-over fill while on the row, Fluent's pressed fill (80) dragged off.
        assert_eq!(row_fill(false, true, true, hover, pressed), Some(hover));
        assert_eq!(row_fill(false, false, true, hover, pressed), Some(pressed));
        // A selected row hides the pressed fill.
        assert_eq!(row_fill(true, false, true, hover, pressed), Some(hover));
    }

    #[test]
    fn the_hotkey_column_fits_the_widest_button_and_the_heading() {
        // Every hotkey "None" (29.6px of text): 30 + 32 padding + 2 border = 64, then 4 + 32 for the status icon.
        assert_eq!(hotkey_column_width([29.6, 29.6], 48.2), (64.0, 100.0));
        // A long hotkey widens every row's column; the row being recorded counts with its "Press a hotkey" text.
        assert_eq!(hotkey_column_width([29.6, 190.1, 88.0], 48.2), (191.0 + 34.0, 191.0 + 34.0 + 36.0));
        // With no rows the heading alone sizes it.
        assert_eq!(hotkey_column_width([], 48.2), (0.0, 49.0));
        // The heading wins when it's wider than every row's cell; the buttons keep their own width.
        assert_eq!(hotkey_column_width([1.0], 120.0), (35.0, 120.0));
    }

    #[test]
    fn the_task_menu_chooses_the_monitor_with_the_job_and_the_row_names_it() {
        let monitor = CaptureMonitor { device_name: r"\\.\DISPLAY2".into(), ..Default::default() };
        let mut task = TaskSettings { capture_monitor: Some(monitor), ..TaskSettings::for_job(HotkeyType::SpecificMonitor) };
        assert_eq!(row_title(&task), "Capture specific monitor (Monitor 2)");
        task.capture_monitor = None;
        assert_eq!(row_title(&task), "Capture specific monitor (Primary monitor)");
        // The name a workflow is run by (`-workflow`) stays as it is.
        assert_eq!(task.display_name(), "Capture specific monitor");
        task.description = "Left screen".into();
        assert_eq!(row_title(&task), "Left screen");
        assert_eq!(row_title(&TaskSettings::for_job(HotkeyType::ActiveMonitor)), "Capture active monitor");
    }

    #[test]
    fn a_row_is_named_after_its_task_with_its_hotkey_after_it() {
        let a11y = row_a11y("Capture region", "Ctrl + Print Screen", 2, true);
        assert_eq!((a11y.name.as_ref(), a11y.description.as_deref()), ("Capture region", Some("Ctrl + Print Screen")));
        assert_eq!((a11y.index, a11y.selected, a11y.focused), (2, true, false));
    }

    /// Cmd+W taken by a capture (#1531) sets the same key as a W pressed on any other platform.
    #[test]
    fn the_close_shortcut_captured_is_the_w_key() {
        assert_eq!(super::gpui_key_code("w"), Some(super::KEY_W));
    }

    #[test]
    fn failed_status_text_includes_reason_when_available() {
        assert_eq!(super::failed_status_text(None), "Registration failed");
        assert_eq!(super::failed_status_text(Some("   ")), "Registration failed");
        assert_eq!(
            super::failed_status_text(Some("Already in use by another application or hotkey")),
            "Registration failed: Already in use by another application or hotkey"
        );
    }
}
