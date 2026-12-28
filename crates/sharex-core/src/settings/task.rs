//! `TaskSettings`: what a capture or upload job does. The default task settings live in the application
//! settings; each hotkey has its own, falling back to the defaults section by section (`UseDefault*`).

use crate::drawing::{DColor, DPoint, DRect, DSize};
use crate::enums::*;
use crate::name_parser::TimeZone;
use crate::named_enum;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

type Other = Map<String, Value>;

/// `WatchFolderList`: the folders, null or anything else read as none.
fn lenient_watch_folders<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<crate::watch_folder::WatchFolderSettings>, D::Error> {
    Ok(Option::<Value>::deserialize(d)?.map(|v| crate::watch_folder::from_json(&v)).unwrap_or_default())
}

/// `ExternalPrograms`: null is none, and an item that isn't an action is left out rather than failing the file.
fn lenient_programs<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Vec<crate::external_program::ExternalProgram>>, D::Error> {
    let value = Option::<Value>::deserialize(d)?;
    Ok(value.filter(|v| v.is_array()).map(|v| crate::external_program::from_json(&v)))
}

named_enum! {
    pub enum RegionCaptureAction { None, CancelCapture, RemoveShapeCancelCapture, RemoveShape, SwapToolType, CaptureFullscreen, CaptureActiveMonitor, CaptureLastRegion, CaptureSelection }
}

named_enum! {
    pub enum RegionCaptureMagnifierScrollAction { Resize, Zoom }
}

named_enum! {
    /// How Scrolling capture scrolls the window (`ScrollMethod`).
    pub enum ScrollMethod { MouseWheel, DownArrow, PageDown, ScrollMessage }
}

/// Scrolling capture's options (`ScrollingCaptureOptions`), in the capture settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ScrollingCaptureOptions {
    /// Milliseconds between activating the window and the first capture.
    pub start_delay: i32,
    pub auto_scroll_top: bool,
    /// Milliseconds between scrolling and the next capture.
    pub scroll_delay: i32,
    pub scroll_method: ScrollMethod,
    pub scroll_amount: i32,
    pub auto_ignore_bottom_edge: bool,
    pub auto_upload: bool,
    pub show_region: bool,
    #[serde(flatten)]
    pub other: Other,
}

impl Default for ScrollingCaptureOptions {
    fn default() -> Self {
        Self {
            start_delay: 300,
            auto_scroll_top: false,
            scroll_delay: 300,
            scroll_method: ScrollMethod::MouseWheel,
            scroll_amount: 2,
            auto_ignore_bottom_edge: true,
            auto_upload: false,
            show_region: true,
            other: Other::new(),
        }
    }
}

/// A per-task or per-hotkey destination route override (ShareX#8868, R008 §3.4).
/// `instance_id: None` inherits the default route for `file_type` ("Use default").
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct TaskRouteOverride {
    /// Stable file type key (`"Premade:Videos"`, `"Custom:<id>"`, or `"Ext:<ext>"`).
    pub file_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
}

/// A monitor chosen for a hotkey (`TaskSettings::capture_monitor`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct CaptureMonitor {
    #[serde(deserialize_with = "null_as_default")]
    pub device_name: String,
    /// Where the monitor was when it was chosen: tells apart monitors with the same name (macOS names them by model).
    pub bounds: DRect,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct TaskSettings {
    pub description: String,
    pub job: HotkeyType,
    /// The monitor `HotkeyType::SpecificMonitor` captures; `None` is the primary one. Part of the choice of the job, not
    /// of the capture settings. Only in the Rust app: omitted when none is chosen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capture_monitor: Option<CaptureMonitor>,
    pub use_default_after_capture_job: bool,
    pub after_capture_job: AfterCaptureTasks,
    pub use_default_after_upload_job: bool,
    pub after_upload_job: AfterUploadTasks,
    pub use_default_destinations: bool,
    pub image_destination: String,
    pub image_file_destination: String,
    pub text_destination: String,
    pub text_file_destination: String,
    pub file_destination: String,
    #[serde(rename = "URLShortenerDestination")]
    pub url_shortener_destination: String,
    #[serde(rename = "URLSharingServiceDestination")]
    pub url_sharing_service_destination: String,
    #[serde(rename = "OverrideFTP")]
    pub override_ftp: bool,
    #[serde(rename = "FTPIndex")]
    pub ftp_index: i32,
    pub override_custom_uploader: bool,
    pub custom_uploader_index: i32,
    pub override_screenshots_folder: bool,
    pub screenshots_folder: String,
    pub use_default_general_settings: bool,
    pub general_settings: Option<TaskSettingsGeneral>,
    pub use_default_image_settings: bool,
    pub image_settings: Option<TaskSettingsImage>,
    pub use_default_capture_settings: bool,
    pub capture_settings: Option<TaskSettingsCapture>,
    pub use_default_upload_settings: bool,
    pub upload_settings: Option<TaskSettingsUpload>,
    pub use_default_actions: bool,
    #[serde(deserialize_with = "lenient_programs")]
    pub external_programs: Option<Vec<crate::external_program::ExternalProgram>>,
    pub use_default_tools_settings: bool,
    pub tools_settings: Option<TaskSettingsTools>,
    pub use_default_advanced_settings: bool,
    pub advanced_settings: Option<TaskSettingsAdvanced>,
    pub watch_folder_enabled: bool,
    #[serde(deserialize_with = "lenient_watch_folders")]
    pub watch_folder_list: Vec<crate::watch_folder::WatchFolderSettings>,
    /// Per-task/hotkey route overrides (ShareX#8868, R008 §3.4). Omitted when empty so legacy JSON stays unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub route_overrides: Vec<TaskRouteOverride>,
    /// The hotkey these are the settings of, also in a copy a task or a window works with.
    #[serde(skip)]
    pub origin: super::HotkeyOrigin,
    #[serde(flatten)]
    pub other: Other,
}

impl Default for TaskSettings {
    fn default() -> Self {
        Self {
            description: String::new(),
            job: HotkeyType::None,
            capture_monitor: None,
            use_default_after_capture_job: true,
            after_capture_job: AfterCaptureTasks::CopyImageToClipboard
                | AfterCaptureTasks::SaveImageToFile,
            use_default_after_upload_job: true,
            after_upload_job: AfterUploadTasks::CopyURLToClipboard,
            use_default_destinations: true,
            image_destination: "Imgur".into(),
            image_file_destination: "Dropbox".into(),
            text_destination: "Pastebin".into(),
            text_file_destination: "Dropbox".into(),
            file_destination: "Dropbox".into(),
            url_shortener_destination: "BITLY".into(),
            url_sharing_service_destination: "Email".into(),
            override_ftp: false,
            ftp_index: 0,
            override_custom_uploader: false,
            custom_uploader_index: 0,
            override_screenshots_folder: false,
            screenshots_folder: String::new(),
            use_default_general_settings: true,
            general_settings: Some(TaskSettingsGeneral::default()),
            use_default_image_settings: true,
            image_settings: Some(TaskSettingsImage::default()),
            use_default_capture_settings: true,
            capture_settings: Some(TaskSettingsCapture::default()),
            use_default_upload_settings: true,
            upload_settings: Some(TaskSettingsUpload::default()),
            use_default_actions: true,
            external_programs: Some(Vec::new()),
            use_default_tools_settings: true,
            tools_settings: Some(TaskSettingsTools::default()),
            use_default_advanced_settings: true,
            advanced_settings: Some(TaskSettingsAdvanced::default()),
            watch_folder_enabled: false,
            watch_folder_list: Vec::new(),
            route_overrides: Vec::new(),
            origin: Default::default(),
            other: Other::new(),
        }
    }
}

impl TaskSettings {
    /// A hotkey's task settings for `job`, using the defaults for everything.
    pub fn for_job(job: HotkeyType) -> Self {
        let mut t = Self {
            job,
            ..Self::default()
        };
        t.cleanup();
        t
    }

    /// `TaskSettings.IsUsingDefaultSettings`.
    pub fn is_using_default_settings(&self) -> bool {
        self.use_default_after_capture_job
            && self.use_default_after_upload_job
            && self.use_default_destinations
            && !self.override_ftp
            && !self.override_custom_uploader
            && !self.override_screenshots_folder
            && self.use_default_general_settings
            && self.use_default_image_settings
            && self.use_default_capture_settings
            && self.use_default_upload_settings
            && self.use_default_actions
            && self.use_default_tools_settings
            && self.use_default_advanced_settings
            && !self.watch_folder_enabled
            && self.route_overrides.is_empty()
    }

    /// Takes the seven destinations of `from`.
    pub fn copy_destinations(&mut self, from: &TaskSettings) {
        self.image_destination.clone_from(&from.image_destination);
        self.image_file_destination.clone_from(&from.image_file_destination);
        self.text_destination.clone_from(&from.text_destination);
        self.text_file_destination.clone_from(&from.text_file_destination);
        self.file_destination.clone_from(&from.file_destination);
        self.url_shortener_destination.clone_from(&from.url_shortener_destination);
        self.url_sharing_service_destination.clone_from(&from.url_sharing_service_destination);
    }

    /// The settings a job runs with: each section this task uses the defaults for comes from `defaults`
    /// (`TaskSettings.GetSafeTaskSettings`).
    pub fn resolved(&self, defaults: &TaskSettings) -> TaskSettings {
        let mut t = if self.is_using_default_settings() {
            let mut t = defaults.clone();
            t.description = self.description.clone();
            t.job = self.job;
            t.capture_monitor = self.capture_monitor.clone();
            t
        } else {
            self.clone()
        };
        if t.use_default_after_capture_job {
            t.after_capture_job = defaults.after_capture_job;
        }
        if t.use_default_after_upload_job {
            t.after_upload_job = defaults.after_upload_job;
        }
        if t.use_default_destinations {
            t.copy_destinations(defaults);
        }
        if t.route_overrides.is_empty() {
            t.route_overrides = defaults.route_overrides.clone();
        }
        if t.use_default_general_settings || t.general_settings.is_none() {
            t.general_settings = defaults.general_settings.clone();
        }
        if t.use_default_image_settings || t.image_settings.is_none() {
            t.image_settings = defaults.image_settings.clone();
        }
        if t.use_default_capture_settings || t.capture_settings.is_none() {
            t.capture_settings = defaults.capture_settings.clone();
        }
        if t.use_default_upload_settings || t.upload_settings.is_none() {
            t.upload_settings = defaults.upload_settings.clone();
        }
        if t.use_default_actions || t.external_programs.is_none() {
            t.external_programs = defaults.external_programs.clone();
        }
        if t.use_default_tools_settings || t.tools_settings.is_none() {
            t.tools_settings = defaults.tools_settings.clone();
        }
        if t.use_default_advanced_settings || t.advanced_settings.is_none() {
            t.advanced_settings = defaults.advanced_settings.clone();
        }
        t
    }

    /// Drops the sections that come from the defaults, as ShareX does before saving hotkeys (`Cleanup`).
    pub fn cleanup(&mut self) {
        if self.use_default_general_settings {
            self.general_settings = None;
        }
        if self.use_default_image_settings {
            self.image_settings = None;
        }
        if self.use_default_capture_settings {
            self.capture_settings = None;
        }
        if self.use_default_upload_settings {
            self.upload_settings = None;
        }
        if self.use_default_actions {
            self.external_programs = None;
        }
        if self.use_default_tools_settings {
            self.tools_settings = None;
        }
        if self.use_default_advanced_settings {
            self.advanced_settings = None;
        }
    }

    pub fn general(&self) -> TaskSettingsGeneral {
        self.general_settings.clone().unwrap_or_default()
    }

    pub fn image(&self) -> TaskSettingsImage {
        self.image_settings.clone().unwrap_or_default()
    }

    pub fn capture(&self) -> TaskSettingsCapture {
        self.capture_settings.clone().unwrap_or_default()
    }

    pub fn upload(&self) -> TaskSettingsUpload {
        self.upload_settings.clone().unwrap_or_default()
    }

    pub fn tools(&self) -> TaskSettingsTools {
        self.tools_settings.clone().unwrap_or_default()
    }

    pub fn advanced(&self) -> TaskSettingsAdvanced {
        self.advanced_settings.clone().unwrap_or_default()
    }

    fn tools_mut(&mut self) -> &mut TaskSettingsTools {
        self.tools_settings.get_or_insert_with(TaskSettingsTools::default)
    }

    /// The Image Editor options stored in the tools settings (`ToolsSettings.ImageEditorOptions`).
    pub fn image_editor_options(&self) -> sharex_annotate::EditorOptions {
        self.tools_settings
            .as_ref()
            .map(|t| t.image_editor_options.clone())
            .unwrap_or_default()
    }

    pub fn set_image_editor_options(&mut self, options: &sharex_annotate::EditorOptions) {
        self.tools_mut().image_editor_options = options.clone();
    }

    /// The Photo editor settings stored in the tools settings (`ToolsSettings.PhotoEditorOptions`), `None` when the
    /// editor hasn't saved any yet.
    pub fn photo_editor_options(&self) -> Option<super::photo_editor::EditorSettings> {
        self.tools_settings.as_ref().and_then(|t| t.photo_editor_options.clone())
    }

    pub fn set_photo_editor_options(&mut self, options: &super::photo_editor::EditorSettings) {
        self.tools_mut().photo_editor_options = Some(options.clone());
    }

    pub fn set_pin_to_screen_options(&mut self, options: &PinToScreenOptions) {
        self.tools_mut().pin_to_screen_options = options.clone();
    }

    pub fn set_image_combiner_options(&mut self, options: &ImageCombinerOptions) {
        self.tools_mut().image_combiner_options = options.clone();
    }

    /// The text shown for a workflow (`TaskSettings.ToString`): the description or the job's name.
    pub fn display_name(&self) -> String {
        if !self.description.is_empty() {
            self.description.clone()
        } else {
            crate::text::hotkey_type_description(self.job).to_string()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct TaskSettingsGeneral {
    pub play_sound_after_capture: bool,
    pub play_sound_after_upload: bool,
    pub play_sound_after_action: bool,
    pub show_toast_notification_after_task_completed: bool,
    pub toast_window_duration: f32,
    pub toast_window_fade_duration: f32,
    pub toast_window_placement: ContentAlignment,
    pub toast_window_monitor: ToastWindowMonitor,
    pub toast_window_monitor_device_name: String,
    pub toast_window_size: DSize,
    pub toast_window_left_click_action: ToastClickAction,
    pub toast_window_right_click_action: ToastClickAction,
    pub toast_window_middle_click_action: ToastClickAction,
    pub toast_window_button_size: i32,
    pub toast_window_buttons: Vec<NotificationActionButton>,
    pub toast_window_auto_hide: bool,
    pub disable_notifications_on_fullscreen: bool,
    pub use_custom_capture_sound: bool,
    pub custom_capture_sound_path: String,
    pub use_custom_task_completed_sound: bool,
    pub custom_task_completed_sound_path: String,
    pub use_custom_action_completed_sound: bool,
    pub custom_action_completed_sound_path: String,
    pub use_custom_error_sound: bool,
    pub custom_error_sound_path: String,
    #[serde(flatten)]
    pub other: Other,
}

impl Default for TaskSettingsGeneral {
    fn default() -> Self {
        Self {
            play_sound_after_capture: true,
            play_sound_after_upload: true,
            play_sound_after_action: true,
            show_toast_notification_after_task_completed: true,
            toast_window_duration: 3.0,
            toast_window_fade_duration: 1.0,
            toast_window_placement: ContentAlignment::BottomRight,
            toast_window_monitor: ToastWindowMonitor::ActiveMonitor,
            toast_window_monitor_device_name: String::new(),
            toast_window_size: DSize {
                width: 400,
                height: 300,
            },
            toast_window_left_click_action: ToastClickAction::OpenUrl,
            toast_window_right_click_action: ToastClickAction::CloseNotification,
            toast_window_middle_click_action: ToastClickAction::AnnotateImage,
            toast_window_button_size: 40,
            toast_window_buttons: NotificationActionButton::defaults(),
            toast_window_auto_hide: true,
            disable_notifications_on_fullscreen: false,
            use_custom_capture_sound: false,
            custom_capture_sound_path: String::new(),
            use_custom_task_completed_sound: false,
            custom_task_completed_sound_path: String::new(),
            use_custom_action_completed_sound: false,
            custom_action_completed_sound_path: String::new(),
            use_custom_error_sound: false,
            custom_error_sound_path: String::new(),
            other: Other::new(),
        }
    }
}

/// A button on the toast notification (`NotificationActionButton`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct NotificationActionButton {
    pub action: ToastClickAction,
    pub label: Option<String>,
    pub icon: Option<String>,
    pub dismiss_notification: bool,
}

impl Default for NotificationActionButton {
    fn default() -> Self {
        Self {
            action: ToastClickAction::CloseNotification,
            label: None,
            icon: None,
            dismiss_notification: true,
        }
    }
}

impl NotificationActionButton {
    pub fn defaults() -> Vec<Self> {
        [
            ToastClickAction::CopyImageToClipboard,
            ToastClickAction::AnnotateImage,
            ToastClickAction::PinToScreen,
            ToastClickAction::Upload,
        ]
        .into_iter()
        .map(|action| Self {
            action,
            ..Self::default()
        })
        .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct TaskSettingsImage {
    pub image_format: ImageFormat,
    #[serde(rename = "ImagePNGBitDepth")]
    pub image_png_bit_depth: PNGBitDepth,
    #[serde(rename = "ImageBMPBitDepth")]
    pub image_bmp_bit_depth: BMPBitDepth,
    #[serde(rename = "ImagePNGCompressionLevel")]
    pub image_png_compression_level: i32,
    #[serde(rename = "ImagePNGFilter")]
    pub image_png_filter: SKPngEncoderFilterFlags,
    #[serde(rename = "ImageJPEGQuality")]
    pub image_jpeg_quality: i32,
    #[serde(rename = "ImageJPEGSubsampling")]
    pub image_jpeg_subsampling: SKJpegEncoderDownsample,
    #[serde(rename = "ImageGIFQuality")]
    pub image_gif_quality: GIFQuality,
    pub image_web_p_quality: i32,
    pub image_web_p_lossless: bool,
    #[serde(rename = "ImageWebPCompressionEffort")]
    pub image_web_p_compression_effort: i32,
    #[serde(rename = "ImageAutoUseJPEG")]
    pub image_auto_use_jpeg: bool,
    #[serde(rename = "ImageAutoUseJPEGSize")]
    pub image_auto_use_jpeg_size: i32,
    #[serde(rename = "ImageAutoJPEGQuality")]
    pub image_auto_jpeg_quality: bool,
    pub file_exist_action: FileExistAction,
    /// Read whole, replacing the default list (`ObjectCreationHandling.Replace`); missing, it is the default preset.
    #[serde(deserialize_with = "crate::image_effects::deserialize_presets")]
    pub image_effect_presets: Vec<crate::image_effects::ImageEffectPreset>,
    pub selected_image_effect_preset: i32,
    pub show_image_effects_window_after_capture: bool,
    pub image_effect_only_region_capture: bool,
    pub use_random_image_effect: bool,
    pub thumbnail_width: i32,
    pub thumbnail_height: i32,
    pub thumbnail_name: String,
    pub thumbnail_check_size: bool,
    #[serde(flatten)]
    pub other: Other,
}

impl Default for TaskSettingsImage {
    fn default() -> Self {
        Self {
            image_format: ImageFormat::PNG,
            image_png_bit_depth: PNGBitDepth::Default,
            image_bmp_bit_depth: BMPBitDepth::Bit24,
            image_png_compression_level: 1,
            image_png_filter: SKPngEncoderFilterFlags::AllFilters,
            image_jpeg_quality: 90,
            image_jpeg_subsampling: SKJpegEncoderDownsample::Downsample420,
            image_gif_quality: GIFQuality::Adaptive,
            image_web_p_quality: 90,
            image_web_p_lossless: true,
            image_web_p_compression_effort: 100,
            image_auto_use_jpeg: true,
            image_auto_use_jpeg_size: 2048,
            image_auto_jpeg_quality: false,
            file_exist_action: FileExistAction::Ask,
            image_effect_presets: crate::image_effects::default_presets(),
            selected_image_effect_preset: 0,
            show_image_effects_window_after_capture: false,
            image_effect_only_region_capture: false,
            use_random_image_effect: false,
            thumbnail_width: 200,
            thumbnail_height: 0,
            thumbnail_name: "-thumbnail".into(),
            thumbnail_check_size: false,
            other: Other::new(),
        }
    }
}

/// `FFmpegOptions` (`ShareX.ScreenCaptureLib/ScreenRecording/FFmpegOptions.cs`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct FFmpegOptions {
    // General
    #[serde(rename = "OverrideCLIPath")]
    pub override_cli_path: bool,
    #[serde(rename = "CLIPath", deserialize_with = "null_as_default")]
    pub cli_path: String,
    #[serde(deserialize_with = "null_as_default")]
    pub video_source: String,
    #[serde(deserialize_with = "null_as_default")]
    pub audio_source: String,
    pub video_codec: FFmpegVideoCodec,
    pub audio_codec: FFmpegAudioCodec,
    #[serde(deserialize_with = "null_as_default")]
    pub user_args: String,
    pub use_custom_commands: bool,
    #[serde(deserialize_with = "null_as_default")]
    pub custom_commands: String,

    // Video
    #[serde(rename = "x264_Preset")]
    pub x264_preset: FFmpegPreset,
    #[serde(rename = "x264_CRF")]
    pub x264_crf: i32,
    #[serde(rename = "x264_Use_Bitrate")]
    pub x264_use_bitrate: bool,
    #[serde(rename = "x264_Bitrate")]
    pub x264_bitrate: i32,
    #[serde(rename = "VPx_Bitrate")]
    pub vpx_bitrate: i32,
    #[serde(rename = "XviD_QScale")]
    pub xvid_qscale: i32,
    #[serde(rename = "NVENC_Preset")]
    pub nvenc_preset: FFmpegNVENCPreset,
    #[serde(rename = "NVENC_Tune")]
    pub nvenc_tune: FFmpegNVENCTune,
    #[serde(rename = "NVENC_Bitrate")]
    pub nvenc_bitrate: i32,
    #[serde(rename = "GIFStatsMode")]
    pub gif_stats_mode: FFmpegPaletteGenStatsMode,
    #[serde(rename = "GIFDither")]
    pub gif_dither: FFmpegPaletteUseDither,
    #[serde(rename = "GIFBayerScale")]
    pub gif_bayer_scale: i32,
    #[serde(rename = "AMF_Usage")]
    pub amf_usage: FFmpegAMFUsage,
    #[serde(rename = "AMF_Quality")]
    pub amf_quality: FFmpegAMFQuality,
    #[serde(rename = "AMF_Bitrate")]
    pub amf_bitrate: i32,
    #[serde(rename = "QSV_Preset")]
    pub qsv_preset: FFmpegQSVPreset,
    #[serde(rename = "QSV_Bitrate")]
    pub qsv_bitrate: i32,

    // Audio
    #[serde(rename = "AAC_Bitrate")]
    pub aac_bitrate: i32,
    #[serde(rename = "Opus_Bitrate")]
    pub opus_bitrate: i32,
    #[serde(rename = "Vorbis_QScale")]
    pub vorbis_qscale: i32,
    #[serde(rename = "MP3_QScale")]
    pub mp3_qscale: i32,

    #[serde(flatten)]
    pub other: Other,
}

impl Default for FFmpegOptions {
    fn default() -> Self {
        Self {
            override_cli_path: false,
            cli_path: String::new(),
            video_source: Self::DEVICE_GDI_GRAB.into(),
            audio_source: Self::DEVICE_NONE.into(),
            video_codec: FFmpegVideoCodec::libx264,
            audio_codec: FFmpegAudioCodec::libvoaacenc,
            user_args: String::new(),
            use_custom_commands: false,
            custom_commands: String::new(),
            x264_preset: FFmpegPreset::ultrafast,
            x264_crf: 28,
            x264_use_bitrate: false,
            x264_bitrate: 3000,
            vpx_bitrate: 3000,
            xvid_qscale: 10,
            nvenc_preset: FFmpegNVENCPreset::p4,
            nvenc_tune: FFmpegNVENCTune::ll,
            nvenc_bitrate: 3000,
            gif_stats_mode: FFmpegPaletteGenStatsMode::full,
            gif_dither: FFmpegPaletteUseDither::sierra2_4a,
            gif_bayer_scale: 2,
            amf_usage: FFmpegAMFUsage::lowlatency,
            amf_quality: FFmpegAMFQuality::speed,
            amf_bitrate: 3000,
            qsv_preset: FFmpegQSVPreset::fast,
            qsv_bitrate: 3000,
            aac_bitrate: 128,
            opus_bitrate: 128,
            vorbis_qscale: 3,
            mp3_qscale: 4,
            other: Other::new(),
        }
    }
}

impl FFmpegOptions {
    pub const DEVICE_NONE: &'static str = "";
    pub const DEVICE_GDI_GRAB: &'static str = "gdigrab";
    pub const DEVICE_DDA_GRAB: &'static str = "ddagrab";
    pub const DEVICE_SCREEN_CAPTURE_RECORDER: &'static str = "screen-capture-recorder";

    /// `FFmpegOptions.Extension`.
    pub fn extension(&self) -> &'static str {
        if !self.video_source.is_empty() {
            match self.video_codec {
                FFmpegVideoCodec::libx264
                | FFmpegVideoCodec::libx265
                | FFmpegVideoCodec::h264_nvenc
                | FFmpegVideoCodec::hevc_nvenc
                | FFmpegVideoCodec::h264_amf
                | FFmpegVideoCodec::hevc_amf
                | FFmpegVideoCodec::h264_qsv
                | FFmpegVideoCodec::hevc_qsv => "mp4",
                FFmpegVideoCodec::libvpx | FFmpegVideoCodec::libvpx_vp9 => "webm",
                FFmpegVideoCodec::libxvid => "avi",
                FFmpegVideoCodec::gif => "gif",
                FFmpegVideoCodec::libwebp => "webp",
                FFmpegVideoCodec::apng => "apng",
            }
        } else if !self.audio_source.is_empty() {
            match self.audio_codec {
                FFmpegAudioCodec::libvoaacenc => "m4a",
                FFmpegAudioCodec::libopus => "opus",
                FFmpegAudioCodec::libvorbis => "ogg",
                FFmpegAudioCodec::libmp3lame => "mp3",
            }
        } else {
            "mp4"
        }
    }

    /// `FFmpegOptions.IsSourceSelected`.
    pub fn is_source_selected(&self) -> bool {
        self.is_video_source_selected() || self.is_audio_source_selected()
    }

    /// `FFmpegOptions.IsVideoSourceSelected`.
    pub fn is_video_source_selected(&self) -> bool {
        !self.video_source.is_empty()
    }

    /// `FFmpegOptions.IsAudioSourceSelected`.
    pub fn is_audio_source_selected(&self) -> bool {
        !self.audio_source.is_empty()
            && (!self.is_video_source_selected() || !self.is_animated_image())
    }

    /// `FFmpegOptions.IsAnimatedImage`.
    pub fn is_animated_image(&self) -> bool {
        matches!(
            self.video_codec,
            FFmpegVideoCodec::gif | FFmpegVideoCodec::libwebp | FFmpegVideoCodec::apng
        )
    }

    /// `FFmpegOptions.IsEvenSizeRequired`.
    pub fn is_even_size_required(&self) -> bool {
        !self.is_animated_image()
    }

    /// `FFmpegOptions.FixSources`: normalizes legacy display labels into FFmpeg device values.
    pub fn fix_sources(&mut self) {
        if self.video_source.eq_ignore_ascii_case("None") {
            self.video_source = Self::DEVICE_NONE.into();
        } else if self.video_source.eq_ignore_ascii_case("GDI grab") {
            self.video_source = Self::DEVICE_GDI_GRAB.into();
        }

        if self.audio_source.eq_ignore_ascii_case("None") {
            self.audio_source = Self::DEVICE_NONE.into();
        }
    }
}

const DEFAULT_SCREEN_RECORD_VIDEO_ENCODER: ScreenRecordVideoEncoder =
    ScreenRecordVideoEncoder::Automatic;
const DEFAULT_SCREEN_RECORD_VIDEO_PRESET: FFmpegPreset = FFmpegPreset::veryfast;
const DEFAULT_SCREEN_RECORD_VIDEO_CRF: i32 = 28;

fn default_screen_record_video_encoder() -> ScreenRecordVideoEncoder {
    DEFAULT_SCREEN_RECORD_VIDEO_ENCODER
}

fn is_default_screen_record_video_encoder(v: &ScreenRecordVideoEncoder) -> bool {
    *v == DEFAULT_SCREEN_RECORD_VIDEO_ENCODER
}

fn default_screen_record_video_preset() -> FFmpegPreset {
    DEFAULT_SCREEN_RECORD_VIDEO_PRESET
}

fn is_default_screen_record_video_preset(v: &FFmpegPreset) -> bool {
    *v == DEFAULT_SCREEN_RECORD_VIDEO_PRESET
}

fn default_screen_record_video_crf() -> i32 {
    DEFAULT_SCREEN_RECORD_VIDEO_CRF
}

fn is_default_screen_record_video_crf(v: &i32) -> bool {
    *v == DEFAULT_SCREEN_RECORD_VIDEO_CRF
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct TaskSettingsCapture {
    pub show_cursor: bool,
    pub screenshot_delay: f64,
    pub capture_transparent: bool,
    pub capture_shadow: bool,
    pub capture_shadow_offset: i32,
    pub capture_client_area: bool,
    pub capture_auto_hide_taskbar: bool,
    pub capture_auto_hide_desktop_icons: bool,
    #[serde(rename = "HDRScreenshotColorCorrection")]
    pub hdr_screenshot_color_correction: bool,
    pub capture_custom_region: DRect,
    pub capture_custom_window: String,
    pub region_capture_options: RegionCaptureOptions,
    #[serde(rename = "FFmpegOptions", deserialize_with = "null_as_default")]
    pub ffmpeg_options: FFmpegOptions,
    pub screen_record_use_native: bool,
    pub screen_record_show_bar: bool,
    pub screen_record_system_audio: bool,
    #[serde(deserialize_with = "null_as_default")]
    pub screen_record_system_audio_device_id: String,
    pub screen_record_system_audio_gain: f32,
    pub screen_record_microphone: bool,
    #[serde(deserialize_with = "null_as_default")]
    pub screen_record_microphone_device_id: String,
    pub screen_record_microphone_gain: f32,
    pub screen_record_camera: bool,
    #[serde(deserialize_with = "null_as_default")]
    pub screen_record_camera_device_id: String,
    pub screen_record_camera_resolution: CameraCaptureResolution,
    #[serde(rename = "ScreenRecordCameraFPS")]
    pub screen_record_camera_fps: i32,
    pub screen_record_camera_position: CameraOverlayPosition,
    pub screen_record_camera_shape: CameraOverlayShape,
    pub screen_record_camera_width_percent: i32,
    pub screen_record_camera_margin: i32,
    pub screen_record_require_hardware_encoder: bool,
    pub screen_record_video_bitrate: i32,
    #[serde(
        default = "default_screen_record_video_encoder",
        skip_serializing_if = "is_default_screen_record_video_encoder"
    )]
    pub screen_record_video_encoder: ScreenRecordVideoEncoder,
    #[serde(
        default = "default_screen_record_video_preset",
        skip_serializing_if = "is_default_screen_record_video_preset"
    )]
    pub screen_record_video_preset: FFmpegPreset,
    #[serde(
        rename = "ScreenRecordVideoCRF",
        default = "default_screen_record_video_crf",
        skip_serializing_if = "is_default_screen_record_video_crf"
    )]
    pub screen_record_video_crf: i32,
    #[serde(rename = "ScreenRecordHDRToneMapping")]
    pub screen_record_hdr_tone_mapping: bool,
    #[serde(rename = "ScreenRecordFPS")]
    pub screen_record_fps: i32,
    #[serde(rename = "GIFFPS")]
    pub gif_fps: i32,
    pub screen_record_show_cursor: bool,
    pub screen_record_mouse_highlighter: bool,
    pub screen_record_show_timer: bool,
    pub screen_record_show_button_labels: bool,
    pub screen_record_start_delay_enabled: bool,
    pub screen_record_start_delay: f32,
    pub screen_record_fixed_duration: bool,
    pub screen_record_duration: f32,
    pub screen_record_two_pass_encoding: bool,
    pub screen_record_ask_confirmation_on_abort: bool,
    #[serde(deserialize_with = "null_as_default")]
    pub scrolling_capture_options: ScrollingCaptureOptions,
    #[serde(rename = "OCROptions", deserialize_with = "null_as_default")]
    pub ocr_options: OcrOptions,
    #[serde(flatten)]
    pub other: Other,
}

impl Default for TaskSettingsCapture {
    fn default() -> Self {
        Self {
            show_cursor: true,
            screenshot_delay: 0.0,
            capture_transparent: false,
            capture_shadow: true,
            capture_shadow_offset: 100,
            capture_client_area: false,
            capture_auto_hide_taskbar: false,
            capture_auto_hide_desktop_icons: false,
            hdr_screenshot_color_correction: false,
            capture_custom_region: DRect::default(),
            capture_custom_window: String::new(),
            region_capture_options: RegionCaptureOptions::default(),
            scrolling_capture_options: ScrollingCaptureOptions::default(),
            ffmpeg_options: FFmpegOptions::default(),
            screen_record_use_native: true,
            screen_record_show_bar: true,
            screen_record_system_audio: true,
            screen_record_system_audio_device_id: String::new(),
            screen_record_system_audio_gain: 1.0,
            screen_record_microphone: false,
            screen_record_microphone_device_id: String::new(),
            screen_record_microphone_gain: 1.0,
            screen_record_camera: false,
            screen_record_camera_device_id: String::new(),
            screen_record_camera_resolution: CameraCaptureResolution::Size1280x720,
            screen_record_camera_fps: 30,
            screen_record_camera_position: CameraOverlayPosition::BottomRight,
            screen_record_camera_shape: CameraOverlayShape::Rectangle,
            screen_record_camera_width_percent: 20,
            screen_record_camera_margin: 20,
            screen_record_require_hardware_encoder: true,
            screen_record_video_bitrate: 10000,
            screen_record_video_encoder: DEFAULT_SCREEN_RECORD_VIDEO_ENCODER,
            screen_record_video_preset: DEFAULT_SCREEN_RECORD_VIDEO_PRESET,
            screen_record_video_crf: DEFAULT_SCREEN_RECORD_VIDEO_CRF,
            screen_record_hdr_tone_mapping: false,
            screen_record_fps: 30,
            gif_fps: 15,
            screen_record_show_cursor: true,
            screen_record_mouse_highlighter: false,
            screen_record_show_timer: true,
            screen_record_show_button_labels: false,
            screen_record_start_delay_enabled: false,
            screen_record_start_delay: 3.0,
            screen_record_fixed_duration: false,
            screen_record_duration: 3.0,
            screen_record_two_pass_encoding: false,
            screen_record_ask_confirmation_on_abort: false,
            ocr_options: OcrOptions::default(),
            other: Other::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct RegionCaptureOptions {
    pub quick_capture: bool,
    pub multi_region_mode: bool,
    pub detect_windows: bool,
    pub detect_controls: bool,
    pub active_monitor_mode: bool,
    pub background_dim_strength: i32,
    pub dim_all_except_selection: bool,
    pub toolbar_items: Value,
    pub compact_toolbar: bool,
    pub use_custom_toolbar_button_size: bool,
    pub toolbar_button_size: i32,
    pub region_capture_action_right_click: RegionCaptureAction,
    pub region_capture_action_middle_click: RegionCaptureAction,
    #[serde(rename = "RegionCaptureActionX1Click")]
    pub region_capture_action_x1_click: RegionCaptureAction,
    #[serde(rename = "RegionCaptureActionX2Click")]
    pub region_capture_action_x2_click: RegionCaptureAction,
    pub magnifier_scroll_action: RegionCaptureMagnifierScrollAction,
    pub show_info: bool,
    pub use_custom_info_text: bool,
    pub custom_info_text: String,
    pub show_magnifier: bool,
    pub use_square_magnifier: bool,
    pub magnifier_size: i32,
    pub magnifier_pixel_count: i32,
    pub show_center_crosshair: bool,
    pub show_screen_crosshair: bool,
    /// `ShowFPS`: the frames per second in the top right corner of the screen (ShareX 21 had it; the Avalonia app
    /// does not).
    #[serde(rename = "ShowFPS")]
    pub show_fps: bool,
    pub toolbar_position: DPoint,
    #[serde(flatten)]
    pub other: Other,
}

impl Default for RegionCaptureOptions {
    fn default() -> Self {
        Self {
            quick_capture: true,
            multi_region_mode: false,
            detect_windows: true,
            detect_controls: true,
            active_monitor_mode: false,
            background_dim_strength: 20,
            dim_all_except_selection: false,
            toolbar_items: Value::Array(Vec::new()),
            compact_toolbar: false,
            use_custom_toolbar_button_size: false,
            toolbar_button_size: 32,
            region_capture_action_right_click: RegionCaptureAction::RemoveShapeCancelCapture,
            region_capture_action_middle_click: RegionCaptureAction::SwapToolType,
            region_capture_action_x1_click: RegionCaptureAction::CaptureFullscreen,
            region_capture_action_x2_click: RegionCaptureAction::CaptureActiveMonitor,
            magnifier_scroll_action: RegionCaptureMagnifierScrollAction::Resize,
            show_info: true,
            use_custom_info_text: false,
            custom_info_text: "X: $x, Y: $y$nR: $r, G: $g, B: $b$nHex: $hex".into(),
            show_magnifier: true,
            use_square_magnifier: false,
            magnifier_size: 150,
            magnifier_pixel_count: 15,
            show_center_crosshair: true,
            show_screen_crosshair: false,
            show_fps: false,
            toolbar_position: DPoint::default(),
            other: Other::new(),
        }
    }
}

pub(super) fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// Routes files with matching extensions to a specific uploader (`ShareX.UploadersLib.UploaderFilter`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct UploaderFilter {
    #[serde(deserialize_with = "null_as_default")]
    pub uploader: String,
    #[serde(deserialize_with = "null_as_default")]
    pub extensions: Vec<String>,
    #[serde(flatten)]
    pub other: Other,
}

impl UploaderFilter {
    pub fn new(
        uploader: impl Into<String>,
        extensions: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            uploader: uploader.into(),
            extensions: extensions.into_iter().map(Into::into).collect(),
            other: Other::new(),
        }
    }

    /// `UploaderFilter.IsValidFilter`: case-insensitive match on the file name's extension
    /// (leading dots in configured extensions are ignored; `.tar.<ext>` is matched as one extension).
    pub fn is_valid_filter(&self, file_name: &str) -> bool {
        let extension = crate::files::file_name_extension(file_name);
        !extension.is_empty()
            && self
                .extensions
                .iter()
                .any(|ext| ext.trim_start_matches('.').eq_ignore_ascii_case(&extension))
    }

    /// `UploaderFilter.SetExtensions`: parses a comma-separated extension list.
    pub fn set_extensions(&mut self, extensions: &str) {
        self.extensions = extensions
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
    }

    /// `UploaderFilter.GetExtensions`: formats the extension list for display.
    pub fn get_extensions(&self) -> String {
        self.extensions.join(", ")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct TaskSettingsUpload {
    pub use_custom_time_zone: bool,
    /// The zone the file name patterns name times in when `use_custom_time_zone` is on
    /// (`TaskSettingsUpload.CustomTimeZone`, `TimeZoneInfo.Utc` by default).
    pub custom_time_zone: TimeZone,
    pub name_format_pattern: String,
    pub name_format_pattern_active_window: String,
    pub file_upload_use_name_pattern: bool,
    pub file_upload_replace_problematic_characters: bool,
    #[serde(rename = "URLRegexReplace")]
    pub url_regex_replace: bool,
    #[serde(rename = "URLRegexReplacePattern")]
    pub url_regex_replace_pattern: String,
    #[serde(rename = "URLRegexReplaceReplacement")]
    pub url_regex_replace_replacement: String,
    #[serde(rename = "ClipboardUploadURLContents")]
    pub clipboard_upload_url_contents: bool,
    #[serde(rename = "ClipboardUploadShortenURL")]
    pub clipboard_upload_shorten_url: bool,
    #[serde(rename = "ClipboardUploadShareURL")]
    pub clipboard_upload_share_url: bool,
    pub clipboard_upload_auto_index_folder: bool,
    #[serde(deserialize_with = "null_as_default")]
    pub uploader_filters: Vec<UploaderFilter>,
    #[serde(flatten)]
    pub other: Other,
}

impl Default for TaskSettingsUpload {
    fn default() -> Self {
        Self {
            use_custom_time_zone: false,
            custom_time_zone: TimeZone::utc(),
            name_format_pattern: "%ra{10}".into(),
            name_format_pattern_active_window: "%pn_%ra{10}".into(),
            file_upload_use_name_pattern: false,
            file_upload_replace_problematic_characters: false,
            url_regex_replace: false,
            url_regex_replace_pattern: "^https?://(.+)$".into(),
            url_regex_replace_replacement: "https://$1".into(),
            clipboard_upload_url_contents: false,
            clipboard_upload_shorten_url: false,
            clipboard_upload_share_url: false,
            clipboard_upload_auto_index_folder: false,
            uploader_filters: Vec::new(),
            other: Other::new(),
        }
    }
}

/// Options for the Color picker window (`ShareX.HelpersLib.ColorPickerOptions`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ColorPickerOptions {
    /// The palette shows the recent colors, else the standard ones.
    pub recent_colors_selected: bool,
    #[serde(flatten)]
    pub other: Other,
}

impl Default for ColorPickerOptions {
    fn default() -> Self {
        Self { recent_colors_selected: true, other: Other::new() }
    }
}

/// Options for the Screen Color Picker (`ShareX.AvaloniaUI.Windows.ScreenColorPickerOptions`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ScreenColorPickerOptions {
    #[serde(deserialize_with = "null_as_default")]
    pub format: String,
    #[serde(deserialize_with = "null_as_default")]
    pub format_ctrl: String,
    #[serde(deserialize_with = "null_as_default")]
    pub info_text: String,
    pub show_magnifier: bool,
    #[serde(flatten)]
    pub other: Other,
}

impl Default for ScreenColorPickerOptions {
    fn default() -> Self {
        Self {
            format: "$HEX".into(),
            format_ctrl: "$r255, $g255, $b255".into(),
            info_text: "#$HEX".into(),
            show_magnifier: true,
            other: Other::new(),
        }
    }
}

/// Settings of the Borderless window tool (`ShareX.Tools.BorderlessWindowSettings`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct BorderlessWindowSettings {
    pub remember_window_title: bool,
    #[serde(deserialize_with = "null_as_default")]
    pub window_title: String,
    pub auto_close_window: bool,
    pub exclude_taskbar_area: bool,
    #[serde(flatten)]
    pub other: Other,
}

impl Default for BorderlessWindowSettings {
    fn default() -> Self {
        Self { remember_window_title: true, window_title: String::new(), auto_close_window: false, exclude_taskbar_area: false, other: Other::new() }
    }
}

crate::named_enum! {
    /// `ShareX.Tools.MouseHighlightMode`.
    pub enum MouseHighlightMode { Circle, Ripple }
}

/// Options for the Mouse highlighter (`ShareX.Tools.MouseHighlighterOptions`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct MouseHighlighterOptions {
    pub auto_activate: bool,
    pub mode: MouseHighlightMode,
    pub highlight_primary_clicks: bool,
    pub primary_color: DColor,
    pub show_primary_release_crosshairs: bool,
    pub highlight_secondary_clicks: bool,
    pub secondary_color: DColor,
    pub show_secondary_release_crosshairs: bool,
    pub highlight_middle_clicks: bool,
    pub middle_color: DColor,
    pub show_middle_release_crosshairs: bool,
    pub always_color: DColor,
    pub radius: i32,
    pub fade_delay: i32,
    pub fade_duration: i32,
    pub ripple_size: i32,
    pub ripple_intensity: f64,
    pub ripple_duration: i32,
    pub follow_cursor_while_held: bool,
    #[serde(flatten)]
    pub other: Other,
}

impl Default for MouseHighlighterOptions {
    fn default() -> Self {
        let argb = |v: u32| DColor(sharex_annotate::Rgba8::argb(v));
        Self {
            auto_activate: false,
            mode: MouseHighlightMode::Ripple,
            highlight_primary_clicks: true,
            primary_color: argb(0xA636A9E1),
            show_primary_release_crosshairs: false,
            highlight_secondary_clicks: true,
            secondary_color: argb(0xA659B86A),
            show_secondary_release_crosshairs: false,
            highlight_middle_clicks: true,
            middle_color: argb(0xA6F2C14E),
            show_middle_release_crosshairs: false,
            always_color: argb(0x00FFFFFF),
            radius: 20,
            fade_delay: 500,
            fade_duration: 250,
            ripple_size: 60,
            ripple_intensity: 0.7,
            ripple_duration: 500,
            follow_cursor_while_held: true,
            other: Other::new(),
        }
    }
}

/// Options for Pin to screen (`ShareX.Tools.PinToScreenOptions`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct PinToScreenOptions {
    pub initial_scale: i32,
    pub scale_step: i32,
    pub high_quality_scale: bool,
    pub initial_opacity: i32,
    pub opacity_step: i32,
    pub placement: ContentAlignment,
    pub placement_offset: i32,
    pub top_most: bool,
    pub keep_center_location: bool,
    pub background_color: DColor,
    pub shadow: bool,
    pub border: bool,
    pub border_size: i32,
    pub border_color: DColor,
    pub minimize_size: DSize,
    #[serde(flatten)]
    pub other: Other,
}

impl Default for PinToScreenOptions {
    fn default() -> Self {
        Self {
            initial_scale: 100,
            scale_step: 10,
            high_quality_scale: true,
            initial_opacity: 100,
            opacity_step: 10,
            placement: ContentAlignment::BottomRight,
            placement_offset: 10,
            top_most: true,
            keep_center_location: true,
            background_color: DColor(sharex_annotate::Rgba8::WHITE),
            shadow: true,
            border: true,
            border_size: 2,
            border_color: DColor(sharex_annotate::Rgba8::rgb(0x6495ED)),
            minimize_size: DSize { width: 100, height: 100 },
            other: Other::new(),
        }
    }
}

/// A web service the OCR window opens with the recognized text (`ShareX.Tools.OCRServiceLinkOption`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct OcrServiceLink {
    #[serde(deserialize_with = "null_as_default")]
    pub name: String,
    #[serde(deserialize_with = "null_as_default")]
    pub url: String,
}

impl OcrServiceLink {
    pub fn new(name: impl Into<String>, url: impl Into<String>) -> Self {
        Self { name: name.into(), url: url.into() }
    }
}

/// Options for OCR (`ShareX.Tools.OCROptions`), in the capture settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct OcrOptions {
    pub single_line: bool,
    /// Puts an empty line between paragraphs, which are found from the spacing and size of the lines in the image.
    pub separate_paragraphs: bool,
    pub silent: bool,
    pub auto_copy: bool,
    #[serde(deserialize_with = "null_as_default")]
    pub service_links: Vec<OcrServiceLink>,
    pub close_window_after_opening_service_link: bool,
    pub selected_service_link: i32,
    #[serde(deserialize_with = "null_as_default")]
    pub window_state: super::WindowState,
    /// Width of the result panel beside the image preview; 0 uses the default.
    pub result_panel_width: f64,
    #[serde(flatten)]
    pub other: Other,
}

impl OcrOptions {
    /// `OCROptions.DefaultServiceLinks`, named in the current language.
    pub fn default_service_links() -> Vec<OcrServiceLink> {
        use sharex_l10n::{tools as t, tr};
        vec![
            OcrServiceLink::new(tr(t::OCROptions_Google_Translate), "https://translate.google.com/?sl=auto&tl=en&text={0}&op=translate"),
            OcrServiceLink::new(tr(t::OCROptions_Google_Search), "https://www.google.com/search?q={0}"),
            OcrServiceLink::new(tr(t::OCROptions_Google_Images), "https://www.google.com/search?q={0}&tbm=isch"),
            OcrServiceLink::new(tr(t::OCROptions_Bing), "https://www.bing.com/search?q={0}"),
            OcrServiceLink::new(tr(t::OCROptions_DuckDuckGo), "https://duckduckgo.com/?q={0}"),
            OcrServiceLink::new(tr(t::OCROptions_DeepL), "https://www.deepl.com/translator#auto/en/{0}"),
        ]
    }

    /// `TaskHelpers.OCRImage`: service links that are all default ones by name (or none) are replaced by the defaults
    /// in the current language (`Helpers.IsDefaultSettings`), so they follow a language change.
    pub fn refresh_default_service_links(&mut self) {
        let defaults = Self::default_service_links();
        if self.service_links.iter().all(|link| defaults.iter().any(|d| d.name == link.name)) {
            self.service_links = defaults;
        }
    }
}

impl Default for OcrOptions {
    fn default() -> Self {
        Self {
            single_line: false,
            separate_paragraphs: true,
            silent: false,
            auto_copy: false,
            service_links: Self::default_service_links(),
            close_window_after_opening_service_link: false,
            selected_service_link: 0,
            window_state: super::WindowState::default(),
            result_panel_width: 0.0,
            other: Other::new(),
        }
    }
}

named_enum! {
    /// `ImageCombinerOrientation` (ShareX.Tools).
    pub enum ImageCombinerOrientation { Horizontal, Vertical }
}

named_enum! {
    /// `ImageCombinerAlignment` (ShareX.Tools): across the orientation.
    pub enum ImageCombinerAlignment { LeftOrTop, Center, RightOrBottom }
}

/// Options for the Image combiner (`ShareX.Tools.ImageCombinerOptions`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ImageCombinerOptions {
    pub orientation: ImageCombinerOrientation,
    pub alignment: ImageCombinerAlignment,
    pub space: i32,
    pub wrap_after: i32,
    pub auto_fill_background: bool,
    #[serde(flatten)]
    pub other: Other,
}

impl Default for ImageCombinerOptions {
    fn default() -> Self {
        Self {
            orientation: ImageCombinerOrientation::Vertical,
            alignment: ImageCombinerAlignment::LeftOrTop,
            space: 0,
            wrap_after: 0,
            auto_fill_background: true,
            other: Other::new(),
        }
    }
}

named_enum! {
    /// `ShareX.Tools.BackgroundRemovalDevice`.
    pub enum BackgroundRemovalDevice { Auto, GPU, CPU }
}

/// Options for the Background remover (`ShareX.Tools.BackgroundRemoverOptions`): the model last picked, by file name, and
/// the device.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct BackgroundRemoverOptions {
    #[serde(deserialize_with = "null_as_default")]
    pub selected_model_file_name: String,
    pub selected_device: BackgroundRemovalDevice,
    #[serde(flatten)]
    pub other: Other,
}

impl Default for BackgroundRemoverOptions {
    fn default() -> Self {
        Self { selected_model_file_name: String::new(), selected_device: BackgroundRemovalDevice::Auto, other: Other::new() }
    }
}

named_enum! {
    /// `ShareX.Tools.AIProvider`.
    pub enum AIProvider { OpenAI, Gemini, OpenRouter, OpenAILegacy }
}

/// Options for Analyze image (`ShareX.Tools.AIOptions`). The API keys are kept as typed: ShareX encrypts
/// `JsonEncrypt` fields in `UploadersConfig.json` only, and these are in the task settings.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AIOptions {
    #[serde(rename = "Provider")]
    pub provider: AIProvider,
    #[serde(rename = "OpenAIAPIKey", deserialize_with = "null_as_default")]
    pub openai_api_key: String,
    #[serde(rename = "OpenAIModel", deserialize_with = "null_as_default")]
    pub openai_model: String,
    #[serde(rename = "OpenAICustomURL", deserialize_with = "null_as_default")]
    pub openai_custom_url: String,
    #[serde(rename = "OpenAIReasoningEffort", deserialize_with = "null_as_default")]
    pub openai_reasoning_effort: String,
    #[serde(rename = "OpenAIVerbosity", deserialize_with = "null_as_default")]
    pub openai_verbosity: String,
    #[serde(rename = "GeminiAPIKey", deserialize_with = "null_as_default")]
    pub gemini_api_key: String,
    #[serde(rename = "GeminiModel", deserialize_with = "null_as_default")]
    pub gemini_model: String,
    #[serde(rename = "OpenRouterAPIKey", deserialize_with = "null_as_default")]
    pub openrouter_api_key: String,
    #[serde(rename = "OpenRouterModel", deserialize_with = "null_as_default")]
    pub openrouter_model: String,
    #[serde(rename = "Input", deserialize_with = "null_as_default")]
    pub input: String,
    #[serde(rename = "AutoStartRegion")]
    pub auto_start_region: bool,
    #[serde(rename = "AutoStartAnalyze")]
    pub auto_start_analyze: bool,
    #[serde(rename = "AutoCopyResult")]
    pub auto_copy_result: bool,
    #[serde(flatten)]
    pub other: Other,
}

impl std::fmt::Debug for AIOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let redact = |s: &str| if s.is_empty() { "" } else { "<redacted>" };
        f.debug_struct("AIOptions")
            .field("provider", &self.provider)
            .field("openai_api_key", &redact(&self.openai_api_key))
            .field("openai_model", &self.openai_model)
            .field("openai_custom_url", &self.openai_custom_url)
            .field("openai_reasoning_effort", &self.openai_reasoning_effort)
            .field("openai_verbosity", &self.openai_verbosity)
            .field("gemini_api_key", &redact(&self.gemini_api_key))
            .field("gemini_model", &self.gemini_model)
            .field("openrouter_api_key", &redact(&self.openrouter_api_key))
            .field("openrouter_model", &self.openrouter_model)
            .field("input", &self.input)
            .field("auto_start_region", &self.auto_start_region)
            .field("auto_start_analyze", &self.auto_start_analyze)
            .field("auto_copy_result", &self.auto_copy_result)
            .field("other_len", &self.other.len())
            .finish()
    }
}

impl Default for AIOptions {
    fn default() -> Self {
        Self {
            provider: AIProvider::OpenAI,
            openai_api_key: String::new(),
            // C#'s defaults (gpt-5-mini, gemini-1.5-flash-latest, google/gemini-flash-1.5) have been shut down.
            openai_model: "gpt-6.1-terra".into(),
            openai_custom_url: String::new(),
            openai_reasoning_effort: "minimal".into(),
            openai_verbosity: "medium".into(),
            gemini_api_key: String::new(),
            gemini_model: "gemini-3.8-flash".into(),
            openrouter_api_key: String::new(),
            openrouter_model: "google/gemini-3.8-flash".into(),
            // `Localization.Strings.AIOptions_What_is_in_this_image`.
            input: sharex_l10n::tr(sharex_l10n::tools::AIOptions_What_is_in_this_image).to_string(),
            auto_start_region: true,
            auto_start_analyze: true,
            auto_copy_result: false,
            other: Other::new(),
        }
    }
}

/// Tools section of `TaskSettings` (`TaskSettingsTools`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct TaskSettingsTools {
    #[serde(deserialize_with = "null_as_default")]
    pub color_picker_options: ColorPickerOptions,
    #[serde(deserialize_with = "null_as_default")]
    pub screen_color_picker_options: ScreenColorPickerOptions,
    #[serde(deserialize_with = "null_as_default")]
    pub image_editor_options: sharex_annotate::EditorOptions,
    #[serde(deserialize_with = "null_as_default")]
    pub pin_to_screen_options: PinToScreenOptions,
    #[serde(deserialize_with = "null_as_default")]
    pub mouse_highlighter_options: MouseHighlighterOptions,
    #[serde(deserialize_with = "null_as_default")]
    pub borderless_window_settings: BorderlessWindowSettings,
    #[serde(deserialize_with = "null_as_default")]
    pub image_combiner_options: ImageCombinerOptions,
    #[serde(rename = "AIOptions", deserialize_with = "null_as_default")]
    pub ai_options: AIOptions,
    #[serde(deserialize_with = "null_as_default")]
    pub background_remover_options: BackgroundRemoverOptions,
    #[serde(deserialize_with = "null_as_default")]
    pub video_thumbnail_options: VideoThumbnailOptions,
    #[serde(deserialize_with = "null_as_default")]
    pub video_converter_options: VideoConverterOptions,
    /// The Photo editor's preferences, shortcuts and layout (the C# app keeps them in `PhotoEditor.json`); `None` until
    /// the editor first saves them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub photo_editor_options: Option<super::photo_editor::EditorSettings>,
    #[serde(flatten)]
    pub other: Other,
}

named_enum! {
    /// The Video converter's encoders (`ConverterVideoCodecs`), named as ShareX saves them.
    #[allow(non_camel_case_types)]
    pub enum ConverterVideoCodecs { x264, x265, h264_nvenc, hevc_nvenc, h264_amf, hevc_amf, h264_qsv, hevc_qsv, vp8, vp9, av1, xvid, gif, webp, apng }
}

/// The Video converter's options (`ShareX.Tools.VideoConverterOptions`), in the tools settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct VideoConverterOptions {
    #[serde(deserialize_with = "null_as_default")]
    pub input_file_path: String,
    #[serde(deserialize_with = "null_as_default")]
    pub output_folder_path: String,
    #[serde(deserialize_with = "null_as_default")]
    pub output_file_name: String,
    pub video_codec: ConverterVideoCodecs,
    pub video_quality: i32,
    pub video_quality_use_bitrate: bool,
    pub video_quality_bitrate: i32,
    pub use_custom_arguments: bool,
    #[serde(deserialize_with = "null_as_default")]
    pub custom_arguments: String,
    pub auto_open_folder: bool,
    #[serde(flatten)]
    pub other: Other,
}

impl Default for VideoConverterOptions {
    fn default() -> Self {
        Self {
            input_file_path: String::new(),
            output_folder_path: String::new(),
            output_file_name: String::new(),
            video_codec: ConverterVideoCodecs::x264,
            video_quality: 23,
            video_quality_use_bitrate: false,
            video_quality_bitrate: 3000,
            use_custom_arguments: false,
            custom_arguments: String::new(),
            auto_open_folder: true,
            other: Other::new(),
        }
    }
}

named_enum! {
    /// Where the Video thumbnailer saves (`ThumbnailLocationType`).
    pub enum ThumbnailLocationType { DefaultFolder, ParentFolder, CustomFolder }
}

/// The Video thumbnailer's options (`ShareX.Tools.VideoThumbnailOptions`), in the tools settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct VideoThumbnailOptions {
    pub output_location: ThumbnailLocationType,
    #[serde(deserialize_with = "null_as_default")]
    pub custom_output_directory: String,
    pub image_format: crate::enums::ImageFormat,
    pub thumbnail_count: i32,
    #[serde(deserialize_with = "null_as_default")]
    pub filename_suffix: String,
    pub random_frame: bool,
    pub upload_thumbnails: bool,
    pub keep_screenshots: bool,
    pub open_directory: bool,
    /// 0 keeps the original size.
    pub max_thumbnail_width: i32,
    pub combine_screenshots: bool,
    pub padding: i32,
    pub spacing: i32,
    pub column_count: i32,
    pub add_video_info: bool,
    pub add_timestamp: bool,
    pub draw_shadow: bool,
    pub draw_border: bool,
    /// Set from the task's screenshots folder each time the tool opens (`OpenVideoThumbnailer`).
    #[serde(deserialize_with = "null_as_default")]
    pub default_output_directory: String,
    #[serde(deserialize_with = "null_as_default")]
    pub last_video_path: String,
    #[serde(flatten)]
    pub other: Other,
}

impl Default for VideoThumbnailOptions {
    fn default() -> Self {
        Self {
            output_location: ThumbnailLocationType::DefaultFolder,
            custom_output_directory: String::new(),
            image_format: crate::enums::ImageFormat::PNG,
            thumbnail_count: 9,
            filename_suffix: "_Thumbnail".to_owned(),
            random_frame: false,
            upload_thumbnails: true,
            keep_screenshots: false,
            open_directory: false,
            max_thumbnail_width: 512,
            combine_screenshots: true,
            padding: 10,
            spacing: 10,
            column_count: 3,
            add_video_info: true,
            add_timestamp: true,
            draw_shadow: true,
            draw_border: true,
            default_output_directory: String::new(),
            last_video_path: String::new(),
            other: Other::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct TaskSettingsAdvanced {
    pub process_images_during_file_upload: bool,
    pub process_images_during_clipboard_upload: bool,
    pub process_images_during_extension_upload: bool,
    pub use_after_capture_tasks_during_file_upload: bool,
    pub text_task_save_as_file: bool,
    pub auto_clear_clipboard: bool,
    pub region_capture_disable_annotation: bool,
    pub image_extensions: Vec<String>,
    pub text_extensions: Vec<String>,
    #[serde(rename = "EarlyCopyURL")]
    pub early_copy_url: bool,
    pub text_file_extension: String,
    pub text_format: String,
    pub text_custom: String,
    pub text_custom_encode_input: bool,
    #[serde(rename = "ResultForceHTTPS")]
    pub result_force_https: bool,
    pub clipboard_content_format: String,
    pub balloon_tip_content_format: String,
    #[serde(rename = "OpenURLFormat")]
    pub open_url_format: String,
    #[serde(rename = "AutoShortenURLLength")]
    pub auto_shorten_url_length: i32,
    pub auto_close_after_upload_form: bool,
    pub name_pattern_max_length: i32,
    pub name_pattern_max_title_length: i32,
    #[serde(flatten)]
    pub other: Other,
}

impl Default for TaskSettingsAdvanced {
    fn default() -> Self {
        Self {
            process_images_during_file_upload: false,
            process_images_during_clipboard_upload: false,
            process_images_during_extension_upload: false,
            use_after_capture_tasks_during_file_upload: true,
            text_task_save_as_file: true,
            auto_clear_clipboard: false,
            region_capture_disable_annotation: false,
            image_extensions: crate::files::IMAGE_EXTENSIONS
                .iter()
                .map(|s| s.to_string())
                .collect(),
            text_extensions: crate::files::TEXT_EXTENSIONS
                .iter()
                .map(|s| s.to_string())
                .collect(),
            early_copy_url: false,
            text_file_extension: "txt".into(),
            text_format: "text".into(),
            text_custom: String::new(),
            text_custom_encode_input: true,
            result_force_https: false,
            clipboard_content_format: "$result".into(),
            balloon_tip_content_format: "$result".into(),
            open_url_format: "$result".into(),
            auto_shorten_url_length: 0,
            auto_close_after_upload_form: false,
            name_pattern_max_length: 100,
            name_pattern_max_title_length: 50,
            other: Other::new(),
        }
    }
}

impl TaskSettings {
    /// A value by its JSON path (`"CaptureSettings.ShowCursor"`), whether the field is modeled or not.
    ///
    /// Only the member the path starts in is serialized, not the whole task: the settings windows read every row
    /// through here on every render, and the image settings alone can hold hundreds of kilobytes of effect presets.
    pub fn get_path(&self, path: &str) -> Value {
        let (first, rest) = path.split_once('.').map_or((path, None), |(first, rest)| (first, Some(rest)));
        let member = match first {
            "GeneralSettings" => serde_json::to_value(&self.general_settings),
            "ImageSettings" => serde_json::to_value(&self.image_settings),
            "CaptureSettings" => serde_json::to_value(&self.capture_settings),
            "UploadSettings" => serde_json::to_value(&self.upload_settings),
            "ExternalPrograms" => serde_json::to_value(&self.external_programs),
            "ToolsSettings" => serde_json::to_value(&self.tools_settings),
            "AdvancedSettings" => serde_json::to_value(&self.advanced_settings),
            "WatchFolderList" => serde_json::to_value(&self.watch_folder_list),
            _ => serde_json::to_value(self.head()).map(|head| head.get(first).cloned().unwrap_or(Value::Null)),
        };
        let mut v = member.unwrap_or(Value::Null);
        for part in rest.into_iter().flat_map(|rest| rest.split('.')) {
            v = v.get(part).cloned().unwrap_or(Value::Null);
        }
        v
    }

    /// The task without the members [`get_path`](Self::get_path) serializes on their own, for reading the rest.
    fn head(&self) -> TaskSettings {
        TaskSettings {
            description: self.description.clone(),
            job: self.job,
            capture_monitor: self.capture_monitor.clone(),
            use_default_after_capture_job: self.use_default_after_capture_job,
            after_capture_job: self.after_capture_job,
            use_default_after_upload_job: self.use_default_after_upload_job,
            after_upload_job: self.after_upload_job,
            use_default_destinations: self.use_default_destinations,
            image_destination: self.image_destination.clone(),
            image_file_destination: self.image_file_destination.clone(),
            text_destination: self.text_destination.clone(),
            text_file_destination: self.text_file_destination.clone(),
            file_destination: self.file_destination.clone(),
            url_shortener_destination: self.url_shortener_destination.clone(),
            url_sharing_service_destination: self.url_sharing_service_destination.clone(),
            override_ftp: self.override_ftp,
            ftp_index: self.ftp_index,
            override_custom_uploader: self.override_custom_uploader,
            custom_uploader_index: self.custom_uploader_index,
            override_screenshots_folder: self.override_screenshots_folder,
            screenshots_folder: self.screenshots_folder.clone(),
            use_default_general_settings: self.use_default_general_settings,
            general_settings: None,
            use_default_image_settings: self.use_default_image_settings,
            image_settings: None,
            use_default_capture_settings: self.use_default_capture_settings,
            capture_settings: None,
            use_default_upload_settings: self.use_default_upload_settings,
            upload_settings: None,
            use_default_actions: self.use_default_actions,
            external_programs: None,
            use_default_tools_settings: self.use_default_tools_settings,
            tools_settings: None,
            use_default_advanced_settings: self.use_default_advanced_settings,
            advanced_settings: None,
            watch_folder_enabled: self.watch_folder_enabled,
            watch_folder_list: Vec::new(),
            route_overrides: self.route_overrides.clone(),
            origin: self.origin,
            other: self.other.clone(),
        }
    }

    /// `self.resolved(defaults).get_path(path)`, without building the resolved task: the value comes from whichever
    /// of the two [`resolved`](Self::resolved) takes the path's member from.
    pub fn resolved_path(&self, defaults: &TaskSettings, path: &str) -> Value {
        let first = path.split('.').next().unwrap_or("");
        let from_defaults = if self.is_using_default_settings() {
            !matches!(first, "Description" | "Job" | "CaptureMonitor")
        } else {
            match first {
                "AfterCaptureJob" => self.use_default_after_capture_job,
                "AfterUploadJob" => self.use_default_after_upload_job,
                "ImageDestination" | "ImageFileDestination" | "TextDestination" | "TextFileDestination" | "FileDestination" | "URLShortenerDestination" | "URLSharingServiceDestination" => {
                    self.use_default_destinations
                }
                "RouteOverrides" => self.route_overrides.is_empty(),
                "GeneralSettings" => self.use_default_general_settings || self.general_settings.is_none(),
                "ImageSettings" => self.use_default_image_settings || self.image_settings.is_none(),
                "CaptureSettings" => self.use_default_capture_settings || self.capture_settings.is_none(),
                "UploadSettings" => self.use_default_upload_settings || self.upload_settings.is_none(),
                "ExternalPrograms" => self.use_default_actions || self.external_programs.is_none(),
                "ToolsSettings" => self.use_default_tools_settings || self.tools_settings.is_none(),
                "AdvancedSettings" => self.use_default_advanced_settings || self.advanced_settings.is_none(),
                _ => false,
            }
        };
        if from_defaults { defaults.get_path(path) } else { self.get_path(path) }
    }

    /// Sets a value by its JSON path, creating the objects on the way.
    pub fn set_path(&mut self, path: &str, value: Value) {
        let Ok(mut root) = serde_json::to_value(&*self) else {
            return;
        };
        let parts: Vec<&str> = path.split('.').collect();
        let mut node = &mut root;
        for part in &parts[..parts.len() - 1] {
            if !node.get(*part).is_some_and(Value::is_object) {
                node[*part] = Value::Object(Map::new());
            }
            node = node.get_mut(*part).unwrap();
        }
        node[parts[parts.len() - 1]] = value;
        match serde_json::from_value::<Self>(root) {
            // The origin is not in the JSON.
            Ok(t) => *self = Self { origin: self.origin, ..t },
            Err(e) => log::warn!("setting {path} failed: {e}"),
        }
    }

    /// Makes sure the section used by `path` exists on this task (an overridden section starts from `defaults`).
    pub fn ensure_section(&mut self, path: &str, defaults: &TaskSettings) {
        match path.split('.').next().unwrap_or("") {
            "GeneralSettings" if self.general_settings.is_none() => {
                self.general_settings = defaults.general_settings.clone()
            }
            "ImageSettings" if self.image_settings.is_none() => {
                self.image_settings = defaults.image_settings.clone()
            }
            "CaptureSettings" if self.capture_settings.is_none() => {
                self.capture_settings = defaults.capture_settings.clone()
            }
            "UploadSettings" if self.upload_settings.is_none() => {
                self.upload_settings = defaults.upload_settings.clone()
            }
            "ToolsSettings" if self.tools_settings.is_none() => {
                self.tools_settings = Some(defaults.tools_settings.clone().unwrap_or_default())
            }
            "AdvancedSettings" if self.advanced_settings.is_none() => {
                self.advanced_settings = defaults.advanced_settings.clone()
            }
            "ExternalPrograms" if self.external_programs.is_none() => {
                self.external_programs = defaults.external_programs.clone()
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod path_tests {
    use super::*;

    #[test]
    fn paths() {
        let mut t = TaskSettings::default();
        assert_eq!(t.get_path("CaptureSettings.ShowCursor"), Value::Bool(true));
        t.set_path("CaptureSettings.ShowCursor", Value::Bool(false));
        assert!(!t.capture().show_cursor);
        t.set_path(
            "CaptureSettings.FFmpegOptions.VideoCodec",
            Value::String("libvpx".into()),
        );
        assert_eq!(
            t.get_path("CaptureSettings.FFmpegOptions.VideoCodec"),
            Value::String("libvpx".into())
        );
    }

    /// A task with every member set: its own sections, a route override and a key the model doesn't know.
    fn full_task() -> TaskSettings {
        let mut t = TaskSettings::default();
        let defaults = TaskSettings::default();
        for section in ["GeneralSettings", "ImageSettings", "CaptureSettings", "UploadSettings", "ExternalPrograms", "ToolsSettings", "AdvancedSettings"] {
            t.ensure_section(section, &defaults);
        }
        t.description = "Task".into();
        t.image_destination = "Imgur".into();
        t.route_overrides.push(TaskRouteOverride { file_type: "Ext:png".into(), instance_id: Some("a".into()) });
        t.other.insert("Unknown".into(), serde_json::json!({ "Inner": 5 }));
        t.set_path("CaptureSettings.ShowCursor", Value::Bool(false));
        t
    }

    /// Every path a task's JSON has, two levels deep, and some it doesn't.
    fn all_paths(t: &TaskSettings) -> Vec<String> {
        let full = serde_json::to_value(t).unwrap();
        let mut paths = vec!["Missing".to_string(), "Missing.Inner".into(), "Description.Inner".into(), "CaptureSettings.Missing".into()];
        for (key, value) in full.as_object().unwrap() {
            paths.push(key.clone());
            if let Some(inner) = value.as_object() {
                paths.extend(inner.keys().map(|k| format!("{key}.{k}")));
            }
        }
        paths
    }

    fn whole_path(t: &TaskSettings, path: &str) -> Value {
        let mut v = serde_json::to_value(t).unwrap();
        for part in path.split('.') {
            v = v.get(part).cloned().unwrap_or(Value::Null);
        }
        v
    }

    #[test]
    fn get_path_reads_what_the_whole_task_serializes() {
        for t in [TaskSettings::default(), full_task()] {
            for path in all_paths(&t) {
                assert_eq!(t.get_path(&path), whole_path(&t, &path), "{path}");
            }
        }
    }

    #[test]
    fn resolved_path_reads_what_the_resolved_task_has() {
        let mut defaults = full_task();
        defaults.description = "Defaults".into();
        defaults.set_path("GeneralSettings.PlaySoundAfterCapture", Value::Bool(false));
        let own = full_task();
        let mut tasks = vec![TaskSettings::default(), own.clone()];
        for flag in [
            "UseDefaultAfterCaptureJob",
            "UseDefaultAfterUploadJob",
            "UseDefaultDestinations",
            "UseDefaultGeneralSettings",
            "UseDefaultImageSettings",
            "UseDefaultCaptureSettings",
            "UseDefaultUploadSettings",
            "UseDefaultActions",
            "UseDefaultToolsSettings",
            "UseDefaultAdvancedSettings",
        ] {
            let mut own_one = TaskSettings { description: "One".into(), ..TaskSettings::default() };
            own_one.set_path(flag, Value::Bool(false));
            tasks.push(own_one);
            let mut all_but_one = own.clone();
            all_but_one.set_path(flag, Value::Bool(true));
            tasks.push(all_but_one);
        }
        let monitor = |name: &str| Some(CaptureMonitor { device_name: name.into(), ..Default::default() });
        defaults.capture_monitor = monitor("Defaults");
        tasks.push(TaskSettings { capture_monitor: monitor("Own"), ..TaskSettings::default() });
        let mut no_routes = own;
        no_routes.route_overrides.clear();
        tasks.push(no_routes);
        for task in &tasks {
            let resolved = task.resolved(&defaults);
            for path in all_paths(&resolved).into_iter().chain(all_paths(task)) {
                assert_eq!(task.resolved_path(&defaults, &path), resolved.get_path(&path), "{path}");
            }
        }
    }
}

#[cfg(test)]
mod upload_tests {
    use super::*;
    use chrono::TimeZone as _;

    /// The upload section of a ShareX settings file with the time zone option in use, as the C# app
    /// writes it on Linux (an IANA id) and on Windows (a Windows id).
    #[test]
    fn custom_time_zone_reads_and_writes() {
        // 2026-07-15T12:00:00Z is CEST, so the naming entries in Tokyo are at 21:00 that day.
        let summer = chrono::Utc
            .with_ymd_and_hms(2026, 7, 15, 12, 0, 0)
            .unwrap()
            .with_timezone(&chrono::Local);
        let json = r#"{"UseCustomTimeZone":true,"CustomTimeZone":{"Id":"Asia/Tokyo","DisplayName":null,
            "StandardName":null,"DaylightName":null,"BaseUtcOffset":"09:00:00","AdjustmentRules":null,
            "SupportsDaylightSavingTime":false},"NameFormatPattern":"%y-%mo-%d"}"#;
        let upload: TaskSettingsUpload = serde_json::from_str(json).unwrap();
        assert!(upload.use_custom_time_zone);
        assert_eq!(upload.custom_time_zone.id(), "Asia/Tokyo");
        assert_eq!(
            upload.custom_time_zone.convert(summer).to_string(),
            "2026-07-15 21:00:00"
        );
        // Written back unchanged, in the same place ShareX keeps it.
        let out = serde_json::to_value(&upload).unwrap();
        assert_eq!(out["CustomTimeZone"]["Id"], "Asia/Tokyo");
        assert!(out["CustomTimeZone"]["AdjustmentRules"].is_null());

        // A Windows id resolves through the CLDR map and keeps its text for the next save.
        let windows = r#"{"UseCustomTimeZone":true,"CustomTimeZone":{"Id":"W. Europe Standard Time","DisplayName":null,
            "StandardName":null,"DaylightName":null,"BaseUtcOffset":"01:00:00","AdjustmentRules":null,
            "SupportsDaylightSavingTime":false}}"#;
        let upload: TaskSettingsUpload = serde_json::from_str(windows).unwrap();
        assert_eq!(
            upload.custom_time_zone.convert(summer).to_string(),
            "2026-07-15 14:00:00"
        ); // CEST.
        let out = serde_json::to_value(&upload).unwrap();
        assert_eq!(out["CustomTimeZone"]["Id"], "W. Europe Standard Time");

        // The default is TimeZoneInfo.Utc, written with the same shape the C# app writes for it.
        let out = serde_json::to_value(TaskSettingsUpload::default()).unwrap();
        assert!(!out["UseCustomTimeZone"].as_bool().unwrap());
        assert_eq!(out["CustomTimeZone"]["Id"], "UTC");
        assert_eq!(out["CustomTimeZone"]["BaseUtcOffset"], "00:00:00");
    }

    #[test]
    fn uploader_filters_match_and_round_trip() {
        let json = r#"{"UploaderFilters":[{"Uploader":"Uguu","Extensions":[".mp4","tar.gz","PNG"]},{"Uploader":null,"Extensions":null}]}"#;
        let upload: TaskSettingsUpload = serde_json::from_str(json).unwrap();
        assert_eq!(upload.uploader_filters.len(), 2);

        let f = &upload.uploader_filters[0];
        assert_eq!(f.uploader, "Uguu");
        assert!(f.is_valid_filter("clip.MP4"));
        assert!(f.is_valid_filter("backup.tar.gz"));
        assert!(f.is_valid_filter("shot.png"));
        assert!(!f.is_valid_filter("backup.gz"));
        assert!(!f.is_valid_filter("noext"));
        assert!(!f.is_valid_filter(""));

        let empty = &upload.uploader_filters[1];
        assert_eq!(empty.uploader, "");
        assert!(empty.extensions.is_empty());

        let mut edited = UploaderFilter::new("Hastebin", Vec::<String>::new());
        edited.set_extensions(" log, .txt , , md ");
        assert_eq!(edited.extensions, vec!["log", ".txt", "md"]);
        assert_eq!(edited.get_extensions(), "log, .txt, md");
        assert!(edited.is_valid_filter("notes.TXT"));

        // Null UploaderFilters deserializes as empty, and populated filters keep their PascalCase shape.
        let null_filters: TaskSettingsUpload =
            serde_json::from_str(r#"{"UploaderFilters":null}"#).unwrap();
        assert!(null_filters.uploader_filters.is_empty());

        let out = serde_json::to_value(&upload).unwrap();
        assert_eq!(out["UploaderFilters"][0]["Uploader"], "Uguu");
        assert_eq!(
            out["UploaderFilters"][0]["Extensions"],
            serde_json::json!([".mp4", "tar.gz", "PNG"])
        );
    }
}

#[cfg(test)]
mod image_capture_tools_tests {
    use super::*;

    #[test]
    fn image_encoder_options_defaults_and_round_trip() {
        let img = TaskSettingsImage::default();
        assert_eq!(img.image_format, ImageFormat::PNG);
        assert_eq!(img.image_png_bit_depth, PNGBitDepth::Default);
        assert_eq!(img.image_bmp_bit_depth, BMPBitDepth::Bit24);
        assert_eq!(img.image_png_compression_level, 1);
        assert_eq!(img.image_png_filter, SKPngEncoderFilterFlags::AllFilters);
        assert_eq!(img.image_jpeg_quality, 90);
        assert_eq!(img.image_jpeg_subsampling, SKJpegEncoderDownsample::Downsample420);
        assert_eq!(img.image_gif_quality, GIFQuality::Adaptive);
        assert_eq!(img.image_web_p_quality, 90);
        assert!(img.image_web_p_lossless);
        assert_eq!(img.image_web_p_compression_effort, 100);

        let val = serde_json::to_value(&img).unwrap();
        assert_eq!(val["ImagePNGBitDepth"], "Default");
        assert_eq!(val["ImageBMPBitDepth"], "Bit24");
        assert_eq!(val["ImagePNGCompressionLevel"], 1);
        assert_eq!(val["ImagePNGFilter"], "AllFilters");
        assert_eq!(val["ImageJPEGSubsampling"], "Downsample420");
        assert_eq!(val["ImageGIFQuality"], "Adaptive");
        assert_eq!(val["ImageWebPCompressionEffort"], 100);

        let csharp_json = r#"{
            "ImageFormat": "JPEG",
            "ImagePNGBitDepth": "Bit32",
            "ImageBMPBitDepth": "Automatic",
            "ImagePNGCompressionLevel": 9,
            "ImagePNGFilter": "Paeth",
            "ImageJPEGQuality": 85,
            "ImageJPEGSubsampling": "Downsample444",
            "ImageGIFQuality": "Grayscale",
            "ImageWebPQuality": 75,
            "ImageWebPLossless": false,
            "ImageWebPCompressionEffort": 42
        }"#;
        let parsed: TaskSettingsImage = serde_json::from_str(csharp_json).unwrap();
        assert_eq!(parsed.image_format, ImageFormat::JPEG);
        assert_eq!(parsed.image_png_bit_depth, PNGBitDepth::Bit32);
        assert_eq!(parsed.image_bmp_bit_depth, BMPBitDepth::Automatic);
        assert_eq!(parsed.image_png_compression_level, 9);
        assert_eq!(parsed.image_png_filter, SKPngEncoderFilterFlags::Paeth);
        assert_eq!(parsed.image_jpeg_quality, 85);
        assert_eq!(parsed.image_jpeg_subsampling, SKJpegEncoderDownsample::Downsample444);
        assert_eq!(parsed.image_gif_quality, GIFQuality::Grayscale);
        assert_eq!(parsed.image_web_p_quality, 75);
        assert!(!parsed.image_web_p_lossless);
        assert_eq!(parsed.image_web_p_compression_effort, 42);

        let round_tripped: TaskSettingsImage = serde_json::from_value(serde_json::to_value(&parsed).unwrap()).unwrap();
        assert_eq!(round_tripped, parsed);
    }

    #[test]
    fn capture_custom_region_paths_and_round_trip() {
        let mut t = TaskSettings::default();
        assert_eq!(t.get_path("CaptureSettings.CaptureCustomRegion"), Value::String("0, 0, 0, 0".into()));
        t.set_path("CaptureSettings.CaptureCustomRegion", Value::String("-10, 25, 640, 480".into()));
        assert_eq!(
            t.capture().capture_custom_region,
            DRect { x: -10, y: 25, width: 640, height: 480 }
        );
    }

    #[test]
    fn the_monitor_to_capture_is_saved_with_the_hotkey_and_omitted_when_none_is_chosen() {
        let mut task = TaskSettings::for_job(HotkeyType::SpecificMonitor);
        let saved = serde_json::to_value(&task).unwrap();
        assert!(saved.get("CaptureMonitor").is_none());
        assert_eq!(serde_json::from_value::<TaskSettings>(saved).unwrap().capture_monitor, None);

        task.capture_monitor = Some(CaptureMonitor {
            device_name: r"\\.\DISPLAY2".into(),
            bounds: DRect { x: -1920, y: 0, width: 1920, height: 1080 },
        });
        let saved = serde_json::to_value(&task).unwrap();
        assert_eq!(saved["CaptureMonitor"], serde_json::json!({ "DeviceName": r"\\.\DISPLAY2", "Bounds": "-1920, 0, 1920, 1080" }));
        assert_eq!(serde_json::from_value::<TaskSettings>(saved).unwrap().capture_monitor, task.capture_monitor);
    }

    #[test]
    fn a_hotkey_keeps_its_monitor_with_default_and_with_its_own_capture_settings() {
        let monitor = |name: &str| Some(CaptureMonitor { device_name: name.into(), bounds: DRect::default() });
        let defaults = TaskSettings { capture_monitor: monitor("default"), ..Default::default() };
        let mut task = TaskSettings { capture_monitor: monitor("chosen"), ..TaskSettings::for_job(HotkeyType::SpecificMonitor) };
        // Choosing a monitor overrides no settings: the hotkey still follows the defaults.
        assert!(task.is_using_default_settings());
        assert_eq!(task.resolved(&defaults).capture_monitor, monitor("chosen"));
        task.use_default_capture_settings = false;
        assert_eq!(task.resolved(&defaults).capture_monitor, monitor("chosen"));
        // None chosen is the primary monitor, whatever the defaults hold.
        assert_eq!(TaskSettings::for_job(HotkeyType::SpecificMonitor).resolved(&defaults).capture_monitor, None);
    }

    #[test]
    fn tools_settings_defaults_paths_unknown_preservation_and_override() {
        let mut defaults = TaskSettings::default();
        let tools = defaults.tools();
        assert_eq!(tools.screen_color_picker_options.format, "$HEX");
        assert_eq!(tools.screen_color_picker_options.format_ctrl, "$r255, $g255, $b255");
        assert_eq!(tools.screen_color_picker_options.info_text, "#$HEX");
        assert!(tools.screen_color_picker_options.show_magnifier);
        assert!(tools.image_editor_options.remember_window_state);
        assert!(!tools.image_editor_options.auto_size_window);
        assert_eq!(defaults.get_path("ToolsSettings.ScreenColorPickerOptions.Format"), Value::String("$HEX".into()));
        assert_eq!(defaults.get_path("ToolsSettings.ImageEditorOptions.CanvasFillColorHex"), Value::String("#00000000".into()));

        defaults.set_path("ToolsSettings.ScreenColorPickerOptions.Format", Value::String("$r, $g, $b".into()));
        defaults.set_path("ToolsSettings.ScreenColorPickerOptions.ShowMagnifier", Value::Bool(false));
        defaults.set_path("ToolsSettings.ImageEditorOptions.QuickCrop", Value::Bool(false));
        defaults.set_path("ToolsSettings.ImageEditorOptions.CanvasFillColorHex", Value::String("#FF112233".into()));
        assert_eq!(defaults.tools().screen_color_picker_options.format, "$r, $g, $b");
        assert!(!defaults.tools().screen_color_picker_options.show_magnifier);
        assert!(!defaults.image_editor_options().quick_crop);
        assert_eq!(defaults.image_editor_options().canvas_fill_color.to_hex_argb(), "#FF112233");

        assert!(tools.color_picker_options.recent_colors_selected);
        let mh = tools.mouse_highlighter_options.clone();
        assert_eq!((mh.mode, mh.radius, mh.ripple_size, mh.primary_color.0), (MouseHighlightMode::Ripple, 20, 60, sharex_annotate::Rgba8::argb(0xA636A9E1)));
        let read: TaskSettingsTools = serde_json::from_str(
            r#"{"MouseHighlighterOptions":{"AutoActivate":true,"Mode":"Circle","PrimaryColor":"200, 1, 2, 3","AlwaysColor":"Transparent","Radius":33}}"#,
        )
        .unwrap();
        let mh = read.mouse_highlighter_options;
        assert!(mh.auto_activate && mh.mode == MouseHighlightMode::Circle && mh.radius == 33);
        assert_eq!(mh.primary_color.0, sharex_annotate::Rgba8::argb(0xC8010203));
        assert_eq!(mh.always_color.0.a, 0);
        assert!(tools.borderless_window_settings.remember_window_title);
        let bw: TaskSettingsTools = serde_json::from_str(r#"{"BorderlessWindowSettings":{"RememberWindowTitle":false,"WindowTitle":"Notepad","ExcludeTaskbarArea":true}}"#).unwrap();
        let bw = bw.borderless_window_settings;
        assert!(!bw.remember_window_title && bw.exclude_taskbar_area && bw.window_title == "Notepad");
        let standard: TaskSettingsTools = serde_json::from_str(r#"{"ColorPickerOptions":{"RecentColorsSelected":false}}"#).unwrap();
        assert!(!standard.color_picker_options.recent_colors_selected);
        assert_eq!(serde_json::to_value(&standard).unwrap()["ColorPickerOptions"]["RecentColorsSelected"], Value::Bool(false));
        // Null string properties in ScreenColorPickerOptions deserialize cleanly instead of failing.
        let null_picker: ScreenColorPickerOptions = serde_json::from_str(
            r#"{"Format": null, "FormatCtrl": null, "InfoText": null, "ShowMagnifier": false}"#,
        )
        .unwrap();
        assert_eq!(null_picker.format, "");
        assert_eq!(null_picker.format_ctrl, "");
        assert_eq!(null_picker.info_text, "");
        assert!(!null_picker.show_magnifier);

        // Unknown fields in ToolsSettings and null sub-objects are preserved / handled cleanly.
        let json = r#"{
            "ScreenColorPickerOptions": null,
            "ImageEditorOptions": null,
            "IndexerSettings": { "MaxDepth": 3 }
        }"#;
        let parsed_tools: TaskSettingsTools = serde_json::from_str(json).unwrap();
        assert_eq!(parsed_tools.screen_color_picker_options, ScreenColorPickerOptions::default());
        assert_eq!(parsed_tools.image_editor_options, sharex_annotate::EditorOptions::default());
        assert_eq!(parsed_tools.other["IndexerSettings"]["MaxDepth"], 3);

        // UseDefaultToolsSettings resolution and cleanup on a hotkey task.
        let mut hotkey = TaskSettings::for_job(HotkeyType::RectangleRegion);
        assert!(hotkey.use_default_tools_settings);
        assert!(hotkey.tools_settings.is_none());
        let resolved = hotkey.resolved(&defaults);
        assert_eq!(resolved.tools().screen_color_picker_options.format, "$r, $g, $b");
        assert!(!resolved.image_editor_options().quick_crop);

        // Overriding ToolsSettings copies defaults via ensure_section.
        hotkey.set_path("UseDefaultToolsSettings", Value::Bool(false));
        hotkey.ensure_section("ToolsSettings", &defaults);
        assert!(hotkey.tools_settings.is_some());
        hotkey.set_path("ToolsSettings.ScreenColorPickerOptions.Format", Value::String("$rgb".into()));
        assert_eq!(hotkey.resolved(&defaults).tools().screen_color_picker_options.format, "$rgb");

        // Switching back to UseDefaultToolsSettings drops ToolsSettings on cleanup.
        hotkey.set_path("UseDefaultToolsSettings", Value::Bool(true));
        hotkey.cleanup();
        assert!(hotkey.tools_settings.is_none());
        assert_eq!(hotkey.resolved(&defaults).tools().screen_color_picker_options.format, "$r, $g, $b");
    }
    #[test]
    fn pin_to_screen_options_read_and_write_sharex_json() {
        let defaults = PinToScreenOptions::default();
        assert_eq!(defaults.placement, ContentAlignment::BottomRight);
        assert_eq!(defaults.border_color.0, sharex_annotate::Rgba8::rgb(0x6495ED));
        assert_eq!(defaults.minimize_size, DSize { width: 100, height: 100 });

        // As ShareX writes them: named colors, "w, h" sizes and enum names.
        let json = r#"{ "InitialScale": 150, "Placement": "TopCenter", "BackgroundColor": "White",
            "BorderColor": "CornflowerBlue", "MinimizeSize": "120, 80", "Shadow": false }"#;
        let o: PinToScreenOptions = serde_json::from_str(json).unwrap();
        assert_eq!(o.initial_scale, 150);
        assert_eq!(o.placement, ContentAlignment::TopCenter);
        assert_eq!(o.background_color.0, sharex_annotate::Rgba8::WHITE);
        assert_eq!(o.border_color.0, sharex_annotate::Rgba8::rgb(0x6495ED));
        assert_eq!(o.minimize_size, DSize { width: 120, height: 80 });
        assert!(!o.shadow);
        assert_eq!(o.scale_step, 10);
        let written = serde_json::to_value(&o).unwrap();
        assert_eq!(written["BorderColor"], "100, 149, 237");
        assert_eq!(written["MinimizeSize"], "120, 80");
        assert_eq!(serde_json::from_value::<PinToScreenOptions>(written).unwrap(), o);
    }

    #[test]
    fn image_combiner_options_read_and_write_sharex_json() {
        let defaults = ImageCombinerOptions::default();
        assert_eq!(defaults.orientation, ImageCombinerOrientation::Vertical);
        assert!(defaults.auto_fill_background);
        let json = r#"{ "Orientation": "Horizontal", "Alignment": "Center", "Space": 8, "WrapAfter": 3,
            "AutoFillBackground": false }"#;
        let o: ImageCombinerOptions = serde_json::from_str(json).unwrap();
        assert_eq!(o.orientation, ImageCombinerOrientation::Horizontal);
        assert_eq!(o.alignment, ImageCombinerAlignment::Center);
        assert_eq!((o.space, o.wrap_after, o.auto_fill_background), (8, 3, false));
        let written = serde_json::to_value(&o).unwrap();
        assert_eq!(written["Alignment"], "Center");
        assert_eq!(serde_json::from_value::<ImageCombinerOptions>(written).unwrap(), o);
        let tools: TaskSettingsTools = serde_json::from_str(r#"{ "ImageCombinerOptions": null }"#).unwrap();
        assert_eq!(tools.image_combiner_options, defaults);
    }

    #[test]
    fn region_capture_show_fps_reads_and_writes_the_sharex_key() {
        assert!(!RegionCaptureOptions::default().show_fps);
        let rc: RegionCaptureOptions = serde_json::from_value(serde_json::json!({ "ShowFPS": true })).unwrap();
        assert!(rc.show_fps);
        assert!(!rc.other.contains_key("ShowFPS"));
        assert_eq!(serde_json::to_value(&rc).unwrap()["ShowFPS"], true);
    }

    #[test]
    fn scrolling_capture_options_read_and_write_sharex_json() {
        let d = ScrollingCaptureOptions::default();
        assert_eq!((d.start_delay, d.scroll_delay, d.scroll_amount), (300, 300, 2));
        assert_eq!(d.scroll_method, ScrollMethod::MouseWheel);
        assert!(d.auto_ignore_bottom_edge && d.show_region && !d.auto_upload && !d.auto_scroll_top);
        let cap: TaskSettingsCapture = serde_json::from_value(serde_json::json!({
            "ScrollingCaptureOptions": { "StartDelay": 800, "AutoScrollTop": true, "ScrollMethod": "PageDown", "ScrollAmount": 4, "ShowRegion": false, "Extra": 1 }
        }))
        .unwrap();
        let o = &cap.scrolling_capture_options;
        assert_eq!((o.start_delay, o.scroll_amount, o.scroll_method), (800, 4, ScrollMethod::PageDown));
        assert!(o.auto_scroll_top && !o.show_region);
        let back = serde_json::to_value(&cap).unwrap();
        assert_eq!(back["ScrollingCaptureOptions"]["ScrollMethod"], "PageDown");
        assert_eq!(back["ScrollingCaptureOptions"]["Extra"], 1);
        let null: TaskSettingsCapture = serde_json::from_value(serde_json::json!({ "ScrollingCaptureOptions": null })).unwrap();
        assert_eq!(null.scrolling_capture_options, ScrollingCaptureOptions::default());
    }

    #[test]
    fn screen_record_settings_and_ffmpeg_options_round_trip() {
        let cap = TaskSettingsCapture::default();
        assert!(cap.screen_record_use_native);
        assert!(cap.screen_record_show_bar);
        assert!(cap.screen_record_system_audio);
        assert_eq!(cap.screen_record_system_audio_gain, 1.0);
        assert!(!cap.screen_record_microphone);
        assert_eq!(cap.screen_record_microphone_gain, 1.0);
        assert!(!cap.screen_record_camera);
        assert_eq!(cap.screen_record_camera_resolution, CameraCaptureResolution::Size1280x720);
        assert_eq!(cap.screen_record_camera_fps, 30);
        assert_eq!(cap.screen_record_camera_position, CameraOverlayPosition::BottomRight);
        assert_eq!(cap.screen_record_camera_shape, CameraOverlayShape::Rectangle);
        assert_eq!(cap.screen_record_camera_width_percent, 20);
        assert_eq!(cap.screen_record_camera_margin, 20);
        assert!(cap.screen_record_require_hardware_encoder);
        assert_eq!(cap.screen_record_video_bitrate, 10000);
        assert_eq!(cap.screen_record_video_encoder, ScreenRecordVideoEncoder::Automatic);
        assert_eq!(cap.screen_record_video_preset, FFmpegPreset::veryfast);
        assert_eq!(cap.screen_record_video_crf, 28);
        assert_ne!(cap.screen_record_video_bitrate, cap.ffmpeg_options.x264_bitrate);
        assert!(!cap.screen_record_hdr_tone_mapping);
        assert_eq!(cap.screen_record_fps, 30);
        assert_eq!(cap.gif_fps, 15);
        assert!(cap.screen_record_show_cursor);
        assert!(!cap.screen_record_mouse_highlighter);
        assert!(cap.screen_record_show_timer);
        assert!(!cap.screen_record_show_button_labels);
        assert!(!cap.screen_record_start_delay_enabled);
        assert_eq!(cap.screen_record_start_delay, 3.0);
        assert!(!cap.screen_record_fixed_duration);
        assert_eq!(cap.screen_record_duration, 3.0);
        assert!(!cap.screen_record_two_pass_encoding);
        assert!(!cap.screen_record_ask_confirmation_on_abort);

        let val = serde_json::to_value(&cap).unwrap();
        assert_eq!(val["ScreenRecordCameraFPS"], 30);
        // Rust-only built-in encoder settings stay omitted at defaults so C# configs round-trip cleanly.
        assert!(val.get("ScreenRecordVideoEncoder").is_none());
        assert!(val.get("ScreenRecordVideoPreset").is_none());
        assert!(val.get("ScreenRecordVideoCRF").is_none());
        assert_eq!(val["ScreenRecordHDRToneMapping"], false);
        assert_eq!(val["FFmpegOptions"]["OverrideCLIPath"], false);
        assert_eq!(val["FFmpegOptions"]["CLIPath"], "");
        assert_eq!(val["FFmpegOptions"]["VideoSource"], "gdigrab");
        assert_eq!(val["FFmpegOptions"]["VideoCodec"], "libx264");
        assert_eq!(val["FFmpegOptions"]["AudioCodec"], "libvoaacenc");
        assert_eq!(val["FFmpegOptions"]["x264_Preset"], "ultrafast");
        assert_eq!(val["FFmpegOptions"]["x264_CRF"], 28);
        assert_eq!(val["FFmpegOptions"]["x264_Use_Bitrate"], false);
        assert_eq!(val["FFmpegOptions"]["x264_Bitrate"], 3000);
        assert_eq!(val["FFmpegOptions"]["VPx_Bitrate"], 3000);
        assert_eq!(val["FFmpegOptions"]["XviD_QScale"], 10);
        assert_eq!(val["FFmpegOptions"]["NVENC_Preset"], "p4");
        assert_eq!(val["FFmpegOptions"]["NVENC_Tune"], "ll");
        assert_eq!(val["FFmpegOptions"]["NVENC_Bitrate"], 3000);
        assert_eq!(val["FFmpegOptions"]["GIFStatsMode"], "full");
        assert_eq!(val["FFmpegOptions"]["GIFDither"], "sierra2_4a");
        assert_eq!(val["FFmpegOptions"]["GIFBayerScale"], 2);
        assert_eq!(val["FFmpegOptions"]["AMF_Usage"], "lowlatency");
        assert_eq!(val["FFmpegOptions"]["AMF_Quality"], "speed");
        assert_eq!(val["FFmpegOptions"]["AMF_Bitrate"], 3000);
        assert_eq!(val["FFmpegOptions"]["QSV_Preset"], "fast");
        assert_eq!(val["FFmpegOptions"]["QSV_Bitrate"], 3000);
        assert_eq!(val["FFmpegOptions"]["AAC_Bitrate"], 128);
        assert_eq!(val["FFmpegOptions"]["Opus_Bitrate"], 128);
        assert_eq!(val["FFmpegOptions"]["Vorbis_QScale"], 3);
        assert_eq!(val["FFmpegOptions"]["MP3_QScale"], 4);

        // FFmpegOptions helpers and unknown field preservation.
        let mut ff: FFmpegOptions = serde_json::from_str(
            r#"{"VideoSource":"GDI grab","AudioSource":"None","VideoCodec":"libvpx_vp9","FutureKey":123}"#,
        )
        .unwrap();
        ff.fix_sources();
        assert_eq!(ff.video_source, "gdigrab");
        assert_eq!(ff.audio_source, "");
        assert_eq!(ff.extension(), "webm");
        assert!(ff.is_source_selected());
        assert!(!ff.is_animated_image());
        assert!(ff.is_even_size_required());
        assert_eq!(serde_json::to_value(&ff).unwrap()["FutureKey"], 123);

        ff.video_codec = FFmpegVideoCodec::gif;
        ff.audio_source = "virtual-audio-capturer".into();
        assert_eq!(ff.extension(), "gif");
        assert!(ff.is_animated_image());
        assert!(!ff.is_even_size_required());
        assert!(!ff.is_audio_source_selected());

        ff.video_source.clear();
        ff.audio_codec = FFmpegAudioCodec::libopus;
        assert_eq!(ff.extension(), "opus");
        assert!(ff.is_audio_source_selected());

        // ApplicationConfig.ScreenRecordRegion round-trips as "x, y, w, h".
        let cfg: crate::settings::ApplicationConfig =
            serde_json::from_str(r#"{"ScreenRecordRegion":"100, 200, 1280, 720"}"#).unwrap();
        assert_eq!(
            cfg.screen_record_region,
            DRect { x: 100, y: 200, width: 1280, height: 720 }
        );
        assert_eq!(serde_json::to_value(&cfg).unwrap()["ScreenRecordRegion"], "100, 200, 1280, 720");
    }

    #[test]
    fn screen_record_encoder_settings_preserve_csharp_compatibility() {
        // An existing C# config omits the new built-in encoder fields and must load cleanly with safe defaults.
        let legacy_json = r#"{
            "ScreenRecordUseNative": true,
            "ScreenRecordVideoBitrate": 12000,
            "ScreenRecordRequireHardwareEncoder": true,
            "FFmpegOptions": {
                "VideoCodec": "libx265",
                "x264_Preset": "slow",
                "x264_CRF": 20,
                "x264_Bitrate": 4500
            }
        }"#;
        let legacy: TaskSettingsCapture = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(legacy.screen_record_video_encoder, ScreenRecordVideoEncoder::Automatic);
        assert_eq!(legacy.screen_record_video_preset, FFmpegPreset::veryfast);
        assert_eq!(legacy.screen_record_video_crf, 28);
        assert_eq!(legacy.screen_record_video_bitrate, 12_000);
        assert_eq!(legacy.ffmpeg_options.video_codec, FFmpegVideoCodec::libx265);
        assert_eq!(legacy.ffmpeg_options.x264_preset, FFmpegPreset::slow);
        assert_eq!(legacy.ffmpeg_options.x264_crf, 20);
        assert_eq!(legacy.ffmpeg_options.x264_bitrate, 4500);

        // Changing only the encoder omits defaulted preset/CRF and reloads them back at their defaults.
        let encoder_only = TaskSettingsCapture {
            screen_record_video_encoder: ScreenRecordVideoEncoder::FFmpegX264,
            ..TaskSettingsCapture::default()
        };
        let encoder_only_json = serde_json::to_value(&encoder_only).unwrap();
        assert_eq!(encoder_only_json["ScreenRecordVideoEncoder"], "FFmpegX264");
        assert!(encoder_only_json.get("ScreenRecordVideoPreset").is_none());
        assert!(encoder_only_json.get("ScreenRecordVideoCRF").is_none());
        let encoder_only_reloaded: TaskSettingsCapture =
            serde_json::from_value(encoder_only_json).unwrap();
        assert_eq!(encoder_only_reloaded.screen_record_video_encoder, ScreenRecordVideoEncoder::FFmpegX264);
        assert_eq!(encoder_only_reloaded.screen_record_video_preset, FFmpegPreset::veryfast);
        assert_eq!(encoder_only_reloaded.screen_record_video_crf, 28);

        // Saving custom built-in encoder settings leaves FFmpegOptions intact and keeps bitrates separate.
        let mut custom = legacy;
        custom.screen_record_video_encoder = ScreenRecordVideoEncoder::FFmpegX264;
        custom.screen_record_video_preset = FFmpegPreset::faster;
        custom.screen_record_video_crf = 19;
        let saved = serde_json::to_string(&custom).unwrap();
        let reloaded: TaskSettingsCapture = serde_json::from_str(&saved).unwrap();
        assert_eq!(reloaded.screen_record_video_encoder, ScreenRecordVideoEncoder::FFmpegX264);
        assert_eq!(reloaded.screen_record_video_preset, FFmpegPreset::faster);
        assert_eq!(reloaded.screen_record_video_crf, 19);
        assert_eq!(reloaded.screen_record_video_bitrate, 12_000);
        assert_eq!(reloaded.ffmpeg_options.video_codec, FFmpegVideoCodec::libx265);
        assert_eq!(reloaded.ffmpeg_options.x264_preset, FFmpegPreset::slow);
        assert_eq!(reloaded.ffmpeg_options.x264_crf, 20);
        assert_eq!(reloaded.ffmpeg_options.x264_bitrate, 4500);

        let value: Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(value["ScreenRecordVideoEncoder"], "FFmpegX264");
        assert_eq!(value["ScreenRecordVideoPreset"], "faster");
        assert_eq!(value["ScreenRecordVideoCRF"], 19);

        // Explicit X265 also round-trips and never turns on audio or camera inputs.
        let mut x265 = TaskSettingsCapture {
            screen_record_system_audio: false,
            screen_record_microphone: false,
            screen_record_camera: false,
            screen_record_video_encoder: ScreenRecordVideoEncoder::FFmpegX265,
            screen_record_video_preset: FFmpegPreset::medium,
            screen_record_video_crf: 24,
            ..TaskSettingsCapture::default()
        };
        let round: TaskSettingsCapture =
            serde_json::from_str(&serde_json::to_string(&x265).unwrap()).unwrap();
        assert_eq!(round.screen_record_video_encoder, ScreenRecordVideoEncoder::FFmpegX265);
        assert_eq!(round.screen_record_video_preset, FFmpegPreset::medium);
        assert_eq!(round.screen_record_video_crf, 24);
        assert!(!round.screen_record_system_audio);
        assert!(!round.screen_record_microphone);
        assert!(!round.screen_record_camera);
        x265.screen_record_video_encoder = ScreenRecordVideoEncoder::Automatic;
        assert_eq!(x265.screen_record_video_encoder, ScreenRecordVideoEncoder::Automatic);
    }

    #[test]
    fn ocr_options_read_the_csharp_json_and_refresh_default_links() {
        let defaults = OcrOptions::default();
        assert!(defaults.separate_paragraphs && !defaults.single_line && !defaults.silent);
        assert_eq!(defaults.service_links.len(), 6);
        assert_eq!(defaults.service_links[1].url, "https://www.google.com/search?q={0}");

        let json = r#"{"OCROptions":{"SingleLine":true,"Silent":true,"ServiceLinks":[{"Name":"Mine","Url":"https://example.com/?q={0}"}],"SelectedServiceLink":0,"WindowState":{"Location":"10, 20","Size":"900, 600","IsMaximized":true},"ResultPanelWidth":380.0}}"#;
        let capture: TaskSettingsCapture = serde_json::from_str(json).unwrap();
        let ocr = &capture.ocr_options;
        assert!(ocr.single_line && ocr.silent && ocr.separate_paragraphs);
        assert_eq!(ocr.service_links, [OcrServiceLink::new("Mine", "https://example.com/?q={0}")]);
        assert!(ocr.window_state.is_maximized);
        assert_eq!(ocr.result_panel_width, 380.0);
        let saved = serde_json::to_value(&capture).unwrap();
        assert_eq!(saved["OCROptions"]["ServiceLinks"][0]["Url"], "https://example.com/?q={0}");

        // A custom link keeps the list; a list of default names only (or an empty one) is replaced.
        let mut custom = ocr.clone();
        custom.refresh_default_service_links();
        assert_eq!(custom.service_links.len(), 1);
        let mut renamed = OcrOptions { service_links: vec![defaults.service_links[3].clone()], ..OcrOptions::default() };
        renamed.refresh_default_service_links();
        assert_eq!(renamed.service_links, defaults.service_links);
        let null_links: TaskSettingsCapture = serde_json::from_str(r#"{"OCROptions":null}"#).unwrap();
        assert_eq!(null_links.ocr_options, OcrOptions::default());
    }

    #[test]
    fn ai_options_debug_redacts_api_keys() {
        let opts = AIOptions {
            openai_api_key: "sk-openai-secret".into(),
            gemini_api_key: "AIza-gemini-secret".into(),
            openrouter_api_key: "sk-or-secret".into(),
            ..AIOptions::default()
        };
        let dbg = format!("{opts:?}");
        assert!(dbg.contains("gpt-6.1-terra"));
        for secret in ["sk-openai-secret", "AIza-gemini-secret", "sk-or-secret"] {
            assert!(!dbg.contains(secret), "leaked {secret} in {dbg}");
        }
    }
}
