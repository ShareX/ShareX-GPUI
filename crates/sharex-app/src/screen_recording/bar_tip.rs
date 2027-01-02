//! The tooltips of the two screen recorder bars: the setup bar (`ScreenRecorderBarWindow`) and the recording's own
//! (`ScreenRecordWindow`).
//!
//! C#'s tooltips are popup windows of their own. GPUI draws a tooltip inside its window, and these windows have no room
//! for one: the setup bar's is 46 high, and the recording's is cut to the bar and the region's border. So the bars keep
//! which button's tooltip is open themselves ([`BarTip`]) and place it clear of the bar:
//! - the setup bar on a popup past its window ([`above_or_below`]);
//! - the recording's in its own window, which has room around the bar for it ([`TipPlacement`]). That window is the one
//!   left out of recordings on Windows and macOS, which a popup's would not be.

use crate::actions_toolbar::Rect;
use crate::platform::{pointer_over, Pointer};
use gpui::{px, Context, Div, InteractiveElement, SharedString, Stateful, StatefulInteractiveElement, Styled, Window};
use sharex_ui::dismiss::{self, Align, Hanging};
use sharex_ui::tooltip::{self, TipOn, TooltipStyle, SHOW_DELAY};
use sharex_ui::Theme;
use std::time::{Duration, Instant};

/// Between the bar and its tooltip, as on the Actions toolbar.
pub const TIP_GAP: f32 = 4.0;
/// `ToolTip.BetweenShowDelay`'s default: this soon after one tooltip closed, the next one opens at once.
const BETWEEN_DELAY: Duration = Duration::from_millis(100);

/// Which button of a bar the pointer is on, and whether its tooltip is open.
#[derive(Debug, Default)]
pub struct BarTip {
    hovered: Option<&'static str>,
    open: bool,
    /// Counts what cancels a tooltip still waiting to open.
    epoch: u64,
    closed: Option<Instant>,
}

impl BarTip {
    /// The button the pointer is on.
    pub fn hovered(&self) -> Option<&'static str> {
        self.hovered
    }

    /// The button whose tooltip is open.
    pub fn open(&self) -> Option<&'static str> {
        self.hovered.filter(|_| self.open)
    }

    /// The pointer came to `id`, or left it. Returns how long its tooltip waits to open, with the epoch to open it in.
    fn hover(&mut self, id: &'static str, over: bool, now: Instant) -> Option<(Duration, u64)> {
        if over == (self.hovered == Some(id)) {
            return None;
        }
        self.close(now);
        self.hovered = over.then_some(id);
        let soon = self.closed.is_some_and(|closed| now.saturating_duration_since(closed) < BETWEEN_DELAY);
        over.then_some((if soon { Duration::ZERO } else { SHOW_DELAY }, self.epoch))
    }

    /// Opens the tooltip that waited since `epoch`, unless something cancelled it. Returns whether it opened.
    fn open_from(&mut self, epoch: u64) -> bool {
        let opens = self.epoch == epoch && self.hovered.is_some() && !self.open;
        self.open |= opens;
        opens
    }

    /// Closes the tooltip and cancels one waiting to open. It stays shut until the pointer comes to a button again, as
    /// Avalonia's does after a press.
    fn close(&mut self, now: Instant) {
        self.epoch += 1;
        if std::mem::take(&mut self.open) {
            self.closed = Some(now);
        }
    }

    /// Forgets the button under the pointer: the bar stopped showing it, or its tooltip, without the pointer leaving.
    pub fn forget(&mut self) {
        self.epoch += 1;
        (self.hovered, self.open) = (None, false);
    }
}

/// A bar that shows tooltips with [`tipped`].
pub trait TippedBar: Sized + 'static {
    fn bar_tip(&mut self) -> &mut BarTip;
}

/// Has the bar follow the pointer over `button`, whose element id is `id`, to open its tooltip after Avalonia's delay
/// and close it when the pointer leaves or presses. The bar draws the tooltip itself while [`BarTip::open`] is `id`.
/// `text` is the button's help text either way.
pub fn tipped<V: TippedBar>(button: Stateful<Div>, id: &'static str, text: &SharedString, cx: &Context<V>) -> Stateful<Div> {
    // Linux paints a hover where the pointer last was, so there the tooltips follow its moves.
    let stale = crate::platform::paint_hover_is_stale();
    let button = button
        .on_hover(cx.listener(move |bar, hovered: &bool, window, cx| {
            if let Some(over) = pointer_over(Pointer::Hover(*hovered), stale) {
                on_hover(bar, id, over, window, cx);
            }
        }))
        .on_mouse_move(cx.listener(move |bar, _, window, cx| {
            if stale {
                on_hover(bar, id, true, window, cx);
            }
        }))
        .capture_any_mouse_down(cx.listener(|bar, _, _, cx| {
            bar.bar_tip().close(Instant::now());
            cx.notify();
        }));
    sharex_ui::a11y::help_text(button, text.clone())
}

fn on_hover<V: TippedBar>(bar: &mut V, id: &'static str, over: bool, window: &mut Window, cx: &mut Context<V>) {
    let was_open = bar.bar_tip().open;
    let waits = bar.bar_tip().hover(id, over, Instant::now());
    if was_open != bar.bar_tip().open {
        cx.notify();
    }
    let Some((delay, epoch)) = waits else { return };
    cx.spawn_in(window, async move |this, cx| {
        cx.background_executor().timer(delay).await;
        let _ = this.update(cx, |bar, cx| {
            if bar.bar_tip().open_from(epoch) {
                cx.notify();
            }
        });
    })
    .detach();
}

/// The tooltip of a button `button_height` high, centred under it `gap` away, or over it where there is no room below:
/// a child of the button (a `relative` element), on a click-through popup past the window.
pub fn above_or_below(
    text: &SharedString,
    on: TipOn,
    centered: bool,
    button_height: f32,
    gap: f32,
    window: &mut Window,
    cx: &mut gpui::App,
) -> Div {
    let style = TooltipStyle::on(Theme::get(cx), on);
    let tip = tooltip::tip_box(text, &style, centered, window, cx);
    Hanging::below(button_height, Align::Center).gap(gap).place(tip, |placed| dismiss::beyond(gpui::deferred(placed)).with_priority(1))
}

/// Where the recording bar's tooltips go, in pixels from any one origin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TipPlacement {
    pub bar: Rect,
    /// The recorded region with its border.
    pub region: Rect,
    /// The part of the screen tooltips stay in.
    pub area: Rect,
    /// Pixels per logical pixel.
    pub scale: f32,
    /// The size the largest tooltip needs.
    pub largest: (i32, i32),
}

/// The side of the bar its tooltips are on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Above,
    Below,
    Left,
    Right,
}

impl TipPlacement {
    fn gap(&self) -> i32 {
        (TIP_GAP * self.scale).ceil() as i32
    }

    /// The side every tooltip of the bar goes on: one with room for the largest, and off the region being recorded
    /// wherever the bar is, so that a tooltip isn't recorded where the window can't be left out of it (Linux).
    fn side(&self) -> Side {
        let (bar, area, gap, (w, h)) = (self.bar, self.area, self.gap(), self.largest);
        let fits = |side: &Side| match side {
            Side::Above => bar.y - gap - h >= area.y,
            Side::Below => bar.bottom() + gap + h <= area.bottom(),
            Side::Left => bar.x - gap - w >= area.x,
            Side::Right => bar.right() + gap + w <= area.right(),
        };
        let order = if self.region.bottom() <= bar.y {
            [Side::Below, Side::Right, Side::Left, Side::Above]
        } else if self.region.y >= bar.bottom() {
            [Side::Above, Side::Right, Side::Left, Side::Below]
        } else {
            [Side::Above, Side::Below, Side::Right, Side::Left]
        };
        order.into_iter().find(fits).unwrap_or(Side::Above)
    }

    /// The tooltip of `size` for the button that starts `x` pixels into the bar and is `width` wide.
    pub fn tip(&self, (x, width): (i32, i32), (w, h): (i32, i32)) -> Rect {
        let (bar, area, gap) = (self.bar, self.area, self.gap());
        let centred = (bar.x + x + (width - w) / 2, bar.y + (bar.height - h) / 2);
        let (x, y) = match self.side() {
            Side::Above => (centred.0, bar.y - gap - h),
            Side::Below => (centred.0, bar.bottom() + gap),
            Side::Left => (bar.x - gap - w, centred.1),
            Side::Right => (bar.right() + gap, centred.1),
        };
        Rect::new(x.min(area.right() - w).max(area.x), y.min(area.bottom() - h).max(area.y), w, h)
    }
}

/// `tip` drawn at `at`, in logical pixels from its parent's top left, filling it exactly.
pub fn placed(text: &SharedString, style: &TooltipStyle, at: (f32, f32, f32, f32), window: &mut Window, cx: &gpui::App) -> Div {
    tooltip::tip_box(text, style, false, window, cx).absolute().left(px(at.0)).top(px(at.1)).w(px(at.2)).h(px(at.3))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect::new(0, 0, 1920, 1080);

    fn placement(bar: Rect, region: Rect) -> TipPlacement {
        TipPlacement { bar, region, area: SCREEN, scale: 1.0, largest: (120, 32) }
    }

    fn overlaps(a: Rect, b: Rect) -> bool {
        a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
    }

    #[test]
    fn tooltips_go_off_the_region_on_a_side_with_room() {
        let region = Rect::new(200, 200, 642, 362);
        // Under the region: below the bar, centred on the button.
        let under = placement(Rect::new(382, 565, 277, 42), region);
        assert_eq!(under.tip((195, 40), (60, 32)), Rect::new(567, 611, 60, 32));
        // Over the region: above the bar.
        let over = placement(Rect::new(382, 155, 277, 42), region);
        assert_eq!(over.tip((195, 40), (60, 32)), Rect::new(567, 119, 60, 32));
        // Under it with no room below: beside the bar, on the right, or the left at the screen's right edge.
        let low = Rect::new(382, 1030, 277, 42);
        assert_eq!(placement(low, Rect::new(200, 600, 642, 427)).tip((195, 40), (60, 32)), Rect::new(663, 1035, 60, 32));
        let corner = Rect::new(1640, 1030, 277, 42);
        assert_eq!(placement(corner, Rect::new(1278, 600, 642, 427)).tip((195, 40), (60, 32)), Rect::new(1576, 1035, 60, 32));
        // Inside a full-screen region: above the bar, 16px from the bottom, as on the reported screen.
        let inside = placement(Rect::new(821, 1022, 277, 42), SCREEN);
        assert_eq!(inside.tip((195, 40), (60, 32)), Rect::new(1006, 986, 60, 32));
    }

    #[test]
    fn a_tooltip_is_whole_on_the_screen_and_covers_neither_the_bar_nor_the_region() {
        for (w, h) in [(40, 32), (120, 32)] {
            for x in [0, 300, 1920 - 277] {
                for (y, region_y) in [(0, 45), (36, 81), (500, 100), (900, 500), (1038, 638)] {
                    let p = placement(Rect::new(x, y, 277, 42), Rect::new(x, region_y, 277, 397));
                    for button in [113, 154, 195, 236] {
                        let tip = p.tip((button, 40), (w, h));
                        let whole = tip.x >= 0 && tip.y >= 0 && tip.right() <= 1920 && tip.bottom() <= 1080;
                        assert!(whole && !overlaps(tip, p.bar) && !overlaps(tip, p.region), "{p:?} {tip:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_tooltip_opens_after_the_delay_and_closes_when_the_pointer_leaves() {
        let (mut tip, t0) = (BarTip::default(), Instant::now());
        let (delay, epoch) = tip.hover("stop", true, t0).unwrap();
        assert_eq!((delay, tip.open()), (SHOW_DELAY, None));
        // More moves on the button don't start the delay again.
        assert_eq!(tip.hover("stop", true, t0), None);
        assert!(tip.open_from(epoch));
        assert_eq!(tip.open(), Some("stop"));
        // On to the next button: it is told of the move before or after the first one hears the pointer left.
        let (delay, epoch) = tip.hover("pause", true, t0).unwrap();
        assert_eq!((delay, tip.open()), (Duration::ZERO, None));
        assert_eq!(tip.hover("stop", false, t0), None);
        assert!(tip.open_from(epoch));
        assert_eq!(tip.hover("pause", false, t0), None);
        assert_eq!(tip.open(), None);
    }

    #[test]
    fn a_press_keeps_the_tooltip_shut_until_the_pointer_comes_back() {
        let (mut tip, t0) = (BarTip::default(), Instant::now());
        let (_, epoch) = tip.hover("pause", true, t0).unwrap();
        tip.close(t0);
        assert!(!tip.open_from(epoch));
        assert_eq!(tip.hover("pause", true, t0), None);
        tip.hover("pause", false, t0);
        let (delay, epoch) = tip.hover("pause", true, t0).unwrap();
        assert!(delay == SHOW_DELAY && tip.open_from(epoch));
        // The bar stopped showing the button: it starts over when it is back.
        tip.forget();
        assert_eq!(tip.open(), None);
        assert!(tip.hover("pause", true, t0).is_some());
    }
}
