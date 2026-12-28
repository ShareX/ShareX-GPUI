//! Linux `memfd` BGRA frame ring and deadline-enforced Unix stream socket helpers for the GPU encoder helper.

use crate::gpu_protocol::{MAX_CONTROL_BYTES, RingLayout};
use anyhow::{Context, Result, bail};
use memmap2::{Mmap, MmapMut};
use std::ffi::CString;
use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Creates a private `AF_UNIX` `SOCK_STREAM | SOCK_CLOEXEC` socket pair.
pub(crate) fn socket_pair() -> Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as RawFd; 2];
    let rc = unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0, fds.as_mut_ptr()) };
    if rc < 0 {
        bail!("socketpair failed: {}", std::io::Error::last_os_error());
    }
    // SAFETY: `socketpair` succeeded and returned two new valid owned file descriptors.
    unsafe { Ok((OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))) }
}

/// Clears `FD_CLOEXEC` on `fd`. Async-signal-safe (suitable for `CommandExt::pre_exec`).
pub(crate) unsafe fn clear_cloexec(fd: RawFd) -> i32 {
    unsafe { libc::fcntl(fd, libc::F_SETFD, 0) }
}

/// Parent-side read-write `memfd` ring carrying tightly packed BGRA8888 frames.
pub(crate) struct ParentRing {
    fd: OwnedFd,
    mmap: MmapMut,
    layout: RingLayout,
}

impl ParentRing {
    pub(crate) fn create(layout: RingLayout) -> Result<Self> {
        let name = CString::new("sharex-gpu-enc").unwrap();
        let raw_fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
        if raw_fd < 0 {
            bail!("memfd_create failed: {}", std::io::Error::last_os_error());
        }
        // SAFETY: `memfd_create` succeeded and returned a new owned descriptor.
        let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
        let size = libc::off_t::try_from(layout.total_bytes).context("memfd size overflow")?;
        let trunc = unsafe { libc::ftruncate(fd.as_raw_fd(), size) };
        if trunc < 0 {
            bail!("ftruncate on GPU encoder memfd failed: {}", std::io::Error::last_os_error());
        }
        let borrowed = unsafe { std::mem::ManuallyDrop::new(File::from_raw_fd(fd.as_raw_fd())) };
        // SAFETY: file is owned by `fd` and sized exactly to `layout.total_bytes`.
        let mmap = unsafe { MmapMut::map_mut(&*borrowed) }.context("mapping GPU encoder memfd")?;
        Ok(Self { fd, mmap, layout })
    }

    pub(crate) fn as_raw_fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }

    pub(crate) fn slot_mut(&mut self, slot: u32) -> Result<&mut [u8]> {
        let range = self.layout.slot_range(slot)?;
        Ok(&mut self.mmap[range])
    }

    pub(crate) fn layout(&self) -> RingLayout {
        self.layout
    }
}

/// Helper-side read-only mapping of the inherited `memfd` ring.
pub(crate) struct HelperRing {
    _fd: OwnedFd,
    mmap: Mmap,
    layout: RingLayout,
}

impl HelperRing {
    /// Validates `fd` is a regular file sized to `layout.total_bytes` and maps it read-only.
    pub(crate) fn from_owned_fd(fd: OwnedFd, layout: RingLayout) -> Result<Self> {
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } < 0 {
            bail!("fstat on memfd failed: {}", std::io::Error::last_os_error());
        }
        if (st.st_mode & libc::S_IFMT) != libc::S_IFREG {
            bail!("inherited frame ring fd is not a regular file");
        }
        if st.st_size < 0 || st.st_size as u64 != layout.total_bytes as u64 {
            bail!(
                "inherited frame ring size mismatch (got {}, expected {})",
                st.st_size,
                layout.total_bytes
            );
        }
        let borrowed = unsafe { std::mem::ManuallyDrop::new(File::from_raw_fd(fd.as_raw_fd())) };
        // SAFETY: `fd` is validated regular file of exact size `layout.total_bytes`.
        let mmap = unsafe { Mmap::map(&*borrowed) }.context("mapping inherited GPU encoder memfd")?;
        Ok(Self { _fd: fd, mmap, layout })
    }

    /// Returns the read-only slice for `slot` including its trailing guard padding bytes.
    pub(crate) fn slot(&self, slot: u32) -> Result<&[u8]> {
        let range = self.layout.slot_padded_range(slot)?;
        Ok(&self.mmap[range])
    }
}

/// Unix stream socket wrapper enforcing strict total-message `poll()` deadlines on every read and write.
pub(crate) struct DeadlineSocket {
    fd: OwnedFd,
    abort: Option<Arc<AtomicBool>>,
}

impl DeadlineSocket {
    pub(crate) fn new(fd: OwnedFd) -> Result<Self> {
        let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) };
        if flags < 0 {
            bail!("fcntl(F_GETFL) failed: {}", std::io::Error::last_os_error());
        }
        if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            bail!("fcntl(F_SETFL, O_NONBLOCK) failed: {}", std::io::Error::last_os_error());
        }
        Ok(Self { fd, abort: None })
    }

    pub(crate) fn set_abort_flag(&mut self, abort: Arc<AtomicBool>) {
        self.abort = Some(abort);
    }

    pub(crate) fn as_raw_fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }

    fn is_aborted(&self) -> bool {
        self.abort
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
    }

    fn wait_ready(&self, events: i16, deadline: Instant, op: &str) -> Result<()> {
        loop {
            if self.is_aborted() {
                bail!("GPU encoder helper aborted while {op}");
            }
            let now = Instant::now();
            if now >= deadline {
                bail!("GPU encoder helper timed out while {op}");
            }
            let remaining_ms = deadline
                .duration_since(now)
                .as_millis()
                .clamp(1, i32::MAX as u128) as i32;
            let poll_ms = if self.abort.is_some() {
                remaining_ms.min(25)
            } else {
                remaining_ms
            };
            let mut pfd = libc::pollfd {
                fd: self.fd.as_raw_fd(),
                events,
                revents: 0,
            };
            let rc = unsafe { libc::poll(&mut pfd, 1, poll_ms) };
            if rc < 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                bail!("poll failed while {op}: {err}");
            }
            if rc == 0 {
                if self.is_aborted() {
                    bail!("GPU encoder helper aborted while {op}");
                }
                if Instant::now() >= deadline {
                    bail!("GPU encoder helper timed out while {op}");
                }
                continue;
            }
            if pfd.revents & libc::POLLNVAL != 0 {
                bail!("GPU encoder helper socket invalid while {op}");
            }
            return Ok(());
        }
    }

    fn write_all_until(&self, mut buf: &[u8], deadline: Instant) -> Result<()> {
        while !buf.is_empty() {
            let written = unsafe {
                libc::send(
                    self.fd.as_raw_fd(),
                    buf.as_ptr().cast(),
                    buf.len(),
                    libc::MSG_NOSIGNAL,
                )
            };
            if written > 0 {
                buf = &buf[written as usize..];
                continue;
            }
            if written == 0 {
                bail!("GPU encoder helper closed the connection while writing");
            }
            let err = std::io::Error::last_os_error();
            match err.raw_os_error() {
                Some(libc::EINTR) => continue,
                Some(libc::EAGAIN) => self.wait_ready(libc::POLLOUT, deadline, "writing")?,
                Some(libc::EPIPE | libc::ECONNRESET) => {
                    bail!("GPU encoder helper disconnected while writing")
                }
                _ => bail!("writing to GPU encoder helper failed: {err}"),
            }
        }
        Ok(())
    }

    fn read_exact_until(&self, mut buf: &mut [u8], deadline: Instant) -> Result<()> {
        while !buf.is_empty() {
            let read = unsafe {
                libc::recv(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0)
            };
            if read > 0 {
                buf = &mut buf[read as usize..];
                continue;
            }
            if read == 0 {
                bail!("GPU encoder helper closed the connection unexpectedly");
            }
            let err = std::io::Error::last_os_error();
            match err.raw_os_error() {
                Some(libc::EINTR) => continue,
                Some(libc::EAGAIN) => self.wait_ready(libc::POLLIN, deadline, "reading")?,
                Some(libc::ECONNRESET) => {
                    bail!("GPU encoder helper disconnected unexpectedly")
                }
                _ => bail!("reading from GPU encoder helper failed: {err}"),
            }
        }
        Ok(())
    }

    pub(crate) fn write_frame(&self, payload: &[u8], timeout: Duration) -> Result<()> {
        if payload.is_empty() || payload.len() > MAX_CONTROL_BYTES {
            bail!("wire frame length {} out of bounds", payload.len());
        }
        let deadline = Instant::now() + timeout;
        let len = (payload.len() as u32).to_le_bytes();
        self.write_all_until(&len, deadline)?;
        self.write_all_until(payload, deadline)
    }

    pub(crate) fn read_frame(&self, timeout: Duration) -> Result<Vec<u8>> {
        let deadline = Instant::now() + timeout;
        self.read_frame_until(deadline)
    }

    /// Waits indefinitely for the next command (so long recording pauses never time out),
    /// then reads the length-prefixed frame within `body_timeout`.
    pub(crate) fn read_frame_idle(&self, body_timeout: Duration) -> Result<Vec<u8>> {
        loop {
            if self.is_aborted() {
                bail!("GPU encoder helper aborted while waiting for command");
            }
            let poll_ms = if self.abort.is_some() { 25 } else { -1 };
            let mut pfd = libc::pollfd {
                fd: self.fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let rc = unsafe { libc::poll(&mut pfd, 1, poll_ms) };
            if rc < 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                bail!("poll failed while waiting for command: {err}");
            }
            if rc == 0 {
                continue;
            }
            if pfd.revents & libc::POLLNVAL != 0 {
                bail!("GPU encoder helper socket invalid while waiting for command");
            }
            break;
        }
        let deadline = Instant::now() + body_timeout;
        self.read_frame_until(deadline)
    }

    fn read_frame_until(&self, deadline: Instant) -> Result<Vec<u8>> {
        let mut len_buf = [0u8; 4];
        self.read_exact_until(&mut len_buf, deadline)?;
        let len = u32::from_le_bytes(len_buf) as usize;
        if len == 0 || len > MAX_CONTROL_BYTES {
            bail!("wire frame length {len} out of bounds (max {MAX_CONTROL_BYTES})");
        }
        let mut buf = vec![0u8; len];
        self.read_exact_until(&mut buf, deadline)?;
        Ok(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu_protocol::validate_geometry;

    fn dup_owned(fd: RawFd) -> OwnedFd {
        let raw = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
        assert!(raw >= 0);
        unsafe { OwnedFd::from_raw_fd(raw) }
    }

    #[test]
    fn memfd_ring_parent_write_and_helper_read_only_view() {
        let layout = validate_geometry(16, 16, 30, 2).unwrap();
        let mut parent = ParentRing::create(layout).unwrap();
        parent.slot_mut(0).unwrap().fill(0xAA);
        parent.slot_mut(1).unwrap().fill(0x55);

        let helper = HelperRing::from_owned_fd(dup_owned(parent.as_raw_fd()), layout).unwrap();
        let slot0 = helper.slot(0).unwrap();
        assert_eq!(slot0.len(), layout.slot_bytes + crate::gpu_protocol::RING_SLOT_PADDING);
        assert!(slot0[..layout.slot_bytes].iter().all(|&b| b == 0xAA));
        assert!(slot0[layout.slot_bytes..].iter().all(|&b| b == 0));

        let slot1 = helper.slot(1).unwrap();
        assert_eq!(slot1.len(), layout.slot_bytes + crate::gpu_protocol::RING_SLOT_PADDING);
        assert!(slot1[..layout.slot_bytes].iter().all(|&b| b == 0x55));
        assert!(slot1[layout.slot_bytes..].iter().all(|&b| b == 0));

        let wrong_layout = validate_geometry(16, 16, 30, 3).unwrap();
        assert!(HelperRing::from_owned_fd(dup_owned(parent.as_raw_fd()), wrong_layout).is_err());
    }

    #[test]
    fn deadline_socket_round_trips_and_enforces_timeouts_and_bounds() {
        let (a, b) = socket_pair().unwrap();
        let a = DeadlineSocket::new(a).unwrap();
        let b = DeadlineSocket::new(b).unwrap();

        a.write_frame(b"hello", Duration::from_secs(1)).unwrap();
        assert_eq!(b.read_frame(Duration::from_secs(1)).unwrap(), b"hello");

        let t0 = Instant::now();
        let err = b.read_frame(Duration::from_millis(80)).unwrap_err();
        assert!(format!("{err:#}").contains("timed out"), "{err:#}");
        assert!(t0.elapsed() < Duration::from_millis(500));

        // Oversized length rejected before allocating.
        let huge = ((MAX_CONTROL_BYTES + 1) as u32).to_le_bytes();
        a.write_all_until(&huge, Instant::now() + Duration::from_secs(1)).unwrap();
        let err = b.read_frame(Duration::from_secs(1)).unwrap_err();
        assert!(format!("{err:#}").contains("out of bounds"), "{err:#}");

        drop(a);
        let err = b.read_frame(Duration::from_secs(1)).unwrap_err();
        assert!(format!("{err:#}").contains("closed"), "{err:#}");
    }

    #[test]
    fn deadline_socket_read_frame_idle_waits_for_command_and_handles_eof() {
        let (a, b) = socket_pair().unwrap();
        let a = DeadlineSocket::new(a).unwrap();
        let b = DeadlineSocket::new(b).unwrap();

        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            a.write_frame(b"after-pause", Duration::from_secs(1)).unwrap();
            std::thread::sleep(Duration::from_millis(20));
        });
        assert_eq!(b.read_frame_idle(Duration::from_millis(50)).unwrap(), b"after-pause");
        writer.join().unwrap();

        let err = b.read_frame_idle(Duration::from_millis(50)).unwrap_err();
        assert!(format!("{err:#}").contains("closed"), "{err:#}");
    }
}
