//! Native macOS recording backend (SR-04, #591: ScreenCaptureKit, AVAssetWriter/VideoToolbox,
//! CoreAudio HAL, and AVCapture camera PiP).

pub mod config;

#[cfg(target_os = "macos")]
mod audio;
#[cfg(target_os = "macos")]
mod camera;
#[cfg(target_os = "macos")]
mod permission;
#[cfg(target_os = "macos")]
mod recorder;
#[cfg(target_os = "macos")]
mod sck;
#[cfg(target_os = "macos")]
mod writer;

pub use config::{
    ExcludedWindowGuard, excluded_window_ids, register_excluded_window, unregister_excluded_window,
};

#[cfg(target_os = "macos")]
use crate::{AudioDevice, CameraDevice, RecorderBackend, RecorderCallbacks, RecordingOptions};
#[cfg(target_os = "macos")]
use anyhow::Result;

#[cfg(target_os = "macos")]
pub(crate) fn create_native_recorder(
    options: RecordingOptions,
    callbacks: RecorderCallbacks,
) -> Result<Box<dyn RecorderBackend>> {
    Ok(Box::new(recorder::MacRecorder::new(options, callbacks)?))
}

#[cfg(target_os = "macos")]
pub(crate) fn list_system_audio_devices() -> Result<Vec<AudioDevice>> {
    audio::list_system_audio_devices()
}

#[cfg(target_os = "macos")]
pub(crate) fn list_microphones() -> Result<Vec<AudioDevice>> {
    audio::list_microphones()
}

#[cfg(target_os = "macos")]
pub(crate) fn default_system_audio_device() -> Result<Option<AudioDevice>> {
    audio::default_system_audio_device()
}

#[cfg(target_os = "macos")]
pub(crate) fn default_microphone() -> Result<Option<AudioDevice>> {
    audio::default_microphone()
}

#[cfg(target_os = "macos")]
pub(crate) fn list_cameras() -> Result<Vec<CameraDevice>> {
    camera::list_cameras()
}

/// The displays in the order FFmpeg numbers them, on the desktop's pixel grid, and whether each is the main one.
#[cfg(target_os = "macos")]
pub(crate) fn desktop_screens() -> Vec<(crate::PixelRect, bool)> {
    let displays = sck::active_displays();
    let scale = config::desktop_pixels_per_point(&displays);
    displays.iter().enumerate().map(|(i, d)| (d.bounds_desktop_pixels(scale), i == 0)).collect()
}
