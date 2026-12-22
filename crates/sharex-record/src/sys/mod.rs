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
mod linux;
#[cfg(any(target_os = "macos", test))]
pub mod macos;

use crate::{AudioDevice, CameraDevice, RecorderBackend, RecorderCallbacks, RecordingOptions};
use anyhow::Result;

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

pub(crate) fn create_native_recorder(
    options: RecordingOptions,
    callbacks: RecorderCallbacks,
) -> Result<Box<dyn RecorderBackend>> {
    #[cfg(target_os = "windows")]
    {
        windows::create_native_recorder(options, callbacks)
    }
    #[cfg(target_os = "linux")]
    {
        linux::create_native_recorder(options, callbacks)
    }
    #[cfg(target_os = "macos")]
    {
        macos::create_native_recorder(options, callbacks)
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        let _ = (options, callbacks);
        anyhow::bail!("Native screen recording is not supported on this platform.")
    }
}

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

pub(crate) fn list_system_audio_devices() -> Result<Vec<AudioDevice>> {
    #[cfg(target_os = "windows")]
    {
        windows::list_system_audio_devices()
    }
    #[cfg(target_os = "linux")]
    {
        linux::list_system_audio_devices()
    }
    #[cfg(target_os = "macos")]
    {
        macos::list_system_audio_devices()
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        Ok(Vec::new())
    }
}

pub(crate) fn list_microphones() -> Result<Vec<AudioDevice>> {
    #[cfg(target_os = "windows")]
    {
        windows::list_microphones()
    }
    #[cfg(target_os = "linux")]
    {
        linux::list_microphones()
    }
    #[cfg(target_os = "macos")]
    {
        macos::list_microphones()
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        Ok(Vec::new())
    }
}

pub(crate) fn default_system_audio_device() -> Result<Option<AudioDevice>> {
    #[cfg(target_os = "windows")]
    {
        windows::default_system_audio_device()
    }
    #[cfg(target_os = "linux")]
    {
        linux::default_system_audio_device()
    }
    #[cfg(target_os = "macos")]
    {
        macos::default_system_audio_device()
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        Ok(None)
    }
}

pub(crate) fn default_microphone() -> Result<Option<AudioDevice>> {
    #[cfg(target_os = "windows")]
    {
        windows::default_microphone()
    }
    #[cfg(target_os = "linux")]
    {
        linux::default_microphone()
    }
    #[cfg(target_os = "macos")]
    {
        macos::default_microphone()
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        Ok(None)
    }
}

pub(crate) fn list_cameras() -> Result<Vec<CameraDevice>> {
    #[cfg(target_os = "windows")]
    {
        windows::list_cameras()
    }
    #[cfg(target_os = "linux")]
    {
        linux::list_cameras()
    }
    #[cfg(target_os = "macos")]
    {
        macos::list_cameras()
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        Ok(Vec::new())
    }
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
