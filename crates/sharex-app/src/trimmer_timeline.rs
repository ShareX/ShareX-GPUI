//! The trimmers' timeline (`VideoTrimmerTimeline` and `AnimatedGifTrimmerTimeline`, which draw and drag alike): a
//! filmstrip of twelve frames, the parts cut off shaded, the selection framed in the accent with a halo, its two
//! handles, and the playhead. A press near a handle on the track drags it, anywhere else the playhead; the drag goes
//! on outside the control. Keys are the host's: the video moves in seconds, the GIF in frames.

use gpui::{
    canvas, div, point, px, size, AnyElement, Bounds, Context, Corners, DispatchPhase, Edges, FocusHandle, Hitbox, HitboxBehavior,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, RenderImage,
    SharedString, Styled, Window,
};
use sharex_theme::{Palette, Rgba8};
use sharex_ui::hsla;
use std::sync::Arc;

/// The filmstrip's cells.
pub(crate) const CELLS: usize = 12;
const INSET: f32 = 14.0;
const TRACK_TOP: f32 = 12.0;
const TRACK_HEIGHT: f32 = 48.0;
const TRACK_BOTTOM: f32 = TRACK_TOP + TRACK_HEIGHT;
/// `Height="72"`.
pub(crate) const TIMELINE_HEIGHT: f32 = 72.0;

/// What a press on the timeline moves (`_drag`): a handle when it is within 12 px of one on the track, else the
/// playhead.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Drag {
    Start,
    End,
    Playhead,
}

/// `OnPointerPressed`: `x` and `y` in the timeline, `left` and `right` the handles' x.
pub(crate) fn hit(x: f32, y: f32, left: f32, right: f32) -> Drag {
    let (ds, de) = ((x - left).abs(), (x - right).abs());
    if (TRACK_TOP - 3.0..=TRACK_BOTTOM + 3.0).contains(&y) && ds.min(de) <= 12.0 {
        if ds < de { Drag::Start } else { Drag::End }
    } else {
        Drag::Playhead
    }
}

/// `TrackWidth`.
fn track_width(width: f32) -> f32 {
    (width - INSET * 2.0).max(1.0)
}

/// `X(value)`.
pub(crate) fn x_of(value: f64, duration: f64, width: f32) -> f32 {
    INSET + (value / duration.max(0.001)) as f32 * track_width(width)
}

/// `UpdatePosition`: the time at `x`.
pub(crate) fn value_at(x: f32, duration: f64, width: f32) -> f64 {
    (((x - INSET) / track_width(width)).clamp(0.0, 1.0) as f64) * duration
}

/// A filmstrip frame and its size; the `i`th fills the `i`th of the [`CELLS`].
#[derive(Clone)]
pub(crate) struct Cell {
    pub image: Arc<RenderImage>,
    pub size: (u32, u32),
}

/// What the timeline shows, in seconds.
pub(crate) struct TimelineModel {
    /// There is something loaded; else only the empty track is drawn.
    pub loaded: bool,
    pub duration: f64,
    pub start: f64,
    pub end: f64,
    pub position: f64,
    pub cells: Vec<Cell>,
}

/// The window the timeline drags for.
pub(crate) trait TimelineHost: 'static + Sized {
    /// `CanEdit`: presses do nothing otherwise.
    fn timeline_can_edit(&self) -> bool;
    fn timeline_drag(&self) -> Option<Drag>;
    fn set_timeline_drag(&mut self, drag: Option<Drag>);
    /// `UpdatePosition`: the dragged handle or the playhead to `seconds`.
    fn timeline_drag_to(&mut self, drag: Drag, seconds: f64, window: &mut Window, cx: &mut Context<Self>);
}

/// `Render` and the pointer handling of the timeline, with the host's keys (`on_key`) while it has `focus`.
pub(crate) fn timeline<V: TimelineHost>(
    id: &'static str,
    name: &'static str,
    model: TimelineModel,
    focus: &FocusHandle,
    p: &Palette,
    on_key: impl Fn(&mut V, &KeyDownEvent, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    let track = p.control_background;
    let accent = p.accent_start;
    // `AccentPalette.GetHaloColor` and `GetTextColorOn`.
    let halo = if sharex_theme::accent::contrast_ratio(accent, Rgba8::BLACK) >= sharex_theme::accent::contrast_ratio(accent, Rgba8::WHITE) {
        Rgba8::BLACK
    } else {
        Rgba8::WHITE
    };
    let grip = p.accent_foreground;
    let view = cx.entity().downgrade();
    let paint_focus = focus.clone();
    let quad = |b: Bounds<Pixels>, r: f32, fill: Rgba8, border: f32, border_color: Rgba8| {
        gpui::quad(b, Corners::all(px(r)), hsla(fill), Edges::all(px(border)), hsla(border_color), gpui::BorderStyle::Solid)
    };
    let surface = canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds: Bounds<Pixels>, hitbox: Hitbox, window, _cx| {
            let o = bounds.origin;
            let width = f32::from(bounds.size.width);
            let at = |x: f32, y: f32, w: f32, h: f32| Bounds::new(point(o.x + px(x), o.y + px(y)), size(px(w), px(h)));
            let tw = track_width(width);
            window.paint_quad(quad(at(INSET, TRACK_TOP, tw, TRACK_HEIGHT), 4.0, track, 0.0, Rgba8::TRANSPARENT));
            if !model.loaded {
                return;
            }
            let x = |v: f64| x_of(v, model.duration, width);
            // The filmstrip: each frame fills its cell, cropped to the middle (`DrawImage` with a centred source).
            let cell_w = tw / CELLS as f32;
            for (i, Cell { image, size: (iw, ih) }) in model.cells.iter().enumerate().take(CELLS) {
                let cx0 = INSET + i as f32 * cell_w;
                let cell = at(cx0, TRACK_TOP, cell_w, TRACK_HEIGHT);
                let scale = (cell_w / (*iw).max(1) as f32).max(TRACK_HEIGHT / (*ih).max(1) as f32);
                let (sw, sh) = (*iw as f32 * scale, *ih as f32 * scale);
                let image_bounds = at(cx0 + (cell_w - sw) / 2.0, TRACK_TOP + (TRACK_HEIGHT - sh) / 2.0, sw, sh);
                let (first, last) = (i == 0, i == CELLS - 1);
                let r = px(4.0);
                let z = px(0.0);
                let corners = Corners { top_left: if first { r } else { z }, bottom_left: if first { r } else { z }, top_right: if last { r } else { z }, bottom_right: if last { r } else { z } };
                let _ = window.paint_image(cell, image_bounds, corners, image.clone(), 0, false);
            }
            // The parts cut off, shaded.
            let shade = Rgba8::argb(0xB4000000);
            let (left, right) = (x(model.start), x(model.end));
            if left > INSET {
                let b = at(INSET, TRACK_TOP, left - INSET, TRACK_HEIGHT);
                window.paint_quad(gpui::quad(b, Corners { top_left: px(4.0), bottom_left: px(4.0), ..Default::default() }, hsla(shade), Edges::default(), gpui::transparent_black(), gpui::BorderStyle::Solid));
            }
            let full = x(model.duration);
            if full > right {
                let b = at(right, TRACK_TOP, full - right, TRACK_HEIGHT);
                window.paint_quad(gpui::quad(b, Corners { top_right: px(4.0), bottom_right: px(4.0), ..Default::default() }, hsla(shade), Edges::default(), gpui::transparent_black(), gpui::BorderStyle::Solid));
            }
            // The frame: a 4px halo pen, then the 2px accent pen, both centred on the selection's outline.
            let (fx, fy, fw, fh) = (left, TRACK_TOP - 1.0, right - left, TRACK_HEIGHT + 2.0);
            window.paint_quad(quad(at(fx - 2.0, fy - 2.0, fw + 4.0, fh + 4.0), 6.0, Rgba8::TRANSPARENT, 4.0, halo));
            window.paint_quad(quad(at(fx - 1.0, fy - 1.0, fw + 2.0, fh + 2.0), 5.0, Rgba8::TRANSPARENT, 2.0, accent));
            // The handles, with their grip.
            for hx in [left, right] {
                window.paint_quad(quad(at(hx - 5.5, TRACK_TOP - 3.5, 11.0, TRACK_HEIGHT + 7.0), 3.5, accent, 1.0, halo));
                window.paint_quad(quad(at(hx - 1.0, TRACK_TOP + 16.0, 2.0, TRACK_HEIGHT - 32.0), 0.0, grip, 0.0, Rgba8::TRANSPARENT));
            }
            // The playhead: a white line on a black one, and a dot at its top.
            let ph = x(model.position);
            window.paint_quad(quad(at(ph - 2.0, 4.0, 4.0, TRACK_BOTTOM + 4.0), 0.0, Rgba8::BLACK, 0.0, Rgba8::TRANSPARENT));
            window.paint_quad(quad(at(ph - 1.0, 4.0, 2.0, TRACK_BOTTOM + 4.0), 0.0, Rgba8::WHITE, 0.0, Rgba8::TRANSPARENT));
            window.paint_quad(quad(at(ph - 4.0, 1.0, 8.0, 8.0), 4.0, Rgba8::WHITE, 0.0, Rgba8::TRANSPARENT));

            // `OnPointerPressed`, `OnPointerMoved`, `OnPointerReleased`: the drag goes on outside the control.
            let duration = model.duration;
            let (down_view, focus, hb) = (view.clone(), paint_focus.clone(), hitbox);
            window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || e.button != MouseButton::Left || !hb.is_hovered(window) {
                    return;
                }
                let (lx, ly) = (f32::from(e.position.x - o.x), f32::from(e.position.y - o.y));
                let _ = down_view.update(cx, |this, cx| {
                    if !this.timeline_can_edit() {
                        return;
                    }
                    window.focus(&focus, cx);
                    let drag = hit(lx, ly, left, right);
                    this.set_timeline_drag(Some(drag));
                    this.timeline_drag_to(drag, value_at(lx, duration, width), window, cx);
                });
                cx.stop_propagation();
            });
            let move_view = view.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                let lx = f32::from(e.position.x - o.x);
                let _ = move_view.update(cx, |this, cx| {
                    let Some(drag) = this.timeline_drag() else { return };
                    if e.pressed_button == Some(MouseButton::Left) && this.timeline_can_edit() {
                        this.timeline_drag_to(drag, value_at(lx, duration, width), window, cx);
                    } else {
                        this.set_timeline_drag(None);
                        cx.notify();
                    }
                });
            });
            let up_view = view.clone();
            window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                    let _ = up_view.update(cx, |this, cx| {
                        if this.timeline_drag().is_some() {
                            this.set_timeline_drag(None);
                            cx.notify();
                        }
                    });
                }
            });
        },
    )
    .size_full();
    sharex_ui::a11y::name(div().id(id), SharedString::from(name))
        .track_focus(focus)
        .h(px(TIMELINE_HEIGHT))
        .w_full()
        .on_key_down(cx.listener(move |this, e: &KeyDownEvent, w, cx| on_key(this, e, w, cx)))
        .child(surface)
        .child(sharex_ui::focus::adorner_for(focus, p))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presses_pick_the_nearest_handle_on_the_track() {
        assert_eq!(hit(105.0, 30.0, 100.0, 300.0), Drag::Start);
        assert_eq!(hit(290.0, 30.0, 100.0, 300.0), Drag::End);
        assert_eq!(hit(200.0, 30.0, 100.0, 300.0), Drag::Playhead);
        // Above the track, near a handle: the playhead.
        assert_eq!(hit(100.0, 5.0, 100.0, 300.0), Drag::Playhead);
        // Both handles at one place: the end, as C#'s `startDistance < endDistance` gives.
        assert_eq!(hit(100.0, 30.0, 100.0, 100.0), Drag::End);
    }

    #[test]
    fn the_track_maps_times_to_x() {
        assert_eq!(x_of(0.0, 10.0, 228.0), 14.0);
        assert_eq!(x_of(10.0, 10.0, 228.0), 214.0);
        assert_eq!(value_at(114.0, 10.0, 228.0), 5.0);
        assert_eq!(value_at(-50.0, 10.0, 228.0), 0.0);
        assert_eq!(value_at(500.0, 10.0, 228.0), 10.0);
    }
}
