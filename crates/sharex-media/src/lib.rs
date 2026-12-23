//! The system's sound output, for the video windows' playback (`sharex-video-editor`'s player), which makes its own sound:
//! WASAPI on Windows, PulseAudio (or PipeWire's PulseAudio server) on Linux and an Audio Queue on macOS.

mod sys;

/// The system's default sound output, for a caller that makes its own sound.
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub struct AudioOutput(sys::audio::Output);

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
impl AudioOutput {
    /// A stream of interleaved 32-bit float samples, or `None` when there is nothing to play on. `buffer` is how much it
    /// holds ahead, in seconds. Use it on the thread that opens it.
    pub fn open(rate: u32, channels: u8, buffer: f64) -> Option<Self> {
        sys::audio::Output::open(rate, channels, buffer, "ShareX").map(Self)
    }

    /// Plays `samples`, blocking while the stream is full. False when the stream broke: open another.
    pub fn write(&mut self, samples: &[f32]) -> bool {
        self.0.write(samples)
    }

    /// Seconds between a sample written now and when it is heard.
    pub fn latency(&mut self) -> f64 {
        self.0.latency()
    }
}

/// No sound output is known for this system.
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub struct AudioOutput;

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
impl AudioOutput {
    pub fn open(_rate: u32, _channels: u8, _buffer: f64) -> Option<Self> {
        None
    }

    pub fn write(&mut self, _samples: &[f32]) -> bool {
        false
    }

    pub fn latency(&mut self) -> f64 {
        0.0
    }
}
