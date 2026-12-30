//! The toolbar customization dialog (`ToolbarCustomizationDialogView`): the toolbar as it will look, the palette of
//! spacers and hidden items, the hotkeys of the selected item or the width of the selected spacer, Reset, OK and
//! Cancel. Items and spacers are dragged onto the toolbar, within it and off it; a palette tile can also be double
//! clicked onto it. Delete removes the selected slot, Ctrl+Left/Right moves the selected item and Shift+Left/Right
//! changes the selected spacer's width; so do dragging a spacer's right edge on the toolbar and its width box.

use crate::toolbar_customize::{CustomizeModel, Slot};
use crate::toolbar_items::{Hotkey, ToolbarLayout, MAX_SPACER_WIDTH};
use gpui::component::input::{InputEvent, InputState};
use gpui::{
    canvas, div, prelude::FluentBuilder, px, AnyElement, App, AppContext, Context, CursorStyle, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window,
};
use sharex_annotate::{Rgba8, ToolbarItemOptions};
use sharex_l10n::{image_editor as s, tr};
use sharex_ui::dialog::footer_button;
use sharex_ui::numeric::{Decimal, NumberBox};
use sharex_ui::scroll_bar::ScrollBarExt as _;
use sharex_ui::text_undo::SetText as _;
use sharex_ui::{hsla, icon, Theme};
use std::rc::Rc;

/// Shift+Left/Right and the width box's spinner change a spacer's width by this much (`SpacerWidthKeyStep`,
/// `Increment="4"`).
const SPACER_STEP: i32 = 4;
/// A spacer slot without extra width (`BaseSpacerSlotWidth`).
const BASE_SPACER_WIDTH: f32 = 15.0;
/// The grip at a spacer's right edge (`Border.spacer-grip`): 6px wide, 6px in from the top and bottom of the slot's
/// content, with 2px corners.
const GRIP_WIDTH: f32 = 6.0;
const GRIP_INSET_Y: f32 = 6.0;
/// A toolbar slot's height and border.
const SLOT_HEIGHT: f32 = 40.0;
const SLOT_BORDER: f32 = 1.0;
/// The gap between two slots of the toolbar row (`StackPanel Spacing="1"`).
const SLOT_GAP: f32 = 1.0;
/// The padding of the strip the row sits in (`ToolbarDropArea Padding="4"`), on both sides.
const STRIP_PADDING: f32 = 4.0;
/// The width box (`SpacerWidthBox`): 116 wide; a plain `NumericUpDown` takes ShareX's `MinHeight` 40.
const WIDTH_BOX_WIDTH: f32 = 116.0;
const WIDTH_BOX_HEIGHT: f32 = 40.0;

/// The border of the place a dragged slot would drop on.
const DROP_TARGET: Rgba8 = Rgba8::rgb(0x0078D7);

/// A spacer slot's width on the mock toolbar: its content is `BaseSpacerSlotWidth` plus the spacer width
/// (`SlotWidth`), inside the button's 1px border (`Width="NaN"`, so the button sizes to its content).
fn spacer_slot_width(width: i32) -> f32 {
    BASE_SPACER_WIDTH + width as f32 + 2.0 * SLOT_BORDER
}

/// Where the grip is in a spacer slot `slot_width` wide, from the slot's top left corner, border included: left, top,
/// right and bottom. It sits against the right of the slot's content, inside the border.
fn grip_bounds(slot_width: f32) -> (f32, f32, f32, f32) {
    let right = slot_width - SLOT_BORDER;
    (right - GRIP_WIDTH, SLOT_BORDER + GRIP_INSET_Y, right, SLOT_HEIGHT - SLOT_BORDER - GRIP_INSET_Y)
}

/// A slot's width on the mock toolbar at full size: 40, 54 for the File menu (`Button.toolbar-slot.file`) and a
/// spacer's content inside its border.
fn slot_width(slot: &Slot) -> f32 {
    match slot {
        Slot::Item(id) if id == "File" => 54.0,
        Slot::Item(_) => 40.0,
        Slot::Spacer { width, .. } => spacer_slot_width(*width),
    }
}

/// The toolbar row's width at full size: every slot plus the gap between two neighbours.
fn row_width(slots: &[Slot]) -> f32 {
    slots.iter().map(slot_width).sum::<f32>() + slots.len().saturating_sub(1) as f32 * SLOT_GAP
}

/// How much the row is shrunk to fit `available_width` (`Viewbox Stretch="Uniform" StretchDirection="DownOnly"`): the
/// ratio of the space to the row when the row is wider, never more than 1, so the row is never scaled up. 1 while
/// there is no row or no measured space to fit it in.
fn row_scale(row_width: f32, available_width: f32) -> f32 {
    if row_width.is_finite() && available_width.is_finite() && row_width > 0.0 && available_width > 0.0 { (available_width / row_width).min(1.0) } else { 1.0 }
}

/// A length of the row shrunk by `scale`, cut down to a whole device pixel: GPUI rounds every length it is given to a
/// device pixel on its own, so slots rounded up would add up to more than the space the row was scaled to fit.
fn shrunk(value: f32, scale: f32) -> f32 {
    let device = sharex_ui::border::scale();
    if device > 0.0 { (value * scale * device).floor() / device } else { value * scale }
}

/// A spacer's edge being dragged (`TryStartResize` until `EndResize`): the spacer (by the item after it), the width it
/// had when the drag started, where the pointer was, and how much the row was shrunk when the drag started.
#[derive(Clone, Debug, PartialEq)]
struct SpacerResize {
    id: String,
    start_width: i32,
    start_x: f32,
    scale: f32,
}

impl SpacerResize {
    /// The width with the pointer at `x`: the start width moved by the pointer's movement divided by the scale the
    /// row was shrunk by, rounded as `Math.Round` does and kept within 0 to 96 (`ClampSpacerWidth`). The scale is the
    /// one at the start of the drag, because the row shrinks further as the spacer widens and following the live scale
    /// would make the spacer grow on its own (`TryStartResize`).
    fn width_at(&self, x: f32) -> i32 {
        let scale = if self.scale > 0.0 { f64::from(self.scale) } else { 1.0 };
        let width = (f64::from(self.start_width) + f64::from(x - self.start_x) / scale).round_ties_even();
        width.clamp(0.0, f64::from(MAX_SPACER_WIDTH)) as i32
    }

    /// `EndResize`: committed, the spacer keeps the width it was dragged to; cancelled, it goes back to the width the
    /// drag started with.
    fn end(&self, model: &mut CustomizeModel, commit: bool) {
        if !commit {
            model.set_spacer_width(&self.id, self.start_width);
        }
    }
}

/// Steps the width box up (`true`) or down, from a spinner button or a screen reader.
type StepWidth = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// The selected spacer's width box (`SpacerWidthBox`): its text, its `NumericUpDown` value, and which spacer it shows.
struct WidthBox {
    id: String,
    state: Entity<InputState>,
    number: NumberBox,
    _subscription: Subscription,
}

/// Typed text for the width box as `NumericUpDown` with `ClipValueToMinMax` and an `int` binding takes it: a number is
/// clamped to 0 to 96 and rounded to a whole width (`Convert.ToInt32` rounds to even); other text is kept as it is, for
/// the box to refuse.
fn clip_typed_width(text: &str) -> String {
    match Decimal::parse(text) {
        Some(v) => (v.to_f64().clamp(0.0, f64::from(MAX_SPACER_WIDTH)).round_ties_even() as i32).to_string(),
        None => text.to_string(),
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Selected {
    None,
    Item(String),
    /// The spacer before this item.
    Spacer(String),
}

impl Selected {
    /// The toolbar's first item, as the dialog opens.
    fn first(model: &CustomizeModel) -> Self {
        model.items.iter().find(|i| i.visible).map_or(Self::None, |i| Self::Item(i.id.clone()))
    }
}

/// What is being dragged: a slot of the toolbar (its index) or of the palette.
#[derive(Clone, Debug)]
struct DragSlot {
    slot: Slot,
    /// The item's icon, for the drag's preview.
    icon: Option<&'static str>,
    from_toolbar: Option<usize>,
}

/// What a drag shows under the pointer.
struct DragPreview(DragSlot);

impl Render for DragPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let p = Theme::get(cx).palette.clone();
        let content: AnyElement = match self.0.icon {
            Some(key) => icon(key, 20.0, p.text).into_any_element(),
            None => div().w(px(1.0)).h(px(26.0)).bg(hsla(p.separator)).into_any_element(),
        };
        div().size(px(40.0)).rounded(px(4.0)).border_1().border_color(hsla(p.accent_start)).bg(hsla(p.background_toolbar)).flex().items_center().justify_center().opacity(0.85).child(content)
    }
}

pub type SaveCallback = Rc<dyn Fn(Vec<ToolbarItemOptions>, &mut Window, &mut App)>;
pub type CancelCallback = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct ToolbarCustomizationDialog {
    model: CustomizeModel,
    selected: Selected,
    /// Which hotkey box takes the next key: primary (false) or secondary (true).
    capturing: Option<bool>,
    /// A spacer's edge being dragged.
    resizing: Option<SpacerResize>,
    /// The width the toolbar row has to fit in, as last measured; 0 until the first frame has been laid out.
    row_available: f32,
    /// How much the toolbar row is shrunk to fit (`row_scale`), as last drawn.
    row_scale: f32,
    width_box: Option<WidthBox>,
    focus: FocusHandle,
    on_save: SaveCallback,
    on_cancel: CancelCallback,
}

impl ToolbarCustomizationDialog {
    /// `layout` is the toolbar to edit and `defaults` the toolbar Reset goes back to.
    pub fn new(layout: &ToolbarLayout, defaults: &ToolbarLayout, on_save: SaveCallback, on_cancel: CancelCallback, cx: &mut Context<Self>) -> Self {
        let model = CustomizeModel::new(layout, defaults);
        let selected = Selected::first(&model);
        Self {
            model,
            selected,
            capturing: None,
            resizing: None,
            row_available: 0.0,
            row_scale: 1.0,
            width_box: None,
            focus: cx.focus_handle(),
            on_save,
            on_cancel,
        }
    }

    /// A drag of `slot`, from the toolbar's slot `from_toolbar` or the palette.
    fn drag_slot(&self, slot: &Slot, from_toolbar: Option<usize>) -> DragSlot {
        let icon = match slot {
            Slot::Item(id) => self.model.item(id).map(|i| i.icon),
            Slot::Spacer { .. } => None,
        };
        DragSlot { slot: slot.clone(), icon, from_toolbar }
    }

    fn slot_index(&self, id: &str) -> Option<usize> {
        self.model.toolbar_slots().iter().position(|s| *s == Slot::Item(id.to_string()))
    }

    fn spacer_width(&self, id: &str) -> i32 {
        self.model.item(id).map_or(0, |i| i.spacer_width)
    }

    /// A press on a spacer's grip (`TryStartResize`): selects the spacer and starts following the pointer, with the
    /// scale the row is shrunk by now. The press goes no further, so the slot neither starts a move nor takes it as a
    /// click.
    fn start_resize(&mut self, id: String, x: f32, window: &mut Window, cx: &mut Context<Self>) {
        self.resizing = Some(SpacerResize { start_width: self.spacer_width(&id), id: id.clone(), start_x: x, scale: self.row_scale });
        self.selected = Selected::Spacer(id);
        self.capturing = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn resize_to(&mut self, x: f32, cx: &mut Context<Self>) {
        if let Some(r) = &self.resizing {
            let (id, width) = (r.id.clone(), r.width_at(x));
            if self.spacer_width(&id) != width {
                self.model.set_spacer_width(&id, width);
                cx.notify();
            }
        }
    }

    /// The drag ended (`EndResize`): released, the width it was dragged to stays; cancelled (Escape, the window
    /// deactivated, as `PointerCaptureLost` does), the spacer goes back to the width it started with.
    fn end_resize(&mut self, commit: bool, cx: &mut Context<Self>) {
        if let Some(r) = self.resizing.take() {
            r.end(&mut self.model, commit);
            cx.notify();
        }
    }

    /// The width box for the spacer before `id`, made when that spacer is first shown in it.
    fn width_box_for(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.width_box.as_ref().is_some_and(|b| b.id == id) {
            return;
        }
        let width = self.spacer_width(id);
        // `SelectedSpacerItem.SpacerWidth`, an `int` whose setter clamps, read back after each change.
        let number = NumberBox::new(f64::from(width), 0.0, f64::from(MAX_SPACER_WIDTH)).read_back();
        let state = cx.new(|cx| InputState::new(window, cx).default_value(number.text()));
        // Leaving it or Enter writes its text back, which clears its undo steps.
        sharex_ui::text_undo::number_box(&state, cx);
        let subscription = cx.subscribe_in(&state, window, |this: &mut Self, state, e: &InputEvent, _, cx| match e {
            // Typing stores a number as it is typed, clipped to the range; other text stores nothing and stops the
            // spinner until the box is left or Enter is pressed.
            InputEvent::Change => {
                let text = clip_typed_width(state.read(cx).value().as_ref());
                let Some(b) = this.width_box.as_mut() else { return };
                if let Some(v) = b.number.typed(&text) {
                    let id = b.id.clone();
                    this.model.set_spacer_width(&id, v as i32);
                    let stored = this.spacer_width(&id);
                    if let Some(b) = this.width_box.as_mut() {
                        b.number.stored_here(f64::from(stored));
                    }
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                if let Some(b) = this.width_box.as_mut() {
                    b.number.entered();
                }
                cx.notify();
            }
            InputEvent::Blur => cx.notify(),
            _ => {}
        });
        self.width_box = Some(WidthBox { id: id.to_string(), state, number, _subscription: subscription });
    }

    /// A spinner button (or a screen reader's Increment or Decrement) steps the width box by 4.
    fn step_width(&mut self, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.width_box.as_mut() else { return };
        let Some((v, text)) = b.number.spin(up, Decimal::whole(i64::from(SPACER_STEP))) else { return };
        let (id, state) = (b.id.clone(), b.state.clone());
        self.model.set_spacer_width(&id, v as i32);
        let stored = self.spacer_width(&id);
        let text = self.width_box.as_mut().map_or(text.clone(), |b| b.number.spun(f64::from(stored), text));
        state.set_text(text, window, cx);
        cx.notify();
    }

    /// After the toolbar changed: a spacer that is gone is no longer selected, so Delete doesn't take the item that
    /// was before it (`UpdateSelection`).
    fn keep_selection(&mut self) {
        if let Selected::Spacer(id) = &self.selected
            && !self.model.item(id).is_some_and(|i| i.visible && i.begin_group)
        {
            self.selected = Selected::None;
        }
    }

    /// A drop at toolbar position `index` (the end when `None`).
    fn drop_on_toolbar(&mut self, drag: &DragSlot, index: Option<usize>, cx: &mut Context<Self>) {
        let index = index.unwrap_or(usize::MAX);
        match &drag.slot {
            Slot::Item(id) => {
                self.model.place_item(id, index);
                self.selected = Selected::Item(id.clone());
            }
            Slot::Spacer { line, .. } => {
                if let Some(next) = self.model.place_spacer(index, drag.from_toolbar, *line) {
                    self.selected = Selected::Spacer(next);
                }
            }
        }
        self.keep_selection();
        self.capturing = None;
        cx.notify();
    }

    /// A toolbar slot dropped on the palette leaves the toolbar.
    fn drop_on_palette(&mut self, drag: &DragSlot, cx: &mut Context<Self>) {
        if let Some(i) = drag.from_toolbar {
            self.model.remove_slot(i);
            self.keep_selection();
            cx.notify();
        }
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        // While a spacer's edge is dragged, Escape puts its width back and other keys do nothing.
        if self.resizing.is_some() {
            if k.key == "escape" {
                self.end_resize(false, cx);
            }
            cx.stop_propagation();
            return;
        }
        if let Some(secondary) = self.capturing {
            if let Selected::Item(id) = self.selected.clone() {
                if matches!(k.key.as_str(), "backspace" | "delete") {
                    self.set_hotkey(&id, secondary, String::new());
                } else if k.key == "escape" {
                    self.capturing = None;
                } else if let Some(h) = Hotkey::from_keystroke(&k.key, (&k.modifiers).into()) {
                    self.set_hotkey(&id, secondary, h.format());
                    self.capturing = None;
                }
                cx.stop_propagation();
                cx.notify();
            }
            return;
        }
        // Keys typed in the width box edit its text: Delete and the arrows there don't act on the toolbar's slots.
        if k.key != "escape" && self.width_box.as_ref().is_some_and(|b| b.state.focus_handle(cx).is_focused(window)) {
            return;
        }
        match (sharex_ui::keys::key_name(k), k.modifiers.control, k.modifiers.shift) {
            ("escape", false, false) => (self.on_cancel.clone())(window, cx),
            ("delete", false, false) => {
                let index = match &self.selected {
                    Selected::Item(id) => self.slot_index(id),
                    Selected::Spacer(id) => self.slot_index(id).and_then(|i| i.checked_sub(1)),
                    Selected::None => None,
                };
                if let Some(i) = index {
                    self.model.remove_slot(i);
                    self.keep_selection();
                    cx.notify();
                }
            }
            ("left" | "right", true, false) => {
                if let Selected::Item(id) = self.selected.clone()
                    && let Some(i) = self.slot_index(&id)
                {
                    let to = if k.key == "left" { i.saturating_sub(1) } else { i + 2 };
                    self.model.place_item(&id, to);
                    cx.notify();
                }
            }
            ("left" | "right", false, true) => {
                if let Selected::Spacer(id) = self.selected.clone() {
                    let w = self.spacer_width(&id);
                    let step = if k.key == "left" { -SPACER_STEP } else { SPACER_STEP };
                    self.model.set_spacer_width(&id, w + step);
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    fn set_hotkey(&mut self, id: &str, secondary: bool, value: String) {
        if let Some(item) = self.model.item_mut(id) {
            if secondary {
                item.secondary_hotkey = value;
            } else {
                item.hotkey = value;
            }
        }
    }

    fn toolbar_slot(&self, index: usize, slot: &Slot, scale: f32, p: &sharex_theme::Palette, cx: &mut Context<Self>) -> AnyElement {
        let hover = hsla(p.control_background_hover);
        let selected = match (slot, &self.selected) {
            (Slot::Item(id), Selected::Item(sel)) => id == sel,
            (Slot::Spacer { .. }, Selected::Spacer(sel)) => self.slot_index(sel) == Some(index + 1),
            _ => false,
        };
        let width = slot_width(slot);
        let (content, tip): (AnyElement, String) = match slot {
            Slot::Item(id) => {
                let item = self.model.item(id);
                let is_file = id == "File";
                let content = div()
                    .flex()
                    .items_center()
                    .gap(px(shrunk(4.0, scale)))
                    .children(item.map(|i| icon(i.icon, shrunk(20.0, scale), p.text)))
                    .when(is_file, |d| d.child(icon(sharex_icons::app::CHEVRON_DOWN, shrunk(10.0, scale), p.text_secondary)))
                    .into_any_element();
                (content, item.map(|i| tr(i.name).to_string()).unwrap_or_default())
            }
            Slot::Spacer { line, .. } => {
                let mark = if *line {
                    div().w(px(1.0)).h(px(shrunk(26.0, scale))).bg(hsla(p.separator))
                } else {
                    // A blank spacer has no line on the real toolbar; a dashed one here keeps it easy to find.
                    dashed_mark(shrunk(26.0, scale), p.text_secondary)
                };
                (mark.into_any_element(), tr(s::ToolbarCustomizationDialogView_SpacerToolTip).to_string())
            }
        };
        // A spacer's grip: the border colour while the pointer is over its slot, the accent while it is over the grip
        // or the spacer is being resized, and the SizeWestEast cursor.
        let group = SharedString::from(format!("toolbar-slot-{index}"));
        let grip = match (slot, self.model.toolbar_slots().get(index + 1)) {
            (Slot::Spacer { .. }, Some(Slot::Item(id))) => {
                let resizing = self.resizing.as_ref().is_some_and(|r| r.id == *id);
                let (left, top, right, bottom) = grip_bounds(width);
                let (border, accent) = (hsla(p.border), hsla(p.accent_start));
                let id = id.clone();
                Some(
                    div()
                        .id(("spacer-grip", index))
                        .absolute()
                        // Against the right of the slot's content, shrunk with the row. An absolute child is placed
                        // from inside its parent's border, so the border is taken off `grip_bounds`.
                        .right(px(0.0))
                        .top(px(shrunk(top - SLOT_BORDER, scale)))
                        .w(px(shrunk(right - left, scale)))
                        .h(px(shrunk(bottom - top, scale)))
                        .rounded(px(2.0))
                        .cursor(CursorStyle::ResizeLeftRight)
                        .when(resizing, |d| d.bg(accent))
                        .when(!resizing, |d| d.group_hover(group.clone(), move |s| s.bg(border)).hover(move |s| s.bg(accent)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                                // Handled here, the press doesn't reach the slot, so it doesn't start a move or click it.
                                cx.stop_propagation();
                                this.start_resize(id.clone(), f32::from(e.position.x), window, cx);
                            }),
                        ),
                )
            }
            _ => None,
        };
        let drag = self.drag_slot(slot, Some(index));
        let slot_c = slot.clone();
        sharex_ui::a11y::button(div().id(("toolbar-slot", index)), tip.clone())
            .group(group)
            .flex_none()
            .w(px(shrunk(width, scale)))
            .h(px(shrunk(SLOT_HEIGHT, scale)))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(shrunk(4.0, scale)))
            .border_1()
            .border_color(if selected { hsla(p.accent_start) } else { gpui::transparent_black() })
            .when(selected, |d| d.bg(hover))
            .hover(move |s| s.bg(hover))
            .cursor_pointer()
            .tooltip(move |w, cx| sharex_ui::tooltip::Tooltip::view(tip.clone().into(), w, cx))
            .child(content)
            .children(grip)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.capturing = None;
                this.selected = match &slot_c {
                    Slot::Item(id) => Selected::Item(id.clone()),
                    Slot::Spacer { .. } => match this.model.toolbar_slots().get(index + 1) {
                        Some(Slot::Item(id)) => Selected::Spacer(id.clone()),
                        _ => Selected::None,
                    },
                };
                window.focus(&this.focus, cx);
                cx.notify();
            }))
            .on_drag(drag, |d: &DragSlot, _, _, cx| cx.new(|_| DragPreview(d.clone())))
            .drag_over::<DragSlot>(move |s, _, _, _| s.border_color(hsla(DROP_TARGET)))
            .on_drop(cx.listener(move |this, d: &DragSlot, _, cx| this.drop_on_toolbar(d, Some(index), cx)))
            .into_any_element()
    }

    fn palette_tile(&self, index: usize, slot: &Slot, p: &sharex_theme::Palette, cx: &mut Context<Self>) -> AnyElement {
        let hover = hsla(p.control_background_hover);
        let (top, name): (AnyElement, String) = match slot {
            Slot::Item(id) => {
                let item = self.model.item(id);
                (item.map_or(div().into_any_element(), |i| icon(i.icon, 20.0, p.text).into_any_element()), item.map(|i| tr(i.name).to_string()).unwrap_or_default())
            }
            Slot::Spacer { line: true, .. } => (div().w(px(1.0)).h(px(24.0)).bg(hsla(p.separator)).into_any_element(), tr(s::ToolbarCustomizationDialogView_Spacer).to_string()),
            Slot::Spacer { line: false, .. } => (
                dashed_mark(24.0, p.text_secondary).into_any_element(),
                tr(s::ToolbarCustomizationDialogView_BlankSpacer).to_string(),
            ),
        };
        let selected = matches!((slot, &self.selected), (Slot::Item(id), Selected::Item(sel)) if id == sel);
        let drag = self.drag_slot(slot, None);
        let add = drag.clone();
        let slot_c = slot.clone();
        let tip: SharedString = name.clone().into();
        sharex_ui::a11y::button(div().id(("palette-slot", index)), tip.clone())
            .w(px(84.0))
            .h(px(72.0))
            .p(px(4.0))
            .flex()
            .flex_col()
            .items_center()
            .rounded(px(4.0))
            .border_1()
            .border_color(if selected { hsla(p.accent_start) } else { gpui::transparent_black() })
            .when(selected, |d| d.bg(hover))
            .hover(move |s| s.bg(hover))
            .cursor_pointer()
            .tooltip(move |w, cx| sharex_ui::tooltip::Tooltip::view(tip.clone(), w, cx))
            .child(div().h(px(30.0)).flex().items_center().justify_center().child(top))
            .child(div().text_size(px(12.0)).text_center().line_clamp(2).child(name))
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                // A double click puts the tile at the end of the toolbar (`OnPaletteTileDoubleTapped`).
                if e.click_count() >= 2 {
                    this.drop_on_toolbar(&add, None, cx);
                    return;
                }
                if let Slot::Item(id) = &slot_c {
                    this.selected = Selected::Item(id.clone());
                    this.capturing = None;
                }
                window.focus(&this.focus, cx);
                cx.notify();
            }))
            .on_drag(drag, |d: &DragSlot, _, _, cx| cx.new(|_| DragPreview(d.clone())))
            .into_any_element()
    }
}

impl Focusable for ToolbarCustomizationDialog {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ToolbarCustomizationDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        // A window that is deactivated during a drag ends it as a lost capture does: the width goes back. Done before
        // anything is built, so this frame shows it.
        if !window.is_window_active()
            && let Some(r) = self.resizing.take()
        {
            r.end(&mut self.model, false);
        }
        let p = Theme::get(cx).palette.clone();
        let caption = |text: String| div().text_size(px(12.0)).text_color(hsla(p.text_secondary)).child(sharex_ui::line_text::wrapping(text));
        let hover = hsla(p.control_background_hover);

        let toolbar_slots = self.model.toolbar_slots();
        // The row is shrunk to fit the strip when it is wider than the space, and never scaled up (C#'s `Viewbox`).
        let scale = row_scale(row_width(&toolbar_slots), self.row_available);
        self.row_scale = scale;
        let mut row = div().flex().items_center().gap(px(shrunk(SLOT_GAP, scale)));
        for (i, slot) in toolbar_slots.iter().enumerate() {
            row = row.child(self.toolbar_slot(i, slot, scale, &p, cx));
        }
        // The width of the strip's padding box, which the row has to fit in once its padding is taken off. It is
        // measured every frame, so the row follows the window when it is resized; a change asks for another frame, so
        // the row is drawn at the scale of the width it was measured against.
        let measured = cx.entity().downgrade();
        let measure = canvas(
            move |bounds, _, cx| {
                let width = f32::from(bounds.size.width) - 2.0 * STRIP_PADDING;
                let _ = measured.update(cx, |this: &mut Self, cx| {
                    if (this.row_available - width).abs() > 0.5 {
                        this.row_available = width;
                        cx.notify();
                    }
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        let body_scroll = sharex_ui::focus::keyed_scroll("toolbar-customization-body", window, cx);
        let toolbar = div()
            .id("toolbar-drop")
            .min_h(px(50.0))
            .p(px(STRIP_PADDING))
            .rounded(px(4.0))
            .border_1()
            .border_color(hsla(p.border))
            .bg(hsla(p.background_toolbar))
            // The row is shrunk to fit, so the strip has nothing to scroll.
            .flex()
            .items_center()
            .child(measure)
            .drag_over::<DragSlot>(move |s, _, _, _| s.border_color(hsla(DROP_TARGET)).bg(hover))
            .on_drop(cx.listener(|this, d: &DragSlot, _, cx| this.drop_on_toolbar(d, None, cx)))
            .child(row.flex_none());

        let palette_slots = self.model.palette_slots();
        let has_hidden = palette_slots.iter().any(|s| !s.is_spacer());
        let mut tiles = div().flex().flex_wrap().gap(px(4.0)).items_center();
        for (i, slot) in palette_slots.iter().enumerate() {
            tiles = tiles.child(self.palette_tile(i, slot, &p, cx));
        }
        if !has_hidden {
            tiles = tiles.child(caption(tr(s::ToolbarCustomizationDialogView_AllItemsOnToolbar).to_string()).mx(px(8.0)));
        }
        let palette = div()
            .id("palette-drop")
            .min_h(px(82.0))
            .p(px(4.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(hsla(p.border))
            .bg(hsla(p.background_main))
            .drag_over::<DragSlot>(move |s, _, _, _| s.border_color(hsla(DROP_TARGET)).bg(hover))
            .on_drop(cx.listener(|this, d: &DragSlot, _, cx| this.drop_on_palette(d, cx)))
            .child(tiles);

        // The selected item's hotkeys, or the selected spacer's width.
        let details_row = || div().border_t_1().border_color(hsla(p.border)).px(px(14.0)).py(px(10.0)).flex().items_center().gap(px(16.0));
        let details: Option<AnyElement> = match self.selected.clone() {
            Selected::Item(id) => self.model.item(&id).cloned().map(|item| {
                let hotkey_box = |secondary: bool, value: String, cx: &mut Context<Self>| {
                    let capturing = self.capturing == Some(secondary);
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(caption(tr(if secondary { s::ToolbarCustomizationDialogView_Secondary } else { s::ToolbarCustomizationDialogView_Primary }).to_string()))
                        .child(
                            sharex_ui::form::text_box_frame(item.hotkey_editable, &p)
                                .id(if secondary { "hotkey-secondary" } else { "hotkey-primary" })
                                .w(px(100.0))
                                .justify_center()
                                .when(capturing, |d| d.border_color(hsla(p.accent_start)))
                                .when(item.hotkey_editable, |d| {
                                    d.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| {
                                        this.capturing = Some(secondary);
                                        window.focus(&this.focus, cx);
                                        cx.notify();
                                    }))
                                })
                                .tooltip(|w, cx| sharex_ui::tooltip::Tooltip::view(tr(s::ToolbarCustomizationDialogView_ClickandpressashortcutBackspaceorDeleteclearsit).into(), w, cx))
                                .child(if item.hotkey_editable { sharex_ui::keys::shortcut_text(&value).into_owned() } else { String::new() }),
                        )
                };
                details_row()
                    .child(div().flex_1().flex().items_center().gap(px(10.0)).child(icon(item.icon, 20.0, p.text)).child(tr(item.name)))
                    .child(div().flex().gap(px(8.0)).child(hotkey_box(false, item.hotkey.clone(), cx)).child(hotkey_box(true, item.secondary_hotkey.clone(), cx)))
                    .into_any_element()
            }),
            Selected::Spacer(id) => self.model.item(&id).cloned().map(|item| {
                let name = if item.show_spacer_line { s::ToolbarCustomizationDialogView_Spacer } else { s::ToolbarCustomizationDialogView_BlankSpacer };
                let width_box = self.width_box_element(&id, window, cx);
                details_row()
                    .child(div().flex_1().child(tr(name)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(caption(tr(s::ToolbarCustomizationDialogView_SpacerWidth).to_string()))
                            .child(width_box),
                    )
                    .into_any_element()
            }),
            Selected::None => None,
        };
        if !matches!(self.selected, Selected::Spacer(_)) {
            self.width_box = None;
        }
        // While a spacer's edge is dragged the pointer is followed over the whole window and the SizeWestEast cursor
        // stays, as the view that captured the pointer has them. The listeners are there on every frame, so a release
        // that comes before the frame after the press is still seen; they act only during a drag. The first child, so
        // they run before the other elements' and can keep a drag's moves from them.
        let resizing = self.resizing.is_some();
        let view = cx.entity().downgrade();
        let resize_tracker = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                if resizing {
                    window.set_window_cursor_style(CursorStyle::ResizeLeftRight);
                }
                let moved = view.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase != gpui::DispatchPhase::Capture {
                        return;
                    }
                    let handled = moved
                        .update(cx, |this, cx| {
                            if this.resizing.is_none() {
                                return false;
                            }
                            if e.pressed_button == Some(MouseButton::Left) {
                                this.resize_to(f32::from(e.position.x), cx);
                            } else {
                                // The release never came: the drag ends where it was.
                                this.end_resize(true, cx);
                            }
                            true
                        })
                        .unwrap_or(false);
                    if handled {
                        cx.stop_propagation();
                    }
                });
                let released = view;
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase != gpui::DispatchPhase::Capture || e.button != MouseButton::Left {
                        return;
                    }
                    let handled = released
                        .update(cx, |this, cx| {
                            if this.resizing.is_none() {
                                return false;
                            }
                            this.resize_to(f32::from(e.position.x), cx);
                            this.end_resize(true, cx);
                            true
                        })
                        .unwrap_or(false);
                    if handled {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .size_full();

        let validation = self.model.validation();
        let can_save = validation.is_none();
        let on_cancel = self.on_cancel.clone();
        div()
            .id("toolbar-customization")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            // The dialog fills its window (720 x 640 in C#), in the theme font.
            .size_full()
            .font_family(Theme::get(cx).font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(Theme::get(cx).line_height))
            .text_color(hsla(p.text))
            .bg(hsla(p.background_panel))
            .border_1()
            .border_color(hsla(p.border))
            .rounded(px(4.0))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(resize_tracker)
            .child(
                div()
                    .bg(hsla(p.background_toolbar))
                    .border_b_1()
                    .border_color(hsla(p.border))
                    .px(px(14.0))
                    .py(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(div().flex_1().text_size(px(15.0)).child(tr(s::ToolbarCustomizationDialogView_CustomizeToolbar)))
                    .child(footer_button("toolbar-reset", tr(s::ToolbarCustomizationDialogView_Resettoolbartodefault), &p).min_h(px(32.0)).h(px(32.0)).px(px(10.0)).on_click(cx.listener(|this, _, _, cx| {
                        this.model.reset();
                        this.selected = Selected::first(&this.model);
                        this.capturing = None;
                        cx.notify();
                    }))),
            )
            .child(
                div()
                    .id("toolbar-customization-body")
                    .flex_1()
                    .overflow_y_scroll()
                    .track_scroll(&body_scroll)
                    .child(
                        div()
                            .m(px(14.0))
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .child(caption(tr(s::ToolbarCustomizationDialogView_DragHint).to_string()))
                            .child(toolbar)
                            .child(caption(tr(s::ToolbarCustomizationDialogView_AvailableItems).to_string()).mt(px(4.0)))
                            .child(palette),
                    )
                    // `LayoutScrollViewer`: vertical bar `Auto`, a wheel notch 50px.
                    .vertical_scroll_bar(&body_scroll, cx),
            )
            .children(details)
            .child(
                div()
                    .bg(hsla(p.background_toolbar))
                    .border_t_1()
                    .border_color(hsla(p.border))
                    .p(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(div().flex_1().text_color(hsla(Rgba8::rgb(0xE81123))).children(validation.map(sharex_ui::line_text::wrapping)))
                    .child(
                        footer_button("toolbar-ok", tr(s::ToolbarCustomizationDialogView_OK), &p)
                            .when(!can_save, |d| d.opacity(0.35))
                            .when(can_save, |d| {
                                d.on_click(cx.listener(|this, _, window, cx| {
                                    let options = this.model.finished().to_options();
                                    (this.on_save.clone())(options, window, cx);
                                }))
                            }),
                    )
                    .child(footer_button("toolbar-cancel", tr(s::ToolbarCustomizationDialogView_Cancel), &p).on_click(move |_, window, cx| on_cancel(window, cx))),
            )
    }
}

impl ToolbarCustomizationDialog {
    /// The selected spacer's width box (`SpacerWidthBox`): a `NumericUpDown` from 0 to 96 stepping by 4, its value
    /// shown as a whole number, named and tipped "Spacer width".
    fn width_box_element(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.width_box_for(id, window, cx);
        // A drag changes only the slot until it ends (`EndResize` then calls `SetSpacerWidth`), so the box keeps the
        // width the drag started with until then.
        let stored = f64::from(match &self.resizing {
            Some(r) if r.id == id => r.start_width,
            _ => self.spacer_width(id),
        });
        let Some(b) = self.width_box.as_mut() else { return div().into_any_element() };
        let state = b.state.clone();
        // Left (Tab, a click elsewhere, the window deactivated), the box shows its value; a change made elsewhere (a
        // drag, Shift+arrows) shows at once unless the box is being edited.
        let editing = window.is_window_active() && state.focus_handle(cx).is_focused(window);
        if let Some(text) = b.number.render(stored, editing)
            && state.read(cx).value().as_ref() != text
        {
            state.set_text(text, window, cx);
        }
        let (value, spin_dirs) = (b.number.value().unwrap_or(stored), (b.number.can_spin(true), b.number.can_spin(false)));
        let p = Theme::get(cx).palette.clone();
        let mut density = Theme::get(cx).density.clone();
        density.settings_number_box_height = WIDTH_BOX_HEIGHT;
        let name: SharedString = tr(s::ToolbarCustomizationDialogView_SpacerWidth).into();
        let view = cx.entity().downgrade();
        let on_step: StepWidth = Rc::new(move |up, window, cx| {
            let _ = view.update(cx, |this, cx| this.step_width(up, window, cx));
        });
        // A press on a spinner button takes the focus into the box, as Avalonia's `NumericUpDown` does.
        let press = |up: bool| {
            let (on_step, state) = (on_step.clone(), state.clone());
            move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
                state.update(cx, |s, cx| s.focus(window, cx));
                on_step(up, window, cx);
            }
        };
        let input = sharex_ui::text_menu::input(sharex_ui::a11y::text_input(sharex_ui::form::frame_input(&state), name.clone()).text_center(), &state);
        let number_box = sharex_ui::form::number_box_spin("spacer-width", true, spin_dirs, WIDTH_BOX_WIDTH, input, &state, press(true), press(false), &p, &density);
        let tip = name.clone();
        sharex_ui::a11y::RangeA11y::new(name, value, 0.0, f64::from(MAX_SPACER_WIDTH), f64::from(SPACER_STEP))
            .apply(div().id("spacer-width-number"), gpui::Role::SpinButton, on_step)
            .flex()
            .tooltip(move |w, cx| sharex_ui::tooltip::Tooltip::view(tip.clone(), w, cx))
            .child(number_box)
            .into_any_element()
    }
}

/// A vertical 1px line of 2px dashes with 3px gaps (`Line.spacer-dash`, `StrokeDashArray="2,3"`).
fn dashed_mark(height: f32, color: Rgba8) -> gpui::Div {
    let count = ((height + 3.0) / 5.0).floor() as usize;
    div().h(px(height)).flex().flex_col().gap(px(3.0)).children((0..count).map(move |_| div().w(px(1.0)).h(px(2.0)).bg(hsla(color))))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Region Capture's own items (its region shapes) aren't in the editor's default toolbar.
    #[gpui::test]
    fn dragging_a_host_item_shows_its_icon(cx: &mut gpui::TestAppContext) {
        use sharex_icons::image_editor::RECTANGLE;
        let host = crate::toolbar_items::HostItem {
            id: "Region.Rectangle",
            name: s::ToolbarCustomizationItemViewModel_Rectangle,
            icon: RECTANGLE,
            hotkey: "",
            secondary_hotkey: "",
            visible_by_default: true,
            begin_group_by_default: false,
        };
        let layout = ToolbarLayout::from_options(&[], &[host]);
        let dialog = cx.new(|cx| ToolbarCustomizationDialog::new(&layout, &layout, Rc::new(|_, _, _| {}), Rc::new(|_, _| {}), cx));
        dialog.update(cx, |d, _| {
            assert_eq!(d.drag_slot(&Slot::Item("Region.Rectangle".into()), Some(0)).icon, Some(RECTANGLE));
            assert_eq!(d.drag_slot(&Slot::Spacer { width: 0, line: true }, None).icon, None);
        });
    }

    #[test]
    fn a_spacer_slot_is_its_content_inside_a_1px_border() {
        // `SlotWidth` is 15 plus the spacer width; the button adds its border on both sides.
        assert_eq!(spacer_slot_width(0), 17.0);
        assert_eq!(spacer_slot_width(MAX_SPACER_WIDTH), 113.0);
    }

    #[test]
    fn the_grip_is_the_right_6px_of_the_content_6px_in_from_top_and_bottom() {
        // A spacer 12 wide: a slot of 29, content from 1 to 28, the grip from 22 to 28 and 7 to 33 down a 40px slot.
        assert_eq!(grip_bounds(spacer_slot_width(12)), (22.0, 7.0, 28.0, 33.0));
        // The narrowest spacer still has the whole grip inside its content.
        let (left, _, right, _) = grip_bounds(spacer_slot_width(0));
        assert_eq!((left, right), (10.0, 16.0));
    }

    #[test]
    fn the_row_is_measured_as_its_slots_and_the_gaps_between_them() {
        // File (54), a spacer of 0 (17), Select (40) and Rectangle (40), with 1px between neighbours.
        let slots = [Slot::Item("File".into()), Slot::Spacer { width: 0, line: true }, Slot::Item("Select".into()), Slot::Item("Rectangle".into())];
        assert_eq!(row_width(&slots), 54.0 + 17.0 + 40.0 + 40.0 + 3.0);
        // The default editor toolbar: 25 items, with a spacer before Select and before Crop.
        let layout = ToolbarLayout::editor(&[]);
        let model = CustomizeModel::new(&layout, &layout);
        assert_eq!(row_width(&model.toolbar_slots()), 54.0 + 24.0 * 40.0 + 2.0 * 17.0 + 26.0);
    }

    #[test]
    fn a_row_that_fits_is_not_scaled_and_a_wider_one_is_scaled_to_the_ratio() {
        // Fits: drawn at full size, and never scaled up (`StretchDirection="DownOnly"`).
        assert_eq!(row_scale(600.0, 680.0), 1.0);
        assert_eq!(row_scale(680.0, 680.0), 1.0);
        assert_eq!(row_scale(100.0, 5000.0), 1.0);
        // Too wide: the space over the row.
        assert!((row_scale(1074.0, 680.0) - 680.0 / 1074.0).abs() < 1e-6);
        assert!((row_scale(1000.0, 820.0) - 0.82).abs() < 1e-6);
        // No row or no measured space yet: drawn at full size.
        assert_eq!(row_scale(0.0, 680.0), 1.0);
        assert_eq!(row_scale(1074.0, 0.0), 1.0);
    }

    #[test]
    fn a_drag_on_a_shrunk_row_is_divided_by_its_scale() {
        // 30px at the scale of 0.82: 30 / 0.82 is 36.6, which rounds to 37.
        let r = SpacerResize { id: "Ellipse".into(), start_width: 0, start_x: 100.0, scale: 0.82 };
        assert_eq!(r.width_at(130.0), 37);
        // From a width of 20 the same drag gives 56.6, which rounds to 57; the other way it is clamped at 0.
        let r = SpacerResize { id: "Ellipse".into(), start_width: 20, start_x: 100.0, scale: 0.82 };
        assert_eq!(r.width_at(130.0), 57);
        assert_eq!(r.width_at(70.0), 0);
        // A row that fits is not scaled: a pixel of movement is a pixel of width.
        let r = SpacerResize { id: "Ellipse".into(), start_width: 20, start_x: 100.0, scale: 1.0 };
        assert_eq!(r.width_at(113.0), 33);
    }

    #[test]
    fn a_drag_moves_the_width_by_the_pointer_rounded_and_clamped() {
        let r = SpacerResize { id: "Ellipse".into(), start_width: 20, start_x: 100.0, scale: 1.0 };
        assert_eq!(r.width_at(100.0), 20);
        assert_eq!(r.width_at(113.0), 33);
        assert_eq!(r.width_at(90.0), 10);
        // `Math.Round` rounds half to even.
        assert_eq!(r.width_at(100.5), 20);
        assert_eq!(r.width_at(101.5), 22);
        // `ClampSpacerWidth`: 0 to 96.
        assert_eq!(r.width_at(0.0), 0);
        assert_eq!(r.width_at(500.0), MAX_SPACER_WIDTH);
    }

    #[test]
    fn escape_puts_back_the_width_a_drag_started_with_and_a_release_keeps_it() {
        let layout = ToolbarLayout::editor(&[]);
        let model = CustomizeModel::new(&layout, &layout);
        let id = model.items.iter().find(|i| i.visible && i.begin_group).map(|i| i.id.clone()).expect("a grouped item");
        let start = model.item(&id).map(|i| i.spacer_width).unwrap_or_default();
        let r = SpacerResize { id: id.clone(), start_width: start, start_x: 50.0, scale: 1.0 };

        let dragged = (start + 30).min(MAX_SPACER_WIDTH);
        assert_ne!(dragged, start);

        // Dragged 30px right, then Escape.
        let mut cancelled = model.clone();
        cancelled.set_spacer_width(&id, r.width_at(80.0));
        assert_eq!(cancelled.item(&id).map(|i| i.spacer_width), Some(dragged));
        r.end(&mut cancelled, false);
        assert_eq!(cancelled.item(&id).map(|i| i.spacer_width), Some(start));

        // Dragged and released: the width stays where it was dragged.
        let mut released = model;
        released.set_spacer_width(&id, r.width_at(80.0));
        r.end(&mut released, true);
        assert_eq!(released.item(&id).map(|i| i.spacer_width), Some(dragged));
    }

    #[test]
    fn typed_widths_are_clipped_to_the_range_and_rounded_to_whole_numbers() {
        assert_eq!(clip_typed_width("40"), "40");
        assert_eq!(clip_typed_width("200"), "96");
        assert_eq!(clip_typed_width("-5"), "0");
        assert_eq!(clip_typed_width("5.5"), "6");
        assert_eq!(clip_typed_width("4.5"), "4");
        // Text that is no number is left for the box to refuse; empty text leaves it without a value.
        assert_eq!(clip_typed_width("abc"), "abc");
        assert_eq!(clip_typed_width(""), "");
    }
}
