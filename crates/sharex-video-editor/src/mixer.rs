//! Mixes the sound of a project. Playback and the export both take it from here.

use crate::model::{Clip, Id, Project, Track, TrackKind};
use crate::time::{Time, TICKS};
use anyhow::{Context, Result};
use sharex_ffmpeg::{sys, DecodeOptions, Decoder, FilterGraph, Frame, Input, Kind, Packet, Rational, Resampler, Stream, NO_PTS};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Samples a second of everything mixed. Sound is interleaved stereo.
pub const RATE: u32 = 48_000;
const SAMPLE: i64 = TICKS / RATE as i64;

/// The number of the sample at `time`.
pub fn sample_at(time: Time) -> i64 {
    time.0.div_euclid(SAMPLE)
}

/// The timestamp in the sound's stream that is time zero of the file: where its pictures begin, as the two can begin at
/// different times (a recording whose microphone opened later).
pub(crate) fn sound_origin(input: &Input, sound: &Stream) -> i64 {
    input.best(Kind::Video).map_or(sound.start, |video| sharex_ffmpeg::rescale(video.start, video.time_base, sound.time_base))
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
        let start = sound_origin(&input, &stream);
        input.keep_only(&[stream.index]);
        let decoder = Decoder::open(&input, stream.index, DecodeOptions { threads: 1, hardware: false })?;
        let mut reader = Self {
            input,
            decoder,
            stream: stream.index,
            time_base: stream.time_base,
            start,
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
    filters: String,
    /// The clip's sample that comes next.
    next: i64,
    reader: Reader,
    /// Changes the tempo and cleans the sound, with what it has given ahead.
    graph: Option<(FilterGraph, Vec<f32>, i64)>,
}

impl Voice {
    fn new(path: &Path, offset: Time, speed: f64, filters: String, next: i64) -> Result<Self> {
        let from = sample_at(offset) + (next as f64 * speed).round() as i64;
        let graph = if filters.is_empty() { None } else { Some((FilterGraph::audio(RATE, &filters)?, Vec::new(), 0)) };
        Ok(Self { path: path.to_path_buf(), offset, speed, filters, next, reader: Reader::open(path, from.max(0))?, graph })
    }

    fn read(&mut self, out: &mut [f32]) -> Result<()> {
        self.next += (out.len() / 2) as i64;
        let Some((graph, ahead, fed)) = &mut self.graph else { return self.reader.read(out) };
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

/// Takes 20 dB off what stays under the noise floor. The filter's own tracking of the floor (`tn`) hardly works when speech comes
/// and goes.
const DENOISE: &str = "afftdn=nr=20:nf=-31";

/// The filters a clip's sound goes through: what it is cleaned with, then its tempo.
fn filters(clip: &Clip) -> String {
    let speed = clip.source().map_or(1.0, |s| s.speed);
    let mut chain = Vec::new();
    if clip.sound.denoise {
        chain.push(DENOISE.to_owned());
    }
    if clip.sound.level {
        chain.push("dynaudnorm=f=250:g=11:p=0.85:m=12:b=1".to_owned());
    }
    if speed != 1.0 {
        chain.push(tempo_filters(speed));
    }
    chain.join(",")
}

/// FFmpeg's tempo filter works best between half and double speed: further goes in equal steps.
fn tempo_filters(speed: f64) -> String {
    let steps = (speed.log2().abs().ceil() as i32).max(1);
    let step = speed.powf(1.0 / f64::from(steps));
    vec![format!("atempo={step:.6}"); steps as usize].join(",")
}

/// The samples a clip's edge takes to come in or go, so a cut in the middle of a sound doesn't click.
const DECLICK: i64 = RATE as i64 / 400;

/// How loud a clip is at its sample `n` of `length`, with its fades. Past its end, while the next clip mixes with it, one
/// that faded out stays silent.
fn envelope(clip: &Clip, n: i64, length: i64, soft_start: bool, soft_end: bool) -> f32 {
    if n >= length {
        return if clip.sound.fade_out > Time::ZERO { 0.0 } else { 1.0 };
    }
    let ramp = |n: i64, over: i64| if over > 0 && n < over { (n as f32 + 0.5) / over as f32 } else { 1.0 };
    let edge = |fade: Time, soft: bool| sample_at(fade).max(if soft { DECLICK } else { 0 });
    // A fade by the sine sounds even.
    let shape = |x: f32| (x * std::f32::consts::FRAC_PI_2).sin();
    shape(ramp(n, edge(clip.sound.fade_in, soft_start))) * shape(ramp(length - 1 - n, edge(clip.sound.fade_out, soft_end)))
}

/// How loud a clip is while the one before or after it mixes with it: together they stay as loud.
fn crossfade(n: i64, length: i64, entry: i64, tail: i64) -> f32 {
    let part = |n: i64, over: i64| ((n as f32 + 0.5) / over as f32).min(1.0) * std::f32::consts::FRAC_PI_2;
    let coming = if n < entry { part(n, entry).sin() } else { 1.0 };
    let going = if n >= length && tail > 0 { part(n - length, tail).cos() } else { 1.0 };
    coming * going
}

/// Whether `b` goes on in the same file where `a` stops, so there is no cut to hear.
fn continues(a: &Clip, b: &Clip) -> bool {
    match (a.source(), b.source()) {
        (Some(x), Some(y)) => b.entry.is_none() && a.end() == b.start && x.media == y.media && x.speed == y.speed && (a.source_time(a.end()) - y.offset).0.abs() < TICKS / 1000,
        _ => false,
    }
}

/// Whether nothing at all changes from `a` to `b`: they go on, and sound the same.
fn seamless(a: &Clip, b: &Clip) -> bool {
    continues(a, b) && a.sound.muted == b.sound.muted && a.sound.volume == b.sound.volume && filters(a) == filters(b)
}

/// The sound of a mouse button, in one channel: it goes down, and more quietly up again.
fn click_sound() -> &'static [f32] {
    static SOUND: OnceLock<Vec<f32>> = OnceLock::new();
    SOUND.get_or_init(|| {
        /// Seconds the button stays down, and the sound lasts.
        const HELD: f32 = 0.075;
        const LENGTH: f32 = 0.11;
        let mut seed = 1u32;
        // A knock of a few milliseconds: the switch snaps, and the shell rings with it.
        let mut knock = |t: f32, pitch: f32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            if t < 0.0 {
                return 0.0;
            }
            let hiss = (seed >> 8) as f32 / (1 << 23) as f32 - 1.0;
            let ring = |hz: f32, fades: f32| (t * hz * pitch * std::f32::consts::TAU).sin() * (-t / fades).exp();
            (t / 0.0003).min(1.0) * (hiss * 0.5 * (-t / 0.0012).exp() + ring(2100.0, 0.004) * 0.6 + ring(3900.0, 0.0025) * 0.4 + ring(520.0, 0.006) * 0.3)
        };
        let mut sound: Vec<f32> = (0..(LENGTH * RATE as f32) as usize)
            .map(|i| i as f32 / RATE as f32)
            .map(|t| knock(t, 1.0) + knock(t - HELD, 1.2) * 0.4)
            .collect();
        let peak = sound.iter().fold(0f32, |m, s| m.max(s.abs()));
        sound.iter_mut().for_each(|s| *s *= 0.9 / peak);
        sound
    })
}

/// Adds the clicks of a recording to `out`, which starts at sample `start`. At any speed they sound the same.
fn add_clicks(project: &Project, clip: &Clip, start: i64, out: &mut [f32]) {
    let look = &clip.pointer;
    let Some(track) = project.media_of(clip).and_then(|m| m.pointer.as_ref()).filter(|_| look.click_sound && look.click_volume > 0.0) else { return };
    let sound = click_sound();
    let (volume, speed) = (look.click_volume.min(1.0) as f32, clip.source().map_or(1.0, |s| s.speed));
    let end = start + (out.len() / 2) as i64;
    let begins = clip.source_time(clip.start);
    for (at, _) in track.clicks_between(begins, clip.source_time(clip.end())) {
        let first = sample_at(clip.start + Time(((at - begins).0 as f64 / speed) as i64));
        // The part of it that is in `out`: a click goes on from one mix to the next.
        for n in first.max(start)..(first + sound.len() as i64).min(end) {
            let sample = sound[(n - first) as usize] * volume;
            let i = (n - start) as usize * 2;
            out[i] += sample;
            out[i + 1] += sample;
        }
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
                // The sound taken off a recording is a clip too, whose clicks are heard here already.
                if track.kind == TrackKind::Visual {
                    add_clicks(project, clip, start, out);
                }
                // While the next clip comes in, this one goes on under it.
                let tail = if track.after(i).is_some() { sample_at(crate::scene::transition_lengths(track, i + 1).0) } else { 0 };
                let (from, end_at) = (sample_at(clip.start), sample_at(clip.end()));
                let to = end_at + tail;
                if to <= start || from >= end || clip.sound.muted || clip.sound.volume <= 0.0 {
                    continue;
                }
                let Some(media) = project.media_of(clip).filter(|m| m.has_audio && !self.broken.contains_key(&m.path)) else { continue };
                heard.push(clip.id);
                let (first, last) = (from.max(start), to.min(end));
                let part = &mut out[(first - start) as usize * 2..(last - start) as usize * 2];
                if let Err(e) = self.add(track, i, &media.path, first - from, (end_at - from, tail), part) {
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

    /// Adds clip `index` of `track`, from its sample `at` on, to `out`. It has `length` samples and `tail` more to go in.
    fn add(&mut self, track: &Track, index: usize, path: &Path, at: i64, (length, tail): (i64, i64), out: &mut [f32]) -> Result<()> {
        let clip = &track.clips[index];
        let (offset, speed) = clip.source().map_or((Time::ZERO, 1.0), |s| (s.offset, s.speed));
        // The clip that this one goes on from hands over its voice: a split leaves nothing to hear.
        let before = index.checked_sub(1).map(|i| &track.clips[i]).filter(|b| continues(b, clip));
        let filters = filters(clip);
        let good = |v: &Voice| v.path == path && v.offset == offset && v.filters == filters && v.next == at;
        if !self.voices.get(&clip.id).is_some_and(good) {
            let handed = before.filter(|_| at == 0).and_then(|b| self.voices.remove(&b.id)).filter(|v| v.path == path && v.speed == speed && v.filters == filters);
            let voice = match handed {
                Some(voice) => Voice { offset, next: 0, ..voice },
                None => Voice::new(path, offset, speed, filters, at)?,
            };
            self.voices.insert(clip.id, voice);
        }
        let voice = self.voices.get_mut(&clip.id).context("no voice")?;
        self.scratch.resize(out.len(), 0.0);
        voice.read(&mut self.scratch)?;
        let soft_start = !before.is_some_and(|b| seamless(b, clip));
        let soft_end = tail == 0 && !track.clips.get(index + 1).is_some_and(|n| seamless(clip, n));
        // The transition it comes in by.
        let entry = if track.before(index).is_some() { sample_at(crate::scene::transition_lengths(track, index).0) } else { 0 };
        let volume = clip.sound.volume.min(crate::model::MAX_VOLUME) as f32;
        for (i, (out, sample)) in out.as_chunks_mut::<2>().0.iter_mut().zip(self.scratch.as_chunks::<2>().0).enumerate() {
            let n = at + i as i64;
            let gain = volume * envelope(clip, n, length, soft_start, soft_end) * crossfade(n, length, entry, tail);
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
    fn clicks_are_heard_where_they_were_made() {
        use crate::edit::Edge;
        use crate::model::{Media, MediaKind};
        use crate::pointer::PointerTrack;
        let s = Time::from_seconds;
        let mut p = Project::default();
        let track = PointerTrack { clicks: vec![(500, 0.5, 0.5), (3000, 0.5, 0.5), (3900, 0.5, 0.5)], ..Default::default() };
        // A recording without sound.
        let media = Media { id: Id(0), path: "a.mp4".into(), kind: MediaKind::Video, width: 16, height: 9, duration: s(4.0), rate: None, has_audio: false, pointer: Some(track.into()) };
        let media = p.add_media(media);
        let clip = p.new_clip(media).unwrap();
        let id = clip.id;
        p.insert(p.main_track().unwrap(), clip, Time::ZERO).unwrap();
        let mix = |p: &Project, block: usize| {
            let (mut m, mut all) = (Mixer::default(), vec![0f32; RATE as usize * 4 * 2]);
            for (n, part) in all.chunks_mut(block * 2).enumerate() {
                m.mix(p, (n * block) as i64, part);
            }
            all
        };
        // When sound begins after at least a fifth of a second of silence.
        let starts = |sound: &[f32]| {
            let (mut found, mut last) = (Vec::new(), i64::MIN / 2);
            for (i, _) in sound.as_chunks::<2>().0.iter().enumerate().filter(|(_, s)| s[0].abs() > 0.01) {
                if i as i64 - last > i64::from(RATE) / 5 {
                    found.push((i as f64 / f64::from(RATE) * 100.0).round() / 100.0);
                }
                last = i as i64;
            }
            found
        };
        assert!(starts(&mix(&p, 1024)).is_empty(), "only when it is asked for");
        p.clip_mut(id).unwrap().pointer.click_sound = true;
        let whole = mix(&p, RATE as usize * 4);
        assert_eq!(starts(&whole), [0.5, 3.0, 3.9]);
        assert_eq!(mix(&p, 1000), whole, "the same in small parts");
        let peak = |s: &[f32]| s.iter().fold(0f32, |m, x| m.max(x.abs()));
        assert!((peak(&whole) - 0.45).abs() < 0.01, "{}", peak(&whole));
        // Muting the recording leaves them, and what is cut away is not heard.
        let clip = p.clip_mut(id).unwrap();
        (clip.sound.muted, clip.pointer.click_volume) = (true, 0.25);
        p.trim(id, Edge::End, s(3.5));
        let quiet = mix(&p, 1024);
        assert_eq!(starts(&quiet), [0.5, 3.0]);
        assert!((peak(&quiet) - 0.225).abs() < 0.01);
        // A split doubles none.
        p.split(s(3.0), &[]);
        assert_eq!(mix(&p, 1024), quiet);
        p.set_speed(id, 2.0);
        assert_eq!(starts(&mix(&p, 1024))[0], 0.25);
        let main = p.main_track().unwrap();
        p.tracks.iter_mut().find(|t| t.id == main).unwrap().muted = true;
        assert!(starts(&mix(&p, 1024)).is_empty());
    }

    #[test]
    fn what_faded_out_stays_silent_under_the_next_clip() {
        let mut clip = Clip::new(Id(1), Time::from_seconds(1.0), crate::model::Content::Text(Default::default()));
        let length = i64::from(RATE);
        assert_eq!(envelope(&clip, length + 10, length, true, false), 1.0, "it goes on until the next one is in");
        clip.sound.fade_out = Time::from_seconds(0.5);
        assert!(envelope(&clip, length - 1, length, true, false) < 0.001);
        assert_eq!(envelope(&clip, length + 10, length, true, false), 0.0);
    }

    #[test]
    fn tempo_steps_stay_within_double() {
        assert_eq!(tempo_filters(1.5), "atempo=1.500000");
        assert_eq!(tempo_filters(4.0), "atempo=2.000000,atempo=2.000000");
        assert_eq!(tempo_filters(0.25), "atempo=0.500000,atempo=0.500000");
        assert_eq!(tempo_filters(0.1).matches("atempo").count(), 4);
    }

    #[test]
    fn denoising_keeps_what_comes_and_goes() {
        if sharex_ffmpeg::init().is_err() {
            return;
        }
        // Four seconds of hiss, with a tone in the second half of every second.
        let mut seed = 1u32;
        let samples: Vec<f32> = (0..RATE as usize * 4)
            .flat_map(|i| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let hiss = ((seed >> 8) as f32 / (1 << 23) as f32 - 1.0) * 0.02;
                let on = i % RATE as usize >= RATE as usize / 2;
                [hiss + if on { (i as f32 * 0.06).sin() * 0.4 } else { 0.0 }; 2]
            })
            .collect();
        let mut graph = FilterGraph::audio(RATE, DENOISE).unwrap();
        let mut out = Vec::new();
        let mut take = |graph: &mut FilterGraph| {
            while let Some(f) = graph.pull().unwrap() {
                out.extend_from_slice(f.stereo().unwrap());
            }
        };
        for (n, block) in samples.chunks(4096).enumerate() {
            let mut frame = Frame::audio(sys::AV_SAMPLE_FMT_FLT, RATE, block.len() / 2).unwrap();
            frame.stereo_mut().unwrap().copy_from_slice(block);
            frame.set_pts(n as i64 * 2048);
            graph.push(Some(&frame)).unwrap();
            take(&mut graph);
        }
        graph.push(None).unwrap();
        take(&mut graph);
        let loudness = |s: &[f32], from: f32, to: f32| {
            let part = &s[(from * RATE as f32) as usize * 2..(to * RATE as f32) as usize * 2];
            (part.iter().map(|x| x * x).sum::<f32>() / part.len() as f32).sqrt()
        };
        assert!(out.len().abs_diff(samples.len()) < 8192);
        let (hiss, tone) = (loudness(&out, 3.1, 3.4) / loudness(&samples, 3.1, 3.4), loudness(&out, 3.6, 3.9) / loudness(&samples, 3.6, 3.9));
        assert!(hiss < 0.4 && (0.85..1.15).contains(&tone), "the hiss is {hiss} and the tone {tone} of what they were");
    }
}
