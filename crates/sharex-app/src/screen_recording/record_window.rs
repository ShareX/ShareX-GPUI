//! Live screen recording control bar & 1px region border (`ScreenRecordWindow.axaml(.cs)`).

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use sharex_ui::tooltip::{TipOn, TooltipStyle};
use super::bar_tip::{self, BarTip, TipPlacement, TippedBar};
use super::record_tray::{RecordTray, RecordTrayCommand, RecordTrayImage, PROGRESS_FILL};
use crate::tray::ToolTrayIcon;
use sharex_ui::flyout::FlyoutEntry;
use super::region_border::{
    match_layer_monitor, monitor_local_border_rect, paint_dashed_rect, BorderAccent, LayerMonitor,
    BORDER_PIXELS, GOLDENROD, RECORDING_RED,
};
use crate::actions_toolbar::{self, Rect};
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, size, App, AppContext, Bounds, Context,
    CursorStyle, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement, MouseButton,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, WindowBackgroundAppearance, WindowBounds,
    WindowHandle, WindowKind, WindowOptions,
};
use sharex_icons::app as i;
use sharex_l10n::{screen_capture as sc, tr};
use sharex_record::PixelRect;
use sharex_theme::Palette;
use sharex_ui::cursor::size_all;
use sharex_ui::{hsla, icon, Theme};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Layout constants matching `ScreenRecordWindow.axaml(.cs)` 1:1.
pub const TOOLBAR_GAP_PIXELS: i32 = 3;
pub const TIMER_WIDTH: f32 = 112.0;
pub const ACTION_BUTTON_WIDTH: f32 = 86.0;
pub const COMPACT_ACTION_BUTTON_WIDTH: f32 = 40.0;
pub const ACTION_BUTTON_COUNT: usize = 4;
pub const TOOLBAR_WIDTH: f32 = 461.0;
pub const TOOLBAR_HEIGHT: f32 = 42.0;
/// Each action button's place in the bar, from the left.
const START: usize = 0;
const PAUSE: usize = 1;
const RESTART: usize = 2;
const ABORT: usize = 3;
/// A tooltip's corner radius ([`TooltipStyle::theme`]).
const TIP_RADIUS: f32 = 5.0;

/// High-level recording lifecycle status (`ScreenRecordingStatus`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScreenRecordingStatus {
    #[default]
    Waiting,
    Working,
    Recording,
    Paused,
    Stopped,
    Aborted,
}

/// State transitions pushed from the recorder runner into the control window (`ScreenRecordState`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenRecordState {
    Waiting,
    BeforeStart,
    AfterStart,
    AfterRecordingStart,
    RecordingEnd,
    Encoding,
}

/// Side-effect commands emitted by [`RecordControlState`] for the active recording session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordControlAction {
    /// Wake the countdown/waiting gate so recording starts immediately.
    WakeGate,
    /// Request a graceful stop of the active recorder.
    Stop,
    /// Pause the native in-process recorder without tearing down the encoder.
    Pause,
    /// Resume the native in-process recorder, optionally retargeting to a moved region.
    Resume(Option<PixelRect>),
    /// The region was dragged to a new place before the recording started, or while it is paused: what the countdown
    /// and a restart record from then on.
    MoveRegion(PixelRect),
    /// Abort and discard the active recording.
    Abort,
    /// Abort the active segment and restart recording from scratch.
    Restart,
}

/// Computes the compact toolbar width matching `ScreenRecordWindow.CurrentToolbarWidth`.
pub fn current_toolbar_width(show_timer: bool, show_button_labels: bool) -> f32 {
    let timer = if show_timer { TIMER_WIDTH } else { 0.0 };
    let label_reduction = if show_button_labels {
        0.0
    } else {
        (ACTION_BUTTON_WIDTH - COMPACT_ACTION_BUTTON_WIDTH) * ACTION_BUTTON_COUNT as f32
    };
    TOOLBAR_WIDTH - TIMER_WIDTH + timer - label_reduction
}

/// Computes the displayed toolbar width, expanding back to `461.0` while the inline abort
/// confirmation bar is visible (`ScreenRecordWindow.DisplayedToolbarWidth`).
pub fn displayed_toolbar_width(
    show_timer: bool,
    show_button_labels: bool,
    abort_confirmation_visible: bool,
) -> f32 {
    if abort_confirmation_visible {
        TOOLBAR_WIDTH
    } else {
        current_toolbar_width(show_timer, show_button_labels)
    }
}

/// Formats a recording duration as `mm:ss:ff` (centiseconds), as `value.ToString("mm\\:ss\\:ff")` does, except that
/// the minutes keep counting past an hour where .NET's `mm` starts again at 0.
pub fn format_timer(duration: Duration) -> String {
    let total_cs = (duration.as_millis() / 10) as u64;
    let cs = total_cs % 100;
    let total_secs = total_cs / 100;
    let secs = total_secs % 60;
    let mins = total_secs / 60;
    format!("{mins:02}:{secs:02}:{cs:02}")
}

/// Pure geometry layout for `ScreenRecordWindow` (`ConfigureGeometry` in `ScreenRecordWindow.axaml.cs`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RecordWindowGeometry {
    pub window_origin_px: (i32, i32),
    pub window_width_logical: f32,
    pub window_height_logical: f32,
    pub frame_left_px: i32,
    pub frame_top_px: i32,
    pub frame_width_px: i32,
    pub frame_height_px: i32,
    pub toolbar_left_px: i32,
    pub toolbar_top_px: i32,
    pub toolbar_width_px: i32,
    pub toolbar_height_px: i32,
    pub toolbar_above: bool,
    pub scale: f32,
    /// Where the buttons' tooltips go, in desktop pixels, while the bar has any.
    pub tips: Option<TipPlacement>,
}

/// The action button at `index` in a bar without button labels: where it starts in the bar and its width, in pixels.
/// The buttons end at the bar's 1px border, with 1px between them.
fn compact_button(index: usize, toolbar_width_px: i32, scale: f32) -> (i32, i32) {
    let after = (ACTION_BUTTON_COUNT - index) as f32;
    let from_right = 1.0 + after * COMPACT_ACTION_BUTTON_WIDTH + (after - 1.0);
    (toolbar_width_px - (from_right * scale).round() as i32, (COMPACT_ACTION_BUTTON_WIDTH * scale).round() as i32)
}

/// A tooltip's `size` in whole pixels at `scale`.
fn tip_pixels(size: (f32, f32), scale: f32) -> (i32, i32) {
    ((size.0 * scale - 1e-3).ceil() as i32, (size.1 * scale - 1e-3).ceil() as i32)
}

impl RecordWindowGeometry {
    /// `largest_tip` is the logical size the largest of the buttons' tooltips needs, for a bar that has them.
    pub fn compute(
        region: PixelRect,
        toolbar_logical_width: f32,
        work_area: Option<Rect>,
        scale: f32,
        largest_tip: Option<(f32, f32)>,
    ) -> Self {
        let mut geometry = Self::compute_in_pixels(region, toolbar_logical_width, work_area, scale);
        if let Some(largest) = largest_tip {
            let bar = geometry.toolbar_rect();
            // The screen the bar is on, which a region across two screens needn't start on.
            let middle = (bar.x + bar.width / 2, bar.y + bar.height / 2);
            let area = super::region_border::desktop_screen_at(middle).map(|(work, _)| work).or(work_area);
            geometry = geometry.with_tip_room(largest, area);
        }
        if crate::sys::WINDOWS_PLACED_IN_POINTS {
            geometry.on_whole_points()
        } else {
            geometry
        }
    }

    /// The layout in desktop pixels, as C# computes it.
    fn compute_in_pixels(
        region: PixelRect,
        toolbar_logical_width: f32,
        work_area: Option<Rect>,
        scale: f32,
    ) -> Self {
        let scale = scale.max(0.5);
        let frame_width_px = region.width as i32 + BORDER_PIXELS * 2;
        let frame_height_px = region.height as i32 + BORDER_PIXELS * 2;
        let toolbar_width_px = (toolbar_logical_width * scale).ceil() as i32;
        let toolbar_height_px = (TOOLBAR_HEIGHT * scale).ceil() as i32;
        let content_width_px = frame_width_px.max(toolbar_width_px);

        let frame_left_px = (content_width_px - frame_width_px) / 2;
        let toolbar_left_px = (content_width_px - toolbar_width_px) / 2;

        let (toolbar_above, toolbar_inside_bottom) = match work_area {
            Some(work) => {
                let frame_top = region.y - BORDER_PIXELS;
                let frame_bottom = frame_top + frame_height_px;
                let fits_below =
                    frame_bottom + TOOLBAR_GAP_PIXELS + toolbar_height_px <= work.y + work.height;
                let fits_above = frame_top - TOOLBAR_GAP_PIXELS - toolbar_height_px >= work.y;
                (!fits_below && fits_above, !fits_below && !fits_above)
            }
            None => (false, false),
        };

        let frame_top_px = if toolbar_above {
            toolbar_height_px + TOOLBAR_GAP_PIXELS
        } else {
            0
        };
        let window_origin_px = (
            region.x - frame_left_px - BORDER_PIXELS,
            region.y - frame_top_px - BORDER_PIXELS,
        );
        let toolbar_top_px = if toolbar_above {
            0
        } else if toolbar_inside_bottom {
            let work = work_area.expect("work_area present when toolbar_inside_bottom");
            let inset_px = (16.0 * scale).ceil() as i32;
            let screen_tb_top =
                (work.y + work.height - toolbar_height_px - inset_px).max(work.y);
            (screen_tb_top - window_origin_px.1).max(0)
        } else {
            frame_height_px + TOOLBAR_GAP_PIXELS
        };

        let window_width_logical = content_width_px as f32 / scale;
        let window_height_logical = if toolbar_inside_bottom {
            frame_height_px.max(toolbar_top_px + toolbar_height_px) as f32 / scale
        } else {
            (frame_height_px + TOOLBAR_GAP_PIXELS) as f32 / scale + TOOLBAR_HEIGHT
        };

        Self {
            window_origin_px,
            window_width_logical,
            window_height_logical,
            frame_left_px,
            frame_top_px,
            frame_width_px,
            frame_height_px,
            toolbar_left_px,
            toolbar_top_px,
            toolbar_width_px,
            toolbar_height_px,
            toolbar_above,
            scale,
            tips: None,
        }
    }

    /// The bar in desktop pixels.
    fn toolbar_rect(&self) -> Rect {
        Rect::new(
            self.window_origin_px.0 + self.toolbar_left_px,
            self.window_origin_px.1 + self.toolbar_top_px,
            self.toolbar_width_px,
            self.toolbar_height_px,
        )
    }

    /// The same layout in a window that also has room for each button's tooltip, in `area` of the screen. The room is
    /// there all the time, as a window that grew with a tooltip would move the bar in it; it is transparent, and cut
    /// out of the window ([`Self::shown_region`]) while no tooltip is in it.
    fn with_tip_room(self, largest: (f32, f32), area: Option<Rect>) -> Self {
        let bar = self.toolbar_rect();
        let (x, y) = self.window_origin_px;
        let region = Rect::new(x + self.frame_left_px, y + self.frame_top_px, self.frame_width_px, self.frame_height_px);
        let largest = tip_pixels(largest, self.scale);
        // No screen is known: as much room as a tooltip can take on any side.
        let area = area.unwrap_or_else(|| {
            let (w, h) = (largest.0 * 2, largest.1 * 2);
            Rect::new(bar.x - w, bar.y - h, bar.width + 2 * w, bar.height + 2 * h)
        });
        let tips = TipPlacement { bar, region, area, scale: self.scale, largest };
        let (width, height) = (self.window_width_logical * self.scale, self.window_height_logical * self.scale);
        let (right, bottom) = (x + width.ceil() as i32, y + height.ceil() as i32);
        let rooms = [START, PAUSE, RESTART, ABORT].map(|index| tips.tip(compact_button(index, bar.width, self.scale), largest));
        let left_more = rooms.iter().map(|r| x - r.x).fold(0, i32::max);
        let top_more = rooms.iter().map(|r| y - r.y).fold(0, i32::max);
        let right_more = rooms.iter().map(|r| r.right() - right).fold(0, i32::max);
        let bottom_more = rooms.iter().map(|r| r.bottom() - bottom).fold(0, i32::max);
        Self {
            window_origin_px: (x - left_more, y - top_more),
            window_width_logical: (width + (left_more + right_more) as f32) / self.scale,
            window_height_logical: (height + (top_more + bottom_more) as f32) / self.scale,
            frame_left_px: self.frame_left_px + left_more,
            frame_top_px: self.frame_top_px + top_more,
            toolbar_left_px: self.toolbar_left_px + left_more,
            toolbar_top_px: self.toolbar_top_px + top_more,
            tips: Some(tips),
            ..self
        }
    }

    /// The same layout in a window whose edges lie on whole points, widened outwards, with the border and the bar where
    /// they were on screen. macOS places windows on points: at 2x a window starting 1px outside the region starts half
    /// a point out and is rounded onto it, so the border's top row was in the recording (#1634), as for the outline in
    /// `region_border::outline_frame_in_points`. At a fractional scale the edges are the nearest pixels at or outside
    /// a whole point.
    fn on_whole_points(self) -> Self {
        let scale = f64::from(self.scale);
        let start = |px: i32| ((f64::from(px) / scale).floor() * scale).floor() as i32;
        let (x, y) = (start(self.window_origin_px.0), start(self.window_origin_px.1));
        let (dx, dy) = (self.window_origin_px.0 - x, self.window_origin_px.1 - y);
        // The shift is under a point, so one point more than the size rounded up holds it whatever the shift is: the
        // window isn't resized as the region is dragged by the timer and the shift changes.
        let slack = if scale > 1.0 { 1.0 } else { 0.0 };
        let whole = |logical: f32| (f64::from(logical) - 1e-4).ceil() as f32 + slack;
        Self {
            window_origin_px: (x, y),
            window_width_logical: whole(self.window_width_logical),
            window_height_logical: whole(self.window_height_logical),
            frame_left_px: self.frame_left_px + dx,
            frame_top_px: self.frame_top_px + dy,
            toolbar_left_px: self.toolbar_left_px + dx,
            toolbar_top_px: self.toolbar_top_px + dy,
            ..self
        }
    }

    /// What the window shows and takes the pointer over (device pixels from its top left, with each part's corner
    /// radius): the bar, its open tooltip (`tip`, in desktop pixels) and, unless `border` is off, the four 1px strips
    /// of the border, so a click inside the region goes to the window under it, as through C#'s hollow
    /// `ScreenRecordWindow`.
    pub fn shown_region(&self, border: bool, tip: Option<Rect>) -> Vec<(sharex_ui::native::Rect, f32)> {
        let radius = (8.0 * self.scale).round();
        let mut parts = vec![(
            (self.toolbar_left_px, self.toolbar_top_px, self.toolbar_width_px, self.toolbar_height_px),
            radius,
        )];
        if border {
            let (x, y, w, h) = (self.frame_left_px, self.frame_top_px, self.frame_width_px, self.frame_height_px);
            let b = BORDER_PIXELS;
            parts.extend([
                ((x, y, w, b), 0.0),
                ((x, y + h - b, w, b), 0.0),
                ((x, y + b, b, h - 2 * b), 0.0),
                ((x + w - b, y + b, b, h - 2 * b), 0.0),
            ]);
        }
        if let Some(tip) = tip {
            let at = (tip.x - self.window_origin_px.0, tip.y - self.window_origin_px.1, tip.width, tip.height);
            parts.push((at, (TIP_RADIUS * self.scale).round()));
        }
        parts
    }

    /// Recomputes the capture region for a moved window origin (`ScreenRecordWindow.RecordingRegion`). The tests check
    /// the window geometry against it.
    #[cfg(test)]
    pub fn region_for_origin(&self, origin_px: (i32, i32), capture_size: (u32, u32)) -> PixelRect {
        PixelRect::new(
            origin_px.0 + self.frame_left_px + BORDER_PIXELS,
            origin_px.1 + self.frame_top_px + BORDER_PIXELS,
            capture_size.0,
            capture_size.1,
        )
    }
}

/// Pure, window-independent state machine for `ScreenRecordWindow`.
#[derive(Clone, Debug)]
pub struct RecordControlState {
    pub status: ScreenRecordingStatus,
    pub recording_region: PixelRect,
    pub capture_window: Option<u64>,
    pub exclude_from_capture: bool,
    pub duration: Duration,
    pub ask_confirmation_on_abort: bool,
    pub abort_confirmation_visible: bool,
    pub show_timer: bool,
    pub show_button_labels: bool,
    pub is_countdown: bool,
    pub countdown: Duration,
    pub elapsed_accumulated: Duration,
    pub timer_started_at: Option<Instant>,
    pub encoding_progress: Option<u8>,
    pub encoding: bool,
}

impl RecordControlState {
    pub fn new(region: PixelRect) -> Self {
        Self {
            status: ScreenRecordingStatus::Waiting,
            recording_region: region,
            capture_window: None,
            exclude_from_capture: true,
            duration: Duration::ZERO,
            ask_confirmation_on_abort: false,
            abort_confirmation_visible: false,
            show_timer: true,
            show_button_labels: true,
            is_countdown: false,
            countdown: Duration::ZERO,
            elapsed_accumulated: Duration::ZERO,
            timer_started_at: None,
            encoding_progress: None,
            encoding: false,
        }
    }

    pub fn displayed_toolbar_width(&self) -> f32 {
        displayed_toolbar_width(
            self.show_timer,
            self.show_button_labels,
            self.abort_confirmation_visible,
        )
    }

    pub fn accent(&self) -> BorderAccent {
        match self.status {
            ScreenRecordingStatus::Recording => BorderAccent::Recording,
            _ => BorderAccent::Waiting,
        }
    }

    pub fn can_drag_region(&self) -> bool {
        matches!(
            self.status,
            ScreenRecordingStatus::Waiting | ScreenRecordingStatus::Paused
        ) && self.capture_window.is_none()
    }

    pub fn can_restart(&self) -> bool {
        matches!(
            self.status,
            ScreenRecordingStatus::Recording | ScreenRecordingStatus::Paused
        )
    }

    fn start_label(&self) -> &'static str {
        match self.status {
            ScreenRecordingStatus::Working | ScreenRecordingStatus::Recording | ScreenRecordingStatus::Paused => {
                tr(sc::ScreenRecordForm_Stop)
            }
            _ => tr(sc::ScreenRecordWindow_Start),
        }
    }

    fn pause_label(&self) -> &'static str {
        match self.status {
            ScreenRecordingStatus::Waiting | ScreenRecordingStatus::Paused => tr(sc::Resume),
            _ => tr(sc::ScreenRecordWindow_Pause),
        }
    }

    /// Attempts to move the recording region while waiting or paused, rejecting moves that would
    /// place the capture region outside `screen_bounds` (`OnTimerPointerMoved`).
    pub fn drag_region_to(&mut self, new_region: PixelRect, screen_bounds: PixelRect) -> bool {
        if !self.can_drag_region() {
            return false;
        }
        if new_region.width != self.recording_region.width
            || new_region.height != self.recording_region.height
        {
            return false;
        }
        let inside = new_region.x >= screen_bounds.x
            && new_region.y >= screen_bounds.y
            && new_region.right() <= screen_bounds.right()
            && new_region.bottom() <= screen_bounds.bottom();
        if inside {
            self.recording_region = new_region;
            true
        } else {
            false
        }
    }

    /// `ScreenRecordWindow.StartStopRecording`.
    pub fn start_stop(&mut self) -> Vec<RecordControlAction> {
        match self.status {
            ScreenRecordingStatus::Working => self.confirm_abort(),
            ScreenRecordingStatus::Recording => {
                self.status = ScreenRecordingStatus::Stopped;
                self.stop_timer_at(Instant::now());
                vec![RecordControlAction::Stop]
            }
            ScreenRecordingStatus::Paused => {
                self.status = ScreenRecordingStatus::Stopped;
                self.stop_timer_at(Instant::now());
                vec![RecordControlAction::Stop, RecordControlAction::WakeGate]
            }
            _ => vec![RecordControlAction::WakeGate],
        }
    }

    /// Explicit stop (`HotkeyType::StopScreenRecording`): stops recording even while waiting in countdown.
    pub fn stop(&mut self) -> Vec<RecordControlAction> {
        match self.status {
            ScreenRecordingStatus::Waiting => {
                self.status = ScreenRecordingStatus::Stopped;
                self.stop_timer_at(Instant::now());
                vec![RecordControlAction::Stop]
            }
            _ => self.start_stop(),
        }
    }

    /// `ScreenRecordWindow.PauseResumeRecording`.
    pub fn pause_resume(&mut self) -> Vec<RecordControlAction> {
        match self.status {
            ScreenRecordingStatus::Recording => {
                self.status = ScreenRecordingStatus::Paused;
                self.stop_timer_at(Instant::now());
                vec![RecordControlAction::Pause]
            }
            ScreenRecordingStatus::Paused => {
                self.status = ScreenRecordingStatus::Recording;
                self.timer_started_at = Some(Instant::now());
                let moved = self.capture_window.is_none().then_some(self.recording_region);
                vec![RecordControlAction::Resume(moved)]
            }
            _ => vec![RecordControlAction::WakeGate],
        }
    }

    /// `ScreenRecordWindow.RequestAbortRecording`: shows inline confirmation if configured,
    /// otherwise aborts immediately.
    pub fn request_abort(&mut self) -> Vec<RecordControlAction> {
        if self.ask_confirmation_on_abort {
            self.abort_confirmation_visible = true;
            Vec::new()
        } else {
            self.confirm_abort()
        }
    }

    pub fn cancel_abort(&mut self) {
        self.abort_confirmation_visible = false;
    }

    /// `ScreenRecordWindow.AbortRecording`.
    pub fn confirm_abort(&mut self) -> Vec<RecordControlAction> {
        self.abort_confirmation_visible = false;
        self.status = ScreenRecordingStatus::Aborted;
        self.stop_timer_at(Instant::now());
        vec![RecordControlAction::Abort, RecordControlAction::WakeGate]
    }

    /// `ScreenRecordWindow.RestartRecording`.
    pub fn restart(&mut self) -> Vec<RecordControlAction> {
        if !self.can_restart() {
            return Vec::new();
        }
        self.abort_confirmation_visible = false;
        self.status = ScreenRecordingStatus::Waiting;
        self.is_countdown = false;
        self.countdown = Duration::ZERO;
        self.elapsed_accumulated = Duration::ZERO;
        self.timer_started_at = None;
        vec![
            RecordControlAction::Restart,
            RecordControlAction::WakeGate,
        ]
    }

    pub fn start_countdown(&mut self, duration: Duration, now: Instant) {
        self.is_countdown = true;
        self.countdown = duration;
        self.elapsed_accumulated = Duration::ZERO;
        self.timer_started_at = Some(now);
    }

    pub fn start_recording_timer(&mut self, now: Instant) {
        if self.is_countdown {
            self.elapsed_accumulated = Duration::ZERO;
            self.is_countdown = false;
        }
        if self.duration > Duration::ZERO {
            self.is_countdown = true;
            self.countdown = self.duration;
        }
        self.timer_started_at = Some(now);
    }

    pub fn stop_timer_at(&mut self, now: Instant) {
        if let Some(started) = self.timer_started_at.take() {
            self.elapsed_accumulated = self
                .elapsed_accumulated
                .saturating_add(now.saturating_duration_since(started));
        }
    }

    pub fn displayed_duration(&self, now: Instant) -> Duration {
        let elapsed = match self.timer_started_at {
            Some(started) => self
                .elapsed_accumulated
                .saturating_add(now.saturating_duration_since(started)),
            None => self.elapsed_accumulated,
        };
        if self.is_countdown {
            self.countdown.saturating_sub(elapsed)
        } else {
            elapsed
        }
    }

    pub fn change_state(&mut self, state: ScreenRecordState, now: Instant) {
        self.abort_confirmation_visible = false;
        match state {
            ScreenRecordState::Waiting => {
                self.status = ScreenRecordingStatus::Waiting;
                self.encoding = false;
                self.encoding_progress = None;
            }
            ScreenRecordState::BeforeStart => {}
            ScreenRecordState::AfterStart => {
                self.status = ScreenRecordingStatus::Working;
            }
            ScreenRecordState::AfterRecordingStart => {
                self.status = ScreenRecordingStatus::Recording;
                self.start_recording_timer(now);
            }
            ScreenRecordState::RecordingEnd => {
                self.stop_timer_at(now);
            }
            ScreenRecordState::Encoding => {
                self.encoding = true;
                self.encoding_progress = Some(0);
            }
        }
    }

    pub fn set_encoding_progress(&mut self, progress: u8) {
        self.encoding = true;
        self.encoding_progress = Some(progress.min(100));
    }
}

/// Callback invoked by `ScreenRecordWindow` when the user triggers a recording control action.
pub type OnRecordActions = Box<dyn Fn(Vec<RecordControlAction>, &mut App)>;

type SharedOnRecordActions = Rc<dyn Fn(Vec<RecordControlAction>, &mut App)>;

/// Live recording control bar & 1px region border window (`ScreenRecordWindow`).
pub struct ScreenRecordWindow {
    pub state: RecordControlState,
    geometry: RecordWindowGeometry,
    layer_monitor: Option<LayerMonitor>,
    last_input_rect: Option<Bounds<Pixels>>,
    /// The popup's window region as last set ([`RecordWindowGeometry::shown_region`]).
    shown_region: Option<Vec<(sharex_ui::native::Rect, f32)>>,
    on_actions: SharedOnRecordActions,
    dragging: Option<DragSession>,
    focus: FocusHandle,
    /// The recording's own tray icon (`_trayIcon`), removed with the window.
    tray: Option<RecordTrayIcon>,
    /// What the tray icon should show.
    tray_state: RecordTray,
    /// What it shows now.
    tray_shown: Option<RecordTray>,
    /// The button whose tooltip is open.
    tip: BarTip,
}

impl TippedBar for ScreenRecordWindow {
    fn bar_tip(&mut self) -> &mut BarTip {
        &mut self.tip
    }
}

/// The logical size that holds any of the buttons' tooltips at `scale`, or `None` while the bar has none: the buttons
/// show their labels, or the question before an abort is in their place.
fn largest_tip(state: &RecordControlState, scale: f32, cx: &App) -> Option<(f32, f32)> {
    if state.show_button_labels || state.abort_confirmation_visible {
        return None;
    }
    let labels = [
        tr(sc::ScreenRecordWindow_Start),
        tr(sc::ScreenRecordForm_Stop),
        tr(sc::ScreenRecordWindow_Pause),
        tr(sc::Resume),
        tr(sc::ScreenRecordWindow_Restart),
        tr(sc::ScreenRecordWindow_Abort),
    ];
    Some(sharex_ui::tooltip::measure_largest(&labels, &tip_style(cx), scale, cx))
}

fn tip_style(cx: &App) -> TooltipStyle {
    TooltipStyle::on(Theme::get(cx), TipOn::Button)
}

#[derive(Clone, Copy)]
struct DragSession {
    pointer_origin_px: (i32, i32),
    region_origin_px: (i32, i32),
    /// The monitors' bounding box, read once when the drag starts rather than on every move.
    screen_bounds: PixelRect,
}

impl ScreenRecordWindow {
    /// Computes the toolbar's monitor-local logical bounds for a full-output layer surface.
    pub(crate) fn layer_toolbar_bounds(&self, lm: &LayerMonitor) -> Bounds<Pixels> {
        let toolbar_w = self.state.displayed_toolbar_width();
        let raw_left =
            (self.geometry.window_origin_px.0 + self.geometry.toolbar_left_px - lm.bounds.x) as f32
                / lm.scale;
        let raw_top =
            (self.geometry.window_origin_px.1 + self.geometry.toolbar_top_px - lm.bounds.y) as f32
                / lm.scale;
        let left = raw_left.clamp(0.0, (lm.logical.2 - toolbar_w).max(0.0));
        let top = raw_top.clamp(0.0, (lm.logical.3 - TOOLBAR_HEIGHT).max(0.0));
        Bounds::new(point(px(left), px(top)), size(px(toolbar_w), px(TOOLBAR_HEIGHT)))
    }

    /// Opens the live recording window around `state.recording_region`. GPUI opens it asynchronously: the task gives
    /// the window once it is open.
    pub fn open(
        state: RecordControlState,
        activate: bool,
        on_actions: OnRecordActions,
        cx: &mut App,
    ) -> gpui::Task<anyhow::Result<WindowHandle<Self>>> {
        let screen = super::region_border::desktop_screen_at((
            state.recording_region.x,
            state.recording_region.y,
        ));
        let scale = screen.map_or(1.0, |(_, s)| s);
        let work = screen.map(|(w, _)| w);
        let geometry = RecordWindowGeometry::compute(
            state.recording_region,
            state.displayed_toolbar_width(),
            work,
            scale,
            largest_tip(&state, scale, cx),
        );
        let title = SharedString::from(tr(sc::ScreenRecordWindow_Title));
        let exclude = state.exclude_from_capture;
        let on_actions: SharedOnRecordActions = Rc::from(on_actions);

        let layer_monitor = if crate::sys::layer_record::use_layer_shell() {
            match_layer_monitor(state.recording_region, cx)
        } else {
            None
        };

        let layer_opening = if let Some(lm) = layer_monitor
            && let Some(kind) =
                crate::sys::layer_record::fullscreen_overlay_kind("sharex-record-overlay", true)
        {
            let layer_options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.0), px(0.0)),
                    size(px(lm.logical.2.max(1.0)), px(lm.logical.3.max(1.0))),
                ))),
                display_id: lm.display_id,
                titlebar: None,
                focus: activate,
                show: true,
                kind,
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                window_background: WindowBackgroundAppearance::Transparent,
                app_id: sharex_ui::window_icon::app_id(),
                ..Default::default()
            };
            let title_layer = title.clone();
            let state_layer = state.clone();
            let on_actions_layer = on_actions.clone();
            Some(cx.open_window(layer_options, move |window, cx| {
                window.set_window_title(&title_layer);
                let view = Self::view(state_layer, geometry, Some(lm), on_actions_layer, activate, window, cx);
                view.update(cx, |this, _| {
                    let toolbar = this.layer_toolbar_bounds(&lm);
                    this.last_input_rect = Some(toolbar);
                    crate::sys::layer_record::set_input_region(window, Some(&[toolbar]));
                });
                view
            }))
        } else {
            None
        };

        let logical_size = size(
            px(geometry.window_width_logical),
            px(geometry.window_height_logical),
        );
        let (bounds, display_id) =
            actions_toolbar::placement(geometry.window_origin_px, logical_size, cx)
                .unwrap_or_else(|| {
                    (
                        Bounds::new(
                            point(
                                px(geometry.window_origin_px.0 as f32 / scale),
                                px(geometry.window_origin_px.1 as f32 / scale),
                            ),
                            logical_size,
                        ),
                        None,
                    )
                });

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            display_id,
            titlebar: None,
            focus: activate,
            show: true,
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            app_id: sharex_ui::window_icon::app_id(),
            ..Default::default()
        };

        let open_popup = move |cx: &mut App| cx.open_window(options, move |window, cx| {
            window.set_window_title(&title);
            let w_px = (geometry.window_width_logical * scale).ceil() as i32;
            let h_px = (geometry.window_height_logical * scale).ceil() as i32;
            crate::platform::make_menu_popup(
                window,
                activate,
                Some((
                    geometry.window_origin_px.0,
                    geometry.window_origin_px.1,
                    w_px,
                    h_px,
                )),
                cx,
            );
            if exclude {
                crate::sys::exclude_from_capture(window);
            }
            // macOS: the keys go to the app being recorded, not to this window (#1629). The window has no keys of
            // its own; elsewhere it activates as the C# window does.
            crate::sys::keep_keyboard_off(window);

            Self::view(state, geometry, None, on_actions, activate, window, cx)
        });
        // The layer surface first where there is one; a compositor that turns it down gets the popup.
        cx.spawn(async move |cx| {
            if let Some(layer_opening) = layer_opening {
                match layer_opening.await {
                    Ok(handle) => {
                        cx.update(|cx| show_tray(handle, cx));
                        return Ok(handle);
                    }
                    Err(e) if sharex_region::layer_shell_unsupported(&e) => {}
                    Err(e) => return Err(e),
                }
            }
            let handle = cx.update(open_popup).await?;
            cx.update(|cx| show_tray(handle, cx));
            Ok(handle)
        })
    }

    /// The view of the window just opened, on a layer surface over `layer_monitor` or in a popup. Closing the window aborts
    /// a recording that has not ended.
    fn view(
        state: RecordControlState,
        geometry: RecordWindowGeometry,
        layer_monitor: Option<LayerMonitor>,
        on_actions: SharedOnRecordActions,
        activate: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let view = cx.new(|cx| {
            let focus = cx.focus_handle();
            if activate {
                window.focus(&focus, cx);
            }
            // The running timer is drawn at ~20 Hz (50 ms matching `_refreshTimer`).
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                    let shown = this.update(cx, |this: &mut Self, cx| {
                        if this.state.show_timer && this.state.timer_started_at.is_some() {
                            cx.notify();
                        }
                    });
                    if shown.is_err() {
                        break;
                    }
                }
            })
            .detach();
            Self {
                state,
                geometry,
                layer_monitor,
                last_input_rect: None,
                shown_region: None,
                on_actions,
                dragging: None,
                focus,
                tray: None,
                tray_state: RecordTray::new(),
                tray_shown: None,
                tip: BarTip::default(),
            }
        });
        let weak = view.downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = weak.update(cx, |this, cx| {
                if !matches!(this.state.status, ScreenRecordingStatus::Stopped | ScreenRecordingStatus::Aborted) {
                    let actions = this.state.confirm_abort();
                    (this.on_actions)(actions, cx);
                }
            });
            true
        });
        view
    }

    pub fn start_stop(&mut self, cx: &mut Context<Self>) {
        let actions = self.state.start_stop();
        (self.on_actions)(actions, cx);
        cx.notify();
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        let actions = self.state.stop();
        (self.on_actions)(actions, cx);
        cx.notify();
    }

    pub fn pause_resume(&mut self, cx: &mut Context<Self>) {
        let before = self.state.status;
        let actions = self.state.pause_resume();
        // The in-process pause and resume end in `UpdateUI`.
        let after = self.state.status;
        if before != after
            && matches!(after, ScreenRecordingStatus::Paused | ScreenRecordingStatus::Recording)
        {
            self.tray_state.update_ui(after);
            self.sync_tray(cx);
        }
        (self.on_actions)(actions, cx);
        cx.notify();
    }

    pub fn abort_immediately(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let actions = self.state.confirm_abort();
        self.reconfigure_geometry(window, cx);
        (self.on_actions)(actions, cx);
        cx.notify();
    }

    /// `RequestAbortRecording`: asks in the toolbar first when the task settings say so.
    pub fn request_abort(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let actions = self.state.request_abort();
        self.reconfigure_geometry(window, cx);
        if !actions.is_empty() {
            (self.on_actions)(actions, cx);
        }
        cx.notify();
    }

    pub fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let actions = self.state.restart();
        if !actions.is_empty() {
            self.tray_state.update_ui(self.state.status);
            self.sync_tray(cx);
        }
        self.reconfigure_geometry(window, cx);
        (self.on_actions)(actions, cx);
        cx.notify();
    }

    pub fn apply_state_change(
        &mut self,
        state: ScreenRecordState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.change_state(state, Instant::now());
        self.tray_state.change_state(state, self.state.status);
        self.sync_tray(cx);
        self.reconfigure_geometry(window, cx);
        cx.notify();
    }

    pub fn apply_countdown(&mut self, duration: Duration, cx: &mut Context<Self>) {
        self.state.start_countdown(duration, Instant::now());
        cx.notify();
    }

    pub fn apply_encoding_progress(&mut self, progress: u8, cx: &mut Context<Self>) {
        self.state.set_encoding_progress(progress);
        self.tray_state.change_progress(progress.min(100));
        self.sync_tray(cx);
        cx.notify();
    }

    /// Runs a tray menu item (`_trayStartItem.Click` and the others).
    fn run_tray_command(&mut self, command: RecordTrayCommand, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            RecordTrayCommand::StartStop => self.start_stop(cx),
            RecordTrayCommand::PauseResume => self.pause_resume(cx),
            RecordTrayCommand::Restart => self.restart(window, cx),
            RecordTrayCommand::Abort => self.request_abort(window, cx),
        }
    }

    /// Shows what [`Self::tray_state`] says on the tray icon: what changed since it was last shown.
    fn sync_tray(&mut self, cx: &mut Context<Self>) {
        let Some(tray) = &self.tray else { return };
        let shown = self.tray_shown.as_ref();
        let wanted = &self.tray_state;
        if shown.is_none_or(|s| s.tooltip != wanted.tooltip) {
            tray.icon.set_tooltip(&wanted.tooltip, cx);
        }
        if shown.is_none_or(|s| s.image != wanted.image) {
            if let Some((key, color)) = wanted.image.app_icon() {
                tray.icon.set_app_icon(key, color, cx);
            } else if let RecordTrayImage::Progress(progress) = wanted.image {
                // Drawn off the main thread: the first text loads the system fonts.
                let size = crate::platform::small_icon_size();
                let image = sharex_ui::large_stack::spawn_opt("record-progress-icon", move || {
                    crate::tray::progress_icon(i32::from(progress), size, PROGRESS_FILL)
                });
                cx.spawn(async move |this, cx| {
                    let image = image.await;
                    let _ = this.update(cx, |this, cx| {
                        // A newer image may have taken over meanwhile.
                        if let (Some(tray), Some(image)) = (&this.tray, image)
                            && this.tray_state.image == RecordTrayImage::Progress(progress)
                        {
                            tray.icon.set_image(image, cx);
                        }
                    });
                })
                .detach();
            }
        }
        if shown.is_none_or(|s| s.items() != wanted.items()) {
            *tray.menu.borrow_mut() = wanted.clone();
            tray.icon.refresh_menu(cx);
        }
        self.tray_shown = Some(self.tray_state.clone());
    }

    /// Removes the tray icon (`Dispose`).
    pub fn remove_tray(&mut self) {
        self.tray = None;
        self.tray_shown = None;
    }
}

/// The recording's tray icon and the state its menu is built from.
struct RecordTrayIcon {
    icon: ToolTrayIcon,
    menu: Rc<RefCell<RecordTray>>,
}

/// The tray menu's entries (`_trayMenu`): no separators, each item as `UpdateUI` and `SetTrayMenuEnabled` left it.
fn tray_menu_entries(tray: &RecordTray, handle: WindowHandle<ScreenRecordWindow>) -> Vec<FlyoutEntry> {
    tray.items()
        .into_iter()
        .map(|(item, command)| {
            FlyoutEntry::item(item.label.clone(), item.icon, move |cx| {
                let _ = handle.update(cx, |view, window, cx| {
                    // A menu that stayed open while the state moved on runs only what is enabled now.
                    let enabled = view.tray_state.items().iter().any(|(item, c)| *c == command && item.enabled);
                    if enabled {
                        view.run_tray_command(command, window, cx);
                    }
                });
            })
            .enabled(item.enabled)
        })
        .collect()
}

/// Shows the recording's tray icon next to ShareX's (`_trayIcon.IsVisible = true` in `ChangeState(Waiting)`). A click
/// starts or stops the recording (`OnTrayIconMouseClick`), a right click opens its menu.
fn show_tray(handle: WindowHandle<ScreenRecordWindow>, cx: &mut App) {
    let _ = handle.update(cx, |view, _, cx| {
        let wanted = view.tray_state.clone();
        let Some((key, color)) = wanted.image.app_icon() else { return };
        let menu_state = Rc::new(RefCell::new(wanted.clone()));
        let shared = menu_state.clone();
        let menu: crate::tray::ToolMenu = Rc::new(move |_| tray_menu_entries(&shared.borrow(), handle));
        let on_click = move |cx: &mut App| {
            let _ = handle.update(cx, |view, _, cx| view.start_stop(cx));
        };
        if let Some(icon) = ToolTrayIcon::with_app_icon("screen-recording", key, color, &wanted.tooltip, on_click, Some(menu), cx) {
            view.tray = Some(RecordTrayIcon { icon, menu: menu_state });
            view.tray_shown = Some(wanted);
        }
    });
}

impl ScreenRecordWindow {
    fn reconfigure_geometry(&mut self, window: &mut Window, cx: &mut App) {
        let screen = super::region_border::desktop_screen_at((
            self.state.recording_region.x,
            self.state.recording_region.y,
        ));
        let scale = screen.map_or(window.scale_factor().max(0.5), |(_, s)| s);
        let work = screen.map(|(w, _)| w);
        self.geometry = RecordWindowGeometry::compute(
            self.state.recording_region,
            self.state.displayed_toolbar_width(),
            work,
            scale,
            largest_tip(&self.state, scale, cx),
        );
        if self.layer_monitor.is_some() {
            return;
        }
        if crate::platform::window_rect(window).is_some() {
            let w_px = (self.geometry.window_width_logical * scale).ceil() as i32;
            let h_px = (self.geometry.window_height_logical * scale).ceil() as i32;
            crate::platform::set_window_rect(
                window,
                (
                    self.geometry.window_origin_px.0,
                    self.geometry.window_origin_px.1,
                    w_px,
                    h_px,
                ),
                cx,
            );
        } else {
            let target = size(
                px(self.geometry.window_width_logical),
                px(self.geometry.window_height_logical),
            );
            // Where the window can be moved in points but has no desktop rectangle (macOS), it follows the region
            // dragged by the timer (#1632).
            let placed = sharex_ui::native::OWNER_RECT_IN_POINTS
                .then(|| actions_toolbar::placement(self.geometry.window_origin_px, target, cx))
                .flatten();
            // `placement` gives the display under the region's corner and the origin in its points; the window's own
            // bounds are in the points of the display holding most of it, so they are compared only on the same one.
            if let Some((bounds, display)) = placed
                && (display != window.display(cx).map(|d| d.id()) || window.bounds().origin != bounds.origin)
            {
                sharex_ui::native::move_frame_in_points(window, cx, bounds.origin, display);
            }
            if window.viewport_size() != target {
                window.resize(target);
            }
        }
    }

    /// The place in the bar and the tooltip of the button `id`, or `None` while the bar shows none for it.
    fn tip_label(&self, id: &str) -> Option<(usize, SharedString)> {
        let state = &self.state;
        if state.show_button_labels || state.encoding || state.abort_confirmation_visible {
            return None;
        }
        let (index, label) = match id {
            "sr-win-start" => (START, state.start_label()),
            "sr-win-pause" => (PAUSE, state.pause_label()),
            "sr-win-restart" if state.can_restart() => (RESTART, tr(sc::ScreenRecordWindow_Restart)),
            "sr-win-abort" => (ABORT, tr(sc::ScreenRecordWindow_Abort)),
            _ => return None,
        };
        Some((index, label.into()))
    }

    fn pointer_px(&self, pos: gpui::Point<Pixels>, window: &Window) -> (i32, i32) {
        sharex_capture::cursor_position().unwrap_or_else(|| {
            if let Some(lm) = self.layer_monitor {
                return (
                    lm.bounds.x + (f32::from(pos.x) * lm.scale).round() as i32,
                    lm.bounds.y + (f32::from(pos.y) * lm.scale).round() as i32,
                );
            }
            let scale = self.geometry.scale;
            let origin = crate::platform::window_rect(window)
                .map(|r| (r.0, r.1))
                .unwrap_or(self.geometry.window_origin_px);
            (
                origin.0 + (f32::from(pos.x) * scale).round() as i32,
                origin.1 + (f32::from(pos.y) * scale).round() as i32,
            )
        })
    }

    fn on_drag_start(&mut self, pos: gpui::Point<Pixels>, window: &Window) {
        if !self.state.can_drag_region() {
            return;
        }
        let pointer_px = self.pointer_px(pos, window);
        self.dragging = Some(DragSession {
            pointer_origin_px: pointer_px,
            region_origin_px: (self.state.recording_region.x, self.state.recording_region.y),
            screen_bounds: super::manager::virtual_screen_bounds(),
        });
    }

    fn on_drag_move(&mut self, pos: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.dragging else { return };
        if !self.state.can_drag_region() {
            self.dragging = None;
            return;
        }
        let pointer_px = self.pointer_px(pos, window);
        let dx = pointer_px.0 - drag.pointer_origin_px.0;
        let dy = pointer_px.1 - drag.pointer_origin_px.1;
        let candidate = PixelRect::new(
            drag.region_origin_px.0 + dx,
            drag.region_origin_px.1 + dy,
            self.state.recording_region.width,
            self.state.recording_region.height,
        );
        if self.state.drag_region_to(candidate, drag.screen_bounds) {
            self.reconfigure_geometry(window, cx);
            (self.on_actions)(vec![RecordControlAction::MoveRegion(self.state.recording_region)], cx);
            cx.notify();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn action_button(
        &self,
        id: &'static str,
        icon_key: &'static str,
        label: &'static str,
        enabled: bool,
        left_rounded: bool,
        right_rounded: bool,
        p: &Palette,
        cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let show_labels = self.state.show_button_labels;
        let width = if show_labels {
            ACTION_BUTTON_WIDTH
        } else {
            COMPACT_ACTION_BUTTON_WIDTH
        };
        let hover = hsla(p.control_background_hover);
        let fg = if enabled { p.text } else { p.text_disabled };
        let icon_color = if enabled { p.accent_icon } else { p.text_disabled };
        sharex_ui::a11y::button(div().id(id), label)
            .w(px(width))
            .min_w(px(width))
            .h(px(40.0))
            .px(px(if show_labels { 8.0 } else { 0.0 }))
            .flex()
            .items_center()
            .justify_center()
            .when(left_rounded, |d| d.rounded_l(px(7.0)))
            .when(right_rounded, |d| d.rounded_r(px(7.0)))
            .bg(hsla(p.control_background))
            .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(hover)))
            .when(!enabled, |d| d.bg(hsla(p.control_background_disabled)))
            .text_color(hsla(fg))
            // `UpdateActionToolTips`: none beside the labels, nor on a disabled button, which keeps it as help text.
            .map(|d| match (show_labels, enabled) {
                (true, _) => d,
                (false, true) => bar_tip::tipped(d, id, &label.into(), cx),
                (false, false) => sharex_ui::a11y::help_text(d, label),
            })
            // `StackPanel.action-content Spacing="7"`: `IconPresenter.action-icon` (15) and the label, which takes no
            // spacing while it is hidden.
            .map(|d| {
                let make = move |size| icon(icon_key, size, icon_color);
                if show_labels {
                    let line = sharex_ui::form::text_block_line_scaled(sharex_ui::fields::BUTTON_FONT_SIZE);
                    d.child(sharex_ui::fields::icon_label_sized(15.0, line, 7.0, make, div().whitespace_nowrap().child(sharex_ui::rounded_text::rounded_text(label))))
                } else {
                    d.child(sharex_ui::fields::icon_slot(15.0, 0.0, make))
                }
            })
    }
}

impl Render for ScreenRecordWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();
        let scale = self.geometry.scale;

        // The bar may have stopped showing a button, or enabling it, with the pointer still there.
        if self.tip.hovered().is_some_and(|id| self.tip_label(id).is_none()) {
            self.tip.forget();
        }
        let tip_label = self.tip.open().and_then(|id| self.tip_label(id));
        // The open tooltip and its bounds in the window.
        let mut tip: Option<(SharedString, (f32, f32, f32, f32))> = None;
        let (frame_left, frame_top, frame_w, frame_h, toolbar_left, toolbar_top, toolbar_w) =
            if let Some(lm) = self.layer_monitor {
                let border_rect = monitor_local_border_rect(
                    self.state.recording_region,
                    lm.bounds,
                    (lm.logical.2, lm.logical.3),
                    lm.scale,
                );
                let tb_bounds = self.layer_toolbar_bounds(&lm);
                if self.last_input_rect != Some(tb_bounds) {
                    crate::sys::layer_record::set_input_region(window, Some(&[tb_bounds]));
                    self.last_input_rect = Some(tb_bounds);
                }
                if let Some((index, label)) = tip_label {
                    // In the output's own pixels. The input region stays the bar's, so clicks go through the tooltip.
                    let rect = |b: Bounds<Pixels>| {
                        let at = |v: Pixels| (f32::from(v) * lm.scale).round() as i32;
                        Rect::new(at(b.origin.x), at(b.origin.y), at(b.size.width), at(b.size.height))
                    };
                    let largest = largest_tip(&self.state, lm.scale, cx).unwrap_or_default();
                    let placement = TipPlacement {
                        bar: rect(tb_bounds),
                        region: rect(border_rect),
                        area: Rect::new(0, 0, (lm.logical.2 * lm.scale) as i32, (lm.logical.3 * lm.scale) as i32),
                        scale: lm.scale,
                        largest: tip_pixels(largest, lm.scale),
                    };
                    let at = tip_rect(&placement, index, &label, window, cx);
                    tip = Some((label, in_window(at, (0, 0), lm.scale)));
                }
                (
                    f32::from(border_rect.origin.x),
                    f32::from(border_rect.origin.y),
                    f32::from(border_rect.size.width),
                    f32::from(border_rect.size.height),
                    f32::from(tb_bounds.origin.x),
                    f32::from(tb_bounds.origin.y),
                    f32::from(tb_bounds.size.width),
                )
            } else {
                // macOS: the pointer goes through the window except over the recorder bar (#1629).
                let tb_bounds = Bounds::new(
                    point(
                        px(self.geometry.toolbar_left_px as f32 / scale),
                        px(self.geometry.toolbar_top_px as f32 / scale),
                    ),
                    size(px(self.state.displayed_toolbar_width()), px(TOOLBAR_HEIGHT)),
                );
                crate::sys::pass_pointer_except(window, &[tb_bounds]);
                // Windows and X11: the window is cut to the border, the bar and its open tooltip, so the region inside
                // is hollow.
                let tip_at = tip_label.zip(self.geometry.tips).map(|((index, label), placement)| {
                    let at = tip_rect(&placement, index, &label, window, cx);
                    tip = Some((label, in_window(at, self.geometry.window_origin_px, scale)));
                    at
                });
                let shown = self.geometry.shown_region(!self.state.encoding, tip_at);
                if self.shown_region.as_ref() != Some(&shown)
                    && sharex_ui::native::set_shown_region(window, &shown, cx)
                {
                    self.shown_region = Some(shown);
                }
                (
                    self.geometry.frame_left_px as f32 / scale,
                    self.geometry.frame_top_px as f32 / scale,
                    self.geometry.frame_width_px as f32 / scale,
                    self.geometry.frame_height_px as f32 / scale,
                    self.geometry.toolbar_left_px as f32 / scale,
                    self.geometry.toolbar_top_px as f32 / scale,
                    self.state.displayed_toolbar_width(),
                )
            };

        let accent = self.state.accent().color();
        let border_layer = div()
            .absolute()
            .left(px(frame_left))
            .top(px(frame_top))
            .w(px(frame_w))
            .h(px(frame_h))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds: Bounds<Pixels>, _, window: &mut Window, _: &mut App| {
                        paint_dashed_rect(bounds, accent, window);
                    },
                )
                .size_full(),
            );

        let toolbar_content: gpui::AnyElement = if self.state.encoding {
            let pct = self.state.encoding_progress.unwrap_or(0);
            div()
                .size_full()
                .px(px(12.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!(
                            "{} {pct}%",
                            tr(sc::ScreenRecordForm_StartRecording_Encoding___)
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .h(px(6.0))
                        .rounded(px(3.0))
                        .bg(hsla(p.control_background_disabled))
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(pct as f32 / 100.0))
                                .bg(hsla(p.accent_start)),
                        ),
                )
                .into_any_element()
        } else if self.state.abort_confirmation_visible {
            let hover = hsla(p.control_background_hover);
            div()
                .size_full()
                .flex()
                .items_center()
                .gap(px(1.0))
                .child(
                    div()
                        .flex_1()
                        .px(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tr(sc::ScreenRecordWindow_Abort_this_recording)),
                )
                .child(
                    sharex_ui::a11y::button(div().id("sr-win-cancel-abort"), tr(sc::ScreenRecordWindow_Cancel))
                        .w(px(ACTION_BUTTON_WIDTH))
                        .h(px(40.0))
                        .bg(hsla(p.control_background))
                        .hover(move |s| s.bg(hover))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(tr(sc::ScreenRecordWindow_Cancel))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.state.cancel_abort();
                            this.reconfigure_geometry(window, cx);
                            cx.notify();
                        })),
                )
                .child(
                    sharex_ui::a11y::button(div().id("sr-win-confirm-abort"), tr(sc::ScreenRecordWindow_Abort))
                        .w(px(ACTION_BUTTON_WIDTH))
                        .h(px(40.0))
                        .rounded_r(px(7.0))
                        .bg(hsla(p.control_background))
                        .hover(move |s| s.bg(hover))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(tr(sc::ScreenRecordWindow_Abort))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.abort_immediately(window, cx);
                        })),
                )
                .into_any_element()
        } else {
            let status = self.state.status;
            let (start_label, pause_label) = (self.state.start_label(), self.state.pause_label());
            let start_icon = match status {
                ScreenRecordingStatus::Working
                | ScreenRecordingStatus::Recording
                | ScreenRecordingStatus::Paused => i::STOP,
                _ => i::CIRCLE_PLAY,
            };
            let pause_icon = match status {
                ScreenRecordingStatus::Waiting | ScreenRecordingStatus::Paused => i::PLAY,
                _ => i::PAUSE,
            };
            let dot_color = match status {
                ScreenRecordingStatus::Recording => RECORDING_RED,
                _ => GOLDENROD,
            };
            let timer_str = format_timer(self.state.displayed_duration(Instant::now()));
            let can_drag = self.state.can_drag_region();
            let timer_handle = self.state.show_timer.then(|| {
                div()
                    .id("sr-win-timer-drag")
                    .w(px(TIMER_WIDTH))
                    .h(px(40.0))
                    .flex_none()
                    .rounded_l(px(7.0))
                    .bg(hsla(p.background_panel))
                    .cursor(if can_drag { size_all() } else { CursorStyle::Arrow })
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(9.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, e: &gpui::MouseDownEvent, window, _| {
                            this.on_drag_start(e.position, window);
                        }),
                    )
                    .child(div().size(px(8.0)).rounded_full().bg(hsla(dot_color)))
                    .child(
                        div()
                            .text_font(sharex_ui::fonts::monospace())
                            .text_size(px(14.0))
                            .child(timer_str),
                    )
            });

            let can_restart = self.state.can_restart();
            let start_left_rounded = !self.state.show_timer;

            let mut row = div().size_full().flex().items_center();
            if let Some(handle) = timer_handle {
                row = row.child(handle);
            }
            row.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(1.0))
                    .child(
                        self.action_button(
                            "sr-win-start",
                            start_icon,
                            start_label,
                            true,
                            start_left_rounded,
                            false,
                            &p,
                            cx,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.start_stop(cx))),
                    )
                    .child(
                        self.action_button(
                            "sr-win-pause",
                            pause_icon,
                            pause_label,
                            true,
                            false,
                            false,
                            &p,
                            cx,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.pause_resume(cx))),
                    )
                    .child(
                        self.action_button(
                            "sr-win-restart",
                            i::RESET,
                            tr(sc::ScreenRecordWindow_Restart),
                            can_restart,
                            false,
                            false,
                            &p,
                            cx,
                        )
                        .when(can_restart, |d| {
                            d.on_click(cx.listener(|this, _, window, cx| this.restart(window, cx)))
                        }),
                    )
                    .child(
                        self.action_button(
                            "sr-win-abort",
                            i::CLOSE,
                            tr(sc::ScreenRecordWindow_Abort),
                            true,
                            false,
                            true,
                            &p,
                            cx,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.request_abort(window, cx))),
                    ),
            )
            .into_any_element()
        };

        let toolbar = div()
            .absolute()
            .left(px(toolbar_left))
            .top(px(toolbar_top))
            .w(px(toolbar_w))
            .h(px(TOOLBAR_HEIGHT))
            .rounded(px(8.0))
            .overflow_hidden()
            .bg(hsla(p.background_toolbar))
            .scaled_border(1.0)
            .border_color(hsla(p.border))
            .child(toolbar_content);

        div()
            .id("screen-record-window")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .text_color(hsla(p.text))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, window, cx| {
                if this.dragging.is_some() {
                    if e.pressed_button == Some(MouseButton::Left) {
                        this.on_drag_move(e.position, window, cx);
                    } else {
                        this.dragging = None;
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| {
                    this.dragging = None;
                }),
            )
            .when(!self.state.encoding, |d| d.child(border_layer))
            .child(toolbar)
            .children(tip.map(|(label, at)| bar_tip::placed(&label, &tip_style(cx), at, window, cx)))
    }
}

/// Where the tooltip `label` of the action button at `index` goes, in `placement`'s pixels.
fn tip_rect(placement: &TipPlacement, index: usize, label: &SharedString, window: &mut Window, cx: &App) -> Rect {
    let size = sharex_ui::tooltip::measure_styled(label, &tip_style(cx), window, cx);
    placement.tip(compact_button(index, placement.bar.width, placement.scale), tip_pixels(size, placement.scale))
}

/// `rect` in logical pixels from a window at `origin`.
fn in_window(rect: Rect, origin: (i32, i32), scale: f32) -> (f32, f32, f32, f32) {
    let logical = |v: i32| v as f32 / scale;
    (logical(rect.x - origin.0), logical(rect.y - origin.1), logical(rect.width), logical(rect.height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toolbar_width_calculations_match_avalonia_reference() {
        assert_eq!(current_toolbar_width(true, true), 461.0);
        assert_eq!(current_toolbar_width(false, true), 349.0);
        assert_eq!(current_toolbar_width(true, false), 277.0);
        assert_eq!(current_toolbar_width(false, false), 165.0);

        // Abort confirmation always expands to full 461px width.
        assert_eq!(displayed_toolbar_width(false, false, true), 461.0);
        assert_eq!(displayed_toolbar_width(false, false, false), 165.0);
    }

    #[test]
    fn whole_points_keep_the_border_and_bar_in_place() {
        // At 2x the frame 1px outside a region at an even pixel starts half a point out.
        let work = Rect::new(0, 0, 3840, 2160);
        let region = PixelRect::new(444, 224, 1280, 772);
        let px = RecordWindowGeometry::compute_in_pixels(region, TOOLBAR_WIDTH, Some(work), 2.0);
        assert_eq!(px.window_origin_px.1 % 2, 1);
        let pt = px.on_whole_points();
        for v in [pt.window_origin_px.0, pt.window_origin_px.1] {
            assert_eq!(v % 2, 0, "{pt:?}");
        }
        assert_eq!(pt.window_width_logical.fract(), 0.0);
        assert_eq!(pt.window_height_logical.fract(), 0.0);
        // The border, the bar and the region are where they were on screen, and the window still holds them.
        let at = |g: &RecordWindowGeometry, x: i32, y: i32| (g.window_origin_px.0 + x, g.window_origin_px.1 + y);
        assert_eq!(at(&pt, pt.frame_left_px, pt.frame_top_px), at(&px, px.frame_left_px, px.frame_top_px));
        assert_eq!(at(&pt, pt.toolbar_left_px, pt.toolbar_top_px), at(&px, px.toolbar_left_px, px.toolbar_top_px));
        assert_eq!(pt.region_for_origin(pt.window_origin_px, (1280, 772)), region);
        assert!(pt.window_width_logical * 2.0 >= (pt.frame_left_px + pt.frame_width_px) as f32);
        assert!(pt.window_height_logical * 2.0 >= (pt.toolbar_top_px + pt.toolbar_height_px) as f32);
        // The size doesn't depend on where the region is, so a drag never resizes the window.
        let moved = RecordWindowGeometry::compute_in_pixels(PixelRect::new(445, 225, 1280, 772), TOOLBAR_WIDTH, Some(work), 2.0);
        let moved = moved.on_whole_points();
        assert_eq!((moved.window_width_logical, moved.window_height_logical), (pt.window_width_logical, pt.window_height_logical));
        // At 1x nothing moves.
        let one = RecordWindowGeometry::compute_in_pixels(region, TOOLBAR_WIDTH, Some(work), 1.0);
        assert_eq!(one.on_whole_points(), one);
    }

    #[test]
    fn shown_region_is_the_bar_and_the_border_strips_only() {
        let work = Rect::new(0, 0, 1920, 1080);
        let g = RecordWindowGeometry::compute_in_pixels(PixelRect::new(200, 200, 640, 360), TOOLBAR_WIDTH, Some(work), 1.0);
        let parts = g.shown_region(true, None);
        assert_eq!(parts[0], ((g.toolbar_left_px, g.toolbar_top_px, 461, 42), 8.0));
        let strips: Vec<_> = parts[1..].iter().map(|p| p.0).collect();
        assert_eq!(strips, vec![(0, 0, 642, 1), (0, 361, 642, 1), (0, 1, 1, 360), (641, 1, 1, 360)]);
        // No point of the region itself is shown.
        let inside = |(x, y, w, h): sharex_ui::native::Rect, px: i32, py: i32| px >= x && py >= y && px < x + w && py < y + h;
        for (px, py) in [(1, 1), (320, 180), (640, 360)] {
            assert!(!parts.iter().any(|p| inside(p.0, px, py)), "({px}, {py})");
        }
        // While encoding there is no border, only the bar.
        assert_eq!(g.shown_region(false, None), parts[..1].to_vec());
    }

    fn holds(outer: Rect, inner: Rect) -> bool {
        inner.x >= outer.x && inner.y >= outer.y && inner.right() <= outer.right() && inner.bottom() <= outer.bottom()
    }

    fn window_rect(g: &RecordWindowGeometry) -> Rect {
        let px = |logical: f32| (logical * g.scale).ceil() as i32;
        Rect::new(g.window_origin_px.0, g.window_origin_px.1, px(g.window_width_logical), px(g.window_height_logical))
    }

    /// The reported bug: the window was cut to the bar, and a tooltip drawn in it to the bar's edge.
    #[test]
    fn the_window_has_room_for_every_buttons_whole_tooltip_and_shows_it() {
        let work = Rect::new(0, 0, 1920, 1040);
        let regions = [
            PixelRect::new(0, 0, 1920, 1080),
            PixelRect::new(600, 300, 640, 360),
            PixelRect::new(600, 600, 640, 400),
            PixelRect::new(600, 540, 640, 452),
            PixelRect::new(0, 0, 60, 60),
            PixelRect::new(1860, 980, 60, 60),
        ];
        for scale in [1.0, 1.25, 1.5, 2.0] {
            for (region, width) in regions.iter().flat_map(|r| [(*r, 277.0), (*r, 165.0)]) {
                let plain = RecordWindowGeometry::compute_in_pixels(region, width, Some(work), scale);
                let g = plain.with_tip_room((150.0, 32.0), Some(work));
                // The bar and the border stay where they were on screen, in a window that still holds them.
                assert_eq!(g.toolbar_rect(), plain.toolbar_rect());
                assert_eq!(g.region_for_origin(g.window_origin_px, (region.width, region.height)), region);
                assert!(holds(window_rect(&g), window_rect(&plain)));
                let tips = g.tips.unwrap();
                for index in [START, PAUSE, RESTART, ABORT] {
                    for size in [(40.0, 32.0), (150.0, 32.0)] {
                        let tip = tips.tip(compact_button(index, g.toolbar_width_px, scale), tip_pixels(size, scale));
                        assert!(holds(window_rect(&g), tip) && holds(work, tip), "{region:?} {scale} {tip:?} {g:?}");
                        // All of it is shown while it is open, and none of its place otherwise.
                        let (x, y) = (tip.x - g.window_origin_px.0, tip.y - g.window_origin_px.1);
                        let part = ((x, y, tip.width, tip.height), (TIP_RADIUS * scale).round());
                        assert_eq!(g.shown_region(true, Some(tip)).last(), Some(&part));
                        assert!(!g.shown_region(true, None).contains(&part));
                    }
                }
            }
        }
    }

    #[test]
    fn compact_buttons_are_where_the_bar_draws_them() {
        // Border 1, timer 112, then 40 wide buttons 1 apart, and the border again: 277.
        let at = |scale: f32| [START, PAUSE, RESTART, ABORT].map(|i| compact_button(i, (277.0 * scale).ceil() as i32, scale));
        assert_eq!(at(1.0), [(113, 40), (154, 40), (195, 40), (236, 40)]);
        assert_eq!(at(2.0), [(226, 80), (308, 80), (390, 80), (472, 80)]);
        // Without the timer.
        assert_eq!(compact_button(START, 165, 1.0), (1, 40));
    }

    #[test]
    fn geometry_places_toolbar_below_or_above_when_bottom_clipped() {
        let work = Rect::new(0, 0, 1920, 1080);
        let mid = RecordWindowGeometry::compute_in_pixels(
            PixelRect::new(200, 200, 640, 360),
            TOOLBAR_WIDTH,
            Some(work),
            1.0,
        );
        assert!(!mid.toolbar_above);
        assert_eq!(mid.frame_top_px, 0);
        assert_eq!(mid.toolbar_top_px, 362 + TOOLBAR_GAP_PIXELS);
        assert_eq!(
            mid.region_for_origin(mid.window_origin_px, (640, 360)),
            PixelRect::new(200, 200, 640, 360)
        );

        let bottom = RecordWindowGeometry::compute_in_pixels(
            PixelRect::new(200, 700, 640, 360),
            TOOLBAR_WIDTH,
            Some(work),
            1.0,
        );
        assert!(bottom.toolbar_above);
        assert_eq!(bottom.toolbar_top_px, 0);
        assert_eq!(bottom.frame_top_px, 42 + TOOLBAR_GAP_PIXELS);
        assert_eq!(
            bottom.region_for_origin(bottom.window_origin_px, (640, 360)),
            PixelRect::new(200, 700, 640, 360)
        );
    }

    #[test]
    fn geometry_keeps_toolbar_inside_work_area_for_fullscreen_region() {
        let work = Rect::new(0, 0, 3840, 2160);
        let full = RecordWindowGeometry::compute_in_pixels(
            PixelRect::new(0, 0, 3840, 2160),
            TOOLBAR_WIDTH,
            Some(work),
            1.25,
        );
        assert!(!full.toolbar_above);
        assert_eq!(full.frame_top_px, 0);
        let screen_tb_top = full.window_origin_px.1 + full.toolbar_top_px;
        let screen_tb_bottom = screen_tb_top + full.toolbar_height_px;
        assert!(screen_tb_top >= work.y);
        assert!(screen_tb_bottom <= work.y + work.height);
        assert!(full.window_height_logical <= 1728.0 + 2.0);
    }

    #[test]
    fn control_state_handles_pause_drag_retarget_restart_and_abort_confirmation() {
        let mut state = RecordControlState::new(PixelRect::new(100, 100, 640, 360));
        state.ask_confirmation_on_abort = true;
        let screen = PixelRect::new(0, 0, 1920, 1080);

        let t0 = Instant::now();
        state.change_state(ScreenRecordState::AfterRecordingStart, t0);
        assert_eq!(state.status, ScreenRecordingStatus::Recording);
        assert_eq!(state.accent(), BorderAccent::Recording);
        assert!(!state.can_drag_region());

        // Cannot drag while recording.
        assert!(!state.drag_region_to(PixelRect::new(200, 200, 640, 360), screen));

        // Pause allows dragging and retargeting on resume.
        assert_eq!(state.pause_resume(), vec![RecordControlAction::Pause]);
        assert_eq!(state.status, ScreenRecordingStatus::Paused);
        assert!(state.can_drag_region());
        assert!(state.drag_region_to(PixelRect::new(250, 180, 640, 360), screen));
        // Dragging outside screen bounds is rejected.
        assert!(!state.drag_region_to(PixelRect::new(1500, 180, 640, 360), screen));

        assert_eq!(
            state.pause_resume(),
            vec![RecordControlAction::Resume(Some(PixelRect::new(250, 180, 640, 360)))]
        );
        assert_eq!(state.status, ScreenRecordingStatus::Recording);

        // Requesting abort with confirmation shows the inline bar without aborting yet.
        assert!(state.request_abort().is_empty());
        assert!(state.abort_confirmation_visible);
        assert_eq!(state.displayed_toolbar_width(), TOOLBAR_WIDTH);
        state.cancel_abort();
        assert!(!state.abort_confirmation_visible);

        // Restart asks the manager to restart and returns to Waiting.
        assert_eq!(
            state.restart(),
            vec![
                RecordControlAction::Restart,
                RecordControlAction::WakeGate,
            ]
        );
        assert_eq!(state.status, ScreenRecordingStatus::Waiting);

        // Confirming abort stops and marks Aborted.
        assert_eq!(
            state.confirm_abort(),
            vec![RecordControlAction::Abort, RecordControlAction::WakeGate]
        );
        assert_eq!(state.status, ScreenRecordingStatus::Aborted);
    }

    #[test]
    fn timer_formatting_and_fixed_duration_countdown() {
        assert_eq!(format_timer(Duration::from_millis(0)), "00:00:00");
        assert_eq!(format_timer(Duration::from_millis(65_430)), "01:05:43");
        assert_eq!(format_timer(Duration::from_secs(2 * 60 * 60 + 5)), "120:05:00");

        let mut state = RecordControlState::new(PixelRect::new(0, 0, 320, 240));
        state.duration = Duration::from_secs(10);
        let t0 = Instant::now();
        state.start_recording_timer(t0);
        assert!(state.is_countdown);
        assert_eq!(
            state.displayed_duration(t0 + Duration::from_secs(3)),
            Duration::from_secs(7)
        );
        assert_eq!(
            state.displayed_duration(t0 + Duration::from_secs(15)),
            Duration::ZERO
        );
    }
}
