//! Mixes a project. Playback and the export both take it from here, so what is saved is what was heard.

use crate::chain::{self, Chain};
use crate::library::{Library, Sound};
use crate::measure::{Answer, Measures, Question, Scope};
use crate::model::{gain, Clip, Id, Project, Track};
use crate::stretch::{resample, Stretch};
use anyhow::Context;
use sharex_media::save::Refused;
use sharex_media::time::Time;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

/// How loud the last block was, by channel: 1 is as loud as a file can be.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Levels {
    pub all: [f32; 2],
    pub tracks: Vec<(Id, [f32; 2])>,
}

/// One clip being heard.
#[derive(Default)]
struct Voice {
    stretch: Option<Stretch>,
    /// What the stretch was made for, and the clip's sample that comes out of it next.
    part: Option<Part>,
    next_stretched: i64,
    chain: Chain,
    /// The clip's sample that comes next.
    next: i64,
    /// What it was last multiplied with, so that a change of it is a slope and not a step.
    gain: Option<f32>,
    /// What it plays, and samples to work it out from.
    sound: Vec<f32>,
    scratch: Vec<f32>,
}

/// What decides how a clip's sound is read from its file.
#[derive(Clone, Copy, PartialEq)]
struct Part {
    source: Id,
    origin: i64,
    speed: f64,
    tape: bool,
    pitch: f64,
    reversed: bool,
}

/// A clip as it is heard: in samples, and with what is beside it.
struct Heard<'a> {
    clip: &'a Clip,
    sound: &'a Sound,
    length: i64,
    /// Whether another clip goes on where it begins or ends.
    joined: (bool, bool),
    /// Whether its edges cut through sound.
    cuts: (bool, bool),
}

/// The effects of a track at work, and what it was last multiplied with.
#[derive(Default)]
struct Strip {
    chain: Chain,
    gain: Option<[f32; 2]>,
}

/// Seconds a clip's edge takes to come in or go where it cuts through sound, so that it doesn't click.
const DECLICK: f64 = 0.0025;

/// Why an exact engine stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stopped {
    /// Nobody wants what it makes any more.
    Unwanted,
    Refused(Refused),
}

impl From<Refused> for Stopped {
    fn from(why: Refused) -> Self {
        Self::Refused(why)
    }
}

/// Mixes from any place on; one place after another is quickest.
pub struct Engine<'a> {
    library: Arc<Library>,
    measures: Arc<Measures>,
    /// Waits for sound that isn't decoded yet and for what effects have to know, and stops at sound that can't be read or
    /// stretched, instead of leaving it out. It does all that only for as long as this says that it is wanted.
    exact: Option<&'a dyn Fn() -> bool>,
    /// The project that the questions are about.
    project: Option<Arc<Project>>,
    questions: HashMap<(Scope, Id), Arc<Question>>,
    answers: HashMap<(Scope, Id), Answer>,
    voices: HashMap<Id, Voice>,
    strips: HashMap<Id, Strip>,
    all: Chain,
    volume: Option<f32>,
    /// The sample that comes next.
    next: i64,
    levels: Levels,
    broken: HashMap<PathBuf, String>,
}

impl<'a> Engine<'a> {
    /// One to listen to, which leaves out what isn't there yet.
    pub fn new(library: Arc<Library>, measures: Arc<Measures>) -> Self {
        Self::make(library, measures, None)
    }

    /// One that waits for everything it needs, while it is `wanted`, and stops when something can't be had.
    pub fn exact(library: Arc<Library>, measures: Arc<Measures>, wanted: &'a dyn Fn() -> bool) -> Self {
        Self::make(library, measures, Some(wanted))
    }

    fn make(library: Arc<Library>, measures: Arc<Measures>, exact: Option<&'a dyn Fn() -> bool>) -> Self {
        Self {
            library,
            measures,
            exact,
            project: None,
            questions: HashMap::new(),
            answers: HashMap::new(),
            voices: HashMap::new(),
            strips: HashMap::new(),
            all: Chain::default(),
            volume: None,
            next: 0,
            levels: Levels::default(),
            broken: HashMap::new(),
        }
    }

    /// Finds the answers to what the effects ask, as far as they are known.
    fn prepare(&mut self, project: &Arc<Project>) -> Result<(), Stopped> {
        if self.project.as_ref().is_none_or(|p| !Arc::ptr_eq(p, project)) {
            let questions: HashMap<_, _> = crate::measure::questions(project).into_iter().map(|(key, q)| (key, Arc::new(q))).collect();
            self.answers.retain(|key, _| questions.get(key).is_some_and(|q| self.questions.get(key) == Some(q)));
            self.questions = questions;
            self.project = Some(project.clone());
        }
        for (key, question) in &self.questions {
            if self.answers.contains_key(key) {
                continue;
            }
            let known = match self.exact {
                Some(wanted) => Some(self.measures.find_out(question, &self.library, wanted)?),
                None => self.measures.get(question),
            };
            if let Some(answer) = known {
                self.answers.insert(*key, answer);
            }
        }
        Ok(())
    }

    /// Fills `out` with the project from sample `start` on, in interleaved stereo. It can go over 1.
    pub fn render(&mut self, project: &Arc<Project>, start: i64, out: &mut [f32]) -> Result<(), Stopped> {
        self.prepare(project)?;
        if std::mem::replace(&mut self.next, start + (out.len() / 2) as i64) != start {
            // A jump begins with everything as it is.
            self.strips.values_mut().for_each(|s| s.gain = None);
            self.volume = None;
        }
        self.levels.tracks.clear();
        self.broken.clear();
        self.strips.retain(|&id, _| project.track(id).is_some_and(|t| project.is_heard(t)));
        let mut heard = Vec::new();
        let answers = std::mem::take(&mut self.answers);
        let mut all = std::mem::take(&mut self.all);
        let done = all.read(project.rate, &project.effects, |e| answers.get(&(Scope::Project, e)).cloned(), start, out, |at, out| self.render_tracks(project, &answers, at, out, &mut heard));
        (self.all, self.answers) = (all, answers);
        done?;
        self.voices.retain(|id, _| heard.contains(id));
        let volume = gain(project.volume);
        let from = self.volume.replace(volume).unwrap_or(volume);
        slope(out, [from; 2], [volume; 2]);
        self.levels.all = peak(out);
        Ok(())
    }

    /// Fills `out` with all tracks from sample `start` on.
    fn render_tracks(&mut self, project: &Project, answers: &HashMap<(Scope, Id), Answer>, start: i64, out: &mut [f32], heard: &mut Vec<Id>) -> Result<(), Stopped> {
        out.fill(0.0);
        let mut buffer = vec![0.0; out.len()];
        for track in project.tracks.iter().filter(|t| project.is_heard(t)) {
            let mut strip = self.strips.remove(&track.id).unwrap_or_default();
            let mut any = !track.effects.is_empty();
            let done = strip.chain.read(project.rate, &track.effects, |e| answers.get(&(Scope::Track(track.id), e)).cloned(), start, &mut buffer, |at, out| {
                out.fill(0.0);
                self.render_clips(project, track, answers, at, out, heard).map(|found| any |= found)
            });
            let to = sides(gain(track.volume), track.pan);
            let from = strip.gain.replace(to).unwrap_or(to);
            self.strips.insert(track.id, strip);
            done?;
            if any {
                slope(&mut buffer, from, to);
                self.levels.tracks.push((track.id, peak(&buffer)));
                out.iter_mut().zip(&buffer).for_each(|(o, s)| *o += s);
            }
        }
        Ok(())
    }

    /// Adds the clips of `track` to `out`. Whether there were any.
    fn render_clips(&mut self, project: &Project, track: &Track, answers: &HashMap<(Scope, Id), Answer>, start: i64, out: &mut [f32], heard: &mut Vec<Id>) -> Result<bool, Stopped> {
        let end = start + (out.len() / 2) as i64;
        let mut any = false;
        for (i, clip) in track.clips.iter().enumerate() {
            let begin = project.sample_at(clip.start);
            let length = project.sample_at(clip.end()) - begin;
            let before = i.checked_sub(1).map(|b| &track.clips[b]).filter(|b| b.continues_in(clip));
            let after = track.clips.get(i + 1).filter(|n| clip.continues_in(n));
            // What its effects still have to give is given by the clip that goes on.
            let tail = if after.is_some() { 0 } else { chain::tail(&clip.effects, project.rate) };
            let (first, last) = (begin.max(start), (begin + length + tail).min(end));
            if first >= last || clip.muted {
                continue;
            }
            let Some(source) = project.source(clip.source) else { continue };
            let sound = self.library.get(source, project.rate);
            if let Some(wanted) = self.exact {
                let read = sound.wait_while(wanted).ok_or(Stopped::Unwanted)?;
                read.map_err(|e| if source.path.is_file() { Refused::Unreadable(source.path.clone(), e) } else { Refused::Missing(source.path.clone()) })?;
            } else if let Some(e) = sound.error() {
                self.broken.insert(source.path.clone(), e);
            }
            any = true;
            heard.push(clip.id);
            // The edges that cut through sound: not where its file begins or ends, or where another clip goes on.
            let (begins, ends) = (clip.offset <= Time::ZERO, clip.offset + clip.span() + project.sample() >= source.duration);
            let (begins, ends) = if clip.reversed { (ends, begins) } else { (begins, ends) };
            let part = Heard { clip, sound: &sound, length, joined: (before.is_some(), after.is_some()), cuts: (before.is_none() && !begins, after.is_none() && !ends) };
            if let Err(e) = self.add_clip(project, &part, before, answers, first - begin, &mut out[(first - start) as usize * 2..(last - start) as usize * 2]) {
                let (path, reason) = (source.path.clone(), format!("{e:#}"));
                if self.exact.is_some() {
                    return Err(Refused::Unreadable(path, reason).into());
                }
                self.broken.insert(path, reason);
            }
        }
        Ok(any)
    }

    /// Adds a clip from its sample `at` on to `out`. What can't be read or stretched is silent.
    fn add_clip(&mut self, project: &Project, heard: &Heard, before: Option<&Clip>, answers: &HashMap<(Scope, Id), Answer>, at: i64, out: &mut [f32]) -> anyhow::Result<()> {
        let (clip, length) = (heard.clip, heard.length);
        if self.voices.get(&clip.id).is_none_or(|v| v.next != at) {
            // The clip that this one goes on from hands over its voice: a split leaves nothing to hear.
            let handed = before.filter(|_| at == 0).and_then(|b| {
                let mut voice = self.voices.remove(&b.id)?;
                // Everything in it counts from where the clip before began.
                let zero = project.sample_at(b.end()) - project.sample_at(b.start);
                voice.chain.count_from(zero);
                voice.next_stretched -= zero;
                if let Some(stretch) = &mut voice.stretch {
                    stretch.count_from((origin(project, clip) - origin(project, b)).abs());
                }
                voice.part = voice.part.map(|p| Part { origin: origin(project, clip), ..p });
                Some(voice)
            });
            self.voices.insert(clip.id, handed.unwrap_or_default());
        }
        let Some(voice) = self.voices.get_mut(&clip.id) else { return Ok(()) };
        let Voice { stretch, part, next_stretched, chain, sound, scratch, .. } = voice;
        sound.resize(out.len(), 0.0);
        let mut stretcher = Stretcher { stretch, part, next: next_stretched, scratch };
        let answer = |e: Id| answers.get(&(Scope::Clip(clip.id), e)).cloned();
        let mut played = Ok(());
        let _ = chain.read::<()>(project.rate, &clip.effects, answer, at, sound, |at, out| {
            if let Err(e) = stretcher.play(project, heard, at, out) {
                played = Err(e);
            }
            Ok(())
        });
        voice.next = at + (out.len() / 2) as i64;
        let to = gain(clip.volume);
        let from = voice.gain.replace(to).unwrap_or(to);
        let step = (to - from) / (out.len() / 2) as f32;
        let (fade_in, fade_out) = (project.sample_at(clip.fade_in), project.sample_at(clip.fade_out));
        for (i, (out, sample)) in out.as_chunks_mut::<2>().0.iter_mut().zip(voice.sound.as_chunks::<2>().0).enumerate() {
            let n = at + i as i64;
            // An echo after the end of a clip that faded out stays silent too.
            let ends = if n >= length { f32::from(u8::from(fade_out == 0)) } else { fade(length - 1 - n, fade_out) };
            let gain = (from + step * (i + 1) as f32) * fade(n, fade_in) * ends;
            out[0] += sample[0] * gain;
            out[1] += sample[1] * gain;
        }
        played
    }

    /// How loud the last block was.
    pub fn levels(&self) -> &Levels {
        &self.levels
    }

    /// The files heard in the last block that can't be read, with the reasons.
    pub fn broken(&self) -> &HashMap<PathBuf, String> {
        &self.broken
    }
}

/// The part of a voice that reads the clip's file.
struct Stretcher<'a> {
    stretch: &'a mut Option<Stretch>,
    part: &'a mut Option<Part>,
    next: &'a mut i64,
    scratch: &'a mut Vec<f32>,
}

impl Stretcher<'_> {
    /// Fills `out` with the clip from its sample `at` on, before its effects. Outside of the clip there is silence, or the
    /// clip that goes on there, which plays the same file on. After an error there is silence too.
    fn play(&mut self, project: &Project, heard: &Heard, at: i64, out: &mut [f32]) -> anyhow::Result<()> {
        out.fill(0.0);
        let first = if heard.joined.0 { at } else { at.max(0) };
        let end = at + (out.len() / 2) as i64;
        let last = if heard.joined.1 { end } else { end.min(heard.length) };
        if first >= last {
            return Ok(());
        }
        let out = &mut out[(first - at) as usize * 2..(last - at) as usize * 2];
        self.read(project, heard, first, out).inspect_err(|_| out.fill(0.0))?;
        let soft = (f64::from(project.rate) * DECLICK) as i64;
        let near = |n: i64| (heard.cuts.0 && n < soft) || (heard.cuts.1 && heard.length - 1 - n < soft);
        if near(first) || near(last - 1) {
            for (i, s) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                let n = first + i as i64;
                let gain = if heard.cuts.0 { fade(n, soft) } else { 1.0 } * if heard.cuts.1 { fade(heard.length - 1 - n, soft) } else { 1.0 };
                *s = [s[0] * gain, s[1] * gain];
            }
        }
        Ok(())
    }

    fn read(&mut self, project: &Project, heard: &Heard, at: i64, out: &mut [f32]) -> anyhow::Result<()> {
        let (clip, sound) = (heard.clip, heard.sound);
        let origin = origin(project, clip);
        let mut done = Ok(());
        let mut read = |from: i64, out: &mut [f32]| {
            let begins = if clip.reversed { origin - from - (out.len() / 2) as i64 } else { origin + from };
            if let Err(e) = sound.read(begins, out) {
                done = Err(e);
            }
            if clip.reversed {
                out.as_chunks_mut::<2>().0.reverse();
            }
        };
        if clip.speed == 1.0 && clip.pitch == 0.0 {
            read(at, out);
        } else if clip.tape && clip.pitch == 0.0 {
            resample(clip.speed, at as f64 * clip.speed, out, self.scratch, read);
        } else {
            let part = Part { source: clip.source, origin, speed: clip.speed, tape: clip.tape, pitch: clip.pitch, reversed: clip.reversed };
            if *self.part != Some(part) || *self.next != at {
                *self.stretch = None;
                *self.part = Some(part);
            }
            let raised = 2f64.powf(clip.pitch / 12.0);
            let pitch = if clip.tape { raised * clip.speed } else { raised };
            let stretch = match self.stretch {
                Some(s) => s,
                None => self.stretch.insert(Stretch::new(project.rate, clip.speed, pitch, (at as f64 * clip.speed).round() as i64)?),
            };
            stretch.read(out, read)?;
            *self.next = at + (out.len() / 2) as i64;
        }
        done.context("the decoded sound can't be read")
    }
}

/// The sample of its file that a clip begins with, as it is played.
fn origin(project: &Project, clip: &Clip) -> i64 {
    let begins = if clip.reversed { clip.offset + clip.span() } else { clip.offset };
    project.sample_at(begins + Time(project.sample().0 / 2))
}

/// How loud a fade of `over` samples is `n` samples from its silent end. By the sine it sounds even.
pub fn fade(n: i64, over: i64) -> f32 {
    if n >= over { 1.0 } else { ((n as f32 + 0.5) / over as f32 * std::f32::consts::FRAC_PI_2).sin() }
}

/// What the left and the right are multiplied with.
fn sides(gain: f32, pan: f64) -> [f32; 2] {
    let pan = pan as f32;
    [gain * (1.0 - pan).min(1.0), gain * (1.0 + pan).min(1.0)]
}

/// Multiplies `sound` with what goes evenly `from` one `to` the other.
fn slope(sound: &mut [f32], from: [f32; 2], to: [f32; 2]) {
    if from == to && to == [1.0; 2] {
        return;
    }
    let frames = sound.as_chunks_mut::<2>().0;
    let step = [0, 1].map(|c| (to[c] - from[c]) / frames.len().max(1) as f32);
    for (i, s) in frames.iter_mut().enumerate() {
        for c in 0..2 {
            s[c] *= from[c] + step[c] * (i + 1) as f32;
        }
    }
}

fn peak(sound: &[f32]) -> [f32; 2] {
    sound.as_chunks::<2>().0.iter().fold([0.0; 2], |m, s| [m[0].max(s[0].abs()), m[1].max(s[1].abs())])
}
