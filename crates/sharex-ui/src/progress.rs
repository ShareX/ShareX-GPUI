//! Fluent's indeterminate horizontal `ProgressBar`: a track in the base colour at 0x33 (`SystemControlBackgroundBaseLowBrush`)
//! with corner radius 3 (`ControlCornerRadius`), clipped, and two accent bars (`SystemControlHighlightAccentBrush`)
//! that slide through it on a 2 second loop.
//!
//! `ProgressBar.UpdateIndicator` sizes the bars 0.4 and 0.6 of the track's width and moves them from 1.8 and 1.5 of
//! their widths before the start to 3 and 1.66 of their widths in; the theme's animations move the first over the
//! first 1.5 seconds and the second over the last 1.25, each with `KeySpline 0.4,0,0.6,1`. A horizontal bar is at
//! least 200 wide (`MinWidth`), whatever width it is given.

use crate::hsla;
use gpui::{div, px, relative, Animation, AnimationExt, Div, ElementId, IntoElement, ParentElement, Styled, Window};
use sharex_theme::Palette;
use std::time::Duration;

/// A horizontal `ProgressBar`'s `MinWidth`.
pub const MIN_WIDTH: f32 = 200.0;
/// One loop of the indeterminate animation.
pub const CYCLE: Duration = Duration::from_secs(2);
/// `ControlCornerRadius`.
const CORNER_RADIUS: f32 = 3.0;

/// `KeySpline 0.4,0,0.6,1` at the fraction `t` of a key frame's time: the cubic Bézier through (0,0) and (1,1) with
/// those control points, solved for x = t.
fn key_spline(t: f32) -> f32 {
    let (x1, y1, x2, y2) = (0.4_f32, 0.0_f32, 0.6_f32, 1.0_f32);
    let bezier = |a: f32, b: f32, s: f32| 3.0 * a * s * (1.0 - s) * (1.0 - s) + 3.0 * b * s * s * (1.0 - s) + s * s * s;
    let t = t.clamp(0.0, 1.0);
    // x(s) rises monotonically, so bisection finds s.
    let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
    for _ in 0..32 {
        let mid = (lo + hi) / 2.0;
        if bezier(x1, x2, mid) < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    bezier(y1, y2, (lo + hi) / 2.0)
}

/// The value at `time` (seconds) of key frames `(time, value)` given in order, eased by the spline between them.
fn key_frames(frames: &[(f32, f32)], time: f32) -> f32 {
    for pair in frames.windows(2) {
        let ((t0, v0), (t1, v1)) = (pair[0], pair[1]);
        if time <= t1 {
            let f = if t1 > t0 { (time - t0) / (t1 - t0) } else { 1.0 };
            return v0 + (v1 - v0) * key_spline(f);
        }
    }
    frames.last().map_or(0.0, |f| f.1)
}

/// The two bars' left edge and width, relative to the track's left, `elapsed` after the animation started, for a
/// track `width` wide (`ProgressBarTemplateSettings` and the two `IndeterminateProgressBarIndicator` animations).
pub fn indeterminate_segments(width: f32, elapsed: Duration) -> [(f32, f32); 2] {
    let time = (elapsed.as_secs_f32()) % CYCLE.as_secs_f32();
    let (w1, w2) = (width * 0.4, width * 0.6);
    let x1 = key_frames(&[(0.0, w1 * -1.8), (1.5, w1 * 3.0), (2.0, w1 * 3.0)], time);
    let x2 = key_frames(&[(0.0, w2 * -1.5), (0.75, w2 * -1.5), (2.0, w2 * 1.66)], time);
    [(x1, w1), (x2, w2)]
}

/// The part of a bar at `x`, `w` wide, inside a track `width` wide, or `None` when none of it is.
fn visible(x: f32, w: f32, width: f32) -> Option<(f32, f32)> {
    let (left, right) = (x.max(0.0), (x + w).min(width));
    (right > left).then_some((left, right - left))
}

/// An indeterminate bar `height` high and [`MIN_WIDTH`] wide, `elapsed` into its animation. It asks for the next
/// frame, so it moves for as long as it is drawn.
pub fn indeterminate_bar(elapsed: Duration, height: f32, p: &Palette, window: &mut Window) -> impl IntoElement {
    indeterminate_bar_width(elapsed, MIN_WIDTH, height, p, window)
}

/// [`indeterminate_bar`] stretched to `width` (a `ProgressBar` laid out across its parent), at least [`MIN_WIDTH`].
pub fn indeterminate_bar_width(elapsed: Duration, width: f32, height: f32, p: &Palette, window: &mut Window) -> impl IntoElement {
    window.request_animation_frame();
    let width = width.max(MIN_WIDTH);
    let accent = hsla(p.accent_start);
    // The track clips the bars to its rounded corners; a bar cut by an edge takes the track's radius there and keeps
    // its own on the other side, both 3, so each visible part is drawn with radius 3 all round.
    let bars = indeterminate_segments(width, elapsed)
        .into_iter()
        .filter_map(|(x, w)| visible(x, w, width))
        .map(move |(left, w)| div().absolute().top_0().left(px(left)).w(px(w)).h(px(height)).rounded(px(CORNER_RADIUS)).bg(accent));
    div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(height))
        .rounded(px(CORNER_RADIUS))
        .bg(hsla(p.list_medium()))
        .overflow_hidden()
        .children(bars)
}

/// `ProgressBar Height="4" IsIndeterminate="True"` across its parent, without a track: a gradient bar that slides from
/// left to right for as long as it is drawn. `id` names its animation.
pub fn busy_bar(id: impl Into<ElementId>, p: &Palette) -> Div {
    div().h(px(4.0)).flex_none().relative().overflow_hidden().child(
        div().absolute().top_0().h_full().w(relative(0.4)).bg(crate::accent_gradient(p)).with_animation(
            id,
            Animation::new(Duration::from_millis(1500)).repeat(),
            |d, t| d.left(relative(-0.4 + 1.4 * t)),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.05
    }

    #[test]
    fn the_spline_eases_in_and_out_symmetrically() {
        assert!(close(key_spline(0.0), 0.0));
        assert!(close(key_spline(1.0), 1.0));
        assert!(close(key_spline(0.5), 0.5));
        // Slow at both ends, so less than linear before the middle and more after it.
        assert!(key_spline(0.2) < 0.2 && key_spline(0.8) > 0.8);
        assert!(close(key_spline(0.25) + key_spline(0.75), 1.0));
    }

    #[test]
    fn segments_follow_fluents_key_frames_for_a_200_wide_bar() {
        // Widths 80 and 120; the first from -144 to 240 by 1.5 s, the second held at -180 until 0.75 s, then to 199.2.
        let at = |ms| indeterminate_segments(200.0, Duration::from_millis(ms));
        let [(x1, w1), (x2, w2)] = at(0);
        assert!(close(w1, 80.0) && close(w2, 120.0));
        assert!(close(x1, -144.0) && close(x2, -180.0));
        assert!(close(at(750)[0].0, 48.0), "the first is half way at 0.75 s: {}", at(750)[0].0);
        assert!(close(at(750)[1].0, -180.0));
        assert!(close(at(1500)[0].0, 240.0));
        assert!(close(at(1999)[1].0, 199.2));
        assert!(close(at(1999)[0].0, 240.0));
        // It loops.
        let (a, b) = (at(2300), at(300));
        assert!(close(a[0].0, b[0].0) && close(a[1].0, b[1].0));
    }

    #[test]
    fn only_the_part_inside_the_track_is_drawn() {
        assert_eq!(visible(-144.0, 80.0, 200.0), None);
        assert_eq!(visible(-60.0, 80.0, 200.0), Some((0.0, 20.0)));
        assert_eq!(visible(50.0, 80.0, 200.0), Some((50.0, 80.0)));
        assert_eq!(visible(180.0, 80.0, 200.0), Some((180.0, 20.0)));
        assert_eq!(visible(240.0, 80.0, 200.0), None);
    }
}
