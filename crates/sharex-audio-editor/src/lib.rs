//! The Audio editor's core, without any window: the [`model`] of a project and its [`edit`]s, the decoded sound of its files
//! ([`library`]), the [`engine`] that mixes them, the [`player`], the [`recorder`], the [`export`] and the project [`file`].
//! What it shares with the Video editor is in `sharex-media`.

pub mod edit;
pub mod engine;
pub mod export;
pub mod file;
pub mod library;
pub mod model;
pub mod player;
pub mod recorder;
mod stretch;
pub mod waveform;

pub use sharex_media::{files, history, time};
