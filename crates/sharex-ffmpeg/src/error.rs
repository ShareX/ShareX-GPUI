use crate::sys;
use std::ffi::{c_int, CStr};
use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

/// A failed FFmpeg call: what was being done, and FFmpeg's reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    message: String,
    missing: bool,
    old_system: bool,
}

/// `AVERROR(EAGAIN)`: the codec wants more input, or its output taken first. FFmpeg uses the C library's number.
pub(crate) const AGAIN: c_int = if cfg!(target_os = "macos") { -35 } else { -11 };
/// `AVERROR_EOF`.
pub(crate) const END: c_int = tag(*b"EOF ");
/// `AVERROR_INVALIDDATA`.
pub(crate) const INVALID: c_int = tag(*b"INDA");

/// `-MKTAG(...)`, as FFmpeg numbers its own errors.
const fn tag(name: [u8; 4]) -> c_int {
    -c_int::from_le_bytes(name)
}

impl Error {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self { message: message.into(), missing: false, old_system: false }
    }

    pub(crate) fn missing(message: impl Into<String>) -> Self {
        Self { message: message.into(), missing: true, old_system: false }
    }

    pub(crate) fn old_system(message: impl Into<String>) -> Self {
        Self { message: message.into(), missing: true, old_system: true }
    }

    pub(crate) fn code(doing: &str, code: c_int) -> Self {
        let mut buffer = [0u8; 128];
        // SAFETY: the buffer's own length is given, and FFmpeg always ends the text with a NUL.
        let reason = unsafe {
            sys::av_strerror(code, buffer.as_mut_ptr().cast(), buffer.len());
            CStr::from_ptr(buffer.as_ptr().cast()).to_string_lossy().into_owned()
        };
        Self { message: format!("{doing}: {reason}"), missing: false, old_system: false }
    }

    /// Whether FFmpeg's libraries themselves could not be loaded.
    pub fn is_missing_library(&self) -> bool {
        self.missing
    }

    /// Whether they could not be loaded on a macOS older than they are built for ([`crate::OLDEST_MACOS`]).
    pub fn is_old_system(&self) -> bool {
        self.old_system
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// `code` as a result: FFmpeg's functions give a negative number on failure.
pub(crate) fn check(doing: &str, code: c_int) -> Result<c_int> {
    if code < 0 { Err(Error::code(doing, code)) } else { Ok(code) }
}
