//! Global hotkeys (`HotkeyManager`): selects the runtime backend from `sharex-session` —
//! `global-hotkey` (Win32 `RegisterHotKey`, macOS Carbon, Linux X11 `XGrabKey`), the Wayland XDG
//! `GlobalShortcuts` portal (`sys::hotkeys`), or trigger-client/CLI fallback — and runs jobs.

use crate::state::AppState;
use crate::sys::hotkeys::{PortalEvent, PortalHandle, PortalShortcut, protocol::xdg_trigger};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use gpui::{App, Global};
use sharex_core::settings::HotkeySettings;
use sharex_core::HotkeyInfo;
use sharex_session::{Backend, Compositor, Feature, Overrides, SessionProfile, SessionType};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Which hotkey mechanism `hotkeys::init` chose from the `sharex-session` backend plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SelectedBackend {
    /// OS native / X11 global hotkey grab (`global-hotkey`).
    GlobalHotkey,
    /// Wayland XDG `GlobalShortcuts` portal (with Hyprland dynamic sync when needed).
    Portal,
    /// No in-process global grab; hotkeys run via compositor bindings (`sharex -<Job>`) or tray/CLI.
    TriggerOnly,
}

fn select_backend(rungs: &[Backend]) -> SelectedBackend {
    for &rung in rungs {
        match rung {
            Backend::Native | Backend::XGrabKey => return SelectedBackend::GlobalHotkey,
            Backend::PortalGlobalShortcuts => return SelectedBackend::Portal,
            Backend::TriggerClient | Backend::TrayAndCli => return SelectedBackend::TriggerOnly,
            _ => {}
        }
    }
    SelectedBackend::TriggerOnly
}

/// Why a hotkey failed to register with the system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HotkeyFailureReason {
    /// Already registered by another application or by an earlier configured hotkey.
    AlreadyInUse,
    /// Key code cannot be mapped for global registration on this platform.
    UnsupportedKey,
    /// System permission (such as macOS Accessibility for media keys) is required.
    PermissionRequired,
    /// Any other error returned by the platform registration API.
    SystemError(String),
}

enum BackendState {
    GlobalHotkey {
        manager: GlobalHotKeyManager,
        /// The hotkeys on keys that `manager` can't be given.
        raw: crate::sys::RawHotkeys,
        /// Registered hotkey ids and the index of their hotkey settings.
        registered: HashMap<u32, usize>,
        /// The registered hotkeys, to unregister them.
        active: Vec<HotKey>,
        /// The indexes of the hotkeys that failed to register and why (taken by another application, by an earlier
        /// hotkey with the same keys, unsupported on this platform, missing permission, or an OS error).
        failed: Vec<(usize, HotkeyFailureReason)>,
    },
    Portal {
        handle: PortalHandle,
        /// Portal shortcut ID -> index in `AppState::hotkeys.hotkeys`.
        by_id: HashMap<String, usize>,
        /// The IDs of the shortcuts the portal / compositor confirmed active.
        registered: Vec<String>,
    },
    TriggerOnly,
}

struct Hotkeys {
    backend: BackendState,
    /// When a hotkey last passed the repeat limit, whichever hotkey it was ([`passes_repeat_limit`]).
    last_trigger: Option<Instant>,
    session_type: SessionType,
    compositor: Compositor,
}

impl Global for Hotkeys {}

/// Maps a Windows Forms key code to a key code of `global-hotkey`: the keys that every system has. Windows registers the
/// others by their code (`sys::RawHotkeys`).
fn code(key: i32) -> Option<Code> {
    use Code::*;
    Some(match key {
        8 => Backspace,
        9 => Tab,
        13 => Enter,
        19 => Pause,
        20 => CapsLock,
        27 => Escape,
        32 => Space,
        33 => PageUp,
        34 => PageDown,
        35 => End,
        36 => Home,
        37 => ArrowLeft,
        38 => ArrowUp,
        39 => ArrowRight,
        40 => ArrowDown,
        44 => print_screen(std::env::consts::OS),
        45 => Insert,
        46 => Delete,
        48 => Digit0,
        49 => Digit1,
        50 => Digit2,
        51 => Digit3,
        52 => Digit4,
        53 => Digit5,
        54 => Digit6,
        55 => Digit7,
        56 => Digit8,
        57 => Digit9,
        65 => KeyA,
        66 => KeyB,
        67 => KeyC,
        68 => KeyD,
        69 => KeyE,
        70 => KeyF,
        71 => KeyG,
        72 => KeyH,
        73 => KeyI,
        74 => KeyJ,
        75 => KeyK,
        76 => KeyL,
        77 => KeyM,
        78 => KeyN,
        79 => KeyO,
        80 => KeyP,
        81 => KeyQ,
        82 => KeyR,
        83 => KeyS,
        84 => KeyT,
        85 => KeyU,
        86 => KeyV,
        87 => KeyW,
        88 => KeyX,
        89 => KeyY,
        90 => KeyZ,
        96 => Numpad0,
        97 => Numpad1,
        98 => Numpad2,
        99 => Numpad3,
        100 => Numpad4,
        101 => Numpad5,
        102 => Numpad6,
        103 => Numpad7,
        104 => Numpad8,
        105 => Numpad9,
        106 => NumpadMultiply,
        107 => NumpadAdd,
        109 => NumpadSubtract,
        110 => NumpadDecimal,
        111 => NumpadDivide,
        112 => F1,
        113 => F2,
        114 => F3,
        115 => F4,
        116 => F5,
        117 => F6,
        118 => F7,
        119 => F8,
        120 => F9,
        121 => F10,
        122 => F11,
        123 => F12,
        124 => F13,
        125 => F14,
        126 => F15,
        127 => F16,
        128 => F17,
        129 => F18,
        130 => F19,
        131 => F20,
        132 => F21,
        133 => F22,
        134 => F23,
        135 => F24,
        144 => NumLock,
        145 => ScrollLock,
        173 => AudioVolumeMute,
        174 => AudioVolumeDown,
        175 => AudioVolumeUp,
        176 => MediaTrackNext,
        177 => MediaTrackPrevious,
        178 => MediaStop,
        179 => MediaPlayPause,
        186 => Semicolon,
        187 => Equal,
        188 => Comma,
        189 => Minus,
        190 => Period,
        191 => Slash,
        192 => Backquote,
        219 => BracketLeft,
        220 => Backslash,
        221 => BracketRight,
        222 => Quote,
        226 => IntlBackslash,
        _ => return None,
    })
}

/// The key Print Screen registers as. No Mac keyboard has the key `global-hotkey` gives Print Screen on macOS, and a PC
/// keyboard's Print Screen reaches macOS as F13, so there Print Screen hotkeys register on F13 (D158, #1497).
fn print_screen(os: &str) -> Code {
    if os == "macos" { Code::F13 } else { Code::PrintScreen }
}

fn to_hotkey(info: &HotkeyInfo) -> Option<HotKey> {
    if !info.is_valid() {
        return None;
    }
    let mods = modifiers(info);
    Some(HotKey::new((!mods.is_empty()).then_some(mods), code(info.hotkey.key_code())?))
}

/// The id a press of `info` has, once registered.
fn hotkey_id(info: &HotkeyInfo) -> Option<u32> {
    if !info.is_valid() {
        return None;
    }
    to_hotkey(info).map(|h| h.id()).or_else(|| crate::sys::RawHotkeys::id(info.hotkey.key_code(), modifiers(info)))
}

fn modifiers(info: &HotkeyInfo) -> Modifiers {
    let mut mods = Modifiers::empty();
    if info.hotkey.control() {
        mods |= Modifiers::CONTROL;
    }
    if info.hotkey.shift() {
        mods |= Modifiers::SHIFT;
    }
    if info.hotkey.alt() {
        mods |= Modifiers::ALT;
    }
    if info.win {
        mods |= Modifiers::META;
    }
    mods
}

/// Builds stable, unique portal shortcut descriptors from the configured hotkeys, for KDE's portal with `kde`.
fn build_portal_shortcuts(hotkeys: &[HotkeySettings], kde: bool) -> Vec<PortalShortcut> {
    let mut seen_per_job: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::new();
    for (index, hk) in hotkeys.iter().enumerate() {
        let Some(preferred_trigger) = xdg_trigger(&hk.hotkey_info, kde) else {
            continue;
        };
        let job_name = format!("{:?}", hk.task_settings.job);
        let count = seen_per_job.entry(job_name.clone()).or_insert(0);
        *count += 1;
        let id = if *count == 1 {
            format!("sharex-{job_name}")
        } else {
            format!("sharex-{job_name}-{count}")
        };
        let description = if hk.task_settings.description.trim().is_empty() {
            sharex_core::text::hotkey_type_description(hk.task_settings.job).to_string()
        } else {
            hk.task_settings.description.trim().to_string()
        };
        out.push(PortalShortcut {
            id,
            index,
            info: hk.hotkey_info,
            description,
            preferred_trigger,
        });
    }
    out
}

/// Registers the hotkeys of the hotkey settings and starts listening for them.
pub fn init(cx: &mut App) {
    let profile = SessionProfile::detect();
    let plan = sharex_session::plan(&profile, &Overrides::from_process());
    let selected = select_backend(plan.get(Feature::Hotkey));
    log::info!(
        "hotkeys: backend={selected:?} (plan: {})",
        plan.get(Feature::Hotkey).iter().map(|b| b.name()).collect::<Vec<_>>().join(" > ")
    );

    match selected {
        SelectedBackend::GlobalHotkey => {
            // The handler wakes the task only when a hotkey arrives. Polling the crate's channel every 30 ms instead
            // woke the main thread and two thread-pool threads about 170 times a second while ShareX sat idle in the
            // tray: 87% of its idle CPU (measured on Windows, 9.6 against 1.25 Mcycles/s). It's set before any hotkey
            // is registered: the crate keeps the first handler it sees, and an event sent before this (X11 sends from
            // its own thread) would fix it to none, leaving the events in a channel nothing reads.
            let (tx, rx) = async_channel::unbounded::<GlobalHotKeyEvent>();
            let raw = crate::sys::RawHotkeys::new(tx.clone());
            GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
                let _ = tx.try_send(event);
            }));
            let manager = match GlobalHotKeyManager::new() {
                Ok(m) => m,
                Err(e) => {
                    log::error!("global hotkeys are unavailable: {e}");
                    return;
                }
            };
            cx.set_global(Hotkeys {
                backend: BackendState::GlobalHotkey {
                    manager,
                    raw,
                    registered: HashMap::new(),
                    active: Vec::new(),
                    failed: Vec::new(),
                },
                last_trigger: None,
                session_type: profile.session_type,
                compositor: profile.compositor,
            });
            register_all(cx);
            cx.spawn(async move |cx| {
                while let Ok(event) = rx.recv().await {
                    if event.state != HotKeyState::Pressed {
                        continue;
                    }
                    cx.update(|cx| on_global_hotkey(event.id, cx));
                }
            })
            .detach();
        }
        SelectedBackend::Portal => {
            if let Some((handle, events)) = PortalHandle::start() {
                cx.set_global(Hotkeys {
                    backend: BackendState::Portal {
                        handle,
                        by_id: HashMap::new(),
                        registered: Vec::new(),
                    },
                    last_trigger: None,
                    session_type: profile.session_type,
                    compositor: profile.compositor,
                });
                cx.on_app_quit(|cx| {
                    shutdown(cx);
                    async {}
                })
                .detach();
                register_all(cx);

                cx.spawn(async move |cx| {
                    while let Ok(event) = events.recv().await {
                        cx.update(|cx| on_portal_event(event, cx));
                    }
                })
                .detach();
            } else {
                log::info!("global hotkeys are using trigger-client / CLI fallback");
                cx.set_global(Hotkeys {
                    backend: BackendState::TriggerOnly,
                    last_trigger: None,
                    session_type: profile.session_type,
                    compositor: profile.compositor,
                });
            }
        }
        SelectedBackend::TriggerOnly => {
            log::info!("global hotkeys are using trigger-client / CLI fallback (`sharex -<Job>`)");
            cx.set_global(Hotkeys {
                backend: BackendState::TriggerOnly,
                last_trigger: None,
                session_type: profile.session_type,
                compositor: profile.compositor,
            });
        }
    }
}

/// Whether a hotkey of `job` is registered while hotkeys are `disabled` (`HotkeyManager.RegisterHotkey`): all of them
/// while they are enabled, only "Disable/enable hotkeys" while they are disabled, so the others' keys are free for other
/// apps. One without a task never is, as its keys would do nothing.
fn registers(job: sharex_core::HotkeyType, disabled: bool) -> bool {
    use sharex_core::HotkeyType;
    job != HotkeyType::None && (!disabled || job == HotkeyType::DisableHotkeys)
}

/// Registers every valid hotkey (`HotkeyManager.RegisterAllHotkeys`); while hotkeys are disabled, only the one that
/// enables them again ([`registers`]).
pub fn register_all(cx: &mut App) {
    let disabled = AppState::get(cx).config.disable_hotkeys;
    let hotkeys: Vec<HotkeySettings> =
        AppState::get(cx).hotkeys.hotkeys.iter().map(|hk| if registers(hk.task_settings.job, disabled) { hk.clone() } else { without_keys(hk) }).collect();
    if !cx.has_global::<Hotkeys>() {
        return;
    }
    let state = cx.global_mut::<Hotkeys>();
    let kde = state.compositor == Compositor::Kde;
    match &mut state.backend {
        BackendState::GlobalHotkey { manager, raw, registered, active, failed } => {
            for hotkey in std::mem::take(active) {
                let _ = manager.unregister(hotkey);
            }
            raw.unregister_all();
            registered.clear();
            failed.clear();
            let mut needs_permission = false;
            for (index, hk) in hotkeys.iter().enumerate() {
                let info = hk.hotkey_info;
                let Some(hotkey) = to_hotkey(&info) else {
                    if info.is_valid() {
                        match raw.register(info.hotkey.key_code(), modifiers(&info)) {
                            Ok(id) => drop(registered.insert(id, index)),
                            Err(reason) => {
                                log::warn!("hotkey {} could not be registered: {reason:?}", info.display());
                                failed.push((index, reason));
                            }
                        }
                    }
                    continue;
                };
                if registered.contains_key(&hotkey.id()) {
                    log::warn!("hotkey {} is already used by another ShareX hotkey", info.display());
                    failed.push((index, HotkeyFailureReason::AlreadyInUse));
                    continue;
                }
                match manager.register(hotkey) {
                    Ok(()) => {
                        registered.insert(hotkey.id(), index);
                        active.push(hotkey);
                    }
                    Err(e) => {
                        log::warn!("hotkey {} could not be registered: {e}", info.display());
                        let reason = classify_error(&e);
                        needs_permission |= needs_permission_for(&e);
                        failed.push((index, reason));
                    }
                }
            }
            // A media key needs macOS's Accessibility permission (#17): macOS shows its own prompt, once a run.
            if needs_permission {
                crate::sys::request_hotkey_permission();
            }
        }
        BackendState::Portal { handle, by_id, .. } => {
            let specs = build_portal_shortcuts(&hotkeys, kde);
            by_id.clear();
            for spec in &specs {
                by_id.insert(spec.id.clone(), spec.index);
            }
            handle.sync(specs);
        }
        BackendState::TriggerOnly => {}
    }
}

/// Whether [`show_failed`] warns: off with `-NoHotkeys` (`StartupOptions.IgnoreHotkeyWarning`).
static WARN_ON_FAILURE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Sets whether hotkeys that fail to register are reported ([`show_failed`]) for the rest of the run.
pub fn set_warn_on_failure(warn: bool) {
    WARN_ON_FAILURE.store(warn, std::sync::atomic::Ordering::Relaxed);
}

/// `HotkeyManager.ShowFailedHotkeys`: after registering, a warning lists the hotkeys the system refused, a line each
/// as `[keys] task: reason`. Only where registration can fail by key (the global hotkey backend); not with `-NoHotkeys`.
pub fn show_failed(cx: &mut App) {
    if !WARN_ON_FAILURE.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let failed = match cx.try_global::<Hotkeys>().map(|s| &s.backend) {
        Some(BackendState::GlobalHotkey { failed, .. }) if !failed.is_empty() => failed.clone(),
        _ => return,
    };
    let hotkeys = &AppState::get(cx).hotkeys.hotkeys;
    let lines: Vec<String> = failed
        .iter()
        .filter_map(|(index, reason)| {
            hotkeys.get(*index).map(|h| format_failed_line(&h.hotkey_info.display(), &h.task_settings.display_name(), reason))
        })
        .collect();
    use sharex_l10n::{main as m, tr};
    let title = format!("ShareX - {}", tr(m::HotkeyManager_ShowFailedHotkeys_Hotkey_registration_failed));
    let message = crate::message_box::MessageBox::new(failed_hotkeys_text(&lines), title, crate::message_box::Buttons::Ok).icon(crate::message_box::Icon::Warning);
    crate::message_box::show(message, None, |_, _, _| {}, cx);
}

/// Formats a single failed hotkey line for [`show_failed`].
fn format_failed_line(keys: &str, task: &str, reason: &HotkeyFailureReason) -> String {
    format!("[{keys}] {task}: {}", format_failure_reason(reason))
}

/// Classifies a `global_hotkey::Error` into a [`HotkeyFailureReason`].
fn classify_error(e: &global_hotkey::Error) -> HotkeyFailureReason {
    match e {
        global_hotkey::Error::AlreadyRegistered(_) => HotkeyFailureReason::AlreadyInUse,
        global_hotkey::Error::FailedToWatchMediaKeyEvent => HotkeyFailureReason::PermissionRequired,
        global_hotkey::Error::FailedToRegister(detail) => HotkeyFailureReason::SystemError(detail.clone()),
        other => HotkeyFailureReason::SystemError(other.to_string()),
    }
}

/// Formats a [`HotkeyFailureReason`] as a localized human-readable message.
fn format_failure_reason(reason: &HotkeyFailureReason) -> String {
    use sharex_l10n::{main as m, tr};
    match reason {
        HotkeyFailureReason::AlreadyInUse => tr(m::HotkeySettingsWindow_FailureReason_AlreadyInUse).to_string(),
        HotkeyFailureReason::UnsupportedKey => tr(m::HotkeySettingsWindow_FailureReason_UnsupportedKey).to_string(),
        HotkeyFailureReason::PermissionRequired => tr(m::HotkeySettingsWindow_FailureReason_PermissionRequired).to_string(),
        HotkeyFailureReason::SystemError(detail) => {
            let detail = detail.trim();
            if detail.is_empty() {
                tr(m::HotkeySettingsWindow_FailureReason_SystemError).to_string()
            } else {
                detail.to_string()
            }
        }
    }
}

/// Returns the localized registration failure reason for the hotkey at `index`, if it failed.
pub fn failure_reason(index: usize, info: &HotkeyInfo, job: sharex_core::HotkeyType, cx: &App) -> Option<String> {
    if status(index, info, job, cx) != HotkeyStatus::Failed {
        return None;
    }
    match cx.try_global::<Hotkeys>().map(|s| &s.backend) {
        Some(BackendState::GlobalHotkey { failed, .. }) => {
            failed.iter().find(|(i, _)| *i == index).map(|(_, reason)| format_failure_reason(reason))
        }
        _ => None,
    }
}

/// The text of [`show_failed`]: "Unable to register hotkey(s):" and the failed hotkeys' `lines`.
fn failed_hotkeys_text(lines: &[String]) -> String {
    use sharex_l10n::{main as m, tr};
    let word = if lines.len() > 1 { tr(m::HotkeyManager_ShowFailedHotkeys_hotkeys) } else { tr(m::HotkeyManager_ShowFailedHotkeys_hotkey) };
    tr(m::HotkeyManager_ShowFailedHotkeys_Unable_to_register_hotkey).replace("{0}", word).replace("{1}", &lines.join("\n"))
}

/// Whether a hotkey failed for want of a permission the system grants: on macOS, a media key's event tap.
fn needs_permission_for(e: &global_hotkey::Error) -> bool {
    matches!(e, global_hotkey::Error::FailedToWatchMediaKeyEvent)
}

/// `hk` without its keys, so it keeps its place (the triggers go by index) but isn't registered.
fn without_keys(hk: &HotkeySettings) -> HotkeySettings {
    let mut hk = hk.clone();
    hk.hotkey_info = HotkeyInfo::default();
    hk
}

/// `TaskHelpers.ToggleHotkeys` and `HotkeyManager.ToggleHotkeys`: sets "Disable hotkeys" and registers the hotkeys
/// again, so disabling them frees every key but the toggle's and enabling them takes them back.
pub fn set_disabled(disabled: bool, cx: &mut App) {
    AppState::get_mut(cx).config.disable_hotkeys = disabled;
    register_all(cx);
    cx.refresh_windows();
}

/// Whether the hotkey at `index`, with the keys `info`, is registered with the system (the check mark in the hotkey
/// panel). Two hotkeys with the same keys register once: the second one failed.
pub fn is_registered(index: usize, info: &HotkeyInfo, cx: &App) -> bool {
    match cx.try_global::<Hotkeys>() {
        Some(state) => match &state.backend {
            BackendState::GlobalHotkey { registered, .. } => hotkey_id(info).is_some_and(|id| registered.get(&id) == Some(&index)),
            BackendState::Portal { by_id, registered, .. } => portal_holds(by_id, registered, index),
            BackendState::TriggerOnly => false,
        },
        None => false,
    }
}

/// Whether one of the confirmed shortcut IDs is the one of the hotkey at `index`. By ID, because two hotkeys may have
/// the same keys and only one of them be bound.
fn portal_holds(by_id: &HashMap<String, usize>, registered: &[String], index: usize) -> bool {
    registered.iter().any(|id| by_id.get(id) == Some(&index))
}

fn on_global_hotkey(id: u32, cx: &mut App) {
    let index = cx.try_global::<Hotkeys>().and_then(|s| match &s.backend {
        BackendState::GlobalHotkey { registered, .. } => registered.get(&id).copied(),
        _ => None,
    });
    if let Some(index) = index {
        trigger_index(index, cx);
    }
}

fn on_portal_event(event: PortalEvent, cx: &mut App) {
    match event {
        PortalEvent::Activated { id } => {
            let index = cx.try_global::<Hotkeys>().and_then(|s| match &s.backend {
                BackendState::Portal { by_id, .. } => by_id.get(&id).copied(),
                _ => None,
            });
            if let Some(index) = index {
                trigger_index(index, cx);
            }
        }
        PortalEvent::StatusUpdated { registered: list } => {
            if cx.has_global::<Hotkeys>()
                && let BackendState::Portal { registered, .. } = &mut cx.global_mut::<Hotkeys>().backend
            {
                *registered = list;
            }
            cx.refresh_windows();
        }
        PortalEvent::Unavailable(reason) => {
            log::info!("falling back to trigger-client / CLI (`sharex -<Job>`): {reason}");
            if cx.has_global::<Hotkeys>() {
                cx.global_mut::<Hotkeys>().backend = BackendState::TriggerOnly;
            }
            cx.refresh_windows();
        }
    }
}

fn trigger_index(index: usize, cx: &mut App) {
    let config = &AppState::get(cx).config;
    let repeat_limit = Duration::from_millis(config.hotkey_repeat_limit.max(200) as u64);
    if config.disable_hotkeys {
        // Only the hotkey that toggles hotkeys works while they are disabled.
        let is_toggle = AppState::get(cx)
            .hotkeys
            .hotkeys
            .get(index)
            .is_some_and(|h| h.task_settings.job == sharex_core::HotkeyType::DisableHotkeys);
        if !is_toggle {
            return;
        }
    }
    let fullscreen_blocks = config.disable_hotkeys_on_fullscreen;
    if !cx.has_global::<Hotkeys>() {
        return;
    }
    let state = cx.global_mut::<Hotkeys>();
    let now = Instant::now();
    if !passes_repeat_limit(state.last_trigger, now, repeat_limit) {
        return;
    }
    state.last_trigger = Some(now);
    // `DisableHotkeysOnFullscreen`: nothing while a full screen application (a game, a video) is in front. The press
    // still counts for the repeat limit, as the host checks the limit before `HotkeyManager` sees the press.
    if fullscreen_blocks && crate::platform::is_active_window_fullscreen() {
        return;
    }
    sharex_capture::profile::start("hotkey received");
    let Some(hotkey) = AppState::get(cx).hotkeys.hotkeys.get(index).cloned() else { return };
    crate::jobs::execute_job(hotkey.task_settings.job, Some(hotkey.task_settings), cx);
}

/// `WindowsHotkeyHost.CheckRepeatLimitTime`: a hotkey press counts only when `limit` has passed since the last press
/// that counted, whichever hotkey either was, so holding a hotkey (or pressing two in a row) runs a job at most once
/// per `HotkeyRepeatLimit` milliseconds.
fn passes_repeat_limit(last: Option<Instant>, now: Instant, limit: Duration) -> bool {
    last.is_none_or(|at| now.duration_since(at) >= limit)
}

/// A hotkey's registration state (`HotkeyStatus`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyStatus {
    Registered,
    Failed,
    NotConfigured,
}

/// The status of the hotkey at `index`, with the keys `info`, of `job`: one left unregistered because hotkeys are
/// disabled is "Not configured", as C# leaves it (`UnregisterHotkey` sets it, and `RegisterHotkey` skips it).
pub fn status(index: usize, info: &HotkeyInfo, job: sharex_core::HotkeyType, cx: &App) -> HotkeyStatus {
    let registered = is_registered(index, info, cx);
    if !info.is_valid() || !registers(job, AppState::get(cx).config.disable_hotkeys) && !registered {
        HotkeyStatus::NotConfigured
    } else if registered {
        HotkeyStatus::Registered
    } else {
        HotkeyStatus::Failed
    }
}

/// Unregisters every hotkey (while a hotkey is being recorded).
pub fn unregister_all(cx: &mut App) {
    release(cx, |handle| handle.unregister_all());
}

/// Gives every hotkey back; `portal` tells the desktop portal's worker how.
fn release(cx: &mut App, portal: impl FnOnce(&PortalHandle)) {
    if !cx.has_global::<Hotkeys>() {
        return;
    }
    let state = cx.global_mut::<Hotkeys>();
    match &mut state.backend {
        BackendState::GlobalHotkey { manager, raw, registered, active, .. } => {
            for hotkey in std::mem::take(active) {
                let _ = manager.unregister(hotkey);
            }
            raw.unregister_all();
            registered.clear();
        }
        BackendState::Portal { handle, by_id, registered } => {
            by_id.clear();
            registered.clear();
            portal(handle);
        }
        BackendState::TriggerOnly => {}
    }
}

/// Returns the runtime Wayland compositor snippet context for Hotkey settings, or `None` outside Wayland.
pub fn wayland_snippet_context(cx: &App) -> Option<crate::hotkey_snippets::WaylandSnippetContext> {
    if !cx.has_global::<Hotkeys>() {
        return None;
    }
    let state = cx.global::<Hotkeys>();
    crate::hotkey_snippets::snippet_context_for(
        state.session_type,
        state.compositor.clone(),
        matches!(state.backend, BackendState::TriggerOnly),
    )
}

/// Releases all global hotkeys and compositor bindings cleanly before exiting.
pub fn shutdown(cx: &mut App) {
    release(cx, |handle| handle.shutdown());
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_core::input_key::InputKey;
    use sharex_core::HotkeyType;

    #[test]
    fn the_failed_hotkeys_warning_names_one_or_many() {
        let one = super::failed_hotkeys_text(&["[Print Screen] Capture entire screen".into()]);
        assert!(one.starts_with("Unable to register hotkey:"), "{one}");
        assert!(one.contains("[Print Screen] Capture entire screen"));
        let many = super::failed_hotkeys_text(&["[A] a".into(), "[B] b".into()]);
        assert!(many.starts_with("Unable to register hotkeys:"), "{many}");
        assert!(many.contains("[A] a\n[B] b"));
    }

    /// Only a media key's event tap asks for a permission (#17); a key another app holds does not.
    #[test]
    fn only_a_media_key_failure_asks_for_the_permission() {
        assert!(super::needs_permission_for(&global_hotkey::Error::FailedToWatchMediaKeyEvent));
        assert!(!super::needs_permission_for(&global_hotkey::Error::FailedToRegister("taken".into())));
    }

    #[test]
    fn the_portal_status_goes_by_shortcut_not_by_keys() {
        let by_id = HashMap::from([("sharex-RectangleRegion".to_string(), 0), ("sharex-ActiveWindow".to_string(), 1)]);
        let confirmed = ["sharex-RectangleRegion".to_string()];
        assert!(portal_holds(&by_id, &confirmed, 0));
        assert!(!portal_holds(&by_id, &confirmed, 1));
    }

    #[test]
    fn only_the_toggle_is_registered_while_hotkeys_are_disabled() {
        use sharex_core::HotkeyType;
        assert!(super::registers(HotkeyType::RectangleRegion, false));
        assert!(!super::registers(HotkeyType::RectangleRegion, true));
        assert!(super::registers(HotkeyType::DisableHotkeys, true));
        // A hotkey without a task keeps its keys from no other app.
        assert!(!super::registers(HotkeyType::None, false) && !super::registers(HotkeyType::None, true));
    }

    /// On macOS a Print Screen hotkey registers on F13, where a PC keyboard's Print Screen arrives (D158, #1497).
    #[test]
    fn print_screen_registers_on_f13_on_macos() {
        assert_eq!(print_screen("macos"), Code::F13);
        assert_eq!(print_screen("windows"), Code::PrintScreen);
        assert_eq!(print_screen("linux"), Code::PrintScreen);
        // A Print Screen hotkey goes through it, and F13 keeps its own key.
        let ctrl_print = HotkeyInfo::new(InputKey(InputKey::CONTROL | InputKey::PRINT_SCREEN));
        let expected = print_screen(std::env::consts::OS);
        assert_eq!(to_hotkey(&ctrl_print), Some(HotKey::new(Some(Modifiers::CONTROL), expected)));
        assert_eq!(code(124), Some(Code::F13));
    }

    /// `Oem8`, a key without a name, registers by its code on Windows: its hotkey is found by the id it got there.
    #[test]
    fn a_hotkey_on_a_key_without_a_name_has_an_id_on_windows() {
        let named = HotkeyInfo::new(InputKey(InputKey::CONTROL | InputKey::PRINT_SCREEN));
        assert_eq!(hotkey_id(&named), to_hotkey(&named).map(|h| h.id()));
        let unnamed = HotkeyInfo::new(InputKey(InputKey::CONTROL | 223));
        assert_eq!(to_hotkey(&unnamed), None);
        assert_eq!(hotkey_id(&unnamed).is_some(), cfg!(windows));
        assert_eq!(hotkey_id(&HotkeyInfo::default()), None);
    }

    #[test]
    fn the_repeat_limit_is_one_timer_for_every_hotkey() {
        let limit = Duration::from_millis(500);
        let t0 = Instant::now();
        assert!(passes_repeat_limit(None, t0, limit));
        // Any hotkey within the limit of the last press that counted is dropped, not only the same one
        // (`WindowsHotkeyHost.CheckRepeatLimitTime` keeps one stopwatch for the host).
        assert!(!passes_repeat_limit(Some(t0), t0 + Duration::from_millis(100), limit));
        assert!(!passes_repeat_limit(Some(t0), t0 + Duration::from_millis(499), limit));
        assert!(passes_repeat_limit(Some(t0), t0 + Duration::from_millis(500), limit));
    }

    #[test]
    fn backend_selection_follows_session_plan() {
        assert_eq!(select_backend(&[Backend::Native]), SelectedBackend::GlobalHotkey);
        assert_eq!(select_backend(&[Backend::XGrabKey, Backend::TrayAndCli]), SelectedBackend::GlobalHotkey);
        assert_eq!(
            select_backend(&[Backend::PortalGlobalShortcuts, Backend::TriggerClient, Backend::TrayAndCli]),
            SelectedBackend::Portal
        );
        assert_eq!(select_backend(&[Backend::TriggerClient, Backend::TrayAndCli]), SelectedBackend::TriggerOnly);
        assert_eq!(select_backend(&[Backend::TrayAndCli]), SelectedBackend::TriggerOnly);
        assert_eq!(select_backend(&[]), SelectedBackend::TriggerOnly);
    }

    #[test]
    fn portal_shortcuts_have_unique_ids_and_skip_unconfigured_rows() {
        let mut h1 = HotkeySettings::new(HotkeyType::RectangleRegion, InputKey::new(112, true, true, false));
        h1.task_settings.description = "My region".into();
        let h2 = HotkeySettings::new(HotkeyType::RectangleRegion, InputKey::new(113, true, false, false));
        let h3 = HotkeySettings::new(HotkeyType::PrintScreen, InputKey::NONE);

        let specs = build_portal_shortcuts(&[h1, h2, h3], false);
        assert_eq!(specs.len(), 2);
        assert_eq!(specs[0].id, "sharex-RectangleRegion");
        assert_eq!(specs[0].index, 0);
        assert_eq!(specs[0].description, "My region");
        assert_eq!(specs[0].preferred_trigger, "CTRL+SHIFT+F1");

        assert_eq!(specs[1].id, "sharex-RectangleRegion-2");
        assert_eq!(specs[1].index, 1);
        assert_eq!(specs[1].preferred_trigger, "CTRL+F2");
    }

    #[test]
    fn issue_144_bindings_map_to_expected_hotkeys() {
        let ps = print_screen(std::env::consts::OS);
        let cases = [
            (InputKey::new(145, false, false, false), None, Code::ScrollLock, "Scroll Lock"),
            (InputKey::new(19, false, false, false), None, Code::Pause, "Pause"),
            (InputKey::new(44, false, false, false), None, ps, "Print Screen"),
            (InputKey::new(44, false, false, true), Some(Modifiers::ALT), ps, "Alt + Print Screen"),
            (InputKey::new(44, true, false, false), Some(Modifiers::CONTROL), ps, "Ctrl + Print Screen"),
            (
                InputKey::new(44, true, false, true),
                Some(Modifiers::CONTROL | Modifiers::ALT),
                ps,
                "Ctrl + Alt + Print Screen",
            ),
            (InputKey::new(19, true, false, false), Some(Modifiers::CONTROL), Code::Pause, "Ctrl + Pause"),
        ];
        for (input, mods, expected_code, label) in cases {
            let info = HotkeyInfo::new(input);
            assert!(info.is_valid(), "{label} should be valid");
            assert_eq!(to_hotkey(&info), Some(HotKey::new(mods, expected_code)), "{label}");
        }
    }

    #[test]
    fn csharp_19_0_2_hotkeys_config_entries_migrate_to_valid_hotkeys() {
        let ps = print_screen(std::env::consts::OS);
        let json = r#"{
            "Hotkeys": [
                { "HotkeyInfo": { "Hotkey": "Scroll", "Win": false }, "TaskSettings": { "Job": "RectangleRegion" } },
                { "HotkeyInfo": { "Hotkey": "Pause", "Win": false }, "TaskSettings": { "Job": "ActiveWindow" } },
                { "HotkeyInfo": { "Hotkey": "PrintScreen", "Win": false }, "TaskSettings": { "Job": "PrintScreen" } },
                { "HotkeyInfo": { "Hotkey": "PrintScreen, Alt", "Win": false }, "TaskSettings": { "Job": "ActiveWindow" } },
                { "HotkeyInfo": { "Hotkey": "PrintScreen, Control", "Win": false }, "TaskSettings": { "Job": "RectangleRegion" } },
                { "HotkeyInfo": { "Hotkey": "PrintScreen, Control, Alt", "Win": false }, "TaskSettings": { "Job": "ScreenRecorder" } }
            ]
        }"#;
        let config: sharex_core::settings::HotkeysConfig = serde_json::from_str(json).expect("deserialize HotkeysConfig");
        let expected = [
            (145, None, Code::ScrollLock),
            (19, None, Code::Pause),
            (44, None, ps),
            (44, Some(Modifiers::ALT), ps),
            (44, Some(Modifiers::CONTROL), ps),
            (44, Some(Modifiers::CONTROL | Modifiers::ALT), ps),
        ];
        assert_eq!(config.hotkeys.len(), expected.len());
        for (entry, (key_code, mods, expected_code)) in config.hotkeys.iter().zip(expected) {
            assert_eq!(entry.hotkey_info.hotkey.key_code(), key_code);
            assert!(entry.hotkey_info.is_valid());
            assert_eq!(to_hotkey(&entry.hotkey_info), Some(HotKey::new(mods, expected_code)));
        }
    }

    #[test]
    fn failure_reasons_classify_and_format_cleanly() {
        let hk = HotKey::new(Some(Modifiers::CONTROL), Code::PrintScreen);
        assert_eq!(classify_error(&global_hotkey::Error::AlreadyRegistered(hk)), HotkeyFailureReason::AlreadyInUse);
        assert_eq!(classify_error(&global_hotkey::Error::FailedToWatchMediaKeyEvent), HotkeyFailureReason::PermissionRequired);
        assert_eq!(
            classify_error(&global_hotkey::Error::FailedToRegister("grab denied".into())),
            HotkeyFailureReason::SystemError("grab denied".into())
        );

        assert_eq!(
            format_failure_reason(&HotkeyFailureReason::AlreadyInUse),
            "Already in use by another application or hotkey"
        );
        assert_eq!(
            format_failure_reason(&HotkeyFailureReason::UnsupportedKey),
            "Key is not supported on this platform"
        );
        assert_eq!(
            format_failure_reason(&HotkeyFailureReason::PermissionRequired),
            "System permission required"
        );
        assert_eq!(format_failure_reason(&HotkeyFailureReason::SystemError("   ".into())), "System error");
        assert_eq!(format_failure_reason(&HotkeyFailureReason::SystemError("access denied".into())), "access denied");

        assert_eq!(
            format_failed_line("Print Screen", "Capture entire screen", &HotkeyFailureReason::AlreadyInUse),
            "[Print Screen] Capture entire screen: Already in use by another application or hotkey"
        );
        let warning = failed_hotkeys_text(&[format_failed_line("Pause", "Active window", &HotkeyFailureReason::UnsupportedKey)]);
        assert!(warning.contains("[Pause] Active window: Key is not supported on this platform"), "{warning}");
    }

    #[test]
    fn duplicate_hotkey_id_matches_already_in_use_reason() {
        let first = HotkeyInfo::new(InputKey::new(44, false, false, false));
        let second = HotkeyInfo::new(InputKey::new(44, false, false, false));
        let h1 = to_hotkey(&first).unwrap();
        let h2 = to_hotkey(&second).unwrap();
        let mut registered = HashMap::new();
        registered.insert(h1.id(), 0usize);
        assert!(registered.contains_key(&h2.id()));
        assert_eq!(
            format_failure_reason(&HotkeyFailureReason::AlreadyInUse),
            "Already in use by another application or hotkey"
        );
    }
}
