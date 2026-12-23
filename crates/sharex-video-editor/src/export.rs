//! Writes a project to a file.

use crate::compositor::Compositor;
use crate::mixer::{sample_at, Mixer, RATE};
use crate::model::{Backdrop, Canvas, Clip, Project, Track, TrackKind};
use crate::time::{FrameRate, Time};
use anyhow::{bail, Context, Result};
use sharex_ffmpeg::{sys, AudioSettings, DecodeOptions, Encoder, FilterGraph, Frame, Output, VideoSettings};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Format {
    /// H.264 and AAC in MP4: plays everywhere.
    #[default]
    Mp4,
    /// H.265 and AAC in MP4: smaller, plays on newer devices.
    Hevc,
    /// VP9 and Opus in WebM.
    WebM,
    /// An animated picture without sound.
    Gif,
}

impl Format {
    pub const ALL: [Format; 4] = [Format::Mp4, Format::Hevc, Format::WebM, Format::Gif];

    pub fn extension(self) -> &'static str {
        match self {
            Format::Mp4 | Format::Hevc => "mp4",
            Format::WebM => "webm",
            Format::Gif => "gif",
        }
    }

    pub fn has_sound(self) -> bool {
        self != Format::Gif
    }

    /// Whether graphics cards encode it.
    pub fn has_hardware(self) -> bool {
        matches!(self, Format::Mp4 | Format::Hevc)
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

#[derive(Clone, Debug, PartialEq)]
pub struct ExportSettings {
    pub format: Format,
    pub quality: Quality,
    /// The height of the video; its width follows the canvas. `None` is the canvas's own size.
    pub height: Option<u32>,
    /// `None` is the canvas's own rate.
    pub rate: Option<FrameRate>,
    /// Encode on the graphics card when it can: faster, a little larger or less sharp.
    pub hardware: bool,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self { format: Format::Mp4, quality: Quality::Balanced, height: None, rate: None, hardware: false }
    }
}

impl ExportSettings {
    /// Leaves out a height or rate that is no smaller than `canvas`'s own, as after the canvas was changed.
    pub fn keep_below(&mut self, canvas: &Canvas) {
        self.height = self.height.filter(|&h| h < canvas.height);
        self.rate = self.rate.filter(|r| r.as_f64() < canvas.rate.as_f64());
    }

    /// The video's size.
    pub fn size(&self, canvas: &Canvas) -> (u32, u32) {
        match self.height {
            Some(h) if h != canvas.height => Canvas::fit_size((f64::from(canvas.width) * f64::from(h) / f64::from(canvas.height.max(1))).round() as u32, h),
            _ => Canvas::fit_size(canvas.width, canvas.height),
        }
    }

    /// The video's frame rate. A GIF counts in hundredths of a second, and players slow down anything over 50.
    pub fn frame_rate(&self, canvas: &Canvas) -> FrameRate {
        let rate = self.rate.unwrap_or(canvas.rate);
        let most = FrameRate::new(50, 1).unwrap_or(rate);
        if self.format == Format::Gif && rate.as_f64() > 50.0 { most } else { rate }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Saved,
    Cancelled,
}

/// Why an export was refused or stopped, where the window has its own words for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The project uses the file that is to be written.
    UsedFile,
    /// A file of the project is gone.
    Missing(PathBuf),
    /// A file of the project can't be read, with the reason.
    Unreadable(PathBuf, String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::UsedFile => f.write_str("the project uses this file"),
            Refused::Missing(path) => write!(f, "{} is missing", path.display()),
            Refused::Unreadable(path, reason) => write!(f, "{} can't be read: {reason}", path.display()),
        }
    }
}

impl std::error::Error for Refused {}

/// Writes `project` to `path`, telling `progress` how much is done (0 to 1). The file appears when it is whole: a cancelled
/// or failed export leaves nothing, and a file that was there stays.
pub fn export(project: &Project, settings: &ExportSettings, path: &Path, cancel: &AtomicBool, progress: impl FnMut(f64)) -> Result<Outcome> {
    if project.duration() <= Time::ZERO {
        bail!("the project is empty");
    }
    if project.media.iter().map(|m| m.path.as_path()).chain(backdrop_file(project)).any(|used| same_file(used, path)) {
        return Err(Refused::UsedFile.into());
    }
    if let Some(missing) = used_files(project).find(|f| !f.is_file()) {
        return Err(Refused::Missing(missing.to_path_buf()).into());
    }
    let partial = partial_path(path);
    let result = write(project, settings, &partial, cancel, progress);
    if matches!(result, Ok(Outcome::Saved)) {
        std::fs::rename(&partial, path).with_context(|| format!("{} can't be written", path.display())).inspect_err(|_| {
            let _ = std::fs::remove_file(&partial);
        })?;
    } else {
        let _ = std::fs::remove_file(&partial);
    }
    result
}

/// The files of the clips that are seen or heard, and of the backdrop.
fn used_files(project: &Project) -> impl Iterator<Item = &Path> {
    let used = |(track, clip): (&Track, &Clip)| {
        let media = project.media_of(clip)?;
        let seen = track.kind == TrackKind::Visual && !track.hidden;
        let heard = !track.muted && !clip.sound.muted && clip.sound.volume > 0.0 && media.has_audio;
        (seen || heard).then_some(media)
    };
    let clips = project.tracks.iter().flat_map(|t| t.clips.iter().map(move |c| (t, c))).filter_map(used);
    clips.map(|m| m.path.as_path()).chain(backdrop_file(project))
}

fn backdrop_file(project: &Project) -> Option<&Path> {
    if let Backdrop::Image { path } = &project.canvas.backdrop { Some(path) } else { None }
}

/// A file that can't be read ends the export: a video that silently lacks a part is found out too late.
fn all_read(broken: &HashMap<PathBuf, String>) -> Result<()> {
    match broken.iter().next() {
        Some((path, reason)) => Err(Refused::Unreadable(path.clone(), reason.clone()).into()),
        None => Ok(()),
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn partial_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.partial", std::process::id()));
    path.with_file_name(name)
}

fn write(project: &Project, settings: &ExportSettings, path: &Path, cancel: &AtomicBool, mut progress: impl FnMut(f64)) -> Result<Outcome> {
    let (size, rate) = (settings.size(&project.canvas), settings.frame_rate(&project.canvas));
    let end = project.duration();
    // Every picture that starts before the end.
    let frames = (rate.frame_at(end - Time(1)) + 1).max(1);
    let gif = settings.format == Format::Gif;
    let container = settings.format.extension();
    let mut output = Output::create(path, container)?;
    let (mut video, pixels) = open_video(settings, &output, size, rate)?;
    let video_stream = output.add(&video)?;
    let mut sound = if settings.format.has_sound() { Some(Sound::open(settings.format, &mut output)?) } else { None };
    output.begin(if container == "mp4" { &[("movflags", "+faststart")] } else { &[] })?;

    // One thread draws, this one encodes: each waits for the other only when it is the slower.
    std::thread::scope(|scope| {
        let (tx, rx) = mpsc::sync_channel::<Result<Frame>>(6);
        std::thread::Builder::new().name("video-editor-export".into()).stack_size(8 << 20).spawn_scoped(scope, move || {
            let mut compositor = Compositor::new(DecodeOptions::default());
            for n in 0..frames {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let frame = match &mut compositor {
                    Ok(c) => draw(c, project, rate.time_of(n), size, gif),
                    Err(e) => Err(anyhow::anyhow!("{e:#}")),
                };
                let failed = frame.is_err();
                if tx.send(frame).is_err() || failed {
                    return;
                }
            }
        })?;
        let mut encode = || -> Result<Outcome> {
            let mut palette = if gif { Some(FilterGraph::video(sys::AV_PIX_FMT_BGRA, size.0, size.1, rate.rational(), GIF_FILTERS)?) } else { None };
            let mut scaler = sharex_ffmpeg::Scaler::default();
            for n in 0..frames {
                let Ok(frame) = rx.recv() else { return Ok(Outcome::Cancelled) };
                let mut frame = frame?;
                frame.set_pts(n);
                if let Some(palette) = &mut palette {
                    palette.push(Some(&frame))?;
                    while let Some(picture) = palette.pull()? {
                        video.encode(Some(&picture), &mut output, video_stream)?;
                    }
                } else if pixels == sys::AV_PIX_FMT_NV12 {
                    video.encode(Some(&frame), &mut output, video_stream)?;
                } else {
                    let mut converted = scaler.convert(&frame, pixels, size.0, size.1)?;
                    converted.set_pts(n);
                    video.encode(Some(&converted), &mut output, video_stream)?;
                }
                if let Some(sound) = &mut sound {
                    sound.write_until(project, sample_at(rate.time_of(n + 1).min(end)), &mut output)?;
                }
                progress((n + 1) as f64 / frames as f64);
                if cancel.load(Ordering::Relaxed) {
                    return Ok(Outcome::Cancelled);
                }
            }
            if let Some(palette) = &mut palette {
                palette.push(None)?;
                while let Some(picture) = palette.pull()? {
                    video.encode(Some(&picture), &mut output, video_stream)?;
                }
            }
            video.encode(None, &mut output, video_stream)?;
            if let Some(sound) = &mut sound {
                sound.finish(&mut output)?;
            }
            Ok(Outcome::Saved)
        };
        let result = encode();
        // The other thread stops when nobody takes its pictures.
        drop(rx);
        result
    })
    .and_then(|outcome| {
        if outcome == Outcome::Saved {
            output.finish()?;
        }
        Ok(outcome)
    })
}

/// Each picture gets a palette of its own, and what doesn't change between two stays as it is.
const GIF_FILTERS: &str = "split[a][b];[a]palettegen=stats_mode=single[p];[b][p]paletteuse=new=1:dither=sierra2_4a:diff_mode=rectangle";

fn draw(compositor: &mut Compositor, project: &Project, time: Time, size: (u32, u32), bgra: bool) -> Result<Frame> {
    if !bgra {
        let mut frame = Frame::video(sys::AV_PIX_FMT_NV12, size.0, size.1)?;
        frame.set_color(sys::AVCOL_SPC_BT709, sys::AVCOL_RANGE_MPEG);
        compositor.render_nv12(project, time, &mut frame)?;
        all_read(compositor.broken())?;
        return Ok(frame);
    }
    let image = compositor.render(project, time, size)?;
    all_read(compositor.broken())?;
    let mut frame = Frame::video(sys::AV_PIX_FMT_BGRA, size.0, size.1)?;
    let (stride, row) = (frame.stride(0) as usize, size.0 as usize * 4);
    let rows = frame.plane_mut(0, size.1 as usize).context("no room for the picture")?;
    for (to, from) in rows.chunks_exact_mut(stride).zip(image.bgra.chunks_exact(row)) {
        to[..row].copy_from_slice(from);
    }
    Ok(frame)
}

/// Opens the first encoder that works for the format, the graphics card's before the software one when asked, and gives it
/// with the pixel format it takes.
fn open_video(settings: &ExportSettings, output: &Output, size: (u32, u32), rate: FrameRate) -> Result<(Encoder, sys::AVPixelFormat)> {
    let hardware: &[&str] = match settings.format {
        Format::Mp4 if cfg!(target_os = "macos") => &["h264_videotoolbox"],
        Format::Mp4 => &["h264_nvenc", "h264_amf", "h264_qsv"],
        Format::Hevc if cfg!(target_os = "macos") => &["hevc_videotoolbox"],
        Format::Hevc => &["hevc_nvenc", "hevc_amf", "hevc_qsv"],
        _ => &[],
    };
    let software = match settings.format {
        Format::Mp4 => "libx264",
        Format::Hevc => "libx265",
        Format::WebM => "libvpx-vp9",
        Format::Gif => "gif",
    };
    let names = hardware.iter().copied().filter(|_| settings.hardware).chain([software]);
    let mut last = None;
    for name in names {
        let options = encoder_options(name, settings.quality);
        let format = match name {
            "gif" => sys::AV_PIX_FMT_PAL8,
            "libx265" | "libvpx-vp9" => sys::AV_PIX_FMT_YUV420P,
            _ => sys::AV_PIX_FMT_NV12,
        };
        let video = VideoSettings {
            width: size.0,
            height: size.1,
            frame_rate: rate.rational(),
            format,
            // The hardware encoders without a constant quality get a rate that suits the picture.
            bit_rate: if name.ends_with("videotoolbox") { bit_rate(settings.quality, size, rate) } else { 0 },
            // A key frame every two seconds keeps seeking quick.
            key_interval: (rate.as_f64() * 2.0).round() as u32,
            options: &options,
        };
        match Encoder::video(name, output, &video) {
            Ok(encoder) => {
                log::info!("exporting with {name}");
                return Ok((encoder, format));
            }
            Err(e) => {
                log::debug!("{e}");
                last = Some(e);
            }
        }
    }
    Err(last.map_or_else(|| anyhow::anyhow!("no encoder"), Into::into))
}

fn bit_rate(quality: Quality, size: (u32, u32), rate: FrameRate) -> u64 {
    let bits = match quality {
        Quality::Small => 0.05,
        Quality::Balanced => 0.1,
        Quality::High => 0.2,
    };
    (f64::from(size.0) * f64::from(size.1) * rate.as_f64() * bits) as u64
}

fn encoder_options(name: &str, quality: Quality) -> Vec<(&'static str, String)> {
    let pick = |small: u32, balanced: u32, high: u32| {
        match quality {
            Quality::Small => small,
            Quality::Balanced => balanced,
            Quality::High => high,
        }
        .to_string()
    };
    match name {
        "libx264" => vec![("preset", "medium".into()), ("crf", pick(28, 22, 17))],
        "libx265" => vec![("preset", "fast".into()), ("crf", pick(31, 25, 20)), ("x265-params", "log-level=none".into())],
        // The quality alone decides (no bit rate), on as many threads as the picture's columns allow.
        "libvpx-vp9" => vec![("crf", pick(40, 32, 24)), ("b", "0".into()), ("deadline", "good".into()), ("cpu-used", "4".into()), ("row-mt", "1".into()), ("threads", "16".into())],
        "h264_nvenc" | "hevc_nvenc" => vec![("preset", "p5".into()), ("rc", "vbr".into()), ("cq", pick(32, 25, 19)), ("b", "0".into())],
        "h264_amf" | "hevc_amf" => vec![("quality", "quality".into()), ("rc", "cqp".into()), ("qp_i", pick(30, 24, 18)), ("qp_p", pick(32, 26, 20))],
        "h264_qsv" | "hevc_qsv" => vec![("preset", "slow".into()), ("global_quality", pick(31, 25, 19))],
        _ => Vec::new(),
    }
}

/// The sound half of an export.
struct Sound {
    encoder: Encoder,
    stream: usize,
    mixer: Mixer,
    /// Whether the encoder takes each channel in a plane of its own.
    planar: bool,
    /// Samples a frame has.
    size: usize,
    /// Mixed sound that doesn't fill a frame yet, and the number of its first sample.
    waiting: Vec<f32>,
    at: i64,
    mixed: i64,
}

impl Sound {
    fn open(format: Format, output: &mut Output) -> Result<Self> {
        let (name, samples, bit_rate) = if format == Format::WebM { ("libopus", sys::AV_SAMPLE_FMT_FLT, 160_000) } else { ("aac", sys::AV_SAMPLE_FMT_FLTP, 192_000) };
        let encoder = Encoder::audio(name, output, samples, AudioSettings { sample_rate: RATE, bit_rate })?;
        let stream = output.add(&encoder)?;
        let size = encoder.frame_size().unwrap_or(1024);
        Ok(Self { encoder, stream, mixer: Mixer::default(), planar: samples == sys::AV_SAMPLE_FMT_FLTP, size, waiting: Vec::new(), at: 0, mixed: 0 })
    }

    fn write_until(&mut self, project: &Project, sample: i64, output: &mut Output) -> Result<()> {
        if sample > self.mixed {
            let start = self.waiting.len();
            self.waiting.resize(start + (sample - self.mixed) as usize * 2, 0.0);
            self.mixer.mix(project, self.mixed, &mut self.waiting[start..]);
            all_read(self.mixer.broken())?;
            self.mixed = sample;
        }
        while self.waiting.len() >= self.size * 2 {
            self.write_frame(self.size, output)?;
        }
        Ok(())
    }

    fn write_frame(&mut self, samples: usize, output: &mut Output) -> Result<()> {
        let mut frame = Frame::audio(if self.planar { sys::AV_SAMPLE_FMT_FLTP } else { sys::AV_SAMPLE_FMT_FLT }, RATE, samples)?;
        if self.planar {
            frame.fill_planar(&self.waiting[..samples * 2]);
        } else {
            frame.stereo_mut().context("no room for sound")?.copy_from_slice(&self.waiting[..samples * 2]);
        }
        frame.set_pts(self.at);
        self.at += samples as i64;
        self.waiting.drain(..samples * 2);
        self.encoder.encode(Some(&frame), output, self.stream)?;
        Ok(())
    }

    fn finish(&mut self, output: &mut Output) -> Result<()> {
        // The last frame may be shorter.
        if !self.waiting.is_empty() {
            self.write_frame(self.waiting.len() / 2, output)?;
        }
        self.encoder.encode(None, output, self.stream)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A track that is neither seen nor heard needs no files.
    #[test]
    fn a_hidden_picture_may_be_missing() {
        use crate::model::{Id, Media, MediaKind};
        let mut p = Project::default();
        let media = p.add_media(Media { id: Id(0), path: "gone.png".into(), kind: MediaKind::Image, width: 16, height: 9, duration: Time::ZERO, rate: None, has_audio: false, pointer: None });
        let clip = p.new_clip(media).unwrap();
        let id = clip.id;
        let track = p.main_track().unwrap();
        p.insert(track, clip, Time::ZERO).unwrap();
        assert_eq!(used_files(&p).count(), 1);
        p.tracks.iter_mut().find(|t| t.id == track).unwrap().hidden = true;
        assert_eq!(used_files(&p).count(), 0);
        // Nor does sound turned all the way down.
        p.media[0].has_audio = true;
        assert_eq!(used_files(&p).count(), 1);
        p.clip_mut(id).unwrap().sound.volume = 0.0;
        assert_eq!(used_files(&p).count(), 0);
    }

    #[test]
    fn the_backdrop_is_not_written_over() {
        let path = sharex_test_support::temp_path("backdrop.gif");
        std::fs::write(&path, b"a picture").unwrap();
        let mut p = Project::default();
        p.canvas.backdrop = Backdrop::Image { path: path.clone() };
        p.add_content(crate::model::Content::Shape(Default::default()), Time::ZERO);
        let settings = ExportSettings { format: Format::Gif, ..Default::default() };
        let refused = export(&p, &settings, &path, &AtomicBool::new(false), |_| {});
        assert_eq!(refused.unwrap_err().downcast_ref(), Some(&Refused::UsedFile));
        assert_eq!(std::fs::read(&path).unwrap(), b"a picture");
    }
}
