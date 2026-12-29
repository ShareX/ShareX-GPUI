//! The vertical scroll bar of a scroll viewer, drawn like Fluent's `ScrollBar` (`Avalonia.Themes.Fluent` 12.1.6,
//! `Controls/ScrollBar.xaml`, with `ScrollViewer.AllowAutoHide` from `ThemeOptions.AlwaysExpandScrollBars`).
//!
//! While the content overflows, the bar shows a thin collapsed thumb: the 16px thumb scaled to 2px
//! (`scaleX(0.125)` at its far edge) and moved 2px in from the edge (`translateX(-2px)`). Half a second after the
//! pointer enters the 16px bar it expands: the track fades in, the thumb grows to the full 16px and the arrow
//! buttons appear at both ends, each over 0.1s. Two seconds after the pointer leaves (and any drag ends) it
//! collapses again. The bar overlays the content's edge. With "Always expand scroll bars" on, it stays expanded and
//! takes a 16px column next to the content instead ([`ScrollBarExt::vertical_scroll_bar`] keeps that space).
//!
//! The thumb drags, the track pages by the viewport, the arrow buttons step 16px, and a held track or button repeats
//! like a `RepeatButton` (after 300ms, every 100ms) while the pointer stays on it. GPUI Kit's scroll bar can't widen
//! when the pointer is on the bar rather than the thumb, nor draw the arrow buttons, so this draws its own.
//!
//! A right click anywhere on the bar, collapsed or expanded, opens its `ContextFlyout` at the pointer when the button
//! is released ([`MENU`]).
//!
//! A wheel notch over the viewer scrolls it 50px (`WHEEL_STEP`) at the system's default of 3 lines a notch, as
//! `ScrollContentPresenter` does, where GPUI scrolls three of its lines (about 78px), and further or less as the
//! system's setting is (`notch_step`); touchpad scrolling stays GPUI's (`wheel_offset`). The innermost viewer the notch
//! moves takes it, and one that can't passes it on to the viewers around it (`chain`). A viewer whose C# bar is hidden
//! (a menu flyout, a tool bar) gets the same step without the bar ([`ScrollBar::wheel_only`], [`ScrollBarExt::wheel_step`]);
//! every scroll viewer has one or the other (`tests/wheel_step_everywhere.rs`).

use crate::layout_round::{device_px, device_stroke};
use crate::flyout::{FlyoutEntry, FlyoutMenu};
use crate::Theme;
use gpui::component::scroll::ScrollbarHandle;
use gpui::{
    fill, point, px, size, AnyElement, App, AppContext as _, AvailableSpace, Bounds, Context, CursorStyle, DefiniteLength, Element, ElementId,
    Entity, Global, GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, InteractiveElement, IntoElement, LayoutId, MouseButton,
    Modifiers, MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, ScrollDelta, ScrollEvent, Styled, Task,
    WeakEntity, Window,
};
use sharex_l10n::{ui as a, tr};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// `ScrollBarSize`: the bar's thickness, the arrow buttons' size and the shortest thumb.
pub const SIZE: f32 = 16.0;
/// `VerticalSmallScrollThumbScaleTransform`: the collapsed thumb is `scaleX(0.125) translateX(-2px)` of the full one.
const COLLAPSED_SCALE: f32 = 0.125;
const COLLAPSED_SHIFT: f32 = 2.0;
/// `ScrollViewer.DefaultSmallChange`: one arrow button step.
pub const SMALL_CHANGE: f32 = 16.0;
/// `ScrollBar.ShowDelay` and `HideDelay`.
pub const SHOW_DELAY: Duration = Duration::from_millis(500);
pub const HIDE_DELAY: Duration = Duration::from_secs(2);
/// The thumb's `TransformOperationsTransition` and the track's and buttons' `DoubleTransition` on opacity.
pub const TRANSITION: Duration = Duration::from_millis(100);
/// `RepeatButton.Delay` and `Interval`.
pub const REPEAT_DELAY: Duration = Duration::from_millis(300);
pub const REPEAT_INTERVAL: Duration = Duration::from_millis(100);
/// `ScrollContentPresenter.OnPointerWheelChanged`: a wheel notch scrolls content that isn't `ILogicalScrollable` 50px.
pub(crate) const WHEEL_STEP: f32 = 50.0;

/// How far a wheel notch scrolls a viewer `viewport` px long on an axis where the system scrolls `amount` lines (or
/// characters, sideways) a notch, as GPUI reads it ([`crate::sys::wheel_amounts`]): [`WHEEL_STEP`] at the platform's
/// default ([`crate::sys::DEFAULT_WHEEL_AMOUNT`]) and in proportion to the setting, so Windows' 6 lines to scroll at a
/// time scroll twice as far. Avalonia steps 50px whatever the setting, which left it without effect. "One screen at
/// a time" (`WHEEL_PAGESCROLL`, which GPUI passes on as `u32::MAX` lines) scrolls a viewport.
pub(crate) fn notch_step(amount: f32, viewport: f32) -> f32 {
    if amount >= u32::MAX as f32 { viewport.max(0.0) } else { WHEEL_STEP * amount.max(0.0) / crate::sys::DEFAULT_WHEEL_AMOUNT }
}

/// A wheel step in notches as Avalonia's `Delta` counts them (positive up and left), from GPUI's `delta` with Shift held
/// or not, and `amounts` lines and characters GPUI scrolls per notch ([`crate::wheel::notches_with`]). `None` for a
/// touchpad's pixels, which stay GPUI's, and when the system scrolls neither lines nor characters per notch (Windows'
/// settings 0, where GPUI scrolls nothing either). An axis whose amount is 0 gets no step from GPUI, so it stays 0.
pub(crate) fn wheel_notches(delta: ScrollDelta, shift: bool, amounts: (f32, f32)) -> Option<(f64, f64)> {
    match delta {
        ScrollDelta::Lines(_) if amounts.0 > 0.0 || amounts.1 > 0.0 => Some(crate::wheel::notches_with(delta, shift, amounts)),
        _ => None,
    }
}

/// Where a scroll viewer goes after a wheel step of `notches` ([`wheel_notches`]), from `offset` (GPUI's, 0 or less on
/// each axis) when it scrolls at most `max` px each way (0 on an axis it doesn't scroll): `step` px a notch on each
/// axis ([`notch_step`]), clamped to the content, as `ScrollContentPresenter` does. With Shift alone and no sideways
/// step, the step goes sideways. `None` when the offset doesn't change: Avalonia leaves the event unhandled then, so
/// the viewer around it scrolls instead (scroll chaining).
pub(crate) fn wheel_offset(offset: (f32, f32), notches: (f64, f64), shift_only: bool, max: (f32, f32), step: (f32, f32)) -> Option<(f32, f32)> {
    let (dx, dy) = if shift_only && notches.0 == 0.0 { (notches.1, notches.0) } else { notches };
    let axis = |offset: f32, d: f64, max: f32, step: f32| {
        if max > 0.0 { (offset + d as f32 * step).clamp(-max, 0.0) } else { offset }
    };
    let next = (axis(offset.0, dx, max.0, step.0), axis(offset.1, dy, max.1, step.1));
    (next != offset).then_some(next)
}

/// Whether a viewer moved from `before` to `after` the way GPUI's own wheel step `delta` moves it (GPUI adds the step to
/// the offset, on the axis it scrolls), rather than by a handler of its own. Each axis follows its own step; a viewer
/// that scrolls one way only takes the other axis' step when its own is 0.
fn moved_by_gpui(before: Point<Pixels>, after: Point<Pixels>, delta: Point<f32>) -> bool {
    let follows = |b: Pixels, a: Pixels, own: f32, other: f32| {
        let moved = f32::from(a - b);
        let toward = if own != 0.0 { own } else { other };
        moved == 0.0 || (toward != 0.0 && moved.signum() == toward.signum())
    };
    before != after && follows(before.x, after.x, delta.x, delta.y) && follows(before.y, after.y, delta.y, delta.x)
}

/// A viewer a wheel step may move, as [`settle_wheel`] finds it once GPUI has handed the step out.
#[derive(Clone, Copy, Debug)]
struct Offer {
    /// GPUI moved it by its own step ([`moved_by_gpui`]).
    moved: bool,
    /// The pointer is over it, and no layer drawn after it (a dialog, a popup's dismiss layer) covers it.
    under_pointer: bool,
    /// Its offset before GPUI's step.
    before: (f32, f32),
    /// How far it scrolls each way (0 on an axis it doesn't scroll).
    max: (f32, f32),
    /// How far a notch scrolls it each way ([`notch_step`]).
    step: (f32, f32),
}

/// Where each of `offers` (innermost first) goes for a wheel step of `notches`: the offset to set, or `None` to leave it.
/// The innermost viewer Avalonia's step moves takes it ([`wheel_offset`]) and the ones GPUI moved around it go back
/// (scroll chaining). A viewer GPUI moved that Avalonia's step doesn't move leaves the event unhandled in Avalonia, so
/// it passes the step on: from there, the viewers under the pointer are offered it too, also where a control inside
/// kept GPUI's step from them (a text area that scrolled sideways for Ctrl+Shift, which Avalonia keeps vertical).
/// `passed_on` starts the event passed on, when a text box under the pointer may have kept GPUI's step without moving
/// ([`pass_on_wheel`]).
fn chain(offers: &[Offer], notches: (f64, f64), shift_only: bool, passed_on: bool) -> Vec<Option<(f32, f32)>> {
    let (mut taken, mut passed_on) = (false, passed_on);
    offers
        .iter()
        .map(|o| {
            if !o.moved && !(passed_on && o.under_pointer) {
                // Not under the pointer, kept by a control inside, or moved by a wheel handler of the viewer's own.
                return None;
            }
            let next = if taken { None } else { wheel_offset(o.before, notches, shift_only, o.max, o.step) };
            passed_on |= o.moved && !taken && next.is_none();
            taken |= next.is_some();
            next.or(o.moved.then_some(o.before))
        })
        .collect()
}

/// The parts of the bar along its length, as the template arranges them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// `PART_LineUpButton`.
    LineBack,
    /// `PART_PageUpButton`, the track before the thumb.
    PageBack,
    Thumb,
    /// `PART_PageDownButton`, the track after the thumb.
    PageForward,
    /// `PART_LineDownButton`.
    LineForward,
}

/// Where the thumb is along a bar of `len` logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub len: f32,
    pub viewport: f32,
    pub extent: f32,
    /// How far the content is scrolled, 0 to `extent - viewport`.
    pub offset: f32,
    /// The thumb's start from the bar's start and its length, or none when it doesn't fit the track (`Track` hides
    /// it then).
    pub thumb: Option<(f32, f32)>,
}

impl Geometry {
    /// The bar of a viewport `viewport` long showing content `extent` long, scrolled by `offset`; none when the
    /// content fits (`ScrollBarVisibility.Auto`). The track lies between the arrow buttons, which keep their space
    /// while hidden; the thumb is the viewport's share of it, at least [`SIZE`] (`Track.ArrangeOverride`).
    pub fn new(len: f32, viewport: f32, extent: f32, offset: f32) -> Option<Geometry> {
        if extent <= viewport || viewport <= 0.0 {
            return None;
        }
        let range = extent - viewport;
        let offset = offset.clamp(0.0, range);
        let track = (len - 2.0 * SIZE).max(0.0);
        let thumb_len = (track * viewport / extent).max(SIZE);
        let thumb = (thumb_len <= track).then(|| (SIZE + (track - thumb_len) * offset / range, thumb_len));
        Some(Geometry { len, viewport, extent, offset, thumb })
    }

    fn range(&self) -> f32 {
        self.extent - self.viewport
    }

    /// The part at `along` from the bar's start and `across` from its near edge (the left of a vertical bar), with
    /// the bar `expansion` of the way from collapsed (0) to expanded (1). Beside a collapsed thumb is nothing: the
    /// thumb is hit where it is drawn, and the track buttons end at it.
    pub fn part_at(&self, along: f32, across: f32, expansion: f32) -> Option<Part> {
        if !(0.0..self.len).contains(&along) || !(0.0..SIZE).contains(&across) {
            return None;
        }
        if along < SIZE {
            return Some(Part::LineBack);
        }
        if along >= self.len - SIZE {
            return Some(Part::LineForward);
        }
        let (start, len) = self.thumb?;
        if along < start {
            Some(Part::PageBack)
        } else if along < start + len {
            let (near, far) = thumb_across(expansion);
            (near..far).contains(&across).then_some(Part::Thumb)
        } else {
            Some(Part::PageForward)
        }
    }

    /// The offset after the thumb, pressed at `offset`, moved `moved` pixels along the bar.
    pub fn drag(&self, offset: f32, moved: f32) -> f32 {
        let Some((_, len)) = self.thumb else { return offset };
        let travel = self.len - 2.0 * SIZE - len;
        if travel <= 0.0 {
            return offset;
        }
        (offset + moved * self.range() / travel).clamp(0.0, self.range())
    }

    /// The offset after one click of `part` at `offset`: a line is [`SMALL_CHANGE`], a page the viewport.
    pub fn step(&self, part: Part, offset: f32) -> f32 {
        let (line, page) = (SMALL_CHANGE, self.viewport);
        let delta = match part {
            Part::LineBack => -line,
            Part::LineForward => line,
            Part::PageBack => -page,
            Part::PageForward => page,
            Part::Thumb => 0.0,
        };
        (offset + delta).clamp(0.0, self.range())
    }

    /// The offset after the menu's `command`, the menu having been opened `along` from the bar's start; none when it
    /// leaves the offset alone.
    pub fn command(&self, command: Command, along: f32) -> Option<f32> {
        let part = match command {
            Command::ScrollHere => return self.scroll_here(along),
            Command::Home => return Some(0.0),
            Command::End => return Some(self.range()),
            Command::PageBack => Part::PageBack,
            Command::PageForward => Part::PageForward,
            Command::LineBack => Part::LineBack,
            Command::LineForward => Part::LineForward,
        };
        Some(self.step(part, self.offset))
    }

    /// `ScrollBar.ScrollHere`: the point's share of the range, as its distance from the bar's start over the track's
    /// length. Avalonia measures the point from the bar's start, arrow button included, but divides by the track
    /// between the buttons, so the content goes a button's share further than the point would put the thumb (checked
    /// in the C# app: 141px down a 462px bar scrolls to 141/430 of the range). Nothing when the thumb fills the track;
    /// a hidden thumb counts as none.
    fn scroll_here(&self, along: f32) -> Option<f32> {
        let track = self.len - 2.0 * SIZE;
        let thumb = self.thumb.map_or(0.0, |(_, len)| len);
        (track > thumb).then(|| (self.range() * along / track).clamp(0.0, self.range()))
    }
}

/// An entry of the bar's context menu: the `ScrollBar` method its `MenuItem` binds as its command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// `ScrollHere`: to the point that was right-clicked.
    ScrollHere,
    /// `ScrollToHome` (Top, Left Edge) and `ScrollToEnd` (Bottom, Right Edge).
    Home,
    End,
    /// `PageUp`/`PageLeft` and `PageDown`/`PageRight`: a viewport.
    PageBack,
    PageForward,
    /// `LineUp`/`LineLeft` and `LineDown`/`LineRight` (Scroll Up, Scroll Left...): [`SMALL_CHANGE`].
    LineBack,
    LineForward,
}

/// The rows of `VerticalScrollBarContextFlyout` and `HorizontalScrollBarContextFlyout`, `None` for a separator. The
/// commands are plain methods, so no entry is ever disabled, not even Page Up at the top.
pub const MENU: [Option<Command>; 10] = [
    Some(Command::ScrollHere),
    None,
    Some(Command::Home),
    Some(Command::End),
    None,
    Some(Command::PageBack),
    Some(Command::PageForward),
    None,
    Some(Command::LineBack),
    Some(Command::LineForward),
];

impl Command {
    /// The header: Avalonia's `StringScrollBar*` text for this bar's orientation.
    pub fn label(self, orientation: Orientation) -> sharex_l10n::Key {
        let vertical = orientation == Orientation::Vertical;
        match self {
            Command::ScrollHere => a::StringScrollBarScrollHere,
            Command::Home if vertical => a::StringScrollBarTop,
            Command::Home => a::StringScrollBarLeftEdge,
            Command::End if vertical => a::StringScrollBarBottom,
            Command::End => a::StringScrollBarRightEdge,
            Command::PageBack if vertical => a::StringScrollBarPageUp,
            Command::PageBack => a::StringScrollBarPageLeft,
            Command::PageForward if vertical => a::StringScrollBarPageDown,
            Command::PageForward => a::StringScrollBarPageRight,
            Command::LineBack if vertical => a::StringScrollBarScrollUp,
            Command::LineBack => a::StringScrollBarScrollLeft,
            Command::LineForward if vertical => a::StringScrollBarScrollDown,
            Command::LineForward => a::StringScrollBarScrollRight,
        }
    }
}

/// The thumb's near and far edges across the bar, from the bar's near edge, `expansion` of the way from collapsed to
/// expanded: the 16px thumb is scaled from its far edge and moved in, both interpolated as the transition does.
pub fn thumb_across(expansion: f32) -> (f32, f32) {
    let t = expansion.clamp(0.0, 1.0);
    let scale = COLLAPSED_SCALE + (1.0 - COLLAPSED_SCALE) * t;
    let far = SIZE - COLLAPSED_SHIFT * (1.0 - t);
    (far - SIZE * scale, far)
}

/// `ScrollBar.IsExpanded` with its delays and the 0.1s transitions, kept per bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Expansion {
    expanded: bool,
    /// A pending expand (`true`) or collapse, and when it fires (`InvokeAfterDelay`: a new one replaces it).
    pending: Option<(bool, Instant)>,
    /// The transition: where it started and when.
    from: f32,
    since: Instant,
}

impl Expansion {
    pub fn new(now: Instant) -> Self {
        Self { expanded: false, pending: None, from: 0.0, since: now }
    }

    /// `OnPointerEntered`: expand after the show delay.
    pub fn pointer_entered(&mut self, now: Instant) {
        self.pending = Some((true, now + SHOW_DELAY));
    }

    /// `OnPointerExited`: collapse after the hide delay, unless the thumb is being dragged.
    pub fn pointer_exited(&mut self, dragging: bool, now: Instant) {
        if !dragging {
            self.pending = Some((false, now + HIDE_DELAY));
        }
    }

    /// `OnThumbDragComplete`: collapse after the hide delay if the pointer is off the bar.
    pub fn drag_ended(&mut self, hovered: bool, now: Instant) {
        if !hovered {
            self.pending = Some((false, now + HIDE_DELAY));
        }
    }

    /// Applies a pending change that is due. Returns when the next one is due, if any.
    pub fn tick(&mut self, now: Instant) -> Option<Instant> {
        match self.pending {
            Some((expand, at)) if at <= now => {
                self.pending = None;
                if expand != self.expanded {
                    self.from = self.progress(now);
                    self.since = now;
                    self.expanded = expand;
                }
                None
            }
            Some((_, at)) => Some(at),
            None => None,
        }
    }

    pub fn is_expanded(&self) -> bool {
        self.expanded
    }

    /// How far the bar is from collapsed (0) to expanded (1) at `now`, along the linear transition.
    pub fn progress(&self, now: Instant) -> f32 {
        let target = if self.expanded { 1.0 } else { 0.0 };
        let t = now.saturating_duration_since(self.since).as_secs_f32() / TRANSITION.as_secs_f32();
        if t >= 1.0 { target } else { self.from + (target - self.from) * t }
    }

    /// Whether the transition is still running at `now`.
    pub fn animating(&self, now: Instant) -> bool {
        let target = if self.expanded { 1.0 } else { 0.0 };
        self.progress(now) != target
    }
}

/// The bar's colours for the dark or light theme (`FluentControlResources.xaml`, `BaseColorsPalette.xaml`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colors {
    /// `ScrollBarPanningThumbBackground` (`SystemChromeDisabledLowColor`): the collapsed thumb.
    pub collapsed_thumb: Hsla,
    /// `ScrollBarThumbBackgroundColor` (`SystemBaseLowColor`): the expanded thumb.
    pub thumb: Hsla,
    /// `ScrollBarThumbFillPointerOver` (`SystemBaseMediumLowColor`).
    pub thumb_hover: Hsla,
    /// `ScrollBarThumbFillPressed` (`SystemBaseMediumColor`).
    pub thumb_pressed: Hsla,
    /// `ScrollBarTrackFillPointerOver`: `SystemChromeMediumColor` at 0.9 opacity.
    pub track: Hsla,
    /// `ScrollBarButtonBackgroundPointerOver` (`SystemListLowColor`) and `...Pressed` (`SystemBaseMediumColor`).
    pub button_hover: Hsla,
    pub button_pressed: Hsla,
    /// `ScrollBarButtonArrowForeground` (`SystemBaseHighColor`), and `...Pressed` (`SystemAltHighColor`).
    pub arrow: Hsla,
    pub arrow_pressed: Hsla,
}

impl Colors {
    pub fn new(dark: bool) -> Self {
        let argb = |v: u32| crate::hsla(sharex_theme::Rgba8::argb(v));
        let mut track = argb(if dark { 0xFF1F1F1F } else { 0xFFE6E6E6 });
        track.a = 0.9;
        if dark {
            Self {
                collapsed_thumb: argb(0xFF858585),
                thumb: argb(0x33FFFFFF),
                thumb_hover: argb(0x66FFFFFF),
                thumb_pressed: argb(0x99FFFFFF),
                track,
                button_hover: argb(0x19FFFFFF),
                button_pressed: argb(0x99FFFFFF),
                arrow: argb(0xFFFFFFFF),
                arrow_pressed: argb(0xFF000000),
            }
        } else {
            Self {
                collapsed_thumb: argb(0xFF7A7A7A),
                thumb: argb(0x33000000),
                thumb_hover: argb(0x66000000),
                thumb_pressed: argb(0x99000000),
                track,
                button_hover: argb(0x19000000),
                button_pressed: argb(0x99000000),
                arrow: argb(0xFF000000),
                arrow_pressed: argb(0xFFFFFFFF),
            }
        }
    }

    /// The thumb's colour: pressed, then pointer-over (the template `Border`'s styles win in either state), then
    /// expanded or collapsed. The colour switches at once; only the size moves.
    pub fn thumb(&self, expanded: bool, hovered: bool, pressed: bool) -> Hsla {
        if pressed {
            self.thumb_pressed
        } else if hovered {
            self.thumb_hover
        } else if expanded {
            self.thumb
        } else {
            self.collapsed_thumb
        }
    }
}

/// The space next to the content a scroll viewer keeps for its bar: none while the bar overlays the content, 16px
/// while scroll bars always stay expanded and the content overflows (the `ScrollViewer` template's `Auto` column).
pub fn reserved_space(always_expand: bool, overflows: bool) -> f32 {
    if always_expand && overflows { SIZE } else { 0.0 }
}

/// A vertical or horizontal bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Vertical,
    Horizontal,
}

impl Orientation {
    fn index(self) -> usize {
        self as usize
    }

    /// `p` along and across a bar at `origin`: down and from the left for a vertical bar, right and from the top for
    /// a horizontal one (the thumb shrinks toward the right or bottom edge).
    pub fn along_across(self, origin: Point<Pixels>, p: Point<Pixels>) -> (f32, f32) {
        let (dx, dy) = (f32::from(p.x - origin.x), f32::from(p.y - origin.y));
        match self {
            Orientation::Vertical => (dy, dx),
            Orientation::Horizontal => (dx, dy),
        }
    }

    /// The rectangle `along`..`along + len` by `across`..`across + thick` of a bar at `origin`.
    fn rect(self, origin: Point<Pixels>, along: f32, len: f32, across: f32, thick: f32) -> Bounds<Pixels> {
        let (x, y, w, h) = match self {
            Orientation::Vertical => (across, along, thick, len),
            Orientation::Horizontal => (along, across, len, thick),
        };
        Bounds::new(point(origin.x + px(x), origin.y + px(y)), size(px(w), px(h)))
    }

    /// How far the content is scrolled along this axis (GPUI's offsets are negative).
    fn offset(self, handle: &dyn ScrollbarHandle) -> f32 {
        let o = handle.offset();
        -f32::from(match self {
            Orientation::Vertical => o.y,
            Orientation::Horizontal => o.x,
        })
    }

    /// Where the thumb is now on this axis' bar at `bounds`, for a viewer `viewport` big over `content`.
    fn geometry(self, bounds: Bounds<Pixels>, viewport: gpui::Size<Pixels>, content: gpui::Size<Pixels>, handle: &dyn ScrollbarHandle) -> Option<Geometry> {
        let along = |s: gpui::Size<Pixels>| {
            f32::from(match self {
                Orientation::Vertical => s.height,
                Orientation::Horizontal => s.width,
            })
        };
        Geometry::new(along(bounds.size), along(viewport), along(content), self.offset(handle))
    }

    fn set_offset(self, handle: &dyn ScrollbarHandle, offset: f32) {
        let o = handle.offset();
        handle.set_offset(match self {
            Orientation::Vertical => point(o.x, px(-offset)),
            Orientation::Horizontal => point(px(-offset), o.y),
        });
    }
}

/// Where the bars of a viewport go: the vertical one down the right edge, the horizontal one along the bottom, each
/// [`SIZE`] thick and short of the corner square when both show (the `ScrollViewer` template's grid). Returns the
/// vertical bar, the horizontal bar and the corner, each when it shows.
pub fn layout(viewport: Bounds<Pixels>, content: gpui::Size<Pixels>, vertical: bool, horizontal: bool) -> [Option<Bounds<Pixels>>; 3] {
    let shows_v = vertical && content.height > viewport.size.height && viewport.size.height > px(0.0);
    let shows_h = horizontal && content.width > viewport.size.width && viewport.size.width > px(0.0);
    let corner = if shows_v && shows_h { px(SIZE) } else { px(0.0) };
    let (o, s) = (viewport.origin, viewport.size);
    let right = o.x + s.width - px(SIZE);
    let bottom = o.y + s.height - px(SIZE);
    [
        shows_v.then(|| Bounds::new(point(right, o.y), size(px(SIZE), (s.height - corner).max(px(0.0))))),
        shows_h.then(|| Bounds::new(point(o.x, bottom), size((s.width - corner).max(px(0.0)), px(SIZE)))),
        (shows_v && shows_h).then(|| Bounds::new(point(right, bottom), size(px(SIZE), px(SIZE)))),
    ]
}

/// A held track or arrow button.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Press {
    part: Part,
    /// Tells the repeat timer whether this press is still held.
    id: u64,
}

/// A thumb drag: where along the bar it was pressed, and the offset then.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Drag {
    origin: f32,
    offset: f32,
}

/// What one bar keeps between frames.
struct AxisState {
    expansion: Expansion,
    hovered: bool,
    /// The part under the pointer, for the hover colours.
    hover_part: Option<Part>,
    drag: Option<Drag>,
    press: Option<Press>,
    /// The right button went down on the bar: its release opens the menu (`Control.OnPointerReleased` raises
    /// `ContextRequested` on the control the press began on).
    right_press: bool,
    /// The bar as last drawn, for the repeat timer and the menu.
    frame: Option<Bounds<Pixels>>,
    /// Wakes the view when a pending expand or collapse is due.
    timer: Option<(Instant, Task<()>)>,
    repeat: Option<Task<()>>,
}

impl AxisState {
    fn new(now: Instant) -> Self {
        Self {
            expansion: Expansion::new(now),
            hovered: false,
            hover_part: None,
            drag: None,
            press: None,
            right_press: false,
            frame: None,
            timer: None,
            repeat: None,
        }
    }
}

/// What a scroll viewer's bars keep between frames.
struct BarState {
    axes: [AxisState; 2],
    presses: u64,
    /// Whether a frame reserved space for an always-expanded bar, to redraw once the overflow changes.
    reserved: bool,
    /// The open context menu and where it opened.
    menu: Option<(Point<Pixels>, Entity<FlyoutMenu>)>,
}

impl BarState {
    fn new() -> Self {
        let now = Instant::now();
        Self { axes: [AxisState::new(now), AxisState::new(now)], presses: 0, reserved: false, menu: None }
    }
}

/// Paint order of the menu and the layer under it that closes it: above the popups and dialogs a scroll viewer can
/// be in, as the C# menu is a window of its own.
const MENU_PRIORITY: usize = 50;

/// The vertical bar of the scroll viewer `handle` tracks. Add it as the scroll viewer's last child (or with
/// [`ScrollBarExt::vertical_scroll_bar`]), or, for a `uniform_list`, as the next sibling in a `relative()` parent:
/// it draws over the viewer's right edge, wherever it is laid out, after the content.
#[track_caller]
pub fn vertical<H: ScrollbarHandle + Clone>(handle: &H) -> ScrollBar {
    ScrollBar::new(handle, true, false)
}

/// Both bars and the corner between them, for a viewer that also scrolls sideways (a text box that doesn't wrap).
#[track_caller]
pub fn both<H: ScrollbarHandle + Clone>(handle: &H) -> ScrollBar {
    ScrollBar::new(handle, true, true)
}

/// The horizontal bar alone, for a viewer that never scrolls up and down (a centred text box, which grows instead, or
/// a tab strip).
#[track_caller]
pub fn horizontal<H: ScrollbarHandle + Clone>(handle: &H) -> ScrollBar {
    ScrollBar::new(handle, false, true)
}

/// See [`vertical`].
pub struct ScrollBar {
    id: ElementId,
    handle: Rc<dyn ScrollbarHandle>,
    vertical: bool,
    horizontal: bool,
    /// The viewer's border, which GPUI clips its children inside of.
    border: f32,
    /// The viewer's top padding, when the bar's layout anchor makes up for the border ([`ScrollBar::viewer_padding`]).
    padding_top: Option<f32>,
    /// Whether the viewer was laid out with space for an always-expanded bar ([`ScrollBar::reserved_in_layout`]).
    reserved_in_layout: Option<bool>,
    /// Only the wheel step, no bar ([`ScrollBar::wheel_only`]).
    wheel_only: bool,
}

impl ScrollBar {
    #[track_caller]
    fn new<H: ScrollbarHandle + Clone>(handle: &H, vertical: bool, horizontal: bool) -> Self {
        Self { id: ElementId::CodeLocation(*std::panic::Location::caller()), handle: Rc::new(handle.clone()), vertical, horizontal, border: 0.0, padding_top: None, reserved_in_layout: None, wheel_only: false }
    }

    /// Draws no bar and keeps no space for one, and only makes a wheel notch over the viewer [`WHEEL_STEP`], with the
    /// same scroll chaining: for a C# `ScrollViewer` that shows no bar but scrolls with the wheel
    /// (`ScrollBarVisibility.Hidden`, or a menu flyout's `FluentMenuScrollViewer`, which has arrow buttons instead).
    pub fn wheel_only(mut self) -> Self {
        self.wheel_only = true;
        self
    }

    /// Places the bar's zero-size layout anchor so that GPUI measures the content of a bordered viewer with `top`
    /// px of vertical padding (the same at the bottom) and rows that touch it as tall as it really is. GPUI measures
    /// a viewer's content as the span of its children's border boxes plus its padding, leaving out the border, so a
    /// padded viewer whose content fits still scrolled a little (a combo box's three-item drop-down showed a collapsed
    /// thumb), and one that overflows stopped short of its end. The anchor sits twice the border above the first row,
    /// worked out in device pixels as GPUI rounds the padding, the border and the anchor's inset
    /// ([`anchor_inset`]), so it holds at fractional scales too.
    pub fn viewer_padding(mut self, top: f32) -> Self {
        self.padding_top = Some(top);
        self
    }

    /// Puts the bar inside a viewer's border `width` wide (its `scaled_border(width)`), as the template puts the
    /// `ScrollViewer` inside the `Border`.
    pub fn inside_border(mut self, width: f32) -> Self {
        self.border = width;
        self
    }

    /// Overrides the element id, which defaults to the caller's location.
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = id.into();
        self
    }

    /// Tells the bar whether its viewer was laid out with space for it ([`reserve`]), so the bar lays the viewer out
    /// again when the overflow it finds doesn't match that space. Without it, the bar compares with its last frame,
    /// which misses a change when its state is new (a viewer that shows with another scroll handle).
    pub fn reserved_in_layout(mut self, reserved: bool) -> Self {
        self.reserved_in_layout = Some(reserved);
        self
    }
}

/// Whether a viewer must be laid out again because an always-expanded bar's space changed: `now` is whether the bar
/// needs space after this layout, `in_layout` whether the layout kept it ([`ScrollBar::reserved_in_layout`]) when the
/// bar was told, and `last_frame` whether it needed space in the last frame.
fn lay_out_again(in_layout: Option<bool>, last_frame: bool, now: bool) -> bool {
    in_layout.unwrap_or(last_frame) != now
}

/// Space for an always-expanded vertical bar ([`reserved_space`]) on the scroll viewer `handle` tracks.
pub fn reserve<E: Styled, H: ScrollbarHandle>(element: E, handle: &H, cx: &App) -> E {
    reserve_for(element, handle, Theme::get(cx).always_expand_scroll_bars)
}

/// The width [`reserve`] keeps for the bar of the viewer `handle` tracks, for layouts that size their content from the
/// viewer's width (a grid of cards).
pub fn reserved_width<H: ScrollbarHandle>(handle: &H, cx: &App) -> f32 {
    reserved_width_for(handle, Theme::get(cx).always_expand_scroll_bars)
}

fn reserved_width_for<H: ScrollbarHandle>(handle: &H, always_expand: bool) -> f32 {
    let viewport = handle.viewport_bounds().size.height;
    let overflows = handle.content_size().height > viewport && viewport > px(0.0);
    reserved_space(always_expand, overflows)
}

/// [`reserve`] with the setting given, where there is a [`Theme`] but no `App`.
pub fn reserve_for<E: Styled, H: ScrollbarHandle>(mut element: E, handle: &H, always_expand: bool) -> E {
    let extra = reserved_width_for(handle, always_expand);
    if extra > 0.0 {
        let padding = &mut element.style().padding;
        let current = match padding.right {
            Some(DefiniteLength::Absolute(gpui::AbsoluteLength::Pixels(p))) => f32::from(p),
            Some(DefiniteLength::Absolute(gpui::AbsoluteLength::Rems(r))) => r.0 * 16.0,
            _ => 0.0,
        };
        padding.right = Some(px(current + extra).into());
    }
    element
}

/// Scrolls the viewer `handle` tracks a page down or up (`ScrollViewer.PageDown`: the viewport's height), stopping at the
/// ends. Whether there is anything to scroll.
pub fn page<H: ScrollbarHandle>(handle: &H, down: bool) -> bool {
    let bounds = handle.viewport_bounds();
    let viewport = bounds.size.height;
    let max = handle.content_size().height - viewport;
    // Less than a pixel is left over from laying the content out. A viewer scrolled out of sight over the window's top
    // is measured too tall: GPUI's `Div` takes 0 as the least lower edge of its content (gpui-fast 0.1.25).
    if max < px(1.0) || bounds.bottom() <= px(0.0) {
        return false;
    }
    let offset = handle.offset();
    let y = if down { offset.y - viewport } else { offset.y + viewport };
    handle.set_offset(gpui::point(offset.x, y.clamp(-max, px(0.0))));
    true
}

/// Page Up and Page Down scroll the viewer `element`, which `handle` tracks, by a [`page`] while something in it has the
/// keyboard and has no use for them itself (`ScrollViewer.OnKeyDown`). A viewer that shows all of its content leaves
/// them to the one it is in, where Avalonia's takes them for nothing.
pub fn page_keys<E: InteractiveElement, H: ScrollbarHandle + Clone>(element: E, handle: &H) -> E {
    let handle = handle.clone();
    element.on_key_down(move |e, window, cx| {
        let down = match e.keystroke.key.as_str() {
            "pagedown" => true,
            "pageup" => false,
            _ => return,
        };
        if !e.keystroke.modifiers.modified() && page(&handle, down) {
            cx.stop_propagation();
            window.refresh();
        }
    })
}

/// Adds the vertical scroll bar to a scroll viewer.
pub trait ScrollBarExt: ParentElement + Styled + InteractiveElement + Sized {
    /// Adds [`vertical`] as the last child, space for it while it always stays expanded ([`reserve`]), and the paging
    /// keys ([`page_keys`]). Call it after the children and the padding.
    #[track_caller]
    fn vertical_scroll_bar<H: ScrollbarHandle + Clone>(self, handle: &H, cx: &App) -> Self {
        let bar = vertical(handle).reserved_in_layout(reserved_width(handle, cx) > 0.0);
        page_keys(reserve(self, handle, cx), handle).child(bar)
    }

    /// Adds [`vertical`] with [`ScrollBar::wheel_only`] as the last child: a notch scrolls the viewer 50px, and no bar
    /// shows. For a C# `ScrollViewer` whose vertical bar is hidden.
    #[track_caller]
    fn wheel_step<H: ScrollbarHandle + Clone>(self, handle: &H) -> Self {
        self.child(vertical(handle).wheel_only())
    }

    /// [`Self::vertical_scroll_bar`] for a viewer with a border `width` wide ([`ScrollBar::inside_border`]).
    #[track_caller]
    fn vertical_scroll_bar_inside_border<H: ScrollbarHandle + Clone>(self, handle: &H, width: f32, cx: &App) -> Self {
        let bar = vertical(handle).inside_border(width).reserved_in_layout(reserved_width(handle, cx) > 0.0);
        page_keys(reserve(self, handle, cx), handle).child(bar)
    }
}

impl<E: ParentElement + Styled + InteractiveElement> ScrollBarExt for E {}

/// Draws a text area's bars (GPUI Kit's `Textarea`, as Fluent's `TextBox` template has a `ScrollViewer`): both bars
/// when it doesn't wrap (`TextBox` makes it `Auto` with `AcceptsReturn` and `NoWrap`), the vertical one when it does
/// (`Disabled`). Wrap the state in it where it is made.
///
/// The bars of a box that doesn't wrap scroll as far as the text area does ([`TextAreaBars`]), and inside a
/// [`crate::text_area::clipped`] frame they lie along the clip's edges, inside the editor padding. A box that wraps
/// outside such a frame keeps GPUI Kit's geometry as it is, but in a [`crate::text_area::wrap_room`] its vertical bar
/// lies at the room's edge, short of the margin the text area runs past it.
pub fn text_area(mut state: gpui::component::input::TextareaState) -> gpui::component::input::TextareaState {
    state.set_scrollbar_renderer(Some(Rc::new(|bars: gpui::base::input::EditorScrollbarContext, _: &mut Window, _: &mut App| {
        let horizontal = bars.axis().has_horizontal();
        let clip = crate::text_area::current_clip();
        let overhang = crate::text_area::current_overhang();
        if !adjusts(horizontal, clip.is_some() || overhang > 0.0) {
            return ScrollBar::new(&bars, true, horizontal).into_any_element();
        }
        let (viewport, content) = text_area_geometry(bars.viewport_bounds(), bars.content_size(), horizontal, clip, overhang);
        ScrollBar::new(&TextAreaBars { bars, viewport, content }, true, horizontal).into_any_element()
    })));
    state
}

/// Whether a text area's bars need [`TextAreaBars`]: it doesn't wrap (GPUI Kit's sideways range is too long), or it
/// is [`crate::text_area::clipped`] or in a [`crate::text_area::wrap_room`] (`framed`).
fn adjusts(horizontal: bool, framed: bool) -> bool {
    horizontal || framed
}

/// The viewport and content size a text area's bars map onto, from the ones GPUI Kit hands them. GPUI Kit's viewport
/// starts at the text's left edge (inside the left editor padding) and runs to the text area's right and bottom
/// edges, so inside a clip of editor padding `clip` (left and right, above and below) it loses the right padding and
/// the padding above and below: the text's own room. Each axis keeps the range the text area scrolls: the height's
/// as GPUI Kit gives it, the width's less the margin GPUI Kit adds ([`crate::text_area::editor_range`]) when the
/// text scrolls sideways. A text area that runs `overhang` past its [`crate::text_area::wrap_room`] loses that much
/// of the viewport at the right, so its bar lies at the room's edge.
fn text_area_geometry(viewport: Bounds<Pixels>, content: gpui::Size<Pixels>, horizontal: bool, clip: Option<(Pixels, Pixels)>, overhang: f32) -> (Bounds<Pixels>, gpui::Size<Pixels>) {
    let range_x = if horizontal {
        crate::text_area::editor_range(f32::from(content.width), f32::from(viewport.size.width))
    } else {
        f32::from(content.width - viewport.size.width).max(0.0)
    };
    let range_y = f32::from(content.height - viewport.size.height).max(0.0);
    let viewport = match clip {
        Some((x, y)) => Bounds::new(
            point(viewport.origin.x, viewport.origin.y + y),
            size((viewport.size.width - x).max(px(0.0)), (viewport.size.height - y * 2.0).max(px(0.0))),
        ),
        None => viewport,
    };
    let viewport = Bounds::new(viewport.origin, size((viewport.size.width - px(overhang)).max(px(0.0)), viewport.size.height));
    (viewport, size(viewport.size.width + px(range_x), viewport.size.height + px(range_y)))
}

/// A text area's scroll ([`text_area`]) with the viewport and range of [`text_area_geometry`]; the offset is GPUI
/// Kit's own.
#[derive(Clone)]
struct TextAreaBars {
    bars: gpui::base::input::EditorScrollbarContext,
    viewport: Bounds<Pixels>,
    content: gpui::Size<Pixels>,
}

impl ScrollbarHandle for TextAreaBars {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.viewport
    }

    fn content_size(&self) -> gpui::Size<Pixels> {
        self.content
    }

    fn offset(&self) -> Point<Pixels> {
        self.bars.offset()
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        self.bars.set_offset(offset);
    }
}

/// One bar as prepainted.
struct BarFrame {
    orientation: Orientation,
    bounds: Bounds<Pixels>,
    geometry: Geometry,
    hitbox: Hitbox,
    expansion: f32,
}

pub struct Prepaint {
    state: Entity<BarState>,
    bars: Vec<BarFrame>,
    corner: Option<(Bounds<Pixels>, f32)>,
    menu: Option<AnyElement>,
    /// Over the viewer's viewport, for the wheel ([`listen_wheel`]); none when the viewer handles the wheel itself.
    viewer: Hitbox,
}

impl Element for ScrollBar {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        // A zero-size absolute child at the top left: it takes no room in the viewer's content and adds nothing to its
        // extent (left at its static place, it would sit below the last child's bottom margin).
        let mut style = crate::element::absolute_style();
        let top = self.padding_top.map_or(0.0, |padding| anchor_inset(padding, self.border, window.scale_factor()));
        style.inset.top = px(top).into();
        style.inset.left = px(0.0).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> Prepaint {
        let state = window.use_state(cx, |_, _| BarState::new());
        if self.wheel_only {
            // No bar to keep a menu open for.
            state.update(cx, |s, _| s.menu = None);
        }
        // The viewer's own prepaint, which runs before its children's and before a later sibling's, has just set
        // these for this frame.
        let b = px(crate::border::width_at(self.border, window.scale_factor()));
        let viewport = self.handle.viewport_bounds();
        let viewport = Bounds::new(viewport.origin + point(b, b), size((viewport.size.width - b * 2.0).max(px(0.0)), (viewport.size.height - b * 2.0).max(px(0.0))));
        let content = self.handle.content_size();
        let content = size(content.width - b * 2.0, content.height - b * 2.0);
        let [v_bounds, h_bounds, corner] = if self.wheel_only { [None; 3] } else { layout(viewport, content, self.vertical, self.horizontal) };
        // Blocks nothing; clipped to what shows of the viewer, under whatever is drawn above it.
        let viewer = window.insert_hitbox(viewport, HitboxBehavior::Normal);
        let always = Theme::get(cx).always_expand_scroll_bars;
        let now = Instant::now();
        let view = window.current_view();
        let mut bars = Vec::new();
        let mut wakes = Vec::new();
        let mut animating = false;
        let left_window = crate::sys::pointer_left_window(window);
        for (orientation, bounds) in [(Orientation::Vertical, v_bounds), (Orientation::Horizontal, h_bounds)] {
            let i = orientation.index();
            let geometry = bounds.and_then(|b| orientation.geometry(b, viewport.size, content, &*self.handle));
            let expansion = state.update(cx, |s, _| {
                let a = &mut s.axes[i];
                if a.hovered && left_window {
                    a.hovered = false;
                    a.hover_part = None;
                    if !always {
                        a.expansion.pointer_exited(a.drag.is_some(), now);
                    }
                }
                if let Some(at) = a.expansion.tick(now) {
                    wakes.push((i, at));
                }
                a.frame = geometry.and(bounds);
                if geometry.is_none() {
                    // No bar: forget the pointer and the press, so a bar that comes back starts collapsed.
                    if a.drag.take().is_some() {
                        self.handle.end_drag();
                    }
                    a.press = None;
                    a.right_press = false;
                    a.repeat = None;
                    a.hovered = false;
                    a.hover_part = None;
                    a.expansion = Expansion::new(now);
                }
                animating |= !always && a.expansion.animating(now);
                if always { 1.0 } else { a.expansion.progress(now) }
            });
            if let (Some(bounds), Some(geometry)) = (bounds, geometry) {
                let hitbox = window.insert_hitbox(bounds, HitboxBehavior::BlockMouseExceptScroll);
                bars.push(BarFrame { orientation, bounds, geometry, hitbox, expansion });
            }
        }
        if animating {
            window.request_animation_frame();
        }
        for (i, at) in wakes {
            schedule_wake(&state, i, at, view, window, cx);
        }
        let reserved = self.vertical && reserved_space(always, v_bounds.is_some()) > 0.0;
        let last_frame = state.update(cx, |s, _| std::mem::replace(&mut s.reserved, reserved));
        let reserve_changed = lay_out_again(self.reserved_in_layout, last_frame, reserved);
        if reserve_changed {
            // The viewer was laid out with the space of the last frame's overflow; lay it out again.
            window.on_next_frame(move |_, cx| cx.notify(view));
        }
        // `PART_ScrollBarsSeparator` shows while either bar is expanded (`ScrollViewer.IsExpanded`).
        let corner = corner.map(|b| (b, bars.iter().map(|bar| bar.expansion).fold(0.0, f32::max)));
        let menu = state.read(cx).menu.clone().map(|(position, menu)| {
            let mut layer = menu_layer(position, menu, state.downgrade(), view, window);
            layer.prepaint_as_root(point(px(0.0), px(0.0)), size(AvailableSpace::MinContent, AvailableSpace::MinContent), window, cx);
            layer
        });
        Prepaint { state, bars, corner, menu, viewer }
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), p: &mut Prepaint, window: &mut Window, cx: &mut App) {
        let theme = Theme::get(cx);
        let colors = Colors::new(theme.palette.is_dark());
        let always = theme.always_expand_scroll_bars;
        if let Some((bounds, t)) = p.corner
            && t > 0.0
        {
            let mut track = colors.track;
            track.a *= t;
            window.paint_quad(fill(bounds, track));
        }
        let view = window.current_view();
        for bar in &p.bars {
            paint_bar(bar, &p.state, &colors, always, window, cx);
            listen(bar, &p.state, self.handle.clone(), always, view, window);
        }
        listen_wheel(self.handle.clone(), (self.horizontal, self.vertical), p.viewer.id, view, window);
        if let Some(menu) = &mut p.menu {
            menu.paint(window, cx);
        }
    }
}

/// The open menu at `position`, over a window-wide layer that closes it on a press of any button outside it, which
/// goes no further (the light dismiss of a `MenuFlyout`).
fn menu_layer(position: Point<Pixels>, menu: Entity<FlyoutMenu>, state: WeakEntity<BarState>, view: gpui::EntityId, window: &Window) -> AnyElement {
    gpui::div()
        .child(crate::dismiss::window_layer(
            "scroll-bar-menu-dismiss",
            crate::dismiss::Kind::Popup,
            MENU_PRIORITY - 1,
            window.viewport_size(),
            move |_, cx| close_menu(&state, view, cx),
        ))
        // `PlacementMode.Pointer`: the top left at the pointer, flipped to the other side where it doesn't fit, past
        // the window where it can be.
        .child(crate::dismiss::popup(gpui::anchored().position(position).child(menu)).with_priority(MENU_PRIORITY))
        .into_any_element()
}

fn close_menu(state: &WeakEntity<BarState>, view: gpui::EntityId, cx: &mut App) {
    let _ = state.update(cx, |s, _| s.menu = None);
    cx.notify(view);
}

/// Opens bar `i`'s menu at `position` in the window, `along` from the bar's start. The first entry has the focus, as
/// the flyout focuses its first item when it opens (`FlyoutShowMode.Standard`); it shows the keyboard highlight.
///
/// The menu takes the keyboard focus here rather than when it is first drawn: it is drawn from the bar's prepaint,
/// after elements earlier in that frame have reported the focus to screen readers.
#[allow(clippy::too_many_arguments)]
fn open_menu(state: &Entity<BarState>, i: usize, o: Orientation, handle: Rc<dyn ScrollbarHandle>, position: Point<Pixels>, along: f32, view: gpui::EntityId, window: &mut Window, cx: &mut App) {
    let weak = state.downgrade();
    let entries: Vec<FlyoutEntry> = MENU
        .iter()
        .map(|row| match *row {
            None => FlyoutEntry::Separator,
            Some(command) => {
                let (weak, handle) = (weak.clone(), handle.clone());
                FlyoutEntry::item(tr(command.label(o)), "", move |cx| run_command(&weak, i, o, &*handle, command, along, view, cx))
            }
        })
        .collect();
    let close = weak;
    let menu = cx.new(|_| FlyoutMenu::menu_flyout("scroll-bar-menu", move |_| entries.clone(), move |_, cx| close_menu(&close, view, cx)).focused(0));
    menu.update(cx, |menu, cx| menu.take_focus(window, cx));
    state.update(cx, |s, _| s.menu = Some((position, menu)));
    cx.notify(view);
}

/// Runs a menu entry on bar `i` as it is now.
#[allow(clippy::too_many_arguments)]
fn run_command(state: &WeakEntity<BarState>, i: usize, o: Orientation, handle: &dyn ScrollbarHandle, command: Command, along: f32, view: gpui::EntityId, cx: &mut App) {
    let Some(bounds) = state.upgrade().and_then(|s| s.read(cx).axes[i].frame) else { return };
    let Some(g) = o.geometry(bounds, handle.viewport_bounds().size, handle.content_size(), handle) else { return };
    if let Some(offset) = g.command(command, along) {
        o.set_offset(handle, offset);
        cx.notify(view);
    }
}

/// Paints the track, the arrow buttons and the thumb of `bar`.
fn paint_bar(bar: &BarFrame, state: &Entity<BarState>, colors: &Colors, always: bool, window: &mut Window, cx: &App) {
    let (o, origin, g, t) = (bar.orientation, bar.bounds.origin, bar.geometry, bar.expansion);
    let (expanded, press, dragging, hovered) = {
        let a = &state.read(cx).axes[o.index()];
        (always || a.expansion.is_expanded(), a.press, a.drag.is_some(), a.hovered)
    };
    // The part under the pointer as drawn now: the thumb grows under a pointer that stays still, and Avalonia
    // re-evaluates `:pointerover` then.
    let hover_part = (hovered && bar.hitbox.is_hovered(window)).then(|| {
        let (along, across) = o.along_across(origin, window.mouse_position());
        g.part_at(along, across, t)
    });
    let hover_part = hover_part.flatten();
    window.set_cursor_style(CursorStyle::Arrow, &bar.hitbox);
    // The track, under everything, fading with the expansion; the arrow buttons fade with it.
    if t > 0.0 {
        let mut track = colors.track;
        track.a *= t;
        window.paint_quad(fill(bar.bounds, track));
        for (part, along) in [(Part::LineBack, 0.0), (Part::LineForward, g.len - SIZE)] {
            let hovered = hover_part == Some(part);
            let pressed = hovered && press.is_some_and(|pr| pr.part == part);
            let button = o.rect(origin, along, SIZE, 0.0, SIZE);
            if hovered {
                let mut bg = if pressed { colors.button_pressed } else { colors.button_hover };
                bg.a *= t;
                window.paint_quad(fill(button, bg));
            }
            let mut fg = if pressed { colors.arrow_pressed } else { colors.arrow };
            fg.a *= t;
            let arrow = match (o, part == Part::LineBack) {
                (Orientation::Vertical, true) => Arrow::Up,
                (Orientation::Vertical, false) => Arrow::Down,
                (Orientation::Horizontal, true) => Arrow::Left,
                (Orientation::Horizontal, false) => Arrow::Right,
            };
            paint_arrow(button, arrow, fg, window);
        }
    }
    if let Some((start, len)) = g.thumb {
        let (near, far) = thumb_across(t);
        // Snapped to device pixels, as Avalonia rounds the layout.
        let snap = |v: f32| f32::from(window.pixel_snap(px(v)));
        let (a0, a1) = (snap(start), snap(start + len));
        let (c0, c1) = (snap(near), snap(far));
        let hovered = hover_part == Some(Part::Thumb) && !dragging;
        window.paint_quad(fill(o.rect(origin, a0, a1 - a0, c0, c1 - c0), colors.thumb(expanded, hovered, dragging)));
    }
}

/// A wheel notch waiting for GPUI to finish handing it out ([`listen_wheel`]).
struct WheelStep {
    handle: Rc<dyn ScrollbarHandle>,
    /// Which axes the viewer scrolls: x, y.
    axes: (bool, bool),
    view: gpui::EntityId,
    before: Point<Pixels>,
    /// The pointer is over the viewer ([`Offer::under_pointer`]).
    under_pointer: bool,
}

/// The wheel event being dispatched and the viewers it may move, outermost first.
#[derive(Default)]
struct WheelSteps {
    event: Option<WheelEvent>,
    steps: Vec<WheelStep>,
    /// Offered to the viewers under the pointer from the start ([`pass_on_wheel`]).
    passed_on: bool,
}

/// GPUI's wheel step and its modifiers.
struct WheelEvent {
    delta: ScrollDelta,
    shift: bool,
    shift_only: bool,
}

impl Global for WheelSteps {}

/// Steps the viewer [`WHEEL_STEP`] a wheel notch. GPUI's wheel listener for a scroll viewer runs after the ones its
/// content registers, so a control inside that takes the wheel (a closed combo box) keeps it; the bar, its last child,
/// paints after both, so its listener runs first. It notes the offset then, and once the event has gone round, a viewer
/// GPUI scrolled gets Avalonia's step in place of GPUI's: the innermost viewer that can move takes the notch and the ones
/// around it go back to where they were (scroll chaining, [`chain`]). `viewer` is a hitbox over the viewer's viewport
/// that blocks nothing, to tell whether the pointer is over it.
fn listen_wheel(handle: Rc<dyn ScrollbarHandle>, axes: (bool, bool), viewer: gpui::HitboxId, view: gpui::EntityId, window: &mut Window) {
    window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
        if !phase.bubble() {
            return;
        }
        if !matches!(e.delta, ScrollDelta::Lines(_)) {
            return;
        }
        let under_pointer = viewer.should_handle_scroll(window);
        note_wheel(e, cx);
        cx.default_global::<WheelSteps>().steps.push(WheelStep { handle: handle.clone(), axes, view, before: handle.offset(), under_pointer });
    });
}

/// Notes the wheel event being dispatched, once, and settles it once it has gone round ([`settle_wheel`]).
fn note_wheel(e: &ScrollEvent, cx: &mut App) {
    let pending = cx.default_global::<WheelSteps>();
    if pending.event.is_some() {
        return;
    }
    pending.event = Some(WheelEvent { delta: e.delta, shift: e.modifiers.shift, shift_only: e.modifiers == Modifiers::shift() });
    cx.defer(|cx| {
        let pending = std::mem::take(cx.default_global::<WheelSteps>());
        if let Some(event) = pending.event {
            settle_wheel(&event, pending.steps, pending.passed_on, cx);
        }
    });
}

/// Offers the wheel event being dispatched (a line step, in its capture phase) to the viewers under the pointer, even
/// those GPUI doesn't move: a text box under the pointer takes a Ctrl+Shift notch sideways, as GPUI moved it onto x,
/// and keeps it from the viewers around it, also where its text can't move that way (scrolled to that end). Avalonia
/// keeps that notch vertical, and the box or else the viewers around it take it ([`chain`]).
pub(crate) fn pass_on_wheel(e: &ScrollEvent, cx: &mut App) {
    note_wheel(e, cx);
    cx.default_global::<WheelSteps>().passed_on = true;
}

/// Replaces GPUI's wheel step with Avalonia's on the viewers GPUI scrolled, innermost first ([`listen_wheel`]).
fn settle_wheel(event: &WheelEvent, steps: Vec<WheelStep>, passed_on: bool, cx: &mut App) {
    let ScrollDelta::Lines(delta) = event.delta else { return };
    // The system's settings, read once for the event rather than once for each viewer.
    let amounts = crate::sys::wheel_amounts();
    let Some(notches) = wheel_notches(event.delta, event.shift, amounts) else { return };
    let steps: Vec<&WheelStep> = steps.iter().rev().collect();
    let offers: Vec<Offer> = steps
        .iter()
        .map(|s| {
            let viewport = s.handle.viewport_bounds().size;
            let range = s.handle.content_size() - viewport;
            Offer {
                moved: moved_by_gpui(s.before, s.handle.offset(), delta),
                under_pointer: s.under_pointer,
                before: (f32::from(s.before.x), f32::from(s.before.y)),
                max: (if s.axes.0 { f32::from(range.width).max(0.0) } else { 0.0 }, if s.axes.1 { f32::from(range.height).max(0.0) } else { 0.0 }),
                step: (notch_step(amounts.1, f32::from(viewport.width)), notch_step(amounts.0, f32::from(viewport.height))),
            }
        })
        .collect();
    for (s, next) in steps.iter().zip(chain(&offers, notches, event.shift_only, passed_on)) {
        if let Some((x, y)) = next {
            s.handle.set_offset(point(px(x), px(y)));
            cx.notify(s.view);
        }
    }
}

/// The mouse handlers of `bar`: press, drag and hover.
fn listen(bar: &BarFrame, state: &Entity<BarState>, handle: Rc<dyn ScrollbarHandle>, always: bool, view: gpui::EntityId, window: &mut Window) {
    let (o, i, origin, g, t) = (bar.orientation, bar.orientation.index(), bar.bounds.origin, bar.geometry, bar.expansion);
    let part_at = move |position: Point<Pixels>| {
        let (along, across) = o.along_across(origin, position);
        g.part_at(along, across, t)
    };

    window.on_mouse_event({
        let hitbox = bar.hitbox.clone();
        let state = state.clone();
        let handle = handle.clone();
        move |e: &MouseDownEvent, phase, window, cx| {
            if !phase.bubble() || !hitbox.is_hovered(window) {
                return;
            }
            // The bar takes the press, as the content under it isn't hit while the pointer is over the bar.
            cx.stop_propagation();
            if e.button == MouseButton::Right {
                state.update(cx, |s, _| s.axes[i].right_press = true);
                return;
            }
            if e.button != MouseButton::Left {
                return;
            }
            let offset = o.offset(&*handle);
            match part_at(e.position) {
                Some(Part::Thumb) => {
                    handle.start_drag();
                    let origin = o.along_across(point(px(0.0), px(0.0)), e.position).0;
                    state.update(cx, |s, cx| {
                        s.axes[i].drag = Some(Drag { origin, offset });
                        cx.notify();
                    });
                }
                Some(part) => {
                    o.set_offset(&*handle, g.step(part, offset));
                    let id = state.update(cx, |s, cx| {
                        s.presses += 1;
                        s.axes[i].press = Some(Press { part, id: s.presses });
                        cx.notify();
                        s.presses
                    });
                    start_repeat(&state, o, handle.clone(), part, id, view, window, cx);
                }
                None => {}
            }
        }
    });

    window.on_mouse_event({
        let hitbox = bar.hitbox.clone();
        let state = state.clone();
        let handle = handle.clone();
        move |e: &MouseMoveEvent, phase, window, cx| {
            if !phase.bubble() {
                return;
            }
            let now = Instant::now();
            let hovered = hitbox.is_hovered(window);
            // The left button came up where the window couldn't see it: the drag or the press is over.
            if e.pressed_button != Some(MouseButton::Left) {
                release(&state, i, &*handle, always, hovered, cx);
            }
            if let Some(drag) = state.read(cx).axes[i].drag {
                let along = o.along_across(point(px(0.0), px(0.0)), e.position).0;
                o.set_offset(&*handle, g.drag(drag.offset, along - drag.origin));
                cx.notify(view);
            }
            let part = if hovered { part_at(e.position) } else { None };
            state.update(cx, |s, cx| {
                let a = &mut s.axes[i];
                let mut changed = part != a.hover_part;
                if hovered != a.hovered {
                    a.hovered = hovered;
                    if !always {
                        if hovered {
                            a.expansion.pointer_entered(now)
                        } else {
                            a.expansion.pointer_exited(a.drag.is_some(), now)
                        }
                    }
                    changed = true;
                }
                a.hover_part = part;
                if changed {
                    cx.notify();
                }
            });
        }
    });

    // Leaving the window from the bar sends no move off it, and the hit test keeps the last position.
    window.on_mouse_event({
        let state = state.clone();
        move |_: &MouseExitEvent, _, _, cx| {
            state.update(cx, |s, cx| {
                let a = &mut s.axes[i];
                if a.hovered {
                    a.hovered = false;
                    a.hover_part = None;
                    if !always {
                        a.expansion.pointer_exited(a.drag.is_some(), Instant::now());
                    }
                    cx.notify();
                }
            });
        }
    });

    window.on_mouse_event({
        let hitbox = bar.hitbox.clone();
        let state = state.clone();
        move |e: &MouseUpEvent, phase, window, cx| {
            // The release of a right press that began on the bar, wherever it is: the menu opens at the pointer, and
            // Scroll Here goes to that point.
            if e.button == MouseButton::Right && phase.bubble() && state.read(cx).axes[i].right_press {
                state.update(cx, |s, _| s.axes[i].right_press = false);
                cx.stop_propagation();
                let along = o.along_across(origin, e.position).0;
                open_menu(&state, i, o, handle.clone(), e.position, along, view, window, cx);
                return;
            }
            if e.button != MouseButton::Left {
                return;
            }
            let hovered = hitbox.is_hovered(window);
            release(&state, i, &*handle, always, hovered, cx);
        }
    });
}

/// Ends the thumb drag or the held track or arrow button of bar `i`, if there is one.
fn release(state: &Entity<BarState>, i: usize, handle: &dyn ScrollbarHandle, always: bool, hovered: bool, cx: &mut App) {
    let held = &state.read(cx).axes[i];
    if held.drag.is_none() && held.press.is_none() {
        return;
    }
    state.update(cx, |s, cx| {
        let a = &mut s.axes[i];
        if a.drag.take().is_some() {
            handle.end_drag();
            if !always {
                a.expansion.drag_ended(hovered, Instant::now());
            }
        }
        a.press = None;
        a.repeat = None;
        cx.notify();
    });
}

/// Redraws the view when a pending expand or collapse of bar `i` is due.
fn schedule_wake(state: &Entity<BarState>, i: usize, at: Instant, view: gpui::EntityId, window: &mut Window, cx: &mut App) {
    if state.read(cx).axes[i].timer.as_ref().is_some_and(|(when, _)| *when == at) {
        return;
    }
    let delay = at.saturating_duration_since(Instant::now());
    let task = window.spawn(cx, async move |cx| {
        cx.background_executor().timer(delay).await;
        let _ = cx.update(|_, cx| cx.notify(view));
    });
    state.update(cx, |s, _| s.axes[i].timer = Some((at, task)));
}

/// Repeats a held track or arrow button after [`REPEAT_DELAY`], every [`REPEAT_INTERVAL`], while the press is held
/// and the pointer is still on that part (a page press stops once the thumb reaches the pointer).
#[allow(clippy::too_many_arguments)]
fn start_repeat(state: &Entity<BarState>, o: Orientation, handle: Rc<dyn ScrollbarHandle>, part: Part, id: u64, view: gpui::EntityId, window: &mut Window, cx: &mut App) {
    let i = o.index();
    let weak = state.downgrade();
    let task = window.spawn(cx, async move |cx| {
        let mut delay = REPEAT_DELAY;
        loop {
            cx.background_executor().timer(delay).await;
            delay = REPEAT_INTERVAL;
            let held = cx.update(|window, cx| {
                let Some(state) = weak.upgrade() else { return false };
                let a = &state.read(cx).axes[i];
                if a.press.map(|p| p.id) != Some(id) {
                    return false;
                }
                let Some(bounds) = a.frame else { return false };
                // The thumb has moved since the press: read where it is now.
                let Some(g) = o.geometry(bounds, handle.viewport_bounds().size, handle.content_size(), &*handle) else { return false };
                let (along, across) = o.along_across(bounds.origin, window.mouse_position());
                if g.part_at(along, across, 1.0) == Some(part) {
                    o.set_offset(&*handle, g.step(part, o.offset(&*handle)));
                    cx.notify(view);
                }
                true
            });
            if !matches!(held, Ok(true)) {
                break;
            }
        }
    });
    state.update(cx, |s: &mut BarState, _: &mut Context<BarState>| s.axes[i].repeat = Some(task));
}

/// The arrow glyphs of the line buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrow {
    Up,
    Down,
    Left,
    Right,
}

/// The `PathIcon` data of `PART_LineUpButton` and `PART_LineDownButton` of each bar, in a 20-unit box. The menu
/// scroll buttons (`FluentMenuScrollViewer`) draw the same up and down chevrons.
pub(crate) const ARROW_UP: [(f32, f32); 6] = [(19.091797, 14.970703), (10.0, 5.888672), (0.908203, 14.970703), (0.029297, 14.091797), (10.0, 4.111328), (19.970703, 14.091797)];
pub(crate) const ARROW_DOWN: [(f32, f32); 6] = [(18.935547, 4.560547), (19.814453, 5.439453), (10.0, 15.253906), (0.185547, 5.439453), (1.064453, 4.560547), (10.0, 13.496094)];
const ARROW_LEFT: [(f32, f32); 6] = [(14.091797, 19.970703), (4.111328, 10.0), (14.091797, 0.029297), (14.970703, 0.908203), (5.888672, 10.0), (14.970703, 19.091797)];
const ARROW_RIGHT: [(f32, f32); 6] = [(5.029297, 19.091797), (14.111328, 10.0), (5.029297, 0.908203), (5.908203, 0.029297), (15.888672, 10.0), (5.908203, 19.970703)];
/// `ScrollBarButtonArrowIconFontSize`.
const ARROW_ICON: f32 = 8.0;

/// The glyph's points fitted into the 8px icon square (as `Viewbox` stretches the path's bounds) and centred on
/// `center`.
pub fn arrow_points(arrow: Arrow, center: (f32, f32)) -> [(f32, f32); 6] {
    let pts = match arrow {
        Arrow::Up => ARROW_UP,
        Arrow::Down => ARROW_DOWN,
        Arrow::Left => ARROW_LEFT,
        Arrow::Right => ARROW_RIGHT,
    };
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (x, y) in pts {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    let scale = ARROW_ICON / (max_x - min_x).max(max_y - min_y);
    let (cx, cy) = ((min_x + max_x) / 2.0, (min_y + max_y) / 2.0);
    pts.map(|(x, y)| (center.0 + (x - cx) * scale, center.1 + (y - cy) * scale))
}

fn paint_arrow(button: Bounds<Pixels>, arrow: Arrow, color: Hsla, window: &mut Window) {
    let c = button.center();
    let pts = arrow_points(arrow, (f32::from(c.x), f32::from(c.y))).map(|(x, y)| point(px(x), px(y)));
    crate::hairline::fill_polygon(window, &pts, color);
}

/// The inset from the viewer's padding edge, in logical px, that puts the anchor twice the border above the first row
/// once GPUI has rounded everything to device pixels: `padding - 2 * border`, in whole device pixels.
fn anchor_inset(padding: f32, border: f32, scale: f32) -> f32 {
    (device_px(padding, scale) - 2.0 * device_stroke(border, scale)) / scale
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_anchor_makes_a_padded_bordered_viewer_measure_its_real_height_at_any_scale() {
        // In device pixels, as GPUI lays it out: border, padding, `rows` rows of `row` px, padding, border. GPUI's
        // content is the last row's bottom minus the topmost child's top (the anchor or the first row) plus the
        // padding; the viewer is its whole height. They must be equal (no scroll bar when it fits, the last pixel
        // reachable when it doesn't).
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 3.0] {
            for (padding, row) in [(6.0, 34.0), (2.0, 39.0)] {
                let (b, p) = (crate::layout_round::device_stroke(1.0, scale), crate::layout_round::device_px(padding, scale));
                let rows = 3.0 * crate::layout_round::device_px(row, scale);
                let anchor = b + crate::layout_round::device_px(super::anchor_inset(padding, 1.0, scale), scale);
                let first = b + p;
                let measured = (first + rows) - anchor.min(first) + 2.0 * p;
                assert_eq!(measured, 2.0 * b + 2.0 * p + rows, "scale {scale}, padding {padding}");
            }
        }
    }

    #[test]
    fn no_bar_when_the_content_fits() {
        assert_eq!(Geometry::new(300.0, 300.0, 300.0, 0.0), None);
        assert_eq!(Geometry::new(300.0, 300.0, 120.0, 0.0), None);
        assert!(Geometry::new(300.0, 300.0, 300.5, 0.0).is_some());
    }

    #[test]
    fn thumb_is_the_viewports_share_of_the_track_between_the_buttons() {
        // The C# Inspect window: a 462px viewer whose thumb is 252px at the top, starting below the 16px button.
        let g = Geometry::new(462.0, 462.0, 788.4, 0.0).unwrap();
        let (start, len) = g.thumb.unwrap();
        assert_eq!(start, 16.0);
        assert!((len - 252.0).abs() < 0.5, "{len}");
        // At the end it touches the bottom button.
        let g = Geometry::new(462.0, 462.0, 788.4, 326.4).unwrap();
        let (start, len) = g.thumb.unwrap();
        assert!((start + len - (462.0 - 16.0)).abs() < 0.01);
    }

    #[test]
    fn thumb_is_at_least_the_bar_size_and_hidden_when_it_does_not_fit() {
        let g = Geometry::new(400.0, 400.0, 100_000.0, 0.0).unwrap();
        assert_eq!(g.thumb.unwrap().1, SIZE);
        // 40px leaves an 8px track: no thumb, but the buttons still step.
        let g = Geometry::new(40.0, 40.0, 400.0, 0.0).unwrap();
        assert_eq!(g.thumb, None);
        assert_eq!(g.part_at(5.0, 8.0, 1.0), Some(Part::LineBack));
        assert_eq!(g.part_at(20.0, 8.0, 1.0), None);
    }

    #[test]
    fn collapsed_thumb_is_2px_wide_2px_from_the_edge_and_expanded_is_the_full_bar() {
        assert_eq!(thumb_across(0.0), (12.0, 14.0));
        assert_eq!(thumb_across(1.0), (0.0, 16.0));
        let (near, far) = thumb_across(0.5);
        assert!(near > 0.0 && near < 12.0 && far > 14.0 && far < 16.0);
    }

    #[test]
    fn parts_along_the_bar() {
        let g = Geometry::new(300.0, 300.0, 600.0, 0.0).unwrap();
        // Track 268, thumb 134 from 16 to 150.
        assert_eq!(g.part_at(0.0, 8.0, 1.0), Some(Part::LineBack));
        assert_eq!(g.part_at(15.9, 8.0, 1.0), Some(Part::LineBack));
        assert_eq!(g.part_at(16.0, 8.0, 1.0), Some(Part::Thumb));
        assert_eq!(g.part_at(149.9, 8.0, 1.0), Some(Part::Thumb));
        assert_eq!(g.part_at(150.0, 8.0, 1.0), Some(Part::PageForward));
        assert_eq!(g.part_at(284.0, 8.0, 1.0), Some(Part::LineForward));
        assert_eq!(g.part_at(300.0, 8.0, 1.0), None);
        let g = Geometry::new(300.0, 300.0, 600.0, 300.0).unwrap();
        assert_eq!(g.part_at(100.0, 8.0, 1.0), Some(Part::PageBack));
    }

    #[test]
    fn collapsed_thumb_is_hit_only_where_it_is_drawn() {
        let g = Geometry::new(300.0, 300.0, 600.0, 0.0).unwrap();
        assert_eq!(g.part_at(50.0, 12.5, 0.0), Some(Part::Thumb));
        assert_eq!(g.part_at(50.0, 8.0, 0.0), None);
        assert_eq!(g.part_at(50.0, 15.0, 0.0), None);
        // The buttons and the track are hit while hidden.
        assert_eq!(g.part_at(5.0, 2.0, 0.0), Some(Part::LineBack));
        assert_eq!(g.part_at(200.0, 2.0, 0.0), Some(Part::PageForward));
    }

    #[test]
    fn drag_moves_the_content_by_the_thumbs_share() {
        let g = Geometry::new(300.0, 300.0, 600.0, 0.0).unwrap();
        // Travel 268 - 134 = 134 px for a 300 px range.
        assert!((g.drag(0.0, 67.0) - 150.0).abs() < 0.01);
        assert_eq!(g.drag(0.0, 1000.0), 300.0);
        assert_eq!(g.drag(100.0, -1000.0), 0.0);
    }

    #[test]
    fn steps_are_a_line_or_a_page_clamped_to_the_range() {
        let g = Geometry::new(300.0, 300.0, 1000.0, 0.0).unwrap();
        assert_eq!(g.step(Part::LineForward, 0.0), 16.0);
        assert_eq!(g.step(Part::LineBack, 0.0), 0.0);
        assert_eq!(g.step(Part::PageForward, 0.0), 300.0);
        assert_eq!(g.step(Part::PageForward, 600.0), 700.0);
        assert_eq!(g.step(Part::PageBack, 200.0), 0.0);
    }

    #[test]
    fn expands_half_a_second_after_the_pointer_enters_and_collapses_two_seconds_after_it_leaves() {
        let t0 = Instant::now();
        let mut e = Expansion::new(t0);
        e.pointer_entered(t0);
        assert_eq!(e.tick(t0 + Duration::from_millis(250)), Some(t0 + SHOW_DELAY));
        assert!(!e.is_expanded());
        assert_eq!(e.tick(t0 + SHOW_DELAY), None);
        assert!(e.is_expanded());
        let left = t0 + Duration::from_secs(1);
        e.pointer_exited(false, left);
        e.tick(left + Duration::from_millis(500));
        assert!(e.is_expanded());
        e.tick(left + HIDE_DELAY);
        assert!(!e.is_expanded());
    }

    #[test]
    fn leaving_before_the_show_delay_never_expands_and_returning_keeps_it_expanded() {
        let t0 = Instant::now();
        let mut e = Expansion::new(t0);
        e.pointer_entered(t0);
        e.pointer_exited(false, t0 + Duration::from_millis(200));
        e.tick(t0 + Duration::from_secs(5));
        assert!(!e.is_expanded());
        e.pointer_entered(t0 + Duration::from_secs(6));
        e.tick(t0 + Duration::from_secs(7));
        assert!(e.is_expanded());
        e.pointer_exited(false, t0 + Duration::from_secs(8));
        e.pointer_entered(t0 + Duration::from_secs(9));
        e.tick(t0 + Duration::from_secs(20));
        assert!(e.is_expanded());
    }

    #[test]
    fn a_drag_keeps_it_expanded_until_it_ends_off_the_bar() {
        let t0 = Instant::now();
        let mut e = Expansion::new(t0);
        e.pointer_entered(t0);
        e.tick(t0 + SHOW_DELAY);
        e.pointer_exited(true, t0 + Duration::from_secs(1));
        e.tick(t0 + Duration::from_secs(10));
        assert!(e.is_expanded());
        e.drag_ended(false, t0 + Duration::from_secs(10));
        e.tick(t0 + Duration::from_secs(12));
        assert!(!e.is_expanded());
    }

    #[test]
    fn the_transition_takes_a_tenth_of_a_second_linearly() {
        let t0 = Instant::now();
        let mut e = Expansion::new(t0);
        e.pointer_entered(t0);
        let at = t0 + SHOW_DELAY;
        e.tick(at);
        assert_eq!(e.progress(at), 0.0);
        assert!((e.progress(at + Duration::from_millis(50)) - 0.5).abs() < 0.01);
        assert!(e.animating(at + Duration::from_millis(50)));
        assert_eq!(e.progress(at + TRANSITION), 1.0);
        assert!(!e.animating(at + TRANSITION));
    }

    #[test]
    fn thumb_colours_by_state() {
        let c = Colors::new(true);
        assert_eq!(c.thumb(false, false, false), c.collapsed_thumb);
        assert_eq!(c.thumb(true, false, false), c.thumb);
        assert_eq!(c.thumb(false, true, false), c.thumb_hover);
        assert_eq!(c.thumb(true, true, true), c.thumb_pressed);
        // Over the dark track (#1F1F1F at 0.9 on #242424 = #202020) these read #4D4D4D, #797979 and #A6A6A6, as
        // sampled from the C# app.
        let over = |fg: Hsla| {
            let bg = 32.0 / 255.0;
            let fg = fg.to_rgb();
            ((fg.r * fg.a + bg * (1.0 - fg.a)) * 255.0).round() as u8
        };
        assert_eq!(over(c.thumb), 0x4D);
        assert_eq!(over(c.thumb_hover), 0x79);
        assert_eq!(over(c.thumb_pressed), 0xA6);
        assert_eq!(over(c.collapsed_thumb), 0x85);
        assert_eq!(over(Colors::new(false).collapsed_thumb), 0x7A);
    }

    #[test]
    fn a_viewer_is_laid_out_again_when_the_space_it_kept_for_the_bar_is_wrong() {
        // Told what the layout kept: the last frame doesn't count. A page shown for the first time (no space kept, a
        // new bar state) that overflows, and one shown again that now fits but kept the space of its last showing.
        assert!(lay_out_again(Some(false), true, true));
        assert!(lay_out_again(Some(true), false, false));
        assert!(!lay_out_again(Some(true), false, true));
        assert!(!lay_out_again(Some(false), true, false));
        // Not told: the last frame stands in for the layout.
        assert!(lay_out_again(None, false, true));
        assert!(!lay_out_again(None, true, true));
    }

    #[test]
    fn space_is_kept_only_for_an_always_expanded_bar_over_overflowing_content() {
        assert_eq!(reserved_space(false, true), 0.0);
        assert_eq!(reserved_space(true, false), 0.0);
        assert_eq!(reserved_space(true, true), SIZE);
    }

    #[test]
    fn arrows_fit_the_8px_icon_at_the_button_centre() {
        let up = arrow_points(Arrow::Up, (8.0, 8.0));
        let xs = up.map(|p| p.0);
        let ys = up.map(|p| p.1);
        let w = xs.iter().cloned().fold(f32::MIN, f32::max) - xs.iter().cloned().fold(f32::MAX, f32::min);
        let h = ys.iter().cloned().fold(f32::MIN, f32::max) - ys.iter().cloned().fold(f32::MAX, f32::min);
        assert!((w - 8.0).abs() < 0.001 && h < 8.0, "{w} {h}");
        // The up arrow's apex is its top point, at the centre column.
        assert_eq!(up[4].0, 8.0);
        assert!(up[4].1 < 8.0);
        let down = arrow_points(Arrow::Down, (8.0, 8.0));
        assert!(down[2].1 > 8.0);
        let left = arrow_points(Arrow::Left, (8.0, 8.0));
        assert!(left[1].0 < 8.0 && left[1].1 == 8.0);
        let right = arrow_points(Arrow::Right, (8.0, 8.0));
        assert!(right[4].0 > 8.0 && right[4].1 == 8.0);
    }

    fn b(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn bars_sit_on_the_right_and_bottom_edges_short_of_the_corner() {
        let viewport = b(10.0, 20.0, 300.0, 200.0);
        let tall = size(px(300.0), px(800.0));
        assert_eq!(layout(viewport, tall, true, true), [Some(b(294.0, 20.0, 16.0, 200.0)), None, None]);
        let both = size(px(900.0), px(800.0));
        assert_eq!(layout(viewport, both, true, true), [Some(b(294.0, 20.0, 16.0, 184.0)), Some(b(10.0, 204.0, 284.0, 16.0)), Some(b(294.0, 204.0, 16.0, 16.0))]);
        // A viewer without a horizontal bar never shows one.
        assert_eq!(layout(viewport, both, true, false), [Some(b(294.0, 20.0, 16.0, 200.0)), None, None]);
        assert_eq!(layout(viewport, size(px(300.0), px(200.0)), true, true), [None, None, None]);
    }

    #[test]
    fn the_menu_lists_the_fluent_entries_in_order_with_their_separators() {
        let labels = |o: Orientation| MENU.map(|row| row.map(|c| sharex_l10n::tr(c.label(o))).unwrap_or("-")).join(", ");
        assert_eq!(labels(Orientation::Vertical), "Scroll Here, -, Top, Bottom, -, Page Up, Page Down, -, Scroll Up, Scroll Down");
        assert_eq!(labels(Orientation::Horizontal), "Scroll Here, -, Left Edge, Right Edge, -, Page Left, Page Right, -, Scroll Left, Scroll Right");
    }

    #[test]
    fn menu_entries_scroll_to_the_ends_by_a_page_or_by_a_line_and_never_past_the_range() {
        // The C# Inspect window: a 462px bar over 788.4px of content, a range of 326.4.
        let g = Geometry::new(462.0, 462.0, 788.4, 100.0).unwrap();
        let range = 788.4 - 462.0;
        assert_eq!(g.command(Command::Home, 0.0), Some(0.0));
        assert_eq!(g.command(Command::End, 0.0), Some(range));
        assert_eq!(g.command(Command::PageBack, 0.0), Some(0.0));
        assert_eq!(g.command(Command::PageForward, 0.0), Some(range));
        assert_eq!(g.command(Command::LineBack, 0.0), Some(84.0));
        assert_eq!(g.command(Command::LineForward, 0.0), Some(116.0));
        // Nothing is disabled at the ends: the entries just stay there.
        let top = Geometry::new(462.0, 462.0, 788.4, 0.0).unwrap();
        assert_eq!(top.command(Command::PageBack, 0.0), Some(0.0));
        assert_eq!(top.command(Command::LineBack, 0.0), Some(0.0));
        let bottom = Geometry::new(462.0, 462.0, 788.4, range).unwrap();
        assert_eq!(bottom.command(Command::LineForward, 0.0), Some(range));
    }

    #[test]
    fn scroll_here_divides_the_point_on_the_whole_bar_by_the_track_between_the_buttons() {
        // In the C# app, a right click 141px down the Inspect window's 462px bar, with a 239px thumb (831px of
        // content), scrolled to 141/430 of the range: the thumb went to 79px down the bar, where the point measured
        // from the track would have put it at 71px.
        let g = Geometry::new(462.0, 462.0, 831.2, 0.0).unwrap();
        assert!((g.thumb.unwrap().1 - 239.0).abs() < 0.5);
        let range = 831.2 - 462.0;
        let offset = g.command(Command::ScrollHere, 141.0).unwrap();
        assert!((offset - range * 141.0 / 430.0).abs() < 0.001, "{offset}");
        let thumb = Geometry::new(462.0, 462.0, 831.2, offset).unwrap().thumb.unwrap().0;
        assert!((thumb - 79.0).abs() < 1.0, "{thumb}");
        // On the top button it still scrolls a little; past the track's length it stops at the end.
        assert_eq!(g.command(Command::ScrollHere, 5.0), Some(range * 5.0 / 430.0));
        assert_eq!(g.command(Command::ScrollHere, 455.0), Some(range));
        // A release above or before the bar (the press began on it) clamps too.
        assert_eq!(g.command(Command::ScrollHere, -20.0), Some(0.0));
    }

    #[test]
    fn scroll_here_does_nothing_when_the_thumb_fills_the_track() {
        // A 60px bar has a 28px track, which a 27.1px thumb leaves room in.
        let fits = Geometry::new(60.0, 30.0, 31.0, 0.0).unwrap();
        assert!(fits.command(Command::ScrollHere, 30.0).is_some());
        // A 48px bar has a 16px track, which the shortest thumb fills.
        let fills = Geometry::new(48.0, 48.0, 400.0, 0.0).unwrap();
        assert_eq!(fills.thumb, Some((16.0, 16.0)));
        assert_eq!(fills.command(Command::ScrollHere, 30.0), None);
        // A bar too short for any thumb still scrolls (the hidden thumb counts as none).
        let tiny = Geometry::new(40.0, 40.0, 400.0, 0.0).unwrap();
        assert_eq!(tiny.thumb, None);
        assert_eq!(tiny.command(Command::ScrollHere, 4.0), Some(180.0));
    }

    #[test]
    fn a_horizontal_bar_measures_along_x_and_across_from_the_top() {
        let origin = point(px(10.0), px(204.0));
        assert_eq!(Orientation::Horizontal.along_across(origin, point(px(50.0), px(217.0))), (40.0, 13.0));
        assert_eq!(Orientation::Vertical.along_across(origin, point(px(50.0), px(217.0))), (13.0, 40.0));
    }

    /// A no-wrap text area as GPUI Kit hands it to the bar: the text `input` wide and high at (100, 50), editor padding
    /// `px` and `py`, and its longest line `line` px wide in a `lines` px tall text (`EditorScrollbarLayout::new`,
    /// `layout_lines`'s scroll size).
    fn kit(input: (f32, f32), px_: f32, py: f32, line: f32, lines: f32) -> (Bounds<Pixels>, gpui::Size<Pixels>) {
        let scroll_w = if line + 10.0 > input.0 { line + 10.0 } else { line };
        let viewport = Bounds::new(point(px(100.0), px(50.0 - py)), size(px(input.0 + px_), px(input.1 + 2.0 * py)));
        let content = size(px(scroll_w + px_ + 10.0), px(lines.max(input.1) + 2.0 * py));
        (viewport, content)
    }

    #[test]
    fn a_no_wrap_text_areas_thumb_reaches_the_end_of_its_scroll() {
        // History statistics: the text 583 wide and 400 high, editor padding 8 and 2, a 1000px line. GPUI Kit scrolls
        // it 1010 - 583 = 427px, and hands the bar 10px more.
        let (viewport, content) = kit((583.0, 400.0), 8.0, 2.0, 1000.0, 300.0);
        assert_eq!(f32::from(content.width - viewport.size.width), 437.0);
        let (v, c) = text_area_geometry(viewport, content, true, None, 0.0);
        assert_eq!(v, viewport);
        assert_eq!(f32::from(c.width - v.size.width), 427.0);
        let along = |offset: f32| Geometry::new(f32::from(v.size.width), f32::from(v.size.width), f32::from(c.width), offset).unwrap().thumb.unwrap();
        // At the start the thumb is at the start of the track, in the middle in the middle, and at GPUI Kit's limit
        // it touches the end of the track (the bar less its arrow buttons).
        assert_eq!(along(0.0).0, SIZE);
        let (start, len) = along(213.5);
        assert!((start + len / 2.0 - f32::from(v.size.width) / 2.0).abs() < 0.01);
        let (start, len) = along(427.0);
        assert!((start + len - (f32::from(v.size.width) - SIZE)).abs() < 0.01);
        // GPUI Kit's own range left the thumb short of it at the same offset.
        let (start, len) = Geometry::new(f32::from(viewport.size.width), f32::from(viewport.size.width), f32::from(content.width), 427.0).unwrap().thumb.unwrap();
        assert!(start + len < f32::from(viewport.size.width) - SIZE - 1.0);
    }

    #[test]
    fn a_no_wrap_text_area_that_fits_shows_no_sideways_bar() {
        // A line 5px short of the edge: GPUI Kit keeps it within the margin and scrolls 5px; one far short scrolls none.
        let (viewport, content) = kit((583.0, 400.0), 8.0, 2.0, 578.0, 300.0);
        let (v, c) = text_area_geometry(viewport, content, true, None, 0.0);
        assert_eq!(f32::from(c.width - v.size.width), 5.0);
        let (viewport, content) = kit((583.0, 400.0), 8.0, 2.0, 400.0, 300.0);
        let (v, c) = text_area_geometry(viewport, content, true, None, 0.0);
        assert_eq!(c.width, v.size.width);
        assert_eq!(layout(v, c, true, true), [None, None, None]);
    }

    #[test]
    fn a_clipped_text_areas_bars_lie_inside_its_editor_padding() {
        let (viewport, content) = kit((583.0, 400.0), 8.0, 2.0, 1000.0, 700.0);
        let (v, c) = text_area_geometry(viewport, content, true, Some((px(8.0), px(2.0))), 0.0);
        // The text's own room, as C#'s scroll viewer inside the padding.
        assert_eq!(v, Bounds::new(point(px(100.0), px(50.0)), size(px(583.0), px(400.0))));
        // The same ranges as unclipped: 427 sideways, 300 down.
        assert_eq!((f32::from(c.width - v.size.width), f32::from(c.height - v.size.height)), (427.0, 300.0));
        let [vertical, horizontal, corner] = layout(v, c, true, true);
        assert_eq!(vertical, Some(Bounds::new(point(px(667.0), px(50.0)), size(px(16.0), px(384.0)))));
        assert_eq!(horizontal, Some(Bounds::new(point(px(100.0), px(434.0)), size(px(567.0), px(16.0)))));
        assert!(corner.is_some());
    }

    #[test]
    fn a_wrapping_text_areas_bar_is_unchanged() {
        // Outside a clip a wrapping box keeps GPUI Kit's geometry as it is (the renderer doesn't touch it).
        assert!(!adjusts(false, false));
        assert!(adjusts(true, false) && adjusts(false, true) && adjusts(true, true));
        // The vertical range GPUI Kit hands the bar is already its own limit, so it's kept as it is.
        let (viewport, content) = kit((583.0, 400.0), 8.0, 2.0, 500.0, 700.0);
        let (v, c) = text_area_geometry(viewport, content, false, None, 0.0);
        assert_eq!((v, f32::from(c.height - v.size.height)), (viewport, 300.0));
    }

    #[test]
    fn a_wrap_rooms_bar_lies_at_the_rooms_edge() {
        // The OCR result box: the text area runs GPUI Kit's 10px margin past its room, so the viewport it hands the bar
        // ends 10px past the room's edge. The bar goes back to that edge, with the same range down.
        assert!(adjusts(false, true));
        let (viewport, content) = kit((392.0, 400.0), 9.0, 7.0, 380.0, 900.0);
        let (v, c) = text_area_geometry(viewport, content, false, None, crate::text_area::WRAP_MARGIN);
        assert_eq!(v, Bounds::new(viewport.origin, size(viewport.size.width - px(10.0), viewport.size.height)));
        assert_eq!(f32::from(c.height - v.size.height), f32::from(content.height - viewport.size.height));
        let [vertical, horizontal, _] = layout(v, c, true, true);
        assert_eq!(vertical.map(|b| b.right()), Some(viewport.right() - px(10.0)));
        assert_eq!(horizontal, None);
        // `clipped_wrapping`: the clip's editor padding comes off as well, so the bar lies at the clip's edge.
        let (v, c) = text_area_geometry(viewport, content, false, Some((px(4.0), px(0.0))), crate::text_area::WRAP_MARGIN);
        let [vertical, _, _] = layout(v, c, true, true);
        assert_eq!(vertical.map(|b| b.right()), Some(viewport.right() - px(4.0) - px(10.0)));
    }

    mod wheel {
        use super::super::*;

        /// Linux's 3 lines a notch, as GPUI reports it.
        const LINUX: (f32, f32) = (3.0, 3.0);

        /// A notch's step at the default setting.
        const STEP: (f32, f32) = (WHEEL_STEP, WHEEL_STEP);

        fn lines(x: f32, y: f32) -> ScrollDelta {
            ScrollDelta::Lines(point(x, y))
        }

        /// One step down from `offset` by `lines` of GPUI's lines on a vertical viewer that scrolls `max`.
        fn down(offset: f32, lines_y: f32, max: f32) -> Option<(f32, f32)> {
            let notches = wheel_notches(lines(0.0, lines_y), false, LINUX).unwrap();
            wheel_offset((0.0, offset), notches, false, (0.0, max), STEP)
        }

        #[test]
        fn a_notch_scrolls_50px() {
            // GPUI's wheel down is a negative y; its offsets are 0 or less.
            assert_eq!(down(0.0, -3.0, 1000.0), Some((0.0, -50.0)));
            assert_eq!(down(-200.0, 3.0, 1000.0), Some((0.0, -150.0)));
        }

        #[test]
        fn three_notches_scroll_150px() {
            assert_eq!(down(0.0, -9.0, 1000.0), Some((0.0, -150.0)));
        }

        #[test]
        fn windows_lines_per_notch_set_the_step() {
            let default = crate::sys::DEFAULT_WHEEL_AMOUNT;
            assert_eq!(notch_step(default, 400.0), WHEEL_STEP);
            // Twice the default lines a notch in the Mouse settings scroll twice as far: GPUI's 6 lines are one notch
            // of 100px.
            let notches = wheel_notches(lines(0.0, -6.0), false, (6.0, 3.0)).unwrap();
            let step = (notch_step(3.0, 400.0), notch_step(default * 2.0, 400.0));
            assert_eq!(step.1, WHEEL_STEP * 2.0);
            assert_eq!(wheel_offset((0.0, 0.0), notches, false, (0.0, 1000.0), step), Some((0.0, -100.0)));
            // "One screen at a time" (`WHEEL_PAGESCROLL`) scrolls a viewport a notch.
            let page = u32::MAX as f32;
            let notches = wheel_notches(lines(0.0, -page), false, (page, 3.0)).unwrap();
            let step = (notch_step(3.0, 300.0), notch_step(page, 400.0));
            assert_eq!(wheel_offset((0.0, 0.0), notches, false, (0.0, 1000.0), step), Some((0.0, -400.0)));
        }

        #[test]
        fn the_step_stops_at_both_ends() {
            assert_eq!(down(-980.0, -3.0, 1000.0), Some((0.0, -1000.0)));
            assert_eq!(down(-20.0, 3.0, 1000.0), Some((0.0, 0.0)));
        }

        #[test]
        fn no_step_at_an_end_goes_on_to_the_viewer_around() {
            assert_eq!(down(-1000.0, -3.0, 1000.0), None);
            assert_eq!(down(0.0, 3.0, 1000.0), None);
            // Content that fits doesn't scroll.
            assert_eq!(down(0.0, -3.0, 0.0), None);
        }

        #[test]
        fn shift_alone_scrolls_sideways() {
            // X11 and Wayland move a Shift step onto x, three lines a notch.
            let notches = wheel_notches(lines(-3.0, 0.0), true, LINUX).unwrap();
            assert_eq!(wheel_offset((0.0, 0.0), notches, true, (500.0, 1000.0), STEP), Some((-50.0, 0.0)));
            // Windows moves it onto x too, scaled by the characters a notch.
            let notches = wheel_notches(lines(-4.0, 0.0), true, (3.0, 4.0)).unwrap();
            assert_eq!(wheel_offset((0.0, 0.0), notches, true, (500.0, 1000.0), STEP), Some((-50.0, 0.0)));
            // A viewer that only scrolls up and down doesn't move, so the one around it can.
            assert_eq!(wheel_offset((0.0, 0.0), notches, true, (0.0, 1000.0), STEP), None);
            // Shift with another modifier stays vertical, as `KeyModifiers == Shift` doesn't hold.
            assert_eq!(wheel_offset((0.0, 0.0), notches, false, (500.0, 1000.0), STEP), Some((0.0, -50.0)));
        }

        #[test]
        fn a_horizontal_wheel_scrolls_sideways() {
            let notches = wheel_notches(lines(-3.0, 0.0), false, LINUX).unwrap();
            assert_eq!(wheel_offset((0.0, 0.0), notches, false, (500.0, 1000.0), STEP), Some((-50.0, 0.0)));
        }

        #[test]
        fn touchpad_pixels_stay_gpuis() {
            assert_eq!(wheel_notches(ScrollDelta::Pixels(point(px(0.0), px(-12.0))), false, LINUX), None);
        }

        #[test]
        fn no_lines_per_notch_is_left_alone() {
            assert_eq!(wheel_notches(lines(0.0, 0.0), false, (0.0, 0.0)), None);
            // No characters a notch (sideways off) still leaves the vertical step.
            let notches = wheel_notches(lines(0.0, -3.0), false, (3.0, 0.0)).unwrap();
            assert_eq!(wheel_offset((0.0, 0.0), notches, false, (0.0, 1000.0), STEP), Some((0.0, -50.0)));
        }

        /// A viewer for [`chain`], scrolling 1000px down from `y`.
        fn offer(moved: bool, under_pointer: bool, y: f32) -> Offer {
            Offer { moved, under_pointer, before: (0.0, y), max: (0.0, 1000.0), step: STEP }
        }

        /// A notch down, as Windows hands it out.
        const DOWN: (f64, f64) = (0.0, -1.0);

        #[test]
        fn the_innermost_viewer_that_moves_takes_the_notch() {
            // Nested viewers GPUI both moved: the inner one takes the notch, the outer one goes back.
            let offers = [offer(true, true, -100.0), offer(true, true, -300.0)];
            assert_eq!(chain(&offers, DOWN, false, false), [Some((0.0, -150.0)), Some((0.0, -300.0))]);
            // The inner one at its end: GPUI didn't move it, so the outer one takes the notch.
            let offers = [offer(false, true, -1000.0), offer(true, true, -300.0)];
            assert_eq!(chain(&offers, DOWN, false, false), [None, Some((0.0, -350.0))]);
            // A viewer elsewhere in the window is left alone.
            let offers = [offer(true, true, -100.0), offer(false, false, -300.0)];
            assert_eq!(chain(&offers, DOWN, false, false), [Some((0.0, -150.0)), None]);
        }

        #[test]
        fn a_control_that_takes_the_wheel_keeps_it() {
            // A closed combo box took the notch: GPUI moved no viewer, so none moves, under the pointer or not.
            let offers = [offer(false, true, -100.0), offer(false, true, -300.0)];
            assert_eq!(chain(&offers, DOWN, false, false), [None, None]);
        }

        #[test]
        fn a_viewer_avalonia_doesnt_move_passes_the_notch_on() {
            // Ctrl+Shift over a text box that scrolls only sideways: GPUI Kit's text area took GPUI's step sideways and
            // kept it from the page, but Avalonia's notch is vertical. The box goes back and the page under the pointer
            // takes the notch (#918).
            let notches = wheel_notches(lines(-4.0, 0.0), true, (3.0, 4.0)).unwrap();
            let text = Offer { moved: true, under_pointer: true, before: (-100.0, 0.0), max: (819.0, 0.0), step: STEP };
            let offers = [text, offer(false, true, -300.0), offer(false, false, -20.0)];
            assert_eq!(chain(&offers, notches, false, false), [Some((-100.0, 0.0)), Some((0.0, -350.0)), None]);
            // With Shift alone the box takes it sideways, 50px.
            assert_eq!(chain(&offers, notches, true, false), [Some((-150.0, 0.0)), None, None]);
            // A page at its end passes it on again, to the one around it under the pointer.
            let offers = [text, offer(false, true, -1000.0), offer(false, true, -20.0)];
            assert_eq!(chain(&offers, notches, false, false), [Some((-100.0, 0.0)), None, Some((0.0, -70.0))]);
        }

        #[test]
        fn a_text_box_that_kept_a_ctrl_shift_notch_passes_it_on() {
            // Ctrl+Shift, a notch up, over a text box at the left end of its long lines: GPUI Kit's text area couldn't
            // move it sideways and kept GPUI's step from the page all the same. The box marked the event passed on.
            let notches = wheel_notches(lines(4.0, 0.0), true, (3.0, 4.0)).unwrap();
            let centred = Offer { moved: false, under_pointer: true, before: (0.0, 0.0), max: (819.0, 0.0), step: STEP };
            let offers = [centred, offer(false, true, -300.0), offer(false, false, -20.0)];
            // The box can't move up and down, so the page under the pointer takes it.
            assert_eq!(chain(&offers, notches, false, true), [None, Some((0.0, -250.0)), None]);
            // A top-aligned box that scrolls up and down takes it itself, as Avalonia's notch stays vertical in it.
            let top = Offer { moved: false, under_pointer: true, before: (0.0, -100.0), max: (819.0, 400.0), step: STEP };
            let offers = [top, offer(false, true, -300.0)];
            assert_eq!(chain(&offers, notches, false, true), [Some((0.0, -50.0)), None]);
            // Without the mark nothing moves, as a control that took the wheel keeps it.
            assert_eq!(chain(&offers, notches, false, false), [None, None]);
        }

        #[test]
        fn only_gpuis_own_step_is_replaced() {
            let at = |y: f32| point(px(0.0), px(y));
            // Wheel down (negative y) moved the content up: GPUI's step.
            assert!(moved_by_gpui(at(-100.0), at(-178.0), point(0.0, -3.0)));
            // A horizontal viewer takes a vertical step sideways.
            assert!(moved_by_gpui(point(px(0.0), px(0.0)), point(px(-78.0), px(0.0)), point(0.0, -3.0)));
            // Not moved, or moved the other way by a handler of the viewer's own.
            assert!(!moved_by_gpui(at(-100.0), at(-100.0), point(0.0, -3.0)));
            assert!(!moved_by_gpui(at(-100.0), at(-40.0), point(0.0, -3.0)));
            // One Wayland frame with steps of opposite signs on both axes moves each axis its own way.
            assert!(moved_by_gpui(point(px(-100.0), px(-100.0)), point(px(-22.0), px(-178.0)), point(3.0, -3.0)));
        }
    }
}
