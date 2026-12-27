//! Plays sound faster or slower and higher or lower.

use anyhow::{Context, Result};
use sharex_ffmpeg::{sys, FilterGraph, Frame};
use sharex_media::sound::tempo_filters;

/// How far sound is read ahead of where it begins, so that what needs a moment to get going has it behind it.
const RUN_UP: i64 = 4096;
const BLOCK: usize = 1024;

/// Another tempo and pitch, by the Rubber Band library in FFmpeg, or by its own filters where it is without that.
pub struct Stretch {
    rate: u32,
    graph: FilterGraph,
    /// The sample of the source that goes in next.
    next: i64,
    fed: i64,
    ahead: Vec<f32>,
    /// Samples that come out before the first that is wanted.
    skip: usize,
}

impl Stretch {
    /// From sample `from` of the source on, `tempo` times as fast and at `pitch` times the frequency.
    pub fn new(rate: u32, tempo: f64, pitch: f64, from: i64) -> Result<Self> {
        // The libraries for macOS are without Rubber Band.
        Self::with(&rubber_band(tempo, pitch), rate, tempo, from).or_else(|_| Self::with(&own_filters(rate, tempo, pitch), rate, tempo, from))
    }

    fn with(filters: &str, rate: u32, tempo: f64, from: i64) -> Result<Self> {
        let graph = FilterGraph::audio(rate, filters)?;
        Ok(Self { rate, graph, next: from - RUN_UP, fed: 0, ahead: Vec::new(), skip: (RUN_UP as f64 / tempo).round() as usize })
    }

    /// From now on the source's samples are counted from its sample `zero`.
    pub fn count_from(&mut self, zero: i64) {
        self.next -= zero;
    }

    /// Fills `out`. `source` gives the sound from one of its samples on.
    pub fn read(&mut self, out: &mut [f32], mut source: impl FnMut(i64, &mut [f32])) -> Result<()> {
        while self.ahead.len() < out.len() {
            let mut frame = Frame::audio(sys::AV_SAMPLE_FMT_FLT, self.rate, BLOCK)?;
            source(self.next, frame.stereo_mut().context("no room for sound")?);
            self.next += BLOCK as i64;
            frame.set_pts(self.fed);
            self.fed += BLOCK as i64;
            self.graph.push(Some(&frame))?;
            while let Some(made) = self.graph.pull()? {
                let made = made.stereo().context("the filter gave another format")?;
                let skip = self.skip.min(made.len() / 2);
                self.skip -= skip;
                self.ahead.extend_from_slice(&made[skip * 2..]);
            }
        }
        out.copy_from_slice(&self.ahead[..out.len()]);
        self.ahead.drain(..out.len());
        Ok(())
    }
}

fn rubber_band(tempo: f64, pitch: f64) -> String {
    format!("rubberband=tempo={tempo:.6}:pitch={pitch:.6}:pitchq=quality")
}

/// Plays it as a tape does for the pitch, and then changes the tempo back. Faster, that leaves out short pieces.
fn own_filters(rate: u32, tempo: f64, pitch: f64) -> String {
    format!("asetrate={:.0},aresample={rate},{}", f64::from(rate) * pitch, tempo_filters(tempo / pitch))
}

/// Plays `source` at `speed` as a tape does, its pitch going with it, from the place `from` of it on. Every sample is
/// worked out from those around its place, so it can begin anywhere.
pub fn resample(speed: f64, from: f64, out: &mut [f32], scratch: &mut Vec<f32>, source: impl FnOnce(i64, &mut [f32])) {
    /// Samples to each side that count, at a speed of up to 1.
    const REACH: f64 = 16.0;
    // Faster, what would be too high to hear has to go.
    let cutoff = (1.0 / speed).min(1.0);
    let reach = (REACH / cutoff).ceil();
    let frames = out.len() / 2;
    let first = (from - reach).floor() as i64;
    let last = (from + frames as f64 * speed + reach).ceil() as i64;
    scratch.resize((last - first + 1) as usize * 2, 0.0);
    source(first, scratch);
    for (i, out) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let at = from + i as f64 * speed;
        let (low, high) = ((at - reach).ceil() as i64, (at + reach).floor() as i64);
        let (mut left, mut right, mut sum) = (0.0f64, 0.0f64, 0.0f64);
        // sin(pi * cutoff * d) and the window's cosine for each step of d, by turning instead of asking for each.
        let d = low as f64 - at;
        let turn = |angle: f64| (angle.sin(), angle.cos());
        let ((mut s, mut c), (step_s, step_c)) = (turn(std::f64::consts::PI * cutoff * d), turn(std::f64::consts::PI * cutoff));
        let ((mut ws, mut wc), (wstep_s, wstep_c)) = (turn(std::f64::consts::PI * d / reach), turn(std::f64::consts::PI / reach));
        for n in low..=high {
            let d = n as f64 - at;
            let sinc = if d.abs() < 1e-9 { cutoff } else { s / (std::f64::consts::PI * d) };
            let weight = sinc * (0.5 + 0.5 * wc);
            let k = (n - first) as usize * 2;
            left += f64::from(scratch[k]) * weight;
            right += f64::from(scratch[k + 1]) * weight;
            sum += weight;
            (s, c) = (s * step_c + c * step_s, c * step_c - s * step_s);
            (ws, wc) = (ws * wstep_c + wc * wstep_s, wc * wstep_c - ws * wstep_s);
        }
        *out = [(left / sum) as f32, (right / sum) as f32];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 48_000.0;

    fn tone(hz: f64) -> impl Fn(i64, &mut [f32]) {
        move |from, out| {
            for (i, s) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                *s = [((from + i as i64) as f64 / RATE * hz * std::f64::consts::TAU).sin() as f32 * 0.5; 2];
            }
        }
    }

    /// The frequency, by how often it goes up through zero, and the loudest sample.
    fn heard(samples: &[f32]) -> (f64, f32) {
        let left: Vec<f32> = samples.iter().step_by(2).copied().collect();
        let rises = left.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        (rises as f64 * RATE / left.len() as f64, left.iter().fold(0.0, |m, s| m.max(s.abs())))
    }

    #[test]
    fn a_tape_changes_its_pitch_with_its_speed() {
        for speed in [0.5, 0.97, 1.5, 3.0] {
            let mut out = vec![0.0; RATE as usize];
            let mut scratch = Vec::new();
            for (n, part) in out.chunks_mut(2000).enumerate() {
                resample(speed, 100.0 + n as f64 * 1000.0 * speed, part, &mut scratch, tone(1000.0));
            }
            let (hz, peak) = heard(&out);
            assert!((hz - 1000.0 * speed).abs() < 5.0 && (0.49..0.51).contains(&peak), "{speed}: {hz} Hz, {peak}");
            // Exactly the tone, also where one part goes over into the next.
            let mut wanted = vec![0.0; out.len()];
            tone(1000.0 * speed)(0, &mut wanted);
            let shift = 100.0 / RATE * 1000.0 * std::f64::consts::TAU;
            let off = (0..out.len() / 2).map(|i| (f64::from(out[i * 2]) - ((i as f64 / RATE * 1000.0 * speed * std::f64::consts::TAU + shift).sin() * 0.5)).abs()).fold(0.0, f64::max);
            assert!(off < 0.002, "{speed}: {off}");
        }
        // What is too high for the new speed is gone rather than heard as something else.
        let mut out = vec![0.0; 20_000];
        resample(4.0, 0.0, &mut out, &mut Vec::new(), tone(15_000.0));
        assert!(heard(&out).1 < 0.01);
    }

    #[test]
    fn tempo_and_pitch_change_by_themselves() {
        if sharex_ffmpeg::init().is_err() {
            return;
        }
        // A click every half a second, over a tone.
        let source = |from: i64, out: &mut [f32]| {
            tone(500.0)(from, out);
            for (i, s) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                let at = (from + i as i64).rem_euclid(24_000);
                if at < 48 {
                    *s = [if at % 8 < 4 { 1.0 } else { -1.0 }; 2];
                }
            }
        };
        let has_rubber_band = Stretch::with(&rubber_band(1.0, 1.0), 48_000, 1.0, 0).is_ok();
        assert!(has_rubber_band || cfg!(target_os = "macos"));
        let changes = [(1.0, 1.0), (2.0, 1.0), (0.5, 1.0), (1.0, 1.5), (1.0, 0.75), (1.25, 0.8)];
        for (tempo, pitch, own) in changes.iter().flat_map(|&(t, p)| [(t, p, false), (t, p, true)]).filter(|c| c.2 || has_rubber_band) {
            let filters = if own { own_filters(48_000, tempo, pitch) } else { rubber_band(tempo, pitch) };
            let new = || Stretch::with(&filters, 48_000, tempo, 0).unwrap();
            let mut stretch = new();
            let mut out = vec![0.0; 96_000 * 2];
            for part in out.chunks_mut(960) {
                stretch.read(part, source).unwrap();
            }
            let peaks: Vec<usize> = (0..96_000).filter(|&i| out[i * 2].abs() > 0.68).collect();
            // The first click after half a second of the source, or any later one when some can be left out.
            let first = peaks.iter().find(|&&p| p as f64 > 12_000.0 / tempo).copied().unwrap_or(0) as f64;
            let apart = 24_000.0 / tempo;
            let wanted = if own { (first / apart).round().max(1.0) * apart } else { apart };
            println!("{filters}: a click at {first}, wanted at {wanted}");
            assert!((first - wanted).abs() < 1500.0, "{filters}: {first} and not {wanted}");
            let mut stretch = new();
            let mut out = vec![0.0; 48_000 * 2];
            stretch.read(&mut out, tone(500.0)).unwrap();
            let (hz, peak) = heard(&out[20_000..80_000]);
            assert!((hz - 500.0 * pitch).abs() < 6.0 && (0.4..0.6).contains(&peak), "{filters}: {hz} Hz, {peak}");
        }
    }
}
