//! Platform-independent Windows screen recorder math, layout, tiling, and format negotiation.
//!
//! Kept free of Win32/WinRT imports so every geometry, HDR, camera PiP, audio, and encoder
//! ladder invariant runs in unit tests on both Linux and Windows CI.

use crate::PixelRect;
use anyhow::{Result, bail};
use sharex_core::enums::ScreenRecordVideoEncoder;
use std::collections::HashSet;

pub const MAX_D3D11_TEXTURE_DIM: u32 = 16_384;

/// What an encoder takes: its largest frame, by side and by area, and how many pixels a second.
#[derive(Clone, Copy, Debug)]
pub struct EncoderLimits {
    pub max_width: u32,
    pub max_height: u32,
    pub max_pixels: u64,
    pub max_pixels_per_second: u64,
}

impl EncoderLimits {
    /// H.264 Level 5.2: MaxFS (36,864 macroblocks) and MaxMBPS.
    pub const H264: Self = Self::h264_within(4096, 2304);

    /// HEVC Level 6.2: MaxLumaPS and MaxLumaSR.
    pub const HEVC: Self = Self {
        max_width: 8192,
        max_height: 4352,
        max_pixels: 8192 * 4352,
        max_pixels_per_second: 4_278_190_080,
    };

    /// [`Self::H264`] with a smaller frame.
    const fn h264_within(max_width: u32, max_height: u32) -> Self {
        Self {
            max_width,
            max_height,
            max_pixels: max_width as u64 * max_height as u64,
            max_pixels_per_second: 2_073_600 * 256,
        }
    }

    fn max_pixels_at(self, fps: u32) -> u64 {
        self.max_pixels.min(self.max_pixels_per_second / fps.max(1) as u64)
    }

    /// Downscales to these limits while preserving aspect ratio, to multiples of `alignment`.
    pub fn fit_size(self, width: u32, height: u32, fps: u32, alignment: u32) -> (u32, u32) {
        let alignment = alignment.max(2);
        let max_pixels = self.max_pixels_at(fps);
        let area = (width.max(1) as u64) * (height.max(1) as u64);
        let scale = 1.0_f64
            .min(self.max_width as f64 / width.max(1) as f64)
            .min(self.max_height as f64 / height.max(1) as f64)
            .min((max_pixels as f64 / area as f64).sqrt());
        if scale >= 1.0 && width.is_multiple_of(alignment) && height.is_multiple_of(alignment) {
            return (width, height);
        }
        let mask = !(alignment - 1);
        let mut fitted_w = (((width as f64 * scale) as u32) & mask).max(alignment);
        let mut fitted_h = (((height as f64 * scale) as u32) & mask).max(alignment);
        while (fitted_w as u64) * (fitted_h as u64) > max_pixels && (fitted_w > alignment || fitted_h > alignment) {
            if fitted_w >= fitted_h && fitted_w > alignment {
                fitted_w -= alignment;
            } else if fitted_h > alignment {
                fitted_h -= alignment;
            }
        }
        (fitted_w, fitted_h)
    }

    /// Pads tiny regions to hardware minimums and rounds up to 16-pixel macroblock alignment within these limits.
    pub fn align_and_pad(self, width: u32, height: u32, fps: u32) -> (u32, u32) {
        let aligned = |size: u32, max: u32, min: u32| (size.saturating_add(15).min(max) & !15).max(min);
        let width = aligned(width, self.max_width, MIN_ENCODER_WIDTH);
        let height = aligned(height, self.max_height, MIN_ENCODER_HEIGHT);
        if (width as u64) * (height as u64) <= self.max_pixels_at(fps) {
            return (width, height);
        }
        let (width, height) = self.fit_size(width, height, fps, 16);
        (width.max(MIN_ENCODER_WIDTH), height.max(MIN_ENCODER_HEIGHT))
    }
}

/// Multiple of 16; satisfies NVENC (145), AMD AMF (128), Intel QSV, and MS H.264 minimums.
pub const MIN_ENCODER_WIDTH: u32 = 160;
/// Multiple of 16; satisfies AMD AMF (128), NVENC, Intel QSV, and MS H.264 minimums.
pub const MIN_ENCODER_HEIGHT: u32 = 128;

pub const HIGH_COMPATIBILITY_BITRATE: u32 = 50_000_000;
pub const COMPATIBILITY_BITRATE: u32 = 20_000_000;
pub const BASELINE_COMPATIBILITY_BITRATE: u32 = 10_000_000;

pub const SCRGB_NITS: f32 = 80.0;
pub const DEFAULT_HDR_PEAK_NITS: f32 = 1000.0;

pub const HNS_PER_SECOND: i64 = 10_000_000;
pub const NS_PER_HNS: i64 = 100;

/// One way to write a Windows recording's file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriterStep {
    /// Windows' Media Foundation, with pictures that stay on the graphics card.
    MediaFoundation { require_hardware: bool },
    /// The encoder of FFmpeg's that this names, with pictures that stay on the graphics card where it is the encoder's own.
    FFmpeg(ScreenRecordVideoEncoder),
    /// What works without a graphics card: a GIF, and for an MP4 FFmpeg's software H.264 at a bit rate.
    Processor,
}

/// What Windows can record with, as far as it is known before anything is opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriterChances<'a> {
    /// The maker of the graphics adapter that shows what is recorded.
    pub vendor: u32,
    /// The makers of all graphics adapters.
    pub vendors: &'a [u32],
    /// Whether that adapter converts pictures for encoders, which Media Foundation's recording needs.
    pub has_video: bool,
}

/// What to try for a recording of `width` by `height`, in order. The first that works records.
///
/// A chosen encoder is the only one. `Automatic` starts with the one of the adapter that shows what is recorded, by its
/// maker's own interface, then takes Media Foundation, then the other adapters, and the processor last. Encoders whose maker
/// has no adapter here are left out.
pub fn writer_steps(is_gif: bool, encoder: ScreenRecordVideoEncoder, require_hardware: bool, (width, height): (u32, u32), chances: WriterChances) -> Vec<WriterStep> {
    use ScreenRecordVideoEncoder::{FFmpegAmfH264, FFmpegNvencH264, FFmpegQuickSyncH264};
    use crate::sys::{AMD, INTEL, NVIDIA};
    if is_gif {
        return vec![WriterStep::Processor];
    }
    if encoder.is_media_foundation() && chances.has_video {
        return vec![WriterStep::MediaFoundation { require_hardware }];
    }
    if encoder != ScreenRecordVideoEncoder::Automatic {
        return vec![WriterStep::FFmpeg(encoder)];
    }
    let ffmpeg = [(NVIDIA, FFmpegNvencH264), (INTEL, FFmpegQuickSyncH264), (AMD, FFmpegAmfH264)];
    let here = ffmpeg.into_iter().filter(|(vendor, _)| chances.vendors.contains(vendor));
    let (own, others): (Vec<_>, Vec<_>) = here.partition(|(vendor, _)| *vendor == chances.vendor);
    let steps = |list: Vec<(u32, ScreenRecordVideoEncoder)>| list.into_iter().map(|(_, encoder)| WriterStep::FFmpeg(encoder));
    let mut order: Vec<WriterStep> = steps(own).collect();
    // Hardware encoders of Media Foundation get black bars around a region that is too small for them. The processor needs none.
    let small = width < MIN_ENCODER_WIDTH || height < MIN_ENCODER_HEIGHT;
    if chances.has_video && (require_hardware || !small) {
        order.push(WriterStep::MediaFoundation { require_hardware: true });
    }
    order.extend(steps(others));
    if !require_hardware {
        order.push(WriterStep::Processor);
        if chances.has_video {
            // Without FFmpeg's libraries Windows still has an encoder of its own.
            order.push(WriterStep::MediaFoundation { require_hardware: false });
        }
    }
    order
}

/// Gives the first of `steps` that `open` can, or an error that says why none could.
pub fn first_that_opens<T>(steps: &[WriterStep], mut open: impl FnMut(WriterStep) -> Result<T>) -> Result<T> {
    let mut failures = Vec::new();
    for &step in steps {
        match open(step) {
            Ok(opened) => return Ok(opened),
            // The one reason there is, as it is.
            Err(err) if steps.len() == 1 => return Err(err),
            Err(err) => {
                let name = match step {
                    WriterStep::MediaFoundation { .. } => "Media Foundation",
                    WriterStep::FFmpeg(encoder) => encoder.name(),
                    WriterStep::Processor => "Software H.264",
                };
                log::info!("{name} cannot record this: {err:#}");
                failures.push(format!("{name}: {err:#}"));
            }
        }
    }
    let hardware_only = !steps.contains(&WriterStep::Processor);
    let advice = if hardware_only { " Disable \"Require hardware video encoding\" to allow software encoding." } else { "" };
    let detail = if failures.is_empty() { "none was found".to_owned() } else { failures.join("; ") };
    bail!("No working video encoder is available ({detail}).{advice}")
}

/// Clamps dimensions to even values for YUV 4:2:0 (NV12) MP4 encoding, or preserves exact pixels for GIF.
pub fn effective_output_size(width: u32, height: u32, is_gif: bool) -> Result<(u32, u32)> {
    let (w, h) = if is_gif {
        (width, height)
    } else {
        (width & !1, height & !1)
    };
    if w < 2 || h < 2 {
        bail!("The capture target has no capturable content ({width} x {height}).");
    }
    if w > MAX_D3D11_TEXTURE_DIM || h > MAX_D3D11_TEXTURE_DIM {
        bail!("The capture region ({w} x {h}) exceeds D3D11 texture limits.");
    }
    Ok((w, h))
}

/// A desktop monitor rectangle and opaque OS handle (`HMONITOR` cast to `isize`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonitorRect {
    pub handle: isize,
    pub bounds: PixelRect,
}

/// Crop source rect (monitor-local pixels) and destination origin (canvas-local pixels) for one monitor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonitorTile {
    pub monitor: isize,
    pub source: PixelRect,
    pub dest_x: u32,
    pub dest_y: u32,
}

/// Intersects a desktop `region` against enumerated monitors, returning the per-monitor GPU stitching tiles.
pub fn compute_monitor_tiles(
    region: PixelRect,
    is_gif: bool,
    monitors: &[MonitorRect],
) -> Result<(Vec<MonitorTile>, u32, u32)> {
    let (width, height) = effective_output_size(region.width, region.height, is_gif)?;
    let clamped = PixelRect::new(region.x, region.y, width, height);
    let mut tiles = Vec::new();
    for m in monitors {
        let left = clamped.x.max(m.bounds.x);
        let top = clamped.y.max(m.bounds.y);
        let right = clamped.right().min(m.bounds.right());
        let bottom = clamped.bottom().min(m.bounds.bottom());
        if right <= left || bottom <= top {
            continue;
        }
        let tile_w = (right - left) as u32;
        let tile_h = (bottom - top) as u32;
        tiles.push(MonitorTile {
            monitor: m.handle,
            source: PixelRect::new(left - m.bounds.x, top - m.bounds.y, tile_w, tile_h),
            dest_x: (left - clamped.x) as u32,
            dest_y: (top - clamped.y) as u32,
        });
    }
    if tiles.is_empty() {
        bail!("The capture region does not intersect a display.");
    }
    Ok((tiles, width, height))
}

/// Picks the monitor handle whose graphics adapter should be probed for `target`, matching capture
/// selection (`compute_monitor_tiles`) for regions and falling back to the primary monitor (at the
/// origin) or the first enumerated monitor.
pub fn select_probe_monitor(target: crate::RecordingTarget, monitors: &[MonitorRect]) -> Option<isize> {
    if let crate::RecordingTarget::Region(region) = target
        && let Ok((tiles, _, _)) = compute_monitor_tiles(region, false, monitors)
        && let Some(first) = tiles.first()
    {
        return Some(first.monitor);
    }
    monitors
        .iter()
        .find(|m| m.bounds.x == 0 && m.bounds.y == 0)
        .or_else(|| monitors.first())
        .map(|m| m.handle)
}

/// Display HDR color metadata used by the FP16 scRGB -> SDR sRGB tone mapper.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MonitorColorInfo {
    pub is_hdr: bool,
    /// SDR white in scRGB units (`1.0 = 80 nits`), from the Windows "SDR content brightness" setting.
    pub sdr_white_scale: f32,
    /// Peak luminance reported by the display in nits.
    pub peak_nits: f32,
}

impl MonitorColorInfo {
    pub const SDR: Self = Self {
        is_hdr: false,
        sdr_white_scale: 1.0,
        peak_nits: SCRGB_NITS,
    };

    /// Display peak relative to SDR white: highlight headroom compressed by the tone mapper.
    pub fn relative_peak(self) -> f32 {
        (self.peak_nits / (SCRGB_NITS * self.sdr_white_scale)).clamp(1.25, 125.0)
    }

    pub fn from_dxgi(max_luminance: f32, sdr_white_scale: f32) -> Self {
        let peak = if max_luminance.is_finite() && max_luminance >= SCRGB_NITS {
            max_luminance
        } else {
            DEFAULT_HDR_PEAK_NITS
        };
        let scale = if sdr_white_scale.is_finite() {
            sdr_white_scale.clamp(1.0, 125.0)
        } else {
            1.0
        };
        Self {
            is_hdr: true,
            sdr_white_scale: scale,
            peak_nits: peak,
        }
    }
}

/// Converts `DISPLAYCONFIG_SDR_WHITE_LEVEL.SDRWhiteLevel` (thousandths of 80 nits) into an scRGB multiplier.
pub fn sdr_white_scale_from_milli(sdr_white_level: u32) -> f32 {
    if sdr_white_level == 0 {
        1.0
    } else {
        (sdr_white_level as f32 / 1000.0).clamp(1.0, 125.0)
    }
}

/// Packs `D3D11_VIDEO_PROCESSOR_COLOR_SPACE` C bitfields into its raw `u32` representation:
/// - bit 0: `Usage` (0 = playback)
/// - bit 1: `RGB_Range` (0 = full 0..255, 1 = limited 16..235)
/// - bit 2: `YCbCr_Matrix` (0 = BT.601, 1 = BT.709)
/// - bit 3: `YCbCr_xvYCC` (0 = conventional)
/// - bits 4..5: `Nominal_Range` (0 = undefined, 1 = 16..235, 2 = 0..255)
pub const fn video_processor_color_space_bits(
    rgb_range: u32,
    ycbcr_matrix: u32,
    nominal_range: u32,
) -> u32 {
    ((rgb_range & 1) << 1) | ((ycbcr_matrix & 1) << 2) | ((nominal_range & 3) << 4)
}

/// Lower-is-better score matching `CameraCapture.cs` for selecting the closest camera mode.
pub fn score_camera_mode(
    width: u32,
    height: u32,
    fps: f64,
    is_raw: bool,
    requested_width: u32,
    requested_height: u32,
    requested_fps: u32,
) -> f64 {
    let area_ratio = ((width as f64) * (height as f64))
        / (((requested_width.max(1)) as f64) * ((requested_height.max(1)) as f64));
    let aspect_diff = ((width as f64) / (height.max(1) as f64)
        - (requested_width as f64) / (requested_height.max(1) as f64))
    .abs();
    let req_fps = requested_fps.max(1) as f64;
    let fps_diff = (fps - req_fps).abs() / req_fps;
    let over_fps_penalty = if fps > req_fps { 1.0 } else { 0.0 };
    let compressed_penalty = if is_raw { 0.0 } else { 0.25 };
    area_ratio.ln().abs() * 2.0 + aspect_diff + fps_diff + over_fps_penalty + compressed_penalty
}

/// Computes the chroma-aligned centered square crop for circular camera overlays (`CameraOverlay.cs`).
pub fn compute_camera_source_rect(
    cam_width: u32,
    cam_height: u32,
    circular: bool,
    align_x: u32,
    align_y: u32,
) -> PixelRect {
    if !circular {
        return PixelRect::new(0, 0, cam_width, cam_height);
    }
    let ax = align_x.max(1);
    let ay = align_y.max(1);
    let mut side = cam_width.min(cam_height);
    if ax > 1 || ay > 1 {
        let mask = !(ax.max(ay) - 1);
        side &= mask;
    }
    let mut left = (cam_width - side) / 2;
    let mut top = (cam_height - side) / 2;
    if ax > 1 {
        left &= !(ax - 1);
    }
    if ay > 1 {
        top &= !(ay - 1);
    }
    PixelRect::new(left as i32, top as i32, side, side)
}

/// Computes the centered/aspect-preserving destination rect inside NV12 encoder output (`GpuVideoProcessor.ComputeDestRect`).
pub fn compute_video_dest_rect(
    source_width: u32,
    source_height: u32,
    output_width: u32,
    output_height: u32,
) -> (i32, i32, i32, i32) {
    if output_width == source_width && output_height == source_height {
        return (0, 0, output_width as i32, output_height as i32);
    }
    if output_width >= source_width && output_height >= source_height {
        let left = ((output_width - source_width) / 2) & !1;
        let top = ((output_height - source_height) / 2) & !1;
        return (
            left as i32,
            top as i32,
            (left + source_width) as i32,
            (top + source_height) as i32,
        );
    }
    let scale = (output_width as f64 / source_width.max(1) as f64)
        .min(output_height as f64 / source_height.max(1) as f64);
    let scaled_w = (((source_width as f64 * scale).round() as u32) & !1).clamp(2, output_width);
    let scaled_h = (((source_height as f64 * scale).round() as u32) & !1).clamp(2, output_height);
    let dest_left = ((output_width - scaled_w) / 2) & !1;
    let dest_top = ((output_height - scaled_h) / 2) & !1;
    (
        dest_left as i32,
        dest_top as i32,
        (dest_left + scaled_w) as i32,
        (dest_top + scaled_h) as i32,
    )
}

/// Maps a canvas-space camera overlay rect into the encoder destination rect (`GpuVideoProcessor.Convert`).
pub fn map_overlay_to_dest_rect(
    overlay: PixelRect,
    canvas_width: u32,
    canvas_height: u32,
    dest_rect: (i32, i32, i32, i32),
) -> (i32, i32, i32, i32) {
    let dest_w = (dest_rect.2 - dest_rect.0) as i64;
    let dest_h = (dest_rect.3 - dest_rect.1) as i64;
    let cw = canvas_width.max(1) as i64;
    let ch = canvas_height.max(1) as i64;
    let left = dest_rect.0 + ((overlay.x as i64 * dest_w) / cw) as i32;
    let top = dest_rect.1 + ((overlay.y as i64 * dest_h) / ch) as i32;
    let right = dest_rect.0 + ((overlay.right() as i64 * dest_w) / cw) as i32;
    let bottom = dest_rect.1 + ((overlay.bottom() as i64 * dest_h) / ch) as i32;
    (left, top, right, bottom)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EncoderCodec {
    H264,
    Hevc,
}

impl EncoderCodec {
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::Hevc => "HEVC",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EncoderAttempt {
    pub codec: EncoderCodec,
    pub width: u32,
    pub height: u32,
    pub frames_per_second: u32,
    pub video_bitrate: u32,
    pub full_media_type: bool,
    pub enable_hardware_transforms: bool,
}

/// Whether the encoder named `encoder` can encode this size. Windows' own ("Microsoft AVC DX12 Encoder HMFT"), which
/// stands in where the graphics card's refuses a size as too small, takes the format and then fails on the first frame.
pub fn encoder_takes_size(encoder: &str, width: u32, height: u32) -> bool {
    !encoder.contains("DX12") || (width >= MIN_ENCODER_WIDTH && height >= MIN_ENCODER_HEIGHT)
}

/// Builds the ordered Media Foundation H.264/HEVC negotiation ladder (`MediaFoundationWriter.BuildAttempts`), of only one
/// of the two when it was `chosen`.
pub fn build_encoder_attempts(
    width: u32,
    height: u32,
    fps: u32,
    bitrate: u32,
    require_hardware_encoder: bool,
    chosen: Option<EncoderCodec>,
) -> Vec<EncoderAttempt> {
    if chosen == Some(EncoderCodec::Hevc) {
        return build_hevc_attempts(width, height, fps, bitrate, require_hardware_encoder);
    }
    let mut attempts = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |codec: EncoderCodec,
                   w: u32,
                   h: u32,
                   rate: u32,
                   bps: u32,
                   full_media_type: bool,
                   enable_hardware_transforms: bool| {
        let candidate = EncoderAttempt {
            codec,
            width: w,
            height: h,
            frames_per_second: rate,
            video_bitrate: bps,
            full_media_type,
            enable_hardware_transforms,
        };
        if chosen.is_none_or(|chosen| chosen == codec) && seen.insert(candidate) {
            attempts.push(candidate);
        }
    };

    let h264 = EncoderLimits::H264;
    let (h264_w, h264_h) = h264.fit_size(width, height, fps, 2);
    let exceeds_h264 = h264_w != width || h264_h != height;

    // 1. Exceeds H.264 Level 5.2: try HEVC at full resolution/FPS first.
    if exceeds_h264 {
        let (hevc_w, hevc_h) = EncoderLimits::HEVC.fit_size(width, height, fps, 2);
        add(EncoderCodec::Hevc, hevc_w, hevc_h, fps, bitrate, true, true);
        add(EncoderCodec::Hevc, hevc_w, hevc_h, fps, bitrate, false, true);
    }

    // 2. Primary H.264 attempt, then minimal media type without profile/colorimetry attributes.
    add(EncoderCodec::H264, h264_w, h264_h, fps, bitrate, true, true);
    add(EncoderCodec::H264, h264_w, h264_h, fps, bitrate, false, true);

    // 3. A region under the hardware minimums: Windows' software encoder takes it as it is, without black bars.
    if !require_hardware_encoder && (h264_w < MIN_ENCODER_WIDTH || h264_h < MIN_ENCODER_HEIGHT) {
        add(EncoderCodec::H264, h264_w, h264_h, fps, bitrate, true, false);
    }

    // Else pad small regions to hardware minimums (160x128) and align to 16-pixel macroblock boundaries.
    let (aligned_w, aligned_h) = h264.align_and_pad(h264_w, h264_h, fps);
    add(EncoderCodec::H264, aligned_w, aligned_h, fps, bitrate, true, true);
    add(EncoderCodec::H264, aligned_w, aligned_h, fps, bitrate, false, true);

    // 4. High-res/high-FPS captures fitting Level 5.2 on paper: try HEVC before degrading.
    if !exceeds_h264
        && (width > 1920 || height > 1088 || fps > 60)
        && width >= MIN_ENCODER_WIDTH
        && height >= MIN_ENCODER_HEIGHT
    {
        add(EncoderCodec::Hevc, width, height, fps, bitrate, true, true);
        add(EncoderCodec::Hevc, width, height, fps, bitrate, false, true);
    }

    // 5. Clamp high bitrates exceeding hardware/level limits.
    let high_compat = bitrate.min(HIGH_COMPATIBILITY_BITRATE);
    if high_compat < bitrate {
        add(EncoderCodec::H264, h264_w, h264_h, fps, high_compat, false, true);
        add(EncoderCodec::H264, aligned_w, aligned_h, fps, high_compat, false, true);
    }
    let compat = bitrate.min(COMPATIBILITY_BITRATE);
    if compat < high_compat {
        add(EncoderCodec::H264, h264_w, h264_h, fps, compat, false, true);
        add(EncoderCodec::H264, aligned_w, aligned_h, fps, compat, false, true);
    }

    // 6. Cap FPS at 60 for encoders rejecting >60 FPS.
    if fps > 60 {
        let (w60, h60) = h264.fit_size(width, height, 60, 2);
        let (aw60, ah60) = h264.align_and_pad(w60, h60, 60);
        add(EncoderCodec::H264, w60, h60, 60, compat, true, true);
        add(EncoderCodec::H264, aw60, ah60, 60, compat, false, true);
    }

    // 7. Step down to 4K UHD (3840x2160) and 1080p (1920x1088).
    let fallback_fps = fps.min(60);
    let padded_within = |limits: EncoderLimits, rate: u32| {
        let (w, h) = limits.fit_size(width, height, rate, 2);
        limits.align_and_pad(w, h, rate)
    };
    let full_hd = EncoderLimits::h264_within(1920, 1088);
    let baseline = bitrate.min(BASELINE_COMPATIBILITY_BITRATE);
    for limits in [EncoderLimits::h264_within(3840, 2160), full_hd] {
        let (w, h) = padded_within(limits, fallback_fps);
        add(EncoderCodec::H264, w, h, fallback_fps, compat, false, true);
    }
    if fallback_fps > 30 {
        let (w, h) = padded_within(full_hd, 30);
        add(EncoderCodec::H264, w, h, 30, baseline, false, true);
    }

    // 8. Software H.264 MFT fallback ONLY when `!require_hardware_encoder`.
    if !require_hardware_encoder {
        let (w, h) = h264.fit_size(width, height, fallback_fps, 2);
        add(EncoderCodec::H264, w, h, fallback_fps, compat, true, false);
        let (w, h) = h264.align_and_pad(w, h, fallback_fps);
        add(EncoderCodec::H264, w, h, fallback_fps, compat, false, false);

        let fps30 = fps.min(30);
        let (w, h) = padded_within(full_hd, fps30);
        add(EncoderCodec::H264, w, h, fps30, baseline, false, false);
    }

    attempts
}

/// The ladder of a chosen HEVC encoder: as asked for, then larger for encoders that refuse small sizes, then with less to
/// do. Nothing in it is H.264.
fn build_hevc_attempts(width: u32, height: u32, fps: u32, bitrate: u32, require_hardware_encoder: bool) -> Vec<EncoderAttempt> {
    let limits = EncoderLimits::HEVC;
    let mut attempts = Vec::new();
    let mut add = |(width, height): (u32, u32), frames_per_second: u32, video_bitrate: u32, hardware: bool| {
        for full_media_type in [true, false] {
            let candidate = EncoderAttempt {
                codec: EncoderCodec::Hevc,
                width,
                height,
                frames_per_second,
                video_bitrate,
                full_media_type,
                enable_hardware_transforms: hardware,
            };
            if !attempts.contains(&candidate) {
                attempts.push(candidate);
            }
        }
    };
    let fitted = |rate: u32| limits.fit_size(width, height, rate, 2);
    let padded = |rate: u32| {
        let (w, h) = fitted(rate);
        limits.align_and_pad(w, h, rate)
    };
    add(fitted(fps), fps, bitrate, true);
    add(padded(fps), fps, bitrate, true);
    let (slower, lower) = (fps.min(60), bitrate.min(COMPATIBILITY_BITRATE));
    add(padded(slower), slower, lower, true);
    if !require_hardware_encoder {
        add(fitted(slower), slower, lower, false);
        add(padded(slower), slower, lower, false);
    }
    attempts
}

/// Parameters for the shared-mode WASAPI 48 kHz stereo 32-bit IEEE float capture format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WasapiFormatParams {
    pub format_tag: u16,
    pub channels: u16,
    pub sample_rate: u32,
    pub bits_per_sample: u16,
    pub block_align: u16,
    pub avg_bytes_per_sec: u32,
}

pub const fn wasapi_capture_format_params() -> WasapiFormatParams {
    WasapiFormatParams {
        format_tag: 3, // WAVE_FORMAT_IEEE_FLOAT
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 32,
        block_align: 8,
        avg_bytes_per_sec: 384_000,
    }
}

/// Converts a requested AAC audio bitrate in bits/sec into Media Foundation's `MF_MT_AUDIO_AVG_BYTES_PER_SECOND`.
pub const fn aac_avg_bytes_per_sec(audio_bitrate: u32) -> u32 {
    match audio_bitrate {
        96_000 | 128_000 | 160_000 | 192_000 => audio_bitrate / 8,
        _ => 192_000 / 8,
    }
}

/// Packs two `u32` values into a Media Foundation `UINT64` ratio (`MFSetAttributeRatio` / `MFSetAttributeSize`).
pub const fn pack_mf_ratio(high: u32, low: u32) -> u64 {
    ((high as u64) << 32) | (low as u64)
}

/// Unpacks a Media Foundation `UINT64` ratio or size into `(high, low)`.
pub const fn unpack_mf_ratio(packed: u64) -> (u32, u32) {
    ((packed >> 32) as u32, packed as u32)
}

/// Converts nanoseconds to 100-nanosecond Media Foundation HNS ticks.
pub const fn ns_to_hns(ns: i64) -> i64 {
    ns / NS_PER_HNS
}

/// Converts 100-nanosecond Media Foundation / WGC / WASAPI ticks to nanoseconds.
pub const fn hns_to_ns(hns: i64) -> i64 {
    hns.saturating_mul(NS_PER_HNS)
}

/// Converts a 48 kHz audio frame offset to 100-nanosecond Media Foundation sample time.
pub const fn audio_frame_to_hns(frame_offset: i64) -> i64 {
    ((frame_offset as i128) * (HNS_PER_SECOND as i128) / 48_000) as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera_overlay::camera_overlay_rect;
    use sharex_core::enums::{CameraOverlayPosition, CameraOverlayShape};

    #[test]
    fn effective_output_size_clamps_even_for_mp4_and_preserves_odd_for_gif() {
        assert_eq!(effective_output_size(1921, 1081, false).unwrap(), (1920, 1080));
        assert_eq!(effective_output_size(1921, 1081, true).unwrap(), (1921, 1081));
        assert!(effective_output_size(1, 100, false).is_err());
        assert!(effective_output_size(3, 1, true).is_err());
        assert!(effective_output_size(16_386, 1080, false).is_err());
    }

    #[test]
    fn compute_monitor_tiles_stitches_multi_monitor_span_with_negative_origin() {
        let monitors = [
            MonitorRect {
                handle: 101,
                bounds: PixelRect::new(-1920, 0, 1920, 1080),
            },
            MonitorRect {
                handle: 202,
                bounds: PixelRect::new(0, 0, 2560, 1440),
            },
        ];
        // Region spanning 500px on left monitor + 701px on right monitor (odd width clamped to 1200 for MP4).
        let region = PixelRect::new(-500, 100, 1201, 601);
        let (tiles, w, h) = compute_monitor_tiles(region, false, &monitors).unwrap();
        assert_eq!((w, h), (1200, 600));
        assert_eq!(tiles.len(), 2);

        assert_eq!(tiles[0].monitor, 101);
        assert_eq!(tiles[0].source, PixelRect::new(1420, 100, 500, 600));
        assert_eq!((tiles[0].dest_x, tiles[0].dest_y), (0, 0));

        assert_eq!(tiles[1].monitor, 202);
        assert_eq!(tiles[1].source, PixelRect::new(0, 100, 700, 600));
        assert_eq!((tiles[1].dest_x, tiles[1].dest_y), (500, 0));

        // Disjoint region fails cleanly.
        assert!(
            compute_monitor_tiles(PixelRect::new(5000, 5000, 200, 200), false, &monitors).is_err()
        );
    }

    #[test]
    fn camera_bounds_clamp_margin_and_shapes_correctly() {
        // Rectangle 16:9 bottom-right on 1920x1080 at 20%, margin 16.
        let rect = camera_overlay_rect(
            1920,
            1080,
            1280,
            720,
            CameraOverlayPosition::BottomRight,
            CameraOverlayShape::Rectangle,
            20,
            16,
        );
        assert_eq!(rect, PixelRect::new(1920 - 16 - 384, 1080 - 16 - 216, 384, 216));

        // Circle top-left on 1000x500 at 20% -> 200x200 square.
        let circle = camera_overlay_rect(
            1000,
            500,
            1280,
            720,
            CameraOverlayPosition::TopLeft,
            CameraOverlayShape::Circle,
            20,
            10,
        );
        assert_eq!(circle, PixelRect::new(10, 10, 200, 200));

        // Huge margin clamps safely without underflow on tiny canvas.
        let tiny = camera_overlay_rect(
            100,
            60,
            1280,
            720,
            CameraOverlayPosition::TopRight,
            CameraOverlayShape::Circle,
            50,
            500,
        );
        assert!(tiny.width >= 2 && tiny.height >= 2);
        assert!(tiny.right() <= 100 && tiny.bottom() <= 60);
    }

    #[test]
    fn compute_camera_source_rect_aligns_circle_crop_to_chroma_grid() {
        // 1280x720 NV12 (align 2x2): centered 720x720 square at x=280, y=0.
        assert_eq!(
            compute_camera_source_rect(1280, 720, true, 2, 2),
            PixelRect::new(280, 0, 720, 720)
        );
        // Odd camera width/height with NV12 alignment snaps to even.
        assert_eq!(
            compute_camera_source_rect(643, 483, true, 2, 2),
            PixelRect::new(80, 0, 482, 482)
        );
        // Rectangle uses full frame.
        assert_eq!(
            compute_camera_source_rect(1280, 720, false, 2, 2),
            PixelRect::new(0, 0, 1280, 720)
        );
    }

    #[test]
    fn a_small_region_is_encoded_as_it_is_before_it_is_padded() {
        let sizes = |hardware| -> Vec<(u32, u32, bool)> {
            build_encoder_attempts(1000, 40, 30, 8_000_000, hardware, None).iter().map(|a| (a.width, a.height, a.enable_hardware_transforms)).collect()
        };
        let any = sizes(false);
        let software = any.iter().position(|a| *a == (1000, 40, false)).unwrap();
        assert!(software < any.iter().position(|a| *a == (1008, 128, true)).unwrap(), "{any:?}");
        assert!(sizes(true).iter().all(|a| a.2), "a hardware encoder was asked for");
        // Windows' stand-in for a card that refuses the size; the card's own is taken at its word.
        assert!(!encoder_takes_size("Microsoft AVC DX12 Encoder HMFT", 1000, 40));
        assert!(encoder_takes_size("Microsoft AVC DX12 Encoder HMFT", 1008, 128));
        assert!(encoder_takes_size("NVIDIA H.264 Encoder MFT", 146, 50));
    }

    #[test]
    fn encoder_attempt_ladder_respects_hardware_requirement_and_limits() {
        // Standard 1080p@60 with require_hardware_encoder = true: no software attempts.
        let hw_only = build_encoder_attempts(1920, 1080, 60, 8_000_000, true, None);
        assert!(!hw_only.is_empty());
        assert_eq!(hw_only[0].codec, EncoderCodec::H264);
        assert_eq!(EncoderCodec::H264.display_name(), "H.264");
        assert_eq!(EncoderCodec::Hevc.display_name(), "HEVC");
        assert_eq!((hw_only[0].width, hw_only[0].height), (1920, 1080));
        assert!(hw_only.iter().all(|a| a.enable_hardware_transforms));

        // Same with require_hardware_encoder = false includes software fallback at the end.
        let with_sw = build_encoder_attempts(1920, 1080, 60, 8_000_000, false, None);
        assert!(with_sw.iter().any(|a| !a.enable_hardware_transforms));
        assert!(with_sw.first().unwrap().enable_hardware_transforms);

        // 5120x1440 ultrawide exceeds H264_MAX_WIDTH -> tries HEVC first, then downscaled H.264.
        let ultrawide = build_encoder_attempts(5120, 1440, 60, 16_000_000, true, None);
        assert_eq!(ultrawide[0].codec, EncoderCodec::Hevc);
        assert_eq!((ultrawide[0].width, ultrawide[0].height), (5120, 1440));
        assert!(
            ultrawide
                .iter()
                .any(|a| a.codec == EncoderCodec::H264 && a.width <= EncoderLimits::H264.max_width)
        );

        // Tiny 64x64 region gets padded attempt >= 160x128 for hardware minimums.
        let tiny = build_encoder_attempts(64, 64, 30, 2_000_000, true, None);
        assert!(
            tiny.iter()
                .any(|a| a.width >= MIN_ENCODER_WIDTH && a.height >= MIN_ENCODER_HEIGHT)
        );
    }

    #[test]
    fn a_chosen_h264_encoder_is_never_replaced_by_hevc() {
        for (width, height) in [(1920, 1080), (5120, 1440), (3840, 2160)] {
            let attempts = build_encoder_attempts(width, height, 60, 16_000_000, true, Some(EncoderCodec::H264));
            assert!(!attempts.is_empty());
            assert!(attempts.iter().all(|a| a.codec == EncoderCodec::H264));
            let (w, h) = EncoderLimits::H264.fit_size(width, height, 60, 2);
            assert_eq!((attempts[0].width, attempts[0].height), (w, h));
        }
    }

    #[test]
    fn a_chosen_hevc_encoder_is_never_replaced_by_h264() {
        for (width, height) in [(1920, 1080), (5120, 1440), (64, 64)] {
            for hardware in [false, true] {
                let attempts = build_encoder_attempts(width, height, 120, 100_000_000, hardware, Some(EncoderCodec::Hevc));
                assert!(attempts.iter().all(|a| a.codec == EncoderCodec::Hevc));
                assert_eq!((attempts[0].width, attempts[0].height, attempts[0].frames_per_second), (width, height, 120));
                assert_eq!(attempts.iter().all(|a| a.enable_hardware_transforms), hardware);
                assert!(attempts.iter().any(|a| a.width >= MIN_ENCODER_WIDTH && a.height >= MIN_ENCODER_HEIGHT));
            }
        }
    }

    #[test]
    fn compute_video_dest_rect_pads_or_letterboxes_even_boundaries() {
        assert_eq!(compute_video_dest_rect(1920, 1080, 1920, 1080), (0, 0, 1920, 1080));
        // Padded tiny 64x64 inside 160x128 -> centered on even coordinates.
        assert_eq!(compute_video_dest_rect(64, 64, 160, 128), (48, 32, 112, 96));
        // Downscaled 2560x1440 into 1920x1088 -> 1920x1080 centered vertically (top=4).
        let dest = compute_video_dest_rect(2560, 1440, 1920, 1088);
        assert_eq!(dest, (0, 4, 1920, 1084));
        // Overlay at bottom-right in 2560x1440 maps proportionally into the letterboxed dest rect.
        let mapped = map_overlay_to_dest_rect(PixelRect::new(2000, 1000, 512, 288), 2560, 1440, dest);
        assert_eq!(mapped, (1500, 754, 1884, 970));
    }

    #[test]
    fn hdr_color_info_and_color_space_bitfield_match_d3d11_spec() {
        let sdr = MonitorColorInfo::SDR;
        assert!(!sdr.is_hdr);
        assert_eq!(sdr.sdr_white_scale, 1.0);
        assert_eq!(sdr.relative_peak(), 1.25);
        assert_eq!(sdr_white_scale_from_milli(0), 1.0);
        assert_eq!(sdr_white_scale_from_milli(3000), 3.0); // 240 nits
        let hdr = MonitorColorInfo::from_dxgi(1000.0, 3.0);
        assert!(hdr.is_hdr);
        assert!((hdr.relative_peak() - (1000.0 / 240.0)).abs() < 1e-4);

        // BT.709 limited-range output: rgb_range=0, ycbcr_matrix=1 (bit 2), nominal_range=1 (bit 4).
        assert_eq!(video_processor_color_space_bits(0, 1, 1), 0b01_0100);
        // Full-range RGB input with BT.709: rgb_range=0, ycbcr_matrix=1 (bit 2), nominal_range=2 (bit 5).
        assert_eq!(video_processor_color_space_bits(0, 1, 2), 0b10_0100);
    }

    #[test]
    fn camera_mode_scoring_prefers_exact_raw_resolution_and_fps() {
        let exact_raw = score_camera_mode(1280, 720, 30.0, true, 1280, 720, 30);
        let exact_mjpg = score_camera_mode(1280, 720, 30.0, false, 1280, 720, 30);
        let higher_fps = score_camera_mode(1280, 720, 60.0, true, 1280, 720, 30);
        let wrong_res = score_camera_mode(640, 480, 30.0, true, 1280, 720, 30);
        assert!(exact_raw < exact_mjpg);
        assert!(exact_mjpg < higher_fps);
        assert!(exact_mjpg < wrong_res);
    }

    #[test]
    fn automatic_starts_with_the_adapter_that_shows_what_is_recorded() {
        use ScreenRecordVideoEncoder::{Automatic, FFmpegAmfH264, FFmpegNvencH264, FFmpegQuickSyncH264};
        use WriterStep::{FFmpeg, MediaFoundation, Processor};
        use crate::sys::{AMD, INTEL, NVIDIA};
        let all = [AMD, INTEL, NVIDIA];
        let steps = |vendor, vendors: &[u32], has_video, require_hardware| {
            writer_steps(false, Automatic, require_hardware, (1920, 1080), WriterChances { vendor, vendors, has_video })
        };
        let windows = MediaFoundation { require_hardware: true };
        let last = [Processor, MediaFoundation { require_hardware: false }];

        let nvidia = [FFmpeg(FFmpegNvencH264), windows, FFmpeg(FFmpegQuickSyncH264), FFmpeg(FFmpegAmfH264)];
        assert_eq!(steps(NVIDIA, &all, true, true), nvidia, "no software when hardware is required");
        assert_eq!(steps(NVIDIA, &all, true, false), [&nvidia[..], &last[..]].concat());
        assert_eq!(steps(AMD, &all, true, true), [FFmpeg(FFmpegAmfH264), windows, FFmpeg(FFmpegNvencH264), FFmpeg(FFmpegQuickSyncH264)]);
        assert_eq!(steps(INTEL, &all, true, true), [FFmpeg(FFmpegQuickSyncH264), windows, FFmpeg(FFmpegNvencH264), FFmpeg(FFmpegAmfH264)]);

        // Only what is there, and Windows' own first for the adapters of other makers.
        assert_eq!(steps(INTEL, &[INTEL], true, true), [FFmpeg(FFmpegQuickSyncH264), windows]);
        assert_eq!(steps(0x5143, &[0x5143], true, true), [windows]);
        // A virtual machine or a remote session, whose adapter has no video support.
        assert_eq!(steps(0x1414, &[0x1414], false, false), [Processor]);
        assert_eq!(steps(0x1414, &[0x1414, NVIDIA], false, false), [FFmpeg(FFmpegNvencH264), Processor]);
        assert_eq!(steps(0x1414, &[0x1414], false, true), []);

        // A region that Media Foundation would put black bars around.
        let chances = WriterChances { vendor: NVIDIA, vendors: &[NVIDIA], has_video: true };
        assert_eq!(writer_steps(false, Automatic, false, (100, 40), chances), [&[FFmpeg(FFmpegNvencH264)][..], &last[..]].concat());
        assert_eq!(writer_steps(false, Automatic, true, (100, 40), chances), [FFmpeg(FFmpegNvencH264), windows]);
    }

    #[test]
    fn a_chosen_encoder_and_a_gif_have_one_step() {
        for has_video in [false, true] {
            let chances = WriterChances { vendor: crate::sys::NVIDIA, vendors: &[crate::sys::NVIDIA], has_video };
            for &encoder in ScreenRecordVideoEncoder::ALL {
                for require_hardware in [false, true] {
                    let steps = |is_gif| writer_steps(is_gif, encoder, require_hardware, (640, 360), chances);
                    assert_eq!(steps(true), [WriterStep::Processor]);
                    if encoder.is_media_foundation() && has_video {
                        assert_eq!(steps(false), [WriterStep::MediaFoundation { require_hardware }]);
                    } else if encoder != ScreenRecordVideoEncoder::Automatic {
                        // Without video support FFmpeg's writer refuses Media Foundation's, with the reason.
                        assert_eq!(steps(false), [WriterStep::FFmpeg(encoder)]);
                    }
                }
            }
        }
    }

    #[test]
    fn the_first_step_that_opens_is_taken_and_every_failure_is_told() {
        use ScreenRecordVideoEncoder::FFmpegNvencH264;
        let steps = [WriterStep::FFmpeg(FFmpegNvencH264), WriterStep::MediaFoundation { require_hardware: true }, WriterStep::Processor];
        let mut tried = Vec::new();
        let opened = first_that_opens(&steps, |step| {
            tried.push(step);
            if step == steps[1] { Ok(step) } else { bail!("no") }
        });
        assert_eq!(opened.unwrap(), steps[1]);
        assert_eq!(tried, steps[..2]);

        let error = |steps: &[WriterStep]| first_that_opens(steps, |_| -> Result<()> { bail!("busy") }).unwrap_err().to_string();
        assert_eq!(error(&steps), "No working video encoder is available (FFmpegNvencH264: busy; Media Foundation: busy; Software H.264: busy).");
        assert!(error(&steps[..2]).ends_with("to allow software encoding."));
        assert_eq!(error(&steps[..1]), "busy");
        assert!(error(&[]).contains("none was found"));
    }

    #[test]
    fn wasapi_and_aac_format_helpers_match_48khz_stereo_pipeline() {
        let fmt = wasapi_capture_format_params();
        assert_eq!(fmt.format_tag, 3);
        assert_eq!(fmt.channels, 2);
        assert_eq!(fmt.sample_rate, 48_000);
        assert_eq!(fmt.bits_per_sample, 32);
        assert_eq!(fmt.block_align, 8);
        assert_eq!(fmt.avg_bytes_per_sec, 384_000);

        assert_eq!(aac_avg_bytes_per_sec(96_000), 12_000);
        assert_eq!(aac_avg_bytes_per_sec(192_000), 24_000);
        assert_eq!(aac_avg_bytes_per_sec(0), 24_000);

        assert_eq!(unpack_mf_ratio(pack_mf_ratio(1920, 1080)), (1920, 1080));
        assert_eq!(audio_frame_to_hns(48_000), HNS_PER_SECOND);
        assert_eq!(ns_to_hns(hns_to_ns(123_456)), 123_456);
    }

    #[test]
    fn select_probe_monitor_aligns_with_capture_target_and_falls_back_to_primary() {
        use crate::RecordingTarget;

        let monitors = [
            MonitorRect {
                handle: 101,
                bounds: PixelRect::new(-1920, 0, 1920, 1080),
            },
            MonitorRect {
                handle: 202,
                bounds: PixelRect::new(0, 0, 2560, 1440),
            },
        ];

        // Region on secondary monitor picks secondary monitor's adapter.
        assert_eq!(
            select_probe_monitor(RecordingTarget::Region(PixelRect::new(-1000, 100, 640, 360)), &monitors),
            Some(101)
        );
        // Region on primary monitor picks primary monitor.
        assert_eq!(
            select_probe_monitor(RecordingTarget::Region(PixelRect::new(100, 100, 640, 360)), &monitors),
            Some(202)
        );
        // Disjoint region falls back to primary (origin 0, 0).
        assert_eq!(
            select_probe_monitor(RecordingTarget::Region(PixelRect::new(9000, 9000, 640, 360)), &monitors),
            Some(202)
        );
        // Window target without a live Win32 handle falls back to primary.
        assert_eq!(select_probe_monitor(RecordingTarget::Window(42), &monitors), Some(202));
        // Empty monitor list returns None.
        assert_eq!(select_probe_monitor(RecordingTarget::Region(PixelRect::new(0, 0, 640, 360)), &[]), None);
    }
}
