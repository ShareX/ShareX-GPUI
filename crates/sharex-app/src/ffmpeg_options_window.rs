//! FFmpeg screen recording options window (`ShareX.ScreenCaptureLib/Presentation/FFmpegOptions/FFmpegOptionsWindow.axaml`).
//!
//! Like-for-like GPUI port with four tabs (Sources, Video, Audio, Advanced), per-codec settings panels,
//! FFmpeg binary browse/test, device enumeration, reset confirmation, and live command preview.

use sharex_ui::border::ScaledBorder;
use sharex_ui::fonts::TextFont as _;
use sharex_ui::tooltip::TooltipExt as _;
use crate::state::AppState;
use gpui::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui::component::Sizable as _;
use gpui::{
    div, prelude::FluentBuilder, px, size, AnyElement, App, AppContext, ClickEvent,
    Context, Entity, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use sharex_core::enums::{
    FFmpegAMFQuality, FFmpegAMFUsage, FFmpegAudioCodec, FFmpegNVENCPreset, FFmpegNVENCTune,
    FFmpegPaletteGenStatsMode, FFmpegPaletteUseDither, FFmpegPreset, FFmpegQSVPreset,
    FFmpegVideoCodec,
};
use sharex_core::settings::{FFmpegOptions, TaskSettingsCapture};
use sharex_icons::app as i;
use sharex_l10n::{screen_capture as sc, tr};
use sharex_record::ffmpeg::{
    build_ffmpeg_command_preview, build_ffmpeg_custom_template, build_source_lists,
    effective_video_source, list_ffmpeg_devices, resolve_ffmpeg_path, CapturePlatform,
    FfmpegCaptureDevice, FfmpegCommandOptions, FfmpegDevices,
};
use sharex_record::PixelRect;
use sharex_theme::{Palette, Rgba8};
use sharex_ui::combo::{self, ComboKeys};
use sharex_ui::controls::{button_frame, disabled_foreground, ButtonContent};
use sharex_ui::{accent_gradient, dialog, fields, form, hsla, icon, Theme};
use std::path::PathBuf;
use std::rc::Rc;
use sharex_ui::text_undo::SetText as _;

const RECORDER_DEVICES_URL: &str = "https://github.com/ShareX/RecorderDevices/releases/tag/v0.12.10";

/// Goldenrod accent border used for preset and animated-image warning banners (`BorderBrush="Goldenrod"`).
const GOLDENROD: Rgba8 = Rgba8::rgb(0xDAA520);

/// The info cards' `IconPresenter`s set no `FontSize`, so they take the window's 14.
const INFO_ICON: f32 = 14.0;

/// AAC bitrate choices in kbps (`Enumerable.Range(2, 9).Select(x => x * 32)`).
pub const AAC_BITRATES: [i32; 9] = [64, 96, 128, 160, 192, 224, 256, 288, 320];

/// Opus bitrate choices in kbps (`Enumerable.Range(1, 16).Select(x => x * 32)`).
pub const OPUS_BITRATES: [i32; 16] = [
    32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448, 480, 512,
];

/// Vorbis quality scale choices (`Enumerable.Range(0, 11)`).
pub const VORBIS_QUALITIES: [i32; 11] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];

/// MP3 quality scale choices (`Enumerable.Range(0, 10).Reverse()`).
pub const MP3_QUALITIES: [i32; 10] = [9, 8, 7, 6, 5, 4, 3, 2, 1, 0];

/// Whether the FFmpeg options wording is the Windows one. Its strings name `ffmpeg.exe` and DirectShow, which only
/// Windows has; elsewhere the `..._Unix` strings (`locales/screen_capture`, Rust only) name the binary and the devices plainly.
fn windows_wording(platform: CapturePlatform) -> bool {
    platform == CapturePlatform::Windows
}

/// Whether the Get recorder devices button is shown. It links to the installer of ShareX's DirectShow recorder devices
/// (screen-capture-recorder and virtual-audio-capturer), which exist only on Windows.
fn offers_recorder_devices(platform: CapturePlatform) -> bool {
    platform == CapturePlatform::Windows
}

/// The FFmpeg options text for `platform`: `windows` on Windows, `unix` elsewhere.
fn ffmpeg_text(platform: CapturePlatform, windows: sharex_l10n::Key, unix: sharex_l10n::Key) -> &'static str {
    tr(if windows_wording(platform) { windows } else { unix })
}

/// Section navigation tab of `FFmpegOptionsWindow`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptionsTab {
    Sources,
    Video,
    Audio,
    Advanced,
}

impl OptionsTab {
    pub const ALL: [OptionsTab; 4] = [
        OptionsTab::Sources,
        OptionsTab::Video,
        OptionsTab::Audio,
        OptionsTab::Advanced,
    ];

    pub fn label(self) -> &'static str {
        tr(match self {
            OptionsTab::Sources => sc::FFmpegOptionsWindow_Sources,
            OptionsTab::Video => sc::FFmpegOptionsWindow_Video,
            OptionsTab::Audio => sc::FFmpegOptionsWindow_Audio,
            OptionsTab::Advanced => sc::FFmpegOptionsWindow_Advanced,
        })
    }

    pub fn icon(self) -> &'static str {
        match self {
            OptionsTab::Sources => i::MONITOR,
            OptionsTab::Video => i::VIDEO,
            OptionsTab::Audio => i::AUDIO,
            OptionsTab::Advanced => i::TERMINAL,
        }
    }
}

/// Which per-codec video encoder settings panel is visible on the Video tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoSettingsPanel {
    X264,
    Vpx,
    Xvid,
    Nvenc,
    Gif,
    Amf,
    Qsv,
    None,
}

/// Which per-codec audio encoder settings panel is visible on the Audio tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioSettingsPanel {
    Aac,
    Opus,
    Vorbis,
    Mp3,
}

/// Numeric fields exposed in `FFmpegOptionsWindow`, matching the Avalonia `NumericUpDown` ranges and steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NumericField {
    X264Crf,
    X264Bitrate,
    VpxBitrate,
    XvidQScale,
    NvencBitrate,
    GifBayerScale,
    AmfBitrate,
    QsvBitrate,
}

impl NumericField {
    pub const ALL: [NumericField; 8] = [
        NumericField::X264Crf,
        NumericField::X264Bitrate,
        NumericField::VpxBitrate,
        NumericField::XvidQScale,
        NumericField::NvencBitrate,
        NumericField::GifBayerScale,
        NumericField::AmfBitrate,
        NumericField::QsvBitrate,
    ];

    pub fn range(self) -> (i32, i32) {
        match self {
            NumericField::X264Crf => (0, 51),
            NumericField::X264Bitrate
            | NumericField::VpxBitrate
            | NumericField::NvencBitrate
            | NumericField::AmfBitrate
            | NumericField::QsvBitrate => (100, 100_000),
            NumericField::XvidQScale => (1, 31),
            NumericField::GifBayerScale => (0, 5),
        }
    }

    pub fn step(self) -> i32 {
        match self {
            NumericField::X264Bitrate
            | NumericField::VpxBitrate
            | NumericField::NvencBitrate
            | NumericField::AmfBitrate
            | NumericField::QsvBitrate => 100,
            NumericField::X264Crf | NumericField::XvidQScale | NumericField::GifBayerScale => 1,
        }
    }

    pub fn label(self) -> &'static str {
        tr(match self {
            NumericField::X264Crf => sc::FFmpegOptionsWindow_Constant_rate_factor,
            NumericField::X264Bitrate
            | NumericField::VpxBitrate
            | NumericField::NvencBitrate
            | NumericField::AmfBitrate
            | NumericField::QsvBitrate => sc::FFmpegOptionsWindow_Target_bitrate,
            NumericField::XvidQScale => sc::FFmpegOptionsWindow_Variable_bitrate_quality,
            NumericField::GifBayerScale => sc::FFmpegOptionsWindow_Bayer_scale,
        })
    }

    pub fn get(self, o: &FFmpegOptions) -> i32 {
        match self {
            NumericField::X264Crf => o.x264_crf,
            NumericField::X264Bitrate => o.x264_bitrate,
            NumericField::VpxBitrate => o.vpx_bitrate,
            NumericField::XvidQScale => o.xvid_qscale,
            NumericField::NvencBitrate => o.nvenc_bitrate,
            NumericField::GifBayerScale => o.gif_bayer_scale,
            NumericField::AmfBitrate => o.amf_bitrate,
            NumericField::QsvBitrate => o.qsv_bitrate,
        }
    }

    pub fn set(self, o: &mut FFmpegOptions, value: i32) {
        let (min, max) = self.range();
        let clamped = value.clamp(min, max);
        match self {
            NumericField::X264Crf => o.x264_crf = clamped,
            NumericField::X264Bitrate => o.x264_bitrate = clamped,
            NumericField::VpxBitrate => o.vpx_bitrate = clamped,
            NumericField::XvidQScale => o.xvid_qscale = clamped,
            NumericField::NvencBitrate => o.nvenc_bitrate = clamped,
            NumericField::GifBayerScale => o.gif_bayer_scale = clamped,
            NumericField::AmfBitrate => o.amf_bitrate = clamped,
            NumericField::QsvBitrate => o.qsv_bitrate = clamped,
        }
    }

    /// Parses user-typed text into a clamped integer value for this field.
    pub fn parse(self, text: &str) -> Option<i32> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        let parsed = trimmed.parse::<f64>().ok().filter(|v| v.is_finite())?;
        let (min, max) = self.range();
        Some((parsed.round() as i64).clamp(min as i64, max as i64) as i32)
    }
}

/// Pure, testable view-model state for `FFmpegOptionsWindow`.
#[derive(Clone, Debug)]
pub struct FfmpegOptionsModel {
    pub options: FFmpegOptions,
    pub fps: u32,
    pub duration_secs: f32,
    pub draw_cursor: bool,
    pub platform: CapturePlatform,
    pub active_tab: OptionsTab,
    pub reset_confirm_open: bool,
    pub video_sources: Vec<FfmpegCaptureDevice>,
    pub audio_sources: Vec<FfmpegCaptureDevice>,
    pub device_status: String,
    pub refreshing_devices: bool,
}

impl FfmpegOptionsModel {
    pub fn new(
        mut initial: FFmpegOptions,
        fps: i32,
        duration: f32,
        draw_cursor: bool,
        platform: CapturePlatform,
    ) -> Self {
        initial.fix_sources();
        let (video_sources, audio_sources) = build_source_lists(
            platform,
            tr(sc::FFmpegOptionsWindow_None),
            tr(sc::FFmpegOptionsWindow_Source_GDI),
            tr(sc::FFmpegOptionsWindow_Source_DDA),
            &FfmpegDevices::default(),
        );
        let mut model = Self {
            options: initial,
            fps: fps.max(1) as u32,
            duration_secs: duration.max(0.0),
            draw_cursor,
            platform,
            active_tab: OptionsTab::Sources,
            reset_confirm_open: false,
            video_sources,
            audio_sources,
            device_status: tr(sc::FFmpegOptionsWindow_Looking_for_devices).to_string(),
            refreshing_devices: false,
        };
        model.ensure_selected_sources_present();
        model
    }

    /// Which per-codec video settings panel is active for the currently selected video codec.
    pub fn video_settings_panel(&self) -> VideoSettingsPanel {
        match self.options.video_codec {
            FFmpegVideoCodec::libx264 | FFmpegVideoCodec::libx265 => VideoSettingsPanel::X264,
            FFmpegVideoCodec::libvpx | FFmpegVideoCodec::libvpx_vp9 => VideoSettingsPanel::Vpx,
            FFmpegVideoCodec::libxvid => VideoSettingsPanel::Xvid,
            FFmpegVideoCodec::h264_nvenc | FFmpegVideoCodec::hevc_nvenc => {
                VideoSettingsPanel::Nvenc
            }
            FFmpegVideoCodec::gif => VideoSettingsPanel::Gif,
            FFmpegVideoCodec::h264_amf | FFmpegVideoCodec::hevc_amf => VideoSettingsPanel::Amf,
            FFmpegVideoCodec::h264_qsv | FFmpegVideoCodec::hevc_qsv => VideoSettingsPanel::Qsv,
            FFmpegVideoCodec::libwebp | FFmpegVideoCodec::apng => VideoSettingsPanel::None,
        }
    }

    /// Which per-codec audio settings panel is active for the currently selected audio codec.
    pub fn audio_settings_panel(&self) -> AudioSettingsPanel {
        match self.options.audio_codec {
            FFmpegAudioCodec::libvoaacenc => AudioSettingsPanel::Aac,
            FFmpegAudioCodec::libopus => AudioSettingsPanel::Opus,
            FFmpegAudioCodec::libvorbis => AudioSettingsPanel::Vorbis,
            FFmpegAudioCodec::libmp3lame => AudioSettingsPanel::Mp3,
        }
    }

    /// Whether the x264/x265 slow-preset warning banner should be shown (`x264_Preset > FFmpegPreset.fast`).
    pub fn show_slow_preset_warning(&self) -> bool {
        self.options.x264_preset.index() > FFmpegPreset::fast.index()
    }

    /// Whether the GIF Bayer scale field should be shown (`GIFDither == bayer`).
    pub fn show_gif_bayer_scale(&self) -> bool {
        self.options.gif_dither == FFmpegPaletteUseDither::bayer
    }

    /// Whether audio controls are enabled (`!options.is_animated_image()`).
    pub fn audio_enabled(&self) -> bool {
        !self.options.is_animated_image()
    }

    /// Builds [`FfmpegCommandOptions`] matching the window's live preview context.
    pub fn command_options(&self) -> FfmpegCommandOptions {
        FfmpegCommandOptions {
            is_recording: true,
            is_lossless: false,
            input_path: None,
            output_path: PathBuf::from("output.mp4"),
            fps: self.fps,
            capture_area: PixelRect::new(0, 0, 1920, 1080),
            duration_secs: self.duration_secs,
            draw_cursor: self.draw_cursor,
            platform: self.platform,
            monitor_index: 0,
            screens: Vec::new(),
            x11_display: Some(":0.0".into()),
            rawvideo_pixel_format: "bgra".into(),
            ffmpeg: self.options.clone(),
        }
    }

    /// Returns the live FFmpeg command string shown on the Advanced tab.
    pub fn command_preview(&self) -> String {
        build_ffmpeg_command_preview(&self.command_options())
    }

    /// Toggles `use_custom_commands`, auto-populating placeholder template commands when empty.
    pub fn set_use_custom_commands(&mut self, enabled: bool) {
        self.options.use_custom_commands = enabled;
        if enabled && self.options.custom_commands.trim().is_empty() {
            self.options.custom_commands = build_ffmpeg_custom_template(&self.command_options());
        }
    }

    /// Resets encoding options to defaults while preserving `override_cli_path` and `cli_path`
    /// (`FFmpegOptionsWindow.ResetOptionsAsync`). The video source goes back to the default `gdigrab`, as in C#, which
    /// off Windows is shown and recorded as the session's own default (`effective_video_source`).
    pub fn reset_encoding_options(&mut self) {
        let override_cli_path = self.options.override_cli_path;
        let cli_path = self.options.cli_path.clone();
        self.options = FFmpegOptions {
            override_cli_path,
            cli_path,
            ..FFmpegOptions::default()
        };
        self.reset_confirm_open = false;
        self.ensure_selected_sources_present();
    }

    /// Applies freshly discovered capture devices and updates the status banner text.
    pub fn apply_discovered_devices(
        &mut self,
        ffmpeg_path: &std::path::Path,
        result: Result<FfmpegDevices, String>,
    ) {
        self.refreshing_devices = false;
        match result {
            Ok(devices) => {
                let extra_count = devices.video_devices.len() + devices.audio_devices.len();
                let (video_sources, audio_sources) = build_source_lists(
                    self.platform,
                    tr(sc::FFmpegOptionsWindow_None),
                    tr(sc::FFmpegOptionsWindow_Source_GDI),
                    tr(sc::FFmpegOptionsWindow_Source_DDA),
                    &devices,
                );
                self.video_sources = video_sources;
                self.audio_sources = audio_sources;
                self.ensure_selected_sources_present();
                let windows = windows_wording(self.platform);
                self.device_status = match extra_count {
                    0 if windows => tr(sc::FFmpegOptionsWindow_No_devices_found).to_string(),
                    0 => tr(sc::FFmpegOptionsWindow_No_devices_found_Unix).to_string(),
                    1 if windows => tr(sc::FFmpegOptionsWindow_One_device_found).replace("{0}", "1"),
                    1 => tr(sc::FFmpegOptionsWindow_One_device_found_Unix).replace("{0}", "1"),
                    n if windows => tr(sc::FFmpegOptionsWindow_Multiple_devices_found)
                        .replace("{0}", &n.to_string()),
                    n => tr(sc::FFmpegOptionsWindow_Multiple_devices_found_Unix).replace("{0}", &n.to_string()),
                };
            }
            Err(err) => {
                let (video_sources, audio_sources) = build_source_lists(
                    self.platform,
                    tr(sc::FFmpegOptionsWindow_None),
                    tr(sc::FFmpegOptionsWindow_Source_GDI),
                    tr(sc::FFmpegOptionsWindow_Source_DDA),
                    &FfmpegDevices::default(),
                );
                self.video_sources = video_sources;
                self.audio_sources = audio_sources;
                self.ensure_selected_sources_present();
                if !ffmpeg_path.is_file() {
                    self.device_status = tr(sc::FFmpegOptionsWindow_FFmpeg_not_found)
                        .replace("{0}", &ffmpeg_path.display().to_string());
                } else {
                    let failed = if windows_wording(self.platform) {
                        tr(sc::FFmpegOptionsWindow_Device_enumeration_failed)
                    } else {
                        tr(sc::FFmpegOptionsWindow_Device_enumeration_failed_Unix)
                    };
                    self.device_status = format!("{failed} ({err})");
                }
            }
        }
    }

    /// The video source shown as selected: the saved one, or this platform's default for another platform's built-in
    /// source (the default config's `gdigrab` off Windows), which is what a recording uses. The settings keep the
    /// saved value until a source is picked.
    fn shown_video_source(&self) -> &str {
        effective_video_source(self.platform, &self.options.video_source)
    }

    /// Ensures the currently saved video/audio sources remain selectable even if disconnected.
    fn ensure_selected_sources_present(&mut self) {
        // Another platform's built-in source is shown as this platform's default, which is always listed.
        let video_source = self.shown_video_source().to_string();
        if !video_source.is_empty()
            && !self
                .video_sources
                .iter()
                .any(|d| d.value.eq_ignore_ascii_case(&video_source))
        {
            self.video_sources.push(FfmpegCaptureDevice::new(
                self.options.video_source.clone(),
                format!("{} (saved)", self.options.video_source),
            ));
        }
        if !self.options.audio_source.is_empty()
            && !self
                .audio_sources
                .iter()
                .any(|d| d.value.eq_ignore_ascii_case(&self.options.audio_source))
        {
            self.audio_sources.push(FfmpegCaptureDevice::new(
                self.options.audio_source.clone(),
                format!("{} (saved)", self.options.audio_source),
            ));
        }
    }

    pub fn selected_video_source_index(&self) -> usize {
        let shown = self.shown_video_source();
        self.video_sources
            .iter()
            .position(|d| d.value.eq_ignore_ascii_case(shown))
            .unwrap_or(0)
    }

    pub fn selected_audio_source_index(&self) -> usize {
        self.audio_sources
            .iter()
            .position(|d| d.value.eq_ignore_ascii_case(&self.options.audio_source))
            .unwrap_or(0)
    }
}

/// Human-readable display label for each `FFmpegVideoCodec` (matching `[Description(...)]` in `Enums.cs`).
pub fn video_codec_label(codec: FFmpegVideoCodec) -> &'static str {
    match codec {
        FFmpegVideoCodec::libx264 => "H.264 / x264",
        FFmpegVideoCodec::libx265 => "H.265 / x265",
        FFmpegVideoCodec::libvpx => "VP8",
        FFmpegVideoCodec::libvpx_vp9 => "VP9",
        FFmpegVideoCodec::libxvid => "MPEG-4 / Xvid",
        FFmpegVideoCodec::h264_nvenc => "H.264 / NVENC",
        FFmpegVideoCodec::hevc_nvenc => "HEVC / NVENC",
        FFmpegVideoCodec::h264_amf => "H.264 / AMF",
        FFmpegVideoCodec::hevc_amf => "HEVC / AMF",
        FFmpegVideoCodec::h264_qsv => "H.264 / Quick Sync",
        FFmpegVideoCodec::hevc_qsv => "HEVC / Quick Sync",
        FFmpegVideoCodec::gif => "GIF",
        FFmpegVideoCodec::libwebp => "WebP",
        FFmpegVideoCodec::apng => "APNG",
    }
}

/// Localized summary title and hint for each `FFmpegVideoCodec` (`GetVideoCodecDescription`).
pub fn video_codec_description(codec: FFmpegVideoCodec) -> (&'static str, &'static str) {
    match codec {
        FFmpegVideoCodec::libx264 => (
            tr(sc::FFmpegOptionsWindow_Codec_H264_software),
            tr(sc::FFmpegOptionsWindow_Codec_H264_software_hint),
        ),
        FFmpegVideoCodec::libx265 => (
            tr(sc::FFmpegOptionsWindow_Codec_H265_software),
            tr(sc::FFmpegOptionsWindow_Codec_H265_software_hint),
        ),
        FFmpegVideoCodec::libvpx => (
            tr(sc::FFmpegOptionsWindow_Codec_VP8_software),
            tr(sc::FFmpegOptionsWindow_Codec_VP8_software_hint),
        ),
        FFmpegVideoCodec::libvpx_vp9 => (
            tr(sc::FFmpegOptionsWindow_Codec_VP9_software),
            tr(sc::FFmpegOptionsWindow_Codec_VP9_software_hint),
        ),
        FFmpegVideoCodec::libxvid => (
            tr(sc::FFmpegOptionsWindow_Codec_MPEG4_Xvid),
            tr(sc::FFmpegOptionsWindow_Codec_MPEG4_Xvid_hint),
        ),
        FFmpegVideoCodec::h264_nvenc => (
            tr(sc::FFmpegOptionsWindow_Codec_H264_NVIDIA),
            tr(sc::FFmpegOptionsWindow_Codec_H264_NVIDIA_hint),
        ),
        FFmpegVideoCodec::hevc_nvenc => (
            tr(sc::FFmpegOptionsWindow_Codec_HEVC_NVIDIA),
            tr(sc::FFmpegOptionsWindow_Codec_HEVC_NVIDIA_hint),
        ),
        FFmpegVideoCodec::h264_amf => (
            tr(sc::FFmpegOptionsWindow_Codec_H264_AMD),
            tr(sc::FFmpegOptionsWindow_Codec_H264_AMD_hint),
        ),
        FFmpegVideoCodec::hevc_amf => (
            tr(sc::FFmpegOptionsWindow_Codec_HEVC_AMD),
            tr(sc::FFmpegOptionsWindow_Codec_HEVC_AMD_hint),
        ),
        FFmpegVideoCodec::h264_qsv => (
            tr(sc::FFmpegOptionsWindow_Codec_H264_Intel_Quick_Sync),
            tr(sc::FFmpegOptionsWindow_Codec_H264_Intel_Quick_Sync_hint),
        ),
        FFmpegVideoCodec::hevc_qsv => (
            tr(sc::FFmpegOptionsWindow_Codec_HEVC_Intel_Quick_Sync),
            tr(sc::FFmpegOptionsWindow_Codec_HEVC_Intel_Quick_Sync_hint),
        ),
        FFmpegVideoCodec::gif => (
            tr(sc::FFmpegOptionsWindow_Codec_animated_GIF),
            tr(sc::FFmpegOptionsWindow_Codec_animated_GIF_hint),
        ),
        FFmpegVideoCodec::libwebp => (
            tr(sc::FFmpegOptionsWindow_Codec_animated_WebP),
            tr(sc::FFmpegOptionsWindow_Codec_animated_WebP_hint),
        ),
        FFmpegVideoCodec::apng => (
            tr(sc::FFmpegOptionsWindow_Codec_animated_PNG),
            tr(sc::FFmpegOptionsWindow_Codec_animated_PNG_hint),
        ),
    }
}

pub fn audio_codec_label(codec: FFmpegAudioCodec) -> &'static str {
    match codec {
        FFmpegAudioCodec::libvoaacenc => "AAC",
        FFmpegAudioCodec::libopus => "Opus",
        FFmpegAudioCodec::libvorbis => "Vorbis",
        FFmpegAudioCodec::libmp3lame => "MP3",
    }
}

pub fn x264_preset_label(preset: FFmpegPreset) -> &'static str {
    tr(match preset {
        FFmpegPreset::ultrafast => sc::FFmpegOptionsWindow_Preset_ultra_fast,
        FFmpegPreset::superfast => sc::FFmpegOptionsWindow_Preset_super_fast,
        FFmpegPreset::veryfast => sc::FFmpegOptionsWindow_Preset_very_fast,
        FFmpegPreset::faster => sc::FFmpegOptionsWindow_Preset_faster,
        FFmpegPreset::fast => sc::FFmpegOptionsWindow_Preset_fast,
        FFmpegPreset::medium => sc::FFmpegOptionsWindow_Preset_medium,
        FFmpegPreset::slow => sc::FFmpegOptionsWindow_Preset_slow,
        FFmpegPreset::slower => sc::FFmpegOptionsWindow_Preset_slower,
        FFmpegPreset::veryslow => sc::FFmpegOptionsWindow_Preset_very_slow,
        FFmpegPreset::placebo => sc::FFmpegOptionsWindow_Preset_placebo,
    })
}

pub fn nvenc_preset_label(preset: FFmpegNVENCPreset) -> &'static str {
    tr(match preset {
        FFmpegNVENCPreset::p1 => sc::FFmpegOptionsWindow_NVENC_fastest_lowest_quality,
        FFmpegNVENCPreset::p2 => sc::FFmpegOptionsWindow_NVENC_faster_lower_quality,
        FFmpegNVENCPreset::p3 => sc::FFmpegOptionsWindow_NVENC_fast_low_quality,
        FFmpegNVENCPreset::p4 => sc::FFmpegOptionsWindow_NVENC_medium_medium_quality,
        FFmpegNVENCPreset::p5 => sc::FFmpegOptionsWindow_NVENC_slow_good_quality,
        FFmpegNVENCPreset::p6 => sc::FFmpegOptionsWindow_NVENC_slower_better_quality,
        FFmpegNVENCPreset::p7 => sc::FFmpegOptionsWindow_NVENC_slowest_best_quality,
    })
}

pub fn nvenc_tune_label(tune: FFmpegNVENCTune) -> &'static str {
    tr(match tune {
        FFmpegNVENCTune::hq => sc::FFmpegOptionsWindow_NVENC_high_quality,
        FFmpegNVENCTune::ll => sc::FFmpegOptionsWindow_NVENC_low_latency,
        FFmpegNVENCTune::ull => sc::FFmpegOptionsWindow_NVENC_ultra_low_latency,
        FFmpegNVENCTune::lossless => sc::FFmpegOptionsWindow_NVENC_lossless,
    })
}

pub fn gif_stats_mode_label(mode: FFmpegPaletteGenStatsMode) -> &'static str {
    tr(match mode {
        FFmpegPaletteGenStatsMode::full => sc::FFmpegOptionsWindow_Palette_full,
        FFmpegPaletteGenStatsMode::diff => sc::FFmpegOptionsWindow_Palette_diff,
        FFmpegPaletteGenStatsMode::single => sc::FFmpegOptionsWindow_Palette_single,
    })
}

pub fn gif_dither_label(dither: FFmpegPaletteUseDither) -> &'static str {
    match dither {
        FFmpegPaletteUseDither::none => tr(sc::FFmpegOptionsWindow_None),
        other => other.name(),
    }
}

pub fn amf_usage_label(usage: FFmpegAMFUsage) -> &'static str {
    tr(match usage {
        FFmpegAMFUsage::transcoding => sc::FFmpegOptionsWindow_AMF_generic_transcoding,
        FFmpegAMFUsage::ultralowlatency => {
            sc::FFmpegOptionsWindow_AMF_ultra_low_latency_transcoding
        }
        FFmpegAMFUsage::lowlatency => sc::FFmpegOptionsWindow_AMF_low_latency_transcoding,
        FFmpegAMFUsage::webcam => sc::FFmpegOptionsWindow_AMF_webcam,
        FFmpegAMFUsage::high_quality => sc::FFmpegOptionsWindow_AMF_high_quality_transcoding,
        FFmpegAMFUsage::lowlatency_high_quality => {
            sc::FFmpegOptionsWindow_AMF_low_latency_high_quality_transcoding
        }
    })
}

pub fn amf_quality_label(q: FFmpegAMFQuality) -> &'static str {
    tr(match q {
        FFmpegAMFQuality::speed => sc::FFmpegOptionsWindow_AMF_prefer_speed,
        FFmpegAMFQuality::balanced => sc::FFmpegOptionsWindow_AMF_balanced,
        FFmpegAMFQuality::quality => sc::FFmpegOptionsWindow_AMF_prefer_quality,
    })
}

pub fn qsv_preset_label(preset: FFmpegQSVPreset) -> &'static str {
    tr(match preset {
        FFmpegQSVPreset::veryfast => sc::FFmpegOptionsWindow_Preset_very_fast,
        FFmpegQSVPreset::faster => sc::FFmpegOptionsWindow_Preset_faster,
        FFmpegQSVPreset::fast => sc::FFmpegOptionsWindow_Preset_fast,
        FFmpegQSVPreset::medium => sc::FFmpegOptionsWindow_Preset_medium,
        FFmpegQSVPreset::slow => sc::FFmpegOptionsWindow_Preset_slow,
        FFmpegQSVPreset::slower => sc::FFmpegOptionsWindow_Preset_slower,
        FFmpegQSVPreset::veryslow => sc::FFmpegOptionsWindow_Preset_very_slow,
    })
}

type OnSave = Rc<dyn Fn(FFmpegOptions, &mut App)>;

/// Opens the FFmpeg screen recording options window (`940 × 720`, min `760 × 620`).
///
/// Invokes `on_save` whenever options change so edits stay in sync with the caller's settings, and saves the settings
/// files once, when the window closes (a field typed into would otherwise write them on every key). Centred on `owner`
/// (`CenterOwner`; its rectangle and display, [`sharex_ui::window_place::owner_place`]).
pub fn open(
    on_save: impl Fn(FFmpegOptions, &mut App) + 'static,
    initial: FFmpegOptions,
    fps: i32,
    duration: f32,
    draw_cursor: bool,
    owner: sharex_ui::window_place::OwnerPlace,
    cx: &mut App,
) {
    let bounds = sharex_ui::window_place::centered_on_owner(owner.0, owner.1, size(px(940.0), px(720.0)), cx);
    let title = SharedString::from(tr(sc::FFmpegOptionsWindow_Title));
    let window_options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(title.clone()),
            appears_transparent: false,
            traffic_light_position: None,
        }),
        window_min_size: Some(size(px(760.0), px(620.0))),
        is_resizable: true,
        display_id: owner.1,
        app_id: Some("ShareX".into()),
        ..Default::default()
    };
    let on_save: OnSave = Rc::new(on_save);
    let opened = cx.open_window(window_options, move |window, cx| {
        window.set_window_title(&title);
        window.on_window_should_close(cx, |_, cx| {
            AppState::get_mut(cx).save();
            true
        });
        cx.new(|cx| FfmpegOptionsWindow::new(initial, fps, duration, draw_cursor, on_save, window, cx))
    });
    sharex_ui::open_detached(opened, "FFmpeg options window", cx);
}

/// Convenience helper for opening `FFmpegOptionsWindow` directly against default task settings
/// (`hotkey_index = None`) or a specific hotkey's task settings (`Some(index)`), over `owner` (Task settings).
pub fn open_for_task_settings(hotkey_index: Option<usize>, owner: sharex_ui::window_place::OwnerPlace, cx: &mut App) {
    let capture = {
        let state = AppState::get(cx);
        match hotkey_index {
            None => state.config.default_task_settings.capture(),
            Some(i) => state
                .hotkeys
                .hotkeys
                .get(i)
                .map(|h| state.resolve(&h.task_settings).capture())
                .unwrap_or_else(|| state.config.default_task_settings.capture()),
        }
    };
    let duration = if capture.screen_record_fixed_duration {
        capture.screen_record_duration
    } else {
        0.0
    };
    open(
        move |updated, cx| {
            let state = AppState::get_mut(cx);
            let defaults = state.config.default_task_settings.capture();
            match hotkey_index {
                None => {
                    state
                        .config
                        .default_task_settings
                        .capture_settings
                        .get_or_insert_with(TaskSettingsCapture::default)
                        .ffmpeg_options = updated;
                }
                Some(i) => {
                    if let Some(hotkey) = state.hotkeys.hotkeys.get_mut(i) {
                        hotkey.task_settings.use_default_capture_settings = false;
                        hotkey
                            .task_settings
                            .capture_settings
                            .get_or_insert_with(|| defaults.clone())
                            .ffmpeg_options = updated;
                    }
                }
            }
        },
        capture.ffmpeg_options,
        capture.screen_record_fps,
        duration,
        capture.screen_record_show_cursor,
        owner,
        cx,
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpenCombo {
    VideoSource,
    AudioSource,
    VideoCodec,
    AudioCodec,
    X264Preset,
    NvencPreset,
    NvencTune,
    GifStatsMode,
    GifDither,
    AmfUsage,
    AmfQuality,
    QsvPreset,
    AacBitrate,
    OpusBitrate,
    VorbisQuality,
    Mp3Quality,
}

struct FfmpegOptionsWindow {
    model: FfmpegOptionsModel,
    on_save: OnSave,
    open_combo: Option<OpenCombo>,
    cli_path_input: Entity<InputState>,
    user_args_input: Entity<InputState>,
    command_input: Entity<TextareaState>,
    numeric_inputs: Vec<(NumericField, Entity<InputState>)>,
    updating_command_box: bool,
    scroll: gpui::ScrollHandle,
    focus: FocusHandle,
    /// The device discovery running, by number, and the FFmpeg it asks: a newly picked FFmpeg is asked at once, and an
    /// older answer is dropped.
    device_request: u64,
    devices_for: Option<std::path::PathBuf>,
    _subscriptions: Vec<Subscription>,
}

impl FfmpegOptionsWindow {
    fn new(
        initial: FFmpegOptions,
        fps: i32,
        duration: f32,
        draw_cursor: bool,
        on_save: OnSave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let model = FfmpegOptionsModel::new(
            initial,
            fps,
            duration,
            draw_cursor,
            CapturePlatform::current(),
        );
        let mut subs = Vec::new();

        // The placeholders of these two boxes are `fields::watermark`s (the kit's own would be in its `muted_foreground`).
        let cli_path_input = cx.new(|cx| {
            InputState::new(window, cx).default_value(model.options.cli_path.clone())
        });
        subs.push(cx.subscribe_in(
            &cli_path_input,
            window,
            |this: &mut Self, state, e: &InputEvent, _, cx| {
                if matches!(e, InputEvent::Change) {
                    this.model.options.cli_path = state.read(cx).value().to_string();
                    this.emit_save(cx);
                }
            },
        ));

        let user_args_input = cx.new(|cx| {
            InputState::new(window, cx).default_value(model.options.user_args.clone())
        });
        subs.push(cx.subscribe_in(
            &user_args_input,
            window,
            |this: &mut Self, state, e: &InputEvent, window, cx| {
                if matches!(e, InputEvent::Change) {
                    this.model.options.user_args = state.read(cx).value().to_string();
                    this.sync_command_preview(window, cx);
                    this.emit_save(cx);
                }
            },
        ));

        let initial_preview = model.command_preview();
        let command_input = cx.new(|cx| {
            sharex_ui::scroll_bar::text_area(
                TextareaState::new(window, cx)
                    .soft_wrap(true)
                    .default_value(initial_preview),
            )
        });
        subs.push(cx.subscribe_in(
            &command_input,
            window,
            |this: &mut Self, state, e: &InputEvent, _, cx| {
                if matches!(e, InputEvent::Change)
                    && !this.updating_command_box
                    && this.model.options.use_custom_commands
                {
                    this.model.options.custom_commands = state.read(cx).value().to_string();
                    this.emit_save(cx);
                }
            },
        ));

        let mut numeric_inputs = Vec::with_capacity(NumericField::ALL.len());
        for field in NumericField::ALL {
            let text = field.get(&model.options).to_string();
            let state = cx.new(|cx| InputState::new(window, cx).default_value(text));
            sharex_ui::text_undo::number_box(&state, cx);
            subs.push(cx.subscribe_in(
                &state,
                window,
                move |this: &mut Self, state, e: &InputEvent, window, cx| {
                    this.on_numeric_event(field, state, e, window, cx);
                },
            ));
            numeric_inputs.push((field, state));
        }

        let mut this = Self {
            model,
            on_save,
            open_combo: None,
            cli_path_input,
            user_args_input,
            command_input,
            numeric_inputs,
            updating_command_box: false,
            scroll: gpui::ScrollHandle::new(),
            focus: sharex_ui::focus::initial_focus(window, cx),
            device_request: 0,
            devices_for: None,
            _subscriptions: subs,
        };
        this.refresh_devices(window, cx);
        this
    }

    fn emit_save(&self, cx: &mut Context<Self>) {
        (self.on_save)(self.model.options.clone(), cx);
        cx.notify();
    }

    fn resolved_ffmpeg_path(&self, cx: &App) -> PathBuf {
        let personal = cx
            .try_global::<AppState>()
            .map(|s| s.paths.personal_folder.clone())
            .unwrap_or_else(sharex_core::paths::default_personal_folder);
        let app = sharex_core::paths::application_folder();
        resolve_ffmpeg_path(&self.model.options, Some(&personal), Some(&app))
    }

    fn numeric_input(&self, field: NumericField) -> &Entity<InputState> {
        &self
            .numeric_inputs
            .iter()
            .find(|(f, _)| *f == field)
            .expect("every numeric field has an input")
            .1
    }

    fn on_numeric_event(
        &mut self,
        field: NumericField,
        state: &Entity<InputState>,
        e: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match e {
            InputEvent::Change => {
                if let Some(v) = field.parse(&state.read(cx).value()) {
                    field.set(&mut self.model.options, v);
                    self.sync_command_preview(window, cx);
                    self.emit_save(cx);
                }
            }
            InputEvent::PressEnter { .. } | InputEvent::Blur => {
                let text = field.get(&self.model.options).to_string();
                state.set_text_if_changed(text, window, cx);
            }
            _ => {}
        }
    }

    fn step_numeric(
        &mut self,
        field: NumericField,
        direction: i32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = field.get(&self.model.options) + direction * field.step();
        field.set(&mut self.model.options, next);
        let text = field.get(&self.model.options).to_string();
        self.numeric_input(field)
            .clone()
            .set_text(text, window, cx);
        self.sync_command_preview(window, cx);
        self.emit_save(cx);
    }

    fn sync_all_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cli = self.model.options.cli_path.clone();
        self.cli_path_input
            .set_text(cli, window, cx);
        let user_args = self.model.options.user_args.clone();
        self.user_args_input
            .set_text(user_args, window, cx);
        for field in NumericField::ALL {
            let val = field.get(&self.model.options).to_string();
            self.numeric_input(field)
                .clone()
                .set_text(val, window, cx);
        }
        self.sync_command_preview(window, cx);
    }

    fn sync_command_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let preview = self.model.command_preview();
        self.updating_command_box = true;
        self.command_input.set_text_if_changed(preview, window, cx);
        self.updating_command_box = false;
    }

    fn refresh_devices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ffmpeg_path = self.resolved_ffmpeg_path(cx);
        if self.model.refreshing_devices && self.devices_for.as_deref() == Some(ffmpeg_path.as_path()) {
            return;
        }
        self.device_request += 1;
        let request = self.device_request;
        self.devices_for = Some(ffmpeg_path.clone());
        self.model.refreshing_devices = true;
        self.model.device_status = tr(sc::FFmpegOptionsWindow_Looking_for_devices).to_string();
        cx.notify();

        let platform = self.model.platform;
        cx.spawn_in(window, async move |this, cx| {
            let err_path = ffmpeg_path.clone();
            let result = sharex_ui::large_stack::spawn("ffmpeg-devices", move || {
                list_ffmpeg_devices(&ffmpeg_path, platform)
                    .map_err(|e| format!("{e:#}"))
                    .map(|d| (ffmpeg_path.clone(), d))
                    .map_err(|e| (ffmpeg_path, e))
            })
            .await
            .unwrap_or_else(|e| Err((err_path, e.to_string())));
            let _ = this.update_in(cx, |view, window, cx| {
                if view.device_request != request {
                    return;
                }
                match result {
                    Ok((path, devices)) => view.model.apply_discovered_devices(&path, Ok(devices)),
                    Err((path, err)) => view.model.apply_discovered_devices(&path, Err(err)),
                }
                view.sync_command_preview(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn browse_ffmpeg(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ffmpeg_path = self.resolved_ffmpeg_path(cx);
        let start = crate::picker_types::ffmpeg_start_folder(&ffmpeg_path, crate::picker_types::program_files_folder().as_deref());
        let receiver = sharex_ui::open_dialog::prompt_for_paths(
            sharex_ui::open_dialog::OpenOptions::file()
                .file_types(crate::picker_types::ffmpeg_types())
                .start_folder_opt(start)
                .title(ffmpeg_text(self.model.platform, sc::FFmpegOptionsWindow_Browse_for_ffmpeg, sc::FFmpegOptionsWindow_Browse_for_ffmpeg_Unix)),
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(chosen) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |view, window, cx| {
                let text = chosen.to_string_lossy().into_owned();
                view.model.options.override_cli_path = true;
                view.model.options.cli_path = text.clone();
                view.cli_path_input
                    .set_text(text, window, cx);
                view.emit_save(cx);
                view.refresh_devices(window, cx);
            });
        })
        .detach();
    }

    fn confirm_reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.model.reset_encoding_options();
        self.sync_all_inputs(window, cx);
        self.emit_save(cx);
        self.refresh_devices(window, cx);
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.key != "escape" {
            return;
        }
        if self.open_combo.is_some() {
            self.open_combo = None;
            cx.notify();
            cx.stop_propagation();
        } else if self.model.reset_confirm_open {
            self.model.reset_confirm_open = false;
            cx.notify();
            cx.stop_propagation();
        } else {
            // `remove_window` skips the close handler that saves the settings.
            AppState::get_mut(cx).save();
            window.remove_window();
            cx.stop_propagation();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_combo(
        &self,
        combo_id: OpenCombo,
        dom_id: &'static str,
        label: &'static str,
        placeholder: &'static str,
        items: Vec<SharedString>,
        selected: usize,
        enabled: bool,
        p: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_select: impl Fn(&mut Self, usize, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let is_open = self.open_combo == Some(combo_id);
        let select = Rc::new(fields::by_value(cx, move |this: &mut Self, idx: usize, w, cx| {
            this.open_combo = None;
            on_select(this, idx, w, cx);
        }));
        let set_open = fields::by_value(cx, move |this: &mut Self, open: bool, _, cx| {
            this.open_combo = open.then_some(combo_id);
            cx.notify();
        });
        let nav = combo::state(dom_id, window, cx);
        let keys = ComboKeys::new(is_open, items.clone(), Some(selected), set_open, {
            let select = select.clone();
            move |i, w, cx| select(i, w, cx)
        })
        .enabled(enabled);
        let trigger = sharex_ui::a11y::name(
            fields::combo(dom_id, items.get(selected).cloned(), placeholder, enabled, p),
            label,
        )
        .w_full()
        // The one combo box with a `ToolTip.Tip`.
        .when(combo_id == OpenCombo::X264Preset, |d| d.tip(tr(sc::FFmpegOptionsWindow_Faster_presets_hint)))
        .when(enabled, |d| {
            d.on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                if sharex_ui::dismiss::just_closed(dom_id, e) {
                    return;
                }
                this.open_combo = if this.open_combo == Some(combo_id) {
                    None
                } else {
                    Some(combo_id)
                };
                cx.notify();
            }))
        });

        let mut wrapper = div()
            .relative()
            .w_full()
            .child(combo::keyboard(trigger, &nav, keys, p, window, cx));
        if is_open && enabled {
            let list = form::combo_list(
                SharedString::from(format!("{dom_id}-list")),
                items,
                selected,
                220.0,
                nav.read(cx).list(),
                p,
                move |i, w, cx| select(i, w, cx),
            );
            wrapper = sharex_ui::combo::with_drop_down(wrapper, list, 3);
        }
        wrapper.into_any_element()
    }

    fn render_numeric(&self, field: NumericField, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let state = self.numeric_input(field).clone();
        // A button stops at its end of the range (`SetValidSpinDirection`).
        let ((min, max), value) = (field.range(), field.get(&self.model.options));
        let spin_dirs = (value < max, value > min);
        // `NumericUpDown.number`: 150 wide, ShareX's `MinHeight` 40, the value centred between the border and the
        // spinner, as every plain `NumericUpDown` draws it.
        let mut density = Theme::get(cx).density.clone();
        density.settings_number_box_height = 40.0;
        let input = sharex_ui::text_menu::input(
            sharex_ui::a11y::text_input(form::frame_input(&state), field.label()).text_center(),
            &state,
        );
        let key = format!("ffmpeg-{field:?}");
        form::number_box_spin(
            &key,
            true,
            spin_dirs,
            150.0,
            input,
            cx.listener(move |this, _, window, cx| this.step_numeric(field, 1, window, cx)),
            cx.listener(move |this, _, window, cx| this.step_numeric(field, -1, window, cx)),
            p,
            &density,
        )
        .into_any_element()
    }

    fn render_header(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let lh = Theme::get(cx).line_height;
        let right_controls: AnyElement = if self.model.reset_confirm_open {
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(hsla(p.text))
                        .child(tr(sc::FFmpegOptionsWindow_Reset_all_options)),
                )
                .child(
                    sharex_ui::a11y::name(
                        dialog::button("ffmpeg-reset-cancel", p),
                        tr(sc::FFmpegOptionsWindow_Cancel),
                    )
                    .child(tr(sc::FFmpegOptionsWindow_Cancel))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.model.reset_confirm_open = false;
                        cx.notify();
                    })),
                )
                .child(
                    sharex_ui::a11y::name(
                        dialog::primary_button("ffmpeg-reset-confirm", p),
                        tr(sc::FFmpegOptionsWindow_Reset),
                    )
                    .child(tr(sc::FFmpegOptionsWindow_Reset))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.confirm_reset(window, cx);
                    })),
                )
                .into_any_element()
        } else {
            let tip = tr(sc::FFmpegOptionsWindow_Reset_encoding_options);
            sharex_ui::a11y::name(
                dialog::button_for("ffmpeg-reset-btn", ButtonContent::TextBlock, true, p),
                tr(sc::FFmpegOptionsWindow_Reset_options),
            )
            .gap(px(8.0))
            .child(icon(i::RESET, 15.0, p.text))
            .child(sharex_ui::fields::button_text_block(tr(sc::FFmpegOptionsWindow_Reset_options), cx))
            .button_tip(tip)
            .on_click(cx.listener(|this, _, _, cx| {
                this.model.reset_confirm_open = true;
                cx.notify();
            }))
            .into_any_element()
        };

        div()
            .px(px(20.0))
            .py(px(18.0))
            .bg(hsla(p.background_toolbar))
            .scaled_border_b(1.0)
            .border_color(hsla(p.border))
            .flex()
            .items_center()
            .gap(px(14.0))
            .child(
                div()
                    .size(px(44.0))
                    .flex_none()
                    .rounded(px(10.0))
                    .bg(accent_gradient(p))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(i::VIDEO, 22.0, p.accent_foreground)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    // `TextBlock.page-title` (24 px SemiBold) and `.page-description` (13 px in the global style's
                    // SemiBold, secondary colour).
                    .child(
                        text_block(24.0, lh)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hsla(p.text))
                            .child(tr(sc::FFmpegOptionsWindow_Screen_recording)),
                    )
                    .child(
                        text_block(13.0, lh)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hsla(p.text_secondary))
                            .child(sharex_ui::line_text::wrapping(tr(sc::FFmpegOptionsWindow_Description))),
                    ),
            )
            .child(right_controls)
            .into_any_element()
    }

    fn render_tabs(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let hover = hsla(p.control_background_hover);
        // The items' `TextBlock` lines, rounded up as Avalonia rounds them: 18 px at 13 px, so each item is 30 high.
        let line = sharex_ui::size_to_content::text_block_line(13.0, Theme::get(cx).line_height);
        let mut strip = div()
            .bg(hsla(p.background_toolbar))
            .rounded(px(6.0))
            .p(px(4.0))
            .flex()
            .items_center()
            .gap(px(3.0));

        for tab in OptionsTab::ALL {
            let selected = self.model.active_tab == tab;
            let fg = if selected { p.accent_foreground } else { p.text };
            let label = tab.label();
            let item = sharex_ui::a11y::button(
                div().id(SharedString::from(format!("ffmpeg-tab-{tab:?}"))),
                label,
            )
            .px(px(11.0))
            .py(px(6.0))
            .line_height(px(line))
            // A `TextBlock` beside the icon: the global style's SemiBold.
            .font_weight(FontWeight::SEMIBOLD)
            .rounded(px(4.0))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_color(hsla(fg))
            .when(selected, |d| d.bg(accent_gradient(p)))
            .when(!selected, |d| d.hover(move |s| s.bg(hover)))
            .child(icon(tab.icon(), 15.0, fg))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_combo = None;
                this.model.active_tab = tab;
                cx.notify();
            }));
            strip = strip.child(item);
        }

        div().flex().child(strip).into_any_element()
    }

    fn render_sources_tab(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let lh = Theme::get(cx).line_height;
        let override_cli = self.model.options.override_cli_path;
        let browse_tip = ffmpeg_text(self.model.platform, sc::FFmpegOptionsWindow_Browse_for_ffmpeg, sc::FFmpegOptionsWindow_Browse_for_ffmpeg_Unix);
        let path_label = ffmpeg_text(self.model.platform, sc::FFmpegOptionsWindow_Path_to_ffmpeg, sc::FFmpegOptionsWindow_Path_to_ffmpeg_Unix);
        let cli_focus = self.cli_path_input.read(cx).focus_handle(cx);
        sharex_ui::focus::skip_input(&self.cli_path_input, !override_cli, cx);

        let path_card = section_card(p, 14.0)
            .child(section_title(tr(sc::FFmpegOptionsWindow_FFmpeg_executable), p, lh))
            .child(text_block_check(
                "ffmpeg-custom-path",
                tr(sc::FFmpegOptionsWindow_Use_custom_path),
                override_cli,
                p,
                (Theme::get(cx).font_family, lh),
                fields::by_value(cx, |this: &mut Self, checked: bool, window, cx| {
                    this.model.options.override_cli_path = checked;
                    this.emit_save(cx);
                    this.refresh_devices(window, cx);
                }),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div().relative().flex_1().min_w_0().child(
                            fields::text_box_for(&cli_focus, override_cli, p)
                                .w_full()
                                .relative()
                                .child(
                                    div().flex_1().min_w_0().child(
                                        sharex_ui::text_menu::input(
                                            sharex_ui::a11y::text_input(
                                                Input::new(&self.cli_path_input)
                                                    .appearance(false)
                                                    .px_0(),
                                                path_label,
                                            )
                                            .readonly(!override_cli),
                                            &self.cli_path_input,
                                        ),
                                    ),
                                )
                                .children(fields::watermark(&self.cli_path_input, path_label, 8.0, cx))
                                .when(!override_cli, |d| d.child(fields::disabled_input_cover())),
                        ),
                    )
                    .child(
                        sharex_ui::a11y::name(
                            button_frame("ffmpeg-browse-btn", p, false, !override_cli),
                            browse_tip,
                        )
                        .size(px(40.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .button_tip_if_enabled(override_cli, browse_tip)
                        .child(icon(
                            i::FOLDER_OPEN,
                            16.0,
                            if override_cli {
                                p.text
                            } else {
                                disabled_foreground(p)
                            },
                        ))
                        .when(override_cli, |d| {
                            d.on_click(cx.listener(|this, _, window, cx| {
                                this.browse_ffmpeg(window, cx);
                            }))
                        }),
                    )
            );

        let video_items: Vec<SharedString> = self
            .model
            .video_sources
            .iter()
            .map(|d| SharedString::from(d.title.clone()))
            .collect();
        let audio_items: Vec<SharedString> = self
            .model
            .audio_sources
            .iter()
            .map(|d| SharedString::from(d.title.clone()))
            .collect();

        let video_combo = self.render_combo(
            OpenCombo::VideoSource,
            "ffmpeg-video-source",
            tr(sc::FFmpegOptionsWindow_Video_source),
            tr(sc::FFmpegOptionsWindow_Choose_video_source),
            video_items,
            self.model.selected_video_source_index(),
            true,
            p,
            window,
            cx,
            |this, idx, window, cx| {
                if let Some(dev) = this.model.video_sources.get(idx) {
                    this.model.options.video_source = dev.value.clone();
                    this.sync_command_preview(window, cx);
                    this.emit_save(cx);
                }
            },
        );
        let audio_combo = self.render_combo(
            OpenCombo::AudioSource,
            "ffmpeg-audio-source",
            tr(sc::FFmpegOptionsWindow_Audio_source),
            tr(sc::FFmpegOptionsWindow_Choose_audio_source),
            audio_items,
            self.model.selected_audio_source_index(),
            true,
            p,
            window,
            cx,
            |this, idx, window, cx| {
                if let Some(dev) = this.model.audio_sources.get(idx) {
                    this.model.options.audio_source = dev.value.clone();
                    this.sync_command_preview(window, cx);
                    this.emit_save(cx);
                }
            },
        );

        let sources_card = section_card(p, 14.0)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(section_title(tr(sc::FFmpegOptionsWindow_Capture_sources), p, lh))
                    .child(
                        sharex_ui::a11y::name(
                            dialog::button_for(
                                "ffmpeg-refresh-devices",
                                ButtonContent::TextBlock,
                                !self.model.refreshing_devices,
                                p,
                            ),
                            tr(sc::FFmpegOptionsWindow_Refresh_devices),
                        )
                        .gap(px(8.0))
                        .child(icon(i::REFRESH, 15.0, p.text))
                        .child(sharex_ui::fields::button_text_block(tr(sc::FFmpegOptionsWindow_Refresh_devices), cx))
                        .when(!self.model.refreshing_devices, |d| {
                            d.on_click(cx.listener(|this, _, window, cx| {
                                this.refresh_devices(window, cx);
                            }))
                        }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(field_label(tr(sc::FFmpegOptionsWindow_Video_source), p, lh))
                            .child(video_combo),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(field_label(tr(sc::FFmpegOptionsWindow_Audio_source), p, lh))
                            .child(audio_combo),
                    ),
            )
            .child(
                info_card(p, None)
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(icon(i::INFO, INFO_ICON, p.accent_start))
                    .child(div().flex_1().min_w_0().child(hint_text(self.model.device_status.clone(), p, lh)))
                    .when(offers_recorder_devices(self.model.platform), |card| {
                        card.child(
                            sharex_ui::a11y::name(
                                dialog::button("ffmpeg-get-recorder-devices", p),
                                tr(sc::FFmpegOptionsWindow_Get_recorder_devices),
                            )
                            .child(tr(sc::FFmpegOptionsWindow_Get_recorder_devices))
                            .on_click(|_, _, _| sharex_core::shell::open_url(RECORDER_DEVICES_URL)),
                        )
                    }),
            );

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(path_card)
            .child(sources_card)
            .into_any_element()
    }

    fn render_video_tab(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let lh = Theme::get(cx).line_height;
        let codec_items: Vec<SharedString> = FFmpegVideoCodec::ALL
            .iter()
            .map(|c| SharedString::from(video_codec_label(*c)))
            .collect();
        let (summary, hint) = video_codec_description(self.model.options.video_codec);

        let left_card = section_card(p, 12.0)
            .w(px(300.0))
            .flex_none()
            .child(section_title(tr(sc::FFmpegOptionsWindow_Video_encoder), p, lh))
            .child(self.render_combo(
                OpenCombo::VideoCodec,
                "ffmpeg-video-codec",
                tr(sc::FFmpegOptionsWindow_Video_encoder),
                "",
                codec_items,
                self.model.options.video_codec.index(),
                true,
                p,
                window,
                cx,
                |this, idx, window, cx| {
                    if let Some(&codec) = FFmpegVideoCodec::ALL.get(idx) {
                        this.model.options.video_codec = codec;
                        this.sync_command_preview(window, cx);
                        this.emit_save(cx);
                    }
                },
            ))
            .child(
                info_card(p, None)
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(hsla(p.text))
                            .child(sharex_ui::line_text::wrapping(summary)),
                    )
                    .child(hint_text(hint, p, lh)),
            );

        // The codec's `...SettingsPanel` under the title, with its own `Spacing`: 8 for VPx and Xvid, 12 for the others.
        let panel_kind = self.model.video_settings_panel();
        let panel_gap = if matches!(panel_kind, VideoSettingsPanel::Vpx | VideoSettingsPanel::Xvid) { 8.0 } else { 12.0 };
        let mut right_card = div().flex().flex_col().gap(px(panel_gap));

        match panel_kind {
            VideoSettingsPanel::X264 => {
                let presets: Vec<SharedString> = FFmpegPreset::ALL
                    .iter()
                    .map(|pr| SharedString::from(x264_preset_label(*pr)))
                    .collect();
                right_card = right_card
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(field_label(tr(sc::FFmpegOptionsWindow_Preset), p, lh))
                            .child(self.render_combo(
                                OpenCombo::X264Preset,
                                "ffmpeg-x264-preset",
                                tr(sc::FFmpegOptionsWindow_Preset),
                                "",
                                presets,
                                self.model.options.x264_preset.index(),
                                true,
                                p,
                                window,
                                cx,
                                |this, idx, window, cx| {
                                    if let Some(&preset) = FFmpegPreset::ALL.get(idx) {
                                        this.model.options.x264_preset = preset;
                                        this.sync_command_preview(window, cx);
                                        this.emit_save(cx);
                                    }
                                },
                            )),
                    )
                    .when(self.model.show_slow_preset_warning(), |card| {
                        card.child(
                            info_card(p, Some(GOLDENROD))
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(icon(i::WARNING, INFO_ICON, GOLDENROD))
                                .child(hint_text(tr(sc::FFmpegOptionsWindow_Slow_presets_warning), p, lh)),
                        )
                    })
                    .child(text_block_check(
                        "ffmpeg-x264-use-bitrate",
                        tr(sc::FFmpegOptionsWindow_Use_target_bitrate),
                        self.model.options.x264_use_bitrate,
                        p,
                        (Theme::get(cx).font_family, lh),
                        fields::by_value(cx, |this: &mut Self, checked: bool, window, cx| {
                            this.model.options.x264_use_bitrate = checked;
                            this.sync_command_preview(window, cx);
                            this.emit_save(cx);
                        }),
                    ));
                if self.model.options.x264_use_bitrate {
                    right_card = right_card.child(
                        div()
                            .flex()
                            .flex_col()
                            .child(field_label(tr(sc::FFmpegOptionsWindow_Target_bitrate), p, lh))
                            .child(self.render_numeric(NumericField::X264Bitrate, p, cx)),
                    );
                } else {
                    right_card = right_card.child(
                        div()
                            .flex()
                            .flex_col()
                            .child(field_label(
                                tr(sc::FFmpegOptionsWindow_Constant_rate_factor),
                                p,
                                lh,
                            ))
                            .child(self.render_numeric(NumericField::X264Crf, p, cx))
                            .child(hint_text(tr(sc::FFmpegOptionsWindow_CRF_hint), p, lh).mt(px(6.0))),
                    );
                }
            }
            VideoSettingsPanel::Vpx => {
                right_card = right_card
                    .child(field_label(tr(sc::FFmpegOptionsWindow_Target_bitrate), p, lh))
                    .child(self.render_numeric(NumericField::VpxBitrate, p, cx));
            }
            VideoSettingsPanel::Xvid => {
                right_card = right_card
                    .child(field_label(
                        tr(sc::FFmpegOptionsWindow_Variable_bitrate_quality),
                        p,
                        lh,
                    ))
                    .child(self.render_numeric(NumericField::XvidQScale, p, cx))
                    .child(hint_text(tr(sc::FFmpegOptionsWindow_Variable_bitrate_hint), p, lh));
            }
            VideoSettingsPanel::Nvenc => {
                let presets: Vec<SharedString> = FFmpegNVENCPreset::ALL
                    .iter()
                    .map(|pr| SharedString::from(nvenc_preset_label(*pr)))
                    .collect();
                let tunes: Vec<SharedString> = FFmpegNVENCTune::ALL
                    .iter()
                    .map(|t| SharedString::from(nvenc_tune_label(*t)))
                    .collect();
                right_card = right_card
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(field_label(tr(sc::FFmpegOptionsWindow_Preset), p, lh))
                            .child(self.render_combo(
                                OpenCombo::NvencPreset,
                                "ffmpeg-nvenc-preset",
                                tr(sc::FFmpegOptionsWindow_Preset),
                                "",
                                presets,
                                self.model.options.nvenc_preset.index(),
                                true,
                                p,
                                window,
                                cx,
                                |this, idx, window, cx| {
                                    if let Some(&preset) = FFmpegNVENCPreset::ALL.get(idx) {
                                        this.model.options.nvenc_preset = preset;
                                        this.sync_command_preview(window, cx);
                                        this.emit_save(cx);
                                    }
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(field_label(tr(sc::FFmpegOptionsWindow_Tune), p, lh))
                            .child(self.render_combo(
                                OpenCombo::NvencTune,
                                "ffmpeg-nvenc-tune",
                                tr(sc::FFmpegOptionsWindow_Tune),
                                "",
                                tunes,
                                self.model.options.nvenc_tune.index(),
                                true,
                                p,
                                window,
                                cx,
                                |this, idx, window, cx| {
                                    if let Some(&tune) = FFmpegNVENCTune::ALL.get(idx) {
                                        this.model.options.nvenc_tune = tune;
                                        this.sync_command_preview(window, cx);
                                        this.emit_save(cx);
                                    }
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(field_label(tr(sc::FFmpegOptionsWindow_Target_bitrate), p, lh))
                            .child(self.render_numeric(NumericField::NvencBitrate, p, cx)),
                    );
            }
            VideoSettingsPanel::Gif => {
                let stats_modes: Vec<SharedString> = FFmpegPaletteGenStatsMode::ALL
                    .iter()
                    .map(|m| SharedString::from(gif_stats_mode_label(*m)))
                    .collect();
                let dithers: Vec<SharedString> = FFmpegPaletteUseDither::ALL
                    .iter()
                    .map(|d| SharedString::from(gif_dither_label(*d)))
                    .collect();
                right_card = right_card
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(field_label(tr(sc::FFmpegOptionsWindow_Palette_mode), p, lh))
                            .child(self.render_combo(
                                OpenCombo::GifStatsMode,
                                "ffmpeg-gif-stats-mode",
                                tr(sc::FFmpegOptionsWindow_Palette_mode),
                                "",
                                stats_modes,
                                self.model.options.gif_stats_mode.index(),
                                true,
                                p,
                                window,
                                cx,
                                |this, idx, window, cx| {
                                    if let Some(&mode) = FFmpegPaletteGenStatsMode::ALL.get(idx) {
                                        this.model.options.gif_stats_mode = mode;
                                        this.sync_command_preview(window, cx);
                                        this.emit_save(cx);
                                    }
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(field_label(tr(sc::FFmpegOptionsWindow_Dithering_mode), p, lh))
                            .child(self.render_combo(
                                OpenCombo::GifDither,
                                "ffmpeg-gif-dither",
                                tr(sc::FFmpegOptionsWindow_Dithering_mode),
                                "",
                                dithers,
                                self.model.options.gif_dither.index(),
                                true,
                                p,
                                window,
                                cx,
                                |this, idx, window, cx| {
                                    if let Some(&dither) = FFmpegPaletteUseDither::ALL.get(idx) {
                                        this.model.options.gif_dither = dither;
                                        this.sync_command_preview(window, cx);
                                        this.emit_save(cx);
                                    }
                                },
                            )),
                    )
                    .when(self.model.show_gif_bayer_scale(), |card| {
                        card.child(
                            div()
                                .flex()
                                .flex_col()
                                .child(field_label(tr(sc::FFmpegOptionsWindow_Bayer_scale), p, lh))
                                .child(self.render_numeric(NumericField::GifBayerScale, p, cx))
                                .child(hint_text(tr(sc::FFmpegOptionsWindow_Bayer_scale_hint), p, lh).mt(px(6.0))),
                        )
                    });
            }
            VideoSettingsPanel::Amf => {
                let usages: Vec<SharedString> = FFmpegAMFUsage::ALL
                    .iter()
                    .map(|u| SharedString::from(amf_usage_label(*u)))
                    .collect();
                let qualities: Vec<SharedString> = FFmpegAMFQuality::ALL
                    .iter()
                    .map(|q| SharedString::from(amf_quality_label(*q)))
                    .collect();
                right_card = right_card
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(field_label(tr(sc::FFmpegOptionsWindow_Usage), p, lh))
                            .child(self.render_combo(
                                OpenCombo::AmfUsage,
                                "ffmpeg-amf-usage",
                                tr(sc::FFmpegOptionsWindow_Usage),
                                "",
                                usages,
                                self.model.options.amf_usage.index(),
                                true,
                                p,
                                window,
                                cx,
                                |this, idx, window, cx| {
                                    if let Some(&usage) = FFmpegAMFUsage::ALL.get(idx) {
                                        this.model.options.amf_usage = usage;
                                        this.sync_command_preview(window, cx);
                                        this.emit_save(cx);
                                    }
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(field_label(tr(sc::FFmpegOptionsWindow_Quality), p, lh))
                            .child(self.render_combo(
                                OpenCombo::AmfQuality,
                                "ffmpeg-amf-quality",
                                tr(sc::FFmpegOptionsWindow_Quality),
                                "",
                                qualities,
                                self.model.options.amf_quality.index(),
                                true,
                                p,
                                window,
                                cx,
                                |this, idx, window, cx| {
                                    if let Some(&q) = FFmpegAMFQuality::ALL.get(idx) {
                                        this.model.options.amf_quality = q;
                                        this.sync_command_preview(window, cx);
                                        this.emit_save(cx);
                                    }
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(field_label(tr(sc::FFmpegOptionsWindow_Target_bitrate), p, lh))
                            .child(self.render_numeric(NumericField::AmfBitrate, p, cx)),
                    );
            }
            VideoSettingsPanel::Qsv => {
                let presets: Vec<SharedString> = FFmpegQSVPreset::ALL
                    .iter()
                    .map(|pr| SharedString::from(qsv_preset_label(*pr)))
                    .collect();
                right_card = right_card
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(field_label(tr(sc::FFmpegOptionsWindow_Preset), p, lh))
                            .child(self.render_combo(
                                OpenCombo::QsvPreset,
                                "ffmpeg-qsv-preset",
                                tr(sc::FFmpegOptionsWindow_Preset),
                                "",
                                presets,
                                self.model.options.qsv_preset.index(),
                                true,
                                p,
                                window,
                                cx,
                                |this, idx, window, cx| {
                                    if let Some(&preset) = FFmpegQSVPreset::ALL.get(idx) {
                                        this.model.options.qsv_preset = preset;
                                        this.sync_command_preview(window, cx);
                                        this.emit_save(cx);
                                    }
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(field_label(tr(sc::FFmpegOptionsWindow_Target_bitrate), p, lh))
                            .child(self.render_numeric(NumericField::QsvBitrate, p, cx)),
                    );
            }
            VideoSettingsPanel::None => {
                right_card = right_card.child(
                    info_card(p, None)
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(icon(i::CIRCLE_CHECK, INFO_ICON, p.accent_start))
                        .child(hint_text(
                            tr(sc::FFmpegOptionsWindow_No_additional_settings),
                            p,
                            lh,
                        )),
                );
            }
        }

        let right_card = section_card(p, 14.0)
            .flex_1()
            .min_w_0()
            .child(section_title(tr(sc::FFmpegOptionsWindow_Encoder_settings), p, lh))
            .child(right_card);

        // `Grid ColumnDefinitions="300,*"`, stretched to the height the scroll viewer gives it: both cards reach the
        // bottom of the window.
        div()
            .flex_1()
            .flex()
            .gap(px(12.0))
            .child(left_card)
            .child(right_card)
            .into_any_element()
    }

    fn render_audio_tab(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let lh = Theme::get(cx).line_height;
        let enabled = self.model.audio_enabled();
        let codec_items: Vec<SharedString> = FFmpegAudioCodec::ALL
            .iter()
            .map(|c| SharedString::from(audio_codec_label(*c)))
            .collect();

        let left_card = section_card(p, 12.0)
            .w(px(300.0))
            .flex_none()
            .child(section_title(tr(sc::FFmpegOptionsWindow_Audio_encoder), p, lh))
            .child(self.render_combo(
                OpenCombo::AudioCodec,
                "ffmpeg-audio-codec",
                tr(sc::FFmpegOptionsWindow_Audio_encoder),
                "",
                codec_items,
                self.model.options.audio_codec.index(),
                enabled,
                p,
                window,
                cx,
                |this, idx, window, cx| {
                    if let Some(&codec) = FFmpegAudioCodec::ALL.get(idx) {
                        this.model.options.audio_codec = codec;
                        this.sync_command_preview(window, cx);
                        this.emit_save(cx);
                    }
                },
            ))
            .when(!enabled, |card| {
                card.child(
                    info_card(p, Some(GOLDENROD))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(icon(i::WARNING, INFO_ICON, GOLDENROD))
                        .child(hint_text(
                            tr(sc::FFmpegOptionsWindow_Animated_formats_no_audio),
                            p,
                            lh,
                        )),
                )
            });

        let mut right_card = section_card(p, 14.0)
            .flex_1()
            .min_w_0()
            .child(section_title(tr(sc::FFmpegOptionsWindow_Encoder_settings), p, lh));

        match self.model.audio_settings_panel() {
            AudioSettingsPanel::Aac => {
                let items: Vec<SharedString> = AAC_BITRATES
                    .iter()
                    .map(|v| SharedString::from(v.to_string()))
                    .collect();
                let selected = AAC_BITRATES
                    .iter()
                    .position(|&v| v == self.model.options.aac_bitrate)
                    .unwrap_or(2);
                right_card = right_card.child(
                    div()
                        .flex()
                        .flex_col()
                        .child(field_label(tr(sc::FFmpegOptionsWindow_Bitrate), p, lh))
                        .child(self.render_combo(
                            OpenCombo::AacBitrate,
                            "ffmpeg-aac-bitrate",
                            tr(sc::FFmpegOptionsWindow_Bitrate),
                            "",
                            items,
                            selected,
                            enabled,
                            p,
                            window,
                            cx,
                            |this, idx, window, cx| {
                                if let Some(&v) = AAC_BITRATES.get(idx) {
                                    this.model.options.aac_bitrate = v;
                                    this.sync_command_preview(window, cx);
                                    this.emit_save(cx);
                                }
                            },
                        )),
                );
            }
            AudioSettingsPanel::Opus => {
                let items: Vec<SharedString> = OPUS_BITRATES
                    .iter()
                    .map(|v| SharedString::from(v.to_string()))
                    .collect();
                let selected = OPUS_BITRATES
                    .iter()
                    .position(|&v| v == self.model.options.opus_bitrate)
                    .unwrap_or(3);
                right_card = right_card.child(
                    div()
                        .flex()
                        .flex_col()
                        .child(field_label(tr(sc::FFmpegOptionsWindow_Bitrate), p, lh))
                        .child(self.render_combo(
                            OpenCombo::OpusBitrate,
                            "ffmpeg-opus-bitrate",
                            tr(sc::FFmpegOptionsWindow_Bitrate),
                            "",
                            items,
                            selected,
                            enabled,
                            p,
                            window,
                            cx,
                            |this, idx, window, cx| {
                                if let Some(&v) = OPUS_BITRATES.get(idx) {
                                    this.model.options.opus_bitrate = v;
                                    this.sync_command_preview(window, cx);
                                    this.emit_save(cx);
                                }
                            },
                        )),
                );
            }
            AudioSettingsPanel::Vorbis => {
                let items: Vec<SharedString> = VORBIS_QUALITIES
                    .iter()
                    .map(|v| SharedString::from(v.to_string()))
                    .collect();
                let selected = VORBIS_QUALITIES
                    .iter()
                    .position(|&v| v == self.model.options.vorbis_qscale)
                    .unwrap_or(3);
                right_card = right_card.child(
                    div()
                        .flex()
                        .flex_col()
                        .child(field_label(tr(sc::FFmpegOptionsWindow_Quality), p, lh))
                        .child(self.render_combo(
                            OpenCombo::VorbisQuality,
                            "ffmpeg-vorbis-quality",
                            tr(sc::FFmpegOptionsWindow_Quality),
                            "",
                            items,
                            selected,
                            enabled,
                            p,
                            window,
                            cx,
                            |this, idx, window, cx| {
                                if let Some(&v) = VORBIS_QUALITIES.get(idx) {
                                    this.model.options.vorbis_qscale = v;
                                    this.sync_command_preview(window, cx);
                                    this.emit_save(cx);
                                }
                            },
                        )),
                );
            }
            AudioSettingsPanel::Mp3 => {
                let items: Vec<SharedString> = MP3_QUALITIES
                    .iter()
                    .map(|v| SharedString::from(v.to_string()))
                    .collect();
                let selected = MP3_QUALITIES
                    .iter()
                    .position(|&v| v == self.model.options.mp3_qscale)
                    .unwrap_or(5);
                right_card = right_card.child(
                    div()
                        .flex()
                        .flex_col()
                        .child(field_label(tr(sc::FFmpegOptionsWindow_Quality), p, lh))
                        .child(self.render_combo(
                            OpenCombo::Mp3Quality,
                            "ffmpeg-mp3-quality",
                            tr(sc::FFmpegOptionsWindow_Quality),
                            "",
                            items,
                            selected,
                            enabled,
                            p,
                            window,
                            cx,
                            |this, idx, window, cx| {
                                if let Some(&v) = MP3_QUALITIES.get(idx) {
                                    this.model.options.mp3_qscale = v;
                                    this.sync_command_preview(window, cx);
                                    this.emit_save(cx);
                                }
                            },
                        ))
                        .child(
                            hint_text(tr(sc::FFmpegOptionsWindow_Lower_values_higher_quality), p, lh).mt(px(6.0)),
                        ),
                );
            }
        }

        // `Grid ColumnDefinitions="300,*"`, stretched to the height the scroll viewer gives it: both cards reach the
        // bottom of the window.
        div()
            .flex_1()
            .flex()
            .gap(px(12.0))
            .child(left_card)
            .child(right_card)
            .into_any_element()
    }

    fn render_advanced_tab(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let lh = Theme::get(cx).line_height;
        let user_args_focus = self.user_args_input.read(cx).focus_handle(cx);
        let use_custom = self.model.options.use_custom_commands;

        let args_card = section_card(p, 10.0)
            .child(section_title(
                tr(sc::FFmpegOptionsWindow_Additional_arguments),
                p,
                lh,
            ))
            .child(
                fields::text_box_for(&user_args_focus, true, p)
                    .w_full()
                    .relative()
                    .child(
                        div().flex_1().min_w_0().child(sharex_ui::text_menu::input(
                            sharex_ui::a11y::text_input(
                                Input::new(&self.user_args_input).appearance(false).px_0(),
                                tr(sc::FFmpegOptionsWindow_Additional_arguments),
                            ),
                            &self.user_args_input,
                        )),
                    )
                    .children(fields::watermark(&self.user_args_input, tr(sc::FFmpegOptionsWindow_Arguments_example), 8.0, cx)),
            );

        let command_card = section_card(p, 10.0)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(section_title(tr(sc::FFmpegOptionsWindow_FFmpeg_command), p, lh))
                    .child(text_block_check(
                        "ffmpeg-use-custom-commands",
                        tr(sc::FFmpegOptionsWindow_Use_custom_commands),
                        use_custom,
                        p,
                        (Theme::get(cx).font_family, lh),
                        fields::by_value(cx, |this: &mut Self, checked: bool, window, cx| {
                            this.model.set_use_custom_commands(checked);
                            this.sync_command_preview(window, cx);
                            this.emit_save(cx);
                        }),
                    )),
            )
            .child(
                info_card(p, None).child(hint_text(
                    tr(sc::FFmpegOptionsWindow_Custom_command_placeholders),
                    p,
                    lh,
                )),
            )
            // `CommandPreviewTextBox`: a ShareX `TextBox` (`Padding="8,6"`) 260 high, Consolas 13, only read-only
            // while custom commands are off, so it keeps the box's own background. The text area's 4 px of editor
            // padding (`Size::XSmall`) is part of the 8.
            .child(
                div()
                    .w_full()
                    .h(px(260.0))
                    .pl(px(8.0) - gpui::component::Size::XSmall.input_px())
                    .pr(px(8.0) - gpui::component::Size::XSmall.input_px())
                    .py(px(6.0))
                    .rounded(px(4.0))
                    .scaled_border(1.0)
                    .border_color(hsla(p.border))
                    .bg(hsla(p.control_background))
                    .text_font("Consolas")
                    .text_size(px(13.0))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(hsla(p.text))
                    .child(sharex_ui::text_area::wrap_room(&self.command_input, sharex_ui::text_menu::textarea(
                        Textarea::new(&self.command_input)
                            .appearance(false)
                            .with_size(gpui::component::Size::XSmall)
                            .text_size(px(13.0))
                            // Consolas's line spacing, 16.4 px at 14 px (the Clipboard viewer's measure): 15.2 at 13.
                            .line_height(px(13.0 * 16.4 / 14.0))
                            .aria_label(tr(sc::FFmpegOptionsWindow_FFmpeg_command))
                            .readonly(!use_custom)
                            .h_full(),
                        &self.command_input,
                    ), cx)),
            );

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(args_card)
            .child(command_card)
            .into_any_element()
    }
}

/// `Border.section-card` round a `StackPanel` whose `Spacing` is `spacing`.
fn section_card(p: &Palette, spacing: f32) -> gpui::Div {
    div()
        .bg(hsla(p.background_panel))
        .scaled_border(1.0)
        .border_color(hsla(p.border))
        .rounded(px(8.0))
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(spacing))
}

fn info_card(p: &Palette, border_override: Option<Rgba8>) -> gpui::Div {
    div()
        .bg(hsla(p.background_toolbar))
        .scaled_border(1.0)
        .border_color(hsla(border_override.unwrap_or(p.border)))
        .rounded(px(6.0))
        .p(px(12.0))
}

/// A `TextBlock` of `size` px whose lines are as high as Avalonia makes them: the font's line spacing (`lh`,
/// `Theme::line_height`) rounded up to whole pixels, so a window of them doesn't come out shorter line by line.
fn text_block(size: f32, lh: f32) -> gpui::Div {
    sharex_ui::size_to_content::text_block(size, lh)
}

/// `TextBlock.section-title`: 16 px SemiBold, one line, at the top of its rounded line as Avalonia draws it (GPUI
/// would centre it in the 22 px and draw it a pixel lower).
fn section_title(text: &'static str, p: &Palette, lh: f32) -> gpui::Div {
    div()
        .min_h(px(sharex_ui::size_to_content::text_block_line(16.0, lh)))
        .text_size(px(16.0))
        .line_height(px(16.0 * lh))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(hsla(p.text))
        .child(text)
}

/// `TextBlock.field-label`: 5 px above its control, in the secondary text colour and the global `TextBlock` style's
/// SemiBold.
fn field_label(text: &'static str, p: &Palette, lh: f32) -> gpui::Div {
    text_block(13.0, lh)
        .mb(px(5.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(hsla(p.text_secondary))
        .child(text)
}

/// A `CheckBox` whose content is `<TextBlock FontWeight="Normal"/>`: the label is a `TextBlock` in the theme's font
/// and the global `TextBlock` style's secondary colour, not the Inter of a check box's string content.
fn text_block_check(
    id: &'static str,
    label: &'static str,
    checked: bool,
    p: &Palette,
    (font, lh): (&'static str, f32),
    on_toggle: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let text = text_block(13.0, lh)
        .text_font(font)
        .font_weight(FontWeight::NORMAL)
        .text_color(hsla(p.text_secondary))
        .child(label);
    // A plain `CheckBox`: 32 high with no margin.
    sharex_ui::a11y::name(form::check_box_with(id, text, checked, true, p, on_toggle), label).my(px(0.0))
}

/// `TextBlock.hint`: 12 px, Normal, wrapping.
fn hint_text(text: impl Into<SharedString>, p: &Palette, lh: f32) -> gpui::Div {
    text_block(12.0, lh)
        .font_weight(FontWeight::NORMAL)
        .text_color(hsla(p.text_secondary))
        .child(sharex_ui::line_text::wrapping(text))
}

impl Render for FfmpegOptionsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sharex_ui::border::set_scale(window);
        let theme = Theme::get(cx).clone();
        let p = theme.palette.clone();

        let body: AnyElement = match self.model.active_tab {
            OptionsTab::Sources => self.render_sources_tab(&p, window, cx),
            OptionsTab::Video => self.render_video_tab(&p, window, cx),
            OptionsTab::Audio => self.render_audio_tab(&p, window, cx),
            OptionsTab::Advanced => self.render_advanced_tab(&p, cx),
        };

        div()
            .id("ffmpeg-options-window")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .map(sharex_ui::focus::tab_navigation)
            .size_full()
            .text_font(theme.font_family)
            .text_size(px(13.0))
            .line_height(gpui::relative(theme.line_height))
            .text_color(hsla(p.text))
            .bg(hsla(p.background_main))
            .flex()
            .flex_col()
            .child(self.render_header(&p, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(self.render_tabs(&p, cx))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(
                                div()
                                    .id("ffmpeg-options-scroll")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.scroll)
                                    .child(div().min_h_full().p(px(2.0)).flex().flex_col().child(body)),
                            )
                            .child(sharex_ui::scroll_bar::vertical(&self.scroll)),
                    ),
            )
            .when(self.open_combo.is_some(), |root| {
                let entity = cx.entity().downgrade();
                root.child(sharex_ui::flyout::dismiss_layer(sharex_ui::dismiss::Kind::Popup, move |_, cx| {
                    let _ = entity.update(cx, |this, cx| {
                        this.open_combo = None;
                        cx.notify();
                    });
                }))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_record::ffmpeg;

    #[test]
    fn video_and_audio_panels_match_selected_codecs() {
        let mut model = FfmpegOptionsModel::new(
            FFmpegOptions::default(),
            30,
            0.0,
            true,
            CapturePlatform::LinuxX11,
        );

        let video_expected = [
            (FFmpegVideoCodec::libx264, VideoSettingsPanel::X264),
            (FFmpegVideoCodec::libx265, VideoSettingsPanel::X264),
            (FFmpegVideoCodec::libvpx, VideoSettingsPanel::Vpx),
            (FFmpegVideoCodec::libvpx_vp9, VideoSettingsPanel::Vpx),
            (FFmpegVideoCodec::libxvid, VideoSettingsPanel::Xvid),
            (FFmpegVideoCodec::h264_nvenc, VideoSettingsPanel::Nvenc),
            (FFmpegVideoCodec::hevc_nvenc, VideoSettingsPanel::Nvenc),
            (FFmpegVideoCodec::h264_amf, VideoSettingsPanel::Amf),
            (FFmpegVideoCodec::hevc_amf, VideoSettingsPanel::Amf),
            (FFmpegVideoCodec::h264_qsv, VideoSettingsPanel::Qsv),
            (FFmpegVideoCodec::hevc_qsv, VideoSettingsPanel::Qsv),
            (FFmpegVideoCodec::gif, VideoSettingsPanel::Gif),
            (FFmpegVideoCodec::libwebp, VideoSettingsPanel::None),
            (FFmpegVideoCodec::apng, VideoSettingsPanel::None),
        ];
        for (codec, panel) in video_expected {
            model.options.video_codec = codec;
            assert_eq!(model.video_settings_panel(), panel, "{codec:?}");
            let (summary, hint) = video_codec_description(codec);
            assert!(!summary.is_empty());
            assert!(!hint.is_empty());
            assert!(!video_codec_label(codec).is_empty());
        }

        let audio_expected = [
            (FFmpegAudioCodec::libvoaacenc, AudioSettingsPanel::Aac),
            (FFmpegAudioCodec::libopus, AudioSettingsPanel::Opus),
            (FFmpegAudioCodec::libvorbis, AudioSettingsPanel::Vorbis),
            (FFmpegAudioCodec::libmp3lame, AudioSettingsPanel::Mp3),
        ];
        for (codec, panel) in audio_expected {
            model.options.audio_codec = codec;
            assert_eq!(model.audio_settings_panel(), panel, "{codec:?}");
            assert!(!audio_codec_label(codec).is_empty());
        }
    }

    #[test]
    fn gating_warnings_and_animated_image_audio_disable() {
        let mut model = FfmpegOptionsModel::new(
            FFmpegOptions::default(),
            30,
            0.0,
            true,
            CapturePlatform::Windows,
        );
        assert!(!model.show_slow_preset_warning());
        model.options.x264_preset = FFmpegPreset::fast;
        assert!(!model.show_slow_preset_warning());
        model.options.x264_preset = FFmpegPreset::medium;
        assert!(model.show_slow_preset_warning());

        assert!(!model.show_gif_bayer_scale());
        model.options.gif_dither = FFmpegPaletteUseDither::bayer;
        assert!(model.show_gif_bayer_scale());

        assert!(model.audio_enabled());
        model.options.video_codec = FFmpegVideoCodec::gif;
        assert!(!model.audio_enabled());
        model.options.video_codec = FFmpegVideoCodec::libwebp;
        assert!(!model.audio_enabled());
        model.options.video_codec = FFmpegVideoCodec::apng;
        assert!(!model.audio_enabled());
    }

    #[test]
    fn numeric_fields_parse_clamp_and_round_trip() {
        let mut opts = FFmpegOptions::default();
        assert_eq!(NumericField::X264Crf.parse("23"), Some(23));
        assert_eq!(NumericField::X264Crf.parse("-5"), Some(0));
        assert_eq!(NumericField::X264Crf.parse("99"), Some(51));
        assert_eq!(NumericField::X264Bitrate.parse("50"), Some(100));
        assert_eq!(NumericField::X264Bitrate.parse("250000"), Some(100_000));
        assert_eq!(NumericField::GifBayerScale.parse("9"), Some(5));
        assert_eq!(NumericField::XvidQScale.parse("0"), Some(1));
        assert_eq!(NumericField::X264Crf.parse("not-a-number"), None);

        for field in NumericField::ALL {
            let (min, max) = field.range();
            let mid = (min + max) / 2;
            field.set(&mut opts, mid);
            assert_eq!(field.get(&opts), mid);
            assert!(!field.label().is_empty());
        }
    }

    #[test]
    fn custom_commands_auto_populate_and_reset_preserves_cli_path() {
        let mut opts = FFmpegOptions {
            override_cli_path: true,
            cli_path: "/opt/ffmpeg/bin/ffmpeg".into(),
            video_codec: FFmpegVideoCodec::libvpx_vp9,
            x264_crf: 18,
            ..FFmpegOptions::default()
        };
        opts.video_source = ffmpeg::DEVICE_X11_GRAB.into();

        let mut model =
            FfmpegOptionsModel::new(opts, 60, 10.0, true, CapturePlatform::LinuxX11);
        let live = model.command_preview();
        assert!(live.contains("-c:v libvpx-vp9"));
        assert!(live.contains("-framerate 60"));

        model.set_use_custom_commands(true);
        assert!(model.options.custom_commands.contains("$fps$"));
        assert!(model.options.custom_commands.contains("$output$"));
        assert_eq!(model.command_preview(), model.options.custom_commands);

        model.reset_encoding_options();
        assert!(model.options.override_cli_path);
        assert_eq!(model.options.cli_path, "/opt/ffmpeg/bin/ffmpeg");
        assert_eq!(model.options.video_codec, FFmpegVideoCodec::libx264);
        assert_eq!(model.options.x264_crf, 28);
        assert!(!model.options.use_custom_commands);
        // Back to the default gdigrab, as in C#, shown as this session's x11grab.
        assert_eq!(model.options.video_source, FFmpegOptions::DEVICE_GDI_GRAB);
        assert_eq!(model.video_sources[model.selected_video_source_index()].value, ffmpeg::DEVICE_X11_GRAB);
    }

    /// The value and the title of the video source the window shows as selected.
    fn shown_source(model: &FfmpegOptionsModel) -> (&str, &str) {
        let dev = &model.video_sources[model.selected_video_source_index()];
        (&dev.value, &dev.title)
    }

    #[test]
    fn the_default_video_source_is_shown_as_the_platforms_own() {
        let cases = [
            (CapturePlatform::Windows, FFmpegOptions::DEVICE_GDI_GRAB),
            (CapturePlatform::MacOs, ffmpeg::DEVICE_AVFOUNDATION),
            (CapturePlatform::LinuxX11, ffmpeg::DEVICE_X11_GRAB),
            (CapturePlatform::LinuxWayland, ffmpeg::DEVICE_RAWVIDEO_PIPE),
        ];
        for (platform, shown) in cases {
            let mut model = FfmpegOptionsModel::new(FFmpegOptions::default(), 30, 0.0, true, platform);
            for _ in 0..2 {
                assert_eq!(shown_source(&model).0, shown, "{platform:?}");
                // No "gdigrab (saved)" entry off Windows, and the config keeps its value until a source is picked.
                assert!(!model.video_sources.iter().any(|d| d.title.ends_with("(saved)")), "{platform:?}");
                assert_eq!(model.options.video_source, FFmpegOptions::DEVICE_GDI_GRAB);
                // The same after FFmpeg listed the devices.
                model.apply_discovered_devices(std::path::Path::new("/nonexistent/ffmpeg"), Ok(FfmpegDevices::default()));
            }
            assert_eq!(model.command_preview().contains("-f gdigrab"), platform == CapturePlatform::Windows, "{platform:?}");
        }
    }

    #[test]
    fn only_windows_offers_the_recorder_devices() {
        assert!(offers_recorder_devices(CapturePlatform::Windows));
        for platform in [CapturePlatform::MacOs, CapturePlatform::LinuxX11, CapturePlatform::LinuxWayland] {
            assert!(!offers_recorder_devices(platform), "{platform:?}");
        }
    }

    #[test]
    fn another_platforms_saved_source_is_shown_as_this_platforms_default() {
        let saved = |source: &str| FFmpegOptions { video_source: source.into(), ..FFmpegOptions::default() };
        // A Windows config's DDA grab on X11, a Linux config's x11grab on Windows.
        let model = FfmpegOptionsModel::new(saved("ddagrab"), 30, 0.0, true, CapturePlatform::LinuxX11);
        assert_eq!(shown_source(&model).0, ffmpeg::DEVICE_X11_GRAB);
        assert_eq!(model.options.video_source, "ddagrab");
        let model = FfmpegOptionsModel::new(saved("x11grab"), 30, 0.0, true, CapturePlatform::Windows);
        assert_eq!(shown_source(&model).0, FFmpegOptions::DEVICE_GDI_GRAB);
        // A source this platform offers, and None, are shown as saved.
        let model = FfmpegOptionsModel::new(saved("x11grab"), 30, 0.0, true, CapturePlatform::LinuxWayland);
        assert_eq!(shown_source(&model).0, ffmpeg::DEVICE_X11_GRAB);
        let model = FfmpegOptionsModel::new(saved(FFmpegOptions::DEVICE_NONE), 30, 0.0, true, CapturePlatform::LinuxX11);
        assert_eq!(model.selected_video_source_index(), 0);
        // A device that is not connected keeps its "(saved)" entry on every platform.
        let model = FfmpegOptionsModel::new(saved("USB Camera"), 30, 0.0, true, CapturePlatform::LinuxX11);
        assert_eq!(shown_source(&model), ("USB Camera", "USB Camera (saved)"));
    }

    #[test]
    fn device_refresh_preserves_disconnected_saved_sources() {
        let opts = FFmpegOptions {
            video_source: "Custom Camera".into(),
            audio_source: "USB Mic".into(),
            ..FFmpegOptions::default()
        };
        let mut model =
            FfmpegOptionsModel::new(opts, 30, 0.0, true, CapturePlatform::Windows);
        model.apply_discovered_devices(
            std::path::Path::new("/nonexistent/ffmpeg"),
            Ok(FfmpegDevices {
                video_devices: vec![FfmpegCaptureDevice::new("Cam A", "dshow (Cam A)")],
                audio_devices: vec![FfmpegCaptureDevice::new("Mic B", "dshow (Mic B)")],
            }),
        );
        assert!(model
            .video_sources
            .iter()
            .any(|d| d.value == "Custom Camera"));
        assert!(model.audio_sources.iter().any(|d| d.value == "USB Mic"));
        assert!(model.device_status.contains('2'));
    }

    /// The status line of the device list for `platform`, after FFmpeg found `video` and `audio` devices.
    fn device_status_on(platform: CapturePlatform, video: &[&str], audio: &[&str]) -> String {
        let device = |name: &&str| FfmpegCaptureDevice::new(*name, format!("dev ({name})"));
        let mut model = FfmpegOptionsModel::new(FFmpegOptions::default(), 30, 0.0, true, platform);
        model.apply_discovered_devices(
            std::path::Path::new("/nonexistent/ffmpeg"),
            Ok(FfmpegDevices { video_devices: video.iter().map(device).collect(), audio_devices: audio.iter().map(device).collect() }),
        );
        model.device_status
    }

    #[test]
    fn only_windows_uses_the_directshow_wording() {
        assert!(windows_wording(CapturePlatform::Windows));
        for platform in [CapturePlatform::MacOs, CapturePlatform::LinuxX11, CapturePlatform::LinuxWayland] {
            assert!(!windows_wording(platform));
        }
        // Windows keeps the catalog's strings; elsewhere the plain ones, which name neither `ffmpeg.exe` nor DirectShow.
        assert_eq!(device_status_on(CapturePlatform::Windows, &[], &[]), tr(sc::FFmpegOptionsWindow_No_devices_found));
        assert_eq!(device_status_on(CapturePlatform::LinuxX11, &[], &[]), tr(sc::FFmpegOptionsWindow_No_devices_found_Unix));
        assert_eq!(
            device_status_on(CapturePlatform::LinuxWayland, &["Cam A"], &["Mic B"]),
            tr(sc::FFmpegOptionsWindow_Multiple_devices_found_Unix).replace("{0}", "2")
        );
        for key in [
            sc::FFmpegOptionsWindow_Browse_for_ffmpeg_Unix,
            sc::FFmpegOptionsWindow_Path_to_ffmpeg_Unix,
            sc::FFmpegOptionsWindow_Device_enumeration_failed_Unix,
            sc::FFmpegOptionsWindow_No_devices_found_Unix,
            sc::FFmpegOptionsWindow_One_device_found_Unix,
            sc::FFmpegOptionsWindow_Multiple_devices_found_Unix,
        ] {
            let text = tr(key);
            assert!(!text.contains(".exe") && !text.contains("DirectShow"), "{text}");
        }
    }
}
