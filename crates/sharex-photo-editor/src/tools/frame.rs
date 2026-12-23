//! The Frame tool (`Tools/FrameTool.cs`).


use sharex_l10n::photo_editor as s;
use sharex_l10n::tr;

use super::{EditorCommand, EditorHost, OptionValue, Overlay, OverlayPen, Tool, ToolId, ToolInput, ToolOption, drag_rect, push_history};
use crate::document::format1;
use crate::geometry::{Point, RectI};
use crate::kinds::FrameContent;
use crate::layer::{Layer, LayerContent};
use crate::surface::{self, Surface};

/// The Frame tool (`FrameTool`): drags out a rectangular or elliptical frame layer; Ctrl turns the active layer into
/// its content, and a click selects the frame under the pointer.
#[derive(Default)]
pub struct FrameTool {
    start: Point,
    current: Point,
    dragging: bool,
    pub ellipse: bool,
    /// Shift and Alt at the last move, for the preview.
    modifiers: (bool, bool),
}

fn frame_count(host: &dyn EditorHost) -> usize {
    host.document().map_or(0, |d| d.all_layers().iter().filter(|l| matches!(l.content, LayerContent::Frame(_))).count())
}

impl Tool for FrameTool {
    fn id(&self) -> ToolId {
        ToolId::Frame
    }
    fn name(&self) -> &'static str {
        tr(s::FrameTool_Name)
    }
    fn hint(&self) -> &'static str {
        tr(s::FrameTool_Hint)
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if host.document().is_none() || !input.left_button {
            return;
        }
        self.start = input.doc;
        self.current = input.doc;
        self.modifiers = (input.shift(), input.alt());
        self.dragging = true;
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if !self.dragging {
            return;
        }
        self.current = input.doc;
        self.modifiers = (input.shift(), input.alt());
        host.invalidate_overlay();
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if !self.dragging || host.document().is_none() {
            return;
        }
        self.dragging = false;
        let rect = drag_rect(self.start, input.doc, input.shift(), input.alt());
        host.invalidate_overlay();
        if rect.width() < 4.0 || rect.height() < 4.0 {
            let doc = host.document_mut().unwrap();
            let hit = doc
                .all_layers()
                .into_iter()
                .filter(|l| matches!(&l.content, LayerContent::Frame(f) if f.frame.contains(input.doc)))
                .map(|l| l.id())
                .next_back();
            if let Some(id) = hit {
                doc.select_only(id);
                host.refresh_panels();
            }
            return;
        }
        let name = format1(tr(s::FrameTool_FrameNumber), frame_count(host) + 1);
        let mut frame = FrameContent::new(rect, self.ellipse);
        let doc = host.document_mut().unwrap();
        let mut converted = None;
        if input.ctrl()
            && let Some(active) = doc.active()
            && let LayerContent::Raster(raster) = &active.content
            && !active.is_background
        {
            // Ctrl-drag converts the active layer into the frame's content.
            let bounds = raster.opaque_bounds();
            if !bounds.is_empty() {
                let local = RectI::from_xywh(bounds.left - raster.offset.x, bounds.top - raster.offset.y, bounds.width(), bounds.height());
                frame.content = Some(Surface::from_pixmap(surface::crop(raster.surface.pixmap(), local)));
                frame.content_rect = bounds.to_rect();
                converted = Some(active.id());
            }
        }
        if let Some(id) = converted {
            doc.remove_layer(id);
        }
        doc.add_layer(Layer::frame(name, frame), None);
        push_history(host, tr(s::PropertiesPanel_Frame));
        host.invalidate_canvas(None);
    }

    fn draw_overlay(&self, _host: &dyn EditorHost, overlay: &mut Overlay) {
        if !self.dragging {
            return;
        }
        let (shift, alt) = self.modifiers;
        let rect = drag_rect(self.start, self.current, shift, alt);
        if self.ellipse {
            overlay.ellipse(rect, OverlayPen::Accent);
        } else {
            overlay.rect(rect, OverlayPen::Accent);
        }
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        vec![
            ToolOption::IconButton { id: "rectangle", icon: "photo-editor/frame-rectangle", tooltip: tr(s::FrameTool_RectangularTip).into(), active: !self.ellipse },
            ToolOption::IconButton { id: "ellipse", icon: "photo-editor/frame-ellipse", tooltip: tr(s::FrameTool_EllipticalTip).into(), active: self.ellipse },
            ToolOption::Separator,
            ToolOption::Button { id: "place", text: tr(s::PropertiesPanel_PlaceImageEllipsis).into(), tooltip: Some(tr(s::FrameTool_PlaceImageTip).into()) },
            ToolOption::button("clearcontent", tr(s::FrameTool_ClearFrameContent)),
        ]
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, _value: OptionValue) {
        match id {
            "rectangle" | "ellipse" => {
                self.ellipse = id == "ellipse";
                host.refresh_options();
            }
            "place" => host.run_command(EditorCommand::PlaceIntoFrame),
            "clearcontent" => {
                let Some(layer) = host.document_mut().and_then(|d| d.active_mut()) else { return };
                let LayerContent::Frame(frame) = &mut layer.content else { return };
                if frame.content.take().is_some() {
                    push_history(host, tr(s::FrameTool_ClearFrame));
                    host.invalidate_canvas(None);
                }
            }
            _ => {}
        }
    }

}
