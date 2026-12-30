//! The Task settings window (`TaskSettingsWindow`, pages from `TaskSettingsPageBuilder`), for the default task
//! settings or a hotkey's own. A hotkey's sections show the default values, disabled, until "Override" is checked.

#[path = "task_settings_screen_recorder.rs"]
mod screen_recorder;

use sharex_ui::border::ScaledBorder;
use crate::destination_menu_model::{destinations_overridden, set_destinations_overridden};
use crate::menus::{destination_entries, DestinationBinding, DestinationTarget};
use crate::state::AppState;
use gpui::component::input::{InputEvent, InputState};
use gpui::{
    div, prelude::FluentBuilder, px, AnyElement, App, AppContext, Entity, FontWeight,
    InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window,
};
use serde_json::Value;
use sharex_core::drawing::DRect;
#[cfg(feature = "routes-ui")]
use crate::destination_routes::{file_type_name, fill};
#[cfg(feature = "routes-ui")]
use sharex_core::settings::TaskRouteOverride;
use sharex_core::settings::{
    CaptureMonitor, HotkeyId, TaskSettings, TaskSettingsAdvanced, TaskSettingsCapture, TaskSettingsImage, TaskSettingsUpload, UploaderFilter,
};
use sharex_core::*;
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr, Key};
use sharex_theme::Rgba8;
use sharex_ui::controls::disabled_foreground;
use sharex_ui::code_menu;
use sharex_ui::flyout::{FlyoutEntry, Toggle};
use sharex_ui::form::{compact_button, frame_input, settings_text_box_for};
use sharex_ui::settings::{disabled_text, takes_no_pointer};
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::settings::{Card, Page, Row};
use sharex_ui::{accent_gradient, hsla, Theme};
use sharex_uploaders::UploaderService;
use std::borrow::Cow;
use std::collections::HashMap;
use std::rc::Rc;
use sharex_ui::text_undo::SetText as _;

#[path = "task_settings_actions.rs"]
mod actions;
#[path = "task_settings_watch_folders.rs"]
mod watch_folders_page;
#[path = "task_settings_notification_buttons.rs"]
mod notification_buttons;

/// Which task settings the window edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Default,
    /// A hotkey, wherever it moves in the list. Changes to one that is removed are dropped.
    Hotkey(HotkeyId),
}

impl Target {
    /// The target's own settings, borrowed: the rows read them on every render, and a copy of a task holds all its
    /// image effect presets.
    fn raw(self, cx: &App) -> Cow<'_, TaskSettings> {
        let state = AppState::get(cx);
        match self {
            Target::Default => Cow::Borrowed(&state.config.default_task_settings),
            Target::Hotkey(i) => state.hotkeys.by_id(i).map_or_else(|| Cow::Owned(TaskSettings::default()), |h| Cow::Borrowed(&h.task_settings)),
        }
    }

    /// The values shown: a hotkey's own sections, the defaults for the others.
    fn shown(self, cx: &App) -> Cow<'_, TaskSettings> {
        match self {
            Target::Default => self.raw(cx),
            Target::Hotkey(_) => Cow::Owned(AppState::get(cx).resolve(&self.raw(cx))),
        }
    }

    /// The section shown, read without copying the task: the hotkey's own, else the defaults' (`uses_default`, and
    /// [`TaskSettings::resolved`]).
    fn section<T: Clone + Default>(self, uses_default: fn(&TaskSettings) -> bool, part: fn(&TaskSettings) -> Option<&T>, cx: &App) -> Cow<'_, T> {
        let state = AppState::get(cx);
        let own = match self {
            Target::Default => None,
            Target::Hotkey(i) => state.hotkeys.by_id(i).map(|h| &h.task_settings).filter(|t| !uses_default(t)),
        };
        own.and_then(part).or_else(|| part(&state.config.default_task_settings)).map_or_else(|| Cow::Owned(T::default()), Cow::Borrowed)
    }

    /// The image settings shown.
    fn image(self, cx: &App) -> Cow<'_, TaskSettingsImage> {
        self.section(|t| t.use_default_image_settings, |t| t.image_settings.as_ref(), cx)
    }

    /// The capture settings shown.
    fn capture(self, cx: &App) -> Cow<'_, TaskSettingsCapture> {
        self.section(|t| t.use_default_capture_settings, |t| t.capture_settings.as_ref(), cx)
    }

    /// The upload settings shown.
    fn upload(self, cx: &App) -> Cow<'_, TaskSettingsUpload> {
        self.section(|t| t.use_default_upload_settings, |t| t.upload_settings.as_ref(), cx)
    }

    /// The advanced settings shown.
    fn advanced(self, cx: &App) -> Cow<'_, TaskSettingsAdvanced> {
        self.section(|t| t.use_default_advanced_settings, |t| t.advanced_settings.as_ref(), cx)
    }

    /// The value shown at `path`, read without copying the task ([`TaskSettings::resolved_path`]).
    fn get(self, path: &str, cx: &App) -> Value {
        match self {
            Target::Default => self.raw(cx).get_path(path),
            Target::Hotkey(_) => self.raw(cx).resolved_path(&AppState::get(cx).config.default_task_settings, path),
        }
    }

    fn update(self, cx: &mut App, f: impl FnOnce(&mut TaskSettings, &TaskSettings)) {
        let state = AppState::get_mut(cx);
        let defaults = state.config.default_task_settings.clone();
        match self {
            Target::Default => f(&mut state.config.default_task_settings, &defaults),
            Target::Hotkey(i) => {
                if let Some(h) = state.hotkeys.by_id_mut(i) {
                    f(&mut h.task_settings, &defaults)
                }
            }
        }
    }

    fn set(self, path: &'static str, value: Value, cx: &mut App) {
        self.update(cx, |t, defaults| {
            t.ensure_section(path, defaults);
            t.set_path(path, value);
        });
    }

    /// Whether a hotkey overrides a section (`UseDefault*` false); always true for the defaults.
    fn overrides(self, use_default_flag: &'static str, cx: &App) -> bool {
        self == Target::Default || !self.raw(cx).get_path(use_default_flag).as_bool().unwrap_or(true)
    }
}

fn s(key: Key) -> SharedString {
    tr(key).into()
}

/// A monitor for the toast and capture monitor lists (`DesktopScreen`): its device name, friendly name (empty when
/// unknown), whether it is the primary one, and its bounds (x, y, width, height).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ToastScreen {
    device: String,
    display_name: String,
    primary: bool,
    bounds: (i32, i32, u32, u32),
}

/// An entry of the toast monitor list (`ToastMonitorChoice`): the `ToastWindowMonitor` value, the device name it keeps
/// and its text.
#[derive(Clone, Debug, PartialEq)]
struct ToastMonitorChoice {
    monitor: &'static str,
    device: String,
    title: String,
}

/// `GetMonitorNumber`: the digits a device name ends in (`\\.\DISPLAY2` is 2), else the whole name.
fn monitor_number(device: &str) -> String {
    let digits = device.len() - device.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    if digits > 0 { device[device.len() - digits..].to_string() } else { device.to_string() }
}

/// "Monitor 2: name (size at position)", the device name without a friendly one.
fn monitor_title(screen: &ToastScreen) -> String {
    let name = if screen.display_name.is_empty() { &screen.device } else { &screen.display_name };
    let (x, y, w, h) = screen.bounds;
    tr(m::TaskSettingsWindow_ToastMonitorScreen0123)
        .replace("{0}", &monitor_number(&screen.device))
        .replace("{1}", name)
        .replace("{2}", &format!("{w}x{h}"))
        .replace("{3}", &format!("{x}, {y}"))
}

/// "Monitor 2 (not connected)".
pub(crate) fn monitor_not_connected(device: &str) -> String {
    tr(m::TaskSettingsWindow_ToastMonitorNotConnected0).replace("{0}", &monitor_number(device))
}

/// `ToastMonitorCombo`'s entries: Active monitor, Primary monitor, the other monitors by number, and the saved monitor
/// when it isn't connected. `saved` is the setting's `(ToastWindowMonitor, ToastWindowMonitorDeviceName)`.
fn toast_monitor_choices(screens: &[ToastScreen], saved: &(String, String)) -> Vec<ToastMonitorChoice> {
    let named = |monitor: &'static str| ToastMonitorChoice { monitor, device: String::new(), title: text::enum_description("ToastWindowMonitor", monitor).to_string() };
    let mut choices = vec![named("ActiveMonitor"), named("PrimaryMonitor")];
    // The primary monitor has its own entry already.
    let mut others: Vec<&ToastScreen> = screens.iter().filter(|s| !s.primary && !s.device.is_empty()).collect();
    others.sort_by_key(|s| format!("{:0>4}", monitor_number(&s.device)));
    for screen in others {
        choices.push(ToastMonitorChoice { monitor: "SpecificMonitor", device: screen.device.clone(), title: monitor_title(screen) });
    }
    // A saved monitor stays selectable while it is disconnected, so opening the settings doesn't discard it.
    let (monitor, device) = saved;
    if monitor == "SpecificMonitor" && !device.is_empty() && !choices.iter().any(|c| c.device.eq_ignore_ascii_case(device)) {
        choices.push(ToastMonitorChoice { monitor: "SpecificMonitor", device: device.clone(), title: monitor_not_connected(device) });
    }
    choices
}

/// The entry the setting selects: the same `ToastWindowMonitor`, and for a specific monitor the same device; else
/// the first (Active monitor).
fn toast_monitor_index(choices: &[ToastMonitorChoice], monitor: &str, device: &str) -> usize {
    choices.iter().position(|c| c.monitor == monitor && (c.monitor != "SpecificMonitor" || c.device.eq_ignore_ascii_case(device))).unwrap_or(0)
}

/// The name of the monitor a hotkey captures, short enough for its row: "Monitor 2" for a numbered Windows monitor
/// (`\\.\DISPLAY2`), else the device name (`HDMI-A-1`), and "Primary monitor" when none is chosen.
pub(crate) fn capture_monitor_name(chosen: Option<&CaptureMonitor>) -> String {
    match chosen.map(|c| c.device_name.as_str()) {
        None => text::enum_description("ToastWindowMonitor", "PrimaryMonitor").to_string(),
        Some(device) if device.starts_with(r"\\.\") => tr(m::TaskSettingsWindow_Monitor0).replace("{0}", &monitor_number(device)),
        Some(device) => device.to_string(),
    }
}

/// An entry of the list of monitors to capture (`HotkeyType::SpecificMonitor`): the monitor it chooses (`None` for the
/// primary one, whichever that is) and its text.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CaptureMonitorChoice {
    pub monitor: Option<CaptureMonitor>,
    pub title: String,
}

/// The entries of the list of monitors to capture: Primary monitor, every monitor by number (the primary one too, so a
/// hotkey keeps to it when another becomes primary), and the saved monitor when it isn't connected.
pub(crate) fn capture_monitor_choices(screens: &[ToastScreen], saved: Option<&CaptureMonitor>) -> Vec<CaptureMonitorChoice> {
    let mut choices = vec![CaptureMonitorChoice { monitor: None, title: capture_monitor_name(None) }];
    let mut named: Vec<&ToastScreen> = screens.iter().filter(|s| !s.device.is_empty()).collect();
    named.sort_by_key(|s| format!("{:0>4}", monitor_number(&s.device)));
    choices.extend(named.into_iter().map(|s| {
        let (x, y, w, h) = s.bounds;
        let monitor = CaptureMonitor { device_name: s.device.clone(), bounds: DRect { x, y, width: w as i32, height: h as i32 } };
        CaptureMonitorChoice { monitor: Some(monitor), title: monitor_title(s) }
    }));
    if let Some(saved) = saved
        && capture_monitor_index(&choices, Some(saved)).is_none()
    {
        choices.push(CaptureMonitorChoice { monitor: Some(saved.clone()), title: monitor_not_connected(&saved.device_name) });
    }
    choices
}

/// The entry of the saved monitor, as the capture finds it: the only one with the device name, or of several (macOS
/// names monitors by model) the one with the bounds.
pub(crate) fn capture_monitor_index(choices: &[CaptureMonitorChoice], saved: Option<&CaptureMonitor>) -> Option<usize> {
    let device = |c: Option<&CaptureMonitor>| c.map(|c| c.device_name.clone());
    let mut same = choices.iter().enumerate().filter(|(_, c)| device(c.monitor.as_ref()) == device(saved));
    match (same.next(), same.next()) {
        (Some((n, _)), None) => Some(n),
        (None, _) => None,
        _ => choices.iter().position(|c| c.monitor.as_ref() == saved),
    }
}

/// When a row of a hotkey's (or the default) task settings is enabled: `EnabledCard`, while its section is the target's
/// own (`UseDefault...` off, or the default task settings), and with `check`, `BindEnabled` on a check box of the
/// shown settings (`(path, invert)`: enabled while it is ticked, or unticked with `invert`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Gate {
    section: &'static str,
    check: Option<(&'static str, bool)>,
}

impl Gate {
    /// The section's part, from the target's own settings (`raw`), as [`Target::overrides`].
    fn section_open(self, is_default: bool, raw: &TaskSettings) -> bool {
        is_default || !raw.get_path(self.section).as_bool().unwrap_or(true)
    }

    /// The check box's part, from the settings the page shows (`get` reads them by path).
    fn check_open(self, get: impl Fn(&str) -> Value) -> bool {
        self.check.is_none_or(|(path, invert)| get(path).as_bool().unwrap_or(false) != invert)
    }

    #[cfg(test)]
    fn allows(self, is_default: bool, raw: &TaskSettings, shown: &TaskSettings) -> bool {
        self.section_open(is_default, raw) && self.check_open(|path| shown.get_path(path))
    }
}

struct Pages {
    t: Target,
}

impl Pages {
    /// `EnabledCard`: whether the section under `use_default_flag` is this target's own (always, for the defaults).
    fn own(&self, use_default_flag: &'static str) -> impl Fn(&App) -> bool + 'static {
        self.gate(Gate { section: use_default_flag, check: None })
    }

    /// `EnabledCard` with `BindEnabled(control, check)`: the section is this target's own and the check box at `path`
    /// is ticked (unticked with `invert`).
    fn own_and(&self, use_default_flag: &'static str, path: &'static str, invert: bool) -> impl Fn(&App) -> bool + 'static {
        self.gate(Gate { section: use_default_flag, check: Some((path, invert)) })
    }

    fn gate(&self, gate: Gate) -> impl Fn(&App) -> bool + 'static {
        let t = self.t;
        move |cx| gate.section_open(t == Target::Default, &t.raw(cx)) && gate.check_open(|path| t.get(path, cx))
    }

    fn check(&self, label: Key, path: &'static str, section: Option<&'static str>) -> Row {
        let t = self.t;
        let row = Row::check(tr(label), move |cx| t.get(path, cx).as_bool().unwrap_or(false), move |v, cx| t.set(path, Value::Bool(v), cx));
        match section {
            Some(flag) => row.enabled_when(move |cx| t.overrides(flag, cx)),
            None => row,
        }
    }

    /// An int setting's number box: a typed fraction is stored without its fraction (`(int)value`).
    fn number(&self, label: Key, path: &'static str, min: f64, max: f64) -> Row {
        let t = self.t;
        Row::number(tr(label), min, max, move |cx| t.get(path, cx).as_f64().unwrap_or(0.0), move |v, cx| t.set(path, Value::from(v.trunc() as i64), cx))
    }

    /// A `float` setting's number box, stepped by 0.1 (`Number(() => (decimal)value, ..., 0.1m)`).
    fn float_number(&self, label: Key, path: &'static str, min: f64, max: f64) -> Row {
        let t = self.t;
        Row::number(tr(label), min, max, move |cx| t.get(path, cx).as_f64().unwrap_or(0.0), move |v, cx| t.set(path, Value::from(v), cx)).step(0.1).single()
    }

    /// One half of a `"w, h"` size value.
    fn size_number(&self, label: Key, path: &'static str, width: bool, min: f64, max: f64) -> Row {
        let t = self.t;
        let part = move |cx: &App| -> (i64, i64) {
            let s = t.get(path, cx).as_str().unwrap_or_default().to_string();
            let mut it = s.split(',').map(|p| p.trim().parse::<i64>().unwrap_or(0));
            (it.next().unwrap_or(0), it.next().unwrap_or(0))
        };
        Row::number(tr(label), min, max, move |cx| { let (w, h) = part(cx); (if width { w } else { h }) as f64 }, move |v, cx| {
            let (w, h) = part(cx);
            let (w, h) = if width { (v as i64, h) } else { (w, v as i64) };
            t.set(path, Value::String(format!("{w}, {h}")), cx)
        })
    }

    fn text(&self, label: Key, path: &'static str) -> Row {
        let t = self.t;
        Row::text(tr(label), move |cx| t.get(path, cx).as_str().unwrap_or_default().to_string(), move |v, cx| t.set(path, Value::String(v), cx))
    }

    /// A text box without a label, across the card ([`Row::bare_text`]).
    fn bare_text(&self, path: &'static str) -> Row {
        let t = self.t;
        Row::bare_text(move |cx| t.get(path, cx).as_str().unwrap_or_default().to_string(), move |v, cx| t.set(path, Value::String(v), cx))
    }

    /// A combo box over an enum stored by name.
    fn combo(&self, label: Key, path: &'static str, type_name: &'static str, names: &'static [&'static str], section: Option<&'static str>) -> Row {
        let options = names.iter().map(|n| SharedString::from(text::enum_description(type_name, n))).collect();
        self.combo_labeled(label, path, names, options, section)
    }

    /// `combo` with its item texts given, for an enum whose texts aren't its localized descriptions.
    fn combo_labeled(&self, label: Key, path: &'static str, names: &'static [&'static str], options: Vec<SharedString>, section: Option<&'static str>) -> Row {
        let t = self.t;
        let row = Row::combo(
            tr(label),
            options,
            move |cx| {
                let v = t.get(path, cx);
                v.as_str().and_then(|s| names.iter().position(|n| *n == s)).or_else(|| v.as_u64().map(|i| i as usize)).unwrap_or(0)
            },
            move |i, cx| t.set(path, Value::String(names[i].to_string()), cx),
        );
        match section {
            Some(flag) => row.enabled_when(move |cx| t.overrides(flag, cx)),
            None => row,
        }
    }

    /// `ToastMonitorCombo`: Active monitor, Primary monitor, then each other monitor connected now as "Monitor 2: name
    /// (size at position)", and a monitor saved but not connected as "Monitor 2 (not connected)", so opening the
    /// settings keeps it. Choosing one sets `ToastWindowMonitor` and `ToastWindowMonitorDeviceName` together.
    fn toast_monitor_combo(&self, section: Option<&'static str>, screens: &[ToastScreen], cx: &App) -> Row {
        const MONITOR: &str = "GeneralSettings.ToastWindowMonitor";
        const DEVICE: &str = "GeneralSettings.ToastWindowMonitorDeviceName";
        let t = self.t;
        let saved = move |cx: &App| {
            let monitor = t.get(MONITOR, cx).as_str().unwrap_or("ActiveMonitor").to_string();
            let device = t.get(DEVICE, cx).as_str().unwrap_or_default().to_string();
            (monitor, device)
        };
        // The list as the page opens, as `ToastMonitorCombo` builds it once.
        let choices = std::rc::Rc::new(toast_monitor_choices(screens, &saved(cx)));
        let titles = choices.iter().map(|c| SharedString::from(c.title.clone())).collect();
        let (get, set) = (choices.clone(), choices);
        let row = Row::combo(
            tr(m::TaskSettingsWindow_Monitor),
            titles,
            move |cx| {
                let (monitor, device) = saved(cx);
                toast_monitor_index(&get, &monitor, &device)
            },
            move |i, cx| {
                let Some(choice) = set.get(i) else { return };
                t.set(MONITOR, Value::String(choice.monitor.to_string()), cx);
                t.set(DEVICE, Value::String(choice.device.clone()), cx);
            },
        );
        match section {
            Some(flag) => row.enabled_when(move |cx| t.overrides(flag, cx)),
            None => row,
        }
    }

    /// The "Override ... settings" check box of a hotkey section (`OverrideCard`).
    fn override_card(&self, label: Key, use_default_flag: &'static str, ui: Option<&Entity<TaskSettingsUiState>>) -> Option<Card> {
        let t = self.t;
        let ui = ui.cloned();
        (t != Target::Default).then(|| {
            Card::override_card(vec![Row::check(
                tr(label),
                move |cx| t.overrides(use_default_flag, cx),
                move |v, cx| {
                    t.update(cx, |task, defaults| {
                        task.set_path(use_default_flag, Value::Bool(!v));
                        if v {
                            // Starts from the default values (`SetDefaultSettings`).
                            let section = match use_default_flag {
                                "UseDefaultGeneralSettings" => "GeneralSettings",
                                "UseDefaultImageSettings" => "ImageSettings",
                                "UseDefaultCaptureSettings" => "CaptureSettings",
                                "UseDefaultUploadSettings" => "UploadSettings",
                                "UseDefaultToolsSettings" => "ToolsSettings",
                                "UseDefaultAdvancedSettings" => "AdvancedSettings",
                                "UseDefaultActions" => "ExternalPrograms",
                                _ => "",
                            };
                            task.ensure_section(section, defaults);
                        }
                    });
                    if let Some(ui) = &ui {
                        ui.update(cx, |u, _| {
                            u.inputs.clear();
                            u.screen_recorder.close_combo();
                        });
                    }
                },
            )])
        })
    }

    /// The Destinations card: the "Override destinations" check (hotkeys only, as for the other override checks;
    /// the default page is always on) and the "Destinations..." menu button over THIS target's own settings,
    /// enabled only while overriding. The menu has no "Destination settings..." item.
    fn destinations_card(&self) -> Card {
        let t = self.t;
        let is_default = t == Target::Default;
        let overridden = move |cx: &App| destinations_overridden(is_default, t.raw(cx).use_default_destinations);
        let target = match t {
            Target::Default => DestinationTarget::Defaults,
            Target::Hotkey(i) => DestinationTarget::Hotkey(i),
        };
        let binding = DestinationBinding::for_target(target);
        let button = Row::menu(
            None,
            |_| i::DESTINATIONS,
            |_| format!("{}...", tr(m::TaskSettingsWindow_Destinations)).into(),
            300.0,
            move |cx| destination_entries(cx, &binding, false, false),
        )
        .enabled_when(overridden);
        let mut rows = Vec::new();
        if !is_default {
            rows.push(Row::check(tr(m::TaskSettingsWindow_OverrideDestinations), overridden, move |v, cx| {
                t.update(cx, |task, defaults| set_destinations_overridden(task, v, defaults))
            }));
        }
        rows.push(button);
        Card::new(s(m::TaskSettingsWindow_Destinations), rows)
    }

    /// `BuildTaskPage`. `accounts` are the FTP accounts' and custom uploaders' names (`ToString`), for the Uploader
    /// accounts card; `screens` the monitors "Capture specific monitor" offers.
    fn task_page(&self, accounts: &UploaderAccounts, screens: &[ToastScreen]) -> Page {
        let t = self.t;
        let mut cards = Vec::new();
        if t != Target::Default {
            let screens: Rc<[ToastScreen]> = screens.into();
            cards.push(Card::new(
                s(m::TaskSettingsWindow_Task),
                vec![
                    Row::menu(
                        Some(s(m::TaskSettingsWindow_TaskLabel)),
                        move |cx| crate::menus::job_icon(t.raw(cx).job),
                        move |cx| crate::hotkey_settings::job_title(&t.raw(cx)).into(),
                        250.0,
                        // `TaskMenu`: a plain `ContextMenu` of None and a submenu per category, as the hotkey's own
                        // task menu (#1436).
                        move |cx| {
                            crate::hotkey_settings::job_entries(Some(&t.raw(cx)), &screens, move |job, monitor, cx| {
                                t.update(cx, |task, _| {
                                    task.job = job;
                                    task.capture_monitor = monitor;
                                });
                                // A hotkey is registered only while it has a task.
                                crate::hotkeys::register_all(cx);
                            })
                        },
                    )
                    .context_menu(),
                    self.text(m::TaskSettingsWindow_Description, "Description"),
                ],
            ));
        }
        let after_capture = Row::menu(
            None,
            |_| i::IMAGE_UPLOAD,
            move |cx| flags_text(t.shown(cx).after_capture_job.0, AfterCaptureTasks::ALL.iter().map(|(f, n)| (f.0, *n)).collect(), "AfterCaptureTasks"),
            300.0,
            move |cx| {
                let value = t.shown(cx).after_capture_job;
                AfterCaptureTasks::ALL
                    .iter()
                    .map(|(flag, _)| {
                        let flag = *flag;
                        FlyoutEntry::item(text::after_capture_task_description(flag), "", move |cx| t.update(cx, |task, _| task.after_capture_job.toggle(flag)))
                            .toggle(Toggle::CheckBox(value.contains(flag)))
                            .stays_open()
                    })
                    .collect()
            },
        )
        .enabled_when(move |cx| t.overrides("UseDefaultAfterCaptureJob", cx));
        let after_upload = Row::menu(
            None,
            |_| i::CLOUD_UPLOAD,
            move |cx| flags_text(t.shown(cx).after_upload_job.0, AfterUploadTasks::ALL.iter().map(|(f, n)| (f.0, *n)).collect(), "AfterUploadTasks"),
            300.0,
            move |cx| {
                let value = t.shown(cx).after_upload_job;
                AfterUploadTasks::ALL
                    .iter()
                    .map(|(flag, _)| {
                        let flag = *flag;
                        FlyoutEntry::item(text::after_upload_task_description(flag), "", move |cx| t.update(cx, |task, _| task.after_upload_job.toggle(flag)))
                            .toggle(Toggle::CheckBox(value.contains(flag)))
                            .stays_open()
                    })
                    .collect()
            },
        )
        .enabled_when(move |cx| t.overrides("UseDefaultAfterUploadJob", cx));
        let destinations = self.destinations_card();
        if t == Target::Default {
            cards.push(Card::new(s(m::TaskSettingsWindow_AfterCaptureTasks), vec![after_capture]));
            cards.push(Card::new(s(m::TaskSettingsWindow_AfterUploadTasks), vec![after_upload]));
            cards.push(destinations);
        } else {
            let capture_check = Row::check(tr(m::TaskSettingsWindow_OverrideAfterCaptureTasks), move |cx| t.overrides("UseDefaultAfterCaptureJob", cx), move |v, cx| {
                t.update(cx, |task, defaults| set_after_capture_overridden(task, v, defaults))
            });
            let upload_check = Row::check(tr(m::TaskSettingsWindow_OverrideAfterUploadTasks), move |cx| t.overrides("UseDefaultAfterUploadJob", cx), move |v, cx| {
                t.update(cx, |task, defaults| set_after_upload_overridden(task, v, defaults))
            });
            cards.push(Card::new(s(m::TaskSettingsWindow_AfterCaptureTasks), vec![capture_check, after_capture]));
            cards.push(Card::new(s(m::TaskSettingsWindow_AfterUploadTasks), vec![upload_check, after_upload]));
            cards.push(destinations);
            cards.push(self.uploader_accounts_card(accounts));
            cards.push(Card::new(
                s(m::TaskSettingsWindow_ScreenshotsFolder),
                vec![
                    Row::check(tr(m::TaskSettingsWindow_OverrideScreenshotsFolder), move |cx| t.raw(cx).override_screenshots_folder, move |v, cx| {
                        t.update(cx, |task, _| task.override_screenshots_folder = v)
                    }),
                    // `InputWithButton(folderText, browseFolder)`: the box (`TextBox.form-control`, no variables menu)
                    // stretches across and to the row's 40px height, and "Browse..." (`Button.compact`) sits 6 to its
                    // right, centred; both are enabled with the override (`BindEnabled`).
                    Row::text_buttons(
                        move |cx| t.raw(cx).screenshots_folder.clone(),
                        move |v, cx| t.update(cx, |task, _| task.screenshots_folder = v),
                        vec![(s(m::TaskSettingsWindow_BrowseWithEllipsis), Rc::new(move |_: &mut Window, cx: &mut App| browse_screenshots_folder(t, cx)) as Rc<dyn Fn(&mut Window, &mut App)>)],
                    )
                    .column_spacing(6.0)
                    .box_height(40.0)
                    .enabled_when(move |cx| screenshots_folder_enabled(&t.raw(cx))),
                ],
            ));
        }
        Page { id: "task", level: 0, icon: i::KEYBOARD, title: s(m::TaskSettingsWindow_Task), cards }
    }

    /// The Uploader accounts card: "Override default FTP account" and the FTP account, when there are FTP accounts, and
    /// "Override default custom uploader" and the custom uploader, when there are custom uploaders; each list is
    /// enabled with its override. The list shows the index the task holds, or the first entry for one out of range
    /// (`BetweenOrDefault(0, count - 1)`). With neither, the card is its title alone, as in C#.
    fn uploader_accounts_card(&self, accounts: &UploaderAccounts) -> Card {
        let t = self.t;
        let mut rows = Vec::new();
        if !accounts.ftp.is_empty() {
            let count = accounts.ftp.len();
            rows.push(Row::check(tr(m::TaskSettingsWindow_OverrideDefaultFTPAccount), move |cx| t.raw(cx).override_ftp, move |v, cx| {
                t.update(cx, |task, _| task.override_ftp = v)
            }));
            rows.push(
                Row::combo(
                    tr(m::TaskSettingsWindow_FTPAccount),
                    accounts.ftp.clone(),
                    move |cx| index_or_first(t.raw(cx).ftp_index, count),
                    move |i, cx| t.update(cx, |task, _| task.ftp_index = i as i32),
                )
                .enabled_when(move |cx| t.raw(cx).override_ftp),
            );
        }
        if !accounts.custom.is_empty() {
            let count = accounts.custom.len();
            rows.push(Row::check(tr(m::TaskSettingsWindow_OverrideDefaultCustomUploader), move |cx| t.raw(cx).override_custom_uploader, move |v, cx| {
                t.update(cx, |task, _| task.override_custom_uploader = v)
            }));
            rows.push(
                Row::combo(
                    tr(m::TaskSettingsWindow_CustomUploader),
                    accounts.custom.clone(),
                    move |cx| index_or_first(t.raw(cx).custom_uploader_index, count),
                    move |i, cx| t.update(cx, |task, _| task.custom_uploader_index = i as i32),
                )
                .enabled_when(move |cx| t.raw(cx).override_custom_uploader),
            );
        }
        Card::new(s(m::TaskSettingsWindow_UploaderAccounts), rows)
    }

    fn notifications_page(&self, ui: &Entity<TaskSettingsUiState>, buttons: &Entity<notification_buttons::NotificationButtonsState>, cx: &App) -> Page {
        const SECTION: &str = "UseDefaultGeneralSettings";
        let g = Some(SECTION);
        let toast = || self.own_and(SECTION, "GeneralSettings.ShowToastNotificationAfterTaskCompleted", false);
        let mut cards: Vec<Card> = Vec::new();
        cards.push(Card::new(
            s(m::TaskSettingsWindow_Sounds),
            vec![
                self.check(m::TaskSettingsWindow_PlaySoundAfterCaptureIsMade, "GeneralSettings.PlaySoundAfterCapture", g),
                self.check(m::TaskSettingsWindow_PlaySoundAfterTaskIsCompleted, "GeneralSettings.PlaySoundAfterUpload", g),
                self.check(m::TaskSettingsWindow_PlaySoundAfterActionIsCompleted, "GeneralSettings.PlaySoundAfterAction", g),
            ],
        ));
        cards.push(Card::new(
            s(m::TaskSettingsWindow_ToastNotification),
            vec![
                self.check(m::TaskSettingsWindow_ShowToastNotificationAfterTaskIsCompleted, "GeneralSettings.ShowToastNotificationAfterTaskCompleted", g),
                self.float_number(m::TaskSettingsWindow_DurationSeconds, "GeneralSettings.ToastWindowDuration", 0.0, 60.0).enabled_when(toast()),
                self.float_number(m::TaskSettingsWindow_FadeDurationSeconds, "GeneralSettings.ToastWindowFadeDuration", 0.0, 10.0).enabled_when(toast()),
                // C# has no texts for `ImageContentAlignment` and shows its names.
                self.combo_labeled(
                    m::TaskSettingsWindow_Placement,
                    "GeneralSettings.ToastWindowPlacement",
                    &["TopLeft", "TopCenter", "TopRight", "MiddleLeft", "MiddleCenter", "MiddleRight", "BottomLeft", "BottomCenter", "BottomRight"],
                    crate::app_settings::alignment_names(),
                    g,
                )
                .enabled_when(toast()),
                self.toast_monitor_combo(g, &ui.read(cx).toast_screens, cx).enabled_when(toast()),
                self.size_number(m::TaskSettingsWindow_Width, "GeneralSettings.ToastWindowSize", true, 100.0, 2000.0).enabled_when(toast()),
                self.size_number(m::TaskSettingsWindow_Height, "GeneralSettings.ToastWindowSize", false, 50.0, 2000.0).enabled_when(toast()),
                self.combo(m::TaskSettingsWindow_LeftClickAction, "GeneralSettings.ToastWindowLeftClickAction", "ToastClickAction", TOAST_ACTIONS, g).enabled_when(toast()),
                self.combo(m::TaskSettingsWindow_RightClickAction, "GeneralSettings.ToastWindowRightClickAction", "ToastClickAction", TOAST_ACTIONS, g).enabled_when(toast()),
                self.combo(m::TaskSettingsWindow_MiddleClickAction, "GeneralSettings.ToastWindowMiddleClickAction", "ToastClickAction", TOAST_ACTIONS, g).enabled_when(toast()),
                self.number(m::TaskSettingsWindow_NotificationButtonSize, "GeneralSettings.ToastWindowButtonSize", 16.0, 128.0).enabled_when(toast()),
                self.notification_buttons_row(buttons, toast()).search_text([m::TaskSettingsWindow_NotificationButtonsLabel, m::TaskSettingsWindow_ConfigureWithEllipsis].map(tr)),
                self.check(m::TaskSettingsWindow_AutomaticallyHideOnScreenCapture, "GeneralSettings.ToastWindowAutoHide", g).enabled_when(toast()),
                self.check(m::TaskSettingsWindow_DisableToastNotificationsOnFullscreen, "GeneralSettings.DisableNotificationsOnFullscreen", g).enabled_when(toast()),
            ],
        ));
        // `Custom sounds`: each "Use custom ... sound" check box over its file box and browse button, which it enables.
        let mut sounds = Vec::new();
        for (label, use_path, file_path) in [
            (m::TaskSettingsWindow_UseCustomCaptureSound, "GeneralSettings.UseCustomCaptureSound", "GeneralSettings.CustomCaptureSoundPath"),
            (m::TaskSettingsWindow_UseCustomTaskCompletedSound, "GeneralSettings.UseCustomTaskCompletedSound", "GeneralSettings.CustomTaskCompletedSoundPath"),
            (m::TaskSettingsWindow_UseCustomActionCompletedSound, "GeneralSettings.UseCustomActionCompletedSound", "GeneralSettings.CustomActionCompletedSoundPath"),
            (m::TaskSettingsWindow_UseCustomErrorSound, "GeneralSettings.UseCustomErrorSound", "GeneralSettings.CustomErrorSoundPath"),
        ] {
            sounds.push(self.sound_path(ui, label, use_path, file_path, g).search_text([tr(label), "..."]));
        }
        // The card's `StackPanel` puts 6 between the sounds.
        cards.push(Card::new(s(m::TaskSettingsWindow_CustomSounds), sounds).spacing(6.0));
        Page { id: "general-notifications", level: 0, icon: i::BELL, title: s(m::TaskSettingsWindow_Notifications), cards }
    }

    /// `SoundPath`: the check box, and 3 below it the path box (`TextBox.form-control`, 40 high) with a "..." button
    /// (`Button.compact`) 6 to its right that picks a WAV file (`TaskSettingsWindow_ChooseAudioFile`); both are
    /// enabled while the check box is on (`BindEnabled`).
    fn sound_path(&self, ui: &Entity<TaskSettingsUiState>, label: Key, use_path: &'static str, file_path: &'static str, section: Option<&'static str>) -> Row {
        let t = self.t;
        let ui = ui.clone();
        Row::Custom(Rc::new(move |window, cx| {
            let card_enabled = section.is_none_or(|flag| t.overrides(flag, cx));
            let checked = t.get(use_path, cx).as_bool().unwrap_or(false);
            let enabled = card_enabled && checked;
            let p = Theme::get(cx).palette.clone();
            let current = t.get(file_path, cx).as_str().unwrap_or_default().to_string();
            let input = ensure_ui_input(&ui, file_path, current.clone(), move |v, cx| t.set(file_path, Value::String(v), cx), window, cx);
            // The browse button set the path: the box shows it, unless it is being typed in.
            let focus = gpui::Focusable::focus_handle(&input, cx);
            if input.read(cx).value().as_ref() != current.as_str() && !focus.is_focused(window) {
                input.set_text(current, window, cx);
            }
            sharex_ui::focus::skip_input(&input, !enabled, cx);
            let check = sharex_ui::form::check_box(SharedString::from(format!("{use_path}-check")), tr(label), checked, card_enabled, &p, move |v, window, cx| {
                t.set(use_path, Value::Bool(v), cx);
                window.refresh();
            })
            .my(px(0.0));
            let text_box = takes_no_pointer(settings_text_box_for(&focus, enabled, &p, &Theme::get(cx).density), enabled)
                .h(px(40.0))
                .flex_1()
                .min_w_0()
                .child(sharex_ui::text_menu::input(disabled_text(sharex_ui::a11y::text_input(frame_input(&input), tr(label)), enabled, &p), &input));
            let browse = compact_button(SharedString::from(format!("{file_path}-browse")), "...", enabled, &p, move |_, cx| browse_sound(t, file_path, cx));
            div()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(check)
                .child(div().flex().items_center().gap(px(6.0)).child(text_box).child(browse))
                .into_any_element()
        }))
    }

    fn image_page(&self, ui: &Entity<TaskSettingsUiState>, cx: &App) -> Page {
        let t = self.t;
        let g = Some("UseDefaultImageSettings");
        let image = t.image(cx);
        let mut cards: Vec<Card> = self.override_card(m::TaskSettingsWindow_OverrideImageSettings, "UseDefaultImageSettings", Some(ui)).into_iter().collect();

        let mut quality_rows = vec![self.combo_labeled(
            m::TaskSettingsWindow_ImageFormat,
            "ImageSettings.ImageFormat",
            &IMAGE_FORMAT_NAMES,
            IMAGE_FORMAT_NAMES.iter().map(|n| SharedString::from(image_format_description(n))).collect(),
            g,
        )];

        let own = move |cx: &App| t.overrides("UseDefaultImageSettings", cx);
        for row in encoder_rows(image.image_format, image.image_web_p_lossless) {
            quality_rows.push(match row {
                EncoderRow::PngBitDepth => {
                    self.combo(m::TaskSettingsWindow_PNGBitDepth, "ImageSettings.ImagePNGBitDepth", "PNGBitDepth", &["Default", "Automatic", "Bit32", "Bit24"], g)
                }
                EncoderRow::PngCompressionLevel => {
                    let compression_options: Vec<SharedString> = (0..=9).map(|n| SharedString::from(n.to_string())).collect();
                    Row::combo(
                        tr(m::TaskSettingsWindow_PNGCompressionLevel),
                        compression_options,
                        move |cx| t.image(cx).image_png_compression_level.clamp(0, 9) as usize,
                        move |idx, cx| t.set("ImageSettings.ImagePNGCompressionLevel", Value::from(idx.clamp(0, 9) as i64), cx),
                    )
                    .enabled_when(own)
                    .tooltip(tr(m::TaskSettingsWindow_PNGCompressionHint))
                }
                EncoderRow::PngFilter => {
                    let filter_options: Vec<SharedString> = PNG_FILTER_ENTRIES.iter().map(|(_, k)| s(*k)).collect();
                    Row::combo(
                        tr(m::TaskSettingsWindow_PNGFilter),
                        filter_options,
                        move |cx| png_filter_index(&t.image(cx).image_png_filter.name().unwrap_or_default()),
                        move |idx, cx| {
                            if let Some((name, _)) = PNG_FILTER_ENTRIES.get(idx) {
                                t.set("ImageSettings.ImagePNGFilter", Value::String((*name).to_string()), cx);
                            }
                        },
                    )
                    .enabled_when(own)
                }
                EncoderRow::JpegQuality => self.path_number_row(
                    ui,
                    m::TaskSettingsWindow_JPEGQuality,
                    "image-jpeg-quality",
                    "ImageSettings.ImageJPEGQuality",
                    NumberSpec::int(0.0, 100.0),
                    own,
                ),
                EncoderRow::JpegSubsampling => {
                    let subsampling_options: Vec<SharedString> = JPEG_SUBSAMPLING_ENTRIES.iter().map(|(_, k)| s(*k)).collect();
                    Row::combo(
                        tr(m::TaskSettingsWindow_JPEGSubsampling),
                        subsampling_options,
                        move |cx| jpeg_subsampling_index(t.image(cx).image_jpeg_subsampling.name()),
                        move |idx, cx| {
                            if let Some((name, _)) = JPEG_SUBSAMPLING_ENTRIES.get(idx) {
                                t.set("ImageSettings.ImageJPEGSubsampling", Value::String((*name).to_string()), cx);
                            }
                        },
                    )
                    .enabled_when(own)
                    .tooltip(tr(m::TaskSettingsWindow_JPEGSubsamplingHint))
                }
                EncoderRow::GifQuality => {
                    self.combo(m::TaskSettingsWindow_GIFQuality, "ImageSettings.ImageGIFQuality", "GIFQuality", &["Default", "Bit8", "Bit4", "Grayscale", "Adaptive"], g)
                }
                EncoderRow::BmpBitDepth => self.combo(m::TaskSettingsWindow_BMPBitDepth, "ImageSettings.ImageBMPBitDepth", "BMPBitDepth", &["Automatic", "Bit32", "Bit24"], g),
                EncoderRow::WebPLossless => self.check(m::TaskSettingsWindow_WebPLossless, "ImageSettings.ImageWebPLossless", g),
                EncoderRow::WebPQuality => self.path_number_row(
                    ui,
                    m::TaskSettingsWindow_WebPQuality,
                    "image-webp-quality",
                    "ImageSettings.ImageWebPQuality",
                    NumberSpec::int(0.0, 100.0),
                    own,
                ),
                EncoderRow::WebPCompressionEffort => self
                    .path_number_row(
                        ui,
                        m::TaskSettingsWindow_WebPCompressionEffort,
                        "image-webp-effort",
                        "ImageSettings.ImageWebPCompressionEffort",
                        NumberSpec::int(0.0, 100.0),
                        own,
                    )
                    // Built on render, so its card's condition is given here: no tip while the section is inherited.
                    .tooltip_while_enabled(tr(m::TaskSettingsWindow_WebPCompressionEffortHint), own),
            });
        }

        quality_rows.push(self.combo(
            m::TaskSettingsWindow_IfFileExists,
            "ImageSettings.FileExistAction",
            "FileExistAction",
            &["Ask", "Overwrite", "UniqueName", "Cancel"],
            g,
        ));
        cards.push(Card::new(s(m::TaskSettingsWindow_ImageQuality), quality_rows));

        if shows_automatic_jpeg(image.image_format) {
            let auto_rows = move |cx: &App| automatic_jpeg_rows_enabled(t.overrides("UseDefaultImageSettings", cx), t.image(cx).image_auto_use_jpeg);
            cards.push(Card::new(
                s(m::TaskSettingsWindow_AutomaticJPEG),
                vec![
                    self.check(m::TaskSettingsWindow_UseJPEGIfImageSizeIsBiggerThanTheSpecifiedSize, "ImageSettings.ImageAutoUseJPEG", g),
                    self.path_number_row(
                        ui,
                        m::TaskSettingsWindow_SizeLimitKB,
                        "image-auto-jpeg-size",
                        "ImageSettings.ImageAutoUseJPEGSize",
                        NumberSpec::int(0.0, i32::MAX as f64),
                        auto_rows,
                    ),
                    self.check(
                        m::TaskSettingsWindow_AdjustJPEGQualityAutomaticallyToKeepImageSizeNearTheSpecifiedSize,
                        "ImageSettings.ImageAutoJPEGQuality",
                        g,
                    )
                    .enabled_when(auto_rows),
                ],
            ));
        }

        Page { id: "image", level: 0, icon: i::IMAGE, title: s(m::TaskSettingsWindow_Image), cards }
    }

    /// `BuildImageEffectsPage`: the Image effects card, enabled while the image settings are this target's own.
    fn image_effects_page(&self) -> Page {
        let g = Some("UseDefaultImageSettings");
        let t = self.t;
        let hotkey = match t {
            Target::Default => None,
            Target::Hotkey(i) => Some(i),
        };
        Page {
            id: "image-effects",
            level: 0,
            icon: i::MAGIC_WAND,
            title: s(m::TaskSettingsWindow_Effects),
            cards: vec![Card::new(
                s(m::TaskSettingsWindow_ImageEffects),
                vec![
                    self.check(m::TaskSettingsWindow_ShowImageEffectsWindowAfterCapture, "ImageSettings.ShowImageEffectsWindowAfterCapture", g),
                    self.check(m::TaskSettingsWindow_OnlyApplyEffectsToRegionCapture, "ImageSettings.ImageEffectOnlyRegionCapture", g),
                    self.check(m::TaskSettingsWindow_UseRandomImageEffect, "ImageSettings.UseRandomImageEffect", g),
                    Row::button(s(m::TaskSettingsWindow_ImageEffectsConfigurationWithEllipsis), move |_, cx| {
                        crate::image_effects_window::show_presets(hotkey, cx)
                    })
                    .enabled_when(move |cx| t.overrides("UseDefaultImageSettings", cx)),
                    Row::hint(tr(m::TaskSettingsWindow_YouCanEnableOrDisableImageEffectsFromAfterCaptureTasksAddImageEffects)),
                ],
            )],
        }
    }

    fn thumbnail_page(&self) -> Page {
        let g = Some("UseDefaultImageSettings");
        let t = self.t;
        Page {
            id: "image-thumbnail",
            level: 0,
            icon: i::IMAGES,
            title: s(m::TaskSettingsWindow_Thumbnail),
            cards: vec![Card::new(
                s(m::TaskSettingsWindow_Thumbnail),
                vec![
                    self.number(m::TaskSettingsWindow_Width, "ImageSettings.ThumbnailWidth", 0.0, 10000.0).enabled_when(self.own("UseDefaultImageSettings")),
                    self.number(m::TaskSettingsWindow_Height, "ImageSettings.ThumbnailHeight", 0.0, 10000.0).enabled_when(self.own("UseDefaultImageSettings")),
                    self.text(m::TaskSettingsWindow_ThumbnailName, "ImageSettings.ThumbnailName").enabled_when(self.own("UseDefaultImageSettings")),
                    Row::Custom(Rc::new(move |_, cx| {
                        let name = t.get("ImageSettings.ThumbnailName", cx).as_str().unwrap_or_default().to_string();
                        let p = sharex_ui::form::palette(cx);
                        gpui::IntoElement::into_any_element(sharex_ui::form::hint(format!("{}{name}.jpg", tr(m::TaskSettingsWindow_ImageNameSample)), &p))
                    }))
                    // The sample's name follows the setting; its prefix and extension don't.
                    .search_text([tr(m::TaskSettingsWindow_ImageNameSample), ".jpg"]),
                    self.check(m::TaskSettingsWindow_CreateThumbnailOnlyIfImageIsBiggerThanThumbnailSize, "ImageSettings.ThumbnailCheckSize", g),
                ],
            )],
        }
    }

    fn capture_page(&self, ui: &Entity<TaskSettingsUiState>) -> Page {
        let t = self.t;
        let g = Some("UseDefaultCaptureSettings");
        let mut cards: Vec<Card> = self.override_card(m::TaskSettingsWindow_OverrideCaptureSettings, "UseDefaultCaptureSettings", Some(ui)).into_iter().collect();
        cards.push(Card::new(
            s(m::TaskSettingsWindow_Screenshots),
            vec![
                self.check(m::TaskSettingsWindow_ShowCursorInScreenshots, "CaptureSettings.ShowCursor", g),
                self.path_number_row(
                    ui,
                    m::TaskSettingsWindow_ScreenshotDelaySeconds,
                    "capture-screenshot-delay",
                    "CaptureSettings.ScreenshotDelay",
                    NumberSpec::float(0.0, 60.0, 0.1).decimal(),
                    move |cx| t.overrides("UseDefaultCaptureSettings", cx),
                ),
                self.check(m::TaskSettingsWindow_CaptureWindowWithTransparency, "CaptureSettings.CaptureTransparent", g),
                self.check(m::TaskSettingsWindow_CaptureWindowWithShadow, "CaptureSettings.CaptureShadow", g)
                    .enabled_when(move |cx| t.overrides("UseDefaultCaptureSettings", cx) && t.capture(cx).capture_transparent),
                self.path_number_row(
                    ui,
                    m::TaskSettingsWindow_ShadowOffset,
                    "capture-shadow-offset",
                    "CaptureSettings.CaptureShadowOffset",
                    NumberSpec::int(0.0, 1000.0),
                    move |cx| t.overrides("UseDefaultCaptureSettings", cx) && t.capture(cx).capture_transparent,
                ),
                self.check(m::TaskSettingsWindow_CaptureClientAreaForWindowCaptures, "CaptureSettings.CaptureClientArea", g),
            ]
            .into_iter()
            // The taskbar and the desktop icons are Windows calls. HDR correction is Windows and macOS.
            // Elsewhere they do nothing (D164, #1532, #1795).
            .chain(
                optional_capture_checks(
                    sharex_capture::CAN_HIDE_TASKBAR,
                    sharex_capture::CAN_HIDE_DESKTOP_ICONS,
                    sharex_capture::CAN_CORRECT_HDR,
                )
                .into_iter()
                .map(|(label, path)| self.check(label, path, g)),
            )
            .collect(),
        ));

        let ui_region = ui.clone();
        let region_grid = Row::Custom(Rc::new(move |window, cx| {
            let enabled = t.overrides("UseDefaultCaptureSettings", cx);
            let p = Theme::get(cx).palette.clone();
            // `AddGridLabel`'s `TextBlock`s keep their colour in the disabled card.
            let fg = p.text;
            let mut axis_box = |key: &'static str, axis: RegionAxis, min: f64, max: f64| {
                let name = tr(match axis {
                    RegionAxis::X => m::TaskSettingsWindow_X,
                    RegionAxis::Y => m::TaskSettingsWindow_Y,
                    RegionAxis::Width => m::TaskSettingsWindow_Width,
                    RegionAxis::Height => m::TaskSettingsWindow_Height,
                });
                let get: GetNumber = Rc::new(move |cx| {
                    let r = t.capture(cx).capture_custom_region;
                    match axis {
                        RegionAxis::X => r.x as f64,
                        RegionAxis::Y => r.y as f64,
                        RegionAxis::Width => r.width as f64,
                        RegionAxis::Height => r.height as f64,
                    }
                });
                let set: SetNumber = Rc::new(move |v, cx| {
                    t.update(cx, |task, defaults| {
                        task.ensure_section("CaptureSettings", defaults);
                        let cap = task.capture_settings.get_or_insert_with(Default::default);
                        cap.capture_custom_region = update_custom_region_component(cap.capture_custom_region, axis, v.trunc() as i32);
                    });
                });
                number_control(&ui_region, key, name, NumberSpec::int(min, max).enabled(enabled), get, set, window, cx)
            };
            let cell_label = |label: Key| {
                div()
                    .h(px(40.0))
                    .flex()
                    .items_center()
                    .font_weight(FontWeight::NORMAL)
                    .text_color(hsla(fg))
                    .child(tr(label))
            };
            div()
                .flex()
                .items_start()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(cell_label(m::TaskSettingsWindow_X))
                        .child(cell_label(m::TaskSettingsWindow_Width)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(axis_box("capture-region-x", RegionAxis::X, -100000.0, 100000.0))
                        .child(axis_box("capture-region-width", RegionAxis::Width, 0.0, 100000.0)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(cell_label(m::TaskSettingsWindow_Y))
                        .child(cell_label(m::TaskSettingsWindow_Height)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(axis_box("capture-region-y", RegionAxis::Y, -100000.0, 100000.0))
                        .child(axis_box("capture-region-height", RegionAxis::Height, 0.0, 100000.0)),
                )
                .into_any_element()
        }));

        let ui_select = ui.clone();
        let select_region_btn = Row::Custom(Rc::new(move |_, cx| {
            let enabled = t.overrides("UseDefaultCaptureSettings", cx);
            let p = Theme::get(cx).palette.clone();
            let ui_select = ui_select.clone();
            // `Button.compact`'s margin (0,4).
            div()
                .my(px(4.0))
                .flex()
                .child(compact_button(
                    "capture-select-region",
                    tr(m::TaskSettingsWindow_SelectRegionWithEllipsis),
                    enabled,
                    &p,
                    move |_, cx| select_custom_region(t, &ui_select, cx),
                ))
                .into_any_element()
        }));

        cards.push(Card::new(s(m::TaskSettingsWindow_PreconfiguredRegion), vec![
            region_grid.search_text([m::TaskSettingsWindow_X, m::TaskSettingsWindow_Y, m::TaskSettingsWindow_Width, m::TaskSettingsWindow_Height].map(tr)),
            select_region_btn.search_text([tr(m::TaskSettingsWindow_SelectRegionWithEllipsis)]),
        ]));
        cards.push(Card::new(
            s(m::TaskSettingsWindow_PreconfiguredWindow),
            vec![self.path_text_row(
                ui,
                m::TaskSettingsWindow_WindowTitle,
                "capture-custom-window",
                "CaptureSettings.CaptureCustomWindow",
                None,
                move |cx| t.overrides("UseDefaultCaptureSettings", cx),
            )],
        ));
        Page { id: "capture", level: 0, icon: i::CAMERA, title: s(m::TaskSettingsWindow_Capture), cards }
    }

    /// `BuildOcrPage`: the OCR options, under the capture override. Copying the text automatically is the window's
    /// option, so it is disabled while OCR runs silently (`BindEnabled(autoCopy, silent, invert: true)`).
    fn ocr_page(&self) -> Page {
        const SECTION: &str = "UseDefaultCaptureSettings";
        const SILENT: &str = "CaptureSettings.OCROptions.Silent";
        let t = self.t;
        let auto_copy = self
            .check(m::TaskSettingsWindow_AutomaticallyCopyResultsToClipboard, "CaptureSettings.OCROptions.AutoCopy", None)
            .enabled_when(move |cx| t.overrides(SECTION, cx) && !t.get(SILENT, cx).as_bool().unwrap_or(false));
        Page {
            id: "capture-ocr",
            level: 0,
            icon: i::TEXT_RECOGNITION,
            title: s(m::TaskSettingsWindow_OCR),
            cards: vec![Card::new(
                s(m::TaskSettingsWindow_OpticalCharacterRecognition),
                vec![
                    self.check(m::TaskSettingsWindow_ProcessOCRSilently, SILENT, Some(SECTION)),
                    auto_copy,
                    self.check(m::TaskSettingsWindow_CloseOCRWindowAfterOpeningServiceLink, "CaptureSettings.OCROptions.CloseWindowAfterOpeningServiceLink", Some(SECTION)),
                ],
            )],
        }
    }

    fn region_page(&self) -> Page {
        const SECTION: &str = "UseDefaultCaptureSettings";
        let g = Some(SECTION);
        const ACTIONS: &[&str] = &["None", "CancelCapture", "RemoveShapeCancelCapture", "RemoveShape", "SwapToolType", "CaptureFullscreen", "CaptureActiveMonitor", "CaptureLastRegion", "CaptureSelection"];
        // A literal, as the page is rebuilt on every render.
        macro_rules! r {
            ($name:literal) => {
                concat!("CaptureSettings.RegionCaptureOptions.", $name)
            };
        }
        Page {
            id: "capture-region",
            level: 0,
            icon: i::CROP,
            title: s(m::TaskSettingsWindow_RegionCapture),
            cards: vec![
                Card::new(
                    s(m::TaskSettingsWindow_Selection),
                    vec![
                        // Multi region mode keeps regions open for editing, so it always overrides quick capture
                        // (`BindEnabled(quickCapture, multiRegion, invert: true)`).
                        self.check(m::TaskSettingsWindow_QuickCapture, r!("QuickCapture"), g).enabled_when(self.own_and(SECTION, r!("MultiRegionMode"), true)),
                        self.check(m::TaskSettingsWindow_MultiRegionMode, r!("MultiRegionMode"), g),
                        self.check(m::TaskSettingsWindow_DetectWindowRegions, r!("DetectWindows"), g),
                        self.check(m::TaskSettingsWindow_AlsoDetectControlsInsideWindows, r!("DetectControls"), g).enabled_when(self.own_and(SECTION, r!("DetectWindows"), false)),
                        self.check(m::TaskSettingsWindow_RestrictCaptureAndCursorToTheActiveMonitor, r!("ActiveMonitorMode"), g),
                        self.number(m::TaskSettingsWindow_BackgroundDimStrengthPercent, r!("BackgroundDimStrength"), 0.0, 100.0).enabled_when(self.own(SECTION)),
                        self.check(m::TaskSettingsWindow_DimHoveredWindowsAndControls, r!("DimAllExceptSelection"), g),
                        self.check(m::TaskSettingsWindow_CompactRegionCaptureToolbar, r!("CompactToolbar"), g),
                        self.check(m::TaskSettingsWindow_UseCustomToolbarButtonSize, r!("UseCustomToolbarButtonSize"), g),
                        self.number(m::TaskSettingsWindow_ToolbarButtonSizePixels, r!("ToolbarButtonSize"), 16.0, 96.0)
                            .enabled_when(self.own_and(SECTION, r!("UseCustomToolbarButtonSize"), false)),
                        Row::button(s(m::TaskSettingsWindow_CustomizeToolbarWithEllipsis), { let t = self.t; move |_, cx| open_region_toolbar_editor(t, cx) })
                            .enabled_when(self.own(SECTION)),
                    ],
                ),
                Card::new(
                    s(m::TaskSettingsWindow_MouseActions),
                    vec![
                        self.combo(m::TaskSettingsWindow_RightClick, r!("RegionCaptureActionRightClick"), "RegionCaptureAction", ACTIONS, g),
                        self.combo(m::TaskSettingsWindow_MiddleClick, r!("RegionCaptureActionMiddleClick"), "RegionCaptureAction", ACTIONS, g),
                        self.combo(m::TaskSettingsWindow_Mouse4Click, r!("RegionCaptureActionX1Click"), "RegionCaptureAction", ACTIONS, g),
                        self.combo(m::TaskSettingsWindow_Mouse5Click, r!("RegionCaptureActionX2Click"), "RegionCaptureAction", ACTIONS, g),
                        self.combo(m::TaskSettingsWindow_MouseWheel, r!("MagnifierScrollAction"), "RegionCaptureMagnifierScrollAction", &["Resize", "Zoom"], g)
                            .tooltip(tr(m::TaskSettingsWindow_MouseWheelTooltip)),
                    ],
                ),
                Card::new(
                    s(m::TaskSettingsWindow_InformationAndMagnifier),
                    vec![
                        self.check(m::TaskSettingsWindow_ShowPositionAndSizeInfo, r!("ShowInfo"), g),
                        self.check(m::TaskSettingsWindow_UseCustomInfoText, r!("UseCustomInfoText"), g),
                        // `Check(..., customInfo), customInfoText`: the box under its check box, across the card,
                        // enabled while it is ticked (`BindEnabled(customInfoText, customInfo)`).
                        self.bare_text(r!("CustomInfoText")).code_menu(code_menu::PIXEL_INFO.to_vec()).enabled_when(self.own_and(SECTION, r!("UseCustomInfoText"), false)),
                        self.check(m::TaskSettingsWindow_ShowMagnifierNearCursor, r!("ShowMagnifier"), g),
                        self.check(m::TaskSettingsWindow_UseSquareMagnifier, r!("UseSquareMagnifier"), g).enabled_when(self.own_and(SECTION, r!("ShowMagnifier"), false)),
                        self.number(m::TaskSettingsWindow_MagnifierSize, r!("MagnifierSize"), 50.0, 500.0).enabled_when(self.own_and(SECTION, r!("ShowMagnifier"), false)),
                        self.number(m::TaskSettingsWindow_MagnifierPixelCount, r!("MagnifierPixelCount"), 3.0, 35.0).enabled_when(self.own_and(SECTION, r!("ShowMagnifier"), false)),
                        self.check(m::TaskSettingsWindow_ShowCenterCrosshair, r!("ShowCenterCrosshair"), g),
                        self.check(m::TaskSettingsWindow_ShowScreenWideCrosshair, r!("ShowScreenCrosshair"), g),
                        self.check(m::TaskSettingsWindow_ShowFPS, r!("ShowFPS"), g),
                    ],
                ),
            ],
        }
    }

    fn file_naming_page(&self, previews: &NamePreviews) -> Page {
        let g = Some("UseDefaultUploadSettings");
        let t = self.t;
        let mut cards: Vec<Card> = Vec::new();
        // `Row(Strings.TaskSettingsWindow_Preview, Hint(...))`: "Preview:" in the label column, the parsed name beside it.
        let preview = |window: bool| {
            let previews = previews.clone();
            Row::labeled(tr(m::TaskSettingsWindow_Preview), move |_, cx| {
                let (upload, advanced) = (t.upload(cx), t.advanced(cx));
                let auto_increment_number = AppState::get(cx).config.name_parser_auto_increment_number;
                let key = NamePreviewKey {
                    pattern: if window { upload.name_format_pattern_active_window.clone() } else { upload.name_format_pattern.clone() },
                    auto_increment_number,
                    time_zone: upload.use_custom_time_zone.then(|| upload.custom_time_zone.clone()),
                    max_lengths: (advanced.name_pattern_max_length, advanced.name_pattern_max_title_length),
                };
                let name = {
                    let mut previews = previews.borrow_mut();
                    let slot = &mut previews[usize::from(window)];
                    match slot {
                        Some((cached, name)) if *cached == key => name.clone(),
                        _ => {
                            let name = SharedString::from(build_file_naming_preview_parser(&upload, &advanced, auto_increment_number, window).parse(&key.pattern));
                            *slot = Some((key, name.clone()));
                            name
                        }
                    }
                };
                let p = sharex_ui::form::palette(cx);
                // TextBlock.hint: 12px Normal with Margin="0,4".
                gpui::IntoElement::into_any_element(sharex_ui::form::hint(name, &p).my(px(4.0)).font_weight(gpui::FontWeight::NORMAL))
            })
        };
        cards.push(Card::new(
            s(m::TaskSettingsWindow_NamePatterns),
            vec![
                // `NamePatternText`: each with the variables it can use (`AttachPatternMenu`).
                self.text(m::TaskSettingsWindow_CaptureOrClipboardUpload, "UploadSettings.NameFormatPattern")
                    .code_menu(code_menu::filename(&["%n", "%t", "%pn"]))
                    .enabled_when(self.own("UseDefaultUploadSettings")),
                preview(false),
                self.text(m::TaskSettingsWindow_WindowCapture, "UploadSettings.NameFormatPatternActiveWindow")
                    .code_menu(code_menu::filename(&["%n"]))
                    .enabled_when(self.own("UseDefaultUploadSettings")),
                preview(true),
                self.check(m::TaskSettingsWindow_UseNamePatternForFileUploads, "UploadSettings.FileUploadUseNamePattern", g),
                self.check(m::TaskSettingsWindow_ReplaceURLProblematicCharactersWithUnderscores, "UploadSettings.FileUploadReplaceProblematicCharacters", g),
                Row::number(tr(m::TaskSettingsWindow_AutoIncrementNumber), 0.0, i32::MAX as f64, |cx| AppState::get(cx).config.name_parser_auto_increment_number as f64, |v, cx| {
                    AppState::get_mut(cx).config.name_parser_auto_increment_number = v as i64
                })
                .enabled_when(self.own("UseDefaultUploadSettings")),
            ],
        ));
        let (tz_ids, tz_labels) = time_zone_options();
        let tz_ids_get = tz_ids.clone();
        let tz_ids_set = tz_ids;
        cards.push(Card::new(
            s(m::TaskSettingsWindow_TimeZone),
            vec![
                self.check(m::TaskSettingsWindow_UseCustomTimeZone, "UploadSettings.UseCustomTimeZone", g),
                Row::combo(
                    tr(m::TaskSettingsWindow_TimeZoneLabel),
                    tz_labels,
                    move |cx| time_zone_index(&tz_ids_get, &t.upload(cx).custom_time_zone),
                    move |idx, cx| {
                        if let Some(id) = tz_ids_set.get(idx) {
                            t.update(cx, |task, defaults| {
                                task.ensure_section("UploadSettings", defaults);
                                task.upload_settings.get_or_insert_with(Default::default).custom_time_zone = name_parser::TimeZone::parse(id);
                            });
                        }
                    },
                )
                .enabled_when(move |cx| t.overrides("UseDefaultUploadSettings", cx) && t.upload(cx).use_custom_time_zone),
            ],
        ));
        cards.push(Card::new(
            s(m::TaskSettingsWindow_URLReplacement),
            vec![
                self.check(m::TaskSettingsWindow_ReplaceResultURLUsingARegularExpression, "UploadSettings.URLRegexReplace", g),
                self.text(m::TaskSettingsWindow_Pattern, "UploadSettings.URLRegexReplacePattern")
                    .enabled_when(self.own_and("UseDefaultUploadSettings", "UploadSettings.URLRegexReplace", false)),
                self.text(m::TaskSettingsWindow_Replacement, "UploadSettings.URLRegexReplaceReplacement")
                    .enabled_when(self.own_and("UseDefaultUploadSettings", "UploadSettings.URLRegexReplace", false)),
            ],
        ));
        Page { id: "upload-file-naming", level: 0, icon: i::FILE_EDIT, title: s(m::TaskSettingsWindow_FileNaming), cards }
    }

    fn clipboard_page(&self) -> Page {
        let g = Some("UseDefaultUploadSettings");
        Page {
            id: "upload-clipboard",
            level: 0,
            icon: i::CLIPBOARD,
            title: s(m::TaskSettingsWindow_ClipboardUpload),
            cards: vec![Card::new(
                s(m::TaskSettingsWindow_ClipboardContent),
                vec![
                    self.check(m::TaskSettingsWindow_IfClipboardContainsAFileURLDownloadAndUploadIt, "UploadSettings.ClipboardUploadURLContents", g),
                    self.check(m::TaskSettingsWindow_IfClipboardContainsAURLUseURLShortener, "UploadSettings.ClipboardUploadShortenURL", g),
                    self.check(m::TaskSettingsWindow_IfClipboardContainsAURLShareItUsingURLSharingService, "UploadSettings.ClipboardUploadShareURL", g),
                    self.check(m::TaskSettingsWindow_IfClipboardContainsAFolderPathIndexAndUploadIt, "UploadSettings.ClipboardUploadAutoIndexFolder", g),
                ],
            )],
        }
    }

    fn uploader_filters_page(&self, editor: &Entity<UploaderFiltersEditorState>) -> Page {
        let t = self.t;
        let services = sorted_uploader_services();
        let service_names: Vec<SharedString> = services.iter().map(|svc| SharedString::from(svc.service_name())).collect();

        let editor_list = editor.clone();
        let list_row = Row::Custom(Rc::new(move |window, cx| {
            let scroll = sharex_ui::focus::keyed_scroll("uploader-filters-list", window, cx);
            let enabled = t.overrides("UseDefaultUploadSettings", cx);
            let filters = t.upload(cx).uploader_filters.clone();
            let selected = editor_list.read(cx).selected_row.filter(|&idx| idx < filters.len());
            let p = Theme::get(cx).palette.clone();
            let hover = hsla(p.control_background_hover);

            // One tab stop: Up, Down, Home and End move the selection.
            let focus = sharex_ui::focus::list_focus("uploader-filters-list", window, cx);
            let ring = sharex_ui::focus::keyboard_focused(&focus, window, cx);
            let current = sharex_ui::focus::keyboard_item(selected, filters.len());
            let select: Rc<dyn Fn(usize, &mut Window, &mut App)> = Rc::new({
                let (editor, scroll) = (editor_list.clone(), scroll.clone());
                move |idx, window, cx| {
                    if !t.overrides("UseDefaultUploadSettings", cx) {
                        return;
                    }
                    let Some(filter) = t.upload(cx).uploader_filters.get(idx).cloned() else { return };
                    scroll.scroll_to_item(idx);
                    let ext_text = filter.get_extensions();
                    let input_opt = editor.update(cx, |ed, cx| {
                        ed.selected_row = Some(idx);
                        if let Some(svc_idx) = uploader_service_index(&ed.services, &filter.uploader) {
                            ed.selected_service_idx = svc_idx;
                        }
                        ed.extensions_text = ext_text.clone();
                        cx.notify();
                        ed.extensions_input.clone()
                    });
                    if let Some(input) = input_opt {
                        input.set_text(ext_text, window, cx);
                    }
                    cx.refresh_windows();
                }
            });
            let list = sharex_ui::a11y::list_box(div().id("uploader-filters-list"), filters.len());
            let mut list = sharex_ui::focus::list_keys(list, &focus, filters.len(), current, sharex_ui::focus::ListKind::Vertical, {
                let select = select.clone();
                move |idx, window, cx| select(idx, window, cx)
            })
                .min_h(px(180.0))
                .max_h(px(260.0))
                .overflow_y_scroll()
                .track_scroll(&scroll)
                .p(px(4.0))
                .rounded(px(4.0))
                .scaled_border(1.0)
                .border_color(hsla(p.border))
                .bg(hsla(if enabled { p.background_main } else { p.control_background_disabled }))
                .when(!enabled, |d| d.opacity(0.6))
                .flex()
                .flex_col()
                .gap(px(2.0));

            for (idx, filter) in filters.iter().enumerate() {
                let is_selected = selected == Some(idx);
                let title = filter_title(filter);
                let (select, focus) = (select.clone(), focus.clone());
                let a11y = sharex_ui::a11y::OptionA11y::new(title.clone(), idx, is_selected, focus.is_focused(window) && current == Some(idx));
                list = list.child(
                    a11y.apply(div().id(("uploader-filter-row", idx)))
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(4.0))
                        .text_color(hsla(if is_selected {
                            p.accent_foreground
                        } else if enabled {
                            p.text
                        } else {
                            disabled_foreground(&p)
                        }))
                        .when(is_selected, |d| d.bg(accent_gradient(&p)))
                        .when(!is_selected && enabled, |d| d.hover(move |s| s.bg(hover)))
                        .when(enabled, |d| {
                            d.cursor_pointer().on_click(move |_, window, cx| {
                                sharex_ui::focus::list_clicked(&focus, idx, current, window, cx);
                                select(idx, window, cx);
                            })
                        })
                        .child(title)
                        .relative()
                        .when(ring && current == Some(idx), |d| d.child(sharex_ui::combo::focus_ring(&p))),
                );
            }

            list.vertical_scroll_bar_inside_border(&scroll, 1.0, cx).into_any_element()
        }));

        let editor_combo_get = editor.clone();
        let editor_combo_set = editor.clone();
        let uploader_row = Row::combo(
            tr(m::TaskSettingsWindow_Uploader),
            service_names,
            move |cx| editor_combo_get.read(cx).selected_service_idx,
            move |idx, cx| {
                editor_combo_set.update(cx, |ed, cx| {
                    ed.selected_service_idx = idx;
                    cx.notify();
                });
            },
        )
        .enabled_when(move |cx| t.overrides("UseDefaultUploadSettings", cx));

        let editor_ext = editor.clone();
        let extensions_row = Row::Custom(Rc::new(move |window, cx| {
            let enabled = t.overrides("UseDefaultUploadSettings", cx);
            let p = Theme::get(cx).palette.clone();
            let input_state = ensure_extensions_input(&editor_ext, window, cx);
            // The label keeps its colour while the box is disabled: an Avalonia `TextBlock` has no disabled look.
            let label_fg = p.text;
            sharex_ui::focus::skip_input(&input_state, !enabled, cx);
            let control = takes_no_pointer(settings_text_box_for(&gpui::Focusable::focus_handle(&input_state, cx), enabled, &p, &Theme::get(cx).density), enabled)
                .min_w(px(300.0))
                .flex_1()
                .child(sharex_ui::text_menu::input(disabled_text(sharex_ui::a11y::text_input(frame_input(&input_state), tr(m::TaskSettingsWindow_Extensions)), enabled, &p), &input_state))
                .into_any_element();
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(sharex_ui::settings::row_label(210.0, hsla(label_fg)).child(tr(m::TaskSettingsWindow_Extensions)))
                .child(div().flex_1().flex().child(control))
                .into_any_element()
        }));

        let hint_row = Row::hint(tr(m::TaskSettingsWindow_SeparateExtensionsWithCommasForExamplePngJpgJpeg));

        let editor_add = editor.clone();
        let editor_upd = editor.clone();
        let editor_rem = editor.clone();
        let buttons_row = Row::Custom(Rc::new(move |_, cx| {
            let enabled = t.overrides("UseDefaultUploadSettings", cx);
            let p = Theme::get(cx).palette.clone();
            let editor_add = editor_add.clone();
            let editor_upd = editor_upd.clone();
            let editor_rem = editor_rem.clone();

            // `ButtonRow` (spacing 6) of `Button.compact`s (margin 0,4).
            div()
                .my(px(4.0))
                .flex()
                .gap(px(6.0))
                .child(compact_button("filter-add", tr(m::TaskSettingsWindow_Add), enabled, &p, move |_, cx| {
                    let Some((service, extensions)) = read_editor_filter_inputs(&editor_add, cx) else { return };
                    let filter = build_uploader_filter(service, &extensions);
                    let mut added_idx = 0;
                    t.update(cx, |task, defaults| {
                        added_idx = add_uploader_filter(task, defaults, filter);
                    });
                    editor_add.update(cx, |ed, cx| {
                        ed.selected_row = Some(added_idx);
                        cx.notify();
                    });
                    crate::main_window::refresh(cx);
                    cx.refresh_windows();
                }))
                .child(compact_button("filter-update", tr(m::TaskSettingsWindow_Update), enabled, &p, move |_, cx| {
                    let Some(selected) = editor_upd.read(cx).selected_row else { return };
                    let Some((service, extensions)) = read_editor_filter_inputs(&editor_upd, cx) else { return };
                    let filter = build_uploader_filter(service, &extensions);
                    t.update(cx, |task, defaults| {
                        update_uploader_filter(task, defaults, selected, filter);
                    });
                    crate::main_window::refresh(cx);
                    cx.refresh_windows();
                }))
                .child(compact_button("filter-remove", tr(m::TaskSettingsWindow_Remove), enabled, &p, move |window, cx| {
                    let Some(selected) = editor_rem.read(cx).selected_row else { return };
                    let mut next_selection = None;
                    t.update(cx, |task, defaults| {
                        next_selection = remove_uploader_filter(task, defaults, selected);
                    });
                    let next_filter = next_selection.and_then(|i| t.upload(cx).uploader_filters.get(i).cloned());
                    let input_to_sync = editor_rem.update(cx, |ed, cx| {
                        ed.selected_row = next_selection;
                        if let Some(ref f) = next_filter {
                            if let Some(svc_idx) = uploader_service_index(&ed.services, &f.uploader) {
                                ed.selected_service_idx = svc_idx;
                            }
                            ed.extensions_text = f.get_extensions();
                        }
                        cx.notify();
                        ed.extensions_input.clone()
                    });
                    if let (Some(f), Some(input)) = (next_filter, input_to_sync) {
                        input.set_text(f.get_extensions(), window, cx);
                    }
                    crate::main_window::refresh(cx);
                    cx.refresh_windows();
                }))
                .into_any_element()
        }));

        Page {
            id: "upload-filters",
            level: 0,
            icon: i::FILTER,
            title: s(m::TaskSettingsWindow_UploaderFilters),
            cards: vec![Card::new(tr(m::TaskSettingsWindow_Filters), vec![
                list_row,
                uploader_row,
                extensions_row.search_text([tr(m::TaskSettingsWindow_Extensions)]),
                hint_row,
                buttons_row.search_text([m::TaskSettingsWindow_Add, m::TaskSettingsWindow_Update, m::TaskSettingsWindow_Remove].map(tr)),
            ])],
        }
    }

    /// `BuildAdvancedPage`: a titled card for each `[Category]` of `TaskSettingsAdvanced`'s properties, in the order of
    /// their first property, each property titled by `GetAdvancedSettingTitle`, under "Override advanced settings"
    /// (`EnabledCard(_advancedOverride, ...)`).
    fn advanced_page(&self) -> Page {
        const SECTION: &str = "UseDefaultAdvancedSettings";
        let mut cards: Vec<Card> = self.override_card(m::TaskSettingsWindow_OverrideAdvancedSettings, SECTION, None).into_iter().collect();
        for (category, settings) in advanced_categories() {
            let rows = settings.into_iter().map(|setting| self.advanced_row(setting).enabled_when(self.own(SECTION))).collect();
            cards.push(Card::new(s(advanced_category_title(category)), rows));
        }
        Page { id: "advanced", level: 0, icon: i::SLIDERS, title: s(m::TaskSettingsWindow_Advanced), cards }
    }

    /// `AdvancedEditor` for one property: a check box titled by the property for a `bool`, otherwise
    /// `Row(title + ":", editor)`.
    fn advanced_row(&self, setting: &'static AdvancedSetting) -> Row {
        let t = self.t;
        let path = setting.path;
        let label = format!("{}:", tr(setting.title));
        let get_text = move |cx: &App| t.get(path, cx).as_str().unwrap_or_default().to_string();
        let set_text = move |v: String, cx: &mut App| t.set(path, Value::String(v), cx);
        match setting.kind {
            AdvancedKind::Check => Row::check(tr(setting.title), move |cx| t.get(path, cx).as_bool().unwrap_or(false), move |v, cx| t.set(path, Value::Bool(v), cx)),
            // `Number(..., int.MinValue, int.MaxValue)`.
            AdvancedKind::Number => Row::number(label, i32::MIN as f64, i32::MAX as f64, move |cx| t.get(path, cx).as_f64().unwrap_or(0.0), move |v, cx| {
                t.set(path, Value::from(v as i64), cx)
            }),
            AdvancedKind::Text => Row::text(label, get_text, set_text),
            // `AcceptsReturn`, `TextWrapping = Wrap`, `MinHeight = 80`.
            AdvancedKind::CustomText => Row::text_area(label, 80.0, get_text, set_text),
            AdvancedKind::UploadFormat => Row::text(label, get_text, set_text).code_menu(code_menu::upload_info()),
            AdvancedKind::Extensions => Row::text(
                label,
                move |cx| {
                    let list: Vec<String> = t.get(path, cx).as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
                    join_extensions(&list)
                },
                move |v, cx| t.set(path, Value::Array(split_extensions(&v).into_iter().map(Value::String).collect()), cx),
            ),
        }
    }

    #[cfg(feature = "routes-ui")]
    fn upload_routes_card(&self, cx: &App) -> Card {
        let t = self.t;
        let table = AppState::get(cx).routes.snapshot();
        let mut rows = vec![
            Row::hint(fill(
                m::TaskSettingsWindow_RoutesSummary,
                &[&table.file_type_overrides.len().to_string(), &table.routes.len().to_string(), &table.instances.len().to_string()],
            )),
            Row::button(tr(m::TaskSettingsWindow_EditRoutes), |_, cx| crate::destination_routes::open_tab(crate::destination_routes::TAB_EXTENSION_ROUTES, cx)),
        ];
        if t != Target::Default && !table.routes.is_empty() {
            rows.push(Row::hint(fill(m::TaskSettingsWindow_RouteOverridesHint, &[tr(m::TaskSettingsWindow_UseDefaultRoute)])));
            for route in &table.routes {
                let ft_key = route.file_type.to_key();
                let ft_name = file_type_name(&table, &route.file_type);
                let compat = table.compatible_instances_for(&route.file_type);
                let default_label = match table.instance_by_id(&route.instance_id) {
                    Some(inst) => fill(m::TaskSettingsWindow_UseDefaultRouteOf, &[&inst.name]),
                    None => tr(m::TaskSettingsWindow_UseDefaultRoute).to_string(),
                };
                let mut labels: Vec<SharedString> = Vec::with_capacity(compat.len() + 1);
                labels.push(SharedString::from(default_label));
                let mut ids: Vec<Option<String>> = Vec::with_capacity(compat.len() + 1);
                ids.push(None);
                for inst in compat {
                    labels.push(SharedString::from(format!("{} [{}]", inst.name, inst.uploader)));
                    ids.push(Some(inst.id.clone()));
                }
                let key_get = ft_key.clone();
                let ids_get = ids.clone();
                let key_set = ft_key;
                let ids_set = ids;
                rows.push(Row::combo(
                    ft_name,
                    labels,
                    move |cx| {
                        let raw = t.raw(cx);
                        let cur = raw
                            .route_overrides
                            .iter()
                            .find(|o| o.file_type.eq_ignore_ascii_case(&key_get))
                            .and_then(|o| o.instance_id.as_deref());
                        match cur {
                            Some(id) => ids_get.iter().position(|cand| cand.as_deref() == Some(id)).unwrap_or(0),
                            None => 0,
                        }
                    },
                    move |idx, cx| {
                        let chosen = ids_set.get(idx).cloned().flatten();
                        let key = key_set.clone();
                        t.update(cx, |task, _| {
                            task.route_overrides.retain(|o| !o.file_type.eq_ignore_ascii_case(&key));
                            if let Some(inst_id) = chosen {
                                task.route_overrides.push(TaskRouteOverride { file_type: key, instance_id: Some(inst_id) });
                            }
                        });
                    },
                ));
            }
        }
        Card::new(tr(m::TaskSettingsWindow_FileExtensionDestinationRoutes), rows)
    }

    #[cfg_attr(not(feature = "routes-ui"), allow(unused_variables))]
    fn upload_page(&self, cx: &App) -> Page {
        #[cfg_attr(not(feature = "routes-ui"), allow(unused_mut))]
        let mut cards: Vec<Card> = self
            .override_card(m::TaskSettingsWindow_OverrideUploadSettings, "UseDefaultUploadSettings", None)
            .into_iter()
            .collect();
        #[cfg(feature = "routes-ui")]
        cards.push(self.upload_routes_card(cx));
        Page { id: "upload", level: 0, icon: i::UPLOAD, title: s(m::TaskSettingsWindow_Upload), cards }
    }

    fn tools_page(&self, ui: &Entity<TaskSettingsUiState>) -> Page {
        let t = self.t;
        let g = Some("UseDefaultToolsSettings");
        let mut cards: Vec<Card> = self
            .override_card(m::TaskSettingsWindow_OverrideToolsSettings, "UseDefaultToolsSettings", Some(ui))
            .into_iter()
            .collect();
        cards.push(Card::new(
            s(m::TaskSettingsWindow_ScreenColorPicker),
            vec![
                self.path_text_row(
                    ui,
                    m::TaskSettingsWindow_Format,
                    "tools-picker-format",
                    "ToolsSettings.ScreenColorPickerOptions.Format",
                    Some(code_menu::PIXEL_INFO.to_vec()),
                    move |cx| t.overrides("UseDefaultToolsSettings", cx),
                ),
                self.path_text_row(
                    ui,
                    m::TaskSettingsWindow_FormatCtrlPlusClick,
                    "tools-picker-format-ctrl",
                    "ToolsSettings.ScreenColorPickerOptions.FormatCtrl",
                    Some(code_menu::PIXEL_INFO.to_vec()),
                    move |cx| t.overrides("UseDefaultToolsSettings", cx),
                ),
                self.path_text_row(
                    ui,
                    m::TaskSettingsWindow_InfoText,
                    "tools-picker-info-text",
                    "ToolsSettings.ScreenColorPickerOptions.InfoText",
                    Some(code_menu::PIXEL_INFO.to_vec()),
                    move |cx| t.overrides("UseDefaultToolsSettings", cx),
                ),
                self.check(
                    m::TaskSettingsWindow_ShowMagnifier,
                    "ToolsSettings.ScreenColorPickerOptions.ShowMagnifier",
                    g,
                ),
            ],
        ));
        Page { id: "tools", level: 0, icon: i::WRENCH, title: s(m::TaskSettingsWindow_Tools), cards }
    }

    /// `BuildMouseHighlighterPage`: the Mouse highlighter settings in a card, enabled while the tools settings are
    /// this target's own.
    fn mouse_highlighter_page(&self, ui: &Entity<TaskSettingsUiState>) -> Page {
        use crate::mouse_highlighter_settings::{GetOptions, MouseHighlighterSettings, SetOptions};
        let t = self.t;
        let ui = ui.clone();
        let view = Row::Custom(Rc::new(move |window, cx| {
            let existing = ui.read(cx).mouse_highlighter.clone();
            let view = match existing {
                Some(view) => view,
                None => {
                    let get: GetOptions = Rc::new(move |cx| t.shown(cx).tools().mouse_highlighter_options);
                    let set: SetOptions = Rc::new(move |o, cx| {
                        t.update(cx, |task, defaults| {
                            task.ensure_section("ToolsSettings", defaults);
                            task.tools_settings.get_or_insert_with(Default::default).mouse_highlighter_options = o;
                        })
                    });
                    let enabled = Rc::new(move |cx: &App| t.overrides("UseDefaultToolsSettings", cx));
                    // A running highlighter uses the default task settings' options.
                    let view = cx.new(|cx| MouseHighlighterSettings::new(get, set, enabled, t == Target::Default, window, cx));
                    ui.update(cx, |u, _| u.mouse_highlighter = Some(view.clone()));
                    view
                }
            };
            view.into_any_element()
        }));
        Page {
            id: "tools-mouse-highlighter",
            level: 0,
            icon: i::POINTER_CLICK,
            title: s(m::MouseHighlighter),
            cards: vec![Card::new(s(m::MouseHighlighter), vec![view]).search_terms(crate::mouse_highlighter_settings::search_terms())],
        }
    }

    fn image_editor_page(&self) -> Page {
        let t = self.t;
        let g = Some("UseDefaultToolsSettings");
        // `CanvasFillColorPicker`: a `ColorPickerDropdown` (the swatch and a chevron) whose changes apply live.
        let canvas_fill_color = Row::color(
            tr(m::TaskSettingsWindow_CanvasFillColor),
            move |cx| t.shown(cx).image_editor_options().canvas_fill_color,
            move |color, cx| {
                t.update(cx, |task, defaults| {
                    set_canvas_fill_color(task, defaults, color);
                });
            },
        )
        .enabled_when(move |cx| t.overrides("UseDefaultToolsSettings", cx));

        Page {
            id: "tools-image-editor",
            level: 1,
            icon: i::IMAGE,
            title: s(m::TaskSettingsWindow_ImageEditor),
            cards: vec![Card::new(
                s(m::TaskSettingsWindow_General),
                vec![
                    self.check(m::TaskSettingsWindow_RememberWindowState, "ToolsSettings.ImageEditorOptions.RememberWindowState", g),
                    self.check(m::TaskSettingsWindow_AutoSizeWindow, "ToolsSettings.ImageEditorOptions.AutoSizeWindow", g),
                    self.check(m::TaskSettingsWindow_ShowExitConfirmation, "ToolsSettings.ImageEditorOptions.ShowExitConfirmation", g),
                    self.check(m::TaskSettingsWindow_ZoomToFitOnOpen, "ToolsSettings.ImageEditorOptions.ZoomToFitOnOpen", g),
                    self.check(m::TaskSettingsWindow_QuickCrop, "ToolsSettings.ImageEditorOptions.QuickCrop", g),
                    self.check(m::TaskSettingsWindow_RightClickDeletesShape, "ToolsSettings.ImageEditorOptions.RightClickDeletesShape", g),
                    self.check(m::TaskSettingsWindow_AutoCloseEditorOnTask, "ToolsSettings.ImageEditorOptions.AutoCloseEditorOnTask", g),
                    self.check(m::TaskSettingsWindow_AutoCopyImageToClipboard, "ToolsSettings.ImageEditorOptions.AutoCopyImageToClipboard", g),
                    self.check(m::TaskSettingsWindow_ShowInsertImageDialog, "ToolsSettings.ImageEditorOptions.ShowInsertImageDialog", g),
                    self.check(m::TaskSettingsWindow_AutoExpandCanvas, "ToolsSettings.ImageEditorOptions.AutoExpandCanvas", g),
                    canvas_fill_color,
                    self.check(m::TaskSettingsWindow_ShowNotifications, "ToolsSettings.ImageEditorOptions.ShowNotifications", g),
                    self.check(m::TaskSettingsWindow_CompactImageEditorToolbar, "ToolsSettings.ImageEditorOptions.CompactToolbar", g),
                    Row::button(s(m::TaskSettingsWindow_CustomizeToolbarWithEllipsis), move |_, cx| open_editor_toolbar_editor(t, cx))
                        .enabled_when(self.own("UseDefaultToolsSettings")),
                ],
            )],
        }
    }

    fn path_number_row(
        &self,
        ui: &Entity<TaskSettingsUiState>,
        label: Key,
        key: &'static str,
        path: &'static str,
        spec: NumberSpec,
        enabled: impl Fn(&App) -> bool + 'static,
    ) -> Row {
        let t = self.t;
        let ui = ui.clone();
        Row::Custom(Rc::new(move |window, cx| {
            let is_enabled = enabled(cx);
            let p = Theme::get(cx).palette.clone();
            // The label keeps its colour while the box is disabled: an Avalonia `TextBlock` has no disabled look.
            let fg = p.text;
            let get: GetNumber = Rc::new(move |cx| t.get(path, cx).as_f64().unwrap_or(0.0));
            let set: SetNumber = Rc::new(move |v, cx| {
                // `(int)value` drops a typed fraction; a float setting keeps what was typed.
                let value = if spec.is_float { Value::from(v) } else { Value::from(v.trunc() as i64) };
                t.set(path, value, cx);
            });
            let control = number_control(&ui, key, tr(label), spec.enabled(is_enabled), get, set, window, cx);
            // A tooltip the row has shows over the label's text and the box only.
            sharex_ui::settings::labeled_row(tr(label), 210.0, hsla(fg), control.into_any_element(), false)
        }))
        .search_text([tr(label)])
    }

    fn path_text_row(
        &self,
        ui: &Entity<TaskSettingsUiState>,
        label: Key,
        key: &'static str,
        path: &'static str,
        code_menu: Option<Vec<code_menu::CodeEntry>>,
        enabled: impl Fn(&App) -> bool + 'static,
    ) -> Row {
        let t = self.t;
        let ui = ui.clone();
        let text = row_label_text(label, crate::sys::CMD_CLICK_LABELS);
        Row::Custom(Rc::new(move |window, cx| {
            let is_enabled = enabled(cx);
            let p = Theme::get(cx).palette.clone();
            // The label keeps its colour while the box is disabled: an Avalonia `TextBlock` has no disabled look.
            let fg = p.text;
            let current = t.get(path, cx).as_str().unwrap_or_default().to_string();
            let input_state = ensure_ui_input(
                &ui,
                key,
                current,
                move |val, cx| {
                    t.set(path, Value::String(val), cx);
                },
                window,
                cx,
            );
            sharex_ui::focus::skip_input(&input_state, !is_enabled, cx);
            let control = takes_no_pointer(settings_text_box_for(&gpui::Focusable::focus_handle(&input_state, cx), is_enabled, &p, &Theme::get(cx).density), is_enabled)
                .min_w(px(300.0))
                .flex_1()
                .child({
                    let input = sharex_ui::text_menu::input(disabled_text(sharex_ui::a11y::text_input(frame_input(&input_state), text), is_enabled, &p), &input_state);
                    match &code_menu {
                        Some(entries) => input.code_menu(entries.clone()),
                        None => input,
                    }
                })
                .into_any_element();
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(sharex_ui::settings::row_label(210.0, hsla(fg)).child(text))
                .child(div().flex_1().flex().child(control))
                .into_any_element()
        }))
        .search_text([text])
    }
}

/// A text row's label. The screen color picker's Format (Ctrl + click) row names Cmd on macOS, where the picker takes
/// Cmd+click (`Modifiers::secondary`), in every language (D172).
fn row_label_text(label: Key, cmd_click: bool) -> &'static str {
    if cmd_click && label == m::TaskSettingsWindow_FormatCtrlPlusClick {
        return tr(m::TaskSettingsWindow_FormatCmdPlusClick);
    }
    tr(label)
}

const PNG_FILTER_ENTRIES: &[(&str, Key)] = &[
    ("AllFilters", m::TaskSettingsWindow_PNGFilterAutomatic),
    ("None", m::TaskSettingsWindow_PNGFilterNone),
    ("Sub", m::TaskSettingsWindow_PNGFilterSub),
    ("Up", m::TaskSettingsWindow_PNGFilterUp),
    ("Avg", m::TaskSettingsWindow_PNGFilterAverage),
    ("Paeth", m::TaskSettingsWindow_PNGFilterPaeth),
];

const JPEG_SUBSAMPLING_ENTRIES: &[(&str, Key)] = &[
    ("Downsample420", m::TaskSettingsWindow_JPEGSubsampling420),
    ("Downsample422", m::TaskSettingsWindow_JPEGSubsampling422),
    ("Downsample444", m::TaskSettingsWindow_JPEGSubsampling444),
];

/// `EImageFormat` in the C# combo's order.
const IMAGE_FORMAT_NAMES: [&str; 5] = ["PNG", "JPEG", "WEBP", "GIF", "BMP"];

/// The format's text in the Image format combo: `GetLocalizedDescription`, whose fallback for a value with no RESX
/// entry is its `[Description]` (`EImageFormat` has no entries; WEBP's description is "WebP").
fn image_format_description(name: &'static str) -> &'static str {
    match name {
        "WEBP" => sharex_l10n::enum_description("EImageFormat", name, "WebP"),
        _ => text::enum_description("EImageFormat", name),
    }
}

/// A row of the Image quality card that only some formats show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EncoderRow {
    PngBitDepth,
    PngCompressionLevel,
    PngFilter,
    JpegQuality,
    JpegSubsampling,
    GifQuality,
    BmpBitDepth,
    WebPLossless,
    WebPQuality,
    WebPCompressionEffort,
}

/// The rows between Image format and If file exists, in order: `UpdateEncoderVisibility` shows one format's group,
/// and in WebP's `UpdateWebPOptionsVisibility` shows Quality while lossy and Compression effort while lossless.
fn encoder_rows(format: ImageFormat, webp_lossless: bool) -> &'static [EncoderRow] {
    use EncoderRow::*;
    match format {
        ImageFormat::PNG => &[PngBitDepth, PngCompressionLevel, PngFilter],
        ImageFormat::JPEG => &[JpegQuality, JpegSubsampling],
        ImageFormat::GIF => &[GifQuality],
        ImageFormat::BMP => &[BmpBitDepth],
        ImageFormat::WEBP if webp_lossless => &[WebPLossless, WebPCompressionEffort],
        ImageFormat::WEBP => &[WebPLossless, WebPQuality],
    }
}

/// The Automatic JPEG card is hidden while the format is JPEG itself.
fn shows_automatic_jpeg(format: ImageFormat) -> bool {
    format != ImageFormat::JPEG
}

/// Size limit and Adjust JPEG quality follow the card (the target's own image settings) and Use JPEG (`BindEnabled`).
fn automatic_jpeg_rows_enabled(own_image_settings: bool, auto_use_jpeg: bool) -> bool {
    own_image_settings && auto_use_jpeg
}

fn png_filter_index(name: &str) -> usize {
    PNG_FILTER_ENTRIES.iter().position(|(n, _)| *n == name).unwrap_or(0)
}

fn jpeg_subsampling_index(name: &str) -> usize {
    JPEG_SUBSAMPLING_ENTRIES.iter().position(|(n, _)| *n == name).unwrap_or(0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RegionAxis {
    X,
    Y,
    Width,
    Height,
}

fn update_custom_region_component(rect: DRect, axis: RegionAxis, value: i32) -> DRect {
    match axis {
        RegionAxis::X => DRect { x: value.clamp(-100000, 100000), ..rect },
        RegionAxis::Y => DRect { y: value.clamp(-100000, 100000), ..rect },
        RegionAxis::Width => DRect { width: value.clamp(0, 100000), ..rect },
        RegionAxis::Height => DRect { height: value.clamp(0, 100000), ..rect },
    }
}

fn apply_custom_region_selection(task: &mut TaskSettings, defaults: &TaskSettings, rect: DRect) {
    task.ensure_section("CaptureSettings", defaults);
    task.capture_settings.get_or_insert_with(Default::default).capture_custom_region = rect;
}

fn set_canvas_fill_color(task: &mut TaskSettings, defaults: &TaskSettings, color: Rgba8) {
    task.ensure_section("ToolsSettings", defaults);
    let mut options = task.image_editor_options();
    options.canvas_fill_color = color;
    task.set_image_editor_options(&options);
}

fn select_custom_region(t: Target, ui: &Entity<TaskSettingsUiState>, cx: &mut App) {
    let task = t.shown(cx).into_owned();
    let ui = ui.clone();
    let done = move |selection: Option<(image::RgbaImage, (i32, i32))>, cx: &mut App| {
        let Some((image, (x, y))) = selection else { return };
        let region = DRect {
            x: x.clamp(-100000, 100000),
            y: y.clamp(-100000, 100000),
            width: (image.width() as i32).clamp(0, 100000),
            height: (image.height() as i32).clamp(0, 100000),
        };
        t.update(cx, |task, defaults| {
            apply_custom_region_selection(task, defaults, region);
        });
        ui.update(cx, |u, _| {
            for key in ["capture-region-x", "capture-region-y", "capture-region-width", "capture-region-height"] {
                u.inputs.remove(key);
            }
        });
        crate::main_window::refresh(cx);
        cx.refresh_windows();
    };
    crate::jobs::select_region(&task, Box::new(done), cx);
}

struct TaskSettingsUiState {
    inputs: HashMap<String, (Entity<InputState>, Subscription)>,
    /// The value of each number box (`NumericUpDown.Value`), by the key of its input, made with the input.
    numbers: HashMap<String, Rc<std::cell::RefCell<sharex_ui::numeric::NumberBox>>>,
    /// The Mouse highlighter page's settings, made the first time the page shows.
    mouse_highlighter: Option<Entity<crate::mouse_highlighter_settings::MouseHighlighterSettings>>,
    /// Cached capture devices and dropdown state for the Screen recorder page.
    screen_recorder: screen_recorder::ScreenRecorderUiState,
    /// Weak handle to the owning `SettingsView` for cross-page navigation buttons.
    settings_view: Option<gpui::WeakEntity<sharex_ui::settings::SettingsView>>,
    /// The File naming page's two previews (capture, then window capture), each with the inputs it was parsed from.
    /// A pattern with random or time variables gives a new name on every parse, so the preview is parsed again only
    /// when its pattern, the auto increment number or the time zone changes (`UpdateNameFormatPreviews`), not on
    /// every render.
    name_previews: NamePreviews,
    /// The monitors connected as the window opened, for the toast and capture monitor lists (`ToastMonitorCombo` builds
    /// its list once).
    toast_screens: Vec<ToastScreen>,
}

type NamePreviews = Rc<std::cell::RefCell<[Option<(NamePreviewKey, SharedString)>; 2]>>;

/// What a File naming preview is parsed from.
#[derive(PartialEq)]
struct NamePreviewKey {
    pattern: String,
    auto_increment_number: i64,
    time_zone: Option<name_parser::TimeZone>,
    /// Of the name and of the window's title in it.
    max_lengths: (i32, i32),
}

impl TaskSettingsUiState {
    fn new() -> Self {
        Self {
            inputs: HashMap::new(),
            numbers: HashMap::new(),
            mouse_highlighter: None,
            screen_recorder: screen_recorder::ScreenRecorderUiState::new(),
            settings_view: None,
            name_previews: NamePreviews::default(),
            toast_screens: toast_screens(),
        }
    }
}

/// The monitors connected now, with their display names, for the toast and capture monitor lists.
pub(crate) fn toast_screens() -> Vec<ToastScreen> {
    let names = sharex_capture::monitor_display_names();
    sharex_capture::monitors()
        .unwrap_or_default()
        .into_iter()
        .map(|m| {
            let display_name = names.iter().find(|(device, _)| device.eq_ignore_ascii_case(&m.name)).map(|(_, n)| n.clone()).unwrap_or_default();
            ToastScreen { device: m.name, display_name, primary: m.primary, bounds: (m.bounds.x, m.bounds.y, m.bounds.width, m.bounds.height) }
        })
        .collect()
}

/// "Override after capture tasks": going on starts from the default tasks, as the window showed them until then
/// (`SetDefaultSettings` as it opens), so nothing changes before a task is picked.
fn set_after_capture_overridden(task: &mut TaskSettings, overridden: bool, defaults: &TaskSettings) {
    if overridden && task.use_default_after_capture_job {
        task.after_capture_job = defaults.after_capture_job;
    }
    task.use_default_after_capture_job = !overridden;
}

/// [`set_after_capture_overridden`] for "Override after upload tasks".
fn set_after_upload_overridden(task: &mut TaskSettings, overridden: bool, defaults: &TaskSettings) {
    if overridden && task.use_default_after_upload_job {
        task.after_upload_job = defaults.after_upload_job;
    }
    task.use_default_after_upload_job = !overridden;
}

/// Whether a hotkey's screenshots folder box and its "Browse..." are enabled: while "Override screenshots folder" is
/// on (`BindEnabled(folderText, folderOverride)`, `BindEnabled(browseFolder, folderOverride)`).
fn screenshots_folder_enabled(task: &TaskSettings) -> bool {
    task.override_screenshots_folder
}

/// "Browse..." of a hotkey's screenshots folder: picks a folder (`PickFolderAsync(ChooseScreenshotsFolder)`, which
/// gives no start folder, so the picker opens where the system's picker does, not at the box's folder). The picker
/// opens over the settings window, the active window when the button is clicked. A folder picked goes in the box; a
/// cancelled picker changes nothing.
fn browse_screenshots_folder(t: Target, cx: &mut App) {
    let receiver = sharex_ui::open_dialog::prompt_for_path(sharex_ui::open_dialog::OpenOptions::folder().title(tr(m::TaskSettingsWindow_ChooseScreenshotsFolder)), cx);
    cx.spawn(async move |cx| {
        if let Some(path) = receiver.await {
            cx.update(|cx| {
                t.update(cx, |task, _| task.screenshots_folder = path.to_string_lossy().into_owned());
                cx.refresh_windows();
            });
        }
    })
    .detach();
}

/// "..." of a custom sound: picks the WAV file (`PickFileAsync(ChooseAudioFile, WaveAudio, "*.wav")`).
fn browse_sound(t: Target, file_path: &'static str, cx: &mut App) {
    let receiver = sharex_ui::open_dialog::prompt_for_path(sharex_ui::open_dialog::OpenOptions::file().file_types(crate::picker_types::wave_types()).title(tr(m::TaskSettingsWindow_ChooseAudioFile)), cx);
    cx.spawn(async move |cx| {
        if let Some(path) = receiver.await {
            cx.update(|cx| {
                t.set(file_path, Value::String(path.to_string_lossy().into_owned()), cx);
                cx.refresh_windows();
            });
        }
    })
    .detach();
}

fn ensure_ui_input(
    ui: &Entity<TaskSettingsUiState>,
    key: &str,
    initial: String,
    on_change: impl Fn(String, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Entity<InputState> {
    ensure_ui_input_with_enter(ui, key, initial, on_change, None, window, cx)
}

/// [`ensure_ui_input`] with `on_enter` run on Enter (a number box's commit).
fn ensure_ui_input_with_enter(
    ui: &Entity<TaskSettingsUiState>,
    key: &str,
    initial: String,
    on_change: impl Fn(String, &mut App) + 'static,
    on_enter: Option<Rc<dyn Fn(&mut App)>>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<InputState> {
    if let Some((existing, _)) = ui.read(cx).inputs.get(key) {
        return existing.clone();
    }
    let input_state = cx.new(|cx| InputState::new(window, cx).default_value(initial));
    let sub = cx.subscribe(&input_state, move |state, e: &InputEvent, cx| {
        if matches!(e, InputEvent::Change) {
            let val = state.read(cx).value().to_string();
            on_change(val, cx);
            crate::main_window::refresh(cx);
        } else if let (InputEvent::PressEnter { .. }, Some(on_enter)) = (e, &on_enter) {
            on_enter(cx);
        }
    });
    ui.update(cx, |u, _| {
        u.inputs.insert(key.to_string(), (input_state.clone(), sub));
    });
    input_state
}

type GetNumber = Rc<dyn Fn(&App) -> f64>;
type SetNumber = Rc<dyn Fn(f64, &mut App)>;
type StepNumber = Rc<dyn Fn(bool, &mut Window, &mut App)>;

#[derive(Clone, Copy)]
struct NumberSpec {
    min: f64,
    max: f64,
    step: f64,
    width: f32,
    is_float: bool,
    /// The setting is a `float`, which the box takes as `(decimal)value` ([`sharex_ui::numeric::NumberBox::single`]).
    single: bool,
    /// The setting is a `decimal` ([`sharex_ui::numeric::NumberBox::json_decimal`]).
    json_decimal: bool,
    enabled: bool,
}

impl NumberSpec {
    const fn int(min: f64, max: f64) -> Self {
        Self { min, max, step: 1.0, width: 130.0, is_float: false, single: false, json_decimal: false, enabled: true }
    }

    const fn int_step(min: f64, max: f64, step: f64) -> Self {
        Self { min, max, step, width: 130.0, is_float: false, single: false, json_decimal: false, enabled: true }
    }

    const fn float(min: f64, max: f64, step: f64) -> Self {
        Self { min, max, step, width: 130.0, is_float: true, single: false, json_decimal: false, enabled: true }
    }

    const fn single(mut self) -> Self {
        self.single = true;
        self
    }

    /// A `decimal` setting (`ScreenshotDelay`), shown as the C# box shows it after reading the settings file.
    const fn decimal(mut self) -> Self {
        self.json_decimal = true;
        self
    }

    const fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    const fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// A `NumericUpDown`; its text box is named `name`, the label in front of it.
#[allow(clippy::too_many_arguments)]
fn number_control(
    ui: &Entity<TaskSettingsUiState>,
    key: &'static str,
    name: &'static str,
    spec: NumberSpec,
    get: GetNumber,
    set: SetNumber,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let p = Theme::get(cx).palette.clone();
    let enabled = spec.enabled;
    let stored = get(cx);
    // A new input (the page opened, or its inputs were dropped to show other settings) gets a new value.
    let number = {
        let fresh = !ui.read(cx).inputs.contains_key(key);
        ui.update(cx, |u, _| {
            let make = || {
                let b = sharex_ui::numeric::NumberBox::new(stored, spec.min, spec.max);
                Rc::new(std::cell::RefCell::new(if spec.single { b.single() } else if spec.json_decimal { b.json_decimal() } else { b }))
            };
            if fresh {
                u.numbers.insert(key.to_string(), make());
            }
            u.numbers.entry(key.to_string()).or_insert_with(make).clone()
        })
    };
    let state = {
        let (set, get, number) = (set.clone(), get.clone(), number.clone());
        let initial = number.borrow().text();
        let on_enter: Rc<dyn Fn(&mut App)> = {
            let number = number.clone();
            Rc::new(move |cx| {
                number.borrow_mut().entered();
                cx.refresh_windows();
            })
        };
        ensure_ui_input_with_enter(
            ui,
            key,
            initial,
            move |text, cx| {
                let typed = number.borrow_mut().typed(&text);
                if let Some(v) = typed {
                    set(v, cx);
                    number.borrow_mut().stored_here(get(cx));
                    // Another settings window showing the setting follows it.
                    cx.refresh_windows();
                }
            },
            Some(on_enter),
            window,
            cx,
        )
    };
    // `NumericUpDown`: leaving it or Enter writes its text back, which clears its undo steps.
    sharex_ui::text_undo::number_box(&state, cx);
    // Left, the box shows its value (`NumericUpDown.OnLostFocus`), and a change made elsewhere once it isn't edited.
    let editing = window.is_window_active() && gpui::Focusable::focus_handle(&state, cx).is_focused(window);
    let shown = number.borrow_mut().render(stored, editing);
    if let Some(text) = shown
        && state.read(cx).value().as_ref() != text
    {
        state.set_text(text, window, cx);
    }
    let step = sharex_ui::numeric::Decimal::from_f64(spec.step);
    let step_btn = |up: bool| {
        let (get, set, number, state) = (get.clone(), set.clone(), number.clone(), state.clone());
        move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
            let spun = number.borrow_mut().spin(up, step);
            let Some((next, text)) = spun else { return };
            set(next, cx);
            number.borrow_mut().stored_here(get(cx));
            state.set_text(text, window, cx);
            crate::main_window::refresh(cx);
            cx.refresh_windows();
        }
    };
    let on_step: StepNumber = {
        let (up, down) = (Rc::new(step_btn(true)), Rc::new(step_btn(false)));
        Rc::new(move |increment, window, cx| {
            if !enabled {
                return;
            }
            let click = gpui::ClickEvent::default();
            if increment { up(&click, window, cx) } else { down(&click, window, cx) }
        })
    };
    let spin = sharex_ui::a11y::RangeA11y::new(name, number.borrow().value().unwrap_or(stored), spec.min, spec.max, spec.step);
    let spin_dirs = (number.borrow().can_spin(true), number.borrow().can_spin(false));
    sharex_ui::focus::skip_input(&state, !enabled, cx);
    let input = sharex_ui::text_menu::input(sharex_ui::a11y::text_input(frame_input(&state), name).text_center().readonly(!enabled), &state);
    spin.apply(div().id(SharedString::from(format!("{key}-number"))), gpui::Role::SpinButton, on_step)
        .child(sharex_ui::form::number_box_spin(key, enabled, spin_dirs, spec.width, input, &state, step_btn(true), step_btn(false), &p, &Theme::get(cx).density))
        .into_any_element()
}

/// The editor `AdvancedEditor` gives a `TaskSettingsAdvanced` property.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AdvancedKind {
    /// `bool`: a check box.
    Check,
    /// `int`: a number box.
    Number,
    /// `string`: a text box.
    Text,
    /// `TextCustom`: a multi-line text box.
    CustomText,
    /// `ClipboardContentFormat`, `BalloonTipContentFormat`, `OpenURLFormat`: `UploadInfoText`, a text box with the upload
    /// variables menu.
    UploadFormat,
    /// `List<string>`: the entries in a text box, separated by commas.
    Extensions,
}

/// A `TaskSettingsAdvanced` property: its settings path, `[Category]`, title (`GetAdvancedSettingTitle`) and editor.
struct AdvancedSetting {
    path: &'static str,
    category: &'static str,
    title: Key,
    kind: AdvancedKind,
}

/// `TaskSettingsAdvanced`'s public read-write properties in declaration order, as `GetProperties` lists them. None is
/// `[Browsable(false)]`.
const ADVANCED_SETTINGS: &[AdvancedSetting] = &[
    AdvancedSetting { path: "AdvancedSettings.ProcessImagesDuringFileUpload", category: "General", title: m::TaskSettingsWindow_ProcessImagesDuringFileUpload, kind: AdvancedKind::Check },
    AdvancedSetting { path: "AdvancedSettings.ProcessImagesDuringClipboardUpload", category: "General", title: m::TaskSettingsWindow_ProcessImagesDuringClipboardUpload, kind: AdvancedKind::Check },
    AdvancedSetting { path: "AdvancedSettings.ProcessImagesDuringExtensionUpload", category: "General", title: m::TaskSettingsWindow_ProcessImagesDuringExtensionUpload, kind: AdvancedKind::Check },
    AdvancedSetting { path: "AdvancedSettings.UseAfterCaptureTasksDuringFileUpload", category: "General", title: m::TaskSettingsWindow_UseAfterCaptureTasksDuringFileUpload, kind: AdvancedKind::Check },
    AdvancedSetting { path: "AdvancedSettings.TextTaskSaveAsFile", category: "General", title: m::TaskSettingsWindow_TextTaskSaveAsFile, kind: AdvancedKind::Check },
    AdvancedSetting { path: "AdvancedSettings.AutoClearClipboard", category: "General", title: m::TaskSettingsWindow_AutoClearClipboard, kind: AdvancedKind::Check },
    AdvancedSetting { path: "AdvancedSettings.RegionCaptureDisableAnnotation", category: "Capture", title: m::TaskSettingsWindow_RegionCaptureDisableAnnotation, kind: AdvancedKind::Check },
    AdvancedSetting { path: "AdvancedSettings.ImageExtensions", category: "Upload", title: m::TaskSettingsWindow_ImageExtensions, kind: AdvancedKind::Extensions },
    AdvancedSetting { path: "AdvancedSettings.TextExtensions", category: "Upload", title: m::TaskSettingsWindow_TextExtensions, kind: AdvancedKind::Extensions },
    AdvancedSetting { path: "AdvancedSettings.EarlyCopyURL", category: "Upload", title: m::TaskSettingsWindow_EarlyCopyURL, kind: AdvancedKind::Check },
    AdvancedSetting { path: "AdvancedSettings.TextFileExtension", category: "Upload text", title: m::TaskSettingsWindow_TextFileExtension, kind: AdvancedKind::Text },
    AdvancedSetting { path: "AdvancedSettings.TextFormat", category: "Upload text", title: m::TaskSettingsWindow_TextFormat, kind: AdvancedKind::Text },
    AdvancedSetting { path: "AdvancedSettings.TextCustom", category: "Upload text", title: m::TaskSettingsWindow_TextCustom, kind: AdvancedKind::CustomText },
    AdvancedSetting { path: "AdvancedSettings.TextCustomEncodeInput", category: "Upload text", title: m::TaskSettingsWindow_TextCustomEncodeInput, kind: AdvancedKind::Check },
    AdvancedSetting { path: "AdvancedSettings.ResultForceHTTPS", category: "After upload", title: m::TaskSettingsWindow_ResultForceHTTPS, kind: AdvancedKind::Check },
    AdvancedSetting { path: "AdvancedSettings.ClipboardContentFormat", category: "After upload", title: m::TaskSettingsWindow_ClipboardContentFormat, kind: AdvancedKind::UploadFormat },
    AdvancedSetting { path: "AdvancedSettings.BalloonTipContentFormat", category: "After upload", title: m::TaskSettingsWindow_BalloonTipContentFormat, kind: AdvancedKind::UploadFormat },
    AdvancedSetting { path: "AdvancedSettings.OpenURLFormat", category: "After upload", title: m::TaskSettingsWindow_OpenURLFormat, kind: AdvancedKind::UploadFormat },
    AdvancedSetting { path: "AdvancedSettings.AutoShortenURLLength", category: "After upload", title: m::TaskSettingsWindow_AutoShortenURLLength, kind: AdvancedKind::Number },
    AdvancedSetting { path: "AdvancedSettings.AutoCloseAfterUploadForm", category: "After upload", title: m::TaskSettingsWindow_AutoCloseAfterUploadForm, kind: AdvancedKind::Check },
    AdvancedSetting { path: "AdvancedSettings.NamePatternMaxLength", category: "Name pattern", title: m::TaskSettingsWindow_NamePatternMaxLength, kind: AdvancedKind::Number },
    AdvancedSetting { path: "AdvancedSettings.NamePatternMaxTitleLength", category: "Name pattern", title: m::TaskSettingsWindow_NamePatternMaxTitleLength, kind: AdvancedKind::Number },
];

/// The properties grouped by `[Category]` (missing is "General"), each group where its first property is, as
/// LINQ's `GroupBy` keeps them.
fn advanced_categories() -> Vec<(&'static str, Vec<&'static AdvancedSetting>)> {
    let mut groups: Vec<(&'static str, Vec<&'static AdvancedSetting>)> = Vec::new();
    for setting in ADVANCED_SETTINGS {
        match groups.iter_mut().find(|(category, _)| *category == setting.category) {
            Some((_, settings)) => settings.push(setting),
            None => groups.push((setting.category, vec![setting])),
        }
    }
    groups
}

/// `GetAdvancedCategoryTitle`.
fn advanced_category_title(category: &str) -> Key {
    match category {
        "Capture" => m::TaskSettingsWindow_Capture,
        "Upload" => m::TaskSettingsWindow_Upload,
        "Upload text" => m::TaskSettingsWindow_UploadText,
        "After upload" => m::TaskSettingsWindow_AfterUpload,
        "Name pattern" => m::TaskSettingsWindow_NamePattern,
        _ => m::TaskSettingsWindow_General,
    }
}

/// A `List<string>` property in its box: `string.Join(", ", list)`.
fn join_extensions(list: &[String]) -> String {
    list.join(", ")
}

/// The box's text back into the list, as it is typed: `Split(',', RemoveEmptyEntries | TrimEntries)`, so spaces
/// round an entry go and an entry left empty (",,", a trailing comma, spaces only) is dropped.
fn split_extensions(text: &str) -> Vec<String> {
    text.split(',').map(str::trim).filter(|entry| !entry.is_empty()).map(str::to_string).collect()
}

const TOAST_ACTIONS: &[&str] = &[
    "CloseNotification",
    "AnnotateImage",
    "CopyImageToClipboard",
    "CopyFile",
    "CopyFilePath",
    "CopyUrl",
    "OpenFile",
    "OpenFolder",
    "OpenUrl",
    "Upload",
    "PinToScreen",
    "DeleteFile",
];

/// The selected tasks joined with commas, or the localized `None`.
fn flags_text(bits: u64, all: Vec<(u64, &'static str)>, type_name: &str) -> SharedString {
    let names: Vec<&str> = all.iter().filter(|(f, _)| *f & bits != 0).map(|(_, n)| text::enum_description(type_name, n)).collect();
    if names.is_empty() { text::enum_description(type_name, "None").into() } else { names.join(", ").into() }
}

fn time_zone_options() -> (Vec<String>, Vec<SharedString>) {
    static OPTIONS: std::sync::OnceLock<(Vec<String>, Vec<SharedString>)> = std::sync::OnceLock::new();
    OPTIONS
        .get_or_init(|| {
            let zones = name_parser::TimeZone::system_time_zones();
            let ids = zones.iter().map(|(id, _)| id.clone()).collect();
            let labels = zones.into_iter().map(|(_, label)| SharedString::from(label)).collect();
            (ids, labels)
        })
        .clone()
}

fn time_zone_index(ids: &[String], tz: &name_parser::TimeZone) -> usize {
    // The stored id when it is listed (a Windows id on Windows, an IANA id elsewhere), else a listed zone that
    // resolves to the same IANA zone.
    let target = tz.iana_id();
    ids.iter()
        .position(|id| id == tz.id())
        .or_else(|| target.and_then(|t| ids.iter().position(|id| name_parser::TimeZone::parse(id).iana_id() == Some(t))))
        .or_else(|| ids.iter().position(|id| id == "UTC"))
        .unwrap_or(0)
}

fn build_file_naming_preview_parser(
    upload: &sharex_core::settings::TaskSettingsUpload,
    advanced: &sharex_core::settings::TaskSettingsAdvanced,
    auto_increment_number: i64,
    window: bool,
) -> name_parser::NameParser {
    let mut parser = name_parser::NameParser::new(name_parser::NameParserType::FileName);
    parser.auto_increment_number = auto_increment_number;
    parser.image_width = 1920;
    parser.image_height = 1080;
    parser.custom_time_zone = upload.use_custom_time_zone.then(|| upload.custom_time_zone.clone());
    parser.max_name_length = advanced.name_pattern_max_length.max(0) as usize;
    parser.max_title_length = advanced.name_pattern_max_title_length.max(0) as usize;
    parser.preview = true;
    if window {
        parser.window_text = Some(tr(m::TaskSettingsWindow_WindowTitle).to_string());
        parser.process_name = Some("ShareX".into());
    }
    parser
}

/// UI state for the Uploader filters page within a single task settings window.
struct UploaderFiltersEditorState {
    services: Vec<UploaderService>,
    selected_row: Option<usize>,
    selected_service_idx: usize,
    extensions_text: String,
    extensions_input: Option<Entity<InputState>>,
    _extensions_sub: Option<Subscription>,
}

impl UploaderFiltersEditorState {
    fn new() -> Self {
        Self {
            services: sorted_uploader_services(),
            selected_row: None,
            selected_service_idx: 0,
            extensions_text: String::new(),
            extensions_input: None,
            _extensions_sub: None,
        }
    }
}

fn ensure_extensions_input(editor: &Entity<UploaderFiltersEditorState>, window: &mut Window, cx: &mut App) -> Entity<InputState> {
    if let Some(existing) = editor.read(cx).extensions_input.clone() {
        return existing;
    }
    let initial = editor.read(cx).extensions_text.clone();
    let input_state = cx.new(|cx| InputState::new(window, cx).default_value(initial));
    let editor_weak = editor.downgrade();
    let sub = cx.subscribe(&input_state, move |state, e: &InputEvent, cx| {
        if matches!(e, InputEvent::Change) {
            let val = state.read(cx).value().to_string();
            let _ = editor_weak.update(cx, |ed, _| {
                ed.extensions_text = val;
            });
        }
    });
    editor.update(cx, |ed, _| {
        ed.extensions_input = Some(input_state.clone());
        ed._extensions_sub = Some(sub);
    });
    input_state
}

fn read_editor_filter_inputs(editor: &Entity<UploaderFiltersEditorState>, cx: &App) -> Option<(UploaderService, String)> {
    let ed = editor.read(cx);
    let service = ed.services.get(ed.selected_service_idx).copied()?;
    let extensions = ed
        .extensions_input
        .as_ref()
        .map(|i| i.read(cx).value().to_string())
        .unwrap_or_else(|| ed.extensions_text.clone());
    Some((service, extensions))
}

/// Formats an [`UploaderFilter`] row label (`FilterTitle`).
fn filter_title(filter: &UploaderFilter) -> String {
    format!("{} \u{2014} {}", filter.uploader, filter.get_extensions())
}

/// All generic uploader services sorted by localized `service_name()`.
fn sorted_uploader_services() -> Vec<UploaderService> {
    let mut services = UploaderService::all();
    services.sort_by_key(|s| s.service_name());
    services
}

/// Finds a service index matching `identifier` case-insensitively (`ServiceIdentifier`).
fn uploader_service_index(services: &[UploaderService], identifier: &str) -> Option<usize> {
    services.iter().position(|s| s.identifier().eq_ignore_ascii_case(identifier))
}

fn build_uploader_filter(service: UploaderService, extensions: &str) -> UploaderFilter {
    let mut filter = UploaderFilter {
        uploader: service.identifier().to_string(),
        ..Default::default()
    };
    filter.set_extensions(extensions);
    filter
}

fn add_uploader_filter(task: &mut TaskSettings, defaults: &TaskSettings, filter: UploaderFilter) -> usize {
    task.ensure_section("UploadSettings", defaults);
    let filters = &mut task.upload_settings.get_or_insert_with(Default::default).uploader_filters;
    filters.push(filter);
    filters.len() - 1
}

fn update_uploader_filter(task: &mut TaskSettings, defaults: &TaskSettings, index: usize, filter: UploaderFilter) -> bool {
    task.ensure_section("UploadSettings", defaults);
    let filters = &mut task.upload_settings.get_or_insert_with(Default::default).uploader_filters;
    if let Some(slot) = filters.get_mut(index) {
        *slot = filter;
        true
    } else {
        false
    }
}

fn remove_uploader_filter(task: &mut TaskSettings, defaults: &TaskSettings, index: usize) -> Option<usize> {
    task.ensure_section("UploadSettings", defaults);
    let filters = &mut task.upload_settings.get_or_insert_with(Default::default).uploader_filters;
    if index >= filters.len() {
        return None;
    }
    filters.remove(index);
    if filters.is_empty() {
        None
    } else {
        Some(index.min(filters.len() - 1))
    }
}

/// Capture page check boxes backed by platform-specific capabilities in `sharex_capture` (D164, #1532).
fn optional_capture_checks(
    can_hide_taskbar: bool,
    can_hide_desktop_icons: bool,
    can_correct_hdr: bool,
) -> Vec<(Key, &'static str)> {
    let mut checks = Vec::new();
    if can_hide_taskbar {
        checks.push((
            m::TaskSettingsWindow_HideTaskbarWhenItIntersectsACapturedWindow,
            "CaptureSettings.CaptureAutoHideTaskbar",
        ));
    }
    if can_hide_desktop_icons {
        checks.push((
            m::TaskSettingsWindow_AutomaticallyHideDesktopIcons,
            "CaptureSettings.CaptureAutoHideDesktopIcons",
        ));
    }
    if can_correct_hdr {
        checks.push((
            m::TaskSettingsWindow_HDRScreenshotColorCorrector,
            "CaptureSettings.HDRScreenshotColorCorrection",
        ));
    }
    checks
}

fn pages(
    t: Target,
    filters_editor: &Entity<UploaderFiltersEditorState>,
    ui: &Entity<TaskSettingsUiState>,
    actions: &Entity<actions::ActionsState>,
    watch_folders: &Entity<watch_folders_page::WatchFoldersState>,
    notification_buttons: &Entity<notification_buttons::NotificationButtonsState>,
    cx: &App,
) -> Vec<Page> {
    let p = Pages { t };
    let child = |mut page: Page| {
        page.level = 1;
        page
    };
    let parent = |id: &'static str, icon: &'static str, title: Key, card: Option<Card>| Page { id, level: 0, icon, title: s(title), cards: card.into_iter().collect() };
    let mut pages = Vec::new();
    if t != Target::Default {
        pages.push(p.task_page(&UploaderAccounts::of(&AppState::get(cx).uploaders), &ui.read(cx).toast_screens));
    }
    pages.push(parent("general", i::SETTINGS, m::TaskSettingsWindow_General, p.override_card(m::TaskSettingsWindow_OverrideGeneralSettings, "UseDefaultGeneralSettings", None)));
    pages.push(child(p.notifications_page(ui, notification_buttons, cx)));
    pages.push(p.image_page(ui, cx));
    pages.push(child(p.image_effects_page()));
    pages.push(child(p.thumbnail_page()));
    pages.push(p.capture_page(ui));
    pages.push(child(p.region_page()));
    pages.push(child(p.screen_recorder_page(ui)));
    pages.push(child(p.ocr_page()));
    pages.push(p.upload_page(cx));
    pages.push(child(p.file_naming_page(&ui.read(cx).name_previews)));
    pages.push(child(p.clipboard_page()));
    pages.push(child(p.uploader_filters_page(filters_editor)));
    pages.push(p.tools_page(ui));
    pages.push(child(p.image_editor_page()));
    // Only where the highlighter can run (D164, #1532).
    if crate::menus::job_offered(sharex_core::enums::HotkeyType::MouseHighlighter) {
        pages.push(child(p.mouse_highlighter_page(ui)));
    }
    pages.push(p.actions_page(actions));
    pages.push(p.watch_folders_page(watch_folders));
    pages.push(p.advanced_page());
    for page in &mut pages {
        for card in &mut page.cards {
            if card.label_width == 190.0 {
                card.label_width = 210.0;
            }
        }
    }
    pages
}

fn open(t: Target, cx: &mut App) {
    let title = match t {
        Target::Default => tr(m::TaskSettingsWindow_ShareXTaskSettings).to_string(),
        Target::Hotkey(i) => {
            let name = AppState::get(cx).hotkeys.by_id(i).map(|h| h.task_settings.display_name()).unwrap_or_default();
            tr(m::TaskSettingsWindow_ShareXTaskSettingsFor0).replace("{0}", &name)
        }
    };
    let filters_editor = cx.new(|_| UploaderFiltersEditorState::new());
    let ui_state = cx.new(|_| TaskSettingsUiState::new());
    let ui_for_pages = ui_state.clone();
    let actions_state = cx.new(|_| actions::ActionsState::new());
    let watch_folders_state = cx.new(|_| watch_folders_page::WatchFoldersState::new());
    let notification_buttons_state = cx.new(|_| notification_buttons::NotificationButtonsState::new());
    // `BuildActionsPage` → `AddDefaultExternalPrograms`: the image programs found on this system join the list.
    actions::add_default_programs(t, cx);
    let opening = sharex_ui::settings::open_settings_window(
        &title,
        move |cx| pages(t, &filters_editor, &ui_for_pages, &actions_state, &watch_folders_state, &notification_buttons_state, cx),
        |cx| {
            crate::main_window::refresh(cx);
            // `UpdateWatchFolderState` and friends: watch what the settings ask for now.
            crate::watch_folders::sync(cx);
            cx.refresh_windows();
        },
        cx,
    );
    sharex_ui::when_open(opening, cx, move |opened, cx| match opened {
        Ok(handle) => {
            let ui_for_view = ui_state.clone();
            let _ = handle.update(cx, |view, window, cx| {
                let weak_view = cx.entity().downgrade();
                ui_for_view.update(cx, |u, _| u.settings_view = Some(weak_view));
                let ui_select = ui_for_view.clone();
                view.on_select = Some(Rc::new(move |id, cx| {
                    ui_select.update(cx, |u, _| {
                        u.screen_recorder.close_combo();
                        if id == "capture-screen-recorder" {
                            u.screen_recorder.refresh_all();
                        }
                    });
                }));
                view.section_title_top = 1.0;
                view.compact_margin = 4.0;
                view.button_spacing = 6.0;
                // The default task's General and Upload have no settings of their own: picking one selects its first
                // page (`TaskSettingsViewModel.SelectedNavigationItem`).
                if t == Target::Default {
                    view.redirect = Some(Rc::new(|id| match id {
                        "general" => "general-notifications",
                        "upload" => "upload-file-naming",
                        id => id,
                    }));
                }
                // The caption's close button and Escape.
                view.on_close(window, cx, |_, cx| {
                    AppState::get_mut(cx).save();
                    cx.refresh_windows();
                    true
                });
            });
        }
        Err(e) => log::error!("{e:#}"),
    });
}

/// Opens the default task settings.
pub fn open_default(cx: &mut App) {
    open(Target::Default, cx);
}

/// Opens the task settings of the hotkey at `index`.
pub fn open_for_hotkey(index: usize, cx: &mut App) {
    if let Some(id) = AppState::get(cx).hotkeys.hotkeys.get(index).and_then(|h| h.id()) {
        open(Target::Hotkey(id), cx);
    }
}

/// The names the Uploader accounts card lists (`FTPAccount.ToString` and `CustomUploaderItem.ToString`).
#[derive(Default)]
struct UploaderAccounts {
    ftp: Vec<SharedString>,
    custom: Vec<SharedString>,
}

impl UploaderAccounts {
    fn of(config: &sharex_uploaders::UploadersConfig) -> Self {
        Self {
            ftp: config.ftp_account_list.iter().map(|a| SharedString::from(a.display_name())).collect(),
            custom: config.custom_uploaders_list.iter().map(|u| SharedString::from(u.display_name())).collect(),
        }
    }
}

/// `index.BetweenOrDefault(0, count - 1)`: the index when it is in the list, else the first entry.
fn index_or_first(index: i32, count: usize) -> usize {
    if index >= 0 && (index as usize) < count { index as usize } else { 0 }
}

/// The state of a list in the task settings whose items are edited in a modal editor (actions, watch folders,
/// notification buttons): the editor while it is open.
pub(crate) trait ListEditorState: 'static {
    type Editor;
    fn editor_mut(&mut self) -> &mut Option<Self::Editor>;
}

/// Closes the list's editor.
pub(crate) fn close_editor<S: ListEditorState>(state: &gpui::Entity<S>, cx: &mut App) {
    state.update(cx, |s, cx| {
        *s.editor_mut() = None;
        cx.notify();
    });
    cx.refresh_windows();
}

/// The layer an open editor is in, over the whole window and drawn after the page: `fill` puts the editor's dialog in it.
pub(crate) fn editor_layer(window: &Window, fill: impl FnOnce(gpui::Div) -> gpui::Div) -> AnyElement {
    let size = window.viewport_size();
    let layer = fill(div().w(size.width).h(size.height).relative());
    gpui::deferred(gpui::anchored().position_mode(gpui::AnchoredPositionMode::Window).position(gpui::Point::default()).child(layer))
        .with_priority(5)
        .into_any_element()
}

/// Changes the open editor, if any.
pub(crate) fn update_editor<S: ListEditorState>(state: &gpui::Entity<S>, cx: &mut App, f: impl FnOnce(&mut S::Editor)) {
    state.update(cx, |s, cx| {
        if let Some(e) = s.editor_mut().as_mut() {
            f(e);
        }
        cx.notify();
    });
    cx.refresh_windows();
}

/// Customize toolbar... of the Image Editor options (`ShowImageEditorToolbarEditor`).
fn open_editor_toolbar_editor(t: Target, cx: &mut App) {
    let options = t.shown(cx).image_editor_options();
    let layout = sharex_editor::toolbar_items::ToolbarLayout::editor(&options.toolbar_items);
    let defaults = sharex_editor::toolbar_items::ToolbarLayout::editor(&[]);
    let result = sharex_editor::open_toolbar_customization(
        layout,
        defaults,
        move |items, cx| {
            t.update(cx, |task, defaults| {
                task.ensure_section("ToolsSettings", defaults);
                let mut o = task.image_editor_options();
                o.toolbar_items = items;
                task.set_image_editor_options(&o);
            });
        },
        cx,
    );
    sharex_ui::open_detached(result, "toolbar customization window", cx);
}

/// Customize toolbar... of Region Capture (`ShowRegionCaptureToolbarEditor`): the region items and the annotation tools.
fn open_region_toolbar_editor(t: Target, cx: &mut App) {
    let rc = t.capture(cx).region_capture_options.clone();
    let saved: Vec<sharex_annotate::ToolbarItemOptions> = serde_json::from_value(rc.toolbar_items).unwrap_or_default();
    let layout = sharex_region::region_toolbar_layout(&saved, true);
    let defaults = sharex_region::region_toolbar_layout(&[], true);
    let result = sharex_editor::open_toolbar_customization(
        layout,
        defaults,
        move |items, cx| {
            if let Ok(value) = serde_json::to_value(&items) {
                t.set("CaptureSettings.RegionCaptureOptions.ToolbarItems", value, cx);
            }
        },
        cx,
    );
    sharex_ui::open_detached(result, "toolbar customization window", cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone as _;

    fn some_hotkey() -> HotkeyId {
        sharex_core::settings::HotkeySettings::default().id().unwrap()
    }

    #[test]
    fn overriding_the_tasks_starts_from_the_default_ones() {
        let defaults = TaskSettings { after_capture_job: AfterCaptureTasks::PinToScreen, after_upload_job: AfterUploadTasks::OpenURL, ..Default::default() };
        let mut task = TaskSettings { after_capture_job: AfterCaptureTasks::DeleteFile, after_upload_job: AfterUploadTasks::ShareURL, ..Default::default() };
        set_after_capture_overridden(&mut task, true, &defaults);
        set_after_upload_overridden(&mut task, true, &defaults);
        assert!(!task.use_default_after_capture_job && !task.use_default_after_upload_job);
        assert_eq!((task.after_capture_job, task.after_upload_job), (defaults.after_capture_job, defaults.after_upload_job));
        // Its own tasks stay: overridden already, or no longer overridden.
        task.after_capture_job = AfterCaptureTasks::DeleteFile;
        set_after_capture_overridden(&mut task, true, &defaults);
        set_after_capture_overridden(&mut task, false, &defaults);
        assert_eq!((task.after_capture_job, task.use_default_after_capture_job), (AfterCaptureTasks::DeleteFile, true));
    }

    /// D251: both Customize toolbar... buttons open the dialog in a window of its own, not over Task settings.
    #[test]
    fn customize_toolbar_opens_the_dialog_in_its_own_window() {
        let dir = sharex_test_support::temp_path("toolbar-window");
        let state = AppState::load(sharex_core::paths::AppPaths { personal_folder: dir, portable: false, sandbox: true });
        let (platform, opened_titles) = crate::sys::test_platform::SilentStartupPlatform::new();
        sharex_ui::launch::run_on(gpui::Application::with_platform(platform), move |cx| {
            cx.set_global(state);
            crate::theme::apply(cx);
            sharex_l10n::set_language("en");
            open_region_toolbar_editor(Target::Default, cx);
            open_editor_toolbar_editor(Target::Default, cx);
        });
        let title = tr(sharex_l10n::image_editor::ToolbarCustomizationDialogView_CustomizeToolbar);
        assert_eq!(opened_titles.borrow().iter().filter(|t| t.as_str() == title).count(), 2, "{:?}", opened_titles.borrow());
    }

    /// D172: the picker's Ctrl+click format row names Cmd where the picker takes Cmd+click.
    #[test]
    fn the_picker_format_row_names_cmd_on_macos() {
        let key = m::TaskSettingsWindow_FormatCtrlPlusClick;
        assert_eq!(row_label_text(key, false), tr(key));
        assert_eq!(row_label_text(key, true), tr(m::TaskSettingsWindow_FormatCmdPlusClick));
        assert_eq!(row_label_text(m::TaskSettingsWindow_Format, true), tr(m::TaskSettingsWindow_Format));
    }

    /// D164 (#1532): the taskbar, desktop icon and HDR options follow `sharex_capture`'s capability constants.
    #[test]
    fn windows_capture_options_are_shown_on_windows_only() {
        assert_eq!(
            optional_capture_checks(true, true, true),
            vec![
                (
                    m::TaskSettingsWindow_HideTaskbarWhenItIntersectsACapturedWindow,
                    "CaptureSettings.CaptureAutoHideTaskbar",
                ),
                (
                    m::TaskSettingsWindow_AutomaticallyHideDesktopIcons,
                    "CaptureSettings.CaptureAutoHideDesktopIcons",
                ),
                (
                    m::TaskSettingsWindow_HDRScreenshotColorCorrector,
                    "CaptureSettings.HDRScreenshotColorCorrection",
                ),
            ]
        );
        assert!(optional_capture_checks(false, false, false).is_empty());
        assert_eq!(
            optional_capture_checks(false, false, true),
            vec![(
                m::TaskSettingsWindow_HDRScreenshotColorCorrector,
                "CaptureSettings.HDRScreenshotColorCorrection",
            )]
        );
    }

    #[test]
    fn the_capture_monitor_list_names_every_monitor_and_keeps_a_disconnected_one() {
        let screen = |device: &str, name: &str, primary: bool, x: i32| ToastScreen { device: device.into(), display_name: name.into(), primary, bounds: (x, 0, 1920, 1080) };
        let at = |device: &str, x: i32| CaptureMonitor { device_name: device.into(), bounds: DRect { x, y: 0, width: 1920, height: 1080 } };
        let screens = [screen(r"\\.\DISPLAY2", "DELL U2720Q", false, 1920), screen(r"\\.\DISPLAY1", "Main", true, 0)];
        let choices = capture_monitor_choices(&screens, None);
        let titles: Vec<&str> = choices.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, ["Primary monitor", "Monitor 1: Main (1920x1080 at 0, 0)", "Monitor 2: DELL U2720Q (1920x1080 at 1920, 0)"]);
        assert_eq!(choices[2].monitor, Some(at(r"\\.\DISPLAY2", 1920)));
        assert_eq!(capture_monitor_index(&choices, None), Some(0));
        // By its name, also after it moved.
        assert_eq!(capture_monitor_index(&choices, Some(&at(r"\\.\DISPLAY2", -1920))), Some(2));
        // A saved monitor that went is listed, and selected.
        let saved = at(r"\\.\DISPLAY7", 0);
        let gone = capture_monitor_choices(&screens, Some(&saved));
        assert_eq!(gone.last().unwrap().title, "Monitor 7 (not connected)");
        assert_eq!(capture_monitor_index(&gone, Some(&saved)), Some(3));
        // Two of the same model on macOS.
        let twins = [screen("Display #7", "", true, 0), screen("Display #7", "", false, 1920)];
        let saved = at("Display #7", 1920);
        let choices = capture_monitor_choices(&twins, Some(&saved));
        assert_eq!((choices.len(), capture_monitor_index(&choices, Some(&saved))), (3, Some(2)));
        // The short names in a hotkey's row: Linux connectors keep theirs, as their numbers repeat.
        assert_eq!(capture_monitor_name(None), "Primary monitor");
        assert_eq!(capture_monitor_name(Some(&at(r"\\.\DISPLAY2", 0))), "Monitor 2");
        assert_eq!(capture_monitor_name(Some(&at("HDMI-A-1", 0))), "HDMI-A-1");
    }

    #[test]
    fn the_toast_monitor_list_names_each_other_monitor_and_keeps_a_disconnected_one() {
        let screen = |device: &str, name: &str, primary: bool, bounds| ToastScreen { device: device.into(), display_name: name.into(), primary, bounds };
        let screens = [
            screen(r"\\.\DISPLAY1", "Main", true, (0, 0, 1920, 1080)),
            screen(r"\\.\DISPLAY10", "", false, (-1280, 0, 1280, 1024)),
            screen(r"\\.\DISPLAY2", "DELL U2720Q", false, (1920, 0, 3840, 2160)),
        ];
        let saved = |m: &str, d: &str| (m.to_string(), d.to_string());
        let choices = toast_monitor_choices(&screens, &saved("ActiveMonitor", ""));
        let titles: Vec<&str> = choices.iter().map(|c| c.title.as_str()).collect();
        // The primary monitor only as "Primary monitor"; the others by number, 2 before 10, the device name without a
        // friendly one.
        assert_eq!(titles.len(), 4);
        assert_eq!(titles[2], "Monitor 2: DELL U2720Q (3840x2160 at 1920, 0)");
        assert_eq!(titles[3], r"Monitor 10: \\.\DISPLAY10 (1280x1024 at -1280, 0)");
        assert_eq!(choices[2].device, r"\\.\DISPLAY2");
        // A saved monitor that went is listed, and selected.
        let gone = toast_monitor_choices(&screens, &saved("SpecificMonitor", r"\\.\DISPLAY7"));
        assert_eq!(gone.last().unwrap().title, "Monitor 7 (not connected)");
        assert_eq!(toast_monitor_index(&gone, "SpecificMonitor", r"\\.\display7"), 4);
        // The setting selects its entry; an unknown device falls back to Active monitor.
        assert_eq!(toast_monitor_index(&choices, "PrimaryMonitor", ""), 1);
        assert_eq!(toast_monitor_index(&choices, "SpecificMonitor", r"\\.\DISPLAY10"), 3);
        assert_eq!(toast_monitor_index(&choices, "SpecificMonitor", r"\\.\DISPLAY9"), 0);
        assert_eq!(monitor_number("DP-1"), "1");
        assert_eq!(monitor_number("eDP"), "eDP");
    }

    #[test]
    fn a_hotkeys_screenshots_folder_has_a_browse_button_enabled_with_its_override() {
        let page = Pages { t: Target::Hotkey(some_hotkey()) }.task_page(&UploaderAccounts::default(), &[]);
        let card = page.cards.iter().find(|c| c.title.as_deref() == Some(tr(m::TaskSettingsWindow_ScreenshotsFolder))).expect("the Screenshots folder card");
        match &card.rows[1] {
            Row::TextButtons { buttons, spacing, height, enabled, .. } => {
                let labels: Vec<&str> = buttons.iter().map(|(l, _)| l.as_ref()).collect();
                assert_eq!(labels, ["Browse..."]);
                // `ColumnSpacing = 6`, and enabled by a condition rather than always.
                assert_eq!((*spacing, *height), (6.0, Some(40.0)));
                assert!(enabled.is_some());
            }
            _ => panic!("the folder row is a text box with buttons"),
        }
        let mut task = TaskSettings::default();
        assert!(!screenshots_folder_enabled(&task));
        task.override_screenshots_folder = true;
        assert!(screenshots_folder_enabled(&task));
        // The default task settings have no Screenshots folder card.
        let page = Pages { t: Target::Default }.task_page(&UploaderAccounts::default(), &[]);
        assert!(!page.cards.iter().any(|c| c.title.as_deref() == Some(tr(m::TaskSettingsWindow_ScreenshotsFolder))));
    }

    #[test]
    fn the_uploader_accounts_card_lists_what_there_is() {
        let accounts = UploaderAccounts { ftp: vec!["a (h:21)".into()], custom: vec!["One".into(), "Two".into()] };
        let page = Pages { t: Target::Hotkey(some_hotkey()) }.task_page(&accounts, &[]);
        let titles: Vec<&str> = page.cards.iter().filter_map(|c| c.title.as_deref()).collect();
        let at = titles.iter().position(|t| *t == tr(m::TaskSettingsWindow_UploaderAccounts)).expect("the Uploader accounts card");
        // Between Destinations and Screenshots folder, as `BuildTaskPage` lists the cards.
        assert_eq!(titles[at - 1], tr(m::TaskSettingsWindow_Destinations));
        assert_eq!(titles[at + 1], tr(m::TaskSettingsWindow_ScreenshotsFolder));
        let card = &page.cards[at];
        assert_eq!(card.rows.len(), 4);
        match &card.rows[3] {
            Row::Combo { options, enabled, .. } => {
                assert_eq!(options.len(), 2);
                assert!(enabled.is_some());
            }
            _ => panic!("the custom uploader row is a combo box"),
        }
        // Without accounts or uploaders, the card is its title alone.
        let page = Pages { t: Target::Hotkey(some_hotkey()) }.task_page(&UploaderAccounts::default(), &[]);
        let card = page.cards.iter().find(|c| c.title.as_deref() == Some(tr(m::TaskSettingsWindow_UploaderAccounts))).unwrap();
        assert!(card.rows.is_empty());
        assert_eq!((index_or_first(1, 2), index_or_first(2, 2), index_or_first(-1, 2)), (1, 0, 0));
    }

    /// The text rows of `page` with a code menu: each row's label and its entries.
    fn code_menus(page: &Page) -> Vec<(String, Vec<code_menu::CodeEntry>)> {
        page.cards
            .iter()
            .flat_map(|card| &card.rows)
            .filter_map(|row| match row {
                Row::Text { label, code_menu: Some(entries), .. } => Some((label.as_ref().map(|l| l.to_string()).unwrap_or_default(), entries.clone())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn region_capture_and_advanced_text_boxes_have_their_code_menus_and_text_area() {
        // `TaskSettingsPageBuilder`'s `CodeMenuText` rows on Region capture and Advanced. The Screen color picker's
        // three are custom rows, which pass `code_menu::PIXEL_INFO` to `path_text_row`.
        let pages = Pages { t: Target::Default };
        // The custom info text box has no label (#722).
        let region = code_menus(&pages.region_page());
        assert_eq!(region, [(String::new(), code_menu::PIXEL_INFO.to_vec())]);
        let advanced = code_menus(&pages.advanced_page());
        let upload = code_menu::upload_info();
        let titled = |key: Key| format!("{}:", tr(key));
        assert_eq!(
            advanced,
            [
                (titled(m::TaskSettingsWindow_ClipboardContentFormat), upload.clone()),
                (titled(m::TaskSettingsWindow_BalloonTipContentFormat), upload.clone()),
                (titled(m::TaskSettingsWindow_OpenURLFormat), upload),
            ]
        );
        // `TextCustom` has no variables menu: it is multi-line instead (#690).
        let text_areas: Vec<_> = pages
            .advanced_page()
            .cards
            .iter()
            .flat_map(|card| &card.rows)
            .filter_map(|row| match row {
                Row::TextArea { label, min_height, .. } => Some((label.as_ref().map(|l| l.to_string()).unwrap_or_default(), *min_height)),
                _ => None,
            })
            .collect();
        assert_eq!(text_areas, [(titled(m::TaskSettingsWindow_TextCustom), 80.0)]);
    }

    /// Each card's title and its rows' labels.
    fn cards(page: &Page) -> Vec<(String, Vec<String>)> {
        page.cards
            .iter()
            .map(|card| {
                let labels = card
                    .rows
                    .iter()
                    .map(|row| match row {
                        Row::Check { label, .. } | Row::Number { label, .. } => label.to_string(),
                        Row::Text { label, .. } | Row::TextArea { label, .. } => label.as_ref().map(|l| l.to_string()).unwrap_or_default(),
                        _ => "?".to_string(),
                    })
                    .collect();
                (card.title.as_ref().map(|t| t.to_string()).unwrap_or_default(), labels)
            })
            .collect()
    }

    #[test]
    fn advanced_page_has_a_card_per_category_with_the_csharp_titles() {
        // `BuildAdvancedPage` over `TaskSettingsAdvanced`, read from `ShareX/TaskSettings.cs` and
        // `GetAdvancedSettingTitle`'s strings in the English catalog: the cards by `[Category]` in the order of their
        // first property, check boxes titled by the property, every other editor in `Row(title + ":", editor)`.
        let expected: Vec<(&str, Vec<&str>)> = vec![
            (
                "General",
                vec![
                    "Process images during file upload",
                    "Process images during clipboard upload",
                    "Process images during extension upload",
                    "Use after capture tasks during file upload",
                    "Save text tasks as files",
                    "Automatically clear clipboard",
                ],
            ),
            ("Capture", vec!["Disable region capture annotations"]),
            ("Upload", vec!["Image extensions:", "Text extensions:", "Copy URL before upload"]),
            ("Upload text", vec!["Text file extension:", "Text format:", "Custom text:", "HTML encode custom text input"]),
            (
                "After upload",
                vec![
                    "Force HTTPS for result URLs",
                    "Clipboard content format:",
                    "Notification content format:",
                    "Open URL format:",
                    "Automatic URL shortening length:",
                    "Automatically close after-upload window",
                ],
            ),
            ("Name pattern", vec!["Maximum name pattern length:", "Maximum name pattern title length:"]),
        ];
        let expected: Vec<(String, Vec<String>)> = expected.into_iter().map(|(t, rows)| (t.to_string(), rows.into_iter().map(str::to_string).collect())).collect();
        assert_eq!(cards(&Pages { t: Target::Default }.advanced_page()), expected);
        // A hotkey's page starts with its override check box, untitled.
        let hotkey = cards(&Pages { t: Target::Hotkey(some_hotkey()) }.advanced_page());
        assert_eq!(hotkey[0], (String::new(), vec![tr(m::TaskSettingsWindow_OverrideAdvancedSettings).to_string()]));
        assert_eq!(hotkey[1..], expected[..]);
    }

    #[test]
    fn advanced_settings_cover_every_property_with_its_editor() {
        // Every path is a property of `TaskSettingsAdvanced` that the settings read back with the right type.
        let mut task = TaskSettings::default();
        task.ensure_section("AdvancedSettings", &TaskSettings::default());
        for setting in ADVANCED_SETTINGS {
            let value = task.get_path(setting.path);
            let fits = match setting.kind {
                AdvancedKind::Check => value.is_boolean(),
                AdvancedKind::Number => value.is_i64(),
                AdvancedKind::Text | AdvancedKind::CustomText | AdvancedKind::UploadFormat => value.is_string(),
                AdvancedKind::Extensions => value.is_array(),
            };
            assert!(fits, "{} is {value:?}", setting.path);
        }
        assert_eq!(ADVANCED_SETTINGS.len(), 22);
        // `int.MinValue` to `int.MaxValue`, as `AdvancedEditor`'s `Number`.
        let numbers: Vec<_> = Pages { t: Target::Default }
            .advanced_page()
            .cards
            .iter()
            .flat_map(|card| &card.rows)
            .filter_map(|row| match row {
                Row::Number { min, max, .. } => Some((*min, *max)),
                _ => None,
            })
            .collect();
        assert_eq!(numbers, [(i32::MIN as f64, i32::MAX as f64); 3]);
    }

    #[test]
    fn extension_lists_join_with_commas_and_split_like_csharp() {
        // `string.Join(", ", list)` and `Split(',', RemoveEmptyEntries | TrimEntries)`.
        assert_eq!(join_extensions(&["jpg".to_string(), "png".to_string()]), "jpg, png");
        assert_eq!(join_extensions(&[]), "");
        assert_eq!(split_extensions("jpg, jpeg,png"), ["jpg", "jpeg", "png"]);
        assert_eq!(split_extensions(" jpg ,, png , "), ["jpg", "png"]);
        assert_eq!(split_extensions(",  ,"), Vec::<String>::new());
        assert_eq!(split_extensions(""), Vec::<String>::new());
        // Entries keep their case, inner spaces and dots: only the commas split.
        assert_eq!(split_extensions("Tar Gz, .md"), ["Tar Gz", ".md"]);
    }

    #[test]
    fn a_gate_follows_the_section_override_and_its_check_box() {
        let defaults = TaskSettings::default();
        let mut inherit = TaskSettings::default();
        inherit.set_path("UseDefaultCaptureSettings", Value::Bool(true));
        let mut own = TaskSettings::default();
        own.set_path("UseDefaultCaptureSettings", Value::Bool(false));
        let section = Gate { section: "UseDefaultCaptureSettings", check: None };
        // The default task settings are always their own; a hotkey's only while it overrides the section.
        assert!(section.allows(true, &defaults, &defaults));
        assert!(!section.allows(false, &inherit, &defaults));
        assert!(section.allows(false, &own, &own));

        let info = "CaptureSettings.RegionCaptureOptions.UseCustomInfoText";
        let custom_info = Gate { section: "UseDefaultCaptureSettings", check: Some((info, false)) };
        let mut ticked = own.clone();
        ticked.ensure_section("CaptureSettings", &defaults);
        ticked.set_path(info, Value::Bool(true));
        let mut unticked = ticked.clone();
        unticked.set_path(info, Value::Bool(false));
        assert!(custom_info.allows(false, &ticked, &ticked));
        assert!(!custom_info.allows(false, &unticked, &unticked));
        // Ticked but inherited: the card is disabled.
        let mut inherited_ticked = ticked.clone();
        inherited_ticked.set_path("UseDefaultCaptureSettings", Value::Bool(true));
        assert!(!custom_info.allows(false, &inherited_ticked, &ticked));

        // `BindEnabled(quickCapture, multiRegion, invert: true)`.
        let multi = "CaptureSettings.RegionCaptureOptions.MultiRegionMode";
        let quick = Gate { section: "UseDefaultCaptureSettings", check: Some((multi, true)) };
        let mut multi_on = ticked.clone();
        multi_on.set_path(multi, Value::Bool(true));
        assert!(quick.allows(true, &ticked, &ticked));
        assert!(!quick.allows(true, &multi_on, &multi_on));
    }

    /// Whether a row has an enabled condition (`Row::enabled_when`), and its label.
    fn gated_rows(page: &Page) -> Vec<(String, bool)> {
        page.cards
            .iter()
            .flat_map(|card| &card.rows)
            .filter_map(|row| {
                let row = match row {
                    Row::Visible { row, .. } => row,
                    row => row,
                };
                match row {
                    Row::Check { label, enabled, .. } | Row::Number { label, enabled, .. } => Some((label.to_string(), enabled.is_some())),
                    Row::Text { label, enabled, .. } | Row::TextArea { label, enabled, .. } | Row::Combo { label, enabled, .. } | Row::Menu { label, enabled, .. } => {
                        Some((label.as_ref().map(|l| l.to_string()).unwrap_or_default(), enabled.is_some()))
                    }
                    Row::Buttons { buttons, enabled } => Some((buttons.iter().map(|(l, _)| l.to_string()).collect::<Vec<_>>().join(", "), enabled.is_some())),
                    _ => None,
                }
            })
            .collect()
    }

    #[test]
    fn every_control_in_an_enabled_card_follows_its_section() {
        // `EnabledCard` disables a card's every control while a hotkey inherits the section, text and number boxes
        // and buttons included (#722). The pages built from `Row`s, for a hotkey: every row but the override check
        // box has an enabled condition. (Custom rows take theirs on render.)
        let pages = Pages { t: Target::Hotkey(some_hotkey()) };
        for page in [pages.region_page(), pages.thumbnail_page(), pages.file_naming_page(&NamePreviews::default()),pages.advanced_page(), pages.image_effects_page(), pages.ocr_page(), pages.clipboard_page()] {
            let overrides = [tr(m::TaskSettingsWindow_OverrideAdvancedSettings).to_string()];
            for (label, gated) in gated_rows(&page) {
                assert!(gated || overrides.contains(&label), "{}: {label}", page.id);
            }
        }
        // The box under "Use custom info text" and the custom text of Advanced are among them.
        let region = gated_rows(&pages.region_page());
        assert!(region.contains(&(String::new(), true)));
    }

    #[test]
    fn image_effects_page_paths_are_task_image_settings() {
        // `BuildImageEffectsPage`'s three check boxes, read and written through their JSON paths.
        let mut task = TaskSettings::default();
        for path in ["ImageSettings.ShowImageEffectsWindowAfterCapture", "ImageSettings.ImageEffectOnlyRegionCapture", "ImageSettings.UseRandomImageEffect"] {
            assert_eq!(task.get_path(path), Value::Bool(false), "{path}");
            task.set_path(path, Value::Bool(true));
            assert_eq!(task.get_path(path), Value::Bool(true), "{path}");
        }
        let image = task.image();
        assert!(image.show_image_effects_window_after_capture && image.image_effect_only_region_capture && image.use_random_image_effect);
    }

    #[test]
    fn ocr_page_paths_are_the_capture_ocr_options() {
        // `BuildOcrPage`'s three check boxes, read and written through their JSON paths.
        let mut task = TaskSettings::default();
        for path in ["CaptureSettings.OCROptions.Silent", "CaptureSettings.OCROptions.AutoCopy", "CaptureSettings.OCROptions.CloseWindowAfterOpeningServiceLink"] {
            assert_eq!(task.get_path(path), Value::Bool(false), "{path}");
            task.set_path(path, Value::Bool(true));
            assert_eq!(task.get_path(path), Value::Bool(true), "{path}");
        }
        let ocr = task.capture().ocr_options;
        assert!(ocr.silent && ocr.auto_copy && ocr.close_window_after_opening_service_link);
        // The window's own options are kept.
        assert!(ocr.separate_paragraphs && ocr.service_links.len() == 6);
    }

    #[test]
    fn time_zone_index_resolves_iana_windows_and_fallback() {
        let (ids, labels) = time_zone_options();
        assert_eq!(ids.len(), labels.len());
        assert_eq!(ids[time_zone_index(&ids, &name_parser::TimeZone::utc())], "UTC");
        // Windows lists its own zones by Windows id, elsewhere the IANA zones are listed.
        let pick = |windows: &'static str, iana: &'static str| if cfg!(windows) { windows } else { iana };
        assert_eq!(ids[time_zone_index(&ids, &name_parser::TimeZone::parse("Asia/Tokyo"))], pick("Tokyo Standard Time", "Asia/Tokyo"));
        assert_eq!(ids[time_zone_index(&ids, &name_parser::TimeZone::parse("W. Europe Standard Time"))], pick("W. Europe Standard Time", "Europe/Berlin"));
        assert_eq!(ids[time_zone_index(&ids, &name_parser::TimeZone::parse("Mars/Phobos"))], "UTC");
    }

    #[test]
    fn file_naming_preview_parser_wires_custom_time_zone() {
        let instant = chrono::Utc.with_ymd_and_hms(2026, 7, 15, 12, 0, 0).unwrap().with_timezone(&chrono::Local);
        let mut upload = sharex_core::settings::TaskSettingsUpload::default();
        let mut advanced = sharex_core::settings::TaskSettingsAdvanced::default();
        upload.custom_time_zone = name_parser::TimeZone::parse("Asia/Tokyo");
        upload.use_custom_time_zone = false;

        let p_off = build_file_naming_preview_parser(&upload, &advanced, 5, false);
        assert_eq!(p_off.custom_time_zone, None);
        assert_eq!(p_off.window_text, None);
        assert_eq!(p_off.process_name, None);

        upload.use_custom_time_zone = true;
        let mut p_on = build_file_naming_preview_parser(&upload, &advanced, 5, true);
        assert_eq!(p_on.custom_time_zone, Some(name_parser::TimeZone::parse("Asia/Tokyo")));
        assert_eq!(p_on.process_name.as_deref(), Some("ShareX"));
        assert!(p_on.window_text.is_some());
        assert_eq!(p_on.parse_at("%pn_%y-%mo-%d_%h-%mi", instant), "ShareX_2026-07-15_21-00");

        // The name is as long as the one of a file.
        (advanced.name_pattern_max_length, advanced.name_pattern_max_title_length) = (8, 3);
        let mut limited = build_file_naming_preview_parser(&upload, &advanced, 5, true);
        limited.window_text = Some("A window".into());
        assert_eq!(limited.parse("%t-%pn"), "A_w-Shar");
    }

    #[test]
    fn filter_title_formats_uploader_and_extensions() {
        let filter = UploaderFilter::new("Imgur", ["png", "jpg"]);
        assert_eq!(filter_title(&filter), "Imgur \u{2014} png, jpg");

        let empty = UploaderFilter::new("Dropbox", Vec::<String>::new());
        assert_eq!(filter_title(&empty), "Dropbox \u{2014} ");
    }

    #[test]
    fn sorted_uploader_services_matches_service_name_order_and_lookup() {
        let services = sorted_uploader_services();
        assert!(!services.is_empty());
        assert!(services.windows(2).all(|w| w[0].service_name() <= w[1].service_name()));
        assert!(!services.iter().any(|s| s.identifier() == "FileUploader"));

        let idx = uploader_service_index(&services, "imgur").expect("Imgur should exist");
        assert_eq!(services[idx].identifier(), "Imgur");
        assert_eq!(uploader_service_index(&services, "AMAZONS3").map(|i| services[i].identifier()), Some("AmazonS3"));
        assert_eq!(uploader_service_index(&services, "NonExistentService"), None);
    }

    #[test]
    fn add_update_and_remove_uploader_filters_on_task_settings() {
        let mut defaults = TaskSettings::default();
        defaults.upload_settings.as_mut().unwrap().uploader_filters.push(UploaderFilter::new("Dropbox", ["bin"]));
        let mut task = TaskSettings::for_job(HotkeyType::RectangleRegion);
        assert!(task.upload_settings.is_none());

        let imgur = build_uploader_filter(UploaderService::Image("Imgur"), " png , jpg , ");
        let idx0 = add_uploader_filter(&mut task, &defaults, imgur);
        assert_eq!(idx0, 1);

        let gist = build_uploader_filter(UploaderService::Text("Gist"), "txt, md");
        let idx1 = add_uploader_filter(&mut task, &defaults, gist);
        assert_eq!(idx1, 2);

        let filters = &task.upload_settings.as_ref().unwrap().uploader_filters;
        assert_eq!(filters.len(), 3);
        assert_eq!(filters[0].uploader, "Dropbox");
        assert_eq!(filters[1].uploader, "Imgur");
        assert_eq!(filters[1].extensions, vec!["png", "jpg"]);
        assert_eq!(filters[2].uploader, "Gist");
        assert_eq!(filters[2].extensions, vec!["txt", "md"]);

        let s3 = build_uploader_filter(UploaderService::File("AmazonS3"), "zip, tar.gz");
        assert!(update_uploader_filter(&mut task, &defaults, 2, s3.clone()));
        assert!(!update_uploader_filter(&mut task, &defaults, 5, s3));
        assert_eq!(task.upload_settings.as_ref().unwrap().uploader_filters[2].uploader, "AmazonS3");
        assert_eq!(task.upload_settings.as_ref().unwrap().uploader_filters[2].extensions, vec!["zip", "tar.gz"]);

        // Out-of-bounds remove leaves list unchanged and returns None.
        assert_eq!(remove_uploader_filter(&mut task, &defaults, 9), None);
        assert_eq!(task.upload_settings.as_ref().unwrap().uploader_filters.len(), 3);

        // Removing index 0 selects the next item at index 0.
        assert_eq!(remove_uploader_filter(&mut task, &defaults, 0), Some(0));
        assert_eq!(task.upload_settings.as_ref().unwrap().uploader_filters.len(), 2);
        assert_eq!(task.upload_settings.as_ref().unwrap().uploader_filters[0].uploader, "Imgur");

        // Removing the last item clamps selection to the new last index.
        assert_eq!(remove_uploader_filter(&mut task, &defaults, 1), Some(0));
        assert_eq!(task.upload_settings.as_ref().unwrap().uploader_filters.len(), 1);
        assert_eq!(task.upload_settings.as_ref().unwrap().uploader_filters[0].uploader, "Imgur");

        // Removing the final remaining item clears selection.
        assert_eq!(remove_uploader_filter(&mut task, &defaults, 0), None);
        assert!(task.upload_settings.as_ref().unwrap().uploader_filters.is_empty());
    }

    #[test]
    fn encoder_combo_mappings_match_expected_variants() {
        assert_eq!(PNG_FILTER_ENTRIES.len(), 6);
        assert_eq!(png_filter_index("AllFilters"), 0);
        assert_eq!(png_filter_index("None"), 1);
        assert_eq!(png_filter_index("Sub"), 2);
        assert_eq!(png_filter_index("Up"), 3);
        assert_eq!(png_filter_index("Avg"), 4);
        assert_eq!(png_filter_index("Paeth"), 5);
        assert_eq!(png_filter_index("Unknown"), 0);
        // As C#'s `ObjectCombo`: a value none of the entries equals (a hand-edited combination, `NoFilters`) shows the
        // first one, Automatic, without being written back.
        assert_eq!(png_filter_index(&sharex_core::SKPngEncoderFilterFlags::from_bits(192).name().unwrap()), 0);
        assert_eq!(png_filter_index(&sharex_core::SKPngEncoderFilterFlags::NoFilters.name().unwrap()), 0);

        assert_eq!(JPEG_SUBSAMPLING_ENTRIES.len(), 3);
        assert_eq!(jpeg_subsampling_index("Downsample420"), 0);
        assert_eq!(jpeg_subsampling_index("Downsample422"), 1);
        assert_eq!(jpeg_subsampling_index("Downsample444"), 2);
        assert_eq!(jpeg_subsampling_index("Unknown"), 0);
    }

    #[test]
    fn image_page_rows_follow_the_format_as_in_csharp() {
        use EncoderRow::*;
        assert_eq!(encoder_rows(ImageFormat::PNG, true), [PngBitDepth, PngCompressionLevel, PngFilter]);
        assert_eq!(encoder_rows(ImageFormat::JPEG, true), [JpegQuality, JpegSubsampling]);
        assert_eq!(encoder_rows(ImageFormat::GIF, false), [GifQuality]);
        assert_eq!(encoder_rows(ImageFormat::BMP, false), [BmpBitDepth]);
        // WebP: lossless shows Compression effort, lossy shows Quality; never both.
        assert_eq!(encoder_rows(ImageFormat::WEBP, true), [WebPLossless, WebPCompressionEffort]);
        assert_eq!(encoder_rows(ImageFormat::WEBP, false), [WebPLossless, WebPQuality]);
        // Only WebP's rows depend on Lossless.
        for f in [ImageFormat::PNG, ImageFormat::JPEG, ImageFormat::GIF, ImageFormat::BMP] {
            assert_eq!(encoder_rows(f, true), encoder_rows(f, false));
        }

        for f in [ImageFormat::PNG, ImageFormat::WEBP, ImageFormat::GIF, ImageFormat::BMP] {
            assert!(shows_automatic_jpeg(f), "{f:?}");
        }
        assert!(!shows_automatic_jpeg(ImageFormat::JPEG));

        assert!(automatic_jpeg_rows_enabled(true, true));
        assert!(!automatic_jpeg_rows_enabled(true, false));
        assert!(!automatic_jpeg_rows_enabled(false, true));
        assert!(!automatic_jpeg_rows_enabled(false, false));
    }

    #[test]
    fn image_format_combo_lists_the_csharp_descriptions() {
        let labels: Vec<&str> = IMAGE_FORMAT_NAMES.iter().map(|n| image_format_description(n)).collect();
        assert_eq!(labels, ["PNG", "JPEG", "WebP", "GIF", "BMP"]);
        // The combo's order is the enum's, which the settings file stores by name.
        let names: Vec<&str> = [ImageFormat::PNG, ImageFormat::JPEG, ImageFormat::WEBP, ImageFormat::GIF, ImageFormat::BMP].iter().map(|f| f.name()).collect();
        assert_eq!(names, IMAGE_FORMAT_NAMES);

        // The other enum combos on the page all have RESX texts, so none falls back to the value's name.
        for (type_name, values) in [
            ("PNGBitDepth", &["Default", "Automatic", "Bit32", "Bit24"][..]),
            ("GIFQuality", &["Default", "Bit8", "Bit4", "Grayscale", "Adaptive"][..]),
            ("BMPBitDepth", &["Automatic", "Bit32", "Bit24"][..]),
            ("FileExistAction", &["Ask", "Overwrite", "UniqueName", "Cancel"][..]),
        ] {
            for v in values {
                let label = text::enum_description(type_name, v);
                assert!(label != *v || *v == "Default", "{type_name}_{v} has no text");
            }
        }
        assert_eq!(text::enum_description("GIFQuality", "Adaptive"), "Adaptive quantizer 256 colors");
        assert_eq!(text::enum_description("BMPBitDepth", "Bit24"), "24 bit");
    }

    #[test]
    fn custom_region_updates_clamp_and_apply_override_section() {
        let defaults = TaskSettings::default();
        let mut task = TaskSettings::for_job(HotkeyType::RectangleRegion);
        assert!(task.capture_settings.is_none());

        let mut rect = DRect::default();
        rect = update_custom_region_component(rect, RegionAxis::X, -150000);
        rect = update_custom_region_component(rect, RegionAxis::Y, 120);
        rect = update_custom_region_component(rect, RegionAxis::Width, -20);
        rect = update_custom_region_component(rect, RegionAxis::Height, 120000);
        assert_eq!(rect, DRect { x: -100000, y: 120, width: 0, height: 100000 });

        let selected = DRect { x: 10, y: 20, width: 300, height: 400 };
        apply_custom_region_selection(&mut task, &defaults, selected);
        assert_eq!(task.capture().capture_custom_region, selected);
    }

    #[test]
    fn canvas_fill_color_and_tools_paths_respect_override_state() {
        let defaults = TaskSettings::default();
        let mut hotkey = TaskSettings::for_job(HotkeyType::RectangleRegion);

        set_canvas_fill_color(&mut hotkey, &defaults, Rgba8::argb(0xFF336699));
        assert_eq!(hotkey.image_editor_options().canvas_fill_color.to_hex_argb(), "#FF336699");

        hotkey.set_path("ToolsSettings.ScreenColorPickerOptions.Format", Value::String("$rgb".into()));
        hotkey.set_path("ToolsSettings.ScreenColorPickerOptions.ShowMagnifier", Value::Bool(false));
        assert_eq!(hotkey.tools().screen_color_picker_options.format, "$rgb");
        assert!(!hotkey.tools().screen_color_picker_options.show_magnifier);

        // When UseDefaultToolsSettings is true, resolved() inherits defaults and cleanup() drops ToolsSettings.
        assert!(hotkey.use_default_tools_settings);
        let resolved = hotkey.resolved(&defaults);
        assert_eq!(resolved.tools().screen_color_picker_options.format, "$HEX");
        assert!(resolved.tools().screen_color_picker_options.show_magnifier);
        assert_eq!(resolved.image_editor_options().canvas_fill_color, Rgba8::TRANSPARENT);

        hotkey.cleanup();
        assert!(hotkey.tools_settings.is_none());
    }
}
