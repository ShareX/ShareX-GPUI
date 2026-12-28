//! The MP4 of a native Linux recording, and of a Windows one without the graphics adapter's help or with a chosen encoder of FFmpeg's: video and AAC, encoded with FFmpeg's libraries on a thread of its own.
//!
//! [`Mp4Settings`] says what it is written with, decided before capture starts. [`VideoChoice::Automatic`] takes the first
//! H.264 encoder that works, the graphics card's before those of the processor: `h264_nvenc`, `h264_v4l2m2m`, `libx264`,
//! `libopenh264`. Repaired `h264_vaapi` stays opt-in so `Automatic` preserves its effective default on AMD systems. A chosen
//! encoder ([`ScreenRecordVideoEncoder`]) is the only one tried. Nothing here is Linux's own, so the tests run everywhere.

use crate::{AudioMixer, RecordingClock, RecordingOptions, VideoEncoderInfo};
use anyhow::{Context, Result, anyhow, bail};
use sharex_core::enums::{FFmpegPreset, ScreenRecordVideoEncoder};
use sharex_ffmpeg::{AudioSettings, Encoder, Frame, Output, Rational, Scaler, Upload, VideoSettings, sys};
use sharex_media::sound::SoundWriter;
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// The video encoder of the MP4 output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mp4EncoderKind {
    Vaapi { render_device: PathBuf },
    Nvenc,
    V4l2M2m,
    SoftwareX264,
    SoftwareOpenH264,
    // Only when they were chosen.
    NvencHevc,
    AmfH264,
    AmfHevc,
    QuickSyncH264,
    QuickSyncHevc,
    SoftwareX265,
}

impl Mp4EncoderKind {
    pub fn is_hardware(&self) -> bool {
        matches!(self, Self::Vaapi { .. } | Self::Nvenc | Self::V4l2M2m | Self::NvencHevc | Self::AmfH264 | Self::AmfHevc | Self::QuickSyncH264 | Self::QuickSyncHevc)
    }

    pub fn codec(&self) -> &'static str {
        match self {
            Self::Vaapi { .. } => "h264_vaapi",
            Self::Nvenc => "h264_nvenc",
            Self::NvencHevc => "hevc_nvenc",
            Self::V4l2M2m => "h264_v4l2m2m",
            Self::AmfH264 => "h264_amf",
            Self::AmfHevc => "hevc_amf",
            Self::QuickSyncH264 => "h264_qsv",
            Self::QuickSyncHevc => "hevc_qsv",
            Self::SoftwareX264 => "libx264",
            Self::SoftwareOpenH264 => "libopenh264",
            Self::SoftwareX265 => "libx265",
        }
    }

    pub fn info(&self) -> VideoEncoderInfo {
        let name = match self {
            Self::Vaapi { render_device } => {
                format!("VA-API H.264 ({})", render_device.display())
            }
            Self::Nvenc => "NVENC H.264".into(),
            Self::NvencHevc => "NVENC H.265".into(),
            Self::V4l2M2m => "V4L2-M2M H.264".into(),
            Self::AmfH264 => "AMF H.264".into(),
            Self::AmfHevc => "AMF H.265".into(),
            Self::QuickSyncH264 => "Quick Sync H.264".into(),
            Self::QuickSyncHevc => "Quick Sync H.265".into(),
            Self::SoftwareX264 => "Software H.264 (libx264)".into(),
            Self::SoftwareOpenH264 => "Software H.264 (libopenh264)".into(),
            Self::SoftwareX265 => "Software H.265 (libx265)".into(),
        };
        VideoEncoderInfo {
            name,
            is_hardware_accelerated: self.is_hardware(),
            is_gpu_surface_aware: false,
        }
    }
}

/// What encodes the pictures, and at which quality.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoChoice {
    /// The first H.264 encoder that works, at a bit rate.
    Automatic { bitrate: u32, require_hardware: bool },
    /// `libx264` and nothing else, at a constant quality (0 is lossless for YUV 4:2:0 input, 51 the worst).
    X264 { preset: FFmpegPreset, crf: u8 },
    /// `libx265` and nothing else, as [`Self::X264`] (0 enables x265's explicit lossless mode).
    X265 { preset: FFmpegPreset, crf: u8 },
    /// One of the graphics card's and nothing else, at a bit rate.
    GraphicsCard { encoder: GraphicsCardEncoder, bitrate: u32 },
}

/// An encoder of the graphics card that can be chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphicsCardEncoder {
    NvencH264,
    NvencH265,
    AmfH264,
    AmfH265,
    QuickSyncH264,
    QuickSyncH265,
    /// On whichever graphics card has it.
    VaapiH264,
}

impl VideoChoice {
    /// The one encoder that was chosen, or `None` to look for one that works, as for `Automatic` and for the graphics card
    /// of VA-API.
    fn chosen(&self) -> Option<Mp4EncoderKind> {
        match self {
            Self::Automatic { .. } => None,
            Self::X264 { .. } => Some(Mp4EncoderKind::SoftwareX264),
            Self::X265 { .. } => Some(Mp4EncoderKind::SoftwareX265),
            Self::GraphicsCard { encoder: GraphicsCardEncoder::NvencH264, .. } => Some(Mp4EncoderKind::Nvenc),
            Self::GraphicsCard { encoder: GraphicsCardEncoder::NvencH265, .. } => Some(Mp4EncoderKind::NvencHevc),
            Self::GraphicsCard { encoder: GraphicsCardEncoder::AmfH264, .. } => Some(Mp4EncoderKind::AmfH264),
            Self::GraphicsCard { encoder: GraphicsCardEncoder::AmfH265, .. } => Some(Mp4EncoderKind::AmfHevc),
            Self::GraphicsCard { encoder: GraphicsCardEncoder::QuickSyncH264, .. } => Some(Mp4EncoderKind::QuickSyncH264),
            Self::GraphicsCard { encoder: GraphicsCardEncoder::QuickSyncH265, .. } => Some(Mp4EncoderKind::QuickSyncHevc),
            Self::GraphicsCard { encoder: GraphicsCardEncoder::VaapiH264, .. } => None,
        }
    }

    /// What to try for a chosen encoder: itself, on every graphics card where it matters which. `None` for `Automatic`.
    fn candidates(&self, render_devices: &[PathBuf]) -> Option<Vec<Mp4EncoderKind>> {
        match self {
            Self::Automatic { .. } => None,
            Self::GraphicsCard { encoder: GraphicsCardEncoder::VaapiH264, .. } => {
                Some(render_devices.iter().map(|device| Mp4EncoderKind::Vaapi { render_device: device.clone() }).collect())
            }
            _ => Some(self.chosen().into_iter().collect()),
        }
    }

    /// Bits a second; 0 where the quality is constant.
    pub(crate) fn bit_rate(&self) -> u32 {
        match self {
            Self::Automatic { bitrate, .. } | Self::GraphicsCard { bitrate, .. } => *bitrate,
            Self::X264 { .. } | Self::X265 { .. } => 0,
        }
    }
}

/// The file format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Container {
    Mp4,
}

/// The codec of the sound track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundCodec {
    Aac,
}

/// Ordered candidate encoder ladder for `Automatic` built from available hardware/software encoders.
///
/// `h264_vaapi` is intentionally excluded here so the repaired VA-API path remains opt-in and
/// `Automatic` preserves its effective default (including `require_hardware`) on AMD systems.
pub fn build_encoder_candidates(
    available_codecs: &[&str],
    _render_devices: &[PathBuf],
    require_hardware: bool,
) -> Vec<Mp4EncoderKind> {
    let has = |name: &str| available_codecs.contains(&name);
    let mut list = Vec::new();

    if has("h264_nvenc") {
        list.push(Mp4EncoderKind::Nvenc);
    }
    if has("h264_v4l2m2m") {
        list.push(Mp4EncoderKind::V4l2M2m);
    }
    if !require_hardware {
        if has("libx264") {
            list.push(Mp4EncoderKind::SoftwareX264);
        }
        if has("libopenh264") {
            list.push(Mp4EncoderKind::SoftwareOpenH264);
        }
    }
    list
}

impl Mp4EncoderKind {
    /// The encoder's own options.
    pub(crate) fn options(&self, video: &VideoChoice) -> Vec<(&'static str, String)> {
        let bitrate = match *video {
            VideoChoice::Automatic { bitrate, .. } | VideoChoice::GraphicsCard { bitrate, .. } => bitrate,
            // As the FFmpeg recorder sets them while it records. x265 requires explicit lossless=1 at CRF 0.
            VideoChoice::X264 { preset, crf } => {
                return vec![("preset", preset.name().to_owned()), ("tune", "zerolatency".to_owned()), ("crf", crf.to_string())];
            }
            VideoChoice::X265 { preset, crf: 0 } => {
                return vec![("preset", preset.name().to_owned()), ("tune", "zerolatency".to_owned()), ("x265-params", "lossless=1".to_owned())];
            }
            VideoChoice::X265 { preset, crf } => {
                return vec![("preset", preset.name().to_owned()), ("tune", "zerolatency".to_owned()), ("crf", crf.to_string())];
            }
        };
        let mut options = match self {
            Self::Nvenc | Self::NvencHevc => vec![("preset", "p4".to_owned())],
            Self::SoftwareX264 => vec![("preset", "veryfast".to_owned()), ("tune", "zerolatency".to_owned())],
            Self::AmfH264 | Self::AmfHevc => vec![("quality", "balanced".to_owned())],
            Self::QuickSyncH264 | Self::QuickSyncHevc => vec![("preset", "medium".to_owned())],
            Self::Vaapi { .. } | Self::V4l2M2m | Self::SoftwareOpenH264 | Self::SoftwareX265 => Vec::new(),
        };
        if !matches!(self, Self::V4l2M2m | Self::SoftwareOpenH264) {
            // Quick Sync and VA-API take the same number twice as a constant bit rate, which fills a still picture up with
            // nothing.
            let varies = matches!(self, Self::QuickSyncH264 | Self::QuickSyncHevc)
                || matches!((self, video), (Self::Vaapi { .. }, VideoChoice::GraphicsCard { .. }));
            let most = if varies { bitrate.saturating_mul(3) / 2 } else { bitrate };
            options.extend([("maxrate", most.to_string()), ("bufsize", bitrate.saturating_mul(2).to_string())]);
        }
        if let VideoChoice::GraphicsCard { .. } = video {
            // Frames that build on later ones don't go with the gaps that dropped frames leave. Media Foundation's have none too.
            options.push(("bf", "0".to_owned()));
            // The bit rate is what a busy picture may take; a still one needs almost nothing.
            let rate_control = match self {
                Self::Nvenc | Self::NvencHevc => Some("vbr"),
                Self::AmfH264 | Self::AmfHevc => Some("vbr_peak"),
                _ => None,
            };
            options.extend(rate_control.map(|rc| ("rc", rc.to_owned())));
        }
        options
    }

    /// The pixel format it is given.
    fn format(&self) -> sys::AVPixelFormat {
        match self {
            Self::Vaapi { .. } | Self::AmfH264 | Self::AmfHevc | Self::QuickSyncH264 | Self::QuickSyncHevc => sys::AV_PIX_FMT_NV12,
            _ => sys::AV_PIX_FMT_YUV420P,
        }
    }
}

/// Creates a sibling temporary file path preserving the output extension so `fs::rename` is atomic.
pub fn temp_output_path(final_path: &Path) -> PathBuf {
    let dir = final_path.parent().unwrap_or_else(|| Path::new("."));
    let stem = final_path
        .file_stem()
        .map(|s| s.to_string_lossy())
        .unwrap_or_else(|| "recording".into());
    let ext = final_path
        .extension()
        .map(|e| e.to_string_lossy())
        .unwrap_or_else(|| "mp4".into());
    dir.join(format!(".{stem}.{}.tmp.{ext}", uuid::Uuid::new_v4().simple()))
}

/// What a recording is written with. Plain values, apart from the pictures and the sound themselves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mp4Settings {
    /// Even, as H.264 and HEVC here have the colours of four pixels in one.
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video: VideoChoice,
    pub container: Container,
    pub sound_codec: SoundCodec,
    pub audio_bitrate: u32,
}

impl Mp4Settings {
    /// How often a player finds a whole frame to start from when it seeks: every two seconds, in frames. Some encoders of
    /// graphics cards write only the first unless they are told. 0 leaves it to the encoder.
    pub(crate) fn key_interval(&self) -> u32 {
        if let VideoChoice::GraphicsCard { .. } = self.video { self.fps * 2 } else { 0 }
    }

    /// What a recording with `options` is written with, in pictures of `width` by `height`,
    /// honoring explicit choices and keeping `Automatic` unchanged. An error when FFmpeg isn't what was chosen.
    pub fn from_options(options: &RecordingOptions, width: u32, height: u32) -> Result<Self> {
        let crf = options.video_crf.min(51);
        let graphics_card = |encoder| VideoChoice::GraphicsCard { encoder, bitrate: options.video_bitrate };
        let video = match options.video_encoder {
            ScreenRecordVideoEncoder::Automatic => VideoChoice::Automatic {
                bitrate: options.video_bitrate,
                require_hardware: options.require_hardware_encoder,
            },
            ScreenRecordVideoEncoder::FFmpegX264 => VideoChoice::X264 {
                preset: options.video_preset,
                crf,
            },
            ScreenRecordVideoEncoder::FFmpegX265 => VideoChoice::X265 {
                preset: options.video_preset,
                crf,
            },
            ScreenRecordVideoEncoder::FFmpegNvencH264 => graphics_card(GraphicsCardEncoder::NvencH264),
            ScreenRecordVideoEncoder::FFmpegNvencH265 => graphics_card(GraphicsCardEncoder::NvencH265),
            ScreenRecordVideoEncoder::FFmpegAmfH264 => graphics_card(GraphicsCardEncoder::AmfH264),
            ScreenRecordVideoEncoder::FFmpegAmfH265 => graphics_card(GraphicsCardEncoder::AmfH265),
            ScreenRecordVideoEncoder::FFmpegQuickSyncH264 => graphics_card(GraphicsCardEncoder::QuickSyncH264),
            ScreenRecordVideoEncoder::FFmpegQuickSyncH265 => graphics_card(GraphicsCardEncoder::QuickSyncH265),
            ScreenRecordVideoEncoder::FFmpegVaapiH264 => graphics_card(GraphicsCardEncoder::VaapiH264),
            ScreenRecordVideoEncoder::MediaFoundationH264 | ScreenRecordVideoEncoder::MediaFoundationH265 => {
                bail!("Media Foundation needs Windows and a graphics adapter with video support. Choose another video encoder.")
            }
        };
        Ok(Self {
            width,
            height,
            fps: options.frames_per_second.max(1),
            video,
            container: Container::Mp4,
            sound_codec: SoundCodec::Aac,
            audio_bitrate: options.audio_bitrate,
        })
    }
}

/// The video encoders the built-in recorder offers on this system, in the order they are shown.
pub const BUILTIN_ENCODERS: &[ScreenRecordVideoEncoder] = &[
    ScreenRecordVideoEncoder::Automatic,
    #[cfg(target_os = "windows")]
    ScreenRecordVideoEncoder::MediaFoundationH264,
    #[cfg(target_os = "windows")]
    ScreenRecordVideoEncoder::MediaFoundationH265,
    ScreenRecordVideoEncoder::FFmpegNvencH264,
    ScreenRecordVideoEncoder::FFmpegNvencH265,
    #[cfg(target_os = "windows")]
    ScreenRecordVideoEncoder::FFmpegAmfH264,
    #[cfg(target_os = "windows")]
    ScreenRecordVideoEncoder::FFmpegAmfH265,
    #[cfg(target_os = "windows")]
    ScreenRecordVideoEncoder::FFmpegQuickSyncH264,
    #[cfg(target_os = "windows")]
    ScreenRecordVideoEncoder::FFmpegQuickSyncH265,
    #[cfg(target_os = "linux")]
    ScreenRecordVideoEncoder::FFmpegVaapiH264,
    ScreenRecordVideoEncoder::FFmpegX264,
    ScreenRecordVideoEncoder::FFmpegX265,
];

/// Those of [`BUILTIN_ENCODERS`] this computer has, without opening any of them: a listed one can still refuse to record.
/// May load FFmpeg's libraries on the first call, so callers should run it off the UI thread.
pub fn usable_builtin_encoders() -> Result<Vec<ScreenRecordVideoEncoder>> {
    sharex_ffmpeg::init()?;
    Ok(BUILTIN_ENCODERS.iter().copied().filter(|&encoder| is_usable(encoder)).collect())
}

fn is_usable(encoder: ScreenRecordVideoEncoder) -> bool {
    match encoder {
        ScreenRecordVideoEncoder::Automatic => true,
        ScreenRecordVideoEncoder::MediaFoundationH264 | ScreenRecordVideoEncoder::MediaFoundationH265 => {
            #[cfg(target_os = "windows")]
            return crate::sys::windows::has_media_foundation_encoder(encoder);
            #[cfg(not(target_os = "windows"))]
            false
        }
        ScreenRecordVideoEncoder::FFmpegNvencH264 => crate::sys::has_adapter_of(crate::sys::NVIDIA) && Encoder::exists("h264_nvenc"),
        ScreenRecordVideoEncoder::FFmpegNvencH265 => crate::sys::has_adapter_of(crate::sys::NVIDIA) && Encoder::exists("hevc_nvenc"),
        ScreenRecordVideoEncoder::FFmpegAmfH264 => crate::sys::has_adapter_of(crate::sys::AMD) && Encoder::exists("h264_amf"),
        ScreenRecordVideoEncoder::FFmpegAmfH265 => crate::sys::has_adapter_of(crate::sys::AMD) && Encoder::exists("hevc_amf"),
        ScreenRecordVideoEncoder::FFmpegQuickSyncH264 => crate::sys::has_adapter_of(crate::sys::INTEL) && Encoder::exists("h264_qsv"),
        ScreenRecordVideoEncoder::FFmpegQuickSyncH265 => crate::sys::has_adapter_of(crate::sys::INTEL) && Encoder::exists("hevc_qsv"),
        ScreenRecordVideoEncoder::FFmpegVaapiH264 => {
            #[cfg(target_os = "linux")]
            return crate::sys::has_va_api_device() && Encoder::exists("h264_vaapi");
            #[cfg(not(target_os = "linux"))]
            false
        }
        ScreenRecordVideoEncoder::FFmpegX264 => Encoder::exists("libx264"),
        ScreenRecordVideoEncoder::FFmpegX265 => Encoder::exists("libx265"),
    }
}

/// Probes the configured FFmpeg built-in encoder in a temporary MP4 file with real dimensions,
/// frame rate, container, and audio settings. Always removes the temporary folder before returning.
pub(crate) fn probe_ffmpeg_encoder(
    options: &RecordingOptions,
    width: u32,
    height: u32,
    render_devices: &[PathBuf],
) -> Result<VideoEncoderInfo> {
    let dir = tempfile::Builder::new()
        .prefix("sharex-encoder-probe-")
        .tempdir()
        .context("creating temporary folder for encoder probe")?;
    let final_path = dir.path().join("probe.mp4");
    let temp_path = temp_output_path(&final_path);
    let w = crate::even_size(width);
    let h = crate::even_size(height);
    let settings = Mp4Settings::from_options(options, w, h)?;
    let sound = if options.has_audio() {
        let clock = Arc::new(RecordingClock::new());
        clock.start(0);
        let mixer = Arc::new(AudioMixer::new(Arc::clone(&clock)));
        clock.stop_at(50_000_000);
        Some((mixer, clock))
    } else {
        None
    };
    let mut writer = Mp4Writer::start(settings, render_devices, temp_path, final_path, sound)?;
    let info = writer.info();
    let frame = vec![0u8; (w as usize) * (h as usize) * 4];
    writer.write_bgra(&frame, 0)?;
    writer.finish(false)?;
    Ok(info)
}

/// Probes the configured built-in encoder for the current platform without opening a capture device.
/// Call off the UI thread.
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub fn probe_builtin_encoder(
    options: &RecordingOptions,
    width: u32,
    height: u32,
) -> Result<VideoEncoderInfo> {
    #[cfg(target_os = "linux")]
    {
        probe_ffmpeg_encoder(options, width, height, &crate::sys::discover_render_devices())
    }
    #[cfg(target_os = "windows")]
    {
        crate::sys::windows::probe_builtin_encoder(options, width, height)
    }
}

/// An open video encoder with what a picture goes through before it.
struct Pictures {
    encoder: Encoder,
    scaler: Scaler,
    upload: Option<Upload>,
    format: sys::AVPixelFormat,
    size: (u32, u32),
    /// Encoders that preserve sparse presentation timestamps encode a gap once instead of repeating identical frames.
    vfr_pts: bool,
    /// Timeline frame count covered so far (also the next frame index when not skipping duplicates).
    written: i64,
}

/// These pass frame PTS straight through to packets, so explicit choices can represent gaps with timestamps. The others
/// get every frame of the timeline, as Quick Sync, which makes up the decoding times by itself.
fn supports_vfr_pts(kind: &Mp4EncoderKind) -> bool {
    use Mp4EncoderKind::{AmfH264, AmfHevc, Nvenc, NvencHevc, SoftwareX264, SoftwareX265};
    matches!(kind, SoftwareX264 | SoftwareX265 | Nvenc | NvencHevc | AmfH264 | AmfHevc)
}

impl Pictures {
    fn open(kind: &Mp4EncoderKind, s: &Mp4Settings, output: &Output) -> Result<Self> {
        let settings = VideoSettings {
            width: s.width,
            height: s.height,
            frame_rate: Rational::new(s.fps as i32, 1),
            format: kind.format(),
            bit_rate: s.video.bit_rate().into(),
            key_interval: s.key_interval(),
            options: &kind.options(&s.video),
        };
        let mut upload = None;
        let encoder = if let Mp4EncoderKind::Vaapi { render_device } = kind {
            let mut like = Frame::video(kind.format(), s.width, s.height)?;
            like.set_color(sys::AVCOL_SPC_BT709, sys::AVCOL_RANGE_MPEG);
            let card = upload.insert(Upload::vaapi(render_device, &like, settings.frame_rate.inverse())?);
            Encoder::video_uploaded(kind.codec(), output, &settings, card)?
        } else {
            Encoder::video(kind.codec(), output, &settings)?
        };
        Ok(Self {
            encoder,
            scaler: Scaler::default(),
            upload,
            format: kind.format(),
            size: (s.width, s.height),
            vfr_pts: s.video.chosen().is_some() && supports_vfr_pts(kind),
            written: 0,
        })
    }

    /// Converts a BGRA picture to the encoder's input format (and uploads it to the GPU when needed).
    fn prepare(&mut self, bgra: &Frame) -> Result<Frame> {
        let mut picture = self.scaler.convert(bgra, self.format, self.size.0, self.size.1)?;
        if let Some(upload) = &mut self.upload {
            picture = upload.put(&picture)?;
        }
        Ok(picture)
    }

    /// Encodes one converted picture at timeline frame index `pts`.
    fn encode_frame(&mut self, picture: &mut Frame, pts: i64, output: &mut Output, stream: usize) -> Result<()> {
        picture.renew(pts, None);
        self.encoder.encode(Some(picture), output, stream)?;
        Ok(())
    }
}

/// A BGRA picture for [`Pictures::write`]. The encoders are told that theirs is BT.709 in the limited range, so it is
/// converted to that.
fn bgra_frame(width: u32, height: u32) -> Result<Frame> {
    let mut frame = Frame::video(sys::AV_PIX_FMT_BGRA, width, height)?;
    frame.set_color(sys::AVCOL_SPC_BT709, sys::AVCOL_RANGE_MPEG);
    Ok(frame)
}

/// Copies tightly packed BGRA into the frame.
fn fill(frame: &mut Frame, bgra: &[u8]) -> Result<()> {
    let (stride, row, rows) = (frame.stride(0) as usize, frame.width() as usize * 4, frame.height() as usize);
    if bgra.len() < row * rows {
        bail!("the picture is smaller than the video");
    }
    let to = frame.plane_mut(0, rows).context("no room for the picture")?;
    for (to, from) in to.chunks_exact_mut(stride).zip(bgra.chunks_exact(row)) {
        to[..row].copy_from_slice(from);
    }
    Ok(())
}

/// Encodes a picture with everything the recording will use, so an encoder that is there but doesn't work is passed over
/// before the recording starts.
fn try_encoder(kind: &Mp4EncoderKind, s: &Mp4Settings) -> Result<()> {
    #[cfg(target_os = "linux")]
    if kind.is_hardware() {
        return crate::sys::linux::gpu_helper::GpuEncoderHelper::probe(kind, s);
    }
    let mut output = Output::nowhere()?;
    let mut pictures = Pictures::open(kind, s, &output)?;
    let stream = output.add(&pictures.encoder)?;
    output.begin(&[])?;
    let mut black = bgra_frame(s.width, s.height)?;
    black.plane_mut(0, s.height as usize).context("no room for the picture")?.fill(0);
    let mut picture = pictures.prepare(&black)?;
    pictures.encode_frame(&mut picture, 0, &mut output, stream)?;
    pictures.written = 1;
    pictures.encoder.encode(None, &mut output, stream)?;
    Ok(output.finish()?)
}

enum StartError {
    /// Failure while spawning or opening the out-of-process GPU helper before capture starts.
    /// `Automatic` may fall through to the next candidate on this error only.
    HelperStart(anyhow::Error),
    /// Non-candidate error (output file creation, audio setup, thread spawn) that must fail immediately.
    Fatal(anyhow::Error),
}

impl StartError {
    fn into_error(self) -> anyhow::Error {
        match self {
            Self::HelperStart(err) | Self::Fatal(err) => err,
        }
    }
}

fn automatic_candidates(render_devices: &[PathBuf], require_hardware: bool) -> Vec<Mp4EncoderKind> {
    let names = ["h264_vaapi", "h264_nvenc", "h264_v4l2m2m", "libx264", "libopenh264"];
    let available: Vec<&str> = names.into_iter().filter(|name| Encoder::exists(name)).collect();
    build_encoder_candidates(&available, render_devices, require_hardware)
}

fn start_automatic<T>(
    candidates: Vec<Mp4EncoderKind>,
    require_hardware: bool,
    mut probe: impl FnMut(&Mp4EncoderKind) -> Result<()>,
    mut start_candidate: impl FnMut(&Mp4EncoderKind) -> std::result::Result<T, StartError>,
) -> Result<T> {
    let mut failures = Vec::new();
    for kind in candidates {
        if let Err(e) = probe(&kind) {
            failures.push(format!("{}: {e:#}", kind.info().name));
            continue;
        }
        match start_candidate(&kind) {
            Ok(started) => return Ok(started),
            Err(StartError::HelperStart(e)) => {
                failures.push(format!("{}: {e:#}", kind.info().name));
            }
            Err(StartError::Fatal(e)) => return Err(e),
        }
    }
    let detail = if failures.is_empty() { "none was found".to_owned() } else { failures.join("; ") };
    if require_hardware {
        bail!("No working hardware H.264 encoder is available ({detail}). Disable \"Require hardware video encoder\" to allow software H.264 encoding.");
    }
    bail!("No working H.264 encoder is available ({detail}).")
}

/// The sound of the recording, read from the mixer as the pictures come.
struct Sound {
    mixer: Arc<AudioMixer>,
    clock: Arc<RecordingClock>,
    writer: SoundWriter,
    /// Samples (of each channel) that were read.
    read: i64,
}

impl Sound {
    /// 20 ms.
    const BLOCK: i64 = 960;
    /// 100 ms: the mixer drops sound that comes after it was read, and PipeWire can deliver blocks of 2048 samples and more.
    const BEHIND: i64 = 4_800;

    /// Encodes what is safe to read by now.
    fn follow(&mut self, output: &mut Output) -> Result<()> {
        let safe = AudioMixer::ns_to_frames(self.clock.elapsed_ns()) - Self::BEHIND;
        while safe - self.read >= Self::BLOCK {
            self.block(Self::BLOCK, output)?;
        }
        Ok(())
    }

    /// Encodes the rest, up to sample `end`.
    fn finish(&mut self, end: i64, output: &mut Output) -> Result<()> {
        while self.read < end {
            self.block((end - self.read).min(Self::BLOCK), output)?;
        }
        self.writer.finish(output)
    }

    fn block(&mut self, length: i64, output: &mut Output) -> Result<()> {
        let mut samples = vec![0.0; length as usize * AudioMixer::CHANNELS];
        self.mixer.read_float(self.read, &mut samples);
        samples.iter_mut().for_each(|s| *s = s.clamp(-1.0, 1.0));
        self.read += length;
        self.writer.write(&samples, output)
    }
}

/// How many frames a video of `fps` has at `relative_ns`: the first one is there from the start.
fn frames_due(relative_ns: i64, fps: u32) -> u64 {
    (relative_ns.max(0) as u128 * u128::from(fps) / 1_000_000_000) as u64 + 1
}

/// Maximum number of pictures waiting behind the one currently being encoded.
/// `Automatic` keeps its original 3-entry blocking queue; explicit encoders use a 1-entry dropping queue.
const WAITING_AUTOMATIC: usize = 3;
const WAITING_EXPLICIT: usize = 1;

enum PicturePayload {
    Local(Frame),
    #[cfg(target_os = "linux")]
    RingSlot(u32),
}

struct PendingPicture {
    payload: PicturePayload,
    /// First timeline frame index covered by this picture.
    start_frame: u64,
    /// Exclusive timeline frame index covered by this picture (`due`).
    end_frame: u64,
}

enum FramePool {
    Local {
        spare: Receiver<Frame>,
        size: (u32, u32),
    },
    #[cfg(target_os = "linux")]
    Ring {
        ring: Arc<crate::sys::linux::gpu_helper::ExclusiveRing>,
        spare: Receiver<u32>,
        return_slot: Sender<u32>,
    },
}

impl FramePool {
    fn acquire_and_fill(&self, bgra: &[u8]) -> Result<PicturePayload> {
        match self {
            Self::Local { spare, size } => {
                let mut frame = spare.try_recv().or_else(|_| bgra_frame(size.0, size.1))?;
                fill(&mut frame, bgra)?;
                Ok(PicturePayload::Local(frame))
            }
            #[cfg(target_os = "linux")]
            Self::Ring { ring, spare, return_slot } => {
                let slot = spare.recv().context("no free GPU encoder frame slot")?;
                // SAFETY: `slot` was exclusively owned by this receiver until sent to the encoder thread.
                if let Err(err) = unsafe { ring.write_slot(slot, bgra) } {
                    let _ = return_slot.send(slot);
                    return Err(err);
                }
                Ok(PicturePayload::RingSlot(slot))
            }
        }
    }
}

enum FrameReturn {
    Local(Sender<Frame>),
    #[cfg(target_os = "linux")]
    Ring(Sender<u32>),
}

#[cfg(target_os = "linux")]
type WorkerReturn = Option<crate::sys::linux::gpu_helper::GpuEncoderHelper>;
#[cfg(not(target_os = "linux"))]
type WorkerReturn = ();

enum VideoBackend {
    Local(Pictures),
    #[cfg(target_os = "linux")]
    Remote {
        kind: Mp4EncoderKind,
        helper: crate::sys::linux::gpu_helper::GpuEncoderHelper,
        packet: sharex_ffmpeg::Packet,
        written: i64,
    },
}

impl VideoBackend {
    fn is_vfr_pts(&self) -> bool {
        match self {
            Self::Local(video) => video.vfr_pts,
            #[cfg(target_os = "linux")]
            Self::Remote { .. } => false,
        }
    }

    fn written(&self) -> i64 {
        match self {
            Self::Local(video) => video.written,
            #[cfg(target_os = "linux")]
            Self::Remote { written, .. } => *written,
        }
    }

    fn into_helper(self) -> WorkerReturn {
        match self {
            Self::Local(_) => {
                #[cfg(target_os = "linux")]
                {
                    None
                }
            }
            #[cfg(target_os = "linux")]
            Self::Remote { helper, .. } => Some(helper),
        }
    }
}

#[cfg(target_os = "linux")]
fn uses_gpu_helper(kind: &Mp4EncoderKind) -> bool {
    kind.is_hardware()
}

#[cfg(not(target_os = "linux"))]
fn uses_gpu_helper(_kind: &Mp4EncoderKind) -> bool {
    false
}

struct PictureQueue {
    capacity: usize,
    pending: VecDeque<PendingPicture>,
    /// Final exclusive frame index requested at stop for explicit VFR encoders.
    target_end_frame: Option<u64>,
    closed: bool,
    aborted: bool,
}

impl PictureQueue {
    fn new(capacity: usize) -> Arc<(Mutex<Self>, Condvar)> {
        Arc::new((
            Mutex::new(Self {
                capacity,
                pending: VecDeque::with_capacity(capacity),
                target_end_frame: None,
                closed: false,
                aborted: false,
            }),
            Condvar::new(),
        ))
    }
}

fn is_aborted(queue: &(Mutex<PictureQueue>, Condvar)) -> bool {
    queue.0.lock().unwrap_or_else(|e| e.into_inner()).aborted
}

/// An MP4 being recorded. It takes its place when it is whole; until then there is only a temporary file.
pub struct Mp4Writer {
    info: VideoEncoderInfo,
    fps: u32,
    /// True for explicit selections (bounded dropping queue + sparse VFR PTS), except of encoders that get every
    /// frame of the timeline, as for `Automatic`: Quick Sync, and those in Linux's GPU helper.
    explicit: bool,
    /// Timeline frames handed to the encoder.
    written: u64,
    /// Bounded handoff queue shared with the encoder thread.
    queue: Arc<(Mutex<PictureQueue>, Condvar)>,
    /// Signals an in-flight GPU helper read/write to abort promptly instead of waiting for its timeout.
    #[cfg(target_os = "linux")]
    abort_flag: Arc<std::sync::atomic::AtomicBool>,
    /// Pictures or shared-memory slots the encoder is done with, to be used again.
    spare: FramePool,
    thread: Option<JoinHandle<Result<WorkerReturn>>>,
    /// Helper returned by the encoder thread after `output.finish()`, kept alive until `fs::rename` completes.
    #[cfg(target_os = "linux")]
    helper: Option<crate::sys::linux::gpu_helper::GpuEncoderHelper>,
    /// True when this writer uses the out-of-process Linux GPU encoder helper.
    #[cfg(target_os = "linux")]
    is_gpu: bool,
    /// Pinned identity of `temp_path` for GPU writers so parent unlink/publish refuses replaced files or symlinks.
    #[cfg(target_os = "linux")]
    temp_pin: Option<crate::sys::linux::gpu_helper::PinnedCleanup>,
    #[cfg(all(test, target_os = "linux"))]
    helper_pid: Option<u32>,
    /// Remembered failure from the encoder thread so later calls report the same reason.
    failure: Option<String>,
    temp_path: PathBuf,
    final_path: PathBuf,
}

impl Mp4Writer {
    /// `sound` is what is heard, with the recording's clock.
    pub fn start(
        s: Mp4Settings,
        render_devices: &[PathBuf],
        temp_path: PathBuf,
        final_path: PathBuf,
        sound: Option<(Arc<AudioMixer>, Arc<RecordingClock>)>,
    ) -> Result<Self> {
        sharex_ffmpeg::init()?;
        if let Some(kinds) = s.video.candidates(render_devices) {
            // No other one takes its place: the file would not be what was asked for.
            let mut failure = anyhow!("No graphics card was found for the chosen encoder.");
            for kind in kinds {
                match try_encoder(&kind, &s) {
                    Ok(()) => return Self::start_with(&kind, s, temp_path, final_path, sound),
                    Err(e) => failure = e.context(format!("The chosen encoder, {}, cannot record this", kind.info().name)),
                }
            }
            return Err(failure);
        }
        let require_hardware = matches!(s.video, VideoChoice::Automatic { require_hardware: true, .. });
        let candidates = automatic_candidates(render_devices, require_hardware);
        start_automatic(
            candidates,
            require_hardware,
            |kind| try_encoder(kind, &s),
            |kind| {
                Self::start_with_inner(
                    kind,
                    s.clone(),
                    temp_path.clone(),
                    final_path.clone(),
                    sound.clone(),
                    #[cfg(target_os = "linux")]
                    None,
                )
            },
        )
    }

    fn start_with(
        kind: &Mp4EncoderKind,
        s: Mp4Settings,
        temp_path: PathBuf,
        final_path: PathBuf,
        sound: Option<(Arc<AudioMixer>, Arc<RecordingClock>)>,
    ) -> Result<Self> {
        Self::start_with_inner(
            kind,
            s,
            temp_path,
            final_path,
            sound,
            #[cfg(target_os = "linux")]
            None,
        )
        .map_err(StartError::into_error)
    }

    fn start_with_inner(
        kind: &Mp4EncoderKind,
        s: Mp4Settings,
        temp_path: PathBuf,
        final_path: PathBuf,
        sound: Option<(Arc<AudioMixer>, Arc<RecordingClock>)>,
        #[cfg(target_os = "linux")] helper_override: Option<(
            std::process::Command,
            crate::sys::linux::gpu_helper::HelperTimeouts,
        )>,
    ) -> std::result::Result<Self, StartError> {
        let (format, header_options): (_, &[_]) = match s.container {
            // The index is at the front, so the file plays while it loads.
            Container::Mp4 => ("mp4", &[("movflags", "+faststart")]),
        };
        let explicit = s.video.chosen().is_some() && supports_vfr_pts(kind) && !uses_gpu_helper(kind);
        let capacity = if explicit { WAITING_EXPLICIT } else { WAITING_AUTOMATIC };
        // The temporary file goes when this does. It is made before the output, so that a failed start closes the file first:
        // Windows removes no file that is open.
        let queue = PictureQueue::new(capacity);
        #[cfg(target_os = "linux")]
        let is_gpu = uses_gpu_helper(kind);
        #[cfg(target_os = "linux")]
        let abort_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (done, spare) = channel();
        let mut this = Self {
            info: kind.info(),
            fps: s.fps.max(1),
            explicit,
            written: 0,
            queue: Arc::clone(&queue),
            #[cfg(target_os = "linux")]
            abort_flag: Arc::clone(&abort_flag),
            spare: FramePool::Local { spare, size: (s.width, s.height) },
            thread: None,
            #[cfg(target_os = "linux")]
            helper: None,
            #[cfg(target_os = "linux")]
            is_gpu,
            #[cfg(target_os = "linux")]
            temp_pin: None,
            #[cfg(all(test, target_os = "linux"))]
            helper_pid: None,
            failure: None,
            temp_path,
            final_path,
        };
        let mut output = Output::create(&this.temp_path, format).map_err(|e| StartError::Fatal(e.into()))?;
        #[cfg(target_os = "linux")]
        if is_gpu {
            this.temp_pin = Some(
                crate::sys::linux::gpu_helper::PinnedCleanup::open(&this.temp_path)
                    .map_err(StartError::HelperStart)?,
            );
        }
        let (backend, stream, frame_return) = if uses_gpu_helper(kind) {
            #[cfg(target_os = "linux")]
            {
                let (cmd, timeouts) = match helper_override {
                    Some((cmd, timeouts)) => (Some(cmd), timeouts),
                    None => (None, crate::sys::linux::gpu_helper::HelperTimeouts::default()),
                };
                let mut helper = crate::sys::linux::gpu_helper::GpuEncoderHelper::spawn_and_open_pinned(
                    kind,
                    &s,
                    crate::sys::linux::gpu_helper::RECORD_RING_SLOTS,
                    this.temp_pin.as_ref(),
                    timeouts,
                    cmd,
                )
                .map_err(StartError::HelperStart)?;
                helper.set_abort_flag(Arc::clone(&abort_flag));
                #[cfg(test)]
                {
                    this.helper_pid = helper.pid();
                }
                let stream = output.add_encoded_video(helper.params()).map_err(|e| StartError::Fatal(e.into()))?;
                let (slot_tx, slot_rx) = channel();
                for slot in 0..crate::sys::linux::gpu_helper::RECORD_RING_SLOTS {
                    let _ = slot_tx.send(slot);
                }
                this.spare = FramePool::Ring {
                    ring: helper.ring(),
                    spare: slot_rx,
                    return_slot: slot_tx.clone(),
                };
                let packet = sharex_ffmpeg::Packet::new().map_err(|e| StartError::Fatal(e.into()))?;
                (
                    VideoBackend::Remote {
                        kind: kind.clone(),
                        helper,
                        packet,
                        written: 0,
                    },
                    stream,
                    FrameReturn::Ring(slot_tx),
                )
            }
            #[cfg(not(target_os = "linux"))]
            {
                unreachable!("GPU helper is only enabled on Linux");
            }
        } else {
            let video = Pictures::open(kind, &s, &output).map_err(StartError::Fatal)?;
            let stream = output.add(&video.encoder).map_err(|e| StartError::Fatal(e.into()))?;
            (VideoBackend::Local(video), stream, FrameReturn::Local(done))
        };
        let sound = match sound {
            Some((mixer, clock)) => {
                let settings = AudioSettings { sample_rate: AudioMixer::SAMPLE_RATE, bit_rate: s.audio_bitrate.into(), ..Default::default() };
                let (codec, samples) = match s.sound_codec {
                    SoundCodec::Aac => ("aac", sys::AV_SAMPLE_FMT_FLTP),
                };
                let writer = SoundWriter::open(codec, samples, settings, &mut output).map_err(StartError::Fatal)?;
                Some(Sound { mixer, clock, writer, read: 0 })
            }
            None => None,
        };
        output.begin(header_options).map_err(|e| StartError::Fatal(e.into()))?;
        let fps = this.fps;
        let encode = move || {
            let res = encode(backend, stream, sound, output, fps, &queue, &frame_return);
            let (lock, cv) = &*queue;
            let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
            q.closed = true;
            if res.is_err() {
                q.aborted = true;
            }
            cv.notify_all();
            res
        };
        this.thread = Some(
            std::thread::Builder::new()
                .name("sharex-mp4-encoder".into())
                .stack_size(8 << 20)
                .spawn(encode)
                .context("spawning the MP4 encoder thread")
                .map_err(StartError::Fatal)?,
        );
        Ok(this)
    }

    pub fn info(&self) -> VideoEncoderInfo {
        self.info.clone()
    }

    #[cfg(any(target_os = "linux", test))]
    pub(crate) fn is_explicit(&self) -> bool {
        self.explicit
    }

    /// True when the encoder can accept a frame without dropping, or uses blocking backpressure (`Automatic`).
    #[cfg(any(target_os = "windows", test))]
    pub(crate) fn can_accept(&self) -> bool {
        if !self.explicit || self.failure.is_some() {
            return true;
        }
        let q = self.queue.0.lock().unwrap_or_else(|e| e.into_inner());
        q.closed || q.aborted || q.pending.len() < q.capacity
    }

    /// Writes a frame for capture loops: explicit encoders drop when full (`try_write_bgra`),
    /// while `Automatic` preserves its original blocking backpressure (`write_bgra`).
    pub(crate) fn write_capture_bgra(&mut self, bgra: &[u8], relative_ns: i64) -> Result<bool> {
        if self.explicit {
            self.try_write_bgra(bgra, relative_ns)
        } else {
            self.write_bgra(bgra, relative_ns)
        }
    }

    /// Shows the tightly packed picture from the frame that is due at `relative_ns`, waiting if the queue is full.
    /// False when that frame is already covered.
    pub fn write_bgra(&mut self, bgra: &[u8], relative_ns: i64) -> Result<bool> {
        self.submit_bgra(bgra, relative_ns, true)
    }

    /// Non-blocking variant of [`Self::write_bgra`] for real-time capture loops. Returns `Ok(false)` when the frame
    /// is already covered or the encoder queue is full, so Stop/Abort stays responsive under overload.
    pub fn try_write_bgra(&mut self, bgra: &[u8], relative_ns: i64) -> Result<bool> {
        self.submit_bgra(bgra, relative_ns, false)
    }

    fn submit_bgra(&mut self, bgra: &[u8], relative_ns: i64, wait: bool) -> Result<bool> {
        if let Some(msg) = &self.failure {
            bail!("{msg}");
        }
        let due = frames_due(relative_ns, self.fps);
        if self.written >= due {
            let ended = {
                let q = self.queue.0.lock().unwrap_or_else(|e| e.into_inner());
                q.closed || q.aborted
            };
            if ended {
                return Err(self.join().err().unwrap_or_else(|| anyhow!("the MP4 encoder has ended")));
            }
            return Ok(false);
        }
        {
            let (lock, cv) = &*self.queue;
            let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
            while q.pending.len() >= q.capacity && !q.closed && !q.aborted {
                if !wait {
                    return Ok(false);
                }
                q = cv.wait(q).unwrap_or_else(|e| e.into_inner());
            }
            if q.closed || q.aborted {
                drop(q);
                return Err(self.join().err().unwrap_or_else(|| anyhow!("the MP4 encoder has ended")));
            }
        }
        let payload = self.spare.acquire_and_fill(bgra)?;
        let (lock, cv) = &*self.queue;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        if q.closed || q.aborted {
            drop(q);
            return Err(self.join().err().unwrap_or_else(|| anyhow!("the MP4 encoder has ended")));
        }
        q.pending.push_back(PendingPicture {
            payload,
            start_frame: self.written,
            end_frame: due,
        });
        self.written = due;
        cv.notify_all();
        Ok(true)
    }

    fn signal_close(&self, aborted: bool) {
        self.signal_close_with(aborted, None);
    }

    fn signal_close_with(&self, aborted: bool, target_end_frame: Option<u64>) {
        if aborted {
            #[cfg(target_os = "linux")]
            self.abort_flag.store(true, std::sync::atomic::Ordering::Release);
        }
        let (lock, cv) = &*self.queue;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        q.closed = true;
        q.aborted |= aborted;
        if aborted {
            q.pending.clear();
            q.target_end_frame = None;
        } else if let Some(end) = target_end_frame {
            q.target_end_frame = Some(q.target_end_frame.unwrap_or(0).max(end));
        }
        cv.notify_all();
    }

    /// Ends the file and puts it in its place, or removes it when the recording was `aborted`.
    pub fn finish(self, aborted: bool) -> Result<()> {
        self.finish_with_duration(0, aborted)
    }

    /// Ends the file at `duration_ns`, keeping any trailing gap represented on explicit VFR
    /// encoders with at most one tail frame (no unbounded re-encoding), or removes it on abort.
    pub fn finish_with_duration(mut self, duration_ns: i64, aborted: bool) -> Result<()> {
        let target_end = (!aborted && self.explicit && duration_ns > 0)
            .then(|| frames_due(duration_ns - 1, self.fps));
        self.signal_close_with(aborted, target_end);
        let joined = self.join();
        if aborted {
            self.remove_temp_file();
            #[cfg(target_os = "linux")]
            if let Some(mut helper) = self.helper.take() {
                helper.abort_and_reap();
            }
            bail!("Recording aborted.");
        }
        if let Err(err) = joined {
            self.remove_temp_file();
            #[cfg(target_os = "linux")]
            if let Some(mut helper) = self.helper.take() {
                helper.kill_and_reap();
            }
            return Err(err);
        }
        match self.publish_temp_file() {
            Ok(()) => {
                #[cfg(target_os = "linux")]
                if let Some(mut helper) = self.helper.take() {
                    helper.disarm_and_wait();
                }
                Ok(())
            }
            Err(err) => {
                self.remove_temp_file();
                #[cfg(target_os = "linux")]
                if let Some(mut helper) = self.helper.take() {
                    helper.disarm_and_wait();
                }
                Err(err).with_context(|| {
                    format!("renaming {} to {}", self.temp_path.display(), self.final_path.display())
                })
            }
        }
    }

    fn remove_temp_file(&mut self) {
        #[cfg(target_os = "linux")]
        if self.is_gpu {
            if let Some(pin) = self.temp_pin.as_ref()
                && crate::sys::linux::gpu_helper::unlink_if_matches(pin)
            {
                self.temp_pin = None;
            }
            return;
        }
        let _ = fs::remove_file(&self.temp_path);
    }

    fn publish_temp_file(&mut self) -> std::io::Result<()> {
        #[cfg(target_os = "linux")]
        if self.is_gpu {
            let Some(pin) = self.temp_pin.as_ref() else {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "GPU temporary output file is no longer pinned",
                ));
            };
            let res = crate::sys::linux::gpu_helper::rename_if_matches(pin, &self.final_path);
            if res.is_ok() {
                // Clear pin after publish so Drop cannot unlink a later file at temp_path.
                self.temp_pin = None;
            }
            return res;
        }
        fs::rename(&self.temp_path, &self.final_path)
    }

    fn join(&mut self) -> Result<()> {
        self.signal_close(false);
        if let Some(thread) = self.thread.take() {
            let ended = thread.join().unwrap_or_else(|_| Err(anyhow!("the encoder's thread panicked")));
            match ended.with_context(|| format!("MP4 encoder ({})", self.info.name)) {
                Ok(_returned) => {
                    #[cfg(target_os = "linux")]
                    {
                        self.helper = _returned;
                    }
                }
                Err(err) => {
                    self.failure = Some(format!("{err:#}"));
                    return Err(err);
                }
            }
        }
        if let Some(msg) = &self.failure {
            bail!("{msg}");
        }
        Ok(())
    }
}

impl Drop for Mp4Writer {
    fn drop(&mut self) {
        // After `finish` the thread has ended, and a whole file is in its place.
        self.signal_close(true);
        let _ = self.join();
        #[cfg(target_os = "linux")]
        if let Some(mut helper) = self.helper.take() {
            helper.abort_and_reap();
        }
        self.remove_temp_file();
    }
}

#[cfg(target_os = "linux")]
fn write_wire_packets(
    packets: Vec<crate::gpu_protocol::WirePacket>,
    raw_packet: &mut sharex_ffmpeg::Packet,
    output: &mut Output,
    stream: usize,
) -> Result<()> {
    for pkt in packets {
        raw_packet.set_raw(&pkt.data, pkt.pts, pkt.dts, pkt.duration, pkt.flags)?;
        output.write_packet(raw_packet, stream, Rational::new(pkt.time_base_num, pkt.time_base_den))?;
    }
    Ok(())
}

/// The encoder's thread: takes pictures until there are no more, and the sound along with them.
/// Checks abort and drains audio after every single encoded frame so slow encoders neither stall
/// abort nor overflow the mixer's ring buffer.
fn encode(
    mut backend: VideoBackend,
    stream: usize,
    mut sound: Option<Sound>,
    mut output: Output,
    fps: u32,
    queue: &(Mutex<PictureQueue>, Condvar),
    done: &FrameReturn,
) -> Result<WorkerReturn> {
    let mut last_picture: Option<Frame> = None;
    loop {
        let item = {
            let (lock, cv) = queue;
            let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
            if q.aborted {
                return Ok(backend.into_helper());
            }
            if q.pending.is_empty() && !q.closed {
                let (guard, _) = cv.wait_timeout(q, Duration::from_millis(10)).unwrap_or_else(|e| e.into_inner());
                q = guard;
            }
            if q.aborted {
                return Ok(backend.into_helper());
            }
            match q.pending.pop_front() {
                Some(item) => {
                    cv.notify_all();
                    Some(item)
                }
                None if q.closed => break,
                None => None,
            }
        };
        if let Some(item) = item {
            match (&mut backend, item.payload) {
                (VideoBackend::Local(video), PicturePayload::Local(frame)) => {
                    let mut picture = video.prepare(&frame)?;
                    if let FrameReturn::Local(tx) = done {
                        let _ = tx.send(frame);
                    }
                    if video.vfr_pts {
                        if is_aborted(queue) {
                            return Ok(backend.into_helper());
                        }
                        let pts = item.end_frame.saturating_sub(1) as i64;
                        video.encode_frame(&mut picture, pts, &mut output, stream)?;
                        video.written = item.end_frame as i64;
                        last_picture = Some(picture);
                        if let Some(sound) = &mut sound {
                            sound.follow(&mut output)?;
                        }
                    } else {
                        for pts in item.start_frame..item.end_frame {
                            if is_aborted(queue) {
                                return Ok(backend.into_helper());
                            }
                            video.encode_frame(&mut picture, pts as i64, &mut output, stream)?;
                            video.written = (pts + 1) as i64;
                            if let Some(sound) = &mut sound {
                                sound.follow(&mut output)?;
                            }
                        }
                    }
                }
                #[cfg(target_os = "linux")]
                (VideoBackend::Remote { kind, helper, packet, written }, PicturePayload::RingSlot(slot)) => {
                    for pts in item.start_frame..item.end_frame {
                        if is_aborted(queue) {
                            if let FrameReturn::Ring(tx) = done {
                                let _ = tx.send(slot);
                            }
                            return Ok(backend.into_helper());
                        }
                        let packets = match helper.encode_slot(slot, pts as i64) {
                            Ok(p) => p,
                            Err(err) => {
                                if let FrameReturn::Ring(tx) = done {
                                    let _ = tx.send(slot);
                                }
                                return Err(crate::sys::linux::gpu_helper::helper_error_context(kind, err));
                            }
                        };
                        write_wire_packets(packets, packet, &mut output, stream)?;
                        *written = (pts + 1) as i64;
                        if let Some(sound) = &mut sound {
                            sound.follow(&mut output)?;
                        }
                    }
                    if let FrameReturn::Ring(tx) = done {
                        let _ = tx.send(slot);
                    }
                }
                #[cfg(target_os = "linux")]
                _ => bail!("internal error: mismatched video backend and frame payload"),
            }
        } else if let Some(sound) = &mut sound {
            sound.follow(&mut output)?;
        }
    }
    if is_aborted(queue) {
        return Ok(backend.into_helper());
    }
    let target_end = queue.0.lock().unwrap_or_else(|e| e.into_inner()).target_end_frame;
    if backend.is_vfr_pts()
        && let Some(target_end) = target_end
        && let Some(mut last) = last_picture
        && (backend.written() as u64) < target_end
        && let VideoBackend::Local(video) = &mut backend
    {
        let pts = target_end.saturating_sub(1) as i64;
        video.encode_frame(&mut last, pts, &mut output, stream)?;
        video.written = target_end as i64;
    }
    match &mut backend {
        VideoBackend::Local(video) => {
            video.encoder.encode(None, &mut output, stream)?;
        }
        #[cfg(target_os = "linux")]
        VideoBackend::Remote { kind, helper, packet, .. } => {
            let packets = helper
                .flush()
                .map_err(|err| crate::sys::linux::gpu_helper::helper_error_context(kind, err))?;
            write_wire_packets(packets, packet, &mut output, stream)?;
        }
    }
    if let Some(sound) = &mut sound {
        // No longer than the pictures.
        let pictures = backend.written() * i64::from(AudioMixer::SAMPLE_RATE) / i64::from(fps);
        let heard = AudioMixer::ns_to_frames(sound.clock.elapsed_ns());
        sound.finish(heard.min(pictures), &mut output)?;
    }
    output.finish()?;
    Ok(backend.into_helper())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_ffmpeg::{DecodeOptions, Decoder, Input, Kind, Packet};

    fn empty_worker_return() -> WorkerReturn {
        #[cfg(target_os = "linux")]
        {
            None
        }
    }

    #[test]
    fn late_frames_are_made_up_for() {
        assert_eq!(frames_due(0, 30), 1);
        assert_eq!(frames_due(33_000_000, 30), 1);
        assert_eq!(frames_due(34_000_000, 30), 2);
        assert_eq!(frames_due(60_000_000_000 - 1, 60), 3600);
        assert_eq!(frames_due(-5, 60), 1);
    }

    #[test]
    fn encoder_ladder_orders_hardware_first_and_honors_require_hardware() {
        let codecs = ["libx264", "h264_vaapi", "h264_nvenc", "h264_v4l2m2m", "libopenh264"];
        let renders = vec![PathBuf::from("/dev/dri/renderD128")];

        let hw_only = build_encoder_candidates(&codecs, &renders, true);
        assert_eq!(hw_only, vec![Mp4EncoderKind::Nvenc, Mp4EncoderKind::V4l2M2m]);
        assert!(hw_only.iter().all(Mp4EncoderKind::is_hardware));

        let with_sw = build_encoder_candidates(&codecs, &renders, false);
        assert_eq!(
            with_sw,
            vec![
                Mp4EncoderKind::Nvenc,
                Mp4EncoderKind::V4l2M2m,
                Mp4EncoderKind::SoftwareX264,
                Mp4EncoderKind::SoftwareOpenH264,
            ]
        );
    }

    #[test]
    fn encoder_ladder_excludes_vaapi_even_when_render_nodes_exist() {
        let codecs = ["h264_vaapi", "libx264"];
        let renders = vec![PathBuf::from("/dev/dri/renderD128")];
        assert!(build_encoder_candidates(&codecs, &renders, true).is_empty());
        assert_eq!(build_encoder_candidates(&codecs, &renders, false), vec![Mp4EncoderKind::SoftwareX264]);
        assert!(build_encoder_candidates(&codecs, &[], true).is_empty());
        assert_eq!(build_encoder_candidates(&codecs, &[], false), vec![Mp4EncoderKind::SoftwareX264]);
    }

    #[test]
    fn automatic_startup_fallback_and_require_hardware_are_deterministic() {
        let candidates = vec![
            Mp4EncoderKind::Nvenc,
            Mp4EncoderKind::V4l2M2m,
            Mp4EncoderKind::SoftwareX264,
        ];

        // 1. Probe success followed by HelperStart failure falls through to the next candidate.
        let tried = std::cell::RefCell::new(Vec::new());
        let chosen = start_automatic(
            candidates.clone(),
            false,
            |k| {
                tried.borrow_mut().push(("probe", k.clone()));
                if *k == Mp4EncoderKind::V4l2M2m {
                    bail!("v4l2 device missing");
                }
                Ok(())
            },
            |k| {
                tried.borrow_mut().push(("start", k.clone()));
                if *k == Mp4EncoderKind::Nvenc {
                    return Err(StartError::HelperStart(anyhow!("helper spawn failed")));
                }
                Ok(k.clone())
            },
        )
        .unwrap();
        assert_eq!(chosen, Mp4EncoderKind::SoftwareX264);
        assert_eq!(
            *tried.borrow(),
            vec![
                ("probe", Mp4EncoderKind::Nvenc),
                ("start", Mp4EncoderKind::Nvenc),
                ("probe", Mp4EncoderKind::V4l2M2m),
                ("probe", Mp4EncoderKind::SoftwareX264),
                ("start", Mp4EncoderKind::SoftwareX264),
            ]
        );

        // 2. Fatal non-helper error aborts immediately without trying later candidates.
        let mut started = Vec::new();
        let fatal = start_automatic(
            candidates.clone(),
            false,
            |_| Ok(()),
            |k| {
                started.push(k.clone());
                Err::<Mp4EncoderKind, _>(StartError::Fatal(anyhow!("disk full")))
            },
        )
        .unwrap_err();
        assert!(format!("{fatal:#}").contains("disk full"), "{fatal:#}");
        assert_eq!(started, vec![Mp4EncoderKind::Nvenc]);

        // 3. require_hardware: true fails cleanly when all hardware candidates fail probe or helper start.
        let hw_only = vec![Mp4EncoderKind::Nvenc, Mp4EncoderKind::V4l2M2m];
        let err = start_automatic(
            hw_only,
            true,
            |_| Ok(()),
            |k| Err::<Mp4EncoderKind, _>(StartError::HelperStart(anyhow!("{} failed", k.codec()))),
        )
        .unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("No working hardware H.264 encoder"), "{msg}");
        assert!(msg.contains("h264_nvenc failed"), "{msg}");
        assert!(msg.contains("h264_v4l2m2m failed"), "{msg}");
    }

    #[test]
    fn temp_output_path_stays_in_same_dir_with_same_extension() {
        let p = temp_output_path(Path::new("/var/tmp/clip.mp4"));
        assert_eq!(p.parent(), Some(Path::new("/var/tmp")));
        assert_eq!(p.extension().and_then(|e| e.to_str()), Some("mp4"));
        assert_ne!(p, Path::new("/var/tmp/clip.mp4"));
    }

    #[test]
    fn every_encoder_gets_its_own_options() {
        let automatic = VideoChoice::Automatic { bitrate: 1000, require_hardware: false };
        let options = |kind: &Mp4EncoderKind| kind.options(&automatic).iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ");
        let vaapi = Mp4EncoderKind::Vaapi { render_device: PathBuf::from("/dev/dri/renderD128") };
        assert_eq!(options(&vaapi), "maxrate=1000 bufsize=2000");
        assert_eq!(options(&Mp4EncoderKind::Nvenc), "preset=p4 maxrate=1000 bufsize=2000");
        assert_eq!(options(&Mp4EncoderKind::V4l2M2m), "");
        assert_eq!(options(&Mp4EncoderKind::SoftwareX264), "preset=veryfast tune=zerolatency maxrate=1000 bufsize=2000");
        assert_eq!(options(&Mp4EncoderKind::SoftwareOpenH264), "");
    }

    #[test]
    fn a_chosen_graphics_card_encoder_builds_no_frame_on_a_later_one() {
        for (encoder, _) in GRAPHICS_CARD {
            let video = VideoChoice::GraphicsCard { encoder, bitrate: 1000 };
            assert!(video.chosen().unwrap().options(&video).contains(&("bf", "0".to_owned())), "{encoder:?}");
        }
        let quick_sync = VideoChoice::GraphicsCard { encoder: GraphicsCardEncoder::QuickSyncH264, bitrate: 1000 };
        let options = quick_sync.chosen().unwrap().options(&quick_sync);
        assert_eq!(options, [("preset", "medium"), ("maxrate", "1500"), ("bufsize", "2000"), ("bf", "0")].map(|(k, v)| (k, v.to_owned())));
    }

    #[test]
    fn va_api_is_tried_on_every_graphics_card_and_has_no_other_take_its_place() {
        let video = VideoChoice::GraphicsCard { encoder: GraphicsCardEncoder::VaapiH264, bitrate: 1000 };
        let devices = ["/dev/dri/renderD128", "/dev/dri/renderD129"].map(PathBuf::from);
        let kinds = video.candidates(&devices).unwrap();
        assert_eq!(kinds, devices.clone().map(|render_device| Mp4EncoderKind::Vaapi { render_device }));
        assert_eq!(kinds[0].options(&video), [("maxrate", "1500"), ("bufsize", "2000"), ("bf", "0")].map(|(k, v)| (k, v.to_owned())));
        assert_eq!(AUTOMATIC.candidates(&devices), None);
        assert_eq!(CHOSEN[0].candidates(&devices), Some(vec![Mp4EncoderKind::SoftwareX264]));
        if !available() {
            return;
        }
        let dir = sharex_test_support::temp_dir("mp4-va-api-missing");
        let path = dir.join("a.mp4");
        let s = Mp4Settings { video, ..settings() };
        assert!(Mp4Writer::start(s, &[], temp_output_path(&path), path.clone(), None).is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    }

    #[test]
    fn a_chosen_encoder_gets_a_preset_and_a_constant_quality_instead_of_a_bit_rate() {
        for video in [VideoChoice::X264 { preset: FFmpegPreset::slow, crf: 21 }, VideoChoice::X265 { preset: FFmpegPreset::slow, crf: 21 }] {
            let kind = video.chosen().unwrap();
            assert_eq!(video.bit_rate(), 0);
            assert_eq!(kind.options(&video), [("preset", "slow".to_owned()), ("tune", "zerolatency".to_owned()), ("crf", "21".to_owned())]);
        }
        let x264_zero = VideoChoice::X264 { preset: FFmpegPreset::veryfast, crf: 0 };
        assert_eq!(
            x264_zero.chosen().unwrap().options(&x264_zero),
            [("preset", "veryfast".to_owned()), ("tune", "zerolatency".to_owned()), ("crf", "0".to_owned())]
        );
        let x265_zero = VideoChoice::X265 { preset: FFmpegPreset::veryfast, crf: 0 };
        assert_eq!(
            x265_zero.chosen().unwrap().options(&x265_zero),
            [("preset", "veryfast".to_owned()), ("tune", "zerolatency".to_owned()), ("x265-params", "lossless=1".to_owned())]
        );
    }

    #[test]
    fn the_recording_options_leave_the_encoder_automatic() {
        for require_hardware_encoder in [false, true] {
            let options = RecordingOptions { frames_per_second: 0, video_bitrate: 5_000_000, audio_bitrate: 128_000, require_hardware_encoder, ..Default::default() };
            let s = Mp4Settings::from_options(&options, 640, 360).unwrap();
            assert_eq!(
                s,
                Mp4Settings {
                    width: 640,
                    height: 360,
                    fps: 1,
                    video: VideoChoice::Automatic { bitrate: 5_000_000, require_hardware: require_hardware_encoder },
                    container: Container::Mp4,
                    sound_codec: SoundCodec::Aac,
                    audio_bitrate: 128_000,
                }
            );
            assert_eq!(s.video.chosen(), None);
        }
    }

    /// The libraries are there on every system ShareX has a pinned build for; Intel Macs have none.
    fn available() -> bool {
        let available = sharex_ffmpeg::init().is_ok();
        assert!(available || cfg!(all(target_os = "macos", target_arch = "x86_64")));
        available
    }

    const SIZE: (u32, u32) = (322, 180);

    const AUTOMATIC: VideoChoice = VideoChoice::Automatic { bitrate: 4_000_000, require_hardware: false };
    const CHOSEN: [VideoChoice; 2] = [VideoChoice::X264 { preset: FFmpegPreset::veryfast, crf: 18 }, VideoChoice::X265 { preset: FFmpegPreset::veryfast, crf: 18 }];

    const GRAPHICS_CARD: [(GraphicsCardEncoder, &str); 6] = [
        (GraphicsCardEncoder::NvencH264, "h264"),
        (GraphicsCardEncoder::NvencH265, "hevc"),
        (GraphicsCardEncoder::AmfH264, "h264"),
        (GraphicsCardEncoder::AmfH265, "hevc"),
        (GraphicsCardEncoder::QuickSyncH264, "h264"),
        (GraphicsCardEncoder::QuickSyncH265, "hevc"),
    ];

    /// The graphics card's encoders that work on this computer, with their codecs.
    fn graphics_card_choices() -> Vec<(VideoChoice, &'static str)> {
        let choices = GRAPHICS_CARD.map(|(encoder, codec)| (VideoChoice::GraphicsCard { encoder, bitrate: 4_000_000 }, codec));
        let works = |video: &VideoChoice| try_encoder(&video.chosen().unwrap(), &Mp4Settings { video: *video, ..settings() }).is_ok();
        choices.into_iter().filter(|(video, _)| works(video)).collect()
    }

    fn settings() -> Mp4Settings {
        Mp4Settings { width: SIZE.0, height: SIZE.1, fps: 30, video: AUTOMATIC, container: Container::Mp4, sound_codec: SoundCodec::Aac, audio_bitrate: 192_000 }
    }

    fn plain(bgra: [u8; 4]) -> Vec<u8> {
        bgra.repeat((SIZE.0 * SIZE.1) as usize)
    }

    /// The RGB of the middle of each picture, with its time in seconds.
    fn pictures(path: &Path, codec: &str) -> Vec<(f64, [u8; 3])> {
        let mut file = Input::open(path).unwrap();
        assert_eq!(file.best(Kind::Audio).unwrap().codec, "aac");
        let s = file.best(Kind::Video).unwrap().clone();
        assert_eq!((s.codec.as_str(), s.width, s.height), (codec, SIZE.0, SIZE.1));
        let mut decoder = Decoder::open(&file, s.index, DecodeOptions::default()).unwrap();
        let (mut scaler, mut packet, mut found, mut more) = (Scaler::default(), Packet::new().unwrap(), Vec::new(), true);
        while more {
            more = file.read(&mut packet).unwrap();
            if more && packet.stream() != s.index {
                continue;
            }
            decoder.send(more.then_some(&packet)).unwrap();
            while let Some(f) = decoder.receive().unwrap() {
                assert_eq!((f.color_space(), f.color_range()), (sys::AVCOL_SPC_BT709, sys::AVCOL_RANGE_MPEG));
                let rgb = scaler.convert(&f, sys::AV_PIX_FMT_RGBA, SIZE.0, SIZE.1).unwrap();
                let at = 90 * rgb.stride(0) as usize + 160 * 4;
                let p = &rgb.plane(0, SIZE.1 as usize).unwrap()[at..at + 3];
                found.push(((f.timestamp() - s.start) as f64 * s.time_base.as_f64(), [p[0], p[1], p[2]]));
            }
        }
        found
    }

    /// What [`Sound`] hears: a tone for 10 ms from `ms` on the computer's clock.
    fn tone(mixer: &AudioMixer, ms: i64) {
        let first = ms * 48;
        let samples: Vec<f32> = (0..480).flat_map(|i| [((first + i) as f32 / 48_000.0 * 440.0 * std::f32::consts::TAU).sin() * 0.5; 2]).collect();
        mixer.write(AudioMixer::SOURCE_SYSTEM, ms * 1_000_000, 480, &samples, 1.0, false);
    }

    /// 1.5 s that have passed, with a tone all along; `paused_at` puts a pause of 2 s there.
    fn heard_for_a_second_and_a_half(paused_at: Option<i64>) -> (Arc<AudioMixer>, Arc<RecordingClock>) {
        let clock = Arc::new(RecordingClock::new());
        clock.start(0);
        let mixer = Arc::new(AudioMixer::new(Arc::clone(&clock)));
        let mut now = 0;
        while clock.elapsed_at(now * 1_000_000) < 1_500_000_000 {
            if paused_at == Some(now) {
                clock.pause_at(now * 1_000_000);
                now += 2_000;
                clock.resume_at(now * 1_000_000);
            }
            tone(&mixer, now);
            now += 10;
        }
        clock.stop_at(now * 1_000_000);
        assert_eq!(clock.elapsed_ns(), 1_500_000_000);
        (mixer, clock)
    }

    /// The sound of the file: as long as the pictures, and the tone to its end.
    fn assert_tone(path: &Path) {
        let mut reader = sharex_media::sound::SoundReader::open(path, 48_000, Some(1)).unwrap();
        let mut heard = Vec::new();
        while reader.read(&mut heard).unwrap() {}
        assert!((heard.len() as f64 / 48_000.0 - 1.5).abs() < 0.05, "{}", heard.len());
        for part in [4_800..60_000, 60_000..69_000] {
            let loud = (heard[part.clone()].iter().map(|s| s * s).sum::<f32>() / part.len() as f32).sqrt();
            // Both channels in one are as loud as two tones added up.
            assert!((loud - 0.5).abs() < 0.02, "{part:?}: {loud}");
        }
    }

    #[test]
    fn a_recording_shows_each_picture_from_its_time_with_its_colour_and_sound() {
        if !available() {
            return;
        }
        // On a computer with a graphics card its encoder is tried too.
        let kinds = [Mp4EncoderKind::Nvenc, Mp4EncoderKind::SoftwareX264];
        for kind in kinds.into_iter().filter(|kind| *kind == Mp4EncoderKind::SoftwareX264 || try_encoder(kind, &settings()).is_ok()) {
            record(&kind, AUTOMATIC, "h264", None);
        }
    }

    #[test]
    fn a_chosen_encoder_records_its_codec_with_and_without_a_pause() {
        if !available() {
            return;
        }
        for (video, codec) in CHOSEN.into_iter().zip(["h264", "hevc"]).chain(graphics_card_choices()) {
            for paused_at in [None, Some(800)] {
                record(&video.chosen().unwrap(), video, codec, paused_at);
            }
        }
    }

    fn record(kind: &Mp4EncoderKind, video: VideoChoice, codec: &str, paused_at: Option<i64>) {
        let dir = sharex_test_support::temp_dir("mp4-recording");
        let path = dir.join("ä b.mp4");
        let (mixer, clock) = heard_for_a_second_and_a_half(paused_at);
        let s = Mp4Settings { video, ..settings() };
        let sound = Some((mixer, clock));
        // A chosen encoder is found the way a recording finds it.
        let mut mp4 = match video.chosen() {
            Some(_) => Mp4Writer::start(s, &[], temp_output_path(&path), path.clone(), sound),
            None => Mp4Writer::start_with(kind, s, temp_output_path(&path), path.clone(), sound),
        }
        .unwrap();
        assert_eq!(mp4.info(), kind.info());
        let explicit = mp4.is_explicit();
        // Red, green a third of a second later than its turn, blue and white.
        let colours = [([0, 0, 220, 255], [220, 0, 0]), ([0, 200, 0, 255], [0, 200, 0]), ([210, 0, 0, 255], [0, 0, 210]), ([255; 4], [255; 3])];
        let starts = [0i64, 700, 1000, 1200];
        for ((bgra, _), ms) in colours.iter().zip(starts) {
            assert!(mp4.write_bgra(&plain(*bgra), ms * 1_000_000).unwrap());
            assert!(!mp4.write_bgra(&plain(*bgra), ms * 1_000_000).unwrap(), "that frame is there already");
        }
        mp4.write_bgra(&plain(colours[3].0), 1_500_000_000 - 1).unwrap();
        mp4.finish(false).unwrap();

        let shown = pictures(&path, codec);
        if explicit {
            assert_eq!(shown.len(), 5);
            let expected = [
                (0.0, colours[0].1),
                (21.0 / 30.0, colours[1].1),
                (1.0, colours[2].1),
                (36.0 / 30.0, colours[3].1),
                (44.0 / 30.0, colours[3].1),
            ];
            for (n, ((time, rgb), (want_time, wanted))) in shown.iter().zip(expected).enumerate() {
                assert!((time - want_time).abs() < 0.001, "{n}: {time} != {want_time}");
                assert!(rgb.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 6), "{n}: {rgb:?}, not {wanted:?}");
            }
        } else {
            assert_eq!(shown.len(), 45);
            for (n, (time, rgb)) in shown.iter().enumerate() {
                assert!((time - n as f64 / 30.0).abs() < 0.001, "{n}: {time}");
                // A late picture is shown for the frames that were missed before it too.
                let ends = [1, 22, 31, 45];
                let wanted = colours[ends.iter().position(|&end| n < end).unwrap()].1;
                assert!(rgb.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 6), "{n}: {rgb:?}, not {wanted:?}");
            }
        }
        assert_tone(&path);
        // The index is at the front, so it plays while it loads.
        let bytes = fs::read(&path).unwrap();
        let at = |name: &[u8]| bytes.windows(4).position(|w| w == name).unwrap();
        assert!(at(b"moov") < at(b"mdat"));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }

    /// As a screen on which nothing happens. An encoder that keeps to its bit rate whatever it is given fills the file with
    /// nothing, and one that writes a single key frame makes seeking slow.
    #[test]
    fn a_still_picture_takes_little_room_and_has_key_frames() {
        if !available() {
            return;
        }
        let still: Vec<u8> = (0..1280 * 720u32).flat_map(|i| [(i % 251) as u8, (i / 1280 % 241) as u8, (i % 239) as u8, 255]).collect();
        for (video, _) in graphics_card_choices() {
            let kind = video.chosen().unwrap();
            let dir = sharex_test_support::temp_dir("mp4-still");
            let path = dir.join("still.mp4");
            let VideoChoice::GraphicsCard { encoder, .. } = video else { unreachable!() };
            let video = VideoChoice::GraphicsCard { encoder, bitrate: 10_000_000 };
            let s = Mp4Settings { width: 1280, height: 720, video, ..settings() };
            let mut mp4 = Mp4Writer::start(s, &[], temp_output_path(&path), path.clone(), None).unwrap();
            for n in 0..300i64 {
                assert!(mp4.write_bgra(&still, n * 1_000_000_000 / 30 + 1_000_000).unwrap());
            }
            mp4.finish(false).unwrap();
            let mut file = Input::open(&path).unwrap();
            let mut packet = Packet::new().unwrap();
            let (mut packets, mut keys) = (0, 0);
            while file.read(&mut packet).unwrap() {
                packets += 1;
                keys += packet.flags() & sys::AV_PKT_FLAG_KEY as i32;
            }
            let bytes = fs::metadata(&path).unwrap().len();
            println!("{}: {bytes} bytes, {packets} frames, {keys} key frames", kind.codec());
            assert!(packets >= 299 && (5..=6).contains(&keys), "{}: {keys} key frames in {packets}", kind.codec());
            assert!(bytes < 10_000_000 * 10 / 8 / 2, "{}: {bytes} bytes for a still picture", kind.codec());
        }
    }

    #[test]
    fn an_aborted_or_dropped_recording_leaves_nothing() {
        if !available() {
            return;
        }
        let dir = sharex_test_support::temp_dir("mp4-aborted");
        let path = dir.join("a.mp4");
        for video in [AUTOMATIC].into_iter().chain(CHOSEN) {
            for finish in [true, false] {
                let s = Mp4Settings { video, ..settings() };
                let mut mp4 = Mp4Writer::start(s, &[], temp_output_path(&path), path.clone(), None).unwrap();
                mp4.write_bgra(&plain([1, 2, 3, 255]), 500_000_000).unwrap();
                if finish {
                    assert!(mp4.finish(true).is_err());
                } else {
                    drop(mp4);
                }
                assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "{video:?} {finish}");
            }
        }
    }

    #[test]
    fn a_chosen_encoder_that_fails_is_an_error_and_no_other_takes_its_place() {
        if !available() {
            return;
        }
        let dir = sharex_test_support::temp_dir("mp4-chosen-fails");
        let path = dir.join("a.mp4");
        for video in CHOSEN {
            // Neither takes an odd width with a quarter of the colours.
            let s = Mp4Settings { width: SIZE.0 + 1, video, ..settings() };
            let error = Mp4Writer::start(s, &[], temp_output_path(&path), path.clone(), None).err().expect("an odd width");
            let chosen = video.chosen().unwrap().info().name;
            assert!(format!("{error:#}").starts_with(&format!("The chosen encoder, {chosen}, cannot record this: ")), "{error:#}");
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "{video:?}");
        }
    }

    #[test]
    fn a_start_that_fails_after_the_file_is_made_leaves_nothing() {
        if !available() {
            return;
        }
        let dir = sharex_test_support::temp_dir("mp4-start-fails");
        let path = dir.join("a.mp4");
        // Without the trial that `start` makes first, the odd width is noticed when the file is there already.
        let s = Mp4Settings { width: SIZE.0 + 1, ..settings() };
        assert!(Mp4Writer::start_with(&Mp4EncoderKind::SoftwareX264, s, temp_output_path(&path), path.clone(), None).is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    }

    #[test]
    fn a_picture_that_is_too_small_is_an_error() {
        if !available() {
            return;
        }
        let dir = sharex_test_support::temp_dir("mp4-small");
        let path = dir.join("a.mp4");
        let mut mp4 = Mp4Writer::start(settings(), &[], temp_output_path(&path), path, None).unwrap();
        assert!(mp4.write_bgra(&[0; 16], 0).is_err());
    }

    #[test]
    fn from_options_maps_automatic_x264_and_x265_options() {
        let auto_opts = RecordingOptions {
            frames_per_second: 60,
            video_bitrate: 8_000_000,
            audio_bitrate: 192_000,
            require_hardware_encoder: true,
            video_encoder: ScreenRecordVideoEncoder::Automatic,
            video_preset: FFmpegPreset::slow,
            video_crf: 18,
            ..Default::default()
        };
        assert_eq!(
            Mp4Settings::from_options(&auto_opts, 1280, 720).unwrap().video,
            VideoChoice::Automatic {
                bitrate: 8_000_000,
                require_hardware: true,
            }
        );

        let x264_opts = RecordingOptions {
            video_encoder: ScreenRecordVideoEncoder::FFmpegX264,
            video_preset: FFmpegPreset::faster,
            video_crf: 21,
            ..auto_opts.clone()
        };
        assert_eq!(
            Mp4Settings::from_options(&x264_opts, 1280, 720).unwrap().video,
            VideoChoice::X264 { preset: FFmpegPreset::faster, crf: 21 }
        );

        let x265_opts = RecordingOptions {
            video_encoder: ScreenRecordVideoEncoder::FFmpegX265,
            video_preset: FFmpegPreset::medium,
            video_crf: 99,
            ..auto_opts.clone()
        };
        assert_eq!(
            Mp4Settings::from_options(&x265_opts, 1280, 720).unwrap().video,
            VideoChoice::X265 { preset: FFmpegPreset::medium, crf: 51 }
        );

        // The graphics card's have the bit rate, and no constant quality.
        let nvenc = RecordingOptions { video_encoder: ScreenRecordVideoEncoder::FFmpegNvencH264, ..x265_opts.clone() };
        let video = Mp4Settings::from_options(&nvenc, 1280, 720).unwrap().video;
        assert_eq!(video, VideoChoice::GraphicsCard { encoder: GraphicsCardEncoder::NvencH264, bitrate: 8_000_000 });
        assert_eq!(video.chosen(), Some(Mp4EncoderKind::Nvenc));
        assert_eq!(video.bit_rate(), 8_000_000);
        assert_eq!(Mp4Settings::from_options(&nvenc, 1280, 720).unwrap().key_interval(), 120);
        assert_eq!(Mp4Settings::from_options(&auto_opts, 1280, 720).unwrap().key_interval(), 0, "as it was");

        // Nothing else takes the place of Windows' own.
        for video_encoder in [ScreenRecordVideoEncoder::MediaFoundationH264, ScreenRecordVideoEncoder::MediaFoundationH265] {
            let windows = RecordingOptions { video_encoder, ..x265_opts.clone() };
            assert!(Mp4Settings::from_options(&windows, 1280, 720).is_err());
        }
    }

    #[test]
    fn usable_builtin_encoders_and_probe_clean_up_temp_files() {
        if !available() {
            return;
        }
        let usable = usable_builtin_encoders().unwrap();
        assert_eq!(usable[0], ScreenRecordVideoEncoder::Automatic);
        assert_eq!(usable.contains(&ScreenRecordVideoEncoder::FFmpegX264), Encoder::exists("libx264"));
        assert_eq!(usable.contains(&ScreenRecordVideoEncoder::FFmpegX265), Encoder::exists("libx265"));

        let base = RecordingOptions {
            output_path: PathBuf::from("probe.mp4"),
            frames_per_second: 30,
            video_bitrate: 4_000_000,
            audio_bitrate: 192_000,
            require_hardware_encoder: false,
            capture_system_audio: true,
            capture_microphone: false,
            ..Default::default()
        };
        for (encoder, want_codec) in [
            // The graphics card's, on a computer that has one.
            (ScreenRecordVideoEncoder::Automatic, "H.264"),
            (ScreenRecordVideoEncoder::FFmpegX264, "libx264"),
            (ScreenRecordVideoEncoder::FFmpegX265, "libx265"),
        ] {
            if !usable.contains(&encoder) {
                continue;
            }
            for audio in [false, true] {
                let opts = RecordingOptions {
                    video_encoder: encoder,
                    video_preset: FFmpegPreset::ultrafast,
                    video_crf: 26,
                    capture_system_audio: audio,
                    ..base.clone()
                };
                let info = probe_ffmpeg_encoder(&opts, 321, 181, &[]).unwrap();
                assert!(info.name.contains(want_codec), "{encoder:?}: {}", info.name);
            }
        }
    }

    #[test]
    fn rename_failure_on_finish_removes_the_temp_file() {
        if !available() {
            return;
        }
        let dir = sharex_test_support::temp_dir("mp4-rename-fails");
        // Make final_path an existing directory so fs::rename fails cleanly like a disk/path error.
        let final_dir = dir.join("already-a-dir");
        fs::create_dir(&final_dir).unwrap();
        let temp = temp_output_path(&final_dir);
        let mut mp4 = Mp4Writer::start(settings(), &[], temp.clone(), final_dir.clone(), None).unwrap();
        mp4.write_bgra(&plain([10, 20, 30, 255]), 0).unwrap();
        assert!(mp4.finish(false).is_err());
        assert!(!temp.exists(), "stray temp file left behind: {}", temp.display());
    }

    #[test]
    fn an_encoder_thread_failure_mid_recording_fails_finish_and_removes_temp() {
        if !available() {
            return;
        }
        let dir = sharex_test_support::temp_dir("mp4-thread-fails");
        let final_path = dir.join("out.mp4");
        let temp_path = temp_output_path(&final_path);
        fs::write(&temp_path, b"partial").unwrap();

        let queue = PictureQueue::new(WAITING_EXPLICIT);
        let worker_queue = Arc::clone(&queue);
        let (_done, spare) = channel();
        let (accepted_tx, accepted_rx) = channel();
        let thread = std::thread::spawn(move || {
            let (lock, cv) = &*worker_queue;
            let mut q = lock.lock().unwrap();
            while q.pending.is_empty() && !q.closed {
                q = cv.wait(q).unwrap();
            }
            let _item = q.pending.pop_front().unwrap();
            q.closed = true;
            q.aborted = true;
            cv.notify_all();
            drop(q);
            let _ = accepted_tx.send(());
            bail!("simulated encoder failure");
        });

        let mut mp4 = Mp4Writer {
            info: Mp4EncoderKind::SoftwareX264.info(),
            fps: 30,
            explicit: true,
            written: 0,
            queue,
            #[cfg(target_os = "linux")]
            abort_flag: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            spare: FramePool::Local { spare, size: SIZE },
            thread: Some(thread),
            #[cfg(target_os = "linux")]
            helper: None,
            #[cfg(target_os = "linux")]
            is_gpu: false,
            #[cfg(target_os = "linux")]
            temp_pin: None,
            #[cfg(all(test, target_os = "linux"))]
            helper_pid: None,
            failure: None,
            temp_path: temp_path.clone(),
            final_path: final_path.clone(),
        };

        assert!(mp4.write_bgra(&plain([1, 2, 3, 255]), 0).unwrap());
        accepted_rx.recv().unwrap();

        let mut step = 1i64;
        let first_err = loop {
            match mp4.write_bgra(&plain([4, 5, 6, 255]), step * 100_000_000) {
                Ok(_) => {
                    step += 1;
                    assert!(step < 200, "encoder thread did not exit");
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(err) => break err,
            }
        };
        let reason = format!("{first_err:#}");
        assert!(reason.contains("simulated encoder failure"), "{reason}");

        let later_err = mp4
            .write_bgra(&plain([7, 8, 9, 255]), (step + 1) * 100_000_000)
            .expect_err("later write_bgra must still report the encoder error");
        assert_eq!(format!("{later_err:#}"), reason);

        let finish_err = mp4
            .finish(false)
            .expect_err("finish must return the encoder error instead of renaming");
        assert_eq!(format!("{finish_err:#}"), reason);
        assert!(!temp_path.exists(), "temp file must be removed: {}", temp_path.display());
        assert!(!final_path.exists(), "final file must not be created: {}", final_path.display());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    }

    #[test]
    fn sustained_overload_keeps_timestamps_audio_and_fast_stop() {
        if !available() || !Encoder::exists("libx265") {
            return;
        }
        let dir = sharex_test_support::temp_dir("mp4-overload");
        let path = dir.join("overload.mp4");
        let w = 320u32;
        let h = 180u32;
        let fps = 60u32;
        let clock = Arc::new(RecordingClock::new());
        let mixer = Arc::new(AudioMixer::new(Arc::clone(&clock)));

        let s = Mp4Settings {
            width: w,
            height: h,
            fps,
            video: VideoChoice::X265 { preset: FFmpegPreset::ultrafast, crf: 28 },
            container: Container::Mp4,
            sound_codec: SoundCodec::Aac,
            audio_bitrate: 192_000,
        };
        let mut mp4 = Mp4Writer::start(s, &[], temp_output_path(&path), path.clone(), Some((Arc::clone(&mixer), Arc::clone(&clock)))).unwrap();
        // As a recording does: opening the encoder can take a second on a busy computer, and sound that comes after it was due
        // is left out.
        let t0 = RecordingClock::now_ns();
        clock.start(t0);
        let frame = [0, 128, 255, 255].repeat((w * h) as usize);
        let timestamps_ms = [0i64, 500, 1_000, 1_500, 2_000, 2_400];
        // Run across 2.4 s on the real monotonic clock so the mixer's 2.0 s ring must be drained continuously.
        let mut next_audio_ms = 0i64;
        for &ms in &timestamps_ms {
            while clock.elapsed_ns() < ms * 1_000_000 {
                let target_ms = (clock.elapsed_ns() / 1_000_000) + 10;
                while next_audio_ms <= target_ms {
                    let first = next_audio_ms * 48;
                    let samples: Vec<f32> = (0..480)
                        .flat_map(|i| [((first + i) as f32 / 48_000.0 * 440.0 * std::f32::consts::TAU).sin() * 0.5; 2])
                        .collect();
                    mixer.write(AudioMixer::SOURCE_SYSTEM, t0 + next_audio_ms * 1_000_000, 480, &samples, 1.0, false);
                    next_audio_ms += 10;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(mp4.write_bgra(&frame, ms * 1_000_000).unwrap());
        }
        clock.stop_at(t0 + 2_400_000_000);
        while next_audio_ms <= 2_400 {
            let first = next_audio_ms * 48;
            let samples: Vec<f32> = (0..480)
                .flat_map(|i| [((first + i) as f32 / 48_000.0 * 440.0 * std::f32::consts::TAU).sin() * 0.5; 2])
                .collect();
            mixer.write(AudioMixer::SOURCE_SYSTEM, t0 + next_audio_ms * 1_000_000, 480, &samples, 1.0, false);
            next_audio_ms += 10;
        }
        let stop_start = std::time::Instant::now();
        mp4.finish(false).unwrap();
        let stop_elapsed = stop_start.elapsed();
        assert!(stop_elapsed < Duration::from_secs(2), "stop took too long: {stop_elapsed:?}");

        let mut file = Input::open(&path).unwrap();
        let vs = file.best(Kind::Video).unwrap().clone();
        let mut decoder = Decoder::open(&file, vs.index, DecodeOptions::default()).unwrap();
        let mut packet = Packet::new().unwrap();
        let mut times = Vec::new();
        let mut more = true;
        while more {
            more = file.read(&mut packet).unwrap();
            if more && packet.stream() != vs.index {
                continue;
            }
            decoder.send(more.then_some(&packet)).unwrap();
            while let Some(f) = decoder.receive().unwrap() {
                times.push((f.timestamp() - vs.start) as f64 * vs.time_base.as_f64());
            }
        }
        // One encoded frame per distinct submission, at the exact elapsed timestamps (not 144 duplicates).
        assert_eq!(times.len(), timestamps_ms.len(), "decoded frames: {times:?}");
        for (got, want_ms) in times.iter().zip(timestamps_ms) {
            let want = (frames_due(want_ms * 1_000_000, fps) - 1) as f64 / fps as f64;
            assert!((got - want).abs() < 0.002, "got {got}s, want {want}s");
        }

        // Audio stayed continuous across all 2.4 s (past the 2.0 s mixer ring capacity).
        let mut reader = sharex_media::sound::SoundReader::open(&path, 48_000, Some(1)).unwrap();
        let mut heard = Vec::new();
        while reader.read(&mut heard).unwrap() {}
        assert!((heard.len() as f64 / 48_000.0 - 2.4).abs() < 0.08, "audio len: {}", heard.len());
        for part in [4_800..60_000, 96_000..110_000] {
            let loud = (heard[part.clone()].iter().map(|s| s * s).sum::<f32>() / part.len() as f32).sqrt();
            assert!((loud - 0.5).abs() < 0.03, "{part:?}: audio loudness dropped: {loud}");
        }
    }

    #[test]
    fn try_write_bgra_does_not_block_when_queue_is_full_and_abort_is_fast() {
        if !available() {
            return;
        }
        let dir = sharex_test_support::temp_dir("mp4-try-write-abort");
        let path = dir.join("abort.mp4");
        let queue = PictureQueue::new(WAITING_EXPLICIT);
        let worker_queue = Arc::clone(&queue);
        let (started_tx, started_rx) = channel();
        let (release_tx, release_rx) = channel();
        let (_done, spare) = channel();
        let thread = std::thread::spawn(move || {
            let _ = started_tx.send(());
            let _ = release_rx.recv();
            let (lock, cv) = &*worker_queue;
            let mut q = lock.lock().unwrap();
            q.closed = true;
            q.aborted = true;
            cv.notify_all();
            Ok(empty_worker_return())
        });
        let mut mp4 = Mp4Writer {
            info: Mp4EncoderKind::SoftwareX264.info(),
            fps: 60,
            explicit: true,
            written: 0,
            queue,
            #[cfg(target_os = "linux")]
            abort_flag: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            spare: FramePool::Local { spare, size: SIZE },
            thread: Some(thread),
            #[cfg(target_os = "linux")]
            helper: None,
            #[cfg(target_os = "linux")]
            is_gpu: false,
            #[cfg(target_os = "linux")]
            temp_pin: None,
            #[cfg(all(test, target_os = "linux"))]
            helper_pid: None,
            failure: None,
            temp_path: temp_output_path(&path),
            final_path: path.clone(),
        };
        started_rx.recv().unwrap();
        // First frame fills the single-entry queue.
        assert!(mp4.try_write_bgra(&plain([1, 2, 3, 255]), 0).unwrap());
        assert!(!mp4.can_accept());
        // Subsequent frame returns Ok(false) immediately without blocking even with a huge time jump.
        let t0 = std::time::Instant::now();
        assert!(!mp4.try_write_bgra(&plain([4, 5, 6, 255]), 10_000_000_000).unwrap());
        assert!(t0.elapsed() < Duration::from_millis(100));
        // Aborting clears the queued item immediately.
        mp4.signal_close(true);
        assert!(mp4.queue.0.lock().unwrap().pending.is_empty());
        let _ = release_tx.send(());
        let abort_start = std::time::Instant::now();
        assert!(mp4.finish(true).is_err());
        assert!(abort_start.elapsed() < Duration::from_millis(500));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    }

    #[test]
    fn crf_zero_is_lossless_for_yuv420_input_on_x264_and_x265() {
        if !available() {
            return;
        }
        let (w, h) = (64u32, 64u32);
        let mut src = Frame::video(sys::AV_PIX_FMT_YUV420P, w, h).unwrap();
        src.set_color(sys::AVCOL_SPC_BT709, sys::AVCOL_RANGE_MPEG);
        src.renew(0, None);
        // Synthetic high-contrast Y/U/V planes with fine detail so lossy quantization is obvious.
        let (ys, us, vs) = (src.stride(0) as usize, src.stride(1) as usize, src.stride(2) as usize);
        for y in 0..h as usize {
            let row = &mut src.plane_mut(0, h as usize).unwrap()[y * ys..y * ys + w as usize];
            for (x, p) in row.iter_mut().enumerate() {
                *p = (16 + ((x * 13 + y * 29 + (x ^ y) * 7) % 219)) as u8;
            }
        }
        for plane in [1usize, 2] {
            let stride = if plane == 1 { us } else { vs };
            let rows = (h / 2) as usize;
            let cols = (w / 2) as usize;
            for y in 0..rows {
                let row = &mut src.plane_mut(plane, rows).unwrap()[y * stride..y * stride + cols];
                for (x, p) in row.iter_mut().enumerate() {
                    *p = (16 + ((x * 37 + y * 17 + plane * 41) % 224)) as u8;
                }
            }
        }

        let dir = sharex_test_support::temp_dir("mp4-crf0-lossless");
        for video in [
            VideoChoice::X264 { preset: FFmpegPreset::ultrafast, crf: 0 },
            VideoChoice::X265 { preset: FFmpegPreset::ultrafast, crf: 0 },
        ] {
            let kind = video.chosen().unwrap();
            if !Encoder::exists(kind.codec()) {
                continue;
            }
            let path = dir.join(format!("{}.mp4", kind.codec()));
            let s = Mp4Settings {
                width: w,
                height: h,
                fps: 30,
                video,
                container: Container::Mp4,
                sound_codec: SoundCodec::Aac,
                audio_bitrate: 192_000,
            };
            let mut out = Output::create(&path, "mp4").unwrap();
            let mut pictures = Pictures::open(&kind, &s, &out).unwrap();
            let stream = out.add(&pictures.encoder).unwrap();
            out.begin(&[]).unwrap();
            pictures.encoder.encode(Some(&src), &mut out, stream).unwrap();
            pictures.encoder.encode(None, &mut out, stream).unwrap();
            out.finish().unwrap();

            let mut file = Input::open(&path).unwrap();
            let vs_info = file.best(Kind::Video).unwrap().clone();
            let mut decoder = Decoder::open(&file, vs_info.index, DecodeOptions::default()).unwrap();
            let mut packet = Packet::new().unwrap();
            let mut decoded = None;
            let mut more = true;
            while more {
                more = file.read(&mut packet).unwrap();
                if more && packet.stream() != vs_info.index {
                    continue;
                }
                decoder.send(more.then_some(&packet)).unwrap();
                while let Some(f) = decoder.receive().unwrap() {
                    decoded = Some(f);
                }
            }
            let dst = decoded.expect("expected one decoded frame");
            let mut diffs = 0usize;
            for (plane, (rows, cols)) in [(h as usize, w as usize), ((h / 2) as usize, (w / 2) as usize), ((h / 2) as usize, (w / 2) as usize)].into_iter().enumerate() {
                let s_stride = src.stride(plane) as usize;
                let d_stride = dst.stride(plane) as usize;
                let s_buf = src.plane(plane, rows).unwrap();
                let d_buf = dst.plane(plane, rows).unwrap();
                for y in 0..rows {
                    for x in 0..cols {
                        if s_buf[y * s_stride + x] != d_buf[y * d_stride + x] {
                            diffs += 1;
                        }
                    }
                }
            }
            assert_eq!(diffs, 0, "{} changed {diffs} YUV420 samples at CRF 0", kind.codec());
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_automatic_default_preserves_software_x264_when_other_hw_unavailable() {
        if !available() {
            return;
        }
        let s = settings();
        // Skip on hosts where NVENC or V4L2-M2M actually works (e.g., NVIDIA machines).
        if (Encoder::exists("h264_nvenc") && try_encoder(&Mp4EncoderKind::Nvenc, &s).is_ok())
            || (Encoder::exists("h264_v4l2m2m") && try_encoder(&Mp4EncoderKind::V4l2M2m, &s).is_ok())
        {
            eprintln!("skipping AMD default x264 regression: non-VA-API hardware encoder is available");
            return;
        }
        let dir = sharex_test_support::temp_dir("mp4-linux-auto-default");
        let renders = crate::sys::discover_render_devices();
        let path = dir.join("default.mp4");
        let mut writer = Mp4Writer::start(s.clone(), &renders, temp_output_path(&path), path.clone(), None).unwrap();
        assert_eq!(writer.info(), Mp4EncoderKind::SoftwareX264.info(), "Automatic must stay on libx264 on AMD");
        assert!(!writer.info().is_hardware_accelerated);
        assert!(!writer.is_explicit());
        assert!(writer.write_bgra(&plain([0, 0, 220, 255]), 0).unwrap());
        writer.finish(false).unwrap();
        assert!(path.exists());

        let hw_only_s = Mp4Settings {
            video: VideoChoice::Automatic { bitrate: 4_000_000, require_hardware: true },
            ..s
        };
        let hw_err = Mp4Writer::start(hw_only_s, &renders, temp_output_path(&dir.join("nohw.mp4")), dir.join("nohw.mp4"), None)
            .err()
            .expect("require_hardware must fail when only VA-API exists (VA-API is opt-in)");
        assert!(format!("{hw_err:#}").contains("No working hardware H.264 encoder"), "{hw_err:#}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_vaapi_isolated_helper_two_pauses_and_abort() {
        let device = Path::new("/dev/dri/renderD128");
        if !device.exists() || !available() || !Encoder::exists("h264_vaapi") {
            return;
        }
        let vaapi_kind = Mp4EncoderKind::Vaapi {
            render_device: device.to_path_buf(),
        };
        if let Err(err) = crate::sys::linux::gpu_helper::GpuEncoderHelper::probe(&vaapi_kind, &settings()) {
            eprintln!("skipping real VA-API isolated test: {err:#}");
            return;
        }
        let dir = sharex_test_support::temp_dir("mp4-linux-vaapi-helper");

        // Real VA-API isolated helper recording with sound and TWO pauses (invoked directly, opt-in).
        let clock = Arc::new(RecordingClock::new());
        clock.start(0);
        let mixer = Arc::new(AudioMixer::new(Arc::clone(&clock)));
        let mut now = 0i64;
        while clock.elapsed_at(now * 1_000_000) < 1_500_000_000 {
            if now == 400 || now == 1_800 {
                clock.pause_at(now * 1_000_000);
                now += 800;
                clock.resume_at(now * 1_000_000);
            }
            tone(&mixer, now);
            now += 10;
        }
        clock.stop_at(now * 1_000_000);
        assert_eq!(clock.elapsed_ns(), 1_500_000_000);

        let path = dir.join("vaapi-two-pauses.mp4");
        let mut mp4 = Mp4Writer::start_with(&vaapi_kind, settings(), temp_output_path(&path), path.clone(), Some((mixer, clock))).unwrap();
        assert_eq!(mp4.info().name, "VA-API H.264 (/dev/dri/renderD128)");
        assert!(mp4.info().is_hardware_accelerated);
        assert!(!mp4.is_explicit());

        let colours = [([0, 0, 220, 255], [220, 0, 0]), ([0, 200, 0, 255], [0, 200, 0]), ([210, 0, 0, 255], [0, 0, 210]), ([255; 4], [255; 3])];
        let starts = [0i64, 700, 1000, 1200];
        for ((bgra, _), ms) in colours.iter().zip(starts) {
            assert!(mp4.write_bgra(&plain(*bgra), ms * 1_000_000).unwrap());
        }
        mp4.write_bgra(&plain(colours[3].0), 1_500_000_000 - 1).unwrap();
        mp4.finish(false).unwrap();

        let shown = pictures(&path, "h264");
        assert_eq!(shown.len(), 45, "VA-API helper must keep CFR frame count");
        for (n, (time, rgb)) in shown.iter().enumerate() {
            assert!((time - n as f64 / 30.0).abs() < 0.002, "{n}: {time}");
            let ends = [1, 22, 31, 45];
            let wanted = colours[ends.iter().position(|&end| n < end).unwrap()].1;
            assert!(rgb.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 10), "{n}: {rgb:?}, not {wanted:?}");
        }
        assert_tone(&path);
        let bytes = fs::read(&path).unwrap();
        let at = |name: &[u8]| bytes.windows(4).position(|w| w == name).unwrap();
        assert!(at(b"moov") < at(b"mdat"), "expected +faststart moov before mdat");

        // Abort leaves no temp file or final file.
        let abort_path = dir.join("vaapi-abort.mp4");
        let abort_temp = temp_output_path(&abort_path);
        let mut mp4 = Mp4Writer::start_with(&vaapi_kind, settings(), abort_temp.clone(), abort_path.clone(), None).unwrap();
        mp4.write_bgra(&plain([10, 20, 30, 255]), 200_000_000).unwrap();
        assert_eq!(format!("{:#}", mp4.finish(true).unwrap_err()), "Recording aborted.");
        assert!(!abort_temp.exists());
        assert!(!abort_path.exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn mp4_writer_helper_kill_hang_and_inflight_abort_clean_up() {
        use crate::sys::linux::gpu_helper::{HelperTimeouts, test_support::test_helper_command};

        if !available() {
            return;
        }
        let kind = Mp4EncoderKind::Vaapi {
            render_device: PathBuf::from("/dev/dri/renderD128"),
        };
        let wait_gone = |pid: u32| {
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while std::time::Instant::now() < deadline {
                let alive = match fs::read_to_string(format!("/proc/{pid}/stat")) {
                    Ok(stat) => !stat.contains(") Z "),
                    Err(_) => false,
                };
                if !alive {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("helper pid {pid} still alive after cleanup");
        };
        let short = HelperTimeouts {
            open: Duration::from_millis(300),
            encode: Duration::from_millis(300),
            flush: Duration::from_millis(300),
            abort: Duration::from_millis(200),
            disarm: Duration::from_millis(200),
        };
        let dir = sharex_test_support::temp_dir("mp4-writer-helper-faults");

        // 1. Mid-recording SIGKILL of helper leaves clear error, removes temp, leaves no final/orphan.
        let kill_final = dir.join("kill.mp4");
        let kill_temp = temp_output_path(&kill_final);
        let mut mp4 = Mp4Writer::start_with_inner(
            &kind,
            settings(),
            kill_temp.clone(),
            kill_final.clone(),
            None,
            Some((test_helper_command("normal"), HelperTimeouts::default())),
        )
        .map_err(StartError::into_error)
        .unwrap();
        let pid = mp4.helper_pid.expect("helper pid recorded");
        assert!(mp4.write_bgra(&plain([0, 0, 220, 255]), 0).unwrap());
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(unsafe { libc::kill(pid as i32, libc::SIGKILL) }, 0);
        let _ = mp4.write_bgra(&plain([0, 200, 0, 255]), 100_000_000);
        let err = mp4.finish(false).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("helper failed"), "{msg}");
        assert!(!kill_temp.exists(), "temp file must be deleted after helper SIGKILL");
        assert!(!kill_final.exists(), "final file must not exist after helper SIGKILL");
        wait_gone(pid);

        // 2. Hang on encode times out boundedly, cleans temp, reaps helper.
        let he_final = dir.join("hang-encode.mp4");
        let he_temp = temp_output_path(&he_final);
        let mut mp4 = Mp4Writer::start_with_inner(
            &kind,
            settings(),
            he_temp.clone(),
            he_final.clone(),
            None,
            Some((test_helper_command("hang_encode"), short)),
        )
        .map_err(StartError::into_error)
        .unwrap();
        let pid = mp4.helper_pid.expect("helper pid recorded");
        assert!(mp4.write_bgra(&plain([10, 20, 30, 255]), 0).unwrap());
        let t0 = std::time::Instant::now();
        let err = mp4.finish(false).unwrap_err();
        assert!(format!("{err:#}").contains("timed out"), "{err:#}");
        assert!(t0.elapsed() < Duration::from_secs(2));
        assert!(!he_temp.exists());
        assert!(!he_final.exists());
        wait_gone(pid);

        // 3. Hang on flush times out boundedly, cleans temp, reaps helper.
        let hf_final = dir.join("hang-flush.mp4");
        let hf_temp = temp_output_path(&hf_final);
        let mut mp4 = Mp4Writer::start_with_inner(
            &kind,
            settings(),
            hf_temp.clone(),
            hf_final.clone(),
            None,
            Some((test_helper_command("hang_flush"), short)),
        )
        .map_err(StartError::into_error)
        .unwrap();
        let pid = mp4.helper_pid.expect("helper pid recorded");
        assert!(mp4.write_bgra(&plain([10, 20, 30, 255]), 0).unwrap());
        let t0 = std::time::Instant::now();
        let err = mp4.finish(false).unwrap_err();
        assert!(format!("{err:#}").contains("timed out"), "{err:#}");
        assert!(t0.elapsed() < Duration::from_secs(2));
        assert!(!hf_temp.exists());
        assert!(!hf_final.exists());
        wait_gone(pid);

        // 4. Explicit abort during an in-flight hung helper wait must preserve "Recording aborted."
        //    instead of leaking "GPU encoder helper aborted while ...".
        let long = HelperTimeouts {
            open: Duration::from_secs(2),
            encode: Duration::from_secs(10),
            flush: Duration::from_secs(10),
            abort: Duration::from_millis(200),
            disarm: Duration::from_millis(200),
        };
        let ab_final = dir.join("inflight-abort.mp4");
        let ab_temp = temp_output_path(&ab_final);
        let mut mp4 = Mp4Writer::start_with_inner(
            &kind,
            settings(),
            ab_temp.clone(),
            ab_final.clone(),
            None,
            Some((test_helper_command("hang_encode"), long)),
        )
        .map_err(StartError::into_error)
        .unwrap();
        let pid = mp4.helper_pid.expect("helper pid recorded");
        assert!(mp4.write_bgra(&plain([10, 20, 30, 255]), 0).unwrap());
        // Let the encoder thread dequeue the frame and block inside helper encode_slot.
        std::thread::sleep(Duration::from_millis(60));
        let t0 = std::time::Instant::now();
        let err = mp4.finish_with_duration(0, true).unwrap_err();
        assert_eq!(format!("{err:#}"), "Recording aborted.", "abort must not leak helper wait error");
        assert!(t0.elapsed() < Duration::from_secs(1), "in-flight abort took {:?}", t0.elapsed());
        assert!(!ab_temp.exists());
        assert!(!ab_final.exists());
        wait_gone(pid);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn mp4_writer_gpu_guards_replaced_temp_on_abort_error_drop_and_publish() {
        use crate::sys::linux::gpu_helper::{HelperTimeouts, test_support::test_helper_command};

        if !available() {
            return;
        }
        let kind = Mp4EncoderKind::Vaapi {
            render_device: PathBuf::from("/dev/dri/renderD128"),
        };
        let wait_gone = |pid: u32| {
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while std::time::Instant::now() < deadline {
                let alive = match fs::read_to_string(format!("/proc/{pid}/stat")) {
                    Ok(stat) => !stat.contains(") Z "),
                    Err(_) => false,
                };
                if !alive {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("helper pid {pid} still alive after cleanup");
        };
        let dir = sharex_test_support::temp_dir("mp4-gpu-replace-guards");

        // 1. Publish refuses replaced regular file and does not delete it.
        let pub_final = dir.join("pub-replace.mp4");
        let pub_temp = temp_output_path(&pub_final);
        let mut mp4 = Mp4Writer::start_with_inner(
            &kind,
            settings(),
            pub_temp.clone(),
            pub_final.clone(),
            None,
            Some((test_helper_command("normal"), HelperTimeouts::default())),
        )
        .map_err(StartError::into_error)
        .unwrap();
        let pid = mp4.helper_pid.unwrap();
        assert!(mp4.write_bgra(&plain([0, 0, 220, 255]), 0).unwrap());
        fs::remove_file(&pub_temp).unwrap();
        fs::write(&pub_temp, b"replacement-publish").unwrap();
        let err = mp4.finish(false).unwrap_err();
        assert!(format!("{err:#}").contains("replaced"), "{err:#}");
        assert!(!pub_final.exists());
        assert_eq!(fs::read(&pub_temp).unwrap(), b"replacement-publish");
        wait_gone(pid);

        // 2. Publish refuses symlink replacement and keeps both symlink and target.
        let sym_final = dir.join("pub-symlink.mp4");
        let sym_temp = temp_output_path(&sym_final);
        let victim = dir.join("victim.mp4");
        fs::write(&victim, b"keep-victim").unwrap();
        let mut mp4 = Mp4Writer::start_with_inner(
            &kind,
            settings(),
            sym_temp.clone(),
            sym_final.clone(),
            None,
            Some((test_helper_command("normal"), HelperTimeouts::default())),
        )
        .map_err(StartError::into_error)
        .unwrap();
        let pid = mp4.helper_pid.unwrap();
        assert!(mp4.write_bgra(&plain([0, 0, 220, 255]), 0).unwrap());
        fs::remove_file(&sym_temp).unwrap();
        std::os::unix::fs::symlink(&victim, &sym_temp).unwrap();
        assert!(mp4.finish(false).is_err());
        assert!(!sym_final.exists());
        assert!(sym_temp.symlink_metadata().is_ok());
        assert_eq!(fs::read(&victim).unwrap(), b"keep-victim");
        wait_gone(pid);

        // 3. Abort refuses to delete replaced temp file.
        let ab_final = dir.join("abort-replace.mp4");
        let ab_temp = temp_output_path(&ab_final);
        let mut mp4 = Mp4Writer::start_with_inner(
            &kind,
            settings(),
            ab_temp.clone(),
            ab_final.clone(),
            None,
            Some((test_helper_command("normal"), HelperTimeouts::default())),
        )
        .map_err(StartError::into_error)
        .unwrap();
        let pid = mp4.helper_pid.unwrap();
        assert!(mp4.write_bgra(&plain([10, 20, 30, 255]), 0).unwrap());
        fs::remove_file(&ab_temp).unwrap();
        fs::write(&ab_temp, b"replacement-abort").unwrap();
        let err = mp4.finish(true).unwrap_err();
        assert_eq!(format!("{err:#}"), "Recording aborted.");
        assert!(!ab_final.exists());
        assert_eq!(fs::read(&ab_temp).unwrap(), b"replacement-abort");
        wait_gone(pid);

        // 4. Failed join followed by finish(false) refuses to delete replaced temp file.
        let err_final = dir.join("join-err-replace.mp4");
        let err_temp = temp_output_path(&err_final);
        let mut mp4 = Mp4Writer::start_with_inner(
            &kind,
            settings(),
            err_temp.clone(),
            err_final.clone(),
            None,
            Some((test_helper_command("crash_encode"), HelperTimeouts::default())),
        )
        .map_err(StartError::into_error)
        .unwrap();
        let pid = mp4.helper_pid.unwrap();
        fs::remove_file(&err_temp).unwrap();
        fs::write(&err_temp, b"replacement-join-err").unwrap();
        assert!(mp4.write_bgra(&plain([10, 20, 30, 255]), 0).unwrap());
        std::thread::sleep(Duration::from_millis(60));
        let _ = mp4.write_bgra(&plain([10, 20, 30, 255]), 100_000_000);
        let err = mp4.finish(false).unwrap_err();
        assert!(format!("{err:#}").contains("helper failed"), "{err:#}");
        assert!(!err_final.exists());
        assert_eq!(fs::read(&err_temp).unwrap(), b"replacement-join-err");
        wait_gone(pid);

        // 5. Drop (including after failed join) refuses to delete replaced temp file.
        let drop_final = dir.join("drop-replace.mp4");
        let drop_temp = temp_output_path(&drop_final);
        let mut mp4 = Mp4Writer::start_with_inner(
            &kind,
            settings(),
            drop_temp.clone(),
            drop_final.clone(),
            None,
            Some((test_helper_command("crash_encode"), HelperTimeouts::default())),
        )
        .map_err(StartError::into_error)
        .unwrap();
        let pid = mp4.helper_pid.unwrap();
        fs::remove_file(&drop_temp).unwrap();
        fs::write(&drop_temp, b"replacement-drop").unwrap();
        assert!(mp4.write_bgra(&plain([10, 20, 30, 255]), 0).unwrap());
        std::thread::sleep(Duration::from_millis(60));
        let _ = mp4.write_bgra(&plain([10, 20, 30, 255]), 100_000_000);
        drop(mp4);
        assert!(!drop_final.exists());
        assert_eq!(fs::read(&drop_temp).unwrap(), b"replacement-drop");
        wait_gone(pid);

        // 6. Unreplaced temp file still publishes cleanly.
        let ok_final = dir.join("ok-publish.mp4");
        let ok_temp = temp_output_path(&ok_final);
        let mut mp4 = Mp4Writer::start_with_inner(
            &kind,
            settings(),
            ok_temp.clone(),
            ok_final.clone(),
            None,
            Some((test_helper_command("normal"), HelperTimeouts::default())),
        )
        .map_err(StartError::into_error)
        .unwrap();
        let pid = mp4.helper_pid.unwrap();
        assert!(mp4.write_bgra(&plain([0, 0, 220, 255]), 0).unwrap());
        mp4.finish(false).unwrap();
        assert!(!ok_temp.exists());
        assert!(ok_final.exists());
        wait_gone(pid);
    }

    #[test]
    fn automatic_resolving_to_x264_preserves_queue_backpressure_and_cfr_timing() {
        if !available() {
            return;
        }
        // Queue depth and blocking backpressure stay at baseline (3 entries, can_accept always true).
        let dir = sharex_test_support::temp_dir("mp4-auto-x264-queue");
        let path = dir.join("auto.mp4");
        let queue = PictureQueue::new(WAITING_AUTOMATIC);
        let worker_queue = Arc::clone(&queue);
        let (release_tx, release_rx) = channel();
        let (_done, spare) = channel();
        let thread = std::thread::spawn(move || {
            let _ = release_rx.recv();
            let (lock, cv) = &*worker_queue;
            let mut q = lock.lock().unwrap();
            q.closed = true;
            q.aborted = true;
            cv.notify_all();
            Ok(empty_worker_return())
        });
        let mut mp4 = Mp4Writer {
            info: Mp4EncoderKind::SoftwareX264.info(),
            fps: 60,
            explicit: false,
            written: 0,
            queue,
            #[cfg(target_os = "linux")]
            abort_flag: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            spare: FramePool::Local { spare, size: SIZE },
            thread: Some(thread),
            #[cfg(target_os = "linux")]
            helper: None,
            #[cfg(target_os = "linux")]
            is_gpu: false,
            #[cfg(target_os = "linux")]
            temp_pin: None,
            #[cfg(all(test, target_os = "linux"))]
            helper_pid: None,
            failure: None,
            temp_path: temp_output_path(&path),
            final_path: path.clone(),
        };
        assert_eq!(mp4.queue.0.lock().unwrap().capacity, 3);
        for i in 0..3i64 {
            assert!(mp4.can_accept());
            assert!(mp4.write_capture_bgra(&plain([1, 2, 3, 255]), i * 20_000_000).unwrap());
        }
        assert_eq!(mp4.queue.0.lock().unwrap().pending.len(), 3);
        assert!(mp4.can_accept(), "Automatic keeps blocking backpressure instead of skipping frames");
        let _ = release_tx.send(());
        assert!(mp4.finish(true).is_err());

        // Real Automatic resolved to libx264 (empty render_devices) writes all 45 CFR frames.
        let s = settings();
        let mut mp4 = Mp4Writer::start_with(&Mp4EncoderKind::SoftwareX264, s, temp_output_path(&path), path.clone(), None).unwrap();
        assert!(!mp4.explicit);
        assert!(!mp4.is_explicit());
        assert_eq!(mp4.queue.0.lock().unwrap().capacity, WAITING_AUTOMATIC);
        assert!(mp4.write_capture_bgra(&plain([0, 0, 220, 255]), 0).unwrap());
        assert!(mp4.write_capture_bgra(&plain([0, 200, 0, 255]), 700_000_000).unwrap());
        assert!(mp4.write_capture_bgra(&plain([255; 4]), 1_500_000_000 - 1).unwrap());
        mp4.finish_with_duration(2_000_000_000, false).unwrap();

        let mut file = Input::open(&path).unwrap();
        let vs = file.best(Kind::Video).unwrap().clone();
        assert_eq!(vs.codec, "h264");
        let mut decoder = Decoder::open(&file, vs.index, DecodeOptions::default()).unwrap();
        let mut packet = Packet::new().unwrap();
        let mut times = Vec::new();
        let mut more = true;
        while more {
            more = file.read(&mut packet).unwrap();
            if more && packet.stream() != vs.index {
                continue;
            }
            decoder.send(more.then_some(&packet)).unwrap();
            while let Some(f) = decoder.receive().unwrap() {
                times.push((f.timestamp() - vs.start) as f64 * vs.time_base.as_f64());
            }
        }
        assert_eq!(times.len(), 45, "Automatic libx264 must emit CFR frames, got {:?}", times);
        for (n, got) in times.iter().enumerate() {
            assert!((got - n as f64 / 30.0).abs() < 0.001, "{n}: {got}");
        }
    }

    #[test]
    fn explicit_overload_ending_on_dropped_frames_keeps_stream_lengths_and_packet_pts() {
        if !available() {
            return;
        }
        let dir = sharex_test_support::temp_dir("mp4-tail-gap");
        let w = 320u32;
        let h = 180u32;
        let fps = 60u32;
        let duration_ms = 2_400i64;
        let duration_ns = duration_ms * 1_000_000;
        let frame = [0, 128, 255, 255].repeat((w * h) as usize);

        for video in [
            VideoChoice::X264 { preset: FFmpegPreset::ultrafast, crf: 28 },
            VideoChoice::X265 { preset: FFmpegPreset::ultrafast, crf: 28 },
        ]
        .into_iter()
        .chain(graphics_card_choices().into_iter().map(|(video, _)| video))
        {
            let kind = video.chosen().unwrap();
            if !Encoder::exists(kind.codec()) || !supports_vfr_pts(&kind) || uses_gpu_helper(&kind) {
                continue;
            }
            let path = dir.join(format!("tail-{}.mp4", kind.codec()));
            let t0 = RecordingClock::now_ns();
            let clock = Arc::new(RecordingClock::new());
            clock.start(t0);
            let mixer = Arc::new(AudioMixer::new(Arc::clone(&clock)));
            let s = Mp4Settings {
                width: w,
                height: h,
                fps,
                video,
                container: Container::Mp4,
                sound_codec: SoundCodec::Aac,
                audio_bitrate: 192_000,
            };
            let mut mp4 = Mp4Writer::start(s, &[], temp_output_path(&path), path.clone(), Some((Arc::clone(&mixer), Arc::clone(&clock)))).unwrap();
            assert!(mp4.is_explicit());

            // Submit frames only through 1.5 s, then simulate the tail (1.5 s..2.4 s) dropping
            // every frame under queue pressure before stopping at fixed duration 2.4 s.
            let accepted_ms = [0i64, 500, 1_000, 1_500];
            let mut next_audio_ms = 0i64;
            let feed_audio = |next_ms: &mut i64, up_to_ms: i64| {
                while *next_ms <= up_to_ms {
                    let first = *next_ms * 48;
                    let samples: Vec<f32> = (0..480)
                        .flat_map(|i| [((first + i) as f32 / 48_000.0 * 440.0 * std::f32::consts::TAU).sin() * 0.5; 2])
                        .collect();
                    mixer.write(AudioMixer::SOURCE_SYSTEM, t0 + *next_ms * 1_000_000, 480, &samples, 1.0, false);
                    *next_ms += 10;
                }
            };
            for &ms in &accepted_ms {
                while clock.elapsed_ns() < ms * 1_000_000 {
                    feed_audio(&mut next_audio_ms, (clock.elapsed_ns() / 1_000_000) + 10);
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert!(mp4.write_capture_bgra(&frame, ms * 1_000_000).unwrap());
            }
            // Wait out the dropped-frame tail until 2.4 s while audio keeps running.
            while clock.elapsed_ns() < duration_ns {
                feed_audio(&mut next_audio_ms, (clock.elapsed_ns() / 1_000_000) + 10);
                std::thread::sleep(Duration::from_millis(5));
            }
            clock.stop_at(t0 + duration_ns);
            feed_audio(&mut next_audio_ms, duration_ms);

            let stop_start = std::time::Instant::now();
            mp4.finish_with_duration(duration_ns, false).unwrap();
            let stop_elapsed = stop_start.elapsed();
            assert!(stop_elapsed < Duration::from_secs(2), "{}: stop took {stop_elapsed:?}", kind.codec());

            // Check packet timestamps and stream durations directly.
            let mut file = Input::open(&path).unwrap();
            let vs = file.best(Kind::Video).unwrap().clone();
            let aus = file.best(Kind::Audio).unwrap().clone();
            let mut pkt = Packet::new().unwrap();
            let mut video_pkt_times = Vec::new();
            let mut audio_pkt_end = 0.0f64;
            while file.read(&mut pkt).unwrap() {
                if pkt.stream() == vs.index {
                    let (pts, dur) = pkt.time();
                    let t = (pts.unwrap() - vs.start) as f64 * vs.time_base.as_f64();
                    let d = dur as f64 * vs.time_base.as_f64();
                    video_pkt_times.push((t, d));
                } else if pkt.stream() == aus.index {
                    let (pts, dur) = pkt.time();
                    let end = (pts.unwrap() - aus.start + dur) as f64 * aus.time_base.as_f64();
                    audio_pkt_end = audio_pkt_end.max(end);
                }
            }
            // Bounded: 4 accepted frames + 1 tail frame (not 144 duplicates).
            let mut want_ms = accepted_ms.to_vec();
            want_ms.push(duration_ms);
            assert_eq!(video_pkt_times.len(), want_ms.len(), "{}: packets {video_pkt_times:?}", kind.codec());
            for (i, ((t, _), wms)) in video_pkt_times.iter().zip(&want_ms).enumerate() {
                let want = if i + 1 == want_ms.len() {
                    (frames_due(duration_ns - 1, fps) - 1) as f64 / fps as f64
                } else {
                    (frames_due(*wms * 1_000_000, fps) - 1) as f64 / fps as f64
                };
                assert!((t - want).abs() < 0.002, "{}: pkt {i} got {t}s, want {want}s", kind.codec());
            }
            let (last_t, last_d) = *video_pkt_times.last().unwrap();
            let video_end = last_t + last_d;
            assert!((video_end - 2.4).abs() < 0.05, "{}: video packet end {video_end}s", kind.codec());
            assert!((audio_pkt_end - 2.4).abs() < 0.08, "{}: audio packet end {audio_pkt_end}s", kind.codec());
            if let Some(d) = vs.duration {
                assert!((d - 2.4).abs() < 0.05, "{}: video stream duration {d}s", kind.codec());
            }
            if let Some(d) = aus.duration {
                assert!((d - 2.4).abs() < 0.08, "{}: audio stream duration {d}s", kind.codec());
            }

            // Decoded audio stays continuous across the dropped-frame tail (1.5 s..2.4 s).
            let mut reader = sharex_media::sound::SoundReader::open(&path, 48_000, Some(1)).unwrap();
            let mut heard = Vec::new();
            while reader.read(&mut heard).unwrap() {}
            assert!((heard.len() as f64 / 48_000.0 - 2.4).abs() < 0.08, "{}: audio len {}", kind.codec(), heard.len());
            for part in [4_800..60_000, 72_000..110_000] {
                let loud = (heard[part.clone()].iter().map(|s| s * s).sum::<f32>() / part.len() as f32).sqrt();
                assert!((loud - 0.5).abs() < 0.03, "{}: {part:?} loudness dropped: {loud}", kind.codec());
            }
        }
    }
}
