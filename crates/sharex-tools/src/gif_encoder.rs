//! Writes the animated GIFs of the GIF maker and the GIF trimmer with gifski, which also encodes GIF recordings. Each
//! frame gets a palette of its own, and only what changed since the frame before it is written.
//!
//! gifski shows a frame for 20 ms at least and 5 minutes at most. To keep every delay a GIF can hold, it is given frames
//! [`STEP`] apart, so the delays it writes only count frames (it merges those that repeat the one before them), and
//! [`set_delays`] then puts the real ones in their place.

use crate::animated_gif_trimmer::frame_delays;
use anyhow::{Context, Result, ensure};
use gifski::collector::{Collector, ImgVec, RGBA8};
use image::RgbaImage;
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

/// The time between two frames as gifski sees it, in centiseconds: the least it takes.
const STEP: u16 = 2;
/// How often an encode that has nothing to report looks whether it was cancelled.
const CANCEL_POLL: Duration = Duration::from_millis(50);

/// Takes the frames of a GIF that is being written.
pub(crate) struct Frames<'a> {
    collector: Collector,
    delays: Vec<u16>,
    written: Written<'a>,
}

impl Frames<'_> {
    /// Adds a frame shown for `delay` centiseconds. `false` when the encoder has stopped and takes no more.
    pub(crate) fn add(&mut self, image: &RgbaImage, delay: u16) -> bool {
        let pixels = image.as_raw().as_chunks::<4>().0.iter().map(|&[r, g, b, a]| RGBA8::new(r, g, b, a)).collect();
        let frame = ImgVec::new(pixels, image.width() as usize, image.height() as usize);
        self.delays.push(delay);
        // gifski takes the first frame's time off every frame's and shows the last frame for that long.
        let time = self.delays.len() as f64 * f64::from(STEP) / 100.0;
        let added = self.collector.add_frame_rgba(self.delays.len() - 1, frame, time).is_ok();
        while self.written.from_encoder.try_recv().is_ok() {
            self.written.one_more();
        }
        added
    }
}

/// Counts the frames gifski is done with.
struct Written<'a> {
    from_encoder: Receiver<()>,
    count: usize,
    progress: &'a mut dyn FnMut(usize),
}

impl Written<'_> {
    fn one_more(&mut self) {
        self.count += 1;
        (self.progress)(self.count);
    }
}

/// Tells [`Written`] about every frame gifski is done with, and gifski when to stop.
struct Reporter<'a> {
    written: Sender<()>,
    stopped: &'a AtomicBool,
}

impl gifski::progress::ProgressReporter for Reporter<'_> {
    fn increase(&mut self) -> bool {
        let _ = self.written.send(());
        !self.stopped.load(Ordering::Relaxed)
    }
}

/// Writes a GIF of `width` x `height` to `file`, which must be empty and readable too. `repeat` is how many more times it
/// plays, 0 for forever, or `None` to play it once. `feed` adds the frames, and returns `false` when it was cancelled.
/// `progress` gets the number of frames done. Returns `false` when it was cancelled.
pub(crate) fn write(
    file: &File,
    (width, height): (u32, u32),
    repeat: Option<u16>,
    progress: &mut dyn FnMut(usize),
    is_cancel_requested: &dyn Fn() -> bool,
    feed: impl FnOnce(&mut Frames) -> Result<bool>,
) -> Result<bool> {
    ensure!(width.max(height) <= u16::MAX.into(), "A GIF can be at most {0} x {0} pixels.", u16::MAX);
    let (collector, encoder) = gifski::new(gifski::Settings {
        width: Some(width),
        height: Some(height),
        quality: 100,
        fast: false,
        repeat: match repeat {
            None => gifski::Repeat::Finite(0),
            Some(0) => gifski::Repeat::Infinite,
            Some(count) => gifski::Repeat::Finite(count),
        },
    })?;
    let stopped = &AtomicBool::new(false);
    let (sender, from_encoder) = mpsc::channel();
    let (fed, encoded, delays) = thread::scope(|scope| -> Result<_> {
        let encoder = thread::Builder::new().name("gif-encoder".into()).spawn_scoped(scope, move || -> Result<()> {
            let mut writer = BufWriter::new(file);
            encoder.write(&mut writer, &mut Reporter { written: sender, stopped })?;
            writer.flush()?;
            Ok(())
        })?;
        let mut frames = Frames { collector, delays: Vec::new(), written: Written { from_encoder, count: 0, progress } };
        let fed = feed(&mut frames);
        if !matches!(fed, Ok(true)) {
            stopped.store(true, Ordering::Relaxed);
        }
        let Frames { collector, delays, mut written } = frames;
        // gifski waits for more frames until it is gone.
        drop(collector);
        loop {
            match written.from_encoder.recv_timeout(CANCEL_POLL) {
                Ok(()) => written.one_more(),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if is_cancel_requested() {
                stopped.store(true, Ordering::Relaxed);
            }
        }
        Ok((fed, encoder.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)), delays))
    })?;
    // A frame that can't be made is why the encoder stopped, not the other way around.
    if !fed? || stopped.load(Ordering::Relaxed) {
        return Ok(false);
    }
    encoded.context("Unable to encode the GIF")?;
    set_delays(file, &delays)?;
    Ok(true)
}

/// Replaces the delays in the finished GIF, which count the frames each of its frames stands for, with the sum of those
/// frames' `delays`, at most the longest a GIF can hold.
fn set_delays(mut file: &File, delays: &[u16]) -> Result<()> {
    let mut data = Vec::new();
    file.seek(SeekFrom::Start(0))?;
    file.read_to_end(&mut data)?;
    let written = frame_delays(&data)?;
    let mut left = delays;
    for (index, &(offset, delay)) in written.iter().enumerate() {
        // The last one takes what is left: gifski leaves out frames at the end that change nothing visible.
        let count = if index + 1 == written.len() { left.len() } else { usize::from(delay / STEP).min(left.len()) };
        let (own, rest) = left.split_at(count);
        left = rest;
        let delay = own.iter().map(|&delay| u64::from(delay)).sum::<u64>().min(u16::MAX.into()) as u16;
        file.seek(SeekFrom::Start(offset as u64))?;
        file.write_all(&delay.to_le_bytes())?;
    }
    Ok(())
}
