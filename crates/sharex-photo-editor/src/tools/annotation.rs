//! The Note and Count tools (`Tools/AnnotationTools.cs`).


use sharex_l10n::photo_editor as s;
use sharex_l10n::tr;

use super::sampling::hit_point;
use super::{EditorHost, OptionValue, TextPrompt, Tool, ToolCursor, ToolId, ToolInput, ToolOption, format1, push_history};
use crate::color::Color;
use crate::geometry::Point;
use crate::imaging::color_math;
use crate::items::{CountGroup, CountItem, NoteItem};

/// What a note prompt is for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum NotePrompt {
    /// A new note at this point.
    Add(Point),
    /// The text of the note at this index.
    Edit(usize),
}

/// The Note tool (`NoteTool`): click to add a note (its text asked for), drag one to move it, click one to edit it,
/// Alt-click to delete it.
pub struct NoteTool {
    dragging: Option<usize>,
    drag_offset: Point,
    moved: bool,
    prompt: Option<NotePrompt>,
    pub author: String,
    pub color: Color,
}

impl NoteTool {
    /// `author` is the user's name (`Environment.UserName`).
    pub fn new(author: String) -> Self {
        Self { dragging: None, drag_offset: Point::default(), moved: false, prompt: None, author, color: Color::rgb(0xFF, 0xD7, 0x40) }
    }

    /// The last note whose 18 screen unit square holds `p` (`Hit`).
    fn hit(host: &dyn EditorHost, p: Point) -> Option<usize> {
        let doc = host.document()?;
        let size = 18.0 / host.view().map_or(1.0, |v| v.zoom) as f32;
        doc.notes.iter().rposition(|n| {
            let d = Point::new(p.x - n.position.x, p.y - n.position.y);
            d.x >= 0.0 && d.y >= 0.0 && d.x <= size && d.y <= size
        })
    }

    fn ask(&mut self, host: &mut dyn EditorHost, prompt: NotePrompt, author: &str, initial: String) {
        self.prompt = Some(prompt);
        host.prompt_text(TextPrompt {
            tool: ToolId::Note,
            title: tr(s::AnnotationTools_Note).into(),
            label: format1(tr(s::AnnotationTools_AuthorLabel), author),
            initial,
            multiline: true,
        });
    }
}

impl Tool for NoteTool {
    fn id(&self) -> ToolId {
        ToolId::Note
    }
    fn name(&self) -> &'static str {
        tr(s::AnnotationTools_NoteTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::AnnotationTools_NoteHint)
    }
    fn cursor(&self) -> ToolCursor {
        ToolCursor::Arrow
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if host.document().is_none() || !input.left_button {
            return;
        }
        match Self::hit(host, input.doc) {
            Some(i) if input.alt() => {
                host.document_mut().unwrap().notes.remove(i);
                push_history(host, tr(s::AnnotationTools_DeleteNote));
                host.invalidate_overlay();
            }
            Some(i) => {
                let position = host.document().unwrap().notes[i].position;
                self.dragging = Some(i);
                self.drag_offset = Point::new(input.doc.x - position.x, input.doc.y - position.y);
                self.moved = false;
            }
            None => {
                let author = self.author.clone();
                self.ask(host, NotePrompt::Add(input.doc), &author, String::new());
            }
        }
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        let Some(i) = self.dragging else { return };
        let offset = self.drag_offset;
        let Some(note) = host.document_mut().and_then(|d| d.notes.get_mut(i)) else { return };
        note.position = Point::new(input.doc.x - offset.x, input.doc.y - offset.y);
        self.moved = true;
        host.invalidate_overlay();
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, _input: &ToolInput) {
        let Some(i) = self.dragging.take() else { return };
        if self.moved {
            push_history(host, tr(s::AnnotationTools_MoveNote));
            return;
        }
        let Some(note) = host.document().and_then(|d| d.notes.get(i)) else { return };
        let (author, text) = (note.author.clone(), note.text.clone());
        self.ask(host, NotePrompt::Edit(i), &author, text);
    }

    fn prompt_answered(&mut self, host: &mut dyn EditorHost, answer: Option<String>) {
        let (Some(prompt), Some(text)) = (self.prompt.take(), answer) else { return };
        let Some(doc) = host.document_mut() else { return };
        match prompt {
            NotePrompt::Add(position) => {
                doc.notes.push(NoteItem { position, text, author: self.author.clone(), color: self.color });
                push_history(host, tr(s::AnnotationTools_Note));
            }
            NotePrompt::Edit(i) => {
                let Some(note) = doc.notes.get_mut(i) else { return };
                note.text = text;
                push_history(host, tr(s::AnnotationTools_EditNote));
            }
        }
        host.invalidate_overlay();
    }

    fn options(&self, _host: &dyn EditorHost) -> Vec<ToolOption> {
        vec![
            ToolOption::Text { id: "author", label: Some(tr(s::AnnotationTools_AuthorColon).into()), value: self.author.clone(), width: 140.0 },
            ToolOption::ColorButton { id: "color", tooltip: tr(s::AnnotationTools_NoteColorTip).into(), value: self.color, allow_none: false, none: false },
            ToolOption::button("clear", tr(s::AnnotationTools_ClearAll)),
        ]
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        match (id, value) {
            ("author", OptionValue::Text(v)) => self.author = v,
            ("color", OptionValue::Color(Some(c))) => self.color = c,
            ("clear", _) => {
                let Some(doc) = host.document_mut() else { return };
                if doc.notes.is_empty() {
                    return;
                }
                doc.notes.clear();
                push_history(host, tr(s::AnnotationTools_ClearNotes));
                host.invalidate_overlay();
            }
            _ => {}
        }
    }

}

/// The Count tool (`CountTool`): click to add a numbered marker to the active count group, drag one to move it,
/// Alt-click to delete it.
#[derive(Default)]
pub struct CountTool {
    dragging: Option<usize>,
    /// Whether the drag moved it.
    moved: bool,
}

impl Tool for CountTool {
    fn id(&self) -> ToolId {
        ToolId::Count
    }
    fn name(&self) -> &'static str {
        tr(s::AnnotationTools_CountTool)
    }
    fn hint(&self) -> &'static str {
        tr(s::AnnotationTools_CountHint)
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        let Some(doc) = host.document() else { return };
        if !input.left_button {
            return;
        }
        // `LastOrDefault`: the topmost marker.
        let points: Vec<Point> = doc.counts.iter().map(|c| c.position).collect();
        let hit = hit_point(host, points.iter().rev(), input.doc).map(|i| points.len() - 1 - i);
        if let Some(i) = hit {
            if input.alt() {
                host.document_mut().unwrap().counts.remove(i);
                push_history(host, tr(s::AnnotationTools_DeleteCount));
                host.refresh_options();
                host.invalidate_overlay();
            } else {
                self.dragging = Some(i);
                self.moved = false;
            }
            return;
        }
        let doc = host.document_mut().unwrap();
        let group = doc.active_count_group;
        doc.counts.push(CountItem { position: input.doc, group });
        push_history(host, tr(s::EditorCommands_Count));
        host.refresh_options();
        host.invalidate_overlay();
    }

    fn pointer_move(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        let Some(i) = self.dragging else { return };
        self.moved = true;
        let Some(count) = host.document_mut().and_then(|d| d.counts.get_mut(i)) else { return };
        count.position = input.doc;
        host.invalidate_overlay();
    }

    fn pointer_up(&mut self, host: &mut dyn EditorHost, _input: &ToolInput) {
        if self.dragging.take().is_none() || !self.moved {
            return;
        }
        push_history(host, tr(s::AnnotationTools_MoveCount));
    }

    fn options(&self, host: &dyn EditorHost) -> Vec<ToolOption> {
        let Some(doc) = host.document() else { return Vec::new() };
        // C# throws for a document without count groups; none is built here.
        let Some(group) = doc.count_groups.get(doc.active_count_group.min(doc.count_groups.len() as i32 - 1).max(0) as usize) else { return Vec::new() };
        let active = doc.active_count_group;
        vec![
            ToolOption::Label { text: format1(tr(s::AnnotationTools_CountLabel), doc.counts.iter().filter(|c| c.group == active).count()), tooltip: None },
            ToolOption::Combo {
                id: "group",
                label: Some(tr(s::AnnotationTools_GroupColon).into()),
                items: doc.count_groups.iter().map(|g| g.name.clone()).collect(),
                // `Combo` selects the first item when the value is not among them.
                selected: if active >= 0 && (active as usize) < doc.count_groups.len() { active as usize } else { 0 },
                width: 140.0,
                tooltip: None,
            },
            ToolOption::Button { id: "add", text: "+".into(), tooltip: Some(tr(s::AnnotationTools_NewCountGroupTip).into()) },
            ToolOption::ColorButton { id: "color", tooltip: tr(s::AnnotationTools_GroupColorTip).into(), value: group.color, allow_none: false, none: false },
            ToolOption::number("marker", tr(s::AnnotationTools_MarkerSizeColon).into(), 1.0, 10.0, group.marker_size as f64, "0", Some("px".into())),
            ToolOption::number("label", tr(s::AnnotationTools_LabelSizeColon).into(), 8.0, 72.0, group.label_size as f64, "0", Some("pt".into())),
            ToolOption::button("clear", tr(s::EditorCommands_Clear)),
        ]
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        let Some(doc) = host.document_mut() else { return };
        // The group the bar was built for (C# builds no bar without one).
        let group_index = doc.active_count_group.min(doc.count_groups.len() as i32 - 1).max(0) as usize;
        match (id, value) {
            ("group", OptionValue::Index(i)) => {
                doc.active_count_group = i as i32;
                host.refresh_options();
            }
            ("add", _) => {
                let n = doc.count_groups.len();
                let color = color_math::from_hsv((n * 67 % 360) as f32, 0.8, 0.95, 255);
                doc.count_groups.push(CountGroup { name: format1(tr(s::AnnotationTools_CountGroupNumber), n + 1), color, ..CountGroup::default() });
                doc.active_count_group = doc.count_groups.len() as i32 - 1;
                doc.is_dirty = true;
                host.refresh_options();
            }
            ("color", OptionValue::Color(Some(c))) => {
                if let Some(g) = doc.count_groups.get_mut(group_index) {
                    g.color = c;
                    doc.is_dirty = true;
                }
                host.invalidate_overlay();
            }
            ("marker", OptionValue::Number(v)) => {
                if let Some(g) = doc.count_groups.get_mut(group_index) {
                    g.marker_size = v as f32;
                    doc.is_dirty = true;
                }
                host.invalidate_overlay();
            }
            ("label", OptionValue::Number(v)) => {
                if let Some(g) = doc.count_groups.get_mut(group_index) {
                    g.label_size = v as f32;
                    doc.is_dirty = true;
                }
                host.invalidate_overlay();
            }
            ("clear", _) => {
                let active = doc.active_count_group;
                doc.counts.retain(|c| c.group != active);
                push_history(host, tr(s::AnnotationTools_ClearCount));
                host.refresh_options();
                host.invalidate_overlay();
            }
            _ => {}
        }
    }

}
