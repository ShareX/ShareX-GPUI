//! GIF recording: a lossless frame cache while recording, encoded with gifski afterwards.
//!
//! During capture, [`GifWriter::try_write_bgra`] copies raw BGRA rows into a bounded
//! queue drained by a background caching thread so no encoding runs on the capture
//! loop; that thread stores each frame that differs from the one before it as an LZ4-compressed
//! delta (`CacheEncoder`). After capture stops, [`GifWriter::finish`] reads the cache once and hands the
//! frames to gifski, which gives each its own palette and writes only what changed. Progress is reported
//! `0..=100` with abort support.

use crate::VideoEncoderInfo;
use anyhow::{Context, Result, bail};
use gifski::collector::{Collector, ImgVec, RGBA8};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// gifski's quality, 1 to 100. Below 100 it also blurs small changes between frames and compresses with losses.
const QUALITY: u8 = 100;
/// The shortest time gifski shows a frame. Browsers slow down anything shorter.
const MIN_FRAME_NS: i64 = 20_000_000;
/// How often an encode that has nothing to report looks whether it was aborted.
const ABORT_POLL: Duration = Duration::from_millis(50);

struct CachedFrame {
    pixels: Vec<u8>,
    timestamp_ns: i64,
}

struct CacheThreadOutput {
    file: File,
    /// The frames in `file`, without those that repeat the one before them.
    frame_count: u64,
    /// When the last of them was captured.
    last_timestamp_ns: i64,
}

/// Captures lossless BGRA frames to a temporary delete-on-close disk cache, then encodes
/// a looping GIF when [`GifWriter::finish`] is called.
pub struct GifWriter {
    output_path: PathBuf,
    width: u16,
    height: u16,
    frame_bytes: usize,
    queue_capacity: usize,
    sender: Option<SyncSender<CachedFrame>>,
    pool: Arc<Mutex<Vec<Vec<u8>>>>,
    cache_failed: Arc<AtomicBool>,
    worker: Option<JoinHandle<Result<CacheThreadOutput>>>,
}

impl GifWriter {
    pub fn encoder_info() -> VideoEncoderInfo {
        VideoEncoderInfo {
            name: "gifski".into(),
            is_hardware_accelerated: false,
            is_gpu_surface_aware: false,
        }
    }

    pub fn new(output_path: impl Into<PathBuf>, width: u32, height: u32) -> Result<Self> {
        let output_path = output_path.into();
        if width == 0 || height == 0 {
            bail!("GIF dimensions must be non-zero.");
        }
        let width = u16::try_from(width).map_err(|_| anyhow::anyhow!("GIF dimensions exceed 65535 x 65535."))?;
        let height = u16::try_from(height).map_err(|_| anyhow::anyhow!("GIF dimensions exceed 65535 x 65535."))?;
        let frame_bytes = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .context("GIF frame byte size overflow")?;
        let queue_capacity = (64 * 1024 * 1024 / frame_bytes).clamp(1, 8);

        crate::create_parent_dir(&output_path)?;
        // The system deletes it when it is closed (`FileOptions.DeleteOnClose`), also when ShareX crashes or is ended: it can
        // be gigabytes. It is beside the GIF, as the drive with the temporary folder may not have that much room.
        let folder = output_path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let cache_file = tempfile::tempfile_in(folder).with_context(|| format!("creating GIF frame cache in {}", folder.display()))?;

        let (sender, receiver) = mpsc::sync_channel::<CachedFrame>(queue_capacity);
        let pool: Arc<Mutex<Vec<Vec<u8>>>> = Arc::new(Mutex::new(Vec::with_capacity(queue_capacity)));
        let cache_failed = Arc::new(AtomicBool::new(false));

        let worker_pool = Arc::clone(&pool);
        let worker_failed = Arc::clone(&cache_failed);
        let worker = thread::Builder::new()
            .name("sharex-gif-cache".into())
            .spawn(move || -> Result<CacheThreadOutput> {
                let res = run_cache_writer(cache_file, receiver, &worker_pool, queue_capacity);
                if res.is_err() {
                    worker_failed.store(true, Ordering::Release);
                }
                res
            })
            .context("spawning GIF frame cache thread")?;

        Ok(Self {
            output_path,
            width,
            height,
            frame_bytes,
            queue_capacity,
            sender: Some(sender),
            pool,
            cache_failed,
            worker: Some(worker),
        })
    }

    /// Enqueues a BGRA frame with row `stride` bytes at `timestamp_ns`.
    /// Returns `Ok(false)` when the bounded queue is full (caller counts a dropped frame).
    pub fn try_write_bgra(&self, bgra: &[u8], stride: usize, timestamp_ns: i64) -> Result<bool> {
        if self.cache_failed.load(Ordering::Acquire) {
            bail!("GIF frame caching failed.");
        }
        let row_bytes = (self.width as usize)
            .checked_mul(4)
            .context("BGRA row byte size overflow")?;
        if stride < row_bytes {
            bail!("BGRA stride ({stride}) is smaller than row width ({row_bytes}).");
        }
        let required = stride
            .checked_mul((self.height as usize).saturating_sub(1))
            .and_then(|n| n.checked_add(row_bytes))
            .context("BGRA slice size overflow")?;
        if bgra.len() < required {
            bail!("BGRA buffer too small: got {}, need at least {required}.", bgra.len());
        }
        let Some(sender) = &self.sender else {
            bail!("GIF writer has already finished.");
        };

        let mut pixels = self
            .pool
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop()
            .unwrap_or_else(|| vec![0u8; self.frame_bytes]);
        if pixels.len() != self.frame_bytes {
            pixels.resize(self.frame_bytes, 0);
        }
        if stride == row_bytes {
            pixels.copy_from_slice(&bgra[..self.frame_bytes]);
        } else {
            for y in 0..self.height as usize {
                let src_off = y * stride;
                let dst_off = y * row_bytes;
                pixels[dst_off..dst_off + row_bytes]
                    .copy_from_slice(&bgra[src_off..src_off + row_bytes]);
            }
        }

        match sender.try_send(CachedFrame { pixels, timestamp_ns }) {
            Ok(()) => Ok(true),
            Err(TrySendError::Full(frame)) => {
                self.return_buffer(frame.pixels);
                Ok(false)
            }
            Err(TrySendError::Disconnected(frame)) => {
                self.return_buffer(frame.pixels);
                bail!("GIF frame cache thread terminated unexpectedly.");
            }
        }
    }

    fn return_buffer(&self, buf: Vec<u8>) {
        let mut pool = self.pool.lock().unwrap_or_else(|e| e.into_inner());
        if pool.len() < self.queue_capacity {
            pool.push(buf);
        }
    }

    /// Stops caching and encodes all captured frames into the output GIF file.
    /// Reports progress in `0..=100` and aborts promptly (removing partial output and cache)
    /// whenever `aborted()` returns `true`.
    pub fn finish(
        mut self,
        duration_ns: i64,
        mut progress: impl FnMut(u8),
        aborted: impl Fn() -> bool,
    ) -> Result<()> {
        // Close channel so cache worker flushes and exits.
        self.sender.take();

        let worker_result = match self.worker.take() {
            Some(handle) => handle
                .join()
                .map_err(|_| anyhow::anyhow!("GIF cache thread panicked"))?,
            None => bail!("GIF writer already finalized."),
        };

        if aborted() {
            let _ = std::fs::remove_file(&self.output_path);
            bail!("GIF recording aborted.");
        }

        let cache = worker_result?;
        if cache.frame_count == 0 {
            let _ = std::fs::remove_file(&self.output_path);
            bail!("No video frames were captured for GIF encoding.");
        }

        progress(0);
        // Free the capture buffers before encoding starts.
        self.pool.lock().unwrap_or_else(|e| e.into_inner()).clear();

        let encoded = self.encode(cache, duration_ns, &mut progress, &aborted);
        if encoded.is_err() {
            let _ = std::fs::remove_file(&self.output_path);
        }
        encoded
    }

    /// Reads the cache on one thread and runs gifski on another (it starts more of its own), while this one reports
    /// progress and watches for an abort.
    fn encode(&self, cache: CacheThreadOutput, duration_ns: i64, progress: &mut impl FnMut(u8), aborted: &impl Fn() -> bool) -> Result<()> {
        let frame_count = cache.frame_count;
        let (collector, writer) = gifski::new(gifski::Settings {
            width: Some(self.width.into()),
            height: Some(self.height.into()),
            quality: QUALITY,
            fast: false,
            repeat: gifski::Repeat::Infinite,
        })?;
        let output = File::create(&self.output_path).with_context(|| format!("creating GIF output {}", self.output_path.display()))?;
        let cancelled = &AtomicBool::new(false);
        let (written, frames_written) = mpsc::channel();

        let (fed, encoded) = thread::scope(|scope| -> Result<_> {
            let feeder = thread::Builder::new()
                .name("sharex-gif-frames".into())
                .spawn_scoped(scope, move || self.feed(cache, duration_ns, collector, cancelled))
                .context("spawning GIF frame reader thread")?;
            let encoder = thread::Builder::new()
                .name("sharex-gif-encoder".into())
                .spawn_scoped(scope, move || -> Result<()> {
                    let mut output = BufWriter::with_capacity(256 * 1024, output);
                    writer.write(&mut output, &mut FrameReporter { written, cancelled })?;
                    output.flush()?;
                    Ok(())
                })
                .context("spawning GIF encoder thread")?;

            let (mut done, mut last_progress) = (0u64, 0u8);
            loop {
                match frames_written.recv_timeout(ABORT_POLL) {
                    Ok(()) => {
                        done += 1;
                        // 100 is for the finished file.
                        let pct = (done as u128 * 100 / frame_count as u128).min(99) as u8;
                        if pct > last_progress {
                            last_progress = pct;
                            progress(pct);
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
                if aborted() {
                    cancelled.store(true, Ordering::Relaxed);
                }
            }
            let panicked = |_| anyhow::anyhow!("GIF encoding panicked");
            Ok((feeder.join().map_err(panicked)?, encoder.join().map_err(panicked)?))
        })?;

        if cancelled.load(Ordering::Relaxed) || aborted() {
            bail!("GIF encoding aborted.");
        }
        // A cache that cannot be read ends the GIF early without an error from gifski.
        fed?;
        encoded.context("encoding the GIF")?;
        progress(100);
        Ok(())
    }

    /// Hands every cached frame to gifski, with the time it is shown at.
    fn feed(&self, cache: CacheThreadOutput, duration_ns: i64, collector: Collector, cancelled: &AtomicBool) -> Result<()> {
        let CacheThreadOutput { mut file, frame_count, last_timestamp_ns } = cache;
        file.seek(SeekFrom::Start(0))?;
        let mut reader = BufReader::with_capacity(256 * 1024, file);
        let mut decoder = CacheDecoder::new(self.frame_bytes);
        let (width, height) = (self.width as usize, self.height as usize);
        // gifski takes the first frame's time off every frame's and shows the last frame for that long.
        let last_frame_ns = duration_ns.saturating_sub(last_timestamp_ns).max(MIN_FRAME_NS);
        for index in 0..frame_count {
            if cancelled.load(Ordering::Relaxed) {
                return Ok(());
            }
            let mut pixels = vec![RGBA8::default(); width * height];
            let timestamp_ns = decoder.read_frame(&mut reader, &mut pixels)?;
            // The first frame is shown from the start, whenever it was captured.
            let shown_ns = if index == 0 { 0 } else { timestamp_ns };
            let shown_s = shown_ns.saturating_add(last_frame_ns) as f64 / 1e9;
            if collector.add_frame_rgba(index as usize, ImgVec::new(pixels, width, height), shown_s).is_err() {
                // gifski has stopped, and its own error says why.
                return Ok(());
            }
        }
        Ok(())
    }
}

/// Tells the thread in [`GifWriter::encode`] about every frame gifski is done with, and gifski about an abort.
struct FrameReporter<'a> {
    written: mpsc::Sender<()>,
    cancelled: &'a AtomicBool,
}

impl gifski::progress::ProgressReporter for FrameReporter<'_> {
    fn increase(&mut self) -> bool {
        let _ = self.written.send(());
        !self.cancelled.load(Ordering::Relaxed)
    }
}

impl Drop for GifWriter {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        // The cache file goes as `worker` closes it.
    }
}

fn run_cache_writer(
    file: File,
    receiver: mpsc::Receiver<CachedFrame>,
    pool: &Mutex<Vec<Vec<u8>>>,
    pool_limit: usize,
) -> Result<CacheThreadOutput> {
    let mut writer = BufWriter::with_capacity(512 * 1024, file);
    let mut encoder: Option<CacheEncoder> = None;
    let mut frame_count: u64 = 0;
    let mut last_timestamp_ns: i64 = 0;

    for frame in receiver {
        let encoder = encoder.get_or_insert_with(|| CacheEncoder::new(frame.pixels.len()));
        let recycled = if frame_count > 0 && frame.pixels == encoder.previous {
            // The frame before it just stays longer.
            frame.pixels
        } else {
            frame_count += 1;
            last_timestamp_ns = frame.timestamp_ns;
            encoder.encode(frame.pixels, frame.timestamp_ns, &mut writer)?
        };

        let mut guard = pool.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() < pool_limit {
            guard.push(recycled);
        }
    }

    writer.flush()?;
    let file = writer.into_inner().map_err(|e| e.into_error())?;
    Ok(CacheThreadOutput { file, frame_count, last_timestamp_ns })
}

/// Most strips a cached frame is split into; each is compressed on its own thread.
const MAX_CACHE_STRIPS: usize = 4;
/// Frames below two strips of this many pixels are compressed on the cache thread alone.
const MIN_CACHE_STRIP_PIXELS: usize = 512 * 1024;

/// Pixels `index` of `strips` covers in a frame of `pixel_count` pixels.
fn cache_strip(index: usize, strips: usize, pixel_count: usize) -> std::ops::Range<usize> {
    index * pixel_count / strips..(index + 1) * pixel_count / strips
}

/// Runs `job` on every item, on scoped threads when there is more than one.
fn run_strips<T: Send>(jobs: Vec<T>, job: impl Fn(T) + Sync) {
    if jobs.len() <= 1 {
        jobs.into_iter().for_each(job);
        return;
    }
    let job = &job;
    thread::scope(|scope| {
        let mut jobs = jobs.into_iter();
        let first = jobs.next();
        for item in jobs {
            scope.spawn(move || job(item));
        }
        if let Some(item) = first {
            job(item);
        }
    });
}

/// Frame cache encoder (#719). Each frame is XORed with the previous one, so unchanged pixels
/// become zeros, packed to BGR (recordings are opaque; alpha is restored as 255 on read), and
/// compressed with LZ4 in up to [`MAX_CACHE_STRIPS`] strips at once. C# uses Deflate
/// (`CompressionLevel.Fastest`) here, but on 4K frames it runs at about 100 MB/s on one core,
/// far below the 1 GB/s a 30 fps 4K capture produces.
///
/// A record is the timestamp (`i64`), the body length (`u64`) and the body: the strip count
/// (`u8`), each strip's compressed length (`u32`), then the strips' LZ4 blocks.
struct CacheEncoder {
    /// The previous BGRA frame (zeros before the first frame).
    previous: Vec<u8>,
    packed: Vec<u8>,
    /// Each strip's LZ4 block, sized for the worst case, and its length.
    encoded: Vec<(Vec<u8>, usize)>,
}

impl CacheEncoder {
    fn new(frame_bytes: usize) -> Self {
        let pixel_count = frame_bytes / 4;
        let cores = thread::available_parallelism().map_or(1, |n| n.get());
        let strips = (pixel_count / MIN_CACHE_STRIP_PIXELS).clamp(1, MAX_CACHE_STRIPS.min(cores));
        let encoded = (0..strips)
            .map(|i| {
                let packed_len = cache_strip(i, strips, pixel_count).len() * 3;
                (vec![0; lz4_flex::block::get_maximum_output_size(packed_len)], 0)
            })
            .collect();
        Self {
            previous: vec![0; frame_bytes],
            packed: vec![0; pixel_count * 3],
            encoded,
        }
    }

    /// Writes `pixels` (tightly packed BGRA of the size given to [`CacheEncoder::new`]) as one
    /// record to `out` and keeps it as the next frame's reference. Returns the replaced reference
    /// buffer for reuse.
    fn encode<W: Write>(&mut self, pixels: Vec<u8>, timestamp_ns: i64, out: &mut W) -> Result<Vec<u8>> {
        debug_assert_eq!(pixels.len(), self.previous.len());
        let strips = self.encoded.len();
        let pixel_count = pixels.len() / 4;
        let mut jobs = Vec::with_capacity(strips);
        let (mut current, mut previous) = (&pixels[..], &self.previous[..]);
        let mut packed = &mut self.packed[..];
        for (index, encoded) in self.encoded.iter_mut().enumerate() {
            let count = cache_strip(index, strips, pixel_count).len();
            let (c, rest) = current.split_at(count * 4);
            current = rest;
            let (p, rest) = previous.split_at(count * 4);
            previous = rest;
            let (k, rest) = std::mem::take(&mut packed).split_at_mut(count * 3);
            packed = rest;
            jobs.push((c, p, k, encoded));
        }
        run_strips(jobs, |(current, previous, packed, (encoded, encoded_len))| {
            let (current, _) = current.as_chunks::<4>();
            let (previous, _) = previous.as_chunks::<4>();
            let (delta, _) = packed.as_chunks_mut::<3>();
            for ((d, c), p) in delta.iter_mut().zip(current).zip(previous) {
                *d = [c[0] ^ p[0], c[1] ^ p[1], c[2] ^ p[2]];
            }
            // `encoded` is sized for the worst case, so compression cannot run out of room.
            *encoded_len = lz4_flex::block::compress_into(packed, encoded)
                .expect("LZ4 output buffer is sized for the worst case");
        });

        let body_len = 1 + 4 * strips + self.encoded.iter().map(|(_, len)| len).sum::<usize>();
        out.write_all(&timestamp_ns.to_le_bytes())?;
        out.write_all(&(body_len as u64).to_le_bytes())?;
        out.write_all(&[strips as u8])?;
        for (_, len) in &self.encoded {
            out.write_all(&(*len as u32).to_le_bytes())?;
        }
        for (encoded, len) in &self.encoded {
            out.write_all(&encoded[..*len])?;
        }
        Ok(std::mem::replace(&mut self.previous, pixels))
    }
}

/// Reads records written by [`CacheEncoder`], in order from the first frame.
struct CacheDecoder {
    /// The previous frame, packed BGR.
    previous: Vec<u8>,
    packed: Vec<u8>,
    compressed: Vec<u8>,
}

impl CacheDecoder {
    fn new(frame_bytes: usize) -> Self {
        let packed_len = frame_bytes / 4 * 3;
        Self {
            previous: vec![0; packed_len],
            packed: vec![0; packed_len],
            compressed: Vec::new(),
        }
    }

    /// Reads the next frame into `dst` (opaque) and returns its timestamp.
    fn read_frame<R: Read>(&mut self, reader: &mut R, dst: &mut [RGBA8]) -> Result<i64> {
        let pixel_count = self.packed.len() / 3;
        if dst.len() != pixel_count {
            bail!("GIF frame cache holds {pixel_count} pixels, expected {}.", dst.len());
        }
        let mut header = [0u8; 16];
        reader.read_exact(&mut header)?;
        let timestamp_ns = i64::from_le_bytes(header[0..8].try_into().unwrap());
        let body_len_u64 = u64::from_le_bytes(header[8..16].try_into().unwrap());
        // Each strip's block is at most its worst-case LZ4 size, a little over its packed size.
        let max_body_len = 1
            + MAX_CACHE_STRIPS * (4 + 64)
            + lz4_flex::block::get_maximum_output_size(self.packed.len());
        let body_len = usize::try_from(body_len_u64)
            .ok()
            .filter(|&len| len <= max_body_len)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Corrupted GIF frame cache: record length {body_len_u64} exceeds limit {max_body_len}."
                )
            })?;
        self.compressed.resize(body_len, 0);
        reader.read_exact(&mut self.compressed)?;

        let strips = *self.compressed.first().context("Corrupted GIF frame cache: empty record.")? as usize;
        if strips == 0 || strips > MAX_CACHE_STRIPS || strips > pixel_count {
            bail!("Corrupted GIF frame cache: {strips} strips.");
        }
        let (lengths, mut data) = self.compressed[1..]
            .split_at_checked(4 * strips)
            .context("Corrupted GIF frame cache: truncated record.")?;
        let mut jobs = Vec::with_capacity(strips);
        let (mut packed, mut previous, mut out) = (&mut self.packed[..], &mut self.previous[..], dst);
        for (index, length) in lengths.as_chunks::<4>().0.iter().enumerate() {
            let length = u32::from_le_bytes(*length) as usize;
            let count = cache_strip(index, strips, pixel_count).len();
            let (block, rest) = data
                .split_at_checked(length)
                .context("Corrupted GIF frame cache: truncated strip.")?;
            data = rest;
            let (k, rest) = std::mem::take(&mut packed).split_at_mut(count * 3);
            packed = rest;
            let (p, rest) = std::mem::take(&mut previous).split_at_mut(count * 3);
            previous = rest;
            let (o, rest) = std::mem::take(&mut out).split_at_mut(count);
            out = rest;
            jobs.push((block, k, p, o));
        }
        if !data.is_empty() {
            bail!("Corrupted GIF frame cache: {} bytes after the last strip.", data.len());
        }
        let failed = AtomicBool::new(false);
        run_strips(jobs, |(block, packed, previous, out)| {
            if !matches!(lz4_flex::block::decompress_into(block, packed), Ok(n) if n == packed.len()) {
                failed.store(true, Ordering::Relaxed);
                return;
            }
            let (delta, _) = packed.as_chunks::<3>();
            let (previous, _) = previous.as_chunks_mut::<3>();
            for ((o, p), d) in out.iter_mut().zip(previous.iter_mut()).zip(delta) {
                *p = [p[0] ^ d[0], p[1] ^ d[1], p[2] ^ d[2]];
                *o = RGBA8::new(p[2], p[1], p[0], 255);
            }
        });
        if failed.into_inner() {
            bail!("Corrupted GIF frame cache: a strip does not decode to its size.");
        }
        Ok(timestamp_ns)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new folder under the temp folder for one test, named after `label`.
    fn test_dir(label: &str) -> std::path::PathBuf {
        sharex_test_support::temp_path(format!("gif-{label}"))
    }

    fn solid_bgra(width: u32, height: u32, stride: usize, b: u8, g: u8, r: u8, a: u8) -> Vec<u8> {
        let mut buf = vec![0xAAu8; stride * height as usize];
        for y in 0..height as usize {
            for x in 0..width as usize {
                let off = y * stride + x * 4;
                buf[off] = b;
                buf[off + 1] = g;
                buf[off + 2] = r;
                buf[off + 3] = a;
            }
        }
        buf
    }

    struct DecodedFrame {
        width: u16,
        height: u16,
        delay_cs: u16,
        /// The composed canvas after this frame, RGB.
        canvas: Vec<[u8; 3]>,
    }

    /// Decodes with the `gif` crate and composes the frames as a viewer does.
    fn decode(path: &Path) -> (u16, u16, Vec<DecodedFrame>) {
        let mut options = gif::DecodeOptions::new();
        options.set_color_output(gif::ColorOutput::RGBA);
        let mut decoder = options.read_info(BufReader::new(File::open(path).unwrap())).unwrap();
        let (w, h) = (decoder.width(), decoder.height());
        let mut canvas = vec![[0u8; 3]; w as usize * h as usize];
        let mut frames = Vec::new();
        while let Some(f) = decoder.read_next_frame().unwrap() {
            assert_eq!(f.dispose, gif::DisposalMethod::Keep);
            for (i, px) in f.buffer.as_chunks::<4>().0.iter().enumerate() {
                if px[3] > 0 {
                    let (x, y) = (i % f.width as usize, i / f.width as usize);
                    canvas[(f.top as usize + y) * w as usize + f.left as usize + x] = [px[0], px[1], px[2]];
                }
            }
            frames.push(DecodedFrame { width: f.width, height: f.height, delay_cs: f.delay, canvas: canvas.clone() });
        }
        assert_eq!(decoder.repeat(), gif::Repeat::Infinite);
        (w, h, frames)
    }

    /// The mean difference per channel.
    fn mean_error(got: &[[u8; 3]], want: &[[u8; 3]]) -> f64 {
        assert_eq!(got.len(), want.len());
        let total: u64 = got.iter().flatten().zip(want.iter().flatten()).map(|(a, b)| a.abs_diff(*b) as u64).sum();
        total as f64 / (got.len() * 3) as f64
    }

    fn folder_is_empty(dir: &Path) -> bool {
        std::fs::read_dir(dir).unwrap().next().is_none()
    }

    #[test]
    fn encodes_variable_delays_deduplicates_and_reports_progress() {
        let dir = test_dir("test");
        let output = dir.join("recorded.gif");
        let (w, h) = (16, 12);
        // Include stride padding (72 bytes vs 64 bytes per row).
        let stride = (w as usize) * 4 + 8;

        let writer = GifWriter::new(&output, w, h).unwrap();
        let red = solid_bgra(w, h, stride, 0, 0, 255, 0); // alpha=0 must become opaque 255
        let green = solid_bgra(w, h, stride, 0, 255, 0, 128);
        let blue = solid_bgra(w, h, stride, 255, 0, 0, 255);

        assert!(writer.try_write_bgra(&red, stride, 0).unwrap());
        // The same picture again only keeps the first one longer.
        assert!(writer.try_write_bgra(&red, stride, 50_000_000).unwrap());
        assert!(writer.try_write_bgra(&green, stride, 120_000_000).unwrap());
        // Shown for 2 ms, which becomes the shortest time there is.
        assert!(writer.try_write_bgra(&blue, stride, 122_000_000).unwrap());

        let mut progress = Vec::new();
        writer.finish(300_000_000, |p| progress.push(p), || false).unwrap();
        assert_eq!((progress.first(), progress.last()), (Some(&0), Some(&100)));
        assert!(progress.windows(2).all(|w| w[0] < w[1]), "progress rises: {progress:?}");

        // Only the GIF is left, not the cache.
        let remaining: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(remaining, ["recorded.gif"]);

        let (_, _, frames) = decode(&output);
        assert_eq!(frames.iter().map(|f| f.delay_cs).collect::<Vec<_>>(), [12, 2, 16]);
        for (frame, want) in frames.iter().zip([[255, 0, 0], [0, 255, 0], [0, 0, 255]]) {
            assert_eq!(frame.canvas, vec![want; (w * h) as usize]);
        }
    }

    /// A BGRA frame with a gradient (well over 256 colors), a flat panel and an optional box.
    fn scene(w: u32, h: u32, boxes: &[(usize, usize, usize, [u8; 3])]) -> Vec<u8> {
        let (w, h) = (w as usize, h as usize);
        let mut px = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let rgb = if x >= w / 2 {
                    [240, 240, 236]
                } else {
                    [(x * 255 / w) as u8, (y * 255 / h) as u8, ((x * 7 + y * 3) % 256) as u8]
                };
                px[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&[rgb[2], rgb[1], rgb[0], 255]);
            }
        }
        for &(bx, by, size, rgb) in boxes {
            for y in by..by + size {
                for x in bx..bx + size {
                    px[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&[rgb[2], rgb[1], rgb[0], 255]);
                }
            }
        }
        px
    }

    fn rgba(bgra: &[u8]) -> Vec<RGBA8> {
        bgra.as_chunks::<4>().0.iter().map(|p| RGBA8::new(p[2], p[1], p[0], p[3])).collect()
    }

    fn source_rgb(bgra: &[u8]) -> Vec<[u8; 3]> {
        bgra.as_chunks::<4>().0.iter().map(|p| [p[2], p[1], p[0]]).collect()
    }

    fn encode(dir: &Path, w: u32, h: u32, frames: &[(Vec<u8>, i64)], duration_ns: i64) -> (PathBuf, Vec<u8>) {
        let output = dir.join("out.gif");
        let writer = GifWriter::new(&output, w, h).unwrap();
        for (bgra, ts) in frames {
            while !writer.try_write_bgra(bgra, w as usize * 4, *ts).unwrap() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        let mut progress = Vec::new();
        writer.finish(duration_ns, |p| progress.push(p), || false).unwrap();
        (output, progress)
    }

    #[test]
    fn keeps_the_colours_and_order_of_the_frames() {
        let dir = test_dir("rt");
        let (w, h) = (96u32, 64u32);
        let frames: Vec<(Vec<u8>, i64)> =
            (0..20).map(|i| (scene(w, h, &[(48 + i * 2, 10 + i, 8, [220, 30, 30])]), i as i64 * 100_000_000)).collect();
        let (output, progress) = encode(&dir, w, h, &frames, 2_000_000_000);
        assert_eq!((progress.first(), progress.last()), (Some(&0), Some(&100)));
        assert!(progress.len() > 10 && progress.windows(2).all(|p| p[0] < p[1]), "progress rises: {progress:?}");

        let (dw, dh, decoded) = decode(&output);
        assert_eq!((dw, dh), (w as u16, h as u16));
        assert_eq!(decoded.len(), frames.len());
        for (i, (frame, (bgra, _))) in decoded.iter().zip(&frames).enumerate() {
            assert_eq!(frame.delay_cs, 10);
            let error = mean_error(&frame.canvas, &source_rgb(bgra));
            assert!(error <= 4.0, "frame {i} mean channel error {error}");
        }
        // Later frames hold only the part that changed. gifski writes the last one whole.
        for frame in &decoded[1..decoded.len() - 1] {
            assert!((frame.width as u32) * (frame.height as u32) < w * h, "{}x{}", frame.width, frame.height);
        }
    }

    #[test]
    fn repeated_frames_are_not_cached() {
        let (sender, receiver) = mpsc::channel();
        for (value, timestamp_ns) in [(1u8, 0), (1, 10), (2, 20), (2, 30), (1, 40), (1, 50)] {
            sender.send(CachedFrame { pixels: vec![value; 4 * 6], timestamp_ns }).unwrap();
        }
        drop(sender);
        let mut cache = run_cache_writer(tempfile::tempfile().unwrap(), receiver, &Mutex::new(Vec::new()), 1).unwrap();
        assert_eq!((cache.frame_count, cache.last_timestamp_ns), (3, 40));
        cache.file.seek(SeekFrom::Start(0)).unwrap();
        let (mut decoder, mut pixels) = (CacheDecoder::new(4 * 6), vec![RGBA8::default(); 6]);
        for (value, timestamp_ns) in [(1u8, 0), (2, 20), (1, 40)] {
            assert_eq!(decoder.read_frame(&mut cache.file, &mut pixels).unwrap(), timestamp_ns);
            assert_eq!(pixels, [RGBA8::new(value, value, value, 255); 6]);
        }
    }

    #[test]
    fn a_still_end_is_shown_until_the_recording_stopped() {
        let dir = test_dir("dup");
        let (w, h) = (64u32, 48u32);
        let a = scene(w, h, &[]);
        let b = scene(w, h, &[(40, 20, 4, [0, 90, 200])]);
        let frames = vec![(a.clone(), 0), (a.clone(), 100_000_000), (a, 200_000_000), (b.clone(), 300_000_000), (b, 400_000_000)];
        let (output, _) = encode(&dir, w, h, &frames, 550_000_000);
        let (_, _, decoded) = decode(&output);
        assert_eq!(decoded.iter().map(|f| f.delay_cs).collect::<Vec<_>>(), [30, 25]);
    }

    #[test]
    fn abort_removes_cache_and_output_file() {
        let dir = test_dir("abort");
        let output = dir.join("aborted.gif");
        let writer = GifWriter::new(&output, 8, 8).unwrap();
        let frame = solid_bgra(8, 8, 32, 10, 20, 30, 255);
        assert!(writer.try_write_bgra(&frame, 32, 0).unwrap());

        let res = writer.finish(100_000_000, |_| {}, || true);
        assert!(res.is_err());
        assert!(!output.exists(), "aborted GIF must not leave an output file");
        assert!(folder_is_empty(&dir), "aborted GIF must delete its frame cache");
    }

    #[test]
    fn abort_during_encoding_stops_and_removes_partial_output() {
        let dir = test_dir("abort-mid");
        let output = dir.join("aborted.gif");
        let writer = GifWriter::new(&output, 16, 16).unwrap();
        let frames = 200u8;
        for i in 0..frames {
            // Every frame differs, so each one is encoded.
            let frame = solid_bgra(16, 16, 64, i, 255 - i, 128, 255);
            while !writer.try_write_bgra(&frame, 64, i as i64 * 50_000_000).unwrap() {
                std::thread::sleep(Duration::from_millis(1));
            }
        }

        // Raised from the progress callback once the output file exists, as the recording manager does from another thread.
        let cancel = AtomicBool::new(false);
        let mut last_progress = 0;
        let res = writer.finish(
            frames as i64 * 50_000_000,
            |pct| {
                last_progress = pct;
                if pct >= 10 {
                    assert!(output.exists(), "the GIF is being written");
                    cancel.store(true, Ordering::SeqCst);
                }
            },
            || cancel.load(Ordering::SeqCst),
        );
        let err = res.expect_err("a cancelled encode returns an error");
        assert!(err.to_string().contains("aborted"), "{err:#}");
        assert!((10..100).contains(&last_progress), "stopped part way, at {last_progress}%");
        assert!(folder_is_empty(&dir), "a cancelled encode deletes its partial GIF and its frame cache");
    }

    #[test]
    fn a_cache_that_cannot_be_read_is_an_error() {
        let dir = test_dir("broken-cache");
        let output = dir.join("broken.gif");
        let writer = GifWriter::new(&output, 8, 8).unwrap();
        let mut file = tempfile::tempfile().unwrap();
        CacheEncoder::new(8 * 8 * 4).encode(vec![7; 8 * 8 * 4], 0, &mut file).unwrap();
        // It says it holds one more frame than it does.
        let cache = CacheThreadOutput { file, frame_count: 2, last_timestamp_ns: 10_000_000 };
        assert!(writer.encode(cache, 20_000_000, &mut |pct| assert!(pct < 100), &|| false).is_err());
    }

    #[test]
    fn drop_without_finish_deletes_cache() {
        let dir = test_dir("drop");
        let output = dir.join("dropped.gif");
        {
            let writer = GifWriter::new(&output, 8, 8).unwrap();
            let frame = solid_bgra(8, 8, 32, 1, 2, 3, 255);
            assert!(writer.try_write_bgra(&frame, 32, 0).unwrap());
        }
        assert!(folder_is_empty(&dir), "dropping GifWriter must delete temp cache");
    }

    #[test]
    fn cache_codec_round_trips_changed_unchanged_and_noisy_frames() {
        // A small frame is one strip; 1100 x 1000 splits into strips compressed on several threads.
        for (w, h) in [(37usize, 11usize), (1100, 1000)] {
            let mut state = 0x1234_5678_9ABC_DEF1u64;
            let mut noise = move || {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as u8
            };
            let flat: Vec<u8> = (0..w * h).flat_map(|_| [10, 20, 30, 255]).collect();
            let mut changed = flat.clone();
            changed[4 * 100..4 * 103].copy_from_slice(&[1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255]);
            let last = changed.len() - 4;
            changed[last..].copy_from_slice(&[200, 201, 202, 255]);
            let noisy: Vec<u8> = (0..w * h).flat_map(|_| [noise(), noise(), noise(), 255]).collect();
            let frames = [flat.clone(), flat.clone(), changed, noisy.clone(), noisy, flat];

            let mut encoder = CacheEncoder::new(w * h * 4);
            if w * h >= 2 * MIN_CACHE_STRIP_PIXELS && thread::available_parallelism().map_or(1, |n| n.get()) > 1 {
                assert!(encoder.encoded.len() > 1, "a large frame is split into strips");
            }
            let mut file = Vec::new();
            for (i, frame) in frames.iter().enumerate() {
                let before = file.len();
                let recycled = encoder.encode(frame.clone(), i as i64 * 7, &mut file).unwrap();
                assert_eq!(recycled.len(), w * h * 4, "the replaced reference is a whole frame buffer");
                if i == 1 || i == 4 {
                    // LZ4 spends a byte per 255 repeated bytes, so zeros shrink about 250 times.
                    assert!(file.len() - before < w * h * 3 / 200 + 64, "an unchanged frame compresses to almost nothing");
                }
            }

            let mut decoder = CacheDecoder::new(w * h * 4);
            let mut reader = std::io::Cursor::new(file);
            let mut dst = vec![RGBA8::default(); w * h];
            for (i, frame) in frames.iter().enumerate() {
                assert_eq!(decoder.read_frame(&mut reader, &mut dst).unwrap(), i as i64 * 7);
                assert!(dst == rgba(frame), "{w} x {h} frame {i} round-trips");
            }
            assert!(decoder.read_frame(&mut reader, &mut dst).is_err(), "no frame past the end");
        }
    }

    #[test]
    fn rejects_zero_oversized_empty_and_mismatched_inputs() {
        let dir = test_dir("err");
        let output = dir.join("err.gif");

        assert!(GifWriter::new(&output, 0, 16).is_err());
        assert!(GifWriter::new(&output, 16, 0).is_err());
        assert!(GifWriter::new(&output, 65_536, 16).is_err());
        assert!(GifWriter::new(&output, 16, 65_536).is_err());

        // Zero frames captured returns an error and leaves no output or cache file.
        let writer = GifWriter::new(&output, 8, 8).unwrap();
        // Undersized stride and undersized buffer are rejected without panicking.
        let tiny = vec![0u8; 16];
        assert!(writer.try_write_bgra(&tiny, 16, 0).is_err());
        assert!(writer.try_write_bgra(&tiny, 32, 0).is_err());
        assert!(writer.finish(100_000_000, |_| {}, || false).is_err());
        assert!(!output.exists());
        assert!(folder_is_empty(&dir), "zero-frame failure must delete temp cache");
    }

    #[test]
    fn encodes_odd_and_tiny_sizes() {
        let dir = test_dir("odd");
        for (w, h) in [(1u32, 1u32), (1, 9), (9, 1), (2, 2), (13, 17)] {
            let folder = dir.join(format!("{w}x{h}"));
            let a = solid_bgra(w, h, w as usize * 4, 40, 80, 120, 0);
            let mut b = a.clone();
            let last = b.len() - 4;
            b[last..last + 3].copy_from_slice(&[50, 10, 200]);
            let mut c = a.clone();
            c[..3].copy_from_slice(&[90, 220, 10]);
            for count in 1..=3 {
                let frames: Vec<_> = [&a, &b, &c][..count].iter().enumerate().map(|(i, f)| (f.to_vec(), i as i64 * 100_000_000)).collect();
                let (output, _) = encode(&folder, w, h, &frames, count as i64 * 100_000_000 + 50_000_000);
                let (dw, dh, decoded) = decode(&output);
                assert_eq!((dw as u32, dh as u32, decoded.len()), (w, h, count));
                assert_eq!(decoded.last().unwrap().delay_cs, 15);
                for (frame, (bgra, _)) in decoded.iter().zip(&frames) {
                    assert!(mean_error(&frame.canvas, &source_rgb(bgra)) <= 1.0, "{w}x{h}: {:?}", frame.canvas);
                }
            }
        }
    }

    #[test]
    fn delays_do_not_drift() {
        let dir = test_dir("delay");
        let (w, h) = (8u32, 8u32);
        // 15 FPS over a second must sum to exactly 100 cs.
        let frames: Vec<(Vec<u8>, i64)> = (0..15)
            .map(|i| {
                let c = (i * 15) as u8;
                (solid_bgra(w, h, w as usize * 4, c, c, c, 255), (i as i64) * 1_000_000_000 / 15)
            })
            .collect();
        let (output, _) = encode(&dir, w, h, &frames, 1_000_000_000);
        let (_, _, decoded) = decode(&output);
        let delays: Vec<u16> = decoded.iter().map(|f| f.delay_cs).collect();
        assert_eq!(delays, [7, 6, 7, 7, 6, 7, 7, 6, 7, 7, 6, 7, 7, 6, 7]);
    }

    #[test]
    fn corrupted_cache_length_or_data_returns_error_without_allocating() {
        let mut bad = Vec::new();
        bad.extend_from_slice(&0i64.to_le_bytes());
        bad.extend_from_slice(&u64::MAX.to_le_bytes());
        let mut reader = std::io::Cursor::new(bad);
        let mut decoder = CacheDecoder::new(64);
        let mut dst = vec![RGBA8::default(); 16];
        assert!(decoder.read_frame(&mut reader, &mut dst).is_err());
        assert!(decoder.compressed.is_empty());

        // Records whose strips decode to the wrong size, or whose lengths or strip count do not
        // add up, are rejected too.
        let record = |strips: u8, lengths: &[u32], data: &[u8]| {
            let mut body = vec![strips];
            for length in lengths {
                body.extend_from_slice(&length.to_le_bytes());
            }
            body.extend_from_slice(data);
            let mut bytes = 0i64.to_le_bytes().to_vec();
            bytes.extend_from_slice(&(body.len() as u64).to_le_bytes());
            bytes.extend_from_slice(&body);
            bytes
        };
        let short = lz4_flex::block::compress(&[0u8; 10]);
        let whole = lz4_flex::block::compress(&[0u8; 48]);
        let bad_records = [
            record(1, &[short.len() as u32], &short),
            record(1, &[whole.len() as u32 + 1], &whole),
            record(1, &[whole.len() as u32 - 1], &whole),
            record(0, &[], &whole),
            record(MAX_CACHE_STRIPS as u8 + 1, &[0; MAX_CACHE_STRIPS + 1], &[]),
        ];
        for bytes in bad_records {
            let mut reader = std::io::Cursor::new(bytes);
            assert!(CacheDecoder::new(64).read_frame(&mut reader, &mut dst).is_err());
        }
        let mut reader = std::io::Cursor::new(record(1, &[whole.len() as u32], &whole));
        CacheDecoder::new(64).read_frame(&mut reader, &mut dst).unwrap();
        assert_eq!(dst, [RGBA8::new(0, 0, 0, 255); 16], "a well-formed record decodes");
    }

    #[test]
    fn return_buffer_respects_queue_capacity() {
        let dir = test_dir("pool");
        let output = dir.join("pool.gif");
        // 3840x2160 frame_bytes = 33_177_600 -> queue_capacity = 64 MiB / 31.6 MiB = 2.
        let writer = GifWriter::new(&output, 3840, 2160).unwrap();
        assert_eq!(writer.queue_capacity, 2);
        for _ in 0..6 {
            writer.return_buffer(Vec::new());
        }
        assert_eq!(writer.pool.lock().unwrap().len(), 2);
        drop(writer);
    }
}

/// Release-build size and speed harness (`cargo test --release -p sharex-record gif_bench -- --ignored --nocapture`).
/// Writes to `SHAREX_GIF_BENCH_DIR` (or the temp directory) and prints seconds and bytes per frame.
#[cfg(test)]
mod bench {
    use super::*;
    use std::time::Instant;

    /// A synthetic desktop: a gradient wallpaper (thousands of colors), flat windows with text-like stripes and a taskbar.
    fn desktop(width: u32, height: u32) -> Vec<u8> {
        let (w, h) = (width as usize, height as usize);
        let mut px = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let o = (y * w + x) * 4;
                // Photo-like grain: a deterministic hash adds up to +-12 per channel.
                let n = ((x as u32).wrapping_mul(73_856_093) ^ (y as u32).wrapping_mul(19_349_663)).wrapping_mul(2_654_435_761);
                let g = |shift: u32| ((n >> shift) & 31) as usize;
                px[o] = (28 + (x * 160) / w + g(3)).min(255) as u8;
                px[o + 1] = (48 + (y * 120) / h + g(11)).min(255) as u8;
                px[o + 2] = (78 + ((x + y) * 100) / (w + h) + g(19)).min(255) as u8;
                px[o + 3] = 255;
            }
        }
        let mut rect = |x0: usize, y0: usize, rw: usize, rh: usize, c: [u8; 4], stripes: bool| {
            for y in y0..(y0 + rh).min(h) {
                for x in x0..(x0 + rw).min(w) {
                    let o = (y * w + x) * 4;
                    let text = stripes && (y - y0) % 24 < 2 && (x - x0) % 9 < 6 && y > y0 + 40;
                    let c = if text { [30, 30, 30, 255] } else { c };
                    px[o..o + 4].copy_from_slice(&c);
                }
            }
        };
        rect(w / 10, h / 10, w / 2, h / 2, [245, 245, 245, 255], true);
        rect(w / 10, h / 10, w / 2, 36, [200, 120, 40, 255], false);
        rect(w / 2, h / 3, w / 3, h / 2, [32, 32, 36, 255], true);
        rect(0, h - 48, w, 48, [20, 22, 28, 255], false);
        px
    }

    fn run(width: u32, height: u32, frames: usize) {
        let dir = std::env::var_os("SHAREX_GIF_BENCH_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join(format!("sharex-gif-bench-{}", uuid::Uuid::new_v4().simple()));
        let output = dir.join(format!("bench-{width}x{height}.gif"));
        let base = desktop(width, height);
        let writer = GifWriter::new(&output, width, height).unwrap();
        let stride = width as usize * 4;
        let box_size = 64usize;
        let fed = Instant::now();
        for i in 0..frames {
            let mut frame = base.clone();
            let bx = 200 + i * 24;
            let by = 300 + i * 8;
            for y in by..by + box_size {
                for x in bx..bx + box_size {
                    let o = y * stride + x * 4;
                    frame[o..o + 4].copy_from_slice(&[0, 0, 220, 255]);
                }
            }
            let ts = (i as i64) * 1_000_000_000 / 15;
            while !writer.try_write_bgra(&frame, stride, ts).unwrap() {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        let feed_s = fed.elapsed().as_secs_f64();
        let start = Instant::now();
        let mut last = 0;
        writer
            .finish((frames as i64) * 1_000_000_000 / 15, |p| last = p, || false)
            .unwrap();
        let secs = start.elapsed().as_secs_f64();
        let bytes = std::fs::metadata(&output).unwrap().len();
        assert_eq!(last, 100);
        println!(
            "GIF bench {width}x{height}, {frames} frames: finish {secs:.2} s ({:.3} s/frame), {bytes} bytes ({} bytes/frame), feed {feed_s:.2} s",
            secs / frames as f64,
            bytes / frames as u64
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Deterministic 4K test frames for the frame cache bench (#719): `noise` is fresh random
    /// color every frame, `grain` a gradient with fresh +-8 grain every frame, and `video` a still
    /// desktop with a 1920x1080 region of fresh grain every frame (a video playing in a window).
    fn cache_workload(kind: &str, width: usize, height: usize, index: u64) -> Vec<u8> {
        let mut state = 0x9E37_79B9_7F4A_7C15u64 ^ (index.wrapping_add(1)).wrapping_mul(0xD1B5_4A32_D192_ED03);
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let grain = |base: usize, r: u64| (base as i32 + (r & 15) as i32 - 8).clamp(0, 255) as u8;
        let mut px = match kind {
            "video" => desktop(width as u32, height as u32),
            _ => vec![0u8; width * height * 4],
        };
        let (x0, y0, x1, y1) = match kind {
            "video" => (width / 4, height / 4, width / 4 + width / 2, height / 4 + height / 2),
            _ => (0, 0, width, height),
        };
        for y in y0..y1 {
            for x in x0..x1 {
                let o = (y * width + x) * 4;
                let r = next();
                let (b, g, red) = if kind == "noise" {
                    (r as u8, (r >> 8) as u8, (r >> 16) as u8)
                } else {
                    (
                        grain(x * 255 / width, r),
                        grain(y * 255 / height, r >> 8),
                        grain((x + y) * 255 / (width + height), r >> 16),
                    )
                };
                px[o..o + 4].copy_from_slice(&[b, g, red, 255]);
            }
        }
        px
    }

    fn bench_cache_write(sources: &[Vec<u8>], frames: usize, file: &mut Vec<u8>, secs: &mut f64) {
        let mut encoder = CacheEncoder::new(sources[0].len());
        let mut buffer = vec![0u8; sources[0].len()];
        for i in 0..frames {
            // The capture thread's copy into a pooled buffer is not part of the cache cost.
            buffer.copy_from_slice(&sources[i % sources.len()]);
            let t = Instant::now();
            buffer = encoder.encode(buffer, i as i64, file).unwrap();
            *secs += t.elapsed().as_secs_f64();
        }
    }

    fn bench_cache_read(sources: &[Vec<u8>], frames: usize, file: &[u8], frame_bytes: usize, secs: &mut f64) {
        let mut reader = std::io::Cursor::new(file);
        let mut decoder = CacheDecoder::new(frame_bytes);
        let mut dst = vec![RGBA8::default(); frame_bytes / 4];
        for i in 0..frames {
            let t = Instant::now();
            decoder.read_frame(&mut reader, &mut dst).unwrap();
            *secs += t.elapsed().as_secs_f64();
            let source = sources[i % sources.len()].as_chunks::<4>().0;
            assert!(dst.iter().zip(source).all(|(d, s)| *d == RGBA8::new(s[2], s[1], s[0], s[3])));
        }
    }

    /// Frame cache codec throughput and size on 4K frames, per workload: CPU MB/s of raw BGRA
    /// for writing (compressing) and reading (decompressing), and bytes per frame on disk.
    /// `cargo test --release -p sharex-record gif_cache_bench -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn gif_cache_bench_4k() {
        let (width, height) = (3840usize, 2160usize);
        let frame_bytes = width * height * 4;
        let frames = 24usize;
        for kind in ["noise", "grain", "video"] {
            let sources: Vec<Vec<u8>> = (0..4).map(|i| cache_workload(kind, width, height, i)).collect();
            let mut file = Vec::new();
            let mut write_s = 0.0;
            bench_cache_write(&sources, frames, &mut file, &mut write_s);
            let mut read_s = 0.0;
            bench_cache_read(&sources, frames, &file, frame_bytes, &mut read_s);
            let raw_mb = (frame_bytes * frames) as f64 / 1e6;
            println!(
                "GIF cache 4K {kind:5}: write {:6.0} MB/s, read {:6.0} MB/s, {:5.1} MB/frame ({:3.0}% of raw), {:6.0} MB/s to disk at 30 fps",
                raw_mb / write_s,
                raw_mb / read_s,
                file.len() as f64 / frames as f64 / 1e6,
                100.0 * file.len() as f64 / (frame_bytes * frames) as f64,
                file.len() as f64 / frames as f64 / 1e6 * 30.0,
            );
        }
    }

    /// Compares current LZ4 delta cache vs Deflate `Compression::fast()` (C#'s `CompressionLevel.Fastest`) on
    /// incompressible 3840x2160 RGBA random noise (#719).
    /// `cargo test --release -p sharex-record gif_cache_noise_lz4_vs_deflate_4k -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn gif_cache_noise_lz4_vs_deflate_4k() {
        use flate2::{Compression, write::DeflateEncoder};
        let (width, height) = (3840usize, 2160usize);
        let frame_bytes = width * height * 4;
        let frames = 24usize;
        let sources: Vec<Vec<u8>> = (0..4).map(|i| cache_workload("noise", width, height, i)).collect();
        let raw_mb = (frame_bytes * frames) as f64 / 1e6;

        let mut lz4_out = Vec::new();
        let mut lz4_write_s = 0.0;
        bench_cache_write(&sources, frames, &mut lz4_out, &mut lz4_write_s);

        let mut deflate_total = 0usize;
        let mut deflate_write_s = 0.0;
        let mut prev = vec![0u8; frame_bytes];
        let mut packed = vec![0u8; width * height * 3];
        for i in 0..frames {
            let cur = &sources[i % sources.len()];
            let t = Instant::now();
            for ((d, c), p) in packed
                .as_chunks_mut::<3>()
                .0
                .iter_mut()
                .zip(cur.as_chunks::<4>().0)
                .zip(prev.as_chunks::<4>().0)
            {
                *d = [c[0] ^ p[0], c[1] ^ p[1], c[2] ^ p[2]];
            }
            let mut enc = DeflateEncoder::new(Vec::with_capacity(packed.len() + 1024), Compression::fast());
            enc.write_all(&packed).unwrap();
            let compressed = enc.finish().unwrap();
            deflate_write_s += t.elapsed().as_secs_f64();
            deflate_total += compressed.len();
            prev.copy_from_slice(cur);
        }

        println!(
            "GIF 4K noise ({frames} frames): LZ4 delta write {:6.0} MB/s, {:6.2} MB total ({:5.2} MB/frame, {:5.0} MB/s @ 30fps)",
            raw_mb / lz4_write_s,
            lz4_out.len() as f64 / 1e6,
            lz4_out.len() as f64 / frames as f64 / 1e6,
            lz4_out.len() as f64 / frames as f64 / 1e6 * 30.0,
        );
        println!(
            "GIF 4K noise ({frames} frames): Deflate fast write {:6.0} MB/s, {:6.2} MB total ({:5.2} MB/frame, {:5.0} MB/s @ 30fps)",
            raw_mb / deflate_write_s,
            deflate_total as f64 / 1e6,
            deflate_total as f64 / frames as f64 / 1e6,
            deflate_total as f64 / frames as f64 / 1e6 * 30.0,
        );
    }

    /// Sustained 4K capture through `GifWriter` paced at 30 fps, counting frames the bounded queue
    /// dropped. Writes about 150 frames of cache to `SHAREX_GIF_BENCH_DIR` (or the temp directory).
    /// `cargo test --release -p sharex-record gif_cache_sustained -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn gif_cache_sustained_4k_30fps() {
        let (width, height) = (3840usize, 2160usize);
        let frames = 150usize;
        let interval = std::time::Duration::from_nanos(1_000_000_000 / 30);
        for kind in ["noise", "grain", "video"] {
            let sources: Vec<Vec<u8>> = (0..4).map(|i| cache_workload(kind, width, height, i)).collect();
            let dir = std::env::var_os("SHAREX_GIF_BENCH_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir)
                .join(format!("sharex-gif-sustained-{}", uuid::Uuid::new_v4().simple()));
            let output = dir.join("sustained.gif");
            let writer = GifWriter::new(&output, width as u32, height as u32).unwrap();
            let start = Instant::now();
            let mut dropped = 0usize;
            for i in 0..frames {
                let due = start + interval * i as u32;
                if let Some(wait) = due.checked_duration_since(Instant::now()) {
                    std::thread::sleep(wait);
                }
                if !writer.try_write_bgra(&sources[i % sources.len()], width * 4, (i as i64) * 33_333_333).unwrap() {
                    dropped += 1;
                }
            }
            let fed = start.elapsed().as_secs_f64();
            drop(writer);
            let drain = start.elapsed().as_secs_f64() - fed;
            println!(
                "GIF cache 4K {kind:5} at 30 fps: {dropped}/{frames} frames dropped ({:.0}%), fed in {fed:.2} s, cache drained {drain:.2} s later",
                100.0 * dropped as f64 / frames as f64
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    #[ignore]
    fn gif_bench_1080p() {
        run(1920, 1080, 32);
    }

    #[test]
    #[ignore]
    fn gif_bench_4k() {
        run(3840, 2160, 32);
    }
}
