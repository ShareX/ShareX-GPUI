//! Noise reduction: the sound is taken apart into its frequencies many times a second, and those that are no louder than
//! the noise are turned down.

use super::{from_db, Processor};
use crate::fft::Fft;
use crate::measure::Answer;
use std::sync::Arc;

/// How long a piece is that is taken apart.
const FRAME_SECONDS: f64 = 0.043;

/// The samples of a piece: a power of two.
fn frame_size(rate: f64) -> usize {
    ((rate * FRAME_SECONDS).log2().round().exp2()) as usize
}

/// A window whose square, four times overlapped, adds up to two.
fn window(size: usize) -> Vec<f32> {
    (0..size).map(|i| (0.5 - 0.5 * (i as f64 / size as f64 * std::f64::consts::TAU).cos()).sqrt() as f32).collect()
}

/// How loud each frequency of the noise in `sound` is: what it stays above for all but `part` of the time. In a recording
/// where someone speaks, a small part finds the pauses; where there is only noise, half is best.
#[cfg(test)]
pub(super) fn learn(sound: &[f32], rate: u32, part: f64) -> Vec<f32> {
    let mut learner = Learner::new(rate);
    learner.add(sound);
    learner.finish(part)
}

/// Learns the noise of sound that comes block by block.
pub struct Learner {
    fft: Fft,
    window: Vec<f32>,
    waiting: Vec<f32>,
    /// For each frequency, how often it was how loud, in steps of 1.5 dB from -150 dB on.
    counts: Vec<[u32; STEPS]>,
    pieces: u64,
    /// Both channels were always the same.
    same: bool,
}

const STEPS: usize = 128;
const STEP: f32 = 1.5;
const LEAST: f32 = -150.0;

impl Learner {
    pub fn new(rate: u32) -> Self {
        let size = frame_size(f64::from(rate));
        Self { fft: Fft::new(size), window: window(size), waiting: Vec::new(), counts: vec![[0; STEPS]; size / 2 + 1], pieces: 0, same: true }
    }

    pub fn add(&mut self, sound: &[f32]) {
        let size = self.window.len();
        self.waiting.extend_from_slice(sound);
        let mut at = 0;
        // Both channels go into one transform, as its two parts.
        let mut piece = vec![[0f32; 2]; size];
        while self.waiting.len() - at >= size * 2 {
            let frames = self.waiting[at..at + size * 2].as_chunks::<2>().0;
            // Silence that was put in says nothing about the noise.
            if frames.iter().any(|s| s[0].abs().max(s[1].abs()) > 1e-6) {
                for ((to, from), w) in piece.iter_mut().zip(frames).zip(&self.window) {
                    *to = [from[0] * w, from[1] * w];
                }
                self.same &= frames.iter().all(|s| s[0] == s[1]);
                self.fft.forward(&mut piece);
                self.pieces += 1;
                for (bin, counts) in self.counts.iter_mut().enumerate() {
                    let db = 10.0 * power(&piece, bin).max(1e-30).log10();
                    counts[((db - LEAST) / STEP).clamp(0.0, STEPS as f32 - 1.0) as usize] += 1;
                }
            }
            at += size;
        }
        self.waiting.drain(..at);
    }

    pub fn finish(self, part: f64) -> Vec<f32> {
        let wanted = (self.pieces as f64 * part).max(1.0);
        let mean = mean_above(part, self.same);
        let levels = self.counts.iter().map(|counts| {
            let mut seen = 0.0;
            for (step, count) in counts.iter().enumerate() {
                if seen + f64::from(*count) >= wanted {
                    // Where in the step it is.
                    let within = (wanted - seen) / f64::from(*count);
                    return (10f64.powf((f64::from(LEAST) + (step as f64 + within) * f64::from(STEP)) / 10.0) * mean) as f32;
                }
                seen += f64::from(*count);
            }
            0.0
        });
        let levels: Vec<f32> = levels.collect();
        // A frequency learnt by chance too loud or too quiet is evened out by its neighbours.
        (0..levels.len()).map(|n| { let near = &levels[n.saturating_sub(2)..(n + 3).min(levels.len())]; near.iter().sum::<f32>() / near.len() as f32 }).collect()
    }
}

/// How much higher the mean of the power of noise is than what it stays below for `part` of the time. The power of one
/// channel spreads wider than the mean of two that differ.
fn mean_above(part: f64, one: bool) -> f64 {
    if one {
        return 1.0 / -(1.0 - part).ln();
    }
    // Where 1 - (1 + x) e^-x is `part`: the power of two channels is spread like that, around 2.
    let (mut low, mut high) = (0.0f64, 50.0f64);
    for _ in 0..60 {
        let x = (low + high) / 2.0;
        if 1.0 - (1.0 + x) * (-x).exp() < part { low = x } else { high = x }
    }
    2.0 / high
}

/// How much there is of a frequency in both channels of a transformed piece, as a mean of the two.
fn power(piece: &[[f32; 2]], bin: usize) -> f32 {
    let (a, b) = (piece[bin], piece[(piece.len() - bin) % piece.len()]);
    // The sum over both channels, whichever part each was in.
    (a[0] * a[0] + a[1] * a[1] + b[0] * b[0] + b[1] * b[1]) / 4.0
}

pub(super) struct NoiseReduction {
    fft: Fft,
    window: Vec<f32>,
    size: usize,
    hop: usize,
    /// The last `size` samples that came in, and the sound that is being put together again.
    input: Vec<[f32; 2]>,
    output: Vec<[f32; 2]>,
    /// How many samples have come in since the last piece.
    filled: usize,
    noise: Option<Arc<[f32]>>,
    /// How much louder than the noise something has to be, and what is left of the rest.
    over: f32,
    floor: f32,
    /// What each frequency was multiplied with in the last piece, and how much louder than the noise it was.
    last: Vec<(f32, f32)>,
    piece: Vec<[f32; 2]>,
    gains: Vec<f32>,
}

impl NoiseReduction {
    pub fn new(rate: f64) -> Self {
        let size = frame_size(rate);
        Self {
            fft: Fft::new(size),
            window: window(size),
            size,
            hop: size / 4,
            input: vec![[0.0; 2]; size],
            output: vec![[0.0; 2]; size],
            filled: 0,
            noise: None,
            over: 1.0,
            floor: 1.0,
            last: vec![(1.0, 0.0); size / 2 + 1],
            piece: vec![[0.0; 2]; size],
            gains: vec![1.0; size / 2 + 1],
        }
    }

    fn work(&mut self) {
        for ((to, from), w) in self.piece.iter_mut().zip(&self.input).zip(&self.window) {
            *to = [from[0] * w, from[1] * w];
        }
        if let Some(noise) = self.noise.as_ref().filter(|n| n.len() == self.gains.len() && self.floor < 1.0) {
            self.fft.forward(&mut self.piece);
            for bin in 0..self.gains.len() {
                let above = power(&self.piece, bin) / (noise[bin] * self.over).max(1e-20);
                // Mostly by what the last piece had, so that single frequencies don't flicker (Ephraim and Malah).
                let (gain, before) = self.last[bin];
                let clean = 0.94 * gain * gain * before + 0.06 * (above - 1.0).max(0.0);
                let gain = (clean / (1.0 + clean)).max(0.0);
                self.last[bin] = (gain, above.min(1e6));
                self.gains[bin] = gain;
            }
            let (size, count) = (self.size, self.gains.len());
            for bin in 0..count {
                let near = &self.gains[bin.saturating_sub(1)..(bin + 2).min(count)];
                let gain = self.floor + (1.0 - self.floor) * near.iter().sum::<f32>() / near.len() as f32;
                self.piece[bin] = self.piece[bin].map(|v| v * gain);
                if bin > 0 && bin < size / 2 {
                    self.piece[size - bin] = self.piece[size - bin].map(|v| v * gain);
                }
            }
            self.fft.backward(&mut self.piece);
        }
        for ((to, from), w) in self.output.iter_mut().zip(&self.piece).zip(&self.window) {
            // Four windows over each other add up to two.
            *to = [to[0] + from[0] * w * 0.5, to[1] + from[1] * w * 0.5];
        }
    }
}

impl Processor for NoiseReduction {
    fn set(&mut self, v: &[f64], answer: Option<&Answer>) {
        self.floor = from_db(-v[0]);
        // From just the noise to well over it.
        self.over = (0.7 * (v[1] / 100.0 * 2.2).exp2().powf(1.3)) as f32;
        self.noise = if let Some(Answer::Noise(noise)) = answer { Some(noise.clone()) } else { None };
    }

    fn process(&mut self, sound: &mut [f32]) {
        let (size, hop) = (self.size, self.hop);
        for s in sound.as_chunks_mut::<2>().0 {
            let came = *s;
            *s = self.output[self.filled];
            self.input[size - hop + self.filled] = came;
            self.filled += 1;
            if self.filled == hop {
                self.filled = 0;
                self.output.copy_within(hop.., 0);
                self.output[size - hop..].fill([0.0; 2]);
                self.work();
                self.input.copy_within(hop.., 0);
            }
        }
    }

    fn latency(&self) -> usize {
        self.size
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{db, hiss, loudness, run, tone, usual, RATE};
    use super::super::Kind;
    use super::*;

    #[test]
    fn without_noise_known_the_sound_only_comes_later() {
        let sound = hiss(0.3, 0.5);
        let same = run(Kind::NoiseReduction, &usual(Kind::NoiseReduction), None, &sound, 512);
        assert_eq!(same.len(), sound.len());
        let off = sound.iter().zip(&same).fold(0f32, |m, (a, b)| m.max((a - b).abs()));
        assert!(off < 1e-5, "{off}");
        let none = run(Kind::NoiseReduction, &[0.0, 50.0], Some(Answer::Noise(learn(&sound, RATE as u32, 0.5).into())), &sound, 512);
        assert!(sound.iter().zip(&none).all(|(a, b)| (a - b).abs() < 1e-5));
    }

    #[test]
    fn hiss_goes_down_and_a_voice_stays() {
        // Four seconds of hiss, with a chord in the second half of every second.
        let noise = hiss(0.02, 4.0);
        let chord: Vec<f32> = (0..RATE * 4).flat_map(|i| {
            let on = if i % RATE >= RATE / 2 { 0.12 } else { 0.0 };
            [[220.0, 554.0, 1318.0].iter().map(|hz| (i as f32 * hz / RATE as f32 * std::f32::consts::TAU).sin()).sum::<f32>() * on; 2]
        }).collect();
        let sound: Vec<f32> = noise.iter().zip(&chord).map(|(a, b)| a + b).collect();
        // The noise is found in the pauses by itself.
        let found = Answer::Noise(learn(&sound, RATE as u32, 0.12).into());
        let out = run(Kind::NoiseReduction, &[20.0, 50.0], Some(found), &sound, 512);
        let hiss = db(loudness(&out, 3.15, 3.4) / loudness(&sound, 3.15, 3.4));
        let voice = db(loudness(&out, 3.6, 3.9) / loudness(&sound, 3.6, 3.9));
        assert!(hiss < -14.0 && voice.abs() < 0.8, "{hiss} {voice}");
        // What is left of the voice is the voice.
        let off: Vec<f32> = out.iter().zip(&chord).map(|(a, b)| a - b).collect();
        assert!(loudness(&off, 3.6, 3.9) < loudness(&noise, 3.6, 3.9), "less noise is over it than before");
    }

    #[test]
    fn noise_is_learnt_as_loud_as_it_is() {
        let sound = hiss(0.1, 3.0);
        let mean = |v: &[f32]| v[10..v.len() - 10].iter().sum::<f32>() / (v.len() - 20) as f32;
        let (half, pauses) = (learn(&sound, RATE as u32, 0.5), learn(&sound, RATE as u32, 0.12));
        assert_eq!(half.len(), frame_size(RATE as f64) / 2 + 1);
        // The power of a window is half of its size, and that of this hiss a third of its loudest.
        let wanted = 0.1f32 * 0.1 / 3.0 * frame_size(RATE as f64) as f32 / 2.0;
        // The same in both channels it spreads otherwise, but is as loud.
        let one: Vec<f32> = sound.chunks(2).flat_map(|s| [s[0]; 2]).collect();
        for found in [mean(&half), mean(&pauses), mean(&learn(&one, RATE as u32, 0.5)), mean(&learn(&one, RATE as u32, 0.12))] {
            assert!((0.7..1.4).contains(&(found / wanted)), "{found} and not {wanted}");
        }
        // One tone is no noise, but silence is nothing at all.
        assert!(learn(&vec![0.0; 100_000], RATE as u32, 0.5).iter().all(|n| *n == 0.0));
        assert!(learn(&tone(440.0, 0.1, 0.01), RATE as u32, 0.5).iter().all(|n| *n == 0.0), "too short to learn from");
    }
}
