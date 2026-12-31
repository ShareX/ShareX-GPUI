//! Cross-platform screen recording engine (R003 §3 `sharex-record`).
//!
//! Provides the [`RecorderBackend`] trait, [`RecordingOptions`], [`RecordingClock`],
//! [`AudioMixer`], [`GifWriter`], deterministic [`FakeRecorder`] for UI/pipeline
//! tests, and OS-isolated native entrypoints under `src/sys/`.

pub mod audio_mixer;
mod camera_overlay;
pub mod clock;
pub mod gif_writer;
#[cfg(any(target_os = "linux", target_os = "windows", test))]
mod mp4;
pub mod sound;
pub mod sys;

pub use audio_mixer::AudioMixer;
pub use clock::RecordingClock;
pub use gif_writer::GifWriter;
pub use sys::CAN_TONE_MAP_HDR;
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub use mp4::{BUILTIN_ENCODERS, usable_builtin_encoders};

use anyhow::{Context, Result, bail};
use sharex_core::drawing::DRect;
use sharex_core::enums::{
    CameraCaptureResolution, CameraOverlayPosition, CameraOverlayShape, FFmpegPreset,
    ScreenRecordVideoEncoder,
};
use sharex_core::settings::TaskSettingsCapture;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// A rectangle in physical desktop pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PixelRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl PixelRect {
    pub const fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self { x, y, width, height }
    }

    pub const fn right(self) -> i32 {
        self.x.saturating_add(self.width as i32)
    }

    pub const fn bottom(self) -> i32 {
        self.y.saturating_add(self.height as i32)
    }

    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }
}

impl From<DRect> for PixelRect {
    fn from(r: DRect) -> Self {
        Self {
            x: r.x,
            y: r.y,
            width: r.width.max(0) as u32,
            height: r.height.max(0) as u32,
        }
    }
}

impl From<PixelRect> for DRect {
    fn from(r: PixelRect) -> Self {
        Self {
            x: r.x,
            y: r.y,
            width: r.width.min(i32::MAX as u32) as i32,
            height: r.height.min(i32::MAX as u32) as i32,
        }
    }
}

/// What the recorder captures: either a physical-pixel desktop region or a window handle/ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordingTarget {
    /// Physical desktop pixels.
    Region(PixelRect),
    /// Native window identifier (HWND on Windows, XID on X11, CGWindowID on macOS).
    Window(u64),
}

/// Native H.264/AAC MP4 or GIF recording options (`RecordingOptions.cs`).
#[derive(Clone, Debug, PartialEq)]
pub struct RecordingOptions {
    /// Output file path; `.mp4` or `.gif` selects the format.
    pub output_path: PathBuf,
    pub target: RecordingTarget,
    pub frames_per_second: u32,
    /// Video bitrate in bits per second (default 8_000_000).
    pub video_bitrate: u32,
    /// Audio bitrate in bits per second: 96_000, 128_000, 160_000, or 192_000.
    pub audio_bitrate: u32,
    pub include_cursor: bool,
    pub hdr_tone_mapping: bool,
    pub capture_system_audio: bool,
    pub capture_microphone: bool,
    pub system_audio_device_id: Option<String>,
    pub microphone_device_id: Option<String>,
    pub capture_camera: bool,
    pub camera_device_id: Option<String>,
    pub camera_resolution: CameraCaptureResolution,
    pub camera_frames_per_second: u32,
    pub camera_position: CameraOverlayPosition,
    pub camera_shape: CameraOverlayShape,
    pub camera_width_percent: u32,
    pub camera_margin: u32,
    pub system_audio_gain: f32,
    pub microphone_gain: f32,
    /// Built-in MP4 video encoder choice (used on Linux and Windows; macOS stays `Automatic` until Step 6).
    pub video_encoder: ScreenRecordVideoEncoder,
    /// Preset for explicit `libx264` / `libx265` recording.
    pub video_preset: FFmpegPreset,
    /// Constant rate factor (`0..=51`) for explicit `libx264` / `libx265` recording.
    pub video_crf: u8,
    /// Fixed duration limit; `Duration::ZERO` records until stopped.
    pub duration: Duration,
    /// The file the Linux ScreenCast portal's restore tokens are kept in. `None` writes no file and does not ask the
    /// portal to remember the permission.
    pub portal_token_store: Option<PathBuf>,
}

/// The name of the file that holds the ScreenCast portal's restore tokens.
pub const PORTAL_TOKEN_STORE_FILE: &str = "portal-screencast-tokens.json";

/// ShareX's per-user file for the ScreenCast portal's restore tokens; `None` off Linux, or with no usable home folder.
pub fn default_portal_token_store() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    return sys::default_token_store_path();
    #[cfg(not(target_os = "linux"))]
    None
}

impl Default for RecordingOptions {
    fn default() -> Self {
        Self {
            output_path: PathBuf::new(),
            target: RecordingTarget::Region(PixelRect::default()),
            frames_per_second: 30,
            video_bitrate: 8_000_000,
            audio_bitrate: 192_000,
            include_cursor: true,
            hdr_tone_mapping: false,
            capture_system_audio: true,
            capture_microphone: false,
            system_audio_device_id: None,
            microphone_device_id: None,
            capture_camera: false,
            camera_device_id: None,
            camera_resolution: CameraCaptureResolution::Size1280x720,
            camera_frames_per_second: 30,
            camera_position: CameraOverlayPosition::BottomRight,
            camera_shape: CameraOverlayShape::Rectangle,
            camera_width_percent: 20,
            camera_margin: 16,
            system_audio_gain: 1.0,
            microphone_gain: 1.0,
            video_encoder: ScreenRecordVideoEncoder::Automatic,
            video_preset: FFmpegPreset::veryfast,
            video_crf: 28,
            duration: Duration::ZERO,
            portal_token_store: None,
        }
    }
}

impl RecordingOptions {
    /// Builds [`RecordingOptions`] from persisted [`TaskSettingsCapture`] for a target and output path.
    pub fn from_task_settings(
        capture: &TaskSettingsCapture,
        output_path: impl Into<PathBuf>,
        target: RecordingTarget,
    ) -> Self {
        let output_path = output_path.into();
        let is_gif = has_extension(&output_path, "gif");
        let fps = if is_gif {
            capture.gif_fps.max(1) as u32
        } else {
            capture.screen_record_fps.max(1) as u32
        };
        let duration = if capture.screen_record_fixed_duration && capture.screen_record_duration > 0.0 {
            Duration::try_from_secs_f32(capture.screen_record_duration).unwrap_or(Duration::ZERO)
        } else {
            Duration::ZERO
        };
        let opt_id = |s: &str| (!s.trim().is_empty()).then(|| s.to_string());
        Self {
            output_path,
            target,
            frames_per_second: fps,
            video_bitrate: (capture.screen_record_video_bitrate.max(0) as u32).saturating_mul(1000),
            audio_bitrate: 192_000,
            include_cursor: capture.screen_record_show_cursor,
            hdr_tone_mapping: capture.screen_record_hdr_tone_mapping,
            capture_system_audio: capture.screen_record_system_audio,
            capture_microphone: capture.screen_record_microphone,
            system_audio_device_id: opt_id(&capture.screen_record_system_audio_device_id),
            microphone_device_id: opt_id(&capture.screen_record_microphone_device_id),
            capture_camera: capture.screen_record_camera,
            camera_device_id: opt_id(&capture.screen_record_camera_device_id),
            camera_resolution: capture.screen_record_camera_resolution,
            camera_frames_per_second: capture.screen_record_camera_fps.max(1) as u32,
            camera_position: capture.screen_record_camera_position,
            camera_shape: capture.screen_record_camera_shape,
            camera_width_percent: capture.screen_record_camera_width_percent.max(0) as u32,
            camera_margin: capture.screen_record_camera_margin.max(0) as u32,
            system_audio_gain: capture.screen_record_system_audio_gain,
            microphone_gain: capture.screen_record_microphone_gain,
            video_encoder: capture.screen_record_video_encoder,
            video_preset: capture.screen_record_video_preset,
            video_crf: capture.screen_record_video_crf.clamp(0, 51) as u8,
            duration,
            portal_token_store: None,
        }
    }

    pub fn is_gif(&self) -> bool {
        has_extension(&self.output_path, "gif")
    }

    pub fn is_mp4(&self) -> bool {
        has_extension(&self.output_path, "mp4")
    }

    pub fn has_audio(&self) -> bool {
        !self.is_gif() && (self.capture_system_audio || self.capture_microphone)
    }

    /// Validates all fields against the same invariants as `ShareX.ScreenRecordingLib.RecordingOptions.Validate`.
    pub fn validate(&self) -> Result<()> {
        self.validate_output_path()?;
        if !self.is_gif() && !self.is_mp4() {
            bail!("Native recording writes H.264/AAC MP4 or GIF files.");
        }
        match self.target {
            RecordingTarget::Region(region) => {
                if region.width < 2 || region.height < 2 {
                    bail!("Select a window or a region of at least 2 x 2 pixels.");
                }
            }
            RecordingTarget::Window(handle) => {
                if handle == 0 {
                    bail!("Select a valid window handle.");
                }
            }
        }
        self.validate_fps()?;
        if self.is_gif() && self.frames_per_second > 100 {
            bail!("GIF frames have a minimum duration of 10 ms (max 100 FPS).");
        }
        if !self.is_gif() && !(100_000..=200_000_000).contains(&self.video_bitrate) {
            bail!("VideoBitrate must be between 100_000 and 200_000_000 bps.");
        }
        if !self.is_gif() && self.video_crf > 51 {
            bail!("VideoCRF must be between 0 and 51.");
        }
        if !self.is_gif()
            && !matches!(
                self.audio_bitrate,
                96_000 | 128_000 | 160_000 | 192_000
            )
        {
            bail!("AudioBitrate must be 96_000, 128_000, 160_000, or 192_000 bps.");
        }
        if !(1..=60).contains(&self.camera_frames_per_second) {
            bail!("CameraFramesPerSecond must be between 1 and 60.");
        }
        if !(5..=50).contains(&self.camera_width_percent) {
            bail!("CameraWidthPercent must be between 5 and 50.");
        }
        if self.camera_margin > 1000 {
            bail!("CameraMargin must be between 0 and 1000.");
        }
        if !self.system_audio_gain.is_finite() || !(0.0..=4.0).contains(&self.system_audio_gain) {
            bail!("SystemAudioGain must be finite and between 0.0 and 4.0.");
        }
        if !self.microphone_gain.is_finite() || !(0.0..=4.0).contains(&self.microphone_gain) {
            bail!("MicrophoneGain must be finite and between 0.0 and 4.0.");
        }
        Ok(())
    }

    /// The output path is set: not empty or only spaces.
    fn validate_output_path(&self) -> Result<()> {
        if self.output_path.as_os_str().is_empty()
            || self
                .output_path
                .to_str()
                .is_some_and(|s| s.trim().is_empty())
        {
            bail!("Output path cannot be empty.");
        }
        Ok(())
    }

    /// The frame rate is from 1 to 240.
    fn validate_fps(&self) -> Result<()> {
        if !(1..=240).contains(&self.frames_per_second) {
            bail!("FramesPerSecond must be between 1 and 240.");
        }
        Ok(())
    }

    /// Validates a moved region passed to [`RecorderBackend::resume`].
    pub fn validate_resume_region(&self, region: PixelRect) -> Result<()> {
        let RecordingTarget::Region(original) = self.target else {
            bail!("Window capture follows its target window rather than a desktop region.");
        };
        let mask = if self.is_gif() { u32::MAX } else { !1u32 };
        if (region.width & mask) != (original.width & mask)
            || (region.height & mask) != (original.height & mask)
        {
            bail!("Moving the recording region cannot change its output dimensions.");
        }
        Ok(())
    }
}

/// `v` rounded down to an even number, at least 2: 4:2:0 video encoders need even frame sizes.
#[cfg(target_os = "linux")]
pub(crate) const fn even_size(v: u32) -> u32 {
    if v < 2 { 2 } else { v & !1 }
}

/// Creates the folder `path` goes in, when it names one (a bare file name has none).
pub(crate) fn create_parent_dir(path: &Path) -> Result<()> {
    let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) else {
        return Ok(());
    };
    std::fs::create_dir_all(parent).with_context(|| format!("creating the output folder {}", parent.display()))
}

fn has_extension(path: &Path, expected: &str) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(expected))
}

/// Active video encoder metadata (`VideoEncoderInfo`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoEncoderInfo {
    pub name: String,
    pub is_hardware_accelerated: bool,
    pub is_gpu_surface_aware: bool,
}

/// Negotiated webcam stream metadata (`CameraCaptureInfo`).
#[derive(Clone, Debug, PartialEq)]
pub struct CameraCaptureInfo {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub frames_per_second: f64,
    pub pixel_format: String,
}

/// Summary returned when a recording completes (`RecordingResult`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordingResult {
    pub output_path: PathBuf,
    pub duration: Duration,
    pub video_frames: u64,
    pub dropped_video_frames: u64,
    pub audio_discontinuities: u64,
    pub encoder: VideoEncoderInfo,
}

/// An OS audio capture or loopback endpoint (`AudioCaptureDevice`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
}

/// An OS camera device (`CameraCaptureDevice`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraDevice {
    pub id: String,
    pub name: String,
}

/// Optional callbacks invoked by a [`RecorderBackend`] during capture and finalization.
#[derive(Clone, Default)]
pub struct RecorderCallbacks {
    /// Nonfatal diagnostic message (e.g. camera error or encoder rate adjustment).
    pub on_diagnostic: Option<Arc<dyn Fn(String) + Send + Sync>>,
    /// Post-capture encoding progress (`0..=100`), used by GIF encoding.
    pub on_encoding_progress: Option<Arc<dyn Fn(u8) + Send + Sync>>,
}

impl RecorderCallbacks {
    pub fn emit_diagnostic(&self, message: impl Into<String>) {
        if let Some(cb) = &self.on_diagnostic {
            cb(message.into());
        }
    }

    pub fn emit_encoding_progress(&self, percent: u8) {
        if let Some(cb) = &self.on_encoding_progress {
            cb(percent.min(100));
        }
    }
}

impl std::fmt::Debug for RecorderCallbacks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecorderCallbacks")
            .field("on_diagnostic", &self.on_diagnostic.is_some())
            .field("on_encoding_progress", &self.on_encoding_progress.is_some())
            .finish()
    }
}

/// Requests an abort from another thread while [`RecorderBackend::wait`] holds the recorder, for
/// example to cancel a GIF encode in progress (#719). Calling it has the effect of
/// [`RecorderBackend::request_abort`].
#[derive(Clone)]
pub struct AbortHandle(Arc<dyn Fn() + Send + Sync>);

impl AbortHandle {
    pub fn new(abort: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Arc::new(abort))
    }

    /// Requests the abort. Non-blocking; `wait` then returns an error and leaves no output.
    pub fn abort(&self) {
        (self.0)();
    }
}

/// Raises a recorder's abort flag, then its stop flag, as `request_abort` does: a loop that sees the stop also sees
/// the abort.
pub(crate) fn raise_abort(abort: &AtomicBool, stop: &AtomicBool) {
    abort.store(true, Ordering::Release);
    stop.store(true, Ordering::Release);
}

/// An [`AbortHandle`] that raises `abort` and `stop` as [`raise_abort`] does, then runs `then` (waking the backend).
pub(crate) fn flag_abort_handle(
    abort: &Arc<AtomicBool>,
    stop: &Arc<AtomicBool>,
    then: impl Fn() + Send + Sync + 'static,
) -> AbortHandle {
    let (abort, stop) = (Arc::clone(abort), Arc::clone(stop));
    AbortHandle::new(move || {
        raise_abort(&abort, &stop);
        then();
    })
}

impl std::fmt::Debug for AbortHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AbortHandle")
    }
}

/// Platform-independent screen recording session interface.
pub trait RecorderBackend: Send {
    /// Prepares capture sessions, encoder, audio, and camera (can run during countdown).
    fn prepare(&mut self) -> Result<()>;

    /// Starts writing captured video frames and audio packets.
    fn start(&mut self) -> Result<()>;

    /// Pauses the media timeline without tearing down the encoder.
    fn pause(&mut self) -> Result<()>;

    /// Resumes recording, optionally retargeting to a moved desktop region of matching dimensions.
    fn resume(&mut self, moved_region: Option<PixelRect>) -> Result<()>;

    /// Non-blocking stop request; call [`wait`](Self::wait) to finalize the output file.
    fn request_stop(&self);

    /// Non-blocking abort request; discards output and cancels any post-capture encoding.
    fn request_abort(&self);

    /// A handle that requests the same abort from another thread while [`wait`](Self::wait) runs,
    /// or `None` when the backend cannot be aborted once it is finishing.
    fn abort_handle(&self) -> Option<AbortHandle> {
        None
    }

    /// Waits for recording and finalization to finish, returning the [`RecordingResult`].
    fn wait(&mut self) -> Result<RecordingResult>;

    fn is_recording(&self) -> bool;
    fn is_paused(&self) -> bool;
    fn elapsed(&self) -> Duration;

    fn encoder(&self) -> Option<VideoEncoderInfo> {
        None
    }

    fn camera(&self) -> Option<CameraCaptureInfo> {
        None
    }
}

/// Keeps the display and the computer from going to sleep while it lives. Nobody has to touch the computer for what is
/// recorded to go on, and a display that is off records as nothing, or ends the recording.
pub struct KeepAwake(#[allow(dead_code)] Option<sys::KeepAwake>);

impl KeepAwake {
    /// `reason` is shown to the user where the system lists what keeps it awake.
    pub fn start(reason: &str) -> Self {
        Self(sys::KeepAwake::start(reason).inspect_err(|e| log::warn!("the computer can't be kept awake: {e:#}")).ok())
    }
}

/// Creates the native OS recorder backend for the current platform.
pub fn create_native_recorder(
    options: RecordingOptions,
    callbacks: RecorderCallbacks,
) -> Result<Box<dyn RecorderBackend>> {
    options.validate()?;
    sys::create_native_recorder(options, callbacks)
}

/// Lists active system audio output endpoints available for loopback capture.
pub fn list_system_audio_devices() -> Result<Vec<AudioDevice>> {
    sys::list_system_audio_devices()
}

/// Lists active microphone / audio input endpoints.
pub fn list_microphones() -> Result<Vec<AudioDevice>> {
    sys::list_microphones()
}

/// Resolves the default system audio output endpoint.
pub fn default_system_audio_device() -> Result<Option<AudioDevice>> {
    sys::default_system_audio_device()
}

/// Resolves the default microphone / audio input endpoint.
pub fn default_microphone() -> Result<Option<AudioDevice>> {
    sys::default_microphone()
}

/// Lists available camera capture devices.
pub fn list_cameras() -> Result<Vec<CameraDevice>> {
    sys::list_cameras()
}

/// Returns the ordered recording backend ladder for the given session profile and overrides
/// (`Feature::Record` / `SHAREX_BACKEND_RECORD`).
pub fn planned_backends(
    profile: &sharex_session::SessionProfile,
    overrides: &sharex_session::Overrides,
) -> Vec<sharex_session::Backend> {
    sharex_session::plan(profile, overrides)
        .get(sharex_session::Feature::Record)
        .to_vec()
}

/// Deterministic in-process recorder backend for UI and pipeline tests.
pub struct FakeRecorder {
    options: RecordingOptions,
    callbacks: RecorderCallbacks,
    prepared: bool,
    started: bool,
    recording: bool,
    paused: bool,
    finished: bool,
    stop_requested: Arc<AtomicBool>,
    abort_requested: Arc<AtomicBool>,
    pub pause_count: u32,
    pub resumed_regions: Vec<Option<PixelRect>>,
    pub video_frames: u64,
    pub dropped_video_frames: u64,
    pub audio_discontinuities: u64,
    pub synthetic_duration: Duration,
    pub write_output_file: bool,
    pub fail_on_prepare: Option<String>,
    pub fail_on_start: Option<String>,
    pub fail_on_wait: Option<String>,
    pub diagnostic_messages: Vec<String>,
    pub progress_steps: Vec<u8>,
}

impl FakeRecorder {
    pub fn new(options: RecordingOptions, callbacks: RecorderCallbacks) -> Result<Self> {
        options.validate()?;
        let default_frames = options.frames_per_second as u64;
        let progress_steps = if options.is_gif() {
            vec![0, 25, 50, 75, 100]
        } else {
            Vec::new()
        };
        Ok(Self {
            options,
            callbacks,
            prepared: false,
            started: false,
            recording: false,
            paused: false,
            finished: false,
            stop_requested: Arc::new(AtomicBool::new(false)),
            abort_requested: Arc::new(AtomicBool::new(false)),
            pause_count: 0,
            resumed_regions: Vec::new(),
            video_frames: default_frames,
            dropped_video_frames: 0,
            audio_discontinuities: 0,
            synthetic_duration: Duration::from_secs(1),
            write_output_file: true,
            fail_on_prepare: None,
            fail_on_start: None,
            fail_on_wait: None,
            diagnostic_messages: Vec::new(),
            progress_steps,
        })
    }

    pub fn options(&self) -> &RecordingOptions {
        &self.options
    }

    pub fn stop_requested(&self) -> bool {
        self.stop_requested.load(Ordering::Acquire)
    }

    pub fn abort_requested(&self) -> bool {
        self.abort_requested.load(Ordering::Acquire)
    }

    fn fake_encoder(&self) -> VideoEncoderInfo {
        if self.options.is_gif() {
            GifWriter::encoder_info()
        } else {
            VideoEncoderInfo {
                name: "Fake H.264 encoder".into(),
                is_hardware_accelerated: true,
                is_gpu_surface_aware: false,
            }
        }
    }
}

impl RecorderBackend for FakeRecorder {
    fn prepare(&mut self) -> Result<()> {
        if let Some(msg) = &self.fail_on_prepare {
            bail!("{msg}");
        }
        self.prepared = true;
        Ok(())
    }

    fn start(&mut self) -> Result<()> {
        if !self.prepared {
            self.prepare()?;
        }
        if self.started {
            bail!("A recorder instance can only be started once.");
        }
        if let Some(msg) = &self.fail_on_start {
            bail!("{msg}");
        }
        self.started = true;
        self.recording = true;
        for msg in &self.diagnostic_messages {
            self.callbacks.emit_diagnostic(msg.clone());
        }
        Ok(())
    }

    fn pause(&mut self) -> Result<()> {
        if !self.started || self.finished {
            return Ok(());
        }
        if !self.paused {
            self.paused = true;
            self.pause_count += 1;
        }
        Ok(())
    }

    fn resume(&mut self, moved_region: Option<PixelRect>) -> Result<()> {
        if let Some(region) = moved_region {
            self.options.validate_resume_region(region)?;
            self.options.target = RecordingTarget::Region(region);
        }
        if self.paused && !self.finished {
            self.paused = false;
            self.resumed_regions.push(moved_region);
        }
        Ok(())
    }

    fn request_stop(&self) {
        self.stop_requested.store(true, Ordering::Release);
    }

    fn request_abort(&self) {
        crate::raise_abort(&self.abort_requested, &self.stop_requested);
    }

    fn abort_handle(&self) -> Option<AbortHandle> {
        Some(flag_abort_handle(&self.abort_requested, &self.stop_requested, || {}))
    }

    fn wait(&mut self) -> Result<RecordingResult> {
        if !self.prepared {
            bail!("The recorder has not been prepared.");
        }
        self.recording = false;
        self.paused = false;
        self.finished = true;

        if self.abort_requested.load(Ordering::Acquire) {
            let _ = std::fs::remove_file(&self.options.output_path);
            bail!("Recording aborted.");
        }
        if let Some(msg) = &self.fail_on_wait {
            let _ = std::fs::remove_file(&self.options.output_path);
            bail!("{msg}");
        }
        if !self.started {
            bail!("Recording stopped before capture began.");
        }

        for &step in &self.progress_steps {
            if self.abort_requested.load(Ordering::Acquire) {
                let _ = std::fs::remove_file(&self.options.output_path);
                bail!("Recording aborted.");
            }
            self.callbacks.emit_encoding_progress(step);
        }

        if self.write_output_file {
            crate::create_parent_dir(&self.options.output_path)?;
            std::fs::write(&self.options.output_path, b"SHAREX_FAKE_RECORDING")?;
        }

        let duration = if self.options.duration > Duration::ZERO {
            self.synthetic_duration.min(self.options.duration)
        } else {
            self.synthetic_duration
        };

        Ok(RecordingResult {
            output_path: self.options.output_path.clone(),
            duration,
            video_frames: self.video_frames,
            dropped_video_frames: self.dropped_video_frames,
            audio_discontinuities: self.audio_discontinuities,
            encoder: self.fake_encoder(),
        })
    }

    fn is_recording(&self) -> bool {
        self.recording
    }

    fn is_paused(&self) -> bool {
        self.paused
    }

    fn elapsed(&self) -> Duration {
        if self.started {
            self.synthetic_duration
        } else {
            Duration::ZERO
        }
    }

    fn encoder(&self) -> Option<VideoEncoderInfo> {
        self.prepared.then(|| self.fake_encoder())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn valid_mp4_options(path: PathBuf) -> RecordingOptions {
        RecordingOptions {
            output_path: path,
            target: RecordingTarget::Region(PixelRect::new(0, 0, 1280, 720)),
            ..RecordingOptions::default()
        }
    }

    #[test]
    fn the_computer_can_be_kept_awake_twice_at_once() {
        let first = KeepAwake::start("a test");
        let second = KeepAwake::start("another test");
        assert!(first.0.is_some() && second.0.is_some());
    }

    #[test]
    fn recording_options_validate_accepts_valid_mp4_and_gif() {
        let mp4 = valid_mp4_options(PathBuf::from("out.mp4"));
        assert!(mp4.is_mp4());
        assert!(!mp4.is_gif());
        assert!(mp4.has_audio());
        mp4.validate().unwrap();

        let gif = RecordingOptions {
            output_path: PathBuf::from("out.GIF"),
            target: RecordingTarget::Window(42),
            frames_per_second: 15,
            ..RecordingOptions::default()
        };
        assert!(gif.is_gif());
        assert!(!gif.has_audio());
        gif.validate().unwrap();
    }

    #[test]
    fn recording_options_validate_rejects_invalid_values() {
        let base = valid_mp4_options(PathBuf::from("out.mp4"));

        let mut bad = base.clone();
        bad.output_path = PathBuf::from("   ");
        assert!(bad.validate().is_err());

        let mut bad = base.clone();
        bad.output_path = PathBuf::from("out.mkv");
        assert!(bad.validate().is_err());

        let mut bad = base.clone();
        bad.target = RecordingTarget::Region(PixelRect::new(0, 0, 1, 100));
        assert!(bad.validate().is_err());

        let mut bad = base.clone();
        bad.target = RecordingTarget::Window(0);
        assert!(bad.validate().is_err());

        let mut bad = base.clone();
        bad.frames_per_second = 0;
        assert!(bad.validate().is_err());

        let mut bad = base.clone();
        bad.frames_per_second = 241;
        assert!(bad.validate().is_err());

        let mut bad = base.clone();
        bad.output_path = PathBuf::from("fast.gif");
        bad.frames_per_second = 101;
        assert!(bad.validate().is_err());

        let mut bad = base.clone();
        bad.video_bitrate = 50_000;
        assert!(bad.validate().is_err());

        let mut bad = base.clone();
        bad.video_crf = 52;
        assert!(bad.validate().is_err());

        let mut bad = base.clone();
        bad.audio_bitrate = 112_000;
        assert!(bad.validate().is_err());

        let mut bad = base.clone();
        bad.camera_frames_per_second = 61;
        assert!(bad.validate().is_err());

        let mut bad = base.clone();
        bad.camera_width_percent = 4;
        assert!(bad.validate().is_err());

        let mut bad = base.clone();
        bad.camera_margin = 1001;
        assert!(bad.validate().is_err());

        let mut bad = base.clone();
        bad.system_audio_gain = f32::NAN;
        assert!(bad.validate().is_err());

        let mut bad = base;
        bad.microphone_gain = 4.1;
        assert!(bad.validate().is_err());
    }

    #[test]
    fn from_task_settings_maps_kbps_fps_and_duration() {
        let capture = TaskSettingsCapture {
            screen_record_video_bitrate: 12_000,
            screen_record_fixed_duration: true,
            screen_record_duration: 5.5,
            screen_record_microphone: true,
            screen_record_microphone_device_id: "mic-1".into(),
            ..TaskSettingsCapture::default()
        };

        let opts = RecordingOptions::from_task_settings(
            &capture,
            "clip.mp4",
            RecordingTarget::Region(PixelRect::new(10, 20, 640, 480)),
        );
        opts.validate().unwrap();
        assert_eq!(opts.video_bitrate, 12_000_000);
        assert_eq!(opts.frames_per_second, 30);
        assert_eq!(opts.duration, Duration::from_secs_f32(5.5));
        assert_eq!(opts.microphone_device_id.as_deref(), Some("mic-1"));
        assert_eq!(opts.system_audio_device_id, None);

        let gif_opts = RecordingOptions::from_task_settings(
            &capture,
            "clip.gif",
            RecordingTarget::Region(PixelRect::new(0, 0, 320, 240)),
        );
        gif_opts.validate().unwrap();
        assert_eq!(gif_opts.frames_per_second, 15);
        assert!(!gif_opts.has_audio());

        // Out-of-range or non-finite duration falls back to Duration::ZERO instead of panicking.
        let bad_dur = TaskSettingsCapture {
            screen_record_fixed_duration: true,
            screen_record_duration: f32::INFINITY,
            ..TaskSettingsCapture::default()
        };
        let inf_opts = RecordingOptions::from_task_settings(
            &bad_dur,
            "clip.mp4",
            RecordingTarget::Region(PixelRect::new(0, 0, 320, 240)),
        );
        assert_eq!(inf_opts.duration, Duration::ZERO);
    }

    #[test]
    fn from_task_settings_maps_encoder_choice_without_touching_inputs() {
        let capture = TaskSettingsCapture {
            screen_record_system_audio: false,
            screen_record_microphone: false,
            screen_record_camera: false,
            screen_record_video_encoder: ScreenRecordVideoEncoder::FFmpegX265,
            screen_record_video_preset: FFmpegPreset::slow,
            screen_record_video_crf: 99,
            ..TaskSettingsCapture::default()
        };
        let opts = RecordingOptions::from_task_settings(
            &capture,
            "clip.mp4",
            RecordingTarget::Region(PixelRect::new(0, 0, 640, 480)),
        );
        opts.validate().unwrap();
        assert_eq!(opts.video_encoder, ScreenRecordVideoEncoder::FFmpegX265);
        assert_eq!(opts.video_preset, FFmpegPreset::slow);
        assert_eq!(opts.video_crf, 51);
        assert!(!opts.capture_system_audio);
        assert!(!opts.capture_microphone);
        assert!(!opts.capture_camera);
        assert!(!opts.has_audio());

        let neg_capture = TaskSettingsCapture {
            screen_record_video_encoder: ScreenRecordVideoEncoder::FFmpegX264,
            screen_record_video_crf: -5,
            ..TaskSettingsCapture::default()
        };
        let neg_opts = RecordingOptions::from_task_settings(
            &neg_capture,
            "clip.mp4",
            RecordingTarget::Region(PixelRect::new(0, 0, 640, 480)),
        );
        assert_eq!(neg_opts.video_encoder, ScreenRecordVideoEncoder::FFmpegX264);
        assert_eq!(neg_opts.video_crf, 0);
    }

    #[test]
    fn planned_backends_returns_record_ladder() {
        let profile = sharex_session::SessionProfile::from_environment(
            sharex_session::Os::Windows,
            &sharex_session::Environment::default(),
        );
        let rungs = planned_backends(&profile, &sharex_session::Overrides::default());
        assert_eq!(rungs, vec![sharex_session::Backend::Native]);
    }

    #[test]
    fn fake_recorder_lifecycle_pause_retarget_and_abort() {
        let dir = sharex_test_support::temp_path("record-fake");
        let gif_path = dir.join("clip.gif");
        let progress = Arc::new(Mutex::new(Vec::new()));
        let diagnostics = Arc::new(Mutex::new(Vec::new()));
        let callbacks = RecorderCallbacks {
            on_diagnostic: Some({
                let diagnostics = Arc::clone(&diagnostics);
                Arc::new(move |m| diagnostics.lock().unwrap().push(m))
            }),
            on_encoding_progress: Some({
                let progress = Arc::clone(&progress);
                Arc::new(move |p| progress.lock().unwrap().push(p))
            }),
        };
        let opts = RecordingOptions {
            output_path: gif_path.clone(),
            target: RecordingTarget::Region(PixelRect::new(0, 0, 320, 240)),
            frames_per_second: 15,
            ..RecordingOptions::default()
        };
        let mut rec = FakeRecorder::new(opts, callbacks).unwrap();
        rec.diagnostic_messages.push("test note".into());
        rec.prepare().unwrap();
        rec.start().unwrap();
        assert!(rec.is_recording());
        assert!(!rec.is_paused());

        rec.pause().unwrap();
        assert!(rec.is_paused());
        assert_eq!(rec.pause_count, 1);

        // Moving with mismatched size must fail.
        assert!(rec.resume(Some(PixelRect::new(50, 50, 400, 240))).is_err());
        // Moving with matching size succeeds.
        rec.resume(Some(PixelRect::new(50, 50, 320, 240))).unwrap();
        assert!(!rec.is_paused());
        assert_eq!(rec.resumed_regions, vec![Some(PixelRect::new(50, 50, 320, 240))]);

        rec.request_stop();
        let result = rec.wait().unwrap();
        assert_eq!(result.output_path, gif_path);
        assert!(gif_path.exists());
        assert_eq!(*progress.lock().unwrap(), vec![0, 25, 50, 75, 100]);
        assert_eq!(*diagnostics.lock().unwrap(), vec!["test note".to_string()]);

        // Abort removes any output and returns an error.
        let abort_path = dir.join("aborted.mp4");
        let mut aborted = FakeRecorder::new(valid_mp4_options(abort_path.clone()), RecorderCallbacks::default()).unwrap();
        aborted.prepare().unwrap();
        aborted.start().unwrap();
        aborted.request_abort();
        assert!(aborted.wait().is_err());
        assert!(!abort_path.exists());
    }

    #[test]
    fn native_entrypoint_validates_and_delegates() {
        let bad = RecordingOptions::default();
        assert!(create_native_recorder(bad, RecorderCallbacks::default()).is_err());
        // Native backends construct cleanly (or return an explicit error on unimplemented targets),
        // and device queries complete cleanly without panicking.
        let valid = valid_mp4_options(PathBuf::from("native.mp4"));
        let _ = create_native_recorder(valid, RecorderCallbacks::default());
        assert!(list_system_audio_devices().is_ok());
        assert!(list_microphones().is_ok());
        assert!(default_system_audio_device().is_ok());
        assert!(default_microphone().is_ok());
        assert!(list_cameras().is_ok());
    }
}
