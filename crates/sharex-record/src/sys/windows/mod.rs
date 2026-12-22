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
