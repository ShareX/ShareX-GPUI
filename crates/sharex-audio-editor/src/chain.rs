//! Sound going through a list of effects. Some give it back later than they get it: the chain reads that much ahead, so
//! what comes out is in time with everything else.

use crate::effects::{processor, Effect, Processor};
use crate::measure::Answer;
use crate::model::Id;

/// How far before a place the sound is begun with after a jump, so that what goes by the sound before it has some.
const RUN_UP: i64 = 8192;

struct Node {
    id: Id,
    processor: Box<dyn Processor>,
    /// What it was last set to.
    values: Vec<f64>,
    answer: Option<Answer>,
}

/// The effects of a clip, a track or the project at work.
#[derive(Default)]
pub struct Chain {
    nodes: Vec<Node>,
    /// The kinds of the nodes, in order.
    kinds: Vec<crate::effects::Kind>,
    /// The sample that comes out next, and the one that goes in next.
    next: i64,
    fed: i64,
    /// What came out before it was asked for.
    ahead: Vec<f32>,
    /// Samples that come out before the next one that is wanted.
    skip: usize,
    /// Whether it has begun.
    runs: bool,
}

/// How long the sound of effects goes on after what goes in has ended, in samples.
pub fn tail(effects: &[Effect], rate: u32) -> i64 {
    (effects.iter().filter(|e| e.on).map(Effect::tail).sum::<f64>() * f64::from(rate)).ceil() as i64
}

impl Chain {
    /// From now on the samples are counted from sample `zero`.
    pub fn count_from(&mut self, zero: i64) {
        self.next -= zero;
        self.fed -= zero;
    }

    /// Fills `out` with what comes out of the effects from sample `at` on. `source` gives the sound that goes in from one
    /// of its samples on, and `answer` what an effect asks.
    pub fn read<E>(&mut self, rate: u32, effects: &[Effect], answer: impl Fn(Id) -> Option<Answer>, at: i64, out: &mut [f32], mut source: impl FnMut(i64, &mut [f32]) -> Result<(), E>) -> Result<(), E> {
        let on: Vec<&Effect> = effects.iter().filter(|e| e.on).collect();
        if on.is_empty() {
            *self = Self::default();
            return source(at, out);
        }
        let same = self.nodes.len() == on.len() && self.nodes.iter().zip(&self.kinds).zip(&on).all(|((n, k), e)| n.id == e.id && *k == e.kind);
        if !same {
            // Those that were there go on, wherever they are now, as long as nothing comes later than before by it.
            let before = self.latency();
            let mut old: Vec<(Node, crate::effects::Kind)> = std::mem::take(&mut self.nodes).into_iter().zip(std::mem::take(&mut self.kinds)).collect();
            for e in &on {
                let there = old.iter().position(|(n, k)| n.id == e.id && *k == e.kind);
                let node = there.map(|i| old.swap_remove(i).0).unwrap_or_else(|| Node { id: e.id, processor: processor(e.kind, rate), values: Vec::new(), answer: None });
                self.nodes.push(node);
                self.kinds.push(e.kind);
            }
            self.runs &= before == self.latency();
        }
        if !self.runs || self.next != at {
            // From the start, with nothing left of another place.
            for (node, e) in self.nodes.iter_mut().zip(&on) {
                *node = Node { id: e.id, processor: processor(e.kind, rate), values: Vec::new(), answer: None };
            }
            self.ahead.clear();
            self.runs = true;
            (self.next, self.fed) = (at, at - RUN_UP);
            self.skip = RUN_UP as usize + self.latency();
        }
        for (node, e) in self.nodes.iter_mut().zip(&on) {
            // What isn't known yet is what it was before: better than nothing.
            let known = answer(e.id).or_else(|| node.answer.clone());
            if node.values != e.values || node.answer != known {
                node.processor.set(&e.values, known.as_ref());
                node.values.clone_from(&e.values);
                node.answer = known;
            }
        }
        while self.ahead.len() < out.len() {
            // As much as there is to catch up with, or as is asked for.
            let frames = if self.skip > 0 { self.skip.min(4096) } else { (out.len() - self.ahead.len()) / 2 };
            let start = self.ahead.len();
            self.ahead.resize(start + frames * 2, 0.0);
            let block = &mut self.ahead[start..];
            source(self.fed, block)?;
            self.fed += frames as i64;
            self.nodes.iter_mut().for_each(|n| n.processor.process(block));
            let skip = self.skip.min(frames);
            self.ahead.drain(start..start + skip * 2);
            self.skip -= skip;
        }
        out.copy_from_slice(&self.ahead[..out.len()]);
        self.ahead.drain(..out.len());
        self.next += (out.len() / 2) as i64;
        Ok(())
    }

    fn latency(&self) -> usize {
        self.nodes.iter().map(|n| n.processor.latency()).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::Kind;

    fn ramp(from: i64, out: &mut [f32]) -> Result<(), ()> {
        for (i, s) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            *s = [((from + i as i64) as f32 * 0.01).sin() * 0.2; 2];
        }
        Ok(())
    }

    fn read(chain: &mut Chain, effects: &[Effect], at: i64, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0; frames * 2];
        chain.read(48_000, effects, |_| None, at, &mut out, ramp).unwrap();
        out
    }

    #[test]
    fn what_comes_out_is_in_time() {
        // Neither changes sound like this, but both give it back later.
        let effects = [Effect::new(Id(1), Kind::Limiter), Effect::new(Id(2), Kind::NoiseReduction)];
        let mut wanted = vec![0.0; 1000];
        for at in [0, 777, 100_000] {
            let mut chain = Chain::default();
            for n in 0..5 {
                ramp(at + n * 500, &mut wanted).unwrap();
                let out = read(&mut chain, &effects, at + n * 500, 500);
                assert!(out.iter().zip(&wanted).all(|(a, b)| (a - b).abs() < 1e-4), "{at} {n}");
            }
            // Without effects it is the sound itself.
            assert_eq!(read(&mut chain, &[], at + 7, 500), { ramp(at + 7, &mut wanted).unwrap(); wanted.clone() });
        }
    }

    #[test]
    fn an_effect_that_is_turned_on_leaves_the_others_running() {
        let mut echo = Effect::new(Id(1), Kind::Echo);
        echo.values = vec![100.0, 50.0, 100.0];
        let both = [echo.clone(), Effect::new(Id(2), Kind::Equalizer)];
        let (mut a, mut b) = (Chain::default(), Chain::default());
        for n in 0..40 {
            let one = read(&mut a, std::slice::from_ref(&echo), n * 480, 480);
            let two = read(&mut b, if n % 7 < 3 { std::slice::from_ref(&echo) } else { &both }, n * 480, 480);
            assert_eq!(one, two, "{n}");
        }
        assert_eq!(tail(&both, 48_000), tail(&both[..1], 48_000));
        assert_eq!(tail(&[Effect { on: false, ..echo }], 48_000), 0);
    }
}
