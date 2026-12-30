//! The logic of ShareX's tools (`ShareX.Tools`), with no UI: each tool is a module that takes plain inputs and returns
//! plain results, so the window can be built on top of it and the behaviour is tested without one. Hot-path crates do
//! not depend on this crate (R003 §6 rule 2).

pub mod analyze_image;
pub mod animated_gif_maker;
pub mod animated_gif_trimmer;
mod batch;
pub mod borderless_window;
pub mod color_picker;
pub mod directory_indexer;
mod gif_encoder;
pub mod hash_checker;
pub mod icon_converter;
pub mod image_comparer;
pub mod image_combiner;
pub mod image_converter;
pub mod image_resizer;
pub mod image_splitter;
pub mod image_thumbnailer;
pub mod image_watermark;
pub mod inspect_window;
pub mod metadata;
pub mod monitor_test;
pub mod mouse_highlighter;
pub mod network_monitor;
pub mod ocr;
pub mod qr_code;
pub mod ruler;
pub mod screen_color_picker;
pub mod video_converter;
pub mod video_thumbnailer;
pub mod video_trimmer;

mod sys;
mod transcode;
#[cfg(test)]
mod test_support;
