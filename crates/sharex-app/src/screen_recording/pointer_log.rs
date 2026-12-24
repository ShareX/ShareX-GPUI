//! Notes where the mouse pointer is, and where a button goes down, while a video is recorded: what the Video editor's
//! zooms at clicks, click highlights and drawn cursor go by ([`sharex_video_editor::pointer`]).
//!
//! It wraps the recorder, so the recording session knows nothing of it, and only asks the system for the pointer now and
//! then: no hook, no keys, and nothing outside the recorded area. What it notes stays on this computer.

use sharex_record::{AbortHandle, CameraCaptureInfo, PixelRect, RecorderBackend, RecordingOptions, RecordingResult, RecordingTarget, VideoEncoderInfo};
use sharex_video_editor::pointer::{self, PointerTrack};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How often the pointer is asked for: a click is shorter than two of these only when it is made by a program.
const EVERY: Duration = Duration::from_millis(8);
/// A move is noted no more often than this, in milliseconds.
const MOVE_EVERY: u32 = 16;
/// How often a recorded window is looked up, as it may be moved.
const WINDOW_EVERY: Duration = Duration::from_millis(400);
/// The most moves that are noted: about two hours of moving without a pause.
const MOST_MOVES: usize = 450_000;

/// Where pointers are kept, below the personal folder.
pub fn folder(paths: &sharex_core::paths::AppPaths) -> Option<PathBuf> {
    (!paths.sandbox).then(|| paths.personal_folder.join("VideoEditor").join("Pointer"))
}

#[derive(Default)]
struct Log {
    track: PointerTrack,
    area: Option<PixelRect>,
    /// The time recorded before the last pause, and when it went on; `None` while paused.
    before: Duration,
    since: Option<Instant>,
    done: bool,
    /// The buttons that were down at the last look, `None` before the first.
    held: Option<u8>,
}

impl Log {
    fn elapsed(&self, now: Instant) -> Duration {
        self.before + self.since.map_or(Duration::ZERO, |s| now.saturating_duration_since(s))
    }

    fn pause(&mut self, now: Instant) {
        self.before = self.elapsed(now);
        self.since = None;
    }

    /// Notes the pointer at `position` with the buttons `held` down.
    fn note(&mut self, now: Instant, position: (i32, i32), held: u8) {
        // A button that was already down when this began, or went down during a pause, is no click.
        let pressed = self.held.replace(held).is_some_and(|before| held & !before != 0);
        let (Some(area), Some(_)) = (self.area, self.since) else { return };
        if area.width == 0 || area.height == 0 {
            return;
        }
        let at = self.elapsed(now).as_millis() as u32;
        // Four digits are finer than a pixel of 8K. Outside, only that it is outside.
        let part = |v: i32, from: i32, size: u32| {
            let part = (f64::from(v - from) + 0.5) / f64::from(size);
            ((part.clamp(-0.02, 1.02) * 10_000.0).round() / 10_000.0) as f32
        };
        let (x, y) = (part(position.0, area.x, area.width), part(position.1, area.y, area.height));
        let inside = (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y);
        let due = self.track.moves.last().is_none_or(|m| at >= m.0 + MOVE_EVERY);
        if self.track.moves.len() < MOST_MOVES && (due || pressed) {
            self.track.moved(at, x, y);
        }
        if pressed && inside {
            self.track.clicks.push((at, x, y));
        }
    }
}

/// The recorder of a session, with the pointer noted next to it.
struct PointerLog {
    inner: Box<dyn RecorderBackend>,
    log: Arc<Mutex<Log>>,
    /// The recorded window, whose place is looked up while recording.
    window: Option<u64>,
    folder: PathBuf,
    thread: Option<JoinHandle<()>>,
}

fn locked(log: &Mutex<Log>) -> MutexGuard<'_, Log> {
    log.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `inner`, noting the pointer in `folder` when it records a video. Without a pointer to ask for (Wayland) it is `inner`.
pub fn wrap(inner: Box<dyn RecorderBackend>, options: &RecordingOptions, folder: Option<PathBuf>) -> Box<dyn RecorderBackend> {
    let video = options.output_path.extension().is_some_and(|e| ["mp4", "mkv", "webm", "mov", "avi"].iter().any(|v| e.eq_ignore_ascii_case(v)));
    let Some(folder) = folder.filter(|_| video && sharex_capture::pointer_state().is_some()) else { return inner };
    let (area, window) = match options.target {
        RecordingTarget::Region(area) => (Some(area), None),
        RecordingTarget::Window(handle) => (None, Some(handle)),
    };
    let track = PointerTrack { drawn: options.include_cursor, ..Default::default() };
    Box::new(PointerLog { inner, log: Arc::new(Mutex::new(Log { track, area, ..Default::default() })), window, folder, thread: None })
}

fn watch(log: &Mutex<Log>, window: Option<u64>) {
    let mut looked: Option<Instant> = None;
    loop {
        if let Some(handle) = window
            && looked.is_none_or(|l| l.elapsed() >= WINDOW_EVERY)
        {
            looked = Some(Instant::now());
            let bounds = sharex_capture::window_by_handle(handle).map(|(w, _)| PixelRect::new(w.bounds.x, w.bounds.y, w.bounds.width, w.bounds.height));
            locked(log).area = bounds;
        }
        let state = sharex_capture::pointer_state();
        {
            let mut log = locked(log);
            if log.done {
                return;
            }
            if let Some((position, held)) = state {
                log.note(Instant::now(), position, held);
            }
        }
        std::thread::sleep(EVERY);
    }
}

impl PointerLog {
    /// Ends the notes; they stay as they are.
    fn finish(&self) {
        let mut log = locked(&self.log);
        if !log.done {
            log.pause(Instant::now());
            log.done = true;
        }
    }
}

impl RecorderBackend for PointerLog {
    fn prepare(&mut self) -> anyhow::Result<()> {
        self.inner.prepare()
    }

    fn start(&mut self) -> anyhow::Result<()> {
        self.inner.start()?;
        {
            // Where the pointer is at the start is noted here: on a busy computer the thread comes to it later, or never
            // in a short recording.
            let state = sharex_capture::pointer_state();
            let mut log = locked(&self.log);
            let now = Instant::now();
            log.since = Some(now);
            if let Some((position, held)) = state {
                log.note(now, position, held);
            }
        }
        let (log, window) = (self.log.clone(), self.window);
        self.thread = std::thread::Builder::new().name("recording-pointer".into()).spawn(move || watch(&log, window)).ok();
        Ok(())
    }

    fn pause(&mut self) -> anyhow::Result<()> {
        locked(&self.log).pause(Instant::now());
        self.inner.pause()
    }

    fn resume(&mut self, moved_region: Option<PixelRect>) -> anyhow::Result<()> {
        self.inner.resume(moved_region)?;
        let mut log = locked(&self.log);
        if moved_region.is_some() {
            log.area = moved_region;
        }
        if log.since.is_none() && !log.done {
            log.since = Some(Instant::now());
        }
        Ok(())
    }

    fn request_stop(&self) {
        self.finish();
        self.inner.request_stop();
    }

    fn request_abort(&self) {
        self.finish();
        self.inner.request_abort();
    }

    fn abort_handle(&self) -> Option<AbortHandle> {
        self.inner.abort_handle()
    }

    fn wait(&mut self) -> anyhow::Result<RecordingResult> {
        let result = self.inner.wait();
        // A recorder that ended by itself says nothing about when, so its times are taken as they are.
        let stopped = locked(&self.log).done;
        self.finish();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let result = result?;
        let (mut track, noted) = {
            let mut log = locked(&self.log);
            (std::mem::take(&mut log.track), log.before)
        };
        if stopped {
            // The first picture comes some time after the start: the video is that much shorter.
            let length = sharex_video_editor::probe::probe(&result.output_path).map_or(result.duration, |m| Duration::from_secs_f64(m.duration.seconds().max(0.0)));
            let late = noted.as_millis() as i64 - length.as_millis() as i64;
            if (1..3000).contains(&late) {
                track.shift(-late);
            }
        }
        if !track.moves.is_empty()
            && let Err(e) = pointer::save(&track, &self.folder, &result.output_path)
        {
            log::warn!("the recording's pointer could not be saved: {e:#}");
        }
        Ok(result)
    }

    fn is_recording(&self) -> bool {
        self.inner.is_recording()
    }

    fn is_paused(&self) -> bool {
        self.inner.is_paused()
    }

    fn elapsed(&self) -> Duration {
        self.inner.elapsed()
    }

    fn encoder(&self) -> Option<VideoEncoderInfo> {
        self.inner.encoder()
    }

    fn camera(&self) -> Option<CameraCaptureInfo> {
        self.inner.camera()
    }
}

impl Drop for PointerLog {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pointer_is_noted_inside_the_area_and_not_during_a_pause() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut log = Log { area: Some(PixelRect::new(100, 100, 200, 100)), since: Some(start), ..Default::default() };
        // The button that started the recording is still down.
        log.note(at(0), (150, 150), 1);
        log.note(at(8), (150, 150), 0);
        log.note(at(100), (199, 149), 1);
        log.note(at(108), (199, 149), 1);
        // Outside: a click there is not noted, nor where it was.
        log.note(at(200), (5000, 149), 0);
        log.note(at(208), (5000, 149), 2);
        log.pause(at(300));
        log.note(at(500), (110, 110), 0);
        log.note(at(600), (110, 110), 1);
        log.since = Some(at(1000));
        log.note(at(1050), (110, 110), 1);
        log.note(at(1100), (110, 110), 0);
        log.note(at(1150), (110, 110), 4);
        assert_eq!(log.track.clicks, [(100, 0.4975, 0.495), (450, 0.0525, 0.105)]);
        assert!(log.track.moves.iter().all(|m| (-0.02..=1.02).contains(&m.1)), "{:?}", log.track.moves);
        assert!(log.track.moves.is_sorted_by_key(|m| m.0));
        assert_eq!(log.elapsed(at(1200)), Duration::from_millis(500));
    }

    #[test]
    fn a_recording_is_wrapped_only_when_it_is_a_video_and_may_be_noted() {
        let dir = crate::test_support::temp_dir("pointer-log");
        let options = |name: &str| RecordingOptions { output_path: dir.join(name), target: RecordingTarget::Region(PixelRect::new(0, 0, 64, 64)), ..Default::default() };
        let kept = dir.join("kept");
        for (name, folder) in [("a.gif", Some(kept.clone())), ("a.mp4", None), ("a.mp4", Some(kept.clone()))] {
            let o = options(name);
            let inner = Box::new(sharex_record::FakeRecorder::new(o.clone(), Default::default()).unwrap());
            let mut recorder = wrap(inner, &o, folder.clone());
            recorder.prepare().unwrap();
            recorder.start().unwrap();
            std::thread::sleep(Duration::from_millis(60));
            recorder.request_stop();
            recorder.wait().unwrap();
            let noted = name == "a.mp4" && folder.is_some() && sharex_capture::pointer_state().is_some();
            assert_eq!(pointer::load(&kept, &o.output_path).is_some(), noted, "{name}");
        }
    }

    /// The real recorder of this system, for a second.
    #[test]
    #[ignore = "records a corner of the screen"]
    fn a_real_recording_keeps_its_pointer() {
        let dir = crate::test_support::temp_dir("pointer-log-real");
        let options = RecordingOptions {
            output_path: dir.join("a.mp4"),
            target: RecordingTarget::Region(PixelRect::new(0, 0, 320, 240)),
            capture_system_audio: false,
            require_hardware_encoder: false,
            ..Default::default()
        };
        let inner = sharex_record::create_native_recorder(options.clone(), Default::default()).unwrap();
        let mut recorder = wrap(inner, &options, Some(dir.join("kept")));
        recorder.prepare().unwrap();
        recorder.start().unwrap();
        std::thread::sleep(Duration::from_millis(1200));
        recorder.request_stop();
        let result = recorder.wait().unwrap();
        let track = pointer::load(&dir.join("kept"), &result.output_path).expect("the pointer was kept");
        let length = sharex_video_editor::probe::probe(&result.output_path).unwrap().duration.seconds();
        eprintln!("video {length:.3} s, recorder {:.3} s, {} moves", result.duration.as_secs_f64(), track.moves.len());
        assert!(track.drawn && !track.moves.is_empty());
        assert!(track.moves.iter().all(|m| f64::from(m.0) <= length * 1000.0 + 50.0));
    }
}
