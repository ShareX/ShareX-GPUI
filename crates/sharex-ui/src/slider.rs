//! A horizontal slider in the Fluent style ShareX uses (`Slider:horizontal` in `ControlStyles.axaml`): a 4px track,
//! filled in `Accent.Border` up to the value, and a 20px thumb in `Accent.Border` with a 4px `Control.Background` ring
//! that thins to 3px when hovered.

//!
//! Like Avalonia's `Slider` it takes keyboard focus (Tab, or a click) and answers the keys it handles in
//! `Slider.OnKeyDown`: the arrow keys move by `SmallChange`, Page Up and Page Down by `LargeChange`, Home and End go
//! to the ends. See [`key_value`].
//!
//! Screen readers see a `Slider` with its value and range (UIA's RangeValue, as Avalonia's peer), named with
//! [`Slider::name`]; a screen reader's Increment and Decrement move it as the arrow keys do.

use crate::{hsla, Theme};
use gpui::{
    canvas, div, point, prelude::FluentBuilder, px, size, App, Bounds, Corners, DispatchPhase, Edges, ElementId, FocusHandle, HitboxBehavior,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, RenderOnce,
    Styled, Window,
};
use sharex_theme::Rgba8;
use std::rc::Rc;

type OnChange = Rc<dyn Fn(f32, &mut Window, &mut App)>;
type OnCommit = Rc<dyn Fn(&mut Window, &mut App)>;

const THUMB: f32 = 20.0;
const TRACK: f32 = 4.0;
/// The thumb of a compact slider ([`Slider::compact`]).
const COMPACT_THUMB: f32 = 12.0;

/// The unfilled track of Fluent's own slider template (`SliderTrackFill`): white at 40% on dark themes, black at 40% on
/// light ones.
pub fn fluent_track(p: &sharex_theme::Palette) -> sharex_theme::Rgba8 {
    if p.is_dark() { sharex_theme::Rgba8::argb(0x66FFFFFF) } else { sharex_theme::Rgba8::argb(0x66000000) }
}

#[derive(IntoElement)]
pub struct Slider {
    id: ElementId,
    value: f32,
    min: f32,
    max: f32,
    step: f32,
    small_change: f32,
    large_change: f32,
    width: f32,
    height: f32,
    track: Option<Rgba8>,
    track_height: f32,
    /// Takes the width of its column (`*`) instead of `width`.
    fill: bool,
    /// The dark editors' small slider ([`Self::compact`]).
    compact: bool,
    /// The name screen readers read out (the label beside it).
    name: Option<gpui::SharedString>,
    on_change: Option<OnChange>,
    on_commit: Option<OnCommit>,
}

impl Slider {
    pub fn new(id: impl Into<ElementId>, value: f32, min: f32, max: f32) -> Self {
        Self { id: id.into(), value, min, max, step: 1.0, small_change: 1.0, large_change: 10.0, width: 120.0, height: 32.0, track: None, track_height: TRACK, fill: false, compact: false, name: None, on_change: None, on_commit: None }
    }

    /// The values snap to multiples of `step` (`TickFrequency` with `IsSnapToTickEnabled`); 0 does not snap.
    pub fn step(mut self, step: f32) -> Self {
        self.step = step;
        self
    }

    /// The arrow keys' step (`SmallChange`, 1 by default).
    pub fn small_change(mut self, v: f32) -> Self {
        self.small_change = v;
        self
    }

    /// Page Up and Page Down's step (`LargeChange`, 10 by default).
    pub fn large_change(mut self, v: f32) -> Self {
        self.large_change = v;
        self
    }

    pub fn width(mut self, w: f32) -> Self {
        self.width = w;
        self
    }

    /// Stretches over the space its row leaves it (a `*` grid column).
    pub fn fill(mut self) -> Self {
        self.fill = true;
        self
    }

    pub fn height(mut self, h: f32) -> Self {
        self.height = h;
        self
    }

    /// The color of the unfilled track (`Background`).
    pub fn track(mut self, color: Rgba8) -> Self {
        self.track = Some(color);
        self
    }

    /// The track's thickness (4 by default). Fluent's own template draws a 2px track.
    pub fn track_height(mut self, h: f32) -> Self {
        self.track_height = h;
        self
    }

    /// The Photo editor's slider, for the windows with its look whatever ShareX's theme is: a 2px track, filled up to the
    /// value, and a light 12px thumb with a thin dark ring.
    pub fn compact(mut self) -> Self {
        (self.compact, self.track_height, self.height) = (true, 2.0, 18.0);
        self
    }

    pub fn on_change(mut self, f: impl Fn(f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }

    /// Called when a change is finished: the thumb let go (wherever the pointer is), or after a key or a screen
    /// reader moved it (`PointerReleased` with `handledEventsToo`, and `PointerCaptureLost`).
    pub fn on_commit(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_commit = Some(Rc::new(f));
        self
    }

    /// The name screen readers read out (`AutomationProperties.Name`, or the label beside the slider).
    pub fn name(mut self, name: impl Into<gpui::SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }
}

/// The value at a horizontal position: the thumb's centre travels from half a thumb in from each end.
pub fn value_at(x: f32, left: f32, width: f32, min: f32, max: f32, step: f32) -> f32 {
    value_under(x, left, width, min, max, step, THUMB)
}

fn value_under(x: f32, left: f32, width: f32, min: f32, max: f32, step: f32, thumb: f32) -> f32 {
    let travel = (width - thumb).max(1.0);
    let f = ((x - left - thumb / 2.0) / travel).clamp(0.0, 1.0);
    let v = min + f * (max - min);
    let v = if step > 0.0 { min + ((v - min) / step).round() * step } else { v };
    v.clamp(min.min(max), max.max(min))
}

const TOLERANCE: f32 = 0.0001;

/// `Slider.SnapToTick` with `IsSnapToTickEnabled` and `TickFrequency` = `step`: the closest tick, a tie going up. A
/// `step` of 0 does not snap.
fn snap_to_tick(value: f32, min: f32, max: f32, step: f32) -> f32 {
    if step <= 0.0 {
        return value;
    }
    let previous = min + ((value - min) / step).round() * step;
    let next = max.min(previous + step);
    if value >= (previous + next) * 0.5 - 1e-6 {
        next
    } else {
        previous
    }
}

/// `Slider.MoveToNextTick`: moves `direction` from `value`, snapped and clamped; when snapping brings it back to
/// where it was, goes on to the next tick instead (stopping at the ends). `None` when the value does not change.
pub fn move_to_next_tick(value: f32, min: f32, max: f32, step: f32, direction: f32) -> Option<f32> {
    if direction == 0.0 {
        return None;
    }
    if !(value.is_finite() && min.is_finite() && max.is_finite() && step.is_finite() && direction.is_finite()) || min > max {
        return None;
    }
    let up = direction > 0.0;
    let mut next = snap_to_tick((value + direction).clamp(min, max), min, max, step);
    if (next - value).abs() < TOLERANCE && !(up && (value - max).abs() < TOLERANCE) && !(!up && (value - min).abs() < TOLERANCE) && step > 0.0 {
        let tick = ((value - min) / step).round() + if up { 1.0 } else { -1.0 };
        next = min + tick * step;
    }
    let next = next.clamp(min, max);
    ((next - value).abs() > TOLERANCE).then_some(next)
}

/// A slider's range and steps.
#[derive(Clone, Copy, Debug)]
pub struct Range {
    pub min: f32,
    pub max: f32,
    /// `TickFrequency`: the values snap to it; 0 does not snap.
    pub step: f32,
    /// `SmallChange`.
    pub small: f32,
    /// `LargeChange`.
    pub large: f32,
}

/// The value a key sets (`Slider.OnKeyDown`, left to right): Left and Down move by `small` down, Right and Up up,
/// Page Down and Page Up by `large`, Home and End go to `min` and `max`. `None` for a key the slider does not handle,
/// or one that does not change the value. Keys with a modifier are not handled.
pub fn key_value(key: &str, modified: bool, value: f32, r: Range) -> Option<f32> {
    let Range { min, max, step, small, large } = r;
    if modified {
        return None;
    }
    match key {
        "left" | "down" => move_to_next_tick(value, min, max, step, -small),
        "right" | "up" => move_to_next_tick(value, min, max, step, small),
        "pageup" => move_to_next_tick(value, min, max, step, large),
        "pagedown" => move_to_next_tick(value, min, max, step, -large),
        "home" => ((min - value).abs() > TOLERANCE).then_some(min),
        "end" => ((max - value).abs() > TOLERANCE).then_some(max),
        _ => None,
    }
}

/// Whether the slider handles `key`, even when the value does not change (the key is then not passed on).
fn handles_key(key: &str) -> bool {
    matches!(key, "left" | "down" | "right" | "up" | "pageup" | "pagedown" | "home" | "end")
}

struct DragState {
    dragging: bool,
    focus: FocusHandle,
}

impl RenderOnce for Slider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = Theme::get(cx).palette.clone();
        let compact = self.compact;
        let p = if compact { sharex_theme::photo_editor::palette(&theme) } else { theme };
        let thumb_size = if compact { COMPACT_THUMB } else { THUMB };
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| DragState { dragging: false, focus: cx.focus_handle().tab_stop(true) });
        let focus = state.read(cx).focus.clone();
        let (small, large) = (self.small_change, self.large_change);
        let (value, min, max, step) = (self.value, self.min, self.max, self.step);
        let accent = p.accent_border;
        let track = self.track.unwrap_or(if compact { Rgba8::rgb(0x5A5A5A) } else { p.control_background_disabled });
        let (thumb_fill, ring) = if compact { (Rgba8::rgb(0xE6E6E6), p.control_background) } else { (accent, p.control_background) };
        let on_change = self.on_change.clone();
        let track_height = self.track_height;
        let (fill, width) = (self.fill, self.width);
        let key_change = on_change.clone();
        let step_change = on_change.clone();
        let on_commit = self.on_commit.clone();
        let (key_commit, step_commit) = (on_commit.clone(), on_commit.clone());
        let a11y = crate::a11y::RangeA11y::new(self.name.clone().unwrap_or_default(), value as f64, min as f64, max as f64, small as f64);
        let on_step: Rc<dyn Fn(bool, &mut Window, &mut App)> = Rc::new(move |up, window, cx| {
            let key = if up { "right" } else { "left" };
            if let (Some(v), Some(f)) = (key_value(key, false, value, Range { min, max, step, small, large }), &step_change) {
                f(v, window, cx);
                if let Some(c) = &step_commit {
                    c(window, cx);
                }
            }
        });
        let canvas = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds: Bounds<Pixels>, hitbox, window, cx| {
                let w = f32::from(bounds.size.width);
                let left = f32::from(bounds.origin.x);
                let cy = bounds.origin.y + bounds.size.height / 2.0;
                let f = if max > min { ((value - min) / (max - min)).clamp(0.0, 1.0) } else { 0.0 };
                let thumb_x = left + thumb_size / 2.0 + f * (w - thumb_size).max(0.0);
                let track_bounds = Bounds::new(point(bounds.origin.x, cy - px(track_height / 2.0)), size(bounds.size.width, px(track_height)));
                let r = Corners::all(px(track_height / 2.0));
                window.paint_quad(gpui::quad(track_bounds, r, hsla(track), Edges::default(), gpui::transparent_black(), gpui::BorderStyle::Solid));
                let filled = Bounds::new(track_bounds.origin, size(px(thumb_x - left), px(track_height)));
                window.paint_quad(gpui::quad(filled, r, hsla(accent), Edges::default(), gpui::transparent_black(), gpui::BorderStyle::Solid));
                let hovered = hitbox.is_hovered(window) || state.read(cx).dragging;
                let ring_width = if compact { 1.0 } else if hovered { 3.0 } else { 4.0 };
                let thumb = Bounds::new(point(px(thumb_x - thumb_size / 2.0), cy - px(thumb_size / 2.0)), size(px(thumb_size), px(thumb_size)));
                window.paint_quad(gpui::quad(thumb, Corners::all(px(thumb_size / 2.0)), hsla(thumb_fill), Edges::all(px(ring_width)), hsla(ring), gpui::BorderStyle::Solid));
                window.set_cursor_style(gpui::CursorStyle::Arrow, &hitbox);

                let set = {
                    let on_change = on_change.clone();
                    move |x: f32, window: &mut Window, cx: &mut App| {
                        let v = value_under(x, left, w, min, max, step, thumb_size);
                        if let Some(f) = &on_change {
                            f(v, window, cx);
                        }
                    }
                };
                let hb = hitbox.clone();
                let st = state.clone();
                let focus = state.read(cx).focus.clone();
                let set_down = set.clone();
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && e.button == MouseButton::Left && hb.is_hovered(window) {
                        st.update(cx, |s, _| s.dragging = true);
                        window.focus(&focus, cx);
                        set_down(f32::from(e.position.x), window, cx);
                        cx.stop_propagation();
                    }
                });
                let st = state.clone();
                let move_commit = on_commit.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && st.read(cx).dragging {
                        if e.pressed_button == Some(MouseButton::Left) {
                            set(f32::from(e.position.x), window, cx);
                        } else {
                            // The button came up where this did not see it (outside the window).
                            st.update(cx, |s, _| s.dragging = false);
                            if let Some(c) = &move_commit {
                                c(window, cx);
                            }
                        }
                        window.refresh();
                    }
                });
                let st = state.clone();
                let up_commit = on_commit.clone();
                window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && e.button == MouseButton::Left && st.read(cx).dragging {
                        st.update(cx, |s, _| s.dragging = false);
                        if let Some(c) = &up_commit {
                            c(window, cx);
                        }
                        window.refresh();
                    }
                });
            },
        )
        .size_full();
        a11y.apply(div().id(self.id.clone()), gpui::Role::Slider, on_step)
            .track_focus(&focus)
            .on_key_down(move |e: &KeyDownEvent, window, cx| {
                let key = e.keystroke.key.as_str();
                if e.keystroke.modifiers.modified() || !handles_key(key) {
                    return;
                }
                cx.stop_propagation();
                if let (Some(v), Some(f)) = (key_value(key, false, value, Range { min, max, step, small, large }), &key_change) {
                    f(v, window, cx);
                    if let Some(c) = &key_commit {
                        c(window, cx);
                    }
                }
            })
            .map(|d| if fill { d.flex_1().min_w_0() } else { d.w(px(width)) })
            .h(px(self.height))
            .child(canvas)
            .child(crate::focus::adorner_for(&focus, &p))
    }
}

#[cfg(test)]
mod tests {
    use super::{key_value, move_to_next_tick, value_at, Range};

    fn key(k: &str, v: f32, min: f32, max: f32, step: f32, small: f32, large: f32) -> Option<f32> {
        key_value(k, false, v, Range { min, max, step, small, large })
    }

    #[test]
    fn arrows_move_by_the_small_change_and_stop_at_the_ends() {
        // The spacing sliders: 50 to 100 (a made up range), SmallChange 5, LargeChange 25, snapping to whole numbers.
        assert_eq!(key("right", 60.0, 50.0, 100.0, 1.0, 5.0, 25.0), Some(65.0));
        assert_eq!(key("up", 60.0, 50.0, 100.0, 1.0, 5.0, 25.0), Some(65.0));
        assert_eq!(key("left", 60.0, 50.0, 100.0, 1.0, 5.0, 25.0), Some(55.0));
        assert_eq!(key("down", 60.0, 50.0, 100.0, 1.0, 5.0, 25.0), Some(55.0));
        assert_eq!(key("right", 98.0, 50.0, 100.0, 1.0, 5.0, 25.0), Some(100.0));
        assert_eq!(key("right", 100.0, 50.0, 100.0, 1.0, 5.0, 25.0), None);
        assert_eq!(key("left", 50.0, 50.0, 100.0, 1.0, 5.0, 25.0), None);
        assert_eq!(key("left", 52.0, 50.0, 100.0, 1.0, 5.0, 25.0), Some(50.0));
    }

    #[test]
    fn pages_move_by_the_large_change_and_home_end_go_to_the_ends() {
        assert_eq!(key("pageup", 60.0, 50.0, 100.0, 1.0, 5.0, 25.0), Some(85.0));
        assert_eq!(key("pagedown", 60.0, 50.0, 100.0, 1.0, 5.0, 25.0), Some(50.0));
        assert_eq!(key("pageup", 90.0, 50.0, 100.0, 1.0, 5.0, 25.0), Some(100.0));
        assert_eq!(key("home", 60.0, 50.0, 100.0, 1.0, 5.0, 25.0), Some(50.0));
        assert_eq!(key("end", 60.0, 50.0, 100.0, 1.0, 5.0, 25.0), Some(100.0));
        assert_eq!(key("home", 50.0, 50.0, 100.0, 1.0, 5.0, 25.0), None);
        assert_eq!(key("end", 100.0, 50.0, 100.0, 1.0, 5.0, 25.0), None);
    }

    #[test]
    fn other_keys_and_modified_keys_are_not_handled() {
        assert_eq!(key("a", 60.0, 0.0, 100.0, 1.0, 1.0, 10.0), None);
        assert_eq!(key("enter", 60.0, 0.0, 100.0, 1.0, 1.0, 10.0), None);
        assert_eq!(key_value("right", true, 60.0, Range { min: 0.0, max: 100.0, step: 1.0, small: 1.0, large: 10.0 }), None);
    }

    #[test]
    fn reversed_or_non_finite_bounds_do_not_panic() {
        assert_eq!(move_to_next_tick(5.0, 10.0, 0.0, 1.0, 1.0), None);
        assert_eq!(move_to_next_tick(5.0, f32::NAN, 10.0, 1.0, 1.0), None);
        assert_eq!(move_to_next_tick(5.0, 0.0, f32::NAN, 1.0, 1.0), None);
        assert_eq!(move_to_next_tick(f32::NAN, 0.0, 10.0, 1.0, 1.0), None);
    }

    #[test]
    fn a_step_larger_than_the_change_still_moves_to_the_next_tick() {
        // Snapping to 10 would bring 50 + 1 back to 50: the next tick is taken (`MoveToNextTick`).
        assert_eq!(move_to_next_tick(50.0, 10.0, 100.0, 10.0, 1.0), Some(60.0));
        assert_eq!(move_to_next_tick(50.0, 10.0, 100.0, 10.0, -1.0), Some(40.0));
        assert_eq!(move_to_next_tick(100.0, 10.0, 100.0, 10.0, 1.0), None);
        // Without snapping the change is taken as it is.
        assert_eq!(move_to_next_tick(0.5, 0.0, 1.0, 0.0, 0.25), Some(0.75));
        assert_eq!(move_to_next_tick(0.9, 0.0, 1.0, 0.0, 0.25), Some(1.0));
    }

    #[test]
    fn values_follow_the_thumb_travel_and_snap() {
        // 120 wide: the thumb centre goes from 10 to 110.
        assert_eq!(value_at(10.0, 0.0, 120.0, 1.0, 30.0, 1.0), 1.0);
        assert_eq!(value_at(110.0, 0.0, 120.0, 1.0, 30.0, 1.0), 30.0);
        assert_eq!(value_at(60.0, 0.0, 120.0, 0.0, 100.0, 1.0), 50.0);
        assert_eq!(value_at(-50.0, 0.0, 120.0, 0.0, 100.0, 1.0), 0.0);
        assert_eq!(value_at(61.0, 0.0, 120.0, 0.0, 1.0, 0.01), 0.51);
    }
}
