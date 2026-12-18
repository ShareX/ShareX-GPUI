//! Visual parity checks (a UI visually identical to the Avalonia ShareX, judged by comparing screenshots,
//! not by opinion). Two screenshots of the same screen go in; a report and three images come out. No window and no
//! platform code, so it runs the same on Windows, macOS and Linux and in CI.
//!
//! The outputs follow the idea of the comparison scripts in CubityFirst's `sharexrs` repository (side by side, a diff
//! with the changed pixels marked, an overlay to spot offsets, the bounding boxes of the differing areas, cropping
//! the Windows window border). The code here is our own.

pub mod align;
pub mod batch;
pub mod compare;
pub mod rows;

pub use compare::{compare, crop_border, CompareOptions, Comparison, Rect, Region, Report};
