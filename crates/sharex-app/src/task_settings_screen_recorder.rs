//! Screen recorder page of the Task settings window (`BuildScreenRecorderPage`, issue #44).

use super::{
    number_control, s, GetNumber, NumberSpec, Pages, SetNumber, Target, TaskSettingsUiState,
};
use crate::state::AppState;
use gpui::{
    div, prelude::FluentBuilder, px, App, Entity, InteractiveElement,
    IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window,
};
use sharex_core::enums::{
    CameraCaptureResolution, CameraOverlayPosition, CameraOverlayShape,
};
#[cfg(any(target_os = "linux", target_os = "windows"))]
use sharex_core::enums::FFmpegPreset;
#[cfg(any(target_os = "linux", target_os = "windows", test))]
use sharex_core::enums::ScreenRecordVideoEncoder;
use sharex_core::settings::{HotkeyId, TaskSettings, TaskSettingsCapture};
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr, Key};
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::form::{combo_border, combo_list, compact_button, fluent_combo_box_with};
use sharex_ui::settings::{Card, Page, Row};
use sharex_ui::tooltip::TooltipExt as _;
use sharex_ui::{hsla, Theme};
use std::rc::Rc;

const CAMERA_RESOLUTIONS: [CameraCaptureResolution; 3] = [
    CameraCaptureResolution::Size640x480,
    CameraCaptureResolution::Size1280x720,
    CameraCaptureResolution::Size1920x1080,
];

const CAMERA_SHAPES: [CameraOverlayShape; 2] = [
    CameraOverlayShape::Rectangle,
    CameraOverlayShape::Circle,
];

const CAMERA_POSITIONS: [CameraOverlayPosition; 4] = [
    CameraOverlayPosition::TopLeft,
    CameraOverlayPosition::TopRight,
    CameraOverlayPosition::BottomLeft,
    CameraOverlayPosition::BottomRight,
];

/// Which capture device list a combo box enumerates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DeviceKind {
    SystemAudio,
    Microphone,
    Camera,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpenCombo {
    Device(DeviceKind),
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    VideoEncoder,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    EncoderPreset,
}

impl DeviceKind {
    const fn key(self) -> &'static str {
        match self {
            Self::SystemAudio => "sr-device-system-audio",
            Self::Microphone => "sr-device-microphone",
            Self::Camera => "sr-device-camera",
        }
    }

    const fn label_key(self) -> Key {
        match self {
            Self::SystemAudio => m::TaskSettingsWindow_NativeRecorderSystemAudioDevice,
            Self::Microphone => m::TaskSettingsWindow_NativeRecorderMicrophoneDevice,
            Self::Camera => m::TaskSettingsWindow_NativeRecorderCamera_Device,
        }
    }

    const fn default_label_key(self) -> Key {
        match self {
            Self::SystemAudio => m::TaskSettingsWindow_NativeRecorderDefaultSystemAudioDevice,
            Self::Microphone => m::TaskSettingsWindow_NativeRecorderDefaultMicrophone,
            Self::Camera => m::TaskSettingsWindow_NativeRecorderCamera_DefaultDevice,
        }
    }

    const fn unavailable_label_key(self) -> Key {
        match self {
            Self::SystemAudio => m::TaskSettingsWindow_NativeRecorderUnavailableSystemAudioDevice,
            Self::Microphone => m::TaskSettingsWindow_NativeRecorderUnavailableMicrophone,
            Self::Camera => m::TaskSettingsWindow_NativeRecorderCamera_UnavailableDevice,
        }
    }

    const fn empty_label_key(self) -> Option<Key> {
        match self {
            Self::SystemAudio | Self::Microphone => None,
            Self::Camera => Some(m::TaskSettingsWindow_NativeRecorderCamera_NoDevices),
        }
    }

    fn saved_id(self, capture: &TaskSettingsCapture) -> &str {
        match self {
            Self::SystemAudio => &capture.screen_record_system_audio_device_id,
            Self::Microphone => &capture.screen_record_microphone_device_id,
            Self::Camera => &capture.screen_record_camera_device_id,
        }
    }

    fn set_saved_id(self, capture: &mut TaskSettingsCapture, id: String) {
        match self {
            Self::SystemAudio => capture.screen_record_system_audio_device_id = id,
            Self::Microphone => capture.screen_record_microphone_device_id = id,
            Self::Camera => capture.screen_record_camera_device_id = id,
        }
    }
}

/// One entry in a capture device combo box (`ChoiceOption<string>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DeviceChoice {
    pub id: String,
    pub label: String,
}

/// The resolved entries and selected index for a capture device combo box (`CaptureDeviceCombo.Refresh`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DeviceChoices {
    pub items: Vec<DeviceChoice>,
    pub selected_index: usize,
}

/// Builds the ordered choice list and selected index for `CaptureDeviceCombo`.
///
/// Always places the default `""` entry first (using `empty_label` when enumeration succeeded with
/// zero devices and an empty label was provided), sorts available devices case-insensitively by
/// display name, and appends `(saved_id, unavailable_label)` if a non-empty saved ID is not
/// currently connected so opening the page never wipes saved IDs.
pub(super) fn build_device_choices(
    available: Result<&[(String, String)], &str>,
    saved_id: &str,
    default_label: &str,
    unavailable_label: &str,
    empty_label: Option<&str>,
) -> DeviceChoices {
    let mut items = vec![DeviceChoice {
        id: String::new(),
        label: default_label.to_string(),
    }];

    if let Ok(devices) = available {
        let mut sorted: Vec<&(String, String)> = devices.iter().collect();
        sorted.sort_by(|a, b| {
            a.1.to_lowercase()
                .cmp(&b.1.to_lowercase())
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.0.cmp(&b.0))
        });
        for (id, name) in &sorted {
            items.push(DeviceChoice {
                id: id.clone(),
                label: name.clone(),
            });
        }
        if sorted.is_empty()
            && let Some(empty) = empty_label
        {
            items[0].label = empty.to_string();
        }
    }

    if !items.iter().any(|item| item.id == saved_id) {
        items.push(DeviceChoice {
            id: saved_id.to_string(),
            label: unavailable_label.to_string(),
        });
    }

    let selected_index = items.iter().position(|item| item.id == saved_id).unwrap_or(0);
    DeviceChoices { items, selected_index }
}

/// One entry in the built-in video encoder combo box (Linux and Windows).
#[cfg(any(target_os = "linux", target_os = "windows", test))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct EncoderChoice {
    pub encoder: ScreenRecordVideoEncoder,
    pub label: String,
}

/// Resolved entries and selected index for the built-in video encoder combo box (Linux and Windows).
#[cfg(any(target_os = "linux", target_os = "windows", test))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct EncoderChoices {
    pub items: Vec<EncoderChoice>,
    pub selected_index: usize,
}

/// Builds the entries of the built-in video encoder combo box: `offered` in its order, each with its `label`.
///
/// `usable` holds the ones this computer has, once that is known. The others stay in the list, marked as unavailable, so
/// it is clear that they exist. A saved encoder that this system doesn't offer at all is added in the same way, so that
/// opening the settings never changes it.
#[cfg(any(target_os = "linux", target_os = "windows", test))]
pub(super) fn build_encoder_choices(
    offered: &[ScreenRecordVideoEncoder],
    usable: Option<&[ScreenRecordVideoEncoder]>,
    saved: ScreenRecordVideoEncoder,
    label: impl Fn(ScreenRecordVideoEncoder) -> &'static str,
    unavailable_template: &str,
) -> EncoderChoices {
    let foreign = (!offered.contains(&saved)).then_some(saved);
    let items: Vec<EncoderChoice> = offered
        .iter()
        .copied()
        .chain(foreign)
        .map(|encoder| {
            let missing = foreign == Some(encoder) || usable.is_some_and(|usable| !usable.contains(&encoder));
            let label = label(encoder);
            EncoderChoice {
                encoder,
                label: if missing { unavailable_template.replace("{0}", label) } else { label.to_owned() },
            }
        })
        .collect();
    let selected_index = items.iter().position(|item| item.encoder == saved).unwrap_or(0);
    EncoderChoices {
        items,
        selected_index,
    }
}

/// The name of a built-in video encoder: what encodes, the format, and the encoder.
#[cfg(any(target_os = "linux", target_os = "windows", test))]
pub(super) fn video_encoder_label(encoder: ScreenRecordVideoEncoder) -> &'static str {
    tr(match encoder {
        ScreenRecordVideoEncoder::Automatic => m::TaskSettingsWindow_NativeRecorderEncoderAutomatic,
        ScreenRecordVideoEncoder::MediaFoundationH264 => m::TaskSettingsWindow_NativeRecorderEncoderMediaFoundationH264,
        ScreenRecordVideoEncoder::MediaFoundationH265 => m::TaskSettingsWindow_NativeRecorderEncoderMediaFoundationH265,
        ScreenRecordVideoEncoder::FFmpegNvencH264 => m::TaskSettingsWindow_NativeRecorderEncoderNvencH264,
        ScreenRecordVideoEncoder::FFmpegNvencH265 => m::TaskSettingsWindow_NativeRecorderEncoderNvencH265,
        ScreenRecordVideoEncoder::FFmpegAmfH264 => m::TaskSettingsWindow_NativeRecorderEncoderAmfH264,
        ScreenRecordVideoEncoder::FFmpegAmfH265 => m::TaskSettingsWindow_NativeRecorderEncoderAmfH265,
        ScreenRecordVideoEncoder::FFmpegQuickSyncH264 => m::TaskSettingsWindow_NativeRecorderEncoderQuickSyncH264,
        ScreenRecordVideoEncoder::FFmpegQuickSyncH265 => m::TaskSettingsWindow_NativeRecorderEncoderQuickSyncH265,
        ScreenRecordVideoEncoder::FFmpegVaapiH264 => m::TaskSettingsWindow_NativeRecorderEncoderVaapiH264,
        ScreenRecordVideoEncoder::FFmpegX264 => m::TaskSettingsWindow_NativeRecorderEncoderX264,
        ScreenRecordVideoEncoder::FFmpegX265 => m::TaskSettingsWindow_NativeRecorderEncoderX265,
    })
}

/// Settings snapshot an encoder probe ran against so any edit invalidates stale feedback.
#[cfg(any(target_os = "linux", target_os = "windows"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ProbeKey {
    encoder: ScreenRecordVideoEncoder,
    preset: FFmpegPreset,
    crf: i32,
    bitrate: i32,
    require_hardware: bool,
    system_audio: bool,
    microphone: bool,
    fps: i32,
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
impl ProbeKey {
    fn from_capture(c: &TaskSettingsCapture) -> Self {
        Self {
            encoder: c.screen_record_video_encoder,
            preset: c.screen_record_video_preset,
            crf: c.screen_record_video_crf.clamp(0, 51),
            bitrate: c.screen_record_video_bitrate,
            require_hardware: c.screen_record_require_hardware_encoder,
            system_audio: c.screen_record_system_audio,
            microphone: c.screen_record_microphone,
            fps: c.screen_record_fps,
        }
    }
}

/// Status of the background built-in encoder probe in Screen recorder settings (Linux and Windows).
#[cfg(any(target_os = "linux", target_os = "windows"))]
#[derive(Clone, Debug, PartialEq, Eq)]
enum EncoderProbeState {
    Idle,
    Running(ProbeKey),
    Passed { key: ProbeKey, encoder_name: String },
    Failed { key: ProbeKey, message: String },
}

/// Effective enablement state of every control group on the Screen recorder page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ScreenRecorderEnablement {
    pub native_toggle: bool,
    pub native_controls: bool,
    pub system_audio_device: bool,
    pub microphone_device: bool,
    pub camera_toggle: bool,
    pub camera_controls: bool,
    pub recording_controls: bool,
    pub start_delay_seconds: bool,
    pub duration_seconds: bool,
    pub two_pass_encoding: bool,
    pub ask_confirmation_on_abort: bool,
    pub ffmpeg_options: bool,
    #[cfg(any(target_os = "linux", target_os = "windows", test))]
    pub video_encoder: bool,
    #[cfg(any(target_os = "linux", target_os = "windows", test))]
    pub hardware_requirement: bool,
    #[cfg(any(target_os = "linux", target_os = "windows", test))]
    pub encoder_bitrate: bool,
    #[cfg(any(target_os = "linux", target_os = "windows", test))]
    pub encoder_quality: bool,
    #[cfg(any(target_os = "linux", target_os = "windows", test))]
    pub test_encoder: bool,
}

impl ScreenRecorderEnablement {
    pub(super) fn from_settings(capture_override: bool, capture: &TaskSettingsCapture) -> Self {
        let native = capture_override && capture.screen_record_use_native;
        let ffmpeg = capture_override && !capture.screen_record_use_native;
        #[cfg(any(target_os = "linux", target_os = "windows", test))]
        let encoder = capture.screen_record_video_encoder;
        Self {
            native_toggle: capture_override,
            native_controls: native,
            system_audio_device: native && capture.screen_record_system_audio,
            microphone_device: native && capture.screen_record_microphone,
            camera_toggle: native,
            camera_controls: native && capture.screen_record_camera,
            recording_controls: capture_override,
            start_delay_seconds: capture_override && capture.screen_record_start_delay_enabled,
            duration_seconds: capture_override && capture.screen_record_fixed_duration,
            two_pass_encoding: ffmpeg,
            ask_confirmation_on_abort: capture_override,
            ffmpeg_options: ffmpeg,
            #[cfg(any(target_os = "linux", target_os = "windows", test))]
            video_encoder: native,
            #[cfg(any(target_os = "linux", target_os = "windows", test))]
            hardware_requirement: native && encoder.can_require_hardware(),
            #[cfg(any(target_os = "linux", target_os = "windows", test))]
            encoder_bitrate: native && !encoder.has_constant_quality(),
            #[cfg(any(target_os = "linux", target_os = "windows", test))]
            encoder_quality: native && encoder.has_constant_quality(),
            #[cfg(any(target_os = "linux", target_os = "windows", test))]
            test_encoder: native,
        }
    }
}

/// Cached device lists and open dropdown state for the Screen recorder settings page.
pub(super) struct ScreenRecorderUiState {
    system_audio_devices: Option<Result<Vec<(String, String)>, String>>,
    microphones: Option<Result<Vec<(String, String)>, String>>,
    cameras: Option<Result<Vec<(String, String)>, String>>,
    open_combo: Option<OpenCombo>,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    usable_encoders: Option<Result<Vec<ScreenRecordVideoEncoder>, String>>,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    loading_encoders: bool,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    encoder_probe: EncoderProbeState,
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    probe_request_id: u64,
}

impl ScreenRecorderUiState {
    pub(super) fn new() -> Self {
        Self {
            system_audio_devices: None,
            microphones: None,
            cameras: None,
            open_combo: None,
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            usable_encoders: None,
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            loading_encoders: false,
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            encoder_probe: EncoderProbeState::Idle,
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            probe_request_id: 0,
        }
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    pub(super) fn clear_encoder_probe(&mut self) {
        self.probe_request_id = self.probe_request_id.wrapping_add(1);
        self.encoder_probe = EncoderProbeState::Idle;
    }

    pub(super) fn close_combo(&mut self) {
        self.open_combo = None;
    }

    pub(super) fn refresh_all(&mut self) {
        self.refresh(DeviceKind::SystemAudio);
        self.refresh(DeviceKind::Microphone);
        self.refresh(DeviceKind::Camera);
    }

    pub(super) fn refresh(&mut self, kind: DeviceKind) {
        let res = match kind {
            DeviceKind::SystemAudio => sharex_record::list_system_audio_devices()
                .map(|list| list.into_iter().map(|d| (d.id, d.name)).collect()),
            DeviceKind::Microphone => sharex_record::list_microphones()
                .map(|list| list.into_iter().map(|d| (d.id, d.name)).collect()),
            DeviceKind::Camera => sharex_record::list_cameras()
                .map(|list| list.into_iter().map(|d| (d.id, d.name)).collect()),
        };
        let cached = match res {
            Ok(devices) => Ok(devices),
            Err(err) => {
                log::warn!("screen recorder device enumeration failed ({kind:?}): {err:#}");
                Err(err.to_string())
            }
        };
        match kind {
            DeviceKind::SystemAudio => self.system_audio_devices = Some(cached),
            DeviceKind::Microphone => self.microphones = Some(cached),
            DeviceKind::Camera => self.cameras = Some(cached),
        }
    }

    fn devices(&mut self, kind: DeviceKind) -> Result<&[(String, String)], &str> {
        let slot = match kind {
            DeviceKind::SystemAudio => &mut self.system_audio_devices,
            DeviceKind::Microphone => &mut self.microphones,
            DeviceKind::Camera => &mut self.cameras,
        };
        if slot.is_none() {
            self.refresh(kind);
        }
        let slot = match kind {
            DeviceKind::SystemAudio => self.system_audio_devices.as_ref(),
            DeviceKind::Microphone => self.microphones.as_ref(),
            DeviceKind::Camera => self.cameras.as_ref(),
        };
        match slot {
            Some(Ok(list)) => Ok(list.as_slice()),
            Some(Err(err)) => Err(err.as_str()),
            None => Ok(&[]),
        }
    }
}

pub(super) fn gif_fps_max(dev_mode: bool) -> i32 {
    if dev_mode { 60 } else { 30 }
}

pub(super) fn camera_resolution_label(resolution: CameraCaptureResolution) -> &'static str {
    match resolution {
        CameraCaptureResolution::Size640x480 => "640 \u{00D7} 480",
        CameraCaptureResolution::Size1920x1080 => "1920 \u{00D7} 1080",
        CameraCaptureResolution::Size1280x720 => "1280 \u{00D7} 720",
    }
}

pub(super) fn camera_shape_label(shape: CameraOverlayShape) -> &'static str {
    match shape {
        CameraOverlayShape::Circle => tr(m::TaskSettingsWindow_NativeRecorderCamera_Circle),
        CameraOverlayShape::Rectangle => tr(m::TaskSettingsWindow_NativeRecorderCamera_Rectangle),
    }
}

pub(super) fn camera_position_label(position: CameraOverlayPosition) -> &'static str {
    match position {
        CameraOverlayPosition::TopLeft => tr(m::ApplicationSettingsWindow_TopLeft),
        CameraOverlayPosition::TopRight => tr(m::ApplicationSettingsWindow_TopRight),
        CameraOverlayPosition::BottomLeft => tr(m::ApplicationSettingsWindow_BottomLeft),
        CameraOverlayPosition::BottomRight => tr(m::ApplicationSettingsWindow_BottomRight),
    }
}

pub(super) fn update_capture(
    task: &mut TaskSettings,
    defaults: &TaskSettings,
    f: impl FnOnce(&mut TaskSettingsCapture),
) {
    task.ensure_section("CaptureSettings", defaults);
    let capture = task.capture_settings.get_or_insert_with(Default::default);
    f(capture);
}

pub(super) fn clamp_float_seconds(value: f64, min: f64, max: f64) -> f32 {
    value.clamp(min, max) as f32
}

fn target_hotkey(t: Target) -> Option<HotkeyId> {
    match t {
        Target::Default => None,
        Target::Hotkey(i) => Some(i),
    }
}

/// Opens FFmpeg screen recording options for `t` (`ShowScreenRecordingOptions`).
fn open_screen_recording_options(t: Target, window: &mut Window, cx: &mut App) {
    let owner = sharex_ui::window_place::owner_place(window, cx);
    crate::ffmpeg_options_window::open_for_task_settings(target_hotkey(t), owner, cx);
}

fn enablement(t: Target, cx: &App) -> ScreenRecorderEnablement {
    ScreenRecorderEnablement::from_settings(
        t.overrides("UseDefaultCaptureSettings", cx),
        &t.capture(cx),
    )
}

fn capture_check(
    t: Target,
    label: Key,
    get: impl Fn(&TaskSettingsCapture) -> bool + 'static,
    set: impl Fn(&mut TaskSettingsCapture, bool) + 'static,
    enabled: impl Fn(ScreenRecorderEnablement) -> bool + 'static,
) -> Row {
    Row::check(
        tr(label),
        move |cx| get(&t.capture(cx)),
        move |v, cx| {
            t.update(cx, |task, defaults| {
                update_capture(task, defaults, |c| set(c, v));
            });
        },
    )
    .enabled_when(move |cx| enabled(enablement(t, cx)))
}

#[allow(clippy::too_many_arguments)]
fn capture_number_row(
    t: Target,
    ui: &Entity<TaskSettingsUiState>,
    label: Key,
    key: &'static str,
    spec_fn: impl Fn(&App) -> NumberSpec + 'static,
    get: impl Fn(&TaskSettingsCapture) -> f64 + 'static,
    set: impl Fn(&mut TaskSettingsCapture, f64) + 'static,
    enabled: impl Fn(ScreenRecorderEnablement) -> bool + 'static,
) -> Row {
    let ui = ui.clone();
    let get = Rc::new(get);
    let set = Rc::new(set);
    Row::Custom(Rc::new(move |window, cx| {
        let is_enabled = enabled(enablement(t, cx));
        let p = Theme::get(cx).palette.clone();
        // The label keeps its colour while the row is disabled: an Avalonia `TextBlock` has no disabled look.
        let fg = p.text;
        let spec = spec_fn(cx).enabled(is_enabled);
        let get_c = get.clone();
        let set_c = set.clone();
        let get_num: GetNumber = Rc::new(move |cx| get_c(&t.capture(cx)));
        let set_num: SetNumber = Rc::new(move |v, cx| {
            t.update(cx, |task, defaults| {
                update_capture(task, defaults, |c| set_c(c, v));
            });
        });
        let control = number_control(&ui, key, tr(label), spec, get_num, set_num, window, cx);
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(sharex_ui::settings::row_label(210.0, hsla(fg)).child(tr(label)))
            .child(control)
            .into_any_element()
    }))
}

fn device_combo_row(
    t: Target,
    ui: &Entity<TaskSettingsUiState>,
    kind: DeviceKind,
    enabled: impl Fn(ScreenRecorderEnablement) -> bool + 'static,
) -> Row {
    let ui = ui.clone();
    Row::Custom(Rc::new(move |window, cx| {
        let is_enabled = enabled(enablement(t, cx));
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let d = theme.density;
        let label = tr(kind.label_key());
        // The label keeps its colour while the row is disabled: an Avalonia `TextBlock` has no disabled look.
        let label_fg = p.text;
        let saved_id = kind.saved_id(&t.capture(cx)).to_string();

        let (choices, is_open) = ui.update(cx, |u, _| {
            if !is_enabled && u.screen_recorder.open_combo == Some(OpenCombo::Device(kind)) {
                u.screen_recorder.open_combo = None;
            }
            let available = u.screen_recorder.devices(kind);
            let choices = build_device_choices(
                available,
                &saved_id,
                tr(kind.default_label_key()),
                tr(kind.unavailable_label_key()),
                kind.empty_label_key().map(tr),
            );
            let is_open = is_enabled && u.screen_recorder.open_combo == Some(OpenCombo::Device(kind));
            (choices, is_open)
        });

        let labels: Vec<SharedString> = choices
            .items
            .iter()
            .map(|c| SharedString::from(c.label.clone()))
            .collect();
        let selected = choices.selected_index;
        let current_text = labels.get(selected).cloned().unwrap_or_default();
        let ids: Rc<Vec<String>> = Rc::new(choices.items.into_iter().map(|c| c.id).collect());
        let dismiss_key = kind.key().to_string();

        let ui_open = ui.clone();
        let set_open = move |open: bool, _: &mut Window, cx: &mut App| {
            ui_open.update(cx, |u, cx| {
                if open {
                    u.screen_recorder.refresh(kind);
                    u.screen_recorder.open_combo = Some(OpenCombo::Device(kind));
                } else if u.screen_recorder.open_combo == Some(OpenCombo::Device(kind)) {
                    u.screen_recorder.open_combo = None;
                }
                cx.notify();
            });
            cx.refresh_windows();
        };

        let ui_select = ui.clone();
        let ids_select = ids;
        let select = Rc::new(move |idx: usize, _: &mut Window, cx: &mut App| {
            if let Some(id) = ids_select.get(idx).cloned() {
                t.update(cx, |task, defaults| {
                    update_capture(task, defaults, |c| kind.set_saved_id(c, id));
                });
            }
            ui_select.update(cx, |u, cx| {
                if u.screen_recorder.open_combo == Some(OpenCombo::Device(kind)) {
                    u.screen_recorder.open_combo = None;
                }
                cx.notify();
            });
            crate::main_window::refresh(cx);
            cx.refresh_windows();
        });

        let nav = combo::state(SharedString::from(format!("{}-box", kind.key())), window, cx);
        let keys = ComboKeys::new(is_open, labels.clone(), Some(selected), set_open, {
            let select = select.clone();
            move |idx, w, cx| select(idx, w, cx)
        })
        .enabled(is_enabled);

        let ui_click = ui.clone();
        let dismiss_click = dismiss_key.clone();
        // A C# `ComboBox.form-control`, like the page's `Row::combo` boxes: Fluent's template, whose padding counts from the
        // outer edge and whose drop-down glyph dims when the box is disabled.
        let trigger = fluent_combo_box_with(
            SharedString::from(format!("{}-box", kind.key())),
            None,
            current_text,
            250.0,
            is_enabled,
            is_open,
            &p,
        )
        .map(|el| sharex_ui::a11y::name(el, label))
        .h(px(d.settings_control_min_height))
        .pl(px(d.settings_control_padding.left - combo_border()))
        .pr(px(d.settings_control_padding.right - combo_border()))
        .when(is_enabled, |el| {
            el.on_click(move |e, _, cx| {
                if sharex_ui::dismiss::just_closed(&dismiss_click, e) {
                    return;
                }
                ui_click.update(cx, |u, cx| {
                    if u.screen_recorder.open_combo == Some(OpenCombo::Device(kind)) {
                        u.screen_recorder.open_combo = None;
                    } else {
                        u.screen_recorder.refresh(kind);
                        u.screen_recorder.open_combo = Some(OpenCombo::Device(kind));
                    }
                    cx.notify();
                });
                cx.refresh_windows();
            })
        });

        let mut wrapper = div()
            .relative()
            .child(combo::keyboard(trigger, &nav, keys, &p, window, cx));

        if is_open {
            let ui_out = ui.clone();
            let list = combo_list(
                SharedString::from(format!("{}-list", kind.key())),
                labels,
                selected,
                250.0,
                nav.read(cx).list(),
                &p,
                move |idx, w, cx| select(idx, w, cx),
            );
            let popup = sharex_ui::combo::shrinkable(div())
                .id(SharedString::from(format!("{}-popup", kind.key())))
                .on_mouse_down_out(move |e, _, cx| {
                    sharex_ui::dismiss::closed_by_press(dismiss_key.clone(), e.position);
                    ui_out.update(cx, |u, cx| {
                        if u.screen_recorder.open_combo == Some(OpenCombo::Device(kind)) {
                            u.screen_recorder.open_combo = None;
                            cx.notify();
                        }
                    });
                    cx.refresh_windows();
                })
                .child(list);
            wrapper = sharex_ui::combo::with_drop_down(wrapper, popup, 2);
        }

        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(sharex_ui::settings::row_label(210.0, hsla(label_fg)).child(label))
            .child(wrapper)
            .into_any_element()
    }))
}

/// `tip`: the button's tooltip while it returns one; it shows on the disabled button too (`BindDisabledTip`).
fn action_button_row(
    id: &'static str,
    label: Key,
    enabled: impl Fn(&App) -> bool + 'static,
    tip: impl Fn(&App) -> Option<SharedString> + 'static,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> Row {
    let on_click = Rc::new(on_click);
    Row::Custom(Rc::new(move |_, cx| {
        let is_enabled = enabled(cx);
        let tip = tip(cx);
        let theme = Theme::get(cx).clone();
        let on_click = on_click.clone();
        let pad = theme.density.settings_button_padding;
        // `Button.compact`'s margin (0,4).
        div()
            .my(px(4.0))
            .flex()
            .child(
                compact_button(id, tr(label), is_enabled, &theme.palette, move |w, cx| {
                    on_click(w, cx)
                })
                .h(px(theme.density.settings_control_min_height))
                .pl(px(pad.left))
                .pt(px(pad.top))
                .pr(px(pad.right))
                .pb(px(pad.bottom))
                .when_some(tip, |d, tip| d.button_tip(tip)),
            )
            .into_any_element()
    }))
}

/// Rows of the Screen recorder page's Recording card (`BuildScreenRecorderPage`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RecordingRow {
    ShowBeforeRecording,
    ScreenRecordingFps,
    GifFps,
    ShowCursor,
    HighlightMouse,
    MouseHighlighterOptions,
    ShowTimer,
    ShowButtonLabels,
    UseStartDelay,
    StartDelaySeconds,
    UseFixedDuration,
    DurationSeconds,
}

/// Ordered rows of the Recording card.
///
/// `HighlightMouse` and `MouseHighlighterOptions` are shown only on platforms that ship a mouse
/// highlighter backend (`sharex_tools::mouse_highlighter::AVAILABLE`: Windows and Linux, D147/D164,
/// #1535).
pub(super) fn recording_rows(highlighter_available: bool) -> Vec<RecordingRow> {
    let mut rows = vec![
        RecordingRow::ShowBeforeRecording,
        RecordingRow::ScreenRecordingFps,
        RecordingRow::GifFps,
        RecordingRow::ShowCursor,
    ];
    if highlighter_available {
        rows.push(RecordingRow::HighlightMouse);
        rows.push(RecordingRow::MouseHighlighterOptions);
    }
    rows.extend([
        RecordingRow::ShowTimer,
        RecordingRow::ShowButtonLabels,
        RecordingRow::UseStartDelay,
        RecordingRow::StartDelaySeconds,
        RecordingRow::UseFixedDuration,
        RecordingRow::DurationSeconds,
    ]);
    rows
}

/// Search terms for custom rows on the Recording card.
pub(super) fn recording_card_search_terms(highlighter_available: bool) -> Vec<SharedString> {
    let mut terms = vec![
        s(m::TaskSettingsWindow_ScreenRecordingFPS),
        s(m::TaskSettingsWindow_GIFFPS),
    ];
    if highlighter_available {
        terms.push(s(m::TaskSettingsWindow_MouseHighlighterOptions));
    }
    terms.push(s(m::TaskSettingsWindow_StartDelaySeconds));
    terms.push(s(m::TaskSettingsWindow_DurationSeconds));
    terms
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn probe_dimensions(window: &Window, cx: &App) -> (u32, u32) {
    let display = window.display(cx).or_else(|| cx.primary_display());
    let Some(display) = display else {
        return (1280, 720);
    };
    let bounds = display.bounds();
    let scale = window.scale_factor();
    let w = (f32::from(bounds.size.width) * scale).round() as i32;
    let h = (f32::from(bounds.size.height) * scale).round() as i32;
    if w >= 2 && h >= 2 {
        ((w as u32) & !1, (h as u32) & !1)
    } else {
        (1280, 720)
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn clear_probe(ui: &Entity<TaskSettingsUiState>, cx: &mut App) {
    ui.update(cx, |u, cx| {
        u.screen_recorder.clear_encoder_probe();
        cx.notify();
    });
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn start_encoder_list_load(ui: &Entity<TaskSettingsUiState>, cx: &mut App) {
    let should_load = ui.update(cx, |u, _| {
        if u.screen_recorder.usable_encoders.is_some() || u.screen_recorder.loading_encoders {
            false
        } else {
            u.screen_recorder.loading_encoders = true;
            true
        }
    });
    if !should_load {
        return;
    }
    let ui = ui.clone();
    cx.spawn(async move |cx| {
        let result = sharex_ui::large_stack::spawn("sr-encoder-list", || {
            sharex_record::usable_builtin_encoders().map_err(|e| format!("{e:#}"))
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
        ui.update(cx, |u, cx| {
            u.screen_recorder.usable_encoders = Some(result);
            u.screen_recorder.loading_encoders = false;
            cx.notify();
        });
        cx.refresh();
    })
    .detach();
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn probe_target(window: &Window, cx: &App) -> (sharex_record::RecordingTarget, u32, u32) {
    let (width, height) = probe_dimensions(window, cx);
    #[cfg(target_os = "windows")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(raw) = HasWindowHandle::window_handle(window)
            && let RawWindowHandle::Win32(handle) = raw.as_raw()
        {
            return (
                sharex_record::RecordingTarget::Window(handle.hwnd.get() as u64),
                width,
                height,
            );
        }
    }
    (
        sharex_record::RecordingTarget::Region(sharex_record::PixelRect::new(0, 0, width, height)),
        width,
        height,
    )
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn start_encoder_probe(
    t: Target,
    ui: &Entity<TaskSettingsUiState>,
    window: &Window,
    cx: &mut App,
) {
    let capture = t.capture(cx);
    let key = ProbeKey::from_capture(&capture);
    let (target, width, height) = probe_target(window, cx);
    let options = sharex_record::RecordingOptions::from_task_settings(&capture, "probe.mp4", target);
    let request_id = ui.update(cx, |u, cx| {
        u.screen_recorder.probe_request_id = u.screen_recorder.probe_request_id.wrapping_add(1);
        u.screen_recorder.encoder_probe = EncoderProbeState::Running(key);
        cx.notify();
        u.screen_recorder.probe_request_id
    });
    let ui = ui.clone();
    cx.spawn(async move |cx| {
        let result = sharex_ui::large_stack::spawn("sr-encoder-probe", move || {
            sharex_record::probe_builtin_encoder(&options, width, height)
                .map(|info| info.name)
                .map_err(|e| format!("{e:#}"))
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
        ui.update(cx, |u, cx| {
            if u.screen_recorder.probe_request_id != request_id {
                return;
            }
            u.screen_recorder.encoder_probe = match result {
                Ok(encoder_name) => EncoderProbeState::Passed { key, encoder_name },
                Err(message) => EncoderProbeState::Failed { key, message },
            };
            cx.notify();
        });
        cx.refresh();
    })
    .detach();
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
#[allow(clippy::too_many_arguments)]
fn screen_recorder_combo_element(
    ui: &Entity<TaskSettingsUiState>,
    combo_id: OpenCombo,
    key: &'static str,
    label: &'static str,
    labels: Vec<SharedString>,
    selected: usize,
    is_enabled: bool,
    on_open: impl Fn(&mut ScreenRecorderUiState, &mut App) + 'static,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> gpui::AnyElement {
    let theme = Theme::get(cx).clone();
    let p = theme.palette.clone();
    let d = theme.density;
    let is_open = ui.update(cx, |u, _| {
        if !is_enabled && u.screen_recorder.open_combo == Some(combo_id) {
            u.screen_recorder.open_combo = None;
        }
        is_enabled && u.screen_recorder.open_combo == Some(combo_id)
    });
    let current_text = labels.get(selected).cloned().unwrap_or_default();
    let dismiss_key = key.to_string();
    let on_open = Rc::new(on_open);
    let on_select = Rc::new(on_select);

    let ui_open = ui.clone();
    let on_open_keys = on_open.clone();
    let set_open = move |open: bool, _: &mut Window, cx: &mut App| {
        ui_open.update(cx, |u, cx| {
            if open {
                on_open_keys(&mut u.screen_recorder, cx);
                u.screen_recorder.open_combo = Some(combo_id);
            } else if u.screen_recorder.open_combo == Some(combo_id) {
                u.screen_recorder.open_combo = None;
            }
            cx.notify();
        });
        cx.refresh_windows();
    };

    let ui_select = ui.clone();
    let select = Rc::new(move |idx: usize, w: &mut Window, cx: &mut App| {
        on_select(idx, w, cx);
        ui_select.update(cx, |u, cx| {
            if u.screen_recorder.open_combo == Some(combo_id) {
                u.screen_recorder.open_combo = None;
            }
            cx.notify();
        });
        crate::main_window::refresh(cx);
        cx.refresh_windows();
    });

    let nav = combo::state(SharedString::from(format!("{key}-box")), window, cx);
    let keys = ComboKeys::new(is_open, labels.clone(), Some(selected), set_open, {
        let select = select.clone();
        move |idx, w, cx| select(idx, w, cx)
    })
    .enabled(is_enabled);

    let ui_click = ui.clone();
    let dismiss_click = dismiss_key.clone();
    let trigger = fluent_combo_box_with(
        SharedString::from(format!("{key}-box")),
        None,
        current_text,
        250.0,
        is_enabled,
        is_open,
        &p,
    )
    .map(|el| sharex_ui::a11y::name(el, label))
    .h(px(d.settings_control_min_height))
    .pl(px(d.settings_control_padding.left - combo_border()))
    .pr(px(d.settings_control_padding.right - combo_border()))
    .when(is_enabled, |el| {
        el.on_click(move |e, _, cx| {
            if sharex_ui::dismiss::just_closed(&dismiss_click, e) {
                return;
            }
            ui_click.update(cx, |u, cx| {
                if u.screen_recorder.open_combo == Some(combo_id) {
                    u.screen_recorder.open_combo = None;
                } else {
                    on_open(&mut u.screen_recorder, cx);
                    u.screen_recorder.open_combo = Some(combo_id);
                }
                cx.notify();
            });
            cx.refresh_windows();
        })
    });

    let mut wrapper = div()
        .relative()
        .child(combo::keyboard(trigger, &nav, keys, &p, window, cx));

    if is_open {
        let ui_out = ui.clone();
        let list = combo_list(
            SharedString::from(format!("{key}-list")),
            labels,
            selected,
            250.0,
            nav.read(cx).list(),
            &p,
            move |idx, w, cx| select(idx, w, cx),
        );
        let popup = sharex_ui::combo::shrinkable(div())
            .id(SharedString::from(format!("{key}-popup")))
            .on_mouse_down_out(move |e, _, cx| {
                sharex_ui::dismiss::closed_by_press(dismiss_key.clone(), e.position);
                ui_out.update(cx, |u, cx| {
                    if u.screen_recorder.open_combo == Some(combo_id) {
                        u.screen_recorder.open_combo = None;
                        cx.notify();
                    }
                });
                cx.refresh_windows();
            })
            .child(list);
        wrapper = sharex_ui::combo::with_drop_down(wrapper, popup, 2);
    }

    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(sharex_ui::settings::row_label(210.0, hsla(p.text)).child(label))
        .child(wrapper)
        .into_any_element()
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn video_encoder_row(t: Target, ui: &Entity<TaskSettingsUiState>) -> Row {
    let ui = ui.clone();
    Row::Custom(Rc::new(move |window, cx| {
        start_encoder_list_load(&ui, cx);
        let is_enabled = enablement(t, cx).video_encoder;
        let saved = t.capture(cx).screen_record_video_encoder;
        let usable = ui.read(cx).screen_recorder.usable_encoders.clone();
        let (usable, list_err) = match usable {
            None => (None, None),
            Some(Ok(usable)) => (Some(usable), None),
            Some(Err(err)) => (None, Some(err)),
        };
        let built = build_encoder_choices(
            sharex_record::BUILTIN_ENCODERS,
            usable.as_deref(),
            saved,
            video_encoder_label,
            tr(m::TaskSettingsWindow_NativeRecorderEncoderUnavailable),
        );
        let labels: Vec<SharedString> = built
            .items
            .iter()
            .map(|c| SharedString::from(c.label.clone()))
            .collect();
        let encoders: Rc<Vec<ScreenRecordVideoEncoder>> =
            Rc::new(built.items.into_iter().map(|c| c.encoder).collect());
        let selected = built.selected_index;
        let ui_set = ui.clone();
        let combo_el = screen_recorder_combo_element(
            &ui,
            OpenCombo::VideoEncoder,
            "sr-video-encoder",
            tr(m::TaskSettingsWindow_NativeRecorderVideoEncoder),
            labels,
            selected,
            is_enabled,
            |_, _| {},
            move |idx, _, cx| {
                if let Some(&encoder) = encoders.get(idx) {
                    t.update(cx, |task, defaults| {
                        update_capture(task, defaults, |c| {
                            c.screen_record_video_encoder = encoder;
                        });
                    });
                    clear_probe(&ui_set, cx);
                }
            },
            window,
            cx,
        );
        if let Some(err) = list_err {
            let p = Theme::get(cx).palette.clone();
            let msg = tr(m::TaskSettingsWindow_NativeRecorderEncoderListFailed).replace("{0}", &err);
            return div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(combo_el)
                .child(
                    div()
                        .pl(px(218.0))
                        .text_xs()
                        .text_color(hsla(p.status_error))
                        .child(sharex_ui::line_text::wrapping(msg)),
                )
                .into_any_element();
        }
        combo_el
    }))
    .search_text(
        std::iter::once(s(m::TaskSettingsWindow_NativeRecorderVideoEncoder))
            .chain(sharex_record::BUILTIN_ENCODERS.iter().map(|&encoder| video_encoder_label(encoder).into())),
    )
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn encoder_preset_row(t: Target, ui: &Entity<TaskSettingsUiState>) -> Row {
    let ui = ui.clone();
    Row::Custom(Rc::new(move |window, cx| {
        let is_enabled = enablement(t, cx).encoder_quality;
        let saved = t.capture(cx).screen_record_video_preset;
        let labels: Vec<SharedString> = FFmpegPreset::ALL
            .iter()
            .map(|&preset| SharedString::from(crate::ffmpeg_options_window::x264_preset_label(preset)))
            .collect();
        let selected = FFmpegPreset::ALL
            .iter()
            .position(|&p| p == saved)
            .unwrap_or(FFmpegPreset::veryfast.index());
        let ui_set = ui.clone();
        screen_recorder_combo_element(
            &ui,
            OpenCombo::EncoderPreset,
            "sr-encoder-preset",
            tr(m::TaskSettingsWindow_NativeRecorderEncoderPreset),
            labels,
            selected,
            is_enabled,
            |_, _| {},
            move |idx, _, cx| {
                if let Some(&preset) = FFmpegPreset::ALL.get(idx) {
                    t.update(cx, |task, defaults| {
                        update_capture(task, defaults, |c| {
                            c.screen_record_video_preset = preset;
                        });
                    });
                    clear_probe(&ui_set, cx);
                }
            },
            window,
            cx,
        )
    }))
    .search_text([s(m::TaskSettingsWindow_NativeRecorderEncoderPreset)])
    .visible_when(move |cx| t.capture(cx).screen_record_video_encoder.has_constant_quality())
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn test_encoder_row(t: Target, ui: &Entity<TaskSettingsUiState>) -> Row {
    let ui = ui.clone();
    Row::Custom(Rc::new(move |_, cx| {
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let pad = theme.density.settings_button_padding;
        let current_key = ProbeKey::from_capture(&t.capture(cx));
        let probe = ui.read(cx).screen_recorder.encoder_probe.clone();
        let is_running = matches!(probe, EncoderProbeState::Running(k) if k == current_key);
        let is_enabled = enablement(t, cx).test_encoder && !is_running;
        let ui_click = ui.clone();
        let btn = compact_button(
            "sr-test-encoder",
            tr(m::TaskSettingsWindow_NativeRecorderTestEncoder),
            is_enabled,
            &p,
            move |window, cx| start_encoder_probe(t, &ui_click, window, cx),
        )
        .h(px(theme.density.settings_control_min_height))
        .pl(px(pad.left))
        .pt(px(pad.top))
        .pr(px(pad.right))
        .pb(px(pad.bottom));

        let status = match probe {
            EncoderProbeState::Idle => None,
            EncoderProbeState::Running(k) if k == current_key => Some((
                tr(m::TaskSettingsWindow_NativeRecorderTestingEncoder).to_string(),
                p.text_secondary,
            )),
            EncoderProbeState::Passed { key, encoder_name } if key == current_key => Some((
                tr(m::TaskSettingsWindow_NativeRecorderEncoderTestPassed).replace("{0}", &encoder_name),
                p.status_success,
            )),
            EncoderProbeState::Failed { key, message } if key == current_key => Some((
                tr(m::TaskSettingsWindow_NativeRecorderEncoderTestFailed).replace("{0}", &message),
                p.status_error,
            )),
            EncoderProbeState::Running(_)
            | EncoderProbeState::Passed { .. }
            | EncoderProbeState::Failed { .. } => None,
        };

        div()
            .my(px(4.0))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(btn)
            .when_some(status, |el, (msg, color)| {
                el.child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .text_xs()
                        .text_color(hsla(color))
                        .child(sharex_ui::line_text::wrapping(msg)),
                )
            })
            .into_any_element()
    }))
    .search_text([s(m::TaskSettingsWindow_NativeRecorderTestEncoder)])
}

/// `BindDisabledTip(control, native, FFmpegRecorderOnly)`: why the FFmpeg recorder's controls are off while the
/// built-in recorder is on.
fn ffmpeg_only_tip(t: Target, cx: &App) -> Option<SharedString> {
    t.capture(cx).screen_record_use_native.then(|| tr(m::TaskSettingsWindow_FFmpegRecorderOnly).into())
}

impl Pages {
    /// `BuildScreenRecorderPage`: Native recorder, Camera, Recording, and Encoding and capture cards.
    pub(super) fn screen_recorder_page(&self, ui: &Entity<TaskSettingsUiState>) -> Page {
        let t = self.t;

        // 1. Native recorder card
        let mut native_rows = vec![
            capture_check(
                t,
                m::TaskSettingsWindow_NativeRecorderEnabled,
                |c| c.screen_record_use_native,
                |c, v| c.screen_record_use_native = v,
                |e| e.native_toggle,
            ),
            capture_check(
                t,
                m::TaskSettingsWindow_NativeRecorderSystemAudio,
                |c| c.screen_record_system_audio,
                |c, v| c.screen_record_system_audio = v,
                |e| e.native_controls,
            ),
            device_combo_row(t, ui, DeviceKind::SystemAudio, |e| e.system_audio_device),
            capture_check(
                t,
                m::TaskSettingsWindow_NativeRecorderMicrophone,
                |c| c.screen_record_microphone,
                |c, v| c.screen_record_microphone = v,
                |e| e.native_controls,
            ),
            device_combo_row(t, ui, DeviceKind::Microphone, |e| e.microphone_device),
        ];

        #[cfg(any(target_os = "linux", target_os = "windows"))]
        native_rows.extend([
            video_encoder_row(t, ui),
            capture_check(
                t,
                m::TaskSettingsWindow_NativeRecorderHardware,
                |c| c.screen_record_require_hardware_encoder,
                |c, v| c.screen_record_require_hardware_encoder = v,
                |e| e.hardware_requirement,
            )
            .visible_when(move |cx| t.capture(cx).screen_record_video_encoder.can_require_hardware()),
            capture_number_row(
                t,
                ui,
                m::TaskSettingsWindow_NativeRecorderBitrate,
                "sr-video-bitrate",
                |_| NumberSpec::int_step(100.0, 200000.0, 100.0).width(160.0),
                |c| c.screen_record_video_bitrate as f64,
                |c, v| c.screen_record_video_bitrate = v.trunc().clamp(100.0, 200000.0) as i32,
                |e| e.encoder_bitrate,
            )
            .visible_when(move |cx| !t.capture(cx).screen_record_video_encoder.has_constant_quality()),
            encoder_preset_row(t, ui),
            capture_number_row(
                t,
                ui,
                m::TaskSettingsWindow_NativeRecorderEncoderCRF,
                "sr-encoder-crf",
                |_| NumberSpec::int(0.0, 51.0).width(120.0),
                |c| c.screen_record_video_crf as f64,
                |c, v| c.screen_record_video_crf = v.trunc().clamp(0.0, 51.0) as i32,
                |e| e.encoder_quality,
            )
            .tooltip(tr(m::TaskSettingsWindow_NativeRecorderEncoderCRFHint))
            .visible_when(move |cx| t.capture(cx).screen_record_video_encoder.has_constant_quality()),
            Row::hint(tr(m::TaskSettingsWindow_NativeRecorderEncoderCRFHint))
                .visible_when(move |cx| t.capture(cx).screen_record_video_encoder.has_constant_quality()),
            test_encoder_row(t, ui),
        ]);

        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        native_rows.extend([
            capture_check(
                t,
                m::TaskSettingsWindow_NativeRecorderHardware,
                |c| c.screen_record_require_hardware_encoder,
                |c, v| c.screen_record_require_hardware_encoder = v,
                |e| e.native_controls,
            ),
            capture_number_row(
                t,
                ui,
                m::TaskSettingsWindow_NativeRecorderBitrate,
                "sr-video-bitrate",
                |_| NumberSpec::int_step(100.0, 200000.0, 100.0).width(160.0),
                |c| c.screen_record_video_bitrate as f64,
                |c, v| c.screen_record_video_bitrate = v.trunc().clamp(100.0, 200000.0) as i32,
                |e| e.native_controls,
            ),
        ]);

        native_rows.push(capture_check(
            t,
            m::TaskSettingsWindow_NativeRecorderHDRToneMapping,
            |c| c.screen_record_hdr_tone_mapping,
            |c, v| c.screen_record_hdr_tone_mapping = v,
            |e| e.native_controls,
        ));

        let mut native_search = vec![
            s(m::TaskSettingsWindow_NativeRecorderSystemAudioDevice),
            s(m::TaskSettingsWindow_NativeRecorderMicrophoneDevice),
            s(m::TaskSettingsWindow_NativeRecorderBitrate),
        ];
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        native_search.extend([
            s(m::TaskSettingsWindow_NativeRecorderVideoEncoder),
            s(m::TaskSettingsWindow_NativeRecorderEncoderPreset),
            s(m::TaskSettingsWindow_NativeRecorderEncoderCRF),
            s(m::TaskSettingsWindow_NativeRecorderTestEncoder),
        ]);

        let native_card = Card::new(s(m::TaskSettingsWindow_NativeRecorder), native_rows)
            .search_terms(native_search);

        // 2. Camera card
        let resolution_options: Vec<SharedString> = CAMERA_RESOLUTIONS
            .iter()
            .map(|&r| SharedString::from(camera_resolution_label(r)))
            .collect();
        let shape_options: Vec<SharedString> = CAMERA_SHAPES
            .iter()
            .map(|&s| SharedString::from(camera_shape_label(s)))
            .collect();
        let position_options: Vec<SharedString> = CAMERA_POSITIONS
            .iter()
            .map(|&p| SharedString::from(camera_position_label(p)))
            .collect();

        let camera_card = Card::new(
            s(m::TaskSettingsWindow_NativeRecorderCamera),
            vec![
                capture_check(
                    t,
                    m::TaskSettingsWindow_NativeRecorderCamera_Enabled,
                    |c| c.screen_record_camera,
                    |c, v| c.screen_record_camera = v,
                    |e| e.camera_toggle,
                ),
                device_combo_row(t, ui, DeviceKind::Camera, |e| e.camera_controls),
                Row::combo(
                    tr(m::TaskSettingsWindow_NativeRecorderCamera_Resolution),
                    resolution_options,
                    move |cx| {
                        let res = t.capture(cx).screen_record_camera_resolution;
                        CAMERA_RESOLUTIONS
                            .iter()
                            .position(|&r| r == res)
                            .unwrap_or(1)
                    },
                    move |idx, cx| {
                        if let Some(&res) = CAMERA_RESOLUTIONS.get(idx) {
                            t.update(cx, |task, defaults| {
                                update_capture(task, defaults, |c| {
                                    c.screen_record_camera_resolution = res;
                                });
                            });
                        }
                    },
                )
                .enabled_when(move |cx| enablement(t, cx).camera_controls),
                capture_number_row(
                    t,
                    ui,
                    m::TaskSettingsWindow_NativeRecorderCamera_FPS,
                    "sr-camera-fps",
                    |_| NumberSpec::int(1.0, 60.0),
                    |c| c.screen_record_camera_fps as f64,
                    |c, v| c.screen_record_camera_fps = v.trunc().clamp(1.0, 60.0) as i32,
                    |e| e.camera_controls,
                ),
                Row::combo(
                    tr(m::TaskSettingsWindow_NativeRecorderCamera_Shape),
                    shape_options,
                    move |cx| {
                        let shape = t.capture(cx).screen_record_camera_shape;
                        CAMERA_SHAPES.iter().position(|&s| s == shape).unwrap_or(0)
                    },
                    move |idx, cx| {
                        if let Some(&shape) = CAMERA_SHAPES.get(idx) {
                            t.update(cx, |task, defaults| {
                                update_capture(task, defaults, |c| {
                                    c.screen_record_camera_shape = shape;
                                });
                            });
                        }
                    },
                )
                .enabled_when(move |cx| enablement(t, cx).camera_controls),
                Row::combo(
                    tr(m::TaskSettingsWindow_Placement),
                    position_options,
                    move |cx| {
                        let pos = t.capture(cx).screen_record_camera_position;
                        CAMERA_POSITIONS
                            .iter()
                            .position(|&p| p == pos)
                            .unwrap_or(3)
                    },
                    move |idx, cx| {
                        if let Some(&pos) = CAMERA_POSITIONS.get(idx) {
                            t.update(cx, |task, defaults| {
                                update_capture(task, defaults, |c| {
                                    c.screen_record_camera_position = pos;
                                });
                            });
                        }
                    },
                )
                .enabled_when(move |cx| enablement(t, cx).camera_controls),
                capture_number_row(
                    t,
                    ui,
                    m::TaskSettingsWindow_NativeRecorderCamera_Width,
                    "sr-camera-width",
                    |_| NumberSpec::int(5.0, 50.0),
                    |c| c.screen_record_camera_width_percent as f64,
                    |c, v| c.screen_record_camera_width_percent = v.trunc().clamp(5.0, 50.0) as i32,
                    |e| e.camera_controls,
                ),
                capture_number_row(
                    t,
                    ui,
                    m::TaskSettingsWindow_NativeRecorderCamera_Margin,
                    "sr-camera-margin",
                    |_| NumberSpec::int(0.0, 1000.0),
                    |c| c.screen_record_camera_margin as f64,
                    |c, v| c.screen_record_camera_margin = v.trunc().clamp(0.0, 1000.0) as i32,
                    |e| e.camera_controls,
                ),
            ],
        )
        .search_terms(vec![
            s(m::TaskSettingsWindow_NativeRecorderCamera_Device),
            s(m::TaskSettingsWindow_NativeRecorderCamera_FPS),
            s(m::TaskSettingsWindow_NativeRecorderCamera_Width),
            s(m::TaskSettingsWindow_NativeRecorderCamera_Margin),
        ]);

        // 3. Recording card
        let highlighter_available =
            crate::menus::job_offered(sharex_core::enums::HotkeyType::MouseHighlighter);
        let recording_card_rows = recording_rows(highlighter_available)
            .into_iter()
            .map(|row| match row {
                RecordingRow::ShowBeforeRecording => capture_check(
                    t,
                    m::ScreenRecorderBar_ShowBeforeRecording,
                    |c| c.screen_record_show_bar,
                    |c, v| c.screen_record_show_bar = v,
                    |e| e.recording_controls,
                ),
                RecordingRow::ScreenRecordingFps => capture_number_row(
                    t,
                    ui,
                    m::TaskSettingsWindow_ScreenRecordingFPS,
                    "sr-fps",
                    |_| NumberSpec::int(1.0, 120.0),
                    |c| c.screen_record_fps as f64,
                    |c, v| c.screen_record_fps = v.trunc().clamp(1.0, 120.0) as i32,
                    |e| e.recording_controls,
                ),
                RecordingRow::GifFps => capture_number_row(
                    t,
                    ui,
                    m::TaskSettingsWindow_GIFFPS,
                    "sr-gif-fps",
                    |cx| NumberSpec::int(1.0, gif_fps_max(AppState::get(cx).config.dev_mode) as f64),
                    |c| c.gif_fps as f64,
                    |c, v| c.gif_fps = v.trunc().clamp(1.0, 60.0) as i32,
                    |e| e.recording_controls,
                ),
                RecordingRow::ShowCursor => capture_check(
                    t,
                    m::TaskSettingsWindow_ShowCursorInRecording,
                    |c| c.screen_record_show_cursor,
                    |c, v| c.screen_record_show_cursor = v,
                    |e| e.recording_controls,
                ),
                RecordingRow::HighlightMouse => capture_check(
                    t,
                    m::TaskSettingsWindow_HighlightMouseWhileRecording,
                    |c| c.screen_record_mouse_highlighter,
                    |c, v| c.screen_record_mouse_highlighter = v,
                    |e| e.recording_controls,
                ),
                RecordingRow::MouseHighlighterOptions => {
                    let ui_nav = ui.clone();
                    action_button_row(
                        "sr-mouse-highlighter-options",
                        m::TaskSettingsWindow_MouseHighlighterOptions,
                        move |cx| enablement(t, cx).recording_controls,
                        |_| None,
                        move |_, cx| {
                            if let Some(view) = ui_nav.read(cx).settings_view.clone() {
                                let _ = view.update(cx, |v, cx| v.select("tools-mouse-highlighter", cx));
                            }
                        },
                    )
                }
                RecordingRow::ShowTimer => capture_check(
                    t,
                    m::TaskSettingsWindow_ShowRecordingTimer,
                    |c| c.screen_record_show_timer,
                    |c, v| c.screen_record_show_timer = v,
                    |e| e.recording_controls,
                ),
                RecordingRow::ShowButtonLabels => capture_check(
                    t,
                    m::TaskSettingsWindow_ShowRecordingButtonLabels,
                    |c| c.screen_record_show_button_labels,
                    |c, v| c.screen_record_show_button_labels = v,
                    |e| e.recording_controls,
                ),
                RecordingRow::UseStartDelay => capture_check(
                    t,
                    m::TaskSettingsWindow_UseStartDelay,
                    |c| c.screen_record_start_delay_enabled,
                    |c, v| c.screen_record_start_delay_enabled = v,
                    |e| e.recording_controls,
                ),
                RecordingRow::StartDelaySeconds => capture_number_row(
                    t,
                    ui,
                    m::TaskSettingsWindow_StartDelaySeconds,
                    "sr-start-delay",
                    |_| NumberSpec::float(0.0, 3600.0, 0.1).single(),
                    |c| c.screen_record_start_delay as f64,
                    |c, v| c.screen_record_start_delay = clamp_float_seconds(v, 0.0, 3600.0),
                    |e| e.start_delay_seconds,
                ),
                RecordingRow::UseFixedDuration => capture_check(
                    t,
                    m::TaskSettingsWindow_UseFixedDuration,
                    |c| c.screen_record_fixed_duration,
                    |c, v| c.screen_record_fixed_duration = v,
                    |e| e.recording_controls,
                ),
                RecordingRow::DurationSeconds => capture_number_row(
                    t,
                    ui,
                    m::TaskSettingsWindow_DurationSeconds,
                    "sr-duration",
                    |_| NumberSpec::float(0.0, 86400.0, 0.1).single(),
                    |c| c.screen_record_duration as f64,
                    |c, v| c.screen_record_duration = clamp_float_seconds(v, 0.0, 86400.0),
                    |e| e.duration_seconds,
                ),
            })
            .collect();

        let recording_card = Card::new(s(m::TaskSettingsWindow_Recording), recording_card_rows)
            .search_terms(recording_card_search_terms(highlighter_available));

        // 4. Encoding and capture card
        let ffmpeg_options_btn = action_button_row(
            "sr-ffmpeg-options",
            m::TaskSettingsWindow_ScreenRecordingOptionsWithEllipsis,
            move |cx| enablement(t, cx).ffmpeg_options,
            move |cx| ffmpeg_only_tip(t, cx),
            move |window, cx| open_screen_recording_options(t, window, cx),
        );

        let encoding_card = Card::new(
            s(m::TaskSettingsWindow_EncodingAndCapture),
            vec![
                capture_check(
                    t,
                    m::TaskSettingsWindow_RecordLosslesslyFirstThenApplyEncodingOptions,
                    |c| c.screen_record_two_pass_encoding,
                    |c, v| c.screen_record_two_pass_encoding = v,
                    |e| e.two_pass_encoding,
                )
                .tooltip_when(tr(m::TaskSettingsWindow_FFmpegRecorderOnly), move |cx| ffmpeg_only_tip(t, cx).is_some()),
                capture_check(
                    t,
                    m::TaskSettingsWindow_AskForConfirmationWhenAborting,
                    |c| c.screen_record_ask_confirmation_on_abort,
                    |c, v| c.screen_record_ask_confirmation_on_abort = v,
                    |e| e.ask_confirmation_on_abort,
                ),
                ffmpeg_options_btn,
            ],
        )
        .search_terms(vec![s(
            m::TaskSettingsWindow_ScreenRecordingOptionsWithEllipsis,
        )]);

        Page {
            id: "capture-screen-recorder",
            level: 0,
            icon: i::VIDEO,
            title: s(m::TaskSettingsWindow_ScreenRecorder),
            cards: vec![native_card, camera_card, recording_card, encoding_card],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_core::HotkeyType;

    #[test]
    fn device_choices_sort_case_insensitively_with_default_first() {
        let devices = vec![
            ("id-2".into(), "zebra Mic".into()),
            ("id-1".into(), "Alpha Mic".into()),
            ("id-3".into(), "beta Mic".into()),
        ];
        let choices = build_device_choices(
            Ok(&devices),
            "id-3",
            "Default microphone",
            "Saved microphone (unavailable)",
            None,
        );
        assert_eq!(
            choices.items,
            vec![
                DeviceChoice { id: "".into(), label: "Default microphone".into() },
                DeviceChoice { id: "id-1".into(), label: "Alpha Mic".into() },
                DeviceChoice { id: "id-3".into(), label: "beta Mic".into() },
                DeviceChoice { id: "id-2".into(), label: "zebra Mic".into() },
            ]
        );
        assert_eq!(choices.selected_index, 2);
    }

    #[test]
    fn device_choices_use_empty_label_only_when_enumeration_succeeds_with_no_devices() {
        let empty = build_device_choices(
            Ok(&[]),
            "",
            "Default camera",
            "Saved camera (unavailable)",
            Some("No cameras found"),
        );
        assert_eq!(
            empty.items,
            vec![DeviceChoice { id: "".into(), label: "No cameras found".into() }]
        );
        assert_eq!(empty.selected_index, 0);

        // When enumeration errors, keep default_label rather than claiming "No cameras found".
        let failed = build_device_choices(
            Err("device backend unavailable"),
            "",
            "Default camera",
            "Saved camera (unavailable)",
            Some("No cameras found"),
        );
        assert_eq!(
            failed.items,
            vec![DeviceChoice { id: "".into(), label: "Default camera".into() }]
        );
        assert_eq!(failed.selected_index, 0);
    }

    #[test]
    fn device_choices_preserve_disconnected_saved_id() {
        let devices = vec![("cam-1".into(), "Integrated Webcam".into())];
        let choices = build_device_choices(
            Ok(&devices),
            "usb-cam-disconnected",
            "Default camera",
            "Saved camera (unavailable)",
            Some("No cameras found"),
        );
        assert_eq!(
            choices.items,
            vec![
                DeviceChoice { id: "".into(), label: "Default camera".into() },
                DeviceChoice { id: "cam-1".into(), label: "Integrated Webcam".into() },
                DeviceChoice {
                    id: "usb-cam-disconnected".into(),
                    label: "Saved camera (unavailable)".into()
                },
            ]
        );
        assert_eq!(choices.selected_index, 2);
        assert_eq!(choices.items[choices.selected_index].id, "usb-cam-disconnected");

        // Disconnected saved ID is also preserved when zero cameras are connected or enumeration fails.
        let none_connected = build_device_choices(
            Ok(&[]),
            "usb-cam-disconnected",
            "Default camera",
            "Saved camera (unavailable)",
            Some("No cameras found"),
        );
        assert_eq!(none_connected.items.len(), 2);
        assert_eq!(none_connected.items[0].label, "No cameras found");
        assert_eq!(none_connected.items[1].id, "usb-cam-disconnected");
        assert_eq!(none_connected.items[1].label, "Saved camera (unavailable)");
        assert_eq!(none_connected.selected_index, 1);

        let errored = build_device_choices(
            Err("enumeration failed"),
            "mic-disconnected",
            "Default microphone",
            "Saved microphone (unavailable)",
            None,
        );
        assert_eq!(errored.items.len(), 2);
        assert_eq!(errored.items[1].id, "mic-disconnected");
        assert_eq!(errored.selected_index, 1);
    }

    #[test]
    fn enablement_gates_native_ffmpeg_camera_audio_and_capture_override() {
        // Default capture settings: native=true, system_audio=true, mic=false, camera=false,
        // start_delay=false, fixed_duration=false.
        let mut capture = TaskSettingsCapture::default();
        let native_default = ScreenRecorderEnablement::from_settings(true, &capture);
        assert!(native_default.native_toggle);
        assert!(native_default.native_controls);
        assert!(native_default.system_audio_device);
        assert!(!native_default.microphone_device);
        assert!(native_default.camera_toggle);
        assert!(!native_default.camera_controls);
        assert!(native_default.recording_controls);
        assert!(!native_default.start_delay_seconds);
        assert!(!native_default.duration_seconds);
        assert!(!native_default.two_pass_encoding);
        assert!(native_default.ask_confirmation_on_abort);
        assert!(!native_default.ffmpeg_options);

        // Enabling mic, camera, start delay, and fixed duration unlocks their dependent controls.
        capture.screen_record_microphone = true;
        capture.screen_record_camera = true;
        capture.screen_record_start_delay_enabled = true;
        capture.screen_record_fixed_duration = true;
        let native_all_on = ScreenRecorderEnablement::from_settings(true, &capture);
        assert!(native_all_on.microphone_device);
        assert!(native_all_on.camera_controls);
        assert!(native_all_on.start_delay_seconds);
        assert!(native_all_on.duration_seconds);
        assert!(!native_all_on.two_pass_encoding);
        assert!(!native_all_on.ffmpeg_options);

        // Switching to FFmpeg mode (native=false) disables native & camera controls and unlocks two-pass & FFmpeg options.
        capture.screen_record_use_native = false;
        let ffmpeg_mode = ScreenRecorderEnablement::from_settings(true, &capture);
        assert!(ffmpeg_mode.native_toggle);
        assert!(!ffmpeg_mode.native_controls);
        assert!(!ffmpeg_mode.system_audio_device);
        assert!(!ffmpeg_mode.microphone_device);
        assert!(!ffmpeg_mode.camera_toggle);
        assert!(!ffmpeg_mode.camera_controls);
        assert!(ffmpeg_mode.recording_controls);
        assert!(ffmpeg_mode.start_delay_seconds);
        assert!(ffmpeg_mode.duration_seconds);
        assert!(ffmpeg_mode.two_pass_encoding);
        assert!(ffmpeg_mode.ask_confirmation_on_abort);
        assert!(ffmpeg_mode.ffmpeg_options);

        // With capture override off (hotkey inheriting defaults), every single control is disabled.
        let disabled = ScreenRecorderEnablement::from_settings(false, &capture);
        assert_eq!(
            disabled,
            ScreenRecorderEnablement {
                native_toggle: false,
                native_controls: false,
                system_audio_device: false,
                microphone_device: false,
                camera_toggle: false,
                camera_controls: false,
                recording_controls: false,
                start_delay_seconds: false,
                duration_seconds: false,
                two_pass_encoding: false,
                ask_confirmation_on_abort: false,
                ffmpeg_options: false,
                #[cfg(any(target_os = "linux", target_os = "windows", test))]
                video_encoder: false,
                #[cfg(any(target_os = "linux", target_os = "windows", test))]
                hardware_requirement: false,
                #[cfg(any(target_os = "linux", target_os = "windows", test))]
                encoder_bitrate: false,
                #[cfg(any(target_os = "linux", target_os = "windows", test))]
                encoder_quality: false,
                #[cfg(any(target_os = "linux", target_os = "windows", test))]
                test_encoder: false,
            }
        );
    }

    #[test]
    fn encoder_choices_mark_what_is_missing_and_preserve_the_saved_one() {
        use ScreenRecordVideoEncoder::{Automatic, FFmpegX264, FFmpegX265};
        let labels = |choices: &EncoderChoices| choices.items.iter().map(|c| c.label.clone()).collect::<Vec<_>>();
        let build = |offered: &[ScreenRecordVideoEncoder], usable: Option<&[ScreenRecordVideoEncoder]>, saved| {
            build_encoder_choices(offered, usable, saved, ScreenRecordVideoEncoder::name, "{0} (unavailable)")
        };
        let all = [Automatic, FFmpegX264, FFmpegX265];

        let both = build(&all, Some(&all), Automatic);
        assert_eq!(labels(&both), ["Automatic", "FFmpegX264", "FFmpegX265"]);
        assert_eq!(both.selected_index, 0);

        // A missing one keeps its place, whether it is the saved one or not.
        for saved in [Automatic, FFmpegX265] {
            let missing = build(&all, Some(&[Automatic, FFmpegX264]), saved);
            assert_eq!(labels(&missing), ["Automatic", "FFmpegX264", "FFmpegX265 (unavailable)"]);
            assert_eq!(missing.items[missing.selected_index].encoder, saved);
        }

        // Nothing is marked while it isn't known, as while loading or after a failure.
        let loading = build(&all, None, FFmpegX265);
        assert_eq!(labels(&loading), ["Automatic", "FFmpegX264", "FFmpegX265"]);
        assert_eq!(loading.selected_index, 2);

        // One saved on another system.
        let foreign = build(&[Automatic, FFmpegX264], None, FFmpegX265);
        assert_eq!(labels(&foreign), ["Automatic", "FFmpegX264", "FFmpegX265 (unavailable)"]);
        assert_eq!(foreign.selected_index, 2);
    }

    #[test]
    fn every_video_encoder_has_a_name_of_its_own() {
        let names: std::collections::HashSet<_> = ScreenRecordVideoEncoder::ALL.iter().map(|&e| video_encoder_label(e)).collect();
        assert_eq!(names.len(), ScreenRecordVideoEncoder::ALL.len());
        assert_eq!(video_encoder_label(ScreenRecordVideoEncoder::FFmpegX264), "FFmpeg: H.264 (x264, CPU)");
    }

    #[test]
    fn enablement_follows_what_the_encoder_is_set_with() {
        let mut capture = TaskSettingsCapture::default();
        let controls = |capture: &TaskSettingsCapture| {
            let e = ScreenRecorderEnablement::from_settings(true, capture);
            assert_eq!(e.video_encoder, capture.screen_record_use_native);
            assert_eq!(e.test_encoder, capture.screen_record_use_native);
            (e.hardware_requirement, e.encoder_bitrate, e.encoder_quality)
        };
        assert_eq!(controls(&capture), (true, true, false));

        for encoder in [ScreenRecordVideoEncoder::MediaFoundationH264, ScreenRecordVideoEncoder::MediaFoundationH265] {
            capture.screen_record_video_encoder = encoder;
            assert_eq!(controls(&capture), (true, true, false));
        }

        // Nothing but the graphics card can encode with it.
        capture.screen_record_video_encoder = ScreenRecordVideoEncoder::FFmpegNvencH264;
        assert_eq!(controls(&capture), (false, true, false));

        capture.screen_record_video_encoder = ScreenRecordVideoEncoder::FFmpegX264;
        assert_eq!(controls(&capture), (false, false, true));

        capture.screen_record_use_native = false;
        assert_eq!(controls(&capture), (false, false, false));
    }

    #[test]
    fn task_settings_capture_screen_recorder_edits_round_trip_and_respect_overrides() {
        let defaults = TaskSettings::default();
        let mut hotkey = TaskSettings::for_job(HotkeyType::ScreenRecorder);
        assert!(hotkey.capture_settings.is_none());

        hotkey.use_default_capture_settings = false;
        update_capture(&mut hotkey, &defaults, |c| {
            c.screen_record_use_native = false;
            c.screen_record_system_audio = false;
            c.screen_record_system_audio_device_id = "sys-out-1".into();
            c.screen_record_microphone = true;
            c.screen_record_microphone_device_id = "mic-usb-2".into();
            c.screen_record_require_hardware_encoder = false;
            c.screen_record_video_bitrate = 25_000;
            c.screen_record_hdr_tone_mapping = true;
            c.screen_record_camera = true;
            c.screen_record_camera_device_id = "cam-hd-3".into();
            c.screen_record_camera_resolution = CameraCaptureResolution::Size1920x1080;
            c.screen_record_camera_fps = 60;
            c.screen_record_camera_shape = CameraOverlayShape::Circle;
            c.screen_record_camera_position = CameraOverlayPosition::TopLeft;
            c.screen_record_camera_width_percent = 35;
            c.screen_record_camera_margin = 40;
            c.screen_record_show_bar = false;
            c.screen_record_fps = 120;
            c.gif_fps = 30;
            c.screen_record_show_cursor = false;
            c.screen_record_mouse_highlighter = true;
            c.screen_record_show_timer = false;
            c.screen_record_show_button_labels = true;
            c.screen_record_start_delay_enabled = true;
            c.screen_record_start_delay = clamp_float_seconds(2.5, 0.0, 3600.0);
            c.screen_record_fixed_duration = true;
            c.screen_record_duration = clamp_float_seconds(12.3, 0.0, 86400.0);
            c.screen_record_two_pass_encoding = true;
            c.screen_record_ask_confirmation_on_abort = true;
        });

        let json = serde_json::to_string(&hotkey).expect("serialize hotkey task settings");
        let round_tripped: TaskSettings =
            serde_json::from_str(&json).expect("deserialize hotkey task settings");
        let cap = round_tripped.resolved(&defaults).capture();

        assert!(!cap.screen_record_use_native);
        assert!(!cap.screen_record_system_audio);
        assert_eq!(cap.screen_record_system_audio_device_id, "sys-out-1");
        assert!(cap.screen_record_microphone);
        assert_eq!(cap.screen_record_microphone_device_id, "mic-usb-2");
        assert!(!cap.screen_record_require_hardware_encoder);
        assert_eq!(cap.screen_record_video_bitrate, 25_000);
        assert!(cap.screen_record_hdr_tone_mapping);
        assert!(cap.screen_record_camera);
        assert_eq!(cap.screen_record_camera_device_id, "cam-hd-3");
        assert_eq!(cap.screen_record_camera_resolution, CameraCaptureResolution::Size1920x1080);
        assert_eq!(cap.screen_record_camera_fps, 60);
        assert_eq!(cap.screen_record_camera_shape, CameraOverlayShape::Circle);
        assert_eq!(cap.screen_record_camera_position, CameraOverlayPosition::TopLeft);
        assert_eq!(cap.screen_record_camera_width_percent, 35);
        assert_eq!(cap.screen_record_camera_margin, 40);
        assert!(!cap.screen_record_show_bar);
        assert_eq!(cap.screen_record_fps, 120);
        assert_eq!(cap.gif_fps, 30);
        assert!(!cap.screen_record_show_cursor);
        assert!(cap.screen_record_mouse_highlighter);
        assert!(!cap.screen_record_show_timer);
        assert!(cap.screen_record_show_button_labels);
        assert!(cap.screen_record_start_delay_enabled);
        assert!((cap.screen_record_start_delay - 2.5).abs() < 1e-5);
        assert!(cap.screen_record_fixed_duration);
        assert!((cap.screen_record_duration - 12.3).abs() < 1e-5);
        assert!(cap.screen_record_two_pass_encoding);
        assert!(cap.screen_record_ask_confirmation_on_abort);

        // When UseDefaultCaptureSettings is turned back on, resolved() inherits defaults.
        let mut inherited = round_tripped;
        inherited.use_default_capture_settings = true;
        let resolved_default = inherited.resolved(&defaults).capture();
        assert!(resolved_default.screen_record_use_native);
        assert_eq!(resolved_default.screen_record_video_bitrate, 10_000);
        assert_eq!(resolved_default.screen_record_fps, 30);
        assert_eq!(resolved_default.gif_fps, 15);
    }

    #[test]
    fn gif_fps_cap_and_labels_match_legacy_spec() {
        assert_eq!(gif_fps_max(false), 30);
        assert_eq!(gif_fps_max(true), 60);

        assert_eq!(camera_resolution_label(CameraCaptureResolution::Size640x480), "640 × 480");
        assert_eq!(camera_resolution_label(CameraCaptureResolution::Size1280x720), "1280 × 720");
        assert_eq!(camera_resolution_label(CameraCaptureResolution::Size1920x1080), "1920 × 1080");

        assert!(!camera_shape_label(CameraOverlayShape::Rectangle).is_empty());
        assert!(!camera_shape_label(CameraOverlayShape::Circle).is_empty());
        assert_ne!(
            camera_shape_label(CameraOverlayShape::Rectangle),
            camera_shape_label(CameraOverlayShape::Circle)
        );

        for pos in CAMERA_POSITIONS {
            assert!(!camera_position_label(pos).is_empty());
        }

        assert_eq!(clamp_float_seconds(-5.0, 0.0, 3600.0), 0.0);
        assert_eq!(clamp_float_seconds(0.1 + 0.2, 0.0, 3600.0), 0.3);
        // A typed value keeps its digits (`(float)value`): 0.125 isn't stored as 0.13.
        assert_eq!(clamp_float_seconds(0.125, 0.0, 3600.0), 0.125);
        assert_eq!(clamp_float_seconds(99999.0, 0.0, 86400.0), 86400.0);

        assert_eq!(target_hotkey(Target::Default), None);
        let id = sharex_core::settings::HotkeySettings::default().id().unwrap();
        assert_eq!(target_hotkey(Target::Hotkey(id)), Some(id));
    }

    #[test]
    fn recording_card_hides_mouse_highlighter_when_backend_unavailable() {
        let with_highlighter = recording_rows(true);
        assert_eq!(
            with_highlighter,
            vec![
                RecordingRow::ShowBeforeRecording,
                RecordingRow::ScreenRecordingFps,
                RecordingRow::GifFps,
                RecordingRow::ShowCursor,
                RecordingRow::HighlightMouse,
                RecordingRow::MouseHighlighterOptions,
                RecordingRow::ShowTimer,
                RecordingRow::ShowButtonLabels,
                RecordingRow::UseStartDelay,
                RecordingRow::StartDelaySeconds,
                RecordingRow::UseFixedDuration,
                RecordingRow::DurationSeconds,
            ]
        );

        let without_highlighter = recording_rows(false);
        assert!(!without_highlighter.contains(&RecordingRow::HighlightMouse));
        assert!(!without_highlighter.contains(&RecordingRow::MouseHighlighterOptions));
        assert_eq!(without_highlighter.len(), with_highlighter.len() - 2);

        let mh_term = s(m::TaskSettingsWindow_MouseHighlighterOptions);
        assert!(recording_card_search_terms(true).contains(&mh_term));
        assert!(!recording_card_search_terms(false).contains(&mh_term));

        let expected = matches!(std::env::consts::OS, "windows" | "linux");
        assert_eq!(sharex_tools::mouse_highlighter::AVAILABLE, expected);
        assert_eq!(crate::menus::job_offered(HotkeyType::MouseHighlighter), expected);
    }
}
