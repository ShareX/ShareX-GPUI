//! The updater of ShareX: the signed release manifest, the safe unpacking of a payload and the A/B slots.
//!
//! Three things live here, and they are the three things the launcher needs to install a release without being
//! tricked into it:
//!
//! - The manifest of the release is signed with Ed25519 and is checked over the exact bytes that were downloaded,
//!   with a key that is baked into the build. The manifest says what may be installed, for which system, and it may
//!   never be older than what is running.
//! - A payload is unpacked into a folder that was just made inside the slot root, and only the files the manifest
//!   lists are written. A name that points outside, a link, a name that Windows reads its own way and two names that
//!   are the same file are all refused, and every file that is written is hashed again.
//! - The slots remember which of the two folders is the good one, which one is being tried, and which versions
//!   failed so badly that they must not be offered again.
//!
//! Nothing here starts a program or writes to the disk outside the slot root: the launcher owns that part.

pub mod error;
pub mod extract;
pub mod keys;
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
