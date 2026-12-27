//! Writes a project, or a part of it, to a sound file.

use crate::engine::{Engine, Stopped};
use crate::library::Library;
use crate::measure::Measures;
use crate::model::Project;
use anyhow::{bail, Context, Result};
use sharex_ffmpeg::{sys, AudioSettings, Frame, Input, Output, Resampler};
use sharex_media::save::{same_file, whole_file};
use sharex_media::sound::SoundWriter;
use sharex_media::time::Time;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub use sharex_media::save::{Outcome, Refused};

/// Sound mixed at a time, in samples.
const BLOCK: usize = 4096;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Format {
    /// Plays everywhere.
    #[default]
    Mp3,
    /// AAC in MP4: a little better at the same size.
    M4a,
    /// Loses nothing, and is large.
    Wav,
    /// Loses nothing, at about half the size.
    Flac,
    /// Vorbis.
    Ogg,
    Opus,
}

impl Format {
    /// The ones FFmpeg's libraries can write: those for macOS have no Vorbis encoder.
    pub const ALL: &[Format] = if cfg!(target_os = "macos") {
        &[Format::Mp3, Format::M4a, Format::Wav, Format::Flac, Format::Opus]
    } else {
        &[Format::Mp3, Format::M4a, Format::Wav, Format::Flac, Format::Ogg, Format::Opus]
    };

    pub fn extension(self) -> &'static str {
        match self {
            Format::Mp3 => "mp3",
            Format::M4a => "m4a",
            Format::Wav => "wav",
            Format::Flac => "flac",
            Format::Ogg => "ogg",
            Format::Opus => "opus",
        }
    }

    /// Whether what is saved is exactly what was heard: it has a depth instead of a quality.
    pub fn is_lossless(self) -> bool {
        matches!(self, Format::Wav | Format::Flac)
    }

    /// The depths it can have.
    pub fn depths(self) -> &'static [Depth] {
        match self {
            Format::Wav => &[Depth::Bits16, Depth::Bits24, Depth::Float],
            Format::Flac => &[Depth::Bits16, Depth::Bits24],
            _ => &[],
        }
    }

    /// The sample rates it can have.
    pub fn rates(self) -> &'static [u32] {
        match self {
            Format::Opus => &[48_000],
            Format::Mp3 => &[44_100, 48_000],
            _ => &[44_100, 48_000, 88_200, 96_000],
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Quality {
    Small,
    #[default]
    Balanced,
    High,
}

impl Quality {
    pub const ALL: [Quality; 3] = [Quality::Small, Quality::Balanced, Quality::High];
}

/// What a sample is saved as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Depth {
    #[default]
    Bits16,
    Bits24,
    /// 32-bit float, which also keeps what is too loud.
    Float,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExportSettings {
    pub format: Format,
    pub quality: Quality,
    pub depth: Depth,
    /// `None` is the project's own.
    pub rate: Option<u32>,
    pub mono: bool,
    /// Only what is from the first time up to the second.
    pub range: Option<(Time, Time)>,
}

impl ExportSettings {
    /// The file's sample rate: one that its format has.
    pub fn sample_rate(&self, project: &Project) -> u32 {
        let (rate, rates) = (self.rate.unwrap_or(project.rate), self.format.rates());
        if rates.contains(&rate) { rate } else { 48_000 }
    }

    /// The file's depth: one that its format has.
    pub fn sample_depth(&self) -> Depth {
        if self.format.depths().contains(&self.depth) { self.depth } else { Depth::Bits24 }
    }

    /// Bits a second of a format that loses something.
    pub fn bit_rate(&self) -> u64 {
        let [small, balanced, high] = match self.format {
            Format::Mp3 => [128, 192, 320],
            Format::M4a => [96, 160, 256],
            Format::Ogg => [96, 160, 256],
            Format::Opus => [64, 112, 192],
            Format::Wav | Format::Flac => return 0,
        };
        let stereo = match self.quality {
            Quality::Small => small,
            Quality::Balanced => balanced,
            Quality::High => high,
        };
        stereo * 1000 * if self.mono { 6 } else { 10 } / 10
    }
}

/// Writes `project` to `path`, telling `progress` how much is done (0 to 1). The file appears when it is whole: a cancelled
/// or failed export leaves nothing, and a file that was there stays.
pub fn export(project: &Arc<Project>, library: &Arc<Library>, measures: &Arc<Measures>, settings: &ExportSettings, path: &Path, cancel: &AtomicBool, progress: impl FnMut(f64)) -> Result<Outcome> {
    if project.is_empty() {
        bail!("the project is empty");
    }
    if project.sources.iter().any(|s| same_file(&s.path, path)) {
        return Err(Refused::UsedFile.into());
    }
    whole_file(path, |partial| write(project, (library, measures), settings, partial, cancel, progress))
}

fn write(project: &Arc<Project>, (library, measures): (&Arc<Library>, &Arc<Measures>), settings: &ExportSettings, path: &Path, cancel: &AtomicBool, mut progress: impl FnMut(f64)) -> Result<Outcome> {
    let (container, encoder, format) = match (settings.format, settings.sample_depth()) {
        (Format::Mp3, _) => ("mp3", "libmp3lame", sys::AV_SAMPLE_FMT_FLTP),
        (Format::M4a, _) => ("ipod", "aac", sys::AV_SAMPLE_FMT_FLTP),
        (Format::Ogg, _) => ("ogg", "libvorbis", sys::AV_SAMPLE_FMT_FLTP),
        (Format::Opus, _) => ("opus", "libopus", sys::AV_SAMPLE_FMT_FLT),
        (Format::Flac, Depth::Bits16) => ("flac", "flac", sys::AV_SAMPLE_FMT_S16),
        (Format::Flac, _) => ("flac", "flac", sys::AV_SAMPLE_FMT_S32),
        (Format::Wav, Depth::Bits16) => ("wav", "pcm_s16le", sys::AV_SAMPLE_FMT_S16),
        (Format::Wav, Depth::Bits24) => ("wav", "pcm_s24le", sys::AV_SAMPLE_FMT_S32),
        (Format::Wav, Depth::Float) => ("wav", "pcm_f32le", sys::AV_SAMPLE_FMT_FLT),
    };
    let rate = settings.sample_rate(project);
    let bits = if encoder == "flac" { if settings.sample_depth() == Depth::Bits16 { 16 } else { 24 } } else { 0 };
    let audio = AudioSettings { sample_rate: rate, bit_rate: settings.bit_rate(), channels: if settings.mono { 1 } else { 2 }, bits, quality: None };
    let mut output = Output::create(path, container)?;
    let mut writer = SoundWriter::open(encoder, format, audio, &mut output)?;
    // A single file that was cut keeps its title and artist.
    if let [only] = &project.sources[..]
        && let Err(e) = Input::open(&only.path).and_then(|input| output.copy_tags(&input))
    {
        log::debug!("the tags of {} are left out: {e}", only.path.display());
    }
    // Past 4 GB a plain WAV file can't say how long it is.
    output.begin(match container {
        "wav" => &[("rf64", "auto")],
        "ipod" => &[("movflags", "+faststart")],
        _ => &[],
    })?;

    let (from, to) = settings.range.unwrap_or((Time::ZERO, project.heard_duration()));
    let (first, last) = (project.sample_at(from), project.sample_at(to));
    let wanted = || !cancel.load(Ordering::Relaxed);
    let mut engine = Engine::exact(library.clone(), measures.clone(), &wanted);
    let mut resampler = (rate != project.rate).then(|| Resampler::new(rate));
    let mut converted = Vec::new();
    let mut save = |samples: &mut Vec<f32>, output: &mut Output| {
        if settings.mono {
            for i in 0..samples.len() / 2 {
                samples[i] = (samples[i * 2] + samples[i * 2 + 1]) / 2.0;
            }
            samples.truncate(samples.len() / 2);
        }
        if format != sys::AV_SAMPLE_FMT_FLT || settings.format == Format::Opus {
            samples.iter_mut().for_each(|s| *s = s.clamp(-1.0, 1.0));
        }
        writer.write(samples, output)
    };
    let mut at = first;
    let mut mixed = Vec::new();
    while at < last {
        if !wanted() {
            return Ok(Outcome::Cancelled);
        }
        let frames = BLOCK.min((last - at) as usize);
        mixed.resize(frames * 2, 0.0);
        match engine.render(project, at, &mut mixed) {
            Ok(()) => {}
            Err(Stopped::Unwanted) => return Ok(Outcome::Cancelled),
            Err(Stopped::Refused(why)) => return Err(why.into()),
        }
        at += frames as i64;
        match &mut resampler {
            Some(resampler) => {
                let mut frame = Frame::audio(sys::AV_SAMPLE_FMT_FLT, project.rate, frames)?;
                frame.stereo_mut().context("no room for sound")?.copy_from_slice(&mixed);
                converted.clear();
                resampler.push(&frame, &mut converted)?;
                save(&mut converted, &mut output)?;
            }
            None => save(&mut mixed, &mut output)?,
        }
        progress((at - first) as f64 / (last - first) as f64);
    }
    if let Some(resampler) = &mut resampler {
        converted.clear();
        resampler.finish(&mut converted)?;
        save(&mut converted, &mut output)?;
    }
    writer.finish(&mut output)?;
    output.finish()?;
    Ok(Outcome::Saved)
}
