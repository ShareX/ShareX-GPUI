//! The Slice and Slice Select tools (`Tools/SliceTools.cs`).


use sharex_l10n::photo_editor as s;
use sharex_l10n::tr;

use super::{
    EditorHost, Key, Modifiers, OptionValue, Overlay, OverlayPen, TextPrompt, Tool, ToolCursor, ToolId, ToolInput, ToolOption, base_key_down, drag_rect,
    push_history,
};
use crate::color::Color;
use crate::document::PhotoDocument;
use crate::geometry::{Point, Rect, RectI};
use crate::items::SliceItem;

/// `Path.GetFileNameWithoutExtension`.
fn file_stem(name: &str) -> &str {
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
    match name.rfind('.') {
        Some(i) => &name[..i],
        None => name,
    }
}

/// The Slice tool (`SliceTool`): drags out a slice, or places one of a fixed size; slices from the guides.
#[derive(Default)]
pub struct SliceTool {
    start: Point,
    current: Point,
    dragging: bool,
    pub fixed_width: f32,
    pub fixed_height: f32,
}

impl SliceTool {
    /// `Rect`: the dragged (or fixed-size) rectangle, rounded and kept on the canvas.
    fn rect(&self, doc: &PhotoDocument) -> RectI {
        let r = if self.fixed_width > 0.0 && self.fixed_height > 0.0 {
            Rect::from_xywh(self.current.x, self.current.y, self.fixed_width, self.fixed_height)
        } else {
            drag_rect(self.start, self.current, false, false)
        };
        let mut i = r.round();
        i.intersect(doc.bounds());
        i
    }

    /// Slices from Guides: one slice per cell between the guides and the canvas edges.
    fn slices_from_guides(&mut self, host: &mut dyn EditorHost) {
        let Some(doc) = host.document_mut() else { return };
        // `Distinct` then `OrderBy`: the first of equal values stays, and the sort is stable.
        let positions = |horizontal: bool, end: i32| {
            let mut values: Vec<f32> = Vec::new();
            for v in doc.guides.iter().filter(|g| g.horizontal == horizontal).map(|g| g.position).chain([0.0, end as f32]) {
                if !values.iter().any(|&x| x == v || x.is_nan() && v.is_nan()) {
                    values.push(v);
                }
            }
            values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            values
        };
        let xs = positions(false, doc.width());
        let ys = positions(true, doc.height());
        doc.slices.clear();
        for r in 0..ys.len().saturating_sub(1) {
            for c in 0..xs.len().saturating_sub(1) {
                doc.slices.push(SliceItem {
                    bounds: RectI::new(xs[c] as i32, ys[r] as i32, xs[c + 1] as i32, ys[r + 1] as i32),
                    name: format!("slice_{:02}_{:02}", r + 1, c + 1),
                    ..SliceItem::default()
                });
            }
        }
        push_history(host, tr(s::SliceTools_SlicesFromGuides));
        host.invalidate_overlay();
    }
}

impl Tool for SliceTool {
    fn id(&self) -> ToolId {
        ToolId::Slice
    }
    fn name(&self) -> &'static str {
        tr(s::SliceTools_SliceTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::SliceTools_SliceHint)
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if host.document().is_none() || !input.left_button {
            return;
        }
        self.start = input.doc;
        self.current = input.doc;
        self.dragging = true;
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if !self.dragging {
            return;
        }
        self.current = input.doc;
        host.invalidate_overlay();
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, _input: &ToolInput) {
        if !self.dragging {
            return;
        }
        let Some(doc) = host.document_mut() else { return };
        self.dragging = false;
        let rect = self.rect(doc);
        host.invalidate_overlay();
        if rect.width() < 2 || rect.height() < 2 {
            return;
        }
        let doc = host.document_mut().unwrap();
        let name = format!("{}_{:02}", file_stem(doc.display_name().trim_end_matches('*')), doc.slices.len() + 1);
        doc.slices.push(SliceItem { bounds: rect, name, ..SliceItem::default() });
        push_history(host, tr(s::SliceTools_Slice));
    }

    fn draw_overlay(&self, host: &dyn EditorHost, overlay: &mut Overlay) {
        let Some(doc) = host.document() else { return };
        if self.dragging {
            overlay.rect(self.rect(doc).to_rect(), OverlayPen::Accent);
        }
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        vec![
            ToolOption::number("fixedwidth", tr(s::SliceTools_FixedWColon).into(), 0.0, 30000.0, self.fixed_width as f64, "0", Some("px".into())),
            ToolOption::number("fixedheight", tr(s::CropTools_HColon).into(), 0.0, 30000.0, self.fixed_height as f64, "0", Some("px".into())),
            ToolOption::button("fromguides", tr(s::SliceTools_SlicesFromGuides)),
            ToolOption::button("clear", tr(s::SliceTools_ClearSlices)),
        ]
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        match (id, value) {
            ("fixedwidth", OptionValue::Number(v)) => self.fixed_width = v as f32,
            ("fixedheight", OptionValue::Number(v)) => self.fixed_height = v as f32,
            ("fromguides", _) => self.slices_from_guides(host),
            ("clear", _) => {
                let Some(doc) = host.document_mut() else { return };
                doc.slices.clear();
                push_history(host, tr(s::SliceTools_ClearSlices));
                host.invalidate_overlay();
            }
            _ => {}
        }
    }

}

/// What a Slice Select prompt was for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SlicePrompt {
    Rename,
    Divide,
}

/// The Slice Select tool (`SliceSelectTool`): picks a slice, moves it or drags its corners, renames it with a
/// double-click, divides it, deletes it with Delete.
#[derive(Default)]
pub struct SliceSelectTool {
    /// The slice's index, the document's state generation when it was picked and the slice as this tool last left
    /// it. C# holds the slice object, which an undo, Slices from Guides or a resize takes out of the document; a
    /// canvas change that only moves the slices keeps it.
    selected: Option<(usize, u64, SliceItem)>,
    handle: i32,
    drag_start: Point,
    start_bounds: RectI,
    prompt: Option<SlicePrompt>,
}

impl SliceSelectTool {
    /// The selected slice's index, while it is still the document's.
    pub fn selected(&self, doc: &PhotoDocument) -> Option<usize> {
        let (i, generation, kept) = self.selected.as_ref()?;
        let s = doc.slices.get(*i)?;
        // The same slice, perhaps moved by a canvas change (`ApplyMatrix` offsets slices in place).
        let same = s.name == kept.name
            && s.url == kept.url
            && s.user_slice == kept.user_slice
            && (s.bounds.width(), s.bounds.height()) == (kept.bounds.width(), kept.bounds.height());
        (*generation == doc.state_generation() && same).then_some(*i)
    }

    fn selected_in(&self, host: &dyn EditorHost) -> Option<usize> {
        self.selected(host.document()?)
    }

    fn select(&mut self, doc: &PhotoDocument, index: Option<usize>) {
        self.selected = index.map(|i| (i, doc.state_generation(), doc.slices[i].clone()));
    }

    /// Changes the selected slice and keeps the tool's copy of it.
    fn edit_selected(&mut self, host: &mut dyn EditorHost, i: usize, edit: impl FnOnce(&mut SliceItem)) {
        let doc = host.document_mut().unwrap();
        edit(&mut doc.slices[i]);
        if let Some(selected) = &mut self.selected {
            selected.2 = doc.slices[i].clone();
        }
    }

    /// Divide...: rows by columns of equal slices in place of the selected one.
    fn divide(&mut self, host: &mut dyn EditorHost, text: &str) {
        let Some(index) = self.selected_in(host) else { return };
        let text = text.to_lowercase();
        let parts: Vec<&str> = text.split('x').collect();
        if parts.len() != 2 {
            return;
        }
        let (Ok(rows), Ok(cols)) = (parts[0].trim().parse::<i32>(), parts[1].trim().parse::<i32>()) else { return };
        if rows < 1 || cols < 1 {
            return;
        }
        let doc = host.document_mut().unwrap();
        let slice = doc.slices.remove(index);
        let b = slice.bounds;
        // A slice is a pixel wide and high at least, so a mistyped count can't fill the memory with empty ones.
        let (rows, cols) = (rows.min(b.height().max(1)), cols.min(b.width().max(1)));
        let part = |length: i32, i: i32, count: i32| (length as i64 * i as i64 / count as i64) as i32;
        for r in 0..rows {
            for c in 0..cols {
                doc.slices.push(SliceItem {
                    bounds: RectI::new(
                        b.left + part(b.width(), c, cols),
                        b.top + part(b.height(), r, rows),
                        b.left + part(b.width(), c + 1, cols),
                        b.top + part(b.height(), r + 1, rows),
                    ),
                    name: format!("{}_{}_{}", slice.name, r + 1, c + 1),
                    ..SliceItem::default()
                });
            }
        }
        self.selected = None;
        push_history(host, tr(s::SliceTools_DivideSlice));
        host.refresh_options();
        host.invalidate_overlay();
    }
}

fn corners(b: RectI) -> [Point; 4] {
    let (l, t, r, bt) = (b.left as f32, b.top as f32, b.right as f32, b.bottom as f32);
    [Point::new(l, t), Point::new(r, t), Point::new(r, bt), Point::new(l, bt)]
}

/// `SKRectI.Standardized`: left above right and top above bottom.
fn standardized(r: RectI) -> RectI {
    RectI::new(r.left.min(r.right), r.top.min(r.bottom), r.left.max(r.right), r.top.max(r.bottom))
}

impl Tool for SliceSelectTool {
    fn id(&self) -> ToolId {
        ToolId::SliceSelect
    }
    fn name(&self) -> &'static str {
        tr(s::SliceTools_SliceSelectTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::SliceTools_SliceSelectHint)
    }
    fn cursor(&self) -> ToolCursor {
        ToolCursor::Arrow
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if host.document().is_none() || !input.left_button {
            return;
        }
        let Some(zoom) = host.view().map(|v| v.zoom) else { return };
        let doc = host.document().unwrap();
        if let Some(i) = self.selected(doc) {
            let b = doc.slices[i].bounds;
            for (h, c) in corners(b).into_iter().enumerate() {
                if (Point::distance(c, input.doc) as f64 * zoom) < 8.0 {
                    self.handle = h as i32;
                    self.drag_start = input.doc;
                    self.start_bounds = b;
                    return;
                }
            }
        }
        let p = input.doc_pixel();
        let hit = doc.slices.iter().rposition(|s| p.x >= s.bounds.left && p.x < s.bounds.right && p.y >= s.bounds.top && p.y < s.bounds.bottom);
        self.select(doc, hit);
        host.refresh_options();
        host.invalidate_overlay();
        let Some(i) = hit else { return };
        let doc = host.document().unwrap();
        if input.click_count >= 2 {
            let initial = doc.slices[i].name.clone();
            self.prompt = Some(SlicePrompt::Rename);
            host.prompt_text(TextPrompt {
                tool: ToolId::SliceSelect,
                title: tr(s::SliceTools_SliceOptions).into(),
                label: tr(s::EditorCommands_NameColon).into(),
                initial,
                multiline: false,
            });
            return;
        }
        self.handle = 8;
        self.drag_start = input.doc;
        self.start_bounds = doc.slices[i].bounds;
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if self.handle < 0 {
            return;
        }
        let Some(i) = self.selected_in(host) else { return };
        let dx = (input.doc.x - self.drag_start.x).round_ties_even() as i32;
        let dy = (input.doc.y - self.drag_start.y).round_ties_even() as i32;
        let mut b = self.start_bounds;
        match self.handle {
            8 => b.offset(dx, dy),
            0 => {
                b.left += dx;
                b.top += dy;
            }
            1 => {
                b.right += dx;
                b.top += dy;
            }
            2 => {
                b.right += dx;
                b.bottom += dy;
            }
            3 => {
                b.left += dx;
                b.bottom += dy;
            }
            _ => {}
        }
        self.edit_selected(host, i, |s| s.bounds = standardized(b));
        host.invalidate_overlay();
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, _input: &ToolInput) {
        if self.handle >= 0
            && let Some(i) = self.selected_in(host)
            && host.document().unwrap().slices[i].bounds != self.start_bounds
        {
            push_history(host, tr(s::SliceTools_EditSlice));
        }
        self.handle = -1;
    }

    fn key_down(&mut self, host: &mut dyn EditorHost, key: Key, _modifiers: Modifiers) -> bool {
        if matches!(key, Key::Delete | Key::Back)
            && let Some(i) = self.selected_in(host)
        {
            host.document_mut().unwrap().slices.remove(i);
            self.selected = None;
            push_history(host, tr(s::SliceTools_DeleteSlice));
            host.refresh_options();
            host.invalidate_overlay();
            return true;
        }
        base_key_down(self, host, key)
    }

    fn draw_overlay(&self, host: &dyn EditorHost, overlay: &mut Overlay) {
        let Some(doc) = host.document() else { return };
        let Some(i) = self.selected(doc) else { return };
        let b = doc.slices[i].bounds;
        // Avalonia's `Brushes.Orange`.
        overlay.rect(b.to_rect(), OverlayPen::Solid { color: Color::rgb(255, 165, 0), width: 2.0 });
        for c in corners(b) {
            overlay.handle(c, false, 7.0);
        }
    }

    fn options(&self, host: &dyn EditorHost) -> Vec<ToolOption> {
        let Some(doc) = host.document() else { return vec![ToolOption::Label { text: tr(s::SliceTools_NoSliceSelected).into(), tooltip: None }] };
        let Some(i) = self.selected(doc) else { return vec![ToolOption::Label { text: tr(s::SliceTools_NoSliceSelected).into(), tooltip: None }] };
        let slice = &doc.slices[i];
        vec![
            ToolOption::Text { id: "name", label: Some(tr(s::EditorCommands_NameColon).into()), value: slice.name.clone(), width: 160.0 },
            ToolOption::Text { id: "url", label: Some("URL:".into()), value: slice.url.clone(), width: 160.0 },
            ToolOption::button("divide", tr(s::SliceTools_DivideEllipsis)),
        ]
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        let Some(i) = self.selected_in(host) else { return };
        match (id, value) {
            (id @ ("name" | "url"), OptionValue::Text(v)) => {
                self.edit_selected(host, i, |s| if id == "name" { s.name = v } else { s.url = v });
                if let Some(doc) = host.document_mut() {
                    doc.is_dirty = true;
                }
            }
            ("divide", _) => {
                self.prompt = Some(SlicePrompt::Divide);
                host.prompt_text(TextPrompt {
                    tool: ToolId::SliceSelect,
                    title: tr(s::SliceTools_DivideSlice).into(),
                    label: tr(s::SliceTools_RowsColumnsPrompt).into(),
                    initial: "2x2".into(),
                    multiline: false,
                });
            }
            _ => {}
        }
    }

    fn prompt_answered(&mut self, host: &mut dyn EditorHost, answer: Option<String>) {
        let (Some(prompt), Some(text)) = (self.prompt.take(), answer) else { return };
        match prompt {
            SlicePrompt::Rename => {
                let Some(i) = self.selected_in(host) else { return };
                self.edit_selected(host, i, |s| s.name = text);
                push_history(host, tr(s::SliceTools_EditSliceOptions));
            }
            SlicePrompt::Divide => self.divide(host, &text),
        }
    }

}

#[cfg(test)]
mod tests {
    use super::super::test_host::{TestHost, at};
    use super::super::{OptionValue, ToolId, ToolManager};
    use crate::geometry::RectI;
    use crate::items::SliceItem;

    fn divided(text: &str) -> Vec<RectI> {
        let mut host = TestHost::new(tiny_skia::Pixmap::new(8, 6).unwrap());
        host.doc.slices.push(SliceItem { bounds: RectI::new(1, 1, 5, 4), ..SliceItem::default() });
        let mut tools = ToolManager::new(&host);
        tools.select(&mut host, ToolId::SliceSelect);
        tools.pointer_down(&mut host, &at(2.0, 2.0));
        tools.pointer_up(&mut host, &at(2.0, 2.0));
        tools.set_option(&mut host, "divide", OptionValue::Click);
        tools.answer_prompt(&mut host, ToolId::SliceSelect, Some(text.into()));
        host.doc.slices.iter().map(|s| s.bounds).collect()
    }

    #[test]
    fn a_slice_divides_into_equal_parts() {
        assert_eq!(divided("1x2"), [RectI::new(1, 1, 3, 4), RectI::new(3, 1, 5, 4)]);
    }

    #[test]
    fn a_slice_divides_into_its_pixels_at_most() {
        let slices = divided("2000000000x2000000000");
        assert_eq!(slices.len(), 12);
        assert!(slices.iter().all(|b| (b.width(), b.height()) == (1, 1)));
    }
}
