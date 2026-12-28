//! Portable wire protocol and validation rules for the out-of-process GPU video encoder helper.
//!
//! Nothing here is OS-specific so both Linux (Step 4) and Windows (Step 5) can share the same framing, bounds checks,
//! and message definitions.

use anyhow::{Context, Result, bail};
#[cfg(test)]
use std::io::{Read, Write};

pub const PROTOCOL_VERSION: u32 = 1;
pub const HELPER_FLAG: &str = "--gpu-encode-helper";

pub const MAX_DIM: u32 = 16_384;
pub const MAX_FPS: u32 = 1_000;
pub const MAX_SLOTS: u32 = 8;
/// Upper bound on total shared-memory ring size (1 GiB; covers 7 slots of 8K or 30 slots of 4K BGRA).
pub const MAX_RING_BYTES: usize = 1024 * 1024 * 1024;
pub const MAX_OPTIONS: usize = 32;
pub const MAX_OPTION_STR_LEN: usize = 256;
pub const MAX_EXTRADATA_BYTES: usize = 1024 * 1024;
pub const MAX_PACKET_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_PACKETS_PER_REPLY: usize = 256;
pub const MAX_ERROR_BYTES: usize = 4_096;
/// Upper bound on a single framed control/data message on the socket (`tag` + payload).
pub const MAX_CONTROL_BYTES: usize = MAX_PACKET_BYTES + 4_096;
pub const MAX_BASENAME_BYTES: usize = 255;
pub const MAX_RENDER_DEVICE_BYTES: usize = 64;

/// Hardware codecs allowed inside the helper process. Software encoders stay in-process.
pub const ALLOWED_GPU_CODECS: [&str; 4] = ["h264_vaapi", "h264_nvenc", "hevc_nvenc", "h264_v4l2m2m"];

const TAG_OPEN: u8 = 1;
const TAG_ENCODE: u8 = 2;
const TAG_FLUSH: u8 = 3;
const TAG_ABORT: u8 = 4;
const TAG_DISARM_CLEANUP: u8 = 5;

const TAG_READY: u8 = 101;
const TAG_PACKETS: u8 = 102;
const TAG_CLEANUP_DISARMED: u8 = 103;
const TAG_ERROR: u8 = 104;

/// Trailing readable guard bytes reserved after every shared-memory frame slot so `sws_scale`
/// can safely over-read up to 16 bytes (FFmpeg `libavutil/frame.h`) without touching adjacent
/// frame slots or mapping past the end of the ring.
pub const RING_SLOT_PADDING: usize = 16;

/// Validated byte layout of the shared-memory BGRA frame ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingLayout {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub slot_count: u32,
    pub row_bytes: usize,
    pub slot_bytes: usize,
    /// Distance in bytes between consecutive slots (`slot_bytes + RING_SLOT_PADDING`).
    pub slot_stride: usize,
    pub total_bytes: usize,
}

impl RingLayout {
    /// Byte range for the pixel payload of `slot` within the mapped ring (excluding trailing guard bytes).
    pub fn slot_range(&self, slot: u32) -> Result<std::ops::Range<usize>> {
        if slot >= self.slot_count {
            bail!("frame slot {slot} is out of range (slot_count={})", self.slot_count);
        }
        let start = (slot as usize)
            .checked_mul(self.slot_stride)
            .context("frame slot offset overflow")?;
        let end = start
            .checked_add(self.slot_bytes)
            .filter(|&e| e <= self.total_bytes)
            .context("frame slot end overflow")?;
        Ok(start..end)
    }

    /// Byte range for `slot` including its dedicated [`RING_SLOT_PADDING`] trailing guard bytes.
    pub fn slot_padded_range(&self, slot: u32) -> Result<std::ops::Range<usize>> {
        if slot >= self.slot_count {
            bail!("frame slot {slot} is out of range (slot_count={})", self.slot_count);
        }
        let start = (slot as usize)
            .checked_mul(self.slot_stride)
            .context("frame slot offset overflow")?;
        let end = start
            .checked_add(self.slot_stride)
            .filter(|&e| e <= self.total_bytes)
            .context("frame slot padded end overflow")?;
        Ok(start..end)
    }
}

/// Validates geometry and computes checked shared-memory ring sizes.
pub fn validate_geometry(width: u32, height: u32, fps: u32, slot_count: u32) -> Result<RingLayout> {
    if !(2..=MAX_DIM).contains(&width) || !width.is_multiple_of(2) {
        bail!("invalid video width {width} (must be even and in 2..={MAX_DIM})");
    }
    if !(2..=MAX_DIM).contains(&height) || !height.is_multiple_of(2) {
        bail!("invalid video height {height} (must be even and in 2..={MAX_DIM})");
    }
    if !(1..=MAX_FPS).contains(&fps) {
        bail!("invalid fps {fps} (must be in 1..={MAX_FPS})");
    }
    if !(1..=MAX_SLOTS).contains(&slot_count) {
        bail!("invalid slot_count {slot_count} (must be in 1..={MAX_SLOTS})");
    }
    let row_bytes = (width as usize)
        .checked_mul(4)
        .context("video row size overflow")?;
    let slot_bytes = row_bytes
        .checked_mul(height as usize)
        .context("video frame size overflow")?;
    let slot_stride = slot_bytes
        .checked_add(RING_SLOT_PADDING)
        .context("padded frame slot size overflow")?;
    let total_bytes = slot_stride
        .checked_mul(slot_count as usize)
        .filter(|&n| n > 0 && n <= MAX_RING_BYTES && i64::try_from(n).is_ok())
        .with_context(|| format!("frame ring size exceeds limit ({MAX_RING_BYTES} bytes)"))?;
    Ok(RingLayout {
        width,
        height,
        fps,
        slot_count,
        row_bytes,
        slot_bytes,
        slot_stride,
        total_bytes,
    })
}

/// Validates that `codec` is one of the allowed hardware encoders.
pub fn validate_codec(codec: &str) -> Result<()> {
    if !ALLOWED_GPU_CODECS.contains(&codec) {
        bail!("encoder '{codec}' is not allowed in the GPU helper");
    }
    Ok(())
}

/// Validates that a VA-API render node path matches `/dev/dri/renderD<digits>`.
pub fn validate_render_device(path: &str) -> Result<()> {
    if path.len() > MAX_RENDER_DEVICE_BYTES {
        bail!("render device path is too long");
    }
    let Some(digits) = path.strip_prefix("/dev/dri/renderD") else {
        bail!("render device '{path}' must start with /dev/dri/renderD");
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        bail!("render device '{path}' must end with ASCII digits");
    }
    Ok(())
}

/// Validates a single-component temporary output filename (`<dirfd>/<basename>`).
/// Rejects path separators, NULs, `.`, `..`, and names that do not match ShareX's temp pattern.
pub fn validate_temp_basename(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > MAX_BASENAME_BYTES {
        bail!("temp basename length is invalid");
    }
    if name == "." || name == ".." {
        bail!("temp basename must not be '.' or '..'");
    }
    if name.contains('/') || name.contains('\\') || name.contains('\0') {
        bail!("temp basename must not contain path separators or NUL");
    }
    if !name.starts_with('.') || !name.contains(".tmp.") {
        bail!("temp basename '{name}' does not match ShareX temporary file format");
    }
    Ok(())
}

/// Exact file identity used by the helper watchdog to unlink only the parent's temp file if the parent dies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CleanupTarget {
    pub basename: String,
    pub dev: u64,
    pub ino: u64,
}

impl CleanupTarget {
    pub fn validate(&self) -> Result<()> {
        validate_temp_basename(&self.basename)
    }
}

/// Parameters sent from parent to helper when opening a GPU encoder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenRequest {
    pub version: u32,
    pub codec: String,
    pub render_device: Option<String>,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bit_rate: u64,
    pub key_interval: u32,
    pub options: Vec<(String, String)>,
    pub slot_count: u32,
    pub cleanup: Option<CleanupTarget>,
}

impl OpenRequest {
    /// Validates every field on both parent and helper sides.
    pub fn validate(&self) -> Result<RingLayout> {
        if self.version != PROTOCOL_VERSION {
            bail!("unsupported helper protocol version {} (expected {PROTOCOL_VERSION})", self.version);
        }
        validate_codec(&self.codec)?;
        if self.codec == "h264_vaapi" {
            let dev = self
                .render_device
                .as_deref()
                .context("h264_vaapi requires a render device path")?;
            validate_render_device(dev)?;
        } else if self.render_device.is_some() {
            bail!("unexpected render device for codec '{}'", self.codec);
        }
        if self.options.len() > MAX_OPTIONS {
            bail!("too many encoder options ({})", self.options.len());
        }
        for (k, v) in &self.options {
            if k.is_empty() || k.len() > MAX_OPTION_STR_LEN || k.contains('\0') {
                bail!("invalid encoder option key");
            }
            if v.len() > MAX_OPTION_STR_LEN || v.contains('\0') {
                bail!("invalid encoder option value for '{k}'");
            }
        }
        if let Some(cleanup) = &self.cleanup {
            cleanup.validate()?;
        }
        validate_geometry(self.width, self.height, self.fps, self.slot_count)
    }
}

/// Portable representation of FFmpeg's `EncodedVideoParams`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WireVideoParams {
    pub codec_id: i32,
    pub codec_tag: u32,
    pub format: i32,
    pub width: u32,
    pub height: u32,
    pub time_base_num: i32,
    pub time_base_den: i32,
    pub frame_rate_num: i32,
    pub frame_rate_den: i32,
    pub sar_num: i32,
    pub sar_den: i32,
    pub color_range: i32,
    pub color_primaries: i32,
    pub color_trc: i32,
    pub color_space: i32,
    pub extradata: Vec<u8>,
}

impl WireVideoParams {
    pub fn validate(&self) -> Result<()> {
        if self.width < 2 || self.width > MAX_DIM || self.height < 2 || self.height > MAX_DIM {
            bail!("helper returned invalid video dimensions {}x{}", self.width, self.height);
        }
        if self.time_base_num <= 0 || self.time_base_den <= 0 {
            bail!("helper returned invalid time base {}/{}", self.time_base_num, self.time_base_den);
        }
        if self.extradata.len() > MAX_EXTRADATA_BYTES {
            bail!("helper returned oversized extradata ({} bytes)", self.extradata.len());
        }
        Ok(())
    }
}

/// One encoded packet returned by the helper.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WirePacket {
    pub data: Vec<u8>,
    pub pts: Option<i64>,
    pub dts: Option<i64>,
    pub duration: i64,
    pub flags: i32,
    pub time_base_num: i32,
    pub time_base_den: i32,
}

impl WirePacket {
    pub fn validate(&self) -> Result<()> {
        if self.data.len() > MAX_PACKET_BYTES {
            bail!("encoded packet exceeds size limit ({} bytes)", self.data.len());
        }
        if self.time_base_num <= 0 || self.time_base_den <= 0 {
            bail!("encoded packet has invalid time base {}/{}", self.time_base_num, self.time_base_den);
        }
        Ok(())
    }
}

/// Messages sent from the parent ShareX process to the GPU helper.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParentMsg {
    Open(OpenRequest),
    Encode { slot: u32, pts: i64 },
    Flush,
    Abort,
    DisarmCleanup,
}

/// Messages sent from the GPU helper back to the parent ShareX process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HelperMsg {
    Ready(WireVideoParams),
    Packets(Vec<WirePacket>),
    CleanupDisarmed,
    Error(String),
}

struct WireWriter(Vec<u8>);

impl WireWriter {
    fn new(tag: u8) -> Self {
        Self(vec![tag])
    }

    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }

    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn i32(&mut self, v: i32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn i64(&mut self, v: i64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }

    fn opt_i64(&mut self, v: Option<i64>) {
        match v {
            Some(n) => {
                self.u8(1);
                self.i64(n);
            }
            None => self.u8(0),
        }
    }

    fn bytes(&mut self, b: &[u8]) -> Result<()> {
        let len = u32::try_from(b.len()).context("wire byte field too large")?;
        self.u32(len);
        self.0.extend_from_slice(b);
        Ok(())
    }

    fn str(&mut self, s: &str) -> Result<()> {
        self.bytes(s.as_bytes())
    }

    fn opt_str(&mut self, s: Option<&str>) -> Result<()> {
        match s {
            Some(s) => {
                self.u8(1);
                self.str(s)
            }
            None => {
                self.u8(0);
                Ok(())
            }
        }
    }

    fn finish(self) -> Result<Vec<u8>> {
        if self.0.len() > MAX_CONTROL_BYTES {
            bail!("wire message exceeds limit ({} bytes)", self.0.len());
        }
        Ok(self.0)
    }
}

struct WireReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> WireReader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(n).context("wire message truncated")?;
        if end > self.buf.len() {
            bail!("wire message truncated");
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }

    fn i64(&mut self) -> Result<i64> {
        Ok(i64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }

    fn opt_i64(&mut self) -> Result<Option<i64>> {
        match self.u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.i64()?)),
            other => bail!("invalid optional i64 marker {other}"),
        }
    }

    fn bytes(&mut self, max_len: usize) -> Result<Vec<u8>> {
        let len = self.u32()? as usize;
        if len > max_len {
            bail!("wire byte field exceeds limit ({len} > {max_len})");
        }
        Ok(self.take(len)?.to_vec())
    }

    fn str(&mut self, max_len: usize) -> Result<String> {
        let bytes = self.bytes(max_len)?;
        String::from_utf8(bytes).context("wire string is not valid UTF-8")
    }

    fn opt_str(&mut self, max_len: usize) -> Result<Option<String>> {
        match self.u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.str(max_len)?)),
            other => bail!("invalid optional string marker {other}"),
        }
    }

    fn finish(self) -> Result<()> {
        if self.pos != self.buf.len() {
            bail!("wire message has {} trailing bytes", self.buf.len() - self.pos);
        }
        Ok(())
    }
}

impl ParentMsg {
    pub fn encode(&self) -> Result<Vec<u8>> {
        match self {
            Self::Open(req) => {
                req.validate()?;
                let mut w = WireWriter::new(TAG_OPEN);
                w.u32(req.version);
                w.str(&req.codec)?;
                w.opt_str(req.render_device.as_deref())?;
                w.u32(req.width);
                w.u32(req.height);
                w.u32(req.fps);
                w.u64(req.bit_rate);
                w.u32(req.key_interval);
                w.u32(req.options.len() as u32);
                for (k, v) in &req.options {
                    w.str(k)?;
                    w.str(v)?;
                }
                w.u32(req.slot_count);
                match &req.cleanup {
                    Some(c) => {
                        w.u8(1);
                        w.str(&c.basename)?;
                        w.u64(c.dev);
                        w.u64(c.ino);
                    }
                    None => w.u8(0),
                }
                w.finish()
            }
            Self::Encode { slot, pts } => {
                let mut w = WireWriter::new(TAG_ENCODE);
                w.u32(*slot);
                w.i64(*pts);
                w.finish()
            }
            Self::Flush => WireWriter::new(TAG_FLUSH).finish(),
            Self::Abort => WireWriter::new(TAG_ABORT).finish(),
            Self::DisarmCleanup => WireWriter::new(TAG_DISARM_CLEANUP).finish(),
        }
    }

    pub fn decode(frame: &[u8]) -> Result<Self> {
        let mut r = WireReader::new(frame);
        let msg = match r.u8()? {
            TAG_OPEN => {
                let version = r.u32()?;
                let codec = r.str(64)?;
                let render_device = r.opt_str(MAX_RENDER_DEVICE_BYTES)?;
                let width = r.u32()?;
                let height = r.u32()?;
                let fps = r.u32()?;
                let bit_rate = r.u64()?;
                let key_interval = r.u32()?;
                let opt_count = r.u32()? as usize;
                if opt_count > MAX_OPTIONS {
                    bail!("too many encoder options ({opt_count})");
                }
                let mut options = Vec::with_capacity(opt_count);
                for _ in 0..opt_count {
                    let k = r.str(MAX_OPTION_STR_LEN)?;
                    let v = r.str(MAX_OPTION_STR_LEN)?;
                    options.push((k, v));
                }
                let slot_count = r.u32()?;
                let cleanup = match r.u8()? {
                    0 => None,
                    1 => {
                        let basename = r.str(MAX_BASENAME_BYTES)?;
                        let dev = r.u64()?;
                        let ino = r.u64()?;
                        Some(CleanupTarget { basename, dev, ino })
                    }
                    other => bail!("invalid cleanup marker {other}"),
                };
                let req = OpenRequest {
                    version,
                    codec,
                    render_device,
                    width,
                    height,
                    fps,
                    bit_rate,
                    key_interval,
                    options,
                    slot_count,
                    cleanup,
                };
                req.validate()?;
                Self::Open(req)
            }
            TAG_ENCODE => Self::Encode { slot: r.u32()?, pts: r.i64()? },
            TAG_FLUSH => Self::Flush,
            TAG_ABORT => Self::Abort,
            TAG_DISARM_CLEANUP => Self::DisarmCleanup,
            other => bail!("unknown parent message tag {other}"),
        };
        r.finish()?;
        Ok(msg)
    }
}

impl HelperMsg {
    pub fn encode(&self) -> Result<Vec<u8>> {
        match self {
            Self::Ready(p) => {
                p.validate()?;
                let mut w = WireWriter::new(TAG_READY);
                w.i32(p.codec_id);
                w.u32(p.codec_tag);
                w.i32(p.format);
                w.u32(p.width);
                w.u32(p.height);
                w.i32(p.time_base_num);
                w.i32(p.time_base_den);
                w.i32(p.frame_rate_num);
                w.i32(p.frame_rate_den);
                w.i32(p.sar_num);
                w.i32(p.sar_den);
                w.i32(p.color_range);
                w.i32(p.color_primaries);
                w.i32(p.color_trc);
                w.i32(p.color_space);
                w.bytes(&p.extradata)?;
                w.finish()
            }
            Self::Packets(packets) => {
                if packets.len() > MAX_PACKETS_PER_REPLY {
                    bail!("too many packets in helper reply ({})", packets.len());
                }
                let mut total_bytes = 0usize;
                let mut w = WireWriter::new(TAG_PACKETS);
                w.u32(packets.len() as u32);
                for p in packets {
                    p.validate()?;
                    total_bytes = total_bytes
                        .checked_add(p.data.len())
                        .filter(|&n| n <= MAX_PACKET_BYTES)
                        .context("combined packet payload exceeds size limit")?;
                    w.bytes(&p.data)?;
                    w.opt_i64(p.pts);
                    w.opt_i64(p.dts);
                    w.i64(p.duration);
                    w.i32(p.flags);
                    w.i32(p.time_base_num);
                    w.i32(p.time_base_den);
                }
                w.finish()
            }
            Self::CleanupDisarmed => WireWriter::new(TAG_CLEANUP_DISARMED).finish(),
            Self::Error(msg) => {
                let mut w = WireWriter::new(TAG_ERROR);
                let mut end = msg.len().min(MAX_ERROR_BYTES);
                while !msg.is_char_boundary(end) {
                    end -= 1;
                }
                w.str(&msg[..end])?;
                w.finish()
            }
        }
    }

    pub fn decode(frame: &[u8]) -> Result<Self> {
        let mut r = WireReader::new(frame);
        let msg = match r.u8()? {
            TAG_READY => {
                let p = WireVideoParams {
                    codec_id: r.i32()?,
                    codec_tag: r.u32()?,
                    format: r.i32()?,
                    width: r.u32()?,
                    height: r.u32()?,
                    time_base_num: r.i32()?,
                    time_base_den: r.i32()?,
                    frame_rate_num: r.i32()?,
                    frame_rate_den: r.i32()?,
                    sar_num: r.i32()?,
                    sar_den: r.i32()?,
                    color_range: r.i32()?,
                    color_primaries: r.i32()?,
                    color_trc: r.i32()?,
                    color_space: r.i32()?,
                    extradata: r.bytes(MAX_EXTRADATA_BYTES)?,
                };
                p.validate()?;
                Self::Ready(p)
            }
            TAG_PACKETS => {
                let count = r.u32()? as usize;
                if count > MAX_PACKETS_PER_REPLY {
                    bail!("too many packets in helper reply ({count})");
                }
                let mut total_bytes = 0usize;
                let mut packets = Vec::with_capacity(count);
                for _ in 0..count {
                    let remaining = MAX_PACKET_BYTES.saturating_sub(total_bytes);
                    let data = r.bytes(remaining)?;
                    total_bytes += data.len();
                    let p = WirePacket {
                        data,
                        pts: r.opt_i64()?,
                        dts: r.opt_i64()?,
                        duration: r.i64()?,
                        flags: r.i32()?,
                        time_base_num: r.i32()?,
                        time_base_den: r.i32()?,
                    };
                    p.validate()?;
                    packets.push(p);
                }
                Self::Packets(packets)
            }
            TAG_CLEANUP_DISARMED => Self::CleanupDisarmed,
            TAG_ERROR => Self::Error(r.str(MAX_ERROR_BYTES)?),
            other => bail!("unknown helper message tag {other}"),
        };
        r.finish()?;
        Ok(msg)
    }
}

/// Writes one `u32` little-endian length-prefixed frame.
#[cfg(test)]
pub fn write_frame<W: Write>(writer: &mut W, payload: &[u8]) -> Result<()> {
    if payload.is_empty() || payload.len() > MAX_CONTROL_BYTES {
        bail!("wire frame length {} out of bounds", payload.len());
    }
    let len = (payload.len() as u32).to_le_bytes();
    writer.write_all(&len).context("writing frame length")?;
    writer.write_all(payload).context("writing frame payload")?;
    writer.flush().context("flushing frame")
}

/// Reads one `u32` little-endian length-prefixed frame with strict upper-bound checking before allocation.
#[cfg(test)]
pub fn read_frame<R: Read>(reader: &mut R) -> Result<Vec<u8>> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf).context("reading frame length")?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_CONTROL_BYTES {
        bail!("wire frame length {len} out of bounds (max {MAX_CONTROL_BYTES})");
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).context("reading frame payload")?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn sample_open() -> OpenRequest {
        OpenRequest {
            version: PROTOCOL_VERSION,
            codec: "h264_vaapi".into(),
            render_device: Some("/dev/dri/renderD128".into()),
            width: 1920,
            height: 1080,
            fps: 60,
            bit_rate: 8_000_000,
            key_interval: 0,
            options: vec![("maxrate".into(), "8000000".into()), ("bufsize".into(), "16000000".into())],
            slot_count: 4,
            cleanup: Some(CleanupTarget {
                basename: ".clip.0123456789abcdef.tmp.mp4".into(),
                dev: 42,
                ino: 123_456,
            }),
        }
    }

    #[test]
    fn round_trips_parent_and_helper_messages() {
        let parents = [
            ParentMsg::Open(sample_open()),
            ParentMsg::Encode { slot: 2, pts: 123 },
            ParentMsg::Flush,
            ParentMsg::Abort,
            ParentMsg::DisarmCleanup,
        ];
        for msg in parents {
            let bytes = msg.encode().unwrap();
            let mut wire = Vec::new();
            write_frame(&mut wire, &bytes).unwrap();
            let read = read_frame(&mut Cursor::new(wire)).unwrap();
            assert_eq!(ParentMsg::decode(&read).unwrap(), msg);
        }

        let helpers = [
            HelperMsg::Ready(WireVideoParams {
                codec_id: 27,
                codec_tag: 0,
                format: 44,
                width: 1920,
                height: 1080,
                time_base_num: 1,
                time_base_den: 60,
                frame_rate_num: 60,
                frame_rate_den: 1,
                sar_num: 1,
                sar_den: 1,
                color_range: 1,
                color_primaries: 1,
                color_trc: 1,
                color_space: 1,
                extradata: vec![0, 0, 0, 1, 0x67],
            }),
            HelperMsg::Packets(vec![WirePacket {
                data: vec![1, 2, 3, 4],
                pts: Some(0),
                dts: None,
                duration: 1,
                flags: 1,
                time_base_num: 1,
                time_base_den: 60,
            }]),
            HelperMsg::CleanupDisarmed,
            HelperMsg::Error("driver failed".into()),
        ];
        for msg in helpers {
            let bytes = msg.encode().unwrap();
            let mut wire = Vec::new();
            write_frame(&mut wire, &bytes).unwrap();
            let read = read_frame(&mut Cursor::new(wire)).unwrap();
            assert_eq!(HelperMsg::decode(&read).unwrap(), msg);
        }
    }

    #[test]
    fn rejects_invalid_geometry_codecs_devices_and_basenames() {
        assert!(validate_geometry(1920, 1080, 60, 4).is_ok());
        assert!(validate_geometry(1921, 1080, 60, 4).is_err());
        assert!(validate_geometry(0, 1080, 60, 4).is_err());
        assert!(validate_geometry(MAX_DIM + 2, 1080, 60, 4).is_err());
        assert!(validate_geometry(1920, 1080, 0, 4).is_err());
        assert!(validate_geometry(1920, 1080, MAX_FPS + 1, 4).is_err());
        assert!(validate_geometry(1920, 1080, 60, 0).is_err());
        assert!(validate_geometry(1920, 1080, 60, MAX_SLOTS + 1).is_err());
        // Huge 16Kx16K x 8 slots exceeds MAX_RING_BYTES.
        assert!(validate_geometry(MAX_DIM, MAX_DIM, 60, MAX_SLOTS).is_err());

        let layout = validate_geometry(320, 180, 30, 2).unwrap();
        let frame_bytes = 320 * 180 * 4;
        assert_eq!(layout.slot_bytes, frame_bytes);
        assert_eq!(layout.slot_stride, frame_bytes + RING_SLOT_PADDING);
        assert_eq!(layout.total_bytes, layout.slot_stride * 2);
        assert_eq!(layout.slot_range(0).unwrap(), 0..frame_bytes);
        assert_eq!(layout.slot_padded_range(0).unwrap(), 0..frame_bytes + RING_SLOT_PADDING);
        assert_eq!(layout.slot_range(1).unwrap(), layout.slot_stride..layout.slot_stride + frame_bytes);
        assert_eq!(layout.slot_padded_range(1).unwrap(), layout.slot_stride..layout.total_bytes);
        assert!(layout.slot_range(2).is_err());
        assert!(layout.slot_padded_range(2).is_err());

        assert!(validate_codec("h264_vaapi").is_ok());
        assert!(validate_codec("h264_nvenc").is_ok());
        assert!(validate_codec("hevc_nvenc").is_ok());
        assert!(validate_codec("h264_v4l2m2m").is_ok());
        assert!(validate_codec("libx264").is_err());
        assert!(validate_codec("libx265").is_err());
        assert!(validate_codec("libopenh264").is_err());

        assert!(validate_render_device("/dev/dri/renderD128").is_ok());
        assert!(validate_render_device("/dev/dri/renderD0").is_ok());
        assert!(validate_render_device("/dev/dri/card0").is_err());
        assert!(validate_render_device("/dev/dri/renderD128/../card0").is_err());
        assert!(validate_render_device("/dev/dri/renderD").is_err());

        assert!(validate_temp_basename(".clip.abcd1234.tmp.mp4").is_ok());
        assert!(validate_temp_basename("clip.mp4").is_err());
        assert!(validate_temp_basename("../.clip.tmp.mp4").is_err());
        assert!(validate_temp_basename(".a/b.tmp.mp4").is_err());
        assert!(validate_temp_basename(".").is_err());
        assert!(validate_temp_basename("..").is_err());
        assert!(validate_temp_basename(".a\0b.tmp.mp4").is_err());
    }

    #[test]
    fn rejects_oversized_or_zero_wire_frames_and_trailing_bytes() {
        let zero = 0u32.to_le_bytes();
        assert!(read_frame(&mut Cursor::new(zero)).is_err());

        let huge = ((MAX_CONTROL_BYTES + 1) as u32).to_le_bytes();
        assert!(read_frame(&mut Cursor::new(huge)).is_err());

        let mut bytes = ParentMsg::Flush.encode().unwrap();
        bytes.push(0x99);
        assert!(ParentMsg::decode(&bytes).is_err());

        // Oversized combined packet reply is rejected.
        let half = (MAX_PACKET_BYTES / 2) + 1;
        let big = HelperMsg::Packets(vec![
            WirePacket {
                data: vec![0; half],
                pts: Some(0),
                dts: Some(0),
                duration: 1,
                flags: 0,
                time_base_num: 1,
                time_base_den: 60,
            },
            WirePacket {
                data: vec![0; half],
                pts: Some(1),
                dts: Some(1),
                duration: 1,
                flags: 0,
                time_base_num: 1,
                time_base_den: 60,
            },
        ]);
        assert!(big.encode().is_err());
    }
}
