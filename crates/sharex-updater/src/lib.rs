//! The updater of ShareX: the release manifest, the safe unpacking of a payload and the A/B slots.
//!
//! The app's update check and the launcher use it to install a release without being tricked into it:
//!
//! - The manifest of the release says what may be installed, for which system, and it may never be older than
//!   what is running. Platform trust comes from OS code signing (Authenticode on Windows, Developer ID +
//!   notarization on macOS) and package managers on Linux.
//! - A payload is unpacked into a folder that was just made inside the slot root, and only the files the manifest
//!   lists are written. A name that points outside, a link, a name that Windows reads its own way and two names that
//!   are the same file are all refused, and every file that is written is hashed again.
//! - The slots remember which of the two folders is the good one, which one is being tried, and which versions
//!   failed so badly that they must not be offered again.
//! - Putting a new version in place ([`swap`]): the slot swap, the Windows installer and the macOS bundle. The installer
//!   is written to the updates folder and started from there; the bundle is exchanged where it is installed.

pub mod error;
pub mod extract;
pub mod manifest;
pub mod mode;
pub mod slots;
pub mod swap;
pub mod sys;
#[doc(hidden)]
pub mod test_support;
pub mod version;

#[cfg(test)]
mod tests;
