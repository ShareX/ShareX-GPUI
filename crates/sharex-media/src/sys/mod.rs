//! Platform code (R003 §6 rule 4): the sound output of each system.

#[cfg(windows)]
pub(crate) mod wasapi;
#[cfg(windows)]
pub(crate) use wasapi as audio;

#[cfg(target_os = "linux")]
pub(crate) mod pulse;
#[cfg(target_os = "linux")]
pub(crate) use pulse as audio;

#[cfg(target_os = "macos")]
pub(crate) mod coreaudio;
#[cfg(target_os = "macos")]
pub(crate) use coreaudio as audio;
