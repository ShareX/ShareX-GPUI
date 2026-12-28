//! Native Linux screen recorder backend (SR-03, #590).
//!
//! Selects the best runtime capture rung from `sharex_record::planned_backends()` (`Feature::Record` /
//! `SHAREX_BACKEND_RECORD`) across Wayland (`ExtImageCopyCapture`, `WlrScreencopy`, `PortalScreenCast`
//! with PipeWire) and X11 (`XShm` with `XGetImage` fallback and XFixes cursor), pairs it with PipeWire
//! audio capture into [`AudioMixer`], optional V4L2 camera PiP, and adaptive GIF or hardware-first
//! H.264/AAC MP4 encoding.

mod audio;
mod camera;
mod encoder;
mod pixel;
mod portal_tokens;
mod wayland_portal;
mod wayland_screencopy;
mod x11_xshm;

pub(crate) use audio::{
    default_microphone, default_system_audio_device, list_microphones, list_system_audio_devices,
};
pub(crate) use camera::list_cameras;
pub(crate) use encoder::{discover_render_devices, has_va_api_device};

use crate::sound::SoundStreams;
use crate::sys::linux::audio::{AudioCaptureStream, AudioRequest};
use crate::sys::linux::camera::V4l2CameraCapture;
use crate::sys::linux::encoder::LinuxEncoderSink;
use crate::camera_overlay::{camera_overlay_rect, composite_camera_bgra};
use crate::sys::linux::pixel::even_dimensions;
use crate::sys::linux::wayland_portal::PortalScreenCastCapturer;
use crate::sys::linux::wayland_screencopy::{
    DirectWaylandProtocol, WaylandScreencopyCapturer, probe_wayland_globals,
};
use crate::sys::linux::x11_xshm::X11XShmCapturer;
use crate::{
    AudioMixer, CameraCaptureInfo, PixelRect, RecorderBackend, RecorderCallbacks, RecordingClock, RecordingOptions, RecordingResult, RecordingTarget,
    VideoEncoderInfo,
};
use anyhow::{Context, Result, bail};
use sharex_session::{Backend, Feature, Overrides, Sandbox, SessionProfile, SessionType};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub(crate) fn create_native_recorder(
    options: RecordingOptions,
    callbacks: RecorderCallbacks,
) -> Result<Box<dyn RecorderBackend>> {
    Ok(Box::new(LinuxNativeRecorder::new(options, callbacks)))
}

impl SoundStreams for Vec<AudioCaptureStream> {}

/// Records the sound `options` ask for into `mixer`.
pub(crate) fn start_sound_streams(options: &RecordingOptions, mixer: Arc<AudioMixer>) -> Result<Box<dyn SoundStreams>> {
    let mut streams = Vec::new();
    for (wanted, source_index, device_id, gain) in [
        (options.capture_system_audio, AudioMixer::SOURCE_SYSTEM, &options.system_audio_device_id, options.system_audio_gain),
        (options.capture_microphone, AudioMixer::SOURCE_MICROPHONE, &options.microphone_device_id, options.microphone_gain),
    ] {
        if wanted {
            let request = AudioRequest { source_index, is_system_loopback: source_index == AudioMixer::SOURCE_SYSTEM, device_id: device_id.clone(), gain };
            streams.push(AudioCaptureStream::start(request, Arc::clone(&mixer))?);
        }
    }
    Ok(Box::new(streams))
}

/// Resolves the ordered native capture rungs to attempt for the current Linux session.
///
/// Honors explicit `SHAREX_BACKEND_RECORD` overrides verbatim. When no override is set and the
/// user already chose a desktop [`RecordingTarget::Region`] on an unsandboxed Wayland compositor
/// offering direct screencopy (`ext-image-copy-capture-v1` or `zwlr-screencopy-manager-v1`),
/// direct screencopy runs ahead of `PortalScreenCast` so ShareX does not pop up a redundant
/// portal monitor picker, falling back to `PortalScreenCast` if direct screencopy fails.
pub(crate) fn resolve_capture_ladder(
    profile: &SessionProfile,
    overrides: &Overrides,
    target: RecordingTarget,
) -> Vec<Backend> {
    let mut rungs = crate::planned_backends(profile, overrides);
    if !overrides.forced.contains_key(&Feature::Record)
        && profile.session_type == SessionType::Wayland
        && profile.sandbox == Sandbox::Native
        && matches!(target, RecordingTarget::Region(_))
    {
        rungs.sort_by_key(|rung| match rung {
            Backend::ExtImageCopyCapture => 0,
            Backend::WlrScreencopy => 1,
            _ => 2,
        });
    }
    rungs
}

enum ActiveCapturer {
    WaylandDirect(WaylandScreencopyCapturer),
    WaylandPortal(PortalScreenCastCapturer),
    X11(X11XShmCapturer),
}

impl ActiveCapturer {
    fn capture_frame(
        &mut self,
        region: PixelRect,
        dst_w: u32,
        dst_h: u32,
        dst_bgra: &mut [u8],
        timeout: Duration,
        stop_requested: &Arc<AtomicBool>,
    ) -> Result<bool> {
        match self {
            Self::WaylandDirect(c) => {
                c.capture_region(region, dst_w, dst_h, dst_bgra, timeout, stop_requested)?;
                Ok(true)
            }
            // The portal keeps handing out its last frame after sharing ends, which would record a still picture.
            Self::WaylandPortal(c) if c.is_disconnected() => bail!("The screen is no longer being shared."),
            Self::WaylandPortal(c) => c.capture_frame(region, dst_w, dst_h, dst_bgra, timeout),
            Self::X11(c) => {
                c.capture_frame(region, dst_w, dst_h, dst_bgra)?;
                Ok(true)
            }
        }
    }
}

/// Tells the thread that opens a PipeWire stream, once, whether it started.
#[derive(Clone)]
struct StreamReady(Arc<Mutex<Option<mpsc::Sender<Result<()>>>>>);

impl StreamReady {
    fn new(sender: mpsc::Sender<Result<()>>) -> Self {
        Self(Arc::new(Mutex::new(Some(sender))))
    }

    fn answer(&self, result: Result<()>) {
        if let Ok(mut sender) = self.0.lock()
            && let Some(sender) = sender.take()
        {
            let _ = sender.send(result);
        }
    }
}

struct PreparedPipeline {
    capturer: ActiveCapturer,
    sink: LinuxEncoderSink,
    out_w: u32,
    out_h: u32,
    audio_streams: Vec<AudioCaptureStream>,
    camera: Option<V4l2CameraCapture>,
    mixer: Option<Arc<AudioMixer>>,
}

struct WorkerOutcome {
    video_frames: u64,
    dropped_video_frames: u64,
    audio_discontinuities: u64,
    duration: Duration,
    encoder: VideoEncoderInfo,
}

struct LinuxNativeRecorder {
    options: RecordingOptions,
    callbacks: RecorderCallbacks,
    clock: Arc<RecordingClock>,
    active_region: Arc<Mutex<PixelRect>>,
    stop_requested: Arc<AtomicBool>,
    abort_requested: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    recording: Arc<AtomicBool>,
    prepared: bool,
    started: bool,
    finished: bool,
    encoder_info: Option<VideoEncoderInfo>,
    camera_info: Option<CameraCaptureInfo>,
    pipeline: Option<PreparedPipeline>,
    worker: Option<JoinHandle<Result<WorkerOutcome>>>,
}

impl LinuxNativeRecorder {
    fn new(options: RecordingOptions, callbacks: RecorderCallbacks) -> Self {
        let initial_region = match options.target {
            RecordingTarget::Region(r) => r,
            RecordingTarget::Window(_) => PixelRect::default(),
        };
        Self {
            options,
            callbacks,
            clock: Arc::new(RecordingClock::new()),
            active_region: Arc::new(Mutex::new(initial_region)),
            stop_requested: Arc::new(AtomicBool::new(false)),
            abort_requested: Arc::new(AtomicBool::new(false)),
            paused: Arc::new(AtomicBool::new(false)),
            recording: Arc::new(AtomicBool::new(false)),
            prepared: false,
            started: false,
            finished: false,
            encoder_info: None,
            camera_info: None,
            pipeline: None,
            worker: None,
        }
    }
}

/// Opens the first capture rung of this session that works, with the size its frames have.
fn open_capturer(options: &RecordingOptions) -> Result<(ActiveCapturer, u32, u32)> {
    let mut profile = SessionProfile::detect();
    if profile.session_type == SessionType::Wayland && profile.wayland_globals.is_none() {
        profile.wayland_globals = probe_wayland_globals();
    }
    let overrides = Overrides::from_process();
    let ladder = resolve_capture_ladder(&profile, &overrides, options.target);

    let mut errors = Vec::new();
    for backend in ladder {
        match backend {
            Backend::ExtImageCopyCapture => {
                if let Some(opened) = try_direct(
                    DirectWaylandProtocol::ExtImageCopyCapture,
                    "ext-image-copy-capture",
                    options,
                    &mut errors,
                ) {
                    return Ok(opened);
                }
            }
            Backend::WlrScreencopy => {
                if let Some(opened) =
                    try_direct(DirectWaylandProtocol::WlrScreencopy, "wlr-screencopy", options, &mut errors)
                {
                    return Ok(opened);
                }
            }
            Backend::PortalScreenCast => {
                match PortalScreenCastCapturer::open(
                    options.target,
                    options.include_cursor,
                    options.frames_per_second,
                ) {
                    Ok(cap) => {
                        let (w, h) = match options.target {
                            RecordingTarget::Region(r) => (r.width, r.height),
                            RecordingTarget::Window(_) => {
                                let (sw, sh) = cap.stream_dimensions();
                                if sw < 2 || sh < 2 {
                                    errors.push("portal-screencast: stream reported empty dimensions".into());
                                    continue;
                                }
                                (sw, sh)
                            }
                        };
                        return Ok((ActiveCapturer::WaylandPortal(cap), w, h));
                    }
                    Err(err) => errors.push(format!("portal-screencast: {err:#}")),
                }
            }
            Backend::XShm => {
                match X11XShmCapturer::open(options.target, options.include_cursor) {
                    Ok(cap) => match cap.target_dimensions() {
                        Ok((w, h)) if w >= 2 && h >= 2 => {
                            return Ok((ActiveCapturer::X11(cap), w, h));
                        }
                        Ok((w, h)) => {
                            errors.push(format!("xshm: target dimensions {w}x{h} too small"));
                        }
                        Err(err) => errors.push(format!("xshm: {err:#}")),
                    },
                    Err(err) => errors.push(format!("xshm: {err:#}")),
                }
            }
            other => {
                errors.push(format!("{}: unsupported native Linux record backend", other.name()));
            }
        }
    }

    let detail = if errors.is_empty() {
        "no native Linux capture backend matched the current session".to_string()
    } else {
        errors.join("; ")
    };
    bail!("Failed to open any native Linux capture backend ({detail}).")
}

/// A direct Wayland capture through `protocol` (named `label` in `errors`), with the region's size. Only a region
/// can be captured this way; a window needs the portal's stream.
fn try_direct(
    protocol: DirectWaylandProtocol,
    label: &str,
    options: &RecordingOptions,
    errors: &mut Vec<String>,
) -> Option<(ActiveCapturer, u32, u32)> {
    let RecordingTarget::Region(r) = options.target else {
        errors.push(format!("{label}: window target requires portal stream"));
        return None;
    };
    match WaylandScreencopyCapturer::open(protocol, options.include_cursor) {
        Ok(cap) => Some((ActiveCapturer::WaylandDirect(cap), r.width, r.height)),
        Err(err) => {
            errors.push(format!("{label}: {err:#}"));
            None
        }
    }
}

impl RecorderBackend for LinuxNativeRecorder {
    fn prepare(&mut self) -> Result<()> {
        if self.prepared {
            return Ok(());
        }
        self.options.validate()?;

        let (capturer, raw_w, raw_h) = open_capturer(&self.options)?;
        let (out_w, out_h) = if self.options.is_gif() {
            (raw_w, raw_h)
        } else {
            even_dimensions(raw_w, raw_h)
        };

        let mut mixer: Option<Arc<AudioMixer>> = None;
        let mut audio_streams = Vec::new();
        if self.options.has_audio() {
            let audio_mixer = Arc::new(AudioMixer::new(Arc::clone(&self.clock)));
            let mut open = |request: AudioRequest, name: &str| match AudioCaptureStream::start(request, Arc::clone(&audio_mixer)) {
                Ok(stream) => audio_streams.push(stream),
                Err(err) => self
                    .callbacks
                    .emit_diagnostic(format!("{name} capture unavailable ({err:#}); continuing without {}.", name.to_lowercase())),
            };
            if self.options.capture_system_audio {
                let request = AudioRequest {
                    source_index: AudioMixer::SOURCE_SYSTEM,
                    is_system_loopback: true,
                    device_id: self.options.system_audio_device_id.clone(),
                    gain: self.options.system_audio_gain,
                };
                open(request, "System audio");
            }
            if self.options.capture_microphone {
                let request = AudioRequest {
                    source_index: AudioMixer::SOURCE_MICROPHONE,
                    is_system_loopback: false,
                    device_id: self.options.microphone_device_id.clone(),
                    gain: self.options.microphone_gain,
                };
                open(request, "Microphone");
            }
            if !audio_streams.is_empty() {
                mixer = Some(audio_mixer);
            }
        }

        let camera = if self.options.capture_camera {
            match V4l2CameraCapture::start(
                self.options.camera_device_id.as_deref(),
                self.options.camera_resolution,
                self.options.camera_frames_per_second,
            ) {
                Ok(cam) => {
                    self.camera_info = Some(cam.info());
                    Some(cam)
                }
                Err(err) => {
                    self.callbacks.emit_diagnostic(format!(
                        "Camera overlay unavailable ({err}); continuing without camera."
                    ));
                    None
                }
            }
        } else {
            None
        };

        let sink = LinuxEncoderSink::open(
            &self.options,
            out_w,
            out_h,
            Arc::clone(&self.clock),
            mixer.clone(),
        )?;
        self.encoder_info = Some(sink.info());

        self.pipeline = Some(PreparedPipeline {
            capturer,
            sink,
            out_w,
            out_h,
            audio_streams,
            camera,
            mixer,
        });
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

        let mut pipeline = self
            .pipeline
            .take()
            .context("Prepared pipeline missing on start")?;

        let clock = Arc::clone(&self.clock);
        let active_region = Arc::clone(&self.active_region);
        let stop_requested = Arc::clone(&self.stop_requested);
        let abort_requested = Arc::clone(&self.abort_requested);
        let paused = Arc::clone(&self.paused);
        let recording = Arc::clone(&self.recording);
        let options = self.options.clone();
        let callbacks = self.callbacks.clone();

        clock.start(RecordingClock::now_ns());
        recording.store(true, Ordering::Release);
        self.started = true;

        let handle = thread::Builder::new()
            .name("sharex-linux-record".into())
            .spawn(move || -> Result<WorkerOutcome> {
                let fps = options.frames_per_second.max(1);
                let frame_interval = Duration::from_nanos(1_000_000_000 / (fps as u64));
                // Allocated lazily only for GIF or padded (odd-width) MP4 planes.
                let mut scratch_bgra = Vec::new();
                let mut video_frames: u64 = 0;
                let mut dropped_video_frames: u64 = 0;
                let fixed_duration_ns = crate::clock::duration_ns(options.duration);
                let mut last_frame_ns: i64 = 0;
                let mut next_tick = Instant::now();
                let mut loop_error: Option<anyhow::Error> = None;

                while !stop_requested.load(Ordering::Acquire)
                    && !abort_requested.load(Ordering::Acquire)
                {
                    if fixed_duration_ns > 0 && clock.elapsed_ns() >= fixed_duration_ns {
                        break;
                    }
                    if paused.load(Ordering::Acquire) {
                        thread::sleep(Duration::from_millis(10));
                        next_tick = Instant::now();
                        continue;
                    }

                    let now = Instant::now();
                    if now < next_tick {
                        let wait = (next_tick - now).min(Duration::from_millis(10));
                        thread::sleep(wait);
                        continue;
                    }
                    // From tick to tick, so what a tick was late is not added up; a longer delay is not made up for.
                    next_tick += frame_interval;
                    if next_tick + frame_interval < now {
                        next_tick = now;
                    }

                    let region = *active_region.lock().unwrap();
                    let rel_ns = clock.elapsed_ns();
                    let capturer = &mut pipeline.capturer;
                    let camera = &pipeline.camera;
                    let out_w = pipeline.out_w;
                    let out_h = pipeline.out_h;
                    let cam_pos = options.camera_position;
                    let cam_shape = options.camera_shape;
                    let cam_pct = options.camera_width_percent;
                    let cam_margin = options.camera_margin;
                    let mut past_duration = false;
                    let outcome = pipeline.sink.write_capture_with(
                        out_w,
                        out_h,
                        rel_ns,
                        &mut scratch_bgra,
                        |dst| {
                            let ok = capturer.capture_frame(
                                region,
                                out_w,
                                out_h,
                                dst,
                                frame_interval,
                                &stop_requested,
                            )?;
                            if !ok {
                                return Ok(false);
                            }
                            if stop_requested.load(Ordering::Acquire)
                                || abort_requested.load(Ordering::Acquire)
                                || paused.load(Ordering::Acquire)
                            {
                                return Ok(false);
                            }
                            let captured_ns = clock.elapsed_ns();
                            // Capturing it can take until after the end.
                            if video_frames > 0 && fixed_duration_ns > 0 && captured_ns >= fixed_duration_ns {
                                past_duration = true;
                                return Ok(false);
                            }
                            if let Some(cam) = camera
                                && let Some(cam_frame) = cam.latest_frame()
                            {
                                let rect = camera_overlay_rect(
                                    out_w,
                                    out_h,
                                    cam_frame.width,
                                    cam_frame.height,
                                    cam_pos,
                                    cam_shape,
                                    cam_pct,
                                    cam_margin,
                                );
                                composite_camera_bgra(
                                    dst,
                                    out_w,
                                    out_h,
                                    out_w as usize * 4,
                                    &cam_frame.bgra,
                                    cam_frame.width,
                                    cam_frame.height,
                                    cam_frame.width as usize * 4,
                                    rect,
                                    cam_shape,
                                );
                            }
                            Ok(true)
                        },
                    );
                    match outcome {
                        Ok(Some(true)) => {
                            video_frames += 1;
                            last_frame_ns = rel_ns;
                        }
                        Ok(Some(false)) if past_duration => break,
                        Ok(Some(false)) => dropped_video_frames += 1,
                        Ok(None) => {
                            if stop_requested.load(Ordering::Acquire)
                                || abort_requested.load(Ordering::Acquire)
                            {
                                break;
                            }
                        }
                        Err(err) => {
                            if stop_requested.load(Ordering::Acquire)
                                || abort_requested.load(Ordering::Acquire)
                            {
                                break;
                            }
                            // Such as the desktop's own Stop sharing, or a window that closed.
                            loop_error = Some(err);
                            break;
                        }
                    }
                }

                clock.stop();
                recording.store(false, Ordering::Release);
                paused.store(false, Ordering::Release);

                for stream in &mut pipeline.audio_streams {
                    stream.stop();
                }
                drop(pipeline.camera.take());

                let mut final_duration_ns = clock.elapsed_ns().max(0);
                if fixed_duration_ns > 0 {
                    // The loop sees the end of the time a little late.
                    final_duration_ns = final_duration_ns.min(fixed_duration_ns).max(last_frame_ns + 1);
                }
                let final_duration = Duration::from_nanos(final_duration_ns as u64);
                let encoder = pipeline.sink.info();
                let audio_discontinuities = pipeline
                    .mixer
                    .as_ref()
                    .map_or(0, |m| m.discontinuities());

                // What is recorded until an error is kept.
                if video_frames > 0
                    && let Some(err) = loop_error.take()
                {
                    log::warn!("the recording ended early: {err:#}");
                    callbacks.emit_diagnostic(format!("Recording ended early: {err:#}"));
                }
                // Such as a stop before the first picture, or a stream that never gave one: a file without any is no recording.
                if video_frames == 0 && loop_error.is_none() && !abort_requested.load(Ordering::Acquire) {
                    loop_error = Some(anyhow::anyhow!("No video frames were accepted by the encoder."));
                }
                if let Some(err) = loop_error {
                    abort_requested.store(true, Ordering::Release);
                    let _ = pipeline.sink.finish(final_duration_ns, &callbacks, &abort_requested);
                    return Err(err);
                }

                pipeline
                    .sink
                    .finish(final_duration_ns, &callbacks, &abort_requested)?;

                Ok(WorkerOutcome {
                    video_frames,
                    dropped_video_frames,
                    audio_discontinuities,
                    duration: final_duration,
                    encoder,
                })
            })
            .context("spawning Linux screen recorder thread")?;

        self.worker = Some(handle);
        Ok(())
    }

    fn pause(&mut self) -> Result<()> {
        if !self.started || self.finished {
            return Ok(());
        }
        if !self.paused.swap(true, Ordering::AcqRel) {
            self.clock.pause();
        }
        Ok(())
    }

    fn resume(&mut self, moved_region: Option<PixelRect>) -> Result<()> {
        if let Some(region) = moved_region {
            self.options.validate_resume_region(region)?;
            self.options.target = RecordingTarget::Region(region);
            *self.active_region.lock().unwrap() = region;
        }
        if !self.finished && self.paused.swap(false, Ordering::AcqRel) {
            self.clock.resume();
        }
        Ok(())
    }

    fn request_stop(&self) {
        self.stop_requested.store(true, Ordering::Release);
    }

    fn request_abort(&self) {
        crate::raise_abort(&self.abort_requested, &self.stop_requested);
    }

    fn abort_handle(&self) -> Option<crate::AbortHandle> {
        Some(crate::flag_abort_handle(&self.abort_requested, &self.stop_requested, || {}))
    }

    fn wait(&mut self) -> Result<RecordingResult> {
        if !self.prepared {
            bail!("The recorder has not been prepared.");
        }
        self.finished = true;

        if !self.started {
            self.pipeline.take();
            if self.abort_requested.load(Ordering::Acquire) {
                bail!("Recording aborted.");
            }
            bail!("Recording stopped before capture began.");
        }

        let handle = self
            .worker
            .take()
            .context("Recorder wait() was already called.")?;
        let outcome = handle
            .join()
            .map_err(|_| anyhow::anyhow!("Linux recording worker thread panicked."))??;

        Ok(RecordingResult {
            output_path: self.options.output_path.clone(),
            duration: outcome.duration,
            video_frames: outcome.video_frames,
            dropped_video_frames: outcome.dropped_video_frames,
            audio_discontinuities: outcome.audio_discontinuities,
            encoder: outcome.encoder,
        })
    }

    fn is_recording(&self) -> bool {
        self.recording.load(Ordering::Acquire)
    }

    fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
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

impl Drop for LinuxNativeRecorder {
    fn drop(&mut self) {
        if !self.finished {
            crate::raise_abort(&self.abort_requested, &self.stop_requested);
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        self.pipeline.take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_session::{Compositor, Distro, Os};
    use std::collections::BTreeMap;

    fn wayland_profile(compositor: Compositor, sandbox: Sandbox, globals: Vec<&str>) -> SessionProfile {
        SessionProfile {
            os: Os::Linux,
            session_type: SessionType::Wayland,
            compositor,
            desktop: String::new(),
            sandbox,
            distro: Distro::default(),
            wayland_globals: Some(globals.into_iter().map(String::from).collect()),
        }
    }

    #[test]
    fn resolve_capture_ladder_prefers_direct_screencopy_for_unsandboxed_wayland_region() {
        let profile = wayland_profile(
            Compositor::Hyprland,
            Sandbox::Native,
            vec!["ext_image_copy_capture_manager_v1", "zwlr_screencopy_manager_v1"],
        );
        let region = RecordingTarget::Region(PixelRect::new(0, 0, 640, 480));
        let rungs = resolve_capture_ladder(&profile, &Overrides::default(), region);
        assert_eq!(
            rungs,
            vec![
                Backend::ExtImageCopyCapture,
                Backend::WlrScreencopy,
                Backend::PortalScreenCast,
            ]
        );

        // Window capture still leads with PortalScreenCast.
        let win_rungs = resolve_capture_ladder(&profile, &Overrides::default(), RecordingTarget::Window(1));
        assert_eq!(win_rungs[0], Backend::PortalScreenCast);

        // Flatpak sandbox keeps PortalScreenCast first.
        let flatpak = wayland_profile(
            Compositor::Hyprland,
            Sandbox::Flatpak,
            vec!["zwlr_screencopy_manager_v1"],
        );
        let fp_rungs = resolve_capture_ladder(&flatpak, &Overrides::default(), region);
        assert_eq!(fp_rungs[0], Backend::PortalScreenCast);

        // Explicit SHAREX_BACKEND_RECORD override wins unconditionally.
        let mut forced = BTreeMap::new();
        forced.insert(Feature::Record, "portal-screencast".to_string());
        let ov = Overrides {
            forced,
            warm_screencast: false,
        };
        assert_eq!(
            resolve_capture_ladder(&profile, &ov, region),
            vec![Backend::PortalScreenCast]
        );
    }

    #[test]
    fn resolve_capture_ladder_uses_portal_on_gnome_and_xshm_on_x11() {
        let gnome = wayland_profile(Compositor::Gnome, Sandbox::Native, vec!["wl_shm"]);
        let region = RecordingTarget::Region(PixelRect::new(0, 0, 640, 480));
        assert_eq!(
            resolve_capture_ladder(&gnome, &Overrides::default(), region),
            vec![Backend::PortalScreenCast]
        );

        let x11 = SessionProfile {
            os: Os::Linux,
            session_type: SessionType::X11,
            compositor: Compositor::I3,
            desktop: "i3".into(),
            sandbox: Sandbox::Native,
            distro: Distro::default(),
            wayland_globals: None,
        };
        assert_eq!(
            resolve_capture_ladder(&x11, &Overrides::default(), region),
            vec![Backend::XShm]
        );
    }

    #[test]
    #[ignore = "Live Hyprland/Wayland integration test — run with --ignored"]
    fn live_hyprland_gif_and_mp4_recording_end_to_end() {
        let dir = sharex_test_support::temp_dir("linux-live");

        // 1. Live GIF capture with pause + resume(Some(moved_region))
        let gif_path = dir.join("live.gif");
        let progress = Arc::new(Mutex::new(Vec::<u8>::new()));
        let progress_cb = Arc::clone(&progress);
        let gif_opts = RecordingOptions {
            output_path: gif_path.clone(),
            target: RecordingTarget::Region(PixelRect::new(40, 40, 320, 240)),
            frames_per_second: 15,
            include_cursor: true,
            capture_system_audio: false,
            capture_microphone: false,
            duration: Duration::ZERO,
            ..RecordingOptions::default()
        };
        let callbacks = RecorderCallbacks {
            on_diagnostic: None,
            on_encoding_progress: Some(Arc::new(move |pct| {
                progress_cb.lock().unwrap().push(pct);
            })),
        };
        let mut gif_rec = create_native_recorder(gif_opts, callbacks).unwrap();
        gif_rec.prepare().unwrap();
        gif_rec.start().unwrap();
        thread::sleep(Duration::from_millis(350));
        gif_rec.pause().unwrap();
        assert!(gif_rec.is_paused());
        thread::sleep(Duration::from_millis(120));
        gif_rec.resume(Some(PixelRect::new(120, 120, 320, 240))).unwrap();
        assert!(!gif_rec.is_paused());
        thread::sleep(Duration::from_millis(350));
        gif_rec.request_stop();
        let gif_res = gif_rec.wait().unwrap();
        let gif_bytes = std::fs::read(&gif_path).unwrap();
        assert!(gif_bytes.starts_with(b"GIF89a"), "output must be valid GIF89a");
        assert!(gif_res.video_frames >= 2, "captured {} frames", gif_res.video_frames);
        assert_eq!(progress.lock().unwrap().last(), Some(&100));

        // 2. Live MP4 capture (hardware-first with software fallback) + even-dimension rounding (321x241 -> 320x240)
        let mp4_path = dir.join("live.mp4");
        let mp4_opts = RecordingOptions {
            output_path: mp4_path.clone(),
            target: RecordingTarget::Region(PixelRect::new(40, 40, 321, 241)),
            frames_per_second: 30,
            include_cursor: false,
            capture_system_audio: true,
            capture_microphone: false,
            duration: Duration::from_millis(800),
            ..RecordingOptions::default()
        };
        let mut mp4_rec = create_native_recorder(mp4_opts, RecorderCallbacks::default()).unwrap();
        mp4_rec.prepare().unwrap();
        mp4_rec.start().unwrap();
        let mp4_res = mp4_rec.wait().unwrap();
        let mp4_bytes = std::fs::read(&mp4_path).unwrap();
        assert!(mp4_bytes.len() > 1000, "MP4 too small: {} bytes", mp4_bytes.len());
        assert_eq!(&mp4_bytes[4..8], b"ftyp", "output must start with ISO BMFF ftyp box");
        assert!(mp4_res.video_frames >= 3, "captured {} mp4 frames", mp4_res.video_frames);

        // 3. Live abort test leaves no output or temp files behind.
        let abort_dir = dir.join("abort");
        std::fs::create_dir_all(&abort_dir).unwrap();
        let abort_path = abort_dir.join("aborted.gif");
        let abort_opts = RecordingOptions {
            output_path: abort_path.clone(),
            target: RecordingTarget::Region(PixelRect::new(0, 0, 160, 120)),
            frames_per_second: 15,
            capture_system_audio: false,
            capture_microphone: false,
            ..RecordingOptions::default()
        };
        let mut abort_rec = create_native_recorder(abort_opts, RecorderCallbacks::default()).unwrap();
        abort_rec.prepare().unwrap();
        abort_rec.start().unwrap();
        thread::sleep(Duration::from_millis(200));
        abort_rec.request_abort();
        assert!(abort_rec.wait().is_err());
        assert!(!abort_path.exists());
        assert_eq!(std::fs::read_dir(&abort_dir).unwrap().count(), 0);

        // 4. Device enumeration sanity check on this Linux host.
        let sinks = list_system_audio_devices().unwrap();
        let mics = list_microphones().unwrap();
        let cams = list_cameras().unwrap();
        eprintln!(
            "Live Linux summary: gif={} frames ({} bytes), mp4={} frames ({} bytes, encoder={}), sinks={}, mics={}, cams={}",
            gif_res.video_frames,
            std::fs::metadata(&gif_path).unwrap().len(),
            mp4_res.video_frames,
            std::fs::metadata(&mp4_path).unwrap().len(),
            mp4_res.encoder.name,
            sinks.len(),
            mics.len(),
            cams.len(),
        );
    }
}
