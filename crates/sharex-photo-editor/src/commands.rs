//! The Layer menu's commands that only change the document (`UI/Commands/EditorCommands.Layer.cs`), without the
//! window: each one edits the document, records a history state as the C# `Commit` does, and says what happened so
//! the window can refresh or show the message.
//!
//! The Layer Style dialog and the fill layer's color, gradient and pattern pickers are the window's, which passes their
//! result in.

use sharex_l10n::{Key, photo_editor as s, tr};

use crate::blend::LayerBlendMode;
use crate::color::{self, Color};
use crate::compositor;
use crate::document::{PhotoDocument, format1};
use crate::geometry::{PointI, Rect, RectI};
use crate::adjustment::{AdjustmentKind, AdjustmentSettings};
use crate::geometry::Matrix;
use crate::kinds::{FillContent, FillKind, SmartObjectContent};
use crate::layer::{Layer, LayerContent, LayerId};
use crate::resources::{FOREGROUND_TO_BACKGROUND, GradientDefinition};
use crate::style::LayerStyle;
use crate::layer_ops;
use crate::surface::{Mask, Surface, crop};

/// What a command did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandOutcome {
    /// The document changed and a history state was recorded under this name.
    Committed(Key),
    /// Nothing changed; the window shows this message (`ShowMessage`).
    Message(Key),
    /// Nothing was recorded.
    Nothing,
}

/// How Add Layer Mask starts the mask (`MaskMode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskMode {
    RevealAll,
    HideAll,
    RevealSelection,
    HideSelection,
    FromTransparency,
}

/// Where Align puts the selected layers (`LayerAlignment`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerAlignment {
    Left,
    HorizontalCenter,
    Right,
    Top,
    VerticalCenter,
    Bottom,
}

/// Where a dragged layer goes relative to the target in the Layers panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropPosition {
    Above,
    Below,
    /// Into the target group, on top.
    Inside,
}

impl PhotoDocument {
    fn committed(&mut self, name: Key) -> CommandOutcome {
        self.commit(tr(name));
        CommandOutcome::Committed(name)
    }

    fn count_layers(&self, f: impl Fn(&Layer) -> bool) -> usize {
        self.all_layers().into_iter().filter(|l| f(l)).count()
    }

    fn next_layer_name(&self) -> String {
        format1(tr(s::EditorCommands_LayerNumber), self.count_layers(Layer::is_raster) + 1)
    }

    /// Layer > New > Layer: a transparent layer above the active one (`NewLayer`).
    pub fn new_layer(&mut self) -> CommandOutcome {
        let layer = Layer::raster(self.next_layer_name(), Surface::new(self.width, self.height), PointI::default());
        self.add_layer(layer, None);
        self.committed(s::EditorCommands_NewLayer)
    }

    /// Layer > New > Group (`NewGroup`).
    pub fn new_group(&mut self) -> CommandOutcome {
        let name = format1(tr(s::EditorCommands_GroupNumber), self.count_layers(Layer::is_group) + 1);
        self.add_layer(Layer::group(name), None);
        self.committed(s::EditorCommands_NewGroup)
    }

    /// Links the selected layers so they move together, or unlinks them when they are already linked
    /// (`ToggleLinkLayers`).
    pub fn toggle_link_layers(&mut self) -> CommandOutcome {
        let layers: Vec<LayerId> =
            self.selected_layers().into_iter().filter(|&id| self.find_layer(id).is_some_and(|l| !l.is_background)).collect();
        let link = |doc: &Self, id: LayerId| doc.find_layer(id).map_or(0, |l| l.link_id);
        let any_linked = layers.iter().any(|&l| link(self, l) != 0);
        let same_link = !layers.is_empty() && layers.iter().all(|&l| link(self, l) != 0 && link(self, l) == link(self, layers[0]));
        if layers.len() < 2 && !any_linked {
            return CommandOutcome::Message(s::EditorCommands_SelectLayersToLink);
        }
        let all: Vec<LayerId> = self.all_layers().into_iter().map(|l| l.id()).collect();
        if same_link || layers.len() < 2 {
            let unlink: Vec<i32> = layers.iter().map(|&l| link(self, l)).filter(|&id| id != 0).collect();
            for id in &all {
                let layer = self.find_layer_mut(*id).expect("layer");
                if unlink.contains(&layer.link_id) {
                    layer.link_id = 0;
                }
            }
            return self.committed(s::EditorCommands_UnlinkLayers);
        }
        let merged: Vec<i32> = layers.iter().map(|&l| link(self, l)).filter(|&id| id != 0).collect();
        let new_id = self.all_layers().iter().map(|l| l.link_id).max().unwrap_or(0) + 1;
        let targets: Vec<LayerId> = all.iter().copied().filter(|&id| merged.contains(&link(self, id))).chain(layers).collect();
        for id in targets {
            self.find_layer_mut(id).expect("layer").link_id = new_id;
        }
        self.committed(s::EditorCommands_LinkLayers)
    }

    /// Layer > New > Layer via Copy or Cut: the selected pixels of the active layer as a new layer. Cutting fills a
    /// background layer's hole with `background` (`LayerVia`).
    pub fn layer_via(&mut self, cut: bool, background: Color) -> CommandOutcome {
        let Some(active) = self.active_layer.filter(|&id| self.find_layer(id).is_some_and(Layer::is_raster)) else {
            return self.duplicate_layers();
        };
        let bounds = self.selection_bounds();
        let raster = self.find_layer(active).and_then(Layer::as_raster).expect("raster").clone();
        let pixels = match self.selection() {
            Some(selection) => crate::imaging::image_ops::extract_masked(raster.surface.pixmap(), raster.offset, selection, bounds),
            None => crop(raster.surface.pixmap(), RectI::from_xywh(bounds.left - raster.offset.x, bounds.top - raster.offset.y, bounds.width(), bounds.height())),
        };
        if cut {
            let layer = self.find_layer(active).expect("layer");
            if !layer.can_edit_pixels() {
                return CommandOutcome::Message(s::EditorCommands_CannotCutLockedLayer);
            }
            if layer.lock_transparency {
                let fill = color::from_color(background);
                layer_ops::composite_solid_masked(self, active, fill, None, 1.0, LayerBlendMode::Normal, None);
            } else {
                layer_ops::erase_masked(self, active, None, 1.0);
            }
        }
        let layer = Layer::raster(self.next_layer_name(), Surface::from_pixmap(pixels), PointI::new(bounds.left, bounds.top));
        self.add_layer(layer, Some(active));
        self.set_selection_live(None);
        self.committed(if cut { s::EditorCommands_LayerViaCut } else { s::EditorCommands_LayerViaCopy })
    }

    /// Layer > Group Layers: the selected layers into a new group where the topmost of them was (`GroupLayers`).
    pub fn group_layers(&mut self) -> CommandOutcome {
        let layers: Vec<LayerId> =
            self.selected_layers().into_iter().filter(|&id| self.find_layer(id).is_some_and(|l| !l.is_background)).collect();
        // One whose group is among them moves with it.
        let layers: Vec<LayerId> = layers.iter().copied().filter(|&l| !layers.iter().any(|&o| o != l && self.is_descendant(l, o))).collect();
        if layers.is_empty() {
            return CommandOutcome::Nothing;
        }
        let root = self.root.id();
        let parent = self.parent_of(layers[0]).unwrap_or(root);
        let index = layers.iter().filter_map(|&l| self.location(l)).filter(|&(p, _)| p == parent).map(|(_, i)| i).max().unwrap_or(0);
        let group = Layer::group(format1(tr(s::EditorCommands_GroupNumber), self.count_layers(Layer::is_group) + 1));
        let group_id = group.id();
        self.add_to_group(parent, group, Some(index + 1));
        let order: Vec<LayerId> = self.all_layers().into_iter().map(|l| l.id()).collect();
        let mut sorted = layers;
        sorted.sort_by_key(|id| order.iter().position(|o| o == id));
        for id in sorted {
            self.move_to_group(id, group_id, None);
        }
        self.select_only(group_id);
        self.committed(s::EditorCommands_GroupLayers)
    }

    /// Layer > Ungroup Layers: the active group's children in its place (`Ungroup`).
    pub fn ungroup(&mut self) -> CommandOutcome {
        let Some(group) = self.active_layer.filter(|&id| self.find_layer(id).is_some_and(Layer::is_group)) else {
            return CommandOutcome::Nothing;
        };
        let Some((parent, mut index)) = self.location(group) else { return CommandOutcome::Nothing };
        let children: Vec<LayerId> = self.children_of(group).iter().map(|l| l.id()).collect();
        for child in children {
            self.move_to_group(child, parent, Some(index));
            index += 1;
        }
        self.detach(group);
        match self.children_of(parent).get(index.saturating_sub(1)).map(|l| l.id()) {
            Some(id) => self.select_only(id),
            None => self.active_layer = None,
        }
        self.committed(s::EditorCommands_UngroupLayers)
    }

    /// Layer > Duplicate Layer: a copy of each selected layer above it; a copy of the background is a normal layer
    /// (`DuplicateLayer`).
    pub fn duplicate_layers(&mut self) -> CommandOutcome {
        for id in self.selected_layers() {
            let Some(layer) = self.find_layer(id) else { continue };
            let mut copy = layer.duplicate();
            copy.name = format1(tr(s::LayerNames_Copy), &layer.name);
            copy.is_background = false;
            copy.lock_position = false;
            if layer.is_background {
                copy.lock_transparency = false;
            }
            self.add_layer(copy, Some(id));
        }
        self.committed(s::EditorCommands_DuplicateLayer)
    }

    /// Layer > Delete: the selected layers, or the active layer's mask while it is being edited (`DeleteLayers`).
    pub fn delete_layers(&mut self) -> CommandOutcome {
        let layers = self.selected_layers();
        if layers.is_empty() {
            return CommandOutcome::Nothing;
        }
        if self.editing_mask && self.active().is_some_and(|l| l.mask.is_some()) {
            return self.delete_mask();
        }
        for &id in &layers {
            self.remove_layer(id);
        }
        // C# also takes a selected child out of a group it already removed, which drops the child's id and leaves the
        // child with no parent.
        for &id in &layers {
            self.selected_layer_ids.remove(&id);
            self.note_removed(id);
        }
        self.committed(if layers.len() > 1 { s::EditorCommands_DeleteLayers } else { s::EditorCommands_DeleteLayer })
    }

    /// Layer > Layer Mask > Reveal All, Hide All, Reveal Selection, Hide Selection or From Transparency
    /// (`AddMask`). A layer with a mask switches to editing it instead.
    pub fn add_mask(&mut self, mode: MaskMode) -> CommandOutcome {
        let Some(id) = self.active_layer.filter(|&id| self.find_layer(id).is_some()) else { return CommandOutcome::Nothing };
        let layer = self.find_layer(id).expect("layer");
        if layer.is_background {
            return CommandOutcome::Message(s::EditorCommands_BackgroundCannotHaveMask);
        }
        if layer.mask.is_some() && matches!(mode, MaskMode::RevealAll | MaskMode::HideAll) {
            self.editing_mask = true;
            self.notify_structure_changed();
            return CommandOutcome::Nothing;
        }
        let (w, h) = (self.width, self.height);
        let mask = match (mode, self.selection()) {
            (MaskMode::HideAll, _) => Mask::new(w, h, 0),
            (MaskMode::RevealSelection, Some(selection)) => selection.deep_clone(),
            (MaskMode::HideSelection, Some(selection)) => {
                let mut mask = selection.deep_clone();
                mask.make_mut().invert();
                mask
            }
            (MaskMode::FromTransparency, _) if layer.is_raster() => Mask::from_pixmap(&compositor::render_layer(self, layer, false), true),
            _ => Mask::new(w, h, 255),
        };
        let layer = self.find_layer_mut(id).expect("layer");
        layer.mask = Some(mask);
        layer.mask_enabled = true;
        self.editing_mask = true;
        if matches!(mode, MaskMode::RevealSelection | MaskMode::HideSelection) {
            self.set_selection_live(None);
        }
        self.committed(s::EditorCommands_AddLayerMask)
    }

    /// Layer > Layer Mask > Delete (`DeleteMask`).
    pub fn delete_mask(&mut self) -> CommandOutcome {
        let Some(layer) = self.active_mut() else { return CommandOutcome::Nothing };
        layer.mask = None;
        self.editing_mask = false;
        self.committed(s::EditorCommands_DeleteLayerMask)
    }

    /// Layer > Layer Mask > Apply: the mask multiplied into a pixel layer's pixels (`ApplyMask`).
    pub fn apply_mask(&mut self) -> CommandOutcome {
        let bounds = self.bounds();
        let Some(layer) = self.active_mut().filter(|l| l.is_raster() && l.mask.is_some()) else { return CommandOutcome::Nothing };
        // The surface grows first: if it can't, the layer keeps its mask.
        layer.as_raster_mut().expect("raster").ensure_covers(bounds);
        let mask = layer.mask.take().expect("mask");
        let raster = layer.as_raster_mut().expect("raster");
        let offset = raster.offset;
        let pixmap = raster.surface.make_mut();
        let width = pixmap.width() as i32;
        for (i, px) in pixmap.data_mut().chunks_exact_mut(4).enumerate() {
            let (dx, dy) = (i as i32 % width + offset.x, i as i32 / width + offset.y);
            let coverage = if dx >= 0 && dy >= 0 && dx < bounds.right && dy < bounds.bottom { mask.get(dx, dy) as i32 } else { 255 };
            if coverage < 255 {
                color::store(px, color::scale_pixel(color::load(px), coverage));
            }
        }
        self.editing_mask = false;
        self.committed(s::EditorCommands_ApplyLayerMask)
    }

    fn replace_layer(&mut self, old: LayerId, replacement: Layer) {
        let Some((parent, index)) = self.location(old) else { return };
        let id = replacement.id();
        self.detach(old);
        self.add_to_group(parent, replacement, Some(index));
        self.select_only(id);
    }

    /// Layer > Arrange: moves the active layer by `delta` within its group, never below the background
    /// (`Arrange`); `i32::MAX` brings it to the front and `i32::MIN` sends it to the back.
    pub fn arrange(&mut self, delta: i32) -> CommandOutcome {
        let Some(id) = self.active_layer else { return CommandOutcome::Nothing };
        let Some((parent, index)) = self.location(id) else { return CommandOutcome::Nothing };
        let is_background = self.find_layer(id).is_some_and(|l| l.is_background);
        let children = self.children_of(parent);
        let count = children.len() as i32;
        let minimum = if parent == self.root.id() && children.first().is_some_and(|l| l.is_background) && !is_background { 1 } else { 0 };
        if is_background {
            return CommandOutcome::Nothing;
        }
        let target = match delta {
            i32::MAX => count - 1,
            i32::MIN => minimum,
            _ => (index as i32 + delta).clamp(minimum, count - 1),
        };
        if target == index as i32 {
            return CommandOutcome::Nothing;
        }
        let children = self.children_mut(parent).expect("group");
        let layer = children.remove(index);
        children.insert(target as usize, layer);
        self.committed(s::EditorCommands_ArrangeLayer)
    }

    /// Moves a layer next to or into another, as dragging in the Layers panel does (`MoveLayer`).
    pub fn move_layer(&mut self, layer: LayerId, target: LayerId, position: DropPosition) -> CommandOutcome {
        let (Some(l), Some(t)) = (self.find_layer(layer), self.find_layer(target)) else { return CommandOutcome::Nothing };
        if layer == target || self.is_descendant(target, layer) || l.is_background {
            return CommandOutcome::Nothing;
        }
        if position == DropPosition::Inside && t.is_group() {
            self.move_to_group(layer, target, None);
            self.find_layer_mut(target).and_then(Layer::as_group_mut).expect("group").expanded = true;
        } else {
            if t.is_background && position == DropPosition::Below {
                return CommandOutcome::Nothing;
            }
            let root = self.root.id();
            let parent = self.parent_of(target).unwrap_or(root);
            let moving = self.detach(layer).expect("layer");
            let index = self.location(target).map_or(0, |(_, i)| i);
            // The panel lists layers top down, so "above" is a higher index.
            self.add_to_group(parent, moving, Some(if position == DropPosition::Above { index + 1 } else { index }));
        }
        // A layer moved with others selected keeps them selected.
        if self.selected_layer_ids.contains(&layer) {
            self.active_layer = Some(layer);
        } else {
            self.select_only(layer);
        }
        self.committed(s::EditorCommands_MoveLayer)
    }

    /// Layer > Align: lines up the movable selected layers with the selection, their joint bounds, or the canvas
    /// (`AlignLayers`).
    pub fn align_layers(&mut self, alignment: LayerAlignment) -> CommandOutcome {
        let layers: Vec<LayerId> = self
            .selected_layers()
            .into_iter()
            .filter(|&id| self.find_layer(id).is_some_and(|l| l.can_move() && !l.is_background))
            .collect();
        if layers.is_empty() {
            return CommandOutcome::Nothing;
        }
        let bounds_of = |doc: &Self, id: LayerId| -> Rect {
            let layer = doc.find_layer(id).expect("layer");
            match layer.as_raster() {
                Some(r) => r.opaque_bounds().to_rect(),
                None => layer.content_bounds(),
            }
        };
        let reference = if self.has_selection() {
            self.selection_bounds().to_rect()
        } else if layers.len() > 1 {
            // An empty layer has no place, and would pull the others to the corner of the canvas.
            let placed = layers.iter().map(|&id| bounds_of(self, id)).filter(|b| !b.is_empty());
            placed.reduce(Rect::union).unwrap_or_else(|| self.bounds().to_rect())
        } else {
            self.bounds().to_rect()
        };
        for id in layers {
            let b = bounds_of(self, id);
            if b.is_empty() {
                continue;
            }
            let dx = match alignment {
                LayerAlignment::Left => reference.left - b.left,
                LayerAlignment::HorizontalCenter => reference.mid_x() - b.mid_x(),
                LayerAlignment::Right => reference.right - b.right,
                _ => 0.0,
            };
            let dy = match alignment {
                LayerAlignment::Top => reference.top - b.top,
                LayerAlignment::VerticalCenter => reference.mid_y() - b.mid_y(),
                LayerAlignment::Bottom => reference.bottom - b.bottom,
                _ => 0.0,
            };
            self.find_layer_mut(id).expect("layer").translate(dx, dy);
        }
        self.committed(s::EditorCommands_Align)
    }

    fn merge_layers(&self, layers: &[&Layer], name: &str) -> Layer {
        Layer::raster(name, Surface::from_pixmap(compositor::render_layers(self, layers)), PointI::default())
    }

    /// Layer > Merge Down: the active layer into the one below, keeping the lower layer's mode and opacity; a group
    /// is flattened into one layer (`MergeDown`).
    pub fn merge_down(&mut self) -> CommandOutcome {
        let Some(top) = self.active_layer.filter(|&id| self.find_layer(id).is_some()) else { return CommandOutcome::Nothing };
        let root = self.root.id();
        let (parent, index) = self.location(top).unwrap_or((root, 0));
        let top_layer = self.find_layer(top).expect("layer");
        if top_layer.is_group() {
            let flattened = self.merge_layers(&[top_layer], &top_layer.name.clone());
            self.replace_layer(top, flattened);
            return self.committed(s::EditorCommands_MergeGroup);
        }
        if index == 0 {
            return CommandOutcome::Message(s::EditorCommands_CannotMergeDownNoLayerBelow);
        }
        let below = self.children_of(parent)[index - 1].clone();
        if below.is_adjustment() {
            return CommandOutcome::Message(s::EditorCommands_CannotMergeDownNotPixelLayer);
        }
        let mut below_normal = below.clone();
        below_normal.blend_mode = LayerBlendMode::Normal;
        below_normal.opacity = 1.0;
        below_normal.visible = true;
        let clipped = below.is_clipped && top_layer.is_clipped;
        let mut merged = self.merge_layers(&[&below_normal, self.find_layer(top).expect("layer")], &below.name);
        merged.blend_mode = if below.blend_mode == LayerBlendMode::PassThrough { LayerBlendMode::Normal } else { below.blend_mode };
        merged.opacity = below.opacity;
        merged.visible = below.visible;
        merged.is_clipped = clipped;
        merged.set_background(below.is_background);
        self.detach(top);
        self.replace_layer(below.id(), merged);
        self.committed(s::EditorCommands_MergeDown)
    }

    /// Layer > Merge Visible: the visible top-level layers into one, where the lowest of them was (`MergeVisible`).
    pub fn merge_visible(&mut self) -> CommandOutcome {
        let visible: Vec<&Layer> = self.root.children().iter().filter(|l| l.visible).collect();
        if visible.len() < 2 {
            return CommandOutcome::Nothing;
        }
        let name = visible.iter().find(|l| l.is_background).map_or_else(|| tr(s::EditorCommands_Merged).to_string(), |l| l.name.clone());
        let mut merged = self.merge_layers(&visible, &name);
        merged.set_background(visible.iter().any(|l| l.is_background));
        let ids: Vec<LayerId> = visible.iter().map(|l| l.id()).collect();
        let root = self.root.id();
        let index = self.location(ids[0]).map_or(0, |(_, i)| i);
        for id in ids {
            self.detach(id);
        }
        let merged_id = merged.id();
        self.add_to_group(root, merged, Some(index));
        self.select_only(merged_id);
        self.committed(s::EditorCommands_MergeVisible)
    }

    /// Layer > Stamp Visible: the flattened image as a new top layer (`StampVisible`).
    pub fn stamp_visible(&mut self) -> CommandOutcome {
        let name = format1(tr(s::EditorCommands_LayerNumber), self.all_layers().len() + 1);
        let layer = Layer::raster(name, Surface::from_pixmap(compositor::flatten(self)), PointI::default());
        let id = layer.id();
        self.root_children_mut().push(layer);
        self.select_only(id);
        self.committed(s::EditorCommands_StampVisible)
    }

    /// Layer > Flatten Image: one Background layer, the flattened image on white (`Flatten`).
    pub fn flatten_image(&mut self) -> CommandOutcome {
        let flat = crate::image_io::flatten_onto(&compositor::flatten(self), Color::WHITE);
        let mut background = Layer::raster(tr(s::LayerNames_Background), Surface::from_pixmap(flat), PointI::default());
        background.set_background(true);
        let mut root = Layer::group("Root");
        root.blend_mode = LayerBlendMode::Normal;
        root.as_group_mut().expect("group").children.push(background);
        self.replace_root(root);
        self.editing_mask = false;
        self.committed(s::EditorCommands_FlattenImage)
    }

    /// Layer > New > Background from Layer: the active pixel layer on `background` becomes the locked Background
    /// at the bottom (`BackgroundFromLayer`).
    pub fn background_from_layer(&mut self, background: Color) -> CommandOutcome {
        let Some(id) = self.active_layer.filter(|&id| self.find_layer(id).is_some_and(Layer::is_raster)) else {
            return CommandOutcome::Nothing;
        };
        let backgrounds: Vec<LayerId> = self.all_layers().into_iter().filter(|l| l.is_raster() && l.is_background).map(|l| l.id()).collect();
        for other in backgrounds {
            layer_ops::unlock_background(self.find_layer_mut(other).expect("layer"));
        }
        let rendered = compositor::render_layer(self, self.find_layer(id).expect("layer"), true);
        let mut layer = Layer::raster(tr(s::LayerNames_Background), Surface::from_pixmap(crate::image_io::flatten_onto(&rendered, background)), PointI::default());
        layer.set_background(true);
        let new_id = layer.id();
        self.remove_layer(id);
        let root = self.root.id();
        self.add_to_group(root, layer, Some(0));
        self.select_only(new_id);
        self.committed(s::EditorCommands_BackgroundFromLayer)
    }

    /// Layer > New > Layer from Background (`LayerOps.UnlockBackground`).
    pub fn layer_from_background(&mut self) -> CommandOutcome {
        let Some(layer) = self.active_mut().filter(|l| l.is_raster()) else { return CommandOutcome::Nothing };
        layer_ops::unlock_background(layer);
        self.committed(s::EditorCommands_LayerFromBackground)
    }

    /// Selects the next layer up (`delta` -1) or down (+1) in the Layers panel's list (`SelectAdjacent`).
    pub fn select_adjacent(&mut self, delta: i32) {
        let list: Vec<LayerId> = self.layer_list_top_down().into_iter().map(|(id, _)| id).collect();
        if list.is_empty() {
            return;
        }
        let index = self.active_layer.and_then(|a| list.iter().position(|&l| l == a)).map_or(-1, |i| i as i32);
        let next = list[(index + delta).clamp(0, list.len() as i32 - 1) as usize];
        self.select_only(next);
        self.editing_mask = false;
        self.notify_structure_changed();
    }

    /// Layer > New Fill Layer, after the window's picker gave the color, gradient or pattern (`NewFillLayerAsync`):
    /// the selection, if any, becomes the layer's mask.
    pub fn new_fill_layer(&mut self, fill: FillContent) -> CommandOutcome {
        let name = match fill.fill_kind {
            FillKind::Gradient => s::EditorCommands_GradientFill,
            FillKind::Pattern => s::EditorCommands_PatternFill,
            FillKind::SolidColor => s::EditorCommands_ColorFill,
        };
        let mut layer = Layer::fill(tr(name), fill);
        layer.mask = self.selection().map(Mask::deep_clone);
        self.add_layer(layer, None);
        self.committed(s::EditorCommands_NewFillLayer)
    }

    /// Layer > New Adjustment Layer (`NewAdjustmentLayer`): named after the adjustment with " 1", masked by the
    /// selection or revealing everything; a Gradient Map starts with the foreground to background gradient. The
    /// history entry is "New {name} Layer".
    pub fn new_adjustment_layer(&mut self, kind: AdjustmentKind, foreground: Color, background: Color) -> String {
        let mut settings = AdjustmentSettings::new(kind);
        if kind == AdjustmentKind::GradientMap {
            settings.gradient = Some(GradientDefinition::two_color(foreground, background, FOREGROUND_TO_BACKGROUND));
        }
        let mut layer = Layer::adjustment(format!("{} 1", kind.name()), settings);
        layer.mask = Some(self.selection().map_or_else(|| Mask::new(self.width, self.height, 255), Mask::deep_clone));
        self.add_layer(layer, None);
        let name = format1(tr(s::EditorCommands_NewAdjustmentLayerHistory), kind.name());
        self.commit(name.clone());
        name
    }

    /// Layer > Smart Objects > Convert to Smart Object (`ConvertToSmartObject`): the layer's pixels without its mask,
    /// cropped to their bounds; the mask, opacity, blend mode, visibility and clipping carry over.
    pub fn convert_to_smart_object(&mut self) -> CommandOutcome {
        let Some(layer) = self.active() else { return CommandOutcome::Nothing };
        if matches!(layer.content, LayerContent::SmartObject(_)) {
            return CommandOutcome::Nothing;
        }
        let rendered = compositor::render_layer(self, layer, false);
        let bounds = crate::surface::opaque_bounds(&rendered);
        if bounds.is_empty() {
            return CommandOutcome::Message(s::EditorCommands_CannotConvertEmptyToSmartObject);
        }
        let mut content = SmartObjectContent::new(Surface::from_pixmap(crop(&rendered, bounds)));
        content.transform = Matrix::translation(bounds.left as f32, bounds.top as f32);
        let mut smart = Layer::smart_object(layer.name.clone(), content);
        smart.opacity = layer.opacity;
        smart.blend_mode = if layer.blend_mode == LayerBlendMode::PassThrough { LayerBlendMode::Normal } else { layer.blend_mode };
        smart.mask = layer.mask.clone();
        smart.mask_enabled = layer.mask_enabled;
        smart.visible = layer.visible;
        smart.is_clipped = layer.is_clipped;
        let id = layer.id();
        self.replace_layer(id, smart);
        self.committed(s::EditorCommands_ConvertToSmartObject)
    }

    /// Layer > Rasterize, or Rasterize Layer Style with `include_style` (`Rasterize`): the layer's pixels without its
    /// mask as a pixel layer in its place; without the style, the style and fill opacity stay on the new layer.
    pub fn rasterize(&mut self, include_style: bool) -> CommandOutcome {
        let Some(layer) = self.active() else { return CommandOutcome::Nothing };
        if layer.is_group() || layer.is_adjustment() {
            return CommandOutcome::Nothing;
        }
        // The Rasterize menu item is only on for text, shape, smart object, fill and frame layers.
        if !include_style && layer.is_raster() {
            return CommandOutcome::Nothing;
        }
        let mut drawn = layer.clone();
        if !include_style {
            drawn.style = None;
        }
        drawn.fill_opacity = if include_style { layer.fill_opacity } else { 1.0 };
        let rendered = compositor::render_layer(self, &drawn, false);
        let mut raster = Layer::raster(layer.name.clone(), Surface::from_pixmap(rendered), PointI::default());
        raster.opacity = layer.opacity;
        raster.fill_opacity = if include_style { 1.0 } else { layer.fill_opacity };
        raster.blend_mode = layer.blend_mode;
        raster.mask = layer.mask.clone();
        raster.mask_enabled = layer.mask_enabled;
        raster.is_clipped = layer.is_clipped;
        raster.visible = layer.visible;
        raster.style = if include_style { None } else { layer.style.clone() };
        let id = layer.id();
        self.replace_layer(id, raster);
        self.committed(if include_style { s::EditorCommands_RasterizeLayerStyle } else { s::EditorCommands_RasterizeLayer })
    }

    /// Layer > Layer Style > Copy Layer Style: the style for the window to keep (`layer.style.copy`).
    pub fn copy_layer_style(&self) -> Option<LayerStyle> {
        self.active().and_then(|l| l.style.clone())
    }

    /// Layer > Layer Style > Paste Layer Style: onto every selected layer (`layer.style.paste`, which needs a copied
    /// style and an active layer).
    pub fn paste_layer_style(&mut self, style: &LayerStyle) -> CommandOutcome {
        if self.active().is_none() {
            return CommandOutcome::Nothing;
        }
        for id in self.selected_layers() {
            if let Some(layer) = self.find_layer_mut(id) {
                layer.style = Some(style.clone());
            }
        }
        self.committed(s::EditorCommands_PasteLayerStyle)
    }

    /// Layer > Layer Style > Clear Layer Style (`layer.style.clear`).
    pub fn clear_layer_style(&mut self) -> CommandOutcome {
        let Some(layer) = self.active_mut() else { return CommandOutcome::Nothing };
        layer.style = None;
        self.committed(s::EditorCommands_ClearLayerStyle)
    }

    /// Layer > Layer Mask > Disable or Enable (`layer.mask.toggle`).
    pub fn toggle_mask_enabled(&mut self) -> CommandOutcome {
        let Some(layer) = self.active_mut().filter(|l| l.mask.is_some()) else { return CommandOutcome::Nothing };
        layer.mask_enabled = !layer.mask_enabled;
        let enabled = layer.mask_enabled;
        self.committed(if enabled { s::EditorCommands_EnableLayerMask } else { s::EditorCommands_DisableLayerMask })
    }

    /// Layer > Layer Mask > Edit Mask: painting goes to the mask or back to the pixels; not a history step
    /// (`layer.mask.edit`).
    pub fn toggle_edit_mask(&mut self) {
        if self.active().is_some_and(|l| l.mask.is_some()) {
            self.editing_mask = !self.editing_mask;
            self.notify_structure_changed();
        }
    }

    /// Layer > Create or Release Clipping Mask (`layer.clip`).
    pub fn toggle_clipping(&mut self) -> CommandOutcome {
        let Some(layer) = self.active_mut() else { return CommandOutcome::Nothing };
        layer.is_clipped = !layer.is_clipped;
        let clipped = layer.is_clipped;
        self.committed(if clipped { s::EditorCommands_CreateClippingMask } else { s::EditorCommands_ReleaseClippingMask })
    }

    /// Layer > Lock All (`layer.lock`).
    pub fn toggle_lock_all(&mut self) -> CommandOutcome {
        let Some(layer) = self.active_mut() else { return CommandOutcome::Nothing };
        layer.lock_all = !layer.lock_all;
        self.committed(s::EditorCommands_LockLayer)
    }

    /// Layer > Hide Layers: each selected layer's visibility flips (`layer.hide`).
    pub fn toggle_hide_layers(&mut self) -> CommandOutcome {
        // The C# menu item needs an active layer (`HasLayer`).
        if self.active().is_none() {
            return CommandOutcome::Nothing;
        }
        let layers = self.selected_layers();
        for id in layers {
            if let Some(layer) = self.find_layer_mut(id) {
                layer.visible = !layer.visible;
            }
        }
        self.committed(s::EditorCommands_HideLayers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_layer_does_not_count_when_layers_are_aligned() {
        let mut doc = PhotoDocument::new(100, 100);
        let square = |at: i32| {
            let mut pixels = Surface::new(10, 10);
            pixels.make_mut().fill(tiny_skia::Color::BLACK);
            Layer::raster("", pixels, PointI::new(at, at))
        };
        let layers = [square(20), square(50), Layer::raster("", Surface::new(100, 100), PointI::default())];
        let ids = layers.each_ref().map(Layer::id);
        layers.into_iter().for_each(|l| doc.add_layer(l, None));
        doc.selected_layer_ids.extend(ids);
        doc.align_layers(LayerAlignment::Left);
        let lefts = [ids[0], ids[1]].map(|id| doc.find_layer(id).and_then(Layer::as_raster).map(|r| r.opaque_bounds().left));
        assert_eq!(lefts, [Some(20), Some(20)]);
    }
}
