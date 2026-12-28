//! Native macOS [`RecorderBackend`] implementation tying together ScreenCaptureKit,
//! CoreAudio/AVCapture audio + [`AudioMixer`], AVCapture camera PiP, [`AvAssetWriterEncoder`],
//! and adaptive [`GifWriter`].

use super::audio::{AvCaptureMicSession, feed_audio_sample_buffer};
use super::camera::MacCameraCapture;
use super::config::{
    CaptureMedia, DisplayRegionCrop, MacDisplayInfo, MacOsVersion, RegionCapturePlan, StreamConfigPlan,
    blit_bgra_tile, blit_nv12_tile, build_stream_config_plan, excluded_window_ids, normalize_output_dimensions,
    plan_region_capture,
};
use super::devices::current_macos_version;
use super::permission::ensure_capture_access;
use super::pixels::{PixelReader, PixelWriter};
use super::sck::{
    CaptureStream, SC_STREAM_OUTPUT_TYPE_AUDIO, SC_STREAM_OUTPUT_TYPE_MICROPHONE,
    SC_STREAM_OUTPUT_TYPE_SCREEN, SendObj, ShareableContent, StreamCallbacks, make_display_content_filter,
    make_stream_configuration, make_window_content_filter,
};
use super::writer::AvAssetWriterEncoder;
use crate::camera_overlay::{camera_overlay_rect, composite_camera_bgra};
use crate::audio_mixer::PendingAudioPump;
use crate::{
    AudioMixer, CameraCaptureInfo, GifWriter, PixelRect, RecorderBackend, RecorderCallbacks,
    RecordingClock, RecordingOptions, RecordingResult, RecordingTarget, VideoEncoderInfo,
};
use anyhow::{Context, Result, anyhow, bail};
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{CVPixelBuffer, CVPixelBufferGetHeight, CVPixelBufferGetWidth};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const NS_PER_SECOND: i64 = 1_000_000_000;
const AUDIO_LAG_NS: i64 = 50_000_000;
const FINAL_AUDIO_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);
const FIRST_FRAME_TIMEOUT_NS: i64 = 10_000_000_000;
/// How long the other displays of a region get once one has sent a frame, and all of them after the region moved. One
/// that sends nothing (it is asleep) stays black.
const OTHER_FRAMES_TIMEOUT_NS: i64 = NS_PER_SECOND;

/// Retained `CVPixelBuffer` delivered by ScreenCaptureKit, safely transferable across threads.
struct CapturedPixelBuffer {
    buffer: CFRetained<CVPixelBuffer>,
    timestamp_ns: i64,
}

// SAFETY: `CVPixelBuffer` is an immutable/read-locked CoreVideo surface reference.
unsafe impl Send for CapturedPixelBuffer {}

/// Shared per-stream sample sink between ScreenCaptureKit's dispatch queue and the recorder loop.
struct StreamSink {
    latest_video: Mutex<Option<CapturedPixelBuffer>>,
    stream_error: Mutex<Option<String>>,
    mixer: Arc<AudioMixer>,
    system_audio_gain: f32,
    microphone_gain: f32,
}

impl StreamSink {
    fn new(mixer: Arc<AudioMixer>, system_audio_gain: f32, microphone_gain: f32) -> Arc<Self> {
        Arc::new(Self {
            latest_video: Mutex::new(None),
            stream_error: Mutex::new(None),
            mixer,
            system_audio_gain,
            microphone_gain,
        })
    }

    fn take_latest_video(&self) -> Option<CapturedPixelBuffer> {
        self.latest_video.lock().unwrap().take()
    }

    fn clear_video(&self) {
        *self.latest_video.lock().unwrap() = None;
    }

    fn take_error(&self) -> Option<String> {
        self.stream_error.lock().unwrap().take()
    }
}

impl StreamCallbacks for StreamSink {
    fn on_sample(&self, sample_buffer: &CMSampleBuffer, output_type: isize) {
        match output_type {
            SC_STREAM_OUTPUT_TYPE_SCREEN => {
                // ScreenCaptureKit delivers idle/blank status frames without an image buffer.
                let Some(pixel_buf) = (unsafe { sample_buffer.image_buffer() }) else {
                    return;
                };
                if CVPixelBufferGetWidth(&pixel_buf) == 0 || CVPixelBufferGetHeight(&pixel_buf) == 0
                {
                    return;
                }
                let ts = RecordingClock::now_ns();
                *self.latest_video.lock().unwrap() = Some(CapturedPixelBuffer {
                    buffer: pixel_buf,
                    timestamp_ns: ts,
                });
            }
            SC_STREAM_OUTPUT_TYPE_AUDIO => {
                feed_audio_sample_buffer(
                    sample_buffer,
                    AudioMixer::SOURCE_SYSTEM,
                    self.system_audio_gain,
                    &self.mixer,
                );
            }
            SC_STREAM_OUTPUT_TYPE_MICROPHONE => {
                feed_audio_sample_buffer(
                    sample_buffer,
                    AudioMixer::SOURCE_MICROPHONE,
                    self.microphone_gain,
                    &self.mixer,
                );
            }
            _ => {}
        }
    }

    fn on_error(&self, message: String) {
        let mut guard = self.stream_error.lock().unwrap();
        if guard.is_none() {
            *guard = Some(message);
        }
    }
}

struct ActiveStream {
    crop: Option<DisplayRegionCrop>,
    stream: CaptureStream,
    sink: Arc<StreamSink>,
    last_frame: Option<CapturedPixelBuffer>,
}

impl ActiveStream {
    /// Where its part of the region goes in the output.
    fn destination(&self) -> (u32, u32) {
        self.crop.map_or((0, 0), |crop| (crop.dest_x, crop.dest_y))
    }

    /// Whether its frames are the whole output.
    fn fills(&self, output_width: u32, output_height: u32) -> bool {
        self.crop.is_none_or(|crop| crop.fills(output_width, output_height))
    }
}

/// Takes over the newest frame of each stream and tells whether every stream has one.
fn take_frames(streams: &mut [ActiveStream]) -> bool {
    for active in &mut *streams {
        if let Some(frame) = active.sink.take_latest_video() {
            active.last_frame = Some(frame);
        }
    }
    streams.iter().all(|active| active.last_frame.is_some())
}

struct PreparedSession {
    os_version: MacOsVersion,
    output_width: u32,
    output_height: u32,
    needs_bgra_cpu_path: bool,
    streams: Vec<ActiveStream>,
    mic_fallback: Option<AvCaptureMicSession>,
    camera: Option<MacCameraCapture>,
    mp4_writer: Option<AvAssetWriterEncoder>,
    gif_writer: Option<GifWriter>,
    mixer: Arc<AudioMixer>,
    current_region: Option<PixelRect>,
}

struct ControlState {
    resume_requested: bool,
    resume_region: Option<PixelRect>,
}

/// Native macOS screen recorder backend.
pub struct MacRecorder {
    options: RecordingOptions,
    callbacks: RecorderCallbacks,
    clock: Arc<RecordingClock>,
    recording: Arc<AtomicBool>,
    stop_requested: Arc<AtomicBool>,
    abort_requested: Arc<AtomicBool>,
    control: Arc<(Mutex<ControlState>, Condvar)>,
    prepared: Option<PreparedSession>,
    encoder_info: Option<VideoEncoderInfo>,
    camera_info: Option<CameraCaptureInfo>,
    started: bool,
    worker: Option<JoinHandle<Result<RecordingResult>>>,
}

impl MacRecorder {
    pub fn new(options: RecordingOptions, callbacks: RecorderCallbacks) -> Result<Self> {
        options.validate()?;
        Ok(Self {
            options,
            callbacks,
            clock: Arc::new(RecordingClock::new()),
            recording: Arc::new(AtomicBool::new(false)),
            stop_requested: Arc::new(AtomicBool::new(false)),
            abort_requested: Arc::new(AtomicBool::new(false)),
            control: Arc::new((
                Mutex::new(ControlState {
                    resume_requested: false,
                    resume_region: None,
                }),
                Condvar::new(),
            )),
            prepared: None,
            encoder_info: None,
            camera_info: None,
            started: false,
            worker: None,
        })
    }

    fn ensure_screen_recording_permission() -> Result<()> {
        if CGPreflightScreenCaptureAccess() {
            return Ok(());
        }
        let granted = CGRequestScreenCaptureAccess();
        if granted || CGPreflightScreenCaptureAccess() {
            return Ok(());
        }
        bail!(
            "Screen Recording permission is required on macOS. Grant access to ShareX in \
             System Settings -> Privacy & Security -> Screen & System Audio Recording, then \
             restart ShareX."
        );
    }

    fn build_streams_for_target(
        options: &RecordingOptions,
        os_version: MacOsVersion,
        mixer: &Arc<AudioMixer>,
        needs_bgra_cpu_path: bool,
        target: RecordingTarget,
    ) -> Result<(u32, u32, bool, Vec<ActiveStream>, bool)> {
        let shareable = ShareableContent::fetch_sync()?;
        let displays = shareable.displays();
        let excluded_ids = excluded_window_ids();
        let excluded_windows = shareable.matching_windows(&excluded_ids);

        match target {
            RecordingTarget::Window(win_id) => {
                let id = u32::try_from(win_id)
                    .map_err(|_| anyhow!("Window ID {win_id} exceeds macOS CGWindowID range."))?;
                let (sc_window, frame) = shareable.find_window(id).ok_or_else(|| {
                    anyhow!("Target window (CGWindowID {id}) was not found by ScreenCaptureKit.")
                })?;

                // Match backing pixel density of the display containing the window center.
                let cx = frame.origin.x + frame.size.width * 0.5;
                let cy = frame.origin.y + frame.size.height * 0.5;
                let scale = displays
                    .iter()
                    .find(|(_, d)| {
                        cx >= d.bounds_points.x
                            && cx < d.bounds_points.x + d.bounds_points.width
                            && cy >= d.bounds_points.y
                            && cy < d.bounds_points.y + d.bounds_points.height
                    })
                    .map(|(_, d)| d.scale_x())
                    .unwrap_or(1.0);

                let raw_w = (frame.size.width * scale).round().max(0.0) as u32;
                let raw_h = (frame.size.height * scale).round().max(0.0) as u32;
                let (output_width, output_height) =
                    normalize_output_dimensions(raw_w, raw_h, options.is_gif())?;

                let filter = make_window_content_filter(&sc_window)?;
                let plan = build_stream_config_plan(
                    options,
                    output_width,
                    output_height,
                    None,
                    needs_bgra_cpu_path,
                    true,
                    os_version,
                );
                let cfg =
                    make_stream_configuration(&plan, options.microphone_device_id.as_deref())?;
                let stream = open_stream(options, mixer, &filter, &cfg, &plan, None)?;

                Ok((
                    output_width,
                    output_height,
                    needs_bgra_cpu_path,
                    vec![stream],
                    plan.capture_microphone_via_sck,
                ))
            }
            RecordingTarget::Region(rect) => {
                let infos: Vec<MacDisplayInfo> = displays.iter().map(|(_, info)| *info).collect();
                let region_plan = plan_region_capture(rect, &infos, options.is_gif())?;
                let cpu_path = needs_bgra_cpu_path || !region_plan.is_one_whole_tile();

                let mut active = Vec::with_capacity(region_plan.crops.len());
                let mut mic_via_sck = false;

                for (idx, crop) in region_plan.crops.iter().enumerate() {
                    let (filter, cfg, plan) =
                        display_stream_settings(options, &displays, &excluded_windows, crop, cpu_path, idx == 0, os_version)?;
                    mic_via_sck |= plan.capture_microphone_via_sck;
                    active.push(open_stream(options, mixer, &filter, &cfg, &plan, Some(*crop))?);
                }

                Ok((
                    region_plan.output_width,
                    region_plan.output_height,
                    cpu_path,
                    active,
                    mic_via_sck,
                ))
            }
        }
    }
}

impl RecorderBackend for MacRecorder {
    fn prepare(&mut self) -> Result<()> {
        if self.prepared.is_some() || self.started {
            return Ok(());
        }

        let os_version = current_macos_version();
        if !os_version.supports_screencapturekit() {
            bail!(
                "Native macOS screen recording requires macOS 13.0 or later (detected {}.{}.{}).",
                os_version.major,
                os_version.minor,
                os_version.patch
            );
        }

        Self::ensure_screen_recording_permission()?;

        // ScreenCaptureKit waits on an unanswered or refused microphone permission until it times out (#1791),
        // so ask first and fail with a message that says what to change. Before macOS 15 the microphone goes
        // through `AvCaptureMicSession`, which asks itself and records on without it when refused.
        if self.options.capture_microphone
            && !self.options.is_gif()
            && os_version.supports_sck_microphone()
        {
            ensure_capture_access(CaptureMedia::Microphone)?;
        }

        // Initialize optional camera early (non-fatal if unavailable or permission denied).
        let camera = if self.options.capture_camera {
            match MacCameraCapture::new(&self.options) {
                Ok(cam) => {
                    self.camera_info = Some(cam.info());
                    Some(cam)
                }
                Err(err) => {
                    self.callbacks.emit_diagnostic(format!(
                        "Camera overlay disabled; screen and audio recording continue. {err}"
                    ));
                    None
                }
            }
        } else {
            None
        };

        let mixer = Arc::new(AudioMixer::new(Arc::clone(&self.clock)));
        let needs_bgra_for_camera = camera.is_some();

        let (output_width, output_height, needs_bgra_cpu_path, streams, mic_via_sck) =
            Self::build_streams_for_target(
                &self.options,
                os_version,
                &mixer,
                needs_bgra_for_camera,
                self.options.target,
            )?;

        // If microphone capture is enabled for MP4 and macOS < 15 (not handled by SCStream),
        // fall back to `AVCaptureSession` microphone capture.
        let mic_fallback = if !self.options.is_gif()
            && self.options.capture_microphone
            && !mic_via_sck
        {
            match AvCaptureMicSession::new(
                self.options.microphone_device_id.as_deref(),
                self.options.microphone_gain,
                Arc::clone(&mixer),
            ) {
                Ok(mic) => Some(mic),
                Err(err) => {
                    self.callbacks.emit_diagnostic(format!(
                        "Microphone capture unavailable; recording continues without microphone. {err}"
                    ));
                    None
                }
            }
        } else {
            None
        };

        let (mp4_writer, gif_writer, encoder_info) = if self.options.is_gif() {
            let gif = GifWriter::new(&self.options.output_path, output_width, output_height)?;
            (None, Some(gif), GifWriter::encoder_info())
        } else {
            let pixel_format = if needs_bgra_cpu_path {
                super::config::PIXEL_FORMAT_BGRA
            } else {
                super::config::PIXEL_FORMAT_420V
            };
            let writer =
                AvAssetWriterEncoder::new(&self.options, output_width, output_height, pixel_format)?;
            let info = writer.encoder_info();
            (Some(writer), None, info)
        };

        self.encoder_info = Some(encoder_info);
        let current_region = match self.options.target {
            RecordingTarget::Region(r) => Some(r),
            RecordingTarget::Window(_) => None,
        };

        self.prepared = Some(PreparedSession {
            os_version,
            output_width,
            output_height,
            needs_bgra_cpu_path,
            streams,
            mic_fallback,
            camera,
            mp4_writer,
            gif_writer,
            mixer,
            current_region,
        });
        Ok(())
    }

    fn start(&mut self) -> Result<()> {
        if self.prepared.is_none() && !self.started {
            self.prepare()?;
        }
        if self.started {
            bail!("A recorder instance can only be started once.");
        }
        let session = self
            .prepared
            .take()
            .ok_or_else(|| anyhow!("The recorder has not been prepared."))?;

        self.started = true;
        // From here on, also while the worker waits for the first frame; the worker clears it however it ends.
        self.recording.store(true, Ordering::Release);
        let options = self.options.clone();
        let callbacks = self.callbacks.clone();
        let clock = Arc::clone(&self.clock);
        let recording = Arc::clone(&self.recording);
        let stop_requested = Arc::clone(&self.stop_requested);
        let abort_requested = Arc::clone(&self.abort_requested);
        let control = Arc::clone(&self.control);
        let encoder_info = self
            .encoder_info
            .clone()
            .unwrap_or_else(GifWriter::encoder_info);

        let handle = thread::Builder::new()
            .name("sharex-macos-record".into())
            .spawn(move || {
                run_recording_loop(
                    session,
                    options,
                    callbacks,
                    clock,
                    recording,
                    stop_requested,
                    abort_requested,
                    control,
                    encoder_info,
                )
            })
            .context("spawning macOS recording worker thread")?;

        self.worker = Some(handle);
        Ok(())
    }

    fn pause(&mut self) -> Result<()> {
        if !self.started {
            return Ok(());
        }
        let (lock, cv) = &*self.control;
        let mut ctrl = lock.lock().unwrap();
        ctrl.resume_requested = false;
        ctrl.resume_region = None;
        self.clock.pause();
        cv.notify_all();
        Ok(())
    }

    fn resume(&mut self, moved_region: Option<PixelRect>) -> Result<()> {
        if let Some(region) = moved_region {
            self.options.validate_resume_region(region)?;
            self.options.target = RecordingTarget::Region(region);
        }
        if !self.clock.is_paused() {
            return Ok(());
        }
        let (lock, cv) = &*self.control;
        let mut ctrl = lock.lock().unwrap();
        ctrl.resume_region = moved_region;
        ctrl.resume_requested = true;
        cv.notify_all();
        Ok(())
    }

    fn request_stop(&self) {
        self.stop_requested.store(true, Ordering::Release);
        self.control.1.notify_all();
    }

    fn request_abort(&self) {
        crate::raise_abort(&self.abort_requested, &self.stop_requested);
        self.control.1.notify_all();
    }

    fn abort_handle(&self) -> Option<crate::AbortHandle> {
        let control = Arc::clone(&self.control);
        Some(crate::flag_abort_handle(&self.abort_requested, &self.stop_requested, move || control.1.notify_all()))
    }

    fn wait(&mut self) -> Result<RecordingResult> {
        if !self.started {
            if let Some(mut prep) = self.prepared.take() {
                if let Some(mut mp4) = prep.mp4_writer.take() {
                    mp4.cancel();
                }
                drop(prep.gif_writer.take());
                let _ = std::fs::remove_file(&self.options.output_path);
            }
            if self.abort_requested.load(Ordering::Acquire) {
                bail!("Recording aborted.");
            }
            bail!("Recording stopped before capture began.");
        }

        let handle = self
            .worker
            .take()
            .ok_or_else(|| anyhow!("Recorder wait() was already called."))?;
        let res = handle
            .join()
            .map_err(|_| anyhow!("macOS recording worker thread panicked."))?;
        self.recording.store(false, Ordering::Release);
        res
    }

    fn is_recording(&self) -> bool {
        self.recording.load(Ordering::Acquire)
    }

    fn is_paused(&self) -> bool {
        self.clock.is_paused()
    }

    fn elapsed(&self) -> Duration {
        self.clock.elapsed()
    }

    fn encoder(&self) -> Option<VideoEncoderInfo> {
        self.encoder_info.clone()
    }

    fn camera(&self) -> Option<CameraCaptureInfo> {
        self.camera_info.clone()
    }
}

impl Drop for MacRecorder {
    fn drop(&mut self) {
        self.request_stop();
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_recording_loop(
    mut session: PreparedSession,
    options: RecordingOptions,
    callbacks: RecorderCallbacks,
    clock: Arc<RecordingClock>,
    recording: Arc<AtomicBool>,
    stop_requested: Arc<AtomicBool>,
    abort_requested: Arc<AtomicBool>,
    control: Arc<(Mutex<ControlState>, Condvar)>,
    encoder_info: VideoEncoderInfo,
) -> Result<RecordingResult> {
    let run_res = (|| -> Result<RecordingResult> {
        if let Some(cam) = session.camera.as_mut() {
            cam.start();
        }
        if let Some(mic) = session.mic_fallback.as_mut() {
            mic.start();
        }
        for active in &mut session.streams {
            active.stream.start()?;
        }

        // Wait for a video frame from every display of the region before starting the media timeline, so the recording
        // doesn't begin with a black part.
        let wait_start = RecordingClock::now_ns();
        let mut first_arrived: Option<i64> = None;
        let first_ts = loop {
            if stop_requested.load(Ordering::Acquire) {
                bail!("Recording stopped before the first video frame.");
            }
            for active in &session.streams {
                if let Some(err) = active.sink.take_error() {
                    bail!("ScreenCaptureKit stream failed: {err}");
                }
            }
            let all_have_frames = take_frames(&mut session.streams);
            let newest = session.streams.iter().filter_map(|s| s.last_frame.as_ref().map(|f| f.timestamp_ns)).max();
            if let Some(newest) = newest {
                let first_arrived = *first_arrived.get_or_insert(newest);
                if all_have_frames || RecordingClock::now_ns() - first_arrived > OTHER_FRAMES_TIMEOUT_NS {
                    break newest;
                }
            }
            if RecordingClock::now_ns() - wait_start > FIRST_FRAME_TIMEOUT_NS {
                bail!(
                    "ScreenCaptureKit did not deliver a video frame within 10 seconds. \
                     The target window or display may be unavailable."
                );
            }
            thread::sleep(Duration::from_millis(5));
        };

        clock.start(first_ts);
        recording.store(true, Ordering::Release);

        let fps = options.frames_per_second.max(1) as i64;
        let fixed_duration_ns = crate::clock::duration_ns(options.duration);

        let mut next_frame: i64 = 0;
        let mut written_frames: u64 = 0;
        let mut dropped_frames: u64 = 0;
        let mut audio_pump = options.has_audio().then(|| PendingAudioPump::new(Arc::clone(&session.mixer)));
        let mut duration_ns: i64 = 0;
        let canvas_stride = (session.output_width as usize) * 4;
        let mut bgra_canvas = if session.needs_bgra_cpu_path || session.gif_writer.is_some() {
            vec![0u8; canvas_stride * (session.output_height as usize)]
        } else {
            Vec::new()
        };

        // An error here ends the loop only: what is recorded until then is kept.
        let recorded = (|| -> Result<()> {
            while !stop_requested.load(Ordering::Acquire) {
                // Check stream errors.
                for active in &session.streams {
                    if let Some(err) = active.sink.take_error() {
                        // Such as Stop sharing in the menu bar, or a window that closed.
                        bail!("ScreenCaptureKit stream stopped: {err}");
                    }
                }

                if clock.is_paused() {
                    // Drain incoming frames while paused so resume never emits stale pause frames.
                    take_frames(&mut session.streams);
                    drain_audio_until(session.mp4_writer.as_mut(), &mut audio_pump, clock.elapsed_ns())?;

                    let requested = {
                        let ctrl = control.0.lock().unwrap();
                        if ctrl.resume_requested {
                            Some(ctrl.resume_region)
                        } else {
                            None
                        }
                    };

                    if let Some(maybe_region) = requested {
                        if let Some(new_region) = maybe_region
                            && Some(new_region) != session.current_region
                        {
                            retarget_region_streams(&mut session, &options, new_region)?;
                            session.current_region = Some(new_region);
                            // The new place's frames, while the clock still stands.
                            let wait_start = RecordingClock::now_ns();
                            while !take_frames(&mut session.streams)
                                && !stop_requested.load(Ordering::Acquire)
                                && RecordingClock::now_ns() - wait_start < OTHER_FRAMES_TIMEOUT_NS
                            {
                                thread::sleep(Duration::from_millis(5));
                            }
                        }
                        let mut ctrl = control.0.lock().unwrap();
                        if ctrl.resume_requested {
                            clock.resume();
                            ctrl.resume_requested = false;
                            ctrl.resume_region = None;
                        }
                        continue;
                    }

                    let (lock, cv) = &*control;
                    let guard = lock.lock().unwrap();
                    let _ = cv.wait_timeout(guard, Duration::from_millis(20)).unwrap();
                    continue;
                }

                let elapsed_ns = clock.elapsed_ns();
                if fixed_duration_ns > 0 && elapsed_ns >= fixed_duration_ns {
                    break;
                }

                let frame_time_ns = next_frame * NS_PER_SECOND / fps;
                if elapsed_ns >= frame_time_ns {
                    let due_frame = elapsed_ns * fps / NS_PER_SECOND;
                    if written_frames > 0 && due_frame > next_frame {
                        dropped_frames += (due_frame - next_frame) as u64;
                        next_frame = due_frame;
                    }

                    take_frames(&mut session.streams);

                    let timestamp_ns = next_frame * NS_PER_SECOND / fps;
                    let end_ns = (next_frame + 1) * NS_PER_SECOND / fps;

                    let accepted = emit_video_frame(
                        &mut session,
                        &options,
                        &mut bgra_canvas,
                        canvas_stride,
                        timestamp_ns,
                    )?;
                    if accepted {
                        written_frames += 1;
                        duration_ns = end_ns;
                    } else {
                        dropped_frames += 1;
                    }
                    next_frame += 1;
                }

                drain_audio_until(session.mp4_writer.as_mut(), &mut audio_pump, (clock.elapsed_ns() - AUDIO_LAG_NS).max(0))?;

                let remaining_ns = (next_frame * NS_PER_SECOND / fps) - clock.elapsed_ns();
                if remaining_ns > 1_000_000 {
                    let wait = Duration::from_nanos(remaining_ns.min(15_000_000) as u64);
                    let (lock, cv) = &*control;
                    let guard = lock.lock().unwrap();
                    let _ = cv.wait_timeout(guard, wait).unwrap();
                } else {
                    thread::yield_now();
                }
            }
            Ok(())
        })();
        if let Err(err) = recorded {
            if written_frames == 0 {
                return Err(err);
            }
            log::warn!("the recording ended early: {err:#}");
            callbacks.emit_diagnostic(format!("Recording ended early: {err:#}"));
        }

        // Stop capture sources before finalizing audio and container output.
        for active in &mut session.streams {
            active.stream.stop();
        }
        if let Some(mic) = session.mic_fallback.as_mut() {
            mic.stop();
        }
        if let Some(cam) = session.camera.as_mut() {
            cam.stop();
        }
        clock.stop();
        recording.store(false, Ordering::Release);

        let final_elapsed = clock.elapsed_ns();
        let capped_elapsed = if fixed_duration_ns > 0 {
            final_elapsed.min(fixed_duration_ns)
        } else {
            final_elapsed
        };
        duration_ns = duration_ns.max(capped_elapsed);

        if abort_requested.load(Ordering::Acquire) {
            bail!("Recording aborted.");
        }

        if written_frames == 0 {
            bail!("No video frames were accepted by the encoder.");
        }

        if let Some(mp4) = session.mp4_writer.as_mut() {
            mp4.mark_video_finished();
        }
        flush_audio_until(session.mp4_writer.as_mut(), &mut audio_pump, duration_ns, FINAL_AUDIO_DRAIN_TIMEOUT)?;

        if let Some(mut mp4) = session.mp4_writer.take() {
            mp4.finish(duration_ns)?;
        }
        if let Some(gif) = session.gif_writer.take() {
            let cb = callbacks.clone();
            let abort_flag = Arc::clone(&abort_requested);
            gif.finish(
                duration_ns,
                move |pct| cb.emit_encoding_progress(pct),
                move || abort_flag.load(Ordering::Acquire),
            )?;
        }

        Ok(RecordingResult {
            output_path: options.output_path.clone(),
            duration: crate::clock::ns_duration(duration_ns),
            video_frames: written_frames,
            dropped_video_frames: dropped_frames,
            audio_discontinuities: session.mixer.discontinuities(),
            encoder: encoder_info,
        })
    })();

    if run_res.is_err() {
        recording.store(false, Ordering::Release);
        clock.stop();
        if let Some(mut mp4) = session.mp4_writer.take() {
            mp4.cancel();
        }
        drop(session.gif_writer.take());
        let _ = std::fs::remove_file(&options.output_path);
    }

    run_res
}

/// What the stream of one display's part of the region captures, and how. Only one stream of a recording is `with_audio`.
fn display_stream_settings(
    options: &RecordingOptions,
    displays: &[(SendObj, MacDisplayInfo)],
    excluded_windows: &[SendObj],
    crop: &DisplayRegionCrop,
    needs_bgra_cpu_path: bool,
    with_audio: bool,
    os_version: MacOsVersion,
) -> Result<(SendObj, SendObj, StreamConfigPlan)> {
    let (display, _) = displays
        .iter()
        .find(|(_, info)| info.display_id == crop.display_id)
        .ok_or_else(|| anyhow!("Display {} is no longer available.", crop.display_id))?;
    let filter = make_display_content_filter(display, excluded_windows)?;
    let plan = build_stream_config_plan(
        options,
        crop.capture_width,
        crop.capture_height,
        Some(crop.source_rect_points),
        needs_bgra_cpu_path,
        with_audio,
        os_version,
    );
    let config = make_stream_configuration(&plan, options.microphone_device_id.as_deref())?;
    Ok((filter, config, plan))
}

/// A stream with these settings, not started yet, whose sound goes to `mixer`.
fn open_stream(
    options: &RecordingOptions,
    mixer: &Arc<AudioMixer>,
    filter: &SendObj,
    config: &SendObj,
    plan: &StreamConfigPlan,
    crop: Option<DisplayRegionCrop>,
) -> Result<ActiveStream> {
    let sink = StreamSink::new(Arc::clone(mixer), options.system_audio_gain, options.microphone_gain);
    let stream = CaptureStream::new(
        filter,
        config,
        plan.captures_audio,
        plan.capture_microphone_via_sck,
        Arc::clone(&sink) as Arc<dyn StreamCallbacks>,
    )?;
    Ok(ActiveStream { crop, stream, sink, last_frame: None })
}

/// Retargets region capture during `resume(Some(new_region))`: uses in-place
/// `updateContentFilter` + `updateConfiguration` when staying on a single stream, or rebuilds
/// streams when moving across display boundaries.
fn retarget_region_streams(
    session: &mut PreparedSession,
    options: &RecordingOptions,
    new_region: PixelRect,
) -> Result<()> {
    let shareable = ShareableContent::fetch_sync()?;
    let displays = shareable.displays();
    let infos: Vec<MacDisplayInfo> = displays.iter().map(|(_, i)| *i).collect();
    let new_plan: RegionCapturePlan = plan_region_capture(new_region, &infos, options.is_gif())?;
    let excluded_ids = excluded_window_ids();
    let excluded_windows = shareable.matching_windows(&excluded_ids);

    // Fast path: single-display -> single-display retarget updates the live `SCStream` in place.
    if session.streams.len() == 1 && new_plan.crops.len() == 1 {
        let crop = new_plan.crops[0];
        let (filter, cfg, _) =
            display_stream_settings(options, &displays, &excluded_windows, &crop, session.needs_bgra_cpu_path, true, session.os_version)?;

        let active = &mut session.streams[0];
        active.stream.update_content_filter(&filter)?;
        active.stream.update_configuration(&cfg)?;
        active.crop = Some(crop);
        active.sink.clear_video();
        active.last_frame = None;
        return Ok(());
    }

    // Multi-display topology change: rebuild streams while keeping encoder/audio/camera alive.
    for active in &mut session.streams {
        active.stream.stop();
    }
    let mut updated = Vec::with_capacity(new_plan.crops.len());
    for (idx, crop) in new_plan.crops.iter().enumerate() {
        let (filter, cfg, plan) =
            display_stream_settings(options, &displays, &excluded_windows, crop, session.needs_bgra_cpu_path, idx == 0, session.os_version)?;
        let mut active = open_stream(options, &session.mixer, &filter, &cfg, &plan, Some(*crop))?;
        active.stream.start()?;
        updated.push(active);
    }
    session.streams = updated;
    Ok(())
}

fn emit_video_frame(
    session: &mut PreparedSession,
    options: &RecordingOptions,
    bgra_canvas: &mut [u8],
    canvas_stride: usize,
    timestamp_ns: i64,
) -> Result<bool> {
    // Fast zero-copy path: single-stream MP4 without camera overlay or multi-display stitching.
    if !session.needs_bgra_cpu_path
        && session.gif_writer.is_none()
        && let Some(mp4) = session.mp4_writer.as_mut()
    {
        if let [stream] = session.streams.as_slice()
            && stream.fills(session.output_width, session.output_height)
        {
            let Some(frame) = stream.last_frame.as_ref() else {
                return Ok(false);
            };
            return mp4.write_video_pixel_buffer(&frame.buffer, timestamp_ns);
        }

        // Region moved across multiple displays, or partly off them, while encoding in 420v (NV12): stitch planar tiles.
        let out_pb = mp4.allocate_pixel_buffer()?;
        let mut any_tile = false;
        {
            let mut out = PixelWriter::lock(&out_pb).context("Failed to lock destination NV12 CVPixelBuffer.")?;
            if let Some([(dst_y, dst_y_stride), (dst_uv, dst_uv_stride)]) = out.planes() {
                dst_y.fill(16);
                dst_uv.fill(128);
                for active in &session.streams {
                    let Some(tile) = active.last_frame.as_ref().and_then(|frame| PixelReader::lock(&frame.buffer)) else {
                        continue;
                    };
                    let Some([(src_y, src_y_stride), (src_uv, src_uv_stride)]) = tile.planes() else {
                        continue;
                    };
                    let (dest_x, dest_y) = active.destination();
                    blit_nv12_tile(
                        dst_y,
                        dst_uv,
                        session.output_width,
                        session.output_height,
                        dst_y_stride,
                        dst_uv_stride,
                        src_y,
                        src_uv,
                        tile.width(),
                        tile.height(),
                        src_y_stride,
                        src_uv_stride,
                        dest_x,
                        dest_y,
                    );
                    any_tile = true;
                }
            }
        }
        if !any_tile {
            return Ok(false);
        }
        return mp4.write_video_pixel_buffer(&out_pb, timestamp_ns);
    }

    // CPU BGRA composition path (GIF, camera PiP, or multi-display stitch).
    bgra_canvas.fill(0);
    let mut any_tile = false;
    for active in &session.streams {
        let Some(tile) = active.last_frame.as_ref().and_then(|frame| PixelReader::lock(&frame.buffer)) else {
            continue;
        };
        let (width, height) = (tile.width(), tile.height());
        let (dest_x, dest_y) = active.destination();
        if let Some((src, stride)) = tile.image()
            && !src.is_empty()
            && stride >= width as usize * 4
        {
            blit_bgra_tile(
                bgra_canvas,
                session.output_width,
                session.output_height,
                canvas_stride,
                src,
                width,
                height,
                stride,
                dest_x,
                dest_y,
            );
            any_tile = true;
        }
    }
    if !any_tile {
        return Ok(false);
    }

    // Composite webcam PiP overlay when active.
    if let Some(cam) = session.camera.as_ref()
        && let Some(cam_frame) = cam.latest_frame()
    {
        let rect = camera_overlay_rect(
            session.output_width,
            session.output_height,
            cam_frame.width,
            cam_frame.height,
            options.camera_position,
            options.camera_shape,
            options.camera_width_percent,
            options.camera_margin,
        );
        composite_camera_bgra(
            bgra_canvas,
            session.output_width,
            session.output_height,
            canvas_stride,
            &cam_frame.bgra,
            cam_frame.width,
            cam_frame.height,
            cam_frame.stride,
            rect,
            options.camera_shape,
        );
    }

    if let Some(gif) = session.gif_writer.as_ref() {
        return gif.try_write_bgra(bgra_canvas, canvas_stride, timestamp_ns);
    }

    if let Some(mp4) = session.mp4_writer.as_mut() {
        let out_pb = mp4.allocate_pixel_buffer()?;
        let row_bytes = session.output_width as usize * 4;
        let mut out = PixelWriter::lock(&out_pb).context("Failed to lock destination CVPixelBuffer for MP4 frame.")?;
        if let Some((dst, dst_stride)) = out.image()
            && dst_stride >= row_bytes
        {
            for (dst, src) in dst.chunks_exact_mut(dst_stride).zip(bgra_canvas.chunks_exact(canvas_stride)) {
                dst[..row_bytes].copy_from_slice(&src[..row_bytes]);
            }
        }
        drop(out);
        return mp4.write_video_pixel_buffer(&out_pb, timestamp_ns);
    }

    Ok(false)
}

fn drain_audio_until(
    writer: Option<&mut AvAssetWriterEncoder>,
    pump: &mut Option<PendingAudioPump>,
    until_ns: i64,
) -> Result<()> {
    let (Some(writer), Some(pump)) = (writer, pump) else {
        return Ok(());
    };
    pump.try_drain_until(until_ns, false, |pcm, at| writer.write_audio_pcm_i16(pcm, at))
}

fn flush_audio_until(
    writer: Option<&mut AvAssetWriterEncoder>,
    pump: &mut Option<PendingAudioPump>,
    until_ns: i64,
    timeout: Duration,
) -> Result<()> {
    let (Some(writer), Some(pump)) = (writer, pump) else {
        return Ok(());
    };
    let remaining = pump.flush_remaining_until(until_ns, timeout, |pcm, at| writer.write_audio_pcm_i16(pcm, at))?;
    if remaining > 0 {
        log::warn!("Timed out draining {remaining} pending audio chunk(s) at recording finish.");
    }
    Ok(())
}
