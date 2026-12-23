//! Screen recording orchestration, atomic output commits, and task pipeline handoff
//! (`ScreenRecordManager.cs`).

use super::record_window::{
    RecordControlAction, RecordControlState, ScreenRecordState, ScreenRecordWindow,
};
use super::setup_bar::{self, ScreenRecorderBarWindow};
use crate::state::AppState;
use gpui::{App, Global, WindowHandle};
use sharex_core::drawing::DRect;
use sharex_core::enums::{FFmpegVideoCodec, ScreenRecordOutput, ScreenRecordStartMethod};
use sharex_core::settings::{FFmpegOptions, TaskSettings, TaskSettingsCapture};
use sharex_core::task_helpers::{self, TaskMetadata};
use sharex_core::AfterCaptureTasks;
use sharex_l10n::{main as m, tr};
use sharex_record::{
    PixelRect, RecorderBackend, RecorderCallbacks, RecordingOptions, RecordingResult,
    RecordingTarget,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

static TEMP_NONCE: AtomicU64 = AtomicU64::new(1);

/// Returns whether even width and height are required for the current recording mode
/// (`ScreenRecordManager.cs` line 180).
pub fn is_even_size_required(use_native: bool, is_gif: bool, ffmpeg: &FFmpegOptions) -> bool {
    if use_native {
        !is_gif
    } else {
        ffmpeg.is_even_size_required()
    }
}

/// Intersects `region` with `screen_bounds`, optionally rounds width and height down to even
/// integers, and returns `None` when the resulting region is smaller than `2x2` pixels.
pub fn clamp_and_round_region(
    region: PixelRect,
    screen_bounds: PixelRect,
    even_size: bool,
) -> Option<PixelRect> {
    let x = region.x.max(screen_bounds.x);
    let y = region.y.max(screen_bounds.y);
    let right = region.right().min(screen_bounds.right());
    let bottom = region.bottom().min(screen_bounds.bottom());
    if right <= x || bottom <= y {
        return None;
    }
    let mut width = (right - x) as u32;
    let mut height = (bottom - y) as u32;
    if even_size {
        width &= !1;
        height &= !1;
    }
    (width >= 2 && height >= 2).then_some(PixelRect::new(x, y, width, height))
}

/// Determines the final output file extension for the recording.
///
/// Native mode writes `.gif` or `.mp4`; FFmpeg mode always uses `ffmpeg_options.extension()`
/// (two-pass lossless intermediate files are managed internally by `FfmpegRecorder`).
pub fn output_extension(use_native: bool, is_gif: bool, capture: &TaskSettingsCapture) -> &'static str {
    if use_native {
        if is_gif { "gif" } else { "mp4" }
    } else {
        capture.ffmpeg_options.extension()
    }
}

/// Builds a unique temporary recording path in the same directory as `final_path` so committing
/// the completed recording is an atomic rename on the same filesystem.
pub fn temp_recording_path(final_path: &Path, nonce: u64) -> PathBuf {
    let parent = final_path.parent().unwrap_or_else(|| Path::new(""));
    let stem = final_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "recording".to_string());
    let ext = final_path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    parent.join(format!("{stem}-recording-{nonce:016x}{ext}"))
}

/// Atomically moves `temp_path` to `final_path`. When `replace_existing` is false and `final_path`
/// already exists, returns an error without overwriting the existing file.
pub fn commit_temp_output(
    temp_path: &Path,
    final_path: &Path,
    replace_existing: bool,
) -> anyhow::Result<()> {
    // The messages are shown to the user (the recording's error box).
    let not_moved = |error: String| {
        anyhow::anyhow!(
            "{}",
            tr(m::ScreenRecord_OutputNotMoved)
                .replace("{0}", &final_path.display().to_string())
                .replace("{1}", &error)
                .replace("{2}", &temp_path.display().to_string())
        )
    };
    if !replace_existing && final_path.exists() {
        return Err(anyhow::anyhow!(
            "{}",
            tr(m::ScreenRecord_OutputExists).replace("{0}", &final_path.display().to_string()).replace("{1}", &temp_path.display().to_string())
        ));
    }
    if let Some(parent) = final_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::rename(temp_path, final_path) {
        Ok(()) => Ok(()),
        Err(err) if replace_existing && final_path.exists() => {
            std::fs::remove_file(final_path)?;
            std::fs::rename(temp_path, final_path).map_err(|e| not_moved(format!("{e} ({err})")))
        }
        Err(err) => Err(not_moved(err.to_string())),
    }
}

/// How much longer than its duration an FFmpeg recording may run before it is stopped.
const FFMPEG_DURATION_SLACK: Duration = Duration::from_secs(10);

/// Configuration for a pure, testable [`RecordingSession`].
#[derive(Clone, Debug)]
pub struct RecordingSessionConfig {
    pub final_output_path: PathBuf,
    pub replace_existing: bool,
    pub capture: TaskSettingsCapture,
    pub region: PixelRect,
    pub capture_window: Option<u64>,
    pub is_gif: bool,
    pub use_native: bool,
    /// The FFmpeg the app uses; the default folders are searched without one.
    pub ffmpeg_path: Option<PathBuf>,
}

/// Outcome of a [`RecordingSession`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordingSessionOutcome {
    Completed {
        path: PathBuf,
        result: RecordingResult,
    },
    Aborted,
    Failed(String),
}

/// Commands sent from the UI/hotkeys to the background recording runner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunnerCommand {
    WakeGate,
    Pause,
    Resume(Option<PixelRect>),
    /// The region the countdown and a restart record ([`RecordControlAction::MoveRegion`]).
    MoveRegion(PixelRect),
    Stop,
    Abort,
    Restart,
}

/// Events sent from the background recording runner back to the UI.
#[derive(Clone, Debug)]
pub enum RunnerEvent {
    State(ScreenRecordState),
    Countdown(Duration),
    EncodingProgress(u8),
    Diagnostic(String),
    Finished(RecordingSessionOutcome),
}

/// Pure session orchestrator driving any `RecorderBackend` factory (used directly with
/// `sharex_record::FakeRecorder` in tests and with native/FFmpeg backends at runtime).
pub struct RecordingSession<F> {
    config: RecordingSessionConfig,
    factory: F,
}

impl<F> RecordingSession<F>
where
    F: FnMut(RecordingOptions, RecorderCallbacks) -> anyhow::Result<Box<dyn RecorderBackend>>,
{
    pub fn new(config: RecordingSessionConfig, factory: F) -> Self {
        Self { config, factory }
    }

    /// Runs the recording lifecycle synchronously (on a worker thread in production, or directly in
    /// unit tests), reading commands from `cmd_rx` and pushing UI updates to `emit`.
    pub fn run(
        mut self,
        cmd_rx: &mpsc::Receiver<RunnerCommand>,
        mut emit: impl FnMut(RunnerEvent),
    ) -> RecordingSessionOutcome {
        let nonce = TEMP_NONCE.fetch_add(1, Ordering::Relaxed);
        let temp_path = temp_recording_path(&self.config.final_output_path, nonce);
        let mut current_region = self.config.region;

        loop {
            let target = match self.config.capture_window {
                Some(handle) if handle != 0 => RecordingTarget::Window(handle),
                _ => RecordingTarget::Region(current_region),
            };
            let mut options = RecordingOptions::from_task_settings(
                &self.config.capture,
                &temp_path,
                target,
            );
            if let Some(path) = &self.config.ffmpeg_path {
                options.ffmpeg_path = path.clone();
            }
            if self.config.is_gif {
                options.capture_system_audio = false;
                options.capture_microphone = false;
            }

            let (cb_tx, cb_rx) = mpsc::channel::<RunnerEvent>();
            let callbacks = RecorderCallbacks {
                on_diagnostic: Some({
                    let tx = cb_tx.clone();
                    Arc::new(move |msg| {
                        let _ = tx.send(RunnerEvent::Diagnostic(msg));
                    })
                }),
                on_encoding_progress: Some({
                    let tx = cb_tx.clone();
                    Arc::new(move |pct| {
                        let _ = tx.send(RunnerEvent::EncodingProgress(pct));
                    })
                }),
            };

            let mut recorder = match (self.factory)(options.clone(), callbacks) {
                Ok(r) => r,
                Err(e) => {
                    let _ = std::fs::remove_file(&temp_path);
                    let outcome = RecordingSessionOutcome::Failed(format!("{e:#}"));
                    emit(RunnerEvent::Finished(outcome.clone()));
                    return outcome;
                }
            };

            emit(RunnerEvent::State(ScreenRecordState::BeforeStart));
            if let Err(e) = recorder.prepare() {
                let _ = std::fs::remove_file(&temp_path);
                let outcome = RecordingSessionOutcome::Failed(format!("{e:#}"));
                emit(RunnerEvent::Finished(outcome.clone()));
                return outcome;
            }

            // Start delay countdown.
            let delay = if self.config.capture.screen_record_start_delay_enabled
                && self.config.capture.screen_record_start_delay > 0.0
            {
                Duration::try_from_secs_f32(self.config.capture.screen_record_start_delay)
                    .unwrap_or(Duration::ZERO)
            } else {
                Duration::ZERO
            };

            let mut aborted_early = false;
            let mut restart_requested = false;
            if delay > Duration::ZERO {
                emit(RunnerEvent::Countdown(delay));
                let deadline = Instant::now() + delay;
                while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
                    if rem.is_zero() {
                        break;
                    }
                    match cmd_rx.recv_timeout(rem.min(Duration::from_millis(20))) {
                        Ok(RunnerCommand::WakeGate) => break,
                        Ok(RunnerCommand::Abort) | Ok(RunnerCommand::Stop) => {
                            aborted_early = true;
                            break;
                        }
                        Ok(RunnerCommand::Restart) => {
                            restart_requested = true;
                            break;
                        }
                        Ok(RunnerCommand::MoveRegion(moved)) => {
                            current_region = moved;
                        }
                        Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            aborted_early = true;
                            break;
                        }
                    }
                }
            }

            if aborted_early {
                recorder.request_abort();
                let _ = std::fs::remove_file(&temp_path);
                emit(RunnerEvent::State(ScreenRecordState::RecordingEnd));
                emit(RunnerEvent::Finished(RecordingSessionOutcome::Aborted));
                return RecordingSessionOutcome::Aborted;
            }
            if restart_requested {
                recorder.request_abort();
                let _ = std::fs::remove_file(&temp_path);
                continue;
            }

            // If region moved before start, rebuild recorder for final coordinates.
            if self.config.capture_window.is_none()
                && options.target != RecordingTarget::Region(current_region)
            {
                let mut moved_opts = options;
                moved_opts.target = RecordingTarget::Region(current_region);
                let callbacks2 = RecorderCallbacks {
                    on_diagnostic: Some({
                        let tx = cb_tx.clone();
                        Arc::new(move |msg| {
                            let _ = tx.send(RunnerEvent::Diagnostic(msg));
                        })
                    }),
                    on_encoding_progress: Some({
                        let tx = cb_tx;
                        Arc::new(move |pct| {
                            let _ = tx.send(RunnerEvent::EncodingProgress(pct));
                        })
                    }),
                };
                recorder = match (self.factory)(moved_opts, callbacks2) {
                    Ok(r) => r,
                    Err(e) => {
                        let _ = std::fs::remove_file(&temp_path);
                        let outcome = RecordingSessionOutcome::Failed(format!("{e:#}"));
                        emit(RunnerEvent::Finished(outcome.clone()));
                        return outcome;
                    }
                };
                if let Err(e) = recorder.prepare() {
                    let _ = std::fs::remove_file(&temp_path);
                    let outcome = RecordingSessionOutcome::Failed(format!("{e:#}"));
                    emit(RunnerEvent::Finished(outcome.clone()));
                    return outcome;
                }
            }

            emit(RunnerEvent::State(ScreenRecordState::AfterStart));
            if let Err(e) = recorder.start() {
                let _ = std::fs::remove_file(&temp_path);
                emit(RunnerEvent::State(ScreenRecordState::RecordingEnd));
                let outcome = RecordingSessionOutcome::Failed(format!("{e:#}"));
                emit(RunnerEvent::Finished(outcome.clone()));
                return outcome;
            }
            emit(RunnerEvent::State(ScreenRecordState::AfterRecordingStart));

            // Active capture loop: process Pause/Resume/Stop/Abort/Restart and fixed duration.
            let fixed_duration = if self.config.capture.screen_record_fixed_duration
                && self.config.capture.screen_record_duration > 0.0
            {
                Duration::try_from_secs_f32(self.config.capture.screen_record_duration)
                    .unwrap_or(Duration::ZERO)
            } else {
                Duration::ZERO
            };
            let mut active_elapsed = Duration::ZERO;
            let mut segment_start = Some(Instant::now());
            let mut aborted = false;
            let mut stopped = false;

            let mut pending_progress = Vec::new();
            while !aborted && !stopped && !restart_requested {
                while let Ok(ev) = cb_rx.try_recv() {
                    if let RunnerEvent::EncodingProgress(pct) = ev {
                        pending_progress.push(pct);
                    } else {
                        emit(ev);
                    }
                }

                // The recorded window closed, FFmpeg reached its duration or failed: `wait` tells which.
                if !recorder.is_paused() && !recorder.is_recording() {
                    break;
                }

                if fixed_duration > Duration::ZERO {
                    let current_elapsed = active_elapsed
                        + segment_start.map_or(Duration::ZERO, |s| s.elapsed());
                    // FFmpeg counts the duration itself (`-t`) and only from when its devices are open, so stopping it
                    // here would cut the recording short. This is for custom commands without `$duration$`.
                    let slack = if self.config.use_native { Duration::ZERO } else { FFMPEG_DURATION_SLACK };
                    if current_elapsed >= fixed_duration + slack {
                        recorder.request_stop();
                        break;
                    }
                }

                match cmd_rx.recv_timeout(Duration::from_millis(20)) {
                    Ok(RunnerCommand::Pause) => {
                        if let Some(s) = segment_start.take() {
                            active_elapsed += s.elapsed();
                        }
                        if let Err(e) = recorder.pause() {
                            emit(RunnerEvent::Diagnostic(format!("pause failed: {e:#}")));
                        }
                    }
                    Ok(RunnerCommand::Resume(moved)) => {
                        if let Some(r) = moved {
                            current_region = r;
                        }
                        let arg = if self.config.capture_window.is_none() {
                            moved
                        } else {
                            None
                        };
                        if let Err(e) = recorder.resume(arg) {
                            emit(RunnerEvent::Diagnostic(format!("resume failed: {e:#}")));
                        }
                        if segment_start.is_none() {
                            segment_start = Some(Instant::now());
                        }
                    }
                    // Moved while paused: the recorder follows on Resume, a Restart starts from here.
                    Ok(RunnerCommand::MoveRegion(moved)) => {
                        current_region = moved;
                    }
                    Ok(RunnerCommand::Stop) => {
                        recorder.request_stop();
                        stopped = true;
                    }
                    Ok(RunnerCommand::Abort) => {
                        recorder.request_abort();
                        aborted = true;
                    }
                    Ok(RunnerCommand::Restart) => {
                        recorder.request_abort();
                        restart_requested = true;
                    }
                    Ok(RunnerCommand::WakeGate) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        recorder.request_stop();
                        stopped = true;
                    }
                }
            }

            // Capture has ended: show it on the bar now, not after finalization. A GIF is always
            // encoded after capture, so its bar switches to the encoding state straight away; other
            // outputs (FFmpeg two-pass) switch on their first progress report.
            emit(RunnerEvent::State(ScreenRecordState::RecordingEnd));
            let suppress_encoding = aborted || restart_requested;
            let mut saw_encoding = false;
            if self.config.is_gif && !suppress_encoding {
                saw_encoding = true;
                emit(RunnerEvent::State(ScreenRecordState::Encoding));
            }
            let mut forward = |ev: RunnerEvent| {
                if let RunnerEvent::EncodingProgress(pct) = ev {
                    if suppress_encoding {
                        return;
                    }
                    if !saw_encoding {
                        saw_encoding = true;
                        emit(RunnerEvent::State(ScreenRecordState::Encoding));
                    }
                    emit(RunnerEvent::EncodingProgress(pct));
                } else {
                    emit(ev);
                }
            };
            for pct in pending_progress {
                forward(RunnerEvent::EncodingProgress(pct));
            }
            // Abort still works while a GIF encodes (#719): the recorder stops between frames.
            // A restarted attempt leaves its commands queued for the next attempt.
            let commands = (!aborted && !restart_requested).then_some(cmd_rx);
            let waited = wait_forwarding_events(recorder.as_mut(), &cb_rx, commands, &mut forward);

            if restart_requested {
                let _ = std::fs::remove_file(&temp_path);
                continue;
            }

            if aborted || waited.aborted {
                let _ = std::fs::remove_file(&temp_path);
                emit(RunnerEvent::Finished(RecordingSessionOutcome::Aborted));
                return RecordingSessionOutcome::Aborted;
            }

            match waited.result {
                Ok(mut result) => {
                    if let Err(e) = commit_temp_output(
                        &temp_path,
                        &self.config.final_output_path,
                        self.config.replace_existing,
                    ) {
                        let outcome = RecordingSessionOutcome::Failed(format!("{e:#}"));
                        emit(RunnerEvent::Finished(outcome.clone()));
                        return outcome;
                    }
                    result.output_path = self.config.final_output_path.clone();
                    let outcome = RecordingSessionOutcome::Completed {
                        path: self.config.final_output_path.clone(),
                        result,
                    };
                    emit(RunnerEvent::Finished(outcome.clone()));
                    return outcome;
                }
                Err(e) => {
                    let _ = std::fs::remove_file(&temp_path);
                    let outcome = RecordingSessionOutcome::Failed(format!("{e:#}"));
                    emit(RunnerEvent::Finished(outcome.clone()));
                    return outcome;
                }
            }
        }
    }
}

/// What [`wait_forwarding_events`] returns: the recorder's result, and whether an Abort command
/// arrived while it was finishing.
struct WaitOutcome {
    result: anyhow::Result<RecordingResult>,
    aborted: bool,
}

/// Runs `recorder.wait()` (which finalizes and encodes the output, and can take minutes for a large
/// GIF) on a scoped thread while forwarding the recorder's callback events to `forward` as they
/// arrive, so the recording bar shows encoding progress live instead of in one burst at the end.
///
/// When `cmd_rx` is given, an Abort read from it meanwhile goes to the recorder's
/// [`sharex_record::AbortHandle`], which stops the encode between frames and discards its output;
/// progress after it is not forwarded. Other commands have nothing left to act on once the
/// session is finishing and are dropped.
fn wait_forwarding_events(
    recorder: &mut dyn RecorderBackend,
    cb_rx: &mpsc::Receiver<RunnerEvent>,
    cmd_rx: Option<&mpsc::Receiver<RunnerCommand>>,
    forward: &mut impl FnMut(RunnerEvent),
) -> WaitOutcome {
    let abort_handle = recorder.abort_handle();
    let mut aborted = false;
    let mut forward_unless_aborted = |ev: RunnerEvent, aborted: bool| {
        if !(aborted && matches!(ev, RunnerEvent::EncodingProgress(_))) {
            forward(ev);
        }
    };
    std::thread::scope(|scope| {
        let waiter = scope.spawn(move || recorder.wait());
        let poll_abort = |aborted: &mut bool| {
            while let Some(Ok(cmd)) = cmd_rx.map(mpsc::Receiver::try_recv) {
                if cmd == RunnerCommand::Abort && !*aborted {
                    *aborted = true;
                    if let Some(handle) = &abort_handle {
                        handle.abort();
                    }
                }
            }
        };
        // The runner still holds a sender, so the channel never disconnects: stop when the waiter does.
        while !waiter.is_finished() {
            poll_abort(&mut aborted);
            match cb_rx.recv_timeout(Duration::from_millis(20)) {
                Ok(ev) => forward_unless_aborted(ev, aborted),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        let result = waiter
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("the recorder panicked while finishing the recording")));
        poll_abort(&mut aborted);
        // Events sent just before wait() returned (such as the final 100%).
        while let Ok(ev) = cb_rx.try_recv() {
            forward_unless_aborted(ev, aborted);
        }
        WaitOutcome { result, aborted }
    })
}

/// Active screen recording phase tracked globally in GPUI `App`.
#[derive(Default)]
struct ScreenRecordGlobal {
    phase: ActivePhase,
    highlighter_started_by_recording: bool,
}

#[derive(Default)]
enum ActivePhase {
    #[default]
    Idle,
    /// The region is being selected, or the recording is being prepared once it is chosen.
    SelectingRegion,
    SetupBar(WindowHandle<ScreenRecorderBarWindow>),
    Recording {
        window: WindowHandle<ScreenRecordWindow>,
        cmd_tx: mpsc::Sender<RunnerCommand>,
    },
}

impl Global for ScreenRecordGlobal {}

/// `ScreenRecordManager.IsRecording`: the setup bar is open or the recording runs. Selecting the region does not
/// count yet, as C# sets it once the region is chosen.
pub fn is_recording_active(cx: &App) -> bool {
    cx.try_global::<ScreenRecordGlobal>().is_some_and(|g| matches!(g.phase, ActivePhase::SetupBar(_) | ActivePhase::Recording { .. }))
}

/// Toggle entrypoint matching `ScreenRecordManager.StartStopRecording`.
pub fn start_stop_recording(
    output: ScreenRecordOutput,
    start_method: ScreenRecordStartMethod,
    task: TaskSettings,
    cx: &mut App,
) {
    // Picked in the tray menu: the region is selected on a screenshot, which waits for the menu to leave the screen.
    crate::tray_menu::after_menu_gone(cx, move |cx| start_stop_recording_now(output, start_method, task, cx));
}

fn start_stop_recording_now(
    output: ScreenRecordOutput,
    start_method: ScreenRecordStartMethod,
    task: TaskSettings,
    cx: &mut App,
) {
    let existing = cx.try_global::<ScreenRecordGlobal>().map(|g| match &g.phase {
        ActivePhase::Idle => 0u8,
        ActivePhase::SelectingRegion => 1,
        ActivePhase::SetupBar(_) => 2,
        ActivePhase::Recording { .. } => 3,
    });
    match existing.unwrap_or(0) {
        1 => return,
        2 => {
            if let ActivePhase::SetupBar(bar) = cx.default_global::<ScreenRecordGlobal>().phase {
                let _ = bar.update(cx, |view, window, cx| view.request_record(window, cx));
            }
            return;
        }
        3 => {
            if let ActivePhase::Recording { window, .. } =
                &cx.default_global::<ScreenRecordGlobal>().phase
            {
                let window = *window;
                let _ = window.update(cx, |view, _, cx| view.start_stop(cx));
            }
            return;
        }
        _ => {}
    }

    start_recording(output, start_method, task, cx);
}

/// `ScreenRecordManager.StopRecording`.
pub fn stop_recording(cx: &mut App) {
    let phase = std::mem::take(&mut cx.default_global::<ScreenRecordGlobal>().phase);
    match phase {
        ActivePhase::SetupBar(bar) => {
            let _ = bar.update(cx, |view, window, cx| view.cancel(window, cx));
        }
        ActivePhase::Recording { window, cmd_tx } => {
            cx.default_global::<ScreenRecordGlobal>().phase = ActivePhase::Recording {
                window,
                cmd_tx,
            };
            let _ = window.update(cx, |view, _, cx| view.stop(cx));
        }
        other => {
            cx.default_global::<ScreenRecordGlobal>().phase = other;
        }
    }
}

/// `ScreenRecordManager.PauseScreenRecording`.
pub fn pause_resume_recording(cx: &mut App) {
    if let ActivePhase::Recording { window, .. } = &cx.default_global::<ScreenRecordGlobal>().phase
    {
        let window = *window;
        let _ = window.update(cx, |view, _, cx| view.pause_resume(cx));
    }
}

/// `ScreenRecordManager.AbortRecording`.
pub fn abort_recording(cx: &mut App) {
    let phase = std::mem::take(&mut cx.default_global::<ScreenRecordGlobal>().phase);
    match phase {
        ActivePhase::SetupBar(bar) => {
            let _ = bar.update(cx, |view, window, cx| view.cancel(window, cx));
        }
        ActivePhase::Recording { window, cmd_tx } => {
            cx.default_global::<ScreenRecordGlobal>().phase = ActivePhase::Recording {
                window,
                cmd_tx,
            };
            let _ = window.update(cx, |view, win, cx| view.abort_immediately(win, cx));
        }
        // Nothing is recording yet (C# returns unless `IsRecording`): keep the phase, so a second record hotkey
        // still sees the open selection.
        ActivePhase::SelectingRegion => cx.default_global::<ScreenRecordGlobal>().phase = ActivePhase::SelectingRegion,
        ActivePhase::Idle => {}
    }
}

/// The bounding box of every monitor, in physical pixels (1920 x 1080 when none is found).
pub(super) fn virtual_screen_bounds() -> PixelRect {
    let monitors = sharex_capture::monitors().unwrap_or_default();
    monitors
        .iter()
        .map(|m| PixelRect::new(m.bounds.x, m.bounds.y, m.bounds.width, m.bounds.height))
        .reduce(|a, b| {
            let x = a.x.min(b.x);
            let y = a.y.min(b.y);
            let r = a.right().max(b.right());
            let bot = a.bottom().max(b.bottom());
            PixelRect::new(x, y, (r - x).max(0) as u32, (bot - y).max(0) as u32)
        })
        .unwrap_or(PixelRect::new(0, 0, 1920, 1080))
}

fn start_recording(
    output: ScreenRecordOutput,
    start_method: ScreenRecordStartMethod,
    mut task: TaskSettings,
    cx: &mut App,
) {
    let is_gif = output == ScreenRecordOutput::GIF;
    let use_native = task.capture().screen_record_use_native;

    if !use_native {
        let cap = task.capture_settings.get_or_insert_with(Default::default);
        if is_gif {
            cap.ffmpeg_options.video_codec = FFmpegVideoCodec::gif;
        }
        if cap.ffmpeg_options.is_animated_image() {
            cap.screen_record_two_pass_encoding = true;
        }
        if !cap.ffmpeg_options.is_source_selected() {
            let title = format!("ShareX - {}", tr(m::FFmpeg_FFmpeg_error));
            let msg = crate::message_box::MessageBox::new(
                tr(m::FFmpeg_FFmpeg_video_and_audio_source_both_can_t_be__None__),
                title,
                crate::message_box::Buttons::Ok,
            )
            .icon(crate::message_box::Icon::Warning);
            crate::message_box::show_over_active(msg, |_, _, _| {}, cx);
            return;
        }
    }

    if task.general().toast_window_auto_hide {
        crate::notification::close_active(cx);
    }

    match start_method {
        ScreenRecordStartMethod::Region => {
            cx.default_global::<ScreenRecordGlobal>().phase = ActivePhase::SelectingRegion;
            let screenshot = match crate::jobs::capture_screen(&task) {
                Ok(s) => s,
                Err(e) => {
                    log::error!("capture for region selection failed: {e:#}");
                    cx.default_global::<ScreenRecordGlobal>().phase = ActivePhase::Idle;
                    return;
                }
            };
            let mut options = crate::jobs::region_options(&task.capture().region_capture_options);
            options.allow_multiple_regions = false;
            options.enable_annotations = false;
            let screenshot = crate::jobs::restrict_to_active_monitor(screenshot, &options);
            let editor_options = task.image_editor_options();
            let task_for_cb = task.clone();
            let res = sharex_region::start(
                screenshot,
                options,
                editor_options,
                cx,
                move |result, opts, cx| {
                    crate::jobs::save_region_options(&task_for_cb, opts, cx);
                    match result {
                        sharex_region::RegionResult::Captured { rect, window, .. } => {
                            // `TaskMetadata.UpdateInfo(selection.WindowInfo)`: the window's title and its process's
                            // name, which Region Capture's window list leaves out (as for an image region capture).
                            let meta = match window {
                                Some(w) => TaskMetadata {
                                    window_title: Some(w.title),
                                    process_name: Some(region_window_process(w.app_name, w.pid)),
                                    ..Default::default()
                                },
                                None => TaskMetadata::default(),
                            };
                            let pr = PixelRect::new(rect.x, rect.y, rect.width, rect.height);
                            continue_after_selection(
                                output,
                                start_method,
                                task_for_cb,
                                pr,
                                None,
                                meta,
                                cx,
                            );
                        }
                        _ => {
                            cx.default_global::<ScreenRecordGlobal>().phase = ActivePhase::Idle;
                        }
                    }
                },
            );
            if let Err(e) = res {
                log::error!("region selection failed: {e:#}");
                cx.default_global::<ScreenRecordGlobal>().phase = ActivePhase::Idle;
            }
        }
        ScreenRecordStartMethod::ActiveWindow => {
            let Some((window, client)) = sharex_capture::active_window() else {
                return;
            };
            let rect = if task.capture().capture_client_area {
                client
            } else {
                window.bounds
            };
            // `if (!CaptureClientArea) captureWindow = handle`: the native recorder records the window itself, wherever it
            // goes. Not on Wayland, where a window is only recorded after picking it in the portal's dialog.
            let wayland = sharex_region::overlay::session_is_wayland(std::env::var("WAYLAND_DISPLAY").ok().as_deref());
            let capture = task.capture();
            let capture_window = (capture.screen_record_use_native && !capture.capture_client_area && !wayland && window.handle != 0).then_some(window.handle);
            let meta = TaskMetadata {
                window_title: Some(window.title),
                process_name: Some(window.app_name),
                ..Default::default()
            };
            let pr = PixelRect::new(rect.x, rect.y, rect.width, rect.height);
            continue_after_selection(output, start_method, task, pr, capture_window, meta, cx);
        }
        ScreenRecordStartMethod::CustomRegion => {
            let r = task.capture().capture_custom_region;
            let pr = PixelRect::from(r);
            continue_after_selection(
                output,
                start_method,
                task,
                pr,
                None,
                TaskMetadata::default(),
                cx,
            );
        }
        ScreenRecordStartMethod::LastRegion => {
            let r = AppState::get(cx).config.screen_record_region;
            let pr = PixelRect::from(r);
            continue_after_selection(
                output,
                start_method,
                task,
                pr,
                None,
                TaskMetadata::default(),
                cx,
            );
        }
    }
}

/// The process name of the window a region was selected on: Region Capture's window list leaves it empty on
/// Windows, so it is looked up from the window's process (`WindowInfo.ProcessName`), as `jobs` does for images.
/// Without it the file name keeps `%pn` (`NameFormatPatternActiveWindow` is chosen for the window's title).
fn region_window_process(app_name: String, pid: u32) -> String {
    region_window_process_with(app_name, pid, sharex_capture::process_name)
}

fn region_window_process_with(app_name: String, pid: u32, lookup: impl Fn(u32) -> String) -> String {
    if app_name.is_empty() { lookup(pid) } else { app_name }
}

fn continue_after_selection(
    output: ScreenRecordOutput,
    start_method: ScreenRecordStartMethod,
    mut task: TaskSettings,
    raw_region: PixelRect,
    capture_window: Option<u64>,
    metadata: TaskMetadata,
    cx: &mut App,
) {
    let is_gif = output == ScreenRecordOutput::GIF;
    let capture = task.capture();
    let use_native = capture.screen_record_use_native;
    let even_size = is_even_size_required(use_native, is_gif, &capture.ffmpeg_options);
    let screen_bounds = virtual_screen_bounds();
    let Some(region) = clamp_and_round_region(raw_region, screen_bounds, even_size) else {
        cx.default_global::<ScreenRecordGlobal>().phase = ActivePhase::Idle;
        return;
    };

    if capture.screen_record_show_bar {
        let use_gif_fps = is_gif
            || (!use_native && capture.ffmpeg_options.video_codec == FFmpegVideoCodec::gif);
        // Listing the devices and opening the bar take a moment, in which another record hotkey must not start over.
        cx.default_global::<ScreenRecordGlobal>().phase = ActivePhase::SelectingRegion;
        let opening = setup_bar::open(&task, region, capture_window, use_gif_fps, use_native, cx);
        // GPUI opens the bar asynchronously; its phase starts once it is open.
        sharex_ui::when_open(opening, cx, move |opened, cx| match opened {
            Ok((handle, rx)) => {
                cx.default_global::<ScreenRecordGlobal>().phase = ActivePhase::SetupBar(handle);
                cx.spawn(async move |cx| {
                    let result = rx.recv().await.ok();
                    cx.update(|cx| {
                        let Some(res) = result else {
                            cx.default_global::<ScreenRecordGlobal>().phase = ActivePhase::Idle;
                            return;
                        };
                        {
                            let state = AppState::get_mut(cx);
                            res.settings.commit(&mut task, state);
                            state.save();
                        }
                        if !res.record {
                            cx.default_global::<ScreenRecordGlobal>().phase = ActivePhase::Idle;
                            return;
                        }
                        begin_live_recording(
                            output,
                            start_method,
                            task,
                            res.region,
                            res.capture_window,
                            metadata,
                            cx,
                        );
                    });
                })
                .detach();
            }
            Err(e) => {
                log::error!("opening screen recorder bar failed: {e:#}");
                cx.default_global::<ScreenRecordGlobal>().phase = ActivePhase::Idle;
                sharex_ui::message_box::show_error(format!("{e:#}"), "ShareX".into(), |_| {}, cx);
            }
        });
    } else {
        begin_live_recording(
            output,
            start_method,
            task,
            region,
            capture_window,
            metadata,
            cx,
        );
    }
}

/// Output folder for a screen recording: uses a temporary sandbox directory in `-sandbox` mode so
/// recordings never write into the user's personal folder.
fn recording_output_folder(
    paths: &sharex_core::AppPaths,
    config: &sharex_core::settings::ApplicationConfig,
    task: &TaskSettings,
    metadata: &TaskMetadata,
) -> PathBuf {
    if paths.sandbox {
        crate::state::sandbox_temp_folder()
    } else {
        task_helpers::get_screenshots_folder(paths, config, task, metadata)
    }
}

fn begin_live_recording(
    output: ScreenRecordOutput,
    start_method: ScreenRecordStartMethod,
    task: TaskSettings,
    region: PixelRect,
    capture_window: Option<u64>,
    metadata: TaskMetadata,
    cx: &mut App,
) {
    // Until the recording window opens (the file-exists question may wait first), record hotkeys see a recording
    // being set up, not the setup bar that has already closed, nor nothing that would start a second one.
    cx.default_global::<ScreenRecordGlobal>().phase = ActivePhase::SelectingRegion;
    let is_gif = output == ScreenRecordOutput::GIF;
    let capture = task.capture();
    let use_native = capture.screen_record_use_native;
    let ext = output_extension(use_native, is_gif, &capture);

    // Save last screen record region to ApplicationConfig.
    let (requested_path, file_exist_action) = {
        let state = AppState::get_mut(cx);
        state.config.screen_record_region = DRect::from(region);
        let folder = recording_output_folder(
            &state.paths,
            &state.config,
            &task,
            &metadata,
        );
        let file_name = task_helpers::get_file_name(&mut state.config, &task, Some(ext), &metadata);
        (folder.join(file_name), task.image().file_exist_action)
    };

    cx.spawn(async move |cx| {
        // Both recorders write a temp file that replaces this one only when the user chose to overwrite it.
        let overwrite_candidate = requested_path.exists();
        let resolved_path =
            crate::file_exist_window::handle_exists_file(requested_path.clone(), file_exist_action, cx)
                .await;
        cx.update(|cx| {
            let Some(final_path) = resolved_path else {
                cx.default_global::<ScreenRecordGlobal>().phase = ActivePhase::Idle;
                return;
            };
            let replace_existing = overwrite_candidate && final_path == requested_path;
            launch_recording_window_and_runner(
                is_gif,
                start_method,
                task,
                region,
                capture_window,
                final_path,
                replace_existing,
                metadata,
                cx,
            );
        });
    })
    .detach();
}

#[allow(clippy::too_many_arguments)]
fn launch_recording_window_and_runner(
    is_gif: bool,
    start_method: ScreenRecordStartMethod,
    task: TaskSettings,
    region: PixelRect,
    capture_window: Option<u64>,
    final_path: PathBuf,
    replace_existing: bool,
    metadata: TaskMetadata,
    cx: &mut App,
) {
    let capture = task.capture();
    let use_native = capture.screen_record_use_native;
    let pointer_folder = super::pointer_log::folder(&crate::state::AppState::get(cx).paths);

    let mut control_state = RecordControlState::new(region);
    control_state.capture_window = capture_window;
    // Both native and FFmpeg `RecorderBackend` implementations support in-process pause/resume.
    control_state.exclude_from_capture = use_native;
    control_state.ask_confirmation_on_abort = capture.screen_record_ask_confirmation_on_abort;
    control_state.show_timer = capture.screen_record_show_timer;
    control_state.show_button_labels = capture.screen_record_show_button_labels;
    if capture.screen_record_fixed_duration && capture.screen_record_duration > 0.0 {
        control_state.duration =
            Duration::try_from_secs_f32(capture.screen_record_duration).unwrap_or(Duration::ZERO);
    }

    let (cmd_tx, cmd_rx) = mpsc::channel::<RunnerCommand>();
    let cmd_tx_for_ui = cmd_tx.clone();
    let activate = start_method == ScreenRecordStartMethod::Region;

    let opening = ScreenRecordWindow::open(
        control_state,
        activate,
        Box::new(move |actions, _| {
            for action in actions {
                let cmd = match action {
                    RecordControlAction::WakeGate => RunnerCommand::WakeGate,
                    RecordControlAction::Stop => RunnerCommand::Stop,
                    RecordControlAction::Pause => RunnerCommand::Pause,
                    RecordControlAction::Resume(r) => RunnerCommand::Resume(r),
                    RecordControlAction::MoveRegion(r) => RunnerCommand::MoveRegion(r),
                    RecordControlAction::Abort => RunnerCommand::Abort,
                    RecordControlAction::Restart => RunnerCommand::Restart,
                };
                let _ = cmd_tx_for_ui.send(cmd);
            }
        }),
        cx,
    );
    // GPUI opens the window asynchronously; the recording starts once it is open.
    sharex_ui::when_open(opening, cx, move |opened, cx| {
        let record_window = match opened {
            Ok(w) => w,
            Err(e) => {
                log::error!("opening ScreenRecordWindow failed: {e:#}");
                cx.default_global::<ScreenRecordGlobal>().phase = ActivePhase::Idle;
                sharex_ui::message_box::show_error(format!("{e:#}"), "ShareX".into(), |_| {}, cx);
                return;
            }
        };

        cx.default_global::<ScreenRecordGlobal>().phase = ActivePhase::Recording {
            window: record_window,
            cmd_tx,
        };

        // `MouseHighlighterManager.BeginRecordingAsync` with the task's options while it records: the user's own
        // highlighting, on or off, is left as it is for after the recording. Platforms without a highlighter backend
        // hide the option (D164, #1535) and ignore a saved `true` from a migrated config.
        if should_start_recording_highlighter(
            capture.screen_record_mouse_highlighter,
            sharex_tools::mouse_highlighter::AVAILABLE,
        ) {
            crate::mouse_highlighter::begin_recording(&task.tools().mouse_highlighter_options, cx);
            cx.default_global::<ScreenRecordGlobal>().highlighter_started_by_recording = true;
        }

        let (ev_tx, ev_rx) = async_channel::unbounded::<RunnerEvent>();
        let ffmpeg_opts = capture.ffmpeg_options.clone();
        let two_pass = capture.screen_record_two_pass_encoding;
        let config = RecordingSessionConfig {
            final_output_path: final_path,
            replace_existing,
            capture,
            region,
            capture_window,
            is_gif,
            use_native,
            ffmpeg_path: Some(crate::video_thumbnailer_window::ffmpeg_path(&task, cx)),
        };

        let spawned = std::thread::Builder::new()
            .name("sharex-screen-record".into())
            .spawn(move || {
                let session = RecordingSession::new(config, move |opts, cbs| {
                    let noted = opts.clone();
                    let recorder = if use_native {
                        sharex_record::create_native_recorder(opts, cbs)
                    } else {
                        sharex_record::ffmpeg::create_ffmpeg_recorder_with_two_pass(
                            opts,
                            ffmpeg_opts.clone(),
                            two_pass,
                            cbs,
                        )
                    }?;
                    Ok(super::pointer_log::wrap(recorder, &noted, pointer_folder.clone()))
                });
                session.run(&cmd_rx, |ev| {
                    let _ = ev_tx.try_send(ev);
                });
            });
        // Without the thread the events below never come: the closed channel ends the loop and resets the recording.
        let start_error = spawned.err().map(|e| format!("{e:#}"));

        cx.spawn(async move |cx| {
            let mut finished = false;
            while let Ok(ev) = ev_rx.recv().await {
                let done = cx.update(|cx| match ev {
                    RunnerEvent::State(state) => {
                        if state == ScreenRecordState::Encoding {
                            stop_recording_highlighter(cx);
                        }
                        let _ = record_window
                            .update(cx, |view, win, cx| view.apply_state_change(state, win, cx));
                        false
                    }
                    RunnerEvent::Countdown(dur) => {
                        let _ = record_window.update(cx, |view, _, cx| view.apply_countdown(dur, cx));
                        false
                    }
                    RunnerEvent::EncodingProgress(pct) => {
                        let _ = record_window
                            .update(cx, |view, _, cx| view.apply_encoding_progress(pct, cx));
                        false
                    }
                    RunnerEvent::Diagnostic(msg) => {
                        log::info!("screen recorder: {msg}");
                        false
                    }
                    RunnerEvent::Finished(outcome) => {
                        stop_recording_highlighter(cx);
                        let _ = record_window.update(cx, |view, win, _| {
                            view.remove_tray();
                            win.remove_window();
                        });
                        // As soon as it has ended, before the after capture tasks.
                        if !matches!(outcome, RecordingSessionOutcome::Failed(_)) {
                            crate::sound::play(sharex_core::NotificationSound::ActionCompleted, &task);
                        }
                        match outcome {
                            RecordingSessionOutcome::Completed { path, result } => {
                                log::info!(
                                    "screen recording completed: {} (encoder: {}, frames: {}, dropped: {})",
                                    path.display(),
                                    result.encoder.name,
                                    result.video_frames,
                                    result.dropped_video_frames
                                );
                                finish_recording_handoff(path, metadata.clone(), task.clone(), cx);
                            }
                            RecordingSessionOutcome::Aborted => {
                                cx.default_global::<ScreenRecordGlobal>().phase = ActivePhase::Idle;
                            }
                            RecordingSessionOutcome::Failed(err) => {
                                log::error!("screen recording failed: {err}");
                                cx.default_global::<ScreenRecordGlobal>().phase = ActivePhase::Idle;
                                sharex_ui::message_box::show_error(err, "ShareX".into(), |_| {}, cx);
                            }
                        }
                        true
                    }
                });
                if done {
                    finished = true;
                    break;
                }
            }
            // The recorder thread did not start, or ended without saying how: nothing is recording any more.
            if !finished {
                let _ = cx.update(|cx| {
                    stop_recording_highlighter(cx);
                    let _ = record_window.update(cx, |view, win, _| {
                        view.remove_tray();
                        win.remove_window();
                    });
                    cx.default_global::<ScreenRecordGlobal>().phase = ActivePhase::Idle;
                    match start_error {
                        Some(e) => {
                            log::error!("the screen recorder thread could not start: {e}");
                            sharex_ui::message_box::show_error(e, "ShareX".into(), |_| {}, cx);
                        }
                        None => log::error!("the screen recorder thread ended without a result"),
                    }
                });
            }
        })
        .detach();
    });
}

fn should_start_recording_highlighter(
    enabled_in_settings: bool,
    highlighter_available: bool,
) -> bool {
    enabled_in_settings && highlighter_available
}

fn stop_recording_highlighter(cx: &mut App) {
    let global = cx.default_global::<ScreenRecordGlobal>();
    if std::mem::take(&mut global.highlighter_started_by_recording) {
        crate::mouse_highlighter::end_recording(cx);
    }
}

/// Hands a completed video/GIF file to QuickTaskMenu / AfterCaptureWindow (file-only mode) and
/// then runs the file task pipeline (`ScreenRecordManager.FinishRecording`).
fn finish_recording_handoff(
    path: PathBuf,
    metadata: TaskMetadata,
    task: TaskSettings,
    cx: &mut App,
) {
    if task
        .after_capture_job
        .contains(AfterCaptureTasks::ShowQuickTaskMenu)
    {
        // Release active recording lock before the quick task menu opens, since cancelling
        // that popup menu does not invoke its continuation callback.
        cx.default_global::<ScreenRecordGlobal>().phase = ActivePhase::Idle;
        crate::quick_task_menu::show(
            task,
            move |task, cx| finish_after_quick_task_menu(path, metadata, task, cx),
            cx,
        );
        return;
    }
    finish_after_quick_task_menu(path, metadata, task, cx);
}

fn finish_after_quick_task_menu(
    path: PathBuf,
    metadata: TaskMetadata,
    task: TaskSettings,
    cx: &mut App,
) {
    if task
        .after_capture_job
        .contains(AfterCaptureTasks::ShowAfterCaptureWindow)
    {
        crate::after_capture_window::show_file(
            path.clone(),
            metadata.clone(),
            task,
            move |result, cx| {
                cx.default_global::<ScreenRecordGlobal>().phase = ActivePhase::Idle;
                if let Some((task, custom_name)) = result {
                    let final_path = maybe_rename_recording(path, &custom_name);
                    crate::tasks::run_file_job(final_path, metadata, task, cx);
                }
            },
            cx,
        );
        return;
    }
    cx.default_global::<ScreenRecordGlobal>().phase = ActivePhase::Idle;
    crate::tasks::run_file_job(path, metadata, task, cx);
}

/// Renames `path` in-place when the user typed a different stem in `AfterCaptureWindow`
/// (`ScreenRecordManager.cs` lines 448-457).
pub fn maybe_rename_recording(path: PathBuf, custom_file_name: &str) -> PathBuf {
    let trimmed = custom_file_name.trim();
    if trimmed.is_empty() {
        return path;
    }
    let current_stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    if current_stem.eq_ignore_ascii_case(trimmed) {
        return path;
    }
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let target = path
        .parent()
        .unwrap_or_else(|| Path::new(""))
        .join(format!("{trimmed}{ext}"));
    // `FileHelpers.RenameFile`: `File.Move`, which fails instead of replacing a file of that name.
    match sharex_core::sys::rename_no_replace(&path, &target) {
        Ok(()) => target,
        Err(e) => {
            log::warn!(
                "renaming recording {} to {} failed: {e}",
                path.display(),
                target.display()
            );
            path
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_record::FakeRecorder;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn a_region_on_a_window_names_the_recording_after_its_process() {
        // Region Capture's window list on Windows leaves the process name empty.
        let process = region_window_process_with(String::new(), 42, |pid| if pid == 42 { "powershell".into() } else { String::new() });
        assert_eq!(process, "powershell");
        assert_eq!(region_window_process_with("notepad".into(), 42, |_| unreachable!()), "notepad");
        let meta = TaskMetadata { window_title: Some("cf-rec-testwin".into()), process_name: Some(process), ..Default::default() };
        let mut config = sharex_core::settings::ApplicationConfig::default();
        let name = task_helpers::get_file_name(&mut config, &TaskSettings::default(), Some("mp4"), &meta);
        assert!(name.starts_with("powershell_") && name.ends_with(".mp4"), "{name}");
    }

    use crate::test_support::temp_dir;

    /// Implements the listed `RecorderBackend` methods by calling the same method on `self.inner`, so a test recorder
    /// that wraps another only writes the methods it changes.
    macro_rules! forward_to_inner {
        ($($method:ident),* $(,)?) => { $(forward_to_inner!(@ $method);)* };
        (@prepare) => { fn prepare(&mut self) -> anyhow::Result<()> { self.inner.prepare() } };
        (@start) => { fn start(&mut self) -> anyhow::Result<()> { self.inner.start() } };
        (@pause) => { fn pause(&mut self) -> anyhow::Result<()> { self.inner.pause() } };
        (@resume) => { fn resume(&mut self, moved: Option<PixelRect>) -> anyhow::Result<()> { self.inner.resume(moved) } };
        (@request_stop) => { fn request_stop(&self) { self.inner.request_stop() } };
        (@request_abort) => { fn request_abort(&self) { self.inner.request_abort() } };
        (@wait) => { fn wait(&mut self) -> anyhow::Result<RecordingResult> { self.inner.wait() } };
        (@is_recording) => { fn is_recording(&self) -> bool { self.inner.is_recording() } };
        (@is_paused) => { fn is_paused(&self) -> bool { self.inner.is_paused() } };
        (@elapsed) => { fn elapsed(&self) -> Duration { self.inner.elapsed() } };
    }

    #[test]
    fn clamp_and_round_region_enforces_screen_bounds_and_even_dimensions() {
        let screen = PixelRect::new(0, 0, 1920, 1080);
        // Odd dimensions rounded down when even_size = true.
        assert_eq!(
            clamp_and_round_region(PixelRect::new(10, 20, 101, 55), screen, true),
            Some(PixelRect::new(10, 20, 100, 54))
        );
        // Odd dimensions preserved when even_size = false (e.g., native GIF).
        assert_eq!(
            clamp_and_round_region(PixelRect::new(10, 20, 101, 55), screen, false),
            Some(PixelRect::new(10, 20, 101, 55))
        );
        // Partially offscreen clipped to screen bounds.
        assert_eq!(
            clamp_and_round_region(PixelRect::new(-10, -5, 100, 50), screen, true),
            Some(PixelRect::new(0, 0, 90, 44))
        );
        // Completely offscreen or too small returns None.
        assert_eq!(
            clamp_and_round_region(PixelRect::new(2000, 0, 100, 100), screen, true),
            None
        );
        assert_eq!(
            clamp_and_round_region(PixelRect::new(0, 0, 1, 100), screen, true),
            None
        );
    }

    #[test]
    fn even_size_and_output_extension_rules_match_reference() {
        let mut cap = TaskSettingsCapture::default();
        assert!(is_even_size_required(true, false, &cap.ffmpeg_options));
        assert!(!is_even_size_required(true, true, &cap.ffmpeg_options));
        assert_eq!(output_extension(true, false, &cap), "mp4");
        assert_eq!(output_extension(true, true, &cap), "gif");

        cap.ffmpeg_options.video_codec = FFmpegVideoCodec::gif;
        assert!(!is_even_size_required(false, true, &cap.ffmpeg_options));
        assert_eq!(output_extension(false, true, &cap), "gif");
        // Two-pass encoding keeps the final codec extension rather than forcing .mp4.
        cap.screen_record_two_pass_encoding = true;
        assert_eq!(output_extension(false, true, &cap), "gif");

        cap.ffmpeg_options.video_codec = FFmpegVideoCodec::libvpx_vp9;
        assert_eq!(output_extension(false, false, &cap), "webm");
        cap.ffmpeg_options.video_codec = FFmpegVideoCodec::libwebp;
        assert_eq!(output_extension(false, false, &cap), "webp");
        cap.ffmpeg_options.video_codec = FFmpegVideoCodec::apng;
        assert_eq!(output_extension(false, false, &cap), "apng");
    }

    #[test]
    fn session_completes_with_atomic_commit_pause_retarget_and_progress() {
        let dir = temp_dir("complete");
        let final_path = dir.join("clip.gif");
        let moved_region = PixelRect::new(200, 150, 320, 240);
        let seen_resumes: Arc<Mutex<Vec<Option<PixelRect>>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_resumes_clone = seen_resumes.clone();

        let (cmd_tx, cmd_rx) = mpsc::channel();
        cmd_tx.send(RunnerCommand::Pause).unwrap();
        cmd_tx.send(RunnerCommand::Resume(Some(moved_region))).unwrap();
        cmd_tx.send(RunnerCommand::Stop).unwrap();

        let cap = TaskSettingsCapture {
            screen_record_start_delay_enabled: false,
            ..TaskSettingsCapture::default()
        };
        let config = RecordingSessionConfig {
            final_output_path: final_path.clone(),
            replace_existing: false,
            capture: cap,
            region: PixelRect::new(100, 100, 320, 240),
            capture_window: None,
            is_gif: true,
            use_native: true,
            ffmpeg_path: None,
        };

        struct SpyRecorder {
            inner: FakeRecorder,
            seen: Arc<Mutex<Vec<Option<PixelRect>>>>,
        }
        impl RecorderBackend for SpyRecorder {
            forward_to_inner!(prepare, start, pause, request_stop, request_abort, wait, is_recording, is_paused, elapsed);
            fn resume(&mut self, moved: Option<PixelRect>) -> anyhow::Result<()> {
                self.seen.lock().unwrap().push(moved);
                self.inner.resume(moved)
            }
        }

        let session = RecordingSession::new(config, move |opts, cbs| {
            let fake = FakeRecorder::new(opts, cbs)?;
            Ok(Box::new(SpyRecorder {
                inner: fake,
                seen: seen_resumes_clone.clone(),
            }))
        });

        let mut progress_seen = Vec::new();
        let outcome = session.run(&cmd_rx, |ev| {
            if let RunnerEvent::EncodingProgress(p) = ev {
                progress_seen.push(p);
            }
        });

        match outcome {
            RecordingSessionOutcome::Completed { path, .. } => {
                assert_eq!(path, final_path);
                assert!(final_path.is_file());
                assert_eq!(std::fs::read(&final_path).unwrap(), b"SHAREX_FAKE_RECORDING");
            }
            other => panic!("expected Completed, got {other:?}"),
        }
        assert_eq!(*seen_resumes.lock().unwrap(), vec![Some(moved_region)]);
        assert_eq!(progress_seen, vec![0, 25, 50, 75, 100]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_forwards_encoding_state_and_progress_while_wait_blocks() {
        let dir = temp_dir("live-progress");
        let final_path = dir.join("clip.gif");

        // wait() reports 40% and then blocks until the runner has passed that report to the UI.
        // A runner that only drains events after wait() returns never releases it.
        struct SlowEncoder {
            inner: FakeRecorder,
            callbacks: RecorderCallbacks,
            release: mpsc::Receiver<()>,
            released_by_ui: Arc<AtomicBool>,
        }
        impl RecorderBackend for SlowEncoder {
            forward_to_inner!(prepare, start, pause, resume, request_stop, request_abort, is_recording, is_paused, elapsed);
            fn wait(&mut self) -> anyhow::Result<RecordingResult> {
                self.callbacks.emit_encoding_progress(40);
                let released = self.release.recv_timeout(Duration::from_secs(5)).is_ok();
                self.released_by_ui.store(released, Ordering::SeqCst);
                self.inner.wait()
            }
        }

        let (cmd_tx, cmd_rx) = mpsc::channel();
        cmd_tx.send(RunnerCommand::Stop).unwrap();
        let config = RecordingSessionConfig {
            final_output_path: final_path.clone(),
            replace_existing: false,
            capture: TaskSettingsCapture::default(),
            region: PixelRect::new(0, 0, 320, 240),
            capture_window: None,
            is_gif: true,
            use_native: true,
            ffmpeg_path: None,
        };
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let mut release_rx = Some(release_rx);
        let released_by_ui = Arc::new(AtomicBool::new(false));
        let released_flag = released_by_ui.clone();
        let session = RecordingSession::new(config, move |opts, cbs| {
            let inner = FakeRecorder::new(opts, cbs.clone())?;
            Ok(Box::new(SlowEncoder {
                inner,
                callbacks: cbs,
                release: release_rx.take().expect("one recorder"),
                released_by_ui: released_flag.clone(),
            }))
        });

        let mut events = Vec::new();
        let outcome = session.run(&cmd_rx, |ev| {
            match &ev {
                RunnerEvent::State(s) => events.push(format!("{s:?}")),
                RunnerEvent::EncodingProgress(p) => {
                    if *p == 40 {
                        let _ = release_tx.send(());
                    }
                    events.push(format!("{p}%"));
                }
                RunnerEvent::Finished(_) => events.push("Finished".into()),
                _ => {}
            }
        });

        assert!(matches!(outcome, RecordingSessionOutcome::Completed { .. }), "{outcome:?}");
        assert!(
            released_by_ui.load(Ordering::SeqCst),
            "progress reported during wait() reached the UI only after wait() returned"
        );
        let pos = |name: &str| events.iter().position(|e| e == name).unwrap_or_else(|| panic!("{name} missing from {events:?}"));
        assert!(pos("RecordingEnd") < pos("Encoding"), "{events:?}");
        assert!(pos("Encoding") < pos("40%"), "{events:?}");
        assert_eq!(events.iter().filter(|e| *e == "Encoding").count(), 1, "{events:?}");
        assert_eq!(events.last().map(String::as_str), Some("Finished"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_abort_deletes_temp_and_preserves_existing_file() {
        let dir = temp_dir("abort");
        let existing = dir.join("clip.mp4");
        std::fs::write(&existing, b"ORIGINAL_VIDEO").unwrap();

        let (cmd_tx, cmd_rx) = mpsc::channel();
        cmd_tx.send(RunnerCommand::Abort).unwrap();

        let config = RecordingSessionConfig {
            final_output_path: existing.clone(),
            replace_existing: true,
            capture: TaskSettingsCapture::default(),
            region: PixelRect::new(0, 0, 640, 360),
            capture_window: None,
            is_gif: false,
            use_native: true,
            ffmpeg_path: None,
        };
        let session = RecordingSession::new(config, |opts, cbs| {
            Ok(Box::new(FakeRecorder::new(opts, cbs)?))
        });

        let outcome = session.run(&cmd_rx, |_| {});
        assert_eq!(outcome, RecordingSessionOutcome::Aborted);
        assert_eq!(std::fs::read(&existing).unwrap(), b"ORIGINAL_VIDEO");
        // No leftover temp recording files.
        let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
        assert_eq!(entries.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_restart_discards_first_attempt_and_commits_second() {
        let dir = temp_dir("restart");
        let final_path = dir.join("clip.mp4");
        let launches = Arc::new(AtomicU64::new(0));
        let launches_clone = launches.clone();

        let (cmd_tx, cmd_rx) = mpsc::channel();
        cmd_tx.send(RunnerCommand::Restart).unwrap();
        cmd_tx.send(RunnerCommand::Stop).unwrap();

        let config = RecordingSessionConfig {
            final_output_path: final_path.clone(),
            replace_existing: true,
            capture: TaskSettingsCapture::default(),
            region: PixelRect::new(0, 0, 640, 360),
            capture_window: None,
            is_gif: false,
            use_native: true,
            ffmpeg_path: None,
        };
        let session = RecordingSession::new(config, move |opts, cbs| {
            launches_clone.fetch_add(1, Ordering::Relaxed);
            Ok(Box::new(FakeRecorder::new(opts, cbs)?))
        });

        let outcome = session.run(&cmd_rx, |_| {});
        assert!(matches!(outcome, RecordingSessionOutcome::Completed { .. }));
        assert_eq!(launches.load(Ordering::Relaxed), 2);
        assert!(final_path.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_restart_records_the_region_moved_before_it() {
        let dir = temp_dir("restart-moved");
        let final_path = dir.join("clip.mp4");
        let targets = Arc::new(std::sync::Mutex::new(Vec::new()));
        let targets_clone = targets.clone();
        let moved = PixelRect::new(100, 50, 640, 360);

        let (cmd_tx, cmd_rx) = mpsc::channel();
        cmd_tx.send(RunnerCommand::MoveRegion(moved)).unwrap();
        cmd_tx.send(RunnerCommand::Restart).unwrap();
        cmd_tx.send(RunnerCommand::Stop).unwrap();

        let config = RecordingSessionConfig {
            final_output_path: final_path.clone(),
            replace_existing: true,
            capture: TaskSettingsCapture::default(),
            region: PixelRect::new(0, 0, 640, 360),
            capture_window: None,
            is_gif: false,
            use_native: true,
            ffmpeg_path: None,
        };
        let session = RecordingSession::new(config, move |opts, cbs| {
            targets_clone.lock().unwrap().push(opts.target.clone());
            Ok(Box::new(FakeRecorder::new(opts, cbs)?))
        });

        let outcome = session.run(&cmd_rx, |_| {});
        assert!(matches!(outcome, RecordingSessionOutcome::Completed { .. }));
        assert_eq!(targets.lock().unwrap().last(), Some(&RecordingTarget::Region(moved)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The recorded window closes: the recording ends without a Stop, and is kept.
    #[test]
    fn session_ends_when_the_recorder_does() {
        struct Ending {
            inner: FakeRecorder,
            until: Option<Instant>,
        }
        impl RecorderBackend for Ending {
            forward_to_inner!(prepare, pause, resume, request_stop, request_abort, wait, is_paused, elapsed);
            fn start(&mut self) -> anyhow::Result<()> {
                self.until = Some(Instant::now() + Duration::from_millis(50));
                self.inner.start()
            }
            fn is_recording(&self) -> bool {
                self.until.is_some_and(|until| Instant::now() < until)
            }
        }
        let dir = temp_dir("ends-itself");
        let final_path = dir.join("clip.mp4");
        let config = RecordingSessionConfig {
            final_output_path: final_path.clone(),
            replace_existing: true,
            capture: TaskSettingsCapture::default(),
            region: PixelRect::new(0, 0, 640, 360),
            capture_window: None,
            is_gif: false,
            use_native: true,
            ffmpeg_path: Some("the/ffmpeg".into()),
        };
        // Kept open: nobody presses Stop.
        let (_cmd_tx, cmd_rx) = mpsc::channel();
        let session = RecordingSession::new(config, |opts, cbs| {
            assert_eq!(opts.ffmpeg_path, PathBuf::from("the/ffmpeg"));
            Ok(Box::new(Ending { inner: FakeRecorder::new(opts, cbs)?, until: None }))
        });
        assert!(matches!(session.run(&cmd_rx, |_| {}), RecordingSessionOutcome::Completed { .. }));
        assert!(final_path.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_fixed_duration_auto_stops_and_commits() {
        let dir = temp_dir("fixed-dur");
        let final_path = dir.join("short.mp4");
        let cap = TaskSettingsCapture {
            screen_record_fixed_duration: true,
            screen_record_duration: 0.05,
            ..TaskSettingsCapture::default()
        };

        let (_cmd_tx, cmd_rx) = mpsc::channel();
        let config = RecordingSessionConfig {
            final_output_path: final_path.clone(),
            replace_existing: true,
            capture: cap,
            region: PixelRect::new(0, 0, 320, 240),
            capture_window: None,
            is_gif: false,
            use_native: true,
            ffmpeg_path: None,
        };
        let session = RecordingSession::new(config, |opts, cbs| {
            Ok(Box::new(FakeRecorder::new(opts, cbs)?))
        });

        let outcome = session.run(&cmd_rx, |_| {});
        assert!(matches!(outcome, RecordingSessionOutcome::Completed { .. }));
        assert!(final_path.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn maybe_rename_recording_renames_on_different_stem() {
        let dir = temp_dir("rename");
        let orig = dir.join("clip.mp4");
        std::fs::write(&orig, b"data").unwrap();
        let renamed = maybe_rename_recording(orig.clone(), "renamed-clip");
        assert_eq!(renamed, dir.join("renamed-clip.mp4"));
        assert!(renamed.is_file());
        assert!(!orig.exists());
        // A name another file has keeps the recording's name and leaves that file alone (`File.Move` throws).
        std::fs::write(dir.join("other.mp4"), b"other").unwrap();
        let kept = maybe_rename_recording(renamed.clone(), "other");
        assert_eq!(kept, renamed);
        assert_eq!(std::fs::read(dir.join("other.mp4")).unwrap(), b"other");
        assert_eq!(std::fs::read(&renamed).unwrap(), b"data");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_countdown_wake_starts_immediately_and_abort_cancels_cleanly() {
        let dir = temp_dir("countdown");
        let final_path = dir.join("wake.mp4");
        let cap = TaskSettingsCapture {
            screen_record_start_delay_enabled: true,
            screen_record_start_delay: 10.0,
            ..TaskSettingsCapture::default()
        };

        // WakeGate skips the 10s countdown immediately, then Stop completes the recording.
        let (cmd_tx, cmd_rx) = mpsc::channel();
        cmd_tx.send(RunnerCommand::WakeGate).unwrap();
        cmd_tx.send(RunnerCommand::Stop).unwrap();

        let config = RecordingSessionConfig {
            final_output_path: final_path.clone(),
            replace_existing: true,
            capture: cap.clone(),
            region: PixelRect::new(0, 0, 320, 240),
            capture_window: None,
            is_gif: false,
            use_native: true,
            ffmpeg_path: None,
        };
        let mut saw_countdown = false;
        let outcome = RecordingSession::new(config, |opts, cbs| {
            Ok(Box::new(FakeRecorder::new(opts, cbs)?))
        })
        .run(&cmd_rx, |ev| {
            if matches!(ev, RunnerEvent::Countdown(_)) {
                saw_countdown = true;
            }
        });
        assert!(saw_countdown);
        assert!(matches!(outcome, RecordingSessionOutcome::Completed { .. }));
        assert!(final_path.is_file());

        // Aborting during countdown does not overwrite or leave temp files.
        let aborted_path = dir.join("aborted.mp4");
        let (cmd_tx2, cmd_rx2) = mpsc::channel();
        cmd_tx2.send(RunnerCommand::Abort).unwrap();
        let config2 = RecordingSessionConfig {
            final_output_path: aborted_path.clone(),
            replace_existing: false,
            capture: cap,
            region: PixelRect::new(0, 0, 320, 240),
            capture_window: None,
            is_gif: false,
            use_native: true,
            ffmpeg_path: None,
        };
        let outcome2 = RecordingSession::new(config2, |opts, cbs| {
            Ok(Box::new(FakeRecorder::new(opts, cbs)?))
        })
        .run(&cmd_rx2, |_| {});
        assert_eq!(outcome2, RecordingSessionOutcome::Aborted);
        assert!(!aborted_path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_mp4_emits_recording_end_without_encoding_state() {
        let dir = temp_dir("mp4-no-encoding");
        let final_path = dir.join("clip.mp4");
        let (cmd_tx, cmd_rx) = mpsc::channel();
        cmd_tx.send(RunnerCommand::Stop).unwrap();

        let config = RecordingSessionConfig {
            final_output_path: final_path.clone(),
            replace_existing: false,
            capture: TaskSettingsCapture::default(),
            region: PixelRect::new(0, 0, 320, 240),
            capture_window: None,
            is_gif: false,
            use_native: true,
            ffmpeg_path: None,
        };
        let session = RecordingSession::new(config, |opts, cbs| {
            Ok(Box::new(FakeRecorder::new(opts, cbs)?))
        });

        let mut events = Vec::new();
        let outcome = session.run(&cmd_rx, |ev| match &ev {
            RunnerEvent::State(s) => events.push(format!("{s:?}")),
            RunnerEvent::EncodingProgress(p) => events.push(format!("{p}%")),
            RunnerEvent::Finished(_) => events.push("Finished".into()),
            _ => {}
        });

        assert!(matches!(outcome, RecordingSessionOutcome::Completed { .. }));
        assert_eq!(
            events,
            vec!["BeforeStart", "AfterStart", "AfterRecordingStart", "RecordingEnd", "Finished"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_non_gif_two_pass_emits_encoding_lazily_and_delivers_final_100_percent() {
        let dir = temp_dir("two-pass-order");
        let final_path = dir.join("clip.mp4");
        let (cmd_tx, cmd_rx) = mpsc::channel();
        cmd_tx.send(RunnerCommand::Stop).unwrap();

        let config = RecordingSessionConfig {
            final_output_path: final_path.clone(),
            replace_existing: false,
            capture: TaskSettingsCapture::default(),
            region: PixelRect::new(0, 0, 320, 240),
            capture_window: None,
            is_gif: false,
            use_native: false,
            ffmpeg_path: None,
        };
        let session = RecordingSession::new(config, |opts, cbs| {
            let mut fake = FakeRecorder::new(opts, cbs)?;
            fake.progress_steps = vec![20, 60, 100];
            Ok(Box::new(fake))
        });

        let mut events = Vec::new();
        let outcome = session.run(&cmd_rx, |ev| match &ev {
            RunnerEvent::State(s) => events.push(format!("{s:?}")),
            RunnerEvent::EncodingProgress(p) => events.push(format!("{p}%")),
            RunnerEvent::Finished(_) => events.push("Finished".into()),
            _ => {}
        });

        assert!(matches!(outcome, RecordingSessionOutcome::Completed { .. }));
        assert_eq!(
            events,
            vec![
                "BeforeStart",
                "AfterStart",
                "AfterRecordingStart",
                "RecordingEnd",
                "Encoding",
                "20%",
                "60%",
                "100%",
                "Finished",
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_abort_cancels_a_gif_encode_in_progress() {
        let dir = temp_dir("gif-abort-encoding");
        let final_path = dir.join("clip.gif");
        std::fs::write(&final_path, b"EXISTING").unwrap();

        // wait() reports 30% and then encodes "frames" until it is aborted (or gives up after 5 s),
        // as GifWriter::finish checks its abort flag between frames.
        struct EndlessGifEncode {
            inner: FakeRecorder,
            callbacks: RecorderCallbacks,
            abort: Arc<AtomicBool>,
            output: PathBuf,
        }
        impl RecorderBackend for EndlessGifEncode {
            forward_to_inner!(prepare, start, pause, resume, request_stop, is_recording, is_paused, elapsed);
            fn request_abort(&self) {
                self.abort.store(true, Ordering::SeqCst);
            }
            fn abort_handle(&self) -> Option<sharex_record::AbortHandle> {
                let abort = self.abort.clone();
                Some(sharex_record::AbortHandle::new(move || abort.store(true, Ordering::SeqCst)))
            }
            fn wait(&mut self) -> anyhow::Result<RecordingResult> {
                std::fs::write(&self.output, b"PARTIAL GIF").unwrap();
                self.callbacks.emit_encoding_progress(30);
                let deadline = Instant::now() + Duration::from_secs(5);
                while Instant::now() < deadline {
                    if self.abort.load(Ordering::SeqCst) {
                        // A late progress report must not reach the bar after the abort.
                        self.callbacks.emit_encoding_progress(31);
                        let _ = std::fs::remove_file(&self.output);
                        anyhow::bail!("GIF encoding aborted.");
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                self.inner.wait()
            }
        }

        let (cmd_tx, cmd_rx) = mpsc::channel();
        cmd_tx.send(RunnerCommand::Stop).unwrap();
        let config = RecordingSessionConfig {
            final_output_path: final_path.clone(),
            replace_existing: true,
            capture: TaskSettingsCapture::default(),
            region: PixelRect::new(0, 0, 320, 240),
            capture_window: None,
            is_gif: true,
            use_native: true,
            ffmpeg_path: None,
        };
        let session = RecordingSession::new(config, |opts, cbs| {
            let output = opts.output_path.clone();
            let inner = FakeRecorder::new(opts, cbs.clone())?;
            Ok(Box::new(EndlessGifEncode {
                inner,
                callbacks: cbs,
                abort: Arc::new(AtomicBool::new(false)),
                output,
            }))
        });

        let started = Instant::now();
        let mut events = Vec::new();
        let outcome = session.run(&cmd_rx, |ev| match &ev {
            RunnerEvent::State(s) => events.push(format!("{s:?}")),
            RunnerEvent::EncodingProgress(p) => {
                if *p == 30 {
                    // The user aborts from the tray or a hotkey while the bar shows encoding.
                    cmd_tx.send(RunnerCommand::Abort).unwrap();
                }
                events.push(format!("{p}%"));
            }
            RunnerEvent::Finished(o) => events.push(format!("Finished({o:?})")),
            _ => {}
        });

        assert_eq!(outcome, RecordingSessionOutcome::Aborted);
        assert!(started.elapsed() < Duration::from_secs(4), "abort did not stop the encode");
        assert_eq!(
            events,
            vec![
                "BeforeStart",
                "AfterStart",
                "AfterRecordingStart",
                "RecordingEnd",
                "Encoding",
                "30%",
                "Finished(Aborted)",
            ]
        );
        assert_eq!(std::fs::read(&final_path).unwrap(), b"EXISTING", "an aborted encode keeps the existing file");
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .filter(|n| n != "clip.gif")
            .collect();
        assert!(leftovers.is_empty(), "partial output left behind: {leftovers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_gif_abort_and_restart_never_emit_encoding_even_with_stray_progress() {
        struct ProgressOnAbortRecorder {
            inner: FakeRecorder,
            callbacks: RecorderCallbacks,
            emit_progress_on_abort: bool,
        }
        impl RecorderBackend for ProgressOnAbortRecorder {
            forward_to_inner!(prepare, start, pause, resume, request_stop, request_abort, is_recording, is_paused, elapsed);
            fn wait(&mut self) -> anyhow::Result<RecordingResult> {
                if self.emit_progress_on_abort && self.inner.abort_requested() {
                    self.callbacks.emit_encoding_progress(15);
                }
                self.inner.wait()
            }
        }

        // 1. Aborted GIF recording must never emit Encoding or EncodingProgress.
        let dir = temp_dir("gif-abort-no-encoding");
        let final_path = dir.join("aborted.gif");
        let (cmd_tx, cmd_rx) = mpsc::channel();
        cmd_tx.send(RunnerCommand::Abort).unwrap();

        let config = RecordingSessionConfig {
            final_output_path: final_path.clone(),
            replace_existing: false,
            capture: TaskSettingsCapture::default(),
            region: PixelRect::new(0, 0, 320, 240),
            capture_window: None,
            is_gif: true,
            use_native: true,
            ffmpeg_path: None,
        };
        let session = RecordingSession::new(config.clone(), |opts, cbs| {
            let inner = FakeRecorder::new(opts, cbs.clone())?;
            Ok(Box::new(ProgressOnAbortRecorder {
                inner,
                callbacks: cbs,
                emit_progress_on_abort: true,
            }))
        });

        let mut abort_events = Vec::new();
        let outcome = session.run(&cmd_rx, |ev| match &ev {
            RunnerEvent::State(s) => abort_events.push(format!("{s:?}")),
            RunnerEvent::EncodingProgress(p) => abort_events.push(format!("{p}%")),
            RunnerEvent::Finished(o) => abort_events.push(format!("Finished({o:?})")),
            _ => {}
        });

        assert_eq!(outcome, RecordingSessionOutcome::Aborted);
        assert_eq!(
            abort_events,
            vec![
                "BeforeStart",
                "AfterStart",
                "AfterRecordingStart",
                "RecordingEnd",
                "Finished(Aborted)",
            ]
        );

        // 2. Restarted GIF recording must not flash Encoding on the discarded attempt,
        //    then must emit RecordingEnd -> Encoding -> 0..=100% -> Finished on attempt 2.
        let final_path2 = dir.join("restarted.gif");
        let (cmd_tx2, cmd_rx2) = mpsc::channel();
        cmd_tx2.send(RunnerCommand::Restart).unwrap();
        cmd_tx2.send(RunnerCommand::Stop).unwrap();

        let mut config2 = config;
        config2.final_output_path = final_path2;
        let session2 = RecordingSession::new(config2, |opts, cbs| {
            let inner = FakeRecorder::new(opts, cbs.clone())?;
            Ok(Box::new(ProgressOnAbortRecorder {
                inner,
                callbacks: cbs,
                emit_progress_on_abort: true,
            }))
        });

        let mut restart_events = Vec::new();
        let outcome2 = session2.run(&cmd_rx2, |ev| match &ev {
            RunnerEvent::State(s) => restart_events.push(format!("{s:?}")),
            RunnerEvent::EncodingProgress(p) => restart_events.push(format!("{p}%")),
            RunnerEvent::Finished(_) => restart_events.push("Finished".into()),
            _ => {}
        });

        assert!(matches!(outcome2, RecordingSessionOutcome::Completed { .. }));
        assert_eq!(
            restart_events,
            vec![
                "BeforeStart",
                "AfterStart",
                "AfterRecordingStart",
                "RecordingEnd",
                "BeforeStart",
                "AfterStart",
                "AfterRecordingStart",
                "RecordingEnd",
                "Encoding",
                "0%",
                "25%",
                "50%",
                "75%",
                "100%",
                "Finished",
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wait_forwarding_events_delivers_final_events_and_handles_dropped_receivers_cleanly() {
        let dir = temp_dir("dropped-rx");
        let final_path = dir.join("clip.gif");

        // 1. UI event receiver dropped while encoding is still running: session finishes without panic or hang.
        let (cmd_tx, cmd_rx) = mpsc::channel();
        cmd_tx.send(RunnerCommand::Stop).unwrap();
        let (ev_tx, ev_rx) = async_channel::unbounded::<RunnerEvent>();
        drop(ev_rx);

        let config = RecordingSessionConfig {
            final_output_path: final_path.clone(),
            replace_existing: false,
            capture: TaskSettingsCapture::default(),
            region: PixelRect::new(0, 0, 320, 240),
            capture_window: None,
            is_gif: true,
            use_native: true,
            ffmpeg_path: None,
        };
        let (done_tx, done_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let session = RecordingSession::new(config, |opts, cbs| {
                Ok(Box::new(FakeRecorder::new(opts, cbs)?))
            });
            let outcome = session.run(&cmd_rx, |ev| {
                let _ = ev_tx.try_send(ev);
            });
            let _ = done_tx.send(outcome);
        });
        let outcome = done_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("runner hung after UI receiver dropped");
        assert!(matches!(outcome, RecordingSessionOutcome::Completed { .. }));

        // 2. Callback channel sender disconnected before wait() finishes: exits cleanly without spinning.
        struct DelayedRecorder {
            inner: FakeRecorder,
        }
        impl RecorderBackend for DelayedRecorder {
            forward_to_inner!(prepare, start, pause, resume, request_stop, request_abort, is_recording, is_paused, elapsed);
            fn wait(&mut self) -> anyhow::Result<RecordingResult> {
                std::thread::sleep(Duration::from_millis(30));
                self.inner.wait()
            }
        }

        let opts = RecordingOptions {
            output_path: dir.join("disconnected.gif"),
            target: RecordingTarget::Region(PixelRect::new(0, 0, 320, 240)),
            ..RecordingOptions::default()
        };
        let (cb_tx, cb_rx) = mpsc::channel::<RunnerEvent>();
        cb_tx.send(RunnerEvent::EncodingProgress(50)).unwrap();
        cb_tx.send(RunnerEvent::EncodingProgress(100)).unwrap();
        drop(cb_tx);

        let mut rec = DelayedRecorder {
            inner: FakeRecorder::new(opts, RecorderCallbacks::default()).unwrap(),
        };
        rec.prepare().unwrap();
        rec.start().unwrap();
        rec.request_stop();

        let mut forwarded = Vec::new();
        let (_idle_cmd_tx, idle_cmd_rx) = mpsc::channel();
        let waited = wait_forwarding_events(&mut rec, &cb_rx, Some(&idle_cmd_rx), &mut |ev| {
            if let RunnerEvent::EncodingProgress(p) = ev {
                forwarded.push(p);
            }
        });
        assert!(waited.result.is_ok(), "{:?}", waited.result);
        assert!(!waited.aborted);
        assert_eq!(forwarded, vec![50, 100]);

        // 3. Recorder panic during wait() is converted to Failed and still emits Finished.
        struct PanickingRecorder {
            inner: FakeRecorder,
            callbacks: RecorderCallbacks,
        }
        impl RecorderBackend for PanickingRecorder {
            forward_to_inner!(prepare, start, pause, resume, request_stop, request_abort, is_recording, is_paused, elapsed);
            fn wait(&mut self) -> anyhow::Result<RecordingResult> {
                self.callbacks.emit_encoding_progress(70);
                panic!("simulated encoder crash");
            }
        }

        let (cmd_tx3, cmd_rx3) = mpsc::channel();
        cmd_tx3.send(RunnerCommand::Stop).unwrap();
        let config3 = RecordingSessionConfig {
            final_output_path: dir.join("panic.gif"),
            replace_existing: false,
            capture: TaskSettingsCapture::default(),
            region: PixelRect::new(0, 0, 320, 240),
            capture_window: None,
            is_gif: true,
            use_native: true,
            ffmpeg_path: None,
        };
        let session3 = RecordingSession::new(config3, |opts, cbs| {
            let inner = FakeRecorder::new(opts, cbs.clone())?;
            Ok(Box::new(PanickingRecorder {
                inner,
                callbacks: cbs,
            }))
        });
        let mut panic_events = Vec::new();
        let outcome3 = session3.run(&cmd_rx3, |ev| match &ev {
            RunnerEvent::State(s) => panic_events.push(format!("{s:?}")),
            RunnerEvent::EncodingProgress(p) => panic_events.push(format!("{p}%")),
            RunnerEvent::Finished(RecordingSessionOutcome::Failed(_)) => {
                panic_events.push("Finished(Failed)".into())
            }
            _ => {}
        });
        assert!(matches!(outcome3, RecordingSessionOutcome::Failed(_)));
        assert_eq!(
            panic_events,
            vec![
                "BeforeStart",
                "AfterStart",
                "AfterRecordingStart",
                "RecordingEnd",
                "Encoding",
                "70%",
                "Finished(Failed)",
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_defers_premature_encoding_progress_until_after_recording_end() {
        struct EarlyProgressRecorder {
            inner: FakeRecorder,
            callbacks: RecorderCallbacks,
        }
        impl RecorderBackend for EarlyProgressRecorder {
            forward_to_inner!(prepare, pause, resume, request_stop, request_abort, wait, is_recording, is_paused, elapsed);
            fn start(&mut self) -> anyhow::Result<()> {
                self.inner.start()?;
                // Simulate backend reaching fixed duration and starting encode before runner polls Stop.
                self.callbacks.emit_encoding_progress(10);
                Ok(())
            }
        }

        let dir = temp_dir("early-progress");
        let final_path = dir.join("early.gif");
        let (cmd_tx, cmd_rx) = mpsc::channel();
        cmd_tx.send(RunnerCommand::Stop).unwrap();

        let config = RecordingSessionConfig {
            final_output_path: final_path,
            replace_existing: false,
            capture: TaskSettingsCapture::default(),
            region: PixelRect::new(0, 0, 320, 240),
            capture_window: None,
            is_gif: true,
            use_native: true,
            ffmpeg_path: None,
        };
        let session = RecordingSession::new(config, |opts, cbs| {
            let mut inner = FakeRecorder::new(opts, cbs.clone())?;
            inner.progress_steps = vec![50, 100];
            Ok(Box::new(EarlyProgressRecorder {
                inner,
                callbacks: cbs,
            }))
        });

        let mut events = Vec::new();
        let outcome = session.run(&cmd_rx, |ev| match &ev {
            RunnerEvent::State(s) => events.push(format!("{s:?}")),
            RunnerEvent::EncodingProgress(p) => events.push(format!("{p}%")),
            RunnerEvent::Finished(_) => events.push("Finished".into()),
            _ => {}
        });

        assert!(matches!(outcome, RecordingSessionOutcome::Completed { .. }));
        assert_eq!(
            events,
            vec![
                "BeforeStart",
                "AfterStart",
                "AfterRecordingStart",
                "RecordingEnd",
                "Encoding",
                "10%",
                "50%",
                "100%",
                "Finished",
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_abort_during_wait_without_abort_handle_discards_output() {
        let dir = temp_dir("abort-without-handle");
        let final_path = dir.join("clip.gif");
        std::fs::write(&final_path, b"EXISTING").unwrap();

        struct NoAbortHandleRecorder {
            inner: FakeRecorder,
            callbacks: RecorderCallbacks,
            output: PathBuf,
            abort_sent_rx: mpsc::Receiver<()>,
        }
        impl RecorderBackend for NoAbortHandleRecorder {
            forward_to_inner!(prepare, start, pause, resume, request_stop, request_abort, is_recording, is_paused, elapsed);
            // Deliberately keep the default `abort_handle() == None` implementation.
            fn wait(&mut self) -> anyhow::Result<RecordingResult> {
                self.callbacks.emit_encoding_progress(25);
                // Synchronize deterministically on the test callback queueing `RunnerCommand::Abort`
                // (no sleep needed: `wait_forwarding_events` polls `cmd_rx` before reading `cb_rx` again).
                self.abort_sent_rx
                    .recv_timeout(Duration::from_secs(5))
                    .expect("Abort command queued after 25% progress");
                self.callbacks.emit_encoding_progress(100);
                std::fs::write(&self.output, b"NEW_ABORTED_GIF")?;
                Ok(RecordingResult {
                    output_path: self.output.clone(),
                    duration: Duration::from_millis(200),
                    video_frames: 4,
                    dropped_video_frames: 0,
                    audio_discontinuities: 0,
                    encoder: sharex_record::VideoEncoderInfo {
                        name: "fake-no-abort-handle".into(),
                        is_hardware_accelerated: false,
                        is_gpu_surface_aware: false,
                    },
                })
            }
        }

        let (cmd_tx, cmd_rx) = mpsc::channel();
        cmd_tx.send(RunnerCommand::Stop).unwrap();
        let (abort_sent_tx, abort_sent_rx) = mpsc::channel();
        let abort_sent_rx = std::cell::RefCell::new(Some(abort_sent_rx));

        let config = RecordingSessionConfig {
            final_output_path: final_path.clone(),
            replace_existing: true,
            capture: TaskSettingsCapture::default(),
            region: PixelRect::new(0, 0, 320, 240),
            capture_window: None,
            is_gif: true,
            use_native: true,
            ffmpeg_path: None,
        };
        let session = RecordingSession::new(config, |opts, cbs| {
            let output = opts.output_path.clone();
            let inner = FakeRecorder::new(opts, cbs.clone())?;
            Ok(Box::new(NoAbortHandleRecorder {
                inner,
                callbacks: cbs,
                output,
                abort_sent_rx: abort_sent_rx.borrow_mut().take().expect("recorder built once"),
            }))
        });

        let mut events = Vec::new();
        let outcome = session.run(&cmd_rx, |ev| match &ev {
            RunnerEvent::State(s) => events.push(format!("{s:?}")),
            RunnerEvent::EncodingProgress(p) => {
                if *p == 25 {
                    cmd_tx.send(RunnerCommand::Abort).unwrap();
                    abort_sent_tx.send(()).unwrap();
                }
                events.push(format!("{p}%"));
            }
            RunnerEvent::Finished(o) => events.push(format!("Finished({o:?})")),
            _ => {}
        });

        assert_eq!(outcome, RecordingSessionOutcome::Aborted);
        assert_eq!(
            events,
            vec![
                "BeforeStart",
                "AfterStart",
                "AfterRecordingStart",
                "RecordingEnd",
                "Encoding",
                "25%",
                "Finished(Aborted)",
            ]
        );
        assert_eq!(std::fs::read(&final_path).unwrap(), b"EXISTING");
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .filter(|n| n != "clip.gif")
            .collect();
        assert!(leftovers.is_empty(), "temp output left behind: {leftovers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sandbox_mode_directs_screen_recordings_outside_personal_folder() {
        let personal = sharex_test_support::temp_path("record-sandbox");
        let config = sharex_core::settings::ApplicationConfig::default();
        let task = TaskSettings::default();
        let metadata = TaskMetadata::default();

        let sandbox_paths = sharex_core::AppPaths { personal_folder: personal.clone(), portable: false, sandbox: true };
        let sandbox_dir = recording_output_folder(&sandbox_paths, &config, &task, &metadata);
        assert!(!sandbox_dir.starts_with(&personal), "sandbox recording folder {} must not be inside {}", sandbox_dir.display(), personal.display());

        let normal_paths = sharex_core::AppPaths { sandbox: false, ..sandbox_paths };
        let normal_dir = recording_output_folder(&normal_paths, &config, &task, &metadata);
        assert!(normal_dir.starts_with(personal.join("Screenshots")));
        assert!(!personal.exists());
    }

    #[test]
    fn recording_highlighter_starts_only_when_enabled_and_backend_available() {
        assert!(should_start_recording_highlighter(true, true));
        assert!(!should_start_recording_highlighter(true, false));
        assert!(!should_start_recording_highlighter(false, true));
        assert!(!should_start_recording_highlighter(false, false));
    }
}
