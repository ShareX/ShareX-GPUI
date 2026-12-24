//! Effects that put the sound somewhere: reverb, echo, chorus and stereo width.

use super::{blend, Glide, Processor};
use crate::measure::Answer;

/// Sound that comes back later.
struct Delay {
    samples: Vec<f32>,
    at: usize,
}

impl Delay {
    /// One that keeps at most `most` samples.
    fn new(most: usize) -> Self {
        Self { samples: vec![0.0; most.max(1) + 4], at: 0 }
    }

    fn push(&mut self, sample: f32) {
        // Numbers too small to hear cost the processor a lot.
        self.samples[self.at] = if sample.abs() < 1e-15 { 0.0 } else { sample };
        self.at = (self.at + 1) % self.samples.len();
    }

    /// The sample that was pushed `ago` pushes ago; 1 is the last.
    fn get(&self, ago: usize) -> f32 {
        let length = self.samples.len();
        self.samples[(self.at + length - ago.clamp(1, length - 1)) % length]
    }

    /// Between two samples.
    fn get_between(&self, ago: f32) -> f32 {
        let whole = ago.floor();
        let part = ago - whole;
        self.get(whole as usize) * (1.0 - part) + self.get(whole as usize + 1) * part
    }
}

/// A room: eight delays that feed each other, so every echo makes more of them, behind a few that blur the beginning.
pub(super) struct Reverb {
    rate: f64,
    lines: [Delay; 8],
    lengths: [f32; 8],
    /// Where the lengths go when the room gets another size: slowly, as jumps would click.
    wanted: [f32; 8],
    feedback: [f32; 8],
    low: [f32; 8],
    blur: [(Delay, usize); 4],
    mix: Glide,
}

/// The delays of the largest room in seconds: no two have echoes at the same times.
const LINES: [f64; 8] = [0.0437, 0.0503, 0.0571, 0.0631, 0.0689, 0.0757, 0.0823, 0.0911];
const BLUR: [f64; 4] = [0.0021, 0.0034, 0.0053, 0.0079];
/// How much the walls take of what is high.
const DAMPING: f32 = 0.35;

impl Reverb {
    pub fn new(rate: f64) -> Self {
        let samples = |seconds: f64| (seconds * rate) as usize;
        Self {
            rate,
            lines: LINES.map(|s| Delay::new(samples(s) + 8)),
            lengths: [0.0; 8],
            wanted: [0.0; 8],
            feedback: [0.0; 8],
            low: [0.0; 8],
            blur: BLUR.map(|s| (Delay::new(samples(s)), samples(s).max(1))),
            mix: Glide::default(),
        }
    }
}

impl Processor for Reverb {
    fn set(&mut self, v: &[f64], _: Option<&Answer>) {
        let size = 0.25 + 0.75 * v[0] / 100.0;
        for (n, seconds) in LINES.into_iter().enumerate() {
            let length = seconds * size;
            self.wanted[n] = (length * self.rate) as f32;
            // Each time round it loses as much as makes 60 dB in the time it decays.
            self.feedback[n] = 10f64.powf(-3.0 * length / v[1]) as f32;
        }
        if self.lengths[0] == 0.0 {
            self.lengths = self.wanted;
        }
        self.mix.to(v[2] as f32 / 100.0);
    }

    fn process(&mut self, sound: &mut [f32]) {
        let mix = self.mix.over(sound.len() / 2);
        for (i, s) in sound.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let mut middle = (s[0] + s[1]) * 0.5;
            let side = (s[0] - s[1]) * 0.35;
            for (delay, length) in &mut self.blur {
                let old = delay.get(*length);
                let new = middle + old * 0.6;
                delay.push(new);
                middle = old - new * 0.6;
            }
            for n in 0..8 {
                self.lengths[n] += (self.wanted[n] - self.lengths[n]) * 0.0004;
                let raw = self.lines[n].get_between(self.lengths[n].max(1.0));
                self.low[n] += (raw - self.low[n]) * (1.0 - DAMPING);
            }
            let came = self.low;
            // Every line feeds every other: what each gets is what came less a quarter of all of it.
            let all = came.iter().sum::<f32>() * 0.25;
            for n in 0..8 {
                let enters = middle + if n % 2 == 0 { side } else { -side };
                self.lines[n].push(enters * 0.4 + (came[n] - all) * self.feedback[n]);
            }
            let wet = [came[0] - came[2] + came[4] - came[6], came[1] - came[3] + came[5] - came[7]];
            let mix = mix(i);
            *s = [blend(s[0], wet[0], mix), blend(s[1], wet[1], mix)];
        }
    }
}

/// Repeats the sound, quieter every time.
pub(super) struct Echo {
    rate: f64,
    lines: [Delay; 2],
    delay: f32,
    wanted: f32,
    feedback: Glide,
    mix: Glide,
}

impl Echo {
    pub fn new(rate: f64) -> Self {
        Self { rate, lines: [(); 2].map(|()| Delay::new((rate * 2.0) as usize + 8)), delay: 0.0, wanted: 0.0, feedback: Glide::default(), mix: Glide::default() }
    }
}

impl Processor for Echo {
    fn set(&mut self, v: &[f64], _: Option<&Answer>) {
        self.wanted = (v[0] / 1000.0 * self.rate).round() as f32;
        if self.delay == 0.0 {
            self.delay = self.wanted;
        }
        self.feedback.to(v[1] as f32 / 100.0);
        self.mix.to(v[2] as f32 / 100.0);
    }

    fn process(&mut self, sound: &mut [f32]) {
        let frames = sound.len() / 2;
        let (feedback, mix) = (self.feedback.over(frames), self.mix.over(frames));
        for (i, s) in sound.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            // Another delay is gone to like a tape that speeds up.
            let off = self.wanted - self.delay;
            self.delay = if off.abs() < 0.01 { self.wanted } else { self.delay + off * 0.0003 };
            for (side, s) in s.iter_mut().enumerate() {
                let wet = self.lines[side].get_between(self.delay);
                self.lines[side].push(*s + wet * feedback(i));
                *s = blend(*s, wet, mix(i));
            }
        }
    }
}

/// More voices than there are: copies of the sound that go in and out of tune.
pub(super) struct Chorus {
    rate: f64,
    lines: [Delay; 2],
    phase: f64,
    step: f64,
    depth: Glide,
    mix: Glide,
}

impl Chorus {
    pub fn new(rate: f64) -> Self {
        Self { rate, lines: [(); 2].map(|()| Delay::new((rate * 0.04) as usize)), phase: 0.0, step: 0.0, depth: Glide::default(), mix: Glide::default() }
    }
}

impl Processor for Chorus {
    fn set(&mut self, v: &[f64], _: Option<&Answer>) {
        self.step = v[0] / self.rate;
        self.depth.to(v[1] as f32 / 100.0);
        self.mix.to(v[2] as f32 / 100.0);
    }

    fn process(&mut self, sound: &mut [f32]) {
        let frames = sound.len() / 2;
        let (depth, mix) = (self.depth.over(frames), self.mix.over(frames));
        let ms = self.rate as f32 / 1000.0;
        for (i, s) in sound.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            self.phase = (self.phase + self.step).fract();
            for (side, s) in s.iter_mut().enumerate() {
                self.lines[side].push(*s);
                // Two voices, and the right side a quarter behind the left.
                let voice = |at: f64| {
                    let turn = (((self.phase + at + side as f64 * 0.25) * std::f64::consts::TAU).sin() * 0.5 + 0.5) as f32;
                    self.lines[side].get_between((12.0 + 12.0 * turn * depth(i)) * ms)
                };
                let wet = (voice(0.0) + voice(0.5)) * std::f32::consts::FRAC_1_SQRT_2;
                *s = blend(*s, wet, mix(i));
            }
        }
    }
}

/// How far the two channels are apart.
#[derive(Default)]
pub(super) struct Width {
    width: Glide,
}

impl Processor for Width {
    fn set(&mut self, v: &[f64], _: Option<&Answer>) {
        self.width.to(v[0] as f32 / 100.0);
    }

    fn process(&mut self, sound: &mut [f32]) {
        let width = self.width.over(sound.len() / 2);
        for (i, s) in sound.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let (middle, side) = ((s[0] + s[1]) / 2.0, (s[0] - s[1]) / 2.0 * width(i));
            *s = [middle + side, middle - side];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{db, loudness, run, tone, RATE};
    use super::super::Kind;

    fn click(seconds: f64) -> Vec<f32> {
        let mut sound = vec![0.0; (seconds * RATE as f64) as usize * 2];
        sound[..2].fill(1.0);
        sound
    }

    #[test]
    fn an_echo_comes_when_it_should() {
        let out = run(Kind::Echo, &[250.0, 50.0, 50.0], None, &click(1.0), 512);
        let at = |ms: usize| out[RATE / 1000 * ms * 2];
        assert!((at(0) - 1.0).abs() < 1e-6 && (at(250) - 1.0).abs() < 1e-3 && (at(500) - 0.5).abs() < 1e-3 && (at(750) - 0.25).abs() < 1e-3);
        assert_eq!(at(100), 0.0);
    }

    #[test]
    fn a_room_fades_as_long_as_it_is_told() {
        for decay in [0.8, 2.0] {
            let out = run(Kind::Reverb, &[60.0, decay, 100.0], None, &click(2.5), 512);
            let fallen = db(loudness(&out, 0.1 + decay / 2.0, 0.2 + decay / 2.0) / loudness(&out, 0.1, 0.2));
            // Half of its time takes 30 dB; what is high goes sooner.
            assert!((-46.0..-24.0).contains(&fallen), "{decay}: {fallen}");
            let left: Vec<f32> = out.iter().step_by(2).copied().collect();
            let right: Vec<f32> = out.iter().skip(1).step_by(2).copied().collect();
            assert!(left != right, "the sides differ");
        }
        // As loud as the sound itself, more or less.
        let sound = tone(440.0, 0.3, 2.0);
        let wet = db(loudness(&run(Kind::Reverb, &[60.0, 1.5, 100.0], None, &sound, 512), 1.0, 2.0) / loudness(&sound, 1.0, 2.0));
        assert!(wet.abs() < 9.0, "{wet}");
    }

    #[test]
    fn width_goes_from_one_channel_to_more_than_two() {
        let sound: Vec<f32> = [0.5, 0.1].repeat(1000);
        assert!(run(Kind::StereoWidth, &[0.0], None, &sound, 512).iter().all(|s| (s - 0.3).abs() < 1e-6));
        assert!(run(Kind::StereoWidth, &[100.0], None, &sound, 512).iter().zip(&sound).all(|(a, b)| (a - b).abs() < 1e-6));
        let wide = run(Kind::StereoWidth, &[200.0], None, &sound, 512);
        assert!((wide[0] - 0.7).abs() < 1e-6 && (wide[1] + 0.1).abs() < 1e-6);
    }
}
