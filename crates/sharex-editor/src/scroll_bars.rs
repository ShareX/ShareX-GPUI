//! The canvas scroll bars: Fluent's overlay bars, a thin thumb that expands while the pointer is over the bar. The
//! thumb drags, the track pages and the end buttons step, and a held track or button repeats like a `RepeatButton`.

use gpui::{fill, point, px, size, Bounds, Corners, Hsla, Pixels, Point, Window};

/// The track is inset this far at both ends; the expanded bar shows its arrow buttons there.
pub(crate) const INSET: f32 = 17.0;
/// The thickness of the bar the pointer can press.
pub(crate) const THICKNESS: f32 = 16.0;
/// One arrow button step, the wheel's line step.
pub(crate) const LINE: f32 = 48.0;
/// The shortest thumb.
const MIN_THUMB: f32 = 16.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Axis {
    Horizontal,
    Vertical,
}

/// The part of a bar under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    LineBack,
    PageBack,
    Thumb,
    PageForward,
    LineForward,
}

/// One scroll bar, in logical pixels along its axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Bar {
    pub axis: Axis,
    /// The host's bounds.
    host: Bounds<Pixels>,
    content: f32,
    viewport: f32,
    /// The thumb's start, from the track start.
    pub thumb_pos: f32,
    pub thumb_len: f32,
}

impl Bar {
    /// The bar of `axis`, when the content overflows the host along it.
    pub(crate) fn new(axis: Axis, host: Bounds<Pixels>, content: (f32, f32), scroll: Point<f32>) -> Option<Bar> {
        let (content, viewport, scroll) = match axis {
            Axis::Horizontal => (content.0, f32::from(host.size.width), scroll.x),
            Axis::Vertical => (content.1, f32::from(host.size.height), scroll.y),
        };
        if content <= viewport {
            return None;
        }
        let track = (viewport - 2.0 * INSET).max(0.0);
        let thumb_len = (track * viewport / content).max(MIN_THUMB).min(track);
        let thumb_pos = (track - thumb_len) * (scroll / (content - viewport)).clamp(0.0, 1.0);
        Some(Bar { axis, host, content, viewport, thumb_pos, thumb_len })
    }

    /// Both bars: vertical, then horizontal.
    pub(crate) fn both(host: Bounds<Pixels>, content: (f32, f32), scroll: Point<f32>) -> [Option<Bar>; 2] {
        [Bar::new(Axis::Vertical, host, content, scroll), Bar::new(Axis::Horizontal, host, content, scroll)]
    }

    fn track_len(&self) -> f32 {
        (self.viewport - 2.0 * INSET).max(0.0)
    }

    /// The host's start along the axis.
    fn start(&self) -> f32 {
        match self.axis {
            Axis::Horizontal => f32::from(self.host.origin.x),
            Axis::Vertical => f32::from(self.host.origin.y),
        }
    }

    /// `p` along the axis, from the host start.
    fn along(&self, p: Point<Pixels>) -> f32 {
        match self.axis {
            Axis::Horizontal => f32::from(p.x) - self.start(),
            Axis::Vertical => f32::from(p.y) - self.start(),
        }
    }

    /// The bar's bounds: the host's far edge, `THICKNESS` thick.
    pub(crate) fn bounds(&self) -> Bounds<Pixels> {
        let h = self.host;
        match self.axis {
            Axis::Vertical => Bounds::new(point(h.origin.x + h.size.width - px(THICKNESS), h.origin.y), size(px(THICKNESS), h.size.height)),
            Axis::Horizontal => Bounds::new(point(h.origin.x, h.origin.y + h.size.height - px(THICKNESS)), size(h.size.width, px(THICKNESS))),
        }
    }

    pub(crate) fn contains(&self, p: Point<Pixels>) -> bool {
        self.bounds().contains(&p)
    }

    /// The part at `p`, which is on the bar.
    pub(crate) fn part_at(&self, p: Point<Pixels>) -> Part {
        let a = self.along(p);
        if a < INSET {
            Part::LineBack
        } else if a >= self.viewport - INSET {
            Part::LineForward
        } else if a < INSET + self.thumb_pos {
            Part::PageBack
        } else if a < INSET + self.thumb_pos + self.thumb_len {
            Part::Thumb
        } else {
            Part::PageForward
        }
    }

    /// The scroll offset after the thumb, pressed at `scroll`, moved from `from` to `to`.
    pub(crate) fn drag(&self, scroll: f32, from: Point<Pixels>, to: Point<Pixels>) -> f32 {
        let free = self.track_len() - self.thumb_len;
        if free <= 0.0 {
            return scroll;
        }
        let moved = self.along(to) - self.along(from);
        (scroll + moved * (self.content - self.viewport) / free).clamp(0.0, self.content - self.viewport)
    }

    /// The scroll offset after one step of `part` from `scroll`; a page step is the viewport.
    pub(crate) fn step(&self, part: Part, scroll: f32) -> f32 {
        let delta = match part {
            Part::LineBack => -LINE,
            Part::LineForward => LINE,
            Part::PageBack => -self.viewport,
            Part::PageForward => self.viewport,
            Part::Thumb => 0.0,
        };
        (scroll + delta).clamp(0.0, self.content - self.viewport)
    }

    /// A held track or button repeats while the pointer stays on it, so paging stops once the thumb reaches the pointer.
    pub(crate) fn repeats(&self, part: Part, pointer: Point<Pixels>) -> bool {
        part != Part::Thumb && self.contains(pointer) && self.part_at(pointer) == part
    }

    /// Collapsed: a 6px round thumb 2px from the edge. Expanded: a track, a 10px round thumb and the arrow buttons.
    pub(crate) fn paint(&self, expanded: bool, track: Hsla, thumb: Hsla, window: &mut Window) {
        let b = self.bounds();
        let start = self.start();
        let thick = if expanded { 10.0 } else { 6.0 };
        // The thumb is 2px from the edge.
        let cross = THICKNESS - 2.0 - thick;
        let along = start + INSET + self.thumb_pos;
        let rect = |a: f32, c: f32, len: f32, t: f32| match self.axis {
            Axis::Vertical => Bounds::new(point(b.origin.x + px(c), px(a)), size(px(t), px(len))),
            Axis::Horizontal => Bounds::new(point(px(a), b.origin.y + px(c)), size(px(len), px(t))),
        };
        if expanded {
            window.paint_quad(fill(b, track));
        }
        let mut q = fill(rect(along, cross, self.thumb_len, thick), thumb);
        q.corner_radii = Corners::all(px(thick / 2.0));
        window.paint_quad(q);
        if expanded {
            // Filled triangles centered in the end insets, pointing outward.
            let c = f32::from(match self.axis {
                Axis::Vertical => b.origin.x,
                Axis::Horizontal => b.origin.y,
            }) + cross + thick / 2.0;
            for (center, back) in [(start + INSET / 2.0, true), (start + self.viewport - INSET / 2.0, false)] {
                let (tip, base, half) = if back { (center - 3.0, center + 3.0, 4.0) } else { (center + 3.0, center - 3.0, 4.0) };
                let pts = match self.axis {
                    Axis::Vertical => [point(px(c), px(tip)), point(px(c + half), px(base)), point(px(c - half), px(base))],
                    Axis::Horizontal => [point(px(tip), px(c)), point(px(base), px(c + half)), point(px(base), px(c - half))],
                };
                sharex_ui::hairline::fill_polygon(window, &pts, thumb);
            }
        }
    }
}

/// A press on a scroll bar, kept until the button is released.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScrollPress {
    pub axis: Axis,
    pub part: Part,
    /// Where the thumb was pressed, and the scroll offset then.
    pub origin: Point<Pixels>,
    pub scroll: f32,
    /// The pointer now, which stops a held track once the thumb reaches it.
    pub pointer: Point<Pixels>,
    /// Tells a repeat timer whether its press is still held.
    pub id: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host() -> Bounds<Pixels> {
        Bounds::new(point(px(8.0), px(8.0)), size(px(400.0), px(300.0)))
    }

    #[test]
    fn bars_only_for_overflowing_axes() {
        let [v, h] = Bar::both(host(), (800.0, 200.0), Point::default());
        assert!(v.is_none());
        let h = h.unwrap();
        assert_eq!(h.axis, Axis::Horizontal);
        // Track 400 - 34 = 366, thumb half of it.
        assert!((h.thumb_len - 183.0).abs() < 0.01);
        assert_eq!(h.thumb_pos, 0.0);
    }

    #[test]
    fn parts_along_the_bar() {
        let v = Bar::new(Axis::Vertical, host(), (400.0, 600.0), Point { x: 0.0, y: 150.0 }).unwrap();
        // Track 266, thumb 133, halfway: 66.5.
        let x = px(8.0 + 400.0 - 5.0);
        let at = |y: f32| v.part_at(point(x, px(8.0 + y)));
        assert_eq!(at(5.0), Part::LineBack);
        assert_eq!(at(40.0), Part::PageBack);
        assert_eq!(at(17.0 + 66.5 + 10.0), Part::Thumb);
        assert_eq!(at(17.0 + 66.5 + 140.0), Part::PageForward);
        assert_eq!(at(295.0), Part::LineForward);
        assert!(v.contains(point(x, px(100.0))));
        assert!(!v.contains(point(px(8.0 + 400.0 - 17.0), px(100.0))));
    }

    #[test]
    fn dragging_the_thumb_to_the_end_scrolls_to_the_end() {
        let v = Bar::new(Axis::Vertical, host(), (400.0, 600.0), Point::default()).unwrap();
        let from = point(px(400.0), px(40.0));
        // The thumb has 266 - 133 = 133px to move for 300px of content.
        assert!((v.drag(0.0, from, point(px(400.0), px(40.0 + 66.5))) - 150.0).abs() < 0.01);
        assert_eq!(v.drag(0.0, from, point(px(400.0), px(1000.0))), 300.0);
        assert_eq!(v.drag(100.0, from, point(px(400.0), px(-1000.0))), 0.0);
    }

    #[test]
    fn steps_page_by_the_viewport_and_clamp() {
        let h = Bar::new(Axis::Horizontal, host(), (1000.0, 200.0), Point { x: 100.0, y: 0.0 }).unwrap();
        assert_eq!(h.step(Part::PageForward, 100.0), 500.0);
        assert_eq!(h.step(Part::PageForward, 500.0), 600.0);
        assert_eq!(h.step(Part::PageBack, 100.0), 0.0);
        assert_eq!(h.step(Part::LineForward, 100.0), 148.0);
        assert_eq!(h.step(Part::LineBack, 10.0), 0.0);
    }

    #[test]
    fn held_track_stops_at_the_pointer() {
        let v = Bar::new(Axis::Vertical, host(), (400.0, 1200.0), Point::default()).unwrap();
        let p = point(px(403.0), px(8.0 + 250.0));
        assert!(v.repeats(Part::PageForward, p));
        let v = Bar::new(Axis::Vertical, host(), (400.0, 1200.0), Point { x: 0.0, y: 900.0 }).unwrap();
        assert!(!v.repeats(Part::PageForward, p));
    }
}
