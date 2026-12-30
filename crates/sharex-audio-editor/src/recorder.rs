//! Records into a file, with its sound there to be drawn as it comes in.

use crate::library::Sound;
use crate::model::Source;
use anyhow::{Context, Result};
use sharex_ffmpeg::{sys, AudioSettings, Output};
use sharex_media::save::{is_cancelled, Unfinished};
use sharex_media::sound::SoundWriter;
use sharex_media::time::Time;
use sharex_record::sound::SoundCapture;
use sharex_record::KeepAwake;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

pub use sharex_record::sound::{can_record_system_audio, SoundSources};

/// Samples a second of a recording.
pub const RATE: u32 = SoundCapture::RATE;
/// The file extension of recordings: they lose nothing, at half the size or less.
pub const EXTENSION: &str = "flac";

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    /// The devices are being opened.
    Starting,
    /// Since then.
    Running(Instant),
    /// The file is whole. Recording may also have stopped by itself, with the reason.
    Done(Source, Option<String>),
    Failed(String),
}

struct Shared {
    phase: Mutex<Phase>,
    stop: AtomicBool,
    sound: Arc<Sound>,
    level: Mutex<[f32; 2]>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A recording. It stops when this is dropped, and its file stays.
pub struct Recorder {
    shared: Arc<Shared>,
}

impl Recorder {
    /// Starts to record `sources` into the new file `path`. `notify` runs on the recorder's thread whenever something is
    /// new. The computer is kept awake meanwhile; `reason` tells the user why, where the system shows it.
    pub fn start(sources: SoundSources, path: PathBuf, reason: &'static str, notify: impl Fn() + Send + 'static) -> Self {
        Self::run(path, move || Ok(Box::new(Awake { capture: SoundCapture::start(&sources)?, _awake: KeepAwake::start(reason) })), notify)
    }

    fn run(path: PathBuf, open: impl FnOnce() -> Result<Box<dyn Capture>> + Send + 'static, notify: impl Fn() + Send + 'static) -> Self {
        let shared = Arc::new(Shared { phase: Mutex::new(Phase::Starting), stop: AtomicBool::new(false), sound: Arc::new(Sound::new(2)), level: Mutex::default() });
        let thread = shared.clone();
        let work = move || {
            let result = record(&thread, &path, open, &notify);
            thread.sound.finish(Ok(()));
            *lock(&thread.phase) = match result {
                Ok(reason) if thread.sound.frames() > 0 => {
                    let duration = Time(thread.sound.frames() * (sharex_media::time::TICKS / i64::from(RATE)));
                    Phase::Done(Source { id: Default::default(), path, duration, channels: 2 }, reason)
                }
                Ok(reason) => Phase::Failed(reason.unwrap_or_else(|| "nothing was recorded".into())),
                Err(e) => {
                    log::warn!("recording sound failed: {e:#}");
                    Phase::Failed(format!("{e:#}"))
                }
            };
            notify();
        };
        if let Err(e) = std::thread::Builder::new().name("audio-editor-record".into()).stack_size(8 << 20).spawn(work) {
            *lock(&shared.phase) = Phase::Failed(e.to_string());
        }
        Self { shared }
    }

    /// One that records a tone for so many tenths of a second and then stops by itself, for tests.
    #[doc(hidden)]
    pub fn test_tone(path: PathBuf, tenths: usize) -> Self {
        Self::run(path, move || Ok(Box::new(Tone { given: 0, most: Some(tenths), reason: None })), || {})
    }

    pub fn phase(&self) -> Phase {
        lock(&self.shared.phase).clone()
    }

    /// What was recorded so far, at [`RATE`].
    pub fn sound(&self) -> &Arc<Sound> {
        &self.shared.sound
    }

    /// How loud the last moment was, by channel.
    pub fn level(&self) -> [f32; 2] {
        *lock(&self.shared.level)
    }

    /// Ends the recording. It is [`Phase::Done`] a moment later.
    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What the sound comes from.
trait Capture {
    fn read(&mut self, out: &mut Vec<f32>);
    fn failure(&self) -> Option<String>;
    /// Whether there is nothing more to come.
    fn is_over(&self) -> bool {
        self.failure().is_some()
    }
    fn finish(self: Box<Self>, out: &mut Vec<f32>);
}

/// The devices, with the computer kept awake: nobody touches it during a long recording.
struct Awake {
    capture: SoundCapture,
    _awake: KeepAwake,
}

impl Capture for Awake {
    fn read(&mut self, out: &mut Vec<f32>) {
        self.capture.read(out);
    }

    fn failure(&self) -> Option<String> {
        self.capture.failure()
    }

    fn finish(self: Box<Self>, out: &mut Vec<f32>) {
        self.capture.finish(out);
    }
}

/// Gives a tenth of a second of a tone at a time, and ends after `most` of them, with a reason or as if it was stopped.
struct Tone {
    given: usize,
    most: Option<usize>,
    reason: Option<&'static str>,
}

impl Capture for Tone {
    fn read(&mut self, out: &mut Vec<f32>) {
        out.extend((self.given * 4800..(self.given + 1) * 4800).flat_map(|i| [(i as f32 * 0.05).sin() * 1.5; 2]));
        self.given += 1;
    }

    fn is_over(&self) -> bool {
        self.most.is_some_and(|n| self.given >= n)
    }

    fn failure(&self) -> Option<String> {
        self.reason.filter(|_| self.is_over()).map(Into::into)
    }

    fn finish(mut self: Box<Self>, out: &mut Vec<f32>) {
        self.read(out);
    }
}

/// Records until it is stopped, or ShareX closes, which waits for the file to be whole. Gives why it stopped by itself, if
/// it did.
fn record(shared: &Shared, path: &Path, open: impl FnOnce() -> Result<Box<dyn Capture>>, notify: &dyn Fn()) -> Result<Option<String>> {
    let _unfinished = Unfinished::new();
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).with_context(|| format!("{} can't be made", folder.display()))?;
    }
    let mut output = Output::create(path, EXTENSION)?;
    let settings = AudioSettings { sample_rate: RATE, bit_rate: 0, channels: 2, bits: 24, quality: None };
    let mut writer = SoundWriter::open("flac", sys::AV_SAMPLE_FMT_S32, settings, &mut output)?;
    output.begin(&[])?;
    let result = (|| {
        let mut capture = open()?;
        *lock(&shared.phase) = Phase::Running(Instant::now());
        notify();
        let mut samples = Vec::new();
        let mut keep = |samples: &mut Vec<f32>| -> Result<()> {
            // The file has nothing louder than 1.
            samples.iter_mut().for_each(|s| *s = s.clamp(-1.0, 1.0));
            *lock(&shared.level) = samples.as_chunks::<2>().0.iter().fold([0.0; 2], |m, s| [m[0].max(s[0].abs()), m[1].max(s[1].abs())]);
            writer.write(samples, &mut output)?;
            shared.sound.push(samples)?;
            samples.clear();
            notify();
            Ok(())
        };
        loop {
            let reason = capture.failure();
            if capture.is_over() || is_cancelled(&shared.stop) {
                capture.finish(&mut samples);
                keep(&mut samples)?;
                return Ok(reason);
            }
            std::thread::sleep(Duration::from_millis(30));
            capture.read(&mut samples);
            if !samples.is_empty() {
                keep(&mut samples)?;
            }
        }
    })();
    // What was recorded before something went wrong is still good.
    let written = shared.sound.frames() > 0;
    let finished = writer.finish(&mut output).and_then(|()| Ok(output.finish()?));
    match (result, written) {
        (Err(e), true) => finished.map(|()| Some(format!("{e:#}"))),
        (Ok(reason), true) => finished.map(|()| reason),
        // Nothing came in: a file without sound is no use to anyone.
        (result, false) => {
            let _ = std::fs::remove_file(path);
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(recorder: &Recorder, until: impl Fn(&Phase) -> bool) -> Phase {
        let start = Instant::now();
        loop {
            let phase = recorder.phase();
            if until(&phase) {
                return phase;
            }
            assert!(start.elapsed().as_secs() < 20, "{phase:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn ended(phase: &Phase) -> bool {
        matches!(phase, Phase::Done(..) | Phase::Failed(_))
    }

    #[test]
    fn a_recording_is_a_file_with_what_was_heard() {
        if sharex_ffmpeg::init().is_err() {
            return;
        }
        let folder = sharex_test_support::temp_dir("audio-record");
        let path = folder.join("new").join("a.flac");
        let recorder = Recorder::run(path.clone(), || Ok(Box::new(Tone { given: 0, most: None, reason: None })), || {});
        wait(&recorder, |_| recorder.sound().frames() >= 9600);
        assert!(recorder.level()[0] > 0.9);
        recorder.stop();
        let Phase::Done(source, None) = wait(&recorder, ended) else { panic!("{:?}", recorder.phase()) };
        assert!(source.duration.seconds() >= 0.3);
        let read = crate::library::Library::new(|| {}).get(&source, RATE);
        read.wait().unwrap();
        assert_eq!(read.frames(), recorder.sound().frames());
        let (mut a, mut b) = (vec![0.0; 2000], vec![0.0; 2000]);
        read.read(5000, &mut a).unwrap();
        recorder.sound().read(5000, &mut b).unwrap();
        assert!(a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 1e-6));
    }

    #[test]
    fn a_device_that_goes_away_leaves_what_there_was() {
        if sharex_ffmpeg::init().is_err() {
            return;
        }
        let folder = sharex_test_support::temp_dir("audio-record-lost");
        let recorder = Recorder::run(folder.join("a.flac"), || Ok(Box::new(Tone { given: 0, most: Some(2), reason: Some("unplugged") })), || {});
        assert!(matches!(wait(&recorder, ended), Phase::Done(_, Some(reason)) if reason == "unplugged"));
        let recorder = Recorder::run(folder.join("b.flac"), || anyhow::bail!("no microphone"), || {});
        assert_eq!(wait(&recorder, ended), Phase::Failed("no microphone".into()));
        assert!(!folder.join("b.flac").exists());
    }

    #[test]
    fn a_recording_without_sound_leaves_no_file() {
        struct Silent;
        impl Capture for Silent {
            fn read(&mut self, _: &mut Vec<f32>) {}
            fn failure(&self) -> Option<String> {
                None
            }
            fn finish(self: Box<Self>, _: &mut Vec<f32>) {}
        }
        if sharex_ffmpeg::init().is_err() {
            return;
        }
        let path = sharex_test_support::temp_dir("audio-record-nothing").join("a.flac");
        let recorder = Recorder::run(path.clone(), || Ok(Box::new(Silent)), || {});
        recorder.stop();
        assert!(matches!(wait(&recorder, ended), Phase::Failed(_)));
        assert!(!path.exists());
    }
}
