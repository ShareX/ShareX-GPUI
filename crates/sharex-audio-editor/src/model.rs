//! The project: the files it uses and tracks of clips that play parts of them. Everything the editor can undo is in here,
//! and nothing else is. It names its files, it doesn't hold their sound, so history keeps whole copies.
//!
//! Nothing an edit does touches a file: cutting changes which part of it a clip plays, and volume, fades and speed are
//! applied as it is heard. Clips on one track are sorted and never overlap ([`Track::is_valid`]).

use crate::effects::Effect;
use serde::{Deserialize, Serialize};
use sharex_media::history::Edited;
use sharex_media::time::{Time, TICKS};
use std::collections::HashSet;
use std::path::PathBuf;

pub use sharex_media::Id;

/// The sample rates a project can have.
pub const RATES: [u32; 4] = [44_100, 48_000, 88_200, 96_000];
/// How quiet and loud something can be made, in decibels. The quietest is silence.
pub const VOLUMES: (f64, f64) = (-60.0, 24.0);
pub const SPEEDS: (f64, f64) = (0.25, 4.0);
/// In semitones.
pub const PITCHES: (f64, f64) = (-12.0, 12.0);
/// How many colours tracks have.
pub const COLORS: u8 = 8;

/// What a volume in decibels multiplies samples with.
pub fn gain(volume: f64) -> f32 {
    if volume <= VOLUMES.0 { 0.0 } else { 10f64.powf(volume / 20.0) as f32 }
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// A file with sound that the project uses.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub id: Id,
    pub path: PathBuf,
    pub duration: Time,
    /// One or two; more are mixed down to two.
    pub channels: u8,
}

impl Source {
    /// The file's name without its extension.
    pub fn name(&self) -> String {
        self.path.file_stem().map_or_else(|| self.path.display().to_string(), |n| n.to_string_lossy().into_owned())
    }
}

/// A part of a file on a track, from `start` for `length`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: Id,
    pub source: Id,
    pub start: Time,
    pub length: Time,
    /// Where in the file the part begins that it plays.
    #[serde(default, skip_serializing_if = "is_default")]
    pub offset: Time,
    /// In decibels.
    #[serde(default, skip_serializing_if = "is_default")]
    pub volume: f64,
    #[serde(default, skip_serializing_if = "is_default")]
    pub muted: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    pub fade_in: Time,
    #[serde(default, skip_serializing_if = "is_default")]
    pub fade_out: Time,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub speed: f64,
    /// Another speed also changes the pitch, as a tape does.
    #[serde(default, skip_serializing_if = "is_default")]
    pub tape: bool,
    /// In semitones, on top of what the speed does.
    #[serde(default, skip_serializing_if = "is_default")]
    pub pitch: f64,
    /// Plays its part from the end to the start.
    #[serde(default, skip_serializing_if = "is_default")]
    pub reversed: bool,
    /// What its sound goes through before its volume and fades.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
}

fn one() -> f64 {
    1.0
}

fn is_one(v: &f64) -> bool {
    *v == 1.0
}

impl Clip {
    /// One with nothing set, at the start of its file.
    pub fn new(id: Id, source: Id, length: Time) -> Self {
        Self {
            id,
            source,
            start: Time::ZERO,
            length,
            offset: Time::ZERO,
            volume: 0.0,
            muted: false,
            fade_in: Time::ZERO,
            fade_out: Time::ZERO,
            speed: 1.0,
            tape: false,
            pitch: 0.0,
            reversed: false,
            effects: Vec::new(),
        }
    }

    pub fn end(&self) -> Time {
        self.start + self.length
    }

    /// How much of the file it plays.
    pub fn span(&self) -> Time {
        self.length.scale(self.speed)
    }

    /// Whether `time` is inside, not on an edge.
    pub fn is_across(&self, time: Time) -> bool {
        self.start < time && time < self.end()
    }

    /// Where in its file it is at `time` of the timeline.
    pub fn source_time(&self, time: Time) -> Time {
        let into = (time - self.start).scale(self.speed);
        if self.reversed { self.offset + self.span() - into } else { self.offset + into }
    }

    /// Whether `next` goes on where this ends, so that there is no cut to hear between them.
    pub fn continues_in(&self, next: &Clip) -> bool {
        let alike = Clip { id: self.id, start: self.start, length: self.length, offset: self.offset, fade_in: self.fade_in, fade_out: self.fade_out, ..next.clone() } == *self;
        let joined = |a: Time, b: Time| (a - b).0.abs() < TICKS / 10_000;
        self.end() == next.start
            && self.fade_out.is_zero()
            && next.fade_in.is_zero()
            && alike
            && if self.reversed { joined(next.offset + next.span(), self.offset) } else { joined(self.offset + self.span(), next.offset) }
    }

    /// Keeps the fades within the clip.
    pub(crate) fn settle_fades(&mut self) {
        self.fade_in = self.fade_in.clamp(Time::ZERO, self.length);
        self.fade_out = self.fade_out.clamp(Time::ZERO, self.length - self.fade_in);
    }

    fn is_valid(&self) -> bool {
        (Time(1)..=Time::MAX).contains(&self.length)
            && (Time::ZERO..=Time::MAX).contains(&self.start)
            && (Time::ZERO..=Time::MAX).contains(&self.offset)
            && (SPEEDS.0..=SPEEDS.1).contains(&self.speed)
            && (PITCHES.0..=PITCHES.1).contains(&self.pitch)
            && (VOLUMES.0..=VOLUMES.1).contains(&self.volume)
            && self.fade_in >= Time::ZERO
            && self.fade_out >= Time::ZERO
            && self.fade_in + self.fade_out <= self.length
            && self.effects.iter().all(Effect::is_valid)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub id: Id,
    /// Empty until it is given one.
    #[serde(default, skip_serializing_if = "is_default")]
    pub name: String,
    /// The number of its colour, below [`COLORS`].
    #[serde(default)]
    pub color: u8,
    /// In decibels.
    #[serde(default, skip_serializing_if = "is_default")]
    pub volume: f64,
    /// From -1, all on the left, to 1.
    #[serde(default, skip_serializing_if = "is_default")]
    pub pan: f64,
    #[serde(default, skip_serializing_if = "is_default")]
    pub muted: bool,
    /// While any track is, only those are heard.
    #[serde(default, skip_serializing_if = "is_default")]
    pub solo: bool,
    /// What the sound of its clips goes through before its volume and balance.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
    #[serde(default)]
    pub clips: Vec<Clip>,
}

impl Track {
    pub fn end(&self) -> Time {
        self.clips.last().map_or(Time::ZERO, Clip::end)
    }

    /// Whether its clips are sorted, apart and sound.
    pub fn is_valid(&self) -> bool {
        let mut end = Time::ZERO;
        let placed = self.clips.iter().all(|c| {
            let after = c.start >= end;
            end = c.end();
            after && c.is_valid()
        });
        placed && self.effects.iter().all(Effect::is_valid) && (VOLUMES.0..=VOLUMES.1).contains(&self.volume) && (-1.0..=1.0).contains(&self.pan)
    }
}

/// A named place on the timeline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    pub id: Id,
    pub time: Time,
    #[serde(default, skip_serializing_if = "is_default")]
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    /// Samples a second of everything mixed. Times are whole samples of it.
    pub rate: u32,
    #[serde(default)]
    pub sources: Vec<Source>,
    #[serde(default)]
    pub tracks: Vec<Track>,
    /// Sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub markers: Vec<Marker>,
    /// Of everything together, in decibels.
    #[serde(default, skip_serializing_if = "is_default")]
    pub volume: f64,
    /// What everything together goes through before that.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
    #[serde(default)]
    pub(crate) last_id: u64,
}

impl Default for Project {
    fn default() -> Self {
        Self { rate: 48_000, sources: Vec::new(), tracks: Vec::new(), markers: Vec::new(), volume: 0.0, effects: Vec::new(), last_id: 0 }
    }
}

impl Project {
    pub fn new_id(&mut self) -> Id {
        self.last_id += 1;
        Id(self.last_id)
    }

    pub fn duration(&self) -> Time {
        self.tracks.iter().map(Track::end).max().unwrap_or_default()
    }

    /// When the last of it is heard: an echo goes on after its clip.
    pub fn heard_duration(&self) -> Time {
        let tail = |effects: &[Effect]| self.time_of(crate::chain::tail(effects, self.rate));
        let tracks = self.tracks.iter().filter(|t| !t.clips.is_empty());
        let ends = tracks.map(|t| t.clips.iter().map(|c| c.end() + tail(&c.effects)).max().unwrap_or_default() + tail(&t.effects));
        ends.max().map_or(Time::ZERO, |end| end + tail(&self.effects))
    }

    /// Whether there is nothing to hear.
    pub fn is_empty(&self) -> bool {
        self.tracks.iter().all(|t| t.clips.is_empty())
    }

    /// The length of a sample.
    pub fn sample(&self) -> Time {
        Time(TICKS / i64::from(self.rate))
    }

    /// The sample nearest to `time`.
    pub fn snap(&self, time: Time) -> Time {
        let sample = self.sample().0;
        Time((time.0 + sample / 2).div_euclid(sample) * sample)
    }

    /// The number of the sample at `time`.
    pub fn sample_at(&self, time: Time) -> i64 {
        time.0.div_euclid(self.sample().0)
    }

    pub fn time_of(&self, sample: i64) -> Time {
        Time(sample * self.sample().0)
    }

    pub fn source(&self, id: Id) -> Option<&Source> {
        self.sources.iter().find(|s| s.id == id)
    }

    pub fn track(&self, id: Id) -> Option<&Track> {
        self.tracks.iter().find(|t| t.id == id)
    }

    pub fn track_mut(&mut self, id: Id) -> Option<&mut Track> {
        self.tracks.iter_mut().find(|t| t.id == id)
    }

    /// Where a clip is: its track and its place there.
    pub fn find(&self, clip: Id) -> Option<(usize, usize)> {
        self.tracks.iter().enumerate().find_map(|(t, track)| track.clips.iter().position(|c| c.id == clip).map(|c| (t, c)))
    }

    pub fn clip(&self, id: Id) -> Option<&Clip> {
        self.find(id).map(|(t, c)| &self.tracks[t].clips[c])
    }

    pub fn clip_mut(&mut self, id: Id) -> Option<&mut Clip> {
        self.find(id).map(|(t, c)| &mut self.tracks[t].clips[c])
    }

    pub fn clips(&self) -> impl Iterator<Item = &Clip> {
        self.tracks.iter().flat_map(|t| &t.clips)
    }

    /// Whether a track is heard.
    pub fn is_heard(&self, track: &Track) -> bool {
        !track.muted && (track.solo || !self.tracks.iter().any(|t| t.solo))
    }

    /// Whether nothing in it contradicts itself: no edit may break that, and a file that does isn't opened.
    pub fn is_valid(&self) -> bool {
        let ids = self.sources.iter().map(|s| s.id).chain(self.tracks.iter().flat_map(|t| t.clips.iter().map(|c| c.id).chain([t.id]))).chain(self.markers.iter().map(|m| m.id));
        let mut seen = HashSet::new();
        RATES.contains(&self.rate)
            && ids.into_iter().all(|id| seen.insert(id))
            && self.sources.iter().all(|s| (Time(1)..=Time::MAX).contains(&s.duration) && (1..=2).contains(&s.channels))
            && self.tracks.iter().all(Track::is_valid)
            && self.clips().all(|c| self.source(c.source).is_some())
            && self.markers.iter().all(|m| (Time::ZERO..=Time::MAX).contains(&m.time))
            && self.markers.is_sorted_by_key(|m| m.time)
            && self.effects.iter().all(Effect::is_valid)
            && (VOLUMES.0..=VOLUMES.1).contains(&self.volume)
    }

    /// The rate a project takes from its first file: that rate, or one that it goes into evenly.
    pub fn usual_rate(rate: u32) -> u32 {
        RATES.into_iter().find(|&r| r >= rate && r.is_multiple_of(rate.max(1))).unwrap_or(if rate > 48_000 { 96_000 } else { 48_000 })
    }
}

impl Edited for Project {
    fn is_valid(&self) -> bool {
        self.is_valid()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_takes_a_rate_its_file_goes_into() {
        for (rate, takes) in [(44_100, 44_100), (48_000, 48_000), (22_050, 44_100), (8_000, 48_000), (16_000, 48_000), (96_000, 96_000), (192_000, 96_000), (37_800, 48_000), (0, 44_100)] {
            assert_eq!(Project::usual_rate(rate), takes, "{rate}");
        }
        for rate in RATES {
            assert_eq!(TICKS % i64::from(rate), 0);
        }
    }

    #[test]
    fn decibels_are_what_they_should_be() {
        assert_eq!((gain(0.0), gain(-60.0)), (1.0, 0.0));
        assert!((gain(6.0206) - 2.0).abs() < 1e-3 && (gain(-20.0) - 0.1).abs() < 1e-6);
    }

    #[test]
    fn a_reversed_clip_goes_back_through_its_file() {
        let s = Time::from_seconds;
        let mut c = Clip { start: s(1.0), offset: s(10.0), speed: 2.0, ..Clip::new(Id(1), Id(2), s(3.0)) };
        assert_eq!((c.source_time(s(1.0)), c.source_time(s(2.0))), (s(10.0), s(12.0)));
        c.reversed = true;
        assert_eq!((c.source_time(s(1.0)), c.source_time(s(2.0))), (s(16.0), s(14.0)));
    }
}
