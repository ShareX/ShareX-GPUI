//! The annotation model and editing session shared by the Image Editor and Region Capture.
//!
//! - [`model`]: annotations and their geometry, hit tests and transforms.
//! - [`editor`]: the document, tools, selection, pointer interactions and undo history.
//! - [`options`]: the remembered tool options, compatible with ShareX's `ImageEditorOptions` JSON.
//!
//! Everything is in image pixel coordinates and has no UI or rendering dependency.

pub mod balloon;
pub mod canvas_resize;
pub mod crop;
pub mod editor;
pub mod geometry;
pub mod model;
pub mod options;

pub use editor::{spotlight_opacity, Changes, Document, Editor, Handle, ImageTransform, Modifiers, PressResult, TextMeasure};
pub use geometry::{IntRect, Point, Rect};
pub use model::*;
pub use options::{EditorOptions, ToolOptionVisibility, ToolbarItemOptions};
pub use sharex_theme::Rgba8;
