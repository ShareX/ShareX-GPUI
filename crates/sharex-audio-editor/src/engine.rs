//! Mixes a project. Playback and the export both take it from here, so what is saved is what was heard.

use crate::library::{Library, Sound};
use crate::model::{gain, Clip, Id, Project, Track};
use crate::stretch::{resample, Stretch};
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
    /// What it was made for: another part of a file, or another speed, needs another stretch.
    clip: Option<Clip>,
    /// The clip's sample that comes next.
    next: i64,
    stretch: Option<Stretch>,
    gain: f32,
    /// What it plays, and samples to work it out from.
    sound: Vec<f32>,
    scratch: Vec<f32>,
}

/// A clip in samples.
struct Place {
    start: i64,
    length: i64,
}

/// Seconds a clip's edge takes to come in or go where it cuts through sound, so that it doesn't click.
const DECLICK: f64 = 0.0025;

/// Mixes from any place on; one place after another is quickest.
pub struct Engine {
    library: Arc<Library>,
    /// Waits for sound that isn't decoded yet, and stops at sound that can't be read, instead of leaving it out.
    exact: bool,
    voices: HashMap<Id, Voice>,
    /// What each track was last multiplied with, so that a change of it is a slope and not a step.
    gains: HashMap<Id, [f32; 2]>,
    volume: Option<f32>,
    /// The sample that comes next.
    next: i64,
    levels: Levels,
    broken: HashMap<PathBuf, String>,
    track: Vec<f32>,
}

impl Engine {
    pub fn new(library: Arc<Library>, exact: bool) -> Self {
        Self { library, exact, voices: HashMap::new(), gains: HashMap::new(), volume: None, next: 0, levels: Levels::default(), broken: HashMap::new(), track: Vec::new() }
    }

    /// Fills `out` with the project from sample `start` on, in interleaved stereo. It can go over 1.
    pub fn render(&mut self, project: &Project, start: i64, out: &mut [f32]) -> Result<(), Refused> {
        out.fill(0.0);
        if std::mem::replace(&mut self.next, start + (out.len() / 2) as i64) != start {
            // A jump begins with everything as it is.
            self.gains.clear();
            self.volume = None;
        }
        self.levels.tracks.clear();
        self.broken.clear();
        let mut heard = Vec::new();
        let mut buffer = std::mem::take(&mut self.track);
        buffer.resize(out.len(), 0.0);
        for track in &project.tracks {
            if !project.is_heard(track) {
                self.gains.remove(&track.id);
                continue;
            }
            buffer.fill(0.0);
            let any = self.render_track(project, track, start, &mut buffer, &mut heard)?;
            let to = sides(gain(track.volume), track.pan);
            let from = self.gains.insert(track.id, to).unwrap_or(to);
            if any {
                slope(&mut buffer, from, to);
                self.levels.tracks.push((track.id, peak(&buffer)));
                out.iter_mut().zip(&buffer).for_each(|(o, s)| *o += s);
            }
        }
        self.track = buffer;
        self.voices.retain(|id, _| heard.contains(id));
        let volume = gain(project.volume);
        let from = self.volume.replace(volume).unwrap_or(volume);
        slope(out, [from; 2], [volume; 2]);
        self.levels.all = peak(out);
        Ok(())
    }

    /// Adds the clips of `track` to `out`. Whether there were any.
    fn render_track(&mut self, project: &Project, track: &Track, start: i64, out: &mut [f32], heard: &mut Vec<Id>) -> Result<bool, Refused> {
        let end = start + (out.len() / 2) as i64;
        let mut any = false;
        for (i, clip) in track.clips.iter().enumerate() {
            let place = Place { start: project.sample_at(clip.start), length: project.sample_at(clip.end()) - project.sample_at(clip.start) };
            let (first, last) = (place.start.max(start), (place.start + place.length).min(end));
            if first >= last || clip.muted {
                continue;
            }
            let Some(source) = project.source(clip.source) else { continue };
            let sound = self.library.get(source, project.rate);
            if self.exact {
                sound.wait().map_err(|e| if source.path.is_file() { Refused::Unreadable(source.path.clone(), e) } else { Refused::Missing(source.path.clone()) })?;
            } else if let Some(e) = sound.error() {
                self.broken.insert(source.path.clone(), e);
            }
            any = true;
            heard.push(clip.id);
            let before = i.checked_sub(1).map(|b| &track.clips[b]).filter(|b| b.continues_in(clip));
            let after = track.clips.get(i + 1).filter(|n| clip.continues_in(n));
            // The edges that cut through sound: not where its file begins or ends, or where another clip goes on.
            let (begins, ends) = (clip.offset <= Time::ZERO, clip.offset + clip.span() + project.sample() >= source.duration);
            let (begins, ends) = if clip.reversed { (ends, begins) } else { (begins, ends) };
            let cuts = (before.is_none() && !begins, after.is_none() && !ends);
            let part = &mut out[(first - start) as usize * 2..(last - start) as usize * 2];
            self.add_clip(project, clip, before, &sound, first - place.start, place.length, cuts, part);
        }
        Ok(any)
    }

    /// Adds a clip from its sample `at` on to `out`.
    #[allow(clippy::too_many_arguments)]
    fn add_clip(&mut self, project: &Project, clip: &Clip, before: Option<&Clip>, sound: &Sound, at: i64, length: i64, cuts: (bool, bool), out: &mut [f32]) {
        let same = |a: &Clip| (a.source, a.offset, a.speed, a.tape, a.pitch, a.reversed, a.reversed.then_some(a.length)) == (clip.source, clip.offset, clip.speed, clip.tape, clip.pitch, clip.reversed, clip.reversed.then_some(clip.length));
        let good = self.voices.get(&clip.id).is_some_and(|v| v.next == at && v.clip.as_ref().is_some_and(same));
        if !good {
            // The clip that this one goes on from hands over its voice: a split leaves nothing to hear.
            let handed = before.filter(|_| at == 0).and_then(|b| {
                let mut voice = self.voices.remove(&b.id)?;
                // Its stretch counts from where the clip before began.
                if let Some(stretch) = &mut voice.stretch {
                    stretch.count_from((origin(project, clip) - origin(project, b)).abs());
                }
                Some(voice)
            });
            let level = handed.as_ref().or(self.voices.get(&clip.id).filter(|v| v.next == at)).map(|v| v.gain);
            let voice = Voice { stretch: handed.and_then(|v| v.stretch), gain: level.unwrap_or(gain(clip.volume)), next: at, ..Voice::default() };
            self.voices.insert(clip.id, voice);
        }
        let Some(voice) = self.voices.get_mut(&clip.id) else { return };
        voice.clip = Some(clip.clone());
        voice.sound.resize(out.len(), 0.0);
        if let Err(e) = voice.play(project, clip, sound, at) {
            log::warn!("a clip can't be stretched: {e:#}");
            voice.sound.fill(0.0);
        }
        voice.next = at + (out.len() / 2) as i64;
        let to = gain(clip.volume);
        let from = std::mem::replace(&mut voice.gain, to);
        let step = (to - from) / (out.len() / 2) as f32;
        let soft = (f64::from(project.rate) * DECLICK) as i64;
        let fade_in = project.sample_at(clip.fade_in).max(if cuts.0 { soft } else { 0 });
        let fade_out = project.sample_at(clip.fade_out).max(if cuts.1 { soft } else { 0 });
        for (i, (out, sample)) in out.as_chunks_mut::<2>().0.iter_mut().zip(voice.sound.as_chunks::<2>().0).enumerate() {
            let n = at + i as i64;
            let gain = (from + step * (i + 1) as f32) * fade(n, fade_in) * fade(length - 1 - n, fade_out);
            out[0] += sample[0] * gain;
            out[1] += sample[1] * gain;
        }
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

impl Voice {
    /// Fills `sound` with the clip from its sample `at` on, before its volume and fades.
    fn play(&mut self, project: &Project, clip: &Clip, sound: &Sound, at: i64) -> anyhow::Result<()> {
        let origin = origin(project, clip);
        let read = |from: i64, out: &mut [f32]| {
            if !clip.reversed {
                return sound.read(origin + from, out);
            }
            sound.read(origin - from - (out.len() / 2) as i64, out);
            let frames = out.as_chunks_mut::<2>().0;
            frames.reverse();
        };
        let raised = 2f64.powf(clip.pitch / 12.0);
        if clip.speed == 1.0 && clip.pitch == 0.0 {
            read(at, &mut self.sound);
        } else if clip.tape && clip.pitch == 0.0 {
            resample(clip.speed, at as f64 * clip.speed, &mut self.sound, &mut self.scratch, read);
        } else {
            let pitch = if clip.tape { raised * clip.speed } else { raised };
            let stretch = match &mut self.stretch {
                Some(s) => s,
                None => self.stretch.insert(Stretch::new(project.rate, clip.speed, pitch, (at as f64 * clip.speed).round() as i64)?),
            };
            stretch.read(&mut self.sound, read)?;
        }
        Ok(())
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
