//! Linux out-of-process runner for hardware video encoders (`h264_vaapi`, `h264_nvenc`, `h264_v4l2m2m`).
//!
//! Architecture:
//! - The parent ShareX process creates a private `socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC)` and a single
//!   `memfd_create` BGRA frame ring, then spawns `sharex --gpu-encode-helper <sock_fd> <mem_fd> [dir_fd]`.
//! - Probe runs (`cleanup = None`) encode one black frame and flush inside the helper so driver code never loads in
//!   ShareX before or during capture.
//! - Recording runs pass an open `dir_fd` for the parent temp folder plus an `O_PATH | O_NOFOLLOW` `file_fd`
//!   pinning the original temp file inode and `(basename, st_dev, st_ino)`. Keeping `file_fd` open prevents Linux from
//!   freeing and reusing the inode for a replacement file during cleanup. A dedicated watchdog thread in the helper
//!   polls the socket for `POLLHUP`/`POLLRDHUP`/`POLLERR` (without consuming protocol bytes); if the parent dies
//!   before sending `DisarmCleanup` (sent only after `fs::rename` succeeds), the watchdog verifies `file_fd` and
//!   `<dir_fd>/<basename>` `(S_ISREG, st_dev, st_ino)` via `fstat`/`fstatat(..., AT_SYMLINK_NOFOLLOW)`, calls
//!   `unlinkat`, and calls `_exit(1)` so no stray temp file or orphan helper remains even if the encode thread is hung
//!   in a userspace driver call.

use crate::gpu_protocol::{
    CleanupTarget, HELPER_FLAG, HelperMsg, OpenRequest, PROTOCOL_VERSION, ParentMsg, WirePacket,
    WireVideoParams, validate_geometry, validate_temp_basename,
};
use crate::mp4::{Mp4EncoderKind, Mp4Settings};
use crate::sys::linux::gpu_ring::{DeadlineSocket, HelperRing, ParentRing, clear_cloexec, socket_pair};
use anyhow::{Context, Result, anyhow, bail};
use sharex_ffmpeg::{EncodedVideoParams, Encoder, Frame, Output, Rational, Scaler, Upload, VideoSettings, sys};
use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub(crate) const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
pub(crate) const ENCODE_TIMEOUT: Duration = Duration::from_secs(5);
pub(crate) const FLUSH_TIMEOUT: Duration = Duration::from_secs(3);
pub(crate) const ABORT_TIMEOUT: Duration = Duration::from_millis(500);
pub(crate) const DISARM_TIMEOUT: Duration = Duration::from_millis(500);
const WAIT_GRACE: Duration = Duration::from_millis(500);

/// Number of frame slots for recording (`Automatic` queue capacity 3 + 1 in-flight).
pub(crate) const RECORD_RING_SLOTS: u32 = 4;
const PROBE_RING_SLOTS: u32 = 1;

/// Timeouts passed to [`GpuEncoderHelper`] (customizable in tests).
#[derive(Clone, Copy, Debug)]
pub(crate) struct HelperTimeouts {
    pub(crate) open: Duration,
    pub(crate) encode: Duration,
    pub(crate) flush: Duration,
    pub(crate) abort: Duration,
    pub(crate) disarm: Duration,
}

impl Default for HelperTimeouts {
    fn default() -> Self {
        Self {
            open: OPEN_TIMEOUT,
            encode: ENCODE_TIMEOUT,
            flush: FLUSH_TIMEOUT,
            abort: ABORT_TIMEOUT,
            disarm: DISARM_TIMEOUT,
        }
    }
}

/// Shareable handle to a parent `memfd` ring whose slots are exclusively owned one at a time via a slot pool channel.
pub(crate) struct ExclusiveRing {
    base: *mut u8,
    slot_bytes: usize,
    slot_stride: usize,
    total_bytes: usize,
    slot_count: u32,
    _ring: ParentRing,
}

// SAFETY: Access to each slot index is strictly exclusive across threads (enforced by passing `u32` slot tokens
// through the bounded `spare_slots` channel and `PictureQueue`). Disjoint slot byte slices never alias.
unsafe impl Send for ExclusiveRing {}
unsafe impl Sync for ExclusiveRing {}

impl ExclusiveRing {
    fn new(mut ring: ParentRing) -> Self {
        let layout = ring.layout();
        let base = ring.slot_mut(0).expect("slot 0 exists").as_mut_ptr();
        Self {
            base,
            slot_bytes: layout.slot_bytes,
            slot_stride: layout.slot_stride,
            total_bytes: layout.total_bytes,
            slot_count: layout.slot_count,
            _ring: ring,
        }
    }

    pub(crate) fn as_raw_fd(&self) -> RawFd {
        self._ring.as_raw_fd()
    }

    /// Writes tightly packed BGRA pixels into `slot`, leaving its trailing guard padding bytes untouched (zeroed).
    ///
    /// # Safety
    /// Caller must hold exclusive ownership of `slot`.
    pub(crate) unsafe fn write_slot(&self, slot: u32, bgra: &[u8]) -> Result<()> {
        if slot >= self.slot_count {
            bail!("frame slot {slot} out of range (slot_count={})", self.slot_count);
        }
        if bgra.len() < self.slot_bytes {
            bail!("the picture is smaller than the video");
        }
        let offset = (slot as usize)
            .checked_mul(self.slot_stride)
            .filter(|&o| o.checked_add(self.slot_stride).is_some_and(|e| e <= self.total_bytes))
            .context("frame slot offset overflow")?;
        // SAFETY: Caller has exclusive ownership of `slot`, and bounds were checked above.
        unsafe {
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), self.base.add(offset), self.slot_bytes);
        }
        Ok(())
    }

    /// Zero-fills `slot` (used by probes).
    ///
    /// # Safety
    /// Caller must hold exclusive ownership of `slot`.
    pub(crate) unsafe fn zero_slot(&self, slot: u32) -> Result<()> {
        if slot >= self.slot_count {
            bail!("frame slot {slot} out of range");
        }
        let offset = (slot as usize)
            .checked_mul(self.slot_stride)
            .filter(|&o| o.checked_add(self.slot_stride).is_some_and(|e| e <= self.total_bytes))
            .context("frame slot offset overflow")?;
        // SAFETY: Caller has exclusive ownership of `slot`, and bounds were checked above.
        unsafe {
            std::ptr::write_bytes(self.base.add(offset), 0, self.slot_bytes);
        }
        Ok(())
    }
}

/// Parent handle to a running GPU encoder helper process.
pub(crate) struct GpuEncoderHelper {
    child: Option<Child>,
    sock: DeadlineSocket,
    ring: Arc<ExclusiveRing>,
    params: EncodedVideoParams,
    timeouts: HelperTimeouts,
}

impl GpuEncoderHelper {
    /// Probes a GPU encoder candidate in an isolated helper process by encoding one black frame and flushing.
    pub(crate) fn probe(kind: &Mp4EncoderKind, s: &Mp4Settings) -> Result<()> {
        let mut helper = Self::spawn_and_open(
            kind,
            s,
            PROBE_RING_SLOTS,
            None,
            HelperTimeouts::default(),
            None,
        )?;
        // SAFETY: probe owns slot 0 exclusively.
        unsafe { helper.ring.zero_slot(0)? };
        let res = helper.encode_slot(0, 0).and_then(|_| helper.flush());
        if res.is_ok() {
            helper.disarm_and_wait();
        } else {
            helper.kill_and_reap();
        }
        res.map(|_| ())
    }

    /// Spawns a helper process for a recording, passes the `memfd` ring and optional cleanup `dirfd`/`file_fd`,
    /// and waits for `Ready`.
    #[cfg(test)]
    pub(crate) fn start(
        kind: &Mp4EncoderKind,
        s: &Mp4Settings,
        temp_path: &Path,
    ) -> Result<Self> {
        Self::spawn_and_open(
            kind,
            s,
            RECORD_RING_SLOTS,
            Some(temp_path),
            HelperTimeouts::default(),
            None,
        )
    }

    pub(crate) fn spawn_and_open(
        kind: &Mp4EncoderKind,
        s: &Mp4Settings,
        slot_count: u32,
        temp_path: Option<&Path>,
        timeouts: HelperTimeouts,
        command_override: Option<Command>,
    ) -> Result<Self> {
        let pinned = temp_path.map(PinnedCleanup::open).transpose()?;
        Self::spawn_and_open_pinned(
            kind,
            s,
            slot_count,
            pinned.as_ref(),
            timeouts,
            command_override,
        )
    }

    pub(crate) fn spawn_and_open_pinned(
        kind: &Mp4EncoderKind,
        s: &Mp4Settings,
        slot_count: u32,
        pinned: Option<&PinnedCleanup>,
        timeouts: HelperTimeouts,
        command_override: Option<Command>,
    ) -> Result<Self> {
        let render_device = match kind {
            Mp4EncoderKind::Vaapi { render_device } => Some(
                render_device
                    .to_str()
                    .context("VA-API render device path is not valid UTF-8")?
                    .to_owned(),
            ),
            Mp4EncoderKind::Nvenc | Mp4EncoderKind::NvencHevc | Mp4EncoderKind::V4l2M2m => None,
            _ => bail!("{} is not a hardware encoder of Linux", kind.info().name),
        };
        let layout = validate_geometry(s.width, s.height, s.fps, slot_count)?;
        let cleanup = pinned.map(|p| p.target.clone());
        let cleanup_raw = pinned.map(|p| (p.dir_fd.as_raw_fd(), p.file_fd.as_raw_fd()));
        let req = OpenRequest {
            version: PROTOCOL_VERSION,
            codec: kind.codec().to_owned(),
            render_device,
            width: s.width,
            height: s.height,
            fps: s.fps,
            bit_rate: s.video.bit_rate().into(),
            key_interval: s.key_interval(),
            options: kind
                .options(&s.video)
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v))
                .collect(),
            slot_count,
            cleanup,
        };
        req.validate()?;

        let ring = Arc::new(ExclusiveRing::new(ParentRing::create(layout)?));
        let (parent_sock, child_sock) = socket_pair()?;
        let sock = DeadlineSocket::new(parent_sock)?;

        let sock_raw = child_sock.as_raw_fd();
        let mem_raw = ring.as_raw_fd();

        let mut cmd = match command_override {
            Some(cmd) => cmd,
            None => default_helper_command()?,
        };
        cmd.arg(sock_raw.to_string()).arg(mem_raw.to_string());
        if let Some((dir_raw, file_raw)) = cleanup_raw {
            cmd.arg(dir_raw.to_string()).arg(file_raw.to_string());
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: `clear_cloexec` calls only `fcntl(fd, F_SETFD, 0)`, which is async-signal-safe.
        unsafe {
            cmd.pre_exec(move || {
                if clear_cloexec(sock_raw) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if clear_cloexec(mem_raw) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if let Some((dir_raw, file_raw)) = cleanup_raw {
                    if clear_cloexec(dir_raw) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if clear_cloexec(file_raw) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        let child = cmd.spawn().context("spawning GPU encoder helper process")?;
        drop(child_sock);

        let mut helper = Self {
            child: Some(child),
            sock,
            ring,
            params: EncodedVideoParams {
                codec_id: sys::AV_CODEC_ID_H264,
                codec_tag: 0,
                format: sys::AV_PIX_FMT_NV12,
                width: s.width,
                height: s.height,
                time_base: Rational::new(1, s.fps as i32),
                frame_rate: Rational::new(s.fps as i32, 1),
                sample_aspect_ratio: Rational::new(1, 1),
                color_range: sys::AVCOL_RANGE_MPEG,
                color_primaries: sys::AVCOL_PRI_BT709,
                color_trc: sys::AVCOL_TRC_BT709,
                color_space: sys::AVCOL_SPC_BT709,
                extradata: Vec::new(),
            },
            timeouts,
        };

        let open_res = (|| -> Result<EncodedVideoParams> {
            let payload = ParentMsg::Open(req).encode()?;
            helper.sock.write_frame(&payload, timeouts.open)?;
            let reply_bytes = helper.sock.read_frame(timeouts.open)?;
            match HelperMsg::decode(&reply_bytes)? {
                HelperMsg::Ready(params) => Ok(wire_to_params(params)?),
                HelperMsg::Error(msg) => bail!("{msg}"),
                other => bail!("unexpected helper response during open: {other:?}"),
            }
        })();
        match open_res {
            Ok(params) => {
                helper.params = params;
                Ok(helper)
            }
            Err(err) => {
                helper.kill_and_reap();
                Err(err)
            }
        }
    }

    pub(crate) fn ring(&self) -> Arc<ExclusiveRing> {
        Arc::clone(&self.ring)
    }

    pub(crate) fn set_abort_flag(&mut self, abort: Arc<AtomicBool>) {
        self.sock.set_abort_flag(abort);
    }

    pub(crate) fn params(&self) -> &EncodedVideoParams {
        &self.params
    }

    #[cfg(test)]
    pub(crate) fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    pub(crate) fn encode_slot(&mut self, slot: u32, pts: i64) -> Result<Vec<WirePacket>> {
        let res = (|| -> Result<Vec<WirePacket>> {
            let payload = ParentMsg::Encode { slot, pts }.encode()?;
            self.sock.write_frame(&payload, self.timeouts.encode)?;
            let reply_bytes = self.sock.read_frame(self.timeouts.encode)?;
            match HelperMsg::decode(&reply_bytes)? {
                HelperMsg::Packets(packets) => Ok(packets),
                HelperMsg::Error(msg) => bail!("{msg}"),
                other => bail!("unexpected helper response during encode: {other:?}"),
            }
        })();
        if res.is_err() {
            self.kill_and_reap();
        }
        res
    }

    pub(crate) fn flush(&mut self) -> Result<Vec<WirePacket>> {
        let res = (|| -> Result<Vec<WirePacket>> {
            let payload = ParentMsg::Flush.encode()?;
            self.sock.write_frame(&payload, self.timeouts.flush)?;
            let reply_bytes = self.sock.read_frame(self.timeouts.flush)?;
            match HelperMsg::decode(&reply_bytes)? {
                HelperMsg::Packets(packets) => Ok(packets),
                HelperMsg::Error(msg) => bail!("{msg}"),
                other => bail!("unexpected helper response during flush: {other:?}"),
            }
        })();
        if res.is_err() {
            self.kill_and_reap();
        }
        res
    }

    /// Disarms parent-death temp cleanup after `fs::rename` succeeds (or after the parent itself removed the temp
    /// file) and waits for the helper to exit cleanly.
    pub(crate) fn disarm_and_wait(&mut self) {
        if self.child.is_none() {
            return;
        }
        let ok = ParentMsg::DisarmCleanup
            .encode()
            .and_then(|p| self.sock.write_frame(&p, self.timeouts.disarm))
            .and_then(|_| self.sock.read_frame(self.timeouts.disarm))
            .and_then(|b| HelperMsg::decode(&b))
            .is_ok_and(|msg| matches!(msg, HelperMsg::CleanupDisarmed));
        if ok && self.wait_with_timeout(WAIT_GRACE) {
            return;
        }
        self.kill_and_reap();
    }

    /// Best-effort abort notification followed by bounded exit wait and `SIGKILL` fallback.
    pub(crate) fn abort_and_reap(&mut self) {
        if self.child.is_none() {
            return;
        }
        if let Ok(payload) = ParentMsg::Abort.encode() {
            let _ = self.sock.write_frame(&payload, self.timeouts.abort);
        }
        if self.wait_with_timeout(self.timeouts.abort) {
            return;
        }
        self.kill_and_reap();
    }

    /// Immediately terminates the helper process and reaps it with a bounded wait so a delayed kernel kill
    /// cannot block the recorder path indefinitely.
    pub(crate) fn kill_and_reap(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = reap_child_bounded(child, WAIT_GRACE);
        }
    }

    fn wait_with_timeout(&mut self, timeout: Duration) -> bool {
        let Some(child) = self.child.as_mut() else {
            return true;
        };
        let deadline = Instant::now() + timeout;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => {
                    self.child = None;
                    return true;
                }
                Ok(None) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(5));
                }
                _ => return false,
            }
        }
    }
}

/// Waits up to `grace` for `child` to exit; if the kernel delays reaping (e.g. D-state), moves the blocking
/// `wait()` onto a detached reaper thread so the caller returns promptly without leaking a permanent zombie.
fn reap_child_bounded(mut child: Child, grace: Duration) -> bool {
    let deadline = Instant::now() + grace;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(5));
            }
            _ => {
                let _ = thread::Builder::new()
                    .name("sharex-gpu-reaper".into())
                    .spawn(move || {
                        let _ = child.wait();
                    });
                return false;
            }
        }
    }
}

impl Drop for GpuEncoderHelper {
    fn drop(&mut self) {
        self.kill_and_reap();
    }
}

/// Pinned identity of a temporary output file.
///
/// Holding `file_fd` (`O_PATH | O_NOFOLLOW | O_CLOEXEC`) keeps the original inode allocated on Linux
/// for the entire cleanup lifetime, preventing the kernel from freeing and reusing `(st_dev, st_ino)`
/// for a replacement file created at the same path.
pub(crate) struct PinnedCleanup {
    pub(crate) dir_fd: OwnedFd,
    pub(crate) file_fd: OwnedFd,
    pub(crate) target: CleanupTarget,
}

impl PinnedCleanup {
    /// Opens the parent directory and pins `temp_path` via `O_PATH | O_NOFOLLOW | O_CLOEXEC`,
    /// verifying via `fstat` that it is a regular file before recording `(dev, ino)`.
    pub(crate) fn open(temp_path: &Path) -> Result<Self> {
        let parent = temp_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let basename = temp_path
            .file_name()
            .and_then(|n| n.to_str())
            .context("temp output basename is not valid UTF-8")?
            .to_owned();
        validate_temp_basename(&basename)?;

        let c_dir = CString::new(parent.as_os_str().as_bytes())
            .context("temp output directory contains NUL")?;
        let raw_dir = unsafe {
            libc::open(c_dir.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC)
        };
        if raw_dir < 0 {
            bail!("opening temp directory {}: {}", parent.display(), std::io::Error::last_os_error());
        }
        // SAFETY: `open` returned a valid owned directory fd.
        let dir_fd = unsafe { OwnedFd::from_raw_fd(raw_dir) };

        let c_name = CString::new(basename.as_str())
            .context("temp output basename contains NUL")?;
        let raw_file = unsafe {
            libc::openat(
                dir_fd.as_raw_fd(),
                c_name.as_ptr(),
                libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if raw_file < 0 {
            bail!("pinning temp file {}: {}", temp_path.display(), std::io::Error::last_os_error());
        }
        // SAFETY: `openat` returned a valid owned O_PATH fd.
        let file_fd = unsafe { OwnedFd::from_raw_fd(raw_file) };

        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(file_fd.as_raw_fd(), &mut st) } < 0 {
            bail!("fstat on temp file {}: {}", temp_path.display(), std::io::Error::last_os_error());
        }
        if (st.st_mode & libc::S_IFMT) != libc::S_IFREG {
            bail!("temp output path {} is not a regular file", temp_path.display());
        }
        let target = CleanupTarget {
            basename,
            dev: st.st_dev,
            ino: st.st_ino,
        };
        target.validate()?;
        Ok(Self { dir_fd, file_fd, target })
    }

    /// Validates inherited helper cleanup descriptors against `target`.
    pub(crate) fn from_inherited(dir_fd: OwnedFd, file_fd: OwnedFd, target: CleanupTarget) -> Result<Self> {
        target.validate()?;
        check_fd_type(dir_fd.as_raw_fd(), libc::S_IFDIR, "temp dir")?;
        check_fd_type(file_fd.as_raw_fd(), libc::S_IFREG, "temp file")?;
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(file_fd.as_raw_fd(), &mut st) } < 0 {
            bail!("fstat on temp file failed: {}", std::io::Error::last_os_error());
        }
        if (st.st_mode & libc::S_IFMT) != libc::S_IFREG {
            bail!("inherited temp file fd is not a regular file");
        }
        if st.st_dev != target.dev || st.st_ino != target.ino {
            bail!("inherited temp file fd does not match cleanup target");
        }
        Ok(Self { dir_fd, file_fd, target })
    }
}

fn params_to_wire(p: &EncodedVideoParams) -> WireVideoParams {
    WireVideoParams {
        codec_id: p.codec_id,
        codec_tag: p.codec_tag,
        format: p.format,
        width: p.width,
        height: p.height,
        time_base_num: p.time_base.num,
        time_base_den: p.time_base.den,
        frame_rate_num: p.frame_rate.num,
        frame_rate_den: p.frame_rate.den,
        sar_num: p.sample_aspect_ratio.num,
        sar_den: p.sample_aspect_ratio.den,
        color_range: p.color_range,
        color_primaries: p.color_primaries,
        color_trc: p.color_trc,
        color_space: p.color_space,
        extradata: p.extradata.clone(),
    }
}

fn wire_to_params(p: WireVideoParams) -> Result<EncodedVideoParams> {
    p.validate()?;
    Ok(EncodedVideoParams {
        codec_id: p.codec_id,
        codec_tag: p.codec_tag,
        format: p.format,
        width: p.width,
        height: p.height,
        time_base: Rational::new(p.time_base_num, p.time_base_den),
        frame_rate: Rational::new(p.frame_rate_num, p.frame_rate_den),
        sample_aspect_ratio: Rational::new(p.sar_num, p.sar_den),
        color_range: p.color_range,
        color_primaries: p.color_primaries,
        color_trc: p.color_trc,
        color_space: p.color_space,
        extradata: p.extradata,
    })
}

/// Checks command-line arguments at the very start of `sharex::main`.
/// Returns `Some(exit_code)` when invoked in hidden GPU encoder helper mode.
pub fn maybe_run_gpu_encode_helper(args: &[String]) -> Option<i32> {
    if args.first().map(String::as_str) != Some(HELPER_FLAG) {
        return None;
    }
    Some(run_helper_cli(&args[1..]))
}

struct CliFds {
    sock: RawFd,
    mem: RawFd,
    cleanup: Option<(RawFd, RawFd)>,
}

pub(crate) fn run_helper_cli(args: &[String]) -> i32 {
    let parse_fd = |s: &str| -> Result<RawFd> {
        let fd: RawFd = s.parse().context("invalid fd number")?;
        if fd < 3 {
            bail!("helper fd must be >= 3 (got {fd})");
        }
        Ok(fd)
    };
    let parsed = (|| -> Result<CliFds> {
        if args.len() != 2 && args.len() != 4 {
            bail!("expected 2 or 4 fd arguments");
        }
        let sock = parse_fd(&args[0])?;
        let mem = parse_fd(&args[1])?;
        let cleanup = if args.len() == 4 {
            Some((parse_fd(&args[2])?, parse_fd(&args[3])?))
        } else {
            None
        };
        if sock == mem {
            bail!("helper fds must be distinct");
        }
        if let Some((dir_fd, file_fd)) = cleanup
            && (dir_fd == sock
                || dir_fd == mem
                || file_fd == sock
                || file_fd == mem
                || file_fd == dir_fd)
        {
            bail!("helper fds must be distinct");
        }
        Ok(CliFds { sock, mem, cleanup })
    })();
    let CliFds {
        sock: sock_fd,
        mem: mem_fd,
        cleanup: cleanup_fds,
    } = match parsed {
        Ok(fds) => fds,
        Err(_) => return 2,
    };
    // Validate inherited descriptor types before constructing OwnedFd so bogus arguments
    // neither close unrelated descriptors nor violate OwnedFd's validity precondition.
    if check_fd_type(sock_fd, libc::S_IFSOCK, "socket").is_err()
        || check_fd_type(mem_fd, libc::S_IFREG, "memfd").is_err()
        || cleanup_fds.is_some_and(|(d, f)| {
            check_fd_type(d, libc::S_IFDIR, "temp dir").is_err()
                || check_fd_type(f, libc::S_IFREG, "temp file").is_err()
        })
    {
        return 2;
    }
    // SAFETY: fds were validated open with the expected types above and passed with FD_CLOEXEC cleared.
    let (sock, mem, cleanup) = unsafe {
        (
            OwnedFd::from_raw_fd(sock_fd),
            OwnedFd::from_raw_fd(mem_fd),
            cleanup_fds.map(|(d, f)| (OwnedFd::from_raw_fd(d), OwnedFd::from_raw_fd(f))),
        )
    };
    match run_helper_session(sock, mem, cleanup) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

fn check_fd_type(fd: RawFd, expected_kind: u32, label: &str) -> Result<()> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut st) } < 0 {
        bail!("fstat on {label} failed: {}", std::io::Error::last_os_error());
    }
    if (st.st_mode & libc::S_IFMT) != expected_kind {
        bail!("inherited {label} fd has unexpected file type");
    }
    Ok(())
}

/// Checks that `cleanup.file_fd` still refers to the original regular file matching `cleanup.target`
/// and that `<dir_fd>/<basename>` is still a regular file (never a symlink) with that exact inode.
/// Because `file_fd` stays open, Linux cannot free and reuse the original `(dev, ino)` for a replacement.
pub(crate) fn matches_pinned_target(cleanup: &PinnedCleanup) -> bool {
    if cleanup.target.validate().is_err() {
        return false;
    }
    let Ok(c_name) = CString::new(cleanup.target.basename.as_str()) else {
        return false;
    };
    let mut pinned: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(cleanup.file_fd.as_raw_fd(), &mut pinned) } != 0 {
        return false;
    }
    if (pinned.st_mode & libc::S_IFMT) != libc::S_IFREG {
        return false;
    }
    if pinned.st_dev != cleanup.target.dev || pinned.st_ino != cleanup.target.ino {
        return false;
    }
    let mut current: libc::stat = unsafe { std::mem::zeroed() };
    let stat_rc = unsafe {
        libc::fstatat(
            cleanup.dir_fd.as_raw_fd(),
            c_name.as_ptr(),
            &mut current,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if stat_rc != 0 {
        return false;
    }
    if (current.st_mode & libc::S_IFMT) != libc::S_IFREG {
        return false;
    }
    current.st_dev == pinned.st_dev && current.st_ino == pinned.st_ino
}

/// Deletes `<dir_fd>/<basename>` only if `file_fd` still pins the original regular file and the
/// directory entry still refers to that exact inode (never a symlink or a replacement file).
pub(crate) fn unlink_if_matches(cleanup: &PinnedCleanup) -> bool {
    if !matches_pinned_target(cleanup) {
        return false;
    }
    let Ok(c_name) = CString::new(cleanup.target.basename.as_str()) else {
        return false;
    };
    unsafe { libc::unlinkat(cleanup.dir_fd.as_raw_fd(), c_name.as_ptr(), 0) == 0 }
}

/// Renames `<dir_fd>/<basename>` to `final_path` only if `file_fd` still pins the original regular
/// file and the directory entry still refers to that exact inode (never a symlink or replacement).
pub(crate) fn rename_if_matches(cleanup: &PinnedCleanup, final_path: &Path) -> std::io::Result<()> {
    if !matches_pinned_target(cleanup) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "temporary output file was replaced or is no longer a regular file",
        ));
    }
    let c_src = CString::new(cleanup.target.basename.as_str()).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "temp output basename contains NUL")
    })?;
    let c_dst = CString::new(final_path.as_os_str().as_bytes()).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "final output path contains NUL")
    })?;
    let rc = unsafe {
        libc::renameat(cleanup.dir_fd.as_raw_fd(), c_src.as_ptr(), libc::AT_FDCWD, c_dst.as_ptr())
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn spawn_watchdog(
    sock_fd: RawFd,
    cleanup: Arc<Option<PinnedCleanup>>,
    disarmed: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("sharex-gpu-watchdog".into())
        .spawn(move || {
            while !done.load(Ordering::Acquire) {
                let mut pfd = libc::pollfd {
                    fd: sock_fd,
                    events: libc::POLLRDHUP,
                    revents: 0,
                };
                let rc = unsafe { libc::poll(&mut pfd, 1, 50) };
                if done.load(Ordering::Acquire) {
                    return;
                }
                if rc < 0 {
                    if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                        continue;
                    }
                    // Poll error on control socket: treat as disconnect.
                } else if rc == 0
                    || pfd.revents & (libc::POLLHUP | libc::POLLRDHUP | libc::POLLERR | libc::POLLNVAL) == 0
                {
                    continue;
                }
                if !disarmed.load(Ordering::Acquire)
                    && let Some(pinned) = cleanup.as_ref()
                {
                    let _ = unlink_if_matches(pinned);
                }
                // Exit immediately even if the encode thread is blocked inside a userspace GPU driver call.
                unsafe { libc::_exit(1) };
            }
        })
        .expect("spawning GPU helper watchdog thread")
}

struct HelperEncoder {
    encoder: Encoder,
    scaler: Scaler,
    upload: Option<Upload>,
    pix_fmt: sys::AVPixelFormat,
    width: u32,
    height: u32,
    _dummy_output: Output,
}

impl HelperEncoder {
    fn open(req: &OpenRequest) -> Result<Self> {
        sharex_ffmpeg::init()?;
        let dummy_output = Output::for_format("mp4")?;
        let pix_fmt = if req.codec == "h264_vaapi" {
            sys::AV_PIX_FMT_NV12
        } else {
            sys::AV_PIX_FMT_YUV420P
        };
        let option_refs: Vec<(&str, String)> = req
            .options
            .iter()
            .map(|(k, v)| (k.as_str(), v.clone()))
            .collect();
        let settings = VideoSettings {
            width: req.width,
            height: req.height,
            frame_rate: Rational::new(req.fps as i32, 1),
            format: pix_fmt,
            bit_rate: req.bit_rate,
            key_interval: req.key_interval,
            options: &option_refs,
        };
        let mut upload = None;
        let encoder = if req.codec == "h264_vaapi" {
            let dev = req
                .render_device
                .as_deref()
                .context("h264_vaapi requires a render device")?;
            let mut like = Frame::video(pix_fmt, req.width, req.height)?;
            like.set_color(sys::AVCOL_SPC_BT709, sys::AVCOL_RANGE_MPEG);
            let card = upload.insert(Upload::vaapi(Path::new(dev), &like, settings.frame_rate.inverse())?);
            Encoder::video_uploaded(&req.codec, &dummy_output, &settings, card)?
        } else {
            Encoder::video(&req.codec, &dummy_output, &settings)?
        };
        Ok(Self {
            encoder,
            scaler: Scaler::default(),
            upload,
            pix_fmt,
            width: req.width,
            height: req.height,
            _dummy_output: dummy_output,
        })
    }

    fn encode_frame(&mut self, slot_bytes: &[u8], pts: i64) -> Result<Vec<WirePacket>> {
        const _: () = assert!(crate::gpu_protocol::RING_SLOT_PADDING >= sharex_ffmpeg::SWSCALE_INPUT_PADDING);
        let mut picture = self.scaler.convert_bgra_bytes(
            slot_bytes,
            self.width,
            self.height,
            self.pix_fmt,
            self.width,
            self.height,
        )?;
        if let Some(upload) = &mut self.upload {
            picture = upload.put(&picture)?;
        }
        picture.renew(pts, None);
        self.collect(Some(&picture))
    }

    fn flush(&mut self) -> Result<Vec<WirePacket>> {
        self.collect(None)
    }

    fn collect(&mut self, frame: Option<&Frame>) -> Result<Vec<WirePacket>> {
        let mut packets = Vec::new();
        self.encoder.encode_packets(frame, |pkt, tb| {
            let (pts, duration) = pkt.time();
            packets.push(WirePacket {
                data: pkt.data().to_vec(),
                pts,
                dts: pkt.decode_time(),
                duration,
                flags: pkt.flags(),
                time_base_num: tb.num,
                time_base_den: tb.den,
            });
            Ok(())
        })?;
        Ok(packets)
    }
}

fn send_error(sock: &DeadlineSocket, msg: &str) {
    if let Ok(payload) = HelperMsg::Error(msg.to_owned()).encode() {
        let _ = sock.write_frame(&payload, OPEN_TIMEOUT);
    }
}

fn run_helper_session(
    sock_fd: OwnedFd,
    mem_fd: OwnedFd,
    cleanup_fds: Option<(OwnedFd, OwnedFd)>,
) -> Result<()> {
    check_fd_type(sock_fd.as_raw_fd(), libc::S_IFSOCK, "socket")?;
    check_fd_type(mem_fd.as_raw_fd(), libc::S_IFREG, "memfd")?;
    if let Some((d, f)) = &cleanup_fds {
        check_fd_type(d.as_raw_fd(), libc::S_IFDIR, "temp dir")?;
        check_fd_type(f.as_raw_fd(), libc::S_IFREG, "temp file")?;
    }

    let sock = DeadlineSocket::new(sock_fd)?;
    let open_bytes = sock.read_frame(OPEN_TIMEOUT)?;
    let ParentMsg::Open(req) = ParentMsg::decode(&open_bytes)? else {
        send_error(&sock, "expected Open as first message");
        bail!("expected Open as first message");
    };
    let layout = match req.validate() {
        Ok(layout) => layout,
        Err(err) => {
            send_error(&sock, &format!("{err:#}"));
            return Err(err);
        }
    };
    let cleanup = match (req.cleanup.clone(), cleanup_fds) {
        (Some(target), Some((dir, file))) => match PinnedCleanup::from_inherited(dir, file, target) {
            Ok(pinned) => Some(pinned),
            Err(err) => {
                send_error(&sock, &format!("{err:#}"));
                return Err(err);
            }
        },
        (Some(_), None) => {
            send_error(&sock, "cleanup target requested without temp dir and file fds");
            bail!("cleanup target requested without temp dir and file fds");
        }
        (None, maybe_cleanup) => {
            drop(maybe_cleanup);
            None
        }
    };
    let ring = match HelperRing::from_owned_fd(mem_fd, layout) {
        Ok(ring) => ring,
        Err(err) => {
            send_error(&sock, &format!("{err:#}"));
            return Err(err);
        }
    };

    // Start the parent-death watchdog before opening FFmpeg/driver code so even a hung open cleans up.
    let cleanup = Arc::new(cleanup);
    let disarmed = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicBool::new(false));
    let watchdog = spawn_watchdog(
        sock.as_raw_fd(),
        Arc::clone(&cleanup),
        Arc::clone(&disarmed),
        Arc::clone(&done),
    );

    let result = (|| -> Result<()> {
        let mut encoder = match HelperEncoder::open(&req) {
            Ok(enc) => enc,
            Err(err) => {
                send_error(&sock, &format!("{err:#}"));
                return Err(err);
            }
        };
        let ready = HelperMsg::Ready(params_to_wire(&encoder.encoder.codec_parameters())).encode()?;
        sock.write_frame(&ready, OPEN_TIMEOUT)?;

        let mut flushed = false;
        loop {
            let msg_bytes = sock.read_frame_idle(OPEN_TIMEOUT)?;
            match ParentMsg::decode(&msg_bytes)? {
                ParentMsg::Open(_) => {
                    send_error(&sock, "unexpected duplicate Open message");
                    bail!("unexpected duplicate Open message");
                }
                ParentMsg::Encode { slot, pts } => {
                    if flushed {
                        send_error(&sock, "Encode received after Flush");
                        bail!("Encode received after Flush");
                    }
                    let packets = match ring.slot(slot).and_then(|b| encoder.encode_frame(b, pts)) {
                        Ok(p) => p,
                        Err(err) => {
                            send_error(&sock, &format!("{err:#}"));
                            return Err(err);
                        }
                    };
                    let reply = HelperMsg::Packets(packets).encode()?;
                    sock.write_frame(&reply, ENCODE_TIMEOUT)?;
                }
                ParentMsg::Flush => {
                    flushed = true;
                    let packets = match encoder.flush() {
                        Ok(p) => p,
                        Err(err) => {
                            send_error(&sock, &format!("{err:#}"));
                            return Err(err);
                        }
                    };
                    let reply = HelperMsg::Packets(packets).encode()?;
                    sock.write_frame(&reply, FLUSH_TIMEOUT)?;
                }
                ParentMsg::Abort => {
                    return Ok(());
                }
                ParentMsg::DisarmCleanup => {
                    disarmed.store(true, Ordering::Release);
                    let reply = HelperMsg::CleanupDisarmed.encode()?;
                    let _ = sock.write_frame(&reply, DISARM_TIMEOUT);
                    return Ok(());
                }
            }
        }
    })();

    done.store(true, Ordering::Release);
    let _ = watchdog.join();
    // Deterministically run armed cleanup even when socket EOF wins the race against the watchdog.
    // `unlink_if_matches` re-checks `file_fd` and `<dir_fd>/<basename>` (S_ISREG, st_dev, st_ino) with
    // AT_SYMLINK_NOFOLLOW while `file_fd` keeps the original inode pinned, and DisarmCleanup
    // (sent only after fs::rename) sets `disarmed = true`, preserving post-rename safety.
    if !disarmed.load(Ordering::Acquire)
        && let Some(pinned) = cleanup.as_ref()
    {
        let _ = unlink_if_matches(pinned);
    }
    result
}

/// Converts a failed `anyhow::Error` into a concise helper error message for users.
pub(crate) fn helper_error_context(kind: &Mp4EncoderKind, err: anyhow::Error) -> anyhow::Error {
    anyhow!("{} encoding helper failed: {err:#}", kind.info().name)
}

#[cfg(not(test))]
fn default_helper_command() -> Result<Command> {
    let exe = std::env::current_exe().context("locating sharex executable for GPU helper")?;
    let mut cmd = Command::new(exe);
    cmd.arg(HELPER_FLAG);
    Ok(cmd)
}

#[cfg(test)]
fn default_helper_command() -> Result<Command> {
    Ok(test_support::test_helper_command("real"))
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    /// Builds a `Command` that re-executes the current `sharex-record` test binary in isolated child-helper mode.
    pub(crate) fn test_helper_command(mode: &str) -> Command {
        let exe = std::env::current_exe().expect("current_exe");
        let mut cmd = Command::new(exe);
        cmd.args(["--exact", "sys::linux::gpu_helper::tests::child_helper_entry", "--nocapture"])
            .env("SHAREX_TEST_GPU_HELPER_MODE", mode);
        cmd
    }

    /// Runs inside the child process spawned by [`test_helper_command`].
    pub(crate) fn run_test_child_if_requested() -> bool {
        let Ok(mode) = std::env::var("SHAREX_TEST_GPU_HELPER_MODE") else {
            return false;
        };
        let args: Vec<String> = std::env::args().collect();
        // Trailing args passed by `spawn_and_open` are `<sock_fd> <mem_fd> [dir_fd]`.
        let tail_start = args
            .iter()
            .position(|a| a == "--nocapture")
            .map(|i| i + 1)
            .unwrap_or(args.len());
        let fd_args = &args[tail_start..];
        let code = match mode.as_str() {
            "real" => run_helper_cli(fd_args),
            "normal" | "hang_open" | "hang_encode" | "hang_flush" | "crash_encode" | "oversized_packet" => {
                run_fault_child(&mode, fd_args)
            }
            _ => 3,
        };
        // Avoid running the rest of the test harness in the child process.
        unsafe { libc::_exit(code) };
    }

    fn run_fault_child(mode: &str, args: &[String]) -> i32 {
        let sock_fd: RawFd = args[0].parse().unwrap();
        let mem_fd: RawFd = args[1].parse().unwrap();
        let cleanup_fds: Option<(RawFd, RawFd)> = if args.len() >= 4 {
            Some((args[2].parse().unwrap(), args[3].parse().unwrap()))
        } else {
            None
        };
        let (sock, mem, cleanup_owned) = unsafe {
            (
                OwnedFd::from_raw_fd(sock_fd),
                OwnedFd::from_raw_fd(mem_fd),
                cleanup_fds.map(|(d, f)| (OwnedFd::from_raw_fd(d), OwnedFd::from_raw_fd(f))),
            )
        };
        let sock = DeadlineSocket::new(sock).unwrap();
        let open_bytes = sock.read_frame(OPEN_TIMEOUT).unwrap();
        let ParentMsg::Open(req) = ParentMsg::decode(&open_bytes).unwrap() else {
            return 2;
        };
        let layout = req.validate().unwrap();
        let cleanup = Arc::new(
            req.cleanup
                .clone()
                .zip(cleanup_owned)
                .map(|(t, (d, f))| PinnedCleanup::from_inherited(d, f, t).unwrap()),
        );
        let _ring = HelperRing::from_owned_fd(mem, layout).unwrap();
        let disarmed = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let wd = spawn_watchdog(
            sock.as_raw_fd(),
            Arc::clone(&cleanup),
            Arc::clone(&disarmed),
            Arc::clone(&done),
        );

        let code = (|| -> i32 {
            if mode == "hang_open" {
                std::thread::sleep(Duration::from_secs(30));
                return 0;
            }
            let ready = HelperMsg::Ready(WireVideoParams {
                codec_id: sys::AV_CODEC_ID_H264,
                codec_tag: 0,
                format: sys::AV_PIX_FMT_NV12,
                width: req.width,
                height: req.height,
                time_base_num: 1,
                time_base_den: req.fps as i32,
                frame_rate_num: req.fps as i32,
                frame_rate_den: 1,
                sar_num: 1,
                sar_den: 1,
                color_range: sys::AVCOL_RANGE_MPEG,
                color_primaries: sys::AVCOL_PRI_BT709,
                color_trc: sys::AVCOL_TRC_BT709,
                color_space: sys::AVCOL_SPC_BT709,
                extradata: vec![0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1e],
            })
            .encode()
            .unwrap();
            sock.write_frame(&ready, OPEN_TIMEOUT).unwrap();

            loop {
                let bytes = match sock.read_frame_idle(OPEN_TIMEOUT) {
                    Ok(b) => b,
                    Err(_) => return 1,
                };
                match ParentMsg::decode(&bytes).unwrap() {
                    ParentMsg::Encode { pts, .. } => match mode {
                        "hang_encode" => std::thread::sleep(Duration::from_secs(30)),
                        "crash_encode" => unsafe { libc::_exit(139) },
                        "oversized_packet" => {
                            let fake_len = ((crate::gpu_protocol::MAX_CONTROL_BYTES + 1) as u32).to_le_bytes();
                            let _ = unsafe {
                                libc::send(sock.as_raw_fd(), fake_len.as_ptr().cast(), fake_len.len(), libc::MSG_NOSIGNAL)
                            };
                            return 1;
                        }
                        _ => {
                            let pkt = HelperMsg::Packets(vec![WirePacket {
                                data: vec![0, 0, 0, 1, 0x65],
                                pts: Some(pts),
                                dts: Some(pts),
                                duration: 1,
                                flags: sys::AV_PKT_FLAG_KEY as i32,
                                time_base_num: 1,
                                time_base_den: req.fps as i32,
                            }])
                            .encode()
                            .unwrap();
                            sock.write_frame(&pkt, ENCODE_TIMEOUT).unwrap();
                        }
                    },
                    ParentMsg::Flush => {
                        if mode == "hang_flush" {
                            std::thread::sleep(Duration::from_secs(30));
                        }
                        let pkt = HelperMsg::Packets(Vec::new()).encode().unwrap();
                        sock.write_frame(&pkt, FLUSH_TIMEOUT).unwrap();
                    }
                    ParentMsg::Abort => return 0,
                    ParentMsg::DisarmCleanup => {
                        disarmed.store(true, Ordering::Release);
                        let reply = HelperMsg::CleanupDisarmed.encode().unwrap();
                        let _ = sock.write_frame(&reply, DISARM_TIMEOUT);
                        return 0;
                    }
                    ParentMsg::Open(_) => return 2,
                }
            }
        })();

        done.store(true, Ordering::Release);
        let _ = wd.join();
        if !disarmed.load(Ordering::Acquire)
            && let Some(pinned) = cleanup.as_ref()
        {
            let _ = unlink_if_matches(pinned);
        }
        code
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mp4::{Container, SoundCodec, VideoChoice, temp_output_path};
    use std::fs;

    #[test]
    fn child_helper_entry() {
        let _ = test_support::run_test_child_if_requested();
    }

    #[test]
    fn unlink_if_matches_refuses_symlinks_and_replaced_files() {
        let dir = sharex_test_support::temp_dir("gpu-unlink-guard");
        let temp = temp_output_path(&dir.join("clip.mp4"));
        fs::write(&temp, b"one").unwrap();
        let pinned = PinnedCleanup::open(&temp).unwrap();

        // Replace with a symlink: must NOT be deleted.
        let victim = dir.join("victim.mp4");
        fs::write(&victim, b"keep").unwrap();
        fs::remove_file(&temp).unwrap();
        std::os::unix::fs::symlink(&victim, &temp).unwrap();
        assert!(!unlink_if_matches(&pinned));
        assert!(temp.symlink_metadata().is_ok());
        assert!(victim.exists());

        // Replace with a different regular file: pinned O_PATH fd prevents inode reuse,
        // so the replacement must NOT be deleted even after many unlink/recreate cycles.
        for i in 0..16u32 {
            fs::remove_file(&temp).unwrap();
            fs::write(&temp, format!("replacement-{i}")).unwrap();
            assert!(!unlink_if_matches(&pinned), "cycle {i}: replacement file must not be deleted");
            assert_eq!(fs::read_to_string(&temp).unwrap(), format!("replacement-{i}"));
        }

        // Mismatched target metadata against the pinned fd must also be refused.
        let wrong = PinnedCleanup {
            dir_fd: pinned.dir_fd.try_clone().unwrap(),
            file_fd: pinned.file_fd.try_clone().unwrap(),
            target: CleanupTarget {
                basename: pinned.target.basename.clone(),
                dev: pinned.target.dev,
                ino: pinned.target.ino.wrapping_add(1),
            },
        };
        assert!(!unlink_if_matches(&wrong));
        assert!(temp.exists());

        // Matching pin on the replacement file IS deleted.
        let pinned2 = PinnedCleanup::open(&temp).unwrap();
        assert!(unlink_if_matches(&pinned2));
        assert!(!temp.exists());
    }

    #[test]
    fn rename_if_matches_refuses_symlinks_and_replaced_files() {
        let dir = sharex_test_support::temp_dir("gpu-rename-guard");
        let final_path = dir.join("final.mp4");
        let temp = temp_output_path(&final_path);
        fs::write(&temp, b"original").unwrap();
        let pinned = PinnedCleanup::open(&temp).unwrap();

        // Replace with a symlink: must NOT rename.
        let victim = dir.join("victim.mp4");
        fs::write(&victim, b"keep").unwrap();
        fs::remove_file(&temp).unwrap();
        std::os::unix::fs::symlink(&victim, &temp).unwrap();
        assert!(rename_if_matches(&pinned, &final_path).is_err());
        assert!(temp.symlink_metadata().is_ok());
        assert!(victim.exists());
        assert!(!final_path.exists());

        // Replace with a new regular file: must NOT rename even across inode-reuse attempts.
        for i in 0..16u32 {
            fs::remove_file(&temp).unwrap();
            fs::write(&temp, format!("replacement-{i}")).unwrap();
            assert!(
                rename_if_matches(&pinned, &final_path).is_err(),
                "cycle {i}: replacement file must not be published"
            );
            assert!(!final_path.exists());
            assert_eq!(fs::read_to_string(&temp).unwrap(), format!("replacement-{i}"));
        }

        // Matching pin publishes cleanly.
        let pinned2 = PinnedCleanup::open(&temp).unwrap();
        rename_if_matches(&pinned2, &final_path).unwrap();
        assert!(!temp.exists());
        assert_eq!(fs::read_to_string(&final_path).unwrap(), "replacement-15");
    }

    #[test]
    fn helper_pins_temp_inode_across_replacement_on_parent_disconnect() {
        let dir = sharex_test_support::temp_dir("gpu-helper-pin-replace");
        let exe = std::env::current_exe().unwrap();
        let status = Command::new(exe)
            .args(["--exact", "sys::linux::gpu_helper::tests::parent_death_child_entry", "--nocapture"])
            .env("SHAREX_TEST_PARENT_DEATH_PHASE", "replace_temp")
            .env("SHAREX_TEST_PARENT_DEATH_DIR", &dir)
            .status()
            .unwrap();
        assert!(!status.success(), "parent child must die from SIGKILL");

        let helper_pid: u32 = fs::read_to_string(dir.join("helper.pid")).unwrap().trim().parse().unwrap();
        let temp_path = std::path::PathBuf::from(fs::read_to_string(dir.join("temp.path")).unwrap());

        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            let alive = match fs::read_to_string(format!("/proc/{helper_pid}/stat")) {
                Ok(stat) => !stat.contains(") Z "),
                Err(_) => false,
            };
            if !alive {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let alive = match fs::read_to_string(format!("/proc/{helper_pid}/stat")) {
            Ok(stat) => !stat.contains(") Z "),
            Err(_) => false,
        };
        assert!(!alive, "helper pid {helper_pid} still alive after parent SIGKILL");
        assert_eq!(
            fs::read(&temp_path).unwrap(),
            b"replacement-file",
            "helper cleanup must not delete replacement file even after original inode is unlinked"
        );
        assert!(!dir.join("final.mp4").exists());
    }

    #[test]
    fn helper_disconnect_without_replacement_cleans_pinned_temp() {
        let dir = sharex_test_support::temp_dir("gpu-helper-pin-clean");
        let exe = std::env::current_exe().unwrap();
        let status = Command::new(exe)
            .args(["--exact", "sys::linux::gpu_helper::tests::parent_death_child_entry", "--nocapture"])
            .env("SHAREX_TEST_PARENT_DEATH_PHASE", "idle_clean")
            .env("SHAREX_TEST_PARENT_DEATH_DIR", &dir)
            .status()
            .unwrap();
        assert!(!status.success(), "parent child must die from SIGKILL");

        let helper_pid: u32 = fs::read_to_string(dir.join("helper.pid")).unwrap().trim().parse().unwrap();
        let temp_path = std::path::PathBuf::from(fs::read_to_string(dir.join("temp.path")).unwrap());
        assert_parent_death_cleaned(helper_pid, &temp_path, "idle_clean");
    }

    #[test]
    fn pinned_cleanup_refuses_symlink_on_open() {
        let dir = sharex_test_support::temp_dir("gpu-pin-open-symlink");
        let victim = dir.join("victim.mp4");
        let temp = temp_output_path(&dir.join("clip.mp4"));
        fs::write(&victim, b"keep").unwrap();
        std::os::unix::fs::symlink(&victim, &temp).unwrap();
        assert!(PinnedCleanup::open(&temp).is_err());
    }

    fn vaapi_settings() -> Mp4Settings {
        Mp4Settings {
            width: 320,
            height: 180,
            fps: 30,
            video: VideoChoice::Automatic {
                bitrate: 2_000_000,
                require_hardware: false,
            },
            container: Container::Mp4,
            sound_codec: SoundCodec::Aac,
            audio_bitrate: 128_000,
        }
    }

    fn vaapi_kind() -> Mp4EncoderKind {
        Mp4EncoderKind::Vaapi {
            render_device: "/dev/dri/renderD128".into(),
        }
    }

    #[test]
    fn helper_hangs_crash_and_oversized_packet_fail_bounded_without_orphans() {
        let short = HelperTimeouts {
            open: Duration::from_millis(300),
            encode: Duration::from_millis(300),
            flush: Duration::from_millis(300),
            abort: Duration::from_millis(200),
            disarm: Duration::from_millis(200),
        };
        let s = vaapi_settings();
        let kind = vaapi_kind();

        // Hang on open.
        let t0 = Instant::now();
        let err = GpuEncoderHelper::spawn_and_open(
            &kind,
            &s,
            1,
            None,
            short,
            Some(test_support::test_helper_command("hang_open")),
        )
        .err()
        .expect("hang_open must time out");
        assert!(format!("{err:#}").contains("timed out"), "{err:#}");
        assert!(t0.elapsed() < Duration::from_secs(2));

        // Hang on encode.
        let mut h = GpuEncoderHelper::spawn_and_open(
            &kind,
            &s,
            1,
            None,
            short,
            Some(test_support::test_helper_command("hang_encode")),
        )
        .unwrap();
        let pid = h.pid().unwrap();
        let t0 = Instant::now();
        let err = h.encode_slot(0, 0).unwrap_err();
        assert!(format!("{err:#}").contains("timed out"), "{err:#}");
        assert!(t0.elapsed() < Duration::from_secs(2));
        assert!(!Path::new(&format!("/proc/{pid}")).exists());

        // Hang on flush (stop).
        let mut h = GpuEncoderHelper::spawn_and_open(
            &kind,
            &s,
            1,
            None,
            short,
            Some(test_support::test_helper_command("hang_flush")),
        )
        .unwrap();
        let pid = h.pid().unwrap();
        let t0 = Instant::now();
        let err = h.flush().unwrap_err();
        assert!(format!("{err:#}").contains("timed out"), "{err:#}");
        assert!(t0.elapsed() < Duration::from_secs(2));
        assert!(!Path::new(&format!("/proc/{pid}")).exists());

        // Crash on encode.
        let mut h = GpuEncoderHelper::spawn_and_open(
            &kind,
            &s,
            1,
            None,
            short,
            Some(test_support::test_helper_command("crash_encode")),
        )
        .unwrap();
        let pid = h.pid().unwrap();
        let err = h.encode_slot(0, 0).unwrap_err();
        assert!(format!("{err:#}").contains("closed"), "{err:#}");
        assert!(!Path::new(&format!("/proc/{pid}")).exists());

        // Oversized packet length rejected before allocating.
        let mut h = GpuEncoderHelper::spawn_and_open(
            &kind,
            &s,
            1,
            None,
            short,
            Some(test_support::test_helper_command("oversized_packet")),
        )
        .unwrap();
        let err = h.encode_slot(0, 0).unwrap_err();
        assert!(format!("{err:#}").contains("out of bounds"), "{err:#}");
    }

    #[test]
    fn abort_flag_interrupts_hung_helper_encode_immediately() {
        let long = HelperTimeouts {
            open: Duration::from_secs(2),
            encode: Duration::from_secs(10),
            flush: Duration::from_secs(10),
            abort: Duration::from_millis(200),
            disarm: Duration::from_millis(200),
        };
        let mut h = GpuEncoderHelper::spawn_and_open(
            &vaapi_kind(),
            &vaapi_settings(),
            1,
            None,
            long,
            Some(test_support::test_helper_command("hang_encode")),
        )
        .unwrap();
        let pid = h.pid().unwrap();
        let abort = Arc::new(AtomicBool::new(false));
        h.set_abort_flag(Arc::clone(&abort));
        let abort_trigger = Arc::clone(&abort);
        let trigger = thread::spawn(move || {
            thread::sleep(Duration::from_millis(80));
            abort_trigger.store(true, Ordering::Release);
        });
        let t0 = Instant::now();
        let err = h.encode_slot(0, 0).unwrap_err();
        trigger.join().unwrap();
        assert!(format!("{err:#}").contains("aborted"), "{err:#}");
        assert!(t0.elapsed() < Duration::from_millis(500), "abort took {:?}", t0.elapsed());
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
    }

    #[test]
    fn helper_kill_mid_recording_leaves_parent_running_with_clear_error() {
        let mut h = GpuEncoderHelper::spawn_and_open(
            &vaapi_kind(),
            &vaapi_settings(),
            1,
            None,
            HelperTimeouts::default(),
            Some(test_support::test_helper_command("normal")),
        )
        .unwrap();
        let pid = h.pid().unwrap() as i32;
        assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
        let err = h.encode_slot(0, 0).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("closed") || msg.contains("disconnected"), "{msg}");
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
    }

    #[test]
    fn parent_death_child_entry() {
        let Ok(phase) = std::env::var("SHAREX_TEST_PARENT_DEATH_PHASE") else {
            return;
        };
        let dir = std::path::PathBuf::from(std::env::var("SHAREX_TEST_PARENT_DEATH_DIR").unwrap());
        let final_path = dir.join("final.mp4");
        let temp_path = temp_output_path(&final_path);
        fs::write(&temp_path, b"in-progress-mp4").unwrap();
        let mut h = GpuEncoderHelper::spawn_and_open(
            &vaapi_kind(),
            &vaapi_settings(),
            1,
            Some(&temp_path),
            HelperTimeouts::default(),
            Some(test_support::test_helper_command("normal")),
        )
        .unwrap();
        let helper_pid = h.pid().unwrap();
        fs::write(dir.join("helper.pid"), helper_pid.to_string()).unwrap();
        fs::write(dir.join("temp.path"), temp_path.to_string_lossy().as_bytes()).unwrap();

        // Advance to the phase being tested.
        if phase != "idle_real" && phase != "idle_clean" && phase != "replace_temp" {
            let _ = h.encode_slot(0, 0).unwrap();
        }
        if phase == "post_flush" || phase == "post_rename" {
            let _ = h.flush().unwrap();
        }
        if phase == "post_rename" {
            fs::rename(&temp_path, &final_path).unwrap();
        }
        if phase == "replace_temp" {
            fs::remove_file(&temp_path).unwrap();
            fs::write(&temp_path, b"replacement-file").unwrap();
        }
        // Simulate abrupt parent death (SIGKILL) before DisarmCleanup is sent.
        std::mem::forget(h);
        unsafe { libc::raise(libc::SIGKILL) };
        std::thread::sleep(Duration::from_secs(5));
    }

    #[test]
    fn parent_death_real_child_entry() {
        if std::env::var("SHAREX_TEST_PARENT_DEATH_MODE").as_deref() != Ok("real") {
            return;
        }
        let dir = std::path::PathBuf::from(std::env::var("SHAREX_TEST_PARENT_DEATH_DIR").unwrap());
        let final_path = dir.join("final.mp4");
        let temp_path = temp_output_path(&final_path);
        fs::write(&temp_path, b"in-progress-real-mp4").unwrap();
        let h = GpuEncoderHelper::start(&vaapi_kind(), &vaapi_settings(), &temp_path).unwrap();
        let helper_pid = h.pid().unwrap();
        fs::write(dir.join("helper.pid"), helper_pid.to_string()).unwrap();
        fs::write(dir.join("temp.path"), temp_path.to_string_lossy().as_bytes()).unwrap();
        // Wait idle after Ready (no encode/flush in flight), then die abruptly via SIGKILL.
        std::mem::forget(h);
        unsafe { libc::raise(libc::SIGKILL) };
        std::thread::sleep(Duration::from_secs(5));
    }

    fn assert_parent_death_cleaned(helper_pid: u32, temp_path: &Path, label: &str) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            let proc_stat = format!("/proc/{helper_pid}/stat");
            let alive = match fs::read_to_string(&proc_stat) {
                Ok(stat) => !stat.contains(") Z "),
                Err(_) => false,
            };
            if !alive && !temp_path.exists() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let proc_stat = format!("/proc/{helper_pid}/stat");
        let alive = match fs::read_to_string(&proc_stat) {
            Ok(stat) => !stat.contains(") Z "),
            Err(_) => false,
        };
        assert!(!alive, "{label}: helper pid {helper_pid} still alive (orphan)");
        assert!(!temp_path.exists(), "{label}: temp file {} was not cleaned up", temp_path.display());
    }

    #[test]
    fn run_helper_cli_rejects_bad_fd_types_before_taking_ownership() {
        // Passing stdout/stderr (fd 3+ created via pipe) fails fstat type validation with exit code 2
        // without closing the caller's descriptors.
        let mut pipe_fds = [0 as RawFd; 2];
        assert_eq!(unsafe { libc::pipe(pipe_fds.as_mut_ptr()) }, 0);
        let rc = run_helper_cli(&[pipe_fds[0].to_string(), pipe_fds[1].to_string()]);
        assert_eq!(rc, 2);
        // Descriptors must still be open because OwnedFd was never constructed for them.
        assert!(unsafe { libc::fcntl(pipe_fds[0], libc::F_GETFD) } >= 0);
        assert!(unsafe { libc::fcntl(pipe_fds[1], libc::F_GETFD) } >= 0);
        // 3-fd form (missing pinned file_fd) must also be rejected with exit code 2.
        let rc3 = run_helper_cli(&[
            pipe_fds[0].to_string(),
            pipe_fds[1].to_string(),
            pipe_fds[0].to_string(),
        ]);
        assert_eq!(rc3, 2);
        // Duplicate/invalid cleanup fds in 4-fd form must be rejected before ownership.
        let rc4_dup = run_helper_cli(&[
            pipe_fds[0].to_string(),
            pipe_fds[1].to_string(),
            pipe_fds[0].to_string(),
            pipe_fds[1].to_string(),
        ]);
        assert_eq!(rc4_dup, 2);
        let (sock_a, _sock_b) = socket_pair().unwrap();
        let dir = sharex_test_support::temp_dir("gpu-cli-bad-file-fd");
        let dir_file = fs::File::open(&dir).unwrap();
        let tmp_file = fs::File::create(dir.join("mem.bin")).unwrap();
        // Passing a directory fd where the pinned regular file fd is expected must return 2.
        let rc4_bad_file = run_helper_cli(&[
            sock_a.as_raw_fd().to_string(),
            tmp_file.as_raw_fd().to_string(),
            dir_file.as_raw_fd().to_string(),
            pipe_fds[0].to_string(),
        ]);
        assert_eq!(rc4_bad_file, 2);
        assert!(unsafe { libc::fcntl(pipe_fds[0], libc::F_GETFD) } >= 0);
        assert!(unsafe { libc::fcntl(pipe_fds[1], libc::F_GETFD) } >= 0);
        unsafe {
            libc::close(pipe_fds[0]);
            libc::close(pipe_fds[1]);
        }
        // Invalid/unopened fd numbers also return 2.
        assert_eq!(run_helper_cli(&["9991".into(), "9992".into()]), 2);
    }

    #[test]
    fn reap_child_bounded_returns_promptly_when_exit_is_delayed() {
        let child = Command::new("sleep")
            .arg("10")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id() as i32;
        let t0 = Instant::now();
        let reaped = reap_child_bounded(child, Duration::from_millis(40));
        let elapsed = t0.elapsed();
        assert!(!reaped, "still-running child must be handed to background reaper");
        assert!(elapsed < Duration::from_millis(300), "bounded reap took {elapsed:?}");
        // Clean up the test child so it exits immediately and the background reaper finishes.
        unsafe { libc::kill(pid, libc::SIGKILL) };
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && Path::new(&format!("/proc/{pid}")).exists() {
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn parent_death_cleans_temp_file_without_deleting_renamed_file_or_leaving_orphans() {
        for phase in ["encode", "post_flush", "post_rename"] {
            let dir = sharex_test_support::temp_dir(format!("gpu-parent-death-{phase}"));
            let exe = std::env::current_exe().unwrap();
            let status = Command::new(exe)
                .args(["--exact", "sys::linux::gpu_helper::tests::parent_death_child_entry", "--nocapture"])
                .env("SHAREX_TEST_PARENT_DEATH_PHASE", phase)
                .env("SHAREX_TEST_PARENT_DEATH_DIR", &dir)
                .status()
                .unwrap();
            assert!(!status.success(), "{phase}: parent child must die from SIGKILL");

            let helper_pid: u32 = fs::read_to_string(dir.join("helper.pid")).unwrap().trim().parse().unwrap();
            let temp_path = std::path::PathBuf::from(fs::read_to_string(dir.join("temp.path")).unwrap());
            let final_path = dir.join("final.mp4");

            assert_parent_death_cleaned(helper_pid, &temp_path, phase);
            if phase == "post_rename" {
                assert_eq!(fs::read(&final_path).unwrap(), b"in-progress-mp4");
            } else {
                assert!(!final_path.exists(), "{phase}: final file must not exist");
            }
        }
    }

    fn real_vaapi_available() -> bool {
        let device = Path::new("/dev/dri/renderD128");
        if !device.exists() || sharex_ffmpeg::init().is_err() || !Encoder::exists("h264_vaapi") {
            return false;
        }
        match GpuEncoderHelper::probe(&vaapi_kind(), &vaapi_settings()) {
            Ok(()) => true,
            Err(err) => {
                eprintln!("skipping real VA-API helper test: {err:#}");
                false
            }
        }
    }

    #[test]
    fn real_vaapi_production_session_parent_sigkill_while_idle_cleans_temp_repeatedly() {
        if !real_vaapi_available() {
            return;
        }
        let exe = std::env::current_exe().unwrap();
        for iter in 0..8 {
            let dir = sharex_test_support::temp_dir(format!("gpu-real-parent-death-idle-{iter}"));
            let status = Command::new(&exe)
                .args(["--exact", "sys::linux::gpu_helper::tests::parent_death_real_child_entry", "--nocapture"])
                .env("SHAREX_TEST_PARENT_DEATH_MODE", "real")
                .env("SHAREX_TEST_PARENT_DEATH_DIR", &dir)
                .status()
                .unwrap();
            assert!(!status.success(), "iter {iter}: parent child must die from SIGKILL");

            let helper_pid: u32 = fs::read_to_string(dir.join("helper.pid")).unwrap().trim().parse().unwrap();
            let temp_path = std::path::PathBuf::from(fs::read_to_string(dir.join("temp.path")).unwrap());
            assert_parent_death_cleaned(helper_pid, &temp_path, &format!("real-idle-{iter}"));
            assert!(!dir.join("final.mp4").exists(), "iter {iter}: final file must not exist");
        }
    }

    #[test]
    fn real_vaapi_probe_and_encode_through_isolated_helper() {
        if !real_vaapi_available() {
            return;
        }
        let kind = vaapi_kind();
        let s = vaapi_settings();
        let dir = sharex_test_support::temp_dir("gpu-helper-real-vaapi");
        let final_path = dir.join("vaapi.mp4");
        let temp_path = temp_output_path(&final_path);
        fs::write(&temp_path, b"").unwrap();
        let mut h = GpuEncoderHelper::start(&kind, &s, &temp_path).unwrap();
        assert_eq!(h.params().codec_id, sys::AV_CODEC_ID_H264);
        assert!(!h.params().extradata.is_empty(), "VA-API global header must populate extradata");
        let ring = h.ring();
        let frame = [0u8, 180, 0, 255].repeat((s.width * s.height) as usize);
        unsafe { ring.write_slot(0, &frame).unwrap() };
        let pkts = h.encode_slot(0, 0).unwrap();
        let flushed = h.flush().unwrap();
        assert!(!pkts.is_empty() || !flushed.is_empty(), "VA-API must emit encoded H.264 packets");
        fs::remove_file(&temp_path).unwrap();
        h.disarm_and_wait();
        assert!(h.pid().is_none());
    }
}
