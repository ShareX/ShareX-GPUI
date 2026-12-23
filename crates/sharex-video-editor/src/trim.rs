//! The part of a video that the Video trimmer keeps.

use crate::edit::Edge;
use crate::history::Edited;
use crate::time::{FrameRate, Time};

/// What is kept of a video, on its frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    start: Time,
    end: Time,
    /// The video's length.
    duration: Time,
}

impl Span {
    /// All of a video this long.
    pub fn whole(duration: Time) -> Self {
        let duration = duration.max(Time::ZERO);
        Self { start: Time::ZERO, end: duration, duration }
    }

    pub fn start(&self) -> Time {
        self.start
    }

    pub fn end(&self) -> Time {
        self.end
    }

    pub fn length(&self) -> Time {
        self.end - self.start
    }

    /// Whether nothing is cut off.
    pub fn is_whole(&self) -> bool {
        self.length() == self.duration
    }

    /// Where `edge` is.
    pub fn at(&self, edge: Edge) -> Time {
        match edge {
            Edge::Start => self.start,
            Edge::End => self.end,
        }
    }

    /// How much is cut off at `edge`.
    pub fn cut(&self, edge: Edge) -> Time {
        match edge {
            Edge::Start => self.start,
            Edge::End => self.duration - self.end,
        }
    }

    /// Moves `edge` to the frame nearest to `time`. A frame always stays.
    pub fn trim(&mut self, edge: Edge, time: Time, rate: FrameRate) {
        let near = rate.snap(time.clamp(Time::ZERO, self.duration));
        match edge {
            Edge::Start => {
                let last = rate.time_of((rate.frame_at(self.end - Time(1))).max(0));
                self.start = near.min(last);
            }
            Edge::End => {
                // The video's end needn't be where a frame would begin.
                let near = if self.duration - time < Time(rate.frame().0 / 2) { self.duration } else { near };
                self.end = near.max(self.start + rate.frame()).min(self.duration);
            }
        }
    }

    /// The time of the picture that `edge` begins or ends with.
    pub fn picture(&self, edge: Edge) -> Time {
        match edge {
            Edge::Start => self.start,
            Edge::End => (self.end - Time(1)).max(self.start),
        }
    }
}

impl Edited for Span {
    fn is_valid(&self) -> bool {
        Time::ZERO <= self.start && self.start <= self.end && self.end <= self.duration
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: f64) -> Time {
        Time::from_seconds(v)
    }

    #[test]
    fn edges_stay_on_frames_and_apart() {
        let rate = FrameRate::FPS_30;
        let mut span = Span::whole(s(10.0));
        assert!(span.is_whole());
        span.trim(Edge::Start, s(2.01), rate);
        span.trim(Edge::End, s(7.99), rate);
        assert_eq!((span.start(), span.end(), span.length()), (s(2.0), s(8.0), s(6.0)));
        assert_eq!((span.cut(Edge::Start), span.cut(Edge::End), span.is_whole()), (s(2.0), s(2.0), false));
        assert_eq!(rate.frame_at(span.picture(Edge::End)), 239, "the last picture that stays");
        // Past each other: a frame is left.
        span.trim(Edge::Start, s(9.0), rate);
        assert_eq!((span.length(), span.end()), (rate.frame(), s(8.0)));
        span.trim(Edge::End, Time::ZERO, rate);
        assert_eq!(span.length(), rate.frame());
        span.trim(Edge::Start, Time(-5), rate);
        span.trim(Edge::End, Time::MAX, rate);
        assert!(span.is_whole() && span.is_valid());
    }

    #[test]
    fn a_video_can_end_between_frames() {
        let rate = FrameRate::FPS_30;
        let long = s(3.345);
        let mut span = Span::whole(long);
        span.trim(Edge::End, s(3.3), rate);
        assert_eq!(span.end(), s(3.3));
        span.trim(Edge::End, s(3.34), rate);
        assert_eq!(span.end(), long);
        span.trim(Edge::Start, s(3.345), rate);
        assert!(span.is_valid() && span.length() > Time::ZERO, "{span:?}");
        // One shorter than a frame stays whole.
        let mut short = Span::whole(s(0.01));
        for edge in [Edge::Start, Edge::End] {
            short.trim(edge, s(0.005), rate);
            assert!(short.is_whole() && short.is_valid(), "{short:?}");
        }
    }
}
