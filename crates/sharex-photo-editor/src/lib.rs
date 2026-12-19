//! The Photo editor's core, ported from `legacy/ShareX.PhotoEditor/Core` (PE-01, #121): the document, layers, blend
//! modes, the compositor, history (undo and redo) and the layer commands. It has no window, no UI framework and no
//! async runtime, so it builds and tests the same on Windows, Linux and macOS. The window (PE-02) and the tools and
//! imaging (PE-03) build on it.
//!
//! - [`PhotoDocument`] holds the layer tree, the selection, the overlay items and the [`History`]; its methods are
//!   the document operations and the Layer menu's commands ([`commands`]).
//! - [`compositor`] flattens a document or a set of layers into a premultiplied RGBA [`tiny_skia::Pixmap`].
//! - [`blend`] has the blend modes and the CPU blend maths painting tools use; [`layer_ops`] paints onto and erases
//!   pixel layers through a coverage mask and the selection.
//! - [`transforms`] has the Image menu's transforms (crop, resize, canvas size, rotate, flip, perspective crop),
//!   which resample through [`resample`] as Skia does.
//! - [`imaging`] has the pixel maths of `ShareX.PhotoEditor/Imaging` (PE-03): colour spaces, lookup tables, bitmap
//!   and mask operations.
//! - [`image_io`] opens and saves documents: the layered project file ([`project`], `.sxpe`) and flat images, with
//!   the pixels SkiaSharp would read and write.
//!
//! Pixels are premultiplied RGBA. Surfaces are shared between the document and its history until written
//! ([`Surface::make_mut`]), as the C# copy-on-write surfaces are. Names shown to the user come from the C#
//! `ShareX.PhotoEditor` catalog through `sharex-l10n`.
//!
//! The tests in `tests/` compare against golden files the C# core (ShareX 22.5's `ShareX.PhotoEditor`) wrote from
//! fixed documents.

pub mod adjustment;
pub mod blend;
pub mod color;
pub mod commands;
pub mod compositor;
pub mod document;
pub mod effect_text;
pub mod font;
mod glyph_paths;
mod glyphs;
pub mod geometry;
pub mod history;
pub mod image_io;
pub mod imaging;
pub mod items;
mod json;
mod codec;
mod cut_off;
mod cut_off_jpeg;
mod sys;
pub mod kinds;
pub mod layer;
pub mod layer_ops;
pub mod path_measure;
pub mod project;
pub mod resample;
pub mod resources;
pub mod sample;
pub mod skia;
pub mod style;
pub mod transforms;
pub mod shape;
pub mod sk_path;
pub mod surface;
pub mod text;
pub mod tools;
pub mod vector;

pub use blend::LayerBlendMode;
pub use color::Color;
pub use commands::{CommandOutcome, DropPosition, LayerAlignment, MaskMode};
pub use document::{Changes, Invalidation, PhotoDocument};
pub use geometry::{Matrix, Point, PointI, Rect, RectI, Size};
pub use history::{DocumentState, EntryId, History, HistoryEntry};
pub use adjustment::{AdjustmentKind, AdjustmentSettings, ColorLut};
pub use kinds::{AdjustmentContent, FillContent, FillKind, FrameContent, SmartFilter, SmartFilterRecipe, SmartObjectContent};
pub use layer::{GroupContent, Layer, LayerContent, LayerId, LayerKind, RasterContent};
pub use resample::{ResampleMethod, Sampling};
/// C#'s `string.Format` of a catalog string, in one pass, so text put in for `{0}` is never read for `{1}`.
pub use tools::format_args as string_format;
pub use resources::{BrushPreset, BrushTipShape, GradientDefinition, GradientStop, GradientType, PatternDefinition};
pub use style::LayerStyle;
pub use transforms::CanvasAnchor;
pub use shape::{ShapeContent, StrokeCap, StrokeJoin, StrokePosition};
pub use surface::{Mask, Surface};
pub use text::{TextAlignment, TextAntiAlias, TextContent};
pub use vector::{FillType, NamedPath, PathAnchor, SubPath, VectorPath};

/// tiny-skia, whose `Pixmap` the compositor renders into.
pub use tiny_skia;
