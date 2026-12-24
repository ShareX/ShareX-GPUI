//! Exact times: the frames of every usual rate and the samples of every usual sound rate are whole numbers of ticks, so
//! cuts never drift.

use serde::{Deserialize, Serialize};
use sharex_ffmpeg::Rational;
use std::ops::{Add, AddAssign, Sub, SubAssign};

/// Ticks in a second: a multiple of 24, 25, 30, 50, 60, 90, 100, 120 and 144 frames and of 44100 and 48000 samples.
pub const TICKS: i64 = 705_600_000;

/// A point on the timeline or a length of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Time(pub i64);

impl Time {
    pub const ZERO: Time = Time(0);
    pub const MAX: Time = Time(i64::MAX / 4);

    pub fn from_seconds(seconds: f64) -> Self {
        if seconds.is_finite() { Self((seconds * TICKS as f64).round() as i64) } else { Self::ZERO }
    }

    pub fn seconds(self) -> f64 {
        self.0 as f64 / TICKS as f64
    }

    /// `value` counted in `base` (a stream's time base).
    pub fn from_base(value: i64, base: Rational) -> Self {
        Self(sharex_ffmpeg::rescale(value, base, Rational::new(1, TICKS as i32)))
    }

    pub fn to_base(self, base: Rational) -> i64 {
        sharex_ffmpeg::rescale(self.0, Rational::new(1, TICKS as i32), base)
    }

    /// Scaled by a speed or its inverse.
    pub fn scale(self, by: f64) -> Self {
        Self((self.0 as f64 * by).round() as i64)
    }

    pub fn is_zero(self) -> bool {
        self.0 == 0
    }
}

impl Add for Time {
    type Output = Time;
    fn add(self, o: Time) -> Time {
        Time(self.0 + o.0)
    }
}
impl Sub for Time {
    type Output = Time;
    fn sub(self, o: Time) -> Time {
        Time(self.0 - o.0)
    }
}
impl AddAssign for Time {
    fn add_assign(&mut self, o: Time) {
        self.0 += o.0;
    }
}
impl SubAssign for Time {
    fn sub_assign(&mut self, o: Time) {
        self.0 -= o.0;
    }
}

/// The start nearest to `time` where something `length` long has room between what is `taken`, sorted.
pub fn free_place(taken: impl Iterator<Item = (Time, Time)>, time: Time, length: Time) -> Time {
    let mut best = None::<Time>;
    let mut from = Time::ZERO;
    for (to, next) in taken.chain([(Time::MAX, Time::MAX)]) {
        if to - from >= length {
            let start = time.clamp(from, to - length);
            if best.is_none_or(|b| (start - time).0.abs() < (b - time).0.abs()) {
                best = Some(start);
            }
        }
        from = next;
    }
    // There is always room after the last.
    best.unwrap_or_default()
}

/// Frames a second, as a fraction (`30000/1001`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "(i32, i32)", into = "(i32, i32)")]
pub struct FrameRate {
    num: i32,
    den: i32,
}

impl FrameRate {
    pub const FPS_30: FrameRate = FrameRate { num: 30, den: 1 };
    pub const FPS_60: FrameRate = FrameRate { num: 60, den: 1 };

    /// `None` for a rate below 1 or above 240, which no project has.
    pub fn new(num: i32, den: i32) -> Option<Self> {
        (num > 0 && den > 0 && num >= den && i64::from(num) <= i64::from(den) * 240).then_some(Self { num, den })
    }

    pub fn rational(self) -> Rational {
        Rational::new(self.num, self.den)
    }

    pub fn as_f64(self) -> f64 {
        self.rational().as_f64()
    }

    /// When frame `n` starts.
    pub fn time_of(self, n: i64) -> Time {
        Time::from_base(n, self.rational().inverse())
    }

    /// The frame shown at `time`: the last one that starts at or before it.
    pub fn frame_at(self, time: Time) -> i64 {
        let near = time.to_base(self.rational().inverse());
        if self.time_of(near) > time { near - 1 } else { near }
    }

    /// The frame start nearest to `time`.
    pub fn snap(self, time: Time) -> Time {
        self.time_of(time.to_base(self.rational().inverse()))
    }

    pub fn frame(self) -> Time {
        self.time_of(1)
    }
}

impl TryFrom<(i32, i32)> for FrameRate {
    type Error = &'static str;
    fn try_from((num, den): (i32, i32)) -> Result<Self, Self::Error> {
        Self::new(num, den).ok_or("not a frame rate")
    }
}

impl From<FrameRate> for (i32, i32) {
    fn from(r: FrameRate) -> Self {
        (r.num, r.den)
    }
}

/// `1:02:03.45`, the hours only when there are any: a time as the editor shows it.
pub fn format_time(time: Time) -> String {
    let hundredths = (time.0.max(0) as i128 * 100 / i128::from(TICKS)) as u64;
    let (s, c) = (hundredths / 100, hundredths % 100);
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}.{c:02}") } else { format!("{m:02}:{s:02}.{c:02}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_exact() {
        for (num, den) in [(24, 1), (25, 1), (30, 1), (50, 1), (60, 1), (120, 1), (144, 1), (30000, 1001), (60000, 1001)] {
            let r = FrameRate::new(num, den).unwrap();
            for n in [0, 1, 2, 999, 123_457] {
                assert_eq!(r.frame_at(r.time_of(n)), n, "{num}/{den}");
                assert_eq!(r.frame_at(r.time_of(n + 1) - Time(1)), n, "{num}/{den}");
                assert_eq!(r.snap(r.time_of(n) + Time(500)), r.time_of(n));
            }
        }
        assert_eq!(TICKS % 48_000, 0);
        assert_eq!(TICKS % 44_100, 0);
        assert_eq!(FrameRate::new(0, 1), None);
        assert_eq!(FrameRate::new(1000, 1), None);
    }

    #[test]
    fn times_read_well() {
        assert_eq!(format_time(Time::from_seconds(5.25)), "00:05.25");
        assert_eq!(format_time(Time::from_seconds(3723.5)), "1:02:03.50");
        assert_eq!(format_time(Time(-5)), "00:00.00");
    }
}
