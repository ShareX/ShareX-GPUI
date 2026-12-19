//! What went wrong. Every error here means the same thing: the update does not happen and the version that is
//! running keeps running. Nothing is half written and nothing is installed on a doubt.

use std::fmt;

/// The result of a step of the updater.
pub type Result<T> = std::result::Result<T, UpdaterError>;

/// Why a step of the updater failed.
#[derive(Debug, Clone)]
pub enum UpdaterError {
    /// A file could not be read or written.
    Io(String),
    /// The bytes are not a manifest this build can read.
    Manifest(String),
    /// The manifest is for another product, another repository, another schema or another system.
    NotForUs(String),
    /// The manifest is not newer than what is running: a downgrade or a replay of an old one.
    Downgrade(String),
    /// The channel of the manifest is not the channel the user follows.
    Channel(String),
    /// The archive is not safe to unpack.
    Archive(String),
    /// A file is not what the manifest says it is.
    Digest(String),
    /// The slot state cannot be read or written safely.
    State(String),
}

impl UpdaterError {
    /// The message, for the log and for the error the user sees.
    pub fn message(&self) -> &str {
        match self {
            UpdaterError::Io(m)
            | UpdaterError::Manifest(m)
            | UpdaterError::NotForUs(m)
            | UpdaterError::Downgrade(m)
            | UpdaterError::Channel(m)
            | UpdaterError::Archive(m)
            | UpdaterError::Digest(m)
            | UpdaterError::State(m) => m,
        }
    }
}

impl fmt::Display for UpdaterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for UpdaterError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_error_carries_its_message() {
        let error = UpdaterError::Archive("the archive holds a symlink".into());
        assert_eq!(error.to_string(), "the archive holds a symlink");
        assert_eq!(error.message(), "the archive holds a symlink");
    }
}
