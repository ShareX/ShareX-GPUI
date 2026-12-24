//! Effects that work on how loud the sound is: compressor, gate, limiter, normalizing, and distortion.

use super::{blend, from_db, Glide, Processor};
use crate::measure::Answer;
use std::collections::VecDeque;

/// Decibels of a sample.
fn to_db(level: f32) -> f32 {
    20.0 * level.max(1e-7).log10()
}

/// What a follower keeps of its last value at each sample, to get two thirds of the way in `milliseconds`.
fn keep(milliseconds: f64, rate: f64) -> f32 {
    (-1.0 / (milliseconds.max(0.01) / 1000.0 * rate)).exp() as f32
}

fn louder(s: &[f32; 2]) -> f32 {
    s[0].abs().max(s[1].abs())
}

/// Makes what is louder than the threshold quieter, by the ratio, both channels alike.
pub(super) struct Compressor {
    rate: f64,
    threshold: f32,
    /// How much of what is above the threshold goes.
    slope: f32,
    attack: f32,
    release: f32,
    gain: Glide,
    /// How much quieter it is now, in decibels.
    reduction: f32,
}

impl Compressor {
    pub fn new(rate: f64) -> Self {
        Self { rate, threshold: 0.0, slope: 0.0, attack: 0.0, release: 0.0, gain: Glide::default(), reduction: 0.0 }
    }
}

impl Processor for Compressor {
    fn set(&mut self, v: &[f64], _: Option<&Answer>) {
        self.threshold = v[0] as f32;
        self.slope = 1.0 - 1.0 / v[1] as f32;
        (self.attack, self.release) = (keep(v[2], self.rate), keep(v[3], self.rate));
        self.gain.to(from_db(v[4]));
    }

    fn process(&mut self, sound: &mut [f32]) {
        /// Around the threshold it begins softly, over this many decibels.
        const KNEE: f32 = 6.0;
        let gain = self.gain.over(sound.len() / 2);
        for (i, s) in sound.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let over = to_db(louder(s)) - self.threshold;
            let above = if over <= -KNEE / 2.0 {
                0.0
            } else if over >= KNEE / 2.0 {
                over
            } else {
                (over + KNEE / 2.0).powi(2) / (2.0 * KNEE)
            };
            let wanted = above * self.slope;
            let keep = if wanted > self.reduction { self.attack } else { self.release };
            self.reduction = wanted + (self.reduction - wanted) * keep;
            let factor = from_db(f64::from(-self.reduction)) * gain(i);
            *s = [s[0] * factor, s[1] * factor];
        }
    }
}

/// Makes what is quieter than the threshold quieter still.
pub(super) struct Gate {
    rate: f64,
    threshold: f32,
    reduction: f32,
    attack: f32,
    release: f32,
    /// How open it is: 0 to 1.
    open: f32,
    /// Samples it stays open for, so it doesn't close between two waves.
    hold: usize,
    /// How loud it was a moment ago.
    level: f32,
}

impl Gate {
    pub fn new(rate: f64) -> Self {
        Self { rate, threshold: 0.0, reduction: 0.0, attack: 0.0, release: 0.0, open: 0.0, hold: 0, level: 0.0 }
    }
}

impl Processor for Gate {
    fn set(&mut self, v: &[f64], _: Option<&Answer>) {
        (self.threshold, self.reduction) = (from_db(v[0]), v[1] as f32);
        (self.attack, self.release) = (keep(v[2], self.rate), keep(v[3], self.rate));
    }

    fn process(&mut self, sound: &mut [f32]) {
        let fall = keep(10.0, self.rate);
        for s in sound.as_chunks_mut::<2>().0 {
            self.level = louder(s).max(self.level * fall);
            if self.level >= self.threshold {
                self.hold = (self.rate * 0.05) as usize;
            } else {
                self.hold = self.hold.saturating_sub(1);
            }
            let (wanted, keep) = if self.hold > 0 { (1.0, self.attack) } else { (0.0, self.release) };
            self.open = wanted + (self.open - wanted) * keep;
            let factor = from_db(f64::from(-self.reduction * (1.0 - self.open)));
            *s = [s[0] * factor, s[1] * factor];
        }
    }
}

/// Lets nothing through that is louder than the ceiling. It sees a little ahead, so it is quieter in time.
pub(super) struct Limiter {
    ceiling: f32,
    release: f32,
    rate: f64,
    /// How far ahead it sees, in samples.
    ahead: usize,
    waiting: VecDeque<[f32; 2]>,
    /// The least gain wanted in the last `ahead` samples: candidates with their times, growing.
    least: VecDeque<(u64, f32)>,
    /// The last `ahead` of what that gave, and their sum: their average has no corners.
    held: VecDeque<f32>,
    sum: f64,
    now: f32,
    time: u64,
}

impl Limiter {
    pub fn new(rate: f64) -> Self {
        let ahead = (rate * 0.004) as usize;
        Self { ceiling: 1.0, release: 0.0, rate, ahead, waiting: VecDeque::from(vec![[0.0; 2]; ahead]), least: VecDeque::new(), held: VecDeque::from(vec![1.0; ahead]), sum: ahead as f64, now: 1.0, time: 0 }
    }

    fn set_to(&mut self, ceiling: f64, release: f64) {
        (self.ceiling, self.release) = (from_db(ceiling), keep(release, self.rate));
    }
}

impl Processor for Limiter {
    fn set(&mut self, v: &[f64], _: Option<&Answer>) {
        self.set_to(v[0], v[1]);
    }

    fn process(&mut self, sound: &mut [f32]) {
        for s in sound.as_chunks_mut::<2>().0 {
            let level = louder(s);
            let wanted = if level > self.ceiling { self.ceiling / level } else { 1.0 };
            while self.least.back().is_some_and(|(_, g)| *g >= wanted) {
                self.least.pop_back();
            }
            self.least.push_back((self.time, wanted));
            while self.least.front().is_some_and(|(t, _)| t + self.ahead as u64 <= self.time) {
                self.least.pop_front();
            }
            self.time += 1;
            let least = self.least.front().map_or(1.0, |l| l.1);
            // Down at once, and slowly up.
            self.now = if least < self.now { least } else { least + (self.now - least) * self.release };
            self.sum += f64::from(self.now) - f64::from(self.held.pop_front().unwrap_or(1.0));
            self.held.push_back(self.now);
            let factor = (self.sum / self.ahead as f64) as f32;
            self.waiting.push_back(*s);
            let out = self.waiting.pop_front().unwrap_or_default();
            // The sum's rounding, and the first sample of a peak.
            *s = out.map(|o| (o * factor).clamp(-self.ceiling, self.ceiling));
        }
    }

    fn latency(&self) -> usize {
        self.ahead
    }
}

/// Turns the sound up or down so that its loudest sample is at the target.
#[derive(Default)]
pub(super) struct Normalize {
    gain: Glide,
}

impl Processor for Normalize {
    fn set(&mut self, v: &[f64], answer: Option<&Answer>) {
        let Some(Answer::Level(peak)) = answer else { return self.gain.to(1.0) };
        // Silence stays that.
        self.gain.to(if *peak > 1e-5 { from_db(v[0]) / *peak as f32 } else { 1.0 });
    }

    fn process(&mut self, sound: &mut [f32]) {
        let gain = self.gain.over(sound.len() / 2);
        for (i, s) in sound.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            *s = s.map(|v| v * gain(i));
        }
    }
}

/// Turns the sound up or down to a loudness, and keeps its peaks from getting too loud by that.
pub(super) struct Loudness {
    gain: Glide,
    limiter: Limiter,
}

impl Loudness {
    pub fn new(rate: f64) -> Self {
        let mut limiter = Limiter::new(rate);
        limiter.set_to(-1.0, 100.0);
        Self { gain: Glide::default(), limiter }
    }
}

impl Processor for Loudness {
    fn set(&mut self, v: &[f64], answer: Option<&Answer>) {
        let louder = if let Some(Answer::Level(now)) = answer.filter(|a| matches!(a, Answer::Level(l) if *l > -69.0)) { v[0] - now } else { 0.0 };
        self.gain.to(from_db(louder.clamp(-40.0, 40.0)));
    }

    fn process(&mut self, sound: &mut [f32]) {
        let gain = self.gain.over(sound.len() / 2);
        for (i, s) in sound.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            *s = s.map(|v| v * gain(i));
        }
        self.limiter.process(sound);
    }

    fn latency(&self) -> usize {
        self.limiter.latency()
    }
}

/// Drives the sound against a soft wall.
#[derive(Default)]
pub(super) struct Distortion {
    drive: Glide,
    level: Glide,
    mix: Glide,
}

impl Processor for Distortion {
    fn set(&mut self, v: &[f64], _: Option<&Answer>) {
        self.drive.to(from_db(v[0]));
        // Driven harder it would get louder: about half of that is taken back.
        self.level.to(from_db(-v[0] * 0.45));
        self.mix.to(v[1] as f32 / 100.0);
    }

    fn process(&mut self, sound: &mut [f32]) {
        let frames = sound.len() / 2;
        let (drive, level, mix) = (self.drive.over(frames), self.level.over(frames), self.mix.over(frames));
        for (i, s) in sound.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            *s = s.map(|v| blend(v, (v * drive(i)).tanh() * level(i), mix(i)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{db, hiss, loudness, run, tone, usual, RATE};
    use super::super::Kind;
    use super::*;

    fn peak(sound: &[f32]) -> f32 {
        sound.iter().fold(0.0, |m, s| m.max(s.abs()))
    }

    #[test]
    fn a_compressor_takes_down_what_is_loud() {
        // 12 dB over the threshold comes out 4 dB over it, at 3:1.
        let values = [-18.0, 3.0, 5.0, 100.0, 0.0];
        let loud = tone(1000.0, 10f32.powf(-6.0 / 20.0), 1.0);
        let out = run(Kind::Compressor, &values, None, &loud, 512);
        assert!((db(loudness(&out, 0.5, 1.0) / loudness(&loud, 0.5, 1.0)) + 8.0).abs() < 0.7);
        let quiet = tone(1000.0, 0.05, 1.0);
        assert!(db(loudness(&run(Kind::Compressor, &values, None, &quiet, 512), 0.5, 1.0) / loudness(&quiet, 0.5, 1.0)).abs() < 0.05);
        let raised = [-18.0, 3.0, 5.0, 100.0, 6.0];
        assert!((db(loudness(&run(Kind::Compressor, &raised, None, &quiet, 512), 0.5, 1.0) / loudness(&quiet, 0.5, 1.0)) - 6.0).abs() < 0.05);
    }

    #[test]
    fn a_gate_closes_on_what_is_quiet() {
        let mut sound = tone(500.0, 0.3, 1.0);
        sound.extend(tone(500.0, 0.001, 1.0));
        let out = run(Kind::NoiseGate, &usual(Kind::NoiseGate), None, &sound, 512);
        assert!(db(loudness(&out, 0.2, 1.0) / loudness(&sound, 0.2, 1.0)).abs() < 0.05);
        assert!((db(loudness(&out, 1.8, 2.0) / loudness(&sound, 1.8, 2.0)) + 40.0).abs() < 2.0);
    }

    #[test]
    fn nothing_gets_over_the_limiter() {
        let mut sound = hiss(1.8, 0.5);
        sound.extend(tone(100.0, 0.3, 0.5));
        // A single sample out of nowhere.
        sound[RATE * 2 - 3000] = 5.0;
        let out = run(Kind::Limiter, &[-6.0, 50.0], None, &sound, 512);
        assert!(peak(&out) <= 0.5013, "{}", peak(&out));
        let quiet = tone(100.0, 0.3, 0.5);
        let same = run(Kind::Limiter, &[-6.0, 50.0], None, &quiet, 512);
        assert!(quiet.iter().zip(&same).all(|(a, b)| (a - b).abs() < 1e-5), "what is quiet enough only comes later");
    }

    #[test]
    fn normalizing_reaches_its_target() {
        let sound = tone(440.0, 0.25, 0.5);
        let out = run(Kind::Normalize, &[-1.0], Some(Answer::Level(0.25)), &sound, 512);
        assert!((peak(&out) - 0.8913).abs() < 1e-3);
        assert_eq!(run(Kind::Normalize, &[-1.0], None, &sound, 512), sound, "until it is known nothing changes");
        assert_eq!(run(Kind::Normalize, &[-1.0], Some(Answer::Level(0.0)), &sound, 512), sound);
        let out = run(Kind::Loudness, &[-10.0], Some(Answer::Level(-20.0)), &sound, 512);
        assert!((db(loudness(&out, 0.1, 0.4) / loudness(&sound, 0.1, 0.4)) - 10.0).abs() < 0.1);
        let out = run(Kind::Loudness, &[-6.0], Some(Answer::Level(-30.0)), &sound, 512);
        assert!(peak(&out) <= 0.8915, "its peaks are held down");
    }
}
