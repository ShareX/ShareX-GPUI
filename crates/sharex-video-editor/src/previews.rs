//! Small pictures and sound levels of media files, for the timeline and the media list. They are made one file at a time
//! on two threads and delivered as they come.

use crate::compositor::Image;
use crate::mixer::{sample_at, sound_origin, RATE};
use crate::model::{Media, MediaKind};
use crate::source::{read_image, VideoSource};
use crate::time::Time;
use anyhow::{Context, Result};
use sharex_ffmpeg::{sys, DecodeOptions, Decoder, Input, Kind, Packet, Resampler, Scaler};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};

/// The pictures' height in pixels.
pub const PICTURE_HEIGHT: u32 = 72;
/// Sound levels a second.
pub const LEVELS: usize = 50;
/// The most pictures of one file.
const PICTURES: i64 = 240;

pub enum Preview {
    /// The picture of `path` at `index` times `step`.
    Picture { path: PathBuf, step: Time, index: usize, image: Image },
    /// The loudest sample of each fiftieth of a second, 0 to 255. Comes again, longer, while the file is read.
    Levels { path: PathBuf, levels: Arc<Vec<u8>> },
}

type Deliver = Arc<dyn Fn(Preview) + Send + Sync>;

/// The files whose previews are asked for. It is empty once the window is gone.
#[derive(Default)]
struct Asked(Mutex<HashSet<PathBuf>>);

impl Asked {
    fn files(&self) -> MutexGuard<'_, HashSet<PathBuf>> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn has(&self, path: &Path) -> bool {
        self.files().contains(path)
    }
}

/// Makes previews until it is dropped.
pub struct Previews {
    pictures: Sender<Media>,
    sound: Sender<Media>,
    asked: Arc<Asked>,
}

impl Previews {
    /// `deliver` runs on the preview threads.
    pub fn new(deliver: impl Fn(Preview) + Send + Sync + 'static) -> Self {
        let deliver: Deliver = Arc::new(deliver);
        let asked = Arc::new(Asked::default());
        let run = |name: &str, make: fn(&Media, &Deliver, &Asked) -> Result<()>| {
            let (tx, rx): (Sender<Media>, Receiver<Media>) = channel();
            let (deliver, asked) = (deliver.clone(), asked.clone());
            let started = std::thread::Builder::new().name(name.into()).stack_size(8 << 20).spawn(move || {
                for media in rx {
                    if !asked.has(&media.path) {
                        continue;
                    }
                    if let Err(e) = make(&media, &deliver, &asked) {
                        log::debug!("no preview of {}: {e:#}", media.path.display());
                    }
                }
            });
            if let Err(e) = started {
                log::error!("the {name} thread could not start: {e}");
            }
            tx
        };
        Self { pictures: run("video-editor-thumbnails", pictures), sound: run("video-editor-levels", levels), asked }
    }

    /// Asks for the previews of a file. Ask once for each.
    pub fn request(&self, media: &Media) {
        self.asked.files().insert(media.path.clone());
        if media.is_visual() {
            let _ = self.pictures.send(media.clone());
        }
        if media.has_audio {
            let _ = self.sound.send(media.clone());
        }
    }

    /// Stops making the previews of a file that isn't needed any more, so those of others don't wait for them.
    pub fn forget(&self, path: &Path) {
        self.asked.files().remove(path);
    }
}

impl Drop for Previews {
    fn drop(&mut self) {
        self.asked.files().clear();
    }
}

/// The time between two pictures of a file this long: a second, or more when that would be too many.
fn picture_step(duration: Time) -> Time {
    Time((duration.0 / PICTURES).max(crate::time::TICKS))
}

/// The order the pictures are made in: every eighth, so a long file soon has something to show along all of it, then the
/// others in one go. More rounds would only look as if the pictures were made again and again.
fn picture_order(count: i64) -> impl Iterator<Item = i64> {
    const ROUGH: i64 = 8;
    (0..count).step_by(ROUGH as usize).chain((0..count).filter(|i| i % ROUGH != 0))
}

fn pictures(media: &Media, deliver: &Deliver, asked: &Asked) -> Result<()> {
    let height = PICTURE_HEIGHT.min(media.height.max(1));
    let width = (u64::from(media.width) * u64::from(height) / u64::from(media.height.max(1))).clamp(1, 1024) as u32;
    let send = |step, index, bgra| deliver(Preview::Picture { path: media.path.clone(), step, index, image: Image { width, height, bgra } });
    if media.kind == MediaKind::Image {
        let small = image::imageops::thumbnail(&read_image(&media.path)?, width, height);
        let bgra = small.pixels().flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
        send(Time::MAX, 0, bgra);
        return Ok(());
    }
    // Two threads: the preview and the playback matter more.
    let mut source = VideoSource::open(&media.path, DecodeOptions { threads: 2, hardware: false })?;
    let turns = source.stream().rotation / 90;
    let stored = if turns % 2 == 1 { (height, width) } else { (width, height) };
    let mut scaler = Scaler::default();
    let step = picture_step(media.duration);
    let count = (media.duration.0 / step.0 + 1).max(1);
    for index in picture_order(count) {
        if !asked.has(&media.path) {
            return Ok(());
        }
        let picture = source.picture_at(Time(step.0 * index))?;
        let small = scaler.convert(&picture.frame, sys::AV_PIX_FMT_BGRA, stored.0, stored.1)?;
        let (stride, row) = (small.stride(0) as usize, stored.0 as usize * 4);
        let data = small.plane(0, stored.1 as usize).context("no picture")?;
        let tight = data.chunks_exact(stride).flat_map(|line| &line[..row]).copied().collect();
        send(step, index as usize, turned(tight, stored, turns));
    }
    Ok(())
}

/// BGRA pixels turned clockwise by quarters.
fn turned(bgra: Vec<u8>, size: (u32, u32), turns: u32) -> Vec<u8> {
    let Some(image) = image::RgbaImage::from_raw(size.0, size.1, bgra) else { return Vec::new() };
    match turns % 4 {
        1 => image::imageops::rotate90(&image).into_raw(),
        2 => image::imageops::rotate180(&image).into_raw(),
        3 => image::imageops::rotate270(&image).into_raw(),
        _ => image.into_raw(),
    }
}

fn levels(media: &Media, deliver: &Deliver, asked: &Asked) -> Result<()> {
    let mut input = Input::open(&media.path)?;
    let stream = input.best(Kind::Audio).context("no sound")?.clone();
    // How much later than the pictures the sound begins, in samples; negative when it begins before.
    let late = sample_at(Time::from_base(stream.start - sound_origin(&input, &stream), stream.time_base));
    input.keep_only(&[stream.index]);
    let mut decoder = Decoder::open(&input, stream.index, DecodeOptions { threads: 1, hardware: false })?;
    let mut resampler = Resampler::new(RATE);
    let mut packet = Packet::new()?;
    let (mut samples, mut levels): (Vec<f32>, Vec<u8>) = (Vec::new(), Vec::new());
    samples.resize(late.max(0) as usize * 2, 0.0);
    let mut early = late.min(0).unsigned_abs() as usize * 2;
    let block = RATE as usize / LEVELS * 2;
    let mut sent = 0;
    let send = |levels: &Vec<u8>| deliver(Preview::Levels { path: media.path.clone(), levels: Arc::new(levels.clone()) });
    let mut more = true;
    while more {
        if !asked.has(&media.path) {
            return Ok(());
        }
        more = input.read(&mut packet)?;
        if more && packet.stream() != stream.index {
            continue;
        }
        let _ = decoder.send(more.then_some(&packet));
        while let Some(frame) = decoder.receive()? {
            resampler.push(&frame, &mut samples)?;
        }
        let before = early.min(samples.len());
        samples.drain(..before);
        early -= before;
        let whole = samples.len() / block * block;
        levels.extend(samples[..whole].chunks_exact(block).map(|b| (b.iter().fold(0f32, |m, s| m.max(s.abs())).min(1.0) * 255.0) as u8));
        samples.drain(..whole);
        if levels.len() - sent > LEVELS * 120 {
            sent = levels.len();
            send(&levels);
        }
    }
    send(&levels);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_a_second_apart_until_there_are_too_many() {
        assert_eq!(picture_step(Time::from_seconds(10.0)), Time::from_seconds(1.0));
        assert_eq!(picture_step(Time::from_seconds(2400.0)), Time::from_seconds(10.0));
    }

    #[test]
    fn every_picture_is_made_once_in_two_sweeps() {
        for count in [1, 7, 8, 9, 241] {
            let order: Vec<i64> = picture_order(count).collect();
            let back = order.windows(2).filter(|w| w[1] < w[0]).count();
            assert!(back <= 1, "{count}: {order:?}");
            let mut all = order.clone();
            all.sort();
            assert!(all.into_iter().eq(0..count), "{count}");
        }
        assert_eq!(picture_order(20).take(4).collect::<Vec<_>>(), [0, 8, 16, 1]);
    }

    #[test]
    fn a_forgotten_file_is_left() {
        if sharex_ffmpeg::init().is_err() {
            return;
        }
        let folder = sharex_test_support::temp_dir("forgotten-preview");
        let path = folder.join("a.wav");
        // A tenth of a second of silence: 16 bits, one channel, 8000 a second.
        let data = 1600u32;
        let mut wav = b"RIFF".to_vec();
        wav.extend((36 + data).to_le_bytes());
        wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data");
        wav.extend(data.to_le_bytes());
        wav.resize(wav.len() + data as usize, 0);
        std::fs::write(&path, wav).unwrap();
        let media = crate::probe::probe(&path).unwrap();
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        let deliver: Deliver = Arc::new(move |p| {
            let _ = tx.lock().unwrap().send(p);
        });
        let asked = Asked::default();
        levels(&media, &deliver, &asked).unwrap();
        assert!(rx.try_recv().is_err(), "nobody asks for it");
        asked.files().insert(path);
        levels(&media, &deliver, &asked).unwrap();
        assert!(matches!(rx.try_recv(), Ok(Preview::Levels { .. })));
    }

    #[test]
    fn turning_moves_the_corners() {
        // Two pixels side by side, turned clockwise, stand one above the other with the left one on top.
        let pair = vec![1, 1, 1, 1, 2, 2, 2, 2];
        assert_eq!(turned(pair.clone(), (2, 1), 1), pair);
        assert_eq!(turned(pair, (2, 1), 2), [2, 2, 2, 2, 1, 1, 1, 1]);
    }
}
