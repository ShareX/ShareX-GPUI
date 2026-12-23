//! What the path tools share (`Tools/PathToolBase.cs`): the path they work on, how a change is shown, the overlay
//! and the Make buttons.

use sharex_l10n::photo_editor as s;
use sharex_l10n::tr;

use super::{EditorCommand, EditorHost, Overlay, OverlayPen, ToolOption, push_history};
use crate::document::{ActivePath, PhotoDocument, format1};
use crate::layer::{Layer, LayerContent, LayerId};
use crate::shape::ShapeContent;
use crate::vector::{PathAnchor, PathHit, SubPath, VectorPath};

/// Whether a pen draws a new shape layer or a path (`PathToolMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PathToolMode {
    Shape,
    #[default]
    Path,
}

impl PathToolMode {
    pub const ALL: [PathToolMode; 2] = [PathToolMode::Shape, PathToolMode::Path];

    pub fn name(self) -> &'static str {
        tr(match self {
            PathToolMode::Shape => s::Enum_PathToolMode_Shape,
            PathToolMode::Path => s::Enum_PathToolMode_Path,
        })
    }
}

/// The path a tool works on: a shape layer's path, or the document's active path (a saved path or the work path).
/// C#'s tools hold the `VectorPath` object itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PathTarget {
    Shape(LayerId),
    Active(ActivePath),
}

/// Which document, and which of its states, the anchors and sub-paths a tool holds belong to. C#'s tools hold the
/// objects: an undo or redo takes them out of the document, and another document has others, so the rest of an
/// interaction changes nothing visible. Rust's tools hold places, so they let go of them when this changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Freshness {
    document: u64,
    generation: u64,
}

impl Freshness {
    fn of(host: &dyn EditorHost) -> Self {
        host.document().map_or_else(Self::default, |d| Self { document: d.id(), generation: d.state_generation() })
    }

    /// Notes the document and its state as the ones the held references belong to.
    pub(crate) fn mark(&mut self, host: &dyn EditorHost) {
        *self = Self::of(host);
    }

    /// Whether another document, or a restored state, is there since [`Self::mark`].
    pub(crate) fn is_stale(&self, host: &dyn EditorHost) -> bool {
        host.document().is_none() || *self != Self::of(host)
    }
}

/// Every path of the document and its target: the work path, the saved paths, the shape layers' paths.
fn all_paths(doc: &PhotoDocument) -> Vec<(PathTarget, &VectorPath)> {
    let mut paths: Vec<(PathTarget, &VectorPath)> = Vec::new();
    if let Some(p) = &doc.work_path {
        paths.push((PathTarget::Active(ActivePath::Work), p));
    }
    paths.extend(doc.paths.iter().enumerate().map(|(i, p)| (PathTarget::Active(ActivePath::Saved(i)), &p.path)));
    for layer in doc.all_layers() {
        if let LayerContent::Shape(shape) = &layer.content {
            paths.push((PathTarget::Shape(layer.id()), &shape.path));
        }
    }
    paths
}

/// An anchor a tool holds (C# holds the `PathAnchor` object): its last known path and place, and its id, by which
/// it is found again when other edits move it, in its path or to another one (the work path saved, an earlier
/// saved path deleted). An anchor no longer in the document is gone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct HeldAnchor {
    pub target: PathTarget,
    pub sub: usize,
    pub index: usize,
    pub id: u64,
}

impl HeldAnchor {
    pub(crate) fn new(doc: &PhotoDocument, target: PathTarget, sub: usize, index: usize) -> Option<Self> {
        let id = path_of(doc, target)?.sub_paths.get(sub)?.anchors.get(index)?.id();
        Some(Self { target, sub, index, id })
    }

    /// Where the anchor is now: its path, sub-path and index.
    pub(crate) fn locate(&self, doc: &PhotoDocument) -> Option<(PathTarget, usize, usize)> {
        let find = |path: &VectorPath| {
            path.sub_paths.iter().enumerate().find_map(|(si, s)| s.anchors.iter().position(|a| a.id() == self.id).map(|ai| (si, ai)))
        };
        if let Some(path) = path_of(doc, self.target) {
            if path.sub_paths.get(self.sub).and_then(|s| s.anchors.get(self.index)).is_some_and(|a| a.id() == self.id) {
                return Some((self.target, self.sub, self.index));
            }
            if let Some((s, i)) = find(path) {
                return Some((self.target, s, i));
            }
        }
        all_paths(doc).into_iter().find_map(|(t, p)| find(p).map(|(s, i)| (t, s, i)))
    }

    /// The anchor as it is now.
    pub(crate) fn get(&self, doc: &PhotoDocument) -> Option<PathAnchor> {
        let (t, sub, index) = self.locate(doc)?;
        Some(path_of(doc, t)?.sub_paths[sub].anchors[index])
    }

    /// Changes the anchor where it is now; false when it is gone.
    pub(crate) fn edit(&mut self, host: &mut dyn EditorHost, f: impl FnOnce(&mut PathAnchor)) -> bool {
        let Some((t, sub, index)) = host.document().and_then(|d| self.locate(d)) else { return false };
        let Some(a) = path_mut(host, t).and_then(|p| p.sub_paths.get_mut(sub)?.anchors.get_mut(index)) else { return false };
        f(a);
        (self.target, self.sub, self.index) = (t, sub, index);
        true
    }
}

/// A sub-path a tool holds (C# holds the `SubPath` object), found again by its id as [`HeldAnchor`] is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct HeldSub {
    pub target: PathTarget,
    pub sub: usize,
    pub id: u64,
}

impl HeldSub {
    pub(crate) fn new(doc: &PhotoDocument, target: PathTarget, sub: usize) -> Option<Self> {
        let id = path_of(doc, target)?.sub_paths.get(sub)?.id();
        Some(Self { target, sub, id })
    }

    /// Where the sub-path is now: its path and index.
    pub(crate) fn locate(&self, doc: &PhotoDocument) -> Option<(PathTarget, usize)> {
        let find = |path: &VectorPath| path.sub_paths.iter().position(|s| s.id() == self.id);
        if let Some(path) = path_of(doc, self.target) {
            if path.sub_paths.get(self.sub).is_some_and(|s| s.id() == self.id) {
                return Some((self.target, self.sub));
            }
            if let Some(s) = find(path) {
                return Some((self.target, s));
            }
        }
        all_paths(doc).into_iter().find_map(|(t, p)| find(p).map(|s| (t, s)))
    }

    /// The sub-path where it is now.
    pub(crate) fn get<'a>(&self, doc: &'a PhotoDocument) -> Option<&'a SubPath> {
        let (t, sub) = self.locate(doc)?;
        path_of(doc, t)?.sub_paths.get(sub)
    }

    /// Changes the sub-path where it is now; false when it is gone.
    pub(crate) fn edit(&mut self, host: &mut dyn EditorHost, f: impl FnOnce(&mut SubPath)) -> bool {
        let Some((t, sub)) = host.document().and_then(|d| self.locate(d)) else { return false };
        let Some(s) = path_mut(host, t).and_then(|p| p.sub_paths.get_mut(sub)) else { return false };
        f(s);
        (self.target, self.sub) = (t, sub);
        true
    }
}

/// `Tolerance`: 6 screen pixels in document pixels.
pub(crate) fn tolerance(host: &dyn EditorHost) -> f32 {
    6.0 / host.view().map_or(1.0, |v| v.zoom) as f32
}

/// The path `GetTargetPath` would give, without creating or activating one (for the overlay, which can't change
/// the document; C#'s also makes the work path active there).
pub(crate) fn peek_target(doc: &PhotoDocument, mode: PathToolMode) -> Option<PathTarget> {
    if let Some(layer) = doc.active()
        && matches!(layer.content, LayerContent::Shape(_))
        && (mode == PathToolMode::Shape || doc.active_path.is_none())
    {
        return Some(PathTarget::Shape(layer.id()));
    }
    if let Some(active) = doc.active_path {
        return Some(PathTarget::Active(active));
    }
    doc.work_path.is_some().then_some(PathTarget::Active(ActivePath::Work))
}

/// `GetTargetPath`: the active shape layer's path (in Shape mode, or when no path is active), the active path, or
/// the work path, made active; with `create`, a new empty work path when there is none.
pub(crate) fn target(host: &mut dyn EditorHost, create: bool, mode: PathToolMode) -> Option<PathTarget> {
    let doc = host.document_mut()?;
    if let Some(t @ PathTarget::Shape(_)) = peek_target(doc, mode) {
        return Some(t);
    }
    if let Some(active) = doc.active_path {
        return Some(PathTarget::Active(active));
    }
    if doc.work_path.is_some() {
        doc.active_path = Some(ActivePath::Work);
        return Some(PathTarget::Active(ActivePath::Work));
    }
    if !create {
        return None;
    }
    doc.work_path = Some(VectorPath::default());
    doc.active_path = Some(ActivePath::Work);
    Some(PathTarget::Active(ActivePath::Work))
}

pub(crate) fn path_of(doc: &PhotoDocument, target: PathTarget) -> Option<&VectorPath> {
    match target {
        PathTarget::Shape(id) => match &doc.find_layer(id)?.content {
            LayerContent::Shape(shape) => Some(&shape.path),
            _ => None,
        },
        PathTarget::Active(ActivePath::Saved(i)) => doc.paths.get(i).map(|p| &p.path),
        PathTarget::Active(ActivePath::Work) => doc.work_path.as_ref(),
    }
}

pub(crate) fn path_of_mut(doc: &mut PhotoDocument, target: PathTarget) -> Option<&mut VectorPath> {
    match target {
        PathTarget::Shape(id) => match &mut doc.find_layer_mut(id)?.content {
            LayerContent::Shape(shape) => Some(&mut shape.path),
            _ => None,
        },
        PathTarget::Active(ActivePath::Saved(i)) => doc.paths.get_mut(i).map(|p| &mut p.path),
        PathTarget::Active(ActivePath::Work) => doc.work_path.as_mut(),
    }
}

/// The target's path for changing, through the host.
pub(crate) fn path_mut(host: &mut dyn EditorHost, target: PathTarget) -> Option<&mut VectorPath> {
    path_of_mut(host.document_mut()?, target)
}

/// `PathChanged`: a shape layer's path redraws the canvas, any other path the overlay.
pub(crate) fn path_changed(host: &mut dyn EditorHost) {
    if host.document().and_then(|d| d.active()).is_some_and(|l| matches!(l.content, LayerContent::Shape(_))) {
        host.invalidate_canvas(None);
    } else {
        host.invalidate_overlay();
    }
}

/// Add Anchor Point: a new anchor on the hit segment of the target's path, with its history step.
pub(crate) fn add_anchor(host: &mut dyn EditorHost, target: PathTarget, hit: PathHit) {
    path_mut(host, target).unwrap().insert_anchor(hit.sub_path, hit.index, hit.t);
    path_changed(host);
    push_history(host, tr(s::PathEditTools_AddAnchorPoint));
}

/// Delete Anchor Point: the hit anchor removed from the target's path, and its sub-path with it when fewer than two
/// anchors are left, with its history step.
pub(crate) fn delete_anchor(host: &mut dyn EditorHost, target: PathTarget, hit: PathHit) {
    let p = path_mut(host, target).unwrap();
    p.sub_paths[hit.sub_path].anchors.remove(hit.index);
    if p.sub_paths[hit.sub_path].anchors.len() < 2 {
        p.sub_paths.remove(hit.sub_path);
    }
    path_changed(host);
    push_history(host, tr(s::PathEditTools_DeleteAnchorPoint));
}

/// Convert Point on an anchor with handles: both handles dropped onto the point, with its history step. False,
/// changing nothing, when the anchor has no handles.
pub(crate) fn make_corner(host: &mut dyn EditorHost, held: &mut HeldAnchor) -> bool {
    let a = held.get(host.document().unwrap()).unwrap();
    if !(a.has_in() || a.has_out()) {
        return false;
    }
    held.edit(host, |a| {
        a.r#in = a.point;
        a.out = a.point;
        a.smooth = false;
    });
    path_changed(host);
    push_history(host, tr(s::PathEditTools_ConvertPoint));
    true
}

/// `CreateShapeLayer`: a new shape layer filled with the foreground colour for a new path, made active, with no
/// path active.
pub(crate) fn create_shape_layer(host: &mut dyn EditorHost, path: VectorPath) -> LayerId {
    let fill = host.foreground();
    let doc = host.document_mut().unwrap();
    let number = doc.all_layers().iter().filter(|l| matches!(l.content, LayerContent::Shape(_))).count() + 1;
    let shape = ShapeContent { fill_color: Some(fill), ..ShapeContent::new(path) };
    let layer = Layer::shape(format1(tr(s::EditorCommands_ShapeNumber), number), shape);
    let id = layer.id();
    doc.active_path = None;
    doc.add_layer(layer, None);
    id
}

/// The new path a pen starts in its mode: a new shape layer's, or the target path (made if need be).
pub(crate) fn start_target(host: &mut dyn EditorHost, mode: PathToolMode) -> PathTarget {
    let shape_active = host.document().and_then(|d| d.active()).is_some_and(|l| matches!(l.content, LayerContent::Shape(_)));
    if mode == PathToolMode::Shape && !shape_active {
        PathTarget::Shape(create_shape_layer(host, VectorPath::default()))
    } else {
        target(host, true, mode).unwrap()
    }
}

/// `PathToolBase.DrawOverlay`: the target path, in Path mode whatever the tool's mode (`GetTargetPath(false)`), and
/// its anchors, with `selected` filled when it is still on that path.
pub(crate) fn draw_path(host: &dyn EditorHost, overlay: &mut Overlay, selected: Option<&HeldAnchor>, fresh: &Freshness) {
    let Some(doc) = host.document() else { return };
    let Some(target) = peek_target(doc, PathToolMode::Path) else { return };
    let Some(path) = path_of(doc, target) else { return };
    if path.is_empty() {
        return;
    }
    let selected = selected
        .filter(|_| !fresh.is_stale(host))
        .and_then(|h| h.locate(doc))
        .filter(|(t, _, _)| *t == target)
        .map(|(_, s, i)| (s, i));
    overlay.path(path, OverlayPen::Accent, None);
    overlay.path_anchors(path, &|s, i| selected == Some((s, i)), true);
}

/// C#'s path tools make the work path active whenever they draw (`GetTargetPath(false)` in `DrawOverlay`), so the
/// canvas then shows it with any tool. Rust's overlays can't change the document, so the path tools do it in
/// [`super::Tool::prepare_overlay`], which the window calls just before it draws the overlay.
pub(crate) fn activate_work_path(host: &mut dyn EditorHost) {
    target(host, false, PathToolMode::Path);
}

/// The mode combo the pens show (`EnumCombo(Strings.EditorCommands_ModeColon, ...)`).
pub(crate) fn mode_combo(mode: PathToolMode) -> ToolOption {
    ToolOption::combo(
        "mode",
        Some(tr(s::EditorCommands_ModeColon)),
        PathToolMode::ALL.iter().map(|m| m.name().to_string()).collect(),
        PathToolMode::ALL.iter().position(|&m| m == mode).unwrap_or(0),
        90.0,
    )
}

/// `PenTool.PathOperationButtons`: Make: Selection..., Mask and Shape.
pub(crate) fn path_operation_buttons(options: &mut Vec<ToolOption>) {
    options.push(ToolOption::Separator);
    options.push(ToolOption::Label { text: tr(s::PenTools_MakeColon).into(), tooltip: None });
    options.push(ToolOption::button("makeselection", tr(s::PenTools_SelectionEllipsis)));
    options.push(ToolOption::button("makemask", tr(s::PenTools_Mask)));
    options.push(ToolOption::button("makeshape", tr(s::Enum_ShapeToolMode_Shape)));
}

/// The Make buttons' clicks; true when `id` was one.
pub(crate) fn path_operation(host: &mut dyn EditorHost, id: &str) -> bool {
    let command = match id {
        "makeselection" => EditorCommand::PathToSelection,
        "makemask" => EditorCommand::PathToVectorMask,
        "makeshape" => EditorCommand::PathToShape,
        _ => return false,
    };
    host.run_command(command);
    true
}
