//! Lossless BGRA frame cache + post-capture adaptive GIF encoder (`GifWriter.cs`).
//!
//! During capture, [`GifWriter::try_write_bgra`] copies raw BGRA rows into a bounded
//! queue drained by a background caching thread so zero quantization runs on the capture
//! loop; that thread stores each frame as an LZ4-compressed delta from the previous one
//! (`CacheEncoder`). After capture stops, [`GifWriter::finish`] reads the cache twice, as the
//! C# writer does: once to build one adaptive palette for the whole recording ([`quantizer`]),
//! then to map each frame to it, skip frames whose indices did not change (their time goes to the
//! previous frame), and write only the changed rectangle, with unchanged pixels transparent
//! and the canvas kept between frames. Several frames are mapped and compressed at once, each on
//! its own thread; the file is the same as from one thread. Delays are cumulative centiseconds (>= 10 ms), and
//! progress is reported `0..=100` (20% analysis, 80% encoding) with abort support.

mod quantizer;

use crate::VideoEncoderInfo;
use quantizer::{AdaptiveGifQuantizer, DitherRows, GifPaletteMapper};
use anyhow::{Context, Result, bail};
use std::borrow::Cow;
use std::fs::{File, OpenOptions};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

const NS_PER_CENTISECOND: i64 = 10_000_000;

struct CachedFrame {
    pixels: Vec<u8>,
    timestamp_ns: i64,
}

struct TempCachePath {
    path: PathBuf,
}

impl Drop for TempCachePath {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

struct CacheThreadOutput {
    file: File,
    frame_count: u64,
}

/// Captures lossless BGRA frames to a temporary delete-on-close disk cache, then encodes
/// an adaptive looping GIF when [`GifWriter::finish`] is called.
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
    _temp_guard: TempCachePath,
}

impl GifWriter {
    pub fn encoder_info() -> VideoEncoderInfo {
        VideoEncoderInfo {
            name: "ShareX adaptive GIF encoder".into(),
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
        let cache_path = temp_cache_path(&output_path);
        let cache_file = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&cache_path)
            .with_context(|| format!("creating GIF frame cache {}", cache_path.display()))?;
        let temp_guard = TempCachePath { path: cache_path };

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
            _temp_guard: temp_guard,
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

        let CacheThreadOutput { mut file, frame_count } = worker_result?;
        if frame_count == 0 {
            let _ = std::fs::remove_file(&self.output_path);
            bail!("No video frames were captured for GIF encoding.");
        }

        let mut last_progress: u8 = 0;
        progress(0);
        let mut report = |pct: u8| {
            let pct = pct.min(100);
            if pct > last_progress {
                last_progress = pct;
                progress(pct);
            }
        };

        // Reuse pooled capture buffers for decoding and free the rest before encoding starts.
        let mut buffers = std::mem::take(&mut *self.pool.lock().unwrap_or_else(|e| e.into_inner()));
        buffers.truncate(frames_at_once(self.width as usize * self.height as usize));
        let mut bgra = buffers.pop().unwrap_or_default();
        bgra.resize(self.frame_bytes, 0);

        let encode_result = (|| -> Result<()> {
            let (width, height) = (self.width as usize, self.height as usize);

            // Analyze the lossless cache once to build a stable palette for the whole recording.
            file.seek(SeekFrom::Start(0))?;
            let mut reader = BufReader::with_capacity(256 * 1024, &mut file);
            let mut quantizer = AdaptiveGifQuantizer::new();
            let mut decoder = CacheDecoder::new(self.frame_bytes);
            for index in 0..frame_count {
                if aborted() {
                    bail!("GIF encoding aborted.");
                }
                decoder.read_frame(&mut reader, &mut bgra)?;
                quantizer.add_frame(&bgra, width, height)?;
                report((((index + 1) as u128 * 20) / frame_count as u128) as u8);
            }
            drop(reader);
            drop(decoder);
            let mapper = quantizer.build();

            file.seek(SeekFrom::Start(0))?;
            let mut reader = BufReader::with_capacity(256 * 1024, &mut file);
            let mut decoder = CacheDecoder::new(self.frame_bytes);
            let out_file = File::create(&self.output_path)
                .with_context(|| format!("creating GIF output {}", self.output_path.display()))?;
            let mut encoder = gif::Encoder::new(
                BufWriter::with_capacity(256 * 1024, out_file),
                self.width,
                self.height,
                &mapper.palette_rgb(),
            )?;
            encoder.set_repeat(gif::Repeat::Infinite)?;

            let pixel_count = width * height;
            let at_once = (frames_at_once(pixel_count) as u64).min(frame_count) as usize;
            let mut batch: Vec<MappedFrame> = std::iter::once(bgra)
                .chain(buffers)
                .chain(std::iter::repeat_with(Vec::new))
                .take(at_once)
                .map(|bgra| MappedFrame::new(bgra, pixel_count))
                .collect();
            // The indices of the frame before the batch.
            let mut previous: Option<Vec<u8>> = None;
            let mut pending: Option<PatchFrame> = None;
            let mut written_cs: i64 = 0;
            let mut done: u64 = 0;
            while done < frame_count {
                let count = (frame_count - done).min(at_once as u64) as usize;
                for frame in &mut batch[..count] {
                    if aborted() {
                        bail!("GIF encoding aborted.");
                    }
                    frame.timestamp_ns = decoder.read_frame(&mut reader, &mut frame.bgra)?;
                }
                run_strips(batch[..count].iter_mut().collect(), |frame| frame.map(&mapper, width, height));
                for frame in &mut batch[..count] {
                    std::mem::replace(&mut frame.mapped, Ok(()))?;
                }
                if aborted() {
                    bail!("GIF encoding aborted.");
                }
                let mut patches: Vec<Option<PatchFrame>> = (0..count).map(|_| None).collect();
                run_strips(patches.iter_mut().enumerate().collect(), |(i, patch)| {
                    let before = if i == 0 { previous.as_deref() } else { Some(&batch[i - 1].image[..]) };
                    *patch = PatchFrame::new(&batch[i].image, before, width, height, mapper.palette_len());
                });
                for (frame, patch) in batch.iter().zip(patches) {
                    if let Some(patch) = patch
                        && let Some(frame_before) = pending.replace(patch)
                    {
                        write_patch(&mut encoder, &frame_before, frame.timestamp_ns, &mut written_cs)?;
                    }
                    done += 1;
                    if done < frame_count {
                        report((20 + (done as u128 * 80) / frame_count as u128) as u8);
                    }
                }
                std::mem::swap(previous.get_or_insert_with(|| vec![0u8; pixel_count]), &mut batch[count - 1].image);
            }
            // Free the mapper (and its nearest-color table) and frame buffers before final flush.
            drop(mapper);
            drop(reader);
            drop(decoder);
            drop(batch);
            drop(previous);

            if aborted() {
                bail!("GIF encoding aborted.");
            }
            if let Some(frame) = pending.take() {
                write_patch(&mut encoder, &frame, duration_ns, &mut written_cs)?;
            }
            encoder.into_inner()?.flush()?;
            if aborted() {
                bail!("GIF encoding aborted.");
            }
            report(100);
            Ok(())
        })();

        if encode_result.is_err() {
            let _ = std::fs::remove_file(&self.output_path);
        }
        encode_result
    }
}

impl Drop for GifWriter {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        // `_temp_guard` removes the temp cache file right after `worker` closes its `File`.
    }
}

fn temp_cache_path(output_path: &Path) -> PathBuf {
    let dir = output_path.parent().unwrap_or_else(|| Path::new("."));
    let name = output_path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_else(|| "recording.gif".into());
    dir.join(format!(".{name}.{}.frames", uuid::Uuid::new_v4().simple()))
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

    for frame in receiver {
        let encoder = encoder.get_or_insert_with(|| CacheEncoder::new(frame.pixels.len()));
        let recycled = encoder.encode(frame.pixels, frame.timestamp_ns, &mut writer)?;
        frame_count += 1;

        let mut guard = pool.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() < pool_limit {
            guard.push(recycled);
        }
    }

    writer.flush()?;
    let file = writer.into_inner().map_err(|e| e.into_error())?;
    Ok(CacheThreadOutput { file, frame_count })
}

/// Most strips a cached frame is split into; each is compressed on its own thread.
const MAX_CACHE_STRIPS: usize = 4;
/// Frames below two strips of this many pixels are compressed on the cache thread alone.
const MIN_CACHE_STRIP_PIXELS: usize = 512 * 1024;

/// Pixels `index` of `strips` covers in a frame of `pixel_count` pixels.
fn cache_strip(index: usize, strips: usize, pixel_count: usize) -> std::ops::Range<usize> {
    index * pixel_count / strips..(index + 1) * pixel_count / strips
}

/// Most frames mapped and compressed at once.
const MAX_FRAMES_AT_ONCE: usize = 8;
/// The memory the frames mapped at once may take.
const MAX_BATCH_BYTES: usize = 256 * 1024 * 1024;
/// Frames of fewer pixels are mapped one after another: starting threads would take longer.
const MIN_PARALLEL_PIXELS: usize = 32 * 1024;

/// How many frames of `pixel_count` pixels are mapped and compressed at once.
fn frames_at_once(pixel_count: usize) -> usize {
    if pixel_count < MIN_PARALLEL_PIXELS {
        return 1;
    }
    let cores = thread::available_parallelism().map_or(1, |n| n.get());
    // The BGRA pixels, their indices and those of the changed rectangle.
    (MAX_BATCH_BYTES / (pixel_count * 6)).clamp(1, MAX_FRAMES_AT_ONCE.min(cores))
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

    /// Reads the next frame into `dst` (tightly packed BGRA, alpha 255) and returns its timestamp.
    fn read_frame<R: Read>(&mut self, reader: &mut R, dst: &mut [u8]) -> Result<i64> {
        let pixel_count = self.packed.len() / 3;
        if dst.len() != pixel_count * 4 {
            bail!("GIF frame cache holds {pixel_count} pixels, expected {}.", dst.len() / 4);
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
            let (o, rest) = std::mem::take(&mut out).split_at_mut(count * 4);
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
            let (out, _) = out.as_chunks_mut::<4>();
            for ((o, p), d) in out.iter_mut().zip(previous.iter_mut()).zip(delta) {
                *p = [p[0] ^ d[0], p[1] ^ d[1], p[2] ^ d[2]];
                *o = [p[0], p[1], p[2], 255];
            }
        });
        if failed.into_inner() {
            bail!("Corrupted GIF frame cache: a strip does not decode to its size.");
        }
        Ok(timestamp_ns)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rect {
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}

/// A frame read from the cache and its palette indices.
struct MappedFrame {
    bgra: Vec<u8>,
    timestamp_ns: i64,
    image: Vec<u8>,
    rows: DitherRows,
    /// Whether [`Self::map`] worked.
    mapped: Result<()>,
}

impl MappedFrame {
    fn new(mut bgra: Vec<u8>, pixel_count: usize) -> Self {
        bgra.resize(pixel_count * 4, 0);
        Self { bgra, timestamp_ns: 0, image: vec![0; pixel_count], rows: DitherRows::default(), mapped: Ok(()) }
    }

    fn map(&mut self, mapper: &GifPaletteMapper, width: usize, height: usize) {
        self.mapped = mapper.quantize(&self.bgra, width, height, &mut self.rows, &mut self.image);
    }
}

/// A frame's changed rectangle, with the index that marks unchanged pixels.
struct PatchFrame {
    bounds: Rect,
    /// The palette indices, LZW compressed.
    data: Vec<u8>,
    transparent: Option<u8>,
}

impl PatchFrame {
    /// What `image` changes in the frame before it, `None` when that is nothing. Shared palette indices identify all
    /// changed pixels, including restored background.
    fn new(image: &[u8], previous: Option<&[u8]>, width: usize, height: usize, palette_len: usize) -> Option<Self> {
        let bounds = match previous {
            None => Rect { x: 0, y: 0, width, height },
            Some(previous) => changed_bounds(previous, image, width)?,
        };
        let (pixels, transparent) = crop_frame(image, previous, width, bounds, palette_len);
        let mut frame = gif::Frame { buffer: Cow::Owned(pixels), ..gif::Frame::default() };
        frame.make_lzw_pre_encoded();
        Some(Self { bounds, data: frame.buffer.into_owned(), transparent })
    }
}

/// The rectangle containing every index that differs from `previous` (`GetChangedBounds`).
fn changed_bounds(previous: &[u8], image: &[u8], width: usize) -> Option<Rect> {
    if width == 0 {
        return None;
    }
    let (mut left, mut top, mut right, mut bottom) = (width, usize::MAX, 0usize, None::<usize>);
    for (y, (current, before)) in image.chunks_exact(width).zip(previous.chunks_exact(width)).enumerate() {
        let Some(first) = current.iter().zip(before).position(|(a, b)| a != b) else {
            continue;
        };
        // Only search for a new right edge when pixels beyond the known edge differ.
        let edge = if bottom.is_some() { right + 1 } else { 0 };
        if current[edge..] != before[edge..] {
            let mut last = width - 1;
            while last > first && current[last] == before[last] {
                last -= 1;
            }
            right = last;
        }
        left = left.min(first);
        top = top.min(y);
        bottom = Some(y);
    }
    bottom.map(|bottom| Rect { x: left, y: top, width: right + 1 - left, height: bottom + 1 - top })
}

/// Crops `image` to `bounds`; pixels equal to `previous` become a borrowed transparent index (`CropFrame`).
fn crop_frame(image: &[u8], previous: Option<&[u8]>, width: usize, bounds: Rect, palette_len: usize) -> (Vec<u8>, Option<u8>) {
    let palette_len = palette_len.min(256);
    let rows = bounds.y..bounds.y + bounds.height;
    let span = |y: usize| y * width + bounds.x..y * width + bounds.x + bounds.width;
    let mut transparent = None;
    if let Some(previous) = previous {
        let mut used = [false; 256];
        let mut used_count = 0usize;
        let mut has_unchanged = false;
        for y in rows.clone() {
            if used_count >= palette_len {
                break;
            }
            for (&color, &before) in image[span(y)].iter().zip(&previous[span(y)]) {
                if color == before {
                    has_unchanged = true;
                } else if !used[color as usize] {
                    used[color as usize] = true;
                    used_count += 1;
                }
            }
        }
        // Transparency is per frame. Borrow a palette index unused by changed pixels;
        // never remove a color or make pixels restoring old content transparent.
        if has_unchanged && used_count < palette_len {
            transparent = (0..palette_len).find(|&c| !used[c]).map(|c| c as u8);
        }
    }
    let mut pixels = Vec::with_capacity(bounds.width * bounds.height);
    for y in rows {
        match (transparent, previous) {
            (Some(t), Some(previous)) => pixels.extend(
                image[span(y)].iter().zip(&previous[span(y)]).map(|(&c, &b)| if c == b { t } else { c }),
            ),
            _ => pixels.extend_from_slice(&image[span(y)]),
        }
    }
    (pixels, transparent)
}

/// Writes `frame` until `until_ns`, keeping the composed canvas for the next partial frame (`WriteFrame`).
fn write_patch<W: Write>(
    encoder: &mut gif::Encoder<W>,
    frame: &PatchFrame,
    until_ns: i64,
    written_cs: &mut i64,
) -> Result<()> {
    let left = u16::try_from(frame.bounds.x).context("GIF frame left exceeds u16::MAX")?;
    let top = u16::try_from(frame.bounds.y).context("GIF frame top exceeds u16::MAX")?;
    let width = u16::try_from(frame.bounds.width).context("GIF frame width exceeds u16::MAX")?;
    let height = u16::try_from(frame.bounds.height).context("GIF frame height exceeds u16::MAX")?;
    // Round cumulative timestamps to avoid drift at rates such as 15 FPS, enforcing >= 10 ms.
    let target_cs = (until_ns.saturating_add(NS_PER_CENTISECOND / 2)) / NS_PER_CENTISECOND;
    let end_cs = written_cs.saturating_add(1).max(target_cs);
    while *written_cs < end_cs {
        let delay_cs = (end_cs - *written_cs).min(u16::MAX as i64);
        let gif_frame = gif::Frame {
            delay: delay_cs as u16,
            dispose: gif::DisposalMethod::Keep,
            transparent: frame.transparent,
            left,
            top,
            width,
            height,
            buffer: Cow::Borrowed(&frame.data),
            ..gif::Frame::default()
        };
        encoder.write_lzw_pre_encoded_frame(&gif_frame)?;
        *written_cs += delay_cs;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::AnimationDecoder;
    use image::codecs::gif::GifDecoder;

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

    #[test]
    fn encodes_variable_delays_deduplicates_and_reports_progress() {
        let dir = test_dir("test");
        let output = dir.join("recorded.gif");
        let w = 16;
        let h = 12;
        // Include stride padding (72 bytes vs 64 bytes per row).
        let stride = (w as usize) * 4 + 8;

        let writer = GifWriter::new(&output, w, h).unwrap();
        let red = solid_bgra(w, h, stride, 0, 0, 255, 0); // alpha=0 must become opaque 255
        let green = solid_bgra(w, h, stride, 0, 255, 0, 128);
        let blue = solid_bgra(w, h, stride, 255, 0, 0, 255);

        // Frame 0: red at 0 ms
        assert!(writer.try_write_bgra(&red, stride, 0).unwrap());
        // Frame 1: duplicate red at 50 ms (should collapse into Frame 0)
        assert!(writer.try_write_bgra(&red, stride, 50_000_000).unwrap());
        // Frame 2: green at 120 ms (gives red 120 ms = 12 cs)
        assert!(writer.try_write_bgra(&green, stride, 120_000_000).unwrap());
        // Frame 3: blue at 122 ms (2 ms gap -> clamped to >= 10 ms minimum GIF delay!)
        assert!(writer.try_write_bgra(&blue, stride, 122_000_000).unwrap());

        let mut progress_values = Vec::new();
        writer
            .finish(300_000_000, |p| progress_values.push(p), || false)
            .unwrap();

        assert_eq!(progress_values.first(), Some(&0));
        assert_eq!(progress_values.last(), Some(&100));
        assert!(progress_values.windows(2).all(|w| w[0] < w[1]));

        // Verify temporary cache file was deleted.
        let remaining: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(remaining, vec!["recorded.gif".to_string()]);

        // Decode with `image::codecs::gif::GifDecoder` and verify frames & delays.
        let decoder = GifDecoder::new(BufReader::new(File::open(&output).unwrap())).unwrap();
        let frames: Vec<_> = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 3, "duplicate red frame should have been collapsed");

        let delays_ms: Vec<u32> = frames
            .iter()
            .map(|f| {
                let (num, den) = f.delay().numer_denom_ms();
                num / den
            })
            .collect();
        assert_eq!(delays_ms, vec![120, 10, 170]);

        // Check BGRA->RGBA swap and opaque alpha on every frame.
        assert_eq!(frames[0].buffer().get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(frames[1].buffer().get_pixel(0, 0).0, [0, 255, 0, 255]);
        assert_eq!(frames[2].buffer().get_pixel(0, 0).0, [0, 0, 255, 255]);
    }

    struct DecodedFrame {
        left: u16,
        top: u16,
        width: u16,
        height: u16,
        transparent: Option<u8>,
        dispose: gif::DisposalMethod,
        delay_cs: u16,
        /// The composed canvas after this frame, RGB.
        canvas: Vec<[u8; 3]>,
    }

    /// Decodes with the `gif` crate in indexed mode and composes the frames as a viewer does.
    fn decode(path: &Path) -> (u16, u16, Vec<DecodedFrame>) {
        let mut options = gif::DecodeOptions::new();
        options.set_color_output(gif::ColorOutput::Indexed);
        let mut decoder = options.read_info(BufReader::new(File::open(path).unwrap())).unwrap();
        let (w, h) = (decoder.width(), decoder.height());
        let palette = decoder.global_palette().expect("global palette").to_vec();
        let mut canvas = vec![[0u8; 3]; w as usize * h as usize];
        let mut frames = Vec::new();
        while let Some(f) = decoder.read_next_frame().unwrap() {
            assert!(f.palette.is_none(), "frames use the global palette");
            for y in 0..f.height as usize {
                for x in 0..f.width as usize {
                    let i = f.buffer[y * f.width as usize + x];
                    if Some(i) == f.transparent {
                        continue;
                    }
                    let c = &palette[i as usize * 3..i as usize * 3 + 3];
                    canvas[(f.top as usize + y) * w as usize + f.left as usize + x] = [c[0], c[1], c[2]];
                }
            }
            frames.push(DecodedFrame {
                left: f.left,
                top: f.top,
                width: f.width,
                height: f.height,
                transparent: f.transparent,
                dispose: f.dispose,
                delay_cs: f.delay,
                canvas: canvas.clone(),
            });
        }
        (w, h, frames)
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
    fn round_trips_frames_with_a_global_palette_and_changed_rectangles() {
        let dir = test_dir("rt");
        let (w, h) = (96u32, 64u32);
        let red = [220, 30, 30];
        let frames: Vec<(Vec<u8>, i64)> = (0..4)
            .map(|i| (scene(w, h, &[(56 + i * 6, 10 + i * 4, 8, red)]), i as i64 * 100_000_000))
            .collect();
        let (output, progress) = encode(&dir, w, h, &frames, 400_000_000);
        assert_eq!(progress.first(), Some(&0));
        assert_eq!(progress.last(), Some(&100));
        assert!(progress.windows(2).all(|p| p[0] < p[1]), "progress rises: {progress:?}");

        let (dw, dh, decoded) = decode(&output);
        assert_eq!((dw, dh), (w as u16, h as u16));
        assert_eq!(decoded.len(), 4);
        assert_eq!((decoded[0].left, decoded[0].top, decoded[0].width, decoded[0].height), (0, 0, 96, 64));
        for (i, frame) in decoded.iter().enumerate() {
            assert_eq!(frame.dispose, gif::DisposalMethod::Keep);
            assert_eq!(frame.delay_cs, 10);
            let source = source_rgb(&frames[i].0);
            let mut total = 0u64;
            for (j, (got, want)) in frame.canvas.iter().zip(&source).enumerate() {
                let x = j % w as usize;
                if x >= w as usize / 2 {
                    // The flat panel and the box are exact palette colors: never dithered.
                    assert_eq!(got, want, "frame {i} pixel {j}");
                }
                total += (0..3).map(|c| (got[c] as i64 - want[c] as i64).unsigned_abs()).sum::<u64>();
            }
            let mean = total / source.len() as u64;
            assert!(mean <= 8, "frame {i} mean channel error {mean}");
        }
        // Later frames hold only the box's old and new place, on the flat panel.
        for frame in &decoded[1..] {
            assert!(frame.left >= 48, "patch starts in the flat panel: {}", frame.left);
            assert_eq!((frame.width, frame.height), (14, 12));
            assert!(frame.transparent.is_some(), "unchanged pixels inside the patch are transparent");
        }
    }

    #[test]
    fn identical_frames_merge_into_the_previous_delay() {
        let dir = test_dir("dup");
        let (w, h) = (64u32, 48u32);
        let a = scene(w, h, &[]);
        let b = scene(w, h, &[(40, 20, 4, [0, 90, 200])]);
        let frames = vec![(a.clone(), 0), (a.clone(), 100_000_000), (a, 200_000_000), (b, 300_000_000)];
        let (output, progress) = encode(&dir, w, h, &frames, 450_000_000);
        assert_eq!(progress.last(), Some(&100));
        let (_, _, decoded) = decode(&output);
        assert_eq!(decoded.len(), 2, "two duplicates add no frames");
        assert_eq!(decoded[0].delay_cs, 30, "duplicate time goes to the previous frame");
        assert_eq!(decoded[1].delay_cs, 15);
        // A solid box with no unchanged pixels inside needs no transparency.
        assert_eq!((decoded[1].left, decoded[1].top, decoded[1].width, decoded[1].height), (40, 20, 4, 4));
        assert_eq!(decoded[1].transparent, None);
        let size = std::fs::metadata(&output).unwrap().len();
        assert!(size < 4096, "a 4x4 change keeps the file small: {size} bytes");
    }

    #[test]
    fn unchanged_frames_after_a_still_screen_cost_only_their_changes() {
        let dir = test_dir("small");
        let (w, h) = (320u32, 200u32);
        let frames: Vec<(Vec<u8>, i64)> = (0..10)
            .map(|i| (scene(w, h, &[(170 + i * 10, 20, 6, [10, 160, 60])]), i as i64 * 66_666_667))
            .collect();
        let (output, _) = encode(&dir, w, h, &frames, 700_000_000);
        let (_, _, decoded) = decode(&output);
        assert_eq!(decoded.len(), 10);
        for frame in &decoded[1..] {
            assert!(
                (frame.width as u32) * (frame.height as u32) <= 16 * 6,
                "patch {}x{} covers only the moved box",
                frame.width,
                frame.height
            );
        }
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
        let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
        assert!(entries.is_empty(), "aborted GIF must delete its frame cache");
    }

    #[test]
    fn abort_during_encoding_stops_between_frames_and_removes_partial_output() {
        let dir = test_dir("abort-mid");
        let output = dir.join("aborted.gif");
        let writer = GifWriter::new(&output, 16, 16).unwrap();
        let frames = 40u8;
        for i in 0..frames {
            // Every frame differs, so each one is encoded.
            let frame = solid_bgra(16, 16, 64, i * 5, 255 - i * 5, 128, 255);
            while !writer.try_write_bgra(&frame, 64, i as i64 * 50_000_000).unwrap() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }

        // The flag is raised from the progress callback once the encoding pass (20%..100%) is
        // under way and the output file exists, as the recording manager does from another thread.
        let cancel = AtomicBool::new(false);
        let checks_after_cancel = std::sync::atomic::AtomicUsize::new(0);
        let mut last_progress = 0;
        let res = writer.finish(
            frames as i64 * 50_000_000,
            |pct| {
                last_progress = pct;
                if pct >= 40 {
                    assert!(output.exists(), "the encoding pass has started writing the GIF");
                    cancel.store(true, Ordering::SeqCst);
                }
            },
            || {
                let cancelled = cancel.load(Ordering::SeqCst);
                if cancelled {
                    checks_after_cancel.fetch_add(1, Ordering::SeqCst);
                }
                cancelled
            },
        );
        let err = res.expect_err("a cancelled encode returns an error");
        assert!(err.to_string().contains("aborted"), "{err:#}");
        assert!((40..100).contains(&last_progress), "stopped part way, at {last_progress}%");
        assert_eq!(checks_after_cancel.load(Ordering::SeqCst), 1, "stops at the next frame");
        assert!(!output.exists(), "a cancelled encode removes its partial GIF");
        let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
        assert!(entries.is_empty(), "a cancelled encode deletes its frame cache: {entries:?}");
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
        let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
        assert!(entries.is_empty(), "dropping GifWriter must delete temp cache");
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
            let mut dst = vec![0u8; w * h * 4];
            for (i, frame) in frames.iter().enumerate() {
                assert_eq!(decoder.read_frame(&mut reader, &mut dst).unwrap(), i as i64 * 7);
                assert!(&dst == frame, "{w} x {h} frame {i} round-trips");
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
        assert_eq!(changed_bounds(&[], &[], 0), None);
        assert_eq!(changed_bounds(&[1, 2], &[3, 4], 0), None);

        // Zero frames captured returns an error and leaves no output or cache file.
        let writer = GifWriter::new(&output, 8, 8).unwrap();
        // Undersized stride and undersized buffer are rejected without panicking.
        let tiny = vec![0u8; 16];
        assert!(writer.try_write_bgra(&tiny, 16, 0).is_err());
        assert!(writer.try_write_bgra(&tiny, 32, 0).is_err());
        assert!(writer.finish(100_000_000, |_| {}, || false).is_err());
        assert!(!output.exists());
        let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
        assert!(entries.is_empty(), "zero-frame failure must delete temp cache");
    }

    #[test]
    fn encodes_odd_and_one_by_one_and_single_color_gifs() {
        let dir = test_dir("odd");

        // 1x1 single-color single-frame GIF: tests minimal palette, odd size, and last-frame delay.
        let one_px = solid_bgra(1, 1, 4, 40, 80, 120, 0);
        let (out_1x1, progress_1) = encode(&dir, 1, 1, &[(one_px, 0)], 250_000_000);
        assert_eq!(progress_1, vec![0, 20, 100]);
        let raw = std::fs::read(&out_1x1).unwrap();
        assert!(raw.starts_with(b"GIF89a"));
        assert_eq!(raw.last(), Some(&0x3B), "GIF must end with 0x3B trailer");
        let (w1, h1, f1) = decode(&out_1x1);
        assert_eq!((w1, h1), (1, 1));
        assert_eq!(f1.len(), 1);
        assert_eq!((f1[0].left, f1[0].top, f1[0].width, f1[0].height), (0, 0, 1, 1));
        assert_eq!(f1[0].dispose, gif::DisposalMethod::Keep);
        assert_eq!(f1[0].delay_cs, 25);
        assert_eq!(f1[0].canvas, vec![[120, 80, 40]]);

        // 13x17 odd dimensions with 2 frames and a partial update.
        let odd_dir = dir.join("odd");
        let (w, h) = (13u32, 17u32);
        let a = solid_bgra(w, h, w as usize * 4, 10, 20, 30, 255);
        let mut b = a.clone();
        // Change two non-adjacent pixels at (1, 2) and (12, 16).
        let set_px = |buf: &mut [u8], x: usize, y: usize, rgb: [u8; 3]| {
            let o = (y * w as usize + x) * 4;
            buf[o..o + 4].copy_from_slice(&[rgb[2], rgb[1], rgb[0], 255]);
        };
        set_px(&mut b, 1, 2, [200, 10, 50]);
        set_px(&mut b, 12, 16, [10, 220, 90]);
        let (out_odd, progress_odd) = encode(&odd_dir, w, h, &[(a.clone(), 0), (b.clone(), 100_000_000)], 220_000_000);
        assert_eq!(progress_odd.first(), Some(&0));
        assert_eq!(progress_odd.last(), Some(&100));
        assert!(progress_odd.windows(2).all(|p| p[0] < p[1]));
        let (dw, dh, decoded) = decode(&out_odd);
        assert_eq!((dw, dh), (13, 17));
        assert_eq!(decoded.len(), 2);
        assert_eq!((decoded[0].left, decoded[0].top, decoded[0].width, decoded[0].height), (0, 0, 13, 17));
        assert_eq!((decoded[1].left, decoded[1].top, decoded[1].width, decoded[1].height), (1, 2, 12, 15));
        assert!(decoded[1].transparent.is_some());
        assert_eq!(decoded[0].delay_cs, 10);
        assert_eq!(decoded[1].delay_cs, 12);
        assert_eq!(decoded[0].canvas, source_rgb(&a));
        assert_eq!(decoded[1].canvas, source_rgb(&b));
    }

    #[test]
    fn full_256_color_palette_never_collides_transparency_with_real_colors() {
        let dir = test_dir("256");
        // 17x16 = 272 pixels, using all 256 exact grayscale values 0..=255.
        let (w, h) = (17u32, 16u32);
        let make_frame = |f: &dyn Fn(usize, usize) -> u8| -> Vec<u8> {
            let mut buf = vec![0u8; w as usize * h as usize * 4];
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let v = f(x, y);
                    let o = (y * w as usize + x) * 4;
                    buf[o..o + 4].copy_from_slice(&[v, v, v, 255]);
                }
            }
            buf
        };

        // Frame 0: columns 0..16 hold 0..=255, column 16 holds 0.
        let f0 = make_frame(&|x, y| if x < 16 { (y * 16 + x) as u8 } else { 0 });
        // Frame 1: shift every pixel in columns 0..16 by +1 (all 256 colors changed!) while column 16 stays 0 (unchanged).
        // Because all 256 palette entries are used by changed pixels, transparent MUST be None.
        let f1 = make_frame(&|x, y| if x < 16 { ((y * 16 + x + 1) & 255) as u8 } else { 0 });
        // Frame 2: only change two corners (0,0) and (2,2) to color 5, leaving (1,1) unchanged (which has color 18,
        // and index 0 is unused by changed pixels so index 0 is borrowed as transparent while (0,0) had color 1).
        let mut f2 = f1.clone();
        for (x, y) in [(0usize, 0usize), (2, 2)] {
            let o = (y * w as usize + x) * 4;
            f2[o..o + 4].copy_from_slice(&[5, 5, 5, 255]);
        }
        // Frame 3: draw color 0 (the previously borrowed transparent index!) at (1, 1).
        let mut f3 = f2.clone();
        let o = (w as usize + 1) * 4;
        f3[o..o + 4].copy_from_slice(&[0, 0, 0, 255]);

        let frames = vec![
            (f0.clone(), 0),
            (f1.clone(), 100_000_000),
            (f2.clone(), 200_000_000),
            (f3.clone(), 300_000_000),
        ];
        let (output, _) = encode(&dir, w, h, &frames, 400_000_000);
        let (_, _, decoded) = decode(&output);
        assert_eq!(decoded.len(), 4);
        assert_eq!(decoded[0].transparent, None);
        assert_eq!(
            decoded[1].transparent, None,
            "when all 256 colors appear in changed pixels, no transparent index may collide"
        );
        assert!(decoded[2].transparent.is_some());
        assert_eq!(decoded[0].canvas, source_rgb(&f0));
        assert_eq!(decoded[1].canvas, source_rgb(&f1));
        assert_eq!(decoded[2].canvas, source_rgb(&f2));
        assert_eq!(decoded[3].canvas, source_rgb(&f3));
    }

    #[test]
    fn cumulative_centisecond_delays_do_not_drift_and_preserve_last_and_long_frames() {
        let dir = test_dir("delay");
        let (w, h) = (8u32, 8u32);

        // 15 FPS over 1.000 s (15 distinct frames): must sum to exactly 100 cs with no drift.
        let frames_15fps: Vec<(Vec<u8>, i64)> = (0..15)
            .map(|i| {
                let c = (i * 15) as u8;
                (solid_bgra(w, h, w as usize * 4, c, c, c, 255), (i as i64) * 1_000_000_000 / 15)
            })
            .collect();
        let (out_15, progress_15) = encode(&dir, w, h, &frames_15fps, 1_000_000_000);
        assert!(progress_15.contains(&20), "palette phase reaches 20: {progress_15:?}");
        assert_eq!(progress_15.last(), Some(&100));
        assert!(progress_15.windows(2).all(|p| p[0] < p[1]));

        let (_, _, decoded_15) = decode(&out_15);
        assert_eq!(decoded_15.len(), 15);
        let delays: Vec<u16> = decoded_15.iter().map(|f| f.delay_cs).collect();
        // Matches C# `(i * 100_000_000 / 15 + 5_000_000) / 10_000_000` diffs.
        assert_eq!(delays, vec![7, 6, 7, 7, 6, 7, 7, 6, 7, 7, 6, 7, 7, 6, 7]);
        assert_eq!(delays.iter().map(|&d| d as u32).sum::<u32>(), 100);

        // Long delay (> u16::MAX centiseconds = 655.35 s) splits cleanly across GIF frames.
        let long_dir = dir.join("long");
        let a = solid_bgra(w, h, w as usize * 4, 20, 40, 60, 255);
        let b = solid_bgra(w, h, w as usize * 4, 60, 40, 20, 255);
        let (out_long, _) = encode(
            &long_dir,
            w,
            h,
            &[(a, 0), (b.clone(), 100_000_000), (b.clone(), 200_000_000)],
            700_000_000_000,
        );
        let (_, _, decoded_long) = decode(&out_long);
        assert_eq!(decoded_long.len(), 3);
        assert_eq!(decoded_long[0].delay_cs, 10);
        assert_eq!(decoded_long[1].delay_cs, u16::MAX);
        assert_eq!(decoded_long[2].delay_cs, (70_000 - 10 - u16::MAX as u32) as u16);
        assert_eq!(decoded_long[2].dispose, gif::DisposalMethod::Keep);
        assert_eq!(decoded_long[2].canvas, source_rgb(&b));
    }

    #[test]
    fn frames_mapped_at_once_keep_their_order_and_what_they_change() {
        let dir = test_dir("batches");
        let (w, h) = (256u32, 160u32);
        assert!((w * h) as usize >= MIN_PARALLEL_PIXELS);
        // At least three batches, with frames that repeat the one before them on both sides of a batch's end.
        let places: Vec<usize> = (0..MAX_FRAMES_AT_ONCE * 2 + 3).map(|i| if matches!(i, 7 | 8 | 12) { 6 } else { i }).collect();
        let picture = |i: usize| {
            let mut px = solid_bgra(w, h, w as usize * 4, 30, 20, 10, 255);
            for y in 40..60 {
                for x in i * 9..i * 9 + 20 {
                    px[(y * w as usize + x) * 4..][..3].copy_from_slice(&[0, 200, i as u8 * 5]);
                }
            }
            px
        };
        let frames: Vec<_> = places.iter().enumerate().map(|(i, &place)| (picture(place), i as i64 * 100_000_000)).collect();
        let (output, _) = encode(&dir, w, h, &frames, places.len() as i64 * 100_000_000);
        let (_, _, decoded) = decode(&output);

        let mut shown = Vec::new();
        for frame in &decoded {
            assert_eq!(frame.delay_cs % 10, 0);
            shown.extend(std::iter::repeat_n(&frame.canvas, frame.delay_cs as usize / 10));
        }
        assert_eq!(shown.len(), frames.len());
        for (i, (canvas, (bgra, _))) in shown.iter().zip(&frames).enumerate() {
            assert!(**canvas == source_rgb(bgra), "frame {i}");
        }
        // 7 and 8 repeat 6, and 12 moves the box back there.
        assert_eq!(decoded.len(), frames.len() - 2);
    }

    #[test]
    fn changed_bounds_covers_corners_and_varying_right_edges() {
        let base = vec![0u8; 5 * 4];
        // Identical -> None.
        assert_eq!(changed_bounds(&base, &base, 5), None);

        // Single pixel at bottom-right corner (4, 3).
        let mut br = base.clone();
        br[3 * 5 + 4] = 1;
        assert_eq!(changed_bounds(&base, &br, 5), Some(Rect { x: 4, y: 3, width: 1, height: 1 }));

        // Row 0 differs at x=3, row 2 differs at x=1 -> x=1..=3, y=0..=2.
        let mut shrink_right = base.clone();
        shrink_right[3] = 2;
        shrink_right[2 * 5 + 1] = 2;
        assert_eq!(
            changed_bounds(&base, &shrink_right, 5),
            Some(Rect { x: 1, y: 0, width: 3, height: 3 })
        );

        // Row 0 differs at x=4 (right edge), row 1 also differs at x=4 -> no out-of-bounds slice.
        let mut right_edge = base.clone();
        right_edge[4] = 3;
        right_edge[5 + 4] = 3;
        assert_eq!(
            changed_bounds(&base, &right_edge, 5),
            Some(Rect { x: 4, y: 0, width: 1, height: 2 })
        );
    }

    #[test]
    fn corrupted_cache_length_or_data_returns_error_without_allocating() {
        let mut bad = Vec::new();
        bad.extend_from_slice(&0i64.to_le_bytes());
        bad.extend_from_slice(&u64::MAX.to_le_bytes());
        let mut reader = std::io::Cursor::new(bad);
        let mut decoder = CacheDecoder::new(64);
        let mut dst = vec![0u8; 64];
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
        assert_eq!(dst, [0, 0, 0, 255].repeat(16), "a well-formed record decodes");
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
        let mut dst = vec![0u8; frame_bytes];
        for i in 0..frames {
            let t = Instant::now();
            decoder.read_frame(&mut reader, &mut dst).unwrap();
            *secs += t.elapsed().as_secs_f64();
            assert!(dst == sources[i % sources.len()]);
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
