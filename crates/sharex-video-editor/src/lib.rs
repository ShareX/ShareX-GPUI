//! The Video editor's core, without any window: the [`model`] of a project, its [`edit`]s and [`history`], reading media
//! ([`probe`], [`source`]), the [`compositor`] that draws it and the [`mixer`] of its sound, the [`player`], the
//! [`export`] and the project [`file`].

pub mod compositor;
pub mod edit;
pub mod export;
pub mod file;
mod gpu;
pub mod history;
pub mod mixer;
pub mod model;
pub mod player;
pub mod previews;
pub mod probe;
pub mod source;
pub mod time;
