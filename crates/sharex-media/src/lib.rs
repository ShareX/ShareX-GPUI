//! What ShareX's video and sound editors have in common, without any window: exact [`time`]s, the [`history`] of what is
//! edited, [`project_file`]s, the [`sound`] and the pictures ([`video`]) of media files, writing a file whole ([`save`]),
//! and the system's sound output ([`AudioOutput`]) with the [`clock`] of what is heard.

pub mod clock;
pub mod files;
pub mod history;
pub mod project_file;
pub mod save;
pub mod sound;
mod sys;
pub mod time;
pub mod video;

use serde::{Deserialize, Serialize};

/// Names something in a project (a file, a track, a clip) for the life of the project; never given out twice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Id(pub u64);

/// The system's default sound output, for a caller that makes its own sound: WASAPI on Windows, PulseAudio (or PipeWire's
/// PulseAudio server) on Linux and an Audio Queue on macOS.
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub struct AudioOutput(sys::audio::Output);

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
impl AudioOutput {
    /// A stream of interleaved 32-bit float samples, or `None` when there is nothing to play on. `buffer` is how much it
    /// holds ahead, in seconds. Use it on the thread that opens it.
    pub fn open(rate: u32, channels: u8, buffer: f64) -> Option<Self> {
        sys::audio::Output::open(rate, channels, buffer).map(Self)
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
