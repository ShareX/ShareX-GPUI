//! Dragging a guide out of a ruler (`RulerControl`'s pointer handlers): it follows the pointer until the button comes
//! up, and stays when that is over the canvas.

use crate::window::PhotoEditorWindow;
use gpui::{px, Context, Div, InteractiveElement, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Stateful, Styled, Window};
use sharex_l10n::{photo_editor as s, tr};
use sharex_photo_editor::items::Guide;

/// A guide being dragged, in the document it was started in.
#[derive(Clone)]
pub(crate) struct PendingGuide {
    doc: u64,
    guide: Guide,
}

impl PhotoEditorWindow {
    /// A ruler's box that a guide can be dragged out of: a horizontal guide from the top ruler, a vertical one from the
    /// left.
    pub(crate) fn ruler_drag(ruler: Div, horizontal: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let ruler = ruler.id(if horizontal { "pe-ruler-top" } else { "pe-ruler-left" });
        let ruler = if horizontal { ruler.cursor_ns_resize() } else { ruler.cursor_ew_resize() };
        ruler.on_mouse_down(MouseButton::Left, cx.listener(move |v, e: &MouseDownEvent, window, cx| v.ruler_pressed(horizontal, e.position, window, cx)))
    }

    fn ruler_pressed(&mut self, horizontal: bool, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.lock_guides || self.tools.busy || Self::dialog_open(window, cx) {
            return;
        }
        let Some(doc) = self.active_doc_id() else { return };
        // A new guide is a history step, so text being typed is committed first, as before a menu command.
        self.end_text_editing_now(true, window, cx);
        self.pending_guide = Some(PendingGuide { doc, guide: Guide { horizontal, position: 0.0 } });
        self.move_guide(position, cx);
    }

    /// `UpdateGuide`: the guide at the pointer, snapped, on a whole pixel.
    fn move_guide(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let (x, y) = self.canvas_point(position);
        let (x, y) = self.docs[i].view.screen_to_doc((x as f64, y as f64));
        let at = self.snap(sharex_photo_editor::geometry::Point::new(x as f32, y as f32));
        if let Some(PendingGuide { guide, .. }) = &mut self.pending_guide {
            guide.position = if guide.horizontal { at.y } else { at.x }.round_ties_even();
            cx.notify();
        }
    }

    /// The guide to draw while it is dragged: only over the document it was started in.
    pub(crate) fn pending_guide_shown(&self) -> Option<Guide> {
        self.pending_guide.as_ref().filter(|p| self.active_doc_id() == Some(p.doc)).map(|p| p.guide)
    }

    /// The pointer moved, anywhere in the window; with the button up (it came up where no release was heard) the drag is
    /// over.
    pub(crate) fn guide_moved(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.pending_guide.is_none() {
            return;
        }
        if e.pressed_button == Some(MouseButton::Left) {
            self.move_guide(e.position, cx);
        } else {
            self.pending_guide = None;
            cx.notify();
        }
    }

    /// The button came up: over the canvas the guide is added, with the guides shown, recorded as "New Guide".
    pub(crate) fn guide_released(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_guide.is_none() {
            return;
        }
        self.move_guide(position, cx);
        let shown = self.pending_guide_shown();
        self.pending_guide = None;
        cx.notify();
        let over_canvas = self.canvas_bounds().contains(&position) && !Self::dialog_open(window, cx);
        let Some((guide, doc)) = shown.filter(|_| over_canvas).zip(self.active_doc_mut()) else { return };
        doc.guides.push(guide);
        doc.commit(tr(s::EditorCommands_NewGuide));
        self.settings.show_guides = true;
    }

    /// Where the canvas is in the window.
    fn canvas_bounds(&self) -> gpui::Bounds<Pixels> {
        let (x, y) = self.canvas_geometry();
        let (width, height) = self.active.map_or((0.0, 0.0), |i| self.docs[i].view.viewport);
        gpui::Bounds::new(gpui::point(px(x), px(y)), gpui::size(px(width as f32), px(height as f32)))
    }
}
