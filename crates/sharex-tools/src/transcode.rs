//! Encoding a video file anew with FFmpeg's libraries: what the Video trimmer and the Video converter have in common.

use anyhow::{Context, Result};
use sharex_ffmpeg::{rescale, sys, AudioSettings, DecodeOptions, Decoder, Encoder, FilterGraph, Frame, Input, Output, Packet, Rational, Resampler, Stream, VideoSettings};
use sharex_media::save::{is_cancelled, Unfinished};
use sharex_media::sound::SoundWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// The file that is written first, next to the one it becomes. It is deleted however the export ends.
pub struct Temporary(pub PathBuf, #[allow(dead_code)] Unfinished);

impl Temporary {
    /// `.sharex-{what}-{unique}{extension}`, the extension with its dot.
    pub fn beside(output: &Path, what: &str, extension: &str) -> Self {
        let folder = std::path::absolute(output).ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default();
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        Self(folder.join(format!(".sharex-{what}-{:x}{:x}{extension}", std::process::id(), unique)), Unfinished::new())
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        if self.0.exists() {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}

/// How an encoding ended.
pub enum Written {
    Whole,
    /// There are no pictures in the part.
    Nothing,
    Cancelled,
}

/// The time `seconds` after the beginning of the file, in a stream's own time base.
pub fn stamp(file: &Input, stream: &Stream, seconds: f64) -> i64 {
    ((file.start().unwrap_or(0.0) + seconds) / stream.time_base.as_f64()).round() as i64
}

/// The length of a frame in the stream's time base, at least 1.
pub fn frame_length(stream: &Stream) -> i64 {
    stream.frame_rate.map_or(1, |r| rescale(1, r.inverse(), stream.time_base)).max(1)
}

/// A video on its way into another file.
pub struct Job<'a> {
    pub file: Input,
    pub pictures: Pictures,
    pub sounds: Vec<Sound>,
    pub text: Option<Text>,
    pub output: Output,
    /// The container's own options (`movflags`).
    pub container: &'a [(&'a str, &'a str)],
    pub cancel: &'a AtomicBool,
}

impl Job<'_> {
    /// Encodes everything. `progress` gets the time of the last picture in seconds.
    pub fn run(self, mut progress: impl FnMut(f64)) -> Result<Written> {
        let Job { mut file, mut pictures, mut sounds, mut text, mut output, container, cancel } = self;
        let mut packet = Packet::new()?;
        let mut more = true;
        while more && !(pictures.ended && sounds.iter().all(|s| s.ended)) {
            if is_cancelled(cancel) {
                return Ok(Written::Cancelled);
            }
            more = read(&mut file, &mut packet);
            let given = more.then_some(&packet);
            if !more || packet.stream() == pictures.stream.index {
                pictures.decode(given)?;
            }
            for sound in sounds.iter_mut().filter(|s| !more || packet.stream() == s.index) {
                sound.decode(given)?;
            }
            if let Some(text) = text.as_mut().filter(|t| more && packet.stream() == t.stream.index) {
                text.take(&packet);
            }
            // The file begins when the first picture says what the video is like.
            if pictures.encoder.is_none() && !pictures.ready.is_empty() {
                let to = pictures.open(&mut output)?;
                output.describe(to, &file, pictures.stream.index)?;
                for sound in &mut sounds {
                    let to = sound.open(&mut output)?;
                    output.describe(to, &file, sound.index)?;
                }
                if let Some(text) = &mut text {
                    let to = output.add_text(text.codec, text.stream.time_base)?;
                    output.describe(to, &file, text.stream.index)?;
                    text.to = Some(to);
                }
                output.begin(container)?;
            }
            if pictures.encoder.is_some() {
                if let Some(at) = pictures.write(&mut output)? {
                    progress(at);
                }
                for sound in &mut sounds {
                    sound.write(&mut output)?;
                }
                if let Some(text) = &mut text {
                    text.write(&mut output)?;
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
        if is_cancelled(cancel) {
            return Ok(Written::Cancelled);
        }
        output.finish()?;
        Ok(Written::Whole)
    }
}

/// The colours that fit all of the pictures best, for a GIF. `None` when there are none, or when it was cancelled.
pub fn palette(file: &mut Input, stream: &Stream, filters: &str, cancel: &AtomicBool, mut progress: impl FnMut(f64)) -> Result<Option<Frame>> {
    let comma = if filters.is_empty() { "" } else { "," };
    let look = Look { encoder: "", bit_rate: 0, options: Vec::new(), filters: format!("{filters}{comma}palettegen=stats_mode=full"), formats: String::new(), palette: None };
    let mut pictures = Pictures::new(file, stream, stream.start, None, look)?;
    let mut packet = Packet::new()?;
    let mut more = true;
    while more {
        if is_cancelled(cancel) {
            return Ok(None);
        }
        more = read(file, &mut packet);
        if more && packet.stream() != stream.index {
            continue;
        }
        pictures.decode(more.then_some(&packet))?;
        progress(pictures.last.unwrap_or(0) as f64 * stream.time_base.as_f64());
    }
    Ok(pictures.ready.into_iter().next())
}

/// Subtitles that are text, on their way into a file that has them in a plainer form.
pub struct Text {
    stream: Stream,
    codec: sys::AVCodecID,
    start: i64,
    /// Not written yet, with their times and lengths.
    ready: Vec<(Vec<u8>, i64, i64)>,
    to: Option<usize>,
}

impl Text {
    /// The first subtitles of the file that are text, as `codec` (`AV_CODEC_ID_SUBRIP`, `AV_CODEC_ID_WEBVTT`).
    pub fn of(file: &Input, codec: sys::AVCodecID) -> Option<Self> {
        let stream = file.streams().iter().find(|s| plain_text(&s.codec, b"").is_some())?.clone();
        Some(Self { start: stamp(file, &stream, 0.0), stream, codec, ready: Vec::new(), to: None })
    }

    pub fn index(&self) -> usize {
        self.stream.index
    }

    fn take(&mut self, packet: &Packet) {
        let (shown, length) = packet.time();
        if let (Some(shown), Some(text)) = (shown, plain_text(&self.stream.codec, packet.data()))
            && !text.trim().is_empty()
        {
            self.ready.push((text.into_bytes(), (shown - self.start).max(0), length.max(0)));
        }
    }

    fn write(&mut self, output: &mut Output) -> Result<()> {
        let Some(to) = self.to else { return Ok(()) };
        for (text, at, length) in self.ready.drain(..) {
            let mut packet = Packet::new()?;
            packet.hold(&text, at, length)?;
            output.copy(&mut packet, to, self.stream.time_base)?;
        }
        Ok(())
    }
}

/// What a subtitle of this codec says, without its looks. `None` for one that is not text.
fn plain_text(codec: &str, data: &[u8]) -> Option<String> {
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    match codec {
        "subrip" | "webvtt" | "text" => Some(text(data)),
        // Two bytes for the length of the text; its looks come after it.
        "mov_text" => {
            let length = data.first_chunk::<2>().map_or(0, |l| usize::from(u16::from_be_bytes(*l)));
            Some(text(data.get(2..2 + length).unwrap_or_default()))
        }
        // Eight fields before the text, whose looks are in braces.
        "ass" | "ssa" => {
            let line = text(data);
            let mut plain = String::new();
            let mut looks = false;
            for c in line.splitn(9, ',').nth(8).unwrap_or_default().chars() {
                match c {
                    '{' => looks = true,
                    '}' => looks = false,
                    c if !looks => plain.push(c),
                    _ => {}
                }
            }
            Some(plain.replace("\\N", "\n").replace("\\n", "\n").replace("\\h", " "))
        }
        _ => None,
    }
}

/// The next packet. A file that breaks off ends there.
pub fn read(file: &mut Input, packet: &mut Packet) -> bool {
    file.read(packet).unwrap_or_else(|e| {
        log::warn!("the video ends early: {e}");
        false
    })
}

/// Gives a decoder a packet, or `None` at the end, and takes the frames that come. A damaged packet costs its frames.
pub fn decode(decoder: &mut Decoder, packet: Option<&Packet>, mut take: impl FnMut(Frame) -> Result<()>) -> Result<()> {
    if let Err(e) = decoder.send(packet) {
        log::debug!("decoding: {e}");
    }
    while let Some(frame) = decoder.receive()? {
        take(frame)?;
    }
    Ok(())
}

/// How pictures are encoded.
pub struct Look {
    pub encoder: &'static str,
    /// Bits a second; 0 leaves it to `options`.
    pub bit_rate: u64,
    pub options: Vec<(&'static str, String)>,
    /// What the pictures go through once they are upright, as on FFmpeg's command line; can be empty.
    pub filters: String,
    /// The pixel formats that will do (`yuv420p|yuv444p`): the one nearest to the video's is taken. Any when empty. A video
    /// in RGB gets the first of those in YUV, which every player has.
    pub formats: String,
    /// The colours of a GIF.
    pub palette: Option<Frame>,
}

/// Makes the size one that H.264 and others can have, with a line more.
pub const EVEN: &str = "pad=ceil(iw/2)*2:ceil(ih/2)*2";

/// Pictures on their way from the file to the encoder.
pub struct Pictures {
    look: Look,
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
    /// What the filtered pictures' times are counted in.
    time_base: Rational,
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
    /// The pictures of `stream` from its time `start` up to `end`, or to the end of the file.
    pub fn new(file: &Input, stream: &Stream, start: i64, end: Option<i64>, look: Look) -> Result<Self> {
        Ok(Self {
            decoder: Decoder::open(file, stream.index, DecodeOptions::default())?,
            stream: stream.clone(),
            start,
            end,
            near: frame_length(stream) / 4,
            before: None,
            last: None,
            filters: None,
            time_base: stream.time_base,
            look,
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
                90 => "transpose=clock",
                180 => "hflip,vflip",
                270 => "transpose=cclock",
                _ => "null",
            };
            let mut chain = vec![turn.to_owned()];
            // The encoder's size stays what the first picture made it.
            chain.extend(self.size.map(|(w, h)| format!("scale={w}:{h}")));
            if !self.look.filters.is_empty() {
                chain.push(self.look.filters.clone());
            }
            let formats = &self.look.formats;
            if !formats.is_empty() {
                let first = formats.split('|').next().filter(|f| f.starts_with("yuv") && frame.is_rgb());
                chain.push(format!("format={}", first.unwrap_or(formats)));
            }
            let (base, aspect, chain) = (self.stream.time_base, self.stream.sample_aspect, chain.join(","));
            let graph = match &self.look.palette {
                Some(palette) => FilterGraph::like_with_palette(&frame, base, aspect, palette, &format!("[in]{chain}[made];[made][palette]paletteuse=dither=sierra2_4a"))?,
                None => FilterGraph::like(&frame, base, aspect, &chain)?,
            };
            self.time_base = graph.time_base();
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
            bit_rate: self.look.bit_rate,
            key_interval: 0,
            options: &self.look.options,
        };
        let encoder = Encoder::video_like(self.look.encoder, output, &settings, first, self.time_base)?;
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

/// How sound is encoded.
#[derive(Clone, Copy, Debug)]
pub struct Voice {
    pub encoder: &'static str,
    /// The samples it takes.
    pub format: sys::AVSampleFormat,
    /// The rates it has; sound at another gets 48000 a second.
    pub rates: &'static [u32],
    /// The most channels.
    pub channels: u8,
    pub bit_rate: u64,
    /// On the encoder's own scale, instead of the bit rate.
    pub quality: Option<u8>,
}

impl Voice {
    pub const AAC: Voice = Voice {
        encoder: "aac",
        format: sys::AV_SAMPLE_FMT_FLTP,
        rates: &[96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000, 7_350],
        channels: 8,
        bit_rate: 128_000,
        quality: None,
    };
    pub const MP3: Voice = Voice {
        encoder: "libmp3lame",
        rates: &[48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000],
        channels: 2,
        bit_rate: 0,
        quality: Some(4),
        ..Voice::AAC
    };
    pub const OPUS: Voice = Voice { encoder: "libopus", format: sys::AV_SAMPLE_FMT_FLT, rates: &[48_000], ..Voice::AAC };
    pub const VORBIS: Voice = Voice { encoder: "libvorbis", bit_rate: 0, quality: Some(3), ..Voice::AAC };
}

/// One stream of sound on its way from the file to the encoder.
pub struct Sound {
    /// Its number in the file.
    index: usize,
    voice: Voice,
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
    /// The sound of `stream` from its time `start` for `length` seconds, for a file in `output`'s format.
    pub fn new(file: &Input, stream: &Stream, start: i64, length: f64, voice: Voice, output: &Output) -> Result<Self> {
        let sample_rate = if voice.rates.contains(&stream.sample_rate) { stream.sample_rate } else { 48_000 };
        let channels = stream.channels.clamp(1, u32::from(voice.channels)) as u8;
        let mut settings = AudioSettings { sample_rate, channels, bit_rate: voice.bit_rate, bits: 0, quality: voice.quality };
        // Not every encoder has a place for every number of speakers.
        if channels > 2 && Encoder::audio(voice.encoder, output, voice.format, settings).is_err() {
            settings.channels = 2;
        }
        Ok(Self {
            decoder: Decoder::open(file, stream.index, DecodeOptions { threads: 1, hardware: false })?,
            time_base: stream.time_base,
            start,
            index: stream.index,
            voice,
            resampler: Resampler::with_channels(sample_rate, settings.channels),
            settings,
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
        let writer = SoundWriter::open(self.voice.encoder, self.voice.format, self.settings, output)?;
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
    fn sound_stays_where_its_times_put_it() {
        if sharex_ffmpeg::init().is_err() {
            return;
        }
        let dir = sharex_test_support::temp_dir("transcode-gaps");
        let input = dir.join("a.m4a");
        let mut output = Output::create(&input, "ipod").unwrap();
        let settings = AudioSettings { channels: 1, bit_rate: 96_000, ..Default::default() };
        let mut writer = SoundWriter::open("aac", sys::AV_SAMPLE_FMT_FLTP, settings, &mut output).unwrap();
        output.begin(&[]).unwrap();
        writer.write(&[0.0; 48_000], &mut output).unwrap();
        writer.finish(&mut output).unwrap();
        output.finish().unwrap();
        let file = Input::open(&input).unwrap();
        let s = &file.streams()[0];
        let output = Output::create(&dir.join("b.m4a"), "ipod").unwrap();
        let mut sound = Sound::new(&file, s, 0, 1.0, Voice::AAC, &output).unwrap();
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
    fn subtitles_become_plain_text() {
        assert_eq!(plain_text("subrip", b"<i>One</i>").unwrap(), "<i>One</i>");
        assert_eq!(plain_text("mov_text", b"\0\x05Hello\0\0\0\x0cstyl").unwrap(), "Hello");
        assert_eq!(plain_text("mov_text", b"\0\0").unwrap(), "");
        assert_eq!(plain_text("mov_text", b"\xff").unwrap(), "");
        assert_eq!(plain_text("ass", b"0,0,Default,,0,0,0,,{\\i1}One, two{\\i0}\\Nthree").unwrap(), "One, two\nthree");
        assert_eq!(plain_text("hdmv_pgs_subtitle", b"x"), None);
    }
}
