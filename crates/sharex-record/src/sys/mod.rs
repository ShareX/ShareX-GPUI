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

#[cfg(target_os = "windows")]
use windows as native;
#[cfg(target_os = "linux")]
use linux as native;
#[cfg(target_os = "macos")]
use macos as native;

pub(crate) use native::{
    KeepAwake, create_native_recorder, default_microphone, default_system_audio_device, list_cameras, list_microphones,
    list_system_audio_devices, start_sound_streams,
};

/// Whether the recorder can tone-map an HDR display ([`crate::RecordingOptions::hdr_tone_mapping`], Windows and macOS).
pub const CAN_TONE_MAP_HDR: bool = cfg!(any(target_os = "windows", target_os = "macos"));

/// A system without a recording backend, and so without devices.
#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
mod native {
    use crate::sound::SoundStreams;
    use crate::{AudioDevice, AudioMixer, CameraDevice, RecorderBackend, RecorderCallbacks, RecordingOptions};
    use anyhow::{Result, bail};
    use std::sync::Arc;

    pub(crate) struct KeepAwake;

    impl KeepAwake {
        pub(crate) fn start(_: &str) -> Result<Self> {
            bail!("Not supported on this platform.")
        }
    }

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

#[cfg(target_os = "linux")]
pub(crate) use linux::{default_token_store_path, has_va_api_device};
#[cfg(all(target_os = "linux", test))]
pub(crate) use linux::discover_render_devices;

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
    return windows::adapter_vendors().contains(&vendor);
    #[cfg(not(target_os = "windows"))]
    {
        vendor == NVIDIA && std::path::Path::new("/dev/nvidiactl").exists()
    }
}
