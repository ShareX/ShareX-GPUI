//! The Horizontal and Vertical Type tools and their Type Mask variants (`Tools/TypeTools.cs`), and the document side of
//! the window's in-place text editing (`PhotoEditorWindow.TextEditing.cs`), which the window keeps as a
//! [`TextEditing`] while its text box is open.

use std::sync::{LazyLock, Mutex};

use sharex_l10n::photo_editor as s;
use sharex_l10n::{Key, tr};

use super::{EditorHost, OptionValue, Overlay, OverlayPen, Tool, ToolCursor, ToolId, ToolInput, ToolOption, drag_rect, push_history};
use crate::geometry::{Point, Rect, Size};
use crate::imaging::mask_ops;
use crate::layer::{Layer, LayerContent, LayerId};
use crate::imaging::mask_ops::SelectionMode;
use crate::text::{TextAlignment, TextAntiAlias, TextContent};
use crate::vector::FillType;

/// The character settings every type tool shares (C#'s static `TypeTool.Settings`): a new type layer starts from
/// them, and each option sets them as well as the active text layer.
static SETTINGS: LazyLock<Mutex<TextContent>> = LazyLock::new(|| Mutex::new(TextContent::default()));

/// The type tools' shared character settings.
pub fn type_settings() -> TextContent {
    SETTINGS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn set_type_settings(settings: TextContent) {
    *SETTINGS.lock().unwrap_or_else(|e| e.into_inner()) = settings;
}

/// The font style combo's items: their text and (bold, italic).
const STYLES: [(Key, bool, bool); 4] =
    [(s::TypeTools_Regular, false, false), (s::PropertiesPanel_Bold, true, false), (s::PropertiesPanel_Italic, false, true), (s::TypeTools_BoldItalic, true, true)];

fn anti_alias_key(a: TextAntiAlias) -> Key {
    match a {
        TextAntiAlias::None => s::Enum_TextAntiAlias_None,
        TextAntiAlias::Sharp => s::Enum_TextAntiAlias_Sharp,
        TextAntiAlias::Crisp => s::Enum_TextAntiAlias_Crisp,
        TextAntiAlias::Strong => s::Enum_TextAntiAlias_Strong,
        TextAntiAlias::Smooth => s::Enum_TextAntiAlias_Smooth,
    }
}

/// The Horizontal Type, Vertical Type, Horizontal Type Mask and Vertical Type Mask tools (`TypeTool`).
///
/// A click or a drag makes a type layer and asks the window to edit it ([`EditorHost::begin_text_editing`]); a click on
/// a text layer (not with a mask tool) edits that one. A mask tool's layer becomes the selection when the editing
/// ends ([`finish_mask_editing`]).
pub struct TypeTool {
    vertical: bool,
    mask: bool,
    start: Point,
    current: Point,
    dragging: bool,
}

impl TypeTool {
    pub fn new(vertical: bool, mask: bool) -> Self {
        Self { vertical, mask, start: Point::default(), current: Point::default(), dragging: false }
    }

    pub fn is_mask(&self) -> bool {
        self.mask
    }

    /// `Change`: applies a change to the shared settings and to the active text layer, with a history entry unless
    /// the layer is being edited.
    fn change(host: &mut dyn EditorHost, apply: impl Fn(&mut TextContent), history: Key) {
        apply(&mut SETTINGS.lock().unwrap_or_else(|e| e.into_inner()));
        let editing = host.is_text_editing();
        let Some(layer) = host.document_mut().and_then(|d| d.active_mut()) else { return };
        let LayerContent::Text(text) = &mut layer.content else { return };
        apply(text);
        if !editing {
            push_history(host, tr(history));
        }
        host.invalidate_canvas(None);
    }
}

/// Whether a tool is one of the Type Mask tools, whose editing ends in [`finish_mask_editing`] (`TypeTool { IsMask:
/// true }`).
pub fn is_type_mask_tool(id: ToolId) -> bool {
    matches!(id, ToolId::HorizontalTypeMask | ToolId::VerticalTypeMask)
}

/// A Type Mask tool's end of editing (`FinishMaskEditing`) for a text layer of the document: the text, when committed
/// and not blank, becomes the selection, replacing it; the layer goes either way. False without a document, or when
/// `layer` is not one of its text layers.
pub fn finish_mask_editing(host: &mut dyn EditorHost, layer: LayerId, commit: bool) -> bool {
    let Some(doc) = host.document_mut() else { return false };
    let Some(LayerContent::Text(text)) = doc.find_layer(layer).map(|l| &l.content) else { return false };
    let text = text.clone();
    finish_mask(host, layer, None, &text, commit);
    true
}

/// [`finish_mask_editing`] with the text it reads, for a layer in the document (`left` is `None`) or one that left it.
fn finish_mask(host: &mut dyn EditorHost, layer: LayerId, left: Option<Departure>, text: &TextContent, commit: bool) {
    let doc = host.document_mut().unwrap();
    if commit && !text.text.trim().is_empty() {
        let path = text.text_path();
        let mask = mask_ops::from_path(path.as_ref(), FillType::Winding, doc.width(), doc.height(), text.anti_alias != TextAntiAlias::None);
        remove_edited(doc, layer, left);
        doc.set_selection(mask_ops::combine(doc.selection(), &mask, SelectionMode::Replace));
        push_history(host, tr(s::TypeTools_TypeMask));
    } else {
        remove_edited(doc, layer, left);
    }
    host.invalidate_canvas(None);
}

/// How the edited layer left the document while its text box was open; C#'s layer object then still exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Departure {
    /// Taken out itself ([`crate::document::PhotoDocument::remove_layer`], as Delete Layer does): C#'s object has no
    /// parent any more.
    Removed,
    /// Removed with a group above it: C#'s object is still in that group, which is no longer the document's.
    WithGroup,
    /// An undo, redo or history jump swapped in new layer objects: C#'s object is still in the old tree.
    Replaced,
}

/// `RemoveLayer` on the edited layer. While it is the document's (`left` is `None`), it goes. Once it has left, C#'s
/// object goes from the parent it still has: a layer removed on its own has none, so nothing happens; otherwise the
/// document's tree stays as it is and only the id, which the history's copies share, leaves the selected layers.
fn remove_edited(doc: &mut crate::document::PhotoDocument, layer: LayerId, left: Option<Departure>) {
    match left {
        None => {
            doc.remove_layer(layer);
        }
        Some(Departure::Removed) => {}
        Some(Departure::WithGroup | Departure::Replaced) => {
            doc.selected_layer_ids.remove(&layer);
            doc.notify_structure_changed();
        }
    }
}

impl Tool for TypeTool {
    fn id(&self) -> ToolId {
        match (self.vertical, self.mask) {
            (false, false) => ToolId::HorizontalType,
            (true, false) => ToolId::VerticalType,
            (false, true) => ToolId::HorizontalTypeMask,
            (true, true) => ToolId::VerticalTypeMask,
        }
    }
    fn name(&self) -> &'static str {
        tr(match (self.vertical, self.mask) {
            (false, false) => s::TypeTools_HorizontalTypeTool,
            (true, false) => s::TypeTools_VerticalTypeTool,
            (false, true) => s::TypeTools_HorizontalTypeMaskTool,
            (true, true) => s::TypeTools_VerticalTypeMaskTool,
        })
    }
    fn hint(&self) -> &'static str {
        tr(if self.mask { s::TypeTools_MaskHint } else { s::TypeTools_Hint })
    }
    fn cursor(&self) -> ToolCursor {
        ToolCursor::Text
    }
    fn has_pending_operation(&self, host: &dyn EditorHost) -> bool {
        host.is_text_editing()
    }

    /// Switching to another tool commits the text being edited.
    fn commit(&mut self, host: &mut dyn EditorHost) {
        host.end_text_editing(true);
    }
    fn cancel(&mut self, host: &mut dyn EditorHost) {
        host.end_text_editing(false);
    }

    fn pointer_down(&mut self, host: &mut dyn EditorHost, input: &ToolInput) {
        if host.document().is_none() || !input.left_button {
            return;
        }
        if host.is_text_editing() {
            host.end_text_editing(true);
            return;
        }
        if !self.mask {
            let doc = host.document().unwrap();
            let hit = doc
                .all_layers()
                .into_iter()
                .rev()
                .find(|l| matches!(&l.content, LayerContent::Text(t) if doc.is_effectively_visible(l.id()) && t.content_bounds().contains(input.doc)))
                .map(|l| l.id());
            if let Some(hit) = hit {
                host.document_mut().unwrap().select_only(hit);
                host.refresh_panels();
                host.begin_text_editing(hit, false);
                return;
            }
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
        if !self.dragging || host.document().is_none() {
            return;
        }
        self.dragging = false;
        let b = drag_rect(self.start, self.current, false, false);
        let mut text = TextContent { text: String::new(), color: host.foreground(), vertical: self.vertical, transform: crate::geometry::Matrix::IDENTITY, ..type_settings() };
        if b.width() > 8.0 && b.height() > 8.0 {
            text.position = Point::new(b.left, b.top);
            text.box_size = Size::new(b.width(), b.height());
        } else {
            // A click places the baseline at the pointer.
            text.position = Point::new(self.start.x, self.start.y + text.font().metrics().ascent);
            text.box_size = Size::default();
        }
        let name = tr(if self.mask { s::TypeTools_TypeMask } else { s::LayerNames_NewTypeLayer });
        let layer = Layer::text(name, text);
        let id = layer.id();
        host.document_mut().unwrap().add_layer(layer, None);
        host.invalidate_overlay();
        host.begin_text_editing(id, true);
    }

    fn draw_overlay(&self, host: &dyn EditorHost, overlay: &mut Overlay) {
        if self.dragging && Point::distance(self.start, self.current) > 4.0 {
            overlay.rect(drag_rect(self.start, self.current, false, false), OverlayPen::Light);
        }
        if host.is_text_editing()
            && let Some(LayerContent::Text(text)) = host.document().and_then(|d| d.active()).map(|l| &l.content)
            && text.is_paragraph()
        {
            overlay.rect(Rect::from_xywh(text.position.x, text.position.y, text.box_size.width, text.box_size.height), OverlayPen::Accent);
        }
    }

    fn options(&self, host: &dyn EditorHost) -> Vec<ToolOption> {
        let current = match host.document().and_then(|d| d.active()).map(|l| &l.content) {
            Some(LayerContent::Text(t)) => t.clone(),
            _ => type_settings(),
        };
        let icon = |id, icon, tip: Key, active| ToolOption::IconButton { id, icon, tooltip: tr(tip).into(), active };
        let families = host.font_families();
        let mut options = vec![
            icon("orientation", "photo-editor/text-orientation", s::TypeTools_ToggleOrientationTip, false),
            ToolOption::Combo {
                id: "font",
                label: None,
                items: families.to_vec(),
                selected: families.iter().position(|f| *f == current.font_family).unwrap_or(0),
                width: 170.0,
                tooltip: None,
            },
            ToolOption::Combo {
                id: "style",
                label: None,
                items: STYLES.iter().map(|(k, ..)| tr(*k).to_string()).collect(),
                selected: STYLES.iter().position(|&(_, b, i)| b == current.bold && i == current.italic).unwrap_or(0),
                width: 100.0,
                tooltip: None,
            },
            ToolOption::number("size", tr(s::PropertiesPanel_SizeColon).into(), 1.0, 1296.0, current.font_size as f64, "0.#", Some("px".into())).with_width(64.0),
            ToolOption::Combo {
                id: "aa",
                label: Some("aa".into()),
                items: TextAntiAlias::ALL.iter().map(|&a| tr(anti_alias_key(a)).to_string()).collect(),
                selected: TextAntiAlias::ALL.iter().position(|&a| a == current.anti_alias).unwrap_or(0),
                width: 92.0,
                tooltip: None,
            },
            ToolOption::Separator,
            icon("alignleft", "photo-editor/text-align-left", s::TypeTools_LeftAlignTip, current.alignment == TextAlignment::Left),
            icon("aligncenter", "photo-editor/text-align-center", s::TypeTools_CenterTip, current.alignment == TextAlignment::Center),
            icon("alignright", "photo-editor/text-align-right", s::TypeTools_RightAlignTip, current.alignment == TextAlignment::Right),
        ];
        if !self.mask {
            options.push(ToolOption::ColorButton { id: "color", tooltip: tr(s::TypeTools_TextColorTip).into(), value: current.color, allow_none: false, none: false });
        }
        options.extend([
            ToolOption::Separator,
            ToolOption::number("tracking", tr(s::PropertiesPanel_TrackingColon).into(), -1000.0, 10000.0, current.tracking as f64, "0", None).with_increment(10.0).with_width(60.0),
            ToolOption::number("leading", tr(s::PropertiesPanel_LeadingColon).into(), 0.5, 5.0, current.leading as f64, "0.00", None).with_increment(0.05).with_width(56.0),
            icon("fauxbold", "photo-editor/faux-bold", s::TypeTools_FauxBold, current.faux_bold),
            icon("fauxitalic", "photo-editor/faux-italic", s::TypeTools_FauxItalic, current.faux_italic),
            icon("underline", "photo-editor/underline", s::PropertiesPanel_Underline, current.underline),
            icon("strikethrough", "photo-editor/strikethrough", s::TypeTools_Strikethrough, current.strikethrough),
            icon("allcaps", "photo-editor/all-caps", s::TypeTools_AllCaps, current.all_caps),
        ]);
        if host.is_text_editing() {
            options.push(ToolOption::Separator);
            options.push(ToolOption::Button { id: "cancel", text: tr(s::DialogBuilder_Cancel).into(), tooltip: Some(tr(s::TypeTools_CancelTip).into()) });
            options.push(ToolOption::Button { id: "commit", text: tr(s::Tools_Commit).into(), tooltip: Some(tr(s::TypeTools_CommitTip).into()) });
        }
        options
    }

    fn set_option(&mut self, host: &mut dyn EditorHost, id: &str, value: OptionValue) {
        let align = |a: TextAlignment| move |t: &mut TextContent| t.alignment = a;
        match (id, value) {
            ("orientation", _) => Self::change(host, |t| t.vertical = !t.vertical, s::EditorCommands_ChangeTextOrientation),
            ("font", OptionValue::Index(i)) => {
                let Some(family) = host.font_families().get(i).cloned() else { return };
                Self::change(host, |t| t.font_family = family.clone(), s::PropertiesPanel_SetFont);
            }
            ("style", OptionValue::Index(i)) => {
                let Some(&(_, bold, italic)) = STYLES.get(i) else { return };
                Self::change(
                    host,
                    |t| {
                        t.bold = bold;
                        t.italic = italic;
                    },
                    s::TypeTools_SetFontStyle,
                );
            }
            ("size", OptionValue::Number(v)) => Self::change(host, |t| t.font_size = v as f32, s::EditorCommands_SetFontSize),
            ("aa", OptionValue::Index(i)) => {
                let Some(&a) = TextAntiAlias::ALL.get(i) else { return };
                Self::change(host, |t| t.anti_alias = a, s::TypeTools_SetAntiAlias);
            }
            ("alignleft", _) => Self::change(host, align(TextAlignment::Left), s::PropertiesPanel_AlignText),
            ("aligncenter", _) => Self::change(host, align(TextAlignment::Center), s::PropertiesPanel_AlignText),
            ("alignright", _) => Self::change(host, align(TextAlignment::Right), s::PropertiesPanel_AlignText),
            ("color", OptionValue::Color(Some(c))) => {
                host.set_foreground(c);
                Self::change(host, |t| t.color = c, s::PropertiesPanel_SetTextColor);
            }
            ("tracking", OptionValue::Number(v)) => Self::change(host, |t| t.tracking = v as f32, s::PropertiesPanel_SetTracking),
            ("leading", OptionValue::Number(v)) => Self::change(host, |t| t.leading = v as f32, s::PropertiesPanel_SetLeading),
            ("fauxbold", _) => Self::change(host, |t| t.faux_bold = !t.faux_bold, s::TypeTools_FauxBold),
            ("fauxitalic", _) => Self::change(host, |t| t.faux_italic = !t.faux_italic, s::TypeTools_FauxItalic),
            ("underline", _) => Self::change(host, |t| t.underline = !t.underline, s::PropertiesPanel_Underline),
            ("strikethrough", _) => Self::change(host, |t| t.strikethrough = !t.strikethrough, s::TypeTools_Strikethrough),
            ("allcaps", _) => Self::change(host, |t| t.all_caps = !t.all_caps, s::TypeTools_AllCaps),
            ("cancel", _) => host.end_text_editing(false),
            ("commit", _) => host.end_text_editing(true),
            _ => {}
        }
    }

}

/// The document side of editing a text layer in place (`BeginTextEditing`, the text box's `TextChanged` and
/// `EndTextEditing`). The window makes one in [`EditorHost::begin_text_editing`] and stores it, then calls
/// [`Self::announce`]; it sends the box's text through [`Self::set_text`] and ends it in
/// [`EditorHost::end_text_editing`], taking it out first. The text box itself is the window's.
///
/// C# holds the layer object. After an undo or redo, which swap in new layer objects, or after Delete Layer, which
/// leaves the box open, its edits go to a layer that is no longer in the document. This holds the layer's id with the
/// document's layer generation, and does the same: it then keeps the text to itself and ends as C# does with a
/// detached layer. The window calls [`Self::sync`] from [`EditorHost::invalidate_canvas`], before that returns (not at
/// the next paint), while the box is open: every change to the document invalidates the canvas, so the editing sees
/// the layer's options as they were changed, and how the layer left the document, before anything else happens.
#[derive(Clone, Debug)]
pub struct TextEditing {
    layer: LayerId,
    is_new: bool,
    /// The layer's text properties when the editing began (`_editingOriginal`).
    original: TextContent,
    was_visible: bool,
    document: u64,
    generation: u64,
    /// The layer as last seen in the document, with the box's text: what C#'s object holds once the layer is gone.
    live: TextContent,
    /// How the layer left the document, once it has.
    left: Option<Departure>,
}

impl TextEditing {
    /// `BeginTextEditing`'s document side: an inline editor (horizontal text without a transform) hides the layer
    /// while the box shows its text. `None` when `layer` is not a text layer of the document. The window ends any
    /// editing first, as C# does.
    pub fn begin(host: &mut dyn EditorHost, layer: LayerId, is_new: bool) -> Option<TextEditing> {
        let doc = host.document_mut()?;
        let (document, generation) = (doc.id(), doc.layers_generation());
        let l = doc.find_layer_mut(layer)?;
        let LayerContent::Text(text) = &l.content else { return None };
        let editing = TextEditing { layer, is_new, original: text.clone(), was_visible: l.visible, document, generation, live: text.clone(), left: None };
        if Self::is_inline(text) {
            l.visible = false;
        }
        doc.watch_removal(Some(layer));
        Some(editing)
    }

    /// The rest of `BeginTextEditing`, once the window holds the editing (so `is_text_editing` is true and the
    /// options bar shows Cancel and Commit): the options bar and the canvas redraw, and the status bar shows the hint.
    pub fn announce(host: &mut dyn EditorHost) {
        host.refresh_options();
        host.invalidate_canvas(None);
        host.set_status(Some(tr(s::TextEditing_Hint).into()));
    }

    /// Whether the text is edited over the canvas in its own font (horizontal text without a transform); otherwise
    /// the window shows the box below the text.
    pub fn is_inline(text: &TextContent) -> bool {
        !text.vertical && text.transform.is_identity()
    }

    pub fn layer(&self) -> LayerId {
        self.layer
    }

    /// The layer's text properties as last seen, with the box's text: still there once the layer has left the
    /// document, as C#'s object is.
    pub fn live(&self) -> &TextContent {
        &self.live
    }

    pub fn is_new(&self) -> bool {
        self.is_new
    }

    /// The layer's text properties, or `None` once it has left the document.
    fn attached<'a>(&self, host: &'a mut dyn EditorHost) -> Option<&'a mut TextContent> {
        let doc = host.document_mut()?;
        if self.left.is_some() || doc.id() != self.document || doc.layers_generation() != self.generation {
            return None;
        }
        match &mut doc.find_layer_mut(self.layer)?.content {
            LayerContent::Text(t) => Some(t),
            _ => None,
        }
    }

    /// The text box's `TextChanged`: the layer takes the box's text (`\n` between lines), and the canvas redraws.
    pub fn set_text(&mut self, host: &mut dyn EditorHost, text: &str) {
        self.live.text = text.to_string();
        if let Some(t) = self.attached(host) {
            t.text = text.to_string();
        }
        self.sync(host);
        host.invalidate_canvas(None);
    }

    /// Takes in the layer's properties while it is the document's, and how it left once it has. The window calls this
    /// from [`EditorHost::invalidate_canvas`] while the box is open.
    pub fn sync(&mut self, host: &mut dyn EditorHost) {
        if let Some(t) = self.attached(host) {
            self.live = t.clone();
            return;
        }
        if self.left.is_some() {
            return;
        }
        let Some(doc) = host.document() else { return };
        self.left = Some(if doc.id() != self.document {
            Departure::Replaced
        } else if doc.removed_in(self.layer) == Some(self.generation) {
            // Delete Layer took it out itself (before or after a group above it, as C#'s loop does).
            Departure::Removed
        } else if doc.layers_generation() != self.generation {
            Departure::Replaced
        } else {
            // Gone in the same tree without being removed itself: a group above it was.
            Departure::WithGroup
        });
    }

    /// `EndTextEditing`'s document side, with the tool active then (`Tools.Active`): a Type Mask tool turns the text
    /// into the selection; otherwise a cancel puts the layer back as it was (a new one goes), and a commit names a
    /// new layer after its first line and adds a history entry (a blank new layer goes).
    pub fn end(mut self, host: &mut dyn EditorHost, active_tool: ToolId, commit: bool) {
        self.sync(host);
        let attached = self.attached(host).is_some();
        let left = self.left;
        if attached && let Some(layer) = host.document_mut().and_then(|d| d.find_layer_mut(self.layer)) {
            layer.visible = self.was_visible;
        }
        if host.document().is_some() {
            if is_type_mask_tool(active_tool) {
                // A layer no longer in the document still gives its text, as C#'s object does.
                let text = if attached {
                    self.attached(host).map(|t| t.clone())
                } else {
                    Some(self.live.clone())
                };
                if let Some(text) = text {
                    finish_mask(host, self.layer, left, &text, commit);
                }
            } else if !commit {
                if self.is_new {
                    remove_edited(host.document_mut().unwrap(), self.layer, left);
                } else if let Some(t) = self.attached(host) {
                    *t = self.original.clone();
                }
            } else if self.current_text(host).trim().is_empty() {
                if self.is_new {
                    remove_edited(host.document_mut().unwrap(), self.layer, left);
                } else {
                    push_entry(host, s::PropertiesPanel_EditTypeLayer);
                }
            } else {
                let first = self.current_text(host).split('\n').next().unwrap_or("").trim().to_string();
                let new_type_layer = tr(s::LayerNames_NewTypeLayer);
                if attached
                    && let Some(layer) = host.document_mut().and_then(|d| d.find_layer_mut(self.layer))
                    && (self.is_new || layer.name == new_type_layer)
                {
                    layer.name = if first.is_empty() { tr(s::LayerNames_Text).to_string() } else { utf16_prefix(&first, 32) };
                }
                push_entry(host, if self.is_new { s::TextEditing_TypeTool } else { s::PropertiesPanel_EditTypeLayer });
            }
        }
        if let Some(doc) = host.document_mut()
            && doc.id() == self.document
        {
            doc.watch_removal(None);
        }
        host.invalidate_canvas(None);
        host.refresh_panels();
        host.refresh_options();
        host.set_status(None);
    }

    /// The layer's text, or the box's for a layer no longer in the document.
    fn current_text(&self, host: &mut dyn EditorHost) -> String {
        self.attached(host).map_or_else(|| self.live.text.clone(), |t| t.text.clone())
    }
}

/// A history entry as the window adds one (`doc.History.Push`): the panels refresh once, at the end of the editing.
fn push_entry(host: &mut dyn EditorHost, name: Key) {
    if let Some(doc) = host.document_mut() {
        doc.commit(tr(name));
    }
}

/// The first `units` UTF-16 code units of a string (C#'s `first[..Math.Min(first.Length, 32)]`). A surrogate pair the
/// cut splits leaves C# its first half, which becomes U+FFFD when the name is written as UTF-8; so it does here.
fn utf16_prefix(s: &str, units: usize) -> String {
    let utf16: Vec<u16> = s.encode_utf16().take(units).collect();
    String::from_utf16_lossy(&utf16)
}

#[cfg(test)]
mod tests {
    use super::utf16_prefix;

    #[test]
    fn names_are_cut_at_32_utf16_units() {
        assert_eq!(utf16_prefix("short", 32), "short");
        assert_eq!(utf16_prefix(&"a".repeat(40), 32), "a".repeat(32));
        // 31 units, then a two-unit character that would end past 32.
        let s = format!("{}😀b", "a".repeat(31));
        assert_eq!(utf16_prefix(&s, 32), format!("{}\u{FFFD}", "a".repeat(31)));
        let s = format!("{}😀b", "a".repeat(30));
        assert_eq!(utf16_prefix(&s, 32), format!("{}😀", "a".repeat(30)));
    }
}
