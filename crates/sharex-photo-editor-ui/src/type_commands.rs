//! The Type menu's commands on the active text layer (#122 part 7d3, `EditorCommands.Select.cs`'s `RegisterType`):
//! orientation, anti-alias mode, font size, and turning the text into a shape layer or the work path. Rasterize Type Layer is
//! `PhotoDocument::rasterize`.

use sharex_l10n::photo_editor as s;
use sharex_photo_editor::commands::CommandOutcome;
use sharex_photo_editor::document::{ActivePath, PhotoDocument};
use sharex_photo_editor::layer::Layer;
use sharex_photo_editor::shape::ShapeContent;
use sharex_photo_editor::text::{TextAntiAlias, TextContent};
use sharex_photo_editor::vector::{FillType, VectorPath};

use crate::panel_commands::committed;

/// The active layer's text, when it is a text layer.
fn active_text(doc: &mut PhotoDocument) -> Option<&mut TextContent> {
    doc.active_mut().and_then(Layer::as_text_mut)
}

/// Whether the active layer is a text layer (the Type commands' `CanExecute`).
pub fn on_text(doc: &PhotoDocument) -> bool {
    doc.active().is_some_and(|l| l.as_text().is_some())
}

/// Type > Orientation's check marks: the active text layer's orientation.
pub fn is_vertical(doc: &PhotoDocument) -> Option<bool> {
    doc.active().and_then(Layer::as_text).map(|t| t.vertical)
}

/// `SetTextOrientation`: a history step even when it was that way already, as C# commits it.
pub fn set_orientation(doc: &mut PhotoDocument, vertical: bool) -> CommandOutcome {
    let Some(text) = active_text(doc) else { return CommandOutcome::Nothing };
    text.vertical = vertical;
    doc.invalidate(None);
    committed(doc, s::EditorCommands_ChangeTextOrientation)
}

/// Type > Anti-Alias's check marks: the active text layer's mode (`None` off a text layer).
pub fn anti_alias(doc: &PhotoDocument) -> Option<TextAntiAlias> {
    doc.active().and_then(Layer::as_text).map(|t| t.anti_alias)
}

/// `type.aa.{mode}`: the active text layer drawn in `mode`, a history step even when it was that mode already, as C#
/// commits it.
pub fn set_anti_alias(doc: &mut PhotoDocument, mode: TextAntiAlias) -> CommandOutcome {
    let Some(text) = active_text(doc) else { return CommandOutcome::Nothing };
    text.anti_alias = mode;
    doc.invalidate(None);
    committed(doc, s::EditorCommands_AntiAlias)
}

/// `ChangeFontSize`: by `delta` points, never below 1.
pub fn change_font_size(doc: &mut PhotoDocument, delta: f32) -> CommandOutcome {
    let Some(text) = active_text(doc) else { return CommandOutcome::Nothing };
    text.font_size = (text.font_size + delta).max(1.0);
    doc.invalidate(None);
    committed(doc, s::EditorCommands_SetFontSize)
}

/// `text.GetTextPath()` as an editable path (`VectorPath.FromSKPath`, which keeps the path's winding fill): empty when
/// there is no text to outline.
fn text_outline(text: &TextContent) -> VectorPath {
    text.text_path().map(|p| VectorPath::from_path(&p, FillType::Winding)).unwrap_or_default()
}

/// `TextToShape`: a shape layer of the text's outline in its place, filled with its colour and with no stroke, keeping
/// its name, opacity, blend mode, mask and style (and nothing else of it, as C# copies only those).
pub fn convert_to_shape(doc: &mut PhotoDocument) -> CommandOutcome {
    let Some(layer) = doc.active() else { return CommandOutcome::Nothing };
    let Some(text) = layer.as_text() else { return CommandOutcome::Nothing };
    let mut content = ShapeContent::new(text_outline(text));
    content.fill_color = Some(text.color);
    content.stroke_color = None;
    let mut shape = Layer::shape(layer.name.clone(), content);
    shape.opacity = layer.opacity;
    shape.blend_mode = layer.blend_mode;
    shape.mask = layer.mask.clone();
    shape.style = layer.style.clone();
    let old = layer.id();
    replace_layer(doc, old, shape);
    committed(doc, s::EditorCommands_ConvertToShape)
}

/// `TextToWorkPath`: the text's outline becomes the work path, made active.
pub fn create_work_path(doc: &mut PhotoDocument) -> CommandOutcome {
    let Some(text) = doc.active().and_then(Layer::as_text) else { return CommandOutcome::Nothing };
    let path = text_outline(text);
    doc.work_path = Some(path);
    doc.active_path = Some(ActivePath::Work);
    committed(doc, s::EditorCommands_CreateWorkPath)
}

/// `ReplaceLayer`: `replacement` where `old` was in its group, active and the only selected layer.
fn replace_layer(doc: &mut PhotoDocument, old: sharex_photo_editor::layer::LayerId, replacement: Layer) {
    let Some((parent, index)) = doc.location(old) else { return };
    let id = replacement.id();
    doc.remove_layer(old);
    doc.add_to_group(parent, replacement, Some(index));
    doc.active_layer = Some(id);
    doc.selected_layer_ids.clear();
    doc.selected_layer_ids.insert(id);
    doc.notify_structure_changed();
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_photo_editor::color::Color;
    use sharex_photo_editor::layer::LayerContent;

    fn with_text() -> PhotoDocument {
        let mut doc = PhotoDocument::new(200, 100);
        let mut text = TextContent::default();
        text.text = "Hi".into();
        text.font_size = 40.0;
        text.color = Color::rgb(200, 10, 20);
        let mut layer = Layer::text("Hi", text);
        layer.opacity = 0.5;
        doc.add_layer(layer, None);
        doc
    }

    #[test]
    fn orientation_and_size() {
        let mut doc = with_text();
        assert!(on_text(&doc));
        assert_eq!(is_vertical(&doc), Some(false));
        set_orientation(&mut doc, true);
        assert_eq!(is_vertical(&doc), Some(true));
        change_font_size(&mut doc, -2.0);
        assert_eq!(doc.active().and_then(Layer::as_text).map(|t| t.font_size), Some(38.0));
        // Never below 1.
        for _ in 0..30 {
            change_font_size(&mut doc, -2.0);
        }
        assert_eq!(doc.active().and_then(Layer::as_text).map(|t| t.font_size), Some(1.0));
    }

    #[test]
    fn anti_alias_mode() {
        let mut doc = PhotoDocument::new(10, 10);
        assert_eq!(anti_alias(&doc), None);
        assert!(matches!(set_anti_alias(&mut doc, TextAntiAlias::None), CommandOutcome::Nothing));
        let mut doc = with_text();
        assert_eq!(anti_alias(&doc), Some(TextAntiAlias::Smooth));
        set_anti_alias(&mut doc, TextAntiAlias::Crisp);
        assert_eq!(anti_alias(&doc), Some(TextAntiAlias::Crisp));
        assert_eq!(doc.history().current().map(|e| e.name.as_str()), Some(sharex_l10n::tr(s::EditorCommands_AntiAlias)));
        // The same mode again is still a step, as C# commits it.
        let steps = doc.history().entries().len();
        set_anti_alias(&mut doc, TextAntiAlias::Crisp);
        assert_eq!(doc.history().entries().len(), steps + 1);
    }

    #[test]
    fn text_to_shape_and_work_path() {
        let mut doc = with_text();
        let count = doc.all_layers().len();
        create_work_path(&mut doc);
        assert!(doc.work_path.as_ref().is_some_and(|p| !p.is_empty()));
        assert_eq!(doc.active_path, Some(ActivePath::Work));
        convert_to_shape(&mut doc);
        assert_eq!(doc.all_layers().len(), count);
        let layer = doc.active().expect("the shape is active");
        assert_eq!(layer.name, "Hi");
        assert_eq!(layer.opacity, 0.5);
        let LayerContent::Shape(shape) = &layer.content else { panic!("a shape layer") };
        assert_eq!(shape.fill_color, Some(Color::rgb(200, 10, 20)));
        assert_eq!(shape.stroke_color, None);
        assert!(!shape.path.is_empty());
        assert_eq!(doc.selected_layer_ids.len(), 1);
    }
}
