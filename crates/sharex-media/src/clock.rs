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
    /// What it has shown already: it waits here rather than run back when it is a little ahead of the output.
    reached: Time,
}

impl Clock {
    /// One that is at `time` now.
    pub fn start(time: Time) -> Self {
        Self { time, at: Instant::now(), reached: time }
    }

    pub fn now(&self) -> Time {
        (self.time + Time::from_seconds(self.at.elapsed().as_secs_f64())).max(self.reached)
    }

    /// `clock` once the output says that `heard` is heard now. The output reports in steps: following it slowly keeps
    /// what is shown even. Only a jump goes back.
    pub fn follow(clock: Option<Self>, heard: Time) -> Self {
        let Some(running) = clock.map(|c| c.now()) else { return Self::start(heard) };
        let off = heard - running;
        if off.seconds().abs() > JUMP {
            return Self::start(heard);
        }
        Self { reached: running, ..Self::start(running + off.scale(0.1)) }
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

    /// A clock ahead of the output is slowed down. Set back instead, the picture before was the one to show again.
    #[test]
    fn it_does_not_run_back_when_a_little_ahead() {
        let s = Time::from_seconds;
        let mut clock = Clock::start(s(2.0));
        for _ in 0..50 {
            let before = clock.now();
            clock = Clock::follow(Some(clock), before - s(0.05));
            assert!(clock.now() >= before, "{before:?}");
        }
        assert!(clock.now() < s(2.05), "it waits for the output");
        // Far ahead it goes back at once.
        assert!(Clock::follow(Some(clock), s(1.0)).now() < s(1.5));
    }

}
