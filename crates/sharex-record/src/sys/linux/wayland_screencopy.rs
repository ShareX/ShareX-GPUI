//! Direct Wayland screen recording frame pumps (`ext-image-copy-capture-v1` and `zwlr-screencopy-manager-v1`).
//!
//! Captures desktop regions directly from Wayland outputs without opening a second
//! portal monitor-picker dialog after ShareX region selection, honoring `include_cursor`,
//! fractional HiDPI output geometry, multi-output regions, and live `resume(Some(new_region))`.

use crate::PixelRect;
use crate::sys::linux::pixel::{
    FrameFormat, Rotation, blit_desktop_source_to_bgra, blit_scaled_to_bgra, blit_turned_to_bgra, convert_and_crop_to_bgra,
    fill_opaque_black,
};
use crate::sys::linux::portal_tokens::{
    MonitorIdentity, TargetMonitor, monitor_key, select_target_monitor, tell_apart,
};
use anyhow::{Context, Result, bail};
use memmap2::MmapMut;
use std::ffi::CString;
use std::fs::File;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use wayland_client::protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool};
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

/// Probes the running Wayland compositor's advertised global interface names.
pub fn probe_wayland_globals() -> Option<Vec<String>> {
    let conn = Connection::connect_to_env().ok()?;
    let mut queue: EventQueue<ProbeState> = conn.new_event_queue();
    let qh = queue.handle();
    let mut state = ProbeState {
        globals: Vec::new(),
    };
    let _registry = conn.display().get_registry(&qh, ());
    queue.roundtrip(&mut state).ok()?;
    Some(state.globals)
}

struct ProbeState {
    globals: Vec<String>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for ProbeState {
    fn event(
        state: &mut Self,
        _: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global { interface, .. } = event {
            state.globals.push(interface);
        }
    }
}

/// Which direct Wayland capture protocol to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectWaylandProtocol {
    ExtImageCopyCapture,
    WlrScreencopy,
}

#[derive(Clone)]
struct OutputInfo {
    name: u32,
    wl_output: wl_output::WlOutput,
    xdg_output: Option<zxdg_output_v1::ZxdgOutputV1>,
    logical_x: i32,
    logical_y: i32,
    logical_w: i32,
    logical_h: i32,
    has_logical: bool,
    mode_w: u32,
    mode_h: u32,
    scale: i32,
    /// How the compositor turns the desktop onto the output.
    transform: wl_output::Transform,
    /// The largest scale of all outputs, whose pixel grid the desktop is on (`sharex-capture` lays the monitors out the
    /// same way); 0.0 until [`set_grid_scale`] ran.
    grid_scale: f64,
    connector: Option<String>,
    make: Option<String>,
    model: Option<String>,
    description: Option<String>,
}

impl OutputInfo {
    /// The mode's size as the desktop sees the output, upright.
    fn upright_mode(&self) -> (u32, u32) {
        if self.is_turned() { (self.mode_h, self.mode_w) } else { (self.mode_w, self.mode_h) }
    }

    /// Whether the output is turned a quarter, so its mode's width and height are the upright ones swapped.
    fn is_turned(&self) -> bool {
        use wl_output::Transform;
        matches!(self.transform, Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270)
    }

    /// The output's own pixels per logical unit, 0.0 when unknown.
    fn own_scale(&self) -> f64 {
        if self.has_logical { pixels_per_unit(self.logical_h, self.upright_mode().1) } else { 0.0 }
    }

    /// Whether the output has fewer pixels than its place on the desktop, so its frames are resized into it.
    fn resampled(&self) -> bool {
        below_grid(self.own_scale(), self.grid_scale)
    }

    /// Where the output is on the desktop's pixel grid.
    fn physical_rect(&self) -> PixelRect {
        if self.grid_scale > 0.0 && self.has_logical && self.logical_w > 0 && self.logical_h > 0 {
            return grid_rect((self.logical_x, self.logical_y, self.logical_w, self.logical_h), self.upright_mode(), self.grid_scale);
        }
        let (mode_w, mode_h) = self.upright_mode();
        let w = if mode_w > 0 {
            mode_w
        } else {
            (self.logical_w.max(0) as u32).saturating_mul(self.scale.max(1) as u32)
        };
        let h = if mode_h > 0 {
            mode_h
        } else {
            (self.logical_h.max(0) as u32).saturating_mul(self.scale.max(1) as u32)
        };
        let (x, y) = if self.has_logical && self.logical_w > 0 && self.logical_h > 0 {
            let sx = (w as f64) / (self.logical_w as f64);
            let sy = (h as f64) / (self.logical_h as f64);
            (
                ((self.logical_x as f64) * sx).round() as i32,
                ((self.logical_y as f64) * sy).round() as i32,
            )
        } else {
            (
                self.logical_x.saturating_mul(self.scale.max(1)),
                self.logical_y.saturating_mul(self.scale.max(1)),
            )
        };
        PixelRect::new(x, y, w, h)
    }

    fn logical_region_for_physical(&self, dst_rect: PixelRect) -> Option<(i32, i32, i32, i32, i32, i32)> {
        if !self.has_logical || self.logical_w <= 0 || self.logical_h <= 0 {
            return None;
        }
        let out_rect = self.physical_rect();
        if out_rect.width == 0 || out_rect.height == 0 || !dst_rect_inside(dst_rect, out_rect) {
            return None;
        }
        let rel_x0 = (dst_rect.x - out_rect.x) as i64;
        let rel_y0 = (dst_rect.y - out_rect.y) as i64;
        let rel_x1 = rel_x0 + (dst_rect.width as i64);
        let rel_y1 = rel_y0 + (dst_rect.height as i64);
        let lw = self.logical_w as i64;
        let lh = self.logical_h as i64;
        let pw = out_rect.width as i64;
        let ph = out_rect.height as i64;

        let lx0 = ((rel_x0 * lw) / pw).clamp(0, lw - 1);
        let ly0 = ((rel_y0 * lh) / ph).clamp(0, lh - 1);
        let lx1 = ((rel_x1 * lw + pw - 1) / pw).clamp(lx0 + 1, lw);
        let ly1 = ((rel_y1 * lh + ph - 1) / ph).clamp(ly0 + 1, lh);

        let phys_origin_x = out_rect.x + (((lx0 as f64) * (pw as f64) / (lw as f64)).round() as i32);
        let phys_origin_y = out_rect.y + (((ly0 as f64) * (ph as f64) / (lh as f64)).round() as i32);
        Some((
            lx0 as i32,
            ly0 as i32,
            (lx1 - lx0) as i32,
            (ly1 - ly0) as i32,
            dst_rect.x - phys_origin_x,
            dst_rect.y - phys_origin_y,
        ))
    }
}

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
    fn new<D>(
        shm: &wl_shm::WlShm,
        qh: &QueueHandle<D>,
        width: u32,
        height: u32,
        stride: u32,
        format: wl_shm::Format,
    ) -> Result<Self>
    where
        D: Dispatch<wl_shm_pool::WlShmPool, ()> + Dispatch<wl_buffer::WlBuffer, ()> + 'static,
    {
        let byte_size = (stride as usize)
            .checked_mul(height as usize)
            .filter(|&n| n > 0 && n <= i32::MAX as usize)
            .context("Wayland SHM buffer size overflow")?;

        let name = CString::new("sharex-record-shm").unwrap();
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
        let buffer = pool.create_buffer(
            0,
            width as i32,
            height as i32,
            stride as i32,
            format,
            qh,
            (),
        );
        Ok(Self {
            _file: file,
            mmap,
            pool,
            buffer,
            width,
            height,
            stride,
            format,
        })
    }

    fn matches(&self, width: u32, height: u32, stride: u32, format: wl_shm::Format) -> bool {
        self.width == width
            && self.height == height
            && self.stride == stride
            && self.format == format
    }
}

impl Drop for ShmBuffer {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.pool.destroy();
    }
}

/// Maps a Wayland `wl_shm::Format` (little-endian 32-bit word layout) to [`FrameFormat`].
pub fn wl_shm_to_frame_format(format: wl_shm::Format) -> Option<FrameFormat> {
    match format {
        wl_shm::Format::Argb8888 => Some(FrameFormat::Bgra8),
        wl_shm::Format::Xrgb8888 => Some(FrameFormat::Bgrx8),
        wl_shm::Format::Abgr8888 => Some(FrameFormat::Rgba8),
        wl_shm::Format::Xbgr8888 => Some(FrameFormat::Rgbx8),
        wl_shm::Format::Rgba8888 => Some(FrameFormat::Abgr8),
        wl_shm::Format::Bgra8888 => Some(FrameFormat::Argb8),
        // The only ones wlr-screencopy offers for a monitor in 10 bit colour.
        wl_shm::Format::Xrgb2101010 | wl_shm::Format::Argb2101010 => Some(FrameFormat::Xrgb2101010),
        wl_shm::Format::Xbgr2101010 | wl_shm::Format::Abgr2101010 => Some(FrameFormat::Xbgr2101010),
        _ => None,
    }
}

/// Picks the preferred SHM format from a list advertised by `ext-image-copy-capture-v1`.
pub fn pick_preferred_shm_format(formats: &[wl_shm::Format]) -> Option<wl_shm::Format> {
    const PREFERENCE: [wl_shm::Format; 10] = [
        wl_shm::Format::Xrgb8888,
        wl_shm::Format::Argb8888,
        wl_shm::Format::Xbgr8888,
        wl_shm::Format::Abgr8888,
        wl_shm::Format::Bgra8888,
        wl_shm::Format::Rgba8888,
        wl_shm::Format::Xrgb2101010,
        wl_shm::Format::Argb2101010,
        wl_shm::Format::Xbgr2101010,
        wl_shm::Format::Abgr2101010,
    ];
    PREFERENCE
        .into_iter()
        .find(|preferred| formats.contains(preferred))
}

/// What frames of an output with this transform need to stand upright, `None` for nothing. An error for the flipped quarter
/// turns, where the order of flip and turn differs between compositors: those go through the portal.
fn rotation_for_transform(transform: wl_output::Transform) -> Result<Option<Rotation>> {
    use wl_output::Transform;
    Ok(match transform {
        Transform::Normal => None,
        Transform::_90 => Some(Rotation::Clockwise90),
        Transform::_180 => Some(Rotation::Clockwise180),
        Transform::_270 => Some(Rotation::Clockwise270),
        Transform::Flipped => Some(Rotation::FlipHorizontal),
        // A horizontal flip and 180 degrees, in either order.
        Transform::Flipped180 => Some(Rotation::FlipVertical),
        other => bail!("unsupported output transform {other:?}"),
    })
}

#[derive(Default)]
struct WlrFrameResult {
    buffer_info: Option<(wl_shm::Format, u32, u32, u32)>,
    buffer_done: bool,
    y_invert: bool,
    ready: bool,
    failed: bool,
}

#[derive(Default)]
struct ExtSessionState {
    width: u32,
    height: u32,
    shm_formats: Vec<wl_shm::Format>,
    constraints_done: bool,
    stopped: bool,
}

impl ExtSessionState {
    /// The compositor tells its constraints all over again when one of them changes.
    fn restart_constraints(&mut self) {
        if std::mem::take(&mut self.constraints_done) {
            self.shm_formats.clear();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExtFrameOutcome {
    Pending,
    Ready,
    RetryConstraints,
    Failed,
}

struct WaylandState {
    shm: Option<wl_shm::WlShm>,
    xdg_output_mgr: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1>,
    wlr_manager: Option<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1>,
    wlr_version: u32,
    ext_manager: Option<ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1>,
    ext_output_source_mgr:
        Option<ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1>,
    outputs: Vec<OutputInfo>,
    /// Set once the outputs are known: the capture goes on with those, whatever is plugged in later.
    outputs_known: bool,
    wlr_frame: WlrFrameResult,
    ext_sessions: Vec<ExtSessionState>,
    ext_frame_outcome: ExtFrameOutcome,
    /// The transform the compositor told with the frame, which the buffer has.
    ext_frame_transform: Option<wl_output::Transform>,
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
            outputs_known: false,
            wlr_frame: WlrFrameResult::default(),
            ext_sessions: Vec::new(),
            ext_frame_outcome: ExtFrameOutcome::Pending,
            ext_frame_transform: None,
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for WaylandState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_shm" => {
                    state.shm = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "wl_output" if !state.outputs_known => {
                    let wl_output = registry.bind(name, version.min(4), qh, name);
                    state.outputs.push(OutputInfo {
                        name,
                        wl_output,
                        xdg_output: None,
                        logical_x: 0,
                        logical_y: 0,
                        logical_w: 0,
                        logical_h: 0,
                        has_logical: false,
                        mode_w: 0,
                        mode_h: 0,
                        scale: 1,
                        transform: wl_output::Transform::Normal,
                        grid_scale: 0.0,
                        connector: None,
                        make: None,
                        model: None,
                        description: None,
                    });
                }
                "zxdg_output_manager_v1" => {
                    state.xdg_output_mgr = Some(registry.bind(name, version.min(3), qh, ()));
                }
                "zwlr_screencopy_manager_v1" => {
                    let v = version.min(3);
                    state.wlr_version = v;
                    state.wlr_manager = Some(registry.bind(name, v, qh, ()));
                }
                "ext_image_copy_capture_manager_v1" => {
                    state.ext_manager = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "ext_output_image_capture_source_manager_v1" => {
                    state.ext_output_source_mgr =
                        Some(registry.bind(name, version.min(1), qh, ()));
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_shm::WlShm, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &wl_shm::WlShm,
        _: wl_shm::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &wl_shm_pool::WlShmPool,
        _: wl_shm_pool::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &wl_buffer::WlBuffer,
        _: wl_buffer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_output::WlOutput, u32> for WaylandState {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        output_name: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(out) = state.outputs.iter_mut().find(|o| o.name == *output_name) else {
            return;
        };
        match event {
            wl_output::Event::Geometry { x, y, make, model, transform, .. } => {
                if let WEnum::Value(t) = transform {
                    out.transform = t;
                }
                if !out.has_logical {
                    out.logical_x = x;
                    out.logical_y = y;
                }
                out.make = non_empty_string(make);
                out.model = non_empty_string(model);
            }
            wl_output::Event::Name { name } => {
                out.connector = non_empty_string(name);
            }
            wl_output::Event::Description { description } => {
                out.description = non_empty_string(description);
            }
            wl_output::Event::Mode {
                flags,
                width,
                height,
                ..
            } => {
                if let WEnum::Value(f) = flags
                    && f.contains(wl_output::Mode::Current)
                {
                    out.mode_w = width.max(0) as u32;
                    out.mode_h = height.max(0) as u32;
                } else if out.mode_w == 0 {
                    out.mode_w = width.max(0) as u32;
                    out.mode_h = height.max(0) as u32;
                }
            }
            wl_output::Event::Scale { factor } => {
                out.scale = factor.max(1);
            }
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_manager_v1::ZxdgOutputManagerV1, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &zxdg_output_manager_v1::ZxdgOutputManagerV1,
        _: zxdg_output_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, u32> for WaylandState {
    fn event(
        state: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        output_name: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(out) = state.outputs.iter_mut().find(|o| o.name == *output_name) else {
            return;
        };
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => {
                out.logical_x = x;
                out.logical_y = y;
                out.has_logical = true;
            }
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                out.logical_w = width;
                out.logical_h = height;
                out.has_logical = true;
            }
            zxdg_output_v1::Event::Name { name } if out.connector.is_none() => {
                out.connector = non_empty_string(name);
            }
            zxdg_output_v1::Event::Description { description } if out.description.is_none() => {
                out.description = non_empty_string(description);
            }
            _ => {}
        }
    }
}

impl Dispatch<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
        _: zwlr_screencopy_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1, ()> for WaylandState {
    fn event(
        state: &mut Self,
        _: &zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_screencopy_frame_v1::Event::Buffer {
                format,
                width,
                height,
                stride,
            } => {
                if let WEnum::Value(fmt) = format
                    && wl_shm_to_frame_format(fmt).is_some()
                {
                    state.wlr_frame.buffer_info = Some((fmt, width, height, stride));
                }
            }
            zwlr_screencopy_frame_v1::Event::BufferDone => {
                state.wlr_frame.buffer_done = true;
            }
            zwlr_screencopy_frame_v1::Event::Flags {
                flags: WEnum::Value(f),
            } => {
                state.wlr_frame.y_invert = f.contains(zwlr_screencopy_frame_v1::Flags::YInvert);
            }
            zwlr_screencopy_frame_v1::Event::Ready { .. } => {
                state.wlr_frame.ready = true;
            }
            zwlr_screencopy_frame_v1::Event::Failed => {
                state.wlr_frame.failed = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1,
        _: ext_image_copy_capture_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1, ()>
    for WaylandState
{
    fn event(
        _: &mut Self,
        _: &ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
        _: ext_output_image_capture_source_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ext_image_capture_source_v1::ExtImageCaptureSourceV1, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &ext_image_capture_source_v1::ExtImageCaptureSourceV1,
        _: ext_image_capture_source_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1, usize>
    for WaylandState
{
    fn event(
        state: &mut Self,
        _: &ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1,
        event: ext_image_copy_capture_session_v1::Event,
        idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(sess) = state.ext_sessions.get_mut(*idx) else {
            return;
        };
        match event {
            ext_image_copy_capture_session_v1::Event::BufferSize { width, height } => {
                sess.restart_constraints();
                sess.width = width;
                sess.height = height;
            }
            ext_image_copy_capture_session_v1::Event::ShmFormat {
                format: WEnum::Value(fmt),
            } => {
                sess.restart_constraints();
                sess.shm_formats.push(fmt);
            }
            ext_image_copy_capture_session_v1::Event::Done => {
                sess.constraints_done = true;
            }
            ext_image_copy_capture_session_v1::Event::Stopped => {
                sess.stopped = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1, ()> for WaylandState {
    fn event(
        state: &mut Self,
        _: &ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1,
        event: ext_image_copy_capture_frame_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_image_copy_capture_frame_v1::Event::Transform { transform: WEnum::Value(t) } => {
                state.ext_frame_transform = Some(t);
            }
            ext_image_copy_capture_frame_v1::Event::Ready => {
                state.ext_frame_outcome = ExtFrameOutcome::Ready;
            }
            ext_image_copy_capture_frame_v1::Event::Failed { reason } => {
                state.ext_frame_outcome = match reason {
                    WEnum::Value(
                        ext_image_copy_capture_frame_v1::FailureReason::BufferConstraints,
                    ) => ExtFrameOutcome::RetryConstraints,
                    _ => ExtFrameOutcome::Failed,
                };
            }
            _ => {}
        }
    }
}

struct ExtOutputSession {
    output_idx: usize,
    _source: ext_image_capture_source_v1::ExtImageCaptureSourceV1,
    session: ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1,
    shm_buf: Option<ShmBuffer>,
    has_valid_frame: bool,
    last_format: Option<FrameFormat>,
    last_dims: (u32, u32, usize),
    last_rotation: Option<Rotation>,
}

impl Drop for ExtOutputSession {
    fn drop(&mut self) {
        self.session.destroy();
    }
}

/// Live direct Wayland capturer supporting both `ext-image-copy-capture-v1` and `wlr-screencopy-v1`.
pub struct WaylandScreencopyCapturer {
    protocol: DirectWaylandProtocol,
    conn: Connection,
    queue: EventQueue<WaylandState>,
    state: WaylandState,
    include_cursor: bool,
    wlr_shm_buf: Option<ShmBuffer>,
    ext_sessions: Vec<ExtOutputSession>,
}

impl WaylandScreencopyCapturer {
    pub fn open(protocol: DirectWaylandProtocol, include_cursor: bool) -> Result<Self> {
        let (conn, mut queue, mut state) = connect_outputs()?;
        let qh = queue.handle();
        if state.shm.is_none() {
            bail!("Wayland compositor did not advertise wl_shm.");
        }
        if state.outputs.is_empty() {
            bail!("Wayland compositor advertised no wl_output objects.");
        }
        // Before the recording starts, while another capture can still take over.
        for out in &state.outputs {
            rotation_for_transform(out.transform)?;
        }

        let mut ext_sessions = Vec::new();
        match protocol {
            DirectWaylandProtocol::ExtImageCopyCapture => {
                let Some(ext_mgr) = state.ext_manager.clone() else {
                    bail!("Compositor does not offer ext_image_copy_capture_manager_v1.");
                };
                let Some(src_mgr) = state.ext_output_source_mgr.clone() else {
                    bail!("Compositor does not offer ext_output_image_capture_source_manager_v1.");
                };
                let opts = if include_cursor {
                    ext_image_copy_capture_manager_v1::Options::PaintCursors
                } else {
                    ext_image_copy_capture_manager_v1::Options::empty()
                };
                for idx in 0..state.outputs.len() {
                    let source = src_mgr.create_source(&state.outputs[idx].wl_output, &qh, ());
                    let sess_idx = state.ext_sessions.len();
                    state.ext_sessions.push(ExtSessionState::default());
                    let session = ext_mgr.create_session(&source, opts, &qh, sess_idx);
                    ext_sessions.push(ExtOutputSession {
                        output_idx: idx,
                        _source: source,
                        session,
                        shm_buf: None,
                        has_valid_frame: false,
                        last_format: None,
                        last_dims: (0, 0, 0),
                        last_rotation: None,
                    });
                }
                // Wait for initial buffer constraints (`done` event).
                let deadline = Instant::now() + Duration::from_secs(2);
                while !state.ext_sessions.iter().all(|s| s.constraints_done || s.stopped) {
                    if Instant::now() >= deadline {
                        bail!("Timed out waiting for ext-image-copy-capture session constraints.");
                    }
                    dispatch_with_timeout(&conn, &mut queue, &mut state, 50)?;
                }
                let usable = state
                    .ext_sessions
                    .iter()
                    .any(|s| !s.stopped && s.width > 0 && s.height > 0 && pick_preferred_shm_format(&s.shm_formats).is_some());
                if !usable {
                    bail!("ext-image-copy-capture session offered no supported SHM buffer format.");
                }
            }
            DirectWaylandProtocol::WlrScreencopy => {
                if state.wlr_manager.is_none() {
                    bail!("Compositor does not offer zwlr_screencopy_manager_v1.");
                }
            }
        }

        Ok(Self {
            protocol,
            conn,
            queue,
            state,
            include_cursor,
            wlr_shm_buf: None,
            ext_sessions,
        })
    }

    /// Captures the current desktop `region` into tightly-packed BGRA8888 (`dst_w * dst_h * 4`).
    pub fn capture_region(
        &mut self,
        region: PixelRect,
        dst_w: u32,
        dst_h: u32,
        dst_bgra: &mut [u8],
        timeout: Duration,
        stop_requested: &Arc<AtomicBool>,
    ) -> Result<()> {
        match self.protocol {
            DirectWaylandProtocol::ExtImageCopyCapture => {
                self.capture_ext(region, dst_w, dst_h, dst_bgra, timeout, stop_requested)
            }
            DirectWaylandProtocol::WlrScreencopy => {
                self.capture_wlr(region, dst_w, dst_h, dst_bgra, timeout, stop_requested)
            }
        }
    }

    fn capture_ext(
        &mut self,
        region: PixelRect,
        dst_w: u32,
        dst_h: u32,
        dst_bgra: &mut [u8],
        timeout: Duration,
        stop_requested: &Arc<AtomicBool>,
    ) -> Result<()> {
        let dst_rect = PixelRect::new(region.x, region.y, dst_w, dst_h);
        let intersecting = intersecting_output_indices(&self.state.outputs, dst_rect);
        if intersecting.is_empty() {
            fill_opaque_black(dst_bgra);
            return Ok(());
        }

        let shm = self.state.shm.clone().context("wl_shm missing")?;
        let qh = self.queue.handle();

        if intersecting.len() > 1 {
            fill_opaque_black(dst_bgra);
        }

        let intersecting_len = intersecting.len();
        for sess_idx in intersecting {
            let output = &self.state.outputs[self.ext_sessions[sess_idx].output_idx];
            let (out_rect, resampled, transform) = (output.physical_rect(), output.resampled(), output.transform);

            for _attempt in 0..2 {
                let deadline = Instant::now() + Duration::from_secs(2);
                while !self.state.ext_sessions[sess_idx].constraints_done
                    && !self.state.ext_sessions[sess_idx].stopped
                    && Instant::now() < deadline
                {
                    dispatch_with_timeout(&self.conn, &mut self.queue, &mut self.state, 20)?;
                }
                let s_state = &self.state.ext_sessions[sess_idx];
                if s_state.stopped {
                    bail!("ext-image-copy-capture session was stopped by compositor.");
                }
                let w = s_state.width;
                let h = s_state.height;
                let fmt = pick_preferred_shm_format(&s_state.shm_formats)
                    .context("No supported SHM format in ext-image-copy-capture session")?;
                let stride = w * 4;
                let frame_fmt = wl_shm_to_frame_format(fmt)
                    .context("Unsupported wl_shm format")?;

                let ext_sess = &mut self.ext_sessions[sess_idx];
                let need_alloc = ext_sess
                    .shm_buf
                    .as_ref()
                    .is_none_or(|b| !b.matches(w, h, stride, fmt));
                if need_alloc {
                    ext_sess.shm_buf = Some(ShmBuffer::new(&shm, &qh, w, h, stride, fmt)?);
                    ext_sess.has_valid_frame = false;
                }

                self.state.ext_frame_outcome = ExtFrameOutcome::Pending;
                self.state.ext_frame_transform = None;
                let frame = ext_sess.session.create_frame(&qh, ());
                let wl_buf = &ext_sess.shm_buf.as_ref().unwrap().buffer;
                frame.attach_buffer(wl_buf);
                frame.damage_buffer(0, 0, w as i32, h as i32);
                frame.capture();
                self.conn.flush()?;

                let has_cached = ext_sess.has_valid_frame;
                let wait_limit = if has_cached {
                    timeout.max(Duration::from_millis(8))
                } else {
                    Duration::from_secs(2)
                };
                let deadline = Instant::now() + wait_limit;

                while self.state.ext_frame_outcome == ExtFrameOutcome::Pending {
                    if stop_requested.load(Ordering::Acquire) {
                        frame.destroy();
                        let _ = self.conn.flush();
                        return Ok(());
                    }
                    let now = Instant::now();
                    if now >= deadline {
                        break;
                    }
                    let rem_ms = (deadline - now).as_millis().clamp(1, 20) as i32;
                    dispatch_with_timeout(&self.conn, &mut self.queue, &mut self.state, rem_ms)?;
                }

                frame.destroy();
                let _ = self.conn.flush();

                match self.state.ext_frame_outcome {
                    ExtFrameOutcome::Ready => {
                        ext_sess.has_valid_frame = true;
                        ext_sess.last_format = Some(frame_fmt);
                        ext_sess.last_dims = (w, h, stride as usize);
                        ext_sess.last_rotation = rotation_for_transform(self.state.ext_frame_transform.unwrap_or(transform))?;
                        break;
                    }
                    ExtFrameOutcome::RetryConstraints => {
                        // Compositor updated constraints; retry with fresh SHM buffer.
                        continue;
                    }
                    ExtFrameOutcome::Pending if has_cached => {
                        // Static screen (no compositor damage before deadline): reuse existing SHM buffer.
                        break;
                    }
                    ExtFrameOutcome::Pending => {
                        bail!("Timed out waiting for initial ext-image-copy-capture frame.");
                    }
                    ExtFrameOutcome::Failed => {
                        if has_cached {
                            break;
                        }
                        bail!("ext-image-copy-capture frame copy failed.");
                    }
                }
            }

            let ext_sess = &self.ext_sessions[sess_idx];
            if ext_sess.has_valid_frame
                && let (Some(frame_fmt), Some(buf)) = (ext_sess.last_format, ext_sess.shm_buf.as_ref())
            {
                let (w, h, stride) = ext_sess.last_dims;
                let pixels = &buf.mmap[..];
                if let Some(rotation) = ext_sess.last_rotation {
                    // One output: nothing cleared the rest of the region yet.
                    if intersecting_len == 1 {
                        fill_opaque_black(dst_bgra);
                    }
                    blit_turned_to_bgra(pixels, w, h, stride, frame_fmt, false, rotation, out_rect, dst_rect, dst_bgra);
                } else if resampled {
                    // One output: nothing cleared the rest of the region yet.
                    if intersecting_len == 1 {
                        fill_opaque_black(dst_bgra);
                    }
                    blit_scaled_to_bgra(pixels, w, h, stride, frame_fmt, false, out_rect, dst_rect, dst_bgra);
                } else if self.state.outputs.len() == 1 || dst_rect_inside(dst_rect, out_rect) {
                    convert_and_crop_to_bgra(
                        pixels,
                        w,
                        h,
                        stride,
                        frame_fmt,
                        false,
                        dst_rect.x - out_rect.x,
                        dst_rect.y - out_rect.y,
                        dst_w,
                        dst_h,
                        dst_bgra,
                    );
                } else {
                    blit_desktop_source_to_bgra(
                        pixels,
                        out_rect.x,
                        out_rect.y,
                        w,
                        h,
                        stride,
                        frame_fmt,
                        false,
                        dst_rect,
                        dst_bgra,
                    );
                }
            }
        }

        Ok(())
    }

    fn capture_wlr(
        &mut self,
        region: PixelRect,
        dst_w: u32,
        dst_h: u32,
        dst_bgra: &mut [u8],
        timeout: Duration,
        stop_requested: &Arc<AtomicBool>,
    ) -> Result<()> {
        let dst_rect = PixelRect::new(region.x, region.y, dst_w, dst_h);
        let intersecting = intersecting_output_indices(&self.state.outputs, dst_rect);
        if intersecting.is_empty() {
            fill_opaque_black(dst_bgra);
            return Ok(());
        }

        let shm = self.state.shm.clone().context("wl_shm missing")?;
        let mgr = self
            .state
            .wlr_manager
            .clone()
            .context("zwlr_screencopy_manager_v1 missing")?;
        let overlay_cursor = i32::from(self.include_cursor);
        let qh = self.queue.handle();

        // Single output containing the entire region: capture only the tight logical region
        // (avoids full 4K GPU->CPU readback even under fractional scaling like 1.25x).
        if intersecting.len() == 1 {
            let out = &self.state.outputs[intersecting[0]];
            let out_rect = out.physical_rect();
            let resampled = out.resampled();
            let rotation = rotation_for_transform(out.transform)?;
            // A resampled or turned output's region isn't its pixels: take the whole output and draw from it.
            let region_req = if resampled || rotation.is_some() { None } else { out.logical_region_for_physical(dst_rect) };
            let wl_output = out.wl_output.clone();

            self.state.wlr_frame = WlrFrameResult::default();
            let frame = if let Some((lx, ly, lw, lh, _, _)) = region_req {
                mgr.capture_output_region(
                    overlay_cursor,
                    &wl_output,
                    lx,
                    ly,
                    lw,
                    lh,
                    &qh,
                    (),
                )
            } else {
                mgr.capture_output(overlay_cursor, &wl_output, &qh, ())
            };

            let copy_res = self.finish_wlr_frame(&shm, &frame, timeout, stop_requested);
            frame.destroy();
            let _ = self.conn.flush();
            let (fmt, w, h, stride, y_invert) = copy_res?;

            let buf = self.wlr_shm_buf.as_ref().unwrap();
            if let Some(rotation) = rotation {
                fill_opaque_black(dst_bgra);
                blit_turned_to_bgra(&buf.mmap[..], w, h, stride as usize, fmt, y_invert, rotation, out_rect, dst_rect, dst_bgra);
                return Ok(());
            }
            if resampled {
                fill_opaque_black(dst_bgra);
                blit_scaled_to_bgra(&buf.mmap[..], w, h, stride as usize, fmt, y_invert, out_rect, dst_rect, dst_bgra);
                return Ok(());
            }
            let (crop_x, crop_y) = if let Some((_, _, _, _, cx, cy)) = region_req {
                (cx.max(0), cy.max(0))
            } else {
                (dst_rect.x - out_rect.x, dst_rect.y - out_rect.y)
            };
            convert_and_crop_to_bgra(
                &buf.mmap[..],
                w,
                h,
                stride as usize,
                fmt,
                y_invert,
                crop_x,
                crop_y,
                dst_w,
                dst_h,
                dst_bgra,
            );
            return Ok(());
        }

        // Multi-output region: clear canvas and blit each intersecting output.
        fill_opaque_black(dst_bgra);
        for out_idx in intersecting {
            let out = &self.state.outputs[out_idx];
            let (out_rect, resampled, rotation) = (out.physical_rect(), out.resampled(), rotation_for_transform(out.transform)?);
            let wl_output = out.wl_output.clone();

            self.state.wlr_frame = WlrFrameResult::default();
            let frame = mgr.capture_output(overlay_cursor, &wl_output, &qh, ());
            let copy_res = self.finish_wlr_frame(&shm, &frame, timeout, stop_requested);
            frame.destroy();
            let _ = self.conn.flush();
            let (fmt, w, h, stride, y_invert) = copy_res?;

            let buf = self.wlr_shm_buf.as_ref().unwrap();
            if let Some(rotation) = rotation {
                blit_turned_to_bgra(&buf.mmap[..], w, h, stride as usize, fmt, y_invert, rotation, out_rect, dst_rect, dst_bgra);
                continue;
            }
            if resampled {
                blit_scaled_to_bgra(&buf.mmap[..], w, h, stride as usize, fmt, y_invert, out_rect, dst_rect, dst_bgra);
                continue;
            }
            blit_desktop_source_to_bgra(
                &buf.mmap[..],
                out_rect.x,
                out_rect.y,
                w,
                h,
                stride as usize,
                fmt,
                y_invert,
                dst_rect,
                dst_bgra,
            );
        }
        Ok(())
    }

    fn finish_wlr_frame(
        &mut self,
        shm: &wl_shm::WlShm,
        frame: &zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1,
        timeout: Duration,
        stop_requested: &Arc<AtomicBool>,
    ) -> Result<(FrameFormat, u32, u32, u32, bool)> {
        let qh = self.queue.handle();
        let deadline = Instant::now() + timeout.max(Duration::from_secs(2));
        self.conn.flush()?;

        // Wait for buffer info (and buffer_done on v3).
        loop {
            if self.state.wlr_frame.failed {
                bail!("wlr-screencopy frame failed before copy.");
            }
            let ready_for_copy = if self.state.wlr_version >= 3 {
                self.state.wlr_frame.buffer_done
            } else {
                self.state.wlr_frame.buffer_info.is_some()
            };
            if ready_for_copy {
                break;
            }
            if stop_requested.load(Ordering::Acquire) {
                bail!("Capture stopped.");
            }
            if Instant::now() >= deadline {
                bail!("Timed out waiting for wlr-screencopy buffer parameters.");
            }
            dispatch_with_timeout(&self.conn, &mut self.queue, &mut self.state, 20)?;
        }

        let (wl_fmt, w, h, stride) = self
            .state
            .wlr_frame
            .buffer_info
            .context("wlr-screencopy did not advertise a supported SHM format")?;
        let frame_fmt = wl_shm_to_frame_format(wl_fmt)
            .context("Unsupported wlr-screencopy wl_shm format")?;

        let need_alloc = self
            .wlr_shm_buf
            .as_ref()
            .is_none_or(|b| !b.matches(w, h, stride, wl_fmt));
        if need_alloc {
            self.wlr_shm_buf = Some(ShmBuffer::new(shm, &qh, w, h, stride, wl_fmt)?);
        }

        frame.copy(&self.wlr_shm_buf.as_ref().unwrap().buffer);
        self.conn.flush()?;

        while !self.state.wlr_frame.ready && !self.state.wlr_frame.failed {
            if stop_requested.load(Ordering::Acquire) {
                bail!("Capture stopped.");
            }
            if Instant::now() >= deadline {
                bail!("Timed out waiting for wlr-screencopy frame ready.");
            }
            dispatch_with_timeout(&self.conn, &mut self.queue, &mut self.state, 20)?;
        }
        if self.state.wlr_frame.failed {
            bail!("wlr-screencopy copy failed.");
        }

        Ok((frame_fmt, w, h, stride, self.state.wlr_frame.y_invert))
    }
}

fn dispatch_with_timeout(
    conn: &Connection,
    queue: &mut EventQueue<WaylandState>,
    state: &mut WaylandState,
    timeout_ms: i32,
) -> Result<()> {
    queue.dispatch_pending(state)?;
    conn.flush()?;
    if let Some(guard) = queue.prepare_read() {
        let mut pfd = libc::pollfd {
            fd: guard.connection_fd().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        if rc > 0 {
            match guard.read() {
                Ok(_) => {}
                Err(wayland_client::backend::WaylandError::Io(e))
                    if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e).context("reading Wayland events"),
            }
        }
    }
    queue.dispatch_pending(state)?;
    Ok(())
}

/// A connection to the compositor with its globals bound and its outputs on the desktop's pixel grid.
fn connect_outputs() -> Result<(Connection, EventQueue<WaylandState>, WaylandState)> {
    let conn = Connection::connect_to_env()
        .context("connecting to Wayland display for direct screencopy")?;
    let mut queue: EventQueue<WaylandState> = conn.new_event_queue();
    let qh = queue.handle();
    let mut state = WaylandState::new();

    let _registry = conn.display().get_registry(&qh, ());
    queue.roundtrip(&mut state)?;

    // Bind xdg_output for accurate logical positions & sizes across fractional/multi-monitor setups.
    if let Some(mgr) = state.xdg_output_mgr.clone() {
        for out in &mut state.outputs {
            out.xdg_output = Some(mgr.get_xdg_output(&out.wl_output, &qh, out.name));
        }
    }
    queue.roundtrip(&mut state)?;
    state.outputs_known = true;
    set_grid_scale(&mut state.outputs);
    Ok((conn, queue, state))
}

/// Where the output at the compositor's logical `position` is on the desktop's pixel grid, which the regions to record
/// are on. A portal stream tells only that position. `None` when the compositor doesn't name the output.
pub(super) fn output_place(position: (i32, i32)) -> Option<PixelRect> {
    let (_conn, _queue, state) = connect_outputs().inspect_err(|e| log::warn!("the outputs could not be read: {e:#}")).ok()?;
    state.outputs.iter().find(|o| o.has_logical && (o.logical_x, o.logical_y) == position).map(OutputInfo::physical_rect)
}

/// Returns the single Wayland output fully containing `region`, with a stable identity key for
/// matching portal restore tokens, or `None` when ambiguous or unavailable.
pub(super) fn target_monitor_for_region(region: PixelRect) -> Option<TargetMonitor> {
    if region.is_empty() {
        return None;
    }
    let (_conn, _queue, state) = connect_outputs()
        .inspect_err(|e| log::warn!("the outputs could not be read: {e:#}"))
        .ok()?;
    let mut monitors: Vec<TargetMonitor> = state
        .outputs
        .iter()
        .filter_map(|o| {
            if !o.has_logical || o.logical_w <= 0 || o.logical_h <= 0 {
                return None;
            }
            let key = monitor_key(&MonitorIdentity {
                connector: o.connector.clone(),
                make: o.make.clone(),
                model: o.model.clone(),
                description: o.description.clone(),
            })?;
            let (mode_w, mode_h) = o.upright_mode();
            Some(TargetMonitor {
                key,
                logical_x: o.logical_x,
                logical_y: o.logical_y,
                logical_w: o.logical_w,
                logical_h: o.logical_h,
                mode_w,
                mode_h,
                physical: o.physical_rect(),
                connector: o.connector.clone(),
                other_connectors: Vec::new(),
                size_is_unique: false,
            })
        })
        .collect();
    tell_apart(&mut monitors, state.outputs.len());
    select_target_monitor(region, &monitors).cloned()
}

fn non_empty_string(value: String) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn pixels_per_unit(logical_h: i32, mode_h: u32) -> f64 {
    if logical_h > 0 && mode_h > 0 { mode_h as f64 / logical_h as f64 } else { 0.0 }
}

fn below_grid(own: f64, grid: f64) -> bool {
    own > 0.0 && grid - own >= 0.01
}

/// An output's place on the grid at `scale`: its own pixels at that scale, else its logical rectangle times it.
fn grid_rect(logical: (i32, i32, i32, i32), mode: (u32, u32), scale: f64) -> PixelRect {
    let grid = |v: i32| (v as f64 * scale).round();
    let (x, y, w, h) = logical;
    let (width, height) = if below_grid(pixels_per_unit(h, mode.1), scale) { (grid(w) as u32, grid(h) as u32) } else { mode };
    PixelRect::new(grid(x) as i32, grid(y) as i32, width, height)
}

/// Puts every output on the pixel grid of the largest scale.
fn set_grid_scale(outputs: &mut [OutputInfo]) {
    let max = outputs.iter().map(OutputInfo::own_scale).fold(0.0f64, f64::max);
    for out in outputs {
        out.grid_scale = max;
    }
}

fn intersecting_output_indices(outputs: &[OutputInfo], region: PixelRect) -> Vec<usize> {
    let mut hits = Vec::new();
    for (idx, out) in outputs.iter().enumerate() {
        let r = out.physical_rect();
        if rects_intersect(r, region) {
            hits.push(idx);
        }
    }
    if hits.is_empty() && !outputs.is_empty() {
        // Fallback to primary output if coordinates fall slightly outside logical bounds.
        hits.push(0);
    }
    hits
}

fn rects_intersect(a: PixelRect, b: PixelRect) -> bool {
    a.x < b.right() && a.right() > b.x && a.y < b.bottom() && a.bottom() > b.y
}

fn dst_rect_inside(inner: PixelRect, outer: PixelRect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.right() <= outer.right()
        && inner.bottom() <= outer.bottom()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_preferred_wl_shm_formats_in_order() {
        let fmts = [wl_shm::Format::Abgr8888, wl_shm::Format::Argb8888];
        assert_eq!(pick_preferred_shm_format(&fmts), Some(wl_shm::Format::Argb8888));

        let xrgb = [wl_shm::Format::Abgr8888, wl_shm::Format::Xrgb8888];
        assert_eq!(pick_preferred_shm_format(&xrgb), Some(wl_shm::Format::Xrgb8888));

        assert_eq!(pick_preferred_shm_format(&[]), None);
    }

    #[test]
    fn maps_wl_shm_formats_to_frame_formats() {
        assert_eq!(wl_shm_to_frame_format(wl_shm::Format::Argb8888), Some(FrameFormat::Bgra8));
        assert_eq!(wl_shm_to_frame_format(wl_shm::Format::Xrgb8888), Some(FrameFormat::Bgrx8));
        assert_eq!(wl_shm_to_frame_format(wl_shm::Format::Abgr8888), Some(FrameFormat::Rgba8));
        assert_eq!(wl_shm_to_frame_format(wl_shm::Format::Xbgr8888), Some(FrameFormat::Rgbx8));
    }

    #[test]
    fn turned_outputs_are_drawn_upright_except_the_flipped_quarter_turns() {
        use wl_output::Transform;
        assert_eq!(rotation_for_transform(Transform::Normal).unwrap(), None);
        assert_eq!(rotation_for_transform(Transform::_90).unwrap(), Some(Rotation::Clockwise90));
        assert_eq!(rotation_for_transform(Transform::_270).unwrap(), Some(Rotation::Clockwise270));
        assert_eq!(rotation_for_transform(Transform::Flipped180).unwrap(), Some(Rotation::FlipVertical));
        assert!(rotation_for_transform(Transform::Flipped90).is_err());
        assert!(rotation_for_transform(Transform::Flipped270).is_err());
    }

    #[test]
    fn outputs_below_the_largest_scale_are_placed_on_its_grid() {

        assert_eq!(grid_rect((2048, 0, 1920, 1080), (1920, 1080), 1.25), PixelRect::new(2560, 0, 2400, 1350));
        assert_eq!(grid_rect((0, 0, 2048, 1152), (2560, 1440), 1.25), PixelRect::new(0, 0, 2560, 1440));
        assert_eq!(grid_rect((0, 0, 1707, 960), (2560, 1440), 1.5), PixelRect::new(0, 0, 2560, 1440));
    }
}
