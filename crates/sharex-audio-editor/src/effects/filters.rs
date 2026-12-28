//! Effects made of filters: the equalizer, low and high cuts, hum and voice removal.

use super::{Glide, Processor, BANDS};
use crate::measure::Answer;
use std::f64::consts::{FRAC_1_SQRT_2, PI, TAU};

/// The shape of a second order filter, after Robert Bristow-Johnson's cookbook.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shape {
    b: [f64; 3],
    a: [f64; 2],
}

impl Shape {
    const FLAT: Shape = Shape { b: [1.0, 0.0, 0.0], a: [0.0, 0.0] };

    fn new(b: [f64; 3], a: [f64; 3]) -> Self {
        Self { b: b.map(|v| v / a[0]), a: [a[1] / a[0], a[2] / a[0]] }
    }

    /// The angle of a frequency, its cosine, and the width of the filter.
    fn at(hz: f64, q: f64, rate: f64) -> (f64, f64) {
        let w = TAU * (hz / rate).min(0.49);
        (w.cos(), w.sin() / (2.0 * q))
    }

    fn low_cut(hz: f64, q: f64, rate: f64) -> Self {
        let (c, alpha) = Self::at(hz, q, rate);
        Self::new([(1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0], [1.0 + alpha, -2.0 * c, 1.0 - alpha])
    }

    fn high_cut(hz: f64, q: f64, rate: f64) -> Self {
        let (c, alpha) = Self::at(hz, q, rate);
        Self::new([(1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0], [1.0 + alpha, -2.0 * c, 1.0 - alpha])
    }

    fn notch(hz: f64, q: f64, rate: f64) -> Self {
        let (c, alpha) = Self::at(hz, q, rate);
        Self::new([1.0, -2.0 * c, 1.0], [1.0 + alpha, -2.0 * c, 1.0 - alpha])
    }

    /// Louder or quieter around a frequency.
    fn bell(hz: f64, q: f64, db: f64, rate: f64) -> Self {
        let (c, alpha) = Self::at(hz, q, rate);
        let a = 10f64.powf(db / 40.0);
        Self::new([1.0 + alpha * a, -2.0 * c, 1.0 - alpha * a], [1.0 + alpha / a, -2.0 * c, 1.0 - alpha / a])
    }

    /// Louder or quieter below a frequency, or above it.
    fn shelf(hz: f64, db: f64, above: bool, rate: f64) -> Self {
        let (c, alpha) = Self::at(hz, FRAC_1_SQRT_2, rate);
        let a = 10f64.powf(db / 40.0);
        let c = if above { -c } else { c };
        let (up, down, root) = (a + 1.0, a - 1.0, 2.0 * a.sqrt() * alpha);
        let turn = if above { -1.0 } else { 1.0 };
        Self::new(
            [a * (up - down * c + root), turn * 2.0 * a * (down - up * c), a * (up - down * c - root)],
            [up + down * c + root, turn * -2.0 * (down + up * c), up + down * c - root],
        )
    }

    /// How much louder it makes a frequency, in decibels.
    fn response(&self, hz: f64, rate: f64) -> f64 {
        let w = TAU * hz / rate;
        let at = |c: [f64; 3]| {
            let (re, im) = (c[0] + c[1] * w.cos() + c[2] * (2.0 * w).cos(), c[1] * w.sin() + c[2] * (2.0 * w).sin());
            re * re + im * im
        };
        10.0 * (at(self.b) / at([1.0, self.a[0], self.a[1]])).log10()
    }
}

/// A filter at work on both channels.
#[derive(Clone, Copy, Debug)]
pub(super) struct Biquad {
    shape: Shape,
    state: [[f64; 2]; 2],
}

impl Biquad {
    fn new(shape: Shape) -> Self {
        Self { shape, state: [[0.0; 2]; 2] }
    }

    fn step(&mut self, side: usize, x: f64) -> f64 {
        let (s, z) = (&self.shape, &mut self.state[side]);
        let y = s.b[0] * x + z[0];
        z[0] = s.b[1] * x - s.a[0] * y + z[1];
        z[1] = s.b[2] * x - s.a[1] * y;
        // Numbers too small to hear cost the processor a lot.
        if z[0].abs() < 1e-20 {
            z[0] = 0.0;
        }
        y
    }

    fn process(&mut self, sound: &mut [f32]) {
        if self.shape == Shape::FLAT {
            // What it had from before would click once it is not flat any more.
            self.state = [[0.0; 2]; 2];
            return;
        }
        for frame in sound.as_chunks_mut::<2>().0 {
            for (side, s) in frame.iter_mut().enumerate() {
                *s = self.step(side, f64::from(*s)) as f32;
            }
        }
    }
}

/// The two filters that how loud something is heard is measured through (ITU-R BS.1770), here for any sample rate.
pub fn weighting(rate: f64) -> [Weighting; 2] {
    let head = {
        // A shelf of 4 dB above 1.7 kHz, for what a head does to sound.
        let (hz, db, q) = (1_681.974_450_955_533, 3.999_843_853_973_347, 0.707_175_236_955_419_6);
        let k = (PI * hz / rate).tan();
        let (vh, a0) = (10f64.powf(db / 20.0), 1.0 + k / q + k * k);
        let vb = vh.powf(0.499_666_774_154_541_6);
        Shape { b: [(vh + vb * k / q + k * k) / a0, 2.0 * (k * k - vh) / a0, (vh - vb * k / q + k * k) / a0], a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0] }
    };
    let low = {
        let (hz, q) = (38.135_470_876_024_44, 0.500_327_037_323_877_3);
        let k = (PI * hz / rate).tan();
        let a0 = 1.0 + k / q + k * k;
        Shape { b: [1.0, -2.0, 1.0], a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0] }
    };
    [head, low].map(|s| Weighting(Biquad::new(s)))
}

pub struct Weighting(Biquad);

impl Weighting {
    pub fn step(&mut self, side: usize, x: f64) -> f64 {
        self.0.step(side, x)
    }
}

/// The equalizer's filters for gains in decibels: a shelf at each end, and bells between.
fn equalizer(gains: &[f64], rate: f64) -> [Shape; 10] {
    std::array::from_fn(|n| match (gains[n], n) {
        (0.0, _) => Shape::FLAT,
        // Above what the sample rate has there is nothing.
        _ if BANDS[n] > rate * 0.46 => Shape::FLAT,
        (db, 0) => Shape::shelf(BANDS[0] * 1.4, db, false, rate),
        (db, 9) => Shape::shelf(BANDS[9] * 0.7, db, true, rate),
        (db, _) => Shape::bell(BANDS[n], 1.2, db, rate),
    })
}

/// How much louder the equalizer makes a frequency with these gains, in decibels.
pub fn response(gains: &[f64], hz: f64, rate: u32) -> f64 {
    let rate = f64::from(rate);
    equalizer(gains, rate).iter().filter(|s| **s != Shape::FLAT).map(|s| s.response(hz, rate)).sum()
}

pub(super) struct Equalizer {
    rate: f64,
    bands: [Biquad; 10],
}

impl Equalizer {
    pub fn new(rate: f64) -> Self {
        Self { rate, bands: [Biquad::new(Shape::FLAT); 10] }
    }
}

impl Processor for Equalizer {
    fn set(&mut self, values: &[f64], _: Option<&Answer>) {
        for (band, shape) in self.bands.iter_mut().zip(equalizer(values, self.rate)) {
            band.shape = shape;
        }
    }

    fn process(&mut self, sound: &mut [f32]) {
        self.bands.iter_mut().for_each(|b| b.process(sound));
    }
}

/// Low and high cuts, each of the fourth order.
pub(super) struct Cut {
    rate: f64,
    filters: [Biquad; 4],
}

impl Cut {
    pub fn new(rate: f64) -> Self {
        Self { rate, filters: [Biquad::new(Shape::FLAT); 4] }
    }
}

/// The two halves of a Butterworth filter of the fourth order.
const HALVES: [f64; 2] = [0.541_196_1, 1.306_563];

impl Processor for Cut {
    fn set(&mut self, values: &[f64], _: Option<&Answer>) {
        for (n, q) in HALVES.into_iter().enumerate() {
            // All the way down or up they are off.
            self.filters[n].shape = if values[0] <= 20.0 { Shape::FLAT } else { Shape::low_cut(values[0], q, self.rate) };
            self.filters[n + 2].shape = if values[1] >= 20_000.0 { Shape::FLAT } else { Shape::high_cut(values[1], q, self.rate) };
        }
    }

    fn process(&mut self, sound: &mut [f32]) {
        self.filters.iter_mut().for_each(|f| f.process(sound));
    }
}

/// Notches at the frequency of the mains and its multiples.
pub(super) struct Hum {
    rate: f64,
    notches: [Biquad; 12],
}

impl Hum {
    pub fn new(rate: f64) -> Self {
        Self { rate, notches: [Biquad::new(Shape::FLAT); 12] }
    }
}

impl Processor for Hum {
    fn set(&mut self, values: &[f64], _: Option<&Answer>) {
        let count = values[1].round() as usize;
        for (n, notch) in self.notches.iter_mut().enumerate() {
            let hz = values[0] * (n + 1) as f64;
            // Each is as narrow as the first in hertz, so little is lost.
            notch.shape = if n < count { Shape::notch(hz, 18.0 * (n + 1) as f64, self.rate) } else { Shape::FLAT };
        }
    }

    fn process(&mut self, sound: &mut [f32]) {
        self.notches.iter_mut().for_each(|n| n.process(sound));
    }
}

/// Takes away what is the same in both channels, but keeps the bass, which is in the middle too.
pub(super) struct VocalRemover {
    amount: Glide,
    low: [Biquad; 2],
}

impl VocalRemover {
    pub fn new(rate: f64) -> Self {
        Self { amount: Glide::default(), low: HALVES.map(|q| Biquad::new(Shape::high_cut(140.0, q, rate))) }
    }
}

impl Processor for VocalRemover {
    fn set(&mut self, values: &[f64], _: Option<&Answer>) {
        self.amount.to(values[0] as f32 / 100.0);
    }

    fn process(&mut self, sound: &mut [f32]) {
        let amount = self.amount.over(sound.len() / 2);
        for (i, s) in sound.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let middle = (s[0] + s[1]) / 2.0;
            let bass = self.low.iter_mut().fold(f64::from(middle), |x, f| f.step(0, x)) as f32;
            let gone = (middle - bass) * amount(i);
            *s = [s[0] - gone, s[1] - gone];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{db, hiss, loudness, run, tone, usual, RATE};
    use super::super::Kind;
    use super::*;

    /// How much louder an effect makes a tone.
    fn heard(kind: Kind, values: &[f64], hz: f64) -> f32 {
        let sound = tone(hz, 0.2, 1.0);
        db(loudness(&run(kind, values, None, &sound, 512), 0.5, 1.0) / loudness(&sound, 0.5, 1.0))
    }

    #[test]
    fn the_equalizer_does_what_its_curve_says() {
        for (n, hz) in BANDS.iter().enumerate().skip(1).take(8) {
            for gain in [-12.0, 6.0] {
                let mut values = usual(Kind::Equalizer);
                values[n] = gain;
                assert!((f64::from(heard(Kind::Equalizer, &values, *hz)) - gain).abs() < 0.3, "{hz} {gain}");
                assert!(heard(Kind::Equalizer, &values, hz * 8.0 % 20_000.0 + 20.0).abs() < 3.0);
            }
        }
        let values = [6.0, 5.0, 2.0, 0.0, 0.0, -3.0, 0.0, 2.0, 4.0, 6.0];
        for hz in [25.0, 90.0, 1000.0, 3000.0, 17_000.0] {
            assert!((f64::from(heard(Kind::Equalizer, &values, hz)) - response(&values, hz, RATE as u32)).abs() < 0.3, "{hz}");
        }
        assert_eq!(run(Kind::Equalizer, &usual(Kind::Equalizer), None, &tone(440.0, 0.3, 0.1), 512), tone(440.0, 0.3, 0.1), "flat changes nothing");
    }

    #[test]
    fn a_band_that_was_flat_begins_without_a_click() {
        let mut equalizer = Equalizer::new(RATE as f64);
        let mut gains = usual(Kind::Equalizer);
        gains[1] = 12.0;
        equalizer.set(&gains, None);
        equalizer.process(&mut tone(62.0, 0.5, 0.1));
        equalizer.set(&usual(Kind::Equalizer), None);
        equalizer.process(&mut [0.0; 512]);
        equalizer.set(&gains, None);
        let mut silence = [0.0; 512];
        equalizer.process(&mut silence);
        assert_eq!(silence, [0.0; 512]);
    }

    #[test]
    fn cuts_are_steep() {
        let values = [200.0, 5000.0];
        assert!((heard(Kind::Filter, &values, 200.0) + 3.0).abs() < 0.3);
        assert!(heard(Kind::Filter, &values, 50.0) < -40.0 && heard(Kind::Filter, &values, 1000.0).abs() < 0.1 && heard(Kind::Filter, &values, 15_000.0) < -35.0);
        assert_eq!(heard(Kind::Filter, &[20.0, 20_000.0], 25.0), 0.0);
    }

    #[test]
    fn hum_goes_and_the_rest_stays() {
        let values = usual(Kind::HumRemoval);
        for hz in [50.0, 100.0, 300.0] {
            assert!(heard(Kind::HumRemoval, &values, hz) < -25.0, "{hz}");
        }
        for hz in [75.0, 440.0, 1000.0] {
            assert!(heard(Kind::HumRemoval, &values, hz).abs() < 0.5, "{hz}");
        }
    }

    #[test]
    fn the_middle_goes_and_the_sides_stay() {
        let values = usual(Kind::VocalRemover);
        assert!(heard(Kind::VocalRemover, &values, 1000.0) < -35.0, "a voice in the middle");
        assert!(heard(Kind::VocalRemover, &values, 50.0) > -1.0, "the bass");
        let sides: Vec<f32> = tone(1000.0, 0.2, 1.0).chunks(2).flat_map(|s| [s[0], -s[1]]).collect();
        assert!(db(loudness(&run(Kind::VocalRemover, &values, None, &sides, 512), 0.5, 1.0) / loudness(&sides, 0.5, 1.0)).abs() < 0.1);
        assert_eq!(run(Kind::VocalRemover, &[0.0], None, &hiss(0.1, 0.1), 512), hiss(0.1, 0.1));
    }
}
