//! The enums of `ShareX/Enums.cs`, in the same order so numeric values match.

use crate::{flags_enum, named_enum};

named_enum! {
    pub enum UpdateChannel { Release, PreRelease }
}

named_enum! {
    pub enum SupportedLanguage {
        Automatic, Arabic, Czech, Danish, Dutch, English, French, German, Hebrew, Hindi, Hungarian, Indonesian,
        Italian, Japanese, Korean, MexicanSpanish, Persian, Polish, Portuguese, PortugueseBrazil, Romanian,
        Russian, SimplifiedChinese, Spanish, Swedish, Thai, TraditionalChinese, Turkish, Ukrainian, Vietnamese,
    }
}

named_enum! {
    pub enum TaskJob { Job, DataUpload, FileUpload, TextUpload, ShortenURL, ShareURL, Download, DownloadUpload }
}

named_enum! {
    pub enum TaskStatus { InQueue, Preparing, Working, Stopping, Stopped, Failed, Completed, History }
}

flags_enum! {
    /// What happens after a capture (`AfterCaptureTasks`).
    pub struct AfterCaptureTasks {
        ShowQuickTaskMenu = 0,
        ShowAfterCaptureWindow = 1,
        BeautifyImage = 2,
        AddImageEffects = 3,
        AnnotateImage = 4,
        OpenInPhotoEditor = 5,
        CopyImageToClipboard = 6,
        PinToScreen = 7,
        SendImageToPrinter = 8,
        SaveImageToFile = 9,
        SaveImageToFileWithDialog = 10,
        SaveThumbnailImageToFile = 11,
        PerformActions = 12,
        CopyFileToClipboard = 13,
        CopyFilePathToClipboard = 14,
        CopyFolderPathToClipboard = 15,
        ShowInExplorer = 16,
        AnalyzeImage = 17,
        ScanQRCode = 18,
        DoOCR = 19,
        ShowBeforeUploadWindow = 20,
        UploadImageToHost = 21,
        DeleteFile = 22,
    }
}

flags_enum! {
    /// What happens after an upload (`AfterUploadTasks`).
    pub struct AfterUploadTasks {
        ShowAfterUploadWindow = 0,
        UseURLShortener = 1,
        ShareURL = 2,
        CopyURLToClipboard = 3,
        OpenURL = 4,
        ShowQRCode = 5,
    }
}

named_enum! {
    pub enum ScreenRecordStartMethod { Region, ActiveWindow, CustomRegion, LastRegion }
}

/// Categories of [`HotkeyType`] (`EnumExtensions.HotkeyType_Category_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyCategory {
    None,
    Upload,
    ScreenCapture,
    ScreenRecord,
    Tools,
    Other,
}

named_enum! {
    /// The jobs a hotkey, workflow, tray click or toolbar button runs (`HotkeyType`).
    pub enum HotkeyType {
        None,
        FileUpload, FolderUpload, ClipboardUpload, ClipboardUploadWithContentViewer, UploadText, UploadURL,
        DragDropUpload, ShortenURL, StopUploads,
        PrintScreen, ActiveWindow, CustomWindow, ActiveMonitor, RectangleRegion, RectangleTransparent, CustomRegion,
        LastRegion, ScrollingCapture, AutoCapture, StartAutoCapture, StopAutoCapture,
        ScreenRecorder, ScreenRecorderActiveWindow, ScreenRecorderCustomRegion, StartScreenRecorder, ScreenRecorderGIF,
        ScreenRecorderGIFActiveWindow, ScreenRecorderGIFCustomRegion, StartScreenRecorderGIF, StopScreenRecording,
        PauseScreenRecording, AbortScreenRecording,
        ColorPicker, ScreenColorPicker, Ruler, ClassicRuler, MouseHighlighter, PinToScreen, PinToScreenFromScreen,
        PinToScreenFromClipboard, PinToScreenFromFile, PinToScreenCloseAll, ImageEditor, PhotoEditor, PixelEditor,
        ImageBeautifier, ImageEffects, ImageViewer, BackgroundRemover, ImageComparer, IconConverter, ImageCombiner,
        ImageSplitter, ImageResizer, ImageConverter, ImageWatermark, ImageThumbnailer, VideoConverter, VideoTrimmer,
        VideoThumbnailer, AnalyzeImage, OCR, QRCode, QRCodeDecodeFromScreen, QRCodeScanRegion, HashCheck, Metadata,
        StripMetadata, IndexFolder, ClipboardViewer, BorderlessWindow, ActiveWindowBorderless, ActiveWindowTopMost,
        InspectWindow, NetworkMonitor, MonitorTest,
        DisableHotkeys, OpenMainWindow, OpenScreenshotsFolder, OpenHistory, OpenImageHistory, ToggleActionsToolbar,
        ToggleTrayMenu, ExitShareX,
        AnimatedGifTrimmer,
        // Only in the Rust app.
        VideoEditor, AudioEditor, SpecificMonitor,
    }
}

impl HotkeyType {
    pub fn category(self) -> HotkeyCategory {
        use HotkeyType::*;
        match self {
            None => HotkeyCategory::None,
            FileUpload
            | FolderUpload
            | ClipboardUpload
            | ClipboardUploadWithContentViewer
            | UploadText
            | UploadURL
            | DragDropUpload
            | ShortenURL
            | StopUploads => HotkeyCategory::Upload,
            PrintScreen | ActiveWindow | CustomWindow | ActiveMonitor | SpecificMonitor | RectangleRegion
            | RectangleTransparent | CustomRegion | LastRegion | ScrollingCapture | AutoCapture
            | StartAutoCapture | StopAutoCapture => HotkeyCategory::ScreenCapture,
            ScreenRecorder
            | ScreenRecorderActiveWindow
            | ScreenRecorderCustomRegion
            | StartScreenRecorder
            | ScreenRecorderGIF
            | ScreenRecorderGIFActiveWindow
            | ScreenRecorderGIFCustomRegion
            | StartScreenRecorderGIF
            | StopScreenRecording
            | PauseScreenRecording
            | AbortScreenRecording => HotkeyCategory::ScreenRecord,
            DisableHotkeys
            | OpenMainWindow
            | OpenScreenshotsFolder
            | OpenHistory
            | OpenImageHistory
            | ToggleActionsToolbar
            | ToggleTrayMenu
            | ExitShareX => HotkeyCategory::Other,
            _ => HotkeyCategory::Tools,
        }
    }
}

named_enum! {
    pub enum ToastClickAction {
        CloseNotification, AnnotateImage, CopyImageToClipboard, CopyFile, CopyFilePath, CopyUrl, OpenFile,
        OpenFolder, OpenUrl, Upload, PinToScreen, DeleteFile,
    }
}

named_enum! {
    pub enum ToastWindowMonitor { ActiveMonitor, PrimaryMonitor, SpecificMonitor }
}

named_enum! {
    pub enum ThumbnailViewClickAction { Default, Select, OpenImageViewer, OpenFile, OpenFolder, OpenURL, EditImage }
}

named_enum! {
    pub enum FileExistAction { Ask, Overwrite, UniqueName, Cancel }
}

named_enum! {
    pub enum ThumbnailTitleLocation { Top, Bottom }
}

named_enum! {
    pub enum ImagePreviewVisibility { Show, Hide, Automatic }
}

named_enum! {
    pub enum ImagePreviewLocation { Side, Bottom }
}

named_enum! {
    pub enum TaskViewMode { ListView, ThumbnailView }
}

named_enum! {
    pub enum NotificationSound { Capture, TaskCompleted, ActionCompleted, Error }
}

named_enum! {
    /// `ImageContentAlignment` (HelpersLib), used for toast and drop window placement.
    pub enum ContentAlignment { TopLeft, TopCenter, TopRight, MiddleLeft, MiddleCenter, MiddleRight, BottomLeft, BottomCenter, BottomRight }
}

named_enum! {
    /// `EImageFormat` (HelpersLib).
    pub enum ImageFormat { PNG, JPEG, WEBP, GIF, BMP }
}

named_enum! {
    /// `PNGBitDepth` (HelpersLib).
    pub enum PNGBitDepth { Default, Automatic, Bit32, Bit24 }
}

named_enum! {
    /// `BMPBitDepth` (HelpersLib).
    pub enum BMPBitDepth { Automatic, Bit32, Bit24 }
}

named_enum! {
    /// `GIFQuality` (HelpersLib).
    pub enum GIFQuality { Default, Bit8, Bit4, Grayscale, Adaptive }
}

/// `SKPngEncoderFilterFlags` (SkiaSharp): a `[Flags]` enum over `int` (`NoFilters = 0`, `None = 8`, `Sub = 16`,
/// `Up = 32`, `Avg = 64`, `Paeth = 128`, `AllFilters = 248`). Json.NET's `StringEnumConverter` writes it by name,
/// and a combination as its names joined by `", "` in ascending value order (`"Avg, Paeth"`), so the bits are kept
/// as they are read: a hand-edited combination, `NoFilters` or a number with other bits saves back as C# writes it.
/// The C# UI offers the single values only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SKPngEncoderFilterFlags(i32);

#[allow(non_upper_case_globals)]
impl SKPngEncoderFilterFlags {
    pub const NoFilters: Self = Self(0);
    pub const None: Self = Self(8);
    pub const Sub: Self = Self(16);
    pub const Up: Self = Self(32);
    pub const Avg: Self = Self(64);
    pub const Paeth: Self = Self(128);
    pub const AllFilters: Self = Self(248);

    /// The defined names in ascending value order, as .NET sorts an enum's values.
    const NAMES: [(i32, &'static str); 7] = [
        (0, "NoFilters"),
        (8, "None"),
        (16, "Sub"),
        (32, "Up"),
        (64, "Avg"),
        (128, "Paeth"),
        (248, "AllFilters"),
    ];

    /// The flags with these bits, defined or not (`Enum.ToObject`).
    pub const fn from_bits(bits: i32) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> i32 {
        self.0
    }

    /// The text Json.NET writes for the value (`EnumUtils.TryToString`): a defined name, else the names whose bits
    /// make it up, highest first taken and written in ascending order joined by `", "`; `None` when the bits don't
    /// add up to names, where Json.NET writes the number instead.
    pub fn name(self) -> Option<String> {
        if let Some((_, name)) = Self::NAMES.iter().find(|(v, _)| *v == self.0) {
            return Some((*name).to_string());
        }
        // `InternalFlagsFormat`, over the value as `ulong`.
        let mut rest = self.0 as i64 as u64;
        let mut names = Vec::new();
        for (value, name) in Self::NAMES.iter().rev() {
            let value = *value as u64;
            if value != 0 && rest & value == value {
                rest -= value;
                names.push(*name);
            }
        }
        if rest != 0 {
            return None;
        }
        names.reverse();
        Some(names.join(", "))
    }

    /// Reads the text as Json.NET's `EnumUtils.ParseEnum` does: a number (`"80"`), or names separated by commas,
    /// each trimmed and matched ignoring case, their bits combined. `None` where Json.NET throws (an unknown or
    /// empty name, an empty text).
    pub fn parse(text: &str) -> Option<Self> {
        let find = |name: &str| Self::NAMES.iter().find(|(_, n)| n.eq_ignore_ascii_case(name)).map(|(v, _)| *v);
        if let Some(v) = find(text) {
            return Some(Self(v));
        }
        let trimmed = text.trim();
        if trimmed.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '+')
            && let Ok(bits) = trimmed.parse::<i32>()
        {
            return Some(Self(bits));
        }
        if trimmed.is_empty() {
            return None;
        }
        let mut bits = 0;
        for part in trimmed.split(',') {
            bits |= find(part.trim())?;
        }
        Some(Self(bits))
    }

    /// One of the single filters C#'s encoder takes as it is (`TaskHelpers.GetPNGEncoderOptions`); every other value,
    /// a combination or `NoFilters` included, encodes as `AllFilters`.
    pub fn single_filter(self) -> Option<Self> {
        [Self::None, Self::Sub, Self::Up, Self::Avg, Self::Paeth].into_iter().find(|f| *f == self)
    }
}

impl Default for SKPngEncoderFilterFlags {
    fn default() -> Self {
        Self::AllFilters
    }
}

impl serde::Serialize for SKPngEncoderFilterFlags {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self.name() {
            Some(name) => s.serialize_str(&name),
            None => s.serialize_i32(self.0),
        }
    }
}

impl<'de> serde::Deserialize<'de> for SKPngEncoderFilterFlags {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = serde_json::Value::deserialize(d)?;
        // Where Json.NET would throw, the field takes its default.
        Ok(match v {
            serde_json::Value::String(s) => Self::parse(&s).unwrap_or_default(),
            // Json.NET takes an integer outside `int`'s range but within `long`'s by its low 32 bits; a larger one
            // fails to convert and keeps the default.
            serde_json::Value::Number(n) => n.as_i64().map(|n| Self(n as i32)).unwrap_or_default(),
            _ => Self::default(),
        })
    }
}

named_enum! {
    /// `SKJpegEncoderDownsample` (SkiaSharp).
    pub enum SKJpegEncoderDownsample { Downsample420, Downsample422, Downsample444 }
}

named_enum! {
    /// `ScreenRecordOutput` (ShareX.ScreenCaptureLib).
    pub enum ScreenRecordOutput { FFmpeg, GIF }
}

named_enum! {
    /// Video encoder choice for the built-in MP4 screen recorder, each named after what encodes, as the same encoder may be
    /// reached in more than one way. New ones go at the end, as a number in the settings is an index; the list the user sees
    /// has its own order.
    pub enum ScreenRecordVideoEncoder {
        Automatic,
        FFmpegX264,
        FFmpegX265,
        MediaFoundationH264,
        MediaFoundationH265,
        FFmpegNvencH264,
        FFmpegNvencH265,
        FFmpegAmfH264,
        FFmpegAmfH265,
        FFmpegQuickSyncH264,
        FFmpegQuickSyncH265,
        FFmpegVaapiH264,
    }
}

impl ScreenRecordVideoEncoder {
    /// Whether it is set with a preset and a constant rate factor. The others have a bit rate.
    pub const fn has_constant_quality(self) -> bool {
        matches!(self, Self::FFmpegX264 | Self::FFmpegX265)
    }

    /// Whether it can end up on the graphics card or on the processor, so that the former can be required.
    pub const fn can_require_hardware(self) -> bool {
        matches!(self, Self::Automatic) || self.is_media_foundation()
    }

    /// Whether Windows' Media Foundation encodes, instead of FFmpeg.
    pub const fn is_media_foundation(self) -> bool {
        matches!(self, Self::MediaFoundationH264 | Self::MediaFoundationH265)
    }
}

named_enum! {
    /// `CameraOverlayPosition` (ShareX.ScreenRecordingLib).
    pub enum CameraOverlayPosition { TopLeft, TopRight, BottomLeft, BottomRight }
}

named_enum! {
    /// `CameraOverlayShape` (ShareX.ScreenRecordingLib).
    pub enum CameraOverlayShape { Rectangle, Circle }
}

named_enum! {
    /// `CameraCaptureResolution` (ShareX.ScreenRecordingLib).
    pub enum CameraCaptureResolution { Size640x480, Size1280x720, Size1920x1080 }
}

impl CameraCaptureResolution {
    pub fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Size640x480 => (640, 480),
            Self::Size1280x720 => (1280, 720),
            Self::Size1920x1080 => (1920, 1080),
        }
    }
}

named_enum! {
    /// `FFmpegVideoCodec` (ShareX.ScreenCaptureLib).
    #[allow(non_camel_case_types)]
    pub enum FFmpegVideoCodec {
        libx264,
        libx265,
        libvpx,
        libvpx_vp9,
        libxvid,
        h264_nvenc,
        hevc_nvenc,
        h264_amf,
        hevc_amf,
        h264_qsv,
        hevc_qsv,
        gif,
        libwebp,
        apng,
    }
}

named_enum! {
    /// `FFmpegAudioCodec` (ShareX.ScreenCaptureLib).
    #[allow(non_camel_case_types)]
    pub enum FFmpegAudioCodec { libvoaacenc, libopus, libvorbis, libmp3lame }
}

named_enum! {
    /// `FFmpegPreset` (ShareX.ScreenCaptureLib).
    #[allow(non_camel_case_types)]
    pub enum FFmpegPreset {
        ultrafast,
        superfast,
        veryfast,
        faster,
        fast,
        medium,
        slow,
        slower,
        veryslow,
        placebo,
    }
}

named_enum! {
    /// `FFmpegNVENCPreset` (ShareX.ScreenCaptureLib).
    #[allow(non_camel_case_types)]
    pub enum FFmpegNVENCPreset { p1, p2, p3, p4, p5, p6, p7 }
}

named_enum! {
    /// `FFmpegNVENCTune` (ShareX.ScreenCaptureLib).
    #[allow(non_camel_case_types)]
    pub enum FFmpegNVENCTune { hq, ll, ull, lossless }
}

named_enum! {
    /// `FFmpegAMFUsage` (ShareX.ScreenCaptureLib).
    #[allow(non_camel_case_types)]
    pub enum FFmpegAMFUsage {
        transcoding,
        ultralowlatency,
        lowlatency,
        webcam,
        high_quality,
        lowlatency_high_quality,
    }
}

named_enum! {
    /// `FFmpegAMFQuality` (ShareX.ScreenCaptureLib).
    #[allow(non_camel_case_types)]
    pub enum FFmpegAMFQuality { speed, balanced, quality }
}

named_enum! {
    /// `FFmpegQSVPreset` (ShareX.ScreenCaptureLib).
    #[allow(non_camel_case_types)]
    pub enum FFmpegQSVPreset { veryfast, faster, fast, medium, slow, slower, veryslow }
}

named_enum! {
    /// `FFmpegPaletteGenStatsMode` (ShareX.ScreenCaptureLib).
    #[allow(non_camel_case_types)]
    pub enum FFmpegPaletteGenStatsMode { full, diff, single }
}

named_enum! {
    /// `FFmpegPaletteUseDither` (ShareX.ScreenCaptureLib).
    #[allow(non_camel_case_types)]
    pub enum FFmpegPaletteUseDither {
        none,
        bayer,
        heckbert,
        floyd_steinberg,
        sierra2,
        sierra2_4a,
        sierra3,
        burkes,
        atkinson,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_round_trip() {
        let t = AfterCaptureTasks::CopyImageToClipboard | AfterCaptureTasks::SaveImageToFile;
        let json = serde_json::to_string(&t).unwrap();
        assert_eq!(json, "\"CopyImageToClipboard, SaveImageToFile\"");
        let back: AfterCaptureTasks = serde_json::from_str(&json).unwrap();
        assert_eq!(back, t);
        assert_eq!(
            serde_json::from_str::<AfterCaptureTasks>("\"None\"").unwrap(),
            AfterCaptureTasks::None
        );
    }

    #[test]
    fn lenient_names() {
        assert_eq!(
            serde_json::from_str::<HotkeyType>("\"RectangleRegion\"").unwrap(),
            HotkeyType::RectangleRegion
        );
        assert_eq!(
            serde_json::from_str::<HotkeyType>("\"Removed\"").unwrap(),
            HotkeyType::None
        );
        assert_eq!(
            serde_json::from_str::<HotkeyType>("14").unwrap(),
            HotkeyType::RectangleRegion
        );
    }

    #[test]
    fn encoder_enums_round_trip() {
        assert_eq!(PNGBitDepth::default(), PNGBitDepth::Default);
        assert_eq!(BMPBitDepth::default(), BMPBitDepth::Automatic);
        assert_eq!(GIFQuality::default(), GIFQuality::Default);
        assert_eq!(SKPngEncoderFilterFlags::default(), SKPngEncoderFilterFlags::AllFilters);
        assert_eq!(SKJpegEncoderDownsample::default(), SKJpegEncoderDownsample::Downsample420);

        for v in PNGBitDepth::ALL {
            let s = serde_json::to_string(v).unwrap();
            assert_eq!(serde_json::from_str::<PNGBitDepth>(&s).unwrap(), *v);
        }
        for v in BMPBitDepth::ALL {
            let s = serde_json::to_string(v).unwrap();
            assert_eq!(serde_json::from_str::<BMPBitDepth>(&s).unwrap(), *v);
        }
        for v in GIFQuality::ALL {
            let s = serde_json::to_string(v).unwrap();
            assert_eq!(serde_json::from_str::<GIFQuality>(&s).unwrap(), *v);
        }
        for v in SKJpegEncoderDownsample::ALL {
            let s = serde_json::to_string(v).unwrap();
            assert_eq!(serde_json::from_str::<SKJpegEncoderDownsample>(&s).unwrap(), *v);
        }
    }

    fn png_flags(json: &str) -> SKPngEncoderFilterFlags {
        serde_json::from_str(json).unwrap()
    }

    fn png_json(flags: SKPngEncoderFilterFlags) -> String {
        serde_json::to_string(&flags).unwrap()
    }

    #[test]
    fn png_filter_single_values_round_trip_by_name() {
        use SKPngEncoderFilterFlags as F;
        for (flags, name, bits) in [
            (F::NoFilters, "NoFilters", 0),
            (F::None, "None", 8),
            (F::Sub, "Sub", 16),
            (F::Up, "Up", 32),
            (F::Avg, "Avg", 64),
            (F::Paeth, "Paeth", 128),
            (F::AllFilters, "AllFilters", 248),
        ] {
            assert_eq!(flags.bits(), bits);
            assert_eq!(png_json(flags), format!("\"{name}\""));
            assert_eq!(png_flags(&format!("\"{name}\"")), flags);
            // SkiaSharp's numeric values read as the same flags, and Json.NET writes them back by name.
            assert_eq!(png_flags(&bits.to_string()), flags);
        }
        assert_eq!(F::default(), F::AllFilters);
    }

    #[test]
    fn png_filter_combinations_keep_their_flags_and_write_like_json_net() {
        use SKPngEncoderFilterFlags as F;
        // Ascending value order and ", " whatever order and spacing the file had.
        assert_eq!(png_flags("\"Avg, Paeth\""), F::from_bits(192));
        assert_eq!(png_json(F::from_bits(192)), "\"Avg, Paeth\"");
        assert_eq!(png_flags("\"Paeth,avg\""), F::from_bits(192));
        assert_eq!(png_flags("\" sub ,  UP \""), F::from_bits(48));
        assert_eq!(png_json(F::from_bits(48)), "\"Sub, Up\"");
        assert_eq!(png_json(F::from_bits(8 | 16 | 32 | 64)), "\"None, Sub, Up, Avg\"");
        // Bits that make up every filter are AllFilters, however they are written.
        assert_eq!(png_flags("\"None, Sub, Up, Avg, Paeth\""), F::AllFilters);
        assert_eq!(png_flags("\"AllFilters, Sub\""), F::AllFilters);
        // NoFilters adds nothing to a combination.
        assert_eq!(png_flags("\"NoFilters, Up\""), F::Up);
        // A number or a numeric string with the bits of a combination.
        assert_eq!(png_flags("80"), F::from_bits(80));
        assert_eq!(png_flags("\" 80 \""), F::from_bits(80));
        assert_eq!(png_json(F::from_bits(80)), "\"Sub, Avg\"");
        // Bits no name covers are written as the number, as Json.NET does.
        assert_eq!(png_flags("9"), F::from_bits(9));
        assert_eq!(png_json(F::from_bits(9)), "9");
        assert_eq!(png_json(F::from_bits(-1)), "-1");
    }

    #[test]
    fn png_filter_unknown_names_read_as_all_filters() {
        use SKPngEncoderFilterFlags as F;
        // Where Json.NET throws, the field keeps its default.
        for json in ["\"Bogus\"", "\"Avg, Bogus\"", "\"Avg,\"", "\"\"", "\"  \"", "\"1.5\"", "\"4294967296\""] {
            assert_eq!(png_flags(json), F::AllFilters, "{json}");
        }
        // A token that isn't a string or a number keeps the default too (C# fails the whole file there).
        for json in ["true", "null"] {
            assert_eq!(png_flags(json), F::AllFilters, "{json}");
        }
        // An integer outside `int`'s range but within `long`'s is cut to its low 32 bits, as Json.NET reads it.
        assert_eq!(png_flags("4294967296"), F::NoFilters);
        assert_eq!(png_flags("4294967304"), F::None);
        assert_eq!(png_flags("-2147483649"), F::from_bits(i32::MAX));
        assert_eq!(png_flags("9223372036854775807"), F::from_bits(-1));
        // Beyond `long`, Json.NET's conversion fails and the field keeps its default.
        assert_eq!(png_flags("9223372036854775816"), F::AllFilters);
        assert_eq!(png_flags("18446744073709551615"), F::AllFilters);
        assert_eq!(F::parse("Avg, Bogus"), None);
        assert_eq!(F::parse(""), None);
    }

    #[test]
    fn png_filter_encodes_single_values_only() {
        use SKPngEncoderFilterFlags as F;
        for f in [F::None, F::Sub, F::Up, F::Avg, F::Paeth] {
            assert_eq!(f.single_filter(), Some(f));
        }
        for f in [F::AllFilters, F::NoFilters, F::from_bits(192), F::from_bits(9)] {
            assert_eq!(f.single_filter(), None);
        }
    }
}
