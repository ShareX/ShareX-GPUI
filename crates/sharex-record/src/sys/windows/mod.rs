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
pub(crate) use graphics::adapter_vendors;
pub(crate) use capture::desktop_screens;
pub(crate) use encoder::{has_media_foundation_encoder, probe_builtin_encoder};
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

/// Tells the `screen-capture-recorder` DirectShow filter what to capture. It takes its area from the registry only
/// (`ScreenRecordingOptions.GetFFmpegCommands`).
pub(crate) fn set_screen_capture_recorder(area: crate::PixelRect, cursor: bool) -> Result<()> {
    use ::windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_DWORD, RegSetKeyValueW};
    use windows_core::{HSTRING, w};
    let values = [
        ("start_x", area.x),
        ("start_y", area.y),
        ("capture_width", area.width as i32),
        ("capture_height", area.height as i32),
        ("default_max_fps", 60),
        ("capture_mouse_default_1", i32::from(cursor)),
    ];
    for (name, value) in values {
        let data = value.to_le_bytes();
        // SAFETY: the strings and the four bytes outlive the call.
        unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, w!("Software\\screen-capture-recorder"), &HSTRING::from(name), REG_DWORD.0, Some(data.as_ptr().cast()), 4)
        }
        .ok()?;
    }
    Ok(())
}
