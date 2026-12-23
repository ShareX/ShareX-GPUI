//! Edit > Free Transform and Edit > Transform (#122 part 7d1, `EditorCommands.Edit.cs`): the Free Transform tool in a
//! mode, the quick rotations and flips applied at once about the layer's (or selection's) middle, and Again.

use std::cell::Cell;

use gpui::{Context, Window};
use sharex_l10n::{photo_editor as s, tr};
use sharex_photo_editor::geometry::{Matrix, Rect};
use sharex_photo_editor::tools::TransformMode;

use crate::window::PhotoEditorWindow;

/// A quick transform: a rotation in degrees, or a flip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Quick {
    Rotate(f32),
    FlipHorizontal,
    FlipVertical,
}

thread_local! {
    /// `_lastTransform`: the last quick transform, which Again repeats.
    static LAST: Cell<Option<Quick>> = const { Cell::new(None) };
}

impl Quick {
    /// `QuickTransform`'s matrix over the bounds: about their middle (`SKRect.MidX`, `MidY`).
    pub(crate) fn matrix(self, bounds: Rect) -> Matrix {
        let (cx, cy) = (bounds.mid_x(), bounds.mid_y());
        // `SKMatrix.CreateScale(sx, sy, px, py)`.
        let scale = |sx: f32, sy: f32| Matrix::new([sx, 0.0, cx - sx * cx, 0.0, sy, cy - sy * cy, 0.0, 0.0, 1.0]);
        match self {
            Quick::FlipHorizontal => scale(-1.0, 1.0),
            Quick::FlipVertical => scale(1.0, -1.0),
            Quick::Rotate(angle) => Matrix::rotation_degrees_about(angle, cx, cy),
        }
    }

    /// Its history name.
    pub(crate) fn name(self) -> String {
        match self {
            Quick::FlipHorizontal => tr(s::EditorCommands_FlipHorizontal).to_string(),
            Quick::FlipVertical => tr(s::EditorCommands_FlipVertical).to_string(),
            Quick::Rotate(angle) => tr(s::EditorCommands_RotateDegrees).replacen("{0}", &angle.to_string(), 1),
        }
    }
}

/// The Edit > Transform command's quick transform, if it is one.
pub(crate) fn quick_for(id: &str) -> Option<Quick> {
    Some(match id {
        "edit.transform.rotate180" => Quick::Rotate(180.0),
        "edit.transform.rotate90cw" => Quick::Rotate(90.0),
        "edit.transform.rotate90ccw" => Quick::Rotate(-90.0),
        "edit.transform.flipH" => Quick::FlipHorizontal,
        "edit.transform.flipV" => Quick::FlipVertical,
        _ => return None,
    })
}

/// The Edit > Transform command's Free Transform mode and history name, if it starts one.
pub(crate) fn mode_for(id: &str) -> Option<(TransformMode, Option<String>)> {
    let named = |mode, key| Some((mode, Some(tr(key).to_string())));
    match id {
        "edit.freeTransform" => Some((TransformMode::Free, None)),
        "edit.transform.scale" => named(TransformMode::Scale, s::EditorCommands_Scale),
        "edit.transform.rotate" => named(TransformMode::Rotate, s::EditorCommands_Rotate),
        "edit.transform.skew" => named(TransformMode::Skew, s::EditorCommands_Skew),
        "edit.transform.distort" => named(TransformMode::Distort, s::EditorCommands_Distort),
        "edit.transform.perspective" => named(TransformMode::Perspective, s::EditorCommands_Perspective),
        _ => None,
    }
}

impl PhotoEditorWindow {
    /// `TransformTool.Begin(mode, name)`: Free Transform on the active layer (or selection) in that mode.
    pub(crate) fn begin_transform(&mut self, mode: TransformMode, name: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.with_tools(window, cx, |m, h| {
            m.begin_transform(h, mode, name);
        });
    }

    /// `QuickTransform`: applied at once (`ApplyImmediate`) and kept for Again.
    pub(crate) fn quick_transform(&mut self, quick: Quick, window: &mut Window, cx: &mut Context<Self>) {
        let name = quick.name();
        self.with_tools(window, cx, |m, h| m.apply_transform(h, &|b| quick.matrix(b), &name));
        LAST.with(|l| l.set(Some(quick)));
    }

    /// Edit > Transform > Again: the last quick transform, if there was one.
    pub(crate) fn transform_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(quick) = LAST.with(|l| l.get()) {
            self.quick_transform(quick, window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_transforms() {
        let b = Rect::from_xywh(0.0, 0.0, 10.0, 4.0);
        // A horizontal flip about x = 5: x' = 10 - x.
        assert_eq!(Quick::FlipHorizontal.matrix(b).values, [-1.0, 0.0, 10.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
        assert_eq!(Quick::FlipVertical.matrix(b).values, [1.0, 0.0, 0.0, 0.0, -1.0, 4.0, 0.0, 0.0, 1.0]);
        assert_eq!(Quick::Rotate(-90.0).name(), tr(s::EditorCommands_RotateDegrees).replacen("{0}", "-90", 1));
        assert_eq!(quick_for("edit.transform.rotate90cw"), Some(Quick::Rotate(90.0)));
        assert_eq!(mode_for("edit.freeTransform"), Some((TransformMode::Free, None)));
        assert!(mode_for("edit.transform.rotate90cw").is_none());
    }
}
