//! Sound out of a media file from its start to its end, and sound into one.

use anyhow::{Context, Result};
use sharex_ffmpeg::{rescale, sys, AudioSettings, DecodeOptions, Decoder, Encoder, Frame, Input, Kind, Output, Packet, Rational, Resampler, Stream};
use std::path::Path;

/// The timestamp in the sound's stream that is time zero of the file: where its pictures begin, as the two can begin at
/// different times (a recording whose microphone opened later).
pub fn sound_origin(input: &Input, sound: &Stream) -> i64 {
    input.best(Kind::Video).map_or(sound.start, |video| rescale(video.start, video.time_base, sound.time_base))
}

/// The filters that change the tempo to `speed`. FFmpeg's works best between half and double speed: further goes in equal steps.
pub fn tempo_filters(speed: f64) -> String {
    let steps = (speed.log2().abs().ceil() as i32).max(1);
    let step = speed.powf(1.0 / f64::from(steps));
    vec![format!("atempo={step:.6}"); steps as usize].join(",")
}

/// Reads all the sound of a file at one rate, block after block.
pub struct SoundReader {
    input: Input,
    decoder: Decoder,
    resampler: Resampler,
    packet: Packet,
    stream: usize,
    channels: u8,
    late: i64,
    ended: bool,
}

impl SoundReader {
    /// Opens the main sound of the file. It comes in `channels`, or with `None` in one channel when it has one and in
    /// two otherwise.
    pub fn open(path: &Path, rate: u32, channels: Option<u8>) -> Result<Self> {
        let mut input = Input::open(path)?;
        let stream = input.best(Kind::Audio).context("the file has no sound")?.clone();
        let channels = channels.unwrap_or(if stream.channels == 1 { 1 } else { 2 });
        let late = rescale(stream.start - sound_origin(&input, &stream), stream.time_base, Rational::new(1, rate as i32));
        input.keep_only(&[stream.index]);
        let decoder = Decoder::open(&input, stream.index, DecodeOptions { threads: 1, hardware: false })?;
        Ok(Self { input, decoder, resampler: Resampler::with_channels(rate, channels), packet: Packet::new()?, stream: stream.index, channels, late, ended: false })
    }

    pub fn channels(&self) -> u8 {
        self.channels
    }

    /// How much later than the pictures of its file the sound begins, in samples; negative when it begins before them.
    pub fn late(&self) -> i64 {
        self.late
    }

    /// Adds the next samples to `out`, interleaved. False when there are no more after them.
    pub fn read(&mut self, out: &mut Vec<f32>) -> Result<bool> {
        if self.ended {
            return Ok(false);
        }
        let more = self.input.read(&mut self.packet)?;
        if more && self.packet.stream() != self.stream {
            return Ok(true);
        }
        // A damaged packet costs its sound, not the rest.
        if let Err(e) = self.decoder.send(more.then_some(&self.packet)) {
            log::debug!("decoding sound: {e}");
        }
        while let Some(frame) = self.decoder.receive()? {
            self.resampler.push(&frame, out)?;
        }
        if !more {
            self.resampler.finish(out)?;
            self.ended = true;
        }
        Ok(more)
    }
}

/// Encodes sound into a stream of a file, in frames as long as the encoder wants them.
pub struct SoundWriter {
    encoder: Encoder,
    stream: usize,
    format: sys::AVSampleFormat,
    settings: AudioSettings,
    /// Samples a frame has.
    size: usize,
    /// Sound that doesn't fill a frame yet, and the number of its first sample.
    waiting: Vec<f32>,
    at: i64,
}

impl SoundWriter {
    /// Adds a stream to `output`, which has not begun, for the encoder `name`, which takes samples in `format`.
    pub fn open(name: &str, format: sys::AVSampleFormat, settings: AudioSettings, output: &mut Output) -> Result<Self> {
        let encoder = Encoder::audio(name, output, format, settings)?;
        let stream = output.add(&encoder)?;
        let size = encoder.frame_size().unwrap_or(1024);
        Ok(Self { encoder, stream, format, settings, size, waiting: Vec::new(), at: 0 })
    }

    /// The stream it writes.
    pub fn stream(&self) -> usize {
        self.stream
    }

    /// Adds interleaved samples.
    pub fn write(&mut self, samples: &[f32], output: &mut Output) -> Result<()> {
        self.waiting.extend_from_slice(samples);
        let frame = self.size * usize::from(self.settings.channels);
        let whole = self.waiting.len() / frame * frame;
        for start in (0..whole).step_by(frame) {
            self.encode(start..start + frame, output)?;
        }
        self.waiting.drain(..whole);
        Ok(())
    }

    fn encode(&mut self, part: std::ops::Range<usize>, output: &mut Output) -> Result<()> {
        let samples = part.len() / usize::from(self.settings.channels);
        let mut frame = Frame::sound(self.format, self.settings.sample_rate, self.settings.channels, samples)?;
        frame.fill(&self.waiting[part]);
        frame.set_pts(self.at);
        self.at += samples as i64;
        Ok(self.encoder.encode(Some(&frame), output, self.stream)?)
    }

    /// Writes what is left and ends the stream.
    pub fn finish(&mut self, output: &mut Output) -> Result<()> {
        // The last frame may be shorter.
        if !self.waiting.is_empty() {
            self.encode(0..self.waiting.len(), output)?;
            self.waiting.clear();
        }
        Ok(self.encoder.encode(None, output, self.stream)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tempo_steps_stay_within_double() {
        assert_eq!(tempo_filters(1.5), "atempo=1.500000");
        assert_eq!(tempo_filters(4.0), "atempo=2.000000,atempo=2.000000");
        assert_eq!(tempo_filters(0.25), "atempo=0.500000,atempo=0.500000");
        assert_eq!(tempo_filters(0.1).matches("atempo").count(), 4);
    }
}
