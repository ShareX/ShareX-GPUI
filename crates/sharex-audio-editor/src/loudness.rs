//! How loud sound is as it is heard, in LUFS (ITU-R BS.1770).

use crate::effects::weighting;
use crate::effects::Weighting;

/// Quieter than this counts as silence.
const SILENCE: f64 = -70.0;

/// Measures sound that comes block by block.
pub struct Meter {
    filters: [Weighting; 2],
    /// A tenth of a second in samples, and how far the present one is.
    tenth: usize,
    filled: usize,
    sum: f64,
    /// The mean square of each tenth of a second.
    tenths: Vec<f64>,
}

fn lufs(power: f64) -> f64 {
    -0.691 + 10.0 * power.max(1e-12).log10()
}

impl Meter {
    pub fn new(rate: u32) -> Self {
        Self { filters: weighting(f64::from(rate)), tenth: rate as usize / 10, filled: 0, sum: 0.0, tenths: Vec::new() }
    }

    pub fn add(&mut self, sound: &[f32]) {
        for frame in sound.as_chunks::<2>().0 {
            for (side, s) in frame.iter().enumerate() {
                let y = self.filters.iter_mut().fold(f64::from(*s), |x, f| f.step(side, x));
                self.sum += y * y;
            }
            self.filled += 1;
            if self.filled == self.tenth {
                self.tenths.push(self.sum / self.tenth as f64);
                (self.sum, self.filled) = (0.0, 0);
            }
        }
    }

    /// The loudness of all of it. Pauses don't count.
    pub fn finish(mut self) -> f64 {
        // Sound shorter than one stretch is one.
        if self.tenths.len() < 4 && self.filled > 0 {
            self.tenths.push(self.sum / self.filled as f64);
        }
        let stretches: Vec<f64> = if self.tenths.len() < 4 {
            let mean = self.tenths.iter().sum::<f64>() / self.tenths.len().max(1) as f64;
            vec![mean]
        } else {
            self.tenths.windows(4).map(|w| w.iter().sum::<f64>() / 4.0).collect()
        };
        let mean = |least: f64| {
            let loud: Vec<f64> = stretches.iter().copied().filter(|&p| lufs(p) > least).collect();
            if loud.is_empty() { 0.0 } else { loud.iter().sum::<f64>() / loud.len() as f64 }
        };
        let rough = mean(SILENCE);
        if rough == 0.0 { SILENCE } else { lufs(mean((lufs(rough) - 10.0).max(SILENCE))) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measured(rate: u32, sound: impl Iterator<Item = f32>) -> f64 {
        let mut m = Meter::new(rate);
        let all: Vec<f32> = sound.flat_map(|s| [s; 2]).collect();
        all.chunks(1000).for_each(|c| m.add(c));
        m.finish()
    }

    #[test]
    fn a_reference_tone_measures_what_the_standard_says() {
        for rate in [44_100, 48_000, 96_000] {
            let tone = |db: f64, seconds: u32| (0..rate * seconds).map(move |i| ((f64::from(i) * 997.0 / f64::from(rate) * std::f64::consts::TAU).sin() * 10f64.powf(db / 20.0)) as f32);
            // A tone of -23 dB in both channels is -23 LUFS.
            assert!((measured(rate, tone(-23.0, 5)) + 23.0).abs() < 0.1, "{rate}: {}", measured(rate, tone(-23.0, 5)));
            // A long pause changes nothing.
            let with_pause = tone(-23.0, 5).chain(std::iter::repeat_n(0.0, rate as usize * 20));
            assert!((measured(rate, with_pause) + 23.0).abs() < 0.3);
        }
        assert_eq!(measured(48_000, std::iter::repeat_n(0.0, 48_000)), SILENCE);
        assert_eq!(Meter::new(48_000).finish(), SILENCE);
        let short = (0..4800).map(|i| (i as f32 * 0.13).sin() * 0.1);
        assert!((-24.0..-19.0).contains(&measured(48_000, short)));
    }
}
