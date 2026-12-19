//! The Layers panel (`UI/Panels/LayersPanel.cs`): the active layer's blending, opacity, fill and locks over the list
//! of layers (visibility, thumbnails, masks, names and badges), which selects, renames, reorders by dragging and opens
//! the layer menu, and the buttons under it (link, style, mask, fill or adjustment layer, group, new layer, delete).

use sharex_ui::border::ScaledBorder;
use sharex_ui::tooltip::TooltipExt as _;
use crate::controls;
use crate::thumbnails::ThumbCache;
use crate::window::PhotoEditorWindow;
use gpui::component::input::{InputEvent, InputState};
use gpui::prelude::FluentBuilder;
use gpui::{
    canvas, div, img, px, AnyElement, AppContext, Bounds, Context, Entity, Focusable, ImageSource, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ObjectFit, ParentElement, Pixels, Point, RenderImage, ScrollHandle, StatefulInteractiveElement, Styled, StyledImage,
    Subscription, Window,
};
use sharex_icons::photo_editor as icons;
use sharex_l10n::{photo_editor as s, tr, Key};
use sharex_photo_editor::blend::{self, LayerBlendMode};
use sharex_photo_editor::commands::{CommandOutcome, DropPosition};
use sharex_photo_editor::document::PhotoDocument;
use sharex_photo_editor::imaging::{image_ops, mask_ops::{self, SelectionMode}};
use sharex_photo_editor::layer::{Layer, LayerContent, LayerId};
use sharex_theme::photo_editor::colors as c;
use sharex_theme::Rgba8;
use sharex_ui::flyout::{FlyoutEntry, FlyoutMenu};
use sharex_ui::{hsla, icon};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use sharex_ui::text_undo::SetText as _;

/// `SelectedBrush`: a selected row.
const ROW_SELECTED: Rgba8 = Rgba8::rgb(0x4B4B4B);
/// The rows' and the eye column's separators.
const ROW_LINE: Rgba8 = Rgba8::rgb(0x242424);
/// `ThumbFrame`: a thumbnail's frame when it isn't the one being edited.
const THUMB_FRAME: Rgba8 = Rgba8::rgb(0x1A1A1A);
/// The header's and the footer's separators.
const EDGE: Rgba8 = Rgba8::rgb(0x282828);
/// The list's `ScrollViewer`.
const LIST: Rgba8 = Rgba8::rgb(0x2B2B2B);
/// A name that isn't selected.
const NAME: Rgba8 = Rgba8::rgb(0xD0D0D0);

/// Each row's layer and bounds as drawn, top to bottom.
type RowBounds = Rc<RefCell<Vec<(LayerId, Bounds<Pixels>)>>>;

/// Which number box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Percent {
    Opacity,
    Fill,
}

/// A press on a row that may become a drag to reorder (`_dragLayer`, `_dragStart`, `_dragging`, `_drop`,
/// `_overTrash`).
#[derive(Clone, Debug)]
struct LayerDrag {
    /// The document the press was in: a drag ends with it (another document activated, the panel hidden).
    doc: u64,
    layer: LayerId,
    start_y: f32,
    dragging: bool,
    drop: Option<(LayerId, DropPosition)>,
    over_trash: bool,
}

/// What the panel keeps between frames.
pub(crate) struct LayersPanel {
    opacity: Entity<InputState>,
    fill: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
    /// The blend combo's and the boxes' own state, set from the layer only where C# calls `RefreshHeader`.
    header: Header,
    /// What the header was last set for: it is set again when this changes ([`HeaderMark`]).
    mark: Option<HeaderMark>,
    /// The header was just set by a box's own change: the next frame takes the mark as it is.
    adopt_mark: bool,
    /// How many times C# would have refreshed the panel or its header besides what [`HeaderMark`] sees.
    refreshes: Cell<u64>,
    blend_open: bool,
    drag: Option<LayerDrag>,
    /// Each row's bounds as last drawn, top to bottom (read by the drag and the drop line), the ones this frame's layout
    /// measures (they become `rows` at the next render), and the list content's.
    rows: RowBounds,
    next_rows: RowBounds,
    /// Whether the panel was drawn this frame: a drag or an open list ends when it isn't.
    pub(crate) drawn: bool,
    content: Rc<Cell<Bounds<Pixels>>>,
    trash: Rc<Cell<Bounds<Pixels>>>,
    adjust: Rc<Cell<Bounds<Pixels>>>,
    /// The blend combo's drawn width: its list is at least as wide.
    blend_width: Rc<Cell<f32>>,
    scroll: ScrollHandle,
    /// The new type layer being edited, which has no row until the editing ends
    /// ([`crate::text_editing::PanelFreeze`]); set only while the panels are drawn.
    pub(crate) hidden_row: Option<LayerId>,
}

impl LayersPanel {
    /// The panel with its two number boxes (`DialogsNumber`: 0 to 100 by 1, whole numbers shown, 42 wide).
    pub(crate) fn new(window: &mut Window, cx: &mut Context<PhotoEditorWindow>) -> Self {
        let opacity = cx.new(|cx| InputState::new(window, cx));
        let fill = cx.new(|cx| InputState::new(window, cx));
        let subscriptions = [(opacity.clone(), Percent::Opacity), (fill.clone(), Percent::Fill)]
            .into_iter()
            .map(|(state, which)| {
                cx.subscribe_in(&state, window, move |v, state, e: &InputEvent, window, cx| match e {
                    // `NumericUpDown`: text that is a number in the range is the value at once. Enter commits the text
                    // again (`OnKeyDown`: `CommitInput()`), as it may differ from the value after the layer's commit set
                    // the box to the layer's rounded value (50.5 typed: the box's value is 50, #1297).
                    InputEvent::Change | InputEvent::PressEnter { .. } => {
                        let text = state.read(cx).value().to_string();
                        v.commit_box_text(which, &text, window, cx);
                    }
                    // `OnLostFocus`: `CommitInput(forceTextUpdate: true)`, the text committed again, then the box shows its
                    // own value (`FormatString = "0"`), or nothing when it has none: an emptied box stays empty until the
                    // header is set again (#1295). GPUI also blurs when the window is deactivated, where Avalonia keeps
                    // the focus: the box is left as it is then.
                    InputEvent::Blur if !state.read(cx).focus_handle(cx).is_focused(window) => v.box_left(which, window, cx),
                    _ => {}
                })
            })
            .collect();
        LayersPanel {
            opacity,
            fill,
            _subscriptions: subscriptions,
            header: Header::default(),
            mark: None,
            adopt_mark: false,
            refreshes: Cell::new(0),
            blend_open: false,
            drag: None,
            rows: Default::default(),
            next_rows: Default::default(),
            drawn: false,
            content: Default::default(),
            trash: Default::default(),
            adjust: Default::default(),
            blend_width: Default::default(),
            scroll: ScrollHandle::new(),
            hidden_row: None,
        }
    }

    /// The panel wasn't drawn this frame: a drag in it ends (its release goes nowhere) and the blend list closes.
    pub(crate) fn hidden(&mut self) {
        self.drag = None;
        self.blend_open = false;
    }

    /// Whether the blend list is open.
    pub(crate) fn blend_open(&self) -> bool {
        self.blend_open
    }

    /// Whether one of the panel's number boxes has the keyboard (typing there isn't a shortcut).
    pub(crate) fn typing(&self, window: &Window, cx: &gpui::App) -> bool {
        self.opacity.read(cx).focus_handle(cx).is_focused(window) || self.fill.read(cx).focus_handle(cx).is_focused(window)
    }

    /// C# would call `RefreshHeader` (with the panel's `Refresh`, or `SelectLayer`): the header is set again from the
    /// layer it shows when the panel is next drawn.
    pub(crate) fn header_refreshed(&self) {
        self.refreshes.set(self.refreshes.get() + 1);
    }
}

/// The header's blend combo and number boxes as C#'s `ComboBox` and `NumericUpDown`s keep them (#1295): `RefreshHeader`
/// sets them from the active layer, and only when there is one; in between they hold what the user picked or typed,
/// whether or not the layer took it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Header {
    /// `_blend.SelectedItem`: none until a layer was shown.
    pub blend: Option<LayerBlendMode>,
    /// The boxes' values (`NumericUpDown.Value`, a `decimal`) as [`decimal_key`]s, opacity then fill: `None` while a box
    /// is empty, and until a layer was shown.
    pub values: [Option<String>; 2],
}

impl Header {
    /// `RefreshHeader`'s blend and boxes for the layer shown (its blend mode, opacity and fill), the opacity and fill
    /// rounded halves to even (`Math.Round`). With no layer they keep what they have. Returns the boxes' texts.
    pub fn reset(&mut self, layer: Option<(LayerBlendMode, f32, f32)>) -> Option<[String; 2]> {
        let (mode, opacity, fill) = layer?;
        self.blend = Some(mode);
        let texts = [opacity, fill].map(|v| format!("{}", f64::from(v * 100.0).round_ties_even()));
        self.values = [Some(decimal_key(&texts[0])), Some(decimal_key(&texts[1]))];
        Some(texts)
    }

    /// A mode picked in the blend list: whether `SelectionChanged` fires (it isn't the item selected), which selects it
    /// whatever the handler then does with it (a Pass Through it rejects stays selected).
    pub fn pick(&mut self, mode: LayerBlendMode) -> bool {
        if self.blend == Some(mode) {
            return false;
        }
        self.blend = Some(mode);
        true
    }

    /// A box's value became `value` (`None`: emptied): whether `ValueChanged` fires.
    pub fn set_value(&mut self, which: Percent, value: Option<String>) -> bool {
        let slot = &mut self.values[which as usize];
        if *slot == value {
            return false;
        }
        *slot = value;
        true
    }

    /// What box `which` makes of its `text` (`SyncTextAndValueProperties` from the text, as each change typed and
    /// `CommitInput` run it): `Some(None)` empties it, `Some(Some((value, key)))` is a number in the range (a change only
    /// if it isn't the box's value, [`Self::set_value`]), and `None` leaves the value as it is: text that isn't a number in
    /// the range, or that reads as the value formatted (`ConvertTextToValue`: "50" in a box whose value is 50.4).
    pub fn parse_text(&self, which: Percent, text: &str) -> Option<Option<(f64, String)>> {
        // Only a box with no text at all has no value: blanks are text that isn't a number.
        if text.is_empty() {
            return Some(None);
        }
        if self.values[which as usize].is_some() && self.blur_text(which) == text {
            return None;
        }
        box_value(text).map(|n| Some((n, decimal_key(text))))
    }

    /// The text a box shows once it loses the keyboard: its value as `FormatString = "0"` gives it (halves away from
    /// zero, as `decimal` formats), or nothing.
    pub fn blur_text(&self, which: Percent) -> String {
        self.values[which as usize].as_deref().map(whole_number).unwrap_or_default()
    }
}

/// What C# refreshes the Layers panel's header on, as the panel shows it: another document, a change in the history
/// (a step, undo, redo, a state or snapshot restored) or the layers, the focus the panel shows (`SelectLayer`, a mask thumbnail, a tool that picks a layer), the dock's
/// groups (`PanelDock.Rebuild`) and any other `RefreshPanels` or the panel's own `Refresh`
/// ([`LayersPanel::header_refreshed`]). A change to the active layer's blend, opacity or fill alone isn't one: C# shows
/// the header as it was until something refreshes it (the Layer Style dialog's live changes).
#[derive(Clone, Debug, PartialEq)]
struct HeaderMark {
    document: Option<u64>,
    history: Option<crate::text_editing::HistoryMark>,
    /// The state and layer tree generations: an undo, redo, history jump or snapshot restored (`AfterHistoryChange`)
    /// can leave the history's place and the layers' ids as they were.
    generations: Option<(u64, u64)>,
    layers: Vec<(LayerId, usize)>,
    focus: Option<crate::text_editing::LayerFocus>,
    dock: Vec<(Vec<String>, Option<String>, bool)>,
    refreshes: u64,
}

/// [`HeaderMark`] for `document` (its window id and itself, the focus the panel shows in it), with the new type
/// layer's row left out (`hidden`), the dock's groups and the count of other refreshes.
fn header_mark(document: Option<(u64, &PhotoDocument)>, hidden: Option<LayerId>, dock: Vec<(Vec<String>, Option<String>, bool)>, refreshes: u64) -> HeaderMark {
    let doc = document.map(|(_, d)| d);
    HeaderMark {
        document: document.map(|(id, _)| id),
        history: doc.map(crate::text_editing::history_mark),
        generations: doc.map(|d| (d.state_generation(), d.layers_generation())),
        layers: doc.map(|d| crate::text_editing::layer_tree(d).into_iter().filter(|(l, _)| Some(*l) != hidden).collect()).unwrap_or_default(),
        focus: doc.map(crate::text_editing::LayerFocus::of),
        dock,
        refreshes,
    }
}

/// What the header shows of a layer: its blend mode, opacity and fill.
fn header_values(layer: &Layer) -> (LayerBlendMode, f32, f32) {
    (layer.blend_mode, layer.opacity, layer.fill_opacity)
}

/// Up or Down in a number box whose value is `now` (`None`: empty): by 1 within 0 to 100, or from empty to its
/// Minimum (Up) or Maximum (Down) (`OnIncrement`, `OnDecrement`).
fn step_value(now: Option<f64>, up: bool) -> f64 {
    match now {
        Some(now) => (now + if up { 1.0 } else { -1.0 }).clamp(0.0, 100.0),
        None => if up { 0.0 } else { 100.0 },
    }
}

/// A `decimal` key formatted `"0"`: rounded to a whole number, halves away from zero.
fn whole_number(key: &str) -> String {
    let (int, frac) = key.split_once('.').unwrap_or((key, ""));
    let (negative, digits) = match int.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, int),
    };
    let Ok(mut n) = digits.parse::<u128>() else { return key.to_string() };
    if frac.as_bytes().first().is_some_and(|d| *d >= b'5') {
        n += 1;
    }
    if negative && n != 0 { format!("-{n}") } else { n.to_string() }
}

/// `SelectLayer`: Ctrl adds or takes away the layer (the active one stays selected), Shift adds the rows from the
/// active one to it, otherwise the layer alone; it becomes the active layer, its pixels (not its mask) edited.
pub fn select_layer(doc: &mut PhotoDocument, id: LayerId, ctrl: bool, shift: bool) {
    if ctrl {
        if !doc.selected_layer_ids.insert(id) {
            doc.selected_layer_ids.remove(&id);
        }
        if let Some(active) = doc.active_layer {
            doc.selected_layer_ids.insert(active);
        }
    } else if shift && let Some(active) = doc.active_layer {
        let order: Vec<LayerId> = doc.layer_list_top_down().into_iter().map(|(l, _)| l).collect();
        if let (Some(a), Some(b)) = (order.iter().position(|l| *l == active), order.iter().position(|l| *l == id)) {
            doc.selected_layer_ids.extend(order[a.min(b)..=a.max(b)].iter().copied());
        }
    } else {
        doc.selected_layer_ids.clear();
        doc.selected_layer_ids.insert(id);
    }
    doc.active_layer = Some(id);
    doc.editing_mask = false;
    doc.active_channel = None;
}

/// Whether the layer is the active one or selected (`IsSelected`).
pub fn is_selected(doc: &PhotoDocument, id: LayerId) -> bool {
    doc.active_layer == Some(id) || doc.selected_layer_ids.contains(&id)
}

/// A press on the eye: shows or hides the layer; with Alt, shows only it among its siblings, or all of them again
/// when it already was the only one shown. Returns whether the layer shows now.
pub fn press_eye(doc: &mut PhotoDocument, id: LayerId, alt: bool) -> bool {
    if alt {
        let parent = doc.parent_of(id);
        let siblings: Vec<LayerId> = doc.all_layers().into_iter().filter(|l| l.id() != id && doc.parent_of(l.id()) == parent).map(|l| l.id()).collect();
        let visible = doc.find_layer(id).is_some_and(|l| l.visible);
        let solo = visible && siblings.iter().all(|s| doc.find_layer(*s).is_some_and(|l| !l.visible));
        for s in siblings {
            if let Some(l) = doc.find_layer_mut(s) {
                l.visible = solo;
            }
        }
        if let Some(l) = doc.find_layer_mut(id) {
            l.visible = true;
        }
    } else if let Some(l) = doc.find_layer_mut(id) {
        l.visible = !l.visible;
    }
    doc.find_layer(id).is_some_and(|l| l.visible)
}

/// Where a drag over a row at `t` (0 at its top, 1 at its bottom) drops: into a group in its middle 40%, else above
/// or below its middle (`UpdateDrop`).
pub fn drop_position(t: f32, group: bool) -> DropPosition {
    if group && t > 0.3 && t < 0.7 {
        DropPosition::Inside
    } else if t < 0.5 {
        DropPosition::Above
    } else {
        DropPosition::Below
    }
}

/// `LoadLayerTransparency`: the layer as drawn (with its mask) becomes the selection, added to it with Shift, taken
/// from it with Alt.
pub fn load_layer_transparency(doc: &mut PhotoDocument, id: LayerId, mode: SelectionMode) -> CommandOutcome {
    let Some(layer) = doc.find_layer(id).cloned() else { return CommandOutcome::Nothing };
    let rendered = sharex_photo_editor::compositor::render_layer(doc, &layer, true);
    let mask = image_ops::to_mask(&rendered, true);
    let selection = mask_ops::combine(doc.selection(), &mask, mode);
    doc.set_selection(selection);
    doc.commit(tr(s::EditorCommands_LoadSelection));
    CommandOutcome::Committed(s::EditorCommands_LoadSelection)
}

/// The blend modes the combo lists (`BlendModes.LayerModes.Prepend(PassThrough)`).
fn blend_items() -> Vec<LayerBlendMode> {
    std::iter::once(LayerBlendMode::PassThrough).chain(blend::layer_modes()).collect()
}

/// A layer's thumbnail when it is an icon (`GroupLayer`, `TextLayer`, `AdjustmentLayer`): the icon and its size.
fn icon_thumb(layer: &Layer) -> Option<(&'static str, f32)> {
    match &layer.content {
        LayerContent::Group(g) if g.is_artboard() => Some((icons::ARTBOARD, 20.0)),
        LayerContent::Group(_) => Some((icons::FOLDER, 16.0)),
        LayerContent::Text(_) => Some((icons::HORIZONTAL_TYPE, 20.0)),
        LayerContent::Adjustment(_) => Some((icons::ADJUSTMENT, 16.0)),
        _ => None,
    }
}

/// The context menu's items (`ShowContextMenu`): `None` is a separator.
fn context_items(background: bool) -> Vec<Option<(Key, &'static str)>> {
    let mut items = Vec::new();
    if background {
        items.extend([Some((s::EditorCommands_LayerFromBackground, "layer.fromBackground")), None]);
    }
    items.extend([
        Some((s::LayersPanel_LayerPropertiesEllipsis, "layer.rename")),
        Some((s::LayersPanel_BlendingOptionsEllipsis, "layer.style")),
        None,
        Some((s::LayersPanel_DuplicateLayerEllipsis, "layer.duplicate")),
        Some((s::EditorCommands_DeleteLayer, "layer.delete")),
        Some((s::LayersPanel_GroupFromLayersEllipsis, "layer.group")),
        None,
        Some((s::EditorCommands_ConvertToSmartObject, "layer.smart.convert")),
        Some((s::EditorCommands_RasterizeLayer, "layer.rasterize")),
        Some((s::EditorCommands_RasterizeLayerStyle, "layer.rasterizeStyle")),
        None,
        Some((s::EditorCommands_AddLayerMask, "layer.mask.revealAll")),
        Some((s::EditorCommands_ApplyLayerMask, "layer.mask.apply")),
        Some((s::EditorCommands_DeleteLayerMask, "layer.mask.delete")),
        Some((s::EditorCommands_CreateClippingMask, "layer.clip")),
        None,
        Some((s::EditorCommands_CopyLayerStyle, "layer.style.copy")),
        Some((s::EditorCommands_PasteLayerStyle, "layer.style.paste")),
        Some((s::EditorCommands_ClearLayerStyle, "layer.style.clear")),
        None,
        Some((s::EditorCommands_LinkUnlinkLayers, "layer.link")),
        None,
        Some((s::EditorCommands_MergeDown, "layer.mergeDown")),
        Some((s::EditorCommands_MergeVisible, "layer.mergeVisible")),
        Some((s::EditorCommands_FlattenImage, "layer.flatten")),
    ]);
    items
}

/// A text of the header (`Text`): 12px, centred.
fn label(text: impl Into<gpui::SharedString>) -> gpui::Div {
    div().flex_none().whitespace_nowrap().child(text.into())
}

/// A measuring child: `store` gets the parent's bounds each frame.
fn measure(store: Rc<Cell<Bounds<Pixels>>>) -> impl IntoElement {
    canvas(move |b, _, _| store.set(b), |_, _, _, _| {}).absolute().inset_0()
}

impl PhotoEditorWindow {
    /// `Editor.Commit(name)`: a history state recorded and the canvas redrawn.
    fn commit_layers(&mut self, name: Key, cx: &mut Context<Self>) {
        if let Some(entry) = self.active_entry() {
            entry.doc.commit(tr(name));
            entry.doc.invalidate(None);
        }
        cx.notify();
    }

    /// The opacity or fill box changed to `value` percent.
    /// Box `which`'s `text` taken as its value ([`Header::parse_text`]): emptied, or set (on the layer too).
    fn commit_box_text(&mut self, which: Percent, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        match self.layers.header.parse_text(which, text) {
            // `ValueChanged` with no value: the handler does nothing.
            Some(None) => {
                self.layers.header.set_value(which, None);
            }
            Some(Some((n, key))) => self.set_layer_percent(which, n, key, window, cx),
            None => {}
        }
    }

    /// Box `which` lost the keyboard (`OnLostFocus`): its text committed again, then its own value shown. Run at the
    /// press that takes the keyboard away, before anything else handles it, as Avalonia's focus moves within the press
    /// (GPUI blurs only at the next draw, when a canvas press may have started a stroke or picked another layer); the
    /// blur that follows finds nothing left to do.
    fn box_left(&mut self, which: Percent, window: &mut Window, cx: &mut Context<Self>) {
        let state = if which == Percent::Opacity { self.layers.opacity.clone() } else { self.layers.fill.clone() };
        let text = state.read(cx).value().to_string();
        self.commit_box_text(which, &text, window, cx);
        // The box keeps no typed text now: whatever else the press does (another layer picked) sets the header at the
        // next draw, as C#'s `SelectLayer` sets it after the commit.
        self.layers.adopt_mark = false;
        let text = self.layers.header.blur_text(which);
        state.set_text_if_changed(text, window, cx);
        cx.notify();
    }

    fn set_layer_percent(&mut self, which: Percent, value: f64, key: String, window: &mut Window, cx: &mut Context<Self>) {
        // `ValueChanged` fires when the box's value changes (from empty too), and sets the active layer's, which may not
        // be the layer the box was set for while a new type layer's text is edited; with no active layer the box keeps
        // its value and nothing else happens.
        if !self.layers.header.set_value(which, Some(key)) {
            return;
        }
        let Some(entry) = self.active_entry() else { return };
        let Some(layer) = entry.doc.active_mut() else { return };
        let field = match which {
            Percent::Opacity => &mut layer.opacity,
            Percent::Fill => &mut layer.fill_opacity,
        };
        // `(float)v / 100`: the value made a float first.
        *field = value as f32 / 100.0;
        self.commit_layers(if which == Percent::Opacity { s::LayersPanel_OpacityChange } else { s::LayersPanel_FillOpacityChange }, cx);
        // `Commit` ends in `RefreshHeader`, for the layer the header shows now (the commit shows a new type layer being
        // edited, `PanelFreeze`). It sets this box's value too, but the box keeps the text being typed in it
        // (`NumericUpDown` doesn't write the text back while the change came from it).
        let shown = self.header_layer().map(header_values);
        self.refresh_header(shown, Some(which), window, cx);
        self.layers.adopt_mark = true;
    }

    /// `RefreshHeader`'s blend and boxes for `shown` (none: they stay as they are), but box `keep`'s text.
    fn refresh_header(&mut self, shown: Option<(LayerBlendMode, f32, f32)>, keep: Option<Percent>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(texts) = self.layers.header.reset(shown) else { return };
        for (which, text) in [Percent::Opacity, Percent::Fill].into_iter().zip(texts) {
            if Some(which) == keep {
                continue;
            }
            let state = if which == Percent::Opacity { self.layers.opacity.clone() } else { self.layers.fill.clone() };
            state.set_text_if_changed(text, window, cx);
        }
    }

    /// Up and Down in a number box: the value by 1 within 0 to 100 (`Increment`).
    fn step_layer_percent(&mut self, which: Percent, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let state = if which == Percent::Opacity { self.layers.opacity.clone() } else { self.layers.fill.clone() };
        // `NumericUpDown` doesn't spin while its text isn't a value in its range (`SetValidSpinDirection`); from an empty
        // box, Up goes to its Minimum and Down to its Maximum (`OnIncrement`, `OnDecrement`).
        let text = state.read(cx).value().to_string();
        let now = if text.is_empty() {
            None
        } else {
            let Some(n) = box_value(&text) else { return };
            Some(n)
        };
        // The box spins with no active layer too (its `ValueChanged` then changes nothing).
        let next = step_value(now, up);
        let text = format!("{next}");
        state.set_text(text.clone(), window, cx);
        self.set_layer_percent(which, next, decimal_key(&text), window, cx);
    }

    /// What the header was set for, as the panel shows it now ([`HeaderMark`]). Called while the panel is drawn, when
    /// the document shows the focus the panel shows (`PanelFreeze`).
    fn header_mark(&self) -> HeaderMark {
        let dock = self.dock.layout.iter().map(|g| (g.panels.clone(), g.selected.clone(), g.collapsed)).collect();
        header_mark(self.active.map(|i| (self.docs[i].id, &self.docs[i].doc)), self.layers.hidden_row, dock, self.layers.refreshes.get())
    }

    /// `RefreshHeader` where C# would call it: when what the header was set for changed since the last frame drawn.
    fn refresh_header_if_due(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mark = self.header_mark();
        let due = !std::mem::take(&mut self.layers.adopt_mark) && self.layers.mark.as_ref() != Some(&mark);
        self.layers.mark = Some(mark);
        if due {
            let shown = self.active_doc().and_then(|d| d.active()).map(header_values);
            self.refresh_header(shown, None, window, cx);
        }
    }

    /// The panel.
    pub(crate) fn layers_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.layers.drawn = true;
        self.refresh_header_if_due(window, cx);
        if self.layers.drag.as_ref().is_some_and(|d| self.active_doc_id() != Some(d.doc)) {
            self.layers.drag = None;
        }
        let header = self.layers_header(window, cx);
        let list = self.layers_list(cx);
        let footer = self.layers_footer(cx);
        // After the list: thumbnails it replaced or no longer shows leave the GPU atlas this frame.
        if let Some(i) = self.active {
            for image in self.docs[i].thumbs.take_stale() {
                let _ = window.drop_image(image);
            }
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(div().flex_none().scaled_border_b(1.0).border_color(hsla(EDGE)).child(header))
            .child(list)
            .child(div().flex_none().scaled_border_t(1.0).border_color(hsla(EDGE)).child(footer))
            .into_any_element()
    }

    /// The header (`header`): the blend combo, Opacity and its box over Lock with its buttons, Fill and its box.
    fn layers_header(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let has_doc = self.active.is_some();
        let active = self.active_doc().and_then(|d| d.active()).map(|l| ([l.lock_transparency, l.lock_pixels, l.lock_position, l.lock_all], l.id()));
        let blend = self.blend_combo(has_doc, window, cx);
        let opacity = self.percent_box(Percent::Opacity, has_doc, window, cx);
        let fill = self.percent_box(Percent::Fill, has_doc, window, cx);
        let percent = || label("%").text_color(hsla(c::TEXT_DIM));
        // `RefreshHeader` adds the lock buttons only for an active layer, each changing the layer it was made for (the
        // panel shows the one active before a new type layer while its text is edited, `PanelFreeze`); the blend combo
        // and the boxes change the document's active layer when they change, as C#'s do.
        let locks = active.map(|(on, id)| {
            let buttons = [
                (s::LayersPanel_LockTransparentPixels, icons::LOCK_TRANSPARENCY),
                (s::LayersPanel_LockImagePixels, icons::LOCK_PIXELS),
                (s::LayersPanel_LockPosition, icons::LOCK_POSITION),
                (s::LayersPanel_LockAll, icons::LOCK),
            ];
            buttons.into_iter().enumerate().map(move |(n, (tip, key))| (n, tr(tip), key, on[n], id))
        });
        let locks = div().flex_1().min_w_0().flex().items_center().children(locks.into_iter().flatten().map(|(n, tip, key, checked, id)| {
            controls::icon_button(("pe-layer-lock", n), tip, key, 16.0, (24.0, 22.0), checked)
                .tip_styled(tip, crate::window::tooltip_style())
                .on_click(cx.listener(move |v, _, _, cx| {
                    let Some(entry) = v.active_entry() else { return };
                    let Some(layer) = entry.doc.find_layer_mut(id) else { return };
                    let field = match n {
                        0 => &mut layer.lock_transparency,
                        1 => &mut layer.lock_pixels,
                        2 => &mut layer.lock_position,
                        _ => &mut layer.lock_all,
                    };
                    *field = !*field;
                    v.commit_layers(s::LayersPanel_ChangeLayerLock, cx);
                }))
        }));
        // `StackPanel { Spacing = 5, Margin = 8,6 }` of two grids with `ColumnSpacing = 4`.
        div()
            .mx(px(8.0))
            .my(px(6.0))
            .flex()
            .flex_col()
            .gap(px(5.0))
            .when(!has_doc, |d| d.text_color(hsla(c::TEXT_DISABLED)))
            .child(div().flex().items_center().gap(px(4.0)).child(blend).child(label(tr(s::EditorCommands_OpacityColon))).child(opacity).child(percent()))
            .child(div().flex().items_center().gap(px(4.0)).child(label(tr(s::LayersPanel_LockColon))).child(locks).child(label(tr(s::PropertiesPanel_FillColon))).child(fill).child(percent()))
            .into_any_element()
    }

    /// The blend combo (`_blend`, at least 110 wide, stretched) and its list when open: the item it has selected, which
    /// is the layer's only as of the last `RefreshHeader` ([`Header`]); enabled with a document (the panel's
    /// `IsEnabled`).
    fn blend_combo(&mut self, enabled: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mode = self.layers.header.blend;
        let items = blend_items();
        let selected = mode.and_then(|m| items.iter().position(|i| *i == m));
        let text = mode.map(|m| tr(m.name_key()).to_string()).unwrap_or_default();
        let names: Vec<gpui::SharedString> = items.iter().map(|m| tr(m.name_key()).into()).collect();
        let set_open = sharex_ui::fields::by_value(cx, |v: &mut Self, open: bool, _, cx| {
            v.layers.blend_open = open;
            cx.notify();
        });
        let select: crate::combo_list::Select = Rc::new(sharex_ui::fields::by_value(cx, move |v: &mut Self, j: usize, _, cx| {
            v.layers.blend_open = false;
            if let Some(m) = blend_items().get(j).copied()
                && v.layers.header.pick(m)
            {
                v.set_blend_mode(m, cx);
            }
            cx.notify();
        }));
        let spec = crate::combo_list::Combo {
            key: "pe-layer-blend".into(),
            items: names,
            selected,
            text: text.into(),
            open: self.layers.blend_open,
            enabled,
            min_width: 110.0,
            fluent_glyph: true,
        };
        crate::combo_list::element(spec, self.layers.blend_width.clone(), set_open, select, window, cx).flex_1().min_w(px(110.0)).into_any_element()
    }

    /// The layer the header shows: the document's active one, or while a new type layer's text is edited the one that
    /// was active before it (`PanelFreeze`).
    fn header_layer(&self) -> Option<&Layer> {
        let i = self.active?;
        let doc = &self.docs[i].doc;
        match self.frozen_layers(i) {
            Some((_, Some(focus))) => focus.active.and_then(|id| doc.find_layer(id)),
            _ => doc.active(),
        }
    }

    /// A blend mode newly selected in the list, for the document's active layer as it is then
    /// (`_blend.SelectionChanged`, which fires when the item differs from the one selected, [`Header::pick`]): Pass
    /// Through is for groups only; a change is recorded, even to the mode the layer has.
    fn set_blend_mode(&mut self, mode: LayerBlendMode, cx: &mut Context<Self>) {
        let Some(entry) = self.active_entry() else { return };
        let Some(layer) = entry.doc.active_mut() else { return };
        if mode == LayerBlendMode::PassThrough && !layer.is_group() {
            return;
        }
        layer.blend_mode = mode;
        self.commit_layers(s::LayersPanel_BlendingChange, cx);
    }

    /// A number box (`DialogsNumber`): 42 wide, at least 22 high, padding 5,1; Up and Down step it.
    fn percent_box(&mut self, which: Percent, enabled: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let state = if which == Percent::Opacity { self.layers.opacity.clone() } else { self.layers.fill.clone() };
        let focus = state.read(cx).focus_handle(cx);
        sharex_ui::focus::skip_input(&state, !enabled, cx);
        // `NumericUpDown`: leaving it or Enter writes its text back, which clears its undo steps.
        sharex_ui::text_undo::number_box(&state, cx);
        let name = tr(if which == Percent::Opacity { s::EditorCommands_OpacityColon } else { s::PropertiesPanel_FillColon });
        let step = cx.listener(move |v, e: &gpui::KeyDownEvent, window, cx| {
            let up = match e.keystroke.key.as_str() {
                "up" => true,
                "down" => false,
                _ => return,
            };
            cx.stop_propagation();
            v.step_layer_percent(which, up, window, cx);
        });
        // While the box has the keyboard, a left press anywhere else in the window takes it away: the box commits first
        // ([`PhotoEditorWindow::box_left`]).
        let press_away = focus.is_focused(window).then(|| {
            let view = cx.entity().downgrade();
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    window.on_mouse_event(move |e: &gpui::MouseDownEvent, phase, window, cx| {
                        // Committed before a left press is handled; with another button the blur commits if the
                        // keyboard moves (a right press on a text box takes it in both apps).
                        if phase != gpui::DispatchPhase::Capture || e.button != MouseButton::Left || bounds.contains(&e.position) {
                            return;
                        }
                        let _ = view.update(cx, |v, cx| {
                            if !PhotoEditorWindow::dialog_open(window, cx) && !v.tools.busy {
                                v.box_left(which, window, cx);
                            }
                        });
                    });
                },
            )
            .absolute()
            .inset_0()
        });
        controls::field(&focus, window, cx)
            .id(("pe-layer-percent", which as usize))
            .relative()
            .children(press_away)
            .flex_none()
            .w(px(42.0))
            .h(px(22.0))
            .px(px(5.0))
            .overflow_hidden()
            .capture_key_down(step)
            .on_scroll(cx.listener(move |v, e: &gpui::ScrollEvent, window, cx| {
                // The wheel spins the box that has the keyboard.
                let focused = if which == Percent::Opacity { &v.layers.opacity } else { &v.layers.fill };
                if !focused.read(cx).focus_handle(cx).is_focused(window) {
                    return;
                }
                let (_, dy) = sharex_ui::wheel::notches(e.delta, e.modifiers.shift);
                if dy != 0.0 {
                    cx.stop_propagation();
                    v.step_layer_percent(which, dy > 0.0, window, cx);
                }
            }))
            .child(sharex_ui::text_menu::input(
                sharex_ui::a11y::text_input(gpui::component::input::Input::new(&state).appearance(false).px_0().h(px(20.0)).text_size(px(12.0)).disabled(!enabled), name),
                &state,
            ))
            .into_any_element()
    }

    /// The list: a row per layer, top first, groups' children under them when expanded; the drop line over it while
    /// a drag is on.
    fn layers_list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        let measured = std::mem::take(&mut *self.layers.next_rows.borrow_mut());
        *self.layers.rows.borrow_mut() = measured;
        if let Some(i) = self.active {
            let entry = &mut self.docs[i];
            let (doc, thumbs) = (&entry.doc, &mut entry.thumbs);
            let hidden = self.layers.hidden_row;
            let list: Vec<(LayerId, usize)> = doc.layer_list_top_down().into_iter().filter(|(l, _)| Some(*l) != hidden).collect();
            let shown: std::collections::HashSet<LayerId> = list.iter().map(|(l, _)| *l).collect();
            let masked: std::collections::HashSet<LayerId> = list.iter().filter(|(l, _)| doc.find_layer(*l).is_some_and(|l| l.mask.is_some())).map(|(l, _)| *l).collect();
            thumbs.retain(&shown, &masked);
            for (n, (id, depth)) in list.into_iter().enumerate() {
                if let Some(layer) = doc.find_layer(id) {
                    rows.push(layer_row(doc, thumbs, layer, n, depth, self.layers.next_rows.clone(), cx));
                }
            }
        }
        let indicator = self.drop_indicator(cx);
        let view = cx.entity().downgrade();
        let dragging = self.layers.drag.is_some();
        let scroll = self.layers.scroll.clone();
        let list = div()
            .id("pe-layers-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .bg(hsla(LIST))
            .child(div().relative().flex().flex_col().child(measure(self.layers.content.clone())).children(rows).children(indicator));
        // The `ScrollViewer`'s bar beside the rows.
        sharex_ui::scroll_bar::ScrollBarExt::vertical_scroll_bar(div().relative().flex_1().min_h_0().flex().child(list), &scroll, cx)
            // The row a press went to keeps the pointer (`Pointer.Capture`): the window's moves and release drive the drag.
            .when(dragging, |d| {
                d.child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, window, _| {
                            let (moved, released) = (view.clone(), view);
                            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                                if phase == gpui::DispatchPhase::Bubble {
                                    let _ = moved.update(cx, |v, cx| v.drag_layer(e, cx));
                                }
                            });
                            window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                                if phase == gpui::DispatchPhase::Bubble && e.button == MouseButton::Left {
                                    let _ = released.update(cx, |v, cx| v.end_layer_drag(true, window, cx));
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_0(),
                )
            })
            .into_any_element()
    }

    /// The 2px accent line where the drag would drop (`_dropIndicator`): over the row, under it, or across its
    /// middle for into a group.
    fn drop_indicator(&self, cx: &gpui::App) -> Option<AnyElement> {
        let (target, position) = self.layers.drag.as_ref()?.drop?;
        let rows = self.layers.rows.borrow();
        let (_, b) = rows.iter().find(|(id, _)| *id == target)?;
        let top = f32::from(b.origin.y - self.layers.content.get().origin.y);
        let h = f32::from(b.size.height);
        let y = match position {
            DropPosition::Above => top - 1.0,
            DropPosition::Below => top + h - 1.0,
            DropPosition::Inside => top + h / 2.0,
        };
        let accent = crate::controls::accent_border(cx);
        Some(div().absolute().left_0().top(px(y)).w(b.size.width).h(px(2.0)).bg(hsla(accent)).into_any_element())
    }

    /// A press on a row (`row.PointerPressed`): the right button selects it if it isn't and opens the menu; a double
    /// click renames it; otherwise it is selected and may be dragged.
    fn press_row(&mut self, id: LayerId, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        if e.button == MouseButton::Right {
            if !is_selected(&self.docs[i].doc, id) {
                select_layer(&mut self.docs[i].doc, id, false, false);
                // `SelectLayer`: `RefreshHeader`, then `RefreshPanelsExcept(this)`.
                self.layers.header_refreshed();
                self.panels_refreshed(crate::text_editing::Refresh::Tabs);
            }
            self.open_layer_menu(e.position, window, cx);
            cx.notify();
            return;
        }
        if e.button != MouseButton::Left {
            return;
        }
        if e.click_count >= 2 {
            self.rename_layer(Some(id), s::EditorCommands_RenameLayer, window, cx);
            return;
        }
        let m = e.modifiers;
        select_layer(&mut self.docs[i].doc, id, crate::menu_bar::ctrl_held(&m), m.shift);
        // `SelectLayer` sets the header again (`RefreshHeader`, even for the layer it showed) and ends in
        // `RefreshPanelsExcept(this)`.
        self.layers.header_refreshed();
        self.panels_refreshed(crate::text_editing::Refresh::Tabs);
        self.layers.drag = Some(LayerDrag { doc: self.docs[i].id, layer: id, start_y: f32::from(e.position.y), dragging: false, drop: None, over_trash: false });
        cx.notify();
    }

    /// `row.PointerMoved` while the press lasts: past 6px it's a drag, over the delete button or a row.
    fn drag_layer(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if e.pressed_button != Some(MouseButton::Left) {
            // `PointerCaptureLost`.
            self.layers.drag = None;
            cx.notify();
            return;
        }
        // The bounds the last layout measured.
        let (rows, trash) = (self.layers.next_rows.borrow().clone(), self.layers.trash.get());
        let Some(drag) = self.layers.drag.as_mut() else { return };
        let y = f32::from(e.position.y);
        if !drag.dragging && (y - drag.start_y).abs() < 6.0 {
            return;
        }
        drag.dragging = true;
        drag.over_trash = trash.contains(&e.position);
        drag.drop = None;
        if !drag.over_trash {
            let groups: std::collections::HashSet<LayerId> = self
                .active
                .map(|i| self.docs[i].doc.all_layers().into_iter().filter(|l| l.is_group()).map(|l| l.id()).collect())
                .unwrap_or_default();
            let drag = self.layers.drag.as_mut().expect("the drag");
            for (id, b) in rows.iter().filter(|(id, _)| *id != drag.layer) {
                let (top, bottom) = (f32::from(b.origin.y), f32::from(b.origin.y + b.size.height));
                if y < top || y > bottom {
                    continue;
                }
                let t = (y - top) / f32::from(b.size.height).max(1.0);
                drag.drop = Some((*id, drop_position(t, groups.contains(id))));
                break;
            }
        }
        cx.notify();
    }

    /// `row.PointerReleased`: a drag to the delete button deletes the selected layers (the dragged one is among
    /// them), one to a row moves the layer there.
    fn end_layer_drag(&mut self, released: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.layers.drag.take() else { return };
        cx.notify();
        if !released || !drag.dragging || self.active_doc_id() != Some(drag.doc) {
            return;
        }
        let Some(entry) = self.active_entry() else { return };
        let outcome = if drag.over_trash {
            entry.doc.delete_layers()
        } else if let Some((target, position)) = drag.drop {
            entry.doc.move_layer(drag.layer, target, position)
        } else {
            return;
        };
        self.layer_outcome(outcome, window, cx);
    }

    /// What a layer command of the core did: a message, or the canvas redrawn after the recorded state.
    fn layer_outcome(&mut self, outcome: CommandOutcome, window: &mut Window, cx: &mut Context<Self>) {
        match outcome {
            CommandOutcome::Message(key) => self.show_message(tr(key).to_string(), window, cx),
            CommandOutcome::Committed(_) => {
                if let Some(entry) = self.active_entry() {
                    entry.doc.invalidate(None);
                }
            }
            CommandOutcome::Nothing => {}
        }
        cx.notify();
    }

    /// `ShowContextMenu` at the pointer: the layer commands, each enabled as the command is.
    fn open_layer_menu(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let background = self.active_doc().and_then(|d| d.active()).is_some_and(|l| l.is_background && l.is_raster());
        let entries: Vec<FlyoutEntry> = context_items(background)
            .into_iter()
            .map(|item| match item {
                None => FlyoutEntry::Separator,
                Some((text, id)) => {
                    let enabled = self.can_execute(id);
                    FlyoutEntry::item(tr(text).to_string(), "", self.run_later(id, window)).enabled(enabled)
                }
            })
            .collect();
        self.open_flyout(at, entries, true, cx);
    }

    /// `CreateAdjustmentFlyout` under its button: the fill layers (`Execute`), then the adjustment layers by group
    /// (`NewAdjustmentLayer` itself: no `CanExecute`, text being edited stays open, #1293).
    fn open_adjustment_flyout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut entries = Vec::new();
        for (id, text) in [
            ("layer.fill.solid", s::EditorCommands_SolidColorEllipsis),
            ("layer.fill.gradient", s::EditorCommands_GradientEllipsis),
            ("layer.fill.pattern", s::EditorCommands_PatternEllipsis),
        ] {
            entries.push(FlyoutEntry::item(tr(text).to_string(), "", self.run_later(id, window)).enabled(self.can_execute(id)));
        }
        entries.push(FlyoutEntry::Separator);
        for (n, group) in crate::commands::ADJUSTMENT_LAYER_GROUPS.iter().enumerate() {
            if n > 0 {
                entries.push(FlyoutEntry::Separator);
            }
            for kind in group.iter() {
                let id = format!("layer.adjust.{}", crate::commands::kind_id(*kind));
                let enabled = self.can_execute(&id);
                entries.push(FlyoutEntry::item(format!("{}...", kind.name()), "", self.run_later_from_panel(&id, window)).enabled(enabled));
            }
        }
        let b = self.layers.adjust.get();
        self.open_flyout(gpui::point(b.origin.x, b.origin.y + b.size.height), entries, false, cx);
    }

    /// An item's action: the command runs after the menu has closed.
    pub(crate) fn run_later(&self, id: &str, window: &Window) -> impl Fn(&mut gpui::App) + 'static {
        Self::later(id, window, false)
    }

    /// [`Self::run_later`] for an item that calls its command itself ([`PhotoEditorWindow::run_from_panel`]).
    fn run_later_from_panel(&self, id: &str, window: &Window) -> impl Fn(&mut gpui::App) + 'static {
        Self::later(id, window, true)
    }

    fn later(id: &str, window: &Window, from_panel: bool) -> impl Fn(&mut gpui::App) + 'static {
        let (handle, id) = (window.window_handle(), id.to_string());
        move |cx: &mut gpui::App| {
            let id = id.clone();
            cx.defer(move |cx| {
                let _ = handle.update(cx, |root, window, cx| {
                    if let Ok(view) = root.downcast::<PhotoEditorWindow>() {
                        view.update(cx, |v, cx| if from_panel { v.run_from_panel(&id, window, cx) } else { v.execute(&id, window, cx) });
                    }
                });
            });
        }
    }

    /// Opens a menu at `at` in the dock's menu slot: a context menu, or a button's flyout (`Popup` light dismiss).
    pub(crate) fn open_flyout(&mut self, at: Point<Pixels>, entries: Vec<FlyoutEntry>, context: bool, cx: &mut Context<Self>) {
        let entries = Rc::new(entries);
        let look = if context { crate::menu_bar::context_menu_look(cx) } else { crate::menu_bar::menu_look(cx) };
        let close_view = cx.entity().downgrade();
        let menu = cx.new(move |_| {
            FlyoutMenu::new(
                "pe-layers-menu",
                move |_| entries.as_ref().clone(),
                move |_, cx| {
                    let _ = close_view.update(cx, |v, cx| {
                        v.dock.menu = None;
                        cx.notify();
                    });
                },
            )
            .look(look)
            .priority(4)
        });
        self.dock.menu = Some((at, menu));
        self.dock.menu_is_flyout = !context;
        cx.notify();
    }

    /// `RenameLayerAsync` (`layer.rename`, the active layer) or `Rename(layer)` from a double click: the prompt, then
    /// the new name recorded unless it is blank.
    pub(crate) fn rename_layer(&mut self, id: Option<LayerId>, title: Key, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.active else { return };
        let doc_id = self.docs[i].id;
        let Some(layer) = id.or(self.docs[i].doc.active_layer).and_then(|l| self.docs[i].doc.find_layer(l)) else { return };
        let (layer_id, name) = (layer.id(), layer.name.clone());
        let Some(handle) = PhotoEditorWindow::handle(window) else { return };
        crate::dialogs::prompt(
            window.window_handle(),
            tr(title).to_string(),
            tr(s::EditorCommands_NameColon).to_string(),
            name,
            move |text, cx| {
                let Some(text) = text.filter(|t| !t.trim().is_empty()) else { return };
                let _ = handle.update(cx, |v, _, cx| {
                    let Some(entry) = v.docs.iter_mut().find(|e| e.id == doc_id) else { return };
                    let Some(layer) = entry.doc.find_layer_mut(layer_id) else { return };
                    layer.name = text;
                    entry.doc.commit(tr(s::EditorCommands_RenameLayer));
                    cx.notify();
                });
            },
            cx,
        );
    }

    /// The footer (`footer`): right-aligned, 2 apart, margin 4,2.
    fn layers_footer(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let has_selection = self.active_doc().is_some_and(|d| d.has_selection());
        let over_trash = self.layers.drag.as_ref().is_some_and(|d| d.over_trash);
        let mask = if has_selection { "layer.mask.revealSelection" } else { "layer.mask.revealAll" };
        // The panel is disabled without a document (`IsEnabled = doc != null`), so its buttons show no tooltips then.
        let has_doc = self.active_doc().is_some();
        let button = |n: usize, key: &'static str, tip: Key, id: &'static str, checked: bool, cx: &mut Context<Self>| {
            let tip = tr(tip);
            // `IconButton`: `Button.icon`, padding 5, 28 by 26, a 16px icon.
            controls::icon_button(("pe-layers-button", n), tip, key, 16.0, (28.0, 26.0), checked)
                .relative()
                .map(|d| if has_doc { d.tip_styled(tip, crate::window::tooltip_style()) } else { sharex_ui::a11y::help_text(d, tip) })
                // The commands themselves, not `Execute` (#1293).
                .on_click(cx.listener(move |v, _, window, cx| v.run_from_panel(id, window, cx)))
        };
        let adjust_store = self.layers.adjust.clone();
        let adjust = controls::icon_button(("pe-layers-button", 3usize), tr(s::LayersPanel_NewFillOrAdjustmentTip), icons::ADJUSTMENT, 16.0, (28.0, 26.0), false)
            .relative()
            .map(|d| if has_doc { d.tip_styled(tr(s::LayersPanel_NewFillOrAdjustmentTip), crate::window::tooltip_style()) } else { sharex_ui::a11y::help_text(d, tr(s::LayersPanel_NewFillOrAdjustmentTip)) })
            .child(measure(adjust_store))
            .on_click(cx.listener(|v, _, window, cx| v.open_adjustment_flyout(window, cx)));
        let trash_store = self.layers.trash.clone();
        div()
            .mx(px(4.0))
            .my(px(2.0))
            .flex()
            .justify_end()
            .gap(px(2.0))
            .child(button(0, icons::LINK, s::LayersPanel_LinkTip, "layer.link", false, cx))
            .child(button(1, icons::EFFECTS, s::LayersPanel_AddLayerStyleTip, "layer.style", false, cx))
            .child(button(2, icons::MASK, s::LayersPanel_AddLayerMaskTip, mask, false, cx))
            .child(adjust)
            .child(button(4, icons::FOLDER, s::LayersPanel_NewGroupTip, "layer.newGroup", false, cx))
            .child(button(5, icons::NEW_LAYER, s::LayersPanel_NewLayerTip, "layer.new", false, cx))
            // Highlighted while a dragged layer is over it (`SetOverTrash`).
            .child(button(6, icons::TRASH, s::LayersPanel_DeleteLayerTip, "layer.delete", over_trash, cx).child(measure(trash_store)))
            .into_any_element()
    }
}

/// One row (`CreateRow`), 38 high with a line under it: the eye column, the thumbnails indented by depth, the name and
/// the badges.
fn layer_row(
    doc: &PhotoDocument,
    thumbs: &mut ThumbCache,
    layer: &Layer,
    n: usize,
    depth: usize,
    store: RowBounds,
    cx: &mut Context<PhotoEditorWindow>,
) -> AnyElement {
    let id = layer.id();
    let selected = is_selected(doc, id);
    let editing_mask = doc.editing_mask && doc.active_layer == Some(id);
    // The eye (`eye`): 28 wide with a line on its right (drawn by the row, the full height), a hand cursor; any button.
    let eye = div()
        .id(("pe-layer-eye", n))
        .flex_none()
        .w(px(28.0))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .tip_styled(tr(s::LayersPanel_ToggleVisibilityTip), crate::window::tooltip_style())
        .when(layer.visible, |d| d.child(icon(icons::EYE, 16.0, c::TEXT)))
        .on_any_mouse_down(cx.listener(move |v, e: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            let Some(entry) = v.active_entry() else { return };
            let shown = press_eye(&mut entry.doc, id, e.modifiers.alt);
            v.commit_layers(if shown { s::LayersPanel_ShowLayer } else { s::LayersPanel_HideLayer }, cx);
        }));

    // The thumbnails' `StackPanel` is as tall as its tallest child and centred in the 37 above the row's line, the
    // half pixel rounded to even as Avalonia does (26 sits 6 down, 32 sits 2); the row centres in 36, which rounds
    // the other way for 26.
    let tallest = if layer.mask.is_some() || icon_thumb(layer).is_none() { 32.0 } else { 26.0 };
    let top = ((37.0_f32 - tallest) / 2.0).round_ties_even();
    let mut thumbs_row = div()
        .flex_none()
        .self_start()
        .mt(px(top))
        .h(px(tallest))
        .ml(px(6.0 + depth as f32 * 16.0))
        .flex()
        .items_center()
        .gap(px(4.0));
    if layer.is_clipped {
        thumbs_row = thumbs_row.child(icon(icons::CLIPPING_MASK, 12.0, c::TEXT));
    }
    if let Some(group) = layer.as_group() {
        let expanded = group.expanded;
        // `Button.icon` with padding 2 round a 10px chevron.
        thumbs_row = thumbs_row.child(
            div()
                .id(("pe-layer-expander", n))
                .flex_none()
                .p(px(2.0))
                .rounded(px(3.0))
                .hover(|s| s.bg(hsla(c::HOVER)))
                .active(|s| s.bg(hsla(c::PRESSED)))
                .child(icon(if expanded { icons::CHEVRON_DOWN } else { icons::CHEVRON_RIGHT }, 10.0, c::TEXT))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |v, _, _, cx| {
                    if let Some(entry) = v.active_entry()
                        && let Some(g) = entry.doc.find_layer_mut(id).and_then(Layer::as_group_mut)
                    {
                        g.expanded = !g.expanded;
                    }
                    // The panel's own `Refresh`.
                    v.panels_refreshed(crate::text_editing::Refresh::LayersPanel);
                    cx.notify();
                })),
        );
    }
    let frame = if selected && !editing_mask { c::WHITE } else { THUMB_FRAME };
    let thumbnail = match icon_thumb(layer) {
        Some((key, size)) => div().size(px(26.0)).flex().items_center().justify_center().child(icon(key, size, c::TEXT)),
        None => {
            let image: Arc<RenderImage> = thumbs.layer(doc, layer);
            div().size(px(32.0)).scaled_border(1.0).border_color(hsla(frame)).child(img(ImageSource::Render(image)).size(px(30.0)).object_fit(ObjectFit::Contain))
        }
    };
    thumbs_row = thumbs_row.child(
        thumbnail
            .id(("pe-layer-thumb", n))
            .flex_none()
            .cursor_pointer()
            .tip_styled(tr(s::LayersPanel_LayerThumbnailTip), crate::window::tooltip_style())
            .on_mouse_down(MouseButton::Left, cx.listener(move |v, e: &MouseDownEvent, window, cx| {
                if crate::menu_bar::ctrl_held(&e.modifiers) {
                    cx.stop_propagation();
                    let mode = if e.modifiers.shift { SelectionMode::Add } else if e.modifiers.alt { SelectionMode::Subtract } else { SelectionMode::Replace };
                    let Some(entry) = v.active_entry() else { return };
                    let outcome = load_layer_transparency(&mut entry.doc, id, mode);
                    v.layer_outcome(outcome, window, cx);
                    return;
                }
                // The row hears the press too and selects the layer.
                if let Some(entry) = v.active_entry() {
                    entry.doc.editing_mask = false;
                }
            })),
    );
    if let Some(mask) = &layer.mask {
        let image = thumbs.mask(doc, layer, mask);
        thumbs_row = thumbs_row.child(icon(icons::LINK, 12.0, c::TEXT)).child(
            div()
                .id(("pe-layer-mask", n))
                .flex_none()
                .size(px(32.0))
                .scaled_border(1.0)
                .border_color(hsla(if editing_mask { c::WHITE } else { THUMB_FRAME }))
                .when(!layer.mask_enabled, |d| d.opacity(0.4))
                .tip_styled(tr(s::LayersPanel_MaskThumbnailTip), crate::window::tooltip_style())
                .child(img(ImageSource::Render(image)).size(px(30.0)).object_fit(ObjectFit::Contain))
                .on_any_mouse_down(cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let Some(entry) = v.active_entry() else { return };
                    let doc = &mut entry.doc;
                    if e.modifiers.shift {
                        let Some(layer) = doc.find_layer_mut(id) else { return };
                        layer.mask_enabled = !layer.mask_enabled;
                        let on = layer.mask_enabled;
                        v.commit_layers(if on { s::EditorCommands_EnableLayerMask } else { s::EditorCommands_DisableLayerMask }, cx);
                    } else if crate::menu_bar::ctrl_held(&e.modifiers) {
                        let Some(mask) = doc.find_layer(id).and_then(|l| l.mask.as_ref()).map(|m| m.deep_clone()) else { return };
                        doc.set_selection(Some(mask));
                        v.commit_layers(s::EditorCommands_LoadSelection, cx);
                    } else {
                        doc.active_layer = Some(id);
                        doc.editing_mask = true;
                        v.panels_refreshed(crate::text_editing::Refresh::All);
                        cx.notify();
                    }
                })),
        );
    }

    let name = div()
        .flex_1()
        .min_w_0()
        .ml(px(8.0))
        .mr(px(4.0))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_color(hsla(if selected { c::WHITE } else { NAME }))
        .when(layer.is_background, |d| d.italic())
        .when(!doc.is_effectively_visible(id), |d| d.opacity(0.55))
        .child(layer.name.clone());

    let locked = layer.lock_all || layer.lock_pixels || layer.lock_position || layer.lock_transparency;
    let background = layer.is_background && layer.is_raster();
    let lock_tip = tr(if layer.lock_all { s::LayersPanel_FullyLockedTip } else { s::LayersPanel_PartiallyLockedTip });
    let badges = div()
        .flex_none()
        .mr(px(10.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .when(layer.link_id != 0, |d| d.child(icon(icons::LINK, 12.0, c::TEXT)))
        .when(layer.style.as_ref().is_some_and(|s| s.has_any()), |d| d.child(icon(icons::EFFECTS, 12.0, c::TEXT)))
        .when(matches!(layer.content, LayerContent::SmartObject(_)), |d| d.child(icon(icons::SMART_OBJECT, 12.0, c::TEXT)))
        .when(locked, |d| {
            d.child(
                div()
                    .id(("pe-layer-lock-badge", n))
                    .tip_styled(lock_tip, crate::window::tooltip_style())
                    .child(icon(icons::LOCK, 16.0, c::TEXT))
                    // On the background layer a click makes it a normal layer (`layer.fromBackground`).
                    .when(background, |d| {
                        d.cursor_pointer().on_mouse_down(MouseButton::Left, cx.listener(move |v, _, window, cx| {
                            cx.stop_propagation();
                            if let Some(entry) = v.active_entry() {
                                select_layer(&mut entry.doc, id, false, false);
                            }
                            v.execute("layer.fromBackground", window, cx);
                        }))
                    }),
            )
        });

    let measured = canvas(move |b, _, _| store.borrow_mut().push((id, b)), |_, _, _, _| {}).absolute().inset_0();
    div()
        .id(("pe-layer-row", n))
        .relative()
        .flex_none()
        .h(px(38.0))
        .scaled_border_b(1.0)
        .border_color(hsla(ROW_LINE))
        .when(selected, |d| d.bg(hsla(ROW_SELECTED)))
        // Avalonia centres in the 37 above the line rounding halves to even (a 32 thumbnail 2 down, not 3): centring
        // in 36 gives the same rows.
        .pb(px(1.0))
        .flex()
        .items_center()
        .child(measured)
        .child(div().absolute().left(px(27.0)).top_0().w(px(1.0)).h(px(37.0)).bg(hsla(ROW_LINE)))
        .child(eye)
        .child(thumbs_row)
        .child(name)
        .child(badges)
        .on_any_mouse_down(cx.listener(move |v, e: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            v.press_row(id, e, window, cx);
        }))
        .into_any_element()
}

/// A number box's text as its value, when it is a number from 0 to 100: as a `decimal` (`ValidateValue`), so
/// `100.000000000000001` is out of range though an f64 reads it as 100.
pub(crate) fn box_value(text: &str) -> Option<f64> {
    let n = text.trim().parse::<f64>().ok().filter(|n| (0.0..=100.0).contains(n))?;
    let key = decimal_key(text);
    let (int, frac) = key.split_once('.').unwrap_or((&key, ""));
    let over = int == "100" && !frac.is_empty();
    (!key.starts_with('-') && !over).then_some(n)
}

/// A number box's text as its `decimal` value compares: plain digits with no leading zeros before the point nor
/// trailing zeros after it, so `50.0` and `050` are `50` and `50.000000000000001` isn't (an f64 can't tell it from 50).
/// Other forms (an exponent) fall back to the number as an f64 prints it.
pub(crate) fn decimal_key(text: &str) -> String {
    let t = text.trim();
    let (negative, digits) = match t.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let (int, frac) = digits.split_once('.').unwrap_or((digits, ""));
    let plain = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
    if int.is_empty() && frac.is_empty() || !plain(int) || !plain(frac) {
        return t.parse::<f64>().map(|v| format!("{v}")).unwrap_or_else(|_| t.to_string());
    }
    let int = match int.trim_start_matches('0') {
        "" => "0",
        int => int,
    };
    let frac = frac.trim_end_matches('0');
    let body = if frac.is_empty() { int.to_string() } else { format!("{int}.{frac}") };
    if negative && body != "0" { format!("-{body}") } else { body }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_box_value_compares_as_a_decimal() {
        use super::decimal_key as key;
        for (a, b) in [("50", "50.0"), ("50", "050"), ("50", " 50 "), ("0", "-0"), ("0", ".0"), ("47.4", "47.40"), ("17", "+17")] {
            assert_eq!(key(a), key(b), "{a} {b}");
        }
        for (a, b) in [("50", "50.000000000000001"), ("47", "47.4"), ("14", "14.5")] {
            assert_ne!(key(a), key(b), "{a} {b}");
        }
        assert_eq!(key("5e1"), "50");
        use super::box_value as value;
        assert_eq!(value("100"), Some(100.0));
        assert_eq!(value("100.000"), Some(100.0));
        assert_eq!(value("0"), Some(0.0));
        assert_eq!(value("-0"), Some(0.0));
        assert_eq!(value("47.4"), Some(47.4));
        for out in ["100.000000000000001", "-0.000000000000001", "101", "-1", "", " ", "abc"] {
            assert_eq!(value(out), None, "{out}");
        }
    }

    #[test]
    fn the_header_keeps_its_own_state_until_it_is_set_again() {
        // #1295. `RefreshHeader` for a layer at 50% opacity and full fill, Normal.
        let mut h = Header::default();
        assert_eq!(h.blur_text(Percent::Opacity), "", "nothing until a layer was shown");
        let normal = LayerBlendMode::Normal;
        assert_eq!(h.reset(Some((normal, 0.5, 1.0))), Some(["50".to_string(), "100".to_string()]));
        assert_eq!(h.blend, Some(normal));
        // An emptied box has no value and shows none after the blur; the layer's own value pasted in then is a change.
        assert!(h.set_value(Percent::Opacity, None));
        assert_eq!(h.blur_text(Percent::Opacity), "");
        assert!(h.set_value(Percent::Opacity, Some(decimal_key("50"))));
        assert!(!h.set_value(Percent::Opacity, Some(decimal_key("50.0"))), "the same decimal is no change");
        // Pass Through on a layer that isn't a group: picked (the handler then rejects it), it stays selected, so the
        // layer's own mode picked next is a change; picked again it isn't.
        assert!(h.pick(LayerBlendMode::PassThrough));
        assert_eq!(h.blend, Some(LayerBlendMode::PassThrough));
        assert!(h.pick(normal));
        assert!(!h.pick(normal));
        // With no active layer the header keeps what it has, so Up and Down go on from there.
        assert_eq!(h.reset(None), None);
        assert_eq!((h.blend, h.values.clone()), (Some(normal), [Some("50".to_string()), Some("100".to_string())]));
        assert_eq!(step_value(Some(50.0), false), 49.0);
        // `Math.Round` halves to even for the values set; the text after a blur is `"0"`, halves away from zero.
        assert_eq!(h.reset(Some((normal, 0.125, 0.375))), Some(["12".to_string(), "38".to_string()]));
        h.set_value(Percent::Fill, Some(decimal_key("47.5")));
        assert_eq!(h.blur_text(Percent::Fill), "48");
        h.set_value(Percent::Fill, Some(decimal_key("47.4")));
        assert_eq!(h.blur_text(Percent::Fill), "47");
    }

    #[test]
    fn a_box_commits_its_text_again_where_it_differs_from_its_value() {
        // #1297. 50.5 typed in Opacity: the value 50.5 goes to the layer, whose commit sets the box to 50 (`Math.Round`,
        // halves to even) and keeps the text, so the blur or Enter takes 50.5 again: another change.
        let o = Percent::Opacity;
        let mut h = Header::default();
        h.reset(Some((LayerBlendMode::Normal, 1.0, 1.0)));
        let typed = h.parse_text(o, "50.5");
        assert_eq!(typed, Some(Some((50.5, "50.5".to_string()))));
        assert!(h.set_value(o, Some("50.5".to_string())));
        assert_eq!(h.reset(Some((LayerBlendMode::Normal, 50.5f32 / 100.0, 1.0))).unwrap()[0], "50");
        let again = h.parse_text(o, "50.5").flatten().unwrap();
        assert!(h.set_value(o, Some(again.1)), "the text read again is a change");
        // A whole number typed is the value the commit sets: nothing more.
        h.reset(Some((LayerBlendMode::Normal, 0.47, 1.0)));
        assert_eq!(h.parse_text(o, "47"), None);
        assert!(!h.set_value(o, Some(h.parse_text(o, "47.0").flatten().unwrap().1)));
        // Text that reads as the value formatted keeps the value (`ConvertTextToValue`), as with no layer to round it.
        h.set_value(o, Some("50.4".to_string()));
        assert_eq!(h.parse_text(o, "50"), None);
        assert_eq!(h.parse_text(o, "050"), Some(Some((50.0, "50".to_string()))));
        // Empty is no value; text that isn't a number in the range leaves the value.
        assert_eq!(h.parse_text(o, ""), Some(None));
        assert_eq!(h.parse_text(o, "abc"), None);
        assert_eq!(h.parse_text(o, "101"), None);
        // An empty box: any number is its value.
        h.set_value(o, None);
        assert_eq!(h.parse_text(o, "0"), Some(Some((0.0, "0".to_string()))));
    }

    #[test]
    fn the_header_is_set_again_where_csharp_refreshes_it_not_when_the_layer_alone_changes() {
        let (mut doc, ids) = doc_with(&["a"]);
        doc.commit("New");
        let mark = |doc: &PhotoDocument, hidden: Option<LayerId>, refreshes: u64| header_mark(Some((1, doc)), hidden, Vec::new(), refreshes);
        let m0 = mark(&doc, None, 0);
        // The Layer Style dialog's live changes: no `RefreshPanels`.
        doc.find_layer_mut(ids[1]).unwrap().opacity = 0.5;
        assert_eq!(mark(&doc, None, 0), m0);
        // A step recorded, then undone: each refreshes.
        doc.commit("Opacity Change");
        let m1 = mark(&doc, None, 0);
        assert_ne!(m1, m0);
        doc.undo();
        let m2 = mark(&doc, None, 0);
        assert_ne!(m2, m1);
        // A snapshot restored where the history already is: the same place in it and the same layer ids.
        let snapshot = doc.create_snapshot(None);
        let m3 = mark(&doc, None, 0);
        doc.restore_snapshot(snapshot);
        assert_ne!(mark(&doc, None, 0), m3);
        let m4 = mark(&doc, None, 0);
        // Another layer selected, another document, the dock, any other refresh.
        select_layer(&mut doc, ids[0], false, false);
        assert_ne!(mark(&doc, None, 0), m4);
        let m5 = mark(&doc, None, 0);
        assert_ne!(header_mark(Some((2, &doc)), None, Vec::new(), 0), m5);
        assert_ne!(header_mark(Some((1, &doc)), None, vec![(vec!["layers".into()], None, false)], 0), m5);
        assert_ne!(mark(&doc, None, 1), m5);
        // A new type layer being edited, whose row the panel leaves out: no change until something refreshes.
        let layer = Layer::raster("draft", Surface::new(10, 10), PointI::default());
        let draft = layer.id();
        doc.add_layer(layer, None);
        let focus = crate::text_editing::LayerFocus::of(&doc);
        doc.active_layer = Some(ids[0]);
        doc.selected_layer_ids = [ids[0]].into_iter().collect();
        assert_eq!(mark(&doc, Some(draft), 0), m5);
        focus.swap_into(&mut doc);
        assert_ne!(mark(&doc, None, 0), m5);
    }

    /// The `RefreshPanels` calls the mark can't see, which the window counts itself (#1297).
    #[test]
    fn some_refreshes_change_nothing_the_mark_sees() {
        let (mut doc, ids) = doc_with(&["a", "b"]);
        doc.commit("New");
        let mark = |doc: &PhotoDocument| header_mark(Some((1, doc)), None, Vec::new(), 0);
        // Select Next Layer on the top layer, the only one selected, its pixels edited.
        select_layer(&mut doc, ids[2], false, false);
        let m = mark(&doc);
        doc.select_adjacent(-1);
        assert_eq!(doc.active_layer, Some(ids[2]));
        assert_eq!(mark(&doc), m);
        // Select Previous Layer on the bottom one.
        select_layer(&mut doc, ids[0], false, false);
        let m = mark(&doc);
        doc.select_adjacent(1);
        assert_eq!(mark(&doc), m);
        // Reveal All on a layer whose mask is being edited already.
        select_layer(&mut doc, ids[1], false, false);
        doc.add_mask(MaskMode::RevealAll);
        let m = mark(&doc);
        assert!(matches!(doc.add_mask(MaskMode::HideAll), CommandOutcome::Nothing));
        assert_eq!(mark(&doc), m);
        // Purge Histories where only one state is left.
        doc.history_mut().purge();
        let m = mark(&doc);
        doc.history_mut().purge();
        assert_eq!(mark(&doc), m);
    }

    #[test]
    fn up_and_down_step_by_one_within_the_range_and_from_empty_to_its_ends() {
        assert_eq!(step_value(None, true), 0.0);
        assert_eq!(step_value(None, false), 100.0);
        assert_eq!(step_value(Some(100.0), true), 100.0);
        assert_eq!(step_value(Some(0.0), false), 0.0);
        assert_eq!(step_value(Some(47.4), true), 48.4);
        for (key, text) in [("0", "0"), ("0.5", "1"), ("0.49", "0"), ("99.5", "100"), ("100", "100"), ("12", "12")] {
            assert_eq!(whole_number(key), text, "{key}");
        }
    }

    use super::*;
    use sharex_photo_editor::geometry::PointI;
    use sharex_photo_editor::surface::Surface;
    use sharex_photo_editor::commands::MaskMode;

    fn doc_with(names: &[&str]) -> (PhotoDocument, Vec<LayerId>) {
        let mut doc = PhotoDocument::new(10, 10);
        let mut ids = vec![doc.root().children()[0].id()];
        for name in names {
            let layer = Layer::raster(*name, Surface::new(10, 10), PointI::default());
            ids.push(layer.id());
            let above = doc.active_layer;
            doc.add_layer(layer, above);
        }
        (doc, ids)
    }

    #[test]
    fn a_click_selects_one_ctrl_toggles_and_shift_takes_the_range() {
        let (mut doc, ids) = doc_with(&["a", "b", "c"]);
        select_layer(&mut doc, ids[1], false, false);
        assert_eq!(doc.selected_layer_ids.len(), 1);
        select_layer(&mut doc, ids[3], false, true);
        assert!(ids[1..].iter().all(|l| doc.selected_layer_ids.contains(l)));
        assert_eq!(doc.active_layer, Some(ids[3]));
        select_layer(&mut doc, ids[2], true, false);
        assert!(!doc.selected_layer_ids.contains(&ids[2]));
        assert!(is_selected(&doc, ids[2]), "the active layer counts as selected");
        doc.editing_mask = true;
        select_layer(&mut doc, ids[0], false, false);
        assert!(!doc.editing_mask);
    }

    #[test]
    fn alt_on_the_eye_shows_only_that_layer_and_again_shows_all() {
        let (mut doc, ids) = doc_with(&["a", "b"]);
        assert!(press_eye(&mut doc, ids[1], true));
        assert!(!doc.find_layer(ids[0]).unwrap().visible && !doc.find_layer(ids[2]).unwrap().visible);
        press_eye(&mut doc, ids[1], true);
        assert!(ids.iter().all(|l| doc.find_layer(*l).unwrap().visible));
        assert!(!press_eye(&mut doc, ids[2], false));
    }

    #[test]
    fn a_drop_goes_into_a_group_only_in_its_middle() {
        assert_eq!(drop_position(0.2, true), DropPosition::Above);
        assert_eq!(drop_position(0.5, true), DropPosition::Inside);
        assert_eq!(drop_position(0.69, false), DropPosition::Below);
        assert_eq!(drop_position(0.49, false), DropPosition::Above);
    }

    #[test]
    fn the_blend_list_starts_with_pass_through() {
        let items = blend_items();
        assert_eq!(items[0], LayerBlendMode::PassThrough);
        assert_eq!(items.iter().filter(|m| **m == LayerBlendMode::PassThrough).count(), 1);
    }

    #[test]
    fn the_menu_offers_layer_from_background_only_on_the_background() {
        assert_eq!(context_items(true)[0], Some((s::EditorCommands_LayerFromBackground, "layer.fromBackground")));
        assert_eq!(context_items(false)[0], Some((s::LayersPanel_LayerPropertiesEllipsis, "layer.rename")));
    }

    #[test]
    fn a_layers_transparency_becomes_the_selection() {
        let (mut doc, ids) = doc_with(&["a"]);
        doc.commit("Open");
        let mut surface = Surface::new(10, 10);
        surface.make_mut().fill_rect(tiny_skia::Rect::from_xywh(0.0, 0.0, 5.0, 10.0).unwrap(), &tiny_skia::Paint::default(), tiny_skia::Transform::identity(), None);
        doc.find_layer_mut(ids[1]).unwrap().as_raster_mut().unwrap().surface = surface;
        load_layer_transparency(&mut doc, ids[1], SelectionMode::Replace);
        assert_eq!(doc.selection_at(1, 1), 1.0);
        assert_eq!(doc.selection_at(8, 1), 0.0);
    }
}
