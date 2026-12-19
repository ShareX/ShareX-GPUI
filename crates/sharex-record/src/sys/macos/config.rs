//! Pure macOS geometry, stream-configuration, audio conversion, camera PiP compositing,
//! and excluded-window tracking helpers.
//!
//! Kept free of Apple framework imports so all calculations and pixel/audio transforms
//! are compiled and unit-tested on Linux CI as well as macOS CI.

use crate::{AudioMixer, CameraCaptureInfo, PixelRect, RecordingOptions};
use anyhow::{Result, bail};
use sharex_core::enums::{CameraOverlayPosition, CameraOverlayShape};
use std::collections::BTreeSet;
use std::sync::{Mutex, OnceLock};

/// FourCC for `kCVPixelFormatType_32BGRA` (`'BGRA'`).
pub const PIXEL_FORMAT_BGRA: u32 = 0x4247_5241;
/// FourCC for `kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange` (`'420v'`).
pub const PIXEL_FORMAT_420V: u32 = 0x3432_3076;

/// Parsed macOS version triple (e.g. `13.0.0`, `15.0.0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct MacOsVersion {
    pub major: isize,
    pub minor: isize,
    pub patch: isize,
}

impl MacOsVersion {
    pub const fn new(major: isize, minor: isize, patch: isize) -> Self {
        Self { major, minor, patch }
    }

    /// ScreenCaptureKit video & system audio require macOS 13.0+.
    pub const fn supports_screencapturekit(self) -> bool {
        self.major >= 13
    }

    /// ScreenCaptureKit native `captureMicrophone` requires macOS 15.0+.
    pub const fn supports_sck_microphone(self) -> bool {
        self.major >= 15
    }

    /// `AVCaptureDeviceTypeExternal` / `AVCaptureDeviceTypeMicrophone` require macOS 14.0+.
    pub const fn supports_modern_capture_device_types(self) -> bool {
        self.major >= 14
    }
}

/// Floating-point rectangle in CoreGraphics global display points (top-left origin on primary display).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl PointRect {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self { x, y, width, height }
    }
}

/// Physical and logical geometry for a macOS display (`CGDirectDisplayID` / `SCDisplay`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MacDisplayInfo {
    pub display_id: u32,
    /// Display frame in CoreGraphics global display points (top-left origin).
    pub bounds_points: PointRect,
    /// Backing pixel width (e.g. 2x point width on Retina displays).
    pub pixel_width: u32,
    /// Backing pixel height.
    pub pixel_height: u32,
}

impl MacDisplayInfo {
    pub fn scale_x(&self) -> f64 {
        if self.bounds_points.width > 0.0 && self.pixel_width > 0 {
            (self.pixel_width as f64) / self.bounds_points.width
        } else {
            1.0
        }
    }

    pub fn scale_y(&self) -> f64 {
        if self.bounds_points.height > 0.0 && self.pixel_height > 0 {
            (self.pixel_height as f64) / self.bounds_points.height
        } else {
            1.0
        }
    }

    /// Display rectangle on `sharex-capture`'s uniform macOS desktop pixel grid
    /// (`bounds_points * desktop_scale`, where `desktop_scale` is the largest monitor scale).
    pub(crate) fn bounds_desktop_pixels(&self, desktop_scale: f64) -> PixelRect {
        let scale = if desktop_scale.is_finite() && desktop_scale > 0.0 {
            desktop_scale
        } else {
            self.scale_x()
        };
        PixelRect::new(
            (self.bounds_points.x * scale).round() as i32,
            (self.bounds_points.y * scale).round() as i32,
            (self.bounds_points.width * scale).round().max(0.0) as u32,
            (self.bounds_points.height * scale).round().max(0.0) as u32,
        )
    }
}

/// Returns desktop pixels per global Quartz point across `displays` (`max_i scale_i`),
/// matching `sharex-capture`'s macOS virtual-screen coordinate grid.
pub(crate) fn desktop_pixels_per_point(displays: &[MacDisplayInfo]) -> f64 {
    displays
        .iter()
        .map(|d| d.scale_x().max(d.scale_y()))
        .fold(1.0_f64, f64::max)
}

/// Aligns output dimensions for H.264 MP4 (even dimensions >= 2) while keeping GIF exact.
pub fn normalize_output_dimensions(width: u32, height: u32, is_gif: bool) -> Result<(u32, u32)> {
    let (w, h) = if is_gif {
        (width, height)
    } else {
        (width & !1, height & !1)
    };
    if w < 2 || h < 2 {
        bail!("Recording output dimensions ({w} x {h}) must be at least 2 x 2 pixels.");
    }
    Ok((w, h))
}

/// Per-display crop tile within a desktop region capture plan.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayRegionCrop {
    pub display_id: u32,
    /// Crop rectangle in display-local points for `SCStreamConfiguration.sourceRect`.
    pub source_rect_points: PointRect,
    /// Backing pixel dimensions to request from ScreenCaptureKit for this tile.
    pub capture_width: u32,
    pub capture_height: u32,
    /// Destination offset in output canvas pixels (0, 0 for single-display captures).
    pub dest_x: u32,
    pub dest_y: u32,
}

/// Resolved desktop region capture plan across one or more displays.
#[derive(Clone, Debug, PartialEq)]
pub struct RegionCapturePlan {
    pub output_width: u32,
    pub output_height: u32,
    pub crops: Vec<DisplayRegionCrop>,
}

impl RegionCapturePlan {
    pub fn is_multi_display(&self) -> bool {
        self.crops.len() > 1
    }
}

/// Intersects a desktop-pixel target rectangle (`bounds_points * max_scale`, matching
/// `sharex-capture` on macOS) with all active displays and computes display-local
/// `SCStreamConfiguration.sourceRect` point coordinates and output canvas offsets.
pub fn plan_region_capture(
    target: PixelRect,
    displays: &[MacDisplayInfo],
    is_gif: bool,
) -> Result<RegionCapturePlan> {
    let (output_width, output_height) =
        normalize_output_dimensions(target.width, target.height, is_gif)?;
    let clamped_target = PixelRect::new(target.x, target.y, output_width, output_height);
    let desktop_scale = desktop_pixels_per_point(displays);

    let mut crops = Vec::new();
    for display in displays {
        let disp_px = display.bounds_desktop_pixels(desktop_scale);
        let left = clamped_target.x.max(disp_px.x);
        let top = clamped_target.y.max(disp_px.y);
        let right = clamped_target.right().min(disp_px.right());
        let bottom = clamped_target.bottom().min(disp_px.bottom());

        if right <= left || bottom <= top {
            continue;
        }

        let cap_w = (right - left) as u32;
        let cap_h = (bottom - top) as u32;
        let local_x_px = (left - disp_px.x) as f64;
        let local_y_px = (top - disp_px.y) as f64;

        let src_x = (local_x_px / desktop_scale).clamp(0.0, display.bounds_points.width);
        let src_y = (local_y_px / desktop_scale).clamp(0.0, display.bounds_points.height);
        let src_w = ((cap_w as f64) / desktop_scale)
            .clamp(0.0, (display.bounds_points.width - src_x).max(0.0));
        let src_h = ((cap_h as f64) / desktop_scale)
            .clamp(0.0, (display.bounds_points.height - src_y).max(0.0));
        let source_rect_points = PointRect::new(src_x, src_y, src_w, src_h);

        crops.push(DisplayRegionCrop {
            display_id: display.display_id,
            source_rect_points,
            capture_width: cap_w,
            capture_height: cap_h,
            dest_x: (left - clamped_target.x) as u32,
            dest_y: (top - clamped_target.y) as u32,
        });
    }

    if crops.is_empty() {
        bail!("The selected recording region does not intersect any active macOS display.");
    }

    Ok(RegionCapturePlan {
        output_width,
        output_height,
        crops,
    })
}

/// Pure ScreenCaptureKit stream configuration derived from [`RecordingOptions`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StreamConfigPlan {
    pub width: u32,
    pub height: u32,
    /// `CMTime { value: 1, timescale: fps }` for `minimumFrameInterval`.
    pub frame_interval_value: i64,
    pub frame_interval_timescale: i32,
    pub shows_cursor: bool,
    /// `PIXEL_FORMAT_BGRA` (`'BGRA'`) or `PIXEL_FORMAT_420V` (`'420v'`).
    pub pixel_format: u32,
    pub queue_depth: isize,
    /// Apply SDR Rec.709 / sRGB color conversion (HDR -> SDR tone mapping).
    pub hdr_tone_mapping: bool,
    pub captures_audio: bool,
    pub audio_sample_rate: isize,
    pub audio_channel_count: isize,
    /// Whether microphone audio can be captured natively via `SCStream.captureMicrophone` (macOS 15+).
    pub capture_microphone_via_sck: bool,
    /// Optional crop in display-local points (set for display region capture, `None` for window capture).
    pub source_rect: Option<PointRect>,
}

/// Computes the exact `SCStreamConfiguration` settings for a capture stream.
pub fn build_stream_config_plan(
    options: &RecordingOptions,
    width: u32,
    height: u32,
    source_rect: Option<PointRect>,
    needs_bgra_cpu_path: bool,
    capture_audio_on_this_stream: bool,
    os_version: MacOsVersion,
) -> StreamConfigPlan {
    let pixel_format = if options.is_gif() || needs_bgra_cpu_path {
        PIXEL_FORMAT_BGRA
    } else {
        PIXEL_FORMAT_420V
    };
    let captures_audio =
        capture_audio_on_this_stream && !options.is_gif() && options.capture_system_audio;
    let capture_microphone_via_sck = capture_audio_on_this_stream
        && !options.is_gif()
        && options.capture_microphone
        && os_version.supports_sck_microphone();

    StreamConfigPlan {
        width: width.max(2),
        height: height.max(2),
        frame_interval_value: 1,
        frame_interval_timescale: options.frames_per_second.clamp(1, 240) as i32,
        shows_cursor: options.include_cursor,
        pixel_format,
        queue_depth: 5,
        hdr_tone_mapping: options.hdr_tone_mapping,
        captures_audio,
        audio_sample_rate: AudioMixer::SAMPLE_RATE as isize,
        audio_channel_count: AudioMixer::CHANNELS as isize,
        capture_microphone_via_sck,
        source_rect,
    }
}

/// Placement rectangle for a camera PiP overlay on the output frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CameraOverlayRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Computes camera PiP overlay bounds matching `legacy/ShareX.ScreenRecordingLib/Video/CameraOverlay.cs`.
pub fn compute_camera_overlay_rect(
    options: &RecordingOptions,
    camera: &CameraCaptureInfo,
    canvas_width: u32,
    canvas_height: u32,
) -> CameraOverlayRect {
    let min_side = canvas_width.min(canvas_height);
    let max_margin = (min_side / 2).saturating_sub(1);
    let margin = options.camera_margin.min(max_margin);
    let avail_w = canvas_width.saturating_sub(margin * 2).max(2);
    let avail_h = canvas_height.saturating_sub(margin * 2).max(2);

    let cam_w = camera.width.max(1) as u64;
    let cam_h = camera.height.max(1) as u64;
    let circular = options.camera_shape == CameraOverlayShape::Circle;

    let mut tile_w = ((canvas_width as u64 * options.camera_width_percent as u64) / 100) as u32;
    tile_w = tile_w.clamp(2, avail_w);
    let mut tile_h = if circular {
        tile_w
    } else {
        ((tile_w as u64 * cam_h) / cam_w).max(2) as u32
    };

    if tile_h > avail_h {
        tile_h = avail_h;
        tile_w = if circular {
            tile_h
        } else {
            (((tile_h as u64 * cam_w) / cam_h) as u32).clamp(2, avail_w)
        };
    }

    let x = match options.camera_position {
        CameraOverlayPosition::TopRight | CameraOverlayPosition::BottomRight => {
            canvas_width.saturating_sub(margin + tile_w)
        }
        CameraOverlayPosition::TopLeft | CameraOverlayPosition::BottomLeft => margin,
    };
    let y = match options.camera_position {
        CameraOverlayPosition::BottomLeft | CameraOverlayPosition::BottomRight => {
            canvas_height.saturating_sub(margin + tile_h)
        }
        CameraOverlayPosition::TopLeft | CameraOverlayPosition::TopRight => margin,
    };

    CameraOverlayRect {
        x,
        y,
        width: tile_w,
        height: tile_h,
    }
}

/// Composites a BGRA camera frame into a BGRA output canvas with either rectangular
/// or antialiased circular masking.
#[allow(clippy::too_many_arguments)]
pub fn composite_camera_bgra(
    dst: &mut [u8],
    dst_width: u32,
    dst_height: u32,
    dst_stride: usize,
    src: &[u8],
    src_width: u32,
    src_height: u32,
    src_stride: usize,
    rect: CameraOverlayRect,
    shape: CameraOverlayShape,
) {
    if src_width == 0 || src_height == 0 || rect.width == 0 || rect.height == 0 {
        return;
    }
    let circular = shape == CameraOverlayShape::Circle;

    // Center-crop camera to a square for circular overlays so faces aren't stretched.
    let (crop_x, crop_y, crop_w, crop_h) = if circular {
        let side = src_width.min(src_height);
        ((src_width - side) / 2, (src_height - side) / 2, side, side)
    } else {
        (0, 0, src_width, src_height)
    };

    let center_x = (rect.width as f32) * 0.5;
    let center_y = (rect.height as f32) * 0.5;
    let radius = (rect.width.min(rect.height) as f32) * 0.5;
    let inner_r = (radius - 1.0).max(0.0);

    let max_y = rect.height.min(dst_height.saturating_sub(rect.y));
    let max_x = rect.width.min(dst_width.saturating_sub(rect.x));

    for dy in 0..max_y {
        let sy = crop_y + ((dy as u64 * crop_h as u64) / rect.height as u64) as u32;
        let src_row = (sy as usize) * src_stride;
        let dst_row = ((rect.y + dy) as usize) * dst_stride;

        for dx in 0..max_x {
            let alpha = if circular {
                let fx = (dx as f32 + 0.5) - center_x;
                let fy = (dy as f32 + 0.5) - center_y;
                let dist = (fx * fx + fy * fy).sqrt();
                if dist >= radius {
                    continue;
                } else if dist <= inner_r {
                    1.0f32
                } else {
                    let t = (radius - dist).clamp(0.0, 1.0);
                    t * t * (3.0 - 2.0 * t)
                }
            } else {
                1.0f32
            };

            let sx = crop_x + ((dx as u64 * crop_w as u64) / rect.width as u64) as u32;
            let s_off = src_row + (sx as usize) * 4;
            let d_off = dst_row + ((rect.x + dx) as usize) * 4;
            if s_off + 4 > src.len() || d_off + 4 > dst.len() {
                continue;
            }

            if alpha >= 0.999 {
                dst[d_off] = src[s_off];
                dst[d_off + 1] = src[s_off + 1];
                dst[d_off + 2] = src[s_off + 2];
                dst[d_off + 3] = 255;
            } else {
                let inv = 1.0 - alpha;
                dst[d_off] = (src[s_off] as f32 * alpha + dst[d_off] as f32 * inv).round() as u8;
                dst[d_off + 1] =
                    (src[s_off + 1] as f32 * alpha + dst[d_off + 1] as f32 * inv).round() as u8;
                dst[d_off + 2] =
                    (src[s_off + 2] as f32 * alpha + dst[d_off + 2] as f32 * inv).round() as u8;
                dst[d_off + 3] = 255;
            }
        }
    }
}

/// Blits a BGRA tile from a single display into the shared multi-display BGRA canvas.
#[allow(clippy::too_many_arguments)]
pub fn blit_bgra_tile(
    dst: &mut [u8],
    dst_width: u32,
    dst_height: u32,
    dst_stride: usize,
    src: &[u8],
    src_width: u32,
    src_height: u32,
    src_stride: usize,
    dest_x: u32,
    dest_y: u32,
) {
    let copy_w = src_width.min(dst_width.saturating_sub(dest_x)) as usize;
    let copy_h = src_height.min(dst_height.saturating_sub(dest_y)) as usize;
    let row_bytes = copy_w * 4;
    if row_bytes == 0 || copy_h == 0 {
        return;
    }
    for row in 0..copy_h {
        let s_off = row * src_stride;
        let d_off = (dest_y as usize + row) * dst_stride + (dest_x as usize) * 4;
        if s_off + row_bytes <= src.len() && d_off + row_bytes <= dst.len() {
            dst[d_off..d_off + row_bytes].copy_from_slice(&src[s_off..s_off + row_bytes]);
        }
    }
}

/// Blits an NV12 (`420v` bi-planar Y + interleaved CbCr) tile into a destination NV12 canvas.
#[allow(clippy::too_many_arguments)]
pub fn blit_nv12_tile(
    dst_y_plane: &mut [u8],
    dst_uv_plane: &mut [u8],
    dst_width: u32,
    dst_height: u32,
    dst_y_stride: usize,
    dst_uv_stride: usize,
    src_y_plane: &[u8],
    src_uv_plane: &[u8],
    src_width: u32,
    src_height: u32,
    src_y_stride: usize,
    src_uv_stride: usize,
    dest_x: u32,
    dest_y: u32,
) {
    let copy_w = src_width.min(dst_width.saturating_sub(dest_x)) as usize;
    let copy_h = src_height.min(dst_height.saturating_sub(dest_y)) as usize;
    if copy_w == 0 || copy_h == 0 {
        return;
    }

    for row in 0..copy_h {
        let s_off = row * src_y_stride;
        let d_off = (dest_y as usize + row) * dst_y_stride + dest_x as usize;
        if s_off + copy_w <= src_y_plane.len() && d_off + copy_w <= dst_y_plane.len() {
            dst_y_plane[d_off..d_off + copy_w].copy_from_slice(&src_y_plane[s_off..s_off + copy_w]);
        }
    }

    // Subsampled 4:2:0 chroma plane: 2 bytes (U, V) per 2x2 luma block.
    let uv_x = (dest_x as usize / 2) * 2;
    let uv_y = dest_y as usize / 2;
    let uv_row_bytes = (copy_w / 2) * 2;
    let uv_rows = copy_h / 2;
    for row in 0..uv_rows {
        let s_off = row * src_uv_stride;
        let d_off = (uv_y + row) * dst_uv_stride + uv_x;
        if s_off + uv_row_bytes <= src_uv_plane.len() && d_off + uv_row_bytes <= dst_uv_plane.len() {
            dst_uv_plane[d_off..d_off + uv_row_bytes]
                .copy_from_slice(&src_uv_plane[s_off..s_off + uv_row_bytes]);
        }
    }
}

/// Input PCM sample encoding from CoreAudio / ScreenCaptureKit / AVCapture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PcmSampleKind {
    Float32,
    Int16,
    Int32,
}

/// Description of an incoming linear PCM buffer before normalization to 48 kHz stereo `f32`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PcmFormatSpec {
    pub sample_rate: f64,
    pub channels: usize,
    pub sample_kind: PcmSampleKind,
    pub is_non_interleaved: bool,
}

/// Converts interleaved or planar PCM (`f32`/`i16`/`i32`, 1+ channels, any sample rate) into
/// interleaved 48 kHz stereo `f32` samples suitable for [`AudioMixer::write`].
///
/// For non-interleaved (planar) input, `planes` contains one byte slice per channel.
/// For interleaved input, `planes` contains a single byte slice with all channels interleaved.
pub fn convert_pcm_to_stereo_f32_48k(
    spec: PcmFormatSpec,
    planes: &[&[u8]],
    frame_count: usize,
) -> Vec<f32> {
    if frame_count == 0 || spec.channels == 0 || spec.sample_rate <= 0.0 || planes.is_empty() {
        return Vec::new();
    }

    let mut stereo_src = Vec::with_capacity(frame_count * 2);
    let bytes_per_sample = match spec.sample_kind {
        PcmSampleKind::Float32 | PcmSampleKind::Int32 => 4,
        PcmSampleKind::Int16 => 2,
    };

    let read_sample = |slice: &[u8], idx: usize| -> f32 {
        let off = idx * bytes_per_sample;
        if off + bytes_per_sample > slice.len() {
            return 0.0;
        }
        match spec.sample_kind {
            PcmSampleKind::Float32 => {
                f32::from_le_bytes(slice[off..off + 4].try_into().unwrap())
            }
            PcmSampleKind::Int16 => {
                i16::from_le_bytes(slice[off..off + 2].try_into().unwrap()) as f32 / 32768.0
            }
            PcmSampleKind::Int32 => {
                (i32::from_le_bytes(slice[off..off + 4].try_into().unwrap()) as f64 / 2147483648.0)
                    as f32
            }
        }
    };

    if spec.is_non_interleaved {
        let ch0 = planes[0];
        let ch1 = if spec.channels >= 2 && planes.len() >= 2 {
            planes[1]
        } else {
            planes[0]
        };
        for f in 0..frame_count {
            stereo_src.push(read_sample(ch0, f));
            stereo_src.push(read_sample(ch1, f));
        }
    } else {
        let buf = planes[0];
        let ch = spec.channels;
        for f in 0..frame_count {
            let base = f * ch;
            let l = read_sample(buf, base);
            let r = if ch >= 2 {
                read_sample(buf, base + 1)
            } else {
                l
            };
            stereo_src.push(l);
            stereo_src.push(r);
        }
    }

    let target_rate = AudioMixer::SAMPLE_RATE as f64;
    if (spec.sample_rate - target_rate).abs() < 1.0 {
        return stereo_src;
    }

    // Linearly resample when a microphone or output device runs at e.g. 44.1 kHz or 96 kHz.
    let out_frames = ((frame_count as f64) * target_rate / spec.sample_rate).round() as usize;
    if out_frames == 0 {
        return Vec::new();
    }
    let ratio = spec.sample_rate / target_rate;
    let mut out = Vec::with_capacity(out_frames * 2);
    for i in 0..out_frames {
        let pos = (i as f64) * ratio;
        let idx = (pos.floor() as usize).min(frame_count - 1);
        let next = (idx + 1).min(frame_count - 1);
        let frac = (pos - idx as f64) as f32;
        let l0 = stereo_src[idx * 2];
        let r0 = stereo_src[idx * 2 + 1];
        let l1 = stereo_src[next * 2];
        let r1 = stereo_src[next * 2 + 1];
        out.push(l0 + (l1 - l0) * frac);
        out.push(r0 + (r1 - r0) * frac);
    }
    out
}

fn excluded_windows_store() -> &'static Mutex<BTreeSet<u32>> {
    static STORE: OnceLock<Mutex<BTreeSet<u32>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(BTreeSet::new()))
}

/// Registers a macOS window number (`NSWindow.windowNumber` / `CGWindowID`) to exclude from
/// ScreenCaptureKit display captures via `exceptingWindows` / `excludingWindows`.
pub fn register_excluded_window(window_id: u64) {
    if let Ok(id) = u32::try_from(window_id)
        && id != 0
    {
        excluded_windows_store().lock().unwrap().insert(id);
    }
}

/// Unregisters a previously registered macOS window number.
pub fn unregister_excluded_window(window_id: u64) {
    if let Ok(id) = u32::try_from(window_id) {
        excluded_windows_store().lock().unwrap().remove(&id);
    }
}

/// Returns a sorted snapshot of all registered excluded macOS `CGWindowID`s.
pub fn excluded_window_ids() -> Vec<u32> {
    excluded_windows_store()
        .lock()
        .unwrap()
        .iter()
        .copied()
        .collect()
}

/// RAII guard that registers a window number on creation and unregisters it on drop.
pub struct ExcludedWindowGuard {
    window_id: u64,
}

impl ExcludedWindowGuard {
    pub fn new(window_id: u64) -> Self {
        register_excluded_window(window_id);
        Self { window_id }
    }
}

impl Drop for ExcludedWindowGuard {
    fn drop(&mut self) {
        unregister_excluded_window(self.window_id);
    }
}

/// A privacy-protected capture device a native recording asks macOS for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureMedia {
    Camera,
    Microphone,
}

impl CaptureMedia {
    /// The Info.plist key macOS needs before it asks the user (it quits an app that asks without one, #1792).
    pub const fn usage_description_key(self) -> &'static str {
        match self {
            Self::Camera => "NSCameraUsageDescription",
            Self::Microphone => "NSMicrophoneUsageDescription",
        }
    }

    /// The name of the device and of its page in System Settings > Privacy & Security.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Camera => "Camera",
            Self::Microphone => "Microphone",
        }
    }

    /// The message for a refused or unanswered permission.
    pub fn denied_message(self) -> String {
        let label = self.label();
        format!(
            "{label} access for ShareX is off. Turn it on in System Settings > Privacy & Security > {label}, \
             or turn {label} off in the screen recording settings."
        )
    }
}

/// `AVAuthorizationStatus` values from `<AVFoundation/AVCaptureDevice.h>`.
pub const AV_AUTHORIZATION_NOT_DETERMINED: isize = 0;
pub const AV_AUTHORIZATION_RESTRICTED: isize = 1;
pub const AV_AUTHORIZATION_DENIED: isize = 2;
pub const AV_AUTHORIZATION_AUTHORIZED: isize = 3;

/// What to do about a capture permission before a recording opens the device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaptureAccess {
    /// Granted: open the device.
    Granted,
    /// Not asked yet: ask with `requestAccessForMediaType:` and wait for the answer.
    Ask,
    /// Don't open the device: fail with this message instead of hanging (#1791) or being quit by macOS (#1792).
    Refuse(String),
}

/// Decides [`CaptureAccess`] from `AVCaptureDevice.authorizationStatusForMediaType:` (`status`), whether ShareX
/// runs from an app bundle, and whether that bundle's Info.plist has the device's usage description.
///
/// A bare executable has no Info.plist of its own; macOS asks on behalf of the app that started it (a terminal),
/// so the usage description only matters inside a bundle.
pub fn capture_access(
    media: CaptureMedia,
    status: isize,
    in_bundle: bool,
    has_usage_description: bool,
) -> CaptureAccess {
    match status {
        AV_AUTHORIZATION_AUTHORIZED => CaptureAccess::Granted,
        AV_AUTHORIZATION_DENIED | AV_AUTHORIZATION_RESTRICTED => {
            CaptureAccess::Refuse(media.denied_message())
        }
        _ if in_bundle && !has_usage_description => CaptureAccess::Refuse(format!(
            "ShareX can't ask for {} access: its Info.plist has no {}.",
            media.label(),
            media.usage_description_key()
        )),
        _ => CaptureAccess::Ask,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RecordingTarget;
    use std::path::PathBuf;

    #[test]
    fn capture_access_asks_once_and_refuses_instead_of_hanging() {
        use CaptureMedia::*;
        assert_eq!(
            capture_access(Microphone, AV_AUTHORIZATION_AUTHORIZED, true, true),
            CaptureAccess::Granted
        );
        // A grant needs no usage description to be used again.
        assert_eq!(
            capture_access(Camera, AV_AUTHORIZATION_AUTHORIZED, true, false),
            CaptureAccess::Granted
        );
        assert_eq!(
            capture_access(Microphone, AV_AUTHORIZATION_NOT_DETERMINED, true, true),
            CaptureAccess::Ask
        );
        assert_eq!(
            capture_access(Camera, AV_AUTHORIZATION_NOT_DETERMINED, false, false),
            CaptureAccess::Ask
        );
        // An unknown future status asks; macOS answers it.
        assert_eq!(capture_access(Camera, 7, true, true), CaptureAccess::Ask);

        for status in [AV_AUTHORIZATION_DENIED, AV_AUTHORIZATION_RESTRICTED] {
            let CaptureAccess::Refuse(msg) = capture_access(Microphone, status, true, true) else {
                panic!("status {status} must refuse");
            };
            assert!(msg.contains("Privacy & Security > Microphone"), "{msg}");
        }

        // In a bundle without the key, macOS would quit ShareX when it asks (#1792).
        let CaptureAccess::Refuse(msg) =
            capture_access(Camera, AV_AUTHORIZATION_NOT_DETERMINED, true, false)
        else {
            panic!("a bundle without NSCameraUsageDescription must not ask");
        };
        assert!(msg.contains("NSCameraUsageDescription"), "{msg}");
    }

    fn retina_primary() -> MacDisplayInfo {
        MacDisplayInfo {
            display_id: 1,
            bounds_points: PointRect::new(0.0, 0.0, 1440.0, 900.0),
            pixel_width: 2880,
            pixel_height: 1800,
        }
    }

    fn external_secondary() -> MacDisplayInfo {
        MacDisplayInfo {
            display_id: 2,
            bounds_points: PointRect::new(1440.0, 0.0, 1920.0, 1080.0),
            pixel_width: 1920,
            pixel_height: 1080,
        }
    }

    #[test]
    fn normalize_dimensions_aligns_mp4_even_and_preserves_gif_odd() {
        assert_eq!(normalize_output_dimensions(1921, 1081, false).unwrap(), (1920, 1080));
        assert_eq!(normalize_output_dimensions(1921, 1081, true).unwrap(), (1921, 1081));
        assert!(normalize_output_dimensions(1, 100, false).is_err());
        assert!(normalize_output_dimensions(1, 100, true).is_err());
    }

    #[test]
    fn single_retina_display_region_maps_pixels_to_local_points() {
        let displays = [retina_primary()];
        let target = PixelRect::new(200, 100, 1281, 721);
        let plan = plan_region_capture(target, &displays, false).unwrap();

        assert_eq!(plan.output_width, 1280);
        assert_eq!(plan.output_height, 720);
        assert!(!plan.is_multi_display());
        let crop = plan.crops[0];
        assert_eq!(crop.display_id, 1);
        assert_eq!(crop.capture_width, 1280);
        assert_eq!(crop.capture_height, 720);
        assert_eq!(crop.dest_x, 0);
        assert_eq!(crop.dest_y, 0);
        assert_eq!(crop.source_rect_points, PointRect::new(100.0, 50.0, 640.0, 360.0));
    }

    #[test]
    fn multi_display_region_splits_tiles_with_offsets() {
        let d1 = MacDisplayInfo {
            display_id: 10,
            bounds_points: PointRect::new(0.0, 0.0, 1920.0, 1080.0),
            pixel_width: 1920,
            pixel_height: 1080,
        };
        let d2 = MacDisplayInfo {
            display_id: 20,
            bounds_points: PointRect::new(1920.0, 0.0, 1920.0, 1080.0),
            pixel_width: 1920,
            pixel_height: 1080,
        };
        let target = PixelRect::new(1720, 100, 400, 300);
        let plan = plan_region_capture(target, &[d1, d2], false).unwrap();

        assert!(plan.is_multi_display());
        assert_eq!(plan.crops.len(), 2);
        assert_eq!(plan.crops[0].display_id, 10);
        assert_eq!(plan.crops[0].dest_x, 0);
        assert_eq!(plan.crops[0].capture_width, 200);
        assert_eq!(plan.crops[0].source_rect_points, PointRect::new(1720.0, 100.0, 200.0, 300.0));

        assert_eq!(plan.crops[1].display_id, 20);
        assert_eq!(plan.crops[1].dest_x, 200);
        assert_eq!(plan.crops[1].capture_width, 200);
        assert_eq!(plan.crops[1].source_rect_points, PointRect::new(0.0, 100.0, 200.0, 300.0));
    }

    #[test]
    fn retina_1920x1080_2x_region_maps_exact_points_and_backing_pixels() {
        // #1506: 1920x1080 logical points at 2x (3840x2160 backing pixels); user drags 300x200
        // points at (500, 350) points -> `sharex-region` emits (1000, 700, 600, 400) desktop pixels.
        let macbook_2x = MacDisplayInfo {
            display_id: 1,
            bounds_points: PointRect::new(0.0, 0.0, 1920.0, 1080.0),
            pixel_width: 3840,
            pixel_height: 2160,
        };
        let target = PixelRect::new(1000, 700, 600, 400);
        let plan = plan_region_capture(target, &[macbook_2x], false).unwrap();

        assert_eq!(plan.output_width, 600);
        assert_eq!(plan.output_height, 400);
        assert!(!plan.is_multi_display());
        assert_eq!(
            plan.crops[0],
            DisplayRegionCrop {
                display_id: 1,
                source_rect_points: PointRect::new(500.0, 350.0, 300.0, 200.0),
                capture_width: 600,
                capture_height: 400,
                dest_x: 0,
                dest_y: 0,
            }
        );
    }

    #[test]
    fn multi_monitor_retina_and_mixed_scale_regions_use_uniform_desktop_grid() {
        // Dual 1920x1080@2x Retina displays side by side: (0..1920) and (1920..3840) in points,
        // (0..3840) and (3840..7680) in desktop pixels.
        let left_2x = MacDisplayInfo {
            display_id: 1,
            bounds_points: PointRect::new(0.0, 0.0, 1920.0, 1080.0),
            pixel_width: 3840,
            pixel_height: 2160,
        };
        let right_2x = MacDisplayInfo {
            display_id: 2,
            bounds_points: PointRect::new(1920.0, 0.0, 1920.0, 1080.0),
            pixel_width: 3840,
            pixel_height: 2160,
        };

        // 300x200 pt region at (500, 350) local points on the right Retina display -> (2420, 350)
        // global points -> (4840, 700, 600, 400) desktop pixels.
        let on_right = plan_region_capture(
            PixelRect::new(4840, 700, 600, 400),
            &[left_2x, right_2x],
            false,
        )
        .unwrap();
        assert_eq!(on_right.output_width, 600);
        assert_eq!(on_right.output_height, 400);
        assert_eq!(on_right.crops.len(), 1);
        assert_eq!(on_right.crops[0].display_id, 2);
        assert_eq!(
            on_right.crops[0].source_rect_points,
            PointRect::new(500.0, 350.0, 300.0, 200.0)
        );

        // Straddling the seam: 300x200 pt at (1800, 350) global points -> (3600, 700, 600, 400).
        let spanning_2x = plan_region_capture(
            PixelRect::new(3600, 700, 600, 400),
            &[left_2x, right_2x],
            false,
        )
        .unwrap();
        assert!(spanning_2x.is_multi_display());
        assert_eq!(spanning_2x.crops.len(), 2);
        assert_eq!(
            spanning_2x.crops[0],
            DisplayRegionCrop {
                display_id: 1,
                source_rect_points: PointRect::new(1800.0, 350.0, 120.0, 200.0),
                capture_width: 240,
                capture_height: 400,
                dest_x: 0,
                dest_y: 0,
            }
        );
        assert_eq!(
            spanning_2x.crops[1],
            DisplayRegionCrop {
                display_id: 2,
                source_rect_points: PointRect::new(0.0, 350.0, 180.0, 200.0),
                capture_width: 360,
                capture_height: 400,
                dest_x: 240,
                dest_y: 0,
            }
        );

        // Mixed-scale: 1440x900@2x primary (desktop 0..2880) + 1920x1080@1x secondary at x=1440 pt
        // (desktop 2880..6720 under max_scale=2.0). A 300x200 pt region at (1540, 100) global pt
        // -> (3080, 200, 600, 400) desktop px must map cleanly to (100, 100, 300, 200) local pt
        // on the secondary display without overlapping the primary display.
        let mixed = [retina_primary(), external_secondary()];
        let on_secondary_1x =
            plan_region_capture(PixelRect::new(3080, 200, 600, 400), &mixed, false).unwrap();
        assert_eq!(on_secondary_1x.output_width, 600);
        assert_eq!(on_secondary_1x.output_height, 400);
        assert_eq!(on_secondary_1x.crops.len(), 1);
        assert_eq!(
            on_secondary_1x.crops[0],
            DisplayRegionCrop {
                display_id: 2,
                source_rect_points: PointRect::new(100.0, 100.0, 300.0, 200.0),
                capture_width: 600,
                capture_height: 400,
                dest_x: 0,
                dest_y: 0,
            }
        );
    }

    #[test]
    fn non_intersecting_region_returns_error() {
        let err = plan_region_capture(
            PixelRect::new(10_000, 10_000, 100, 100),
            &[retina_primary(), external_secondary()],
            false,
        );
        assert!(err.is_err());
    }

    #[test]
    fn stream_config_selects_pixel_format_and_macos15_mic() {
        let mut opts = RecordingOptions {
            output_path: PathBuf::from("clip.mp4"),
            target: RecordingTarget::Region(PixelRect::new(0, 0, 1280, 720)),
            frames_per_second: 60,
            include_cursor: false,
            hdr_tone_mapping: true,
            capture_system_audio: true,
            capture_microphone: true,
            ..RecordingOptions::default()
        };

        let mac14 = MacOsVersion::new(14, 5, 0);
        let plan14 = build_stream_config_plan(&opts, 1280, 720, None, false, true, mac14);
        assert_eq!(plan14.pixel_format, PIXEL_FORMAT_420V);
        assert_eq!(plan14.frame_interval_timescale, 60);
        assert!(!plan14.shows_cursor);
        assert!(plan14.hdr_tone_mapping);
        assert!(plan14.captures_audio);
        assert!(!plan14.capture_microphone_via_sck);

        let mac15 = MacOsVersion::new(15, 0, 0);
        let plan15 = build_stream_config_plan(&opts, 1280, 720, None, true, true, mac15);
        assert_eq!(plan15.pixel_format, PIXEL_FORMAT_BGRA);
        assert!(plan15.capture_microphone_via_sck);

        opts.output_path = PathBuf::from("clip.gif");
        let plan_gif = build_stream_config_plan(&opts, 640, 480, None, false, true, mac15);
        assert_eq!(plan_gif.pixel_format, PIXEL_FORMAT_BGRA);
        assert!(!plan_gif.captures_audio);
        assert!(!plan_gif.capture_microphone_via_sck);
    }

    #[test]
    fn camera_overlay_bounds_and_circle_compositing() {
        let cam = CameraCaptureInfo {
            name: "FaceTime HD".into(),
            width: 1280,
            height: 720,
            frames_per_second: 30.0,
            pixel_format: "BGRA".into(),
        };
        let opts = RecordingOptions {
            output_path: PathBuf::from("out.mp4"),
            camera_position: CameraOverlayPosition::BottomRight,
            camera_shape: CameraOverlayShape::Circle,
            camera_width_percent: 25,
            camera_margin: 10,
            ..RecordingOptions::default()
        };
        let rect = compute_camera_overlay_rect(&opts, &cam, 400, 300);
        assert_eq!(rect, CameraOverlayRect { x: 290, y: 190, width: 100, height: 100 });

        // Composite solid green camera over solid black canvas with circle mask.
        let mut canvas = vec![0u8; 40 * 40 * 4];
        let mut cam_buf = vec![0u8; 20 * 10 * 4];
        for px in cam_buf.as_chunks_mut::<4>().0 {
            px[0] = 0;
            px[1] = 255;
            px[2] = 0;
            px[3] = 255;
        }
        let small_rect = CameraOverlayRect { x: 10, y: 10, width: 20, height: 20 };
        composite_camera_bgra(
            &mut canvas,
            40,
            40,
            40 * 4,
            &cam_buf,
            20,
            10,
            20 * 4,
            small_rect,
            CameraOverlayShape::Circle,
        );

        // Center of circle (20, 20) must be green; corner of bounding box (10, 10) must stay black.
        let center_off = (20 * 40 + 20) * 4;
        assert_eq!(&canvas[center_off..center_off + 4], &[0, 255, 0, 255]);
        let corner_off = (10 * 40 + 10) * 4;
        assert_eq!(&canvas[corner_off..corner_off + 3], &[0, 0, 0]);
    }

    #[test]
    fn pcm_conversion_handles_planar_mono_and_resampling() {
        // 1. Planar stereo f32 at 48 kHz
        let l: Vec<u8> = [0.25f32, 0.5f32].iter().flat_map(|v| v.to_le_bytes()).collect();
        let r: Vec<u8> = [-0.25f32, -0.5f32].iter().flat_map(|v| v.to_le_bytes()).collect();
        let out = convert_pcm_to_stereo_f32_48k(
            PcmFormatSpec {
                sample_rate: 48_000.0,
                channels: 2,
                sample_kind: PcmSampleKind::Float32,
                is_non_interleaved: true,
            },
            &[&l, &r],
            2,
        );
        assert_eq!(out, vec![0.25, -0.25, 0.5, -0.5]);

        // 2. Interleaved mono i16 at 24 kHz -> 48 kHz stereo (doubles frame count)
        let mono: Vec<u8> = [16384i16; 10].iter().flat_map(|v| v.to_le_bytes()).collect();
        let resampled = convert_pcm_to_stereo_f32_48k(
            PcmFormatSpec {
                sample_rate: 24_000.0,
                channels: 1,
                sample_kind: PcmSampleKind::Int16,
                is_non_interleaved: false,
            },
            &[&mono],
            10,
        );
        assert_eq!(resampled.len(), 20 * 2);
        assert!(resampled.iter().all(|&s| (s - 0.5).abs() < 1e-4));
    }

    #[test]
    fn excluded_window_registry_and_guard() {
        let id = 0x5A5A_1234u64;
        {
            let _guard = ExcludedWindowGuard::new(id);
            assert!(excluded_window_ids().contains(&(id as u32)));
        }
        assert!(!excluded_window_ids().contains(&(id as u32)));
    }

    #[test]
    fn nv12_tile_blit_copies_luma_and_chroma_planes() {
        let mut dst_y = vec![0u8; 8 * 4];
        let mut dst_uv = vec![0u8; 8 * 2];
        let src_y = vec![0xA0u8; 4 * 4];
        let src_uv = vec![0x7Fu8; 4 * 2];

        blit_nv12_tile(
            &mut dst_y, &mut dst_uv, 8, 4, 8, 8, &src_y, &src_uv, 4, 4, 4, 4, 4, 0,
        );

        // Left half stays 0, right half has luma 0xA0 and chroma 0x7F.
        assert_eq!(&dst_y[0..4], &[0, 0, 0, 0]);
        assert_eq!(&dst_y[4..8], &[0xA0, 0xA0, 0xA0, 0xA0]);
        assert_eq!(&dst_uv[0..4], &[0, 0, 0, 0]);
        assert_eq!(&dst_uv[4..8], &[0x7F, 0x7F, 0x7F, 0x7F]);
    }
}
