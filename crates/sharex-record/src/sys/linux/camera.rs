//! Native Linux V4L2 camera enumeration and non-fatal PiP frame capture (`/dev/video*`).

use crate::sys::linux::pixel::yuyv_to_bgra;
use crate::{CameraCaptureInfo, CameraDevice};
use anyhow::{Context, Result, bail};
use sharex_core::enums::CameraCaptureResolution;
use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

const V4L2_CAP_VIDEO_CAPTURE: u32 = 0x0000_0001;
const V4L2_CAP_STREAMING: u32 = 0x0400_0000;
/// The driver takes a frame rate (`v4l2_captureparm.capability`).
const V4L2_CAP_TIMEPERFRAME: u32 = 0x1000;
const V4L2_CAP_DEVICE_CAPS: u32 = 0x8000_0000;
const V4L2_BUF_TYPE_VIDEO_CAPTURE: u32 = 1;
const V4L2_MEMORY_MMAP: u32 = 1;
const V4L2_FIELD_ANY: u32 = 0;
/// The driver could not fill the buffer, for example when a part of the picture got lost on its way.
const V4L2_BUF_FLAG_ERROR: u32 = 0x0000_0040;

const V4L2_PIX_FMT_YUYV: u32 = u32::from_le_bytes(*b"YUYV");
const V4L2_PIX_FMT_MJPEG: u32 = u32::from_le_bytes(*b"MJPG");

// Linux V4L2 ioctl numbers (identical across x86_64 and aarch64).
const VIDIOC_QUERYCAP: u64 = 0x8068_5600;
const VIDIOC_S_FMT: u64 = 0xC0D0_5605;
const VIDIOC_REQBUFS: u64 = 0xC014_5608;
const VIDIOC_QUERYBUF: u64 = 0xC058_5609;
const VIDIOC_QBUF: u64 = 0xC058_560F;
const VIDIOC_DQBUF: u64 = 0xC058_5611;
const VIDIOC_STREAMON: u64 = 0x4004_5612;
const VIDIOC_STREAMOFF: u64 = 0x4004_5613;
const VIDIOC_S_PARM: u64 = 0xC0CC_5616;

#[repr(C)]
struct V4l2Capability {
    driver: [u8; 16],
    card: [u8; 32],
    bus_info: [u8; 32],
    version: u32,
    capabilities: u32,
    device_caps: u32,
    reserved: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct V4l2PixFormat {
    width: u32,
    height: u32,
    pixelformat: u32,
    field: u32,
    bytesperline: u32,
    sizeimage: u32,
    colorspace: u32,
    priv_: u32,
    flags: u32,
    enc: u32,
    quantization: u32,
    xfer_func: u32,
}

#[repr(C)]
struct V4l2Format {
    type_: u32,
    _pad: u32, // 8-byte alignment for union containing pointer on 64-bit Linux
    pix: V4l2PixFormat,
    _rest: [u8; 200 - std::mem::size_of::<V4l2PixFormat>()],
}

/// `v4l2_streamparm` with its union as `v4l2_captureparm`.
#[repr(C)]
struct V4l2StreamParm {
    type_: u32,
    capability: u32,
    capturemode: u32,
    /// The seconds between two frames, as a fraction.
    timeperframe: (u32, u32),
    extendedmode: u32,
    readbuffers: u32,
    _rest: [u32; 44],
}

#[repr(C)]
struct V4l2RequestBuffers {
    count: u32,
    type_: u32,
    memory: u32,
    capabilities: u32,
    flags: u8,
    reserved: [u8; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct V4l2Timecode {
    type_: u32,
    flags: u32,
    frames: u8,
    seconds: u8,
    minutes: u8,
    hours: u8,
    userbits: [u8; 4],
}

#[repr(C)]
struct V4l2Buffer {
    index: u32,
    type_: u32,
    bytesused: u32,
    flags: u32,
    field: u32,
    _pad0: u32,
    timestamp_sec: i64,
    timestamp_usec: i64,
    timecode: V4l2Timecode,
    sequence: u32,
    memory: u32,
    m_offset: u64,
    length: u32,
    reserved2: u32,
    request_fd: i32,
    _pad1: u32,
}

const _: () = {
    assert!(std::mem::size_of::<V4l2Capability>() == 104);
    assert!(std::mem::size_of::<V4l2Format>() == 208);
    assert!(std::mem::size_of::<V4l2StreamParm>() == 204);
    assert!(std::mem::size_of::<V4l2RequestBuffers>() == 20);
    assert!(std::mem::size_of::<V4l2Buffer>() == 88);
};

/// Latest decoded camera frame in tightly-packed BGRA8888.
pub struct CameraFrame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Active background V4L2 camera capture handle.
pub struct V4l2CameraCapture {
    info: CameraCaptureInfo,
    latest: Arc<Mutex<Option<Arc<CameraFrame>>>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl V4l2CameraCapture {
    /// Opens a V4L2 camera device and starts streaming BGRA frames on a background thread.
    pub fn start(
        device_id: Option<&str>,
        resolution: CameraCaptureResolution,
        fps: u32,
    ) -> Result<Self> {
        let cameras = list_cameras()?;
        let chosen = match device_id {
            Some(id) => cameras
                .iter()
                .find(|c| c.id == id || c.name == id)
                .cloned()
                .unwrap_or_else(|| CameraDevice {
                    id: id.to_string(),
                    name: id.to_string(),
                }),
            None => cameras
                .into_iter()
                .next()
                .context("No V4L2 video capture camera was found.")?,
        };

        let (req_w, req_h) = resolution.dimensions();
        let fd = open_v4l2_device(Path::new(&chosen.id))?;

        let cap = query_capability(fd).inspect_err(|_| close_fd(fd))?;
        let eff_caps = effective_v4l2_caps(cap.capabilities, cap.device_caps);
        if eff_caps & V4L2_CAP_VIDEO_CAPTURE == 0 {
            close_fd(fd);
            bail!("Camera {} does not support video capture.", chosen.id);
        }
        if eff_caps & V4L2_CAP_STREAMING == 0 {
            close_fd(fd);
            bail!("Camera {} does not support MMAP streaming.", chosen.id);
        }

        // YUYV needs no JPEG decoding, but a USB 2 camera sends large pictures in it only a few times a second, or not
        // at all: MJPEG then.
        let negotiate = |pixelformat: u32| {
            let format = set_v4l2_format(fd, req_w, req_h, pixelformat).ok().filter(|f| f.pixelformat == pixelformat)?;
            Some((format, set_v4l2_frame_rate(fd, fps)))
        };
        let score = |(format, rate): &(V4l2PixFormat, Option<f64>)| format_score((format.width, format.height), *rate, (req_w, req_h), fps);
        let negotiated = match negotiate(V4L2_PIX_FMT_YUYV) {
            Some(yuyv) if score(&yuyv) == format_score((req_w, req_h), None, (req_w, req_h), fps) => Some(yuyv),
            yuyv => match negotiate(V4L2_PIX_FMT_MJPEG) {
                Some(mjpeg) if yuyv.as_ref().is_none_or(|yuyv| score(&mjpeg) > score(yuyv)) => Some(mjpeg),
                // Set again, as asking for MJPEG changed the camera.
                _ => yuyv.and_then(|_| negotiate(V4L2_PIX_FMT_YUYV)),
            },
        };

        let Some((fmt, frame_rate)) = negotiated else {
            close_fd(fd);
            bail!(
                "Camera {} does not support YUYV or MJPEG pixel formats.",
                chosen.id
            );
        };

        let frames_per_second = frame_rate.unwrap_or(fps as f64);

        let mut req = V4l2RequestBuffers {
            count: 4,
            type_: V4L2_BUF_TYPE_VIDEO_CAPTURE,
            memory: V4L2_MEMORY_MMAP,
            capabilities: 0,
            flags: 0,
            reserved: [0; 3],
        };
        if ioctl_mut(fd, VIDIOC_REQBUFS, &mut req).is_err() || req.count == 0 {
            close_fd(fd);
            bail!("Failed to request V4L2 MMAP buffers for {}.", chosen.id);
        }

        let mut mapped: Vec<(*mut u8, usize)> = Vec::new();
        for idx in 0..req.count {
            let mut buf: V4l2Buffer = unsafe { std::mem::zeroed() };
            buf.index = idx;
            buf.type_ = V4L2_BUF_TYPE_VIDEO_CAPTURE;
            buf.memory = V4L2_MEMORY_MMAP;
            if ioctl_mut(fd, VIDIOC_QUERYBUF, &mut buf).is_err() {
                unmap_all(&mapped);
                close_fd(fd);
                bail!("VIDIOC_QUERYBUF failed for {}.", chosen.id);
            }
            let ptr = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    buf.length as usize,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED,
                    fd,
                    buf.m_offset as libc::off_t,
                )
            };
            if ptr == libc::MAP_FAILED {
                unmap_all(&mapped);
                close_fd(fd);
                bail!("mmap failed for V4L2 buffer on {}.", chosen.id);
            }
            mapped.push((ptr.cast::<u8>(), buf.length as usize));

            if ioctl_mut(fd, VIDIOC_QBUF, &mut buf).is_err() {
                unmap_all(&mapped);
                close_fd(fd);
                bail!("VIDIOC_QBUF failed for {}.", chosen.id);
            }
        }

        let mut stream_type = V4L2_BUF_TYPE_VIDEO_CAPTURE;
        if ioctl_mut(fd, VIDIOC_STREAMON, &mut stream_type).is_err() {
            unmap_all(&mapped);
            close_fd(fd);
            bail!("VIDIOC_STREAMON failed for {}.", chosen.id);
        }

        let pix_name = fourcc_to_string(fmt.pixelformat);
        let info = CameraCaptureInfo {
            name: chosen.name,
            width: fmt.width,
            height: fmt.height,
            frames_per_second,
            pixel_format: pix_name,
        };

        let latest = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let worker_latest = Arc::clone(&latest);
        let worker_stop = Arc::clone(&stop);
        let width = fmt.width;
        let height = fmt.height;
        let stride = fmt.bytesperline as usize;
        let pixelformat = fmt.pixelformat;

        // Convert raw pointers to usize for Send into dedicated owner thread (unmapped on exit).
        let mapped_send: Vec<(usize, usize)> = mapped.into_iter().map(|(p, l)| (p as usize, l)).collect();

        let worker = thread::Builder::new()
            .name("sharex-v4l2-camera".into())
            .spawn(move || {
                let mapped: Vec<(*mut u8, usize)> = mapped_send
                    .into_iter()
                    .map(|(p, l)| (p as *mut u8, l))
                    .collect();

                while !worker_stop.load(Ordering::Acquire) {
                    let mut pfd = libc::pollfd {
                        fd,
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    let rc = unsafe { libc::poll(&mut pfd, 1, 50) };
                    if rc <= 0 {
                        continue;
                    }
                    let mut buf: V4l2Buffer = unsafe { std::mem::zeroed() };
                    buf.type_ = V4L2_BUF_TYPE_VIDEO_CAPTURE;
                    buf.memory = V4L2_MEMORY_MMAP;
                    if ioctl_mut(fd, VIDIOC_DQBUF, &mut buf).is_err() {
                        if pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                            // Unplugged: `poll` never waits again, and the last picture must not stay on the video.
                            log::warn!("the camera is gone; its picture is removed");
                            if let Ok(mut guard) = worker_latest.lock() {
                                *guard = None;
                            }
                            break;
                        }
                        continue;
                    }

                    if buf.flags & V4L2_BUF_FLAG_ERROR == 0
                        && let Some(&(ptr, len)) = mapped.get(buf.index as usize)
                    {
                        let used = (buf.bytesused as usize).min(len);
                        let raw = unsafe { std::slice::from_raw_parts(ptr, used) };
                        let decoded = if pixelformat == V4L2_PIX_FMT_YUYV {
                            yuyv_to_bgra(raw, stride, width, height).map(|bgra| (width, height, bgra))
                        } else if pixelformat == V4L2_PIX_FMT_MJPEG {
                            decode_mjpeg_to_bgra(raw)
                        } else {
                            None
                        };
                        if let Some((fw, fh, pixels)) = decoded
                            && let Ok(mut guard) = worker_latest.lock()
                        {
                            *guard = Some(Arc::new(CameraFrame {
                                width: fw,
                                height: fh,
                                bgra: pixels,
                            }));
                        }
                    }

                    let _ = ioctl_mut(fd, VIDIOC_QBUF, &mut buf);
                }

                let mut off_type = V4L2_BUF_TYPE_VIDEO_CAPTURE;
                let _ = ioctl_mut(fd, VIDIOC_STREAMOFF, &mut off_type);
                unmap_all(&mapped);
                close_fd(fd);
            })
            .context("spawning V4L2 camera thread")?;

        Ok(Self {
            info,
            latest,
            stop,
            worker: Some(worker),
        })
    }

    pub fn info(&self) -> CameraCaptureInfo {
        self.info.clone()
    }

    /// The latest frame, shared: a recording reads it far more often than the camera makes a new one.
    pub fn latest_frame(&self) -> Option<Arc<CameraFrame>> {
        self.latest.lock().ok().and_then(|g| g.clone())
    }
}

impl Drop for V4l2CameraCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

/// Enumerates V4L2 video capture devices under `/dev/video*`.
pub fn list_cameras() -> Result<Vec<CameraDevice>> {
    let mut nodes: Vec<(u32, PathBuf)> = Vec::new();
    let Ok(entries) = fs::read_dir("/dev") else {
        return Ok(Vec::new());
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if let Some(idx) = parse_video_node_index(name_str) {
            nodes.push((idx, entry.path()));
        }
    }
    nodes.sort_by_key(|(idx, _)| *idx);

    let mut cameras = Vec::new();
    for (idx, path) in nodes {
        let Ok(fd) = open_v4l2_device(&path) else {
            continue;
        };
        let cap_res = query_capability(fd);
        close_fd(fd);

        let Ok(cap) = cap_res else {
            continue;
        };
        let eff_caps = effective_v4l2_caps(cap.capabilities, cap.device_caps);
        if eff_caps & V4L2_CAP_VIDEO_CAPTURE == 0 {
            continue;
        }
        let card = c_bytes_to_string(&cap.card);
        let name = if !card.is_empty() {
            card
        } else {
            read_sysfs_video_name(idx).unwrap_or_else(|| path.to_string_lossy().into_owned())
        };
        cameras.push(CameraDevice {
            id: path.to_string_lossy().into_owned(),
            name,
        });
    }
    Ok(cameras)
}

/// Parses the numeric suffix of a `/dev/videoN` filename.
pub fn parse_video_node_index(file_name: &str) -> Option<u32> {
    let suffix = file_name.strip_prefix("video")?;
    if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    suffix.parse().ok()
}

/// Resolves the effective capability flags for a V4L2 node (filtering metadata-only nodes).
pub const fn effective_v4l2_caps(capabilities: u32, device_caps: u32) -> u32 {
    if capabilities & V4L2_CAP_DEVICE_CAPS != 0 {
        device_caps
    } else {
        capabilities
    }
}

/// Formats a V4L2 fourcc code as a 4-character ASCII string.
pub fn fourcc_to_string(fourcc: u32) -> String {
    let bytes = fourcc.to_le_bytes();
    bytes
        .into_iter()
        .map(|b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '?' })
        .collect()
}

fn c_bytes_to_string(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_string()
}

fn read_sysfs_video_name(index: u32) -> Option<String> {
    fs::read_to_string(format!("/sys/class/video4linux/video{index}/name"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn open_v4l2_device(path: &Path) -> Result<libc::c_int> {
    let c_path = CString::new(path.as_os_str().as_bytes())
        .with_context(|| format!("invalid V4L2 path {}", path.display()))?;
    let fd = unsafe { libc::open(c_path.as_ptr(), libc::O_RDWR | libc::O_NONBLOCK | libc::O_CLOEXEC) };
    if fd < 0 {
        bail!(
            "Opening V4L2 device {} failed: {}",
            path.display(),
            std::io::Error::last_os_error()
        );
    }
    Ok(fd)
}

fn close_fd(fd: libc::c_int) {
    unsafe {
        libc::close(fd);
    }
}

fn unmap_all(mapped: &[(*mut u8, usize)]) {
    for &(ptr, len) in mapped {
        unsafe {
            libc::munmap(ptr.cast::<libc::c_void>(), len);
        }
    }
}

fn ioctl_mut<T>(fd: libc::c_int, req: u64, arg: &mut T) -> Result<()> {
    let rc = unsafe { libc::ioctl(fd, req as _, arg as *mut T) };
    if rc < 0 {
        bail!("V4L2 ioctl 0x{req:x} failed: {}", std::io::Error::last_os_error());
    }
    Ok(())
}

fn query_capability(fd: libc::c_int) -> Result<V4l2Capability> {
    let mut cap: V4l2Capability = unsafe { std::mem::zeroed() };
    ioctl_mut(fd, VIDIOC_QUERYCAP, &mut cap)?;
    Ok(cap)
}

fn set_v4l2_format(fd: libc::c_int, width: u32, height: u32, pixelformat: u32) -> Result<V4l2PixFormat> {
    let mut fmt: V4l2Format = unsafe { std::mem::zeroed() };
    fmt.type_ = V4L2_BUF_TYPE_VIDEO_CAPTURE;
    fmt.pix.width = width;
    fmt.pix.height = height;
    fmt.pix.pixelformat = pixelformat;
    fmt.pix.field = V4L2_FIELD_ANY;
    ioctl_mut(fd, VIDIOC_S_FMT, &mut fmt)?;
    Ok(fmt.pix)
}

/// Asks the camera for `fps` frames a second; returns the rate it will use, or `None` when it takes none.
fn set_v4l2_frame_rate(fd: libc::c_int, fps: u32) -> Option<f64> {
    let mut parm: V4l2StreamParm = unsafe { std::mem::zeroed() };
    parm.type_ = V4L2_BUF_TYPE_VIDEO_CAPTURE;
    parm.timeperframe = (1, fps.max(1));
    ioctl_mut(fd, VIDIOC_S_PARM, &mut parm).ok()?;
    let (seconds, frames) = parm.timeperframe;
    (parm.capability & V4L2_CAP_TIMEPERFRAME != 0 && seconds > 0 && frames > 0).then(|| frames as f64 / seconds as f64)
}

/// How well a format the camera offers fits: first how many of the `wanted` pixels it has, then how many of the `fps`
/// frames a second. More than that is no better, and a camera that doesn't tell its rate is taken to reach it.
fn format_score((width, height): (u32, u32), rate: Option<f64>, wanted: (u32, u32), fps: u32) -> (u64, u32) {
    let pixels = u64::from(width.min(wanted.0)) * u64::from(height.min(wanted.1));
    (pixels, rate.map_or(fps, |rate| (rate.round() as u32).min(fps)))
}

fn decode_mjpeg_to_bgra(raw: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let img = image::load_from_memory_with_format(raw, image::ImageFormat::Jpeg)
        .ok()?
        .to_rgba8();
    let (w, h) = img.dimensions();
    let mut bgra = img.into_raw();
    for px in bgra.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
        px[3] = 255;
    }
    Some((w, h, bgra))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_video_device_node_indices_strictly() {
        assert_eq!(parse_video_node_index("video0"), Some(0));
        assert_eq!(parse_video_node_index("video12"), Some(12));
        assert_eq!(parse_video_node_index("video"), None);
        assert_eq!(parse_video_node_index("video0a"), None);
        assert_eq!(parse_video_node_index("media0"), None);
    }

    #[test]
    fn the_format_with_the_larger_then_the_smoother_picture_wins() {
        let score = |size, rate| format_score(size, rate, (1280, 720), 30);
        let wanted = score((1280, 720), None);
        // YUYV over USB 2, against MJPEG.
        assert!(score((1280, 720), Some(10.0)) < score((1280, 720), Some(30.0)));
        assert!(score((640, 480), Some(30.0)) < score((1280, 720), Some(15.0)));
        // More than was asked for is no better.
        assert_eq!(score((1920, 1080), Some(60.0)), wanted);
        assert_eq!(score((1280, 720), Some(29.97)), wanted);
    }

    #[test]
    fn effective_v4l2_caps_filters_metadata_only_nodes() {
        // Real video capture node: capabilities has DEVICE_CAPS, device_caps has VIDEO_CAPTURE.
        let cap = V4L2_CAP_DEVICE_CAPS | V4L2_CAP_VIDEO_CAPTURE;
        let meta_only_dev_caps = 0x0080_0000; // V4L2_CAP_META_CAPTURE
        assert_eq!(effective_v4l2_caps(cap, meta_only_dev_caps) & V4L2_CAP_VIDEO_CAPTURE, 0);
        assert_ne!(
            effective_v4l2_caps(cap, V4L2_CAP_VIDEO_CAPTURE | V4L2_CAP_STREAMING)
                & V4L2_CAP_VIDEO_CAPTURE,
            0
        );
        // Legacy driver without DEVICE_CAPS falls back to capabilities.
        assert_ne!(effective_v4l2_caps(V4L2_CAP_VIDEO_CAPTURE, 0) & V4L2_CAP_VIDEO_CAPTURE, 0);
    }

    #[test]
    fn fourcc_formatting_matches_v4l2_names() {
        assert_eq!(fourcc_to_string(V4L2_PIX_FMT_YUYV), "YUYV");
        assert_eq!(fourcc_to_string(V4L2_PIX_FMT_MJPEG), "MJPG");
    }
}
