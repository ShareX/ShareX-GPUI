//! OS-specific native recording backends (R003 §6 rule 4).
//!
//! All `cfg(target_os)` selection for `sharex-record` lives in this module so
//! Windows (#589), Linux (#590), and macOS (#591) can be implemented independently.

#[cfg(target_os = "windows")]
pub mod windows;
#[cfg(all(test, not(target_os = "windows")))]
#[path = "windows/layout.rs"]
mod windows_layout;
#[cfg(target_os = "linux")]
pub(crate) mod linux;
#[cfg(any(target_os = "macos", test))]
pub mod macos;

#[cfg(target_os = "windows")]
use windows as native;
#[cfg(target_os = "linux")]
use linux as native;
#[cfg(target_os = "macos")]
use macos as native;

pub(crate) use native::{
    create_native_recorder, default_microphone, default_system_audio_device, list_cameras, list_microphones,
    list_system_audio_devices, start_sound_streams,
};

use crate::RecordingOptions;
use anyhow::Result;

/// A system without a recording backend: no devices, and FFmpeg is the only recorder.
#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
mod native {
    use crate::sound::SoundStreams;
    use crate::{AudioDevice, AudioMixer, CameraDevice, RecorderBackend, RecorderCallbacks, RecordingOptions};
    use anyhow::{Result, bail};
    use std::sync::Arc;

    pub(crate) fn create_native_recorder(_: RecordingOptions, _: RecorderCallbacks) -> Result<Box<dyn RecorderBackend>> {
        bail!("Native screen recording is not supported on this platform.")
    }

    pub(crate) fn start_sound_streams(_: &RecordingOptions, _: Arc<AudioMixer>) -> Result<Box<dyn SoundStreams>> {
        bail!("Recording sound is not supported on this platform.")
    }

    pub(crate) fn list_system_audio_devices() -> Result<Vec<AudioDevice>> {
        Ok(Vec::new())
    }

    pub(crate) fn list_microphones() -> Result<Vec<AudioDevice>> {
        Ok(Vec::new())
    }

    pub(crate) fn default_system_audio_device() -> Result<Option<AudioDevice>> {
        Ok(None)
    }

    pub(crate) fn default_microphone() -> Result<Option<AudioDevice>> {
        Ok(None)
    }

    pub(crate) fn list_cameras() -> Result<Vec<CameraDevice>> {
        Ok(Vec::new())
    }
}

/// A command for FFmpeg, a console program. On Windows it opens no console window (`CreateNoWindow = true`):
/// ShareX is a GUI program, so without the flag every launch flashes a console, redirected pipes or not.
pub(crate) fn console_command(program: &std::path::Path) -> std::process::Command {
    #[allow(unused_mut)]
    let mut command = std::process::Command::new(program);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// The desktop's monitors in desktop pixels and whether each is the primary one, for FFmpeg's `ddagrab` and
/// `avfoundation`, which capture one monitor at a time (none on Linux, whose sources take the whole desktop).
pub(crate) fn desktop_screens() -> Vec<(crate::PixelRect, bool)> {
    #[cfg(target_os = "windows")]
    {
        windows::desktop_screens()
    }
    #[cfg(target_os = "macos")]
    {
        macos::desktop_screens()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        Vec::new()
    }
}

#[cfg(target_os = "linux")]
pub(crate) use linux::{discover_render_devices, has_va_api_device};

/// NVIDIA's number as a maker of PCI devices.
#[cfg(any(target_os = "linux", target_os = "windows", test))]
pub(crate) const NVIDIA: u32 = 0x10DE;
/// AMD's number as a maker of PCI devices.
#[cfg(any(target_os = "linux", target_os = "windows", test))]
pub(crate) const AMD: u32 = 0x1002;
/// Intel's number as a maker of PCI devices.
#[cfg(any(target_os = "linux", target_os = "windows", test))]
pub(crate) const INTEL: u32 = 0x8086;

/// Whether this computer has a graphics adapter of `vendor` whose encoder FFmpeg can use, without loading its driver.
/// Outside Windows that is only NVIDIA's own driver.
#[cfg(any(target_os = "linux", target_os = "windows", test))]
pub(crate) fn has_adapter_of(vendor: u32) -> bool {
    #[cfg(target_os = "windows")]
    return windows::has_adapter_of(vendor);
    #[cfg(not(target_os = "windows"))]
    {
        vendor == NVIDIA && std::path::Path::new("/dev/nvidiactl").exists()
    }
}

#[cfg(target_os = "linux")]
pub use linux::gpu_helper::maybe_run_gpu_encode_helper;

/// The screen frames FFmpeg reads on stdin when it cannot grab the screen itself.
pub(crate) fn open_raw_frame_source(
    options: &RecordingOptions,
) -> Result<(Box<dyn crate::ffmpeg::RawFrameSource>, (u32, u32))> {
    #[cfg(target_os = "linux")]
    {
        linux::open_raw_frame_source(options)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = options;
        anyhow::bail!("The raw video pipe source is only available on Linux.")
    }
}

/// Whether the `ffmpeg` that is packaged beside ShareX starts on this system. On Apple silicon it is Homebrew's, which is
/// built for macOS 15 (`sharex_ffmpeg::OLDEST_MACOS`), and ShareX runs on older ones too.
pub(crate) fn packaged_ffmpeg_starts() -> bool {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    return macos::current_macos_version().major >= 15;
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    true
}

/// Additional system directories searched after `Tools/` and `PATH` when locating `ffmpeg`.
///
/// Apps launched from Finder or the Dock on macOS inherit launchd's default `PATH`
/// (`/usr/bin:/bin:/usr/sbin:/sbin`), omitting Homebrew's bin directories (#1507).
pub(crate) fn extra_ffmpeg_search_dirs(os: sharex_session::Os) -> &'static [&'static str] {
    match os {
        sharex_session::Os::MacOs => &["/opt/homebrew/bin", "/usr/local/bin"],
        sharex_session::Os::Windows | sharex_session::Os::Linux | sharex_session::Os::Other => &[],
    }
}
