//! Native Windows recording backend (SR-02, #589):
//! `Windows.Graphics.Capture` + D3D11 + WASAPI + Media Foundation H.264/HEVC/AAC + camera PiP + shared GIF.

mod audio;
mod camera;
mod capture;
mod devices;
mod encoder;
mod graphics;
pub(crate) mod layout;
mod recorder;

pub use devices::exclude_window_from_capture;

use crate::{AudioDevice, CameraDevice, RecorderBackend, RecorderCallbacks, RecordingOptions};
use anyhow::Result;

pub(crate) fn create_native_recorder(
    options: RecordingOptions,
    callbacks: RecorderCallbacks,
) -> Result<Box<dyn RecorderBackend>> {
    Ok(Box::new(recorder::WindowsRecorder::new(
        options, callbacks,
    )?))
}

pub(crate) fn desktop_screens() -> Vec<(crate::PixelRect, bool)> {
    capture::desktop_screens()
}

pub(crate) fn list_system_audio_devices() -> Result<Vec<AudioDevice>> {
    devices::list_system_audio_devices()
}

pub(crate) fn list_microphones() -> Result<Vec<AudioDevice>> {
    devices::list_microphones()
}

pub(crate) fn default_system_audio_device() -> Result<Option<AudioDevice>> {
    devices::default_system_audio_device()
}

pub(crate) fn default_microphone() -> Result<Option<AudioDevice>> {
    devices::default_microphone()
}

pub(crate) fn list_cameras() -> Result<Vec<CameraDevice>> {
    devices::list_cameras()
}
