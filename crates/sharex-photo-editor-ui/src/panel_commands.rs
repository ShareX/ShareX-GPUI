//! The Channels and Paths panels' commands (`UI/Commands/EditorCommands.Select.cs`): alpha channels, the work path
//! and saved paths, a path as a selection, a fill or a shape layer, and the selection as a work path. Each edits the
//! document and records a history state as the C# `Commit` does, or says why it can't (`Err`, the message
//! `ShowMessage` shows).

use sharex_l10n::{photo_editor as s, tr};
use sharex_photo_editor::blend::LayerBlendMode;
use sharex_photo_editor::color::Color;
use sharex_photo_editor::commands::CommandOutcome;
use sharex_photo_editor::document::{ActivePath, PhotoDocument};
use sharex_photo_editor::imaging::mask_ops;
use sharex_photo_editor::items::AlphaChannel;
use sharex_photo_editor::layer::{Layer, LayerContent};
use sharex_photo_editor::layer_ops;
use sharex_photo_editor::shape::ShapeContent;
use sharex_photo_editor::surface::Mask;
use sharex_photo_editor::vector::{NamedPath, VectorPath};

fn committed(doc: &mut PhotoDocument, name: sharex_l10n::Key) -> CommandOutcome {
    doc.commit(tr(name));
    CommandOutcome::Committed(name)
}

fn format1(template: &str, arg: &str) -> String {
    sharex_photo_editor::string_format(template, &[arg])
}

/// `NewChannel`: an empty alpha channel "Alpha {n}", active and shown.
pub fn new_channel(doc: &mut PhotoDocument) -> CommandOutcome {
    let name = format1(tr(s::EditorCommands_AlphaNumber), &(doc.channels.len() + 1).to_string());
    doc.channels.push(AlphaChannel { name, mask: Mask::new(doc.width(), doc.height(), 0), visible: true });
    doc.active_channel = Some(doc.channels.len() - 1);
    committed(doc, s::EditorCommands_NewChannel)
}

/// `DeleteChannel`: the active alpha channel goes.
pub fn delete_channel(doc: &mut PhotoDocument) -> CommandOutcome {
    let Some(i) = doc.active_channel.filter(|i| *i < doc.channels.len()) else { return CommandOutcome::Nothing };
    doc.channels.remove(i);
    doc.active_channel = None;
    committed(doc, s::EditorCommands_DeleteChannel)
}

/// The active path (`ActivePath.Path`): a saved one or the work path.
pub fn active_path(doc: &PhotoDocument) -> Option<&VectorPath> {
    match doc.active_path? {
        ActivePath::Saved(i) => doc.paths.get(i).map(|p| &p.path),
        ActivePath::Work => doc.work_path.as_ref(),
    }
}

/// `CurrentPath`: the active path, else the active shape layer's, else the work path.
pub fn current_path(doc: &PhotoDocument) -> Option<VectorPath> {
    active_path(doc).or_else(|| doc.active().and_then(Layer::as_shape).map(|s| &s.path)).or(doc.work_path.as_ref()).cloned()
}

/// `MaskOps.FromPath` (antialiased) of a path, document sized.
fn path_mask(doc: &PhotoDocument, path: &VectorPath) -> Mask {
    mask_ops::from_path(path.to_path().as_ref(), path.fill_type, doc.width(), doc.height(), true)
}

/// `PathToSelection`: the current path becomes the selection.
pub fn path_to_selection(doc: &mut PhotoDocument) -> Result<CommandOutcome, String> {
    let Some(path) = current_path(doc).filter(|p| !p.is_empty()) else { return Err(tr(s::EditorCommands_NoPathForSelection).to_string()) };
    let mask = path_mask(doc, &path);
    doc.set_selection(Some(mask));
    Ok(committed(doc, s::EditorCommands_MakeSelection))
}

/// `SelectionToPath` (Make Work Path): the selection's outline, within 1.5px, becomes the work path, made active.
pub fn selection_to_path(doc: &mut PhotoDocument) -> CommandOutcome {
    let Some(selection) = doc.selection() else { return CommandOutcome::Nothing };
    let path = mask_ops::to_path(selection.as_data(), 1.5);
    doc.work_path = Some(path);
    doc.active_path = Some(ActivePath::Work);
    committed(doc, s::EditorCommands_MakeWorkPath)
}

/// `FillPath`: the current path filled with `color` on the active pixel layer (within the selection).
pub fn fill_path(doc: &mut PhotoDocument, color: Color) -> Result<CommandOutcome, String> {
    let Some(path) = current_path(doc) else { return Ok(CommandOutcome::Nothing) };
    let layer = crate::doc_commands::editable_raster(doc, tr(s::EditorCommands_ActionFillPath))?;
    if !crate::doc_commands::can_cover(doc, layer) {
        return Err(crate::doc_commands::could_not(tr(s::EditorCommands_ActionFillPath)));
    }
    let mask = path_mask(doc, &path);
    let pixel = color.premultiplied();
    let area = layer_ops::composite_masked(doc, layer, |_, _| pixel, Some(&mask), 1.0, LayerBlendMode::Normal, None);
    doc.invalidate(Some(area));
    Ok(committed(doc, s::EditorCommands_FillPath))
}

/// `StrokePath`: the Brush tool's tip, size, opacity and flow in `color` along the current path on the active raster
/// layer, recorded even when nothing was painted (C# commits whatever the walk did).
pub fn stroke_path(doc: &mut PhotoDocument, brush: &sharex_photo_editor::tools::BrushBase, color: Color) -> Result<CommandOutcome, String> {
    let Some(path) = current_path(doc) else { return Ok(CommandOutcome::Nothing) };
    let layer = crate::doc_commands::editable_raster(doc, tr(s::EditorCommands_ActionStrokePath))?;
    if !crate::doc_commands::can_cover(doc, layer) {
        return Err(crate::doc_commands::could_not(tr(s::EditorCommands_ActionStrokePath)));
    }
    sharex_photo_editor::tools::stroke_path(doc, layer, &path, brush, color);
    Ok(committed(doc, s::EditorCommands_StrokePath))
}

/// `PathToShape` (the panel's Add Vector Mask button): a shape layer "Shape {n}" from the active or work path, filled
/// with `color`.
pub fn path_to_shape(doc: &mut PhotoDocument, color: Color) -> CommandOutcome {
    let Some(path) = active_path(doc).or(doc.work_path.as_ref()).filter(|p| !p.is_empty()).cloned() else { return CommandOutcome::Nothing };
    let count = doc.all_layers().into_iter().filter(|l| matches!(l.content, LayerContent::Shape(_))).count();
    let mut shape = ShapeContent::new(path);
    shape.fill_color = Some(color);
    let layer = Layer::shape(format1(tr(s::EditorCommands_ShapeNumber), &(count + 1).to_string()), shape);
    doc.active_path = None;
    // `AddLayer(shape)`: no anchor, so an expanded empty active group takes it.
    doc.add_layer(layer, None);
    committed(doc, s::EditorCommands_NewShapeLayer)
}

/// `PathToVectorMask`: the active layer's mask from the active or work path (a rasterized vector mask).
pub fn path_to_vector_mask(doc: &mut PhotoDocument) -> CommandOutcome {
    let Some(path) = active_path(doc).or(doc.work_path.as_ref()).filter(|p| !p.is_empty()).cloned() else { return CommandOutcome::Nothing };
    let mask = path_mask(doc, &path);
    let Some(layer) = doc.active_mut() else { return CommandOutcome::Nothing };
    layer.mask = Some(mask);
    committed(doc, s::EditorCommands_AddVectorMask)
}

/// `NewPath`: an empty saved path "Path {n}", made active.
pub fn new_path(doc: &mut PhotoDocument) -> CommandOutcome {
    let name = format1(tr(s::EditorCommands_PathNumber), &(doc.paths.len() + 1).to_string());
    doc.paths.push(NamedPath { name, path: VectorPath::default() });
    doc.active_path = Some(ActivePath::Saved(doc.paths.len() - 1));
    committed(doc, s::EditorCommands_NewPath)
}

/// `DeletePath`: the active path goes (the work path, or a saved one).
pub fn delete_path(doc: &mut PhotoDocument) -> CommandOutcome {
    match doc.active_path {
        Some(ActivePath::Work) => doc.work_path = None,
        Some(ActivePath::Saved(i)) if i < doc.paths.len() => {
            doc.paths.remove(i);
        }
        _ => return CommandOutcome::Nothing,
    }
    doc.active_path = None;
    committed(doc, s::EditorCommands_DeletePath)
}

/// A double click on the work path saves it as "Path {n}" (or the name typed), made active.
pub fn save_work_path(doc: &mut PhotoDocument, name: String) -> CommandOutcome {
    let Some(path) = doc.work_path.take() else { return CommandOutcome::Nothing };
    doc.paths.push(NamedPath { name, path });
    doc.active_path = Some(ActivePath::Saved(doc.paths.len() - 1));
    committed(doc, s::PathsPanel_SavePath)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_photo_editor::geometry::Point;
    use sharex_photo_editor::vector::{PathAnchor, SubPath};

    fn square(x: f32, y: f32, size: f32) -> VectorPath {
        let corners = [(x, y), (x + size, y), (x + size, y + size), (x, y + size)].map(|(x, y)| PathAnchor::corner(Point::new(x, y)));
        VectorPath { sub_paths: vec![SubPath::new(corners.to_vec(), true)], ..Default::default() }
    }

    #[test]
    fn channels_are_added_active_and_deleted() {
        let mut doc = PhotoDocument::new(8, 8);
        assert_eq!(new_channel(&mut doc), CommandOutcome::Committed(s::EditorCommands_NewChannel));
        assert_eq!(doc.channels.len(), 1);
        assert_eq!(doc.active_channel, Some(0));
        assert!(doc.channels[0].visible);
        assert_eq!(delete_channel(&mut doc), CommandOutcome::Committed(s::EditorCommands_DeleteChannel));
        assert!(doc.channels.is_empty() && doc.active_channel.is_none());
        assert_eq!(delete_channel(&mut doc), CommandOutcome::Nothing);
    }

    #[test]
    fn a_path_becomes_the_selection_and_the_selection_a_work_path() {
        let mut doc = PhotoDocument::new(20, 20);
        assert!(path_to_selection(&mut doc).is_err(), "no path yet");
        doc.work_path = Some(square(4.0, 4.0, 8.0));
        path_to_selection(&mut doc).unwrap();
        assert_eq!(doc.selection_at(6, 6), 1.0);
        assert_eq!(doc.selection_at(15, 15), 0.0);
        doc.work_path = None;
        selection_to_path(&mut doc);
        assert!(doc.work_path.as_ref().is_some_and(|p| !p.is_empty()));
        assert_eq!(doc.active_path, Some(ActivePath::Work));
    }

    #[test]
    fn a_path_fills_the_active_pixel_layer_or_says_why_not() {
        let mut doc = PhotoDocument::new(20, 20);
        doc.work_path = Some(square(0.0, 0.0, 10.0));
        fill_path(&mut doc, Color::rgb(255, 0, 0)).unwrap();
        let surface = doc.active().unwrap().as_raster().unwrap().surface.clone();
        assert_eq!(surface.get(5, 5) & 0x00FF_FFFF, 0x00FF_0000);
        doc.active_mut().unwrap().lock_all = true;
        assert!(fill_path(&mut doc, Color::rgb(255, 0, 0)).is_err());
    }

    #[test]
    fn paths_are_added_saved_deleted_and_made_shapes() {
        let mut doc = PhotoDocument::new(20, 20);
        new_path(&mut doc);
        assert_eq!(doc.active_path, Some(ActivePath::Saved(0)));
        delete_path(&mut doc);
        assert!(doc.paths.is_empty() && doc.active_path.is_none());
        doc.work_path = Some(square(2.0, 2.0, 6.0));
        save_work_path(&mut doc, "Mine".into());
        assert_eq!(doc.paths[0].name, "Mine");
        assert!(doc.work_path.is_none());
        let layers = doc.all_layers().len();
        path_to_shape(&mut doc, Color::rgb(0, 0, 255));
        assert_eq!(doc.all_layers().len(), layers + 1);
        assert!(doc.active_path.is_none());
        assert_eq!(doc.active().and_then(Layer::as_shape).and_then(|s| s.fill_color), Some(Color::rgb(0, 0, 255)));
    }
}
