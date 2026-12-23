//! Editing a type layer's text on the canvas (`PhotoEditorWindow.TextEditing.cs`): the core's [`TextEditing`] keeps
//! the document side; the window shows the text box over the canvas, inline in the layer's own font for horizontal
//! text without a transform, else a dark box below the text, and ends the editing on Escape (cancel), Ctrl+Enter
//! (commit), a command, another document or a history change.

use sharex_ui::fonts::TextFont as _;
use gpui::component::input::{InputEvent, Textarea, TextareaState};
use gpui::prelude::*;
use gpui::{AnyElement, Bounds, Context, Entity, Subscription, Window, div, px};
use sharex_photo_editor::document::PhotoDocument;
use sharex_photo_editor::layer::{LayerContent, LayerId};
use sharex_photo_editor::text::{TextAlignment, TextContent};
use sharex_photo_editor::tools::TextEditing;
use sharex_ui::hsla;
use std::collections::HashSet;

use crate::window::PhotoEditorWindow;

/// The editing the window holds while a text box is open (`_editingText`, `_textEditor`).
pub(crate) struct TextEditor {
    pub(crate) core: TextEditing,
    pub(crate) input: Option<Entity<TextareaState>>,
    /// For a new layer, what the panels showed before the click that made it ([`PanelFreeze`]).
    pub(crate) panels: Option<PanelFreeze>,
    /// Where the box was placed last ([`placed_at`]).
    placed: std::cell::Cell<Option<Placed>>,
    _subscription: Option<Subscription>,
}

impl TextEditor {
    pub(crate) fn new(core: TextEditing) -> Self {
        TextEditor { core, input: None, panels: None, placed: Default::default(), _subscription: None }
    }
}

/// The view a box was placed in: the zoom, and where the document's origin is on the screen.
pub(crate) type ViewKey = (f64, f64, f64);

/// Where the box was placed (`Canvas.SetLeft`, `Canvas.SetTop`), in canvas pixels, and the view it was placed in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Placed {
    view: ViewKey,
    inline: bool,
    left: f32,
    top: f32,
}

/// Where the box goes in `view`, for a box that would be placed at `now`'s top left there and was placed as `last`.
/// The reference places it in `PositionTextEditor` only, which runs when the editing begins and on `InvalidateOverlay`
/// (a pan, a zoom, a tool's overlay), not when the text changes (`TextChanged` calls `InvalidateCanvas`). So the box
/// stays where it was placed until the view changes: centred or right-aligned text grows the box to the right of the
/// click instead of moving it (#1336), as the block's left is the click while the text is still empty. A box that
/// changes between inline and below the text is placed again.
pub(crate) fn placed_at(last: Option<Placed>, view: ViewKey, now: &BoxPlacement) -> Placed {
    match last {
        Some(last) if last.view == view && last.inline == now.inline => last,
        _ => Placed { view, inline: now.inline, left: now.left, top: now.top },
    }
}

/// Which layers the panels mark: the active one, the selected ones and whether the mask is being edited.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LayerFocus {
    pub(crate) active: Option<LayerId>,
    selected: HashSet<LayerId>,
    pub(crate) editing_mask: bool,
}

impl LayerFocus {
    pub(crate) fn of(doc: &PhotoDocument) -> Self {
        LayerFocus { active: doc.active_layer, selected: doc.selected_layer_ids.clone(), editing_mask: doc.editing_mask }
    }

    /// Puts this focus in `doc`, and gives back the one `doc` had.
    pub(crate) fn swap_into(self, doc: &mut PhotoDocument) -> LayerFocus {
        let had = LayerFocus::of(doc);
        doc.active_layer = self.active;
        doc.selected_layer_ids = self.selected;
        doc.editing_mask = self.editing_mask;
        had
    }
}

/// The panels while a new type layer's text is edited. C# adds the layer and makes it the active one when the editing
/// begins, but refreshes the panels only when it ends (`EndTextEditing` calls `RefreshPanels`; `BeginTextEditing`, the
/// box's `TextChanged` and the type options don't), so until then they show the document as it was before the click:
/// no row for the new layer in the Layers panel, and the layer that was active before it marked and shown in the
/// panels (measured on the C# Photo editor: only Background until a commit; after Escape the layer is gone anyway).
/// Our panels are drawn from the document each frame, so they leave the layer's row out until C# would rebuild them:
/// a change recorded in the history (`Commit` and `AfterHistoryChange` end in `RefreshPanels`), a change to the layers,
/// a panel's own `RefreshPanels` ([`PanelFreeze::refreshed`]: a mask thumbnail, a channel or a path clicked, a colour
/// added to the swatches), a group's expander (the panel's `Refresh`) or a change to the dock's groups
/// (`PanelDock.Rebuild` refreshes every panel shown) shows them as they are from then on. A click in a row doesn't
/// (`SelectLayer` keeps the rows, and refreshes the tabs), nor does a snapshot or the history brush's source.
///
/// Only the Layers panel and the tab show the focus as it was (Background marked, its blend, opacity and locks in the
/// header), until the focus changes: their controls act as C#'s do (the header's boxes on the active layer, its lock
/// buttons on the layer they were drawn for, a row on its layer). The tab is C#'s `RefreshTabs`, which runs with
/// `RefreshPanels`, a row clicked, a dock change with the Properties panel selected ([`dock_rebuilds_tabs`]) and when
/// the zoom or the documents open change. The other panels show the document as it is, since their controls act on the
/// active layer where C#'s act on the layer they were made for (D136).
#[derive(Clone, Debug)]
pub(crate) struct PanelFreeze {
    document: u64,
    layer: LayerId,
    before: LayerFocus,
    after: LayerFocus,
    layers: Vec<(LayerId, usize)>,
    history: HistoryMark,
    view: ViewMark,
    /// The dock's groups as last seen: each change of them is a `PanelDock.Rebuild`.
    dock: std::cell::RefCell<Vec<DockGroupMark>>,
    /// `RefreshPanels` would have run, or the layers or the history changed: the Layers panel and the tab show the
    /// document as it is from then on.
    refreshed: std::cell::Cell<bool>,
    /// The Layers panel alone was rebuilt (a group's expander, the dock).
    panel_refreshed: std::cell::Cell<bool>,
    /// The tabs alone were rebuilt (the zoom, the documents open, a row clicked).
    tab_refreshed: std::cell::Cell<bool>,
}

/// Whether panel `id` shows the layers as before a new type layer while its text is edited ([`PanelFreeze`]): only the
/// Layers panel, whose controls act on what it shows as C#'s do.
pub(crate) fn panel_freezes(id: &str) -> bool {
    id == "layers"
}

/// What C# rebuilds besides the panels a change in the history or the layers rebuilds ([`PanelFreeze::refreshed`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Refresh {
    /// `RefreshPanels`: every panel shown and the tabs.
    All,
    /// The Layers panel's own `Refresh`.
    LayersPanel,
    /// `RefreshTabs` (with the other panels: `RefreshPanelsExcept` from the Layers panel).
    Tabs,
}

/// Every layer, top first, with its depth, groups' children whether they're expanded or not: a group expanded or
/// collapsed rebuilds the Layers panel alone ([`Refresh::LayersPanel`]).
pub(crate) fn layer_tree(doc: &PhotoDocument) -> Vec<(LayerId, usize)> {
    fn walk(group: &sharex_photo_editor::Layer, depth: usize, out: &mut Vec<(LayerId, usize)>) {
        for layer in group.children().iter().rev() {
            out.push((layer.id(), depth));
            walk(layer, depth + 1, out);
        }
    }
    let mut out = Vec::new();
    walk(doc.root(), 0, &mut out);
    out
}

/// Where the history is: its states and the current one (not its snapshots or the history brush's source).
pub(crate) type HistoryMark = (usize, i32, Option<u64>);

pub(crate) fn history_mark(doc: &PhotoDocument) -> HistoryMark {
    let h = doc.history();
    (h.entries().len(), h.index(), h.current().map(|e| e.id()))
}

/// What else C# rebuilds the Layers panel or the tabs on: the dock's groups (their panels, the tab selected, collapsed)
/// for both; the active document's zoom and the documents open for the tabs.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ViewMark {
    pub dock: Vec<DockGroupMark>,
    pub zoom: f64,
    pub documents: Vec<u64>,
}

/// A dock group as [`ViewMark`] keeps it: its panels, the one selected, and whether it is collapsed.
pub(crate) type DockGroupMark = (Vec<String>, Option<String>, bool);

/// Whether a dock rebuilt as `dock` rebuilds the tabs while a new type layer's text is edited. `PanelDock.Rebuild`
/// refreshes each group's selected panel (`Selected ??= Panels.FirstOrDefault()`), collapsed or not, without the tabs;
/// the Properties panel, rebuilt for the text layer, records an "Edit Type Layer" step 600 ms later, and that step
/// rebuilds them (`RefreshPanelsExcept`). We don't record the step (D141), but the tab follows as C#'s does: only while
/// the Properties panel is its group's selected one. With another panel picked in its group, or the panel closed,
/// C#'s tab keeps the layer it named through a dock change; with its group collapsed, the tab follows (measured,
/// #1331).
fn dock_rebuilds_tabs(dock: &[DockGroupMark]) -> bool {
    dock.iter().any(|(panels, selected, _)| selected.as_ref().or(panels.first()).is_some_and(|p| p == "properties"))
}

impl PanelFreeze {
    /// For the new `layer`, just added to `doc`, which had `before` until then, with the window as `view`.
    pub(crate) fn new(doc: &PhotoDocument, layer: LayerId, before: LayerFocus, view: ViewMark) -> Self {
        PanelFreeze {
            document: doc.id(),
            layer,
            before,
            after: LayerFocus::of(doc),
            layers: layer_tree(doc),
            history: history_mark(doc),
            dock: std::cell::RefCell::new(view.dock.clone()),
            view,
            refreshed: Default::default(),
            panel_refreshed: Default::default(),
            tab_refreshed: Default::default(),
        }
    }

    /// C# would rebuild what `what` names.
    pub(crate) fn refreshed(&self, what: Refresh) {
        match what {
            Refresh::All => &self.refreshed,
            Refresh::LayersPanel => &self.panel_refreshed,
            Refresh::Tabs => &self.tab_refreshed,
        }
        .set(true);
    }

    /// Notes what would have rebuilt the Layers panel or the tabs, with `doc` and the window as `view` now. The tabs
    /// draw every frame, so a dock that changes and changes back while the Layers panel is hidden counts.
    pub(crate) fn observe(&self, doc: &PhotoDocument, view: &ViewMark) {
        if doc.id() != self.document || history_mark(doc) != self.history || layer_tree(doc) != self.layers {
            self.refreshed.set(true);
        }
        let mut dock = self.dock.borrow_mut();
        if view.dock != *dock {
            // `PanelDock.Rebuild` refreshes the Layers panel, and the tabs as `dock_rebuilds_tabs` says.
            self.panel_refreshed.set(true);
            if dock_rebuilds_tabs(&view.dock) {
                self.tab_refreshed.set(true);
            }
            *dock = view.dock.clone();
        }
        if view.zoom != self.view.zoom || view.documents != self.view.documents {
            self.tab_refreshed.set(true);
        }
    }

    /// The focus shown instead of `doc`'s, while that is as the editing left it.
    fn focus(&self, doc: &PhotoDocument) -> Option<&LayerFocus> {
        (LayerFocus::of(doc) == self.after).then_some(&self.before)
    }

    /// The layer the Layers panel leaves out while it hasn't been rebuilt, with the window as `view`, and the focus it
    /// shows instead of the document's.
    pub(crate) fn shown(&self, doc: &PhotoDocument, view: &ViewMark) -> Option<(LayerId, Option<&LayerFocus>)> {
        self.observe(doc, view);
        (!self.refreshed.get() && !self.panel_refreshed.get()).then(|| (self.layer, self.focus(doc)))
    }

    /// The focus the document's tab shows instead of the document's, while the tabs haven't been rebuilt.
    pub(crate) fn tab(&self, doc: &PhotoDocument, view: &ViewMark) -> Option<&LayerFocus> {
        self.observe(doc, view);
        if self.refreshed.get() || self.tab_refreshed.get() {
            return None;
        }
        self.focus(doc)
    }
}

/// Where and how the box shows (`PositionTextEditor`), in canvas pixels.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BoxPlacement {
    pub left: f32,
    pub top: f32,
    pub inline: bool,
    pub font_size: f32,
    pub line_height: Option<f32>,
    pub width: Option<f32>,
    pub min_height: f32,
}

/// `PositionTextEditor`'s maths: inline, the box's top left one pixel up and left of the block's (so its 1px border
/// sits outside the text), the font scaled by the zoom (at least 4), the line height the leading's, a paragraph's box
/// its size; otherwise a 260 by 80 box 8 below the block.
pub(crate) fn placement(text: &TextContent, doc_to_screen: impl Fn(f32, f32) -> (f32, f32), zoom: f32) -> BoxPlacement {
    let block = text.block_bounds();
    if TextEditing::is_inline(text) {
        let (x, y) = doc_to_screen(block.left, block.top);
        let paragraph = text.is_paragraph();
        BoxPlacement {
            left: x - 1.0,
            top: y - 1.0,
            inline: true,
            font_size: (text.font_size * zoom).max(4.0),
            line_height: Some(text.font_size * text.leading * zoom),
            width: paragraph.then_some(text.box_size.width * zoom),
            // A paragraph's `MinHeight` is set on the box, which wins over the theme's `TextBox` style (22).
            min_height: if paragraph { text.box_size.height * zoom } else { TEXT_BOX_MIN_HEIGHT },
        }
    } else {
        let (x, y) = doc_to_screen(block.left, block.bottom);
        BoxPlacement { left: x, top: y + 8.0, inline: false, font_size: 14.0, line_height: None, width: Some(260.0), min_height: 80.0 }
    }
}

/// `PhotoEditorTheme`'s `TextBox` style: `MinHeight` 22.
const TEXT_BOX_MIN_HEIGHT: f32 = 22.0;

/// The text area's margins inside the box's 1 px border (left, top, bottom), with the 1 px and 2 px borders at
/// `border1` and `border2` (at the window's scale).
///
/// The box is its lines and a 1 px border above and below them (`BorderThickness` 1, `Padding` 0), at least its
/// `MinHeight`, which clips the text. The focused 2 px border is not laid out (Fluent's `:focus` thickens
/// `PART_BorderElement`, which sits behind the text, not around it): its inner pixel is drawn under the text, so the
/// box keeps its height with and without the keyboard and the keyboard flyout opens where the reference's does
/// (#1330), and a descender that reaches the border is drawn over that pixel, as in the reference (measured). The text
/// stays where it was with the keyboard, with the area inside the 2 px border and 2 more down, and 4 left of that
/// across (the area's own padding), and there without the keyboard, as the reference's does. The bottom margin takes
/// back the top one, so the box is the area's height and 2 px however many lines it wraps to.
fn area_margins(border1: f32, border2: f32) -> (f32, f32, f32) {
    let top = border2 + 2.0 - border1;
    (border2 - AREA_PADDING - border1, top, -top)
}

/// The text area's editor padding at its left and right (`Size::XSmall`).
const AREA_PADDING: f32 = 4.0;

/// GPUI Kit's `RIGHT_MARGIN`: a text area that doesn't wrap keeps this much room past its longest line, and scrolls
/// its text by what it lacks; its bar sees that scroll and this much more (`EditorScrollbarLayout::new`).
const KIT_MARGIN: f32 = 10.0;

/// How wide the text area is in a box `width` wide (its text's room).
///
/// The area pads its text by [`AREA_PADDING`] on each side, which its left margin takes back ([`area_margins`]) so the
/// text sits where the box's does. A box sized to its text (`fits`: inline and not a paragraph, as `TextBox` sizes to
/// its text) leaves less than [`KIT_MARGIN`] past the text, so GPUI Kit would scroll the text a little and show a thumb
/// for that, where the reference's box never scrolls (#1254). There the area has [`KIT_MARGIN`] more room on its right,
/// outside the box, which clips it: the text stays where it is and nothing scrolls. GPUI Kit lays out and scrolls a
/// text area's lines from their start edge whatever the box's alignment (`TextAlign` applies to single-line inputs
/// only), so the room goes on the right for centred and right-aligned text too. A paragraph's box wraps at its own
/// width, and the box below vertical text is a fixed 260 that scrolls as the reference's does.
fn area_span(width: f32, fits: bool) -> f32 {
    let after = if fits { KIT_MARGIN } else { 0.0 };
    width + 2.0 * AREA_PADDING + after
}

impl PhotoEditorWindow {
    /// The window as [`PanelFreeze`] sees it, for document `i`.
    pub(crate) fn view_mark(&self, i: usize) -> ViewMark {
        ViewMark {
            dock: self.dock.layout.iter().map(|g| (g.panels.clone(), g.selected.clone(), g.collapsed)).collect(),
            zoom: self.docs[i].view.zoom,
            documents: self.docs.iter().map(|d| d.id).collect(),
        }
    }

    fn panel_freeze(&self, i: usize) -> Option<&PanelFreeze> {
        if self.active != Some(i) {
            return None;
        }
        self.text_editing.as_ref()?.panels.as_ref()
    }

    /// While a new type layer of document `i` is edited, the layer the Layers panel leaves out and the focus it shows
    /// instead of the document's ([`PanelFreeze`]).
    pub(crate) fn frozen_layers(&self, i: usize) -> Option<(LayerId, Option<&LayerFocus>)> {
        self.panel_freeze(i)?.shown(&self.docs[i].doc, &self.view_mark(i))
    }

    /// The focus document `i`'s tab shows instead of the document's, while a new type layer of it is edited.
    pub(crate) fn frozen_tab(&self, i: usize) -> Option<&LayerFocus> {
        self.panel_freeze(i)?.tab(&self.docs[i].doc, &self.view_mark(i))
    }

    /// C# would rebuild what `what` names: a new type layer being edited shows there from then on ([`PanelFreeze`]).
    /// The Layers panel's header is set again then too, unless only the tabs are ([`crate::layers_panel`]'s `Header`).
    pub(crate) fn panels_refreshed(&self, what: Refresh) {
        if what != Refresh::Tabs {
            self.layers.header_refreshed();
        }
        if let Some(freeze) = self.text_editing.as_ref().and_then(|e| e.panels.as_ref()) {
            freeze.refreshed(what);
        }
    }

    /// The text layer being edited, as the document has it, or as last seen once it has left the document (C#'s box stays).
    fn edited_text(&self) -> Option<&TextContent> {
        let editor = self.text_editing.as_ref()?;
        let doc = &self.docs[self.active?].doc;
        match doc.find_layer(editor.core.layer()).map(|l| &l.content) {
            Some(LayerContent::Text(t)) => Some(t),
            _ => Some(editor.core.live()),
        }
    }

    /// `BeginTextEditing`'s box: made with the layer's text, the keyboard in it with the caret at the end; its changes
    /// go to the layer (`TextChanged`).
    pub(crate) fn open_text_box(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.edited_text().map(|t| (t.text.clone(), t.is_paragraph())) else { return };
        let (value, wrap) = text;
        let input = cx.new(|cx| TextareaState::new(window, cx).soft_wrap(wrap).auto_grow(1, 10_000).default_value(value.clone()));
        let subscription = cx.subscribe_in(&input, window, |v: &mut PhotoEditorWindow, input, e: &InputEvent, window, cx| {
            if let InputEvent::Change = e {
                let text = input.read(cx).value().to_string();
                v.text_changed(&text, window, cx);
            }
        });
        let end = value.len();
        input.update(cx, |s, cx| s.set_selected_range(end..end, cx));
        // The keyboard goes to the box once the event that opened it is over (`Dispatcher.UIThread.Post(...,
        // Loaded)`): a press that opened it would take it back for the window as it ends.
        let for_focus = input.clone();
        cx.defer_in(window, move |v, window, cx| {
            if v.text_editing.as_ref().and_then(|e| e.input.as_ref()).is_some_and(|i| *i == for_focus) {
                for_focus.update(cx, |s, cx| s.focus(window, cx));
            }
        });
        if let Some(editor) = self.text_editing.as_mut() {
            editor.input = Some(input);
            editor._subscription = Some(subscription);
        }
        cx.notify();
    }

    /// The box's `TextChanged`: the layer takes the text and the canvas redraws.
    fn text_changed(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut editor) = self.text_editing.take() else { return };
        self.with_tools(window, cx, |_, h| editor.core.set_text(h, text));
        // The editing may have ended meanwhile (it can't from setting text); keep this one.
        if self.text_editing.is_none() {
            self.text_editing = Some(editor);
        }
        if let Some(i) = self.active {
            let bounds = self.docs[i].doc.bounds();
            self.docs[i].display.mark_dirty(None, bounds);
        }
        cx.notify();
    }

    /// `EndTextEditing`'s box: gone, and the keyboard back on the canvas (`Canvas.Focus()`).
    pub(crate) fn close_text_box(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        // `RefreshOptions` makes the options bar again, which closes its lists and menus.
        self.close_options_popup();
        if let Some(window) = window {
            window.focus(&self.focus, cx);
        }
        if let Some(i) = self.active {
            let bounds = self.docs[i].doc.bounds();
            self.docs[i].display.mark_dirty(None, bounds);
        }
        cx.notify();
    }

    /// The box over the canvas, while one is open.
    pub(crate) fn text_box_element(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let editor = self.text_editing.as_ref()?;
        let input = editor.input.clone()?;
        let text = self.edited_text()?;
        let view = &self.docs[self.active?].view;
        let zoom = view.zoom as f32;
        let mut place = placement(text, |x, y| {
            let (sx, sy) = view.doc_to_screen_point((x as f64, y as f64));
            (sx as f32, sy as f32)
        }, zoom);
        let origin = view.doc_to_screen_point((0.0, 0.0));
        let placed = placed_at(editor.placed.get(), (view.zoom, origin.0, origin.1), &place);
        editor.placed.set(Some(placed));
        (place.left, place.top) = (placed.left, placed.top);
        let accent = crate::controls::accent_border(cx);
        let (bold, italic, family, align) = (text.bold || text.faux_bold, text.italic || text.faux_italic, text.font_family.clone(), text.alignment);
        // With the keyboard, the box takes the theme's focused `TextBox` look over its own (measured on the reference:
        // the field fill, a 2px accent border); without it, its own: transparent inline or dark below the text, a 1px
        // accent border. The text is the theme's text colour either way: `PhotoEditorTheme` sets the `TextPresenter`'s
        // foreground, so the `Foreground` the editor gives the `TextBox` (the layer's colour, white below the text)
        // reaches only its caret (#1241, measured with a red layer: light grey focused and unfocused).
        let focused = gpui::Focusable::focus_handle(input.read(cx), cx).is_focused(window);
        let foreground = sharex_theme::photo_editor::colors::TEXT;
        // `PhotoEditorTheme`'s `CornerRadius` 2 without the keyboard; with it, the focused look measured 3.
        let radius = px(if focused { 3.0 } else { 2.0 });
        let mut boxed = div()
            .absolute()
            .left(px(place.left))
            .top(px(place.top))
            .min_w(px(20.0))
            .rounded(radius)
            .when(focused, |d| d.bg(hsla(sharex_theme::photo_editor::colors::FIELD)))
            .text_size(px(place.font_size))
            .text_color(hsla(foreground))
            // The box takes its presses (caret, selection, its menu): the canvas under it sees none.
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation());
        if place.inline {
            boxed = boxed.text_font(family).when(bold, |d| d.font_weight(gpui::FontWeight::BOLD)).when(italic, |d| d.italic());
            if let Some(h) = place.line_height {
                boxed = boxed.line_height(px(h));
            }
            boxed = match align {
                TextAlignment::Center => boxed.text_center(),
                TextAlignment::Right => boxed.text_right(),
                _ => boxed,
            };
        } else if !focused {
            boxed = boxed.bg(gpui::rgba(0x1E1E1EDC));
        }
        // The box's own text, which is ahead of the layer's while a key is handled: sized from the layer's, the box
        // would be a character short and the area would scroll.
        let value = input.read(cx).value().to_string();
        // Unwrapped inline text: the box is as wide as its longest line (`TextBox` sizes to its text), with room for its
        // border and caret (measured: 7 more than the text).
        let width = place.width.unwrap_or_else(|| {
            let font = gpui::Font { weight: if bold { gpui::FontWeight::BOLD } else { gpui::FontWeight::NORMAL }, style: if italic { gpui::FontStyle::Italic } else { gpui::FontStyle::Normal }, ..sharex_ui::fonts::font(text.font_family.clone()) };
            let widest = value
                .split('\n')
                .map(|line| {
                    let run = gpui::TextRun { len: line.len(), font: font.clone(), color: gpui::black(), background_color: None, underline: None, strikethrough: None };
                    f32::from(window.text_system().shape_line(line.to_string().into(), px(place.font_size), &[run], None).width)
                })
                .fold(0.0f32, f32::max);
            (widest + 8.0).max(20.0)
        });
        // The box lays out its 1 px border; with the keyboard, the rest of the 2 px border is drawn inside it, under the
        // text ([`area_margins`]).
        let scale = window.scale_factor();
        let border1 = sharex_ui::border::width_at(1.0, scale);
        let border2 = sharex_ui::border::width_at(2.0, scale);
        boxed = boxed.w(px(width)).min_h(px(place.min_height)).border(px(border1)).border_color(hsla(accent)).overflow_hidden();
        let lines = value.split('\n').count().max(1) as f32;
        let line_height = place.line_height.unwrap_or(place.font_size * 1.4);
        // The smallest size pads least (4 across, none down), which the area's place takes back so the text sits where
        // the reference's does (measured); its text size is the box's (the area's style comes last).
        // It is wider than the box, clipped by it, so its text never scrolls ([`area_span`]).
        // ShareX's text box flyout on a right press, as every text box has it.
        let area_width = area_span(width, place.width.is_none());
        let (left, top, bottom) = area_margins(border1, border2);
        let area = sharex_ui::text_menu::textarea(
            gpui::component::Sizable::with_size(Textarea::new(&input).appearance(false), gpui::component::Size::XSmall)
                .w(px(area_width))
                .ml(px(left))
                .mt(px(top))
                .mb(px(bottom))
                // At least the box's inside, so a press anywhere in a taller box (a paragraph's, the one below vertical
                // text) is on the text; the margins cancel, so the box keeps its height.
                .min_h(px((lines * line_height).max(place.min_height - 2.0 * border1)))
                .text_size(px(place.font_size))
                .when_some(place.line_height, |d, h| d.line_height(px(h))),
            &input,
        );
        // The whole 2 px border, over the box's own 1 px one (drawn over it again, so their corners meet without a
        // seam); the box's clip, inside its 1 px border, leaves its inner pixel under the text.
        let ring = focused.then(|| {
            let out = px(-border1);
            div().absolute().top(out).left(out).right(out).bottom(out).rounded(radius).border(px(border2)).border_color(hsla(accent))
        });
        // Shift+F10 and the menu key open the flyout centred below the box, as the reference's opens below its
        // `TextBox`: not below the area, which runs past the box (#1316). The box's bounds as laid out in this frame,
        // measured inside its border by a child laid out before the area.
        let anchor = std::rc::Rc::new(std::cell::Cell::new(None));
        let probe = {
            let anchor = anchor.clone();
            gpui::canvas(move |inner, _, _| anchor.set(Some(box_bounds(inner, border1))), |_, _, _, _| {}).absolute().inset_0()
        };
        let area = area.keyboard_anchor(move || anchor.get());
        Some(boxed.child(probe).children(ring).child(area).into_any_element())
    }
}

/// The box's bounds, its 1 px border included, for a box whose inside (within that border, `border` wide) is `inner`.
fn box_bounds(inner: Bounds<gpui::Pixels>, border: f32) -> Bounds<gpui::Pixels> {
    sharex_ui::text_menu::frame_region(inner, px(border), px(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_box_sits_on_the_text_or_below_it() {
        let mut text = TextContent::default();
        text.font_size = 20.0;
        text.leading = 1.2;
        text.position = sharex_photo_editor::geometry::Point::new(10.0, 30.0);
        let to_screen = |x: f32, y: f32| (x * 2.0 + 5.0, y * 2.0 + 7.0);
        let p = placement(&text, to_screen, 2.0);
        assert!(p.inline);
        let block = text.block_bounds();
        assert_eq!((p.left, p.top), (block.left * 2.0 + 5.0 - 1.0, block.top * 2.0 + 7.0 - 1.0));
        assert_eq!((p.font_size, p.line_height, p.width), (40.0, Some(48.0), None));
        // Vertical text is edited in the dark box 8 below the block.
        text.vertical = true;
        let p = placement(&text, to_screen, 2.0);
        let block = text.block_bounds();
        assert!(!p.inline);
        assert_eq!((p.left, p.top, p.width, p.min_height, p.font_size), (block.left * 2.0 + 5.0, block.bottom * 2.0 + 7.0 + 8.0, Some(260.0), 80.0, 14.0));
        // A tiny zoom keeps the inline font at 4 at least.
        text.vertical = false;
        assert_eq!(placement(&text, to_screen, 0.01).font_size, 4.0);
    }

    /// How far GPUI Kit scrolls the text of an area that doesn't wrap, and the range its bar sees beyond that, for a
    /// line `line` wide in a text room `room` wide (`TextElement::prepaint`'s scroll size, `EditorScrollbarLayout::new`;
    /// as `sharex_ui::scroll_bar`'s tests model it). A text area's alignment is always the kit's `TextAlign::Left`.
    fn kit_scroll(line: f32, room: f32) -> (f32, f32) {
        let scroll_w = if line + KIT_MARGIN > room { line + KIT_MARGIN } else { line };
        let text = (scroll_w - room).max(0.0);
        let bar = (scroll_w + AREA_PADDING + KIT_MARGIN) - (room + AREA_PADDING);
        (text, bar.max(0.0))
    }

    #[test]
    fn a_box_sized_to_its_text_never_scrolls_nor_shows_a_thumb() {
        // An "i", a "W" (17 wide in the box measured for #1254), a word, a long line; the box is the text and 8 (its
        // border and caret), at least 20 wide.
        for line in [4.0f32, 17.0, 96.0, 1800.0] {
            let width = (line + 8.0).max(20.0);
            // As it was: unless the 20 left room, the thumb showed (and the text scrolled 2px).
            let before = kit_scroll(line, width);
            assert_eq!(before.1 > 0.0, width == line + 8.0, "{line}: {before:?}");
            let room = area_span(width, true) - 2.0 * AREA_PADDING;
            assert_eq!(kit_scroll(line, room), (0.0, 0.0), "{line}");
            // Only the room past the text grows, outside the box, for every alignment (the kit lays a text area's
            // lines out from their start).
            assert_eq!(room, width + KIT_MARGIN, "{line}");
        }
        // A paragraph wraps at its box's width, and the box below vertical text scrolls as the reference's does: their
        // areas are the box's.
        assert_eq!(area_span(260.0, false), 260.0 + 2.0 * AREA_PADDING);
    }

    #[test]
    fn the_box_is_its_lines_and_a_1px_border_with_and_without_the_keyboard() {
        use gpui::{point, size};
        // "Wide W text" at 48 px on a document at 55.1%: a 31.7 line. The reference's box is 34 high (measured, its
        // focused 2px border drawn over it); ours was 38 with the 2px border laid out, and 36 without the keyboard.
        let line = 48.0 * 1.2 * 0.551;
        let (left, top, bottom) = area_margins(1.0, 2.0);
        let height = 1.0 + top + line + bottom + 1.0;
        assert!((height - (line + 2.0)).abs() < 1e-4 && height.round() == 34.0, "{height}");
        // The text stays where it was with the keyboard: the area inside the 2px border and 2 down, its 4px padding
        // taken back across, from the box's edge. The margins don't depend on the keyboard.
        assert_eq!((1.0 + left, 1.0 + top), (2.0 - AREA_PADDING, 4.0));
        // At 125% the 1px border is one device pixel (0.8 logical) and the 2px border two (1.6).
        let (b1, b2) = (sharex_ui::border::width_at(1.0, 1.25), sharex_ui::border::width_at(2.0, 1.25));
        let (left, top, bottom) = area_margins(b1, b2);
        assert!(top + bottom == 0.0 && (b1 + top - 3.6).abs() < 1e-4 && (b1 + left - (1.6 - AREA_PADDING)).abs() < 1e-4, "{left} {top}");
        // A box for a small line is the theme's `MinHeight` (22), a paragraph's box its own box's height.
        let mut text = TextContent { font_size: 10.0, ..Default::default() };
        assert_eq!(placement(&text, |x, y| (x, y), 1.0).min_height, 22.0);
        text.box_size = sharex_photo_editor::geometry::Size::new(100.0, 15.0);
        assert!(text.is_paragraph());
        assert_eq!(placement(&text, |x, y| (x, y), 1.0).min_height, 15.0);
        // From the keyboard, the flyout opens below the box, centred on it (the reference's box at 449,440, 146x34 and
        // its 122 wide flyout at 461,474, measured), though the area runs 10 past the box.
        let inner = Bounds::new(point(px(450.0), px(441.0)), size(px(144.0), px(32.0)));
        let outer = box_bounds(inner, 1.0);
        assert_eq!(outer, Bounds::new(point(px(449.0), px(440.0)), size(px(146.0), px(34.0))));
        assert_eq!(sharex_ui::text_menu::keyboard_position(outer, px(122.0)), point(px(461.0), px(474.0)));
        // At 125% the 1px border is a whole device pixel: 0.8 logical.
        let o = box_bounds(inner, b1).origin;
        assert!((f32::from(o.x) - 449.2).abs() < 1e-4 && (f32::from(o.y) - 440.2).abs() < 1e-4, "{o:?}");
    }

    #[test]
    fn the_box_stays_where_it_was_placed_until_the_view_changes() {
        // Centred text clicked at x 100 on a document at 100%: the block's left is the click while the text is empty.
        let mut text = TextContent {
            font_size: 20.0,
            alignment: TextAlignment::Center,
            position: sharex_photo_editor::geometry::Point::new(100.0, 50.0),
            ..Default::default()
        };
        let view = (1.0, 0.0, 0.0);
        let at = |text: &TextContent, scale: f32, shift: f32| placement(text, move |x, y| (x * scale + shift, y * scale + shift), scale);
        let start = placed_at(None, view, &at(&text, 1.0, 0.0));
        assert_eq!(start.left, 99.0);
        // Typed: the block is centred on the click now, but the box stays (it grows to the right).
        text.text = "Wide W text".into();
        let typed = at(&text, 1.0, 0.0);
        assert!(typed.left < 90.0, "{}", typed.left);
        assert_eq!(placed_at(Some(start), view, &typed), start);
        // A pan or a zoom places it again, on the block as it is then.
        let panned = at(&text, 1.0, 30.0);
        let placed = placed_at(Some(start), (1.0, 30.0, 30.0), &panned);
        assert_eq!((placed.left, placed.top), (panned.left, panned.top));
        let zoomed = at(&text, 2.0, 0.0);
        assert_eq!(placed_at(Some(start), (2.0, 0.0, 0.0), &zoomed).left, zoomed.left);
        // Vertical text, below the block: placed again.
        text.vertical = true;
        let below = at(&text, 1.0, 0.0);
        assert_eq!(placed_at(Some(start), view, &below).top, below.top);
    }

    /// A document with its Background, and a new type layer added over it as the Type tool adds one, with the focus
    /// the panels showed before.
    fn new_type_layer() -> (PhotoDocument, LayerId, LayerId, LayerFocus) {
        let mut doc = PhotoDocument::new(10, 10);
        let background = doc.root().children()[0].id();
        doc.active_layer = Some(background);
        let before = LayerFocus::of(&doc);
        let layer = sharex_photo_editor::Layer::text("Layer", TextContent::default());
        let id = layer.id();
        doc.add_layer(layer, None);
        (doc, background, id, before)
    }

    #[test]
    fn the_panels_show_no_new_type_layer_until_its_editing_ends() {
        let (mut doc, background, id, before) = new_type_layer();
        assert_eq!(doc.active_layer, Some(id), "the document makes the new layer the active one");
        let freeze = PanelFreeze::new(&doc, id, before.clone(), ViewMark::default());
        // The panels leave the new layer out and show Background as the active layer.
        let (hidden, shown) = freeze.shown(&doc, &ViewMark::default()).expect("frozen while the document is as the editing left it");
        assert_eq!((hidden, shown), (id, Some(&before)));
        assert_eq!(before.active, Some(background));
        // The panels are drawn with the old focus, which goes back afterwards.
        let after = LayerFocus::of(&doc);
        let live = before.swap_into(&mut doc);
        assert_eq!(doc.active_layer, Some(background));
        live.swap_into(&mut doc);
        assert_eq!(LayerFocus::of(&doc), after);
        // Typing changes the layer's text, not the layers or the history: still frozen.
        if let Some(LayerContent::Text(t)) = doc.find_layer_mut(id).map(|l| &mut l.content) {
            t.text = "abc".into();
        }
        assert!(freeze.shown(&doc, &ViewMark::default()).is_some());
        // A snapshot or the history brush's source refresh only the History panel in C#: still frozen.
        let snapshot = doc.create_snapshot(None);
        doc.history_mut().set_source(Some(snapshot));
        assert!(freeze.shown(&doc, &ViewMark::default()).is_some());
    }

    #[test]
    fn any_other_change_to_the_layers_or_the_history_shows_them_as_they_are_from_then_on() {
        // Escape removes the new layer.
        let (mut doc, _, id, before) = new_type_layer();
        let freeze = PanelFreeze::new(&doc, id, before, ViewMark::default());
        doc.remove_layer(id);
        assert!(freeze.shown(&doc, &ViewMark::default()).is_none());
        // Another layer added.
        let (mut doc, _, id, before) = new_type_layer();
        let freeze = PanelFreeze::new(&doc, id, before, ViewMark::default());
        doc.add_layer(sharex_photo_editor::Layer::text("Other", TextContent::default()), Some(id));
        assert!(freeze.shown(&doc, &ViewMark::default()).is_none());
        // Another document.
        assert!(freeze.shown(&PhotoDocument::new(10, 10), &ViewMark::default()).is_none());
        // A change recorded in the history that leaves the layers as they were (Background's eye), and once shown, the
        // row stays even when the document looks as the editing left it again.
        let (mut doc, background, id, before) = new_type_layer();
        let freeze = PanelFreeze::new(&doc, id, before, ViewMark::default());
        doc.find_layer_mut(background).expect("background").visible = false;
        doc.commit("Hide Layer");
        assert!(freeze.shown(&doc, &ViewMark::default()).is_none());
        doc.undo();
        doc.find_layer_mut(background).expect("background").visible = true;
        assert!(freeze.shown(&doc, &ViewMark::default()).is_none());
    }

    #[test]
    fn a_rebuild_of_the_panels_or_the_dock_shows_the_layers_as_they_are() {
        let view = ViewMark {
            dock: vec![
                (vec!["properties".into(), "adjustments".into()], Some("properties".into()), false),
                (vec!["layers".into(), "channels".into()], Some("layers".into()), false),
            ],
            zoom: 1.0,
            documents: vec![1],
        };
        // `RefreshPanels` (a mask thumbnail, a channel or a path clicked): the panel and the tab.
        let (doc, _, id, before) = new_type_layer();
        let freeze = PanelFreeze::new(&doc, id, before.clone(), view.clone());
        assert!(freeze.shown(&doc, &view).is_some() && freeze.tab(&doc, &view).is_some());
        freeze.refreshed(Refresh::All);
        assert!(freeze.shown(&doc, &view).is_none() && freeze.tab(&doc, &view).is_none());
        // The Layers panel's own `Refresh` (a group's expander): the panel alone.
        let freeze = PanelFreeze::new(&doc, id, before.clone(), view.clone());
        freeze.refreshed(Refresh::LayersPanel);
        assert!(freeze.shown(&doc, &view).is_none());
        assert_eq!(freeze.tab(&doc, &view), Some(&before));
        // `PanelDock.Rebuild` (a tab picked, a group collapsed, a panel moved or closed) with the Properties panel shown:
        // the panels and the tabs (measured on the C# app), also after the dock is back as it was.
        let freeze = PanelFreeze::new(&doc, id, before.clone(), view.clone());
        let mut other = view.clone();
        other.dock[1].1 = Some("channels".into());
        assert!(freeze.shown(&doc, &other).is_none());
        assert!(freeze.shown(&doc, &view).is_none());
        assert!(freeze.tab(&doc, &view).is_none());
        // Also when the Layers panel isn't drawn meanwhile (Channels picked in its group, then Layers): the tabs, drawn
        // every frame, see the dock change.
        let freeze = PanelFreeze::new(&doc, id, before, view.clone());
        assert!(freeze.tab(&doc, &other).is_none());
        assert!(freeze.shown(&doc, &view).is_none());
    }

    #[test]
    fn a_dock_change_names_the_new_layer_in_the_tab_only_with_the_properties_panel_selected() {
        // #1331: the tabs follow the Properties panel's "Edit Type Layer" step, which the panel records when the dock
        // rebuilds it, as its group's selected panel. With Adjustments picked in its group, Channels then Layers
        // rebuild the Layers panel and leave the tab as it was; with the group collapsed, the tab follows (measured on
        // the C# app).
        let (doc, _, id, before) = new_type_layer();
        let dock = |properties: Option<&str>, collapsed: bool, layers: &str| ViewMark {
            dock: vec![
                (vec!["properties".into(), "adjustments".into()], properties.map(Into::into), collapsed),
                (vec!["layers".into(), "channels".into()], Some(layers.into()), false),
            ],
            zoom: 1.0,
            documents: vec![1],
        };
        let start = dock(Some("adjustments"), false, "layers");
        let freeze = PanelFreeze::new(&doc, id, before.clone(), start.clone());
        assert_eq!(freeze.tab(&doc, &dock(Some("adjustments"), false, "channels")), Some(&before));
        assert_eq!(freeze.tab(&doc, &start), Some(&before));
        assert!(freeze.shown(&doc, &start).is_none(), "the Layers panel was rebuilt");
        // Properties picked then is a rebuild with it selected: the tab follows.
        assert!(freeze.tab(&doc, &dock(Some("properties"), false, "layers")).is_none());
        // Selected in a collapsed group (or first in a group with none selected, as `Rebuild` selects it), it is
        // rebuilt too.
        for (properties, collapsed) in [(Some("properties"), true), (None, false)] {
            let start = dock(properties, collapsed, "layers");
            let freeze = PanelFreeze::new(&doc, id, before.clone(), start.clone());
            assert_eq!(freeze.tab(&doc, &start), Some(&before), "no rebuild yet");
            assert!(freeze.tab(&doc, &dock(properties, collapsed, "channels")).is_none(), "{properties:?} {collapsed}");
        }
        // Properties, then Adjustments, then Properties again: each change is a rebuild, though the dock ends as it began.
        let start = dock(Some("properties"), false, "layers");
        let freeze = PanelFreeze::new(&doc, id, before.clone(), start.clone());
        assert_eq!(freeze.tab(&doc, &dock(Some("adjustments"), false, "layers")), Some(&before));
        assert!(freeze.tab(&doc, &start).is_none());
    }

    #[test]
    fn the_tab_shows_the_focus_as_it_was_until_the_tabs_are_rebuilt() {
        let view = ViewMark { dock: Vec::new(), zoom: 1.0, documents: vec![1, 2] };
        let (doc, background, id, before) = new_type_layer();
        let freeze = PanelFreeze::new(&doc, id, before.clone(), view.clone());
        assert_eq!(freeze.tab(&doc, &view).map(|f| f.active), Some(Some(background)));
        // `RefreshTabs` on a zoom: from then on, at any zoom, and the Layers panel keeps its rows.
        let zoomed = ViewMark { zoom: 2.0, ..view.clone() };
        assert!(freeze.tab(&doc, &zoomed).is_none());
        assert!(freeze.tab(&doc, &view).is_none());
        assert!(freeze.shown(&doc, &view).is_some());
        // And on another document closed.
        let freeze = PanelFreeze::new(&doc, id, before, view.clone());
        assert!(freeze.tab(&doc, &ViewMark { documents: vec![1], ..view.clone() }).is_none());
        assert!(freeze.shown(&doc, &view).is_some());
    }

    #[test]
    fn a_group_expanded_rebuilds_the_layers_panel_alone() {
        let view = ViewMark::default();
        let mut doc = PhotoDocument::new(10, 10);
        let background = doc.root().children()[0].id();
        let mut group = sharex_photo_editor::Layer::group("Group");
        if let LayerContent::Group(g) = &mut group.content {
            g.expanded = true;
        }
        let group_id = group.id();
        doc.add_layer(group, None);
        // Into the group, expanded and empty; then collapsed.
        doc.add_layer(sharex_photo_editor::Layer::text("Inner", TextContent::default()), None);
        assert_eq!(doc.find_layer(group_id).map(|g| g.children().len()), Some(1));
        if let Some(LayerContent::Group(g)) = doc.find_layer_mut(group_id).map(|l| &mut l.content) {
            g.expanded = false;
        }
        doc.active_layer = Some(background);
        let before = LayerFocus::of(&doc);
        let layer = sharex_photo_editor::Layer::text("Layer", TextContent::default());
        let id = layer.id();
        doc.add_layer(layer, None);
        let freeze = PanelFreeze::new(&doc, id, before.clone(), view.clone());
        if let Some(LayerContent::Group(g)) = doc.find_layer_mut(group_id).map(|l| &mut l.content) {
            g.expanded = true;
        }
        // The expander's click says so ([`Refresh::LayersPanel`]); the tabs keep the focus as it was.
        assert!(freeze.shown(&doc, &view).is_some(), "expanding isn't a change to the layers");
        freeze.refreshed(Refresh::LayersPanel);
        assert!(freeze.shown(&doc, &view).is_none());
        assert_eq!(freeze.tab(&doc, &view), Some(&before));
    }

    #[test]
    fn a_row_clicked_rebuilds_the_tabs_alone() {
        // `SelectLayer` ends in `RefreshPanelsExcept(this)`: the tabs show the focus as it is, also when the click
        // makes it the one the editing began with; the rows stay.
        let view = ViewMark::default();
        let (doc, _, id, before) = new_type_layer();
        let freeze = PanelFreeze::new(&doc, id, before, view.clone());
        freeze.refreshed(Refresh::Tabs);
        assert!(freeze.tab(&doc, &view).is_none());
        assert!(freeze.shown(&doc, &view).is_some());
    }

    #[test]
    fn the_layers_footer_acts_on_the_new_type_layer_while_its_text_is_edited() {
        // #1293: the footer runs the commands without ending the editing first. Its trash deletes the new layer itself
        // (Background stays), and the panels show the layers as they are from then on.
        let (mut doc, background, id, before) = new_type_layer();
        let freeze = PanelFreeze::new(&doc, id, before, ViewMark::default());
        doc.delete_layers();
        assert!(doc.find_layer(id).is_none());
        assert_eq!(doc.active_layer, Some(background));
        assert!(freeze.shown(&doc, &ViewMark::default()).is_none());
        // New Layer and New Group leave the layer being edited in the same layer tree, so the box's text still reaches it
        // (`TextEditing` follows a layer while the tree's generation holds); the new layer is the active one.
        for group in [false, true] {
            let (mut doc, _, id, _) = new_type_layer();
            let generation = doc.layers_generation();
            if group {
                doc.new_group();
            } else {
                doc.new_layer();
            }
            assert!(doc.find_layer(id).is_some());
            assert_eq!(doc.layers_generation(), generation);
            assert_ne!(doc.active_layer, Some(id));
        }
    }

    #[test]
    fn only_the_layers_panel_shows_the_focus_as_it_was() {
        assert!(panel_freezes("layers"));
        for id in ["properties", "channels", "paths", "history", "adjustments", "info"] {
            assert!(!panel_freezes(id), "{id}");
        }
    }

    #[test]
    fn a_click_in_the_layers_panel_keeps_the_row_out_and_shows_the_focus_it_makes() {
        // `SelectLayer` refreshes the header and the other panels, not the Layers panel's rows.
        let (mut doc, background, id, before) = new_type_layer();
        let freeze = PanelFreeze::new(&doc, id, before, ViewMark::default());
        crate::layers_panel::select_layer(&mut doc, background, false, false);
        assert_eq!(freeze.shown(&doc, &ViewMark::default()), Some((id, None)));
        assert_eq!(doc.active_layer, Some(background));
    }
}
