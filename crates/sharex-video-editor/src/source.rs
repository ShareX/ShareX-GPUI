//! Pictures out of media files.

use crate::time::Time;
use anyhow::{Context, Result};
use image::{metadata::Orientation, ImageDecoder};
use sharex_ffmpeg::{sys, DecodeOptions, Decoder, Frame, Input, Kind, Packet, Scaler, Stream};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Going forward up to this far decodes on; further than that, looking for a key frame is quicker.
const RUN: Time = Time(crate::time::TICKS);

/// A decoded picture in a format the compositor draws: 8-bit planar YUV of any subsampling, NV12 or BGRA.
pub struct Picture {
    pub frame: Frame,
    /// When it is first shown, from the start of the video.
    pub time: Time,
}

/// A video file open for its pictures, at one place in it.
pub struct VideoSource {
    path: PathBuf,
    input: Input,
    decoder: Decoder,
    stream: Stream,
    packet: Packet,
    scaler: Scaler,
    /// The picture shown and the one after it, which says until when.
    current: Option<Arc<Picture>>,
    next: Option<Arc<Picture>>,
    /// The time of the first picture there is, once something before it was asked for: a file cut in the middle begins
    /// with what can't be decoded.
    begins: Option<Time>,
    /// The file has no more packets.
    drained: bool,
}

impl VideoSource {
    pub fn open(path: &Path, options: DecodeOptions) -> Result<Self> {
        let mut input = Input::open(path)?;
        let stream = input.best(Kind::Video).context("the file has no picture")?.clone();
        input.keep_only(&[stream.index]);
        let decoder = Decoder::open(&input, stream.index, options)?;
        Ok(Self { path: path.to_path_buf(), input, decoder, stream, packet: Packet::new()?, scaler: Scaler::default(), current: None, next: None, begins: None, drained: false })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn stream(&self) -> &Stream {
        &self.stream
    }

    /// How far it is from being able to give `time`: zero when it has it, `None` when it must seek.
    pub fn distance(&self, time: Time) -> Option<Time> {
        let time = self.lenient(time);
        // The last picture stays as long as it likes.
        if self.holds(time) {
            return Some(Time::ZERO);
        }
        let current = self.current.as_ref()?.time;
        (current <= time && time - current <= RUN).then(|| time - current)
    }

    /// A file's times are rounded to its time base (a millisecond in WebM), so a picture can say it starts a little after
    /// the frame it is: half a unit later finds it.
    fn lenient(&self, time: Time) -> Time {
        time + Time(Time::from_base(1, self.stream.time_base).0 / 2)
    }

    /// The picture shown at `time`. Before the first picture that one, after the last one the last.
    pub fn picture_at(&mut self, time: Time) -> Result<Arc<Picture>> {
        let asked = time.max(Time::ZERO);
        let time = self.lenient(asked);
        if self.distance(asked).is_none() && !self.holds(time) {
            self.seek(time)?;
        }
        while !self.holds(time) {
            let next = self.decode()?;
            if next.is_none() && self.next.is_none() {
                break;
            }
            self.current = self.next.take().or(self.current.take());
            self.next = next;
            // The first picture needs the second to know when it ends.
            if self.current.is_none() {
                self.current = self.next.take();
                self.next = self.decode()?;
            }
        }
        self.current.clone().context("the video has no pictures")
    }

    /// Whether the current picture is the one shown at `time`.
    fn holds(&self, time: Time) -> bool {
        let is_first = |current: &Picture| current.time <= self.first() || Some(current.time) == self.begins;
        match (&self.current, &self.next) {
            (Some(current), Some(next)) => (current.time <= time && time < next.time) || (time < current.time && is_first(current)),
            (Some(current), None) => self.drained && (current.time <= time || is_first(current)),
            (None, _) => false,
        }
    }

    /// The latest the first picture can start: a frame in.
    fn first(&self) -> Time {
        Time::from_seconds(self.stream.frame_rate.map_or(0.05, |r| 1.0 / r.as_f64()))
    }

    fn seek(&mut self, time: Time) -> Result<()> {
        // Some files put a key frame later than their index says: try from further back.
        for back in [0.0, 2.0, 15.0] {
            let from = (time - Time::from_seconds(back)).max(Time::ZERO);
            self.input.seek(self.stream.index, self.stream.start + from.to_base(self.stream.time_base))?;
            self.decoder.flush();
            self.drained = false;
            self.current = self.decode()?;
            self.next = if self.current.is_some() { self.decode()? } else { None };
            if from.is_zero() || self.current.as_ref().is_some_and(|c| c.time <= time) {
                break;
            }
        }
        // Nothing is before it: it is shown for what was asked, rather than looking on to the end of the file.
        self.begins = self.current.as_ref().map(|c| c.time).filter(|&begins| begins > time).or(self.begins);
        Ok(())
    }

    /// The next picture, or `None` at the end of the file.
    fn decode(&mut self) -> Result<Option<Arc<Picture>>> {
        loop {
            if let Some(frame) = self.decoder.receive()? {
                let time = match frame.timestamp() {
                    // A file without times: a frame after the last.
                    sharex_ffmpeg::NO_PTS => self.next.as_ref().or(self.current.as_ref()).map_or(Time::ZERO, |p| p.time + self.first()),
                    t => Time::from_base(t - self.stream.start, self.stream.time_base),
                };
                return Ok(Some(Arc::new(Picture { frame: self.drawable(frame)?, time })));
            }
            if self.drained {
                return Ok(None);
            }
            let more = loop {
                if !self.input.read(&mut self.packet)? {
                    break false;
                }
                if self.packet.stream() == self.stream.index {
                    break true;
                }
            };
            self.drained = !more;
            // A damaged packet costs its picture, not the video.
            if let Err(e) = self.decoder.send(more.then_some(&self.packet)) {
                log::debug!("{}: {e}", self.path.display());
                if !more {
                    return Ok(None);
                }
            }
        }
    }

    /// `frame` in a format the compositor draws.
    fn drawable(&mut self, frame: Frame) -> Result<Frame> {
        let format = match frame.format() {
            sys::AV_PIX_FMT_YUV420P | sys::AV_PIX_FMT_YUVJ420P | sys::AV_PIX_FMT_YUV422P | sys::AV_PIX_FMT_YUVJ422P | sys::AV_PIX_FMT_YUV444P
            | sys::AV_PIX_FMT_YUVJ444P | sys::AV_PIX_FMT_NV12 | sys::AV_PIX_FMT_BGRA => {
                // One stored bottom row first is turned over by the conversion.
                if frame.stride(0) > 0 {
                    return Ok(frame);
                }
                sys::AV_PIX_FMT_BGRA
            }
            // 10-bit video, without the bits an 8-bit screen doesn't show.
            sys::AV_PIX_FMT_P010LE | sys::AV_PIX_FMT_YUV420P10LE | sys::AV_PIX_FMT_YUV422P10LE | sys::AV_PIX_FMT_YUV444P10LE | sys::AV_PIX_FMT_YUV420P12LE => sys::AV_PIX_FMT_YUV420P,
            _ => sys::AV_PIX_FMT_BGRA,
        };
        Ok(self.scaler.convert(&frame, format, frame.width(), frame.height())?)
    }
}

/// An image file, upright as its camera says.
pub(crate) fn read_image(path: &Path) -> Result<image::RgbaImage> {
    let mut decoder = image::ImageReader::open(path)?.with_guessed_format()?.into_decoder()?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = image::DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(image.into_rgba8())
}

/// The size [`read_image`] gives, from the start of the file.
pub(crate) fn image_size(path: &Path) -> Result<(u32, u32)> {
    let mut decoder = image::ImageReader::open(path)?.with_guessed_format()?.into_decoder()?;
    let (width, height) = decoder.dimensions();
    Ok(match decoder.orientation().unwrap_or(Orientation::NoTransforms) {
        Orientation::Rotate90 | Orientation::Rotate270 | Orientation::Rotate90FlipH | Orientation::Rotate270FlipH => (height, width),
        _ => (width, height),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_images_size_is_that_of_the_upright_picture() {
        let path = std::env::temp_dir().join(format!("sharex-image-size-{}.jpg", std::process::id()));
        let mut jpeg = Vec::new();
        image::DynamicImage::new_rgb8(30, 20).write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg).unwrap();
        // As a phone held upright writes it: turned by its EXIF orientation, 6.
        let tiff = b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        let mut segment = vec![0xFF, 0xE1];
        segment.extend((tiff.len() as u16 + 2).to_be_bytes());
        segment.extend(tiff);
        let turned = [&jpeg[..2], &segment, &jpeg[2..]].concat();
        for (bytes, size) in [(&jpeg, (30, 20)), (&turned, (20, 30))] {
            std::fs::write(&path, bytes).unwrap();
            assert_eq!((image_size(&path).unwrap(), read_image(&path).unwrap().dimensions()), (size, size));
        }
        std::fs::remove_file(&path).unwrap();
    }
}
