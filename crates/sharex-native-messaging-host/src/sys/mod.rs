//! Starting ShareX and showing a message box. The C# host is Windows-only; here macOS and Linux register it too, with
//! manifest files (#500), and get a plain process start and a line on standard error instead of a message box.

/// The icon of a message box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Information,
    Error,
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

#[cfg(not(windows))]
mod other;
#[cfg(not(windows))]
pub use other::*;
