//! The Video editor's core, without any window: the [`model`] of a project, its [`edit`]s and [`history`], reading
//! media ([`probe`], [`source`]), the [`scene`] at a moment, the [`compositor`] that draws it and the [`mixer`] of its
//! sound, the [`player`], the [`export`] and the project [`file`]. The Video trimmer plays a video as a project too,
//! and keeps a [`trim::Span`] of it.

pub mod compositor;
mod drawing;
pub mod edit;
pub mod export;
pub mod file;
mod gpu;
pub mod history;
pub mod mixer;
pub mod model;
pub mod player;
pub mod pointer;
pub mod previews;
pub mod probe;
pub mod scene;
pub mod source;
pub mod trim;

pub use sharex_media::time;

/// The font families of this computer that text can be written in.
pub fn font_families() -> &'static [String] {
    sharex_render::text::font_families()
}
