//! The Audio editor's core, without any window: the [`model`] of a project and its [`edit`]s, the decoded sound of its files
//! ([`library`]), the [`effects`] and what they [`measure`], the [`engine`] that mixes it all, the [`player`], the [`recorder`], the [`export`] and the project [`file`].
//! What it shares with the Video editor is in `sharex-media`.

mod chain;
pub mod edit;
pub mod effects;
pub mod engine;
pub mod export;
mod fft;
pub mod file;
pub mod library;
mod loudness;
pub mod measure;
pub mod model;
pub mod player;
pub mod recorder;
mod stretch;
pub mod waveform;

pub use sharex_media::{files, history, time};
