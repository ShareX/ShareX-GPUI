//! Native Windows [`RecorderBackend`] implementation orchestrating WGC, D3D11, WASAPI, camera PiP,
//! Media Foundation MP4, and shared adaptive GIF encoding.

use super::audio::WasapiCapture;
use super::camera::{CameraCapture, CameraOverlay};
use super::capture::{GraphicsCapture, get_capture_targets};
use super::devices::{ComGuard, MfGuard, SteadyTimers};
use super::encoder::{MediaFoundationWriter, RecordingWriter, VideoTexturePool, open_writer};
use super::graphics::{GpuVideoProcessor, GraphicsDevice};
use super::layout::ns_to_hns;
use crate::audio_mixer::AudioPump;
use crate::{
    AudioMixer, CameraCaptureInfo, PixelRect, RecorderBackend, RecorderCallbacks,
    RecordingClock, RecordingOptions, RecordingResult, RecordingTarget, VideoEncoderInfo,
};
use anyhow::{Context, Result, anyhow, bail};
use std::fs::OpenOptions;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateEventW, CreateWaitableTimerExW, SetEvent,
    SetWaitableTimerEx, TIMER_ALL_ACCESS, WaitForMultipleObjects, WaitForSingleObject,
};

const NS_PER_SECOND: i64 = 1_000_000_000;
const NS_PER_MS: i64 = 1_000_000;
const FIRST_FRAME_TIMEOUT_NS: i64 = 10 * NS_PER_SECOND;
const CAMERA_STALL_TIMEOUT_NS: i64 = 10 * NS_PER_SECOND;

/// The timeline time of frame `frame` at `fps` frames per second, in nanoseconds.
fn frame_ns(frame: i64, fps: u32) -> i64 {
    (frame as i128 * NS_PER_SECOND as i128 / fps as i128) as i64
}

/// An event handle, closed when it goes.
pub(super) struct WinEvent(HANDLE);
unsafe impl Send for WinEvent {}
unsafe impl Sync for WinEvent {}

impl WinEvent {
    pub(super) fn new(manual_reset: bool) -> Result<Self> {
        let h = unsafe { CreateEventW(None, manual_reset, false, None) }
            .context("CreateEventW failed")?;
        Ok(Self(h))
    }

    pub(super) fn set(&self) {
        let _ = unsafe { SetEvent(self.0) };
    }

    fn is_signaled(&self) -> bool {
        unsafe { WaitForSingleObject(self.0, 0) == WAIT_OBJECT_0 }
    }

    fn wait_ms(&self, ms: u32) -> bool {
        unsafe { WaitForSingleObject(self.0, ms) == WAIT_OBJECT_0 }
    }

    pub(super) fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for WinEvent {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

struct FrameTimer(HANDLE);

impl FrameTimer {
    fn new() -> Result<Self> {
        let h = unsafe {
            CreateWaitableTimerExW(
                None,
                None,
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
        }
        .or_else(|_| unsafe { CreateWaitableTimerExW(None, None, 0, TIMER_ALL_ACCESS.0) })
        .context("CreateWaitableTimerExW failed")?;
        Ok(Self(h))
    }

    fn arm_ns(&self, delay_ns: i64) {
        let clamped_hns = (delay_ns / 100).max(1_000); // >= 100 us
        let due_time = -clamped_hns;
        let _ = unsafe { SetWaitableTimerEx(self.0, &due_time, 0, None, None, None, 0) };
    }

    fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for FrameTimer {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

struct ResumeControl {
    resume_requested: bool,
    resume_region: Option<PixelRect>,
}

struct SharedState {
    clock: Arc<RecordingClock>,
    stop: WinEvent,
    begin: WinEvent,
    changed: WinEvent,
    recording: AtomicBool,
    aborted: AtomicBool,
    control: Mutex<ResumeControl>,
    encoder: Mutex<Option<VideoEncoderInfo>>,
    camera: Mutex<Option<CameraCaptureInfo>>,
}

/// Native Windows screen recorder (`Windows.Graphics.Capture` + D3D11 + WASAPI + MF).
pub(crate) struct WindowsRecorder {
    options: RecordingOptions,
    callbacks: RecorderCallbacks,
    shared: Arc<SharedState>,
    worker: Option<JoinHandle<()>>,
    prepared_rx: Option<mpsc::Receiver<Result<()>>>,
    started_rx: Option<mpsc::Receiver<Result<()>>>,
    completed_rx: Option<mpsc::Receiver<Result<RecordingResult>>>,
    prepared: bool,
    started: bool,
    finished: bool,
}

impl WindowsRecorder {
    pub(crate) fn new(options: RecordingOptions, callbacks: RecorderCallbacks) -> Result<Self> {
        options.validate()?;
        let shared = Arc::new(SharedState {
            clock: Arc::new(RecordingClock::new()),
            stop: WinEvent::new(true)?,
            begin: WinEvent::new(true)?,
            changed: WinEvent::new(false)?,
            recording: AtomicBool::new(false),
            aborted: AtomicBool::new(false),
            control: Mutex::new(ResumeControl {
                resume_requested: false,
                resume_region: None,
            }),
            encoder: Mutex::new(None),
            camera: Mutex::new(None),
        });
        Ok(Self {
            options,
            callbacks,
            shared,
            worker: None,
            prepared_rx: None,
            started_rx: None,
            completed_rx: None,
            prepared: false,
            started: false,
            finished: false,
        })
    }
}

impl RecorderBackend for WindowsRecorder {
    fn prepare(&mut self) -> Result<()> {
        if self.prepared {
            return Ok(());
        }
        let (prep_tx, prep_rx) = mpsc::sync_channel::<Result<()>>(1);
        let (start_tx, start_rx) = mpsc::sync_channel::<Result<()>>(1);
        let (done_tx, done_rx) = mpsc::sync_channel::<Result<RecordingResult>>(1);

        let opts = self.options.clone();
        let cbs = self.callbacks.clone();
        let shared = Arc::clone(&self.shared);

        let handle = thread::Builder::new()
            .name("sharex-native-recording".into())
            .spawn(move || {
                run_worker(opts, cbs, shared, prep_tx, start_tx, done_tx);
            })
            .context("spawning Windows recording worker thread")?;

        self.worker = Some(handle);
        self.prepared_rx = Some(prep_rx);
        self.started_rx = Some(start_rx);
        self.completed_rx = Some(done_rx);

        let res = self
            .prepared_rx
            .take()
            .unwrap()
            .recv()
            .unwrap_or_else(|_| Err(anyhow!("Recording worker exited during prepare.")));
        match res {
            Ok(()) => {
                self.prepared = true;
                Ok(())
            }
            Err(err) => {
                self.finished = true;
                if let Some(h) = self.worker.take() {
                    let _ = h.join();
                }
                Err(err)
            }
        }
    }

    fn start(&mut self) -> Result<()> {
        if !self.prepared {
            self.prepare()?;
        }
        if self.started {
            bail!("A recorder instance can only be started once.");
        }
        self.started = true;
        self.shared.begin.set();

        let res = self
            .started_rx
            .take()
            .unwrap()
            .recv()
            .unwrap_or_else(|_| Err(anyhow!("Recording worker exited before start completed.")));
        if res.is_err() {
            self.finished = true;
        }
        res
    }

    fn pause(&mut self) -> Result<()> {
        if !self.started || self.finished {
            return Ok(());
        }
        let mut ctrl = self.shared.control.lock().unwrap();
        ctrl.resume_requested = false;
        ctrl.resume_region = None;
        self.shared.clock.pause();
        self.shared.changed.set();
        Ok(())
    }

    fn resume(&mut self, moved_region: Option<PixelRect>) -> Result<()> {
        if let Some(region) = moved_region {
            self.options.validate_resume_region(region)?;
            self.options.target = RecordingTarget::Region(region);
        }
        if !self.shared.clock.is_paused() || self.finished {
            return Ok(());
        }
        let mut ctrl = self.shared.control.lock().unwrap();
        ctrl.resume_region = moved_region;
        ctrl.resume_requested = true;
        self.shared.changed.set();
        Ok(())
    }

    fn request_stop(&self) {
        self.shared.stop.set();
    }

    fn request_abort(&self) {
        self.shared.aborted.store(true, Ordering::Release);
        self.shared.stop.set();
    }

    fn abort_handle(&self) -> Option<crate::AbortHandle> {
        let shared = Arc::clone(&self.shared);
        Some(crate::AbortHandle::new(move || {
            shared.aborted.store(true, Ordering::Release);
            shared.stop.set();
        }))
    }

    fn wait(&mut self) -> Result<RecordingResult> {
        if !self.prepared {
            bail!("The recorder has not been prepared.");
        }
        if !self.started {
            self.shared.stop.set();
        }
        let rx = self
            .completed_rx
            .take()
            .context("Recording has already finished.")?;
        let res = rx
            .recv()
            .unwrap_or_else(|_| Err(anyhow!("Recording worker exited unexpectedly.")));
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        self.finished = true;
        res
    }

    fn is_recording(&self) -> bool {
        self.shared.recording.load(Ordering::Acquire)
    }

    fn is_paused(&self) -> bool {
        self.shared.clock.is_paused()
    }

    fn elapsed(&self) -> Duration {
        self.shared.clock.elapsed()
    }

    fn encoder(&self) -> Option<VideoEncoderInfo> {
        self.shared.encoder.lock().unwrap().clone()
    }

    fn camera(&self) -> Option<CameraCaptureInfo> {
        self.shared.camera.lock().unwrap().clone()
    }
}

impl Drop for WindowsRecorder {
    fn drop(&mut self) {
        self.shared.stop.set();
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

fn run_worker(
    options: RecordingOptions,
    callbacks: RecorderCallbacks,
    shared: Arc<SharedState>,
    prep_tx: mpsc::SyncSender<Result<()>>,
    start_tx: mpsc::SyncSender<Result<()>>,
    done_tx: mpsc::SyncSender<Result<RecordingResult>>,
) {
    let mut prep_tx = Some(prep_tx);
    let mut start_tx = Some(start_tx);
    let mut owns_output = false;

    let result = (|| -> Result<RecordingResult> {
        let _com = ComGuard::init_mta(false)?;
        let _timers = SteadyTimers::keep();
        let _mf = if !options.is_gif() || options.capture_camera {
            Some(MfGuard::startup()?)
        } else {
            None
        };

        let (targets, width, height) = get_capture_targets(&options)?;
        crate::create_parent_dir(&options.output_path)?;
        // Atomically reserve the output file so we never overwrite or delete a pre-existing user file.
        OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&options.output_path)
            .with_context(|| format!("creating output file {}", options.output_path.display()))?;
        owns_output = true;

        let graphics = GraphicsDevice::new(targets[0].monitor)?;

        let mixer = Arc::new(AudioMixer::new(Arc::clone(&shared.clock)));
        // Media Foundation gets its pictures on the graphics card. FFmpeg's get them from main memory, as a GIF does.
        let (mut writer, mut bridge) = match open_writer(&graphics, &options, width, height, &shared.clock, &mixer)? {
            RecordingWriter::MediaFoundation(writer) => (Some(writer), None),
            RecordingWriter::Bridge(bridge) => (None, Some(bridge)),
        };
        if let Some(note) = writer.as_ref().and_then(|w| w.adjustment_note.as_ref()) {
            callbacks.emit_diagnostic(note.clone());
        }
        let on_adapter = writer.is_some();

        let fps = writer
            .as_ref()
            .map(|w| w.frames_per_second)
            .unwrap_or(options.frames_per_second);
        let out_w = writer.as_ref().map(|w| w.width).unwrap_or(width);
        let out_h = writer.as_ref().map(|w| w.height).unwrap_or(height);

        let mut processor =
            GpuVideoProcessor::new(&graphics, width, height, fps, on_adapter, out_w, out_h)?;

        let encoder_info = writer
            .as_ref()
            .map(|w| w.encoder.clone())
            .or_else(|| bridge.as_ref().map(|b| b.encoder_info()))
            .context("the recording has no encoder")?;
        *shared.encoder.lock().unwrap() = Some(encoder_info.clone());

        let textures = if let Some(w) = &writer {
            Some(VideoTexturePool::new(
                &graphics,
                &processor,
                w.encoder_bind_flags,
            )?)
        } else {
            None
        };

        let mut capture = GraphicsCapture::new(
            &graphics,
            targets,
            options.include_cursor,
            fps,
            options.hdr_tone_mapping,
        )?;

        // Non-fatal camera initialization: emit diagnostic and continue recording screen/audio.
        let mut camera: Option<CameraCapture> = None;
        let mut camera_overlay: Option<CameraOverlay> = None;
        if options.capture_camera {
            match CameraCapture::new(&graphics, &options).and_then(|cam| {
                let overlay = CameraOverlay::new(
                    &graphics,
                    cam.format.clone(),
                    &options,
                    width,
                    height,
                )?;
                Ok((cam, overlay))
            }) {
                Ok((cam, overlay)) => {
                    *shared.camera.lock().unwrap() = Some(cam.format.info.clone());
                    camera = Some(cam);
                    camera_overlay = Some(overlay);
                }
                Err(err) => {
                    camera_overlay_disabled(&callbacks, err);
                }
            }
        }

        let mut audio = if options.has_audio() {
            Some(WasapiCapture::new(&options, Arc::clone(&mixer))?)
        } else {
            None
        };

        if let Some(tx) = prep_tx.take() {
            let _ = tx.send(Ok(()));
        }

        // Wait for start() or request_stop().
        let wait_begin = [shared.stop.raw(), shared.begin.raw()];
        if unsafe { WaitForMultipleObjects(&wait_begin, false, u32::MAX) } == WAIT_OBJECT_0 {
            bail!("Recording stopped before capture began.");
        }

        if let Some(cam) = &mut camera
            && let Err(err) = cam.start()
        {
            camera_overlay_disabled(&callbacks, err);
            if let Some(ov) = &mut camera_overlay {
                ov.disable();
            }
            camera = None;
        }
        if let Some(a) = &audio {
            a.start();
        }
        capture.start()?;

        // Wait for the first frame from every capture source.
        let wait_start = RecordingClock::now_ns();
        while !capture.has_frame() {
            if shared.stop.wait_ms(5) {
                bail!("Recording stopped before the first video frame.");
            }
            if let Some(err) = audio.as_ref().and_then(|a| a.failure()) {
                bail!("Windows audio capture failed: {err}");
            }
            capture.update(&graphics, &processor)?;
            if capture.has_ended() {
                bail!("The capture target closed or changed size before recording started.");
            }
            if RecordingClock::now_ns() - wait_start > FIRST_FRAME_TIMEOUT_NS {
                bail!(
                    "Windows did not deliver a capture frame. The window may be minimized, protected, or unavailable."
                );
            }
        }

        shared.clock.start(capture.latest_timestamp_ns());
        shared.recording.store(true, Ordering::Release);

        let mut next_frame: i64 = 0;
        let mut written: u64 = 0;
        let mut dropped: u64 = 0;
        let mut audio_pump = (options.has_audio() && writer.is_some()).then(|| AudioPump::new(Arc::clone(&mixer)));
        let mut discontinuity = false;
        let mut next_camera_ns: i64 = 0;
        let mut last_camera_ns: i64 = 0;
        let timer = FrameTimer::new()?;
        let wait_handles = [shared.stop.raw(), shared.changed.raw(), timer.raw()];
        let mut duration_ns: i64 = 0;
        let fixed_duration_ns = crate::clock::duration_ns(options.duration);
        let mut current_region = match options.target {
            RecordingTarget::Region(r) => Some(r),
            RecordingTarget::Window(_) => None,
        };
        let mut resume_wait_start = 0i64;

        // An error here ends the loop only: what is recorded until then is kept.
        let recorded = (|| -> Result<()> {
            while !shared.stop.is_signaled() {
                if capture.has_ended() {
                    break;
                }
                if let Some(err) = audio.as_ref().and_then(|a| a.failure()) {
                    // Such as a microphone or headset that was unplugged.
                    bail!("Windows audio capture failed (the endpoint may have changed or been disconnected): {err}");
                }

                if shared.clock.is_paused() {
                    let requested_region = {
                        let ctrl = shared.control.lock().unwrap();
                        if ctrl.resume_requested {
                            ctrl.resume_region
                        } else {
                            None
                        }
                    };
                    if let Some(region) = requested_region
                        && current_region != Some(region)
                    {
                        let mut moved_opts = options.clone();
                        moved_opts.target = RecordingTarget::Region(region);
                        let (moved_targets, _, _) = get_capture_targets(&moved_opts)?;
                        capture.retarget(&graphics, &processor, moved_targets)?;
                        current_region = Some(region);
                        resume_wait_start = RecordingClock::now_ns();
                    }

                    // Drain WGC while paused so resume never renders stale frames.
                    capture.update(&graphics, &processor)?;
                    if capture.has_ended() {
                        break;
                    }
                    if !capture.has_frame()
                        && resume_wait_start != 0
                        && RecordingClock::now_ns() - resume_wait_start > FIRST_FRAME_TIMEOUT_NS
                    {
                        bail!("Windows did not deliver a frame for the moved recording region.");
                    }
                    write_audio_until(writer.as_ref(), &mut audio_pump, shared.clock.elapsed_ns(), false)?;
                    {
                        let mut ctrl = shared.control.lock().unwrap();
                        if ctrl.resume_requested
                            && ctrl.resume_region == requested_region
                            && capture.has_frame()
                        {
                            shared.clock.resume();
                            ctrl.resume_requested = false;
                            ctrl.resume_region = None;
                        }
                    }
                    discontinuity = true;
                    if !shared.clock.is_paused() {
                        continue;
                    }
                    timer.arm_ns(20 * NS_PER_MS);
                    if unsafe { WaitForMultipleObjects(&wait_handles, false, u32::MAX) }
                        == WAIT_OBJECT_0
                    {
                        break;
                    }
                    continue;
                }

                let elapsed_ns = shared.clock.elapsed_ns();
                if fixed_duration_ns > 0 && elapsed_ns >= fixed_duration_ns {
                    break;
                }
                let frame_time_ns = frame_ns(next_frame, fps);
                if elapsed_ns >= frame_time_ns {
                    let due_frame = (elapsed_ns as i128 * fps as i128 / NS_PER_SECOND as i128) as i64;
                    if written > 0 && due_frame > next_frame {
                        dropped += (due_frame - next_frame) as u64;
                        next_frame = due_frame;
                        discontinuity = true;
                    }
                    capture.update(&graphics, &processor)?;
                    if capture.has_ended() {
                        break;
                    }
                    let ts_ns = frame_ns(next_frame, fps);
                    let end_ns = frame_ns(next_frame + 1, fps);

                    let rented_slot = textures.as_ref().and_then(|pool| pool.try_rent());
                    if textures.is_none() || rented_slot.is_some() {
                        // Non-fatal camera frame updates on camera's own cadence.
                        if let Some(cam) = &camera {
                            let cam_res = (|| -> Result<()> {
                                if let Some(err) = cam.failure() {
                                    bail!("{err}");
                                }
                                if elapsed_ns >= next_camera_ns {
                                    if let Some(sample) = cam.take_latest_frame() {
                                        if let Some(ov) = &mut camera_overlay {
                                            ov.update(sample)?;
                                        }
                                        last_camera_ns = elapsed_ns;
                                    }
                                    let cam_fps = options.camera_frames_per_second.max(1) as i128;
                                    let next_slot =
                                        (elapsed_ns as i128 * cam_fps / NS_PER_SECOND as i128) + 1;
                                    next_camera_ns =
                                        ((next_slot * NS_PER_SECOND as i128 + cam_fps - 1) / cam_fps)
                                            as i64;
                                }
                                if elapsed_ns - last_camera_ns > CAMERA_STALL_TIMEOUT_NS {
                                    bail!("The camera did not deliver a new frame for ten seconds.");
                                }
                                Ok(())
                            })();
                            if let Err(err) = cam_res {
                                if let Some(ov) = &mut camera_overlay {
                                    ov.disable();
                                }
                                camera_overlay_disabled(&callbacks, err);
                                camera = None;
                            }
                        }

                        let accepted = if let Some(bridge) = &mut bridge {
                            if !bridge.can_accept() {
                                false
                            } else {
                                let bgra_tex = processor.get_bgra_frame(camera_overlay.as_ref())?;
                                bridge.try_write_texture(&graphics, &bgra_tex, ts_ns)?
                            }
                        } else if let (Some(pool), Some(slot_idx), Some(mf_writer)) =
                            (&textures, rented_slot, &writer)
                        {
                            if let Err(err) = processor.convert(
                                pool.view(slot_idx),
                                next_frame as u32,
                                camera_overlay.as_ref(),
                            ) {
                                pool.return_slot(slot_idx);
                                return Err(err);
                            }
                            let sample = pool.create_sample(slot_idx)?;
                            mf_writer.write_video(
                                &sample,
                                ns_to_hns(ts_ns),
                                ns_to_hns(end_ns - ts_ns),
                                discontinuity,
                            )?;
                            true
                        } else {
                            false
                        };

                        if accepted {
                            written += 1;
                            duration_ns = end_ns;
                            discontinuity = false;
                            if let Some(tx) = start_tx.take() {
                                let _ = tx.send(Ok(()));
                            }
                        } else {
                            dropped += 1;
                            discontinuity = true;
                        }
                    } else {
                        dropped += 1;
                        discontinuity = true;
                    }
                    next_frame += 1;
                }

                // Allow 50 ms for WASAPI packets to arrive before flushing audio blocks.
                let audio_until = (shared.clock.elapsed_ns() - 50 * NS_PER_MS).max(0);
                write_audio_until(writer.as_ref(), &mut audio_pump, audio_until, false)?;

                let next_target_ns = frame_ns(next_frame, fps);
                let remaining_ns = next_target_ns - shared.clock.elapsed_ns();
                timer.arm_ns(remaining_ns);
                if unsafe { WaitForMultipleObjects(&wait_handles, false, u32::MAX) } == WAIT_OBJECT_0 {
                    break;
                }
            }
            Ok(())
        })();
        if let Err(err) = recorded {
            if written == 0 {
                return Err(err);
            }
            log::warn!("the recording ended early: {err:#}");
            callbacks.emit_diagnostic(format!("Recording ended early: {err:#}"));
        }

        // Stop and drain audio before writing final audio blocks and finalizing container.
        if let Some(a) = &mut audio {
            a.stop_and_join();
        }
        drop(audio);
        shared.clock.stop();
        shared.recording.store(false, Ordering::Release);

        let clock_elapsed = shared.clock.elapsed_ns();
        let clamped_elapsed = if fixed_duration_ns > 0 {
            clock_elapsed.min(fixed_duration_ns)
        } else {
            clock_elapsed
        };
        duration_ns = duration_ns.max(clamped_elapsed);

        if shared.aborted.load(Ordering::Acquire) {
            bail!("Recording aborted.");
        }
        write_audio_until(writer.as_ref(), &mut audio_pump, duration_ns, true)?;
        if written == 0 {
            bail!("No video frames were accepted by the encoder.");
        }

        if let Some(w) = &mut writer {
            w.finish()?;
        }
        if let Some(bridge) = &mut bridge {
            drop(capture);
            drop(camera);
            drop(camera_overlay);
            let cb_progress = callbacks.clone();
            let abort_flag = Arc::clone(&shared);
            bridge.finish(
                duration_ns,
                move |pct| cb_progress.emit_encoding_progress(pct),
                move || abort_flag.aborted.load(Ordering::Acquire),
            )?;
        }

        Ok(RecordingResult {
            output_path: options.output_path.clone(),
            duration: crate::clock::ns_duration(duration_ns),
            video_frames: written,
            dropped_video_frames: dropped,
            audio_discontinuities: mixer.discontinuities(),
            encoder: encoder_info,
        })
    })();

    shared.clock.stop();
    shared.recording.store(false, Ordering::Release);

    match result {
        Ok(recording_result) => {
            if let Some(tx) = prep_tx.take() {
                let _ = tx.send(Ok(()));
            }
            if let Some(tx) = start_tx.take() {
                let _ = tx.send(Ok(()));
            }
            let _ = done_tx.send(Ok(recording_result));
        }
        Err(err) => {
            if owns_output {
                let _ = std::fs::remove_file(&options.output_path);
            }
            let msg = format!("{err:#}");
            if let Some(tx) = prep_tx.take() {
                let _ = tx.send(Err(anyhow!(msg.clone())));
            }
            if let Some(tx) = start_tx.take() {
                let _ = tx.send(Err(anyhow!(msg.clone())));
            }
            let _ = done_tx.send(Err(anyhow!(msg)));
        }
    }
}

/// Says that the camera overlay was turned off because of `err` while the recording goes on.
fn camera_overlay_disabled(callbacks: &RecorderCallbacks, err: impl std::fmt::Display) {
    callbacks.emit_diagnostic(format!("Camera overlay disabled; screen and audio recording continue. {err:#}"));
}

fn write_audio_until(
    writer: Option<&MediaFoundationWriter>,
    pump: &mut Option<AudioPump>,
    until_ns: i64,
    partial: bool,
) -> Result<()> {
    let (Some(writer), Some(pump)) = (writer, pump) else {
        return Ok(());
    };
    pump.drain_until(until_ns, partial, |pcm, at| writer.write_audio(pcm, at))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The second one used to crash in a process with no other COM apartment.
    #[test]
    #[ignore = "records a corner of the screen: needs a desktop and a graphics card"]
    fn records_twice_in_one_process() {
        for name in ["first.mp4", "second.gif"] {
            let path = sharex_test_support::temp_dir("record-twice").join(name);
            let options = RecordingOptions {
                output_path: path.clone(),
                target: RecordingTarget::Region(PixelRect::new(0, 0, 320, 240)),
                capture_system_audio: false,
                duration: Duration::from_secs(1),
                ..Default::default()
            };
            let mut recorder = WindowsRecorder::new(options, RecorderCallbacks::default()).unwrap();
            recorder.prepare().unwrap();
            recorder.start().unwrap();
            let result = recorder.wait().unwrap();
            assert!(result.video_frames > 0, "{result:?}");
            assert!(std::fs::metadata(&path).unwrap().len() > 0);
        }
    }

    /// In a virtual machine or a remote session. Run it alone: the switch is the process's.
    #[test]
    #[ignore = "records a corner of the screen: needs a desktop"]
    fn records_without_video_support() {
        super::super::graphics::WITHOUT_VIDEO.store(true, Ordering::SeqCst);
        for name in ["software.mp4", "software.gif"] {
            let path = sharex_test_support::temp_dir("record-software").join(name);
            let options = RecordingOptions {
                output_path: path.clone(),
                target: RecordingTarget::Region(PixelRect::new(0, 0, 402, 300)),
                capture_system_audio: false,
                require_hardware_encoder: false,
                duration: Duration::from_secs(1),
                ..Default::default()
            };
            let mut recorder = WindowsRecorder::new(options, RecorderCallbacks::default()).unwrap();
            recorder.prepare().unwrap();
            recorder.start().unwrap();
            let result = recorder.wait().unwrap();
            assert!(result.video_frames >= 25, "{result:?}");
            assert!(std::fs::metadata(&path).unwrap().len() > 1000);
            assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1, "no temporary file is left");
        }
        super::super::graphics::WITHOUT_VIDEO.store(false, Ordering::SeqCst);
    }

    /// Explicit x264 and x265 on Windows through the CPU-staged bridge path, leaving no stray files.
    #[test]
    #[ignore = "records a corner of the screen: needs a desktop"]
    fn records_x264_and_x265() {
        use sharex_core::enums::{FFmpegPreset, ScreenRecordVideoEncoder};

        for (video_encoder, want_codec, min_frames) in [
            (ScreenRecordVideoEncoder::FFmpegX264, "libx264", 15),
            (ScreenRecordVideoEncoder::FFmpegX265, "libx265", 5),
        ] {
            let dir = sharex_test_support::temp_dir("record-builtin-choice");
            let path = dir.join(format!("{want_codec}.mp4"));
            let options = RecordingOptions {
                output_path: path.clone(),
                target: RecordingTarget::Region(PixelRect::new(0, 0, 403, 301)),
                capture_system_audio: false,
                video_encoder,
                video_preset: FFmpegPreset::ultrafast,
                video_crf: 26,
                duration: Duration::from_secs(1),
                ..Default::default()
            };
            let mut recorder = WindowsRecorder::new(options, RecorderCallbacks::default()).unwrap();
            recorder.prepare().unwrap();
            recorder.start().unwrap();
            let result = recorder.wait().unwrap();
            assert!(result.encoder.name.contains(want_codec), "{:?}: {}", video_encoder, result.encoder.name);
            assert!(result.video_frames >= min_frames, "{video_encoder:?}: {result:?}");
            assert!(std::fs::metadata(&path).unwrap().len() > 1000, "{video_encoder:?}");
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no temporary file is left for {video_encoder:?}");
        }
    }

    /// Chosen encoders of the graphics card record what was asked for. Those this computer doesn't have are passed over.
    #[test]
    #[ignore = "records a corner of the screen: needs a desktop and a graphics card"]
    fn records_with_every_graphics_card_encoder() {
        
        let usable = crate::usable_builtin_encoders().unwrap();
        for encoder in usable.into_iter().filter(|e| !e.has_constant_quality()) {
            let dir = sharex_test_support::temp_dir("record-graphics-card");
            let path = dir.join("a.mp4");
            let options = RecordingOptions {
                output_path: path.clone(),
                target: RecordingTarget::Region(PixelRect::new(0, 0, 643, 361)),
                capture_system_audio: false,
                video_encoder: encoder,
                duration: Duration::from_secs(1),
                ..Default::default()
            };
            let mut recorder = WindowsRecorder::new(options, RecorderCallbacks::default()).unwrap();
            recorder.prepare().unwrap_or_else(|e| panic!("{encoder:?}: {e:#}"));
            recorder.start().unwrap();
            let result = recorder.wait().unwrap();
            println!("{encoder:?}: {result:?}");
            assert!(result.encoder.is_hardware_accelerated, "{encoder:?}: {result:?}");
            assert!(result.video_frames >= 25, "{encoder:?}: {result:?}");
            let file = sharex_ffmpeg::Input::open(&path).unwrap();
            let video = file.best(sharex_ffmpeg::Kind::Video).unwrap();
            let codec = if encoder.name().ends_with("H265") { "hevc" } else { "h264" };
            assert_eq!(video.codec, codec, "{encoder:?}");
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no temporary file is left for {encoder:?}");
        }
    }

    /// Windows encoder probe tests the graphics card for Automatic, Media Foundation when it is chosen,
    /// and FFmpeg for explicit x264 / x265, leaving no probe temp directories behind.
    #[test]
    #[ignore = "probes Media Foundation and FFmpeg encoders: needs a desktop and a graphics card"]
    fn probes_builtin_encoders_on_windows() {
        use sharex_core::enums::{FFmpegPreset, ScreenRecordVideoEncoder};

        for (encoder, not_ffmpeg_sw) in [
            (ScreenRecordVideoEncoder::Automatic, true),
            (ScreenRecordVideoEncoder::MediaFoundationH264, true),
            (ScreenRecordVideoEncoder::MediaFoundationH265, true),
            (ScreenRecordVideoEncoder::FFmpegX264, false),
            (ScreenRecordVideoEncoder::FFmpegX265, false),
        ] {
            for audio in [false, true] {
                let options = RecordingOptions {
                    output_path: "probe.mp4".into(),
                    frames_per_second: 60,
                    video_bitrate: 10_000_000,
                    audio_bitrate: 192_000,
                    require_hardware_encoder: false,
                    capture_system_audio: audio,
                    capture_microphone: false,
                    video_encoder: encoder,
                    video_preset: FFmpegPreset::ultrafast,
                    video_crf: 26,
                    ..Default::default()
                };
                let info = super::super::probe_builtin_encoder(&options, 641, 361).unwrap();
                if not_ffmpeg_sw {
                    assert!(
                        !info.name.contains("libx264") && !info.name.contains("libopenh264"),
                        "{encoder:?} should probe the graphics card, got: {}",
                        info.name
                    );
                } else if encoder == ScreenRecordVideoEncoder::FFmpegX264 {
                    assert!(info.name.contains("libx264"), "got {}", info.name);
                } else {
                    assert!(info.name.contains("libx265"), "got {}", info.name);
                }
            }
        }
    }

    /// H.264 encoders of graphics cards end at 4096 pixels, and Media Foundation goes on with H.265.
    #[test]
    #[ignore = "probes the graphics card's encoders: needs a desktop and a graphics card"]
    fn automatic_takes_another_encoder_for_a_large_recording() {
        let options = RecordingOptions { output_path: "probe.mp4".into(), capture_system_audio: false, ..Default::default() };
        let name = |width, height| super::super::probe_builtin_encoder(&options, width, height).unwrap().name;
        let (usual, large) = (name(1920, 1080), name(5120, 1440));
        println!("{usual}, {large}");
        assert!(large.contains("HEVC") || large.contains("H265") || large.contains("H.265"), "{large}");
    }

    /// Sizes a graphics card's encoder refuses.
    #[test]
    #[ignore = "records a corner of the screen: needs a desktop and a graphics card"]
    fn records_small_regions() {
        for (width, height) in [(130, 70), (1000, 40), (100, 600), (2, 2)] {
            let path = sharex_test_support::temp_dir("record-small").join("small.mp4");
            let options = RecordingOptions {
                output_path: path.clone(),
                target: RecordingTarget::Region(PixelRect::new(0, 0, width, height)),
                capture_system_audio: false,
                duration: Duration::from_millis(500),
                ..Default::default()
            };
            let mut recorder = WindowsRecorder::new(options, RecorderCallbacks::default()).unwrap();
            recorder.prepare().unwrap();
            recorder.start().unwrap();
            let result = recorder.wait().unwrap_or_else(|e| panic!("{width}x{height}: {e:#}"));
            assert!(result.video_frames > 5, "{width}x{height}: {result:?}");
        }
    }

    /// A region moved off every screen while paused can't be captured: what was recorded before is still finished.
    #[test]
    #[ignore = "records a corner of the screen: needs a desktop and a graphics card"]
    fn an_error_keeps_what_is_recorded() {
        for name in ["kept.mp4", "kept.gif"] {
            let path = sharex_test_support::temp_dir("record-error").join(name);
            let options = RecordingOptions {
                output_path: path.clone(),
                target: RecordingTarget::Region(PixelRect::new(0, 0, 320, 240)),
                capture_system_audio: false,
                ..Default::default()
            };
            let mut recorder = WindowsRecorder::new(options, RecorderCallbacks::default()).unwrap();
            recorder.prepare().unwrap();
            recorder.start().unwrap();
            std::thread::sleep(Duration::from_millis(500));
            recorder.pause().unwrap();
            recorder.resume(Some(PixelRect::new(-90_000, -90_000, 320, 240))).unwrap();
            let result = recorder.wait().unwrap();
            assert!(result.video_frames > 0, "{result:?}");
            assert!(result.duration < Duration::from_secs(5), "{result:?}");
            assert!(std::fs::metadata(&path).unwrap().len() > 1000);
        }
    }
}
