//! What a file the user adds holds.

use crate::model::{Canvas, Id, Media, MediaKind, Project, TrackKind};
use crate::time::{FrameRate, Time};
use anyhow::{bail, Context, Result};
use sharex_ffmpeg::{Input, Kind, Stream};
use std::path::Path;

/// The file extensions the editor offers to open.
pub const VIDEO_EXTENSIONS: [&str; 13] = ["mp4", "mkv", "webm", "mov", "avi", "m4v", "wmv", "ts", "mts", "m2ts", "mpg", "flv", "gif"];
pub const AUDIO_EXTENSIONS: [&str; 8] = ["mp3", "wav", "m4a", "aac", "ogg", "opus", "flac", "wma"];
/// Pictures the `image` crate reads. An animated GIF is a video.
pub const IMAGE_EXTENSIONS: [&str; 8] = ["png", "jpg", "jpeg", "bmp", "webp", "tif", "tiff", "ico"];

/// Reads what the editor keeps about a file ([`Media`], without its number).
pub fn probe(path: &Path) -> Result<Media> {
    let mut media = Media {
        id: Id::default(),
        path: path.to_path_buf(),
        kind: MediaKind::Image,
        width: 0,
        height: 0,
        duration: Time::ZERO,
        rate: None,
        has_audio: false,
        pointer: None,
    };
    let extension = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if IMAGE_EXTENSIONS.contains(&extension.as_str()) {
        (media.width, media.height) = crate::source::image_size(path)?;
        return Ok(media);
    }
    let input = Input::open(path)?;
    let length = |s: &Stream| s.duration.or_else(|| input.duration());
    let audio = input.best(Kind::Audio);
    media.has_audio = audio.is_some();
    if let Some(video) = input.best(Kind::Video).filter(|v| v.width > 0 && v.height > 0) {
        media.kind = MediaKind::Video;
        (media.width, media.height) = shown_size(video);
        media.rate = video.frame_rate.and_then(usual_rate);
        media.duration = Time::from_seconds(length(video).context("the video has no length")?);
    } else if let Some(audio) = audio {
        media.kind = MediaKind::Audio;
        media.duration = Time::from_seconds(length(audio).context("the sound has no length")?);
    } else {
        bail!("the file has no picture and no sound");
    }
    if media.duration <= Time::ZERO {
        bail!("the file has no length");
    }
    Ok(media)
}

/// A video's size upright and with square pixels.
pub(crate) fn shown_size(s: &Stream) -> (u32, u32) {
    let width = (f64::from(s.width) * s.sample_aspect.as_f64()).round().clamp(1.0, 65_535.0) as u32;
    if s.rotation % 180 == 90 { (s.height, width) } else { (width, s.height) }
}

/// The rate a project takes from a video: a file whose frames come at no steady rate can claim thousands.
fn usual_rate(r: sharex_ffmpeg::Rational) -> Option<FrameRate> {
    let rate = r.as_f64();
    // A rate a hair off a whole one (29.99) is that one.
    if (rate - rate.round()).abs() < 0.02 && (1.0..=120.0).contains(&rate.round()) {
        return FrameRate::new(rate.round() as i32, 1);
    }
    FrameRate::new(r.num, r.den).filter(|f| (1.0..=120.0).contains(&f.as_f64())).or(Some(FrameRate::FPS_60))
}

impl Project {
    /// Gives a project without pictures the size and rate of its first video or image, as that is most likely what will be
    /// exported.
    pub fn adopt_canvas(&mut self, media: &Media) {
        let first = self.tracks.iter().filter(|t| t.kind == TrackKind::Visual).all(|t| t.clips.is_empty());
        if first && media.is_visual() {
            (self.canvas.width, self.canvas.height) = Canvas::fit_size(media.width, media.height);
            if let Some(rate) = media.rate {
                self.canvas.rate = rate;
            }
        }
    }
}
