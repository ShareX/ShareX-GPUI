//! The time that is heard while something plays.

use crate::time::Time;
use std::time::Instant;

/// How far the clock may be from what the output says before it jumps there, in seconds.
const JUMP: f64 = 0.1;

/// A clock that runs by itself and follows what the sound output says.
#[derive(Clone, Copy, Debug)]
pub struct Clock {
    time: Time,
    at: Instant,
}

impl Clock {
    /// One that is at `time` now.
    pub fn start(time: Time) -> Self {
        Self { time, at: Instant::now() }
    }

    pub fn now(&self) -> Time {
        self.time + Time::from_seconds(self.at.elapsed().as_secs_f64())
    }

    /// `clock` once the output says that `heard` is heard now. The output reports in steps: following it slowly keeps
    /// what is shown even.
    pub fn follow(clock: Option<Self>, heard: Time) -> Self {
        let Some(running) = clock.map(|c| c.now()) else { return Self::start(heard) };
        let off = heard - running;
        Self::start(if off.seconds().abs() > JUMP { heard } else { running + off.scale(0.1) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_follows_slowly_and_jumps_when_far_off() {
        let s = Time::from_seconds;
        assert!((Clock::follow(None, s(2.0)).now() - s(2.0)).seconds() < 0.05);
        let near = Clock::follow(Some(Clock::start(s(2.0))), s(2.05)).now();
        assert!(near < s(2.045), "{near:?}");
        assert!(Clock::follow(Some(Clock::start(s(2.0))), s(3.0)).now() >= s(3.0));
    }
}
