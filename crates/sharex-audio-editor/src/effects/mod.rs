//! The effects: what each can be set to, ready-made settings, and what makes the sound ([`Processor`]). They never change a
//! file: a clip, a track or the project has a list of them, and its sound goes through that as it is heard.
//!
//! All of an effect's settings are numbers with a range ([`Param`]), so the window, the project file and undo treat every
//! effect alike.

mod dynamics;
mod filters;
mod noise;
mod space;

use crate::measure::{Answer, What};
use crate::model::Id;
use serde::{Deserialize, Serialize};
use sharex_media::time::Time;
use std::collections::BTreeMap;

pub use filters::{response, weighting, Weighting};
pub use noise::Learner;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Equalizer,
    /// Takes away what is too low or too high.
    Filter,
    Compressor,
    /// As loud as it goes, by its loudest sample.
    Normalize,
    /// As loud as other things are, by how it is heard.
    Loudness,
    Limiter,
    NoiseReduction,
    NoiseGate,
    /// Takes away what the mains put into a recording.
    HumRemoval,
    Reverb,
    Echo,
    Chorus,
    Distortion,
    StereoWidth,
    /// Takes away what is in the middle, where voices are.
    VocalRemover,
}

impl Kind {
    /// In the order they are offered.
    pub const ALL: [Kind; 15] = [
        Kind::Equalizer,
        Kind::Compressor,
        Kind::Normalize,
        Kind::Loudness,
        Kind::NoiseReduction,
        Kind::NoiseGate,
        Kind::HumRemoval,
        Kind::Reverb,
        Kind::Echo,
        Kind::Filter,
        Kind::Limiter,
        Kind::Chorus,
        Kind::Distortion,
        Kind::StereoWidth,
        Kind::VocalRemover,
    ];

    pub fn params(self) -> &'static [Param] {
        match self {
            Kind::Equalizer => &EQUALIZER,
            Kind::Filter => const { &[param("low_cut", 20.0, 1000.0, 80.0, Unit::Hertz), param("high_cut", 1000.0, 20_000.0, 20_000.0, Unit::Hertz)] },
            Kind::Compressor => const { &[
                param("threshold", -60.0, 0.0, -20.0, Unit::Decibels),
                param("ratio", 1.0, 20.0, 3.0, Unit::Ratio),
                param("attack", 0.5, 100.0, 10.0, Unit::Milliseconds),
                param("release", 10.0, 1000.0, 150.0, Unit::Milliseconds),
                param("gain", 0.0, 24.0, 4.0, Unit::Decibels),
            ] },
            Kind::Normalize => const { &[param("target", -24.0, 0.0, -1.0, Unit::Decibels)] },
            Kind::Loudness => const { &[param("target", -36.0, -6.0, -16.0, Unit::Loudness)] },
            Kind::Limiter => const { &[param("ceiling", -24.0, 0.0, -1.0, Unit::Decibels), param("release", 10.0, 1000.0, 100.0, Unit::Milliseconds)] },
            Kind::NoiseReduction => const { &[param("amount", 0.0, 36.0, 15.0, Unit::Decibels), param("sensitivity", 0.0, 100.0, 50.0, Unit::Percent)] },
            Kind::NoiseGate => const { &[
                param("threshold", -80.0, 0.0, -45.0, Unit::Decibels),
                param("reduction", 0.0, 80.0, 40.0, Unit::Decibels),
                param("attack", 0.5, 100.0, 5.0, Unit::Milliseconds),
                param("release", 10.0, 1000.0, 150.0, Unit::Milliseconds),
            ] },
            Kind::HumRemoval => const { &[param("frequency", 40.0, 70.0, 50.0, Unit::Hertz), param("harmonics", 1.0, 12.0, 6.0, Unit::Count)] },
            Kind::Reverb => const { &[param("size", 0.0, 100.0, 50.0, Unit::Percent), param("decay", 0.2, 10.0, 1.8, Unit::Seconds), param("mix", 0.0, 100.0, 25.0, Unit::Percent)] },
            Kind::Echo => const { &[param("delay", 20.0, 2000.0, 300.0, Unit::Milliseconds), param("feedback", 0.0, 90.0, 35.0, Unit::Percent), param("mix", 0.0, 100.0, 30.0, Unit::Percent)] },
            Kind::Chorus => const { &[param("rate", 0.1, 5.0, 0.8, Unit::Hertz), param("depth", 0.0, 100.0, 40.0, Unit::Percent), param("mix", 0.0, 100.0, 50.0, Unit::Percent)] },
            Kind::Distortion => const { &[param("drive", 0.0, 48.0, 18.0, Unit::Decibels), param("mix", 0.0, 100.0, 100.0, Unit::Percent)] },
            Kind::StereoWidth => const { &[param("width", 0.0, 200.0, 140.0, Unit::Percent)] },
            Kind::VocalRemover => const { &[param("amount", 0.0, 100.0, 100.0, Unit::Percent)] },
        }
    }

    pub fn presets(self) -> &'static [Preset] {
        use PresetName::*;
        match self {
            Kind::Equalizer => &[
                Preset(Flat, &[0.0; 10]),
                Preset(BassBoost, &[6.0, 5.5, 4.5, 2.5, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0]),
                Preset(TrebleBoost, &[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.5, 3.5, 5.0, 6.0]),
                Preset(Voice, &[-12.0, -8.0, -3.0, -1.5, -1.0, 0.0, 2.5, 3.5, 2.0, 0.5]),
                Preset(Warm, &[1.0, 2.0, 3.0, 2.5, 1.0, 0.0, -1.0, -1.5, -2.5, -3.5]),
                Preset(Telephone, &[-12.0, -12.0, -12.0, -5.0, 2.0, 5.0, 5.0, 0.0, -12.0, -12.0]),
            ],
            Kind::Compressor => &[Preset(Light, &[-18.0, 2.0, 15.0, 200.0, 2.0]), Preset(Medium, &[-20.0, 3.0, 10.0, 150.0, 4.0]), Preset(Strong, &[-28.0, 6.0, 5.0, 120.0, 9.0])],
            Kind::Loudness => &[Preset(Podcast, &[-16.0]), Preset(Streaming, &[-14.0]), Preset(Broadcast, &[-23.0])],
            Kind::NoiseReduction => &[Preset(Light, &[8.0, 40.0]), Preset(Medium, &[15.0, 50.0]), Preset(Strong, &[26.0, 70.0])],
            Kind::NoiseGate => &[Preset(Light, &[-55.0, 20.0, 5.0, 250.0]), Preset(Medium, &[-45.0, 40.0, 5.0, 150.0]), Preset(Strong, &[-35.0, 80.0, 2.0, 100.0])],
            Kind::HumRemoval => &[Preset(Mains50, &[50.0, 6.0]), Preset(Mains60, &[60.0, 6.0])],
            Kind::Reverb => &[Preset(SmallRoom, &[20.0, 0.5, 18.0]), Preset(LargeRoom, &[50.0, 1.2, 22.0]), Preset(Hall, &[80.0, 2.6, 28.0]), Preset(Cathedral, &[100.0, 6.0, 38.0])],
            Kind::Echo => &[Preset(Short, &[110.0, 20.0, 30.0]), Preset(Medium, &[300.0, 35.0, 30.0]), Preset(Long, &[650.0, 50.0, 35.0])],
            Kind::Distortion => &[Preset(Light, &[10.0, 60.0]), Preset(Medium, &[18.0, 100.0]), Preset(Strong, &[36.0, 100.0])],
            _ => &[],
        }
    }

    /// What has to be known about all of the sound before this effect can work on any of it.
    pub fn asks(self) -> Option<What> {
        match self {
            Kind::Normalize => Some(What::Peak),
            Kind::Loudness => Some(What::Loudness),
            Kind::NoiseReduction => Some(What::Noise),
            _ => None,
        }
    }
}

/// What a setting is counted in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Decibels,
    /// LUFS, how loud something is as it is heard.
    Loudness,
    Percent,
    Hertz,
    Milliseconds,
    Seconds,
    /// `3:1`.
    Ratio,
    Count,
}

/// One setting of an effect.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Param {
    /// Its name in the project file.
    pub key: &'static str,
    pub min: f64,
    pub max: f64,
    pub usual: f64,
    pub unit: Unit,
}

const fn param(key: &'static str, min: f64, max: f64, usual: f64, unit: Unit) -> Param {
    Param { key, min, max, usual, unit }
}

impl Param {
    /// Whether it is set by doublings: a frequency or a time that goes over a wide range.
    pub fn is_by_doublings(&self) -> bool {
        self.min > 0.0 && self.max / self.min >= 20.0 && matches!(self.unit, Unit::Hertz | Unit::Milliseconds | Unit::Seconds)
    }
}

/// The middles of the equalizer's bands, in hertz.
pub const BANDS: [f64; 10] = [31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16_000.0];

const EQUALIZER: [Param; 10] = {
    const fn band(key: &'static str) -> Param {
        param(key, -12.0, 12.0, 0.0, Unit::Decibels)
    }
    [band("31"), band("62"), band("125"), band("250"), band("500"), band("1000"), band("2000"), band("4000"), band("8000"), band("16000")]
};

/// The names of ready-made settings; the window has the words for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PresetName {
    Flat,
    BassBoost,
    TrebleBoost,
    Voice,
    Warm,
    Telephone,
    Light,
    Medium,
    Strong,
    Podcast,
    Streaming,
    Broadcast,
    Mains50,
    Mains60,
    SmallRoom,
    LargeRoom,
    Hall,
    Cathedral,
    Short,
    Long,
}

#[derive(Clone, Copy, Debug)]
pub struct Preset(pub PresetName, pub &'static [f64]);

/// A part of a file where there is only noise.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct NoiseSample {
    pub source: Id,
    pub from: Time,
    pub to: Time,
}

/// An effect in a list, with its settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Written", into = "Written")]
pub struct Effect {
    /// The same in the halves of a clip that was split, and never given to another in the same list.
    pub id: Id,
    pub kind: Kind,
    pub on: bool,
    /// As many as its kind has [`Kind::params`], in their order.
    pub values: Vec<f64>,
    /// What to take for noise. Without one, the quietest of the sound is.
    pub noise: Option<NoiseSample>,
}

impl Effect {
    pub fn new(id: Id, kind: Kind) -> Self {
        Self { id, kind, on: true, values: kind.params().iter().map(|p| p.usual).collect(), noise: None }
    }

    pub fn is_valid(&self) -> bool {
        let params = self.kind.params();
        self.values.len() == params.len() && self.values.iter().zip(params).all(|(v, p)| (p.min..=p.max).contains(v)) && self.noise.is_none_or(|n| Time::ZERO <= n.from && n.from < n.to && n.to <= Time::MAX)
    }

    /// The number of the ready-made settings that these are.
    pub fn preset(&self) -> Option<usize> {
        self.kind.presets().iter().position(|p| p.1 == self.values)
    }

    /// How long it goes on after the sound has ended, in seconds.
    pub fn tail(&self) -> f64 {
        match self.kind {
            Kind::Reverb => self.values[1] + 0.2,
            Kind::Echo => {
                // Until it is 60 dB quieter.
                let (delay, feedback) = (self.values[0] / 1000.0, self.values[1] / 100.0);
                delay * if feedback > 0.01 { 1.0 + 6.9 / -feedback.ln() } else { 1.0 }
            }
            Kind::Chorus => 0.05,
            _ => 0.0,
        }
    }
}

/// An effect as the project file has it: with the names of its settings, so one can get more of them later.
#[derive(Clone, Serialize, Deserialize)]
struct Written {
    id: Id,
    kind: Kind,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    off: bool,
    #[serde(default)]
    values: BTreeMap<String, f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    noise: Option<NoiseSample>,
}

impl From<Effect> for Written {
    fn from(e: Effect) -> Self {
        let values = e.kind.params().iter().zip(&e.values).map(|(p, v)| (p.key.to_owned(), *v)).collect();
        Self { id: e.id, kind: e.kind, off: !e.on, values, noise: e.noise }
    }
}

impl TryFrom<Written> for Effect {
    type Error = &'static str;
    fn try_from(w: Written) -> Result<Self, Self::Error> {
        let values = w.kind.params().iter().map(|p| w.values.get(p.key).copied().unwrap_or(p.usual)).collect();
        let effect = Self { id: w.id, kind: w.kind, on: !w.off, values, noise: w.noise };
        if effect.is_valid() { Ok(effect) } else { Err("an effect has a setting that can't be") }
    }
}

/// Makes an effect's sound. It is given interleaved stereo in blocks of any size, one after another.
pub trait Processor: Send {
    /// Takes over new settings, without a break in the sound. `answer` is what [`Kind::asks`], once it is known.
    fn set(&mut self, values: &[f64], answer: Option<&Answer>);
    fn process(&mut self, sound: &mut [f32]);
    /// How many samples later than it goes in the sound comes out.
    fn latency(&self) -> usize {
        0
    }
}

pub fn processor(kind: Kind, rate: u32) -> Box<dyn Processor> {
    let rate = f64::from(rate);
    match kind {
        Kind::Equalizer => Box::new(filters::Equalizer::new(rate)),
        Kind::Filter => Box::new(filters::Cut::new(rate)),
        Kind::HumRemoval => Box::new(filters::Hum::new(rate)),
        Kind::VocalRemover => Box::new(filters::VocalRemover::new(rate)),
        Kind::Compressor => Box::new(dynamics::Compressor::new(rate)),
        Kind::NoiseGate => Box::new(dynamics::Gate::new(rate)),
        Kind::Limiter => Box::new(dynamics::Limiter::new(rate)),
        Kind::Normalize => Box::new(dynamics::Normalize::default()),
        Kind::Loudness => Box::new(dynamics::Loudness::new(rate)),
        Kind::NoiseReduction => Box::new(noise::NoiseReduction::new(rate)),
        Kind::Reverb => Box::new(space::Reverb::new(rate)),
        Kind::Echo => Box::new(space::Echo::new(rate)),
        Kind::Chorus => Box::new(space::Chorus::new(rate)),
        Kind::Distortion => Box::new(dynamics::Distortion::default()),
        Kind::StereoWidth => Box::new(space::Width::default()),
    }
}

/// What decibels multiply a sample with.
fn from_db(db: f64) -> f32 {
    10f64.powf(db / 20.0) as f32
}

/// A number that goes to a new one evenly over a block, so that a slider makes no steps.
#[derive(Clone, Copy, Debug, Default)]
struct Glide {
    now: f32,
    to: f32,
    set: bool,
}

impl Glide {
    fn to(&mut self, to: f32) {
        self.to = to;
        if !std::mem::replace(&mut self.set, true) {
            self.now = to;
        }
    }

    /// The number for each of `frames` samples.
    fn over(&mut self, frames: usize) -> impl Fn(usize) -> f32 + use<> {
        let (from, to) = (self.now, self.to);
        self.now = to;
        let step = (to - from) / frames.max(1) as f32;
        move |i| from + step * (i + 1) as f32
    }
}

/// Adds as much of an effect to the sound as `mix` says, from 0 to 1. The two are not of one phase, so both keep their
/// loudness in the middle.
fn blend(dry: f32, wet: f32, mix: f32) -> f32 {
    dry * (1.0 - mix).min(0.5) * 2.0 + wet * mix.min(0.5) * 2.0
}

#[cfg(test)]
mod tests {
    use super::noise::learn;
    use super::*;

    pub const RATE: usize = 48_000;

    /// Runs an effect over sound in blocks, and leaves out its delay.
    pub fn run(kind: Kind, values: &[f64], answer: Option<Answer>, sound: &[f32], block: usize) -> Vec<f32> {
        let mut p = processor(kind, RATE as u32);
        p.set(values, answer.as_ref());
        let late = p.latency();
        let mut out = sound.to_vec();
        out.extend(std::iter::repeat_n(0.0, late * 2));
        out.chunks_mut(block * 2).for_each(|b| p.process(b));
        out.drain(..late * 2);
        out
    }

    pub fn usual(kind: Kind) -> Vec<f64> {
        Effect::new(Id(1), kind).values
    }

    pub fn tone(hz: f64, volume: f32, seconds: f64) -> Vec<f32> {
        (0..(seconds * RATE as f64) as usize).flat_map(|i| [(i as f64 * hz / RATE as f64 * std::f64::consts::TAU).sin() as f32 * volume; 2]).collect()
    }

    /// White noise that is the same every time, and another in each channel.
    pub fn hiss(volume: f32, seconds: f64) -> Vec<f32> {
        let mut seed = 1u32;
        (0..(seconds * RATE as f64) as usize * 2)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((seed >> 8) as f32 / (1 << 23) as f32 - 1.0) * volume
            })
            .collect()
    }

    pub fn loudness(sound: &[f32], from: f64, to: f64) -> f32 {
        let part = &sound[(from * RATE as f64) as usize * 2..(to * RATE as f64) as usize * 2];
        (part.iter().map(|x| x * x).sum::<f32>() / part.len() as f32).sqrt()
    }

    pub fn db(ratio: f32) -> f32 {
        20.0 * ratio.log10()
    }

    #[test]
    fn every_effect_is_sound_and_the_same_in_blocks_of_any_size() {
        let sound: Vec<f32> = tone(300.0, 0.4, 0.8).iter().zip(hiss(0.1, 0.8)).map(|(a, b)| a + b).collect();
        for kind in Kind::ALL {
            let e = Effect::new(Id(1), kind);
            assert!(e.is_valid(), "{kind:?}");
            let answer = match kind.asks() {
                Some(What::Peak) => Some(Answer::Level(0.5)),
                Some(What::Loudness) => Some(Answer::Level(-20.0)),
                Some(What::Noise) => Some(Answer::Noise(learn(&sound, RATE as u32, 0.5).into())),
                None => None,
            };
            let whole = run(kind, &e.values, answer.clone(), &sound, 4096);
            assert!(whole.iter().all(|s| s.is_finite() && s.abs() < 8.0), "{kind:?}");
            let parts = run(kind, &e.values, answer, &sound, 333);
            let off = whole.iter().zip(&parts).fold(0f32, |m, (a, b)| m.max((a - b).abs()));
            assert!(off < 2e-3, "{kind:?}: {off}");
            // The ends of every range are good too.
            for pick in [|p: &Param| p.min, |p: &Param| p.max] {
                let values: Vec<f64> = kind.params().iter().map(pick).collect();
                assert!(run(kind, &values, None, &sound, 512).iter().all(|s| s.is_finite() && s.abs() < 300.0), "{kind:?} {values:?}");
            }
            for preset in kind.presets() {
                assert!(Effect { values: preset.1.to_vec(), ..e.clone() }.is_valid(), "{kind:?} {:?}", preset.0);
            }
        }
    }

    #[test]
    fn settings_are_written_by_name() {
        let mut e = Effect::new(Id(3), Kind::Compressor);
        e.values[1] = 5.0;
        let text = serde_json::to_string(&e).unwrap();
        assert!(text.contains("\"ratio\":5.0") && text.contains("\"compressor\"") && !text.contains("off"), "{text}");
        assert_eq!(serde_json::from_str::<Effect>(&text).unwrap(), e);
        // One that isn't there is as usual, and one that can't be is no good.
        let less = serde_json::from_str::<Effect>(r#"{"id":3,"kind":"compressor","off":true,"values":{"ratio":5}}"#).unwrap();
        assert_eq!(less, Effect { on: false, ..e });
        assert!(serde_json::from_str::<Effect>(r#"{"id":3,"kind":"compressor","values":{"ratio":500}}"#).is_err());
    }

    #[test]
    fn a_preset_is_known_by_its_settings() {
        let mut e = Effect::new(Id(1), Kind::Compressor);
        assert_eq!(e.preset(), Some(1));
        e.values[0] = -21.0;
        assert_eq!(e.preset(), None);
    }

    #[test]
    fn a_tail_lasts_until_it_is_quiet() {
        for (kind, values) in [(Kind::Reverb, vec![50.0, 1.0, 50.0]), (Kind::Echo, vec![200.0, 60.0, 50.0])] {
            let e = Effect { values: values.clone(), ..Effect::new(Id(1), kind) };
            let mut sound = tone(500.0, 0.5, 0.2);
            sound.resize(((0.2 + e.tail()) * RATE as f64) as usize * 2, 0.0);
            let out = run(kind, &values, None, &sound, 512);
            let end = out.len() as f64 / RATE as f64 / 2.0;
            assert!(loudness(&out, 0.3, 0.4) > 0.005, "{kind:?}");
            assert!(loudness(&out, end - 0.05, end) < 0.002, "{kind:?}: {}", loudness(&out, end - 0.05, end));
        }
    }
}
