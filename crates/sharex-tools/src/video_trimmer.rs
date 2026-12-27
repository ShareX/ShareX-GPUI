//! The Video trimmer's export (`ShareX.Tools/Tools/VideoTrimmer/VideoTrimmerService.cs`) and its time fields
//! (`VideoTrimmerViewModel.FormatTime`, `TryParseTime`). Playback and the filmstrip are `sharex_media`'s; this is the
//! part FFmpeg's libraries write: a lossless stream copy, or an exact H.264 / AAC re-encode, written to a temporary file
//! first and moved over the destination only when it is whole, so a cancelled or failed export leaves an existing file alone.

use anyhow::{Context, Result};
use sharex_ffmpeg::{rescale, sys, AudioSettings, DecodeOptions, Decoder, Encoder, FilterGraph, Frame, Input, Kind, Output, Packet, Rational, Resampler, Stream, VideoSettings};
use sharex_media::sound::SoundWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// `FormatTime`: `hh:mm:ss.fff`, with the hours counting past a day. Rounded to the millisecond, so a
/// frame boundary always prints exactly.
pub fn format_time(seconds: f64) -> String {
    let ms = if seconds.is_finite() && seconds > 0.0 { (seconds * 1000.0).round() as u64 } else { 0 };
    let (h, m, s, f) = (ms / 3_600_000, (ms / 60_000) % 60, (ms / 1000) % 60, ms % 1000);
    format!("{h:02}:{m:02}:{s:02}.{f:03}")
}

pub use crate::animated_gif_trimmer::parse_time;
use crate::animated_gif_trimmer::same_path;

/// The extension the export must have: the source's for a stream copy, `.mp4` for a re-encode.
pub fn output_extension(input: &Path, precise: bool) -> String {
    if precise {
        return ".mp4".to_owned();
    }
    dotted_extension(input)
}

/// The extension of `path` with its dot, empty when it has none.
fn dotted_extension(path: &Path) -> String {
    path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default()
}

/// The name the save dialog suggests: `{name}-trimmed{ext}`.
pub fn suggested_name(input: &Path, precise: bool) -> String {
    let stem = input.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    format!("{stem}-trimmed{}", output_extension(input, precise))
}

/// Why an export was refused or failed. The window words them (`VideoTrimmer_*`).
#[derive(Debug, PartialEq)]
pub enum TrimError {
    /// The range is not within the video.
    Range,
    /// The output is the source itself (`VideoTrimmer_SourceOverwrite`).
    SourceOverwrite,
    /// The output has to end in this extension (`VideoTrimmer_OutputExtension`).
    Extension(String),
    /// FFmpeg wrote nothing (`VideoTrimmer_EmptyOutput`).
    EmptyOutput,
    /// FFmpeg failed: its error output, or what went wrong around it.
    Failed(String),
}

impl std::fmt::Display for TrimError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TrimError::Range => f.write_str("the trim range is outside the video"),
            TrimError::SourceOverwrite => f.write_str("the trimmed video cannot replace the original"),
            TrimError::Extension(e) => write!(f, "use the {e} extension for this export mode"),
            TrimError::EmptyOutput => f.write_str("FFmpeg did not produce an output video"),
            TrimError::Failed(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for TrimError {}

/// How an export ended.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    Saved,
    Cancelled,
}

/// Checks a trim before anything is written (`TrimAsync`'s guards).
pub fn check(input: &Path, output: &Path, start: f64, end: f64, duration: f64, precise: bool) -> std::result::Result<(), TrimError> {
    if !start.is_finite() || !end.is_finite() || start < 0.0 || end <= start || end > duration {
        return Err(TrimError::Range);
    }
    // A trim over its own source would delete the source when the result replaces it.
    if same_path(input, output) {
        return Err(TrimError::SourceOverwrite);
    }
    let extension = output_extension(input, precise);
    if !dotted_extension(output).eq_ignore_ascii_case(&extension) {
        return Err(TrimError::Extension(extension));
    }
    Ok(())
}

/// The temporary file next to `output` that is written (`.sharex-trim-{guid}{ext}`).
fn temporary_path(output: &Path, extension: &str) -> PathBuf {
    let folder = std::path::absolute(output).ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default();
    let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    folder.join(format!(".sharex-trim-{:x}{:x}{extension}", std::process::id(), unique))
}

/// Deletes the temporary file however the export ends.
struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        if self.0.exists() {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}

/// `TrimAsync`: cuts `start..end` of `input` into `output`, reporting the percentage, until it ends or `cancel` is set. The
/// times are in seconds from where the file's first stream begins. From 0 everything stays, also what comes before the
/// first picture, and with an `end` at the video's `duration` also the sound that goes on a little after the last one.
#[allow(clippy::too_many_arguments)]
pub fn trim(
    input: &Path,
    output: &Path,
    start: f64,
    end: f64,
    duration: f64,
    precise: bool,
    cancel: &AtomicBool,
    progress: impl FnMut(f64),
) -> std::result::Result<Outcome, TrimError> {
    check(input, output, start, end, duration, precise)?;
    let temporary = Temporary(temporary_path(output, &output_extension(input, precise)));
    let failed = |e: anyhow::Error| TrimError::Failed(format!("{e:#}"));
    let trim = Trim { input, output: &temporary.0, start, end: (end < duration).then_some(end), length: end - start, cancel };
    match if precise { trim.encode(progress) } else { trim.copy(progress) }.map_err(failed)? {
        Written::Whole => {}
        Written::Nothing => return Err(TrimError::EmptyOutput),
        Written::Cancelled => return Ok(Outcome::Cancelled),
    }
    // `File.Move(temporary, output, true)`: the rename replaces an existing file, which stays when it fails.
    std::fs::rename(&temporary.0, output).context("moving the trimmed video into place").map_err(failed)?;
    Ok(Outcome::Saved)
}

enum Written {
    Whole,
    /// There are no pictures in the part.
    Nothing,
    Cancelled,
}

struct Trim<'a> {
    input: &'a Path,
    output: &'a Path,
    start: f64,
    /// `None` keeps everything after `start`.
    end: Option<f64>,
    /// Of the kept part, in seconds.
    length: f64,
    cancel: &'a AtomicBool,
}

/// The streams kept, the pictures first: the main video, which is not a cover picture, all sound and, when they are
/// copied, all subtitles.
fn kept_streams(file: &Input, subtitles: bool) -> Result<Vec<Stream>> {
    let video = file.streams().iter().find(|s| s.kind == Kind::Video && !s.attached_picture).context("the file has no picture")?;
    let of = |kind: Kind| file.streams().iter().filter(move |s| s.kind == kind);
    Ok(std::iter::once(video).chain(of(Kind::Audio)).chain(of(Kind::Subtitle).filter(|_| subtitles)).cloned().collect())
}

/// The time `seconds` after the beginning of the file, in a stream's own time base.
fn stamp(file: &Input, stream: &Stream, seconds: f64) -> i64 {
    ((file.start().unwrap_or(0.0) + seconds) / stream.time_base.as_f64()).round() as i64
}

/// The length of a frame in the stream's time base, at least 1.
fn frame_length(stream: &Stream) -> i64 {
    stream.frame_rate.map_or(1, |r| rescale(1, r.inverse(), stream.time_base)).max(1)
}

impl Trim<'_> {
    fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn open(&self, subtitles: bool) -> Result<(Input, Vec<Stream>)> {
        let mut file = Input::open(self.input)?;
        let streams = kept_streams(&file, subtitles)?;
        file.keep_only(&streams.iter().map(|s| s.index).collect::<Vec<_>>());
        Ok((file, streams))
    }

    /// Goes to the last key frame of the video that is shown at `time` or before, in its time base, and gives its time.
    /// `None` when there is none: the file is at its beginning then.
    fn seek(&self, file: &mut Input, streams: &[Stream], time: i64) -> Result<Option<i64>> {
        let video = &streams[0];
        // Files round their times.
        let time = time + frame_length(video) / 4;
        let mut packet = Packet::new()?;
        // Some files put a key frame later than their index says: try from further back.
        for back in [0.0, 2.0, 15.0] {
            let from = time - (back / video.time_base.as_f64()) as i64;
            if file.seek(video.index, from).is_err() {
                break;
            }
            let mut key = None;
            while !self.is_cancelled() && file.read(&mut packet).unwrap_or(false) {
                if packet.stream() != video.index {
                    continue;
                }
                let (Some(shown), decoded) = (packet.time().0.or(packet.decode_time()), packet.decode_time()) else { continue };
                if decoded.unwrap_or(shown) > time {
                    break;
                }
                if packet.is_key() && shown <= time {
                    key = Some(shown);
                }
            }
            if key.is_some() {
                file.seek(video.index, from)?;
                return Ok(key);
            }
        }
        // A file that can't be moved in is read from its beginning.
        *file = Input::open(self.input)?;
        file.keep_only(&streams.iter().map(|s| s.index).collect::<Vec<_>>());
        Ok(None)
    }

    /// The streams as they are, from the key frame at the start or before it.
    fn copy(&self, mut progress: impl FnMut(f64)) -> Result<Written> {
        let (mut file, streams) = self.open(true)?;
        let video = &streams[0];
        // From the very start nothing is left out.
        let start = stamp(&file, video, self.start);
        let key = if self.start > 0.0 { self.seek(&mut file, &streams, start)? } else { None };
        let begins = |s: &Stream| key.map_or_else(|| stamp(&file, s, 0.0), |k| rescale(k, video.time_base, s.time_base));
        let begins: Vec<i64> = streams.iter().map(begins).collect();
        let ends: Vec<Option<i64>> = streams.iter().map(|s| self.end.map(|end| stamp(&file, s, end))).collect();

        let mut output = Output::create_by_name(self.output)?;
        output.copy_file_tags(&file)?;
        for s in &streams {
            let to = output.add_copy(&file, s.index)?;
            output.describe(to, &file, s.index)?;
        }
        // The container's first time is zero, also when pictures are decoded before the first is shown.
        output.begin(&[("avoid_negative_ts", "make_zero")])?;

        let mut packet = Packet::new()?;
        // When each stream's next packet is decoded, for those that don't say, and whether it is past the end.
        let mut next: Vec<Option<i64>> = vec![None; streams.len()];
        let mut done = vec![false; streams.len()];
        let mut started = false;
        while read(&mut file, &mut packet) {
            if self.is_cancelled() {
                return Ok(Written::Cancelled);
            }
            let Some(i) = streams.iter().position(|s| s.index == packet.stream()) else { continue };
            let s = &streams[i];
            let (shown, length) = packet.time();
            let length = if length > 0 || s.kind != Kind::Video { length } else { frame_length(s) };
            let Some(decoded) = packet.decode_time().or(next[i]).or(shown.map(|t| t - i64::from(s.delay) * frame_length(s))) else { continue };
            next[i] = Some(decoded + length);
            if ends[i].is_some_and(|end| decoded >= end) {
                done[i] = true;
                // Subtitles are too far apart to wait for.
                if streams.iter().zip(&done).all(|(s, &done)| done || s.kind == Kind::Subtitle) {
                    break;
                }
                continue;
            }
            let at = shown.unwrap_or(decoded);
            if i == 0 {
                // Before the key frame nothing can be decoded, nor what comes after it but is shown before.
                if (!started && !packet.is_key()) || key.is_some_and(|key| at < key) {
                    continue;
                }
                started = true;
                let seconds = (decoded - start) as f64 * s.time_base.as_f64();
                progress((seconds / self.length * 100.0).clamp(0.0, 100.0));
            } else if key.is_some() && at < begins[i] {
                continue;
            }
            packet.set_times(shown.map(|t| t - begins[i]), decoded - begins[i]);
            output.copy(&mut packet, i, s.time_base)?;
        }
        if !started {
            return Ok(Written::Nothing);
        }
        output.finish()?;
        Ok(Written::Whole)
    }

    /// H.264 and AAC, from the very picture at the start.
    fn encode(&self, mut progress: impl FnMut(f64)) -> Result<Written> {
        let (mut file, streams) = self.open(false)?;
        let video = &streams[0];
        if self.start > 0.0 {
            // A little earlier, for the sound: its decoder needs some to begin with.
            let from = stamp(&file, video, self.start - 0.1);
            self.seek(&mut file, &streams, from)?;
        }
        let mut pictures = Pictures::new(&file, video, stamp(&file, video, self.start), self.end.map(|end| stamp(&file, video, end)))?;
        let mut sounds = Vec::new();
        // Sound without an end stops with the file; past that its times can't be right.
        let length = self.end.or(file.duration().map(|d| d + 1.0)).unwrap_or(self.start + self.length) - self.start;
        for s in &streams[1..] {
            sounds.push(Sound::new(&file, s, stamp(&file, s, self.start), length)?);
        }
        let mut output = Output::create_by_name(self.output)?;
        output.copy_file_tags(&file)?;

        let mut packet = Packet::new()?;
        let mut more = true;
        while more && !(pictures.ended && sounds.iter().all(|s| s.ended)) {
            if self.is_cancelled() {
                return Ok(Written::Cancelled);
            }
            more = read(&mut file, &mut packet);
            for i in 0..streams.len() {
                if more && packet.stream() != streams[i].index {
                    continue;
                }
                let packet = more.then_some(&packet);
                if i == 0 { pictures.decode(packet)? } else { sounds[i - 1].decode(packet)? }
            }
            // The file begins when the first picture says what the video is like.
            if pictures.encoder.is_none() && !pictures.ready.is_empty() {
                let to = pictures.open(&mut output)?;
                output.describe(to, &file, video.index)?;
                for (sound, s) in sounds.iter_mut().zip(&streams[1..]) {
                    let to = sound.open(&mut output)?;
                    output.describe(to, &file, s.index)?;
                }
                output.begin(&[("movflags", "+faststart")])?;
            }
            if pictures.encoder.is_some() {
                if let Some(at) = pictures.write(&mut output)? {
                    progress((at / self.length * 100.0).clamp(0.0, 100.0));
                }
                for sound in &mut sounds {
                    sound.write(&mut output)?;
                }
            }
        }
        if pictures.encoder.is_none() {
            return Ok(Written::Nothing);
        }
        pictures.finish(&mut output)?;
        for sound in &mut sounds {
            sound.finish(&mut output)?;
        }
        output.finish()?;
        Ok(Written::Whole)
    }
}

/// The next packet. A file that breaks off ends there.
fn read(file: &mut Input, packet: &mut Packet) -> bool {
    file.read(packet).unwrap_or_else(|e| {
        log::warn!("the video ends early: {e}");
        false
    })
}

/// Gives a decoder a packet, or `None` at the end, and takes the frames that come. A damaged packet costs its frames.
fn decode(decoder: &mut Decoder, packet: Option<&Packet>, mut take: impl FnMut(Frame) -> Result<()>) -> Result<()> {
    if let Err(e) = decoder.send(packet) {
        log::debug!("decoding: {e}");
    }
    while let Some(frame) = decoder.receive()? {
        take(frame)?;
    }
    Ok(())
}

/// The kept pictures on their way from the file to the encoder.
struct Pictures {
    decoder: Decoder,
    stream: Stream,
    start: i64,
    end: Option<i64>,
    /// How far a picture's time can be off the start and the end: files round their times.
    near: i64,
    /// The last picture before the start: it is still shown there when the first one after comes later.
    before: Option<Frame>,
    /// The time of the last picture given to the filters.
    last: Option<i64>,
    /// Turns the pictures upright and makes their format and size ones H.264 can have. Made for pictures like the first,
    /// and again when they change.
    filters: Option<(FilterGraph, Shape)>,
    /// Filtered, in the order they are shown.
    ready: Vec<Frame>,
    encoder: Option<(Encoder, usize)>,
    /// The encoder's size.
    size: Option<(u32, u32)>,
    ended: bool,
}

/// What a filter is made for: format, size and colours.
type Shape = (i32, u32, u32, i32, i32);

fn shape(f: &Frame) -> Shape {
    (f.format(), f.width(), f.height(), f.color_space(), f.color_range())
}

impl Pictures {
    fn new(file: &Input, stream: &Stream, start: i64, end: Option<i64>) -> Result<Self> {
        Ok(Self {
            decoder: Decoder::open(file, stream.index, DecodeOptions::default())?,
            stream: stream.clone(),
            start,
            end,
            near: frame_length(stream) / 4,
            before: None,
            last: None,
            filters: None,
            ready: Vec::new(),
            encoder: None,
            size: None,
            ended: false,
        })
    }

    fn decode(&mut self, packet: Option<&Packet>) -> Result<()> {
        if !self.ended {
            let mut frames = Vec::new();
            decode(&mut self.decoder, packet, |frame| {
                frames.push(frame);
                Ok(())
            })?;
            for frame in frames {
                self.take(frame)?;
            }
        }
        if packet.is_none() || self.ended {
            self.ended = true;
            if let Some(frame) = self.before.take().filter(|_| self.last.is_none()) {
                self.filter(frame, 0)?;
            }
            self.drain(true)?;
        }
        Ok(())
    }

    fn take(&mut self, frame: Frame) -> Result<()> {
        let time = match frame.timestamp() {
            sharex_ffmpeg::NO_PTS => self.last.map_or(self.start, |last| self.start + last + frame_length(&self.stream)),
            time => time,
        };
        if self.ended || self.end.is_some_and(|end| time >= end - self.near) {
            self.ended = true;
            return Ok(());
        }
        if time < self.start - self.near {
            self.before = Some(frame);
            return Ok(());
        }
        let at = (time - self.start).max(0);
        if let Some(before) = self.before.take().filter(|_| at > self.near) {
            self.filter(before, 0)?;
        }
        // Two pictures at one time: the encoder takes one.
        if self.last.is_none_or(|last| at > last) {
            self.filter(frame, at)?;
        }
        Ok(())
    }

    fn filter(&mut self, mut frame: Frame, at: i64) -> Result<()> {
        self.last = Some(at);
        frame.renew(at, self.end.map(|end| end - self.start - at));
        let like = shape(&frame);
        if self.filters.as_ref().is_none_or(|(_, made)| *made != like) {
            self.drain(true)?;
            let turn = match self.stream.rotation {
                90 => "transpose=clock,",
                180 => "hflip,vflip,",
                270 => "transpose=cclock,",
                _ => "",
            };
            // The encoder's size stays what the first picture made it.
            let size = self.size.map_or("pad=ceil(iw/2)*2:ceil(ih/2)*2".to_owned(), |(w, h)| format!("scale={w}:{h}"));
            let graph = FilterGraph::like(&frame, self.stream.time_base, self.stream.sample_aspect, &format!("{turn}{size},format=yuv420p"))?;
            self.filters = Some((graph, like));
        }
        if let Some((graph, _)) = &mut self.filters {
            graph.push(Some(&frame))?;
        }
        self.drain(false)
    }

    /// Takes what the filters have, and all they still hold when they are done `for_good`.
    fn drain(&mut self, for_good: bool) -> Result<()> {
        let Some((graph, _)) = &mut self.filters else { return Ok(()) };
        if for_good {
            graph.push(None)?;
        }
        while let Some(frame) = graph.pull()? {
            self.size.get_or_insert((frame.width(), frame.height()));
            self.ready.push(frame);
        }
        if for_good {
            self.filters = None;
        }
        Ok(())
    }

    /// Opens the encoder for pictures like the first and adds its stream.
    fn open(&mut self, output: &mut Output) -> Result<usize> {
        let first = self.ready.first().context("there is no picture")?;
        let settings = VideoSettings {
            width: 0,
            height: 0,
            frame_rate: self.stream.frame_rate.unwrap_or(Rational::new(30, 1)),
            format: sys::AV_PIX_FMT_YUV420P,
            bit_rate: 0,
            key_interval: 250,
            options: &[("preset", "fast".to_owned()), ("crf", "18".to_owned())],
        };
        let encoder = Encoder::video_like("libx264", output, &settings, first, self.stream.time_base)?;
        let to = output.add(&encoder)?;
        self.encoder = Some((encoder, to));
        Ok(to)
    }

    /// Encodes what is ready and gives the time of the last one in seconds.
    fn write(&mut self, output: &mut Output) -> Result<Option<f64>> {
        let Some((encoder, to)) = &mut self.encoder else { return Ok(None) };
        let mut at = None;
        for frame in self.ready.drain(..) {
            encoder.encode(Some(&frame), output, *to)?;
            at = self.last.map(|last| last as f64 * self.stream.time_base.as_f64());
        }
        Ok(at)
    }

    fn finish(&mut self, output: &mut Output) -> Result<()> {
        self.write(output)?;
        if let Some((encoder, to)) = &mut self.encoder {
            encoder.encode(None, output, *to)?;
        }
        Ok(())
    }
}

/// One stream of kept sound on its way from the file to the encoder.
struct Sound {
    decoder: Decoder,
    time_base: Rational,
    start: i64,
    resampler: Resampler,
    settings: AudioSettings,
    /// Samples (of each channel) that are kept, and how many came.
    length: i64,
    at: i64,
    /// Interleaved samples that aren't encoded yet.
    ready: Vec<f32>,
    writer: Option<SoundWriter>,
    ended: bool,
}

impl Sound {
    fn new(file: &Input, stream: &Stream, start: i64, length: f64) -> Result<Self> {
        /// The rates AAC has.
        const RATES: [u32; 13] = [96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000, 7_350];
        let sample_rate = if RATES.contains(&stream.sample_rate) { stream.sample_rate } else { 48_000 };
        let channels = stream.channels.clamp(1, 8) as u8;
        Ok(Self {
            decoder: Decoder::open(file, stream.index, DecodeOptions { threads: 1, hardware: false })?,
            time_base: stream.time_base,
            start,
            resampler: Resampler::with_channels(sample_rate, channels),
            // 192 kb/s in stereo. FFmpeg 9.1's encoder never comes back from some sound in one channel at that rate.
            settings: AudioSettings { sample_rate, channels, bit_rate: 96_000 * u64::from(channels.min(4)), bits: 0 },
            length: (length * f64::from(sample_rate)).round() as i64,
            at: 0,
            ready: Vec::new(),
            writer: None,
            ended: false,
        })
    }

    fn decode(&mut self, packet: Option<&Packet>) -> Result<()> {
        if self.ended {
            return Ok(());
        }
        let mut frames = Vec::new();
        decode(&mut self.decoder, packet, |frame| {
            frames.push(frame);
            Ok(())
        })?;
        for frame in frames {
            let mut samples = Vec::new();
            self.resampler.push(&frame, &mut samples)?;
            let time = Some(frame.timestamp()).filter(|&t| t != sharex_ffmpeg::NO_PTS);
            self.take(time.map(|t| rescale(t - self.start, self.time_base, Rational::new(1, self.settings.sample_rate as i32))), samples);
        }
        if packet.is_none() {
            let mut samples = Vec::new();
            self.resampler.finish(&mut samples)?;
            self.take(None, samples);
            self.ended = true;
        }
        Ok(())
    }

    /// Adds samples that begin at sample `time` of the part. A gap before them becomes silence, so the sound stays with
    /// the pictures, and what comes before the start, twice or after the end is left out.
    fn take(&mut self, time: Option<i64>, mut samples: Vec<f32>) {
        let channels = usize::from(self.settings.channels);
        // Files round their times: only what can be heard is put right once the sound has begun.
        let near = if self.at == 0 { 0 } else { i64::from(self.settings.sample_rate) / 20 };
        let off = time.map_or(0, |t| t - self.at);
        if off > near {
            let silence = off.min(self.length - self.at).max(0);
            self.ready.resize(self.ready.len() + silence as usize * channels, 0.0);
            self.at += silence;
        } else if off < -near {
            let gone = (off.unsigned_abs() as usize).saturating_mul(channels).min(samples.len());
            samples.drain(..gone);
        }
        samples.truncate((self.length - self.at).max(0) as usize * channels);
        self.at += (samples.len() / channels) as i64;
        self.ready.append(&mut samples);
        self.ended |= self.at >= self.length;
    }

    fn open(&mut self, output: &mut Output) -> Result<usize> {
        let writer = SoundWriter::open("aac", sys::AV_SAMPLE_FMT_FLTP, self.settings, output)?;
        let to = writer.stream();
        self.writer = Some(writer);
        Ok(to)
    }

    fn write(&mut self, output: &mut Output) -> Result<()> {
        if let Some(writer) = &mut self.writer {
            writer.write(&self.ready, output)?;
            self.ready.clear();
        }
        Ok(())
    }

    fn finish(&mut self, output: &mut Output) -> Result<()> {
        self.write(output)?;
        self.writer.as_mut().map_or(Ok(()), |w| w.finish(output))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_source_reached_through_a_parent_folder_or_another_case_is_refused() {
        let dir = sharex_test_support::temp_path("trim-same");
        let source = dir.join("a.mp4");
        for output in [dir.join("x").join("..").join("a.mp4"), dir.join("A.MP4"), dir.join(".").join("a.mp4")] {
            assert_eq!(check(&source, &output, 0.0, 1.0, 2.0, false), Err(TrimError::SourceOverwrite), "{}", output.display());
        }
    }

    #[test]
    fn times_format_and_parse_like_the_fields() {
        assert_eq!(format_time(0.0), "00:00:00.000");
        assert_eq!(format_time(3725.5), "01:02:05.500");
        assert_eq!(format_time(1.001), "00:00:01.001");
        assert_eq!(parse_time(&format_time(1.001)), Some(1.001));
        assert_eq!(format_time(-1.0), "00:00:00.000");
        assert_eq!(format_time(f64::NAN), "00:00:00.000");
        assert_eq!(format_time(f64::INFINITY), "00:00:00.000");
        assert_eq!(format_time(f64::NEG_INFINITY), "00:00:00.000");
        assert_eq!(format_time(100.0 * 3600.0), "100:00:00.000");
        assert_eq!(parse_time("01:02:05.500"), Some(3725.5));
        assert_eq!(parse_time(" 0:0:7 "), Some(7.0));
        assert_eq!(parse_time("00:60:00.000"), None);
        assert_eq!(parse_time("00:00:60"), None);
        assert_eq!(parse_time("00:01"), None);
        assert_eq!(parse_time("-1:00:00"), None);
        assert_eq!(parse_time("00:00:1e1"), None);
        assert_eq!(parse_time("00:00:."), None);
        assert_eq!(parse_time("a:00:00"), None);
    }

    #[test]
    fn names_and_extensions_follow_the_mode() {
        let input = Path::new("C:/videos/clip.mkv");
        assert_eq!(output_extension(input, false), ".mkv");
        assert_eq!(output_extension(input, true), ".mp4");
        assert_eq!(suggested_name(input, false), "clip-trimmed.mkv");
        assert_eq!(suggested_name(input, true), "clip-trimmed.mp4");
    }

    /// The libraries are there on every system ShareX has a pinned build for; Intel Macs have none.
    fn available() -> bool {
        let available = sharex_ffmpeg::init().is_ok();
        assert!(available || cfg!(all(target_os = "macos", target_arch = "x86_64")));
        available
    }

    const RATE: usize = 48_000;

    /// 4 s at 25 pictures a second, each a grey of its own, with a key frame every second and pictures that build on later
    /// ones, and two streams of sound: one silent but for a loud part from 2.0 s to 2.5 s, the other in six channels.
    fn write_video(path: &Path, format: &str) {
        let mut output = Output::create(path, format).unwrap();
        let settings = VideoSettings {
            width: 160,
            height: 90,
            frame_rate: Rational::new(25, 1),
            format: sys::AV_PIX_FMT_YUV420P,
            bit_rate: 0,
            key_interval: 25,
            options: &[("preset", "medium".to_owned()), ("crf", "10".to_owned()), ("x264-params", "keyint=25:min-keyint=25:scenecut=0:bframes=3:open-gop=1".to_owned())],
        };
        let mut encoder = Encoder::video("libx264", &output, &settings).unwrap();
        let to = output.add(&encoder).unwrap();
        let mut sounds = [1u8, 6].map(|channels| {
            let settings = AudioSettings { sample_rate: RATE as u32, bit_rate: 96_000, channels, bits: 0 };
            (channels, SoundWriter::open("aac", sys::AV_SAMPLE_FMT_FLTP, settings, &mut output).unwrap())
        });
        output.begin(&[]).unwrap();
        for n in 0..100usize {
            let mut frame = Frame::video(sys::AV_PIX_FMT_YUV420P, 160, 90).unwrap();
            frame.plane_mut(0, 90).unwrap().fill(20 + n as u8 * 2);
            frame.plane_mut(1, 45).unwrap().fill(128);
            frame.plane_mut(2, 45).unwrap().fill(128);
            frame.set_pts(n as i64);
            encoder.encode(Some(&frame), &mut output, to).unwrap();
            for (channels, sound) in &mut sounds {
                let sample = |i: usize| {
                    let t = (n * RATE / 25 + i) as f32 / RATE as f32;
                    if (2.0..2.5).contains(&t) { (t * 440.0 * std::f32::consts::TAU).sin() * 0.5 } else { 0.0 }
                };
                let samples: Vec<f32> = (0..RATE / 25).flat_map(|i| vec![sample(i); usize::from(*channels)]).collect();
                sound.write(&samples, &mut output).unwrap();
            }
        }
        encoder.encode(None, &mut output, to).unwrap();
        for (_, sound) in &mut sounds {
            sound.finish(&mut output).unwrap();
        }
        output.finish().unwrap();
    }

    /// The number of the picture that is shown at each time, by its grey, with the time.
    fn pictures(path: &Path) -> Vec<(f64, i32)> {
        let mut file = Input::open(path).unwrap();
        let s = file.best(Kind::Video).unwrap().clone();
        let mut decoder = Decoder::open(&file, s.index, DecodeOptions::default()).unwrap();
        let (mut packet, mut found, mut more) = (Packet::new().unwrap(), Vec::new(), true);
        while more {
            more = file.read(&mut packet).unwrap();
            if more && packet.stream() != s.index {
                continue;
            }
            decode(&mut decoder, more.then_some(&packet), |f| {
                let grey = f.plane(0, f.height() as usize).unwrap()[45 * f.stride(0) as usize + 80];
                found.push(((f.timestamp() - s.start) as f64 * s.time_base.as_f64(), ((f64::from(grey) - 20.0) / 2.0).round() as i32));
                Ok(())
            })
            .unwrap();
        }
        found
    }

    /// Where the loud part of the first sound begins and ends, in seconds from the first picture.
    fn loud(path: &Path) -> (f64, f64) {
        let mut reader = sharex_media::sound::SoundReader::open(path, RATE as u32, Some(1)).unwrap();
        let mut samples = Vec::new();
        while reader.read(&mut samples).unwrap() {}
        let at = |i: Option<usize>| (i.expect("there is sound") as i64 + reader.late()) as f64 / RATE as f64;
        (at(samples.iter().position(|s| s.abs() > 0.1)), at(samples.iter().rposition(|s| s.abs() > 0.1)))
    }

    fn cut(input: &Path, output: &Path, start: f64, end: f64, precise: bool) {
        let mut last = 0.0;
        let done = trim(input, output, start, end, 4.0, precise, &AtomicBool::new(false), |p| {
            assert!(p >= last && p <= 100.0, "{p} after {last}");
            last = p;
        });
        assert_eq!(done, Ok(Outcome::Saved), "{} {precise}", input.display());
        assert!(last > 80.0, "{last}");
    }

    fn near(a: f64, b: f64, by: f64) -> bool {
        (a - b).abs() <= by
    }

    #[test]
    fn a_re_encode_keeps_exactly_the_part() {
        if !available() {
            return;
        }
        let dir = sharex_test_support::temp_dir("trim-precise");
        for (name, format) in [("ä b.mp4", "mp4"), ("a.mkv", "matroska"), ("a.ts", "mpegts")] {
            let (input, output) = (dir.join(name), dir.join(format!("{name}.mp4")));
            write_video(&input, format);
            let lead = {
                let file = Input::open(&input).unwrap();
                let s = file.best(Kind::Video).unwrap();
                s.start as f64 * s.time_base.as_f64() - file.start().unwrap()
            };
            // From picture 35, between two key frames, up to picture 65.
            cut(&input, &output, lead + 1.4, lead + 2.6, true);
            let shown = pictures(&output);
            assert_eq!(shown.iter().map(|p| p.1).collect::<Vec<_>>(), (35..65).collect::<Vec<_>>(), "{name}");
            assert!(shown.iter().enumerate().all(|(n, p)| near(p.0, n as f64 / 25.0, 0.002)), "{name}: {shown:?}");
            let (from, to) = loud(&output);
            assert!(near(from, 0.6, 0.01) && near(to, 1.1, 0.01), "{name}: {from} {to}");
            let file = Input::open(&output).unwrap();
            assert_eq!(file.streams().iter().map(|s| (s.codec.as_str(), s.channels)).collect::<Vec<_>>(), [("h264", 0), ("aac", 1), ("aac", 6)], "{name}");
            assert!(near(file.duration().unwrap(), 1.2, 0.05), "{name}: {:?}", file.duration());
        }
        // Only the videos and what was cut are there.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 6);
    }

    #[test]
    fn a_copy_begins_with_the_key_frame_before() {
        if !available() {
            return;
        }
        let dir = sharex_test_support::temp_dir("trim-copy");
        for (extension, format) in [("mp4", "mp4"), ("mkv", "matroska"), ("mov", "mov"), ("ts", "mpegts")] {
            let (input, output) = (dir.join(format!("a.{extension}")), dir.join(format!("b.{extension}")));
            write_video(&input, format);
            cut(&input, &output, 1.4, 2.6, false);
            let shown = pictures(&output);
            let numbers: Vec<i32> = shown.iter().map(|p| p.1).collect();
            assert_eq!(numbers[0], 25, "{extension}: {numbers:?}");
            // All of the part is there, and no more than a few pictures that others build on after it.
            assert!(numbers.starts_with(&(25..63).collect::<Vec<_>>()) && numbers.iter().all(|&n| n < 72), "{extension}: {numbers:?}");
            assert!(shown[..38].iter().enumerate().all(|(n, p)| near(p.0, n as f64 / 25.0, 0.002)), "{extension}: {shown:?}");
            let (from, to) = loud(&output);
            assert!(near(from, 1.0, 0.03) && near(to, 1.5, 0.03), "{extension}: {from} {to}");
            assert_eq!(Input::open(&output).unwrap().streams().len(), 3, "{extension}");
        }
    }

    #[test]
    fn all_of_a_video_stays_all_of_it() {
        if !available() {
            return;
        }
        let dir = sharex_test_support::temp_dir("trim-whole");
        let input = dir.join("a.mp4");
        write_video(&input, "mp4");
        for precise in [false, true] {
            let output = dir.join("b.mp4");
            cut(&input, &output, 0.0, 4.0, precise);
            assert_eq!(pictures(&output).iter().map(|p| p.1).collect::<Vec<_>>(), (0..100).collect::<Vec<_>>(), "{precise}");
            let (from, to) = loud(&output);
            assert!(near(from, 2.0, 0.03) && near(to, 2.5, 0.03), "{precise}: {from} {to}");
        }
    }

    #[test]
    fn a_cancelled_or_failed_export_leaves_the_file_there_was() {
        if !available() {
            return;
        }
        let dir = sharex_test_support::temp_dir("trim-cancel");
        let (input, output, broken) = (dir.join("a.mp4"), dir.join("b.mp4"), dir.join("c.mp4"));
        write_video(&input, "mp4");
        std::fs::write(&output, "old").unwrap();
        std::fs::write(&broken, "not a video").unwrap();
        for precise in [false, true] {
            assert_eq!(trim(&input, &output, 1.0, 3.0, 4.0, precise, &AtomicBool::new(true), |_| {}), Ok(Outcome::Cancelled));
            assert!(matches!(trim(&broken, &output, 1.0, 3.0, 4.0, precise, &AtomicBool::new(false), |_| {}), Err(TrimError::Failed(_))));
        }
        assert_eq!(std::fs::read_to_string(&output).unwrap(), "old");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
    }

    #[test]
    fn sound_stays_where_its_times_put_it() {
        if !available() {
            return;
        }
        let dir = sharex_test_support::temp_dir("trim-gaps");
        let input = dir.join("a.mp4");
        write_video(&input, "mp4");
        let file = Input::open(&input).unwrap();
        let s = file.streams().iter().find(|s| s.kind == Kind::Audio).unwrap();
        let mut sound = Sound::new(&file, s, 0, 1.0).unwrap();
        sound.take(Some(-100), vec![1.0; 300]);
        assert_eq!((sound.at, sound.ready.len()), (200, 200), "what comes before the start is gone");
        sound.take(Some(210), vec![1.0; 100]);
        assert_eq!(sound.at, 300, "a rounded time is no gap");
        sound.take(Some(10_300), vec![1.0; 100]);
        assert_eq!((sound.at, sound.ready[5000], sound.ready[10_350]), (10_400, 0.0, 1.0), "a gap is silent");
        sound.take(Some(i64::MAX / 2), vec![1.0; 100]);
        assert_eq!((sound.at, sound.ready.len(), sound.ended), (48_000, 48_000, true), "nothing comes after the end");
    }

    #[test]
    fn checks_refuse_bad_exports() {
        let input = Path::new("dir/clip.mp4");
        assert_eq!(check(input, Path::new("dir/out.mp4"), 0.0, 1.0, 2.0, false), Ok(()));
        assert_eq!(check(input, Path::new("dir/out.mp4"), 1.0, 1.0, 2.0, false), Err(TrimError::Range));
        assert_eq!(check(input, Path::new("dir/out.mp4"), 0.0, 3.0, 2.0, false), Err(TrimError::Range));
        assert_eq!(check(input, Path::new("dir/clip.mp4"), 0.0, 1.0, 2.0, false), Err(TrimError::SourceOverwrite));
        assert_eq!(check(input, Path::new("dir/out.mkv"), 0.0, 1.0, 2.0, false), Err(TrimError::Extension(".mp4".into())));
        assert_eq!(check(Path::new("a.mkv"), Path::new("b.MP4"), 0.0, 1.0, 2.0, true), Ok(()));
    }
}
