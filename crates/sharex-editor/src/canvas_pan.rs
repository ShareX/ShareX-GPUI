//! Where the content lies in the canvas along one axis. It rests centred, or scrolled when it overflows the view. A pan
//! with the middle button can also drag it past its edges, by the overdrag, until only a part of it is in view
//! (`RegionCaptureForm.Pan` of ShareX 21).

/// How much of the view the content still covers when it is dragged as far as it goes; smaller content stays whole.
const KEPT: f32 = 0.25;

/// The content's and the view's length along an axis, in window pixels. Places are the content's start in the view.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Span {
    pub content: f32,
    pub view: f32,
}

impl Span {
    /// The furthest scroll offset.
    fn max_scroll(self) -> f32 {
        (self.content - self.view).max(0.0)
    }

    /// The places without an overdrag, the lowest and the highest.
    fn rest(self) -> (f32, f32) {
        let start = ((self.view - self.content) / 2.0).max(0.0);
        (start - self.max_scroll(), start)
    }

    /// The place at a scroll offset, which is kept in its range, and an overdrag.
    pub(crate) fn place(self, scroll: f32, overdrag: f32) -> f32 {
        self.rest().1 - scroll.clamp(0.0, self.max_scroll()) + overdrag
    }

    /// The scroll offset and the overdrag for a place, which is kept where a part of the content is in view.
    pub(crate) fn split(self, place: f32) -> (f32, f32) {
        let kept = (self.view * KEPT).min(self.content).max(0.0);
        let place = place.min(self.view - kept).max(kept - self.content);
        let (low, high) = self.rest();
        let rest = place.clamp(low, high);
        (high - rest, place - rest)
    }

    /// The place after the wheel moved the content by `delta`: it scrolls overdragged content back, never further out.
    pub(crate) fn wheel(self, place: f32, delta: f32) -> f32 {
        let (low, high) = self.rest();
        (place + delta).clamp(low.min(place), high.max(place))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMALL: Span = Span { content: 200.0, view: 1000.0 };
    const LARGE: Span = Span { content: 3000.0, view: 1000.0 };

    #[test]
    fn content_rests_centred_or_scrolled() {
        assert_eq!(SMALL.place(70.0, 0.0), 400.0);
        assert_eq!(SMALL.split(400.0), (0.0, 0.0));
        assert_eq!(LARGE.place(500.0, 0.0), -500.0);
        assert_eq!(LARGE.place(9000.0, 0.0), -2000.0);
        assert_eq!(LARGE.split(-500.0), (500.0, 0.0));
    }

    #[test]
    fn content_goes_past_its_edges_until_a_part_is_left() {
        // Small content stays whole, large content covers a quarter of the view.
        assert_eq!(SMALL.split(100.0), (0.0, -300.0));
        assert_eq!(SMALL.split(-900.0), (0.0, -400.0));
        assert_eq!(SMALL.split(5000.0), (0.0, 400.0));
        assert_eq!(LARGE.split(300.0), (0.0, 300.0));
        assert_eq!(LARGE.split(5000.0), (0.0, 750.0));
        assert_eq!(LARGE.split(-5000.0), (2000.0, -750.0));
        for span in [SMALL, LARGE] {
            for place in [100.0, 300.0, 700.0] {
                let (scroll, overdrag) = span.split(place);
                assert_eq!(span.place(scroll, overdrag), place);
            }
        }
    }

    #[test]
    fn the_wheel_only_brings_overdragged_content_back() {
        assert_eq!(LARGE.wheel(300.0, -48.0), 252.0);
        assert_eq!(LARGE.wheel(300.0, 48.0), 300.0);
        assert_eq!(LARGE.wheel(-10.0, 48.0), 0.0);
        assert_eq!(SMALL.wheel(420.0, -48.0), 400.0);
        assert_eq!(SMALL.wheel(400.0, -48.0), 400.0);
    }
}
