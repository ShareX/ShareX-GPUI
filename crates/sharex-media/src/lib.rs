//! Video playback for the Video player and the Video trimmer (`ShareX.Tools/Controls/Media/WindowsMediaPlayer.cs`).
//!
//! A [`Player`] opens a file, plays and pauses it, seeks, steps a frame, sets the volume and mutes, and hands the newest
//! decoded frame to whoever draws it ([`Player::take_frame`]). Media Foundation's media engine decodes and plays the
//! sound on Windows, as ShareX does. On Linux and macOS, where ShareX has no player, the FFmpeg executable ShareX already
//! needs decodes, and PulseAudio (or PipeWire's PulseAudio server) or an Audio Queue plays the sound.
//!
//! Every call returns at once; the engine works on a thread of its own, so nothing here blocks the UI.

use anyhow::Result;
use std::path::Path;

#[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
mod ffmpeg_info;
mod sys;

/// A decoded video frame: BGRA pixels, top row first, `width * 4` bytes a row.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    /// Seconds into the video.
    pub position: f64,
}

/// What the player knows about its file (`VideoPlaybackInfo`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MediaInfo {
    /// Seconds.
    pub duration: f64,
    pub width: u32,
    pub height: u32,
}

/// Where a player is.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Status {
    #[default]
    Loading,
    Ready(MediaInfo),
    /// The file has no picture or no length: not a video that can be played.
    Invalid,
    Failed(String),
}

/// `count` frames spread evenly over the video, the `i`th at `duration * i / count` seconds, each scaled down to fit
/// `max` (`NativeVideoThumbnails`: the Video trimmer's filmstrip). Decodes on the calling thread with a reader of its
/// own, so call it off the UI thread; it stops early when `cancel` is set. Fewer frames come back when the video ends
/// before a time. `ffmpeg` is the FFmpeg executable, which decodes where the system cannot (Linux and macOS).
pub fn thumbnails(path: &Path, ffmpeg: &Path, duration: f64, count: usize, max: (u32, u32), cancel: &std::sync::atomic::AtomicBool) -> Result<Vec<Frame>> {
    sys::thumbnails(path, ffmpeg, duration, count, max, cancel)
}

/// A video being played.
pub struct Player {
    inner: sys::Player,
}

impl Player {
    /// Opens `path` and starts loading it, paused at the start. `ffmpeg` is the FFmpeg executable, which decodes
    /// where the system cannot (Linux and macOS); Windows does not use it.
    pub fn open(path: &Path, ffmpeg: &Path) -> Result<Player> {
        Ok(Player { inner: sys::Player::open(path, ffmpeg)? })
    }

    /// Whether this platform can play video.
    pub fn supported() -> bool {
        sys::SUPPORTED
    }

    pub fn status(&self) -> Status {
        self.inner.status()
    }

    pub fn play(&self) {
        self.inner.play();
    }

    pub fn pause(&self) {
        self.inner.pause();
    }

    pub fn is_playing(&self) -> bool {
        self.inner.is_playing()
    }

    /// Whether playback reached the end.
    pub fn is_ended(&self) -> bool {
        self.inner.is_ended()
    }

    /// Seconds into the video.
    pub fn position(&self) -> f64 {
        self.inner.position()
    }

    /// Moves to `seconds`, kept within the video.
    pub fn seek(&self, seconds: f64) {
        self.inner.seek(seconds);
    }

    /// One frame forward or back, paused.
    pub fn step(&self, forward: bool) {
        self.inner.step(forward);
    }

    /// 0 to 1.
    pub fn set_volume(&self, volume: f64) {
        self.inner.set_volume(volume.clamp(0.0, 1.0));
    }

    pub fn set_muted(&self, muted: bool) {
        self.inner.set_muted(muted);
    }

    /// The newest frame since the last call, if a new one was decoded.
    pub fn take_frame(&self) -> Option<Frame> {
        self.inner.take_frame()
    }

    /// Goes up whenever the status, the position, playing or the frame changes, so a window redraws only then.
    pub fn version(&self) -> u64 {
        self.inner.version()
    }
}

/// The system's default sound output, for a caller that makes its own sound (the Video editor's playback).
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
