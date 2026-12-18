//! What `CanvasView.Render` draws of the document itself over the image: artboards with their names, slices with
//! their numbers, frames, notes, counts, colour samplers, and the active path (or the active shape's outline while the
//! Move tool is on). Built from the document each frame and painted at the same places in the layering as C#.

use gpui::{point, px, App, FontWeight, Pixels, Point, SharedString, TextRun, Window};
use sharex_photo_editor::color::Color;
use sharex_photo_editor::document::PhotoDocument;
use sharex_photo_editor::geometry::{Point as DocPoint, Rect};
use sharex_photo_editor::layer::LayerContent;
use sharex_photo_editor::tools::view::{DocumentView, ScreenPoint};
use sharex_photo_editor::tools::{Overlay, OverlayFill, OverlayItem, OverlayPen, ToolId};
use sharex_theme::Rgba8;
use sharex_ui::hsla;
use crate::controls::color8;

/// One thing drawn of the document: an `OverlayContext` call or a shape drawn straight on the canvas (as overlay
/// items, which keep fractional positions where a quad would snap to whole pixels), or a label.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum DocItem {
    Overlay(OverlayItem),
    /// `DrawText` in Segoe UI with its line box's top left at `at` (or its middle there, `middle`).
    Label { at: ScreenPoint, text: String, size: f32, color: Rgba8, bold: bool, middle: bool },
}

/// The document's items in the three places C# draws them: the artboards before the grid, the slices before the
/// guides, and the rest after the selection.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct DocItems {
    pub artboards: Vec<DocItem>,
    pub slices: Vec<DocItem>,
    pub items: Vec<DocItem>,
}

/// What of the editor's state the items depend on besides the document.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ItemOptions {
    pub show_slices: bool,
    pub show_notes: bool,
    pub show_count: bool,
    pub active_tool: ToolId,
    /// `PhotoEditorTheme.AccentBrush` (the overlay's accent) and `AccentTextBrush`.
    pub accent: Rgba8,
    pub accent_text: Rgba8,
}

/// `Brushes.LightGray`.
const LIGHT_GRAY: Rgba8 = Rgba8::rgb(0xD3D3D3);
const BLACK: Color = Color { r: 0, g: 0, b: 0, a: 255 };
const WHITE: Color = Color { r: 255, g: 255, b: 255, a: 255 };

/// The path tools (`PathToolBase`'s subclasses), which draw the path themselves.
fn is_path_tool(id: ToolId) -> bool {
    matches!(
        id,
        ToolId::Pen
            | ToolId::FreeformPen
            | ToolId::CurvaturePen
            | ToolId::AddAnchorPoint
            | ToolId::DeleteAnchorPoint
            | ToolId::ConvertPoint
            | ToolId::PathSelection
            | ToolId::DirectSelection
    )
}

/// `DrawRectangle(fill, new Pen(Brushes.Black, 1), rect)`: a note's box.
fn note_box(at: ScreenPoint, width: f64, height: f64, fill: Color) -> [DocItem; 2] {
    let corners = vec![at, ScreenPoint::new(at.x + width, at.y), ScreenPoint::new(at.x + width, at.y + height), ScreenPoint::new(at.x, at.y + height)];
    let mut outline = corners.clone();
    outline.push(at);
    [DocItem::Overlay(OverlayItem::Area { figures: vec![corners], color: fill }), DocItem::Overlay(OverlayItem::Polyline { points: outline, color: BLACK, width: 1.0 })]
}

/// `DrawEllipse(fill, new Pen(Brushes.White, 1), center, r, r)`: a count's marker.
fn count_dot(center: ScreenPoint, radius: f64, fill: Color) -> [DocItem; 2] {
    let circle = (0..48)
        .map(|i| {
            let a = i as f64 / 48.0 * std::f64::consts::TAU;
            ScreenPoint::new(center.x + radius * a.cos(), center.y + radius * a.sin())
        })
        .collect();
    [DocItem::Overlay(OverlayItem::Area { figures: vec![circle], color: fill }), DocItem::Overlay(OverlayItem::Ring { center, radius, color: WHITE, width: 1.0 })]
}

fn with_opacity(c: Rgba8, opacity: f32) -> Color {
    Color { r: c.r, g: c.g, b: c.b, a: (opacity * 255.0).round() as u8 }
}

/// A note's text as its label shows it: the first 40 characters and an ellipsis, on one line.
pub(crate) fn note_preview(text: &str) -> String {
    let short: String = if text.encode_utf16().count() > 40 {
        // `Text[..40]` counts UTF-16 units; a pair split at 40 keeps its first half out.
        let mut units = 0;
        let mut out: String = text.chars().take_while(|c| {
            units += c.len_utf16();
            units <= 40
        }).collect();
        out.push('…');
        out
    } else {
        text.to_owned()
    };
    short.replace('\n', " ")
}

/// Builds the items for `doc` as `view` shows it.
pub(crate) fn build(doc: &PhotoDocument, view: &DocumentView, o: &ItemOptions) -> DocItems {
    let mut out = DocItems::default();
    let active = doc.active().map(|l| l.id());
    let overlay = |f: &mut dyn FnMut(&mut Overlay)| {
        let mut ov = Overlay::new(view);
        f(&mut ov);
        ov.items.into_iter().map(DocItem::Overlay).collect::<Vec<_>>()
    };

    // `DrawArtboards`.
    for layer in doc.all_layers() {
        let LayerContent::Group(g) = &layer.content else { continue };
        let Some(b) = g.artboard_bounds else { continue };
        let rect = Rect::from_xywh(b.left as f32, b.top as f32, b.width() as f32, b.height() as f32);
        let pen = OverlayPen::Solid { color: Color { r: 200, g: 200, b: 200, a: 120 }, width: 1.0 };
        out.artboards.extend(overlay(&mut |ov| ov.rect(rect, pen)));
        let p = view.doc_to_screen(DocPoint::new(b.left as f32, b.top as f32));
        let color = if active == Some(layer.id()) { o.accent_text } else { LIGHT_GRAY };
        out.artboards.push(DocItem::Label { at: ScreenPoint::new(p.x, p.y - 16.0), text: layer.name.clone(), size: 11.0, color, bold: false, middle: false });
    }

    // `DrawSlices`.
    if o.show_slices {
        for (i, slice) in doc.slices.iter().enumerate() {
            let b = slice.bounds;
            let rect = Rect::from_xywh(b.left as f32, b.top as f32, b.width() as f32, b.height() as f32);
            out.slices.extend(overlay(&mut |ov| ov.rect(rect, OverlayPen::Accent)));
            let at = view.doc_to_screen(DocPoint::new(b.left as f32, b.top as f32));
            out.slices.push(DocItem::Overlay(OverlayItem::Text { at, text: format!("{:02}", i + 1), offset: ScreenPoint::new(2.0, 2.0), background: Some(OverlayFill::Accent) }));
        }
    }

    // `DrawFrames`.
    for layer in doc.all_layers() {
        let LayerContent::Frame(f) = &layer.content else { continue };
        if !doc.is_effectively_visible(layer.id()) {
            continue;
        }
        let r = f.frame;
        if f.content.is_none() {
            // Empty frames show a placeholder cross.
            let pen = OverlayPen::Solid { color: Color { r: 160, g: 160, b: 160, a: 160 }, width: 1.0 };
            out.items.extend(overlay(&mut |ov| {
                if f.ellipse {
                    ov.ellipse(r, pen);
                } else {
                    ov.rect(r, pen);
                }
                ov.line(DocPoint::new(r.left, r.top), DocPoint::new(r.right, r.bottom), pen);
                ov.line(DocPoint::new(r.right, r.top), DocPoint::new(r.left, r.bottom), pen);
            }));
        } else if active == Some(layer.id()) {
            out.items.extend(overlay(&mut |ov| {
                if f.ellipse {
                    ov.ellipse(r, OverlayPen::Accent);
                } else {
                    ov.rect(r, OverlayPen::Accent);
                }
            }));
        }
    }

    // `DrawNotes`.
    if o.show_notes {
        for note in &doc.notes {
            let p = view.doc_to_screen(note.position);
            out.items.extend(note_box(p, 16.0, 18.0, Color { a: 255, ..note.color }));
            for (x0, x1, y) in [(3.0, 13.0, 6.0), (3.0, 11.0, 10.0)] {
                out.items.push(DocItem::Overlay(OverlayItem::Polyline {
                    points: vec![ScreenPoint::new(p.x + x0, p.y + y), ScreenPoint::new(p.x + x1, p.y + y)],
                    color: BLACK,
                    width: 1.0,
                }));
            }
            if !note.text.is_empty() && view.zoom >= 0.25 {
                out.items.push(DocItem::Overlay(OverlayItem::Text { at: p, text: note_preview(&note.text), offset: ScreenPoint::new(20.0, 0.0), background: None }));
            }
        }
    }

    // `DrawCounts`: each group numbers its own markers.
    if o.show_count && !doc.count_groups.is_empty() {
        let mut numbers: std::collections::HashMap<i32, u32> = std::collections::HashMap::new();
        for item in &doc.counts {
            let group = &doc.count_groups[item.group.clamp(0, doc.count_groups.len() as i32 - 1) as usize];
            if !group.visible {
                continue;
            }
            let n = numbers.entry(item.group).or_insert(0);
            *n += 1;
            let p = view.doc_to_screen(item.position);
            let fill = Color { a: 255, ..group.color };
            let marker = group.marker_size as f64;
            out.items.extend(count_dot(p, marker, fill));
            out.items.push(DocItem::Label { at: ScreenPoint::new(p.x + marker + 2.0, p.y), text: n.to_string(), size: group.label_size, color: color8(fill), bold: true, middle: true });
        }
    }

    // `DrawSamplers`.
    for (i, sampler) in doc.samplers.iter().enumerate() {
        let p = view.doc_to_screen(sampler.position);
        out.items.push(DocItem::Overlay(OverlayItem::Ring { center: p, radius: 6.0, color: BLACK, width: 3.0 }));
        out.items.push(DocItem::Overlay(OverlayItem::Ring { center: p, radius: 6.0, color: WHITE, width: 1.0 }));
        out.items.push(DocItem::Overlay(OverlayItem::Polyline { points: vec![ScreenPoint::new(p.x - 10.0, p.y), ScreenPoint::new(p.x + 10.0, p.y)], color: WHITE, width: 1.0 }));
        out.items.push(DocItem::Overlay(OverlayItem::Polyline { points: vec![ScreenPoint::new(p.x, p.y - 10.0), ScreenPoint::new(p.x, p.y + 10.0)], color: WHITE, width: 1.0 }));
        out.items.push(DocItem::Label { at: ScreenPoint::new(p.x + 8.0, p.y + 4.0), text: (i + 1).to_string(), size: 11.0, color: Rgba8::rgb(0xFFFFFF), bold: false, middle: false });
    }

    // The active path, unless a path tool draws it or the active layer is a shape; the active shape's outline while
    // the Move tool is on.
    if !is_path_tool(o.active_tool) {
        let shape = doc.active().and_then(|l| l.as_shape());
        if let (Some(path), None) = (crate::panel_commands::active_path(doc), shape) {
            let pen = OverlayPen::Solid { color: with_opacity(o.accent, 0.8), width: 1.0 };
            out.items.extend(overlay(&mut |ov| ov.path(path, pen, None)));
        }
        if let (Some(shape), ToolId::Move) = (shape, o.active_tool) {
            let pen = OverlayPen::Solid { color: with_opacity(o.accent, 0.5), width: 1.0 };
            out.items.extend(overlay(&mut |ov| ov.path(&shape.path, pen, None)));
        }
    }
    out
}

/// The line box height of Segoe UI at `size` (its ascent and descent, 2210 + 514 units of 2048).
fn line_height(size: f32) -> f32 {
    size * (2210.0 + 514.0) / 2048.0
}

/// Paints `items` with the canvas's top left at `origin`.
pub(crate) fn paint(items: &[DocItem], origin: Point<Pixels>, accent: Rgba8, window: &mut Window, cx: &mut App) {
    for item in items {
        match item {
            DocItem::Overlay(o) => crate::overlay::paint(std::slice::from_ref(o), origin, accent, window, cx),
            DocItem::Label { at: p, text, size: font_size, color, bold, middle } => {
                if text.is_empty() {
                    continue;
                }
                let mut font = sharex_ui::fonts::font("Segoe UI");
                if *bold {
                    font.weight = FontWeight::BOLD;
                }
                let run = TextRun { len: text.len(), font, color: hsla(*color), background_color: None, underline: None, strikethrough: None };
                let line = window.text_system().shape_line(SharedString::from(text.clone()), px(*font_size), &[run], None);
                let height = line_height(*font_size);
                let top = if *middle { p.y as f32 - height / 2.0 } else { p.y as f32 };
                let _ = line.paint(point(origin.x + px(p.x as f32), origin.y + px(top)), px(height), gpui::TextAlign::Left, None, window, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_photo_editor::geometry::RectI;
    use sharex_photo_editor::items::{ColorSamplerPoint, CountGroup, CountItem, NoteItem, SliceItem};

    fn options() -> ItemOptions {
        ItemOptions { show_slices: true, show_notes: true, show_count: true, active_tool: ToolId::Brush, accent: Rgba8::rgb(0x0078D4), accent_text: Rgba8::rgb(0x99EBFF) }
    }

    fn view(doc: &PhotoDocument) -> DocumentView {
        let mut v = DocumentView::new(doc.width(), doc.height());
        v.zoom = 1.0;
        v.viewport_width = 400.0;
        v.viewport_height = 300.0;
        v
    }

    #[test]
    fn a_long_note_is_cut_at_40_and_kept_on_one_line() {
        assert_eq!(note_preview("a\nb"), "a b");
        let long = "x".repeat(45);
        assert_eq!(note_preview(&long), format!("{}…", "x".repeat(40)));
        assert_eq!(note_preview(&"y".repeat(40)), "y".repeat(40));
    }

    #[test]
    fn slices_are_numbered_and_hidden_with_their_setting() {
        let mut doc = PhotoDocument::new(100, 80);
        doc.slices.push(SliceItem { bounds: RectI::from_xywh(0, 0, 50, 40), ..Default::default() });
        doc.slices.push(SliceItem { bounds: RectI::from_xywh(50, 0, 50, 40), ..Default::default() });
        let v = view(&doc);
        let items = build(&doc, &v, &options());
        let labels: Vec<&str> = items.slices.iter().filter_map(|i| match i {
            DocItem::Overlay(OverlayItem::Text { text, .. }) => Some(text.as_str()),
            _ => None,
        }).collect();
        assert_eq!(labels, ["01", "02"]);
        assert!(build(&doc, &v, &ItemOptions { show_slices: false, ..options() }).slices.is_empty());
    }

    #[test]
    fn counts_number_per_group_and_skip_hidden_groups() {
        let mut doc = PhotoDocument::new(100, 80);
        doc.count_groups = vec![CountGroup::default(), CountGroup { visible: false, ..CountGroup::default() }];
        for (x, group) in [(10.0, 0), (20.0, 1), (30.0, 0), (40.0, 5)] {
            doc.counts.push(CountItem { position: DocPoint::new(x, 10.0), group });
        }
        let items = build(&doc, &view(&doc), &options());
        let labels: Vec<&str> = items.items.iter().filter_map(|i| match i {
            DocItem::Label { text, .. } => Some(text.as_str()),
            _ => None,
        }).collect();
        // Group 5 is clamped to the last group, which is hidden.
        assert_eq!(labels, ["1", "2"]);
    }

    #[test]
    fn samplers_and_notes_draw_at_their_points() {
        let mut doc = PhotoDocument::new(100, 80);
        doc.samplers.push(ColorSamplerPoint { position: DocPoint::new(5.0, 6.0) });
        doc.notes.push(NoteItem { position: DocPoint::new(1.0, 2.0), text: "hi".into(), ..Default::default() });
        let v = view(&doc);
        let items = build(&doc, &v, &options());
        let p = v.doc_to_screen(DocPoint::new(1.0, 2.0));
        let note_color = Color { a: 255, ..NoteItem::default().color };
        assert!(items.items.iter().any(|i| matches!(i, DocItem::Overlay(OverlayItem::Area { figures, color }) if *color == note_color && figures[0][0] == p)));
        assert!(items.items.iter().any(|i| matches!(i, DocItem::Label { text, .. } if text == "1")));
        assert!(items.items.iter().any(|i| matches!(i, DocItem::Overlay(OverlayItem::Text { text, .. }) if text == "hi")));
        assert!(build(&doc, &v, &ItemOptions { show_notes: false, ..options() }).items.iter().all(|i| !matches!(i, DocItem::Overlay(OverlayItem::Area { .. }))));
    }

    #[test]
    fn the_path_tools_draw_the_active_path_themselves() {
        assert!(is_path_tool(ToolId::Pen));
        assert!(is_path_tool(ToolId::DirectSelection));
        assert!(!is_path_tool(ToolId::Move));
        assert!(!is_path_tool(ToolId::Rectangle));
    }
}
