//! The compact toolbar (`CompactToolbar`): like ShareX 21's editor it is one short row, with the tool options at its end.
//! When they don't fit in the window a button at the end of the row opens them in a popup, so the toolbar stays one row
//! high (`AnnotationToolbar.InlineToolOptions`).

use crate::toolbar::{self, InlineOptions};
use crate::view::EditorView;
use gpui::{AnimationExt as _, AnyElement, AvailableSpace, Context, InteractiveElement, IntoElement, ParentElement, Styled, Window, div, px, size};
use sharex_ui::hsla;
use std::cell::Cell;
use std::rc::Rc;

/// The room the single row needs beyond its contents: the separator before the tool options and the toolbar's padding.
const EXTRA_WIDTH: f32 = 12.0;
/// The spare room it takes to go back to a single row, so a toolbar right at the limit doesn't flip back and forth.
const HYSTERESIS: f32 = 8.0;
/// The popup is this far from the toolbar.
const POPUP_GAP: f32 = 4.0;
/// The popup's border and its padding of 2, on both sides.
const POPUP_FRAME: f32 = 6.0;

/// Where the compact toolbar has the tool options.
pub struct ToolOptionsPlace {
    /// The width of the toolbar's own items, measured in the last frame.
    items_width: Rc<Cell<f32>>,
    /// The options' width, measured in this frame.
    options_width: f32,
    fit: bool,
    /// The popup with the options that don't fit is open.
    pub open: bool,
}

impl Default for ToolOptionsPlace {
    fn default() -> Self {
        Self { items_width: Rc::default(), options_width: 0.0, fit: true, open: false }
    }
}

/// Whether the tool options fit at the end of the row (`CheckInlineToolOptionsFit`); `fit` is whether they did before.
fn options_fit(fit: bool, items: f32, options: f32, available: f32) -> bool {
    items + options + EXTRA_WIDTH + if fit { 0.0 } else { HYSTERESIS } <= available
}

impl EditorView {
    /// Finds out where the compact toolbar shows the tool options now, for [`toolbar::main_toolbar`].
    pub(crate) fn place_tool_options(&mut self, window: &mut Window, cx: &mut Context<Self>) -> InlineOptions {
        let row = toolbar::options_row(self, false, window, cx);
        let place = &mut self.tool_options;
        // Without options there is nothing to measure: the place is kept for the next tool.
        let Some(row) = row else {
            place.open = false;
            return InlineOptions { items_width: place.items_width.clone(), overflow: None };
        };
        let unlimited = size(AvailableSpace::MaxContent, AvailableSpace::MaxContent);
        place.options_width = f32::from(row.into_any_element().layout_as_root(unlimited, window, cx).width);
        place.fit = options_fit(place.fit, place.items_width.get(), place.options_width, f32::from(window.viewport_size().width));
        place.open &= !place.fit;
        InlineOptions { items_width: place.items_width.clone(), overflow: (!place.fit).then_some(place.open) }
    }

    /// Opens or closes the popup with the tool options (`OnToolOptionsOverflowClick`).
    pub(crate) fn flip_tool_options(&mut self, cx: &mut Context<Self>) {
        self.tool_options.open = !self.tool_options.open;
        cx.notify();
    }

    /// The open popup with the tool options (`ToolOptionsOverflowPopup`): centred under the toolbar, or over it where
    /// the window has no room below. It is not a layer of its own, as the options have popups themselves. A press
    /// beside it only closes it (`IsLightDismissEnabled`).
    pub(crate) fn tool_options_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.tool_options.open {
            return None;
        }
        let bar = self.top_toolbar.bounds.get()?;
        let row = toolbar::options_row(self, false, window, cx)?;
        let p = sharex_ui::Theme::get(cx).palette.clone();
        let viewport = window.viewport_size();
        let drawn = self.top_toolbar.drawn.get();
        let width = (self.tool_options.options_width + POPUP_FRAME).min(f32::from(viewport.width));
        let height = toolbar::ToolbarHost::toolbar_metrics(self).button() + POPUP_FRAME;
        let left = (f32::from(bar.center().x) + drawn.x - width / 2.0).clamp(0.0, f32::from(viewport.width) - width);
        let below = f32::from(bar.bottom()) + drawn.y + POPUP_GAP;
        let top = if below + height <= f32::from(viewport.height) { below } else { f32::from(bar.top()) + drawn.y - POPUP_GAP - height };
        let panel = div()
            .id("tool-options-popup")
            .absolute()
            .left(px(left))
            .w(px(width))
            .occlude()
            .bg(hsla(p.background_toolbar))
            .border_1()
            .border_color(hsla(p.border))
            .rounded(px(3.0))
            .p(px(2.0))
            .child(toolbar::scrolling_row("tool-options-row", row, window, cx))
            .with_animation("tool-options-open", gpui::Animation::new(std::time::Duration::from_millis(180)).with_easing(gpui::ease_out_quint()), move |d, t| {
                d.top(px(top - 8.0 + 8.0 * t)).opacity(t)
            });
        let close = cx.listener(|this: &mut Self, _: &gpui::MouseDownEvent, _, cx| {
            this.tool_options.open = false;
            cx.stop_propagation();
            cx.notify();
        });
        Some(div().absolute().inset_0().child(div().id("tool-options-dismiss").absolute().inset_0().occlude().on_any_mouse_down(close)).child(panel).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_options_leave_the_row_when_they_do_not_fit_and_need_spare_room_to_return() {
        assert!(options_fit(true, 500.0, 288.0, 800.0));
        assert!(!options_fit(true, 500.0, 289.0, 800.0));
        assert!(!options_fit(false, 500.0, 288.0, 800.0));
        assert!(options_fit(false, 500.0, 280.0, 800.0));
    }
}
