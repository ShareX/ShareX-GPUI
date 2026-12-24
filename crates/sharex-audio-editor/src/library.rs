//! The decoded sound of the project's files. It is decoded once, at the project's rate, into a file that goes when it is
//! closed: every place in it is then a read away, however the file it came from is packed. The levels its waveform is
//! drawn from are made along with it.

use crate::model::Source;
use anyhow::{Context, Result};
use sharex_media::sound::SoundReader;
use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock, Weak};
use std::time::Duration;

/// Samples that the finest level of a waveform sums up.
const BIN: usize = 256;
/// How many bins of a level the next one sums up.
const NEXT: usize = 8;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a stretch of one channel looks like: its lowest and highest sample, and how loud it is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Peak {
    pub min: f32,
    pub max: f32,
    pub rms: f32,
}

/// Lowest, highest, and the mean of the squares, of a number of samples.
#[derive(Clone, Copy, Debug)]
struct Bin {
    min: f32,
    max: f32,
    square: f32,
}

impl Bin {
    const NONE: Bin = Bin { min: f32::MAX, max: f32::MIN, square: 0.0 };

    fn sample(s: f32) -> Self {
        Bin { min: s, max: s, square: s * s }
    }

    /// Of all of `bins`, which are of as many samples each.
    fn of(bins: impl Iterator<Item = Bin>) -> Self {
        let (mut all, mut count) = (Bin::NONE, 0);
        for b in bins {
            all = Bin { min: all.min.min(b.min), max: all.max.max(b.max), square: all.square + b.square };
            count += 1;
        }
        all.square /= count.max(1) as f32;
        all
    }
}

/// Levels of bins, interleaved by channel, each summing up [`NEXT`] of the one before.
#[derive(Default)]
struct Peaks {
    levels: Vec<Vec<Bin>>,
    /// Samples that don't fill a bin yet.
    waiting: Vec<f32>,
    /// Whether both channels have always been the same.
    differs: bool,
}

impl Peaks {
    fn push(&mut self, samples: &[f32], channels: usize) {
        if channels == 2 && !self.differs {
            self.differs = samples.as_chunks::<2>().0.iter().any(|s| s[0] != s[1]);
        }
        self.waiting.extend_from_slice(samples);
        let bin = BIN * channels;
        let whole = self.waiting.len() / bin * bin;
        if self.levels.is_empty() {
            self.levels.push(Vec::new());
        }
        for part in self.waiting[..whole].chunks_exact(bin) {
            for c in 0..channels {
                self.levels[0].push(Bin::of(part.iter().skip(c).step_by(channels).map(|&s| Bin::sample(s))));
            }
        }
        self.waiting.drain(..whole);
        let mut level = 0;
        while self.levels[level].len() >= NEXT * channels {
            if self.levels.len() == level + 1 {
                self.levels.push(Vec::new());
            }
            let (below, above) = self.levels.split_at_mut(level + 1);
            let (below, above) = (&below[level], &mut above[0]);
            for n in above.len() / channels..below.len() / channels / NEXT {
                let part = &below[n * NEXT * channels..(n + 1) * NEXT * channels];
                for c in 0..channels {
                    above.push(Bin::of(part.iter().skip(c).step_by(channels).copied()));
                }
            }
            level += 1;
        }
    }
}

#[derive(Default)]
struct State {
    done: bool,
    error: Option<String>,
}

/// The sound of a file at one rate, there as far as it is decoded.
pub struct Sound {
    channels: usize,
    file: Option<File>,
    frames: AtomicI64,
    peaks: RwLock<Peaks>,
    state: Mutex<State>,
    changed: Condvar,
}

impl Sound {
    /// One with nothing in it yet.
    pub fn new(channels: u8) -> Self {
        let file = tempfile::tempfile().inspect_err(|e| log::error!("no place for decoded sound: {e}"));
        let error = file.as_ref().err().map(ToString::to_string);
        Self {
            channels: channels.into(),
            file: file.ok(),
            frames: AtomicI64::new(0),
            peaks: RwLock::default(),
            state: Mutex::new(State { done: error.is_some(), error }),
            changed: Condvar::new(),
        }
    }

    /// Adds samples, interleaved by its channels. Only one thread may.
    pub fn push(&self, samples: &[f32]) -> Result<()> {
        let file = self.file.as_ref().context("there is no place for the sound")?;
        let frames = self.frames.load(Ordering::Relaxed);
        write_at(file, bytemuck::cast_slice(samples), frames as u64 * self.channels as u64 * 4).context("the sound can't be kept")?;
        self.peaks.write().unwrap_or_else(PoisonError::into_inner).push(samples, self.channels);
        self.frames.store(frames + (samples.len() / self.channels) as i64, Ordering::Release);
        Ok(())
    }

    /// Nothing more comes.
    pub fn finish(&self, result: Result<()>) {
        let mut state = lock(&self.state);
        state.done = true;
        state.error = state.error.take().or(result.err().map(|e| format!("{e:#}")));
        drop(state);
        self.changed.notify_all();
    }

    /// How many samples of each channel there are.
    pub fn frames(&self) -> i64 {
        self.frames.load(Ordering::Acquire)
    }

    pub fn is_done(&self) -> bool {
        lock(&self.state).done
    }

    /// Why it can't be read, or not to its end.
    pub fn error(&self) -> Option<String> {
        lock(&self.state).error.clone()
    }

    /// Waits until all of it is there. Gives why it can't be read, if so.
    pub fn wait(&self) -> Result<(), String> {
        self.wait_while(&|| true).unwrap_or(Ok(()))
    }

    /// [`Self::wait`], but only for as long as it is `wanted`: `None` when it isn't any more.
    pub fn wait_while(&self, wanted: &dyn Fn() -> bool) -> Option<Result<(), String>> {
        let mut state = lock(&self.state);
        while !state.done {
            // Whoever stops wanting it doesn't wake this.
            state = self.changed.wait_timeout(state, Duration::from_millis(50)).unwrap_or_else(PoisonError::into_inner).0;
            if !state.done && !wanted() {
                return None;
            }
        }
        Some(state.error.clone().map_or(Ok(()), Err))
    }

    /// Fills `out`, interleaved stereo, from sample `from` on, with silence where there is nothing or it can't be read.
    pub fn read(&self, from: i64, out: &mut [f32]) -> io::Result<()> {
        out.fill(0.0);
        let Some(file) = &self.file else { return Ok(()) };
        let wanted = (out.len() / 2) as i64;
        let (first, last) = (from.max(0), (from + wanted).min(self.frames()));
        if first >= last {
            return Ok(());
        }
        let place = (first - from) as usize * 2..(last - from) as usize * 2;
        let part = &mut out[place];
        let at = first as u64 * self.channels as u64 * 4;
        let read = if self.channels == 2 {
            read_at(file, bytemuck::cast_slice_mut(part), at)
        } else {
            // Into the first half, then spread out from the end.
            let count = part.len() / 2;
            let read = read_at(file, bytemuck::cast_slice_mut(&mut part[..count]), at);
            for i in (0..count).rev() {
                (part[i * 2], part[i * 2 + 1]) = (part[i], part[i]);
            }
            read
        };
        read.inspect_err(|_| part.fill(0.0))
    }

    /// The pauses in a part of it, in samples: at least `least` long, and much quieter than the loudest of the part. A
    /// little of each is left at both ends, so words don't run into each other.
    pub fn pauses(&self, from: i64, to: i64, rate: u32) -> Vec<(i64, i64)> {
        /// How much quieter a pause is, as a factor of the loudness: 34 dB.
        const QUIET: f32 = 0.02;
        let step = f64::from(rate) / 100.0;
        let count = ((to - from) as f64 / step) as usize;
        let mut loud = vec![0f32; count];
        for channel in 0..self.shown_channels() {
            for (all, p) in loud.iter_mut().zip(self.peaks(channel, from as f64, step, count)) {
                *all = all.max(p.unwrap_or_default().rms);
            }
        }
        let limit = loud.iter().fold(0f32, |m, l| m.max(*l)) * QUIET;
        if limit <= 0.0 {
            // Nothing to be a pause between.
            return Vec::new();
        }
        let (least, left) = (60, 15);
        let mut pauses = Vec::new();
        let mut begun = None;
        for n in 0..=count {
            let quiet = loud.get(n).is_some_and(|l| *l <= limit);
            match (quiet, begun) {
                (true, None) => begun = Some(n),
                (false, Some(start)) => {
                    begun = None;
                    if n - start >= least {
                        // At the very start and end nothing has to be left.
                        let (a, b) = (if start == 0 { 0 } else { start + left }, if n == count { n } else { n - left });
                        pauses.push((from + (a as f64 * step) as i64, if n == count { to } else { from + (b as f64 * step) as i64 }));
                    }
                }
                _ => {}
            }
        }
        pauses
    }

    /// How many channels are worth drawing: one when both are the same.
    pub fn shown_channels(&self) -> usize {
        if self.channels == 2 && self.peaks.read().unwrap_or_else(PoisonError::into_inner).differs { 2 } else { 1 }
    }

    /// What each of `count` stretches of `step` samples from `from` on looks like. `None` where there is nothing. Meant
    /// for stretches of [`Self::FINEST`] samples or more; draw the samples themselves below that.
    pub fn peaks(&self, channel: usize, from: f64, step: f64, count: usize) -> Vec<Option<Peak>> {
        let peaks = self.peaks.read().unwrap_or_else(PoisonError::into_inner);
        let channel = channel.min(self.channels - 1);
        // The coarsest level that still has two bins for a stretch.
        let mut level = 0;
        let mut bin = BIN as f64;
        while level + 1 < peaks.levels.len() && bin * NEXT as f64 * 2.0 <= step {
            level += 1;
            bin *= NEXT as f64;
        }
        let Some(bins) = peaks.levels.get(level) else { return vec![None; count] };
        let have = bins.len() / self.channels;
        (0..count)
            .map(|i| {
                let start = from + i as f64 * step;
                if start + step <= 0.0 {
                    return None;
                }
                let first = (start / bin).floor().max(0.0) as usize;
                let last = (((start + step) / bin).ceil() as usize).max(first + 1).min(have);
                if first >= last {
                    return None;
                }
                let all = Bin::of((first..last).map(|n| bins[n * self.channels + channel]));
                Some(Peak { min: all.min, max: all.max, rms: all.square.sqrt() })
            })
            .collect()
    }

    /// The shortest stretches that [`Self::peaks`] are exact enough for.
    pub const FINEST: f64 = BIN as f64;
}

#[cfg(windows)]
fn read_some(file: &File, to: &mut [u8], at: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, to, at)
}
#[cfg(unix)]
fn read_some(file: &File, to: &mut [u8], at: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, to, at)
}

fn read_at(file: &File, mut to: &mut [u8], mut at: u64) -> io::Result<()> {
    while !to.is_empty() {
        let n = read_some(file, to, at)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        to = &mut to[n..];
        at += n as u64;
    }
    Ok(())
}

fn write_at(file: &File, mut from: &[u8], mut at: u64) -> io::Result<()> {
    while !from.is_empty() {
        #[cfg(windows)]
        let n = std::os::windows::fs::FileExt::seek_write(file, from, at)?;
        #[cfg(unix)]
        let n = std::os::unix::fs::FileExt::write_at(file, from, at)?;
        if n == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        from = &from[n..];
        at += n as u64;
    }
    Ok(())
}

type Key = (PathBuf, u32);

/// The sound of every file asked for.
pub struct Library {
    sounds: Mutex<HashMap<Key, Arc<Sound>>>,
    work: Sender<(Key, u8, Weak<Sound>)>,
}

impl Library {
    /// `notify` runs on the decoding threads as sound comes in.
    pub fn new(notify: impl Fn() + Send + Sync + 'static) -> Self {
        let (work, waiting) = channel::<(Key, u8, Weak<Sound>)>();
        let (waiting, notify) = (Arc::new(Mutex::new(waiting)), Arc::new(notify));
        // Two at a time: more would only wait for the disk.
        for _ in 0..2 {
            let (waiting, notify) = (waiting.clone(), notify.clone());
            let started = std::thread::Builder::new().name("audio-editor-decode".into()).stack_size(8 << 20).spawn(move || {
                loop {
                    let next = lock(&waiting).recv();
                    let Ok(((path, rate), channels, sound)) = next else { return };
                    let result = decode(&path, rate, channels, &sound, &*notify);
                    if let Some(sound) = sound.upgrade() {
                        if let Err(e) = &result {
                            log::warn!("{} can't be read: {e:#}", path.display());
                        }
                        sound.finish(result);
                    }
                    notify();
                }
            });
            if let Err(e) = started {
                log::error!("a decoding thread could not start: {e}");
            }
        }
        Self { sounds: Mutex::default(), work }
    }

    /// The sound of a file. The first time it is asked for, its decoding begins.
    pub fn get(&self, source: &Source, rate: u32) -> Arc<Sound> {
        let key = (source.path.clone(), rate);
        let mut sounds = lock(&self.sounds);
        if let Some(sound) = sounds.get(&key) {
            return sound.clone();
        }
        let sound = Arc::new(Sound::new(source.channels));
        if self.work.send((key.clone(), source.channels, Arc::downgrade(&sound))).is_err() {
            sound.finish(Err(anyhow::anyhow!("nothing decodes sound")));
        }
        sounds.insert(key, sound.clone());
        sound
    }

    /// Adds the sound of a file that is known already, as it was just recorded.
    pub fn insert(&self, path: &Path, rate: u32, sound: Arc<Sound>) {
        lock(&self.sounds).insert((path.to_path_buf(), rate), sound);
    }

    /// Lets go of the files that could not be read, so that they are tried again. Whether there were any.
    pub fn retry(&self) -> bool {
        let mut sounds = lock(&self.sounds);
        let before = sounds.len();
        sounds.retain(|_, s| s.error().is_none());
        sounds.len() < before
    }

    /// Lets go of everything.
    pub fn clear(&self) {
        lock(&self.sounds).clear();
    }
}

/// Decodes a file into `sound`, for as long as anyone holds that.
fn decode(path: &Path, rate: u32, channels: u8, sound: &Weak<Sound>, notify: &dyn Fn()) -> Result<()> {
    let mut reader = SoundReader::open(path, rate, Some(channels))?;
    let mut samples = Vec::new();
    // The waveform grows about ten times a second of decoding.
    let block = rate as usize * usize::from(channels) * 4;
    loop {
        let more = reader.read(&mut samples)?;
        if samples.len() >= block || !more {
            let Some(sound) = sound.upgrade() else { return Ok(()) };
            sound.push(&samples)?;
            samples.clear();
            notify();
        }
        if !more {
            return Ok(());
        }
    }
}

/// What the project keeps about a file, and the rate of its sound.
pub fn probe(path: &Path) -> Result<(Source, u32)> {
    let mut input = sharex_ffmpeg::Input::open(path)?;
    let sound = input.best(sharex_ffmpeg::Kind::Audio).context("the file has no sound")?.clone();
    let duration = sharex_media::time::Time::from_seconds(input.length(sound.index)?.unwrap_or(0.0));
    if duration <= sharex_media::time::Time::ZERO {
        anyhow::bail!("the sound has no length");
    }
    Ok((Source { id: Default::default(), path: path.to_path_buf(), duration, channels: if sound.channels == 1 { 1 } else { 2 } }, sound.sample_rate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_reads_back_from_any_place() {
        for channels in [1u8, 2] {
            let sound = Sound::new(channels);
            let samples: Vec<f32> = (0..1000 * usize::from(channels)).map(|i| i as f32).collect();
            for part in samples.chunks(300 * usize::from(channels)) {
                sound.push(part).unwrap();
            }
            assert_eq!(sound.frames(), 1000);
            let mut out = [9.0; 8];
            sound.read(500, &mut out).unwrap();
            assert_eq!(out, if channels == 1 { [500.0, 500.0, 501.0, 501.0, 502.0, 502.0, 503.0, 503.0] } else { [1000.0, 1001.0, 1002.0, 1003.0, 1004.0, 1005.0, 1006.0, 1007.0] });
            sound.read(-2, &mut out).unwrap();
            assert_eq!(out[..4], [0.0; 4]);
            assert_eq!(out[6], f32::from(channels));
            sound.read(998, &mut out).unwrap();
            assert_eq!(out[4..], [0.0; 4]);
            sound.read(5000, &mut out).unwrap();
            assert_eq!(out, [0.0; 8]);
        }
    }

    #[test]
    fn peaks_are_the_same_at_every_level() {
        let sound = Sound::new(2);
        let count = BIN * NEXT * NEXT * 3;
        // The left is a ramp up and the right one down.
        let samples: Vec<f32> = (0..count).flat_map(|i| [i as f32 / count as f32, -(i as f32) / count as f32]).collect();
        for part in samples.chunks(9_998) {
            sound.push(part).unwrap();
        }
        assert_eq!(sound.shown_channels(), 2);
        for step in [BIN * 2, BIN * NEXT, BIN * NEXT * NEXT] {
            let peaks = sound.peaks(0, 0.0, step as f64, count / step);
            for (i, p) in peaks.iter().enumerate() {
                let p = p.unwrap();
                let (low, high) = ((i * step) as f32 / count as f32, ((i + 1) * step - 1) as f32 / count as f32);
                assert!((p.min - low).abs() < 1e-5 && (p.max - high).abs() < 1e-5, "{step} {i}: {p:?}, {low} to {high}");
                assert!(p.rms >= p.min && p.rms <= p.max);
            }
        }
        assert!(sound.peaks(1, 0.0, 1024.0, 1)[0].unwrap().min < 0.0);
        assert_eq!(sound.peaks(0, count as f64 + 1.0, 512.0, 1), [None]);
        assert_eq!(sound.peaks(0, -2048.0, 512.0, 1), [None]);
        let same = Sound::new(2);
        same.push(&[0.5; 2048]).unwrap();
        assert_eq!(same.shown_channels(), 1);
        assert_eq!(Sound::new(1).peaks(0, 0.0, 256.0, 2), [None, None]);
    }

    #[test]
    fn pauses_are_found_between_words() {
        let sound = Sound::new(1);
        // A word of a second, a pause of two, a word, and a short pause that stays.
        let part = |loud: f32, hundredths: usize| (0..hundredths * 480).map(move |i| (i as f32 * 0.1).sin() * loud);
        let all: Vec<f32> = part(0.5, 100).chain(part(0.002, 200)).chain(part(0.3, 100)).chain(part(0.002, 40)).chain(part(0.3, 50)).chain(part(0.0, 100)).collect();
        sound.push(&all).unwrap();
        let end = all.len() as i64;
        let found = sound.pauses(0, end, 48_000);
        let hundredths: Vec<(i64, i64)> = found.iter().map(|(a, b)| (a / 480, b / 480)).collect();
        assert_eq!(hundredths.len(), 2);
        assert!((114..=117).contains(&hundredths[0].0) && (283..=286).contains(&hundredths[0].1), "{hundredths:?}");
        assert_eq!(found[1].1, end);
        assert!(sound.pauses(0, 48_000, 48_000).is_empty());
    }

    #[test]
    fn a_file_that_is_not_there_says_so() {
        let library = Library::new(|| {});
        let source = Source { id: Default::default(), path: "no such file.wav".into(), duration: Default::default(), channels: 2 };
        assert!(library.get(&source, 48_000).wait().is_err());
        assert!(library.retry());
        assert!(!library.retry());
    }
}
