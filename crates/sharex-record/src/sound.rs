//! Records sound alone, without a picture: a microphone, what the computer plays, or both mixed.

use crate::audio_mixer::AudioMixer;
use crate::clock::RecordingClock;
use crate::{RecordingOptions, sys};
use anyhow::{Result, bail};
use std::sync::Arc;
use std::time::Duration;

/// What is recorded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SoundSources {
    pub microphone: bool,
    /// The default one when there is none.
    pub microphone_id: Option<String>,
    /// What the computer plays, where [`can_record_system_audio`].
    pub system_audio: bool,
}

/// Whether what the computer plays can be recorded without a picture. macOS only gives it along with the screen.
pub const fn can_record_system_audio() -> bool {
    !cfg!(target_os = "macos")
}

/// The sound of a system's devices going into a mixer. It ends when it is dropped.
pub(crate) trait SoundStreams: Send {
    /// Why it stopped by itself, if so.
    fn failure(&self) -> Option<String> {
        None
    }
}

/// A recording of sound going on.
pub struct SoundCapture {
    streams: Box<dyn SoundStreams>,
    clock: Arc<RecordingClock>,
    mixer: Arc<AudioMixer>,
    next_frame: i64,
}

impl SoundCapture {
    /// Samples a second, of interleaved stereo.
    pub const RATE: u32 = AudioMixer::SAMPLE_RATE;
    /// How long after a sound its last source has given it.
    const DELAY: Duration = Duration::from_millis(150);

    /// Opens the devices and starts to record. It can wait for the user to allow it, so not on the window's thread.
    pub fn start(sources: &SoundSources) -> Result<Self> {
        let system_audio = sources.system_audio && can_record_system_audio();
        if !sources.microphone && !system_audio {
            bail!("There is nothing to record.");
        }
        let options = RecordingOptions {
            capture_system_audio: system_audio,
            capture_microphone: sources.microphone,
            microphone_device_id: sources.microphone_id.clone(),
            ..Default::default()
        };
        let clock = Arc::new(RecordingClock::new());
        let mixer = Arc::new(AudioMixer::new(clock.clone()));
        let streams = sys::start_sound_streams(&options, mixer.clone())?;
        clock.start(RecordingClock::now_ns());
        Ok(Self { streams, clock, mixer, next_frame: 0 })
    }

    /// How long it has been recording.
    pub fn elapsed(&self) -> Duration {
        self.clock.elapsed()
    }

    /// Adds what was recorded since the last call to `out`, up to a moment ago. Call it at least every second.
    pub fn read(&mut self, out: &mut Vec<f32>) {
        self.read_until(self.elapsed().saturating_sub(Self::DELAY), out);
    }

    fn read_until(&mut self, time: Duration, out: &mut Vec<f32>) {
        let end = AudioMixer::ns_to_frames(crate::clock::duration_ns(time));
        let frames = (end - self.next_frame).max(0) as usize;
        let start = out.len();
        out.resize(start + frames * AudioMixer::CHANNELS, 0.0);
        self.mixer.read_float(self.next_frame, &mut out[start..]);
        self.next_frame += frames as i64;
    }

    /// Why the recording stopped by itself, if so: a device that was unplugged.
    pub fn failure(&self) -> Option<String> {
        self.streams.failure()
    }

    /// Ends the recording and adds the rest of it to `out`.
    pub fn finish(mut self, out: &mut Vec<f32>) {
        let end = self.elapsed();
        std::thread::sleep(Self::DELAY);
        self.read_until(end, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Silent;
    impl SoundStreams for Silent {}

    #[test]
    fn what_is_recorded_comes_whole_and_in_order() {
        let clock = Arc::new(RecordingClock::new());
        let mixer = Arc::new(AudioMixer::new(clock.clone()));
        let start = RecordingClock::now_ns();
        clock.start(start);
        let mut capture = SoundCapture { streams: Box::new(Silent), clock, mixer: mixer.clone(), next_frame: 0 };
        // 200 ms louder than whole numbers go.
        mixer.write(AudioMixer::SOURCE_MICROPHONE, start, 9600, &vec![1.5; 9600 * 2], 1.0, true);
        std::thread::sleep(Duration::from_millis(220));
        let mut out = Vec::new();
        // Up to a moment ago, by the time that really passed: a busy machine can sleep much longer.
        let frames = |elapsed: Duration| AudioMixer::ns_to_frames(crate::clock::duration_ns(elapsed - SoundCapture::DELAY)) as usize;
        let before = frames(capture.elapsed());
        capture.read(&mut out);
        let early = out.len() / 2;
        assert!(early > 0 && (before..=frames(capture.elapsed())).contains(&early));
        capture.finish(&mut out);
        assert!(out.len() >= 10_560 * 2);
        // The filter holds the last few.
        assert!(out[..9500 * 2].iter().all(|s| (s - 1.5).abs() < 1e-3));
        assert!(out[9600 * 2..].iter().all(|s| *s == 0.0));
    }

    #[test]
    fn nothing_to_record_is_refused() {
        assert!(SoundCapture::start(&SoundSources::default()).is_err());
    }
}
