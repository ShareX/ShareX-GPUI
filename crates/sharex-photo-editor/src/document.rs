//! The layered document (`Core/PhotoDocument.cs`).
//!
//! The C# document raises `Invalidated` and `StructureChanged` events; here the document collects the same
//! notifications in [`Changes`] and the window takes them with [`PhotoDocument::take_changes`] when it redraws.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use sharex_l10n::photo_editor as s;

use crate::blend::LayerBlendMode;
use crate::color::Color;
use crate::geometry::RectI;
use crate::history::{DocumentState, History};
use crate::items::{AlphaChannel, ChannelView, ColorSamplerPoint, CountGroup, CountItem, Guide, NoteItem, SliceItem};
use crate::layer::{Layer, LayerContent, LayerId};
use crate::surface::{Mask, Surface};
use crate::vector::{NamedPath, VectorPath};

static UNTITLED: AtomicU64 = AtomicU64::new(0);

/// Replaces `{0}` in a .NET format string from the catalogs.
pub(crate) fn format1(template: &str, arg: impl std::fmt::Display) -> String {
    template.replace("{0}", &arg.to_string())
}

/// Pixels that need redrawing (`Invalidated`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Invalidation {
    All,
    /// A document rectangle; several invalidations are joined into their bounds.
    Area(RectI),
}

/// What changed since the window last looked (`Invalidated` and `StructureChanged`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// The layer structure, the selection or other non-pixel state changed (`StructureChanged`).
    pub structure: bool,
    pub pixels: Option<Invalidation>,
}

/// The path the pen tools edit (`ActivePath`): a saved path or the work path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivePath {
    /// An index into [`PhotoDocument::paths`].
    Saved(usize),
    Work,
}

/// A layered image document (`PhotoDocument`).
#[derive(Debug)]
pub struct PhotoDocument {
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub resolution: f32,
    pub(crate) root: Layer,
    pub active_layer: Option<LayerId>,
    /// Layers selected in the Layers panel (the active layer is always treated as selected).
    pub selected_layer_ids: HashSet<LayerId>,
    /// Painting targets the active layer's mask instead of its pixels.
    pub editing_mask: bool,
    pub(crate) selection: Option<Mask>,
    pub(crate) last_selection: Option<Mask>,
    pub quick_mask: bool,
    pub channel_view: ChannelView,
    pub channels: Vec<AlphaChannel>,
    /// Index into [`Self::channels`].
    pub active_channel: Option<usize>,
    pub guides: Vec<Guide>,
    pub notes: Vec<NoteItem>,
    pub counts: Vec<CountItem>,
    pub count_groups: Vec<CountGroup>,
    pub active_count_group: i32,
    pub samplers: Vec<ColorSamplerPoint>,
    pub slices: Vec<SliceItem>,
    pub paths: Vec<NamedPath>,
    pub work_path: Option<VectorPath>,
    pub active_path: Option<ActivePath>,
    pub file_path: Option<PathBuf>,
    pub title: String,
    pub is_dirty: bool,
    pub(crate) history: History,
    changes: Changes,
    state_generation: u64,
    layers_generation: u64,
    id: u64,
    /// The layer the in-place text editing watches, and the layer generation in which [`Self::remove_layer`] took it
    /// out, if it did: in C# such a layer object has no parent any more, which the editing needs to know once its layer
    /// is gone.
    watched: Option<(LayerId, Option<u64>)>,
}

/// The source of [`PhotoDocument::id`].
static NEXT_DOCUMENT: AtomicU64 = AtomicU64::new(1);

impl PhotoDocument {
    /// A document with a white Background layer (`new PhotoDocument(width, height)`).
    pub fn new(width: i32, height: i32) -> Self {
        Self::with_options(width, height, 72.0, true, None)
    }

    /// `new PhotoDocument(width, height, resolution, createBackground, background)`: an opaque fill makes a locked
    /// Background layer, a translucent one a normal "Layer 0".
    pub fn with_options(width: i32, height: i32, resolution: f32, create_background: bool, background: Option<Color>) -> Self {
        let title = format1(sharex_l10n::tr(s::PhotoDocument_UntitledNumber), UNTITLED.fetch_add(1, Ordering::Relaxed) + 1);
        Self::titled(width, height, resolution, create_background, background, title)
    }

    /// An empty document that takes another one's state ([`Self::restore_state`]), for the copies the Rust app makes
    /// where C# makes none (a background edit's work copy, Duplicate Image): it takes no "Untitled N" number, so the
    /// next new document is numbered as in C#.
    pub fn untitled_copy(width: i32, height: i32, resolution: f32) -> Self {
        Self::titled(width, height, resolution, false, None, String::new())
    }

    fn titled(width: i32, height: i32, resolution: f32, create_background: bool, background: Option<Color>, title: String) -> Self {
        let mut root = Layer::group("Root");
        root.blend_mode = LayerBlendMode::Normal;
        let mut doc = Self {
            width: width.max(1),
            height: height.max(1),
            resolution,
            root,
            active_layer: None,
            selected_layer_ids: HashSet::new(),
            editing_mask: false,
            selection: None,
            last_selection: None,
            quick_mask: false,
            channel_view: ChannelView::Composite,
            channels: Vec::new(),
            active_channel: None,
            guides: Vec::new(),
            notes: Vec::new(),
            counts: Vec::new(),
            count_groups: vec![CountGroup::default()],
            active_count_group: 0,
            samplers: Vec::new(),
            slices: Vec::new(),
            paths: Vec::new(),
            work_path: None,
            active_path: None,
            file_path: None,
            title,
            is_dirty: false,
            history: History::new(),
            changes: Changes::default(),
            state_generation: 0,
            layers_generation: 0,
            id: NEXT_DOCUMENT.fetch_add(1, Ordering::Relaxed),
            watched: None,
        };
        if create_background {
            let fill = background.unwrap_or(Color::WHITE);
            let opaque = fill.a == 255;
            let name = if opaque { s::LayerNames_Background } else { s::LayerNames_Layer0 };
            let mut layer = Layer::raster(sharex_l10n::tr(name), Surface::filled(doc.width, doc.height, fill), Default::default());
            layer.set_background(opaque);
            doc.active_layer = Some(layer.id());
            doc.root_children_mut().push(layer);
        }
        doc
    }

    pub fn width(&self) -> i32 {
        self.width
    }

    pub fn height(&self) -> i32 {
        self.height
    }

    pub fn bounds(&self) -> RectI {
        RectI::new(0, 0, self.width, self.height)
    }

    /// The root group, whose children are the top-level layers, bottom to top.
    pub fn root(&self) -> &Layer {
        &self.root
    }

    pub fn root_mut(&mut self) -> &mut Layer {
        &mut self.root
    }

    pub(crate) fn root_children_mut(&mut self) -> &mut Vec<Layer> {
        &mut self.root.as_group_mut().expect("root is a group").children
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    // Changes.

    /// Pixels changed: a document rectangle, or `None` for everything (`Invalidate`).
    /// Layer effects such as a shadow reach past the pixels that changed, so the area grows by what they reach.
    pub fn invalidate(&mut self, mut area: Option<RectI>) {
        if let Some(area) = &mut area {
            let reach = style_reach(&self.root);
            area.inflate(reach, reach);
        }
        self.changes.pixels = Some(match (self.changes.pixels, area) {
            (Some(Invalidation::All), _) | (_, None) => Invalidation::All,
            (Some(Invalidation::Area(a)), Some(b)) => Invalidation::Area(RectI::union(a, b)),
            (None, Some(b)) => Invalidation::Area(b),
        });
    }

    /// The layer structure, the selection or other non-pixel state changed (`NotifyStructureChanged`).
    pub fn notify_structure_changed(&mut self) {
        self.changes.structure = true;
    }

    /// Whether anything changed since [`Self::take_changes`] last took it.
    pub fn has_changes(&self) -> bool {
        self.changes.structure || self.changes.pixels.is_some()
    }

    /// What changed since the last call.
    pub fn take_changes(&mut self) -> Changes {
        std::mem::take(&mut self.changes)
    }

    // Layers.

    /// Every layer below the root, depth first, each before its own children (`AllLayers`).
    pub fn all_layers(&self) -> Vec<&Layer> {
        self.root.descendants()
    }

    /// A layer below the root by id (`FindLayer`); the root itself is not found.
    pub fn find_layer(&self, id: LayerId) -> Option<&Layer> {
        self.root.find(id)
    }

    pub fn find_layer_mut(&mut self, id: LayerId) -> Option<&mut Layer> {
        self.root.find_mut(id)
    }

    /// A group by id, the root included.
    fn group(&self, id: LayerId) -> Option<&Layer> {
        if id == self.root.id() { Some(&self.root) } else { self.root.find(id) }.filter(|l| l.is_group())
    }

    pub fn active(&self) -> Option<&Layer> {
        self.active_layer.and_then(|id| self.find_layer(id))
    }

    pub fn active_mut(&mut self) -> Option<&mut Layer> {
        self.active_layer.and_then(|id| self.find_layer_mut(id))
    }

    /// The group holding a layer (the root for top-level layers), or `None` for the root and unknown ids
    /// (`Layer.Parent`).
    pub fn parent_of(&self, id: LayerId) -> Option<LayerId> {
        self.root.locate(id).map(|(parent, _)| parent)
    }

    /// The group holding a layer and the layer's index among its children.
    pub fn location(&self, id: LayerId) -> Option<(LayerId, usize)> {
        self.root.locate(id)
    }

    /// The children of a group, bottom to top.
    pub fn children_of(&self, group: LayerId) -> &[Layer] {
        self.group(group).map(|g| g.children()).unwrap_or(&[])
    }

    pub(crate) fn children_mut(&mut self, group: LayerId) -> Option<&mut Vec<Layer>> {
        let layer = if group == self.root.id() { Some(&mut self.root) } else { self.root.find_mut(group) };
        layer.and_then(|g| g.as_group_mut()).map(|g| &mut g.children)
    }

    /// True when `ancestor` is one of the groups above `layer` (`PhotoDocument.IsDescendant`).
    pub fn is_descendant(&self, layer: LayerId, ancestor: LayerId) -> bool {
        let mut current = self.parent_of(layer);
        while let Some(id) = current {
            if id == ancestor {
                return true;
            }
            current = self.parent_of(id);
        }
        false
    }

    /// The layer and every group above it are visible (`IsEffectivelyVisible`).
    pub fn is_effectively_visible(&self, id: LayerId) -> bool {
        let mut current = Some(id);
        while let Some(id) = current {
            // The walk goes up to the root, whose visibility counts too.
            let layer = if id == self.root.id() { Some(&self.root) } else { self.find_layer(id) };
            match layer {
                Some(layer) if !layer.visible => return false,
                Some(_) => {}
                None => return true,
            }
            current = self.parent_of(id);
        }
        true
    }

    /// Takes a layer out of the tree, wherever it is.
    pub(crate) fn detach(&mut self, id: LayerId) -> Option<Layer> {
        let (parent, index) = self.location(id)?;
        Some(self.children_mut(parent)?.remove(index))
    }

    /// Puts a layer into a group at an index clamped to the children, or on top (`GroupLayer.Add`). The layer is
    /// taken out of the tree first when it is already in it. Nothing happens when `group` is not a group, or is the
    /// layer or inside it.
    pub fn add_to_group(&mut self, group: LayerId, mut layer: Layer, index: Option<usize>) {
        if self.group(group).is_none() || group == layer.id() || self.is_descendant(group, layer.id()) {
            return;
        }
        if let Some(existing) = self.detach(layer.id()) {
            layer = existing;
        }
        let Some(children) = self.children_mut(group) else { return };
        let index = index.map_or(children.len(), |i| i.min(children.len()));
        children.insert(index, layer);
    }

    /// Moves a layer that is in the tree into a group, as [`Self::add_to_group`].
    pub(crate) fn move_to_group(&mut self, id: LayerId, group: LayerId, index: Option<usize>) {
        if let Some(layer) = self.detach(id) {
            self.add_to_group(group, layer, index);
        }
    }

    /// The selected layers in tree order, plus the active layer if it is not among them (`SelectedLayers`).
    pub fn selected_layers(&self) -> Vec<LayerId> {
        let mut layers: Vec<LayerId> =
            self.all_layers().into_iter().map(|l| l.id()).filter(|id| self.selected_layer_ids.contains(id)).collect();
        if let Some(active) = self.active_layer
            && !layers.contains(&active)
            && self.find_layer(active).is_some()
        {
            layers.push(active);
        }
        layers
    }

    /// The layers a move or nudge applies to: the selected layers and every layer linked to one of them, leaving
    /// out layers whose group already moves (`GetMoveTargets`).
    pub fn move_targets(&self) -> Vec<LayerId> {
        let selected = self.selected_layers();
        let links: HashSet<i32> =
            selected.iter().filter_map(|&id| self.find_layer(id)).filter(|l| l.link_id != 0).map(|l| l.link_id).collect();
        let targets: Vec<LayerId> = self
            .all_layers()
            .into_iter()
            .filter(|l| selected.contains(&l.id()) || l.link_id != 0 && links.contains(&l.link_id))
            .map(|l| l.id())
            .collect();
        targets.iter().copied().filter(|&l| !targets.iter().any(|&o| o != l && self.is_descendant(l, o))).collect()
    }

    /// Makes `id` the active layer and the only selected one, so that the next command doesn't also act on the layer
    /// selected before.
    pub fn select_only(&mut self, id: LayerId) {
        self.active_layer = Some(id);
        self.selected_layer_ids.clear();
        self.selected_layer_ids.insert(id);
    }

    /// Inserts a layer above `above`, or above the active layer, in the same group; into the active group when it
    /// is expanded and empty. The new layer becomes the only selected one (`AddLayer`).
    pub fn add_layer(&mut self, layer: Layer, above: Option<LayerId>) {
        let anchor = above.or(self.active_layer).filter(|&id| self.find_layer(id).is_some());
        let root = self.root.id();
        let parent = match anchor.and_then(|id| self.find_layer(id)) {
            Some(a) if above.is_none() && a.as_group().is_some_and(|g| g.expanded && g.children.is_empty()) => a.id(),
            Some(a) => self.parent_of(a.id()).unwrap_or(root),
            None => root,
        };
        let index = match anchor.and_then(|a| self.location(a)) {
            Some((p, i)) if p == parent => i + 1,
            _ => self.children_of(parent).len(),
        };
        let id = layer.id();
        self.add_to_group(parent, layer, Some(index));
        self.select_only(id);
        self.editing_mask = false;
        self.notify_structure_changed();
    }

    /// Removes a layer, making a neighbor active when the active layer goes with it (`RemoveLayer`). Returns the
    /// removed layer.
    pub fn remove_layer(&mut self, id: LayerId) -> Option<Layer> {
        let (parent, index) = self.location(id)?;
        let active_goes = self.active_layer.is_some_and(|a| a == id || self.is_descendant(a, id));
        let layer = self.children_mut(parent)?.remove(index);
        self.note_removed(id);
        if active_goes {
            let children = self.children_of(parent);
            self.active_layer = if !children.is_empty() {
                Some(children[(index as isize - 1).clamp(0, children.len() as isize - 1) as usize].id())
            } else if parent == self.root.id() {
                self.root.children().last().map(|l| l.id())
            } else {
                Some(parent)
            };
        }
        self.selected_layer_ids.remove(&id);
        self.notify_structure_changed();
        Some(layer)
    }

    /// The layers top to bottom with their depth, as the Layers panel lists them; collapsed groups hide their
    /// children (`GetLayerListTopDown`).
    pub fn layer_list_top_down(&self) -> Vec<(LayerId, usize)> {
        let mut result = Vec::new();
        fn walk(group: &Layer, depth: usize, out: &mut Vec<(LayerId, usize)>) {
            for layer in group.children().iter().rev() {
                out.push((layer.id(), depth));
                if layer.as_group().is_some_and(|g| g.expanded) {
                    walk(layer, depth + 1, out);
                }
            }
        }
        walk(&self.root, 0, &mut result);
        result
    }

    /// A number no other document in this process has: what a tool keeps to tell its document from another one the
    /// window shows (C#'s tools hold the objects themselves).
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Goes up whenever a captured state replaces the document's: an undo, redo, history jump or snapshot restore
    /// ([`Self::restore_state`]). In C# that swaps in new layer and channel objects, so anything a tool held from
    /// before (a brush stroke's surface) no longer belongs to the document.
    pub fn state_generation(&self) -> u64 {
        self.state_generation
    }

    /// Records a layer as taken out itself (also one C# removes from a group that is already gone), if it is watched.
    pub(crate) fn note_removed(&mut self, id: LayerId) {
        if let Some((watched, removed)) = &mut self.watched
            && *watched == id
        {
            *removed = Some(self.layers_generation);
        }
    }

    /// Starts or stops watching a layer for [`Self::removed_in`].
    pub(crate) fn watch_removal(&mut self, id: Option<LayerId>) {
        self.watched = id.map(|id| (id, None));
    }

    /// The layer generation in which [`Self::remove_layer`] took the watched layer out, if it did.
    pub(crate) fn removed_in(&self, id: LayerId) -> Option<u64> {
        self.watched.filter(|(watched, _)| *watched == id).and_then(|(_, removed)| removed)
    }

    /// Goes up whenever the layer tree is replaced: with the state ([`Self::restore_state`]) or on its own
    /// ([`Self::replace_root`], which leaves the channels and the selection).
    pub fn layers_generation(&self) -> u64 {
        self.layers_generation
    }

    /// Replaces the whole layer tree, making the top layer active (`ReplaceRoot`).
    pub fn replace_root(&mut self, root: Layer) {
        self.layers_generation += 1;
        self.root = root;
        self.active_layer = self.root.children().last().map(|l| l.id());
        self.selected_layer_ids.clear();
        self.selected_layer_ids.extend(self.active_layer);
        self.notify_structure_changed();
    }

    pub fn resize_canvas(&mut self, width: i32, height: i32) {
        self.width = width.max(1);
        self.height = height.max(1);
    }

    // Selection.

    pub fn selection(&self) -> Option<&Mask> {
        self.selection.as_ref()
    }

    pub fn last_selection(&self) -> Option<&Mask> {
        self.last_selection.as_ref()
    }

    /// Sets the selection; an empty mask clears it, and the old one is kept as the last selection (`SetSelection`).
    pub fn set_selection(&mut self, selection: Option<Mask>) {
        let selection = selection.filter(|m| !m.is_empty());
        if let Some(old) = self.selection.take() {
            self.last_selection = Some(old);
        }
        self.selection = selection;
        self.notify_structure_changed();
    }

    /// Sets the selection during an interactive edit, without the emptiness check or a notification
    /// (`SetSelectionLive`).
    pub fn set_selection_live(&mut self, selection: Option<Mask>) {
        self.selection = selection;
    }

    pub fn has_selection(&self) -> bool {
        self.selection.is_some()
    }

    /// Selection coverage 0..1 at a document position; with no selection everything is selected (`SelectionAt`).
    pub fn selection_at(&self, x: i32, y: i32) -> f32 {
        match &self.selection {
            None => 1.0,
            Some(m) => m.get(x, y) as f32 / 255.0,
        }
    }

    /// Bounds of the selection, or the document (`SelectionBounds`).
    pub fn selection_bounds(&self) -> RectI {
        self.selection.as_ref().map_or(self.bounds(), |m| m.bounds())
    }

    // History states.

    /// Captures the document for history (`CaptureState`); pixels are shared, not copied.
    pub fn capture_state(&self) -> DocumentState {
        DocumentState {
            width: self.width,
            height: self.height,
            resolution: self.resolution,
            root: self.root.clone(),
            active_layer: self.active_layer,
            editing_mask: self.editing_mask,
            selection: self.selection.clone(),
            channels: self.channels.clone(),
            guides: self.guides.clone(),
            notes: self.notes.clone(),
            counts: self.counts.clone(),
            count_groups: self.count_groups.clone(),
            samplers: self.samplers.clone(),
            slices: self.slices.clone(),
            paths: self.paths.clone(),
            work_path: self.work_path.clone(),
            composite: Default::default(),
        }
    }

    /// Restores a captured state (`RestoreState`). The active layer falls back to the top layer, and only the
    /// active layer stays selected.
    pub fn restore_state(&mut self, state: &DocumentState) {
        self.state_generation += 1;
        self.layers_generation += 1;
        let active_path_name = self.active_path_name();
        let active_was_work = self.active_path == Some(ActivePath::Work) && self.work_path.is_some();
        self.width = state.width;
        self.height = state.height;
        self.resolution = state.resolution;
        self.root = state.root.clone();
        self.active_layer =
            state.active_layer.filter(|&id| self.find_layer(id).is_some()).or_else(|| self.root.children().last().map(|l| l.id()));
        self.selected_layer_ids.clear();
        self.selected_layer_ids.extend(self.active_layer);
        self.editing_mask = state.editing_mask && self.active().is_some_and(|l| l.mask.is_some());
        self.selection = state.selection.clone();
        self.channels = state.channels.clone();
        self.active_channel = None;
        self.guides = state.guides.clone();
        self.notes = state.notes.clone();
        self.counts = state.counts.clone();
        self.count_groups = state.count_groups.clone();
        self.samplers = state.samplers.clone();
        self.slices = state.slices.clone();
        self.paths = state.paths.clone();
        self.work_path = state.work_path.clone();
        self.active_path = if active_was_work && self.work_path.is_some() {
            Some(ActivePath::Work)
        } else {
            self.paths.iter().position(|p| Some(&p.name) == active_path_name.as_ref()).map(ActivePath::Saved)
        };
        self.notify_structure_changed();
        self.invalidate(None);
    }

    /// The active path's name: a saved path's, or "Work Path".
    pub fn active_path_name(&self) -> Option<String> {
        match self.active_path? {
            ActivePath::Saved(i) => self.paths.get(i).map(|p| p.name.clone()),
            ActivePath::Work => Some(sharex_l10n::tr(s::PathNames_WorkPath).to_string()),
        }
    }

    /// The surfaces the live document holds, for the history's memory estimate (`LiveSurfaces`).
    pub(crate) fn for_each_live_surface(&self, f: &mut dyn FnMut(usize, u64)) {
        self.root.for_each_surface(f);
        for mask in self.selection.iter().chain(self.last_selection.iter()).chain(self.channels.iter().map(|c| &c.mask)) {
            f(mask.addr(), mask.byte_size());
        }
    }

    /// The file name, or the title, with `*` when there are unsaved changes (`DisplayName`).
    pub fn display_name(&self) -> String {
        let name = match &self.file_path {
            Some(path) => path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            None => self.title.clone(),
        };
        if self.is_dirty { name + "*" } else { name }
    }

    /// Raster content of a layer, for the operations that only work on pixel layers.
    pub(crate) fn raster_mut(&mut self, id: LayerId) -> Option<&mut crate::layer::RasterContent> {
        match self.find_layer_mut(id).map(|l| &mut l.content) {
            Some(LayerContent::Raster(r)) => Some(r),
            _ => None,
        }
    }
}

/// How far a changed pixel of `layer` or of a layer in it can change others through the layers' effects.
fn style_reach(layer: &Layer) -> i32 {
    let own = layer.active_style().map_or(0, |s| s.reach().ceil() as i32);
    own + layer.children().iter().map(style_reach).max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_painted_pixel_redraws_what_the_layer_effects_reach() {
        use crate::color::Color;
        use crate::compositor;
        use crate::style::LayerStyle;
        for (group_style, inner) in [(false, false), (false, true), (true, false)] {
            let mut doc = PhotoDocument::new(80, 60);
            doc.root_children_mut().clear();
            let style = LayerStyle { drop_shadow: !inner, inner_shadow: inner, outer_glow: !inner, stroke: group_style, ..LayerStyle::default() };
            let layer = Layer::raster("paint", crate::surface::Surface::new(80, 60), crate::geometry::PointI::new(0, 0));
            let id = layer.id();
            let root = doc.root().id();
            if group_style {
                let mut group = Layer::group("group");
                group.style = Some(style);
                let group_id = group.id();
                doc.add_to_group(root, group, None);
                doc.add_to_group(group_id, layer, None);
            } else {
                let mut layer = layer;
                layer.style = Some(style);
                doc.add_to_group(root, layer, None);
            }
            let paint = |doc: &mut PhotoDocument, area: RectI| {
                let pixmap = doc.raster_mut(id).unwrap().surface.make_mut();
                for y in area.top..area.bottom {
                    for x in area.left..area.right {
                        let i = (y * 80 + x) as usize * 4;
                        crate::color::store(&mut pixmap.data_mut()[i..i + 4], Color::rgb(200, 80, 10).premultiplied());
                    }
                }
            };
            paint(&mut doc, RectI::new(20, 20, 50, 40));
            let mut shown = compositor::flatten(&doc);
            doc.take_changes();
            let dab = RectI::new(48, 30, 56, 38);
            paint(&mut doc, dab);
            doc.invalidate(Some(dab));
            let Some(Invalidation::Area(area)) = doc.take_changes().pixels else { panic!("the dab's area") };
            compositor::render(&doc, &mut shown, area);
            assert!(shown == compositor::flatten(&doc), "group {group_style}, inner shadow {inner}");
        }
    }

    #[test]
    fn a_dissolved_layer_keeps_its_noise_when_a_part_is_drawn_again() {
        use crate::blend::LayerBlendMode;
        use crate::compositor;
        for (grouped, clipped) in [(false, false), (true, false), (false, true)] {
            let mut doc = PhotoDocument::new(60, 40);
            let root = doc.root().id();
            let mut layer = Layer::raster("paint", crate::surface::Surface::filled(60, 40, crate::color::Color::BLACK), crate::geometry::PointI::new(0, 0));
            layer.blend_mode = LayerBlendMode::Dissolve;
            layer.opacity = 0.5;
            layer.is_clipped = clipped;
            let parent = if grouped {
                let mut group = Layer::group("group");
                group.style = Some(crate::style::LayerStyle { drop_shadow: true, ..Default::default() });
                let id = group.id();
                doc.add_to_group(root, group, None);
                id
            } else {
                root
            };
            doc.add_to_group(parent, layer, None);
            let all = compositor::flatten(&doc);
            for area in [RectI::new(0, 0, 9, 40), RectI::new(7, 5, 31, 22), RectI::new(33, 39, 60, 40)] {
                let mut again = all.clone();
                compositor::render(&doc, &mut again, area);
                assert!(again == all, "{area:?}, grouped {grouped}, clipped {clipped}");
            }
        }
    }

    #[test]
    fn a_hidden_root_hides_every_layer() {
        let mut doc = PhotoDocument::new(4, 4);
        let id = doc.root().children()[0].id();
        assert!(doc.is_effectively_visible(id));
        doc.root_mut().visible = false;
        assert!(!doc.is_effectively_visible(id));
    }

    #[test]
    fn hide_layers_needs_an_active_layer() {
        let mut doc = PhotoDocument::new(4, 4);
        let id = doc.root().children()[0].id();
        doc.active_layer = None;
        doc.selected_layer_ids.insert(id);
        assert_eq!(doc.toggle_hide_layers(), crate::CommandOutcome::Nothing);
        assert!(doc.root().children()[0].visible);
    }
}
