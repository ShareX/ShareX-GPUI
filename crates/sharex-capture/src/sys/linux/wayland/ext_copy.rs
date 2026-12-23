//! Direct Wayland output capture via `ext-image-copy-capture-v1` (preferred) and `zwlr-screencopy-manager-v1` v3.
//!
//! Enumerates outputs (`wl_output` + `zxdg_output_manager_v1`) and captures all active outputs in parallel on a single
//! persistent Wayland connection, reusing `memfd` SHM buffers across warm captures without zero-clearing fresh
//! allocations.

use crate::{MonitorInfo, PixelRect};
use anyhow::{Context, Result, bail, ensure};
use image::RgbaImage;
use memmap2::MmapMut;
use rayon::prelude::*;
use std::collections::HashMap;
use std::ffi::CString;
use std::fs::File;
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};
use wayland_client::protocol::{wl_buffer, wl_callback, wl_output, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, WEnum};
use wayland_protocols::ext::image_capture_source::v1::client::{
    ext_image_capture_source_v1, ext_output_image_capture_source_manager_v1,
};
use wayland_protocols::ext::image_copy_capture::v1::client::{
    ext_image_copy_capture_frame_v1, ext_image_copy_capture_manager_v1,
    ext_image_copy_capture_session_v1,
};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1, zwlr_screencopy_manager_v1,
};

/// Each active output's logical rectangle `(x, y, width, height)` in the compositor's layout.
type LogicalRect = (f64, f64, f64, f64);

/// Result of capturing every active Wayland output on a single connection.
pub(crate) struct CapturedDesktop {
    pub monitors: Vec<MonitorInfo>,
    pub images: Vec<RgbaImage>,
    /// Pre-built straight-BGRA bytes (`alpha = 255`) for the single-monitor fast path.
    pub bgra: Option<Vec<u8>>,
    /// Each active output's logical rectangle `(x, y, width, height)` in the compositor's layout.
    pub logical: Vec<LogicalRect>,
}

/// Supported pixel layouts in a Wayland `wl_shm` buffer (little-endian 32-bit words).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShmPixelFormat {
    /// Bytes `[B, G, R, A]` (`ARGB8888`).
    Bgra8,
    /// Bytes `[B, G, R, X]` (`XRGB8888`).
    Bgrx8,
    /// Bytes `[R, G, B, A]` (`ABGR8888`).
    Rgba8,
    /// Bytes `[R, G, B, X]` (`XBGR8888`).
    Rgbx8,
    /// Bytes `[A, R, G, B]` (`BGRA8888`).
    Argb8,
    /// Bytes `[A, B, G, R]` (`RGBA8888`).
    Abgr8,
}

impl ShmPixelFormat {
    pub(crate) fn from_wl_shm(format: wl_shm::Format) -> Option<Self> {
        match format {
            wl_shm::Format::Argb8888 => Some(Self::Bgra8),
            wl_shm::Format::Xrgb8888 => Some(Self::Bgrx8),
            wl_shm::Format::Abgr8888 => Some(Self::Rgba8),
            wl_shm::Format::Xbgr8888 => Some(Self::Rgbx8),
            wl_shm::Format::Bgra8888 => Some(Self::Argb8),
            wl_shm::Format::Rgba8888 => Some(Self::Abgr8),
            _ => None,
        }
    }
}

/// Preferred `wl_shm` formats in order: native little-endian BGRx/BGRA first so BGRA tile generation is a plain copy.
const PREFERRED_FORMATS: [wl_shm::Format; 6] = [
    wl_shm::Format::Xrgb8888,
    wl_shm::Format::Argb8888,
    wl_shm::Format::Xbgr8888,
    wl_shm::Format::Abgr8888,
    wl_shm::Format::Bgra8888,
    wl_shm::Format::Rgba8888,
];

fn pick_preferred_format(formats: &[wl_shm::Format]) -> Option<wl_shm::Format> {
    PREFERRED_FORMATS.into_iter().find(|f| formats.contains(f))
}

/// What a frame needs to stand upright. Frames come in the output's own (landscape) orientation; the transform says
/// how the compositor turns the desktop onto it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rotation {
    None,
    Clockwise90,
    Clockwise180,
    Clockwise270,
    FlipHorizontal,
    FlipVertical,
}

/// The rotation for a transform; `None` for the flipped 90 and 270 transforms, where the order of flip and rotation
/// differs between tools, so those take the xcap path.
pub(crate) fn rotation_for_transform(transform: wl_output::Transform) -> Option<Rotation> {
    match transform {
        wl_output::Transform::Normal => Some(Rotation::None),
        wl_output::Transform::_90 => Some(Rotation::Clockwise90),
        wl_output::Transform::_180 => Some(Rotation::Clockwise180),
        wl_output::Transform::_270 => Some(Rotation::Clockwise270),
        wl_output::Transform::Flipped => Some(Rotation::FlipHorizontal),
        // A horizontal flip and 180 degrees, in either order.
        wl_output::Transform::Flipped180 => Some(Rotation::FlipVertical),
        _ => None,
    }
}

/// Whether the transform swaps the output's width and height.
pub(crate) fn is_turned(transform: wl_output::Transform) -> bool {
    matches!(
        transform,
        wl_output::Transform::_90
            | wl_output::Transform::_270
            | wl_output::Transform::Flipped90
            | wl_output::Transform::Flipped270
    )
}

/// Persistent `memfd`-backed `wl_buffer`. Never pre-cleared on creation because the compositor overwrites all bytes.
struct ShmBuffer {
    _file: File,
    mmap: MmapMut,
    pool: wl_shm_pool::WlShmPool,
    buffer: wl_buffer::WlBuffer,
    width: u32,
    height: u32,
    stride: u32,
    format: wl_shm::Format,
}

impl ShmBuffer {
    fn new(
        shm: &wl_shm::WlShm,
        qh: &QueueHandle<WaylandState>,
        width: u32,
        height: u32,
        stride: u32,
        format: wl_shm::Format,
    ) -> Result<Self> {
        let byte_size = (stride as usize)
            .checked_mul(height as usize)
            .filter(|&n| n > 0 && n <= i32::MAX as usize)
            .context("Wayland SHM buffer size overflow")?;
        let name = CString::new("sharex-capture-shm").unwrap();
        let raw_fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
        if raw_fd < 0 {
            bail!("memfd_create failed: {}", std::io::Error::last_os_error());
        }
        let owned = unsafe { OwnedFd::from_raw_fd(raw_fd) };
        if unsafe { libc::ftruncate(owned.as_raw_fd(), byte_size as libc::off_t) } < 0 {
            bail!("ftruncate on memfd failed: {}", std::io::Error::last_os_error());
        }
        let file = File::from(owned);
        let mmap = unsafe { MmapMut::map_mut(&file) }.context("mmap on Wayland SHM memfd")?;
        let pool = shm.create_pool(file.as_fd(), byte_size as i32, qh, ());
        let buffer = pool.create_buffer(0, width as i32, height as i32, stride as i32, format, qh, ());
        Ok(Self { _file: file, mmap, pool, buffer, width, height, stride, format })
    }

    fn matches(&self, width: u32, height: u32, stride: u32, format: wl_shm::Format) -> bool {
        self.width == width && self.height == height && self.stride == stride && self.format == format
    }
}

impl Drop for ShmBuffer {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.pool.destroy();
    }
}

#[derive(Clone)]
struct OutputState {
    global_name: u32,
    wl_output: wl_output::WlOutput,
    xdg_output: Option<zxdg_output_v1::ZxdgOutputV1>,
    wl_name: String,
    xdg_name: String,
    model: String,
    wl_x: i32,
    wl_y: i32,
    logical_x: i32,
    logical_y: i32,
    logical_w: i32,
    logical_h: i32,
    has_logical: bool,
    current_mode: Option<(u32, u32)>,
    preferred_mode: Option<(u32, u32)>,
    scale: i32,
    transform: wl_output::Transform,
}

impl OutputState {
    fn new(global_name: u32, wl_output: wl_output::WlOutput) -> Self {
        Self {
            global_name,
            wl_output,
            xdg_output: None,
            wl_name: String::new(),
            xdg_name: String::new(),
            model: String::new(),
            wl_x: 0,
            wl_y: 0,
            logical_x: 0,
            logical_y: 0,
            logical_w: 0,
            logical_h: 0,
            has_logical: false,
            current_mode: None,
            preferred_mode: None,
            scale: 1,
            transform: wl_output::Transform::Normal,
        }
    }

    fn mode_size(&self) -> Option<(u32, u32)> {
        let (w, h) = self.current_mode.or(self.preferred_mode)?;
        (w > 0 && h > 0).then_some((w, h))
    }

    fn display_name(&self) -> String {
        if !self.wl_name.is_empty() {
            self.wl_name.clone()
        } else if !self.xdg_name.is_empty() {
            self.xdg_name.clone()
        } else if !self.model.is_empty() {
            self.model.clone()
        } else {
            format!("wl_output-{}", self.global_name)
        }
    }

    fn upright_pixels(&self) -> Option<(u32, u32)> {
        let (w, h) = self.mode_size()?;
        Some(if is_turned(self.transform) { (h, w) } else { (w, h) })
    }

    fn logical_rect(&self) -> Option<(i32, i32, u32, u32)> {
        let (uw, uh) = self.upright_pixels()?;
        if self.has_logical && self.logical_w > 0 && self.logical_h > 0 {
            Some((self.logical_x, self.logical_y, self.logical_w as u32, self.logical_h as u32))
        } else {
            let scale = self.scale.max(1) as f64;
            Some((self.wl_x, self.wl_y, (uw as f64 / scale).round().max(1.0) as u32, (uh as f64 / scale).round().max(1.0) as u32))
        }
    }
}

#[derive(Default)]
struct ExtSessionState {
    width: u32,
    height: u32,
    shm_formats: Vec<wl_shm::Format>,
    constraints_done: bool,
    constraints_changed: bool,
    stopped: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExtOutcome {
    Pending,
    Ready,
    RetryConstraints,
    Failed,
}

struct ExtFrameState {
    outcome: ExtOutcome,
    transform: Option<wl_output::Transform>,
}

impl Default for ExtFrameState {
    fn default() -> Self {
        Self { outcome: ExtOutcome::Pending, transform: None }
    }
}

#[derive(Default)]
struct WlrFrameState {
    formats: Vec<(wl_shm::Format, u32, u32, u32)>,
    buffer_done: bool,
    y_invert: bool,
    ready: bool,
    failed: bool,
}

struct WaylandState {
    shm: Option<wl_shm::WlShm>,
    xdg_output_mgr: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1>,
    wlr_manager: Option<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1>,
    wlr_version: u32,
    ext_manager: Option<ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1>,
    ext_output_source_mgr: Option<ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1>,
    outputs: Vec<OutputState>,
    initial_ready: bool,
    topology_dirty: bool,
    sync_done: bool,
    ext_sessions: Vec<ExtSessionState>,
    ext_frames: Vec<ExtFrameState>,
    wlr_frames: Vec<WlrFrameState>,
}

impl WaylandState {
    fn new() -> Self {
        Self {
            shm: None,
            xdg_output_mgr: None,
            wlr_manager: None,
            wlr_version: 0,
            ext_manager: None,
            ext_output_source_mgr: None,
            outputs: Vec::new(),
            initial_ready: false,
            topology_dirty: false,
            sync_done: false,
            ext_sessions: Vec::new(),
            ext_frames: Vec::new(),
            wlr_frames: Vec::new(),
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for WaylandState {
    fn event(state: &mut Self, registry: &wl_registry::WlRegistry, event: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        match event {
            wl_registry::Event::Global { name, interface, version } => match interface.as_str() {
                "wl_shm" if state.shm.is_none() => {
                    state.shm = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "wl_output" => {
                    if state.initial_ready {
                        state.topology_dirty = true;
                        return;
                    }
                    let wl_output = registry.bind(name, version.min(4), qh, name);
                    state.outputs.push(OutputState::new(name, wl_output));
                }
                "zxdg_output_manager_v1" if state.xdg_output_mgr.is_none() => {
                    state.xdg_output_mgr = Some(registry.bind(name, version.min(3), qh, ()));
                }
                "zwlr_screencopy_manager_v1" if version >= 3 && state.wlr_manager.is_none() => {
                    state.wlr_version = version.min(3);
                    state.wlr_manager = Some(registry.bind(name, state.wlr_version, qh, ()));
                }
                "ext_image_copy_capture_manager_v1" if state.ext_manager.is_none() => {
                    state.ext_manager = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "ext_output_image_capture_source_manager_v1" if state.ext_output_source_mgr.is_none() => {
                    state.ext_output_source_mgr = Some(registry.bind(name, version.min(1), qh, ()));
                }
                _ => {}
            },
            wl_registry::Event::GlobalRemove { name }
                if state.outputs.iter().any(|o| o.global_name == name) =>
            {
                state.topology_dirty = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_shm::WlShm, ()> for WaylandState {
    fn event(_: &mut Self, _: &wl_shm::WlShm, _: wl_shm::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for WaylandState {
    fn event(_: &mut Self, _: &wl_shm_pool::WlShmPool, _: wl_shm_pool::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<wl_buffer::WlBuffer, ()> for WaylandState {
    fn event(_: &mut Self, _: &wl_buffer::WlBuffer, _: wl_buffer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<wl_callback::WlCallback, ()> for WaylandState {
    fn event(state: &mut Self, _: &wl_callback::WlCallback, event: wl_callback::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if matches!(event, wl_callback::Event::Done { .. }) {
            state.sync_done = true;
        }
    }
}

impl Dispatch<wl_output::WlOutput, u32> for WaylandState {
    fn event(state: &mut Self, _: &wl_output::WlOutput, event: wl_output::Event, global_name: &u32, _: &Connection, _: &QueueHandle<Self>) {
        let Some(out) = state.outputs.iter_mut().find(|o| o.global_name == *global_name) else {
            return;
        };
        match event {
            wl_output::Event::Name { name } => out.wl_name = name,
            wl_output::Event::Geometry { x, y, model, transform, .. } => {
                let new_transform = match transform {
                    WEnum::Value(t) => t,
                    WEnum::Unknown(_) => out.transform,
                };
                if state.initial_ready && (out.wl_x != x || out.wl_y != y || out.transform != new_transform) {
                    state.topology_dirty = true;
                }
                out.wl_x = x;
                out.wl_y = y;
                out.model = model;
                out.transform = new_transform;
            }
            wl_output::Event::Mode { flags: WEnum::Value(flags), width, height, .. } => {
                if width > 0 && height > 0 {
                    let size = (width as u32, height as u32);
                    if flags.contains(wl_output::Mode::Current) {
                        if state.initial_ready && out.current_mode != Some(size) {
                            state.topology_dirty = true;
                        }
                        out.current_mode = Some(size);
                    } else if flags.contains(wl_output::Mode::Preferred) && out.preferred_mode.is_none() {
                        out.preferred_mode = Some(size);
                    }
                }
            }
            wl_output::Event::Scale { factor } if factor > 0 => {
                if state.initial_ready && out.scale != factor {
                    state.topology_dirty = true;
                }
                out.scale = factor;
            }
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_manager_v1::ZxdgOutputManagerV1, ()> for WaylandState {
    fn event(_: &mut Self, _: &zxdg_output_manager_v1::ZxdgOutputManagerV1, _: zxdg_output_manager_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, u32> for WaylandState {
    fn event(state: &mut Self, _: &zxdg_output_v1::ZxdgOutputV1, event: zxdg_output_v1::Event, global_name: &u32, _: &Connection, _: &QueueHandle<Self>) {
        let Some(out) = state.outputs.iter_mut().find(|o| o.global_name == *global_name) else {
            return;
        };
        match event {
            zxdg_output_v1::Event::Name { name } => out.xdg_name = name,
            zxdg_output_v1::Event::LogicalPosition { x, y } => {
                if state.initial_ready && (out.logical_x != x || out.logical_y != y) {
                    state.topology_dirty = true;
                }
                out.logical_x = x;
                out.logical_y = y;
                out.has_logical = true;
            }
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                if state.initial_ready && (out.logical_w != width || out.logical_h != height) {
                    state.topology_dirty = true;
                }
                out.logical_w = width;
                out.logical_h = height;
                out.has_logical = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1, ()> for WaylandState {
    fn event(_: &mut Self, _: &zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1, _: zwlr_screencopy_manager_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1, usize> for WaylandState {
    fn event(state: &mut Self, _: &zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1, event: zwlr_screencopy_frame_v1::Event, &slot: &usize, _: &Connection, _: &QueueHandle<Self>) {
        let Some(frame) = state.wlr_frames.get_mut(slot) else {
            return;
        };
        match event {
            zwlr_screencopy_frame_v1::Event::Buffer { format: WEnum::Value(fmt), width, height, stride } => {
                if ShmPixelFormat::from_wl_shm(fmt).is_some()
                    && width > 0
                    && height > 0
                    && width.checked_mul(4).is_some_and(|min_stride| stride >= min_stride)
                {
                    frame.formats.push((fmt, width, height, stride));
                }
            }
            zwlr_screencopy_frame_v1::Event::BufferDone => frame.buffer_done = true,
            zwlr_screencopy_frame_v1::Event::Flags { flags: WEnum::Value(flags) } => {
                frame.y_invert = flags.contains(zwlr_screencopy_frame_v1::Flags::YInvert);
            }
            zwlr_screencopy_frame_v1::Event::Ready { .. } => frame.ready = true,
            zwlr_screencopy_frame_v1::Event::Failed => frame.failed = true,
            _ => {}
        }
    }
}

impl Dispatch<ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1, ()> for WaylandState {
    fn event(_: &mut Self, _: &ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1, _: ext_image_copy_capture_manager_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1, ()> for WaylandState {
    fn event(_: &mut Self, _: &ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1, _: ext_output_image_capture_source_manager_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<ext_image_capture_source_v1::ExtImageCaptureSourceV1, ()> for WaylandState {
    fn event(_: &mut Self, _: &ext_image_capture_source_v1::ExtImageCaptureSourceV1, _: ext_image_capture_source_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1, usize> for WaylandState {
    fn event(state: &mut Self, _: &ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1, event: ext_image_copy_capture_session_v1::Event, &idx: &usize, _: &Connection, _: &QueueHandle<Self>) {
        let Some(sess) = state.ext_sessions.get_mut(idx) else {
            return;
        };
        match event {
            ext_image_copy_capture_session_v1::Event::BufferSize { width, height } => {
                if sess.constraints_done {
                    sess.constraints_done = false;
                    sess.constraints_changed = true;
                    sess.shm_formats.clear();
                }
                sess.width = width;
                sess.height = height;
            }
            ext_image_copy_capture_session_v1::Event::ShmFormat { format: WEnum::Value(fmt) } => {
                if sess.constraints_done {
                    sess.constraints_done = false;
                    sess.constraints_changed = true;
                    sess.shm_formats.clear();
                }
                sess.shm_formats.push(fmt);
            }
            ext_image_copy_capture_session_v1::Event::Done => sess.constraints_done = true,
            ext_image_copy_capture_session_v1::Event::Stopped => {
                sess.stopped = true;
                sess.constraints_done = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1, usize> for WaylandState {
    fn event(state: &mut Self, _: &ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1, event: ext_image_copy_capture_frame_v1::Event, &slot: &usize, _: &Connection, _: &QueueHandle<Self>) {
        let Some(frame) = state.ext_frames.get_mut(slot) else {
            return;
        };
        match event {
            ext_image_copy_capture_frame_v1::Event::Transform { transform: WEnum::Value(t) } => {
                frame.transform = Some(t);
            }
            ext_image_copy_capture_frame_v1::Event::Ready => frame.outcome = ExtOutcome::Ready,
            ext_image_copy_capture_frame_v1::Event::Failed { reason } => {
                frame.outcome = match reason {
                    WEnum::Value(ext_image_copy_capture_frame_v1::FailureReason::BufferConstraints) => {
                        ExtOutcome::RetryConstraints
                    }
                    _ => ExtOutcome::Failed,
                };
            }
            _ => {}
        }
    }
}

struct ExtSessionHandle {
    source: ext_image_capture_source_v1::ExtImageCaptureSourceV1,
    session: ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1,
}

impl Drop for ExtSessionHandle {
    fn drop(&mut self) {
        self.session.destroy();
        self.source.destroy();
    }
}

/// Persistent single-connection Wayland capturer with reusable `memfd` SHM buffers.
pub(crate) struct WaylandDirectCapturer {
    conn: Connection,
    queue: EventQueue<WaylandState>,
    state: WaylandState,
    shms: HashMap<u32, ShmBuffer>,
}

impl WaylandDirectCapturer {
    pub(crate) fn connect_with_deadline(deadline: Instant) -> Result<Self> {
        let conn = Connection::connect_to_env().context("no Wayland display")?;
        Self::from_connection_with_deadline(conn, deadline)
    }

    #[cfg(test)]
    pub(crate) fn from_connection(conn: Connection) -> Result<Self> {
        Self::from_connection_with_deadline(conn, Instant::now() + Duration::from_secs(5))
    }

    pub(crate) fn from_connection_with_deadline(conn: Connection, deadline: Instant) -> Result<Self> {
        let mut queue: EventQueue<WaylandState> = conn.new_event_queue();
        let qh = queue.handle();
        let mut state = WaylandState::new();
        let _registry = conn.display().get_registry(&qh, ());
        roundtrip_until_deadline(&conn, &mut queue, &mut state, deadline).context("reading Wayland registry")?;

        if let Some(mgr) = state.xdg_output_mgr.clone() {
            for out in &mut state.outputs {
                out.xdg_output = Some(mgr.get_xdg_output(&out.wl_output, &qh, out.global_name));
            }
        }
        roundtrip_until_deadline(&conn, &mut queue, &mut state, deadline).context("reading Wayland output metadata")?;
        state.initial_ready = true;

        ensure!(state.shm.is_some(), "Wayland compositor did not advertise wl_shm");
        ensure!(
            (state.ext_manager.is_some() && state.ext_output_source_mgr.is_some()) || state.wlr_manager.is_some(),
            "Wayland compositor offers neither ext-image-copy-capture-v1 nor zwlr_screencopy_manager_v1 v3"
        );

        Ok(Self {
            conn,
            queue,
            state,
            shms: HashMap::new(),
        })
    }

    fn drain_pending(&mut self) -> Result<()> {
        self.queue.dispatch_pending(&mut self.state)?;
        if let Some(guard) = self.queue.prepare_read() {
            match guard.read() {
                Ok(_) => {}
                Err(wayland_client::backend::WaylandError::Io(e))
                    if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e).context("reading Wayland events"),
            }
        }
        self.queue.dispatch_pending(&mut self.state)?;
        Ok(())
    }

    fn topology_dirty(&self) -> bool {
        self.state.topology_dirty
    }

    fn active_output_indices(&self) -> Vec<usize> {
        self.state
            .outputs
            .iter()
            .enumerate()
            .filter_map(|(i, o)| o.mode_size().map(|_| i))
            .collect()
    }

    fn build_monitors(&self, active: &[usize]) -> Result<(Vec<MonitorInfo>, Vec<LogicalRect>)> {
        ensure!(!active.is_empty(), "no active Wayland outputs");
        let mut raw_outputs = Vec::with_capacity(active.len());
        let mut logical_f64 = Vec::with_capacity(active.len());
        for &idx in active {
            let out = &self.state.outputs[idx];
            ensure!(
                rotation_for_transform(out.transform).is_some(),
                "{}: unsupported output transform {:?}",
                out.display_name(),
                out.transform
            );
            let pixels = out.upright_pixels().context("output missing mode")?;
            let logical = out.logical_rect().context("output missing logical size")?;
            let own_scale = pixels.1 as f64 / logical.3.max(1) as f64;
            logical_f64.push((logical.0 as f64, logical.1 as f64, logical.2 as f64, logical.3 as f64));
            raw_outputs.push((out.display_name(), logical, pixels, own_scale));
        }
        let max_scale = raw_outputs.iter().map(|(_, _, _, s)| *s).fold(0.0f64, f64::max);
        let grid = |v: f64| (v * max_scale).round();
        let mut monitors: Vec<MonitorInfo> = raw_outputs
            .into_iter()
            .map(|(name, logical, pixels, own_scale)| {
                let (width, height) = if (own_scale - max_scale).abs() < 0.01 {
                    pixels
                } else {
                    (grid(logical.2 as f64) as u32, grid(logical.3 as f64) as u32)
                };
                let bounds = PixelRect {
                    x: grid(logical.0 as f64) as i32,
                    y: grid(logical.1 as f64) as i32,
                    width,
                    height,
                };
                MonitorInfo {
                    id: 0,
                    name,
                    primary: false,
                    bounds,
                    scale_factor: max_scale as f32,
                    logical: (logical.0 as f32, logical.1 as f32, logical.2 as f32, logical.3 as f32),
                }
            })
            .collect();
        if let Some(primary) = monitors.iter().position(|m| m.bounds.contains(0, 0)).or((!monitors.is_empty()).then_some(0)) {
            monitors[primary].primary = true;
        }
        Ok((monitors, logical_f64))
    }

    pub(crate) fn capture_all(&mut self, include_cursor: bool, want_bgra: bool, deadline: Instant) -> Result<CapturedDesktop> {
        self.drain_pending()?;
        ensure!(!self.topology_dirty(), "Wayland output topology changed");

        let active = self.active_output_indices();
        let (monitors, logical) = self.build_monitors(&active)?;

        // Drop SHM buffers for outputs that are no longer active.
        let active_globals: Vec<u32> = active.iter().map(|&i| self.state.outputs[i].global_name).collect();
        self.shms.retain(|k, _| active_globals.contains(k));

        let captured = if self.state.ext_manager.is_some() && self.state.ext_output_source_mgr.is_some() {
            match self.capture_ext_parallel(&active, include_cursor, deadline) {
                Ok(frames) => frames,
                Err(ext_err) => {
                    if self.state.wlr_manager.is_some() {
                        log::debug!("ext-image-copy-capture failed ({ext_err:#}); trying direct zwlr_screencopy_manager_v1");
                        self.capture_wlr_parallel(&active, include_cursor, deadline)?
                    } else {
                        return Err(ext_err);
                    }
                }
            }
        } else {
            self.capture_wlr_parallel(&active, include_cursor, deadline)?
        };

        // Recheck topology after dispatching frame events so hotplugs/mode changes mid-grab trigger a clean reconnect.
        self.drain_pending()?;
        ensure!(!self.topology_dirty(), "Wayland output topology changed during capture");

        let make_bgra = want_bgra && captured.len() == 1;
        let mut images = Vec::with_capacity(captured.len());
        let mut bgra = None;
        for frame in captured {
            let shm = self.shms.get(&frame.global_name).context("missing SHM buffer after capture")?;
            let (rgba_img, maybe_bgra) = convert_shm_frame(
                &shm.mmap[..],
                shm.width,
                shm.height,
                shm.stride as usize,
                frame.format,
                frame.y_invert,
                frame.rotation,
                make_bgra,
            )?;
            images.push(rgba_img);
            if make_bgra {
                bgra = maybe_bgra;
            }
        }

        Ok(CapturedDesktop { monitors, images, bgra, logical })
    }

    fn wait_ext_constraints(&mut self, deadline: Instant) -> Result<()> {
        while !self.state.ext_sessions.iter().all(|s| s.constraints_done || s.stopped) {
            dispatch_until_deadline(&self.conn, &mut self.queue, &mut self.state, deadline)?;
        }
        for s in &mut self.state.ext_sessions {
            ensure!(!s.stopped, "ext-image-copy-capture session stopped");
            ensure!(s.width > 0 && s.height > 0, "ext-image-copy-capture returned zero buffer size");
            ensure!(
                pick_preferred_format(&s.shm_formats).is_some(),
                "ext-image-copy-capture offered no supported SHM format"
            );
            s.constraints_changed = false;
        }
        Ok(())
    }

    /// Captures all active outputs with fresh per-grab `ext-image-copy-capture-v1` sessions (destroyed on exit)
    /// because reusing a session across grabs lets static outputs block indefinitely until new damage arrives.
    fn capture_ext_parallel(&mut self, active: &[usize], include_cursor: bool, deadline: Instant) -> Result<Vec<CapturedFrameMeta>> {
        let shm_global = self.state.shm.clone().context("wl_shm missing")?;
        let ext_mgr = self.state.ext_manager.clone().context("ext_image_copy_capture_manager_v1 missing")?;
        let src_mgr = self.state.ext_output_source_mgr.clone().context("ext_output_image_capture_source_manager_v1 missing")?;
        let opts = if include_cursor {
            ext_image_copy_capture_manager_v1::Options::PaintCursors
        } else {
            ext_image_copy_capture_manager_v1::Options::empty()
        };

        let qh = self.queue.handle();
        self.state.ext_sessions = Vec::with_capacity(active.len());
        let mut sessions = Vec::with_capacity(active.len());
        for (slot_idx, &out_idx) in active.iter().enumerate() {
            let out = &self.state.outputs[out_idx];
            let source = src_mgr.create_source(&out.wl_output, &qh, ());
            self.state.ext_sessions.push(ExtSessionState::default());
            let session = ext_mgr.create_session(&source, opts, &qh, slot_idx);
            sessions.push(ExtSessionHandle { source, session });
        }

        let result = (|| -> Result<Vec<CapturedFrameMeta>> {
            self.conn.flush().context("flushing ext-image-copy-capture session creation")?;
            self.wait_ext_constraints(deadline)?;

            for attempt in 0..2 {
                if self.state.ext_sessions.iter().any(|s| s.constraints_changed || !s.constraints_done) {
                    self.wait_ext_constraints(deadline)?;
                }
                let qh = self.queue.handle();
                let mut specs = Vec::with_capacity(active.len());
                for (slot_idx, &out_idx) in active.iter().enumerate() {
                    let s = &self.state.ext_sessions[slot_idx];
                    ensure!(!s.stopped, "ext-image-copy-capture session stopped");
                    let w = s.width;
                    let h = s.height;
                    let wl_fmt = pick_preferred_format(&s.shm_formats)
                        .context("ext-image-copy-capture offered no supported SHM format")?;
                    let pix_fmt = ShmPixelFormat::from_wl_shm(wl_fmt).context("unsupported wl_shm format")?;
                    let stride = w.checked_mul(4).context("stride overflow")?;
                    let output_global = self.state.outputs[out_idx].global_name;
                    let output_transform = self.state.outputs[out_idx].transform;
                    let need_new = self.shms.get(&output_global).is_none_or(|b| !b.matches(w, h, stride, wl_fmt));
                    if need_new {
                        let buf = ShmBuffer::new(&shm_global, &qh, w, h, stride, wl_fmt)?;
                        self.shms.insert(output_global, buf);
                    }
                    specs.push((output_global, pix_fmt, w, h, output_transform));
                }

                self.state.ext_frames = (0..active.len()).map(|_| ExtFrameState::default()).collect();
                let mut frames = Vec::with_capacity(active.len());
                for (slot_idx, &(output_global, _, w, h, _)) in specs.iter().enumerate() {
                    let frame = sessions[slot_idx].session.create_frame(&qh, slot_idx);
                    let wl_buf = &self.shms[&output_global].buffer;
                    frame.attach_buffer(wl_buf);
                    frame.damage_buffer(0, 0, w as i32, h as i32);
                    frame.capture();
                    frames.push(frame);
                }
                let wait_res = (|| -> Result<()> {
                    self.conn.flush().context("flushing ext-image-copy-capture frames")?;
                    while self.state.ext_frames.iter().any(|f| f.outcome == ExtOutcome::Pending)
                        && !self.state.ext_sessions.iter().any(|s| s.stopped)
                    {
                        dispatch_until_deadline(&self.conn, &mut self.queue, &mut self.state, deadline)?;
                    }
                    Ok(())
                })();

                for frame in frames {
                    frame.destroy();
                }
                let _ = self.conn.flush();
                wait_res?;

                ensure!(
                    !self.state.ext_sessions.iter().any(|s| s.stopped),
                    "ext-image-copy-capture session stopped during frame"
                );
                if self.state.ext_frames.iter().any(|f| f.outcome == ExtOutcome::RetryConstraints) && attempt == 0 {
                    continue;
                }
                let mut results = Vec::with_capacity(active.len());
                for (slot_idx, (output_global, pix_fmt, _, _, default_transform)) in specs.into_iter().enumerate() {
                    let f = &self.state.ext_frames[slot_idx];
                    ensure!(f.outcome == ExtOutcome::Ready, "ext-image-copy-capture frame failed");
                    let transform = f.transform.unwrap_or(default_transform);
                    let rotation = rotation_for_transform(transform)
                        .with_context(|| format!("unsupported frame transform {transform:?}"))?;
                    results.push(CapturedFrameMeta {
                        global_name: output_global,
                        format: pix_fmt,
                        y_invert: false,
                        rotation,
                    });
                }
                return Ok(results);
            }
            bail!("ext-image-copy-capture failed after constraint retry");
        })();

        drop(sessions);
        self.state.ext_sessions.clear();
        self.state.ext_frames.clear();
        let _ = self.conn.flush();
        result
    }

    fn capture_wlr_parallel(&mut self, active: &[usize], include_cursor: bool, deadline: Instant) -> Result<Vec<CapturedFrameMeta>> {
        let shm_global = self.state.shm.clone().context("wl_shm missing")?;
        let mgr = self.state.wlr_manager.clone().context("zwlr_screencopy_manager_v1 missing")?;
        let overlay_cursor = i32::from(include_cursor);
        let qh = self.queue.handle();

        self.state.wlr_frames = (0..active.len()).map(|_| WlrFrameState::default()).collect();
        let mut frames = Vec::with_capacity(active.len());
        for (slot_idx, &out_idx) in active.iter().enumerate() {
            let wl_output = &self.state.outputs[out_idx].wl_output;
            frames.push(mgr.capture_output(overlay_cursor, wl_output, &qh, slot_idx));
        }
        self.conn.flush().context("flushing zwlr_screencopy_manager_v1 capture requests")?;

        let result = (|| -> Result<Vec<CapturedFrameMeta>> {
            while self.state.wlr_frames.iter().any(|f| !f.buffer_done && !f.failed) {
                dispatch_until_deadline(&self.conn, &mut self.queue, &mut self.state, deadline)?;
            }

            let mut specs = Vec::with_capacity(active.len());
            for (slot_idx, &out_idx) in active.iter().enumerate() {
                let f = &self.state.wlr_frames[slot_idx];
                ensure!(!f.failed, "wlr-screencopy failed before copy");
                let &(wl_fmt, w, h, stride) = PREFERRED_FORMATS
                    .iter()
                    .find_map(|pref| f.formats.iter().find(|(fmt, ..)| fmt == pref))
                    .or_else(|| f.formats.first())
                    .context("wlr-screencopy offered no supported SHM format")?;
                let pix_fmt = ShmPixelFormat::from_wl_shm(wl_fmt).context("unsupported wlr-screencopy wl_shm format")?;
                let output_global = self.state.outputs[out_idx].global_name;
                let transform = self.state.outputs[out_idx].transform;
                let rotation = rotation_for_transform(transform)
                    .with_context(|| format!("unsupported output transform {transform:?}"))?;
                let need_new = self.shms.get(&output_global).is_none_or(|b| !b.matches(w, h, stride, wl_fmt));
                if need_new {
                    let buf = ShmBuffer::new(&shm_global, &qh, w, h, stride, wl_fmt)?;
                    self.shms.insert(output_global, buf);
                }
                specs.push((output_global, pix_fmt, rotation));
            }

            for (slot_idx, (output_global, ..)) in specs.iter().enumerate() {
                frames[slot_idx].copy(&self.shms[output_global].buffer);
            }
            self.conn.flush().context("flushing zwlr_screencopy copy requests")?;

            while self.state.wlr_frames.iter().any(|f| !f.ready && !f.failed) {
                dispatch_until_deadline(&self.conn, &mut self.queue, &mut self.state, deadline)?;
            }
            for (slot_idx, f) in self.state.wlr_frames.iter().enumerate() {
                ensure!(f.ready && !f.failed, "wlr-screencopy copy failed for output {slot_idx}");
            }

            Ok(specs
                .into_iter()
                .enumerate()
                .map(|(slot_idx, (global_name, format, rotation))| CapturedFrameMeta {
                    global_name,
                    format,
                    // `zwlr_screencopy_frame_v1.flags` arrives after `copy` and before `ready`.
                    y_invert: self.state.wlr_frames[slot_idx].y_invert,
                    rotation,
                })
                .collect())
        })();

        for frame in frames {
            frame.destroy();
        }
        let _ = self.conn.flush();
        result
    }
}

struct CapturedFrameMeta {
    global_name: u32,
    format: ShmPixelFormat,
    y_invert: bool,
    rotation: Rotation,
}

fn roundtrip_until_deadline(
    conn: &Connection,
    queue: &mut EventQueue<WaylandState>,
    state: &mut WaylandState,
    deadline: Instant,
) -> Result<()> {
    let qh = queue.handle();
    state.sync_done = false;
    let _cb = conn.display().sync(&qh, ());
    conn.flush().context("flushing Wayland sync")?;
    while !state.sync_done {
        dispatch_until_deadline(conn, queue, state, deadline)?;
    }
    Ok(())
}

fn dispatch_until_deadline(
    conn: &Connection,
    queue: &mut EventQueue<WaylandState>,
    state: &mut WaylandState,
    deadline: Instant,
) -> Result<()> {
    queue.dispatch_pending(state)?;
    conn.flush()?;
    if let Some(guard) = queue.prepare_read() {
        let now = Instant::now();
        if now >= deadline {
            bail!("Wayland capture timed out");
        }
        let rem_ms = (deadline - now).as_millis().clamp(1, i32::MAX as u128) as i32;
        let mut pfd = libc::pollfd {
            fd: guard.connection_fd().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, rem_ms) };
        if rc == 0 {
            bail!("Wayland capture timed out");
        }
        if rc < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                return Ok(());
            }
            return Err(err).context("polling Wayland display fd");
        }
        if (pfd.revents & libc::POLLIN) != 0 {
            match guard.read() {
                Ok(_) => {}
                Err(wayland_client::backend::WaylandError::Io(e))
                    if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e).context("reading Wayland events"),
            }
        } else if (pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0 {
            bail!("Wayland display connection closed");
        }
    }
    queue.dispatch_pending(state)?;
    Ok(())
}

/// Shared worker thread pool for parallel SHM pixel conversion, capped at 6 memory-bound threads.
fn pixel_pool() -> Option<&'static rayon::ThreadPool> {
    static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    POOL.get_or_init(|| {
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).clamp(1, 6);
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("sharex-cap-px-{i}"))
            .build()
            .ok()
    })
    .as_ref()
}

/// Converts a single Wayland SHM mmap into an upright opaque `RgbaImage`, and optionally straight opaque BGRA bytes
/// in the same single read pass over the SHM buffer.
#[allow(clippy::too_many_arguments)]
pub(crate) fn convert_shm_frame(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    src_stride: usize,
    format: ShmPixelFormat,
    y_invert: bool,
    rotation: Rotation,
    want_bgra: bool,
) -> Result<(RgbaImage, Option<Vec<u8>>)> {
    ensure!(src_w > 0 && src_h > 0, "empty frame");
    let min_bytes = (src_h as usize - 1)
        .checked_mul(src_stride)
        .and_then(|off| off.checked_add(src_w as usize * 4))
        .context("frame dimensions overflow")?;
    ensure!(src.len() >= min_bytes && src_stride >= src_w as usize * 4, "truncated SHM buffer");

    let (dst_w, dst_h) = match rotation {
        Rotation::Clockwise90 | Rotation::Clockwise270 => (src_h, src_w),
        _ => (src_w, src_h),
    };
    let len = (dst_w as usize).checked_mul(dst_h as usize).and_then(|p| p.checked_mul(4)).context("output size overflow")?;
    let mut rgba_vec = Vec::<u8>::with_capacity(len);
    let mut bgra_vec = want_bgra.then(|| Vec::<u8>::with_capacity(len));

    {
        let rgba_uninit = &mut rgba_vec.spare_capacity_mut()[..len];
        let mut bgra_uninit = bgra_vec.as_mut().map(|v| &mut v.spare_capacity_mut()[..len]);
        let dst_stride = dst_w as usize * 4;
        let bands = (dst_h as usize).clamp(1, 48);
        let rows_per_band = (dst_h as usize).div_ceil(bands);
        let chunk_bytes = rows_per_band * dst_stride;

        let process = || match bgra_uninit.as_mut() {
            Some(bgra_slice) => {
                rgba_uninit
                    .par_chunks_mut(chunk_bytes)
                    .zip(bgra_slice.par_chunks_mut(chunk_bytes))
                    .enumerate()
                    .for_each(|(band_idx, (r_band, b_band))| {
                        let y0 = band_idx * rows_per_band;
                        let rows = r_band.len() / dst_stride;
                        convert_band(
                            src,
                            src_w,
                            src_h,
                            src_stride,
                            format,
                            y_invert,
                            rotation,
                            dst_w,
                            y0,
                            rows,
                            r_band,
                            Some(b_band),
                        );
                    });
            }
            None => {
                rgba_uninit
                    .par_chunks_mut(chunk_bytes)
                    .enumerate()
                    .for_each(|(band_idx, r_band)| {
                        let y0 = band_idx * rows_per_band;
                        let rows = r_band.len() / dst_stride;
                        convert_band(
                            src,
                            src_w,
                            src_h,
                            src_stride,
                            format,
                            y_invert,
                            rotation,
                            dst_w,
                            y0,
                            rows,
                            r_band,
                            None,
                        );
                    });
            }
        };

        if let Some(pool) = pixel_pool() {
            pool.install(process);
        } else {
            let mut b = bgra_uninit;
            convert_band(
                src,
                src_w,
                src_h,
                src_stride,
                format,
                y_invert,
                rotation,
                dst_w,
                0,
                dst_h as usize,
                rgba_uninit,
                b.take(),
            );
        }
    }

    // SAFETY: `convert_band` initializes every byte in `0..len` across all disjoint row bands.
    unsafe {
        rgba_vec.set_len(len);
        if let Some(ref mut v) = bgra_vec {
            v.set_len(len);
        }
    }
    let image = RgbaImage::from_raw(dst_w, dst_h, rgba_vec).context("invalid RGBA buffer dimensions")?;
    Ok((image, bgra_vec))
}

#[allow(clippy::too_many_arguments)]
fn convert_band(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    src_stride: usize,
    format: ShmPixelFormat,
    y_invert: bool,
    rotation: Rotation,
    dst_w: u32,
    y0: usize,
    rows: usize,
    rgba_dst: &mut [MaybeUninit<u8>],
    mut bgra_dst: Option<&mut [MaybeUninit<u8>]>,
) {
    let dst_stride = dst_w as usize * 4;
    if matches!(rotation, Rotation::None) {
        let row_bytes = src_w as usize * 4;
        for row in 0..rows {
            let dy = y0 + row;
            let sy = if y_invert { src_h as usize - 1 - dy } else { dy };
            let s_row = &src[sy * src_stride..sy * src_stride + row_bytes];
            let r_row = &mut rgba_dst[row * dst_stride..(row + 1) * dst_stride];
            match bgra_dst.as_deref_mut() {
                Some(b_slice) => {
                    let b_row = &mut b_slice[row * dst_stride..(row + 1) * dst_stride];
                    convert_row_rgba_and_bgra(s_row, r_row, b_row, format);
                }
                None => convert_row_rgba(s_row, r_row, format),
            }
        }
        return;
    }

    let (sw, sh) = (src_w as usize, src_h as usize);
    for row in 0..rows {
        let dy = y0 + row;
        let r_row = &mut rgba_dst[row * dst_stride..(row + 1) * dst_stride];
        let mut b_row = bgra_dst.as_deref_mut().map(|b| &mut b[row * dst_stride..(row + 1) * dst_stride]);
        for dx in 0..dst_w as usize {
            let (sx, mut sy) = match rotation {
                Rotation::None => (dx, dy),
                Rotation::Clockwise90 => (dy, sh - 1 - dx),
                Rotation::Clockwise180 => (sw - 1 - dx, sh - 1 - dy),
                Rotation::Clockwise270 => (sw - 1 - dy, dx),
                Rotation::FlipHorizontal => (sw - 1 - dx, dy),
                Rotation::FlipVertical => (dx, sh - 1 - dy),
            };
            if y_invert {
                sy = sh - 1 - sy;
            }
            let off = sy * src_stride + sx * 4;
            let px = [src[off], src[off + 1], src[off + 2], src[off + 3]];
            let (r, g, b) = decode_rgb(px, format);
            let di = dx * 4;
            r_row[di].write(r);
            r_row[di + 1].write(g);
            r_row[di + 2].write(b);
            r_row[di + 3].write(255);
            if let Some(b_out) = b_row.as_deref_mut() {
                b_out[di].write(b);
                b_out[di + 1].write(g);
                b_out[di + 2].write(r);
                b_out[di + 3].write(255);
            }
        }
    }
}

#[inline(always)]
fn decode_rgb(px: [u8; 4], format: ShmPixelFormat) -> (u8, u8, u8) {
    match format {
        ShmPixelFormat::Bgra8 | ShmPixelFormat::Bgrx8 => (px[2], px[1], px[0]),
        ShmPixelFormat::Rgba8 | ShmPixelFormat::Rgbx8 => (px[0], px[1], px[2]),
        ShmPixelFormat::Argb8 => (px[1], px[2], px[3]),
        ShmPixelFormat::Abgr8 => (px[3], px[2], px[1]),
    }
}

#[inline]
fn convert_row_rgba(src: &[u8], dst: &mut [MaybeUninit<u8>], format: ShmPixelFormat) {
    let dst_px = unsafe { std::slice::from_raw_parts_mut(dst.as_mut_ptr() as *mut [MaybeUninit<u8>; 4], dst.len() / 4) };
    match format {
        ShmPixelFormat::Bgra8 | ShmPixelFormat::Bgrx8 => {
            for (s, d) in src.as_chunks::<4>().0.iter().zip(dst_px) {
                d[0].write(s[2]);
                d[1].write(s[1]);
                d[2].write(s[0]);
                d[3].write(255);
            }
        }
        ShmPixelFormat::Rgba8 | ShmPixelFormat::Rgbx8 => {
            for (s, d) in src.as_chunks::<4>().0.iter().zip(dst_px) {
                d[0].write(s[0]);
                d[1].write(s[1]);
                d[2].write(s[2]);
                d[3].write(255);
            }
        }
        ShmPixelFormat::Argb8 => {
            for (s, d) in src.as_chunks::<4>().0.iter().zip(dst_px) {
                d[0].write(s[1]);
                d[1].write(s[2]);
                d[2].write(s[3]);
                d[3].write(255);
            }
        }
        ShmPixelFormat::Abgr8 => {
            for (s, d) in src.as_chunks::<4>().0.iter().zip(dst_px) {
                d[0].write(s[3]);
                d[1].write(s[2]);
                d[2].write(s[1]);
                d[3].write(255);
            }
        }
    }
}

#[inline]
fn convert_row_rgba_and_bgra(src: &[u8], rgba: &mut [MaybeUninit<u8>], bgra: &mut [MaybeUninit<u8>], format: ShmPixelFormat) {
    let rgba_px = unsafe { std::slice::from_raw_parts_mut(rgba.as_mut_ptr() as *mut [MaybeUninit<u8>; 4], rgba.len() / 4) };
    let bgra_px = unsafe { std::slice::from_raw_parts_mut(bgra.as_mut_ptr() as *mut [MaybeUninit<u8>; 4], bgra.len() / 4) };
    match format {
        ShmPixelFormat::Bgra8 | ShmPixelFormat::Bgrx8 => {
            for ((s, r), b) in src.as_chunks::<4>().0.iter().zip(rgba_px).zip(bgra_px) {
                r[0].write(s[2]);
                r[1].write(s[1]);
                r[2].write(s[0]);
                r[3].write(255);
                b[0].write(s[0]);
                b[1].write(s[1]);
                b[2].write(s[2]);
                b[3].write(255);
            }
        }
        ShmPixelFormat::Rgba8 | ShmPixelFormat::Rgbx8 => {
            for ((s, r), b) in src.as_chunks::<4>().0.iter().zip(rgba_px).zip(bgra_px) {
                r[0].write(s[0]);
                r[1].write(s[1]);
                r[2].write(s[2]);
                r[3].write(255);
                b[0].write(s[2]);
                b[1].write(s[1]);
                b[2].write(s[0]);
                b[3].write(255);
            }
        }
        ShmPixelFormat::Argb8 => {
            for ((s, r), b) in src.as_chunks::<4>().0.iter().zip(rgba_px).zip(bgra_px) {
                r[0].write(s[1]);
                r[1].write(s[2]);
                r[2].write(s[3]);
                r[3].write(255);
                b[0].write(s[3]);
                b[1].write(s[2]);
                b[2].write(s[1]);
                b[3].write(255);
            }
        }
        ShmPixelFormat::Abgr8 => {
            for ((s, r), b) in src.as_chunks::<4>().0.iter().zip(rgba_px).zip(bgra_px) {
                r[0].write(s[3]);
                r[1].write(s[2]);
                r[2].write(s[1]);
                r[3].write(255);
                b[0].write(s[1]);
                b[1].write(s[2]);
                b[2].write(s[3]);
                b[3].write(255);
            }
        }
    }
}

struct ClearFlag(&'static AtomicBool);

impl Drop for ClearFlag {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

struct CaptureJob {
    include_cursor: bool,
    want_bgra: bool,
    deadline: Instant,
    reply: mpsc::SyncSender<Result<CapturedDesktop>>,
    _guard: ClearFlag,
}

static WORKER_TX: Mutex<Option<mpsc::Sender<CaptureJob>>> = Mutex::new(None);

fn spawn_worker() -> Result<mpsc::Sender<CaptureJob>> {
    let (tx, rx) = mpsc::channel::<CaptureJob>();
    std::thread::Builder::new()
        .name("wayland-direct-capture".into())
        .spawn(move || {
            let mut capturer: Option<WaylandDirectCapturer> = None;
            while let Ok(job) = rx.recv() {
                let CaptureJob { include_cursor, want_bgra, deadline, reply, _guard } = job;
                let res = run_worker_job(&mut capturer, include_cursor, want_bgra, deadline);
                if res.is_err() {
                    capturer = None;
                }
                drop(_guard);
                let _ = reply.send(res);
            }
        })
        .context("spawning Wayland capture worker")?;
    Ok(tx)
}

fn run_worker_job(
    capturer: &mut Option<WaylandDirectCapturer>,
    include_cursor: bool,
    want_bgra: bool,
    deadline: Instant,
) -> Result<CapturedDesktop> {
    if let Some(cap) = capturer.as_mut() {
        match cap.capture_all(include_cursor, want_bgra, deadline) {
            Ok(out) => return Ok(out),
            Err(e) => {
                log::debug!("reopening Wayland direct capturer after error: {e:#}");
                *capturer = None;
            }
        }
    }
    let mut cap = WaylandDirectCapturer::connect_with_deadline(deadline)?;
    let out = cap.capture_all(include_cursor, want_bgra, deadline)?;
    *capturer = Some(cap);
    Ok(out)
}

/// Grace window above the worker's internal `deadline` so a normal timeout inside `dispatch_until_deadline` returns
/// cleanly and drops `_guard` before `capture_desktop` gives up and clears `WORKER_TX`.
const WORKER_WAIT_GRACE: Duration = Duration::from_millis(100);

/// Runs a persistent-connection Wayland capture on the worker thread, bounded by `deadline_dur` and guarded by
/// `running` so a stalled grab never piles up concurrent worker threads.
pub(crate) fn capture_desktop(
    running: &'static AtomicBool,
    include_cursor: bool,
    want_bgra: bool,
    deadline_dur: Duration,
) -> Result<CapturedDesktop> {
    if running.swap(true, Ordering::AcqRel) {
        bail!("an earlier direct Wayland capture has not finished");
    }
    let clear = ClearFlag(running);
    let mut guard = WORKER_TX.lock().unwrap_or_else(|e| e.into_inner());
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    let job = CaptureJob {
        include_cursor,
        want_bgra,
        deadline: Instant::now() + deadline_dur,
        reply: reply_tx,
        _guard: clear,
    };
    let rx = if let Some(tx) = guard.as_ref() {
        match tx.send(job) {
            Ok(()) => reply_rx,
            Err(mpsc::SendError(mut failed_job)) => {
                let tx = spawn_worker()?;
                let (reply_tx2, reply_rx2) = mpsc::sync_channel(1);
                failed_job.reply = reply_tx2;
                failed_job.deadline = Instant::now() + deadline_dur;
                tx.send(failed_job).map_err(|_| anyhow::anyhow!("Wayland capture worker exited"))?;
                *guard = Some(tx);
                reply_rx2
            }
        }
    } else {
        let tx = spawn_worker()?;
        tx.send(job).map_err(|_| anyhow::anyhow!("Wayland capture worker exited"))?;
        *guard = Some(tx);
        reply_rx
    };
    drop(guard);
    match rx.recv_timeout(deadline_dur + WORKER_WAIT_GRACE) {
        Ok(res) => res,
        Err(_) => {
            if let Ok(mut g) = WORKER_TX.lock() {
                *g = None;
            }
            bail!("Wayland direct capture timed out after {deadline_dur:?}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_all_shm_formats_and_forces_opaque_alpha() {
        // 2x1 pixels: red (200, 10, 20) and blue (30, 40, 250) with non-255 alpha/padding bytes.
        let cases = [
            (ShmPixelFormat::Bgrx8, vec![20, 10, 200, 0, 250, 40, 30, 77]),
            (ShmPixelFormat::Bgra8, vec![20, 10, 200, 128, 250, 40, 30, 0]),
            (ShmPixelFormat::Rgbx8, vec![200, 10, 20, 0, 30, 40, 250, 99]),
            (ShmPixelFormat::Rgba8, vec![200, 10, 20, 12, 30, 40, 250, 200]),
            (ShmPixelFormat::Argb8, vec![0, 200, 10, 20, 55, 30, 40, 250]),
            (ShmPixelFormat::Abgr8, vec![0, 20, 10, 200, 55, 250, 40, 30]),
        ];
        for (fmt, raw) in cases {
            let (rgba, bgra) = convert_shm_frame(&raw, 2, 1, 8, fmt, false, Rotation::None, true).unwrap();
            assert_eq!(rgba.get_pixel(0, 0).0, [200, 10, 20, 255], "{fmt:?}");
            assert_eq!(rgba.get_pixel(1, 0).0, [30, 40, 250, 255], "{fmt:?}");
            let bgra = bgra.unwrap();
            assert_eq!(&bgra[..8], &[20, 10, 200, 255, 250, 40, 30, 255], "{fmt:?}");
        }
    }

    #[test]
    fn handles_y_invert_padded_stride_and_rotations() {
        // 3x2 BGRA with padded stride 16 (4 bytes padding per row):
        // row 0: [0,0,1,0], [1,0,2,0], [2,0,3,0] | pad
        // row 1: [3,0,4,0], [4,0,5,0], [5,0,6,0] | pad
        let mut raw = vec![0u8; 32];
        for y in 0..2u8 {
            for x in 0..3u8 {
                let idx = y as usize * 16 + x as usize * 4;
                let v = y * 3 + x;
                raw[idx] = v;
                raw[idx + 1] = v + 10;
                raw[idx + 2] = v + 20;
                raw[idx + 3] = 0;
            }
        }
        let ids = |img: &RgbaImage| -> Vec<u8> { img.pixels().map(|p| p.0[2]).collect() };

        let (normal, _) = convert_shm_frame(&raw, 3, 2, 16, ShmPixelFormat::Bgrx8, false, Rotation::None, false).unwrap();
        assert_eq!(normal.dimensions(), (3, 2));
        assert_eq!(ids(&normal), vec![0, 1, 2, 3, 4, 5]);

        let (inv, _) = convert_shm_frame(&raw, 3, 2, 16, ShmPixelFormat::Bgrx8, true, Rotation::None, false).unwrap();
        assert_eq!(ids(&inv), vec![3, 4, 5, 0, 1, 2]);

        let (r90, bgra90) = convert_shm_frame(&raw, 3, 2, 16, ShmPixelFormat::Bgrx8, false, Rotation::Clockwise90, true).unwrap();
        assert_eq!(r90.dimensions(), (2, 3));
        assert_eq!(ids(&r90), vec![3, 0, 4, 1, 5, 2]);
        assert_eq!(bgra90.unwrap()[0..4], [3, 13, 23, 255]);

        let (r180, _) = convert_shm_frame(&raw, 3, 2, 16, ShmPixelFormat::Bgrx8, false, Rotation::Clockwise180, false).unwrap();
        assert_eq!(ids(&r180), vec![5, 4, 3, 2, 1, 0]);

        let (r270, _) = convert_shm_frame(&raw, 3, 2, 16, ShmPixelFormat::Bgrx8, false, Rotation::Clockwise270, false).unwrap();
        assert_eq!(r270.dimensions(), (2, 3));
        assert_eq!(ids(&r270), vec![2, 5, 1, 4, 0, 3]);

        let (fh, _) = convert_shm_frame(&raw, 3, 2, 16, ShmPixelFormat::Bgrx8, false, Rotation::FlipHorizontal, false).unwrap();
        assert_eq!(ids(&fh), vec![2, 1, 0, 5, 4, 3]);

        let (fv, _) = convert_shm_frame(&raw, 3, 2, 16, ShmPixelFormat::Bgrx8, false, Rotation::FlipVertical, false).unwrap();
        assert_eq!(ids(&fv), vec![3, 4, 5, 0, 1, 2]);

        // Combined y_invert + 90 degree rotation matches rotating the y_inverted image.
        let (inv90, _) = convert_shm_frame(&raw, 3, 2, 16, ShmPixelFormat::Bgrx8, true, Rotation::Clockwise90, false).unwrap();
        let expected_inv90 = image::imageops::rotate90(&inv);
        assert_eq!(inv90.as_raw(), expected_inv90.as_raw());
    }

    #[test]
    fn transform_mapping_rejects_flipped_quarter_turns() {
        assert_eq!(rotation_for_transform(wl_output::Transform::Normal), Some(Rotation::None));
        assert_eq!(rotation_for_transform(wl_output::Transform::_90), Some(Rotation::Clockwise90));
        assert_eq!(rotation_for_transform(wl_output::Transform::_180), Some(Rotation::Clockwise180));
        assert_eq!(rotation_for_transform(wl_output::Transform::_270), Some(Rotation::Clockwise270));
        assert_eq!(rotation_for_transform(wl_output::Transform::Flipped), Some(Rotation::FlipHorizontal));
        assert_eq!(rotation_for_transform(wl_output::Transform::Flipped180), Some(Rotation::FlipVertical));
        assert_eq!(rotation_for_transform(wl_output::Transform::Flipped90), None);
        assert_eq!(rotation_for_transform(wl_output::Transform::Flipped270), None);
    }

    #[test]
    fn picks_bgrx_before_rgbx() {
        assert_eq!(
            pick_preferred_format(&[wl_shm::Format::Abgr8888, wl_shm::Format::Xrgb8888, wl_shm::Format::Argb8888]),
            Some(wl_shm::Format::Xrgb8888)
        );
        assert_eq!(pick_preferred_format(&[wl_shm::Format::Nv12]), None);
    }

    #[test]
    fn wlr_buffer_event_rejects_overflowing_width_stride() {
        let (client_sock, server_sock) = std::os::unix::net::UnixStream::pair().unwrap();
        // `width = (u32::MAX / 4) + 1` wraps `width * 4` to 0 in unchecked u32 arithmetic, which would wrongly pass `stride >= 0`.
        let server = run_mock_wayland_server(
            server_sock,
            MockBackend::Wlr {
                y_invert_after_copy: false,
                mutate_mode_on_capture: false,
                override_buffer_event: Some(((u32::MAX / 4) + 1, 1, 4)),
            },
            2,
            2,
            vec![0; 16],
        );
        let conn = Connection::from_socket(client_sock).unwrap();
        let mut cap = WaylandDirectCapturer::from_connection(conn).unwrap();
        let err = cap
            .capture_all(false, false, Instant::now() + Duration::from_secs(2))
            .err()
            .expect("overflowing width*4 must be rejected by Buffer event handler");
        assert!(err.to_string().contains("no supported SHM format"), "unexpected err: {err:#}");
        drop(cap);
        server.join().unwrap();
    }

    #[derive(Clone, Copy)]
    enum MockBackend {
        Wlr {
            y_invert_after_copy: bool,
            mutate_mode_on_capture: bool,
            override_buffer_event: Option<(u32, u32, u32)>,
        },
        Ext,
    }

    #[derive(Default)]
    struct MockServerStats {
        ext_sessions_created: usize,
        ext_sessions_destroyed: usize,
        shm_pools_created: usize,
    }

    fn wire(object: u32, opcode: u16, body: &[u8]) -> Vec<u8> {
        let mut msg = Vec::with_capacity(8 + body.len());
        msg.extend_from_slice(&object.to_ne_bytes());
        msg.extend_from_slice(&(((8 + body.len()) as u32) << 16 | u32::from(opcode)).to_ne_bytes());
        msg.extend_from_slice(body);
        msg
    }

    fn words(vals: &[u32]) -> Vec<u8> {
        vals.iter().flat_map(|v| v.to_ne_bytes()).collect()
    }

    fn wire_string(s: &str) -> Vec<u8> {
        let mut out = words(&[s.len() as u32 + 1]);
        out.extend_from_slice(s.as_bytes());
        out.resize(4 + (s.len() + 1).div_ceil(4) * 4, 0);
        out
    }

    fn read_wire_string(body: &[u8]) -> Option<(&str, usize)> {
        let len = u32::from_ne_bytes(body.get(..4)?.try_into().ok()?) as usize;
        let s = std::str::from_utf8(body.get(4..4 + len.checked_sub(1)?)?).ok()?;
        let next = 4 + len.div_ceil(4) * 4;
        Some((s, next))
    }

    fn recv_with_fds(fd: std::os::fd::BorrowedFd<'_>, buf: &mut [u8], fds: &mut Vec<OwnedFd>) -> std::io::Result<usize> {
        let mut iov = libc::iovec { iov_base: buf.as_mut_ptr().cast(), iov_len: buf.len() };
        #[repr(C)]
        struct CmsgBuffer {
            _align: [libc::cmsghdr; 0],
            bytes: [u8; 64],
        }
        let mut cmsg_buf = CmsgBuffer { _align: [], bytes: [0u8; 64] };
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = cmsg_buf.bytes.as_mut_ptr().cast();
        msg.msg_controllen = cmsg_buf.bytes.len() as _;
        let n = unsafe { libc::recvmsg(fd.as_raw_fd(), &mut msg, 0) };
        if n < 0 {
            return Err(std::io::Error::last_os_error());
        }
        unsafe {
            let mut cmsg = libc::CMSG_FIRSTHDR(&msg);
            while !cmsg.is_null() {
                if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                    let data_len = (*cmsg).cmsg_len as usize - libc::CMSG_LEN(0) as usize;
                    let count = data_len / std::mem::size_of::<std::os::fd::RawFd>();
                    let ptr = libc::CMSG_DATA(cmsg) as *const std::os::fd::RawFd;
                    for i in 0..count {
                        let raw = ptr.add(i).read_unaligned();
                        fds.push(OwnedFd::from_raw_fd(raw));
                    }
                }
                cmsg = libc::CMSG_NXTHDR(&msg, cmsg);
            }
        }
        Ok(n as usize)
    }

    fn run_mock_wayland_server(
        server_stream: std::os::unix::net::UnixStream,
        backend: MockBackend,
        width: u32,
        height: u32,
        pixels_bgra: Vec<u8>,
    ) -> std::thread::JoinHandle<MockServerStats> {
        use std::collections::VecDeque;
        use std::io::Write;
        use std::os::fd::AsFd;
        use std::os::unix::fs::FileExt;

        std::thread::spawn(move || {
            let mut stream = server_stream;
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut stats = MockServerStats::default();
            let mut rx_buf = Vec::new();
            let mut fds: VecDeque<OwnedFd> = VecDeque::new();

            #[derive(Clone, Copy)]
            enum Obj {
                Display,
                Registry,
                Shm,
                ShmPool,
                Buffer,
                Output,
                WlrMgr,
                WlrFrame,
                ExtMgr,
                ExtSrcMgr,
                ExtSrc,
                ExtSession,
                ExtFrame { buf_id: Option<u32> },
            }

            let mut objs: HashMap<u32, Obj> = HashMap::from([(1, Obj::Display)]);
            let mut pools: HashMap<u32, File> = HashMap::new();
            let mut buffers: HashMap<u32, u32> = HashMap::new();
            let mut output_ids: Vec<u32> = Vec::new();
            let mut tmp = [0u8; 4096];

            loop {
                while rx_buf.len() < 8 {
                    let mut got_fds = Vec::new();
                    match recv_with_fds(stream.as_fd(), &mut tmp, &mut got_fds) {
                        Ok(0) => return stats,
                        Ok(n) => {
                            rx_buf.extend_from_slice(&tmp[..n]);
                            fds.extend(got_fds);
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => return stats,
                    }
                }
                let obj_id = u32::from_ne_bytes(rx_buf[0..4].try_into().unwrap());
                let word = u32::from_ne_bytes(rx_buf[4..8].try_into().unwrap());
                let size = (word >> 16) as usize;
                let opcode = (word & 0xffff) as u16;
                while rx_buf.len() < size {
                    let mut got_fds = Vec::new();
                    match recv_with_fds(stream.as_fd(), &mut tmp, &mut got_fds) {
                        Ok(0) => return stats,
                        Ok(n) => {
                            rx_buf.extend_from_slice(&tmp[..n]);
                            fds.extend(got_fds);
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => return stats,
                    }
                }
                let body = rx_buf[8..size].to_vec();
                rx_buf.drain(..size);

                let Some(kind) = objs.get(&obj_id).copied() else { continue };
                match (kind, opcode) {
                    (Obj::Display, 0) => {
                        // sync(callback)
                        let cb = u32::from_ne_bytes(body[0..4].try_into().unwrap());
                        let _ = stream.write_all(&wire(cb, 0, &words(&[1])));
                        let _ = stream.write_all(&wire(1, 1, &words(&[cb])));
                    }
                    (Obj::Display, 1) => {
                        // get_registry(registry)
                        let reg = u32::from_ne_bytes(body[0..4].try_into().unwrap());
                        objs.insert(reg, Obj::Registry);
                        let mut globals: Vec<(u32, &str, u32)> = vec![(1, "wl_shm", 1), (2, "wl_output", 4)];
                        match backend {
                            MockBackend::Wlr { .. } => globals.push((3, "zwlr_screencopy_manager_v1", 3)),
                            MockBackend::Ext => {
                                globals.push((4, "ext_image_copy_capture_manager_v1", 1));
                                globals.push((5, "ext_output_image_capture_source_manager_v1", 1));
                            }
                        }
                        for (name, iface, ver) in globals {
                            let mut payload = words(&[name]);
                            payload.extend(wire_string(iface));
                            payload.extend(words(&[ver]));
                            let _ = stream.write_all(&wire(reg, 0, &payload));
                        }
                    }
                    (Obj::Registry, 0) => {
                        // bind(name, iface, version, id)
                        let (iface, next) = read_wire_string(&body[4..]).unwrap();
                        let new_id = u32::from_ne_bytes(body[4 + next + 4..4 + next + 8].try_into().unwrap());
                        match iface {
                            "wl_shm" => {
                                objs.insert(new_id, Obj::Shm);
                            }
                            "wl_output" => {
                                objs.insert(new_id, Obj::Output);
                                output_ids.push(new_id);
                                let mut geom = words(&[0, 0, 500, 300, 0]);
                                geom.extend(wire_string("Mock"));
                                geom.extend(wire_string("MockOut"));
                                geom.extend(words(&[0]));
                                let _ = stream.write_all(&wire(new_id, 0, &geom));
                                let _ = stream.write_all(&wire(new_id, 1, &words(&[1, width, height, 60000])));
                                let _ = stream.write_all(&wire(new_id, 3, &words(&[1])));
                                let _ = stream.write_all(&wire(new_id, 4, &wire_string("MOCK-1")));
                                let _ = stream.write_all(&wire(new_id, 2, &[]));
                            }
                            "zwlr_screencopy_manager_v1" => {
                                objs.insert(new_id, Obj::WlrMgr);
                            }
                            "ext_image_copy_capture_manager_v1" => {
                                objs.insert(new_id, Obj::ExtMgr);
                            }
                            "ext_output_image_capture_source_manager_v1" => {
                                objs.insert(new_id, Obj::ExtSrcMgr);
                            }
                            _ => {}
                        }
                    }
                    (Obj::Shm, 0) => {
                        // create_pool(id, fd, size)
                        let pool_id = u32::from_ne_bytes(body[0..4].try_into().unwrap());
                        objs.insert(pool_id, Obj::ShmPool);
                        let fd = fds.pop_front().expect("memfd for create_pool");
                        pools.insert(pool_id, File::from(fd));
                        stats.shm_pools_created += 1;
                    }
                    (Obj::ShmPool, 0) => {
                        // create_buffer(id, offset, width, height, stride, format)
                        let buf_id = u32::from_ne_bytes(body[0..4].try_into().unwrap());
                        objs.insert(buf_id, Obj::Buffer);
                        buffers.insert(buf_id, obj_id);
                    }
                    (Obj::ShmPool, 1) => {
                        pools.remove(&obj_id);
                        objs.remove(&obj_id);
                        let _ = stream.write_all(&wire(1, 1, &words(&[obj_id])));
                    }
                    (Obj::Buffer, 0) => {
                        buffers.remove(&obj_id);
                        objs.remove(&obj_id);
                        let _ = stream.write_all(&wire(1, 1, &words(&[obj_id])));
                    }
                    (Obj::WlrMgr, 0) => {
                        // capture_output(frame, overlay_cursor, output)
                        let frame_id = u32::from_ne_bytes(body[0..4].try_into().unwrap());
                        objs.insert(frame_id, Obj::WlrFrame);
                        let (bw, bh, bs) = match backend {
                            MockBackend::Wlr { override_buffer_event: Some(ov), .. } => ov,
                            _ => (width, height, width * 4),
                        };
                        // wl_shm::Format::Argb8888 = 0
                        let _ = stream.write_all(&wire(frame_id, 0, &words(&[0, bw, bh, bs])));
                        let _ = stream.write_all(&wire(frame_id, 6, &[]));
                    }
                    (Obj::WlrFrame, 0) => {
                        // copy(buffer)
                        let buf_id = u32::from_ne_bytes(body[0..4].try_into().unwrap());
                        if let Some(pool_id) = buffers.get(&buf_id)
                            && let Some(file) = pools.get(pool_id)
                        {
                            file.write_all_at(&pixels_bgra, 0).unwrap();
                        }
                        if let MockBackend::Wlr { y_invert_after_copy, mutate_mode_on_capture, .. } = backend {
                            if mutate_mode_on_capture
                                && let Some(&out_id) = output_ids.first()
                            {
                                let _ = stream.write_all(&wire(out_id, 1, &words(&[1, width + 10, height, 60000])));
                                let _ = stream.write_all(&wire(out_id, 2, &[]));
                            }
                            if y_invert_after_copy {
                                // zwlr_screencopy_frame_v1.flags(YInvert = 1) sent AFTER copy and BEFORE ready
                                let _ = stream.write_all(&wire(obj_id, 1, &words(&[1])));
                            }
                        }
                        let _ = stream.write_all(&wire(obj_id, 2, &words(&[0, 0, 0])));
                    }
                    (Obj::WlrFrame, 1) => {
                        objs.remove(&obj_id);
                        let _ = stream.write_all(&wire(1, 1, &words(&[obj_id])));
                    }
                    (Obj::ExtSrcMgr, 0) => {
                        let src_id = u32::from_ne_bytes(body[0..4].try_into().unwrap());
                        objs.insert(src_id, Obj::ExtSrc);
                    }
                    (Obj::ExtSrc, 0) => {
                        objs.remove(&obj_id);
                        let _ = stream.write_all(&wire(1, 1, &words(&[obj_id])));
                    }
                    (Obj::ExtMgr, 0) => {
                        let sess_id = u32::from_ne_bytes(body[0..4].try_into().unwrap());
                        objs.insert(sess_id, Obj::ExtSession);
                        stats.ext_sessions_created += 1;
                        let _ = stream.write_all(&wire(sess_id, 0, &words(&[width, height])));
                        // Xrgb8888 = 1
                        let _ = stream.write_all(&wire(sess_id, 1, &words(&[1])));
                        let _ = stream.write_all(&wire(sess_id, 4, &[]));
                    }
                    (Obj::ExtSession, 0) => {
                        let frame_id = u32::from_ne_bytes(body[0..4].try_into().unwrap());
                        objs.insert(frame_id, Obj::ExtFrame { buf_id: None });
                    }
                    (Obj::ExtSession, 1) => {
                        stats.ext_sessions_destroyed += 1;
                        objs.remove(&obj_id);
                        let _ = stream.write_all(&wire(1, 1, &words(&[obj_id])));
                    }
                    (Obj::ExtFrame { .. }, 1) => {
                        // attach_buffer
                        let buf_id = u32::from_ne_bytes(body[0..4].try_into().unwrap());
                        objs.insert(obj_id, Obj::ExtFrame { buf_id: Some(buf_id) });
                    }
                    (Obj::ExtFrame { buf_id: Some(buf_id) }, 3) => {
                        // capture
                        if let Some(pool_id) = buffers.get(&buf_id)
                            && let Some(file) = pools.get(pool_id)
                        {
                            file.write_all_at(&pixels_bgra, 0).unwrap();
                        }
                        let _ = stream.write_all(&wire(obj_id, 0, &words(&[0])));
                        let _ = stream.write_all(&wire(obj_id, 3, &[]));
                    }
                    (Obj::ExtFrame { .. }, 0) => {
                        objs.remove(&obj_id);
                        let _ = stream.write_all(&wire(1, 1, &words(&[obj_id])));
                    }
                    _ => {}
                }
            }
        })
    }

    #[test]
    fn wlr_reads_y_invert_after_copy_and_before_ready() {
        let (client_sock, server_sock) = std::os::unix::net::UnixStream::pair().unwrap();
        // 2x2 BGRA8: row 0 = blue (0,0,255), green (0,255,0); row 1 = red (255,0,0), white (255,255,255).
        let bgra = vec![
            255, 0, 0, 255, 0, 255, 0, 255, // row 0
            0, 0, 255, 255, 255, 255, 255, 255, // row 1
        ];
        let server = run_mock_wayland_server(
            server_sock,
            MockBackend::Wlr { y_invert_after_copy: true, mutate_mode_on_capture: false, override_buffer_event: None },
            2,
            2,
            bgra,
        );
        let conn = Connection::from_socket(client_sock).unwrap();
        let mut cap = WaylandDirectCapturer::from_connection(conn).unwrap();
        let desktop = cap.capture_all(false, false, Instant::now() + Duration::from_secs(2)).unwrap();
        drop(cap);
        server.join().unwrap();

        let img = &desktop.images[0];
        // Because `flags(YInvert)` arrived after `copy` and before `ready`, row 1 must be at top!
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(1, 0).0, [255, 255, 255, 255]);
        assert_eq!(img.get_pixel(0, 1).0, [0, 0, 255, 255]);
        assert_eq!(img.get_pixel(1, 1).0, [0, 255, 0, 255]);
    }

    #[test]
    fn ext_creates_and_destroys_fresh_session_per_grab_while_reusing_shm() {
        let (client_sock, server_sock) = std::os::unix::net::UnixStream::pair().unwrap();
        let bgra = vec![10, 20, 30, 0, 40, 50, 60, 0];
        let server = run_mock_wayland_server(server_sock, MockBackend::Ext, 2, 1, bgra);

        let conn = Connection::from_socket(client_sock).unwrap();
        let mut cap = WaylandDirectCapturer::from_connection(conn).unwrap();
        let first = cap.capture_all(false, true, Instant::now() + Duration::from_secs(2)).unwrap();
        let second = cap.capture_all(false, true, Instant::now() + Duration::from_secs(2)).unwrap();
        drop(cap);

        let stats = server.join().unwrap();
        assert_eq!(first.images[0].get_pixel(0, 0).0, [30, 20, 10, 255]);
        assert_eq!(second.images[0].get_pixel(1, 0).0, [60, 50, 40, 255]);
        assert_eq!(stats.ext_sessions_created, 2, "must create a fresh ext session per grab");
        assert_eq!(stats.ext_sessions_destroyed, 2, "must destroy each ext session after grab");
        assert_eq!(stats.shm_pools_created, 1, "must reuse SHM buffer pool across grabs");
    }

    #[test]
    fn capture_all_rechecks_topology_dirty_after_frame_dispatch() {
        let (client_sock, server_sock) = std::os::unix::net::UnixStream::pair().unwrap();
        let bgra = vec![0; 2 * 2 * 4];
        let server = run_mock_wayland_server(
            server_sock,
            MockBackend::Wlr { y_invert_after_copy: false, mutate_mode_on_capture: true, override_buffer_event: None },
            2,
            2,
            bgra,
        );
        let conn = Connection::from_socket(client_sock).unwrap();
        let mut cap = WaylandDirectCapturer::from_connection(conn).unwrap();
        let err = cap
            .capture_all(false, false, Instant::now() + Duration::from_secs(2))
            .err()
            .expect("mid-grab output mode change must fail so worker reconnects");
        assert!(err.to_string().contains("topology changed"), "unexpected err: {err:#}");
        drop(cap);
        server.join().unwrap();
    }
}
