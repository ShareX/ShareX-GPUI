//! Mixes the sound of a project. Playback and the export both take it from here.

use crate::model::{Clip, Id, Project, Track};
use crate::time::{Time, TICKS};
use anyhow::{Context, Result};
use sharex_ffmpeg::{sys, DecodeOptions, Decoder, FilterGraph, Frame, Input, Kind, Packet, Rational, Resampler, NO_PTS};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Samples a second of everything mixed. Sound is interleaved stereo.
pub const RATE: u32 = 48_000;
const SAMPLE: i64 = TICKS / RATE as i64;

/// The number of the sample at `time`.
pub fn sample_at(time: Time) -> i64 {
    time.0.div_euclid(SAMPLE)
}

/// A media file open for its sound, giving it from one place on.
struct Reader {
    input: Input,
    decoder: Decoder,
    stream: usize,
    time_base: Rational,
    start: i64,
    packet: Packet,
    resampler: Resampler,
    /// Decoded sound from sample `at` of the file on.
    buffer: Vec<f32>,
    at: i64,
    ended: bool,
}

impl Reader {
    /// Opens the file at sample `from`.
    fn open(path: &Path, from: i64) -> Result<Self> {
        let mut input = Input::open(path)?;
        let stream = input.best(Kind::Audio).context("the file has no sound")?.clone();
        input.keep_only(&[stream.index]);
        let decoder = Decoder::open(&input, stream.index, DecodeOptions { threads: 1, hardware: false })?;
        let mut reader = Self {
            input,
            decoder,
            stream: stream.index,
            time_base: stream.time_base,
            start: stream.start,
            packet: Packet::new()?,
            resampler: Resampler::new(RATE),
            buffer: Vec::new(),
            at: from,
            ended: false,
        };
        if from > 0 {
            // From a little before: many codecs need a packet or two to get going.
            let target = Time((from - i64::from(RATE) / 10).max(0) * SAMPLE);
            reader.input.seek(reader.stream, reader.start + target.to_base(reader.time_base))?;
        }
        reader.at = i64::MIN;
        reader.skip_to(from)?;
        Ok(reader)
    }

    /// Throws away what comes before sample `from`; when the sound starts later, puts silence before it.
    fn skip_to(&mut self, from: i64) -> Result<()> {
        while !self.ended && (self.at == i64::MIN || self.at + (self.buffer.len() / 2) as i64 <= from) {
            self.fill()?;
        }
        if self.at == i64::MIN {
            self.at = from;
        }
        if self.at < from {
            let gone = ((from - self.at) as usize * 2).min(self.buffer.len());
            self.buffer.drain(..gone);
        } else if self.at > from {
            let gap = (self.at - from) as usize * 2;
            self.buffer.splice(..0, std::iter::repeat_n(0.0, gap));
        }
        self.at = from;
        Ok(())
    }

    /// Decodes one packet more.
    fn fill(&mut self) -> Result<()> {
        let more = self.input.read(&mut self.packet)?;
        if more && self.packet.stream() != self.stream {
            return Ok(());
        }
        // A damaged packet costs its sound, not the rest.
        if let Err(e) = self.decoder.send(more.then_some(&self.packet)) {
            log::debug!("decoding sound: {e}");
        }
        while let Some(frame) = self.decoder.receive()? {
            let time = frame.timestamp();
            if time != NO_PTS {
                let starts = sample_at(Time::from_base(time - self.start, self.time_base));
                if self.at == i64::MIN {
                    self.at = starts;
                }
                // The file has a hole: silence there. Small differences are rounding.
                let missing = starts - (self.at + (self.buffer.len() / 2) as i64);
                if missing > i64::from(RATE) / 20 {
                    self.buffer.resize(self.buffer.len() + missing.min(i64::from(RATE) * 600) as usize * 2, 0.0);
                }
            } else if self.at == i64::MIN {
                self.at = 0;
            }
            self.resampler.push(&frame, &mut self.buffer)?;
        }
        if !more {
            self.resampler.finish(&mut self.buffer)?;
            self.ended = true;
        }
        Ok(())
    }

    /// The next samples; silence after the end.
    fn read(&mut self, out: &mut [f32]) -> Result<()> {
        while !self.ended && self.buffer.len() < out.len() {
            self.fill()?;
        }
        let have = self.buffer.len().min(out.len());
        out[..have].copy_from_slice(&self.buffer[..have]);
        out[have..].fill(0.0);
        self.buffer.drain(..have);
        self.at += (out.len() / 2) as i64;
        Ok(())
    }
}

/// One clip being heard.
struct Voice {
    /// What it was made for: another path, place or speed needs another voice.
    path: PathBuf,
    offset: Time,
    speed: f64,
    /// The clip's sample that comes next.
    next: i64,
    reader: Reader,
    /// Changes the tempo and keeps the pitch, with what it has given ahead.
    tempo: Option<(FilterGraph, Vec<f32>, i64)>,
}

impl Voice {
    fn new(path: &Path, offset: Time, speed: f64, next: i64) -> Result<Self> {
        let from = sample_at(offset) + (next as f64 * speed).round() as i64;
        let tempo = if speed == 1.0 { None } else { Some((FilterGraph::audio(RATE, &tempo_filters(speed))?, Vec::new(), 0)) };
        Ok(Self { path: path.to_path_buf(), offset, speed, next, reader: Reader::open(path, from.max(0))?, tempo })
    }

    fn read(&mut self, out: &mut [f32]) -> Result<()> {
        self.next += (out.len() / 2) as i64;
        let Some((graph, ahead, fed)) = &mut self.tempo else { return self.reader.read(out) };
        while ahead.len() < out.len() {
            let mut frame = Frame::audio(sys::AV_SAMPLE_FMT_FLT, RATE, 2048)?;
            self.reader.read(frame.stereo_mut().context("no room for sound")?)?;
            frame.set_pts(*fed);
            *fed += 2048;
            graph.push(Some(&frame))?;
            while let Some(made) = graph.pull()? {
                ahead.extend_from_slice(made.stereo().context("the filter gave another format")?);
            }
        }
        out.copy_from_slice(&ahead[..out.len()]);
        ahead.drain(..out.len());
        Ok(())
    }
}

/// FFmpeg's tempo filter works best between half and double speed: further goes in equal steps.
fn tempo_filters(speed: f64) -> String {
    let steps = (speed.log2().abs().ceil() as i32).max(1);
    let step = speed.powf(1.0 / f64::from(steps));
    vec![format!("atempo={step:.6}"); steps as usize].join(",")
}

/// The samples a clip's edge takes to come in or go, so a cut in the middle of a sound doesn't click.
const DECLICK: i64 = RATE as i64 / 400;

/// How loud a clip is at its sample `n` of `length`, with its fades.
fn envelope(clip: &Clip, n: i64, length: i64, soft_start: bool, soft_end: bool) -> f32 {
    let ramp = |n: i64, over: i64| if over > 0 && n < over { (n as f32 + 0.5) / over as f32 } else { 1.0 };
    let edge = |fade: Time, soft: bool| sample_at(fade).max(if soft { DECLICK } else { 0 });
    // A fade by the sine sounds even.
    let shape = |x: f32| (x * std::f32::consts::FRAC_PI_2).sin();
    shape(ramp(n, edge(clip.sound.fade_in, soft_start))) * shape(ramp(length - 1 - n, edge(clip.sound.fade_out, soft_end)))
}

/// Whether `b` goes on in the same file where `a` stops, so there is no cut to hear.
fn continues(a: &Clip, b: &Clip) -> bool {
    match (a.source(), b.source()) {
        (Some(x), Some(y)) => a.end() == b.start && x.media == y.media && x.speed == y.speed && (a.source_time(a.end()) - y.offset).0.abs() < TICKS / 1000,
        _ => false,
    }
}

/// Mixes from any place on; one place after another is quickest.
#[derive(Default)]
pub struct Mixer {
    voices: HashMap<Id, Voice>,
    /// Files whose sound could not be read, so each is tried once.
    broken: HashMap<PathBuf, String>,
    scratch: Vec<f32>,
}

impl Mixer {
    /// Fills `out` with the sound of `project` from sample `start` on.
    pub fn mix(&mut self, project: &Project, start: i64, out: &mut [f32]) {
        out.fill(0.0);
        let end = start + (out.len() / 2) as i64;
        let mut heard = Vec::new();
        for track in project.tracks.iter().filter(|t| !t.muted) {
            for (i, clip) in track.clips.iter().enumerate() {
                let (from, to) = (sample_at(clip.start), sample_at(clip.end()));
                if to <= start || from >= end || clip.sound.muted || clip.sound.volume <= 0.0 {
                    continue;
                }
                let Some(media) = project.media_of(clip).filter(|m| m.has_audio && !self.broken.contains_key(&m.path)) else { continue };
                heard.push(clip.id);
                let (first, last) = (from.max(start), to.min(end));
                let part = &mut out[(first - start) as usize * 2..(last - start) as usize * 2];
                if let Err(e) = self.add(track, i, &media.path, first - from, to - from, part) {
                    log::warn!("the sound of {} can't be read: {e:#}", media.path.display());
                    self.voices.remove(&clip.id);
                    self.broken.insert(media.path.clone(), format!("{e:#}"));
                }
            }
        }
        // A voice that isn't heard any more closes its file.
        self.voices.retain(|id, _| heard.contains(id));
        for sample in out {
            *sample = limit(*sample);
        }
    }

    /// Adds clip `index` of `track`, from its sample `at` of `length` on, to `out`.
    fn add(&mut self, track: &Track, index: usize, path: &Path, at: i64, length: i64, out: &mut [f32]) -> Result<()> {
        let clip = &track.clips[index];
        let (offset, speed) = clip.source().map_or((Time::ZERO, 1.0), |s| (s.offset, s.speed));
        // The clip that this one goes on from hands over its voice: a split leaves nothing to hear.
        let before = index.checked_sub(1).map(|i| &track.clips[i]).filter(|b| continues(b, clip));
        let good = |v: &Voice| v.path == path && v.offset == offset && v.speed == speed && v.next == at;
        if !self.voices.get(&clip.id).is_some_and(good) {
            let handed = before.filter(|_| at == 0).and_then(|b| self.voices.remove(&b.id)).filter(|v| v.path == path && v.speed == speed);
            let voice = match handed {
                Some(voice) => Voice { offset, next: 0, ..voice },
                None => Voice::new(path, offset, speed, at)?,
            };
            self.voices.insert(clip.id, voice);
        }
        let voice = self.voices.get_mut(&clip.id).context("no voice")?;
        self.scratch.resize(out.len(), 0.0);
        voice.read(&mut self.scratch)?;
        let soft_end = !track.clips.get(index + 1).is_some_and(|n| continues(clip, n));
        let volume = clip.sound.volume.min(crate::model::MAX_VOLUME) as f32;
        for (i, (out, sample)) in out.as_chunks_mut::<2>().0.iter_mut().zip(self.scratch.as_chunks::<2>().0).enumerate() {
            let gain = volume * envelope(clip, at + i as i64, length, before.is_none(), soft_end);
            out[0] += sample[0] * gain;
            out[1] += sample[1] * gain;
        }
        Ok(())
    }

    /// Files whose sound could not be read, with the reasons.
    pub fn broken(&self) -> &HashMap<PathBuf, String> {
        &self.broken
    }
}

/// Keeps loud mixes from going over: straight up to 0.8, then bending towards 1.
fn limit(x: f32) -> f32 {
    const KNEE: f32 = 0.8;
    let over = x.abs() - KNEE;
    if over <= 0.0 { x } else { (KNEE + (1.0 - KNEE) * (over / (1.0 - KNEE)).tanh()).copysign(x) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loud_mixes_bend_and_quiet_ones_stay() {
        assert_eq!(limit(0.5), 0.5);
        assert_eq!(limit(-0.8), -0.8);
        assert!(limit(3.0) <= 1.0 && limit(-3.0) >= -1.0 && limit(1.0) > 0.9);
    }

    #[test]
    fn tempo_steps_stay_within_double() {
        assert_eq!(tempo_filters(1.5), "atempo=1.500000");
        assert_eq!(tempo_filters(4.0), "atempo=2.000000,atempo=2.000000");
        assert_eq!(tempo_filters(0.25), "atempo=0.500000,atempo=0.500000");
        assert_eq!(tempo_filters(0.1).matches("atempo").count(), 4);
    }
}
