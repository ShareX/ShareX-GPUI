//! Pre-recording floating setup toolbar (`ScreenRecorderBarWindow.axaml(.cs)` & `ScreenRecorderBarSettings.cs`).

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use sharex_ui::tooltip::TooltipExt as _;
use super::region_border::{BorderAccent, RegionOutlineWindow};
use crate::actions_toolbar::{self, Rect};
use crate::mouse_highlighter_settings::MouseHighlighterSettings;
use gpui::component::input::{InputEvent, InputState};
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, size, App, AppContext, Bounds, Context,
    Corners, Edges, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Pixels, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, WindowBackgroundAppearance,
    WindowBounds, WindowControlArea, WindowHandle, WindowKind, WindowOptions,
};
use sharex_core::enums::{CameraCaptureResolution, CameraOverlayPosition, CameraOverlayShape};
use sharex_core::settings::{
    MouseHighlighterOptions, TaskSettings, TaskSettingsCapture,
};
use sharex_icons::app as i;
use sharex_l10n::{main as m, tr};
use sharex_record::PixelRect;
use sharex_theme::{Palette, Rgba8};
use sharex_ui::controls::button_frame;
use sharex_ui::cursor::size_all;
use sharex_ui::flyout::{FlyoutEntry, Toggle};
use sharex_ui::form;
use sharex_ui::numeric::{Decimal, NumberBox};
use sharex_ui::scroll_bar::ScrollBarExt;
use sharex_ui::text_undo::SetText as _;
use sharex_ui::slider::Slider;
use sharex_ui::{accent_gradient, hsla, icon, Theme};
use std::cell::RefCell;
use std::rc::Rc;

/// Red record button palette matching `ScreenRecorderBarWindow.axaml`.
const RECORD_BG: Rgba8 = Rgba8::rgb(0xB8323F);
const RECORD_HOVER: Rgba8 = Rgba8::rgb(0xCA3E4B);
const RECORD_PRESSED: Rgba8 = Rgba8::rgb(0xA02935);

/// An unchecked (or disabled) toggle: the bar's style only restyles `:checked`, so these keep Fluent's own
/// `ToggleButtonBackground` and `ToggleButtonBackgroundDisabled` (`SystemControlBackgroundBaseLowBrush`, the base colour
/// at `0x33`) and `ToggleButtonBackgroundPointerOver` (`SystemBaseHighColor` at opacity 0.1), drawn over the bar. The
/// 1 px edge is the fill at half strength, as Avalonia's transparent border leaves it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct OffToggleColors {
    /// `ToggleButtonForeground`: `SystemControlForegroundBaseHighBrush`, the base colour itself.
    foreground: Rgba8,
    background: Rgba8,
    edge: Rgba8,
    hover: Rgba8,
    hover_edge: Rgba8,
}

impl OffToggleColors {
    fn new(p: &Palette) -> Self {
        let base = if p.is_dark() { Rgba8::WHITE } else { Rgba8::BLACK };
        let over = |alpha: f32| {
            let mix = |b: u8, t: u8| (b as f32 + (t as f32 - b as f32) * alpha).round() as u8;
            let bar = p.background_toolbar;
            Rgba8 { r: mix(bar.r, base.r), g: mix(bar.g, base.g), b: mix(bar.b, base.b), a: 255 }
        };
        Self { foreground: base, background: over(0.2), edge: over(0.1), hover: over(0.1), hover_edge: over(0.05) }
    }
}

/// `24x36` drag grip dimensions (`ScreenRecorderBarWindow.axaml.cs`).
const GRIP_WIDTH: f32 = 24.0;
const BUTTON_HEIGHT: f32 = 36.0;
const ARROW_MIN_WIDTH: f32 = 30.0;
const CLOSE_SIZE: f32 = 28.0;
const REGION_GAP_LOGICAL: f32 = 8.0;
/// What the bar's controls are made of, shared by the layout and by [`estimated_bar_width`].
const CONTROL_PAD_X: f32 = 10.0;
const CONTROL_GAP: f32 = 6.0;
const CONTROL_MARGIN: f32 = 3.0;
const CONTROL_MARGIN_Y: f32 = 2.0;
/// `ErrorMessage`: a plain `TextBlock` (13 px SemiBold, `Text.Secondary`) 6 px under the toolbar, at most 550 wide and
/// centred in the card when the card is wider. Its line is 18 px high, as Avalonia rounds the line up.
const ERROR_MAX_WIDTH: f32 = 550.0;
const ERROR_LINE: f32 = 18.0;
const ERROR_SPACING: f32 = 6.0;
const CONTROL_BORDER: f32 = 2.0;
const CONTROL_ICON: f32 = 16.0;
/// The card around the toolbar: 2 px of padding and a 1 px border on each side.
const CARD_FRAME: f32 = 6.0;
/// The size of a button's label, and of the On or Off text of a toggle.
const LABEL_SIZE: f32 = 13.0;
const STATE_SIZE: f32 = 11.0;
/// With no font to measure with, a character is this wide in ems: 8 px at 13 px, wider than any character of the
/// bundled Inter's English labels (Camera is 8.0 at most). A full-width character is 1 em.
const FALLBACK_CHAR_EM: f32 = 8.0 / 13.0;
/// `Math.Max(280, work.Width / scaling - 16)`: the bar keeps 8 px at each edge of the screen, and is at least 280.
const MIN_BAR_WIDTH: f32 = 280.0;
const SCREEN_INSET: f32 = 16.0;

/// Draft copy of settings edited in `ScreenRecorderBarWindow` (`ScreenRecorderBarSettings.cs`).
///
/// Setup edits are saved together when the bar closes, including when recording is cancelled.
#[derive(Clone, Debug, PartialEq)]
pub struct ScreenRecorderBarSettings {
    pub capture: TaskSettingsCapture,
    pub mouse_highlighter: MouseHighlighterOptions,
}

impl ScreenRecorderBarSettings {
    pub fn from_task_settings(settings: &TaskSettings) -> Self {
        Self {
            capture: settings.capture(),
            mouse_highlighter: settings.tools().mouse_highlighter_options,
        }
    }

    /// Commits the draft edits to both the active recording snapshot and the persisted task settings: the hotkey whose
    /// own capture or tools settings the recording uses, else the default task settings
    /// ([`AppState::capture_owner_mut`], [`AppState::tools_owner_mut`]).
    pub fn commit(&self, recording: &mut TaskSettings, state: &mut crate::state::AppState) {
        // The owners first: of a recording that does not know its hotkey, the owner is found by its settings.
        self.apply_capture(state.capture_owner_mut(recording).capture_settings.get_or_insert_with(Default::default));
        state.tools_owner_mut(recording).tools_settings.get_or_insert_with(Default::default).mouse_highlighter_options =
            self.mouse_highlighter.clone();

        self.apply_capture(recording.capture_settings.get_or_insert_with(Default::default));
        recording
            .tools_settings
            .get_or_insert_with(Default::default)
            .mouse_highlighter_options = self.mouse_highlighter.clone();
    }

    fn apply_capture(&self, target: &mut TaskSettingsCapture) {
        let c = &self.capture;
        target.screen_record_show_bar = c.screen_record_show_bar;
        target.screen_record_system_audio = c.screen_record_system_audio;
        target.screen_record_system_audio_device_id = c.screen_record_system_audio_device_id.clone();
        target.screen_record_system_audio_gain = c.screen_record_system_audio_gain;
        target.screen_record_microphone = c.screen_record_microphone;
        target.screen_record_microphone_device_id = c.screen_record_microphone_device_id.clone();
        target.screen_record_microphone_gain = c.screen_record_microphone_gain;
        target.screen_record_camera = c.screen_record_camera;
        target.screen_record_camera_device_id = c.screen_record_camera_device_id.clone();
        target.screen_record_camera_resolution = c.screen_record_camera_resolution;
        target.screen_record_camera_fps = c.screen_record_camera_fps;
        target.screen_record_camera_position = c.screen_record_camera_position;
        target.screen_record_camera_shape = c.screen_record_camera_shape;
        target.screen_record_camera_width_percent = c.screen_record_camera_width_percent;
        target.screen_record_camera_margin = c.screen_record_camera_margin;
        target.screen_record_require_hardware_encoder = c.screen_record_require_hardware_encoder;
        target.screen_record_video_bitrate = c.screen_record_video_bitrate;
        target.screen_record_fps = c.screen_record_fps;
        target.gif_fps = c.gif_fps;
        target.screen_record_show_cursor = c.screen_record_show_cursor;
        target.screen_record_mouse_highlighter = c.screen_record_mouse_highlighter;
        target.screen_record_show_timer = c.screen_record_show_timer;
        target.screen_record_show_button_labels = c.screen_record_show_button_labels;
        target.screen_record_start_delay_enabled = c.screen_record_start_delay_enabled;
        target.screen_record_start_delay = c.screen_record_start_delay;
        target.screen_record_fixed_duration = c.screen_record_fixed_duration;
        target.screen_record_duration = c.screen_record_duration;
    }
}

/// Device choice item in a source popover (`DeviceChoice`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceChoice {
    pub id: String,
    pub name: String,
}

/// Which capture source a split button controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    SystemAudio,
    Microphone,
    Camera,
}

impl SourceKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::SystemAudio => tr(m::ScreenRecorderBar_SystemAudio),
            Self::Microphone => tr(m::ScreenRecorderBar_Microphone),
            Self::Camera => tr(m::ScreenRecorderBar_Camera),
        }
    }

    pub const fn icon(self) -> &'static str {
        match self {
            Self::SystemAudio => i::VOLUME,
            Self::Microphone => i::MICROPHONE,
            Self::Camera => i::WEBCAM,
        }
    }

    pub const fn off_icon(self) -> &'static str {
        off_icon(self.icon())
    }

    pub fn default_label(self) -> &'static str {
        match self {
            Self::SystemAudio => tr(m::TaskSettingsWindow_NativeRecorderDefaultSystemAudioDevice),
            Self::Microphone => tr(m::TaskSettingsWindow_NativeRecorderDefaultMicrophone),
            Self::Camera => tr(m::TaskSettingsWindow_NativeRecorderCamera_DefaultDevice),
        }
    }

    pub fn unavailable_label(self) -> &'static str {
        match self {
            Self::SystemAudio => {
                tr(m::TaskSettingsWindow_NativeRecorderUnavailableSystemAudioDevice)
            }
            Self::Microphone => tr(m::TaskSettingsWindow_NativeRecorderUnavailableMicrophone),
            Self::Camera => tr(m::TaskSettingsWindow_NativeRecorderCamera_UnavailableDevice),
        }
    }
}

/// State of a selectable capture source (`Source` in `ScreenRecorderBarWindow.axaml.cs`).
#[derive(Clone, Debug)]
pub struct SourceState {
    pub kind: SourceKind,
    pub devices: Vec<DeviceChoice>,
    pub resolved_default: Option<String>,
    pub available: bool,
}

impl SourceState {
    pub fn new(kind: SourceKind) -> Self {
        Self {
            kind,
            devices: Vec::new(),
            resolved_default: None,
            available: false,
        }
    }

    pub fn is_enabled(&self, capture: &TaskSettingsCapture) -> bool {
        match self.kind {
            SourceKind::SystemAudio => capture.screen_record_system_audio,
            SourceKind::Microphone => capture.screen_record_microphone,
            SourceKind::Camera => capture.screen_record_camera,
        }
    }

    pub fn set_enabled(&self, capture: &mut TaskSettingsCapture, value: bool) {
        match self.kind {
            SourceKind::SystemAudio => capture.screen_record_system_audio = value,
            SourceKind::Microphone => capture.screen_record_microphone = value,
            SourceKind::Camera => capture.screen_record_camera = value,
        }
    }

    pub fn selected_id<'a>(&self, capture: &'a TaskSettingsCapture) -> &'a str {
        match self.kind {
            SourceKind::SystemAudio => &capture.screen_record_system_audio_device_id,
            SourceKind::Microphone => &capture.screen_record_microphone_device_id,
            SourceKind::Camera => &capture.screen_record_camera_device_id,
        }
    }

    pub fn set_selected_id(&self, capture: &mut TaskSettingsCapture, id: String) {
        match self.kind {
            SourceKind::SystemAudio => capture.screen_record_system_audio_device_id = id,
            SourceKind::Microphone => capture.screen_record_microphone_device_id = id,
            SourceKind::Camera => capture.screen_record_camera_device_id = id,
        }
    }

    /// Refreshes device availability using injected device and default lists (pure, unit-testable).
    pub fn refresh_from(
        &mut self,
        selected_id: &str,
        mut devices: Vec<DeviceChoice>,
        resolved_default: Option<String>,
    ) {
        devices.sort_by_key(|a| a.name.to_lowercase());
        self.resolved_default =
            resolved_default.or_else(|| devices.first().map(|d| d.name.clone()));
        self.devices = devices;
        self.available = if selected_id.is_empty() {
            self.resolved_default.is_some()
        } else {
            self.devices.iter().any(|d| d.id == selected_id)
        };
    }

    /// Refreshes this source from the OS enumeration functions in `sharex-record`.
    pub fn refresh(&mut self, capture: &TaskSettingsCapture) {
        let selected = self.selected_id(capture).to_string();
        match self.kind {
            SourceKind::SystemAudio => {
                let devices = sharex_record::list_system_audio_devices()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|d| DeviceChoice { id: d.id, name: d.name })
                    .collect();
                let default_name = sharex_record::default_system_audio_device()
                    .ok()
                    .flatten()
                    .map(|d| d.name);
                self.refresh_from(&selected, devices, default_name);
            }
            SourceKind::Microphone => {
                let devices = sharex_record::list_microphones()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|d| DeviceChoice { id: d.id, name: d.name })
                    .collect();
                let default_name = sharex_record::default_microphone()
                    .ok()
                    .flatten()
                    .map(|d| d.name);
                self.refresh_from(&selected, devices, default_name);
            }
            SourceKind::Camera => {
                let devices = sharex_record::list_cameras()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|d| DeviceChoice { id: d.id, name: d.name })
                    .collect();
                self.refresh_from(&selected, devices, None);
            }
        }
    }

    /// Builds the combo choices list: default `""` first, sorted devices, and an unavailable entry
    /// if a saved device ID is currently disconnected.
    pub fn choices(&self, selected_id: &str) -> Vec<DeviceChoice> {
        let default_name = match &self.resolved_default {
            None if self.kind == SourceKind::Camera => {
                tr(m::TaskSettingsWindow_NativeRecorderCamera_NoDevices).to_string()
            }
            None => format!("{} ({})", self.kind.default_label(), self.kind.unavailable_label()),
            Some(name) => format!("{} ({name})", self.kind.default_label()),
        };
        let mut list = Vec::with_capacity(self.devices.len() + 2);
        list.push(DeviceChoice { id: String::new(), name: default_name });
        list.extend(self.devices.iter().cloned());
        if !selected_id.is_empty() && !list.iter().any(|d| d.id == selected_id) {
            list.push(DeviceChoice {
                id: selected_id.to_string(),
                name: self.kind.unavailable_label().to_string(),
            });
        }
        list
    }

    /// The device combo box's selection: the choice with `selected_id` ([`Self::choices`] always has one).
    pub fn selected_name(&self, selected_id: &str) -> String {
        self.choices(selected_id)
            .into_iter()
            .find(|c| c.id == selected_id)
            .map_or_else(|| self.kind.unavailable_label().to_string(), |c| c.name)
    }

    pub fn tooltip_detail(&self, selected_id: &str) -> String {
        if selected_id.is_empty() {
            self.resolved_default
                .clone()
                .unwrap_or_else(|| self.kind.unavailable_label().to_string())
        } else {
            self.devices
                .iter()
                .find(|d| d.id == selected_id)
                .map(|d| d.name.clone())
                .unwrap_or_else(|| self.kind.unavailable_label().to_string())
        }
    }
}

/// Returns the first error message if any enabled source is unavailable (`ValidateSources`).
pub fn validate_sources(
    sources: &[SourceState],
    capture: &TaskSettingsCapture,
) -> Option<&'static str> {
    sources
        .iter()
        .find(|s| s.is_enabled(capture) && !s.available)
        .map(|s| s.kind.unavailable_label())
}

/// Muted/crossed-out icon variant when a toggle is off (`OffIcon` in `ScreenRecorderBarWindow.axaml.cs`).
pub const fn off_icon(icon_key: &'static str) -> &'static str {
    match icon_key.as_bytes() {
        b"app/volume" => i::MUTE,
        b"app/microphone" => i::MICROPHONE_OFF,
        b"app/webcam" => i::WEBCAM_OFF,
        b"app/timer" => i::TIMER_OFF,
        _ => icon_key,
    }
}

/// Localized label for a start delay duration (`StartDelayLabel`).
pub fn start_delay_label(delay: f32) -> String {
    if (delay - 1.0).abs() < 0.001 {
        tr(m::ScreenRecorderBar_StartDelay_1Second).to_string()
    } else if (delay - 2.0).abs() < 0.001 {
        tr(m::ScreenRecorderBar_StartDelay_2Seconds).to_string()
    } else if (delay - 3.0).abs() < 0.001 {
        tr(m::ScreenRecorderBar_StartDelay_3Seconds).to_string()
    } else if (delay - 4.0).abs() < 0.001 {
        tr(m::ScreenRecorderBar_StartDelay_4Seconds).to_string()
    } else if (delay - 5.0).abs() < 0.001 {
        tr(m::ScreenRecorderBar_StartDelay_5Seconds).to_string()
    } else {
        let trimmed = sharex_core::locale::decimal_up_to(f64::from(delay), 2);
        format!("{trimmed} {}", tr(m::AutoCaptureWindow_Seconds))
    }
}

/// Positions the setup bar centered above `region` (or just inside the top edge when above would
/// leave `work`), then clamps to `work` (`PositionNearRegion` & `ClampToScreen`).
pub fn position_near_region(
    region: PixelRect,
    bar_logical_size: (f32, f32),
    work: Rect,
    scale: f32,
) -> (i32, i32) {
    let scale = scale.max(0.5);
    let width = (bar_logical_size.0 * scale).ceil() as i32;
    let height = (bar_logical_size.1 * scale).ceil() as i32;
    let gap = (REGION_GAP_LOGICAL * scale).ceil() as i32;

    let mut top = region.y - height - gap;
    if top < work.y {
        top = region.y.max(work.y) + gap;
    }
    let mut left = region.x.max(work.x);
    let mut right = region.right().min(work.x + work.width);
    if right <= left {
        left = work.x;
        right = work.x + work.width;
    }
    let x = left + (right - left - width) / 2;
    clamp_to_work_area((x, top), bar_logical_size, work, scale)
}

/// Clamps a bar window's top-left pixel origin to `work` (`ClampToScreen`).
pub fn clamp_to_work_area(
    origin: (i32, i32),
    bar_logical_size: (f32, f32),
    work: Rect,
    scale: f32,
) -> (i32, i32) {
    let scale = scale.max(0.5);
    let width = (bar_logical_size.0 * scale).ceil() as i32;
    let height = (bar_logical_size.1 * scale).ceil() as i32;
    let max_x = work.x.max(work.x + work.width - width);
    let max_y = work.y.max(work.y + work.height - height);
    (origin.0.clamp(work.x, max_x), origin.1.clamp(work.y, max_y))
}

/// Pure layout rectangles for `CameraLayoutPreview` (matching `CameraLayoutPreview.cs`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraPreviewLayout {
    pub screen: (f32, f32, f32, f32),
    pub camera: (f32, f32, f32, f32),
    pub is_circle: bool,
}

impl CameraPreviewLayout {
    pub fn compute(
        capture: &TaskSettingsCapture,
        region: PixelRect,
        container: (f32, f32),
    ) -> Option<Self> {
        if region.width == 0 || region.height == 0 || container.0 <= 0.0 || container.1 <= 0.0 {
            return None;
        }
        let target_w = region.width as f64;
        let target_h = region.height as f64;
        let scale = (container.0 as f64 / target_w).min(container.1 as f64 / target_h);
        let sw = target_w * scale;
        let sh = target_h * scale;
        let sx = (container.0 as f64 - sw) / 2.0;
        let sy = (container.1 as f64 - sh) / 2.0;

        let aspect = match capture.screen_record_camera_resolution {
            CameraCaptureResolution::Size640x480 => 4.0 / 3.0,
            CameraCaptureResolution::Size1280x720 | CameraCaptureResolution::Size1920x1080 => {
                16.0 / 9.0
            }
        };
        let min_dim = region.width.min(region.height) as i32;
        let max_margin = (min_dim / 2 - 1).max(0);
        let margin_px = capture.screen_record_camera_margin.clamp(0, max_margin);
        let avail_w = (region.width as i32 - margin_px * 2).max(2);
        let avail_h = (region.height as i32 - margin_px * 2).max(2);
        let mut width_px =
            ((region.width as i32 * capture.screen_record_camera_width_percent) / 100)
                .clamp(2, avail_w);
        let circle = capture.screen_record_camera_shape == CameraOverlayShape::Circle;
        let mut height_px = if circle {
            width_px
        } else {
            ((width_px as f64 / aspect) as i32).max(2)
        };
        if height_px > avail_h {
            height_px = avail_h;
            width_px = if circle {
                height_px
            } else {
                ((height_px as f64 * aspect) as i32).clamp(2, avail_w)
            };
        }

        let cw = width_px as f64 * scale;
        let ch = height_px as f64 * scale;
        let cm = margin_px as f64 * scale;
        let left = matches!(
            capture.screen_record_camera_position,
            CameraOverlayPosition::TopLeft | CameraOverlayPosition::BottomLeft
        );
        let top = matches!(
            capture.screen_record_camera_position,
            CameraOverlayPosition::TopLeft | CameraOverlayPosition::TopRight
        );
        let cx = if left { sx + cm } else { sx + sw - cm - cw };
        let cy = if top { sy + cm } else { sy + sh - cm - ch };

        Some(Self {
            screen: (sx as f32, sy as f32, sw as f32, sh as f32),
            camera: (cx as f32, cy as f32, cw as f32, ch as f32),
            is_circle: circle,
        })
    }
}

/// Controls shown in the setup bar's central input strip (`ScreenRecorderBarWindow`).
///
/// `Highlighter` is included only on platforms that have a mouse highlighter backend
/// (`sharex_tools::mouse_highlighter::AVAILABLE`: Windows and Linux, D147/D164, #1535).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupBarInput {
    Source(usize),
    Cursor,
    Highlighter,
}

pub fn setup_bar_inputs(source_count: usize, highlighter_available: bool) -> Vec<SetupBarInput> {
    let mut items: Vec<SetupBarInput> = (0..source_count).map(SetupBarInput::Source).collect();
    items.push(SetupBarInput::Cursor);
    if highlighter_available {
        items.push(SetupBarInput::Highlighter);
    }
    items
}

/// Which inline popover panel is currently expanded below the setup bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivePanel {
    SystemAudio,
    Microphone,
    Camera,
    Highlighter,
    Options,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CameraTab {
    Overlay,
    Capture,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OptionsTab {
    Recording,
    Bar,
}

/// Steps a number box up (`true`) or down.
type StepNumber = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// A number box of the Options or Camera panel (`Number(...)`: a plain `NumericUpDown`, 150 wide, showing
/// `Value.ToString()`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OptionNumber {
    GifFps,
    Fps,
    Bitrate,
    Duration,
    CameraWidth,
    CameraMargin,
    CameraFps,
}

impl OptionNumber {
    /// (minimum, maximum, increment), as `BuildOptionsPanel` and `BuildCameraPanel` give them; GIF FPS goes to 60 in
    /// dev mode.
    fn range(self, dev_mode: bool) -> (f64, f64, f64) {
        match self {
            OptionNumber::GifFps => (1.0, if dev_mode { 60.0 } else { 30.0 }, 1.0),
            OptionNumber::Fps => (1.0, 120.0, 1.0),
            OptionNumber::Bitrate => (100.0, 200_000.0, 100.0),
            OptionNumber::Duration => (0.1, 86_400.0, 0.1),
            OptionNumber::CameraWidth => (5.0, 50.0, 1.0),
            OptionNumber::CameraMargin => (0.0, 1000.0, 1.0),
            OptionNumber::CameraFps => (1.0, 60.0, 1.0),
        }
    }

    fn label(self) -> &'static str {
        match self {
            OptionNumber::GifFps => tr(m::TaskSettingsWindow_GIFFPS),
            OptionNumber::Fps => tr(m::TaskSettingsWindow_ScreenRecordingFPS),
            OptionNumber::Bitrate => tr(m::TaskSettingsWindow_NativeRecorderBitrate),
            OptionNumber::Duration => tr(m::TaskSettingsWindow_DurationSeconds),
            OptionNumber::CameraWidth => tr(m::TaskSettingsWindow_NativeRecorderCamera_Width),
            OptionNumber::CameraMargin => tr(m::TaskSettingsWindow_NativeRecorderCamera_Margin),
            OptionNumber::CameraFps => tr(m::TaskSettingsWindow_NativeRecorderCamera_FPS),
        }
    }

    fn key(self) -> &'static str {
        match self {
            OptionNumber::GifFps => "sr-bar-gif-fps",
            OptionNumber::Fps => "sr-bar-rec-fps",
            OptionNumber::Bitrate => "sr-bar-rec-bitrate",
            OptionNumber::Duration => "sr-bar-dur-secs",
            OptionNumber::CameraWidth => "sr-bar-cam-width",
            OptionNumber::CameraMargin => "sr-bar-cam-margin",
            OptionNumber::CameraFps => "sr-bar-cam-fps",
        }
    }

    fn get(self, c: &TaskSettingsCapture) -> f64 {
        match self {
            OptionNumber::GifFps => f64::from(c.gif_fps),
            OptionNumber::Fps => f64::from(c.screen_record_fps),
            OptionNumber::Bitrate => f64::from(c.screen_record_video_bitrate),
            OptionNumber::Duration => f64::from(c.screen_record_duration),
            OptionNumber::CameraWidth => f64::from(c.screen_record_camera_width_percent),
            OptionNumber::CameraMargin => f64::from(c.screen_record_camera_margin),
            OptionNumber::CameraFps => f64::from(c.screen_record_camera_fps),
        }
    }

    /// `Capture.GIFFPS = (int)value` and the like: the `int` settings drop the fraction, the duration is a `float`.
    fn set(self, c: &mut TaskSettingsCapture, v: f64) {
        match self {
            OptionNumber::GifFps => c.gif_fps = v.trunc() as i32,
            OptionNumber::Fps => c.screen_record_fps = v.trunc() as i32,
            OptionNumber::Bitrate => c.screen_record_video_bitrate = v.trunc() as i32,
            OptionNumber::Duration => c.screen_record_duration = v as f32,
            OptionNumber::CameraWidth => c.screen_record_camera_width_percent = v.trunc() as i32,
            OptionNumber::CameraMargin => c.screen_record_camera_margin = v.trunc() as i32,
            OptionNumber::CameraFps => c.screen_record_camera_fps = v.trunc() as i32,
        }
    }

    /// The boxes made when `panel` opens: the Options panel's for the recorder (both tabs' boxes live while it is
    /// open), and the Camera panel's Width and Margin (Overlay) and FPS (Capture).
    fn for_panel(panel: ActivePanel, gif: bool, native: bool) -> Vec<OptionNumber> {
        match panel {
            ActivePanel::Options => OptionNumber::rows(gif, native).iter().copied().chain([OptionNumber::Duration]).collect(),
            ActivePanel::Camera => vec![OptionNumber::CameraWidth, OptionNumber::CameraMargin, OptionNumber::CameraFps],
            _ => Vec::new(),
        }
    }

    /// The number rows above Use fixed duration: GIF FPS for a GIF, otherwise the FPS and, for the native recorder,
    /// the bitrate. Duration follows the check box.
    fn rows(gif: bool, native: bool) -> &'static [OptionNumber] {
        match (gif, native) {
            (true, _) => &[OptionNumber::GifFps],
            (false, true) => &[OptionNumber::Fps, OptionNumber::Bitrate],
            (false, false) => &[OptionNumber::Fps],
        }
    }

    /// The box over `c`'s value: `NumericUpDown { Value = Math.Clamp(value, min, max) }`, the duration taken as
    /// `(decimal)float`, so 3 shows as `3`. A value outside the range shows the end it is clamped to (exactly 0.1 for
    /// the duration, `0.1m`), and the box knows the setting still holds the raw value, so it doesn't take that back as a
    /// change made elsewhere.
    fn number_box(self, c: &TaskSettingsCapture, dev_mode: bool) -> NumberBox {
        let (min, max, _) = self.range(dev_mode);
        let raw = self.get(c);
        let mut b = if (min..=max).contains(&raw) {
            let b = NumberBox::new(raw, min, max);
            if self == OptionNumber::Duration { b.single() } else { b }
        } else {
            NumberBox::new(raw.clamp(min, max), min, max)
        };
        b.stored_here(raw);
        b
    }
}

/// `TabItem`'s Fluent header with `FontSize = 14`: 48 high (`TabItemMinHeight`), 12 px either side of its text
/// (`TabItemHeaderMargin`), and under the selected one's text a 2 px accent line 2 px above its bottom.
const TAB_HEIGHT: f32 = 48.0;
const TAB_PAD_X: f32 = 12.0;
const TAB_TEXT_SIZE: f32 = 14.0;
/// The tab strip with the 2 px below its items, then `Margin="0,8"` round each tab's content and the
/// `TabControl`'s `Padding` (`TabItemMargin`, 12 left and right).
const TAB_STRIP_HEIGHT: f32 = 50.0;
const TAB_CONTENT_MARGIN_Y: f32 = 8.0;
const TAB_CONTENT_PAD_X: f32 = 12.0;
/// `Row` and `Check` in the Options panel: a 150 wide, 40 high `NumericUpDown` 12 px right of its label, a 32 high
/// `CheckBox`, 10 px between them.
const OPTION_NUMBER_WIDTH: f32 = 150.0;
const OPTION_NUMBER_HEIGHT: f32 = 40.0;
const OPTION_CHECK_HEIGHT: f32 = 32.0;
const OPTION_ROW_GAP: f32 = 10.0;
const OPTION_LABEL_GAP: f32 = 12.0;
/// What a panel adds round its content below the toolbar: the 6 px spacing, its 1 px border and 12 px padding, the
/// 28 px title row and 8 px under it.
const PANEL_CHROME: f32 = ERROR_SPACING + 2.0 + 24.0 + CLOSE_SIZE + 8.0;
/// The Options panel round a tab's rows: [`PANEL_CHROME`], the tab strip, and the content's margins.
const OPTIONS_PANEL_CHROME: f32 = PANEL_CHROME + TAB_STRIP_HEIGHT + 2.0 * TAB_CONTENT_MARGIN_Y;
/// `BuildSourcePanel`: the device `ComboBox` (ShareX's `MinHeight` 40, at least 260 wide, stretched) and, 6 px right of
/// it, the refresh `ActionButton` (36 high, `Padding="10,6"`, `Margin="3,2"`, a 16 px icon), then 10 px to the rest.
const DEVICE_COMBO_HEIGHT: f32 = 40.0;
const DEVICE_COMBO_MIN_WIDTH: f32 = 260.0;
const DEVICE_ROW_GAP: f32 = 6.0;
const REFRESH_WIDTH: f32 = 2.0 * CONTROL_PAD_X + CONTROL_ICON + CONTROL_BORDER;
const SOURCE_PANEL_GAP: f32 = 10.0;
/// `BuildCameraPanel`: each tab's `StackPanel` has `Spacing="10"` and `Margin="0,10"`; the layout preview is 140 high,
/// under a 12 px `Hint`. The `Choice` combo boxes are at least 150 wide and 40 high (ShareX's `MinHeight`).
const CAMERA_CONTENT_MARGIN_Y: f32 = 10.0;
const CAMERA_PREVIEW_HEIGHT: f32 = 140.0;
const HINT_SIZE: f32 = 12.0;
const CHOICE_MIN_WIDTH: f32 = 150.0;
const CHOICE_HEIGHT: f32 = 40.0;
/// `VolumeControl`: a `Row` (its label's `Margin="0,3"`) 4 px over a Fluent `Slider`, 50 high with a 2 px track.
const VOLUME_LABEL_MARGIN_Y: f32 = 3.0;
const VOLUME_GAP: f32 = 4.0;
const VOLUME_SLIDER_HEIGHT: f32 = 50.0;
/// The bar's height with nothing open: the 40 px toolbar row in the card's 2 px padding and 1 px border.
const BAR_BASE_HEIGHT: f32 = 46.0;
/// The panel's width round its rows: the card's and the panel's border and padding, and the tab content's padding.
const OPTIONS_PANEL_FRAME_X: f32 = CARD_FRAME + 2.0 * (1.0 + 12.0) + 2.0 * TAB_CONTENT_PAD_X;

/// The height of the bar with its Options panel open (`SizeToContent`): the rows of `tab` (`gif` and `native` decide
/// which number rows Recording has) under the toolbar, and the error line when there is one.
fn options_bar_height(tab: OptionsTab, gif: bool, native: bool, has_error: bool) -> f32 {
    let rows = match tab {
        OptionsTab::Recording => {
            let numbers = OptionNumber::rows(gif, native).len() as f32 + 1.0;
            numbers * OPTION_NUMBER_HEIGHT + OPTION_CHECK_HEIGHT + numbers * OPTION_ROW_GAP
        }
        OptionsTab::Bar => 3.0 * OPTION_CHECK_HEIGHT + 2.0 * OPTION_ROW_GAP,
    };
    let error = if has_error { ERROR_SPACING + ERROR_LINE } else { 0.0 };
    BAR_BASE_HEIGHT + error + OPTIONS_PANEL_CHROME + rows
}

/// The rounded line heights of the panels' `TextBlock`s: a 13 px label's and a 12 px `Hint`'s
/// ([`sharex_ui::size_to_content::text_block_line`]; 18 and 16 in Segoe UI at 100%).
#[derive(Clone, Copy, Debug, PartialEq)]
struct PanelLines {
    label: f32,
    hint: f32,
}

impl PanelLines {
    fn new(cx: &App) -> Self {
        let lh = Theme::get(cx).line_height;
        Self {
            label: sharex_ui::size_to_content::text_block_line(LABEL_SIZE, lh),
            hint: sharex_ui::size_to_content::text_block_line(HINT_SIZE, lh),
        }
    }
}

/// The height of a source panel's content (`BuildSourcePanel`, the `ScrollViewer`'s content): the device row, then
/// the volume row and slider for an audio device, or the camera's selected tab.
fn source_panel_content_height(kind: SourceKind, camera_tab: CameraTab, lines: PanelLines) -> f32 {
    let rest = match kind {
        SourceKind::SystemAudio | SourceKind::Microphone => {
            lines.label + 2.0 * VOLUME_LABEL_MARGIN_Y + VOLUME_GAP + VOLUME_SLIDER_HEIGHT
        }
        SourceKind::Camera => {
            let rows = match camera_tab {
                // The hint, the preview, Shape, Placement, Width and Margin.
                CameraTab::Overlay => lines.hint + CAMERA_PREVIEW_HEIGHT + 2.0 * CHOICE_HEIGHT + 2.0 * OPTION_NUMBER_HEIGHT + 5.0 * OPTION_ROW_GAP,
                // Resolution and FPS.
                CameraTab::Capture => CHOICE_HEIGHT + OPTION_NUMBER_HEIGHT + OPTION_ROW_GAP,
            };
            TAB_STRIP_HEIGHT + 2.0 * CAMERA_CONTENT_MARGIN_Y + rows
        }
    };
    DEVICE_COMBO_HEIGHT + SOURCE_PANEL_GAP + rest
}

/// The height of the bar with a source panel open (`SizeToContent`): the toolbar, the error line when there is one,
/// the panel's frame and title, and its content up to `max_content` (the `ScrollViewer`'s `MaxHeight`).
fn source_bar_height(kind: SourceKind, camera_tab: CameraTab, lines: PanelLines, max_content: f32, has_error: bool) -> f32 {
    let error = if has_error { ERROR_SPACING + ERROR_LINE } else { 0.0 };
    BAR_BASE_HEIGHT + error + PANEL_CHROME + source_panel_content_height(kind, camera_tab, lines).min(max_content)
}

/// `PanelScroll.MaxHeight = Math.Max(100, work.Height / scaling - Toolbar.Bounds.Height - 110)`: the panel's content
/// scrolls once it is taller than the screen's work area (`work_height`, in logical pixels) leaves it. The toolbar
/// row is 40 high (36 px buttons with 2 px margins).
fn panel_max_content(work_height: f32) -> f32 {
    (work_height - (BUTTON_HEIGHT + 2.0 * CONTROL_MARGIN_Y) - 110.0).max(100.0)
}

/// Result delivered when the pre-recording setup bar finishes (`ShowSetupAsync`).
#[derive(Clone, Debug)]
pub struct SetupBarResult {
    pub record: bool,
    pub settings: ScreenRecorderBarSettings,
    pub region: PixelRect,
    pub capture_window: Option<u64>,
}

/// Pre-recording floating setup toolbar (`ScreenRecorderBarWindow`).
pub struct ScreenRecorderBarWindow {
    draft: Rc<RefCell<ScreenRecorderBarSettings>>,
    gif: bool,
    native: bool,
    region: PixelRect,
    capture_window: Option<u64>,
    sources: Vec<SourceState>,
    active_panel: Option<ActivePanel>,
    open_combo: Option<&'static str>,
    camera_tab: CameraTab,
    options_tab: OptionsTab,
    /// The Options panel's number boxes, their text inputs and `NumericUpDown` values, made each time the panel opens
    /// (`ShowPanel` builds its content again).
    option_numbers: Vec<(OptionNumber, Entity<InputState>, NumberBox)>,
    option_subscriptions: Vec<Subscription>,
    highlighter_view: Option<Entity<MouseHighlighterSettings>>,
    error_message: Option<String>,
    outline: Option<WindowHandle<RegionOutlineWindow>>,
    reply: Option<async_channel::Sender<SetupBarResult>>,
    closed: bool,
    /// Whether the bar fits itself to the screen it is on as it moves (`PositionChanged`): a normal window, where the
    /// user can drag it to another screen; not the layer-shell surface, which sits where its margins put it.
    refits_on_move: bool,
    focus: FocusHandle,
    panel_scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

/// Opens the pre-recording setup bar. GPUI opens it asynchronously: the task gives its handle and completion receiver
/// once it is open.
pub fn open(
    task: &TaskSettings,
    region: PixelRect,
    capture_window: Option<u64>,
    gif: bool,
    native: bool,
    cx: &mut App,
) -> gpui::Task<anyhow::Result<(
    WindowHandle<ScreenRecorderBarWindow>,
    async_channel::Receiver<SetupBarResult>,
)>> {
    let (tx, rx) = async_channel::bounded(1);
    let draft = ScreenRecorderBarSettings::from_task_settings(task);
    let mut initial_sources = Vec::new();
    if native && !gif {
        initial_sources.push(SourceState::new(SourceKind::SystemAudio));
        initial_sources.push(SourceState::new(SourceKind::Microphone));
    }
    if native {
        initial_sources.push(SourceState::new(SourceKind::Camera));
    }
    for s in &mut initial_sources {
        s.refresh(&draft.capture);
    }
    let initial_error = validate_sources(&initial_sources, &draft.capture).map(str::to_string);

    let show_labels = draft.capture.screen_record_show_button_labels;
    let bar_height = estimated_bar_height(None, initial_error.is_some());
    let center = (
        region.x + region.width as i32 / 2,
        region.y + region.height as i32 / 2,
    );
    let (work, scale) = super::region_border::desktop_screen_at(center)
        .unwrap_or((Rect::new(0, 0, 1920, 1080), 1.0));
    // Never wider than the screen it opens on (#1554); the inputs row shrinks to fit.
    let bar_width = fit_width(
        estimated_bar_width(native, gif, show_labels, sharex_tools::mouse_highlighter::AVAILABLE, &TextMeter::new(cx)),
        work.width,
        scale,
    );
    let pos = position_near_region(region, (bar_width, bar_height), work, scale);
    let logical_size = size(px(bar_width), px(bar_height));
    let (bounds, display_id) = actions_toolbar::placement(pos, logical_size, cx)
        .unwrap_or_else(|| (Bounds::centered(None, logical_size, cx), None));

    // `if (!native) Title = Strings.TaskSettingsWindow_ScreenRecorder;` (the XAML's title is the native one).
    let title = SharedString::from(if native {
        tr(m::TaskSettingsWindow_NativeRecorder)
    } else {
        tr(m::TaskSettingsWindow_ScreenRecorder)
    });

    // Show the goldenrod region outline behind the setup bar. It opens first, so it is behind the bar, and joins the
    // bar once both are open.
    let outline_opening = RegionOutlineWindow::open(region, title.clone(), BorderAccent::Waiting, cx);

    let reply_for_close = tx.clone();
    let draft_rc = Rc::new(RefCell::new(draft));
    let draft_for_close = draft_rc.clone();
    let sources_rc = initial_sources;

    let mut layer_opening = None;
    if crate::sys::layer_record::use_layer_shell()
        && let Some(lm) = super::region_border::match_layer_monitor(region, cx)
    {
        let left = ((pos.0 - lm.bounds.x) as f32 / lm.scale)
            .clamp(0.0, (lm.logical.2 - bar_width).max(0.0));
        let top = ((pos.1 - lm.bounds.y) as f32 / lm.scale)
            .clamp(0.0, (lm.logical.3 - bar_height).max(0.0));
        if let Some(kind) =
            crate::sys::layer_record::floating_bar_kind("sharex-record-bar", top, left, true)
        {
            let layer_options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.0), px(0.0)),
                    logical_size,
                ))),
                display_id: lm.display_id,
                titlebar: None,
                focus: true,
                show: true,
                kind,
                is_movable: true,
                is_resizable: false,
                is_minimizable: false,
                window_background: WindowBackgroundAppearance::Transparent,
                app_id: Some("ShareX".into()),
                ..Default::default()
            };
            let title_layer = title.clone();
            let draft_layer = draft_rc.clone();
            let draft_close_layer = draft_for_close.clone();
            let sources_layer = sources_rc.clone();
            let err_layer = initial_error.clone();
            let tx_layer = tx.clone();
            let reply_close_layer = reply_for_close.clone();

            layer_opening = Some(cx.open_window(layer_options, move |window, cx| {
                window.set_window_title(&title_layer);
                let view = cx.new(|cx| {
                    let focus = cx.focus_handle();
                    window.focus(&focus, cx);
                    let activation = cx.observe_window_activation(
                        window,
                        |this: &mut ScreenRecorderBarWindow, window, cx| {
                            if !window.is_window_active() && this.active_panel.is_some() {
                                this.close_panel(window, cx);
                            }
                        },
                    );
                    ScreenRecorderBarWindow {
                        draft: draft_layer,
                        gif,
                        native,
                        region,
                        capture_window,
                        sources: sources_layer,
                        active_panel: None,
                        open_combo: None,
                        camera_tab: CameraTab::Overlay,
                        options_tab: OptionsTab::Recording,
                        option_numbers: Vec::new(),
                        option_subscriptions: Vec::new(),
                        highlighter_view: None,
                        error_message: err_layer,
                        outline: None,
                        reply: Some(tx_layer),
                        closed: false,
                        refits_on_move: false,
                        focus,
                        panel_scroll: ScrollHandle::new(),
                        _subscriptions: vec![activation],
                    }
                });
                let weak = view.downgrade();
                window.on_window_should_close(cx, move |_, cx| {
                    let _ = weak.update(cx, |this, cx| this.finish_cancelled(cx));
                    let _ = reply_close_layer.try_send(SetupBarResult {
                        record: false,
                        settings: draft_close_layer.borrow().clone(),
                        region,
                        capture_window,
                    });
                    true
                });
                view
            }));
        }
    }

    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id,
        titlebar: None,
        focus: true,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };

    let open_popup = move |cx: &mut App| cx.open_window(options, move |window, cx| {
        window.set_window_title(&title);
        // At `PositionNearRegion`'s exact place: left to the window's visible frame, the bar came up 1 px left of and
        // 4 px above C#'s (Windows, 100%), as the recording window and the outline are placed.
        let device = |logical: f32| (logical * scale.max(0.5)).ceil() as i32;
        crate::platform::make_menu_popup(window, true, Some((pos.0, pos.1, device(bar_width), device(bar_height))), cx);
        let view = cx.new(|cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let activation = cx.observe_window_activation(window, |this: &mut ScreenRecorderBarWindow, window, cx| {
                if !window.is_window_active() && this.active_panel.is_some() {
                    this.close_panel(window, cx);
                }
            });
            // `PositionChanged += ClampToScreen`: a bar moved to another screen takes that screen's width.
            let moved = cx.observe_window_bounds(window, |this: &mut ScreenRecorderBarWindow, window, cx| this.refit_after_move(window, cx));
            ScreenRecorderBarWindow {
                draft: draft_rc,
                gif,
                native,
                region,
                capture_window,
                sources: sources_rc,
                active_panel: None,
                open_combo: None,
                camera_tab: CameraTab::Overlay,
                options_tab: OptionsTab::Recording,
                option_numbers: Vec::new(),
                option_subscriptions: Vec::new(),
                highlighter_view: None,
                error_message: initial_error,
                outline: None,
                reply: Some(tx),
                closed: false,
                refits_on_move: true,
                focus,
                panel_scroll: ScrollHandle::new(),
                _subscriptions: vec![activation, moved],
            }
        });
        let weak = view.downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = weak.update(cx, |this, cx| this.finish_cancelled(cx));
            let _ = reply_for_close.try_send(SetupBarResult {
                record: false,
                settings: draft_for_close.borrow().clone(),
                region,
                capture_window,
            });
            true
        });
        view
    });

    // The layer surface first where there is one; a compositor that turns it down gets the popup.
    cx.spawn(async move |cx| {
        let outline = outline_opening.await;
        let mut bar = None;
        if let Some(layer_opening) = layer_opening {
            match layer_opening.await {
                Err(e) if sharex_region::layer_shell_unsupported(&e) => {}
                other => bar = Some(other),
            }
        }
        let bar = match bar {
            Some(bar) => bar,
            None => cx.update(open_popup).await,
        };
        if let Ok(outline) = outline {
            cx.update(|cx| {
                // The outline closes again when the bar did not open or was already closed.
                let joined = bar.as_ref().ok().and_then(|bar| {
                    bar.update(cx, |view, _, _| {
                        if !view.closed {
                            view.outline = Some(outline);
                        }
                        !view.closed
                    })
                    .ok()
                });
                if joined != Some(true) {
                    let _ = outline.update(cx, |_, window, _| window.remove_window());
                }
            });
        }
        bar.map(|handle| (handle, rx))
    })
}

/// The bar's logical `width`, held to the work area's width (`work_width_px`, in pixels) less 16 px as C# does
/// (`MaxWidth`), and at least 280, so a bar with every control and long labels never opens wider than the screen.
/// What does not fit scrolls in the inputs row.
fn fit_width(width: f32, work_width_px: i32, scale: f32) -> f32 {
    width.min((work_width_px as f32 / scale.max(0.5) - SCREEN_INSET).floor().max(MIN_BAR_WIDTH))
}

/// The width the bar takes after it moved (`ClampToScreen` on `PositionChanged`): what [`fit_width`] gives at the work
/// area it is on now, or `None` while the bar already has that width (within a pixel, which a window's whole-pixel size
/// can differ by), so a move inside a screen, or the resize this asks for, asks for nothing more. A bar dragged to a
/// narrower screen gets that screen's maximum, and one dragged back gets the width of its content again.
fn refit_width(current: f32, wanted: f32, work_width_px: i32, scale: f32) -> Option<f32> {
    let fitted = fit_width(wanted, work_width_px, scale);
    ((fitted - current).abs() >= 1.0).then_some(fitted)
}

/// Whether `c` is drawn full width: CJK ideographs, kana, Hangul, and the full-width forms. Accented Latin and
/// other alphabets are as wide as ASCII letters.
fn is_full_width(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x115F // Hangul Jamo
        | 0x2E80..=0x303E // CJK radicals, symbols and punctuation
        | 0x3041..=0x33FF // Kana, Bopomofo, CJK strokes and compatibility
        | 0x3400..=0x4DBF // CJK extension A
        | 0x4E00..=0x9FFF // CJK ideographs
        | 0xA960..=0xA97F // Hangul Jamo extended
        | 0xAC00..=0xD7A3 // Hangul syllables
        | 0xF900..=0xFAFF // CJK compatibility ideographs
        | 0xFE30..=0xFE6F // CJK compatibility forms
        | 0xFF01..=0xFF60 // Full-width forms
        | 0xFFE0..=0xFFE6
        | 0x20000..=0x3FFFD // CJK extensions B and later
    )
}

/// `text` at `size` with no font to measure it with: [`FALLBACK_CHAR_EM`] a character, and a full-width character
/// is 1 em.
fn estimated_text_width(text: &str, size: f32) -> f32 {
    text.chars().map(|c| if is_full_width(c) { size } else { size * FALLBACK_CHAR_EM }).sum()
}

/// How the widths of the bar's texts are measured: with the theme font as GPUI shapes it, which is what the labels
/// are drawn in, and with [`estimated_text_width`] where there is no font to measure with.
struct TextMeter<'a> {
    measure: Option<Measure<'a>>,
}

/// The width of a text at a size, in Regular or (`semibold`) SemiBold.
type Measure<'a> = Box<dyn Fn(&str, f32, bool) -> f32 + 'a>;

impl<'a> TextMeter<'a> {
    /// Measures in the theme's font (the weight the bar's text has) with the app's text system, which needs no window.
    fn new(cx: &'a App) -> Self {
        let font = sharex_ui::fonts::font(Theme::get(cx).font_family);
        let bold = gpui::Font { weight: FontWeight::SEMIBOLD, ..sharex_ui::fonts::font(Theme::get(cx).font_family) };
        let shaper = sharex_ui::fonts::Shaper::new(cx);
        Self { measure: Some(Box::new(move |text, size, semibold| shaper.width(text, if semibold { &bold } else { &font }, size))) }
    }

    /// No font: every text is estimated (the tests have no window to measure in).
    #[cfg(test)]
    fn estimate_only() -> Self {
        Self { measure: None }
    }

    /// The width of `text` at `size`, rounded up. A measure that gives nothing for text (no font) is the estimate.
    fn width(&self, text: &str, size: f32) -> f32 {
        self.measured(text, size, false)
    }

    /// [`TextMeter::width`] in SemiBold. The estimate is wide enough for either weight.
    fn semibold_width(&self, text: &str, size: f32) -> f32 {
        self.measured(text, size, true)
    }

    fn measured(&self, text: &str, size: f32, semibold: bool) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        match self.measure.as_ref().map(|measure| measure(text, size, semibold)) {
            Some(width) if width.is_finite() && width > 0.0 => width.ceil(),
            _ => estimated_text_width(text, size).ceil(),
        }
    }
}

/// The width the Options panel needs with `tab` shown (`SizeToContent`; the `TabControl` measures the selected tab's
/// content, its label column's text unwrapped): the tab headers side by side, or wider, the number rows (a SemiBold
/// label, 12 px, the 150 px box) and the SemiBold check boxes (20 px box, 8 px, label), in the panel's frame. The bar is
/// as wide as this when it is wider than the toolbar.
fn options_panel_width(tab: OptionsTab, gif: bool, native: bool, meter: &TextMeter) -> f32 {
    let headers: f32 = [tr(m::TaskSettingsWindow_Recording), tr(m::ScreenRecorderBar_Bar)]
        .iter()
        .map(|t| 2.0 * TAB_PAD_X + meter.width(t, TAB_TEXT_SIZE))
        .sum();
    let check = |t: &str| 28.0 + meter.semibold_width(t, LABEL_SIZE);
    let content = match tab {
        OptionsTab::Recording => OptionNumber::rows(gif, native)
            .iter()
            .chain(std::iter::once(&OptionNumber::Duration))
            .map(|n| meter.semibold_width(n.label(), LABEL_SIZE) + OPTION_LABEL_GAP + OPTION_NUMBER_WIDTH)
            .fold(check(tr(m::TaskSettingsWindow_UseFixedDuration)), f32::max),
        OptionsTab::Bar => [
            tr(m::ScreenRecorderBar_ShowBeforeRecording),
            tr(m::TaskSettingsWindow_ShowRecordingTimer),
            tr(m::TaskSettingsWindow_ShowRecordingButtonLabels),
        ]
        .iter()
        .map(|t| check(t))
        .fold(0.0, f32::max),
    };
    (headers.max(content) + OPTIONS_PANEL_FRAME_X).ceil()
}

/// A button of the bar with its margins: its icon, and with labels its text. `state` is the On or Off text of a
/// toggle. A split button adds its arrow.
fn button_width(label: Option<&str>, state: bool, split: bool, show_labels: bool, meter: &TextMeter) -> f32 {
    let mut width = 2.0 * CONTROL_PAD_X + CONTROL_ICON + CONTROL_BORDER + 2.0 * CONTROL_MARGIN;
    if show_labels && let Some(label) = label {
        width += CONTROL_GAP + meter.width(label, LABEL_SIZE);
        if state {
            let on_off = meter.width(tr(m::ScreenRecorderBar_On), STATE_SIZE).max(meter.width(tr(m::ScreenRecorderBar_Off), STATE_SIZE));
            width += CONTROL_GAP + on_off;
        }
    }
    if split {
        width += ARROW_MIN_WIDTH;
    }
    width
}

/// The width of each control the bar shows, as laid out in `render`: the grip, Record, Start delay, the sources
/// (System audio and Microphone for a native video recording, Camera for any native one), Cursor, Mouse
/// highlighter where it is available, Options and Close.
fn bar_control_widths(native: bool, gif: bool, show_labels: bool, highlighter_available: bool, meter: &TextMeter) -> Vec<f32> {
    let sources = (if native && !gif { 2 } else { 0 }) + usize::from(native);
    let mut widths = vec![
        GRIP_WIDTH,
        button_width(Some(tr(m::ScreenRecorderBar_Record)), false, false, show_labels, meter),
        button_width(Some(tr(m::ScreenRecorderBar_StartDelay)), true, true, show_labels, meter),
    ];
    let source_labels = [tr(m::ScreenRecorderBar_SystemAudio), tr(m::ScreenRecorderBar_Microphone), tr(m::ScreenRecorderBar_Camera)];
    let shown = if native && !gif { &source_labels[..] } else { &source_labels[2..] };
    for label in shown.iter().take(sources) {
        widths.push(button_width(Some(label), true, true, show_labels, meter));
    }
    widths.push(button_width(Some(tr(m::ScreenRecorderBar_Cursor)), true, false, show_labels, meter));
    if highlighter_available {
        widths.push(button_width(Some(tr(m::MouseHighlighter)), true, true, show_labels, meter));
    }
    widths.push(button_width(Some(tr(m::ScreenRecorderBar_Options)), false, false, show_labels, meter));
    widths.push(CLOSE_SIZE + 2.0 * CONTROL_MARGIN);
    widths
}

/// The width the bar opens at: every control it shows, side by side, in the card. The controls are not squeezed
/// when a source or the Mouse highlighter is left out (#1554), as the width follows what is shown.
fn estimated_bar_width(native: bool, gif: bool, show_labels: bool, highlighter_available: bool, meter: &TextMeter) -> f32 {
    (bar_control_widths(native, gif, show_labels, highlighter_available, meter).iter().sum::<f32>() + CARD_FRAME).ceil()
}

/// The bar's height with `active_panel` open, estimated for the Mouse highlighter panel. The Options panel's is worked
/// out from its rows ([`options_bar_height`]; this gives its Recording tab for the FFmpeg recorder), and a source
/// panel's from its content ([`source_bar_height`]; this gives it with Segoe UI's lines at 100% and no screen to fit,
/// where [`ScreenRecorderBarWindow::wanted_height`] measures both).
fn estimated_bar_height(active_panel: Option<ActivePanel>, has_error: bool) -> f32 {
    let source = |kind| source_bar_height(kind, CameraTab::Overlay, PanelLines { label: 18.0, hint: 16.0 }, f32::MAX, has_error);
    let base = match active_panel {
        None => BAR_BASE_HEIGHT,
        Some(ActivePanel::SystemAudio) => return source(SourceKind::SystemAudio),
        Some(ActivePanel::Microphone) => return source(SourceKind::Microphone),
        Some(ActivePanel::Camera) => return source(SourceKind::Camera),
        Some(ActivePanel::Highlighter) => 480.0,
        Some(ActivePanel::Options) => return options_bar_height(OptionsTab::Recording, false, false, has_error),
    };
    if has_error { base + ERROR_SPACING + ERROR_LINE } else { base }
}

impl ScreenRecorderBarWindow {
    /// Triggers recording from the Record button or a second press of the start hotkey
    /// (`ScreenRecorderBarWindow.RequestRecord`).
    pub fn request_record(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closed {
            return;
        }
        {
            let d = self.draft.borrow();
            for s in &mut self.sources {
                s.refresh(&d.capture);
            }
            self.error_message = validate_sources(&self.sources, &d.capture).map(str::to_string);
        }
        if self.error_message.is_some() {
            self.resize_for_panel(window, cx);
            cx.notify();
            return;
        }
        self.closed = true;
        self.close_outline(cx);
        if let Some(reply) = self.reply.take() {
            let _ = reply.try_send(SetupBarResult {
                record: true,
                settings: self.draft.borrow().clone(),
                region: self.region,
                capture_window: self.capture_window,
            });
        }
        window.remove_window();
    }

    /// Cancels the setup bar (`ScreenRecorderBarWindow.Cancel`).
    pub fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closed {
            return;
        }
        self.finish_cancelled(cx);
        window.remove_window();
    }

    fn finish_cancelled(&mut self, cx: &mut App) {
        self.closed = true;
        self.close_outline(cx);
        if let Some(reply) = self.reply.take() {
            let _ = reply.try_send(SetupBarResult {
                record: false,
                settings: self.draft.borrow().clone(),
                region: self.region,
                capture_window: self.capture_window,
            });
        }
    }

    fn close_outline(&mut self, cx: &mut App) {
        if let Some(outline) = self.outline.take() {
            let _ = outline.update(cx, |_, window, _| window.remove_window());
        }
    }

    fn toggle_panel(&mut self, panel: ActivePanel, window: &mut Window, cx: &mut Context<Self>) {
        if panel == ActivePanel::Highlighter && !sharex_tools::mouse_highlighter::AVAILABLE {
            return;
        }
        if self.active_panel == Some(panel) {
            self.close_panel(window, cx);
            return;
        }
        self.active_panel = Some(panel);
        self.open_combo = None;
        // The panel's content is built again (`ShowPanel`): a control of the panel left (a number box, a combo box, the
        // volume slider) may have had the focus, and the bar takes it back, so Escape still reaches it.
        window.focus(&self.focus, cx);
        self.make_option_numbers(window, cx);
        if panel == ActivePanel::Highlighter && self.highlighter_view.is_none() {
            let draft_get = self.draft.clone();
            let draft_set = self.draft.clone();
            let view = cx.new(|cx| {
                MouseHighlighterSettings::new(
                    Rc::new(move |_| draft_get.borrow().mouse_highlighter.clone()),
                    Rc::new(move |opts, _| {
                        draft_set.borrow_mut().mouse_highlighter = opts;
                    }),
                    Rc::new(|_| true),
                    false,
                    window,
                    cx,
                )
            });
            self.highlighter_view = Some(view);
        }
        self.resize_for_panel(window, cx);
        cx.notify();
    }

    fn close_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_panel.is_none() && self.open_combo.is_none() {
            return;
        }
        self.active_panel = None;
        self.open_combo = None;
        self.drop_option_numbers();
        // A number box may have had the focus: the bar takes it back, so Escape still reaches it.
        window.focus(&self.focus, cx);
        self.resize_for_panel(window, cx);
        cx.notify();
    }

    /// The open panel's number boxes over the draft's values (`Number(...)` in `BuildOptionsPanel` and
    /// `BuildCameraPanel`). Typing a number in range stores it as it is typed (`ValueChanged`); other text stores nothing
    /// and stops the spinner until the box is left or Enter is pressed.
    fn make_option_numbers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drop_option_numbers();
        let Some(panel) = self.active_panel else { return };
        let dev_mode = crate::state::AppState::get(cx).config.dev_mode;
        let capture = self.draft.borrow().capture.clone();
        for n in OptionNumber::for_panel(panel, self.gif, self.native) {
            let number = n.number_box(&capture, dev_mode);
            let state = cx.new(|cx| InputState::new(window, cx).default_value(number.text()));
            sharex_ui::text_undo::number_box(&state, cx);
            let subscription = cx.subscribe_in(&state, window, move |this: &mut Self, state, e: &InputEvent, _, cx| match e {
                InputEvent::Change => {
                    let text = state.read(cx).value().to_string();
                    let typed = this.option_number(n).and_then(|b| b.typed(&text));
                    if let Some(v) = typed {
                        n.set(&mut this.draft.borrow_mut().capture, v);
                        let stored = n.get(&this.draft.borrow().capture);
                        if let Some(b) = this.option_number(n) {
                            b.stored_here(stored);
                        }
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    if let Some(b) = this.option_number(n) {
                        b.entered();
                    }
                    cx.notify();
                }
                InputEvent::Blur => cx.notify(),
                _ => {}
            });
            self.option_numbers.push((n, state, number));
            self.option_subscriptions.push(subscription);
        }
    }

    fn drop_option_numbers(&mut self) {
        self.option_numbers.clear();
        self.option_subscriptions.clear();
    }

    fn option_number(&mut self, n: OptionNumber) -> Option<&mut NumberBox> {
        self.option_numbers.iter_mut().find(|(k, _, _)| *k == n).map(|(_, _, b)| b)
    }

    /// A spinner button (or a screen reader's Increment or Decrement) of `n`'s box: it steps by its increment, in
    /// decimal as `NumericUpDown` does, unless it is at that end of its range or its typed text was refused.
    fn step_option_number(&mut self, n: OptionNumber, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let dev_mode = crate::state::AppState::get(cx).config.dev_mode;
        let (_, _, step) = n.range(dev_mode);
        let Some((_, state, number)) = self.option_numbers.iter_mut().find(|(k, _, _)| *k == n) else { return };
        let Some((v, text)) = number.spin(up, Decimal::from_f64(step)) else { return };
        let state = state.clone();
        n.set(&mut self.draft.borrow_mut().capture, v);
        let stored = n.get(&self.draft.borrow().capture);
        if let Some(b) = self.option_number(n) {
            b.stored_here(stored);
        }
        state.set_text(text, window, cx);
        cx.notify();
    }

    /// `Row(label, control)`, before its control: a `*,Auto` grid with the SemiBold label, wrapping in the space the
    /// control leaves, 12 px from it, both centred on the row.
    fn row(label: &'static str) -> gpui::Div {
        div()
            .flex()
            .items_center()
            .gap(px(OPTION_LABEL_GAP))
            .child(div().flex_1().min_w_0().font_weight(FontWeight::SEMIBOLD).child(sharex_ui::line_text::wrapping(label)))
    }

    /// `Row(label, Number(...))`: [`Self::row`] with its 150 px box.
    fn option_number_row(&self, n: OptionNumber, enabled: bool, p: &Palette, cx: &mut Context<Self>) -> gpui::Div {
        let row = Self::row(n.label());
        let Some((_, state, number)) = self.option_numbers.iter().find(|(k, _, _)| *k == n) else {
            return row;
        };
        let state = state.clone();
        sharex_ui::focus::skip_input(&state, !enabled, cx);
        let dev_mode = crate::state::AppState::get(cx).config.dev_mode;
        let (min, max, step) = n.range(dev_mode);
        let view = cx.entity().downgrade();
        let on_step: StepNumber = Rc::new(move |up, window, cx| {
            if enabled {
                let _ = view.update(cx, |this, cx| this.step_option_number(n, up, window, cx));
            }
        });
        // A press on a button takes the focus into the box, as Avalonia's `NumericUpDown` does.
        let press = |up: bool| {
            let (on_step, state) = (on_step.clone(), state.clone());
            move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
                state.update(cx, |s, cx| s.focus(window, cx));
                on_step(up, window, cx);
            }
        };
        let spin = sharex_ui::a11y::RangeA11y::new(n.label(), number.value().unwrap_or_else(|| n.get(&self.draft.borrow().capture)), min, max, step);
        let spin_dirs = (number.can_spin(true), number.can_spin(false));
        let input = sharex_ui::text_menu::input(
            sharex_ui::a11y::text_input(form::frame_input(&state), n.label()).text_center().readonly(!enabled),
            &state,
        );
        // A plain `NumericUpDown` takes ShareX's `MinHeight` 40, not a settings window's `NumberBoxHeight`.
        let mut density = Theme::get(cx).density.clone();
        density.settings_number_box_height = OPTION_NUMBER_HEIGHT;
        row.child(
            spin.apply(div().id(SharedString::from(format!("{}-number", n.key()))), gpui::Role::SpinButton, on_step.clone())
                .flex_none()
                .child(form::number_box_spin(n.key(), enabled, spin_dirs, OPTION_NUMBER_WIDTH, input, press(true), press(false), p, &density)),
        )
    }

    /// A box shows a value changed elsewhere unless it is being typed in, and its own value once it is left.
    fn sync_option_numbers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = window.is_window_active();
        let capture = self.draft.borrow().capture.clone();
        for (n, state, number) in &mut self.option_numbers {
            let editing = active && gpui::Focusable::focus_handle(state.read(cx), cx).is_focused(window);
            if let Some(text) = number.render(n.get(&capture), editing)
                && state.read(cx).value() != text.as_str()
            {
                state.set_text(text, window, cx);
            }
        }
    }

    /// The width the bar's content wants, before it is held to the screen: its controls (or the open panel's width,
    /// when that is wider).
    fn wanted_width(&self, cx: &App) -> f32 {
        let show_labels = self.draft.borrow().capture.screen_record_show_button_labels;
        let meter = TextMeter::new(cx);
        estimated_bar_width(
            self.native,
            self.gif,
            show_labels,
            sharex_tools::mouse_highlighter::AVAILABLE,
            &meter,
        )
        .max(match self.active_panel {
            Some(ActivePanel::Highlighter) => 460.0,
            // The Options and source panels take the bar's width unless their content needs more, as C#'s do.
            Some(ActivePanel::Options) => options_panel_width(self.options_tab, self.gif, self.native, &meter),
            Some(panel) => self.source_kind(panel).map_or(0.0, |kind| self.source_panel_width(kind, &meter)),
            None => 0.0,
        })
    }

    /// The source a panel shows, if it is a source panel.
    fn source_kind(&self, panel: ActivePanel) -> Option<SourceKind> {
        match panel {
            ActivePanel::SystemAudio => Some(SourceKind::SystemAudio),
            ActivePanel::Microphone => Some(SourceKind::Microphone),
            ActivePanel::Camera => Some(SourceKind::Camera),
            ActivePanel::Highlighter | ActivePanel::Options => None,
        }
    }

    /// The width a source panel needs (`SizeToContent`): the device row, its combo box as wide as its selection
    /// (its padding, text and 32 px drop-down column) and at least 260, beside the refresh button with its margins.
    /// The camera's rows wrap their labels, so they need no more than the device row.
    fn source_panel_width(&self, kind: SourceKind, meter: &TextMeter) -> f32 {
        let combo = self.sources.iter().find(|s| s.kind == kind).map_or(0.0, |s| {
            let text = s.selected_name(s.selected_id(&self.draft.borrow().capture));
            2.0 * 8.0 + meter.semibold_width(&text, LABEL_SIZE) + 32.0
        });
        let row = combo.max(DEVICE_COMBO_MIN_WIDTH) + DEVICE_ROW_GAP + REFRESH_WIDTH + 2.0 * CONTROL_MARGIN;
        (row + CARD_FRAME + 2.0 * (1.0 + 12.0)).ceil()
    }

    /// The bar's height (`SizeToContent`): the Options and source panels' are worked out from their content, held to
    /// the screen as C# holds its `ScrollViewer`; the Mouse highlighter panel's is estimated.
    fn wanted_height(&self, window: &Window, cx: &App) -> f32 {
        let has_error = self.error_message.is_some();
        match (self.active_panel, self.active_panel.and_then(|panel| self.source_kind(panel))) {
            (Some(ActivePanel::Options), _) => options_bar_height(self.options_tab, self.gif, self.native, has_error),
            (_, Some(kind)) => source_bar_height(kind, self.camera_tab, PanelLines::new(cx), Self::max_panel_content(window), has_error),
            (panel, None) => estimated_bar_height(panel, has_error),
        }
    }

    /// The `ScrollViewer`'s `MaxHeight` on the screen the bar is on ([`panel_max_content`]); with no screen to fit, the
    /// 1080 px screen's.
    fn max_panel_content(window: &Window) -> f32 {
        let work_height = Self::screen(window).map_or(1032.0, |(work, scale)| work.height as f32 / scale.max(0.5));
        panel_max_content(work_height)
    }

    /// The work area and the scale of the screen the bar's top left corner is on (`Screens.ScreenFromPoint(Position)`),
    /// in desktop pixels. `None` where the window can't be placed on one.
    fn screen(window: &Window) -> Option<(Rect, f32)> {
        let origin = crate::platform::placed_window_rect(window)
            .map(|r| (r.0, r.1))
            .or_else(|| actions_toolbar::to_physical(window.bounds().origin))?;
        super::region_border::desktop_screen_at(origin)
    }

    /// `PositionChanged`: the bar was moved, maybe to a screen that is narrower or wider than the one it fitted. When
    /// the width it fits there differs from its own, it is resized, as [`Self::resize_for_panel`] does. The resize is
    /// asked for after the update the move was reported in (the window system reports the new size at once and GPUI
    /// can't take that inside it), and it gives the width [`refit_width`] wants, so the move it causes asks for nothing.
    fn refit_after_move(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closed || !self.refits_on_move {
            return;
        }
        let Some((work, scale)) = Self::screen(window) else { return };
        let current = f32::from(window.bounds().size.width);
        if refit_width(current, self.wanted_width(cx), work.width, scale).is_some() {
            cx.defer_in(window, |this, window, cx| this.resize_for_panel(window, cx));
        }
    }

    fn resize_for_panel(&self, window: &mut Window, cx: &mut App) {
        let wanted_width = self.wanted_width(cx);
        let height = self.wanted_height(window, cx);
        match crate::platform::window_rect(window) {
            Some((x, y, _, _)) => {
                let screens = actions_toolbar::screens();
                let screen = actions_toolbar::screen_at(&screens, (x, y));
                let work = screen.map_or(Rect::new(0, 0, 1920, 1080), |s| s.work);
                // The scale of the screen the bar is on, not the window's own, which is the one of the screen it came
                // from until the system tells GPUI it moved.
                let scale = screen.map_or_else(|| window.scale_factor(), |s| s.scale).max(0.5);
                let width = fit_width(wanted_width, work.width, scale);
                let (cx_pos, cy_pos) = clamp_to_work_area((x, y), (width, height), work, scale);
                crate::platform::set_window_rect(
                    window,
                    (
                        cx_pos,
                        cy_pos,
                        (width * scale).ceil() as i32,
                        (height * scale).ceil() as i32,
                    ),
                    cx,
                );
            }
            None => {
                // Without desktop coordinates for the window only its size follows, held to the screen it is on.
                let width = match Self::screen(window) {
                    Some((work, scale)) if self.refits_on_move => fit_width(wanted_width, work.width, scale),
                    _ => wanted_width,
                };
                window.resize(size(px(width), px(height)))
            }
        }
    }

    fn refresh_sources(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let had_error = self.error_message.is_some();
        let d = self.draft.borrow();
        for s in &mut self.sources {
            s.refresh(&d.capture);
        }
        self.error_message = validate_sources(&self.sources, &d.capture).map(str::to_string);
        drop(d);
        // The error line comes or goes, or an open source panel's device combo box shows another device, which can
        // make it wider or narrower (`SizeToContent`).
        let source_panel = self.active_panel.and_then(|panel| self.source_kind(panel)).is_some();
        if had_error != self.error_message.is_some() || source_panel {
            self.resize_for_panel(window, cx);
        }
        cx.notify();
    }

    fn open_start_delay_menu(
        &mut self,
        click_pos: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_panel(window, cx);
        let entity = cx.entity().downgrade();
        let current = self.draft.borrow().capture.screen_record_start_delay;
        let logical = window.bounds().origin + click_pos;
        let physical = sharex_capture::cursor_position();
        let fallback = window.display(cx).map(|d| {
            let b = d.bounds();
            (b, if b.contains(&logical) { logical - b.origin } else { click_pos })
        });
        let anchor = crate::tray_menu::MenuAnchor { parent: window.window_handle(), position: click_pos, scale: window.scale_factor() };
        cx.defer(move |cx| {
            crate::tray_menu::show_context_menu(
                physical,
                fallback,
                Some(anchor),
                move |_| {
                    (1..=5)
                        .map(|seconds| {
                            let delay = seconds as f32;
                            let entity = entity.clone();
                            FlyoutEntry::item(start_delay_label(delay), "", move |cx| {
                                let _ = entity.update(cx, |this, cx| {
                                    this.draft.borrow_mut().capture.screen_record_start_delay =
                                        delay;
                                    cx.notify();
                                });
                            })
                            .toggle(Toggle::Radio((current - delay).abs() < 0.001))
                        })
                        .collect()
                },
                cx,
            );
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn render_toggle_button(
        &self,
        id: &'static str,
        label: &'static str,
        icon_key: &'static str,
        checked: bool,
        enabled: bool,
        show_labels: bool,
        tooltip_text: String,
        split_left: bool,
        p: &Palette,
    ) -> gpui::Stateful<gpui::Div> {
        let glyph = if checked { icon_key } else { off_icon(icon_key) };
        let fg = if checked && enabled {
            p.accent_foreground
        } else if enabled {
            p.text
        } else {
            p.text_disabled
        };
        let off = OffToggleColors::new(p);
        // The icon takes the toggle's own foreground: Fluent's `ToggleButtonForeground` (the base colour, white in the
        // dark theme) when unchecked. The labels keep the global `TextBlock` colour, which `fg` gives them.
        let icon_fg = if enabled && !checked { off.foreground } else { fg };
        let base = div()
            .id(id)
            .h(px(BUTTON_HEIGHT))
            .px(px(CONTROL_PAD_X))
            .flex()
            .items_center()
            .gap(px(CONTROL_GAP))
            .scaled_border(1.0)
            .when(split_left, |d| d.rounded_l(px(5.0)))
            .when(!split_left, |d| d.rounded(px(5.0)))
            .when(checked && enabled, |d| {
                d.bg(accent_gradient(p)).border_color(hsla(p.accent_border))
            })
            .when(!checked && enabled, |d| {
                d.bg(hsla(off.background))
                    .border_color(hsla(off.edge))
                    .hover(move |s| s.bg(hsla(off.hover)).border_color(hsla(off.hover_edge)))
            })
            .when(!enabled, |d| d.bg(hsla(off.background)).border_color(hsla(off.edge)))
            .when(enabled, |d| d.cursor_pointer())
            .text_color(hsla(fg))
            // Start delay and the sources: `TwoLineToolTip`, centred. The cursor and highlighter's one line is the same
            // either way. None on a disabled toggle (a missing source that is off), which keeps it as its help text.
            .map(|d| if enabled { d.centered_tip(tooltip_text.clone()) } else { sharex_ui::a11y::help_text(d, tooltip_text.clone()) })
            .child(icon(glyph, CONTROL_ICON, icon_fg));

        if show_labels {
            let state_text = if checked {
                tr(m::ScreenRecorderBar_On)
            } else {
                tr(m::ScreenRecorderBar_Off)
            };
            base.child(div().whitespace_nowrap().child(label)).child(
                div()
                    .text_size(px(11.0))
                    .opacity(0.8)
                    .whitespace_nowrap()
                    .child(state_text),
            )
        } else {
            base
        }
    }

    fn render_split_arrow(
        &self,
        id: &'static str,
        label: &'static str,
        p: &Palette,
    ) -> gpui::Stateful<gpui::Div> {
        let tip = tr(m::ScreenRecorderBar_SourceOptions).replace("{0}", label);
        let hover_bg = hsla(p.control_background_hover);
        div()
            .id(id)
            .min_w(px(ARROW_MIN_WIDTH))
            .h(px(BUTTON_HEIGHT))
            .px(px(6.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_r(px(5.0))
            // A whole `Button` with its 1 px border on every side (the left one is the line beside the toggle), and the
            // 16 px `CreateIcon` chevron: 1 + 6 + 16 + 6 + 1 = 30, the `recorder-arrow` minimum.
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .bg(hsla(p.control_background))
            .hover(move |s| s.bg(hover_bg))
            .cursor_pointer()
            .button_tip(tip)
            .child(icon(i::CHEVRON_DOWN, CONTROL_ICON, p.text))
    }

    /// A `ComboBox` of a panel (ShareX's style: 40 high, at least `min_width` wide) showing `items[selected]`, with
    /// Fluent's drop-down list under it and the keyboard of [`sharex_ui::combo`]. `refresh` refreshes the sources
    /// before the list opens (`DropDownOpened += Refresh` on the device combo box). `select` stores item `i`.
    #[allow(clippy::too_many_arguments)]
    fn panel_combo(
        &self,
        id: &'static str,
        name: &'static str,
        items: Vec<SharedString>,
        selected: usize,
        min_width: f32,
        refresh: bool,
        select: impl Fn(&mut Self, usize, &mut Window, &mut Context<Self>) + 'static,
        p: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        use sharex_ui::combo::{self, ComboKeys};
        let open = self.open_combo == Some(id);
        let text = items.get(selected).cloned().unwrap_or_default();
        let select = Rc::new(sharex_ui::fields::by_value(cx, move |this: &mut Self, index: usize, window, cx| {
            this.open_combo = None;
            select(this, index, window, cx);
            cx.notify();
        }));
        let set_open = Rc::new(sharex_ui::fields::by_value(cx, move |this: &mut Self, open: bool, window, cx| {
            if open {
                if refresh {
                    this.refresh_sources(window, cx);
                }
                this.open_combo = Some(id);
            } else if this.open_combo == Some(id) {
                this.open_combo = None;
            }
            cx.notify();
        }));
        let nav = combo::state(id, window, cx);
        let keys = ComboKeys::new(
            open,
            items.clone(),
            Some(selected),
            {
                let set_open = set_open.clone();
                move |open, w, cx| set_open(open, w, cx)
            },
            {
                let select = select.clone();
                move |i, w, cx| select(i, w, cx)
            },
        );
        let trigger = sharex_ui::a11y::name(
            form::combo_box(id, text, min_width, true, open, p).h(px(CHOICE_HEIGHT)).cursor_pointer(),
            name,
        )
        .w_full()
        .on_click(move |e, window, cx| {
            if !sharex_ui::dismiss::just_closed(id, e) {
                set_open(!open, window, cx);
            }
        });
        let mut el = div().relative().flex().child(combo::keyboard(trigger, &nav, keys, p, window, cx).flex_1());
        if open {
            let list = form::combo_list(SharedString::from(format!("{id}-list")), items, selected, min_width, nav.read(cx).list(), p, move |i, w, cx| select(i, w, cx));
            el = combo::with_drop_down(el, list, 3);
        }
        el
    }

    /// `Row(label, Choice(...))`: [`Self::row`] with a `ComboBox` at least 150 wide over `choices`, `selected` the
    /// one shown; picking one stores it with `set`.
    #[allow(clippy::too_many_arguments)]
    fn choice_row<T: Copy + PartialEq + 'static>(
        &self,
        id: &'static str,
        label: &'static str,
        choices: &[(T, &'static str)],
        selected: T,
        set: fn(&mut TaskSettingsCapture, T),
        p: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let values: Vec<T> = choices.iter().map(|(v, _)| *v).collect();
        let items = choices.iter().map(|(_, l)| SharedString::from(*l)).collect();
        let index = values.iter().position(|v| *v == selected).unwrap_or(0);
        let combo = self.panel_combo(id, label, items, index, CHOICE_MIN_WIDTH, false, move |this, i, _, _| {
            if let Some(&v) = values.get(i) {
                set(&mut this.draft.borrow_mut().capture, v);
            }
        }, p, window, cx);
        Self::row(label).child(combo.flex_none())
    }

    /// `BuildSourcePanel`: the device combo box and the refresh button, then the volume of an audio device or the
    /// camera's tabs, 10 px apart.
    fn render_source_panel(
        &self,
        source_index: usize,
        p: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let Some(source) = self.sources.get(source_index) else {
            return div().into_any_element();
        };
        let kind = source.kind;
        let capture = self.draft.borrow().capture.clone();
        let selected_id = source.selected_id(&capture).to_string();
        let choices = source.choices(&selected_id);
        let selected = choices.iter().position(|c| c.id == selected_id).unwrap_or(0);
        let combo_id = match kind {
            SourceKind::SystemAudio => "sr-bar-sys-audio-combo",
            SourceKind::Microphone => "sr-bar-mic-combo",
            SourceKind::Camera => "sr-bar-cam-combo",
        };
        let names = choices.iter().map(|c| SharedString::from(c.name.clone())).collect();
        let ids: Vec<String> = choices.into_iter().map(|c| c.id).collect();
        let devices = self.panel_combo(combo_id, kind.label(), names, selected, DEVICE_COMBO_MIN_WIDTH, true, move |this, i, window, cx| {
            if let Some(id) = ids.get(i) {
                if let Some(src) = this.sources.get(source_index) {
                    src.set_selected_id(&mut this.draft.borrow_mut().capture, id.clone());
                }
                this.refresh_sources(window, cx);
            }
        }, p, window, cx);

        // `ActionButton(..., iconOnly: true)`: a `recorder-setup` button, 36 high with `Padding="10,6"` round its 16 px
        // icon, and `Margin="3,2"`.
        let refresh_btn = button_frame("sr-bar-refresh-devices", p, false, false)
            .w(px(REFRESH_WIDTH))
            .h(px(BUTTON_HEIGHT))
            .mx(px(CONTROL_MARGIN))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .button_tip(tr(m::ScreenRecorderBar_RefreshDevices))
            .child(icon(i::REFRESH, CONTROL_ICON, p.text))
            .on_click(cx.listener(|this, _, window, cx| this.refresh_sources(window, cx)));

        let mut panel = div().flex().flex_col().gap(px(SOURCE_PANEL_GAP)).child(
            div()
                .flex()
                .items_center()
                .gap(px(DEVICE_ROW_GAP))
                .child(devices.flex_1().min_w(px(DEVICE_COMBO_MIN_WIDTH)))
                .child(refresh_btn),
        );

        match kind {
            SourceKind::SystemAudio | SourceKind::Microphone => {
                let is_system = kind == SourceKind::SystemAudio;
                let gain = if is_system {
                    capture.screen_record_system_audio_gain
                } else {
                    capture.screen_record_microphone_gain
                };
                let pct = (gain * 100.0).clamp(0.0, 400.0).round();
                let entity = cx.entity().downgrade();
                let lh = Theme::get(cx).line_height;
                // `VolumeControl`: `Row(Volume, percentage)`, the label centred in its 3 px margins, the percentage at
                // the top right; 4 px under it, a Fluent `Slider` (50 high, its 2 px track) snapping to 5.
                panel = panel.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(VOLUME_GAP))
                        .child(
                            div()
                                .flex()
                                .items_start()
                                .gap(px(OPTION_LABEL_GAP))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(
                                    sharex_ui::size_to_content::text_block(LABEL_SIZE, lh)
                                        .flex_1()
                                        .min_w_0()
                                        .my(px(VOLUME_LABEL_MARGIN_Y))
                                        .child(sharex_ui::line_text::wrapping(tr(m::ScreenRecorderBar_Volume))),
                                )
                                .child(sharex_ui::size_to_content::text_block(LABEL_SIZE, lh).flex_none().child(format!("{pct:.0}%"))),
                        )
                        .child(
                            // A `*` slider stretches along a row (`fill`), not down this column.
                            div().flex().child(
                                Slider::new(
                                    if is_system { "sr-bar-sys-vol" } else { "sr-bar-mic-vol" },
                                    pct,
                                    0.0,
                                    400.0,
                                )
                                .step(5.0)
                                .small_change(5.0)
                                .large_change(25.0)
                                .fill()
                                .height(VOLUME_SLIDER_HEIGHT)
                                .track(sharex_ui::slider::fluent_track(p))
                                .track_height(2.0)
                                .name(tr(m::ScreenRecorderBar_Volume))
                                .on_change(move |val, _, cx| {
                                    let _ = entity.update(cx, |this, cx| {
                                        let mut d = this.draft.borrow_mut();
                                        let g = (val / 100.0).clamp(0.0, 4.0);
                                        if is_system {
                                            d.capture.screen_record_system_audio_gain = g;
                                        } else {
                                            d.capture.screen_record_microphone_gain = g;
                                        }
                                        cx.notify();
                                    });
                                }),
                            ),
                        ),
                );
            }
            SourceKind::Camera => {
                panel = panel.child(self.render_camera_panel(&capture, p, window, cx));
            }
        }

        panel.into_any_element()
    }

    /// `BuildCameraPanel`: a `TabControl` with Overlay (a hint, the 140 px layout preview, Shape, Placement, Width and
    /// Margin) and Capture (Resolution and FPS), each tab's rows 10 px apart in `Margin="0,10"`.
    fn render_camera_panel(
        &self,
        capture: &TaskSettingsCapture,
        p: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let tabs = div()
            .h(px(TAB_STRIP_HEIGHT))
            .flex()
            .items_start()
            .child(self.fluent_tab(
                "sr-bar-cam-tab-overlay",
                tr(m::ScreenRecorderBar_Overlay),
                self.camera_tab == CameraTab::Overlay,
                p,
                cx.listener(|this, _, window, cx| this.select_camera_tab(CameraTab::Overlay, window, cx)),
            ))
            .child(self.fluent_tab(
                "sr-bar-cam-tab-capture",
                tr(m::ScreenRecorderBar_Capture),
                self.camera_tab == CameraTab::Capture,
                p,
                cx.listener(|this, _, window, cx| this.select_camera_tab(CameraTab::Capture, window, cx)),
            ));

        let body = match self.camera_tab {
            CameraTab::Overlay => {
                let preview_capture = capture.clone();
                let preview_region = self.region;
                let fill = accent_gradient(p);
                let border = p.accent_border;
                // `CameraLayoutPreview`: the recording's outline over a faint grey, the camera filled with
                // `ShareX.Brush.Accent` (the accent gradient), both outlined by a 1 px `Accent.Border` pen. Avalonia
                // centres a pen on the shape's edge, so on whole pixels it covers the pixel on each side at half
                // strength (measured: #166792 outside and #1B6C97 inside on the dark panel); GPUI draws a border
                // inside its bounds on whole pixels, so the outline is a 2 px border at half strength a pixel out.
                let half = Rgba8 { a: 0x80, ..border };
                let preview = canvas(
                    |_, _, _| (),
                    move |bounds: Bounds<Pixels>, _, window: &mut Window, _: &mut App| {
                        let w = f32::from(bounds.size.width);
                        let h = f32::from(bounds.size.height);
                        let Some(layout) =
                            CameraPreviewLayout::compute(&preview_capture, preview_region, (w, h))
                        else {
                            return;
                        };
                        let ox = f32::from(bounds.origin.x);
                        let oy = f32::from(bounds.origin.y);
                        let outline = |window: &mut Window, b: Bounds<Pixels>, radius: f32| {
                            window.paint_quad(gpui::quad(
                                b.dilate(px(1.0)),
                                Corners::all(px(if radius > 0.0 { radius + 1.0 } else { 0.0 })),
                                gpui::transparent_black(),
                                Edges::all(px(2.0)),
                                hsla(half),
                                gpui::BorderStyle::Solid,
                            ));
                        };
                        let screen_b = Bounds::new(
                            point(px(ox + layout.screen.0), px(oy + layout.screen.1)),
                            size(px(layout.screen.2), px(layout.screen.3)),
                        );
                        window.paint_quad(gpui::fill(screen_b, hsla(Rgba8::argb(0x1E80_8080))));
                        outline(window, screen_b, 0.0);
                        let cam_b = Bounds::new(
                            point(px(ox + layout.camera.0), px(oy + layout.camera.1)),
                            size(px(layout.camera.2), px(layout.camera.3)),
                        );
                        let radius = if layout.is_circle { layout.camera.2.min(layout.camera.3) / 2.0 } else { 2.0 };
                        window.paint_quad(gpui::quad(
                            cam_b,
                            Corners::all(px(radius)),
                            fill,
                            Edges::default(),
                            gpui::transparent_black(),
                            gpui::BorderStyle::Solid,
                        ));
                        outline(window, cam_b, radius);
                    },
                )
                .w_full()
                .h(px(CAMERA_PREVIEW_HEIGHT));

                // `Hint`: a wrapping 12 px `TextBlock` at 75% opacity, SemiBold as ShareX's `TextBlock`s are.
                let hint = sharex_ui::size_to_content::text_block(HINT_SIZE, Theme::get(cx).line_height)
                    .font_weight(FontWeight::SEMIBOLD)
                    .opacity(0.75)
                    .child(sharex_ui::line_text::wrapping(tr(m::ScreenRecorderBar_LayoutPreview)));
                div()
                    .flex()
                    .flex_col()
                    .gap(px(OPTION_ROW_GAP))
                    .child(hint)
                    .child(preview)
                    .child(self.choice_row(
                        "sr-bar-cam-shape",
                        tr(m::TaskSettingsWindow_NativeRecorderCamera_Shape),
                        &[
                            (CameraOverlayShape::Rectangle, tr(m::TaskSettingsWindow_NativeRecorderCamera_Rectangle)),
                            (CameraOverlayShape::Circle, tr(m::TaskSettingsWindow_NativeRecorderCamera_Circle)),
                        ],
                        capture.screen_record_camera_shape,
                        |c, v| c.screen_record_camera_shape = v,
                        p,
                        window,
                        cx,
                    ))
                    .child(self.choice_row(
                        "sr-bar-cam-placement",
                        tr(m::TaskSettingsWindow_Placement),
                        &[
                            (CameraOverlayPosition::TopLeft, tr(m::ApplicationSettingsWindow_TopLeft)),
                            (CameraOverlayPosition::TopRight, tr(m::ApplicationSettingsWindow_TopRight)),
                            (CameraOverlayPosition::BottomLeft, tr(m::ApplicationSettingsWindow_BottomLeft)),
                            (CameraOverlayPosition::BottomRight, tr(m::ApplicationSettingsWindow_BottomRight)),
                        ],
                        capture.screen_record_camera_position,
                        |c, v| c.screen_record_camera_position = v,
                        p,
                        window,
                        cx,
                    ))
                    .child(self.option_number_row(OptionNumber::CameraWidth, true, p, cx))
                    .child(self.option_number_row(OptionNumber::CameraMargin, true, p, cx))
            }
            CameraTab::Capture => div()
                .flex()
                .flex_col()
                .gap(px(OPTION_ROW_GAP))
                .child(self.choice_row(
                    "sr-bar-cam-resolution",
                    tr(m::TaskSettingsWindow_NativeRecorderCamera_Resolution),
                    &[
                        (CameraCaptureResolution::Size640x480, "640 × 480"),
                        (CameraCaptureResolution::Size1280x720, "1280 × 720"),
                        (CameraCaptureResolution::Size1920x1080, "1920 × 1080"),
                    ],
                    capture.screen_record_camera_resolution,
                    |c, v| c.screen_record_camera_resolution = v,
                    p,
                    window,
                    cx,
                ))
                .child(self.option_number_row(OptionNumber::CameraFps, true, p, cx)),
        };

        div()
            .flex()
            .flex_col()
            .child(tabs)
            .child(div().px(px(TAB_CONTENT_PAD_X)).py(px(CAMERA_CONTENT_MARGIN_Y)).child(body))
    }

    /// Another tab of the Camera panel: the bar takes that tab's size (`SizeToContent`), keeping its top left corner.
    fn select_camera_tab(&mut self, tab: CameraTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.camera_tab == tab {
            return;
        }
        self.camera_tab = tab;
        self.open_combo = None;
        // A number box of the tab left may have had the focus: the bar takes it back, so Escape still reaches it.
        window.focus(&self.focus, cx);
        self.resize_for_panel(window, cx);
        cx.notify();
    }

    /// `BuildOptionsPanel`: a `TabControl` with Recording (the number rows, Use fixed duration and Duration) and Bar
    /// (three check boxes), each tab's rows 10 px apart in `Margin="0,8"`.
    fn render_options_panel(&self, p: &Palette, cx: &mut Context<Self>) -> gpui::Div {
        let capture = self.draft.borrow().capture.clone();
        let tabs = div()
            .h(px(TAB_STRIP_HEIGHT))
            .flex()
            .items_start()
            .child(self.fluent_tab(
                "sr-bar-opt-tab-rec",
                tr(m::TaskSettingsWindow_Recording),
                self.options_tab == OptionsTab::Recording,
                p,
                cx.listener(|this, _, window, cx| this.select_options_tab(OptionsTab::Recording, window, cx)),
            ))
            .child(self.fluent_tab(
                "sr-bar-opt-tab-bar",
                tr(m::ScreenRecorderBar_Bar),
                self.options_tab == OptionsTab::Bar,
                p,
                cx.listener(|this, _, window, cx| this.select_options_tab(OptionsTab::Bar, window, cx)),
            ));

        // `Check(...)`: a plain `CheckBox` under ShareX's style, SemiBold, 32 high with no margin.
        let check = |id: &'static str, label: &'static str, value: bool, set: fn(&mut TaskSettingsCapture, bool), resize: bool, cx: &mut Context<Self>| {
            let entity = cx.entity().downgrade();
            form::check_box(id, label, value, true, p, move |checked, window, cx| {
                let _ = entity.update(cx, |this, cx| {
                    set(&mut this.draft.borrow_mut().capture, checked);
                    if resize {
                        this.resize_for_panel(window, cx);
                    }
                    cx.notify();
                });
            })
            .font_weight(FontWeight::SEMIBOLD)
            .my(px(0.0))
        };

        let body = match self.options_tab {
            OptionsTab::Recording => {
                let mut col = div().flex().flex_col().gap(px(OPTION_ROW_GAP));
                for &n in OptionNumber::rows(self.gif, self.native) {
                    col = col.child(self.option_number_row(n, true, p, cx));
                }
                col.child(check(
                    "sr-bar-fixed-dur",
                    tr(m::TaskSettingsWindow_UseFixedDuration),
                    capture.screen_record_fixed_duration,
                    |c, v| c.screen_record_fixed_duration = v,
                    false,
                    cx,
                ))
                .child(self.option_number_row(OptionNumber::Duration, capture.screen_record_fixed_duration, p, cx))
            }
            OptionsTab::Bar => div()
                .flex()
                .flex_col()
                .gap(px(OPTION_ROW_GAP))
                .child(check(
                    "sr-bar-show-before",
                    tr(m::ScreenRecorderBar_ShowBeforeRecording),
                    capture.screen_record_show_bar,
                    |c, v| c.screen_record_show_bar = v,
                    false,
                    cx,
                ))
                .child(check(
                    "sr-bar-show-timer",
                    tr(m::TaskSettingsWindow_ShowRecordingTimer),
                    capture.screen_record_show_timer,
                    |c, v| c.screen_record_show_timer = v,
                    false,
                    cx,
                ))
                // `BuildBar()`: the toolbar is laid out again with or without its labels.
                .child(check(
                    "sr-bar-show-labels",
                    tr(m::TaskSettingsWindow_ShowRecordingButtonLabels),
                    capture.screen_record_show_button_labels,
                    |c, v| c.screen_record_show_button_labels = v,
                    true,
                    cx,
                )),
        };

        div()
            .flex()
            .flex_col()
            .child(tabs)
            .child(div().px(px(TAB_CONTENT_PAD_X)).py(px(TAB_CONTENT_MARGIN_Y)).child(body))
    }

    /// Another tab of the Options panel: the bar takes that tab's size (`SizeToContent`), keeping its top left corner.
    fn select_options_tab(&mut self, tab: OptionsTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.options_tab == tab {
            return;
        }
        self.options_tab = tab;
        // A number box of the tab left may have had the focus: the bar takes it back, so Escape still reaches it.
        window.focus(&self.focus, cx);
        self.resize_for_panel(window, cx);
        cx.notify();
    }

    /// A Fluent `TabItem` header (`FontSize = 14`): 48 high, its text 12 px in from each side, in
    /// `TabItemHeaderForegroundSelected` (the base colour) when selected, otherwise `...Unselected` (the base colour at
    /// 0x99) and `...UnselectedPointerOver` (at 0xCC) under the pointer, over a transparent background. The selected one
    /// has the accent line (`TabItemHeaderSelectedPipeFill`, 2 px) under its text, 2 px above its bottom.
    fn fluent_tab(
        &self,
        id: &'static str,
        label: &'static str,
        selected: bool,
        p: &Palette,
        on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let base = p.text_strong;
        let text = if selected { base } else { Rgba8 { a: 0x99, ..base } };
        let hover = Rgba8 { a: 0xCC, ..base };
        // The header is string content, drawn in Inter by the `ContentPresenter` and centred in the whole item as
        // Avalonia rounds it (its line up to whole pixels, the offset to the nearest: 17 px at 16 px down at 100%,
        // where GPUI's centring puts it a pixel higher); the line lies over the item's bottom.
        let scale = sharex_ui::border::scale();
        let line = sharex_ui::layout_round::round_up(TAB_TEXT_SIZE * sharex_ui::fonts::INTER_LINE_HEIGHT, scale);
        let top = sharex_ui::layout_round::center(TAB_HEIGHT, line, scale);
        sharex_ui::content_text(sharex_ui::a11y::button(div().id(id), label))
            .relative()
            .h(px(TAB_HEIGHT))
            .px(px(TAB_PAD_X))
            .pt(px(top))
            .cursor_pointer()
            .text_size(px(TAB_TEXT_SIZE))
            .text_color(hsla(text))
            .when(!selected, |d| d.hover(move |s| s.text_color(hsla(hover))))
            .child(div().h(px(line)).line_height(px(line)).whitespace_nowrap().child(label))
            .when(selected, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(TAB_PAD_X))
                        .right(px(TAB_PAD_X))
                        .bottom(px(2.0))
                        .h(px(2.0))
                        .rounded(px(1.0))
                        .bg(hsla(p.accent)),
                )
            })
            .on_click(on_click)
    }
}

impl Render for ScreenRecorderBarWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        self.sync_option_numbers(window, cx);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let capture = self.draft.borrow().capture.clone();
        let show_labels = capture.screen_record_show_button_labels;
        let can_record = self.error_message.is_none();

        // 24x36 drag grip with SizeAll cursor.
        let grip = div()
            .id("sr-bar-grip")
            .w(px(GRIP_WIDTH))
            .h(px(BUTTON_HEIGHT))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor(size_all())
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |_, window, _| {
                crate::platform::begin_move_drag(window);
            })
            .child(icon(i::GRIP, 16.0, p.text_secondary));

        // Red Record button (#B8323F / #CA3E4B / #A02935).
        let record_btn = div()
            .id("sr-bar-record")
            .flex_none()
            .h(px(BUTTON_HEIGHT))
            .px(px(CONTROL_PAD_X))
            .mx(px(CONTROL_MARGIN))
            .rounded(px(5.0))
            .bg(hsla(RECORD_BG))
            .scaled_border(1.0)
            .border_color(hsla(RECORD_BG))
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_color(hsla(Rgba8::WHITE))
            .when(can_record, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(hsla(RECORD_HOVER)).border_color(hsla(RECORD_HOVER)))
                    .active(|s| s.bg(hsla(RECORD_PRESSED)).border_color(hsla(RECORD_PRESSED)))
                    .on_click(cx.listener(|this, _, window, cx| this.request_record(window, cx)))
            })
            .when(!can_record, |d| d.opacity(0.35))
            .button_tip_if_enabled(can_record, tr(m::ScreenRecorderBar_Record))
            .child(icon(i::CIRCLE, 16.0, Rgba8::WHITE))
            .when(show_labels, |d| {
                d.child(div().whitespace_nowrap().child(tr(m::ScreenRecorderBar_Record)))
            });

        // Start delay split button.
        let delay_enabled = capture.screen_record_start_delay_enabled;
        let delay_tip = format!(
            "{}\n{}",
            tr(m::ScreenRecorderBar_StartDelay),
            if delay_enabled {
                start_delay_label(capture.screen_record_start_delay)
            } else {
                tr(m::ScreenRecorderBar_Off).to_string()
            }
        );
        let start_delay = div()
            .flex()
            .flex_none()
            .items_center()
            .mx(px(CONTROL_MARGIN))
            .child(
                self.render_toggle_button(
                    "sr-bar-delay-toggle",
                    tr(m::ScreenRecorderBar_StartDelay),
                    i::TIMER,
                    delay_enabled,
                    true,
                    show_labels,
                    delay_tip,
                    true,
                    &p,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let c = &mut this.draft.borrow_mut().capture;
                    c.screen_record_start_delay_enabled = !c.screen_record_start_delay_enabled;
                    cx.notify();
                })),
            )
            .child(
                self.render_split_arrow(
                    "sr-bar-delay-arrow",
                    tr(m::ScreenRecorderBar_StartDelay),
                    &p,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, e: &gpui::MouseDownEvent, window, cx| {
                        this.open_start_delay_menu(e.position, window, cx);
                    }),
                ),
            );

        // Sources (System audio, Microphone, Camera) + Cursor + Mouse highlighter (where available, D164/#1535).
        // They take the room the fixed controls leave, and scroll sideways where it is less than they need (a bar held to
        // a narrow screen, #1554), as C#'s `ScrollViewer` with an `Auto` horizontal bar does; Record, Start delay,
        // Options and Close stay in place.
        let inputs_scroll = sharex_ui::focus::keyed_scroll("sr-bar-inputs", window, cx);
        let mut inputs = div()
            .id("sr-bar-inputs")
            .flex()
            .items_center()
            .flex_1()
            .min_w_0()
            .overflow_x_scroll()
            .track_scroll(&inputs_scroll)
            // `VerticalScrollBarVisibility = Disabled`: the wheel doesn't scroll the row up and down.
            .restrict_scroll_to_axis();
        for item in setup_bar_inputs(self.sources.len(), sharex_tools::mouse_highlighter::AVAILABLE) {
            match item {
                SetupBarInput::Source(idx) => {
                    let Some(source) = self.sources.get(idx) else {
                        continue;
                    };
                    let kind = source.kind;
                    let enabled = source.is_enabled(&capture);
                    let interactive = enabled || source.available;
                    let detail = source.tooltip_detail(source.selected_id(&capture));
                    let tip = format!("{}\n{detail}", kind.label());
                    let (toggle_id, arrow_id, panel_id) = match kind {
                        SourceKind::SystemAudio => (
                            "sr-bar-sys-audio-toggle",
                            "sr-bar-sys-audio-arrow",
                            ActivePanel::SystemAudio,
                        ),
                        SourceKind::Microphone => (
                            "sr-bar-mic-toggle",
                            "sr-bar-mic-arrow",
                            ActivePanel::Microphone,
                        ),
                        SourceKind::Camera => {
                            ("sr-bar-cam-toggle", "sr-bar-cam-arrow", ActivePanel::Camera)
                        }
                    };
                    inputs = inputs.child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .mx(px(CONTROL_MARGIN))
                            .child(
                                self.render_toggle_button(
                                    toggle_id,
                                    kind.label(),
                                    kind.icon(),
                                    enabled,
                                    interactive,
                                    show_labels,
                                    tip,
                                    true,
                                    &p,
                                )
                                .when(interactive, |d| {
                                    d.on_click(cx.listener(move |this, _, window, cx| {
                                        let had_error = this.error_message.is_some();
                                        {
                                            let mut d = this.draft.borrow_mut();
                                            if let Some(src) = this.sources.get_mut(idx) {
                                                src.refresh(&d.capture);
                                                let next = !src.is_enabled(&d.capture);
                                                src.set_enabled(&mut d.capture, next && src.available);
                                            }
                                            this.error_message =
                                                validate_sources(&this.sources, &d.capture)
                                                    .map(str::to_string);
                                        }
                                        if had_error != this.error_message.is_some() {
                                            this.resize_for_panel(window, cx);
                                        }
                                        cx.notify();
                                    }))
                                }),
                            )
                            .child(
                                self.render_split_arrow(arrow_id, kind.label(), &p).on_click(
                                    cx.listener(move |this, _, window, cx| {
                                        this.toggle_panel(panel_id, window, cx);
                                    }),
                                ),
                            ),
                    );
                }
                SetupBarInput::Cursor => {
                    let cursor_on = capture.screen_record_show_cursor;
                    inputs = inputs.child(
                        div().flex_none().mx(px(CONTROL_MARGIN)).child(
                            self.render_toggle_button(
                                "sr-bar-cursor",
                                tr(m::ScreenRecorderBar_Cursor),
                                i::POINTER,
                                cursor_on,
                                true,
                                show_labels,
                                tr(m::ScreenRecorderBar_Cursor).to_string(),
                                false,
                                &p,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                let c = &mut this.draft.borrow_mut().capture;
                                c.screen_record_show_cursor = !c.screen_record_show_cursor;
                                cx.notify();
                            })),
                        ),
                    );
                }
                SetupBarInput::Highlighter => {
                    let hl_on = capture.screen_record_mouse_highlighter;
                    inputs = inputs.child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .mx(px(CONTROL_MARGIN))
                            .child(
                                self.render_toggle_button(
                                    "sr-bar-highlighter-toggle",
                                    tr(m::MouseHighlighter),
                                    i::POINTER_CLICK,
                                    hl_on,
                                    true,
                                    show_labels,
                                    tr(m::MouseHighlighter).to_string(),
                                    true,
                                    &p,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let c = &mut this.draft.borrow_mut().capture;
                                    c.screen_record_mouse_highlighter =
                                        !c.screen_record_mouse_highlighter;
                                    cx.notify();
                                })),
                            )
                            .child(
                                self.render_split_arrow(
                                    "sr-bar-highlighter-arrow",
                                    tr(m::MouseHighlighter),
                                    &p,
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_panel(ActivePanel::Highlighter, window, cx);
                                })),
                            ),
                    );
                }
            }
        }

        let inputs = inputs.child(sharex_ui::scroll_bar::horizontal(&inputs_scroll));

        // Options gear button.
        let hover_bg = hsla(p.control_background_hover);
        let options_btn = div()
            .id("sr-bar-options")
            .flex_none()
            .h(px(BUTTON_HEIGHT))
            .px(px(CONTROL_PAD_X))
            .mx(px(CONTROL_MARGIN))
            .rounded(px(5.0))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .bg(hsla(p.control_background))
            .hover(move |s| s.bg(hover_bg))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_color(hsla(p.text))
            .button_tip(tr(m::ScreenRecorderBar_Options))
            .child(icon(i::SETTINGS, 16.0, p.text))
            .when(show_labels, |d| {
                d.child(div().whitespace_nowrap().child(tr(m::ScreenRecorderBar_Options)))
            })
            .on_click(cx.listener(|this, _, window, cx| {
                this.toggle_panel(ActivePanel::Options, window, cx);
            }));

        // Close / Cancel button (28x28).
        let close_btn = div()
            .id("sr-bar-cancel")
            .flex_none()
            .size(px(CLOSE_SIZE))
            .mx(px(CONTROL_MARGIN))
            .rounded(px(4.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .button_tip(tr(m::TaskSettingsWindow_Cancel))
            .child(icon(i::CLOSE, 16.0, p.text))
            .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx)));

        // Every group and button has `Margin="3,2"`: 2 px above and below the 36 px controls.
        let toolbar = div()
            .flex()
            .items_center()
            .py(px(CONTROL_MARGIN_Y))
            .child(grip)
            .child(record_btn)
            .child(start_delay)
            .child(inputs)
            .child(options_btn)
            .child(close_btn);

        let mut root = div()
            .id("screen-recorder-bar")
            .track_focus(&self.focus)
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .text_color(hsla(p.text))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    if this.active_panel.is_some() {
                        this.close_panel(window, cx);
                    } else {
                        this.cancel(window, cx);
                    }
                    cx.stop_propagation();
                }
            }));

        let mut card = div()
            .w_full()
            .p(px(2.0))
            .rounded(px(8.0))
            .bg(hsla(p.background_toolbar))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(toolbar);

        if let Some(error) = &self.error_message {
            card = card.child(
                div()
                    .w_full()
                    .max_w(px(ERROR_MAX_WIDTH))
                    .self_center()
                    .line_height(px(ERROR_LINE))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(hsla(p.text_secondary))
                    .child(error.clone()),
            );
        }

        if let Some(panel) = self.active_panel {
            let panel_title = match panel {
                ActivePanel::SystemAudio => tr(m::ScreenRecorderBar_SystemAudio),
                ActivePanel::Microphone => tr(m::ScreenRecorderBar_Microphone),
                ActivePanel::Camera => tr(m::ScreenRecorderBar_Camera),
                ActivePanel::Highlighter => tr(m::MouseHighlighter),
                ActivePanel::Options => tr(m::ScreenRecorderBar_Options),
            };
            let panel_body: gpui::AnyElement = match panel {
                ActivePanel::SystemAudio | ActivePanel::Microphone | ActivePanel::Camera => {
                    let kind = self.source_kind(panel);
                    let index = self.sources.iter().position(|s| Some(s.kind) == kind).unwrap_or(usize::MAX);
                    self.render_source_panel(index, &p, window, cx)
                }
                ActivePanel::Highlighter => match &self.highlighter_view {
                    Some(view) => view.clone().into_any_element(),
                    None => div().into_any_element(),
                },
                ActivePanel::Options => self.render_options_panel(&p, cx).into_any_element(),
            };
            // A source panel's content scrolls past `PanelScroll.MaxHeight`, from the screen's work area, as its height
            // does. The Mouse highlighter panel's height is still an estimate and the Options panel's isn't held to the
            // screen, so they keep the 380 px they scroll in.
            let max_content = if self.source_kind(panel).is_some() { Self::max_panel_content(window) } else { 380.0 };
            let panel_close = div()
                .id("sr-bar-close-panel")
                .size(px(CLOSE_SIZE))
                .rounded(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .button_tip(tr(m::ActionsToolbarWindow_Close))
                .child(icon(i::CLOSE, 15.0, p.text))
                .on_click(cx.listener(|this, _, window, cx| this.close_panel(window, cx)));

            let scroll_body = div()
                .id("sr-bar-panel-scroll")
                .max_h(px(max_content))
                .overflow_y_scroll()
                .track_scroll(&self.panel_scroll)
                .child(panel_body)
                .vertical_scroll_bar(&self.panel_scroll, cx);

            card = card.child(
                div()
                    .p(px(12.0))
                    .rounded(px(6.0))
                    .bg(hsla(p.background_panel))
                    .scaled_border(1.0)
                    .border_color(hsla(p.border))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(panel_title))
                            .child(panel_close),
                    )
                    .child(scroll_body),
            );
        }

        root = root.child(card);
        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox_state(name: &str) -> crate::state::AppState {
        let dir = crate::test_support::temp_dir(name);
        crate::state::AppState::load(sharex_core::paths::AppPaths { personal_folder: dir, portable: false, sandbox: true })
    }

    #[test]
    fn setup_bar_settings_commit_writes_default_and_hotkey_overrides() {
        let mut state = sandbox_state("setup-bar-commit-default");
        let mut recording = state.config.default_task_settings.clone();
        let mut draft = ScreenRecorderBarSettings::from_task_settings(&recording);
        draft.capture.screen_record_fps = 60;
        draft.capture.screen_record_system_audio = false;
        draft.capture.screen_record_microphone = true;
        draft.capture.screen_record_microphone_gain = 1.75;
        draft.capture.screen_record_show_button_labels = true;
        draft.mouse_highlighter.radius = 42;

        draft.commit(&mut recording, &mut state);

        let default_task = &state.config.default_task_settings;
        assert_eq!(recording.capture().screen_record_fps, 60);
        assert_eq!(default_task.capture().screen_record_fps, 60);
        assert!(!default_task.capture().screen_record_system_audio);
        assert!(default_task.capture().screen_record_microphone);
        assert_eq!(default_task.capture().screen_record_microphone_gain, 1.75);
        assert!(default_task.capture().screen_record_show_button_labels);
        assert_eq!(default_task.tools().mouse_highlighter_options.radius, 42);
    }

    #[test]
    fn setup_bar_settings_commit_writes_the_hotkey_the_recording_came_from() {
        let mut state = sandbox_state("setup-bar-commit-hotkey");
        state.hotkeys.hotkeys.clear();
        for fps in [24, 30] {
            let mut hotkey = sharex_core::settings::HotkeySettings::default();
            hotkey.task_settings.job = sharex_core::HotkeyType::ScreenRecorder;
            hotkey.task_settings.use_default_capture_settings = false;
            hotkey.task_settings.capture_settings.get_or_insert_with(Default::default).screen_record_fps = fps;
            state.hotkeys.hotkeys.push(hotkey);
        }
        // Recording from the second hotkey, the same job and description as the first.
        let mut recording = state.hotkeys.hotkeys[1].task_settings.clone();
        let mut draft = ScreenRecorderBarSettings::from_task_settings(&recording);
        draft.capture.screen_record_fps = 60;
        // As a GIF by FFmpeg changes its copy before the bar opens.
        recording.capture_settings.as_mut().unwrap().screen_record_two_pass_encoding = true;

        draft.commit(&mut recording, &mut state);

        assert_eq!(state.hotkeys.hotkeys[0].task_settings.capture().screen_record_fps, 24);
        assert_eq!(state.hotkeys.hotkeys[1].task_settings.capture().screen_record_fps, 60);
    }

    #[test]
    fn position_near_region_places_above_or_inside_top_edge_and_clamps() {
        let work = Rect::new(0, 0, 1920, 1080);
        // Plenty of room above.
        let region = PixelRect::new(400, 300, 600, 400);
        let pos = position_near_region(region, (500.0, 46.0), work, 1.0);
        assert_eq!(pos, (450, 300 - 46 - 8));

        // Region at top of screen: places bar just inside top edge.
        let top_region = PixelRect::new(400, 0, 600, 400);
        let pos_top = position_near_region(top_region, (500.0, 46.0), work, 1.0);
        assert_eq!(pos_top, (450, 8));

        // Region near right edge: clamped into work area.
        let right_region = PixelRect::new(1700, 300, 220, 200);
        let pos_right = position_near_region(right_region, (500.0, 46.0), work, 1.0);
        assert_eq!(pos_right.0, 1920 - 500);
    }

    #[test]
    fn source_state_sorts_devices_preserves_disconnected_and_validates() {
        let mut src = SourceState::new(SourceKind::Microphone);
        let mut cap = TaskSettingsCapture {
            screen_record_microphone: true,
            screen_record_microphone_device_id: "missing-id".into(),
            ..TaskSettingsCapture::default()
        };

        src.refresh_from(
            "missing-id",
            vec![
                DeviceChoice { id: "b".into(), name: "Zeta Mic".into() },
                DeviceChoice { id: "a".into(), name: "Alpha Mic".into() },
            ],
            Some("Alpha Mic".into()),
        );
        assert!(!src.available);
        assert!(validate_sources(&[src.clone()], &cap).is_some());

        let choices = src.choices("missing-id");
        assert_eq!(choices[0].id, "");
        assert_eq!(choices[1].name, "Alpha Mic");
        assert_eq!(choices[2].name, "Zeta Mic");
        assert_eq!(choices[3].id, "missing-id");

        // Switching to default makes it available.
        cap.screen_record_microphone_device_id.clear();
        src.refresh_from("", src.devices.clone(), Some("Alpha Mic".into()));
        assert!(src.available);
        assert!(validate_sources(&[src], &cap).is_none());
    }

    #[test]
    fn camera_preview_layout_places_overlay_in_chosen_corner() {
        let cap = TaskSettingsCapture {
            screen_record_camera_position: CameraOverlayPosition::TopLeft,
            screen_record_camera_shape: CameraOverlayShape::Circle,
            screen_record_camera_width_percent: 25,
            screen_record_camera_margin: 20,
            ..TaskSettingsCapture::default()
        };

        let layout =
            CameraPreviewLayout::compute(&cap, PixelRect::new(0, 0, 1000, 500), (200.0, 100.0))
                .expect("valid layout");
        assert!(layout.is_circle);
        assert!((layout.camera.2 - layout.camera.3).abs() < 0.01);
        assert!((layout.camera.0 - (layout.screen.0 + 4.0)).abs() < 0.01);
        assert!((layout.camera.1 - (layout.screen.1 + 4.0)).abs() < 0.01);
    }

    #[test]
    fn estimated_bar_height_expands_for_error_banner() {
        assert_eq!(estimated_bar_height(None, false), 46.0);
        // C#'s bar with the error line was 70 px high on Windows at 100% (46 + 6 spacing + an 18 px line).
        assert_eq!(estimated_bar_height(None, true), 70.0);
        assert!(estimated_bar_height(Some(ActivePanel::Options), true) > estimated_bar_height(Some(ActivePanel::Options), false));
    }

    /// C#'s bar with the Options panel open (Windows, 100%): 344 x 312 for a GIF on the Recording tab and 296 on the
    /// Bar tab. The native recorder adds the bitrate row (40 + 10); the error line adds 6 + 18 as it does without it.
    #[test]
    fn the_options_panel_is_as_high_as_its_rows() {
        assert_eq!(options_bar_height(OptionsTab::Recording, true, false, false), 312.0);
        assert_eq!(options_bar_height(OptionsTab::Recording, true, true, false), 312.0);
        assert_eq!(options_bar_height(OptionsTab::Bar, true, false, false), 296.0);
        assert_eq!(options_bar_height(OptionsTab::Recording, false, false, false), 312.0);
        assert_eq!(options_bar_height(OptionsTab::Recording, false, true, false), 362.0);
        assert_eq!(options_bar_height(OptionsTab::Recording, false, true, true), 386.0);
    }

    /// The panel keeps the toolbar's width when its rows fit in it (344 for the GIF bar, as C#'s), and is wider only
    /// when a label needs it.
    #[test]
    fn the_options_panel_needs_no_more_than_its_rows() {
        english();
        let meter = estimate();
        // The estimate (8 px a character) is wider than Inter, so these are upper bounds of what the font gives.
        let recording = options_panel_width(OptionsTab::Recording, true, false, &meter);
        let bar = options_panel_width(OptionsTab::Bar, true, false, &meter);
        assert!(recording > OPTIONS_PANEL_FRAME_X + OPTION_LABEL_GAP + OPTION_NUMBER_WIDTH);
        assert!(bar > OPTIONS_PANEL_FRAME_X + 28.0);
        // The row of the longest label ("Duration (seconds):", 19 characters) decides the Recording tab.
        let duration = (estimated_text_width(tr(m::TaskSettingsWindow_DurationSeconds), LABEL_SIZE).ceil()
            + OPTION_LABEL_GAP
            + OPTION_NUMBER_WIDTH
            + OPTIONS_PANEL_FRAME_X)
            .ceil();
        assert_eq!(recording, duration);
    }

    /// `NumericUpDown` shows `Value.ToString()`: the duration (a `float`) of 3 is `3`, not `3.0`, and steps by 0.1;
    /// the FPS boxes take whole numbers and stop at their ends.
    #[test]
    fn the_option_numbers_show_and_step_as_csharps_do() {
        let capture = TaskSettingsCapture::default();
        let mut duration = OptionNumber::Duration.number_box(&capture, false);
        assert_eq!(duration.text(), "3");
        assert_eq!(duration.spin(true, Decimal::from_f64(0.1)).map(|(_, t)| t), Some("3.1".to_string()));
        let mut fps = OptionNumber::GifFps.number_box(&capture, false);
        assert_eq!(fps.text(), "15");
        let mut c = capture.clone();
        OptionNumber::GifFps.set(&mut c, 30.0);
        let mut top = OptionNumber::GifFps.number_box(&c, false);
        assert!(!top.can_spin(true));
        assert!(OptionNumber::GifFps.number_box(&c, true).can_spin(true));
        assert_eq!(fps.typed("20.7"), Some(20.7));
        OptionNumber::GifFps.set(&mut c, 20.7);
        assert_eq!(c.gif_fps, 20);
        assert_eq!(top.spin(false, Decimal::from_f64(1.0)).map(|(v, _)| v), Some(29.0));
        // A setting outside the box's range (Task settings take a duration of 0, dev mode a GIF FPS of 60) shows the
        // end it is clamped to, exactly, and stays there when the bar draws with the setting unchanged.
        let mut outside = capture.clone();
        outside.screen_record_duration = 0.0;
        OptionNumber::GifFps.set(&mut outside, 60.0);
        let mut low = OptionNumber::Duration.number_box(&outside, false);
        assert_eq!(low.text(), "0.1");
        assert_eq!(low.render(0.0, false), None);
        let mut high = OptionNumber::GifFps.number_box(&outside, false);
        assert_eq!(high.text(), "30");
        assert_eq!(high.render(60.0, false), None);
        assert_eq!(OptionNumber::rows(true, true), &[OptionNumber::GifFps]);
        assert_eq!(OptionNumber::rows(false, true), &[OptionNumber::Fps, OptionNumber::Bitrate]);
        assert_eq!(OptionNumber::rows(false, false), &[OptionNumber::Fps]);
    }

    /// C#'s bar with a source panel open (Windows, 100%, Segoe UI's 18 and 16 px lines), 566 wide: System audio and
    /// Microphone 242 high, Camera 600 on Overlay and 324 on Capture. The error line adds 6 + 18.
    #[test]
    fn the_source_panels_are_as_high_as_their_content() {
        let lines = PanelLines { label: 18.0, hint: 16.0 };
        let height = |kind, tab| source_bar_height(kind, tab, lines, f32::MAX, false);
        assert_eq!(height(SourceKind::SystemAudio, CameraTab::Overlay), 242.0);
        assert_eq!(height(SourceKind::Microphone, CameraTab::Capture), 242.0);
        assert_eq!(height(SourceKind::Camera, CameraTab::Overlay), 600.0);
        assert_eq!(height(SourceKind::Camera, CameraTab::Capture), 324.0);
        assert_eq!(source_bar_height(SourceKind::Camera, CameraTab::Overlay, lines, f32::MAX, true), 624.0);
        assert_eq!(estimated_bar_height(Some(ActivePanel::Camera), false), 600.0);
        // The content scrolls in what the screen leaves it: 882 on a 1080 px screen with a 48 px taskbar, never less
        // than 100.
        assert_eq!(panel_max_content(1032.0), 882.0);
        assert_eq!(panel_max_content(200.0), 100.0);
        assert_eq!(source_bar_height(SourceKind::Camera, CameraTab::Overlay, lines, 100.0, false), 46.0 + PANEL_CHROME + 100.0);
    }

    /// The Camera panel's boxes: Width 5 to 50, Margin 0 to 1000 and FPS 1 to 60, each stepping by 1
    /// (`BuildCameraPanel`); they are made with the Camera panel, as the Options panel's are with it.
    #[test]
    fn the_camera_numbers_take_csharps_ranges() {
        let capture = TaskSettingsCapture::default();
        let mut margin = OptionNumber::CameraMargin.number_box(&capture, false);
        assert_eq!(margin.text(), "20");
        assert_eq!(margin.spin(true, Decimal::from_f64(1.0)), Some((21.0, "21".to_string())));
        let mut c = capture.clone();
        OptionNumber::CameraWidth.set(&mut c, 50.0);
        OptionNumber::CameraFps.set(&mut c, 1.0);
        assert_eq!((c.screen_record_camera_width_percent, c.screen_record_camera_fps), (50, 1));
        assert!(!OptionNumber::CameraWidth.number_box(&c, false).can_spin(true));
        assert!(!OptionNumber::CameraFps.number_box(&c, false).can_spin(false));
        assert_eq!(OptionNumber::CameraMargin.range(false), (0.0, 1000.0, 1.0));
        assert_eq!(
            OptionNumber::for_panel(ActivePanel::Camera, false, true),
            vec![OptionNumber::CameraWidth, OptionNumber::CameraMargin, OptionNumber::CameraFps]
        );
        assert_eq!(OptionNumber::for_panel(ActivePanel::Options, true, true), vec![OptionNumber::GifFps, OptionNumber::Duration]);
        assert!(OptionNumber::for_panel(ActivePanel::Microphone, false, true).is_empty());
    }

    #[test]
    fn off_toggles_take_fluents_base_low_over_the_bar() {
        // Measured on the C# bar (dark theme, Windows 100%): an unchecked toggle is #4E4E4E with a #393939 edge.
        let dark = OffToggleColors::new(&Palette::dark());
        assert_eq!(dark.background, Rgba8::rgb(0x4E4E4E));
        assert_eq!(dark.edge, Rgba8::rgb(0x383838));
        assert_eq!(dark.hover, Rgba8::rgb(0x383838));
        // Its icon is white (#FFFFFF on the C# bar), not the theme's text colour.
        assert_eq!(dark.foreground, Rgba8::WHITE);
        // Light: the base is black over the bar's #FDFDFD.
        let light = OffToggleColors::new(&Palette::light());
        assert_eq!(light.background, Rgba8::rgb(0xCACACA));
    }

    #[test]
    fn start_delay_labels_cover_1_to_5_and_custom() {
        assert!(!start_delay_label(1.0).is_empty());
        assert!(!start_delay_label(5.0).is_empty());
        let sep = sharex_core::locale::decimal_separator();
        assert!(start_delay_label(2.5).starts_with(&format!("2{sep}5 ")));
    }

    #[test]
    fn setup_bar_hides_mouse_highlighter_when_backend_unavailable() {
        assert_eq!(
            setup_bar_inputs(3, true),
            vec![
                SetupBarInput::Source(0),
                SetupBarInput::Source(1),
                SetupBarInput::Source(2),
                SetupBarInput::Cursor,
                SetupBarInput::Highlighter,
            ]
        );
        assert_eq!(
            setup_bar_inputs(3, false),
            vec![
                SetupBarInput::Source(0),
                SetupBarInput::Source(1),
                SetupBarInput::Source(2),
                SetupBarInput::Cursor,
            ]
        );
        assert_eq!(setup_bar_inputs(0, false), vec![SetupBarInput::Cursor]);

        english();
        for (native, gif, show_labels, highlighter) in all_bar_cases() {
            let controls = bar_control_widths(native, gif, show_labels, highlighter, &estimate());
            // The bar shows what `render` shows: the sources a native video recording has (System audio, Microphone,
            // Camera), or just the camera of a GIF, with Cursor and the highlighter from `setup_bar_inputs`, between
            // the grip, Record and Start delay in front and Options and Close behind.
            let sources = if native && !gif { 3 } else { usize::from(native) };
            let inputs = setup_bar_inputs(sources, highlighter);
            assert_eq!(controls.len(), 5 + inputs.len(), "{native} {gif} {show_labels} {highlighter}");
            // Each control has room for its icon and margins, and the bar for all of them and the card.
            assert!(controls.iter().all(|w| *w >= GRIP_WIDTH), "{native} {gif} {show_labels} {highlighter}: {controls:?}");
            let estimate = estimated_bar_width(native, gif, show_labels, highlighter, &estimate());
            assert!(estimate > GRIP_WIDTH * controls.len() as f32, "{native} {gif} {show_labels} {highlighter}: {estimate}");
        }
    }

    /// The tests that read `tr()` run in English, as the other tests do.
    fn english() {
        sharex_l10n::set_language("en");
    }

    /// The widths with no font to measure with: the estimate, which the tests can check without a window.
    fn estimate() -> TextMeter<'static> {
        TextMeter::estimate_only()
    }

    /// A bar dragged from a wide screen to a narrow one takes the narrow screen's maximum (C# `ClampToScreen` on
    /// `PositionChanged`, `MaxWidth = max(280, work / scale - 16)`), and takes its content width again on the way back.
    #[test]
    fn a_bar_moved_to_a_narrower_screen_takes_that_screens_width() {
        // 1262 px of controls, opened on 1920 px at 1.0, dragged to a 1366 px screen at 1.0 and to 1280 px at 2.0.
        assert_eq!(refit_width(1262.0, 1262.0, 1366, 1.0), None);
        assert_eq!(refit_width(1262.0, 1262.0, 1280, 1.0), None);
        assert_eq!(refit_width(1262.0, 1262.0, 1024, 1.0), Some(1008.0));
        assert_eq!(refit_width(1262.0, 1262.0, 1280, 2.0), Some(624.0));
        // A narrow screen's bar dragged back to the wide one gets its content width again.
        assert_eq!(refit_width(624.0, 1262.0, 1920, 1.0), Some(1262.0));
        // A screen narrower than the 280 floor gives the floor.
        assert_eq!(refit_width(1262.0, 1262.0, 200, 1.0), Some(280.0));
    }

    /// A move inside a screen, a drag that goes on, and the bar the resize just made all ask for nothing, so the resize
    /// can't loop and the bar isn't fought over while it is dragged. A window's whole-pixel size is within a pixel.
    #[test]
    fn a_bar_that_fits_where_it_is_isnt_resized() {
        assert_eq!(refit_width(1008.0, 1262.0, 1024, 1.0), None);
        assert_eq!(refit_width(1008.4, 1262.0, 1024, 1.0), None);
        assert_eq!(refit_width(624.0, 1262.0, 1280, 2.0), None);
        // 1520 logical px at 1.25 is 1900 device px; a window a device pixel wider reports 1520.8 and is within a pixel.
        assert_eq!(refit_width(1520.0, 2000.0, 1920, 1.25), None);
        assert_eq!(refit_width(1520.8, 2000.0, 1920, 1.25), None);
        // The width after one refit is stable: asking again is the same as not moving.
        let first = refit_width(1262.0, 1262.0, 1024, 1.0).unwrap();
        assert_eq!(refit_width(first, 1262.0, 1024, 1.0), None);
        // A panel that makes the content narrower than the screen's maximum is kept as it is.
        assert_eq!(refit_width(380.0, 380.0, 1920, 1.0), None);
    }

    #[test]
    fn the_bar_never_opens_wider_than_the_work_area_less_16_px() {
        // A 1366 px wide screen: C# keeps 8 px at each edge (`Math.Max(280, work.Width / scaling - 16)`); a narrower
        // bar is not changed.
        assert_eq!(fit_width(1500.0, 1366, 1.0), 1350.0);
        assert_eq!(fit_width(860.0, 1366, 1.0), 860.0);
        // The work area is in pixels, the bar in logical pixels: 1280 px at 2x is 640 logical px, and 624 with the margin.
        assert_eq!(fit_width(860.0, 1280, 2.0), 624.0);
        assert_eq!(fit_width(500.0, 1280, 2.0), 500.0);
        // A fractional scale rounds down, so the window in pixels (width * scale, rounded up) still fits.
        let fitted = fit_width(2000.0, 1920, 1.25);
        assert_eq!(fitted, 1520.0);
        assert!((fitted * 1.25).ceil() as i32 <= 1920 - 20);
        // Never narrower than 280, however small the screen.
        assert_eq!(fit_width(860.0, 200, 1.0), 280.0);
        assert_eq!(fit_width(860.0, 500, 2.0), 280.0);
        assert_eq!(fit_width(860.0, 600, 2.0), 284.0);
        assert_eq!(fit_width(250.0, 200, 1.0), 250.0);
        // Nonsense scale is treated as 0.5 as `clamp_to_work_area` does.
        assert_eq!(fit_width(5000.0, 1000, 0.0), 1984.0);
    }

    /// The width of the English labels in Inter Regular at 13 px (and On and Off at 11 px) as the font's advances add
    /// up (fontTools, `crates/sharex-ui/assets/fonts/Inter-Regular.ttf`), rounded up; GPUI's shaped width is this
    /// less kerning.
    const INTER_WIDTHS: &[(&str, f32, f32)] = &[
        ("Record", 13.0, 43.8),
        ("Start delay", 13.0, 66.87),
        ("System audio", 13.0, 83.37),
        ("Microphone", 13.0, 73.03),
        ("Camera", 13.0, 47.83),
        ("Cursor", 13.0, 41.23),
        ("Mouse highlighter", 13.0, 110.17),
        ("Options", 13.0, 47.79),
        ("On", 11.0, 14.81),
        ("Off", 11.0, 16.31),
    ];

    #[test]
    fn the_estimate_is_no_narrower_than_the_bundled_font_it_stands_in_for() {
        // 6.5 px a character (the first estimate) is 39 px for Camera, which is 47.8 in Inter (#1554).
        for &(text, size, real) in INTER_WIDTHS.iter().filter(|w| w.1 == LABEL_SIZE) {
            let estimated = estimated_text_width(text, size);
            assert!(estimated >= real, "{text}: estimated {estimated}, Inter {real}");
            // And not absurdly wide: under 1.5x.
            assert!(estimated < real * 1.5, "{text}: estimated {estimated}, Inter {real}");
        }
        // The state text is the wider of On and Off.
        let state = |f: &dyn Fn(&str) -> f32| f("On").max(f("Off"));
        let real = state(&|t| INTER_WIDTHS.iter().find(|w| w.0 == t).unwrap().2);
        let estimated = state(&|t| estimated_text_width(t, STATE_SIZE));
        assert!(estimated >= real && estimated < real * 1.5, "On or Off: estimated {estimated}, Inter {real}");
        // The labels the bar shows are these texts.
        english();
        for (key, text) in [
            (m::ScreenRecorderBar_Record, "Record"),
            (m::ScreenRecorderBar_StartDelay, "Start delay"),
            (m::ScreenRecorderBar_SystemAudio, "System audio"),
            (m::ScreenRecorderBar_Microphone, "Microphone"),
            (m::ScreenRecorderBar_Camera, "Camera"),
            (m::ScreenRecorderBar_Cursor, "Cursor"),
            (m::MouseHighlighter, "Mouse highlighter"),
            (m::ScreenRecorderBar_Options, "Options"),
            (m::ScreenRecorderBar_On, "On"),
            (m::ScreenRecorderBar_Off, "Off"),
        ] {
            assert_eq!(tr(key), text);
        }
    }

    #[test]
    fn the_bar_with_every_label_is_as_wide_as_inter_makes_it() {
        english();
        // A native video bar with labels and the highlighter: grip 24, then each button (icon 16, 2 x 10 padding, 2
        // border, 2 x 3 margin, gap 6, label, gap 6, the wider of On and Off), the split arrows' 30, Close 34, frame 6.
        // With the real widths it adds up to 1262 (Sofia's measure); the estimate is no narrower.
        let widths = |size: f32, text: &str| INTER_WIDTHS.iter().find(|w| w.0 == text && w.1 == size).unwrap().2.ceil();
        let on_off = widths(11.0, "On").max(widths(11.0, "Off"));
        let button = |label: &str, state: bool, split: bool| {
            44.0 + 6.0 + widths(13.0, label) + if state { 6.0 + on_off } else { 0.0 } + if split { ARROW_MIN_WIDTH } else { 0.0 }
        };
        let real = GRIP_WIDTH
            + button("Record", false, false)
            + button("Start delay", true, true)
            + button("System audio", true, true)
            + button("Microphone", true, true)
            + button("Camera", true, true)
            + button("Cursor", true, false)
            + button("Mouse highlighter", true, true)
            + button("Options", false, false)
            + 34.0
            + CARD_FRAME;
        assert!(real > 1236.5, "{real}");
        assert!(estimated_bar_width(true, false, true, true, &estimate()) >= real);
    }

    #[test]
    fn the_measured_width_is_used_and_rounded_up_and_the_estimate_stands_in_without_a_font() {
        let measured = TextMeter { measure: Some(Box::new(|text, size, _| text.chars().count() as f32 * size / 2.0 + 0.2)) };
        assert_eq!(measured.width("Record", 13.0), 6.0 * 6.5 + 1.0);
        assert_eq!(measured.width("", 13.0), 0.0);
        // A measure with no answer (no font) is the estimate, rounded up.
        let none = TextMeter { measure: Some(Box::new(|_, _, _| 0.0)) };
        assert_eq!(none.width("Record", 13.0), estimated_text_width("Record", 13.0).ceil());
        assert_eq!(estimate().width("Record", 13.0), 48.0);
        // The estimated bar is wider than a bar of measured widths that are all narrower.
        english();
        let narrow = TextMeter { measure: Some(Box::new(|_, _, _| 10.0)) };
        assert!(estimated_bar_width(true, false, true, true, &narrow) < estimated_bar_width(true, false, true, true, &estimate()));
        // Without labels no text is measured: a measure that fails the test if it is called.
        let never = TextMeter { measure: Some(Box::new(|text, _, _| panic!("measured {text}"))) };
        assert_eq!(estimated_bar_width(true, false, false, false, &never), 492.0);
    }

    #[test]
    fn only_full_width_characters_count_a_full_em() {
        assert_eq!(estimated_text_width("Record", 13.0), 6.0 * 8.0);
        // Accented Latin, Cyrillic and Greek are as wide as ASCII.
        assert_eq!(estimated_text_width("Enregistrer é à ü", 13.0), 17.0 * 8.0);
        assert_eq!(estimated_text_width("Запись Εγγραφή", 13.0), 14.0 * 8.0);
        // CJK, Hangul and full-width forms are 1 em: 13 px at 13 px (Noto Sans CJK gives 13.0 for an ideograph).
        assert_eq!(estimated_text_width("録画", 13.0), 26.0);
        assert_eq!(estimated_text_width("녹화", 13.0), 26.0);
        assert_eq!(estimated_text_width("录制", 13.0), 26.0);
        assert_eq!(estimated_text_width("ＯＮ", 11.0), 22.0);
    }

    fn all_bar_cases() -> Vec<(bool, bool, bool, bool)> {
        let mut cases = Vec::new();
        for (native, gif) in [(true, false), (true, true), (false, false)] {
            for show_labels in [false, true] {
                for highlighter in [false, true] {
                    cases.push((native, gif, show_labels, highlighter));
                }
            }
        }
        cases
    }

    #[test]
    fn the_bar_is_wide_enough_for_the_controls_it_shows() {
        english();
        // #1554: a native video bar without labels or the highlighter (macOS) opened at 440 px; its controls add up to
        // more: grip 24, Record 44, Start delay 74, three sources 222, Cursor 44, Options 44, Close 34, frame 6.
        assert_eq!(estimated_bar_width(true, false, false, false, &estimate()), 492.0);
        assert!(estimated_bar_width(true, false, false, false, &estimate()) > 440.0);
        // Never narrower than the widths it opened at before (Windows).
        for (native, gif, labels, highlighter, before) in [
            (true, false, false, true, 500.0),
            (true, true, false, true, 380.0),
            (false, false, false, true, 320.0),
            (true, false, true, true, 860.0),
            (true, true, true, true, 640.0),
            (false, false, true, true, 540.0),
            (true, false, true, false, 740.0),
            (true, true, true, false, 580.0),
            (false, false, true, false, 500.0),
            (true, false, false, false, 440.0),
            (true, true, false, false, 320.0),
            (false, false, false, false, 270.0),
        ] {
            assert!(estimated_bar_width(native, gif, labels, highlighter, &estimate()) >= before, "{native} {gif} {labels} {highlighter}");
        }
    }

    #[test]
    fn each_control_makes_the_bar_wider() {
        english();
        for (native, gif, show_labels, _) in all_bar_cases() {
            // The highlighter, labels, and more sources each add width.
            assert!(estimated_bar_width(native, gif, show_labels, false, &estimate()) < estimated_bar_width(native, gif, show_labels, true, &estimate()));
        }
        for (native, gif, highlighter) in [(true, false, false), (true, true, false), (false, false, true), (true, false, true)] {
            assert!(estimated_bar_width(native, gif, false, highlighter, &estimate()) < estimated_bar_width(native, gif, true, highlighter, &estimate()));
        }
        assert!(estimated_bar_width(true, true, false, false, &estimate()) < estimated_bar_width(true, false, false, false, &estimate()));
        assert!(estimated_bar_width(false, false, false, false, &estimate()) < estimated_bar_width(true, true, false, false, &estimate()));
    }
}
