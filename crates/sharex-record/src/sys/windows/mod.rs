//! Native Windows recording backend (SR-02, #589):
//! `Windows.Graphics.Capture` + D3D11 + WASAPI + Media Foundation H.264/HEVC/AAC + camera PiP + shared GIF.

mod audio;
mod awake;
mod camera;
mod capture;
mod devices;
mod encoder;
mod graphics;
pub(crate) mod layout;
mod recorder;

pub use devices::exclude_window_from_capture;
pub(crate) use awake::KeepAwake;
pub(crate) use graphics::adapter_vendors;
pub(crate) use encoder::has_media_foundation_encoder;
pub(crate) use devices::{
    default_microphone, default_system_audio_device, list_cameras, list_microphones, list_system_audio_devices,
};

use crate::sound::SoundStreams;
use crate::{AudioMixer, RecorderBackend, RecorderCallbacks, RecordingOptions};
use anyhow::Result;
use std::sync::Arc;

impl SoundStreams for audio::WasapiCapture {
    fn failure(&self) -> Option<String> {
        self.failure()
    }
}

/// Records the sound `options` ask for into `mixer`.
pub(crate) fn start_sound_streams(options: &RecordingOptions, mixer: Arc<AudioMixer>) -> Result<Box<dyn SoundStreams>> {
    let capture = audio::WasapiCapture::new(options, mixer)?;
    // A screen recording goes on without system audio; here there would be nothing but silence.
    anyhow::ensure!(capture.sources > 0, "Windows has no available default system audio output device.");
    capture.start();
    Ok(Box::new(capture))
}

pub(crate) fn create_native_recorder(
    options: RecordingOptions,
    callbacks: RecorderCallbacks,
) -> Result<Box<dyn RecorderBackend>> {
    Ok(Box::new(recorder::WindowsRecorder::new(
        options, callbacks,
    )?))
}
