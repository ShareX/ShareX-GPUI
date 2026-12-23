//! Cross-platform FFmpeg CLI recording runner, device discovery, segment concatenation,
//! and two-pass encoding (`ScreenRecorder.cs`, `ScreenRecordingOptions.cs`, `FFmpegCLIManager.cs`).

use crate::{
    PixelRect, RecorderBackend, RecorderCallbacks, RecordingClock, RecordingOptions,
    RecordingResult, RecordingTarget, VideoEncoderInfo,
};
use anyhow::{Context, Result, anyhow, bail};
use sharex_core::enums::{
    FFmpegAudioCodec, FFmpegPaletteGenStatsMode, FFmpegPaletteUseDither, FFmpegPreset,
    FFmpegVideoCodec,
};
use sharex_core::settings::FFmpegOptions;
use sharex_l10n::{screen_capture as sc, tr};
use sharex_session::{Os, SessionProfile, SessionType};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Platform-specific capture input family for FFmpeg recording.
///
/// Selected at run time via [`SessionProfile::detect`] (never via `cfg(target_os)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapturePlatform {
    Windows,
    MacOs,
    LinuxX11,
    LinuxWayland,
}

impl CapturePlatform {
    /// Detects the active capture platform from the current process environment.
    pub fn current() -> Self {
        Self::from_session(&SessionProfile::detect())
    }

    /// Maps a [`SessionProfile`] to its FFmpeg capture input family.
    pub fn from_session(profile: &SessionProfile) -> Self {
        match profile.os {
            Os::Windows => Self::Windows,
            Os::MacOs => Self::MacOs,
            Os::Linux | Os::Other => match profile.session_type {
                SessionType::Wayland => Self::LinuxWayland,
                SessionType::X11 => Self::LinuxX11,
                SessionType::Native | SessionType::Unknown => Self::LinuxX11,
            },
        }
    }

    /// Default video source identifier for this platform.
    pub fn default_video_source(self) -> &'static str {
        match self {
            Self::Windows => FFmpegOptions::DEVICE_GDI_GRAB,
            Self::MacOs => DEVICE_AVFOUNDATION,
            Self::LinuxX11 => DEVICE_X11_GRAB,
            Self::LinuxWayland => DEVICE_RAWVIDEO_PIPE,
        }
    }
}

/// The video source a recording on `platform` uses for the saved `video_source`.
///
/// `FFmpegOptions` defaults to `gdigrab` on every platform, as in C#, where it is the only desktop source. A built-in
/// desktop source of another platform (`gdigrab` or `ddagrab` off Windows, AVFoundation off macOS, `x11grab` or the raw
/// pipe off Linux) stands for this platform's [`CapturePlatform::default_video_source`], so a fresh or copied config
/// records the desktop instead of failing. The saved value is left as it is: a saved `gdigrab` follows the session
/// (`x11grab` on X11, the raw pipe on Wayland). Anything else (none, a source this platform offers, a device name) is
/// returned unchanged.
pub fn effective_video_source(platform: CapturePlatform, video_source: &str) -> &str {
    let lower = video_source.trim().to_ascii_lowercase();
    let windows = lower == FFmpegOptions::DEVICE_GDI_GRAB || lower == FFmpegOptions::DEVICE_DDA_GRAB;
    let mac = lower == DEVICE_AVFOUNDATION || lower.starts_with("avfoundation:");
    let linux = lower == DEVICE_X11_GRAB || lower == DEVICE_RAWVIDEO_PIPE || lower == "pipe";
    let foreign = match platform {
        CapturePlatform::Windows => mac || linux,
        CapturePlatform::MacOs => windows || linux,
        CapturePlatform::LinuxX11 | CapturePlatform::LinuxWayland => windows || mac,
    };
    if foreign { platform.default_video_source() } else { video_source }
}

/// Cross-platform capture source identifier constants extending [`FFmpegOptions`].
pub const DEVICE_X11_GRAB: &str = "x11grab";
pub const DEVICE_RAWVIDEO_PIPE: &str = "rawvideo";
pub const DEVICE_AVFOUNDATION: &str = "avfoundation";
pub const DEVICE_PULSE_DEFAULT: &str = "pulse";
pub const DEVICE_ALSA_DEFAULT: &str = "alsa:default";

/// A selectable FFmpeg video or audio capture source (`FFmpegCaptureDevice`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FfmpegCaptureDevice {
    pub value: String,
    pub title: String,
}

impl FfmpegCaptureDevice {
    pub fn new(value: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            title: title.into(),
        }
    }
}

/// Enumerated video and audio capture devices from FFmpeg.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FfmpegDevices {
    pub video_devices: Vec<FfmpegCaptureDevice>,
    pub audio_devices: Vec<FfmpegCaptureDevice>,
}

/// Returns the platform-appropriate FFmpeg executable file name (`ffmpeg.exe` on Windows, `ffmpeg` elsewhere).
pub fn ffmpeg_binary_name(os: Os) -> &'static str {
    match os {
        Os::Windows => "ffmpeg.exe",
        Os::MacOs | Os::Linux | Os::Other => "ffmpeg",
    }
}

/// Resolves the FFmpeg executable path using `sharex-core`'s default personal and application folders.
pub fn default_ffmpeg_path(ffmpeg: &FFmpegOptions) -> PathBuf {
    let personal = sharex_core::paths::default_personal_folder();
    let app = sharex_core::paths::application_folder();
    resolve_ffmpeg_path(ffmpeg, Some(&personal), Some(&app))
}

/// Cross-platform FFmpeg binary discovery:
/// 1. `CLIPath` when `override_cli_path` is enabled and non-empty (expanding folder variables).
/// 2. `Tools/ffmpeg[.exe]` (or `ffmpeg[.exe]`) inside the personal folder or application folder.
/// 3. `ffmpeg[.exe]` on `PATH`.
/// 4. Platform fallback directories from `sys::extra_ffmpeg_search_dirs` (`/opt/homebrew/bin` and
///    `/usr/local/bin` on macOS for Finder/Dock launches).
/// 5. Falls back to `ffmpeg[.exe]` so the OS can search or report a clear not-found error.
pub fn resolve_ffmpeg_path(
    ffmpeg: &FFmpegOptions,
    personal_folder: Option<&Path>,
    app_folder: Option<&Path>,
) -> PathBuf {
    let os = Os::current();
    let path_env = std::env::var_os("PATH");
    resolve_ffmpeg_path_with(
        ffmpeg,
        personal_folder,
        app_folder,
        os,
        path_env.as_deref(),
        |p| p.is_file(),
    )
}

/// Pure testable core of [`resolve_ffmpeg_path`].
pub fn resolve_ffmpeg_path_with<F>(
    ffmpeg: &FFmpegOptions,
    personal_folder: Option<&Path>,
    app_folder: Option<&Path>,
    os: Os,
    path_env: Option<&OsStr>,
    exists: F,
) -> PathBuf
where
    F: Fn(&Path) -> bool,
{
    if ffmpeg.override_cli_path && !ffmpeg.cli_path.trim().is_empty() {
        let expanded = sharex_core::paths::expand_folder_variables(ffmpeg.cli_path.trim());
        return sharex_core::paths::absolute_path(&expanded);
    }

    let bin = ffmpeg_binary_name(os);
    for base in [personal_folder, app_folder].into_iter().flatten() {
        let tools_candidate = base.join("Tools").join(bin);
        if exists(&tools_candidate) {
            return tools_candidate;
        }
        let direct_candidate = base.join(bin);
        if exists(&direct_candidate) {
            return direct_candidate;
        }
    }

    if let Some(paths) = path_env {
        for dir in std::env::split_paths(paths) {
            let candidate = dir.join(bin);
            if exists(&candidate) {
                return candidate;
            }
        }
    }

    for dir in crate::sys::extra_ffmpeg_search_dirs(os) {
        let candidate = Path::new(dir).join(bin);
        if exists(&candidate) {
            return candidate;
        }
    }

    PathBuf::from(bin)
}

/// Runs `<ffmpeg_path> -version` and returns the first output line (e.g. `ffmpeg version 7.0 ...`).
pub fn probe_ffmpeg_version(ffmpeg_path: &Path) -> Result<String> {
    let output = crate::sys::console_command(ffmpeg_path)
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .with_context(|| format!("Failed to launch FFmpeg at {}", ffmpeg_path.display()))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let first_line = stdout
        .lines()
        .chain(stderr.lines())
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .trim()
        .to_string();

    if !output.status.success() {
        bail!(
            "FFmpeg exited with status {}: {}",
            output.status,
            if first_line.is_empty() {
                "no output"
            } else {
                &first_line
            }
        );
    }

    if first_line.is_empty() {
        Ok(format!("FFmpeg ready ({})", ffmpeg_path.display()))
    } else {
        Ok(first_line)
    }
}

/// How long the `-thread_queue_size` probe may take before it is given up.
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// Whether this FFmpeg refuses `-thread_queue_size` before an input (FFmpeg n9.1 does, taking it for outputs only),
/// which would fail every recording whose arguments carry it as C# writes them. Asked once per FFmpeg path; a probe
/// that fails or times out is not remembered and leaves the arguments alone.
fn rejects_input_thread_queue_size(ffmpeg_path: &Path) -> bool {
    static ANSWERS: Mutex<BTreeMap<PathBuf, bool>> = Mutex::new(BTreeMap::new());
    if let Some(answer) = ANSWERS.lock().unwrap().get(ffmpeg_path) {
        return *answer;
    }
    let Some(answer) = probe_input_thread_queue_size(ffmpeg_path, PROBE_TIMEOUT) else {
        return false;
    };
    ANSWERS.lock().unwrap().insert(ffmpeg_path.to_path_buf(), answer);
    answer
}

/// Only option parsing is needed, so the input is a path that cannot exist.
fn probe_input_thread_queue_size(ffmpeg_path: &Path, timeout: Duration) -> Option<bool> {
    let mut child = crate::sys::console_command(ffmpeg_path)
        .args(["-hide_banner", "-thread_queue_size", "1024", "-i", "sharex-probe/missing"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + timeout;
    // Killed and reaped on a timeout, or when its state can't be read, so no probe is left running.
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut stderr = String::new();
    child.stderr.take()?.read_to_string(&mut stderr).ok()?;
    Some(stderr.contains("Option thread_queue_size"))
}

/// Removes `-thread_queue_size <n>` before the inputs; one after the last input is an output option.
fn without_input_thread_queue_size(mut args: Vec<String>) -> Vec<String> {
    let mut end = args.iter().rposition(|a| a == "-i").unwrap_or(0);
    let mut i = 0;
    while i < end {
        if args[i] == "-thread_queue_size" {
            args.drain(i..(i + 2).min(end));
            end = end.saturating_sub(2);
        } else {
            i += 1;
        }
    }
    args
}

/// Parses FFmpeg `dshow` device listing output (`-list_devices true -f dshow -i dummy`).
pub fn parse_dshow_devices(output: &str) -> (Vec<String>, Vec<String>) {
    let mut video = Vec::new();
    let mut audio = Vec::new();
    let mut is_audio = false;

    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.contains("] DirectShow video devices") {
            is_audio = false;
            continue;
        }
        if line.contains("] DirectShow audio devices") {
            is_audio = true;
            continue;
        }
        if line.contains("Alternative name") {
            continue;
        }

        let Some(after_bracket) = strip_ffmpeg_log_prefix(line, &["dshow", "in#0"]) else {
            continue;
        };
        let trimmed = after_bracket.trim();
        let Some(rest) = trimmed.strip_prefix('"') else {
            continue;
        };
        let Some(end_quote) = rest.rfind('"') else {
            continue;
        };
        let name = &rest[..end_quote];
        if name.is_empty() {
            continue;
        }
        // What the device gives, in brackets: `(video)`, `(audio)`, `(audio, video)` for one that gives both, or `(none)`.
        // An older FFmpeg lists the devices under a heading instead.
        let suffix = rest[end_quote + 1..].trim();
        let gives = |kind: &str, listed: bool| {
            if suffix.is_empty() {
                return listed;
            }
            suffix.trim_matches(['(', ')']).split(',').any(|k| k.trim().eq_ignore_ascii_case(kind))
        };
        if gives("video", !is_audio) {
            video.push(name.to_string());
        }
        if gives("audio", is_audio) {
            audio.push(name.to_string());
        }
    }

    (video, audio)
}

/// Parses FFmpeg `avfoundation` device listing output (`-f avfoundation -list_devices true -i ""`).
pub fn parse_avfoundation_devices(output: &str) -> (Vec<String>, Vec<String>) {
    let mut video = Vec::new();
    let mut audio = Vec::new();
    let mut is_audio = false;

    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.contains("AVFoundation video devices:") {
            is_audio = false;
            continue;
        }
        if line.contains("AVFoundation audio devices:") {
            is_audio = true;
            continue;
        }

        let Some(after_bracket) = strip_ffmpeg_log_prefix(line, &["AVFoundation"]) else {
            continue;
        };
        let trimmed = after_bracket.trim();
        let Some(rest) = trimmed.strip_prefix('[') else {
            continue;
        };
        let Some((idx_str, label)) = rest.split_once(']') else {
            continue;
        };
        if idx_str.trim().parse::<u32>().is_err() {
            continue;
        }
        let entry = format!("{}: {}", idx_str.trim(), label.trim());
        if is_audio {
            audio.push(entry);
        } else {
            video.push(entry);
        }
    }

    (video, audio)
}

fn strip_ffmpeg_log_prefix<'a>(line: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    let start = line.find('[')?;
    let after_open = &line[start + 1..];
    let end = after_open.find(']')?;
    let tag = &after_open[..end];
    if prefixes.iter().any(|p| tag.starts_with(p)) {
        Some(&after_open[end + 1..])
    } else {
        None
    }
}

/// The AVFoundation input name of screen `monitor_index` (`Capture screen 0` is the main display).
///
/// AVFoundation numbers its screens after the cameras (`[0] FaceTime HD Camera`, `[1] Capture screen 0`), so a bare
/// index would open a camera on any Mac that has one (#1790). FFmpeg also takes a device by its name and looks the
/// screens up by this one, which needs no device listing first.
pub fn avfoundation_screen_device(monitor_index: usize) -> String {
    format!("Capture screen {monitor_index}")
}

/// How the video device of a listing `entry` (`0: FaceTime HD Camera`) is asked for: by its name, which tells a screen from
/// a camera and stays when another camera is plugged in, or by its number when the name has a `:`, which ends a name for
/// FFmpeg.
fn avfoundation_video_value(entry: &str) -> String {
    let (index, name) = entry.split_once(": ").unwrap_or((entry, ""));
    let by_name = !name.is_empty() && !name.contains(':');
    (if by_name { name } else { index }).trim().to_string()
}

/// Whether a chosen AVFoundation video device is a camera, whose picture has nothing to do with the area on the screen. One
/// chosen by its number, as earlier versions saved them, may be a screen.
fn is_avfoundation_camera(device: &str) -> bool {
    !device.starts_with("Capture screen ") && device.parse::<u32>().is_err()
}

/// Runs an FFmpeg device listing and returns its stdout and stderr together (FFmpeg prints the list on stderr).
fn run_device_listing(ffmpeg_path: &Path, args: &[&str]) -> Result<String> {
    log::info!("{}", cli_log_line(ffmpeg_path, args));
    let output = crate::sys::console_command(ffmpeg_path)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .with_context(|| format!("Failed to run FFmpeg at {}", ffmpeg_path.display()))?;
    Ok(format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)))
}

/// Lists capture devices supported by FFmpeg on `platform`.
pub fn list_ffmpeg_devices(ffmpeg_path: &Path, platform: CapturePlatform) -> Result<FfmpegDevices> {
    match platform {
        CapturePlatform::Windows => {
            let combined = run_device_listing(ffmpeg_path, &["-list_devices", "true", "-f", "dshow", "-i", "dummy"])?;
            let (video, audio) = parse_dshow_devices(&combined);
            let device = |name: String| FfmpegCaptureDevice::new(name.clone(), format!("dshow ({name})"));
            Ok(FfmpegDevices {
                video_devices: video.into_iter().map(device).collect(),
                audio_devices: audio.into_iter().map(device).collect(),
            })
        }
        CapturePlatform::MacOs => {
            let combined = run_device_listing(ffmpeg_path, &["-f", "avfoundation", "-list_devices", "true", "-i", ""])?;
            let (video, audio) = parse_avfoundation_devices(&combined);
            let device = |value: &str, entry: &str| FfmpegCaptureDevice::new(format!("avfoundation:{value}"), format!("avfoundation ({entry})"));
            let index = |entry: &str| entry.split(':').next().unwrap_or("0").trim().to_string();
            Ok(FfmpegDevices {
                video_devices: video.iter().map(|entry| device(&avfoundation_video_value(entry), entry)).collect(),
                audio_devices: audio.iter().map(|entry| device(&index(entry), entry)).collect(),
            })
        }
        CapturePlatform::LinuxX11 | CapturePlatform::LinuxWayland => {
            // Verify FFmpeg exists first so callers get accurate status when missing.
            let _ = probe_ffmpeg_version(ffmpeg_path)?;
            let mut audio_devices = vec![
                FfmpegCaptureDevice::new(DEVICE_PULSE_DEFAULT, tr(sc::FFmpegOptionsWindow_Source_PulseDefault)),
                FfmpegCaptureDevice::new(DEVICE_ALSA_DEFAULT, tr(sc::FFmpegOptionsWindow_Source_AlsaDefault)),
            ];
            let mics = crate::list_microphones().unwrap_or_default();
            let system_audio = crate::list_system_audio_devices().unwrap_or_default();
            for dev in mics.into_iter().chain(system_audio).filter(|dev| !dev.id.is_empty()) {
                audio_devices.push(FfmpegCaptureDevice::new(dev.id, format!("pulse ({})", dev.name)));
            }
            Ok(FfmpegDevices {
                video_devices: Vec::new(),
                audio_devices,
            })
        }
    }
}

/// Builds the full video and audio source lists for the UI given `platform` and discovered devices.
pub fn build_source_lists(platform: CapturePlatform, discovered: &FfmpegDevices) -> (Vec<FfmpegCaptureDevice>, Vec<FfmpegCaptureDevice>) {
    let none = FfmpegCaptureDevice::new(FFmpegOptions::DEVICE_NONE, tr(sc::FFmpegOptionsWindow_None));
    let mut video_sources = vec![none.clone()];
    let mut audio_sources = vec![none];

    match platform {
        CapturePlatform::Windows => {
            video_sources.push(FfmpegCaptureDevice::new(
                FFmpegOptions::DEVICE_GDI_GRAB,
                tr(sc::FFmpegOptionsWindow_Source_GDI),
            ));
            video_sources.push(FfmpegCaptureDevice::new(
                FFmpegOptions::DEVICE_DDA_GRAB,
                tr(sc::FFmpegOptionsWindow_Source_DDA),
            ));
        }
        CapturePlatform::MacOs => {
            video_sources.push(FfmpegCaptureDevice::new(
                DEVICE_AVFOUNDATION,
                tr(sc::FFmpegOptionsWindow_Source_AVFoundation),
            ));
        }
        CapturePlatform::LinuxX11 => {
            video_sources.push(FfmpegCaptureDevice::new(
                DEVICE_X11_GRAB,
                tr(sc::FFmpegOptionsWindow_Source_X11Grab),
            ));
            video_sources.push(FfmpegCaptureDevice::new(
                DEVICE_RAWVIDEO_PIPE,
                tr(sc::FFmpegOptionsWindow_Source_RawVideoPipe),
            ));
        }
        CapturePlatform::LinuxWayland => {
            video_sources.push(FfmpegCaptureDevice::new(
                DEVICE_RAWVIDEO_PIPE,
                tr(sc::FFmpegOptionsWindow_Source_WaylandPipe),
            ));
            video_sources.push(FfmpegCaptureDevice::new(
                DEVICE_X11_GRAB,
                tr(sc::FFmpegOptionsWindow_Source_X11Grab),
            ));
        }
    }

    let push_new = |sources: &mut Vec<FfmpegCaptureDevice>, found: &[FfmpegCaptureDevice]| {
        for dev in found {
            if !sources.iter().any(|existing| existing.value.eq_ignore_ascii_case(&dev.value)) {
                sources.push(dev.clone());
            }
        }
    };
    push_new(&mut video_sources, &discovered.video_devices);
    push_new(&mut audio_sources, &discovered.audio_devices);

    (video_sources, audio_sources)
}

/// Inputs for building an FFmpeg CLI command line (`ScreenRecordingOptions`).
#[derive(Clone, Debug, PartialEq)]
pub struct FfmpegCommandOptions {
    pub is_recording: bool,
    pub is_lossless: bool,
    pub input_path: Option<PathBuf>,
    pub output_path: PathBuf,
    pub fps: u32,
    pub capture_area: PixelRect,
    pub duration_secs: f32,
    pub draw_cursor: bool,
    pub platform: CapturePlatform,
    pub monitor_index: usize,
    /// The desktop's monitors in desktop pixels and whether each is the primary one. With them `ddagrab` captures the
    /// monitor holding most of `capture_area`, at offsets on that monitor (`ScreenRecordingOptions`); without them it
    /// takes `monitor_index` and `capture_area` as they are.
    pub screens: Vec<(PixelRect, bool)>,
    pub x11_display: Option<String>,
    pub rawvideo_pixel_format: String,
    pub ffmpeg: FFmpegOptions,
}

impl Default for FfmpegCommandOptions {
    fn default() -> Self {
        Self {
            is_recording: true,
            is_lossless: false,
            input_path: None,
            output_path: PathBuf::from("output.mp4"),
            fps: 30,
            capture_area: PixelRect::new(0, 0, 1280, 720),
            duration_secs: 0.0,
            draw_cursor: true,
            platform: CapturePlatform::current(),
            monitor_index: 0,
            screens: Vec::new(),
            x11_display: None,
            rawvideo_pixel_format: "bgra".to_string(),
            ffmpeg: FFmpegOptions::default(),
        }
    }
}

/// The screen that FFmpeg's `ddagrab` or `avfoundation` captures for `area` (desktop pixels) and the part of `area` on
/// it, from its corner (`ScreenRecordingOptions`): the screens in order with the primary first, the one with the largest
/// intersection, else the first. `None` without screens.
pub fn screen_holding(screens: &[(PixelRect, bool)], area: PixelRect) -> Option<(usize, PixelRect)> {
    let ordered = ordered_screens(screens);
    let first = *ordered.first()?;
    let mut best = (0, PixelRect::new(0, 0, first.width, first.height));
    let mut best_area = 0u64;
    for (index, screen) in ordered.iter().enumerate() {
        let left = area.x.max(screen.x);
        let top = area.y.max(screen.y);
        let right = (area.x as i64 + area.width as i64).min(screen.x as i64 + screen.width as i64);
        let bottom = (area.y as i64 + area.height as i64).min(screen.y as i64 + screen.height as i64);
        let (w, h) = ((right - left as i64).max(0) as u64, (bottom - top as i64).max(0) as u64);
        if w * h > best_area {
            best_area = w * h;
            best = (index, PixelRect::new(left - screen.x, top - screen.y, w as u32, h as u32));
        }
    }
    Some(best)
}

/// The screens as FFmpeg numbers them: the primary one first.
fn ordered_screens(screens: &[(PixelRect, bool)]) -> Vec<PixelRect> {
    let mut ordered: Vec<PixelRect> = screens.iter().filter(|(_, primary)| *primary).map(|(b, _)| *b).collect();
    ordered.extend(screens.iter().filter(|(_, primary)| !*primary).map(|(b, _)| *b));
    ordered
}

/// The crop filter for `part` of `screen`. A screen below the desktop's largest scale has fewer pixels of its own than
/// its place on the desktop, so the crop is in shares of the picture FFmpeg gets.
fn screen_crop(screen: PixelRect, part: PixelRect) -> String {
    let (w, h) = (screen.width.max(1), screen.height.max(1));
    format!("crop=trunc(iw*{}/{w}/2)*2:trunc(ih*{}/{h}/2)*2:iw*{}/{w}:ih*{}/{h}", part.width, part.height, part.x, part.y)
}

/// Rounds width and height down to even numbers (at least 2) when codecs require 4:2:0 even dimensions.
pub fn even_rect(rect: PixelRect) -> PixelRect {
    PixelRect::new(rect.x, rect.y, crate::even_size(rect.width), crate::even_size(rect.height))
}

/// Returns the FFmpeg `-c:v` encoder name for `codec`.
pub fn video_codec_cli_name(codec: FFmpegVideoCodec) -> &'static str {
    match codec {
        FFmpegVideoCodec::libvpx_vp9 => "libvpx-vp9",
        other => other.name(),
    }
}

/// Returns whether `codec` uses GPU hardware acceleration.
pub fn is_hardware_video_codec(codec: FFmpegVideoCodec) -> bool {
    matches!(
        codec,
        FFmpegVideoCodec::h264_nvenc
            | FFmpegVideoCodec::hevc_nvenc
            | FFmpegVideoCodec::h264_amf
            | FFmpegVideoCodec::hevc_amf
            | FFmpegVideoCodec::h264_qsv
            | FFmpegVideoCodec::hevc_qsv
    )
}

/// Replaces every ASCII-case-insensitive occurrence of `needle` with `replacement`.
fn replace_ignore_case(text: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return text.to_string();
    }
    let lower = text.to_ascii_lowercase();
    let lower_needle = needle.to_ascii_lowercase();
    let mut result = String::with_capacity(text.len());
    let mut last = 0;
    for (idx, _) in lower.match_indices(&lower_needle) {
        result.push_str(&text[last..idx]);
        result.push_str(replacement);
        last = idx + lower_needle.len();
    }
    result.push_str(&text[last..]);
    result
}

/// Splits a custom FFmpeg argument string into arguments the way the C# app's `Process.Start` hands them to FFmpeg:
/// the Windows command line rules (`CommandLineToArgvW`), which .NET also follows on Linux and macOS. Whitespace
/// separates arguments outside double quotes; a backslash is an ordinary character unless backslashes come before a
/// `"`, where each pair gives one backslash and an odd one makes the quote literal; `""` inside quotes is a literal
/// quote. Single quotes are ordinary characters, so `C:\Videos\out.mp4` keeps its backslashes.
pub fn split_cli_args(input: &str) -> Vec<String> {
    let chars: Vec<char> = input.chars().collect();
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut token_started = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' {
            let start = i;
            while chars.get(i) == Some(&'\\') {
                i += 1;
            }
            let count = i - start;
            token_started = true;
            if chars.get(i) == Some(&'"') {
                current.extend(std::iter::repeat_n('\\', count / 2));
                if count % 2 == 1 {
                    current.push('"');
                    i += 1;
                }
            } else {
                current.extend(std::iter::repeat_n('\\', count));
            }
        } else if c == '"' {
            token_started = true;
            if in_quotes && chars.get(i + 1) == Some(&'"') {
                current.push('"');
                i += 2;
            } else {
                in_quotes = !in_quotes;
                i += 1;
            }
        } else if c.is_whitespace() && !in_quotes {
            if token_started {
                args.push(std::mem::take(&mut current));
                token_started = false;
            }
            i += 1;
        } else {
            token_started = true;
            current.push(c);
            i += 1;
        }
    }
    if token_started {
        args.push(current);
    }
    args
}

/// Formats an argument vector into a human-readable command preview string.
pub fn format_cli_args(args: &[String]) -> String {
    args.iter()
        .map(|arg| format_cli_token(arg))
        .collect::<Vec<_>>()
        .join(" ")
}

fn format_cli_token(token: &str) -> String {
    if token.is_empty() {
        return "\"\"".to_string();
    }
    let needs_quotes = token.chars().any(|c| c.is_whitespace() || c == '"');
    if !needs_quotes {
        return token.to_string();
    }
    // The quoting [`split_cli_args`] reads back: backslashes before a quote, and at the end before the closing quote,
    // are doubled; a quote in the argument gets one more.
    let mut out = String::from('"');
    let mut backslashes = 0;
    for c in token.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            c => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
    out
}

fn append_input_device(args: &mut Vec<String>, input_device: &str, audio_buffer: bool) {
    args.push("-f".into());
    args.push(input_device.into());
    args.push("-thread_queue_size".into());
    args.push("1024".into());
    args.push("-rtbufsize".into());
    args.push("256M".into());
    if audio_buffer {
        args.push("-audio_buffer_size".into());
        args.push("80".into());
    }
}

fn append_linux_audio_input(args: &mut Vec<String>, audio_source: &str) {
    let trimmed = audio_source.trim();
    if let Some(alsa_dev) = trimmed
        .strip_prefix("alsa:")
        .or_else(|| trimmed.strip_prefix("ALSA:"))
    {
        args.push("-f".into());
        args.push("alsa".into());
        args.push("-thread_queue_size".into());
        args.push("1024".into());
        args.push("-i".into());
        args.push(if alsa_dev.is_empty() {
            "default".into()
        } else {
            alsa_dev.to_string()
        });
    } else {
        let pulse_dev = trimmed
            .strip_prefix("pulse:")
            .or_else(|| trimmed.strip_prefix("PULSE:"))
            .unwrap_or(trimmed);
        let input = if pulse_dev.is_empty() || pulse_dev.eq_ignore_ascii_case("pulse") {
            "default".to_string()
        } else {
            pulse_dev.to_string()
        };
        args.push("-f".into());
        args.push("pulse".into());
        args.push("-thread_queue_size".into());
        args.push("1024".into());
        args.push("-i".into());
        args.push(input);
    }
}

/// Screen frames for FFmpeg's raw video input (`-i pipe:0`), where FFmpeg cannot grab the screen itself (Wayland).
pub(crate) trait RawFrameSource: Send {
    /// Writes the newest frame of `region` into `bgra` (`width * height * 4` bytes). `Ok(false)` means there is no newer
    /// frame, so `bgra` keeps the previous one.
    fn capture_frame(
        &mut self,
        region: PixelRect,
        width: u32,
        height: u32,
        bgra: &mut [u8],
        timeout: Duration,
        stop: &Arc<AtomicBool>,
    ) -> Result<bool>;
}

type SharedFrameSource = Arc<Mutex<Box<dyn RawFrameSource>>>;
/// Opens the frame source, with the size of what it captures (a window's, for a window target).
type FrameSourceOpener = fn(&RecordingOptions) -> Result<(Box<dyn RawFrameSource>, (u32, u32))>;

/// The `-video_size` of the capture input: even where the codec needs it, and at least 2 x 2.
fn capture_size_rect(ffmpeg: &FFmpegOptions, area: PixelRect) -> PixelRect {
    let area = if ffmpeg.is_even_size_required() {
        even_rect(area)
    } else {
        area
    };
    PixelRect::new(area.x, area.y, area.width.max(2), area.height.max(2))
}

/// Whether FFmpeg reads its video from stdin (custom commands may not).
fn args_read_stdin(args: &[String]) -> bool {
    args.windows(2)
        .any(|w| w[0] == "-i" && matches!(w[1].as_str(), "pipe:0" | "pipe:" | "-"))
}

/// The thread that writes screen frames into one FFmpeg process's stdin.
struct FrameFeeder {
    end: Arc<AtomicBool>,
    /// Frames written into the pipe so far.
    written: Arc<AtomicU64>,
    handle: JoinHandle<Result<()>>,
}

impl FrameFeeder {
    /// Writes `fps` frames per second of wall time, repeating the last frame when there is no newer one, until `end` or
    /// `stop` is set or FFmpeg closes the pipe. Returning closes stdin, which is FFmpeg's end of input.
    fn spawn(
        source: SharedFrameSource,
        mut stdin: ChildStdin,
        region: PixelRect,
        fps: u32,
        stop: Arc<AtomicBool>,
    ) -> Result<Self> {
        let end = Arc::new(AtomicBool::new(false));
        let ended = end.clone();
        let written_frames = Arc::new(AtomicU64::new(0));
        let frames_out = written_frames.clone();
        let handle = thread::Builder::new()
            .name("sharex-ffmpeg-frames".into())
            .spawn(move || -> Result<()> {
                let fps = fps.max(1);
                let interval = Duration::from_secs(1) / fps;
                let done = || ended.load(Ordering::Acquire) || stop.load(Ordering::Acquire);
                let mut bgra = vec![0u8; region.width as usize * region.height as usize * 4];
                let mut started: Option<Instant> = None;
                let mut written: u64 = 0;
                let mut source = source.lock().unwrap();
                while !done() {
                    let captured = source.capture_frame(
                        region,
                        region.width,
                        region.height,
                        &mut bgra,
                        interval.max(Duration::from_millis(100)),
                        &ended,
                    );
                    let fresh = match captured {
                        Ok(fresh) => fresh,
                        Err(_) if done() => break,
                        Err(err) => return Err(err.context("Screen capture for FFmpeg failed")),
                    };
                    if started.is_none() && !fresh {
                        continue;
                    }
                    let start = *started.get_or_insert_with(Instant::now);
                    let due = (start.elapsed().as_secs_f64() * f64::from(fps)) as u64 + 1;
                    while written < due && !done() {
                        // A closed pipe means FFmpeg has finished; its exit status says whether that was an error.
                        if stdin.write_all(&bgra).is_err() {
                            return Ok(());
                        }
                        written += 1;
                        frames_out.store(written, Ordering::Release);
                    }
                    let next = start + Duration::from_secs_f64(written as f64 / f64::from(fps));
                    if let Some(wait) = next.checked_duration_since(Instant::now()) {
                        thread::sleep(wait.min(interval));
                    }
                }
                Ok(())
            })
            .context("spawning the FFmpeg frame thread")?;
        Ok(Self { end, written: written_frames, handle })
    }

    /// Ends the thread and returns how many frames it wrote, or why the capture stopped early.
    fn join(self) -> (u64, Result<()>) {
        self.end.store(true, Ordering::Release);
        let result = self
            .handle
            .join()
            .map_err(|_| anyhow!("The FFmpeg frame thread panicked."))
            .and_then(|r| r);
        (self.written.load(Ordering::Acquire), result)
    }
}

/// Determines which concrete input backend to use for the configured `video_source` on `platform`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResolvedVideoInput {
    GdiGrab,
    DdaGrab,
    Dshow,
    AvFoundation,
    X11Grab,
    RawVideoPipe,
}

fn resolve_video_input(platform: CapturePlatform, video_source: &str) -> ResolvedVideoInput {
    // Another platform's built-in source is this platform's default by now, so each arm below is this platform's own.
    let src = effective_video_source(platform, video_source).trim();
    if src.eq_ignore_ascii_case(DEVICE_RAWVIDEO_PIPE) || src.eq_ignore_ascii_case("pipe") {
        return ResolvedVideoInput::RawVideoPipe;
    }
    if src.eq_ignore_ascii_case(DEVICE_X11_GRAB) {
        return ResolvedVideoInput::X11Grab;
    }
    if src.eq_ignore_ascii_case(DEVICE_AVFOUNDATION)
        || src.to_ascii_lowercase().starts_with("avfoundation:")
    {
        return ResolvedVideoInput::AvFoundation;
    }
    if src.eq_ignore_ascii_case(FFmpegOptions::DEVICE_DDA_GRAB) {
        return ResolvedVideoInput::DdaGrab;
    }
    if src.eq_ignore_ascii_case(FFmpegOptions::DEVICE_GDI_GRAB) {
        return ResolvedVideoInput::GdiGrab;
    }

    match platform {
        CapturePlatform::Windows => ResolvedVideoInput::Dshow,
        CapturePlatform::MacOs => ResolvedVideoInput::AvFoundation,
        CapturePlatform::LinuxX11 => ResolvedVideoInput::X11Grab,
        CapturePlatform::LinuxWayland => ResolvedVideoInput::RawVideoPipe,
    }
}

/// Returns whether the given options will expect raw BGRA frames piped into FFmpeg's `stdin`.
pub fn uses_rawvideo_stdin_pipe(options: &FfmpegCommandOptions) -> bool {
    options.is_recording
        && options.ffmpeg.is_video_source_selected()
        && resolve_video_input(options.platform, &options.ffmpeg.video_source)
            == ResolvedVideoInput::RawVideoPipe
}

/// Builds the FFmpeg CLI argument vector for recording or second-pass encoding.
///
/// When `is_custom_template` is `true`, dynamic capture parameters are emitted as
/// ShareX placeholders (`$fps$`, `$area_x$`, `$area_y$`, `$area_width$`, `$area_height$`,
/// `$cursor$`, `$duration$`, `$output$`), matching `ScreenRecordingOptions.GetFFmpegArgs(true)`.
pub fn build_ffmpeg_args(
    options: &FfmpegCommandOptions,
    is_custom_template: bool,
) -> Result<Vec<String>> {
    let ffmpeg = &options.ffmpeg;

    if !is_custom_template
        && !options.is_lossless
        && ffmpeg.use_custom_commands
        && !ffmpeg.custom_commands.trim().is_empty()
    {
        let expanded = expand_custom_commands(options);
        return Ok(split_cli_args(&expanded));
    }

    if options.is_recording && !ffmpeg.is_source_selected() {
        bail!("Neither a video source nor an audio source is selected.");
    }

    let area = if ffmpeg.is_even_size_required() {
        even_rect(options.capture_area)
    } else {
        options.capture_area
    };
    let size = capture_size_rect(ffmpeg, options.capture_area);

    let fps_str = if is_custom_template {
        "$fps$".to_string()
    } else {
        options.fps.max(1).to_string()
    };
    let x_str = if is_custom_template {
        "$area_x$".to_string()
    } else {
        area.x.to_string()
    };
    let y_str = if is_custom_template {
        "$area_y$".to_string()
    } else {
        area.y.to_string()
    };
    let w_str = if is_custom_template {
        "$area_width$".to_string()
    } else {
        size.width.to_string()
    };
    let h_str = if is_custom_template {
        "$area_height$".to_string()
    } else {
        size.height.to_string()
    };
    let cursor_str = if is_custom_template {
        "$cursor$".to_string()
    } else if options.draw_cursor {
        "1".to_string()
    } else {
        "0".to_string()
    };

    let mut args = Vec::new();
    let mut avfoundation_crop: Option<String> = None;

    if options.is_recording {
        if ffmpeg.is_video_source_selected() {
            match resolve_video_input(options.platform, &ffmpeg.video_source) {
                ResolvedVideoInput::GdiGrab => {
                    if ffmpeg.is_audio_source_selected() {
                        append_input_device(&mut args, "dshow", true);
                        args.push("-i".into());
                        args.push(format!("audio={}", ffmpeg.audio_source));
                    }
                    append_input_device(&mut args, "gdigrab", false);
                    args.extend([
                        "-framerate".into(),
                        fps_str.clone(),
                        "-offset_x".into(),
                        x_str,
                        "-offset_y".into(),
                        y_str,
                        "-video_size".into(),
                        format!("{w_str}x{h_str}"),
                        "-draw_mouse".into(),
                        cursor_str,
                        "-i".into(),
                        "desktop".into(),
                    ]);
                }
                ResolvedVideoInput::DdaGrab => {
                    if ffmpeg.is_audio_source_selected() {
                        append_input_device(&mut args, "dshow", true);
                        args.push("-i".into());
                        args.push(format!("audio={}", ffmpeg.audio_source));
                    }
                    append_input_device(&mut args, "lavfi", false);
                    // ddagrab's offsets are on the output it captures, not on the desktop.
                    let output = (!is_custom_template).then(|| screen_holding(&options.screens, options.capture_area)).flatten();
                    let (output_idx, x_str, y_str, w_str, h_str) = match output {
                        Some((index, local)) => {
                            let local = capture_size_rect(ffmpeg, local);
                            (index, local.x.to_string(), local.y.to_string(), local.width.to_string(), local.height.to_string())
                        }
                        None => (options.monitor_index, x_str.clone(), y_str.clone(), w_str.clone(), h_str.clone()),
                    };
                    let mut filter = format!(
                        "ddagrab=output_idx={}:draw_mouse={}:framerate={}:offset_x={}:offset_y={}:video_size={}x{}:output_fmt=bgra",
                        output_idx,
                        if options.draw_cursor { "true" } else { "false" },
                        fps_str,
                        x_str,
                        y_str,
                        w_str,
                        h_str,
                    );
                    if !matches!(
                        ffmpeg.video_codec,
                        FFmpegVideoCodec::h264_nvenc | FFmpegVideoCodec::hevc_nvenc
                    ) {
                        filter.push_str(",hwdownload,format=bgra");
                    }
                    args.push("-i".into());
                    args.push(filter);
                }
                ResolvedVideoInput::Dshow => {
                    append_input_device(&mut args, "dshow", ffmpeg.is_audio_source_selected());
                    args.push("-framerate".into());
                    args.push(fps_str.clone());
                    args.push("-i".into());
                    let mut spec = format!("video={}", ffmpeg.video_source);
                    if ffmpeg.is_audio_source_selected() {
                        spec.push_str(&format!(":audio={}", ffmpeg.audio_source));
                    }
                    args.push(spec);
                }
                ResolvedVideoInput::AvFoundation => {
                    let chosen = ffmpeg.video_source.trim().strip_prefix("avfoundation:").filter(|s| !s.is_empty());
                    // One display at a time: the one that holds most of the area.
                    let screen = (chosen.is_none() && !is_custom_template)
                        .then(|| screen_holding(&options.screens, options.capture_area))
                        .flatten();
                    let video_idx = match (chosen, screen) {
                        (Some(device), _) => device.to_string(),
                        (None, Some((index, _))) => avfoundation_screen_device(index),
                        (None, None) => avfoundation_screen_device(options.monitor_index),
                    };
                    let audio_idx = if ffmpeg.is_audio_source_selected() {
                        ffmpeg
                            .audio_source
                            .trim()
                            .strip_prefix("avfoundation:")
                            .unwrap_or(ffmpeg.audio_source.trim())
                            .to_string()
                    } else {
                        "none".to_string()
                    };
                    args.extend([
                        "-f".into(),
                        "avfoundation".into(),
                        "-thread_queue_size".into(),
                        "1024".into(),
                        "-framerate".into(),
                        fps_str.clone(),
                        "-capture_cursor".into(),
                        cursor_str,
                        "-i".into(),
                        format!("{video_idx}:{audio_idx}"),
                    ]);
                    if let Some((index, part)) = screen {
                        avfoundation_crop = Some(screen_crop(ordered_screens(&options.screens)[index], part));
                    } else if !chosen.is_some_and(is_avfoundation_camera) && (is_custom_template || (area.width > 0 && area.height > 0)) {
                        avfoundation_crop = Some(format!("crop={w_str}:{h_str}:{x_str}:{y_str}"));
                    }
                }
                ResolvedVideoInput::X11Grab => {
                    let display = options
                        .x11_display
                        .clone()
                        .or_else(|| std::env::var("DISPLAY").ok())
                        .filter(|d| !d.trim().is_empty())
                        .unwrap_or_else(|| ":0.0".to_string());
                    args.extend([
                        "-f".into(),
                        "x11grab".into(),
                        "-thread_queue_size".into(),
                        "1024".into(),
                        "-framerate".into(),
                        fps_str.clone(),
                        "-draw_mouse".into(),
                        cursor_str,
                        "-video_size".into(),
                        format!("{w_str}x{h_str}"),
                        "-i".into(),
                        format!("{display}+{x_str},{y_str}"),
                    ]);
                    if ffmpeg.is_audio_source_selected() {
                        append_linux_audio_input(&mut args, &ffmpeg.audio_source);
                    }
                }
                ResolvedVideoInput::RawVideoPipe => {
                    let pix_fmt = if options.rawvideo_pixel_format.trim().is_empty() {
                        "bgra"
                    } else {
                        options.rawvideo_pixel_format.trim()
                    };
                    args.extend([
                        "-f".into(),
                        "rawvideo".into(),
                        "-pixel_format".into(),
                        pix_fmt.into(),
                        "-video_size".into(),
                        format!("{w_str}x{h_str}"),
                        "-framerate".into(),
                        fps_str.clone(),
                        "-i".into(),
                        "pipe:0".into(),
                    ]);
                    if ffmpeg.is_audio_source_selected() {
                        append_linux_audio_input(&mut args, &ffmpeg.audio_source);
                    }
                }
            }
        } else if ffmpeg.is_audio_source_selected() {
            match options.platform {
                CapturePlatform::Windows => {
                    append_input_device(&mut args, "dshow", true);
                    args.push("-i".into());
                    args.push(format!("audio={}", ffmpeg.audio_source));
                }
                CapturePlatform::MacOs => {
                    let audio_idx = ffmpeg
                        .audio_source
                        .trim()
                        .strip_prefix("avfoundation:")
                        .unwrap_or(ffmpeg.audio_source.trim());
                    args.extend([
                        "-f".into(),
                        "avfoundation".into(),
                        "-thread_queue_size".into(),
                        "1024".into(),
                        "-i".into(),
                        format!(":{audio_idx}"),
                    ]);
                }
                CapturePlatform::LinuxX11 | CapturePlatform::LinuxWayland => {
                    append_linux_audio_input(&mut args, &ffmpeg.audio_source);
                }
            }
        }
    } else {
        let input = options
            .input_path
            .as_ref()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| anyhow!("Input path is required for second-pass encoding."))?;
        args.push("-i".into());
        args.push(input.to_string_lossy().into_owned());
    }

    if let Some(crop) = avfoundation_crop {
        args.push("-vf".into());
        args.push(crop);
    }

    if !ffmpeg.user_args.trim().is_empty() {
        args.extend(split_cli_args(&ffmpeg.user_args));
    }

    if ffmpeg.is_video_source_selected() || !options.is_recording {
        if options.is_lossless || ffmpeg.video_codec != FFmpegVideoCodec::apng {
            let codec = if options.is_lossless {
                FFmpegVideoCodec::libx264.name()
            } else {
                video_codec_cli_name(ffmpeg.video_codec)
            };
            args.extend(["-c:v".into(), codec.into(), "-r".into(), fps_str]);
        }

        if options.is_lossless {
            args.extend([
                "-preset".into(),
                FFmpegPreset::ultrafast.name().into(),
                "-tune".into(),
                "zerolatency".into(),
                "-qp".into(),
                "0".into(),
            ]);
        } else {
            append_video_codec_args(&mut args, ffmpeg, options.is_recording);
        }
    }

    if ffmpeg.is_audio_source_selected() {
        append_audio_codec_args(&mut args, ffmpeg);
    }

    if options.duration_secs > 0.0 {
        let dur = if is_custom_template {
            "$duration$".to_string()
        } else {
            format!("{:.1}", options.duration_secs.max(0.1))
        };
        args.push("-t".into());
        args.push(dur);
    }

    // Closing stdin is how a raw video recording stops; an audio device never ends, so the output has to end with the
    // video.
    if options.is_recording
        && ffmpeg.is_audio_source_selected()
        && uses_rawvideo_stdin_pipe(options)
    {
        args.push("-shortest".into());
    }

    args.push("-y".into());

    let output = if is_custom_template {
        "$output$".to_string()
    } else {
        let ext = if options.is_lossless {
            "mp4"
        } else {
            ffmpeg.extension()
        };
        options.output_path.with_extension(ext)
            .to_string_lossy()
            .into_owned()
    };
    args.push(output);

    Ok(args)
}

fn append_video_codec_args(args: &mut Vec<String>, ffmpeg: &FFmpegOptions, is_recording: bool) {
    match ffmpeg.video_codec {
        FFmpegVideoCodec::libx264 | FFmpegVideoCodec::libx265 => {
            args.push("-preset".into());
            args.push(ffmpeg.x264_preset.name().into());
            if is_recording {
                args.push("-tune".into());
                args.push("zerolatency".into());
            }
            if ffmpeg.x264_use_bitrate {
                args.push("-b:v".into());
                args.push(format!("{}k", ffmpeg.x264_bitrate));
            } else {
                args.push("-crf".into());
                args.push(ffmpeg.x264_crf.to_string());
            }
            args.extend([
                "-pix_fmt".into(),
                "yuv420p".into(),
                "-movflags".into(),
                "+faststart".into(),
            ]);
        }
        FFmpegVideoCodec::libvpx | FFmpegVideoCodec::libvpx_vp9 => {
            if is_recording {
                args.push("-deadline".into());
                args.push("realtime".into());
            }
            args.extend([
                "-b:v".into(),
                format!("{}k", ffmpeg.vpx_bitrate),
                "-pix_fmt".into(),
                "yuv420p".into(),
            ]);
        }
        FFmpegVideoCodec::libxvid => {
            args.push("-qscale:v".into());
            args.push(ffmpeg.xvid_qscale.to_string());
        }
        FFmpegVideoCodec::h264_nvenc | FFmpegVideoCodec::hevc_nvenc => {
            args.extend([
                "-preset".into(),
                ffmpeg.nvenc_preset.name().into(),
                "-tune".into(),
                ffmpeg.nvenc_tune.name().into(),
                "-b:v".into(),
                format!("{}k", ffmpeg.nvenc_bitrate),
                "-movflags".into(),
                "+faststart".into(),
            ]);
        }
        FFmpegVideoCodec::h264_amf | FFmpegVideoCodec::hevc_amf => {
            args.extend([
                "-usage".into(),
                ffmpeg.amf_usage.name().into(),
                "-quality".into(),
                ffmpeg.amf_quality.name().into(),
                "-b:v".into(),
                format!("{}k", ffmpeg.amf_bitrate),
                "-pix_fmt".into(),
                "yuv420p".into(),
            ]);
        }
        FFmpegVideoCodec::h264_qsv | FFmpegVideoCodec::hevc_qsv => {
            args.extend([
                "-preset".into(),
                ffmpeg.qsv_preset.name().into(),
                "-b:v".into(),
                format!("{}k", ffmpeg.qsv_bitrate),
            ]);
        }
        FFmpegVideoCodec::gif => {}
        FFmpegVideoCodec::libwebp => {
            args.extend([
                "-lossless".into(),
                "0".into(),
                "-preset".into(),
                "default".into(),
                "-loop".into(),
                "0".into(),
            ]);
        }
        FFmpegVideoCodec::apng => {
            args.extend(["-f".into(), "apng".into(), "-plays".into(), "0".into()]);
        }
    }

    if matches!(
        ffmpeg.video_codec,
        FFmpegVideoCodec::libx265
            | FFmpegVideoCodec::hevc_nvenc
            | FFmpegVideoCodec::hevc_amf
            | FFmpegVideoCodec::hevc_qsv
    ) {
        args.push("-tag:v".into());
        args.push("hvc1".into());
    }
}

fn append_audio_codec_args(args: &mut Vec<String>, ffmpeg: &FFmpegOptions) {
    match ffmpeg.audio_codec {
        FFmpegAudioCodec::libvoaacenc => {
            args.extend([
                "-c:a".into(),
                "aac".into(),
                "-ac".into(),
                "2".into(),
                "-b:a".into(),
                format!("{}k", ffmpeg.aac_bitrate),
            ]);
        }
        FFmpegAudioCodec::libopus => {
            args.extend([
                "-c:a".into(),
                "libopus".into(),
                "-b:a".into(),
                format!("{}k", ffmpeg.opus_bitrate),
            ]);
        }
        FFmpegAudioCodec::libvorbis => {
            args.extend([
                "-c:a".into(),
                "libvorbis".into(),
                "-qscale:a".into(),
                ffmpeg.vorbis_qscale.to_string(),
            ]);
        }
        FFmpegAudioCodec::libmp3lame => {
            args.extend([
                "-c:a".into(),
                "libmp3lame".into(),
                "-qscale:a".into(),
                ffmpeg.mp3_qscale.to_string(),
            ]);
        }
    }
}

/// Expands ShareX custom command placeholders (`$fps$`, `$area_x$`, ..., `$output$`).
pub fn expand_custom_commands(options: &FfmpegCommandOptions) -> String {
    let area = options.capture_area;
    let output = options.output_path.with_extension(options.ffmpeg.extension())
        .to_string_lossy()
        .into_owned();
    let mut cmd = options.ffmpeg.custom_commands.clone();
    cmd = replace_ignore_case(&cmd, "$fps$", &options.fps.max(1).to_string());
    cmd = replace_ignore_case(&cmd, "$area_x$", &area.x.to_string());
    cmd = replace_ignore_case(&cmd, "$area_y$", &area.y.to_string());
    cmd = replace_ignore_case(&cmd, "$area_width$", &area.width.to_string());
    cmd = replace_ignore_case(&cmd, "$area_height$", &area.height.to_string());
    cmd = replace_ignore_case(&cmd, "$cursor$", if options.draw_cursor { "1" } else { "0" });
    cmd = replace_ignore_case(&cmd, "$duration$", &format!("{:.1}", options.duration_secs));
    cmd = replace_ignore_case(&cmd, "$output$", &output);
    cmd.trim().to_string()
}

/// Builds the command preview string shown in `FFmpegOptionsWindow`.
pub fn build_ffmpeg_command_preview(options: &FfmpegCommandOptions) -> String {
    if !options.is_lossless && options.ffmpeg.use_custom_commands {
        return options.ffmpeg.custom_commands.clone();
    }
    build_ffmpeg_args(options, false)
        .map(|args| format_ffmpeg_args(&args))
        .unwrap_or_default()
}

/// Builds the template command string used when enabling `UseCustomCommands` with an empty box.
pub fn build_ffmpeg_custom_template(options: &FfmpegCommandOptions) -> String {
    let mut temp = options.clone();
    temp.ffmpeg.use_custom_commands = false;
    build_ffmpeg_args(&temp, true)
        .map(|args| format_ffmpeg_args(&args))
        .unwrap_or_default()
}

/// [`format_cli_args`] for the arguments [`build_ffmpeg_args`] makes, as `GetFFmpegArgs` writes them: the output after
/// `-y` always in double quotes (`-y "output.mp4"`, `-y "$output$"` in the template), whatever it holds.
fn format_ffmpeg_args(args: &[String]) -> String {
    match args {
        [rest @ .., y, output] if y == "-y" => {
            let mut line = format_cli_args(rest);
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(&format!("-y \"{}\"", output.replace('"', "\\\"")));
            line
        }
        _ => format_cli_args(args),
    }
}

/// Parses an `HH:MM:SS.xx` FFmpeg timestamp into a [`Duration`].
pub fn parse_ffmpeg_timestamp(s: &str) -> Option<Duration> {
    let s = s.trim();
    let mut parts = s.split(':');
    let hours: u64 = parts.next()?.parse().ok()?;
    let minutes: u64 = parts.next()?.parse().ok()?;
    let secs_part = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let (secs_str, frac_str) = match secs_part.split_once('.') {
        Some((sec, frac)) => (sec, frac),
        None => (secs_part, ""),
    };
    let secs: u64 = secs_str.parse().ok()?;
    let nanos: u32 = if frac_str.is_empty() {
        0
    } else {
        let mut digits = frac_str.chars().take(9).collect::<String>();
        while digits.len() < 9 {
            digits.push('0');
        }
        digits.parse().ok()?
    };
    Some(Duration::new(hours * 3600 + minutes * 60 + secs, nanos))
}

/// Extracts `Duration: HH:MM:SS.xx` from an FFmpeg stderr line.
pub fn parse_ffmpeg_duration(line: &str) -> Option<Duration> {
    let idx = line.find("Duration:")?;
    let after = line[idx + "Duration:".len()..].trim_start();
    let ts = after.split([',', ' ']).next()?;
    parse_ffmpeg_timestamp(ts)
}

/// Extracts `time=HH:MM:SS.xx` from an FFmpeg stderr progress line.
pub fn parse_ffmpeg_time(line: &str) -> Option<Duration> {
    let idx = line.find("time=")?;
    let after = line[idx + "time=".len()..].trim_start();
    let ts = after.split_whitespace().next()?;
    parse_ffmpeg_timestamp(ts)
}

/// Extracts `frame= 123` from an FFmpeg stderr progress line.
pub fn parse_ffmpeg_frame_count(line: &str) -> Option<u64> {
    let idx = line.find("frame=")?;
    let after = line[idx + "frame=".len()..].trim_start();
    let num = after.split_whitespace().next()?;
    num.parse().ok()
}

/// Returns `true` when FFmpeg announces that capture/encoding has started (`Press [q] to stop`).
pub fn is_recording_started_line(line: &str) -> bool {
    line.to_ascii_lowercase().contains("press [q] to stop")
}

/// Stateful parser for FFmpeg stderr lines, tracking duration, progress percent, and frame count.
#[derive(Clone, Debug, Default)]
pub struct FfmpegProgressParser {
    pub total_duration: Option<Duration>,
    pub current_time: Option<Duration>,
    pub last_percent: Option<u8>,
    pub video_frames: u64,
    pub started: bool,
}

impl FfmpegProgressParser {
    /// Feeds one stderr line and returns `Some(percent)` whenever the integer percentage changes.
    pub fn feed_line(&mut self, line: &str) -> Option<u8> {
        if !self.started && is_recording_started_line(line) {
            self.started = true;
        }
        if let Some(frames) = parse_ffmpeg_frame_count(line) {
            self.video_frames = self.video_frames.max(frames);
        }
        if self.total_duration.is_none() {
            if let Some(dur) = parse_ffmpeg_duration(line)
                && !dur.is_zero()
            {
                self.total_duration = Some(dur);
            }
            return None;
        }
        if let Some(time) = parse_ffmpeg_time(line) {
            self.current_time = Some(time);
            if let Some(total) = self.total_duration
                && !total.is_zero()
            {
                let pct = ((time.as_secs_f64() / total.as_secs_f64()) * 100.0)
                    .clamp(0.0, 100.0) as u8;
                if self.last_percent != Some(pct) {
                    self.last_percent = Some(pct);
                    return Some(pct);
                }
            }
        }
        None
    }
}

/// Escapes one file path for an FFmpeg concat demuxer list (`file '...'`).
///
/// Inside single quotes in FFmpeg's concat demuxer, single quotes are escaped as `'\''`.
pub fn escape_concat_path(path: &Path) -> Result<String> {
    let raw = path.to_string_lossy();
    if raw.contains('\n') || raw.contains('\r') {
        bail!("Concat input path cannot contain newline characters.");
    }
    Ok(raw.replace('\'', "'\\''"))
}

/// Formats an FFmpeg concat demuxer list file covering `input_files`.
pub fn format_concat_list(input_files: &[PathBuf]) -> Result<String> {
    let mut lines = Vec::with_capacity(input_files.len());
    for file in input_files {
        lines.push(format!("file '{}'", escape_concat_path(file)?));
    }
    Ok(lines.join("\n"))
}

/// Concatenates recorded video segments using `ffmpeg -f concat -safe 0 -i <list> -c copy -y <output>`. Setting
/// `abort_flag` stops FFmpeg.
pub fn concat_videos(
    ffmpeg_path: &Path,
    input_files: &[PathBuf],
    output_file: &Path,
    auto_delete_inputs: bool,
    abort_flag: Option<&AtomicBool>,
) -> Result<()> {
    if input_files.is_empty() {
        bail!("At least one input segment is required for concatenation.");
    }
    crate::create_parent_dir(output_file)?;

    let list_file = PathBuf::from(format!("{}.concat.txt", output_file.display()));
    let contents = format_concat_list(input_files)?;
    std::fs::write(&list_file, contents)
        .with_context(|| format!("Failed to write concat list {}", list_file.display()))?;

    let args = vec![
        "-f".into(),
        "concat".into(),
        "-safe".into(),
        "0".into(),
        "-i".into(),
        list_file.to_string_lossy().into_owned(),
        "-c".into(),
        "copy".into(),
        "-y".into(),
        output_file.to_string_lossy().into_owned(),
    ];

    let run_result = run_ffmpeg_to_completion(
        ffmpeg_path,
        &args,
        false,
        &RecorderCallbacks::default(),
        abort_flag,
    );

    let _ = std::fs::remove_file(&list_file);
    run_result?;

    if auto_delete_inputs {
        for file in input_files {
            if file != output_file {
                let _ = std::fs::remove_file(file);
            }
        }
    }

    Ok(())
}

/// Builds the two-pass palettegen/paletteuse GIF encoding arguments (`ScreenRecorder.FFmpegEncodeAsGIF`).
pub fn build_two_pass_gif_args(
    input: &Path,
    output: &Path,
    ffmpeg: &FFmpegOptions,
) -> Vec<String> {
    let mut filter = format!(
        "palettegen=stats_mode={}[palette],[0:v][palette]paletteuse=dither={}",
        ffmpeg.gif_stats_mode.name(),
        ffmpeg.gif_dither.name()
    );
    if ffmpeg.gif_dither == FFmpegPaletteUseDither::bayer {
        filter.push_str(&format!(":bayer_scale={}", ffmpeg.gif_bayer_scale));
    }
    if ffmpeg.gif_stats_mode == FFmpegPaletteGenStatsMode::single {
        filter.push_str(":new=1");
    }

    vec![
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-lavfi".into(),
        filter,
        "-y".into(),
        output.to_string_lossy().into_owned(),
    ]
}

/// Runs second-pass animated GIF encoding with palettegen/paletteuse and progress reporting.
pub fn encode_two_pass_gif(
    ffmpeg_path: &Path,
    input: &Path,
    output: &Path,
    ffmpeg: &FFmpegOptions,
    callbacks: &RecorderCallbacks,
    abort_flag: Option<&AtomicBool>,
) -> Result<()> {
    crate::create_parent_dir(output)?;
    let args = build_two_pass_gif_args(input, output, ffmpeg);
    let _ = run_ffmpeg_to_completion(
        ffmpeg_path,
        &args,
        true,
        callbacks,
        abort_flag,
    )?;
    Ok(())
}

/// Runs second-pass video/animated-image encoding from a lossless first-pass file.
///
/// Returns the resolved output file path (with the codec's container extension applied).
pub fn encode_two_pass_video(
    ffmpeg_path: &Path,
    input: &Path,
    output: &Path,
    fps: u32,
    ffmpeg: &FFmpegOptions,
    callbacks: &RecorderCallbacks,
    abort_flag: Option<&AtomicBool>,
) -> Result<PathBuf> {
    let resolved_output = output.with_extension(ffmpeg.extension());
    crate::create_parent_dir(&resolved_output)?;
    let cmd = FfmpegCommandOptions {
        is_recording: false,
        is_lossless: false,
        input_path: Some(input.to_path_buf()),
        output_path: resolved_output.clone(),
        fps: fps.max(1),
        capture_area: PixelRect::default(),
        duration_secs: 0.0,
        draw_cursor: false,
        platform: CapturePlatform::current(),
        monitor_index: 0,
        screens: Vec::new(),
        x11_display: None,
        rawvideo_pixel_format: "bgra".into(),
        ffmpeg: ffmpeg.clone(),
    };
    let args = build_ffmpeg_args(&cmd, false)?;
    let _ = run_ffmpeg_to_completion(
        ffmpeg_path,
        &args,
        true,
        callbacks,
        abort_flag,
    )?;
    Ok(resolved_output)
}

/// How long a segment may take to end when the recording is paused. Nothing can abort that wait, so an FFmpeg that hangs
/// is killed then; after Stop there is no limit, as Abort ends it. Writing a segment out takes long by itself: an
/// encoder works off its queue, and `+faststart` rewrites the whole file.
const PAUSE_LIMIT: Duration = Duration::from_secs(600);

struct ProcessSummary {
    /// Why the screen frames stopped early. The segment is only usable when `complete`.
    capture_error: Option<String>,
    /// FFmpeg wrote the segment out.
    complete: bool,
    video_frames: u64,
    /// Frames ShareX wrote into FFmpeg's stdin, when it fed them.
    frames_fed: Option<u64>,
    /// The last [`LOG_TAIL_LINES`] lines FFmpeg wrote to stderr.
    stderr_log: String,
}

/// How many of FFmpeg's last stderr lines an error shows.
const LOG_TAIL_LINES: usize = 8;

impl ProcessSummary {
    /// A complete run that wrote `video_frames` frames, before the capture's own outcome is known.
    fn new(video_frames: u64, stderr_log: String) -> Self {
        Self { capture_error: None, complete: true, video_frames, frames_fed: None, stderr_log }
    }
}

/// Running FFmpeg child process with threaded stderr log/progress reader and shared stdin handle.
struct RunningFfmpeg {
    child: Child,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    reader_handle: Option<JoinHandle<ProcessSummary>>,
    feeder: Option<FrameFeeder>,
    rawvideo_mode: bool,
}

impl RunningFfmpeg {
    fn spawn(
        ffmpeg_path: &Path,
        args: &[String],
        track_progress: bool,
        rawvideo_mode: bool,
        callbacks: RecorderCallbacks,
        stdin: Stdio,
        shared_stdin: Arc<Mutex<Option<ChildStdin>>>,
    ) -> Result<Self> {
        // `ExternalCLIManager.Open`: `DebugHelper.WriteLine($"CLI: \"{psi.FileName}\" {psi.Arguments}")`.
        log::info!("{}", cli_log_line(ffmpeg_path, args));
        let mut child = crate::sys::console_command(ffmpeg_path)
            .args(args)
            .stdin(stdin)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("Failed to start FFmpeg ({})", ffmpeg_path.display()))?;

        let stdin = child.stdin.take();
        *shared_stdin.lock().unwrap() = stdin;

        let stderr = child.stderr.take();
        let reader_handle = thread::spawn(move || {
            let mut parser = FfmpegProgressParser::default();
            // Only the last lines go into an error; progress lines come all through a recording, so the rest is not kept.
            let mut log_tail: std::collections::VecDeque<String> = std::collections::VecDeque::with_capacity(LOG_TAIL_LINES + 1);
            let mut on_line = |line: &str| {
                log_tail.push_back(line.to_string());
                if log_tail.len() > LOG_TAIL_LINES {
                    log_tail.pop_front();
                }
                if let Some(pct) = parser.feed_line(line)
                    && track_progress
                {
                    callbacks.emit_encoding_progress(pct);
                }
            };
            if let Some(err) = stderr {
                let mut reader = BufReader::new(err);
                let mut buf = [0u8; 4096];
                // Bytes until the line is whole: a read can end in the middle of a character.
                let mut pending: Vec<u8> = Vec::new();
                let mut take = |line: &[u8]| {
                    let line = String::from_utf8_lossy(line);
                    if !line.trim().is_empty() {
                        on_line(line.trim());
                    }
                };
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    pending.extend_from_slice(&buf[..n]);
                    while let Some(pos) = pending.iter().position(|&b| b == b'\r' || b == b'\n') {
                        take(&pending[..pos]);
                        pending.drain(..=pos);
                    }
                }
                take(&pending);
            }
            ProcessSummary::new(parser.video_frames, Vec::from(log_tail).join("\n"))
        });

        Ok(Self {
            child,
            stdin: shared_stdin,
            reader_handle: Some(reader_handle),
            feeder: None,
            rawvideo_mode,
        })
    }

    /// Signals FFmpeg to stop gracefully (closing stdin in rawvideo pipe mode, or sending `q\n` otherwise).
    fn send_graceful_stop(&self) {
        if let Some(feeder) = &self.feeder {
            // The feeder owns stdin and closes it.
            feeder.end.store(true, Ordering::Release);
        }
        signal_stdin_stop(&self.stdin, self.rawvideo_mode);
    }

    /// Writes one raw BGRA frame to FFmpeg's stdin when running in Wayland rawvideo pipe mode.
    #[cfg(test)]
    fn write_raw_frame(&self, bgra: &[u8]) -> Result<()> {
        if !self.rawvideo_mode {
            bail!("Cannot write raw video frames when FFmpeg is not running in rawvideo pipe mode.");
        }
        let mut guard = self.stdin.lock().unwrap();
        let Some(stdin) = guard.as_mut() else {
            bail!("FFmpeg stdin pipe is already closed.");
        };
        stdin.write_all(bgra)?;
        Ok(())
    }

    /// Stops (when `send_stop` is true) and waits for FFmpeg to exit, killing it `limit` after it was told to stop.
    fn finish(
        mut self,
        send_stop: bool,
        limit: Option<Duration>,
        abort_flag: Option<&AtomicBool>,
        stop_flag: Option<&AtomicBool>,
    ) -> Result<ProcessSummary> {
        let mut stop_sent = false;
        let mut stop_deadline: Option<Instant> = None;

        if send_stop {
            self.send_graceful_stop();
            stop_sent = true;
            stop_deadline = limit.map(|limit| Instant::now() + limit);
        }

        let status = loop {
            if let Some(status) = self.child.try_wait()? {
                break status;
            }
            if abort_flag.is_some_and(|f| f.load(Ordering::Acquire)) {
                let _ = self.child.kill();
                let status = self.child.wait()?;
                let _ = self.stdin.lock().unwrap().take();
                if let Some(handle) = self.reader_handle.take() {
                    let _ = handle.join();
                }
                if let Some(feeder) = self.feeder.take() {
                    let _ = feeder.join();
                }
                let _ = status;
                bail!("Recording aborted.");
            }
            if !stop_sent && stop_flag.is_some_and(|f| f.load(Ordering::Acquire)) {
                self.send_graceful_stop();
                stop_sent = true;
                stop_deadline = limit.map(|limit| Instant::now() + limit);
            }
            if let Some(deadline) = stop_deadline
                && Instant::now() >= deadline
            {
                let _ = self.child.kill();
                break self.child.wait()?;
            }
            thread::sleep(Duration::from_millis(15));
        };

        let _ = self.stdin.lock().unwrap().take();
        // A capture error ends the input early; FFmpeg still writes out what it got.
        let fed = self.feeder.take().map(FrameFeeder::join);
        let frames_fed = fed.as_ref().map(|(frames, _)| *frames);
        let capture_error = fed
            .and_then(|(_, result)| result.err())
            .map(|err| format!("{err:#}"));
        let mut summary = self
            .reader_handle
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_else(|| ProcessSummary::new(0, String::new()));

        summary.capture_error = capture_error;
        summary.frames_fed = frames_fed;
        if !status.success() {
            // Without frames FFmpeg fails too; the earlier segments are still good.
            if summary.capture_error.is_some() {
                summary.complete = false;
                return Ok(summary);
            }
            let tail = &summary.stderr_log;
            bail!(
                "FFmpeg exited with status {}{}",
                status,
                if tail.is_empty() {
                    String::new()
                } else {
                    format!(":\n{tail}")
                }
            );
        }

        Ok(summary)
    }
}

fn signal_stdin_stop(shared_stdin: &Arc<Mutex<Option<ChildStdin>>>, rawvideo_mode: bool) {
    let mut guard = shared_stdin.lock().unwrap();
    if let Some(mut stdin) = guard.take() {
        if !rawvideo_mode {
            let _ = stdin.write_all(b"q\n");
            let _ = stdin.flush();
        }
        drop(stdin);
    }
}

/// The log line for running `ffmpeg_path` with `args`, as C# logs it: `CLI: "<path>" <arguments>`, an argument with
/// a space or a quote in it (or an empty one) in double quotes with its quotes escaped, as the C# argument string has
/// them.
fn cli_log_line<S: AsRef<str>>(ffmpeg_path: &Path, args: &[S]) -> String {
    let quoted: Vec<String> = args
        .iter()
        .map(|a| {
            let a = a.as_ref();
            if a.is_empty() || a.contains([' ', '\t', '"']) {
                format!("\"{}\"", a.replace('"', "\\\""))
            } else {
                a.to_string()
            }
        })
        .collect();
    format!("CLI: \"{}\" {}", ffmpeg_path.display(), quoted.join(" "))
}

fn run_ffmpeg_to_completion(
    ffmpeg_path: &Path,
    args: &[String],
    track_progress: bool,
    callbacks: &RecorderCallbacks,
    abort_flag: Option<&AtomicBool>,
) -> Result<ProcessSummary> {
    let shared_stdin = Arc::new(Mutex::new(None));
    // Nothing is ever written to a batch run (concat, second pass), and an open pipe would keep one that reads its
    // input from stdin waiting forever (#1784). Stopping it is a kill, by `abort_flag`.
    let running = RunningFfmpeg::spawn(
        ffmpeg_path,
        args,
        track_progress,
        false,
        callbacks.clone(),
        Stdio::null(),
        shared_stdin,
    )?;
    running.finish(false, None, abort_flag, None)
}

/// FFmpeg CLI screen recorder implementing [`RecorderBackend`].
///
/// Supports cross-platform inputs (`gdigrab`/`ddagrab`+`dshow`, `avfoundation`, `x11grab`+`pulse`/`alsa`,
/// and Wayland `rawvideo` stdin pipe mode), pause/resume via segment files + `ffmpeg -f concat`,
/// graceful `q\n` shutdown, and optional lossless first pass + second-pass encoding.
pub struct FfmpegRecorder {
    options: RecordingOptions,
    ffmpeg: FFmpegOptions,
    callbacks: RecorderCallbacks,
    ffmpeg_path: PathBuf,
    platform: CapturePlatform,
    two_pass: bool,
    x11_display: Option<String>,
    clock: RecordingClock,
    prepared: bool,
    started: bool,
    recording: bool,
    paused: bool,
    finished: bool,
    stop_requested: Arc<AtomicBool>,
    abort_requested: Arc<AtomicBool>,
    active_stdin: Arc<Mutex<Option<ChildStdin>>>,
    active_rawvideo: Arc<AtomicBool>,
    active_process: Option<(RunningFfmpeg, PathBuf)>,
    frame_source_opener: Option<FrameSourceOpener>,
    frame_source: Option<SharedFrameSource>,
    input_thread_queue: bool,
    window_size: Option<(u32, u32)>,
    capture_lost: Option<String>,
    completed_segments: Vec<PathBuf>,
    temp_files: Vec<PathBuf>,
    total_video_frames: u64,
    segment_index: usize,
}

impl FfmpegRecorder {
    /// Creates a new [`FfmpegRecorder`] using resolved defaults for the current platform.
    pub fn new(
        mut options: RecordingOptions,
        mut ffmpeg: FFmpegOptions,
        two_pass: bool,
        callbacks: RecorderCallbacks,
    ) -> Result<Self> {
        ffmpeg.fix_sources();
        validate_ffmpeg_recording(&options, &ffmpeg)?;
        options.output_path = options.output_path.with_extension(ffmpeg.extension());
        let ffmpeg_path = options.ffmpeg_path.clone();
        let platform = CapturePlatform::current();
        Ok(Self {
            options,
            ffmpeg,
            callbacks,
            ffmpeg_path,
            platform,
            two_pass,
            x11_display: None,
            clock: RecordingClock::new(),
            prepared: false,
            started: false,
            recording: false,
            paused: false,
            finished: false,
            stop_requested: Arc::new(AtomicBool::new(false)),
            abort_requested: Arc::new(AtomicBool::new(false)),
            active_stdin: Arc::new(Mutex::new(None)),
            active_rawvideo: Arc::new(AtomicBool::new(false)),
            active_process: None,
            frame_source_opener: None,
            frame_source: None,
            input_thread_queue: true,
            window_size: None,
            capture_lost: None,
            completed_segments: Vec::new(),
            temp_files: Vec::new(),
            total_video_frames: 0,
            segment_index: 0,
        })
    }

    /// Overrides the FFmpeg executable path.
    #[cfg(test)]
    pub fn with_ffmpeg_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.ffmpeg_path = path.into();
        self
    }

    /// Overrides the capture platform, for deterministic cross-platform tests.
    #[cfg(test)]
    pub fn with_platform(mut self, platform: CapturePlatform) -> Self {
        self.platform = platform;
        self
    }

    /// Overrides the X11 `DISPLAY` string used for `x11grab`.
    #[cfg(test)]
    pub fn with_x11_display(mut self, display: impl Into<String>) -> Self {
        self.x11_display = Some(display.into());
        self
    }

    /// Feeds FFmpeg's raw video input from `source` instead of opening one.
    #[cfg(test)]
    fn with_frame_source(mut self, source: Box<dyn RawFrameSource>) -> Self {
        self.frame_source = Some(Arc::new(Mutex::new(source)));
        self
    }

    /// Pushes a raw BGRA frame into FFmpeg's stdin when running in Wayland `rawvideo` pipe mode. Test-only: a recording
    /// feeds its frames through the frame feeder, which holds the stdin.
    #[cfg(test)]
    pub fn push_raw_frame(&self, bgra: &[u8]) -> Result<()> {
        let Some((proc, _)) = &self.active_process else {
            bail!("FFmpeg recorder is not currently recording a segment.");
        };
        proc.write_raw_frame(bgra)
    }

    fn encoder_info(&self) -> VideoEncoderInfo {
        VideoEncoderInfo {
            name: format!("FFmpeg ({})", video_codec_cli_name(self.ffmpeg.video_codec)),
            is_hardware_accelerated: is_hardware_video_codec(self.ffmpeg.video_codec),
            is_gpu_surface_aware: false,
        }
    }

    fn capture_rect(&self) -> PixelRect {
        match self.options.target {
            RecordingTarget::Region(r) => r,
            RecordingTarget::Window(_) => {
                // Known when ShareX captures the window itself; the grabbers get a fixed size.
                let (width, height) = self.window_size.unwrap_or((1280, 720));
                // Even where the codec needs it, as the app makes a region: custom commands take the area as it is.
                capture_size_rect(&self.ffmpeg, PixelRect::new(0, 0, width, height))
            }
        }
    }

    /// Whether the configured source makes FFmpeg read frames from stdin.
    fn wants_frames(&self) -> bool {
        self.ffmpeg.is_video_source_selected()
            && resolve_video_input(self.platform, &self.ffmpeg.video_source)
                == ResolvedVideoInput::RawVideoPipe
    }

    /// Whether the recording pass runs the user's commands (`build_ffmpeg_args`).
    fn runs_custom_commands(&self) -> bool {
        !self.two_pass
            && self.ffmpeg.use_custom_commands
            && !self.ffmpeg.custom_commands.trim().is_empty()
    }

    /// Takes a finished segment. A lost screen capture is logged, and nothing more is recorded after it.
    ///
    /// A segment that got no frames (a capture lost, or a stop, before the first one) is left out: it holds no video,
    /// and joining it to the others would fail the whole recording (#1784).
    fn keep_segment(&mut self, summary: ProcessSummary, seg_path: PathBuf) {
        self.total_video_frames = self.total_video_frames.saturating_add(summary.video_frames);
        let empty = summary.frames_fed == Some(0)
            || std::fs::metadata(&seg_path).is_ok_and(|m| m.len() == 0);
        if summary.complete && seg_path.is_file() && !empty {
            self.completed_segments.push(seg_path);
        } else if empty {
            log::warn!("Leaving out the empty recording segment {}", seg_path.display());
        }
        if let Some(err) = summary.capture_error {
            log::error!("FFmpeg recording ended early: {err}");
            self.callbacks.emit_diagnostic(format!("Recording ended early: {err}"));
            self.capture_lost = Some(err);
        }
    }

    /// A hidden temp file next to the output (`.<stem>.<tag>.<ext>`), removed with the other temp files.
    fn temp_sibling(&mut self, tag: &str) -> PathBuf {
        let ext = if self.two_pass {
            "mp4"
        } else {
            self.ffmpeg.extension()
        };
        let stem = self
            .options
            .output_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("recording");
        let parent = self
            .options
            .output_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let path = parent.join(format!(".{stem}.{tag}.{ext}"));
        self.temp_files.push(path.clone());
        path
    }

    fn next_segment_path(&mut self) -> PathBuf {
        let idx = self.segment_index;
        self.segment_index += 1;
        self.temp_sibling(&format!("seg{idx}"))
    }

    fn spawn_segment(&mut self) -> Result<()> {
        if self.capture_lost.is_some() {
            return Ok(());
        }
        let remaining_duration = if self.options.duration > Duration::ZERO {
            let elapsed = self.clock.elapsed();
            let remaining = self.options.duration.saturating_sub(elapsed);
            if remaining.is_zero() {
                self.stop_requested.store(true, Ordering::Release);
                return Ok(());
            }
            remaining.as_secs_f32()
        } else {
            0.0
        };
        let seg_path = self.next_segment_path();
        let cmd = FfmpegCommandOptions {
            is_recording: true,
            is_lossless: self.two_pass,
            input_path: None,
            output_path: seg_path.clone(),
            fps: self.options.frames_per_second,
            capture_area: self.capture_rect(),
            duration_secs: remaining_duration,
            draw_cursor: self.options.include_cursor,
            platform: self.platform,
            monitor_index: 0,
            screens: crate::sys::desktop_screens(),
            x11_display: self.x11_display.clone(),
            rawvideo_pixel_format: "bgra".into(),
            ffmpeg: self.ffmpeg.clone(),
        };
        #[cfg(target_os = "windows")]
        if self.ffmpeg.video_source.eq_ignore_ascii_case(FFmpegOptions::DEVICE_SCREEN_CAPTURE_RECORDER)
            && let Err(err) = crate::sys::windows::set_screen_capture_recorder(cmd.capture_area, cmd.draw_cursor)
        {
            self.callbacks.emit_diagnostic(format!("screen-capture-recorder could not be told the area: {err:#}"));
        }
        let mut args = build_ffmpeg_args(&cmd, false)?;
        // Custom commands are the user's own and run as written.
        if !self.input_thread_queue {
            args = without_input_thread_queue_size(args);
        }
        let rawvideo = uses_rawvideo_stdin_pipe(&cmd) && args_read_stdin(&args);
        self.active_rawvideo.store(rawvideo, Ordering::Release);
        let mut running = RunningFfmpeg::spawn(
            &self.ffmpeg_path,
            &args,
            false,
            rawvideo,
            self.callbacks.clone(),
            Stdio::piped(),
            self.active_stdin.clone(),
        )?;
        if rawvideo && let Some(source) = &self.frame_source {
            let stdin = self.active_stdin.lock().unwrap().take();
            let fed = stdin.context("FFmpeg has no input pipe.").and_then(|stdin| {
                FrameFeeder::spawn(
                    source.clone(),
                    stdin,
                    capture_size_rect(&self.ffmpeg, self.capture_rect()),
                    self.options.frames_per_second,
                    self.stop_requested.clone(),
                )
            });
            match fed {
                Ok(feeder) => running.feeder = Some(feeder),
                Err(err) => {
                    let _ = running.child.kill();
                    let _ = running.child.wait();
                    return Err(err);
                }
            }
        }
        self.active_process = Some((running, seg_path));
        Ok(())
    }

    fn cleanup_temp_files(&mut self, remove_output: bool) {
        for file in self.temp_files.drain(..) {
            if file != self.options.output_path {
                let _ = std::fs::remove_file(file);
            }
        }
        self.completed_segments.clear();
        if remove_output {
            let _ = std::fs::remove_file(&self.options.output_path);
        }
    }
}

impl Drop for FfmpegRecorder {
    fn drop(&mut self) {
        if let Some((mut proc, _)) = self.active_process.take() {
            let _ = proc.child.kill();
            let _ = proc.child.wait();
            if let Some(handle) = proc.reader_handle.take() {
                let _ = handle.join();
            }
            if let Some(feeder) = proc.feeder.take() {
                let _ = feeder.join();
            }
        }
        if !self.finished {
            self.cleanup_temp_files(self.abort_requested.load(Ordering::Acquire));
        }
    }
}

impl RecorderBackend for FfmpegRecorder {
    fn prepare(&mut self) -> Result<()> {
        validate_ffmpeg_recording(&self.options, &self.ffmpeg)?;
        crate::create_parent_dir(&self.options.output_path)?;
        // Opened before the countdown: the portal asks which screen to share here.
        if self.frame_source.is_none()
            && let Some(open) = self.frame_source_opener
            && self.wants_frames()
        {
            let (source, size) = open(&self.options)?;
            self.frame_source = Some(Arc::new(Mutex::new(source)));
            if matches!(self.options.target, RecordingTarget::Window(_)) {
                self.window_size = Some(size);
            }
        }
        // Not asked on Windows, whose arguments stay as C# writes them, or for custom commands.
        if self.platform != CapturePlatform::Windows && !self.runs_custom_commands() {
            self.input_thread_queue = !rejects_input_thread_queue_size(&self.ffmpeg_path);
        }
        self.prepared = true;
        Ok(())
    }

    fn start(&mut self) -> Result<()> {
        if !self.prepared {
            self.prepare()?;
        }
        if self.started {
            bail!("A recorder instance can only be started once.");
        }
        self.spawn_segment()?;
        self.clock.start(RecordingClock::now_ns());
        self.started = true;
        self.recording = true;
        Ok(())
    }

    fn pause(&mut self) -> Result<()> {
        if !self.started || self.finished || self.paused {
            return Ok(());
        }
        self.clock.pause();
        // Paused before the segment ends: its process is taken either way, so a segment that ends with an error still
        // leaves the recorder paused, and Resume starts the next one, instead of a stopped clock with no process.
        self.paused = true;
        if let Some((proc, seg_path)) = self.active_process.take() {
            let summary = proc.finish(
                true,
                Some(PAUSE_LIMIT),
                Some(&self.abort_requested),
                Some(&self.stop_requested),
            )?;
            self.keep_segment(summary, seg_path);
        }
        Ok(())
    }

    fn resume(&mut self, moved_region: Option<PixelRect>) -> Result<()> {
        if !self.started || self.finished || !self.paused {
            return Ok(());
        }
        if let Some(region) = moved_region {
            if region.width < 2 || region.height < 2 {
                bail!("Recording region must be at least 2 x 2 pixels.");
            }
            // As the other backends: the segments are joined with `-c copy`, so they keep the size and the target.
            self.options.validate_resume_region(region)?;
            self.options.target = RecordingTarget::Region(region);
        }
        self.spawn_segment()?;
        if self.active_process.is_some() {
            self.clock.resume();
        }
        self.paused = false;
        Ok(())
    }

    fn request_stop(&self) {
        self.stop_requested.store(true, Ordering::Release);
        signal_stdin_stop(
            &self.active_stdin,
            self.active_rawvideo.load(Ordering::Acquire),
        );
    }

    fn request_abort(&self) {
        crate::raise_abort(&self.abort_requested, &self.stop_requested);
        signal_stdin_stop(
            &self.active_stdin,
            self.active_rawvideo.load(Ordering::Acquire),
        );
    }

    fn abort_handle(&self) -> Option<crate::AbortHandle> {
        let (stdin, rawvideo) = (Arc::clone(&self.active_stdin), Arc::clone(&self.active_rawvideo));
        // The two-pass encode checks `abort` while FFmpeg runs and kills it.
        Some(crate::flag_abort_handle(&self.abort_requested, &self.stop_requested, move || {
            signal_stdin_stop(&stdin, rawvideo.load(Ordering::Acquire));
        }))
    }

    fn wait(&mut self) -> Result<RecordingResult> {
        if !self.prepared {
            bail!("The recorder has not been prepared.");
        }
        if !self.started {
            self.finished = true;
            self.cleanup_temp_files(true);
            bail!("Recording stopped before capture began.");
        }

        if let Some((proc, seg_path)) = self.active_process.take() {
            let already_stopping = self.stop_requested.load(Ordering::Acquire);
            let res = proc.finish(
                already_stopping,
                None,
                Some(&self.abort_requested),
                Some(&self.stop_requested),
            );
            match res {
                Ok(summary) => self.keep_segment(summary, seg_path),
                // The segments before it are whole: a recording that was paused keeps them.
                Err(err) if !self.completed_segments.is_empty() && !self.abort_requested.load(Ordering::Acquire) => {
                    self.callbacks.emit_diagnostic(format!("{err:#}"));
                }
                Err(err) => {
                    self.clock.stop();
                    self.recording = false;
                    self.paused = false;
                    self.finished = true;
                    self.cleanup_temp_files(true);
                    return Err(err);
                }
            }
        }

        self.clock.stop();
        self.recording = false;
        self.paused = false;

        if self.abort_requested.load(Ordering::Acquire) {
            self.finished = true;
            self.cleanup_temp_files(true);
            bail!("Recording aborted.");
        }

        if self.completed_segments.is_empty() {
            self.finished = true;
            self.cleanup_temp_files(true);
            match &self.capture_lost {
                Some(err) => bail!("{err}"),
                None => bail!("FFmpeg did not produce a recording output file."),
            }
        }

        let merged_path = if self.completed_segments.len() == 1 {
            self.completed_segments[0].clone()
        } else {
            let merged = self.temp_sibling("merged");
            if let Err(err) = concat_videos(
                &self.ffmpeg_path,
                &self.completed_segments,
                &merged,
                true,
                Some(&self.abort_requested),
            ) {
                self.finished = true;
                self.cleanup_temp_files(true);
                return Err(err);
            }
            merged
        };

        // An abort while the segments were joined: nothing is kept.
        if self.abort_requested.load(Ordering::Acquire) {
            self.finished = true;
            let _ = std::fs::remove_file(&merged_path);
            self.cleanup_temp_files(true);
            bail!("Recording aborted.");
        }

        if self.two_pass {
            let encode_res: Result<()> = if self.ffmpeg.video_codec == FFmpegVideoCodec::gif {
                encode_two_pass_gif(
                    &self.ffmpeg_path,
                    &merged_path,
                    &self.options.output_path,
                    &self.ffmpeg,
                    &self.callbacks,
                    Some(&self.abort_requested),
                )
            } else {
                encode_two_pass_video(
                    &self.ffmpeg_path,
                    &merged_path,
                    &self.options.output_path,
                    self.options.frames_per_second,
                    &self.ffmpeg,
                    &self.callbacks,
                    Some(&self.abort_requested),
                )
                .map(|written_path| {
                    self.options.output_path = written_path;
                })
            };
            if let Err(err) = encode_res {
                self.finished = true;
                self.cleanup_temp_files(true);
                return Err(err);
            }
        } else if merged_path != self.options.output_path {
            if self.options.output_path.exists() {
                let _ = std::fs::remove_file(&self.options.output_path);
            }
            if let Err(err) = std::fs::rename(&merged_path, &self.options.output_path) {
                std::fs::copy(&merged_path, &self.options.output_path)
                    .with_context(|| format!("Failed to finalize output ({err})"))?;
                let _ = std::fs::remove_file(&merged_path);
            }
        }

        self.finished = true;
        self.cleanup_temp_files(false);

        Ok(RecordingResult {
            output_path: self.options.output_path.clone(),
            duration: self.clock.elapsed(),
            video_frames: self.total_video_frames,
            dropped_video_frames: 0,
            audio_discontinuities: 0,
            encoder: self.encoder_info(),
        })
    }

    fn is_recording(&self) -> bool {
        // FFmpeg closes its log when it exits: by itself at the set duration, or because it failed.
        let runs = |(process, _): &(RunningFfmpeg, PathBuf)| process.reader_handle.as_ref().is_some_and(|log| !log.is_finished());
        self.recording && (self.paused || self.active_process.as_ref().is_some_and(runs))
    }

    fn is_paused(&self) -> bool {
        self.paused
    }

    fn elapsed(&self) -> Duration {
        self.clock.elapsed()
    }

    fn encoder(&self) -> Option<VideoEncoderInfo> {
        self.prepared.then(|| self.encoder_info())
    }
}

fn validate_ffmpeg_recording(options: &RecordingOptions, ffmpeg: &FFmpegOptions) -> Result<()> {
    options.validate_output_path()?;
    if !ffmpeg.is_source_selected() {
        bail!("Select at least one FFmpeg video or audio capture source.");
    }
    if ffmpeg.is_video_source_selected() {
        match options.target {
            RecordingTarget::Region(region) => {
                if region.width < 2 || region.height < 2 {
                    bail!("Select a recording region of at least 2 x 2 pixels.");
                }
            }
            RecordingTarget::Window(handle) => {
                if handle == 0 {
                    bail!("Select a valid window handle.");
                }
            }
        }
    }
    options.validate_fps()
}

/// Creates an FFmpeg CLI recorder backend (`ScreenRecordUseNative = false` or `SHAREX_BACKEND_RECORD=ffmpeg`) with
/// explicit two-pass encoding control (`TaskSettingsCapture.ScreenRecordTwoPassEncoding`).
pub fn create_ffmpeg_recorder_with_two_pass(
    options: RecordingOptions,
    ffmpeg: FFmpegOptions,
    two_pass: bool,
    callbacks: RecorderCallbacks,
) -> Result<Box<dyn RecorderBackend>> {
    let mut recorder = FfmpegRecorder::new(options, ffmpeg, two_pass, callbacks)?;
    recorder.frame_source_opener = Some(crate::sys::open_raw_frame_source);
    Ok(Box::new(recorder))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn the_command_line_is_logged_as_csharp_logs_it() {
        let args: Vec<String> = ["-f", "gdigrab", "-i", "desktop", "-filter", "a b", "", "say \"hi\"", "C:\\out dir\\x.mp4"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            cli_log_line(Path::new("ffmpeg.exe"), &args),
            r#"CLI: "ffmpeg.exe" -f gdigrab -i desktop -filter "a b" "" "say \"hi\"" "C:\out dir\x.mp4""#
        );
    }

    fn temp_dir(label: &str) -> PathBuf {
        sharex_test_support::temp_dir(format!("ffmpeg-{label}"))
    }

    fn base_cmd(platform: CapturePlatform) -> FfmpegCommandOptions {
        FfmpegCommandOptions {
            is_recording: true,
            is_lossless: false,
            input_path: None,
            output_path: PathBuf::from("/tmp/out.mp4"),
            fps: 30,
            capture_area: PixelRect::new(10, 20, 1281, 721),
            duration_secs: 0.0,
            draw_cursor: true,
            platform,
            monitor_index: 0,
            screens: Vec::new(),
            x11_display: Some(":0.0".into()),
            rawvideo_pixel_format: "bgra".into(),
            ffmpeg: FFmpegOptions::default(),
        }
    }

    #[test]
    fn ddagrab_takes_the_monitor_with_most_of_the_area() {
        let screens = [(PixelRect::new(1920, 0, 1920, 1080), false), (PixelRect::new(0, 0, 1920, 1080), true)];
        // The primary screen is output 0, whatever order the system lists them in.
        assert_eq!(screen_holding(&screens, PixelRect::new(100, 100, 200, 200)), Some((0, PixelRect::new(100, 100, 200, 200))));
        // Across two screens: the one with the larger part, only that part, on its own pixels.
        assert_eq!(screen_holding(&screens, PixelRect::new(1800, 50, 400, 100)), Some((1, PixelRect::new(0, 50, 280, 100))));
        // Off every screen: the primary, whole.
        assert_eq!(screen_holding(&screens, PixelRect::new(5000, 5000, 10, 10)), Some((0, PixelRect::new(0, 0, 1920, 1080))));
        assert_eq!(screen_holding(&[], PixelRect::new(0, 0, 10, 10)), None);
    }

    #[test]
    fn resolve_ffmpeg_path_prefers_override_then_tools_then_path() {
        // An override must be absolute on this platform: `/custom/...` has no drive on Windows, so
        // `absolute_path` (like `Path.GetFullPath`) puts it on the current drive.
        let custom = std::env::temp_dir().join("custom").join("bin").join("ffmpeg");
        let mut opts = FFmpegOptions {
            override_cli_path: true,
            cli_path: custom.to_string_lossy().into_owned(),
            ..FFmpegOptions::default()
        };
        let resolved = resolve_ffmpeg_path_with(
            &opts,
            Some(Path::new("/personal")),
            Some(Path::new("/app")),
            Os::Linux,
            Some(OsStr::new("/usr/bin")),
            |_| true,
        );
        assert_eq!(resolved, custom);

        opts.override_cli_path = false;
        let resolved_personal_tools = resolve_ffmpeg_path_with(
            &opts,
            Some(Path::new("/personal")),
            Some(Path::new("/app")),
            Os::Linux,
            Some(OsStr::new("/usr/bin")),
            |p| p == Path::new("/personal/Tools/ffmpeg"),
        );
        assert_eq!(resolved_personal_tools, PathBuf::from("/personal/Tools/ffmpeg"));

        let resolved_app_tools = resolve_ffmpeg_path_with(
            &opts,
            Some(Path::new("/personal")),
            Some(Path::new("/app")),
            Os::Windows,
            Some(OsStr::new("C:\\Windows")),
            |p| p == Path::new("/app/Tools/ffmpeg.exe"),
        );
        assert_eq!(resolved_app_tools, PathBuf::from("/app/Tools/ffmpeg.exe"));

        let path_env = std::env::join_paths(["/opt/bin", "/usr/local/bin"]).unwrap();
        let resolved_from_path = resolve_ffmpeg_path_with(
            &opts,
            Some(Path::new("/personal")),
            Some(Path::new("/app")),
            Os::MacOs,
            Some(&path_env),
            |p| p == Path::new("/usr/local/bin/ffmpeg"),
        );
        assert_eq!(resolved_from_path, PathBuf::from("/usr/local/bin/ffmpeg"));

        let fallback = resolve_ffmpeg_path_with(
            &opts,
            None,
            None,
            Os::Windows,
            None,
            |_| false,
        );
        assert_eq!(fallback, PathBuf::from("ffmpeg.exe"));
    }

    #[test]
    fn resolve_ffmpeg_path_macos_falls_back_to_homebrew_dirs_in_order() {
        let opts = FFmpegOptions::default();
        // Launchd's default PATH when started from Finder or the Dock on macOS (#1507).
        let launchd_path = std::env::join_paths(["/usr/bin", "/bin", "/usr/sbin", "/sbin"]).unwrap();

        // Tools folder wins over PATH and Homebrew.
        assert_eq!(
            resolve_ffmpeg_path_with(
                &opts,
                Some(Path::new("/personal")),
                Some(Path::new("/app")),
                Os::MacOs,
                Some(&launchd_path),
                |p| {
                    p == Path::new("/personal/Tools/ffmpeg")
                        || p == Path::new("/usr/bin/ffmpeg")
                        || p == Path::new("/opt/homebrew/bin/ffmpeg")
                        || p == Path::new("/usr/local/bin/ffmpeg")
                },
            ),
            PathBuf::from("/personal/Tools/ffmpeg")
        );

        // PATH wins over Homebrew fallback directories.
        let shell_path = std::env::join_paths(["/custom/path/bin", "/usr/bin"]).unwrap();
        assert_eq!(
            resolve_ffmpeg_path_with(
                &opts,
                Some(Path::new("/personal")),
                Some(Path::new("/app")),
                Os::MacOs,
                Some(&shell_path),
                |p| {
                    p == Path::new("/custom/path/bin/ffmpeg")
                        || p == Path::new("/opt/homebrew/bin/ffmpeg")
                        || p == Path::new("/usr/local/bin/ffmpeg")
                },
            ),
            PathBuf::from("/custom/path/bin/ffmpeg")
        );

        // Apple Silicon Homebrew (`/opt/homebrew/bin`) wins over Intel Homebrew (`/usr/local/bin`).
        assert_eq!(
            resolve_ffmpeg_path_with(
                &opts,
                Some(Path::new("/personal")),
                Some(Path::new("/app")),
                Os::MacOs,
                Some(&launchd_path),
                |p| {
                    p == Path::new("/opt/homebrew/bin/ffmpeg")
                        || p == Path::new("/usr/local/bin/ffmpeg")
                },
            ),
            PathBuf::from("/opt/homebrew/bin/ffmpeg")
        );

        // Intel Homebrew (`/usr/local/bin`) is used when `/opt/homebrew/bin/ffmpeg` is absent.
        assert_eq!(
            resolve_ffmpeg_path_with(
                &opts,
                Some(Path::new("/personal")),
                Some(Path::new("/app")),
                Os::MacOs,
                Some(&launchd_path),
                |p| p == Path::new("/usr/local/bin/ffmpeg"),
            ),
            PathBuf::from("/usr/local/bin/ffmpeg")
        );

        // Non-macOS platforms do not probe macOS Homebrew directories when absent from PATH.
        assert_eq!(
            resolve_ffmpeg_path_with(
                &opts,
                Some(Path::new("/personal")),
                Some(Path::new("/app")),
                Os::Linux,
                Some(&launchd_path),
                |p| {
                    p == Path::new("/opt/homebrew/bin/ffmpeg")
                        || p == Path::new("/usr/local/bin/ffmpeg")
                },
            ),
            PathBuf::from("ffmpeg")
        );
    }

    #[test]
    fn another_platforms_video_source_records_with_this_platforms_default() {
        use CapturePlatform::*;
        // The default config's gdigrab, and the other built-in desktop sources, off their own platform.
        let cases = [
            (Windows, "gdigrab", "gdigrab"),
            (Windows, "ddagrab", "ddagrab"),
            (Windows, "x11grab", "gdigrab"),
            (Windows, "rawvideo", "gdigrab"),
            (Windows, "avfoundation:1", "gdigrab"),
            (MacOs, "gdigrab", "avfoundation"),
            (MacOs, "DDAGrab", "avfoundation"),
            (MacOs, "x11grab", "avfoundation"),
            (MacOs, "avfoundation:1", "avfoundation:1"),
            (LinuxX11, "gdigrab", "x11grab"),
            (LinuxX11, "ddagrab", "x11grab"),
            (LinuxX11, "avfoundation", "x11grab"),
            (LinuxX11, "rawvideo", "rawvideo"),
            (LinuxWayland, "gdigrab", "rawvideo"),
            (LinuxWayland, "avfoundation:0", "rawvideo"),
            (LinuxWayland, "x11grab", "x11grab"),
        ];
        for (platform, saved, used) in cases {
            assert_eq!(effective_video_source(platform, saved), used, "{platform:?} {saved}");
        }
        // None and device names are kept: they are not built-in sources of any platform.
        for platform in [Windows, MacOs, LinuxX11, LinuxWayland] {
            assert_eq!(effective_video_source(platform, FFmpegOptions::DEVICE_NONE), FFmpegOptions::DEVICE_NONE);
            assert_eq!(effective_video_source(platform, "USB Camera"), "USB Camera");
        }
        assert_eq!(resolve_video_input(Windows, "USB Camera"), ResolvedVideoInput::Dshow);

        // A recording from the default config uses each platform's own input.
        let default_source = FFmpegOptions::default().video_source;
        assert_eq!(default_source, FFmpegOptions::DEVICE_GDI_GRAB);
        let input = |p| resolve_video_input(p, &default_source);
        assert_eq!(input(Windows), ResolvedVideoInput::GdiGrab);
        assert_eq!(input(MacOs), ResolvedVideoInput::AvFoundation);
        assert_eq!(input(LinuxX11), ResolvedVideoInput::X11Grab);
        assert_eq!(input(LinuxWayland), ResolvedVideoInput::RawVideoPipe);
        // A copied Linux config on Windows records the desktop instead of failing on x11grab.
        assert_eq!(resolve_video_input(Windows, "x11grab"), ResolvedVideoInput::GdiGrab);
        let mut x11 = base_cmd(LinuxX11);
        x11.ffmpeg.video_source = default_source.clone();
        let joined = format_cli_args(&build_ffmpeg_args(&x11, false).unwrap());
        assert!(joined.contains("-f x11grab") && !joined.contains("gdigrab"), "{joined}");
    }

    #[test]
    fn builds_platform_specific_capture_inputs() {
        // Windows gdigrab + dshow audio
        let mut win = base_cmd(CapturePlatform::Windows);
        win.ffmpeg.video_source = FFmpegOptions::DEVICE_GDI_GRAB.into();
        win.ffmpeg.audio_source = "Microphone (USB)".into();
        let args = build_ffmpeg_args(&win, false).unwrap();
        let joined = format_cli_args(&args);
        assert!(joined.contains("-f dshow"));
        assert!(joined.contains("-audio_buffer_size 80"));
        assert!(joined.contains("-f gdigrab"));
        assert!(joined.contains("-offset_x 10 -offset_y 20 -video_size 1280x720"));
        assert!(joined.contains("-draw_mouse 1 -i desktop"));

        // Windows ddagrab (non-NVENC adds hwdownload,format=bgra)
        let mut dda = base_cmd(CapturePlatform::Windows);
        dda.ffmpeg.video_source = FFmpegOptions::DEVICE_DDA_GRAB.into();
        dda.monitor_index = 1;
        let args = build_ffmpeg_args(&dda, false).unwrap();
        let joined = format_cli_args(&args);
        assert!(joined.contains("-f lavfi"));
        assert!(joined.contains("ddagrab=output_idx=1:draw_mouse=true:framerate=30:offset_x=10:offset_y=20:video_size=1280x720:output_fmt=bgra,hwdownload,format=bgra"));

        // With the screens known, ddagrab captures the monitor holding most of the area, at offsets on that monitor.
        dda.screens = vec![(PixelRect::new(-1920, 0, 1920, 1080), false), (PixelRect::new(0, 0, 2560, 1440), true)];
        dda.capture_area = PixelRect::new(-1000, 100, 801, 401);
        let joined = format_cli_args(&build_ffmpeg_args(&dda, false).unwrap());
        assert!(joined.contains("ddagrab=output_idx=1:draw_mouse=true:framerate=30:offset_x=920:offset_y=100:video_size=800x400:"), "{joined}");
        dda.screens.clear();
        dda.capture_area = base_cmd(CapturePlatform::Windows).capture_area;

        // Windows ddagrab with NVENC omits hwdownload
        dda.ffmpeg.video_codec = FFmpegVideoCodec::h264_nvenc;
        let nvenc_args = format_cli_args(&build_ffmpeg_args(&dda, false).unwrap());
        assert!(nvenc_args.contains("output_fmt=bgra"));
        assert!(!nvenc_args.contains("hwdownload"));

        // macOS avfoundation
        let mut mac = base_cmd(CapturePlatform::MacOs);
        mac.ffmpeg.video_source = DEVICE_AVFOUNDATION.into();
        mac.ffmpeg.audio_source = "avfoundation:1".into();
        let mac_args = format_cli_args(&build_ffmpeg_args(&mac, false).unwrap());
        assert!(mac_args.contains("-f avfoundation"));
        assert!(mac_args.contains("-capture_cursor 1 -i \"Capture screen 0:1\""));
        // A chosen device keeps its index.
        mac.ffmpeg.video_source = "avfoundation:2".into();
        let picked = build_ffmpeg_args(&mac, false).unwrap();
        assert!(picked.iter().any(|a| a == "2:1"), "{picked:?}");
        assert!(picked.iter().any(|a| a.starts_with("crop=")), "{picked:?}");
        // A camera's whole picture is recorded: the area is a part of the screen, and may be larger than the picture.
        mac.ffmpeg.video_source = "avfoundation:FaceTime HD Camera".into();
        let camera = build_ffmpeg_args(&mac, false).unwrap();
        assert!(camera.iter().any(|a| a == "FaceTime HD Camera:1"), "{camera:?}");
        assert!(!camera.iter().any(|a| a.starts_with("crop=")), "{camera:?}");
        mac.ffmpeg.video_source = "avfoundation:Capture screen 1".into();
        let screen = build_ffmpeg_args(&mac, false).unwrap();
        assert!(screen.iter().any(|a| a == "Capture screen 1:1") && screen.iter().any(|a| a.starts_with("crop=")), "{screen:?}");
        // Another screen goes by its own name, never by a bare index that a camera holds.
        mac.ffmpeg.video_source = "gdigrab".into();
        mac.ffmpeg.audio_source = FFmpegOptions::DEVICE_NONE.into();
        mac.monitor_index = 1;
        let second = build_ffmpeg_args(&mac, false).unwrap();
        assert!(second.iter().any(|a| a == "Capture screen 1:none"), "{second:?}");
        assert!(mac_args.contains("-vf crop=1280:720:10:20"));
        // With the displays known, the one holding the area is captured, cropped from its own corner.
        mac.screens = vec![(PixelRect::new(0, 0, 2880, 1800), true), (PixelRect::new(2880, 0, 3840, 2160), false)];
        mac.capture_area = PixelRect::new(2980, 50, 800, 600);
        let on_second = build_ffmpeg_args(&mac, false).unwrap();
        assert!(on_second.iter().any(|a| a == "Capture screen 1:none"), "{on_second:?}");
        assert!(on_second.iter().any(|a| a.contains("crop=trunc(iw*800/3840/2)*2:trunc(ih*600/2160/2)*2:iw*100/3840:ih*50/2160")), "{on_second:?}");

        // Linux X11 x11grab + pulse & alsa
        let mut x11 = base_cmd(CapturePlatform::LinuxX11);
        x11.ffmpeg.video_source = DEVICE_X11_GRAB.into();
        x11.ffmpeg.audio_source = "pulse".into();
        let x11_args = format_cli_args(&build_ffmpeg_args(&x11, false).unwrap());
        assert!(x11_args.contains("-f x11grab"));
        assert!(x11_args.contains("-i :0.0+10,20"));
        assert!(x11_args.contains("-f pulse -thread_queue_size 1024 -i default"));

        x11.ffmpeg.audio_source = "alsa:hw:0,0".into();
        let alsa_args = format_cli_args(&build_ffmpeg_args(&x11, false).unwrap());
        assert!(alsa_args.contains("-f alsa -thread_queue_size 1024 -i hw:0,0"));

        // Linux Wayland rawvideo stdin pipe + pulse audio
        let mut wayland = base_cmd(CapturePlatform::LinuxWayland);
        wayland.ffmpeg.video_source = DEVICE_RAWVIDEO_PIPE.into();
        wayland.ffmpeg.audio_source = "default".into();
        assert!(uses_rawvideo_stdin_pipe(&wayland));
        let wl_args = format_cli_args(&build_ffmpeg_args(&wayland, false).unwrap());
        assert!(wl_args.contains("-f rawvideo -pixel_format bgra -video_size 1280x720 -framerate 30 -i pipe:0"));
        assert!(wl_args.contains("-f pulse -thread_queue_size 1024 -i default"));
    }

    #[test]
    fn builds_args_for_every_video_and_audio_codec() {
        let video_cases: &[(FFmpegVideoCodec, &[&str], &str)] = &[
            (
                FFmpegVideoCodec::libx264,
                &["-c:v libx264", "-preset ultrafast", "-tune zerolatency", "-crf 28", "-pix_fmt yuv420p", "-movflags +faststart"],
                ".mp4",
            ),
            (
                FFmpegVideoCodec::libx265,
                &["-c:v libx265", "-crf 28", "-tag:v hvc1"],
                ".mp4",
            ),
            (
                FFmpegVideoCodec::libvpx,
                &["-c:v libvpx", "-deadline realtime", "-b:v 3000k", "-pix_fmt yuv420p"],
                ".webm",
            ),
            (
                FFmpegVideoCodec::libvpx_vp9,
                &["-c:v libvpx-vp9", "-deadline realtime", "-b:v 3000k"],
                ".webm",
            ),
            (FFmpegVideoCodec::libxvid, &["-c:v libxvid", "-qscale:v 10"], ".avi"),
            (
                FFmpegVideoCodec::h264_nvenc,
                &["-c:v h264_nvenc", "-preset p4", "-tune ll", "-b:v 3000k", "-movflags +faststart"],
                ".mp4",
            ),
            (
                FFmpegVideoCodec::hevc_nvenc,
                &["-c:v hevc_nvenc", "-preset p4", "-tune ll", "-tag:v hvc1"],
                ".mp4",
            ),
            (
                FFmpegVideoCodec::h264_amf,
                &["-c:v h264_amf", "-usage lowlatency", "-quality speed", "-b:v 3000k", "-pix_fmt yuv420p"],
                ".mp4",
            ),
            (
                FFmpegVideoCodec::hevc_amf,
                &["-c:v hevc_amf", "-usage lowlatency", "-tag:v hvc1"],
                ".mp4",
            ),
            (
                FFmpegVideoCodec::h264_qsv,
                &["-c:v h264_qsv", "-preset fast", "-b:v 3000k"],
                ".mp4",
            ),
            (
                FFmpegVideoCodec::hevc_qsv,
                &["-c:v hevc_qsv", "-preset fast", "-tag:v hvc1"],
                ".mp4",
            ),
            (FFmpegVideoCodec::gif, &["-c:v gif", "-r 30"], ".gif"),
            (
                FFmpegVideoCodec::libwebp,
                &["-c:v libwebp", "-lossless 0", "-preset default", "-loop 0"],
                ".webp",
            ),
            (FFmpegVideoCodec::apng, &["-f apng", "-plays 0"], ".apng"),
        ];

        for &(codec, expected_fragments, ext) in video_cases {
            let mut cmd = base_cmd(CapturePlatform::LinuxX11);
            cmd.ffmpeg.video_codec = codec;
            let joined = format_cli_args(&build_ffmpeg_args(&cmd, false).unwrap());
            for frag in expected_fragments {
                assert!(
                    joined.contains(frag),
                    "codec {codec:?}: expected `{frag}` in `{joined}`"
                );
            }
            assert!(
                joined.ends_with(ext),
                "codec {codec:?}: expected output ending `{ext}` in `{joined}`"
            );
        }

        // x264 target bitrate mode
        let mut x264_br = base_cmd(CapturePlatform::LinuxX11);
        x264_br.ffmpeg.x264_use_bitrate = true;
        x264_br.ffmpeg.x264_bitrate = 5500;
        let joined = format_cli_args(&build_ffmpeg_args(&x264_br, false).unwrap());
        assert!(joined.contains("-b:v 5500k"));
        assert!(!joined.contains("-crf"));

        // Audio codecs (video + audio)
        let audio_cases: &[(FFmpegAudioCodec, &str)] = &[
            (FFmpegAudioCodec::libvoaacenc, "-c:a aac -ac 2 -b:a 128k"),
            (FFmpegAudioCodec::libopus, "-c:a libopus -b:a 128k"),
            (FFmpegAudioCodec::libvorbis, "-c:a libvorbis -qscale:a 3"),
            (FFmpegAudioCodec::libmp3lame, "-c:a libmp3lame -qscale:a 4"),
        ];
        for &(codec, expected) in audio_cases {
            let mut cmd = base_cmd(CapturePlatform::LinuxX11);
            cmd.ffmpeg.audio_source = "pulse".into();
            cmd.ffmpeg.audio_codec = codec;
            let joined = format_cli_args(&build_ffmpeg_args(&cmd, false).unwrap());
            assert!(
                joined.contains(expected),
                "audio codec {codec:?}: expected `{expected}` in `{joined}`"
            );
        }
    }

    #[test]
    fn supports_user_args_and_custom_commands_placeholders() {
        let mut cmd = base_cmd(CapturePlatform::LinuxX11);
        cmd.duration_secs = 4.5;
        cmd.ffmpeg.user_args = r#"-vf "scale=1920:-2" -threads 4"#.into();
        let args = build_ffmpeg_args(&cmd, false).unwrap();
        assert!(args.windows(2).any(|w| w == ["-vf", "scale=1920:-2"]));
        assert!(args.windows(2).any(|w| w == ["-t", "4.5"]));

        let template = build_ffmpeg_custom_template(&cmd);
        assert!(template.contains("$fps$"));
        assert!(template.contains("$area_width$x$area_height$"));
        assert!(template.contains("$duration$"));
        assert!(template.contains("$output$"));

        cmd.ffmpeg.use_custom_commands = true;
        cmd.ffmpeg.custom_commands =
            "-framerate $FPS$ -video_size $area_width$x$area_height$ -draw_mouse $cursor$ -t $duration$ -y \"$output$\"".into();
        let custom_args = build_ffmpeg_args(&cmd, false).unwrap();
        assert_eq!(
            custom_args,
            vec![
                "-framerate",
                "30",
                "-video_size",
                "1281x721",
                "-draw_mouse",
                "1",
                "-t",
                "4.5",
                "-y",
                "/tmp/out.mp4"
            ]
        );
    }

    /// Custom arguments split as the C# app's `Process.Start` passes them (`CommandLineToArgvW` rules).
    #[test]
    fn custom_arguments_split_as_windows_command_lines_do() {
        assert_eq!(split_cli_args(r#"-i C:\Videos\in.mp4 -vf "drawtext=text='a b'""#), ["-i", r"C:\Videos\in.mp4", "-vf", "drawtext=text='a b'"]);
        assert_eq!(split_cli_args(r#""C:\My Videos\" -y"#), [r#"C:\My Videos" -y"#]);
        assert_eq!(split_cli_args(r#""C:\My Videos\\" -y"#), [r"C:\My Videos\", "-y"]);
        assert_eq!(split_cli_args(r#"a\\\"b "x""y" """#), [r#"a\"b"#, r#"x"y"#, ""]);
        for arg in ["plain", r"C:\My Videos\", r#"say "hi""#, r#"\\server\share\a b\"#, "", "it's"] {
            assert_eq!(split_cli_args(&format_cli_args(&[arg.to_string()])), [arg], "{arg}");
        }
    }

    /// `GetFFmpegArgs` quotes the output whatever it holds: `-y "output.mp4"` in the preview and `-y "$output$"` in
    /// the template, which still runs with the bare path once the quotes are split off.
    #[test]
    fn the_preview_and_the_template_quote_the_output_as_csharp_does() {
        let mut cmd = base_cmd(CapturePlatform::LinuxX11);
        let preview = build_ffmpeg_command_preview(&cmd);
        assert!(preview.ends_with(" -y \"/tmp/out.mp4\""), "{preview}");
        assert_eq!(split_cli_args(&preview), build_ffmpeg_args(&cmd, false).unwrap());

        let template = build_ffmpeg_custom_template(&cmd);
        assert!(template.ends_with(" -y \"$output$\""), "{template}");
        cmd.ffmpeg.use_custom_commands = true;
        cmd.ffmpeg.custom_commands = template;
        assert_eq!(build_ffmpeg_args(&cmd, false).unwrap().last().map(String::as_str), Some("/tmp/out.mp4"));

        assert_eq!(format_ffmpeg_args(&["-y".into(), "a \"b\".mp4".into()]), r#"-y "a \"b\".mp4""#);
        assert_eq!(format_ffmpeg_args(&["-i".into(), "in.mp4".into()]), "-i in.mp4");
    }

    /// The preview is the command itself, to copy or to start custom commands from: its switches keep plain hyphens
    /// (no non-breaking hyphen to steer where the box wraps: GPUI Kit keeps a switch whole, #1672).
    #[test]
    fn the_preview_keeps_plain_hyphens() {
        let mut win = base_cmd(CapturePlatform::Windows);
        win.ffmpeg.video_source = FFmpegOptions::DEVICE_GDI_GRAB.into();
        let preview = build_ffmpeg_command_preview(&win);
        assert!(preview.contains(" -draw_mouse "), "{preview}");
        assert!(!preview.contains(['\u{2011}', '\u{2060}', '\u{00AD}']), "{preview}");
    }

    #[test]
    fn builds_two_pass_gif_palette_and_concat_escaping() {
        let mut opts = FFmpegOptions {
            gif_stats_mode: FFmpegPaletteGenStatsMode::single,
            gif_dither: FFmpegPaletteUseDither::bayer,
            gif_bayer_scale: 3,
            ..FFmpegOptions::default()
        };
        let args = build_two_pass_gif_args(Path::new("in.mp4"), Path::new("out.gif"), &opts);
        assert_eq!(
            args,
            vec![
                "-i",
                "in.mp4",
                "-lavfi",
                "palettegen=stats_mode=single[palette],[0:v][palette]paletteuse=dither=bayer:bayer_scale=3:new=1",
                "-y",
                "out.gif",
            ]
        );

        opts.gif_stats_mode = FFmpegPaletteGenStatsMode::full;
        opts.gif_dither = FFmpegPaletteUseDither::sierra2_4a;
        let args2 = build_two_pass_gif_args(Path::new("in.mp4"), Path::new("out.gif"), &opts);
        assert_eq!(
            args2[3],
            "palettegen=stats_mode=full[palette],[0:v][palette]paletteuse=dither=sierra2_4a"
        );

        let list = format_concat_list(&[
            PathBuf::from("/tmp/it's a clip.mp4"),
            PathBuf::from("/tmp/part 2.mp4"),
        ])
        .unwrap();
        assert_eq!(
            list,
            "file '/tmp/it'\\''s a clip.mp4'\nfile '/tmp/part 2.mp4'"
        );
    }

    #[test]
    fn parses_stderr_progress_and_device_lists() {
        let mut parser = FfmpegProgressParser::default();
        assert_eq!(parser.feed_line("Press [q] to stop, [?] for help"), None);
        assert!(parser.started);
        assert_eq!(
            parser.feed_line("  Duration: 00:00:10.00, start: 0.000000, bitrate: 1200 kb/s"),
            None
        );
        assert_eq!(
            parser.feed_line("frame=  150 fps=60 q=28.0 size= 1024kB time=00:00:05.00 bitrate=1677.7kbits/s"),
            Some(50)
        );
        assert_eq!(parser.video_frames, 150);
        // Same percentage does not re-emit
        assert_eq!(
            parser.feed_line("frame=  151 fps=60 q=28.0 size= 1024kB time=00:00:05.01 bitrate=1677.7kbits/s"),
            None
        );
        assert_eq!(
            parser.feed_line("frame=  300 fps=60 q=28.0 size= 2048kB time=00:00:10.00 bitrate=1677.7kbits/s"),
            Some(100)
        );

        let dshow = r#"
[dshow @ 000001] "Integrated Webcam" (video)
[dshow @ 000001]   Alternative name "@device_pnp_..."
[dshow @ 000001] "Microphone (USB)" (audio)
[dshow @ 000001] "Capture Card" (audio, video)
[dshow @ 000001] "Broken Device" (none)
[dshow @ 000001] DirectShow video devices
[dshow @ 000001]  "screen-capture-recorder"
[dshow @ 000001] DirectShow audio devices
[dshow @ 000001]  "virtual-audio-capturer"
"#;
        let (v, a) = parse_dshow_devices(dshow);
        assert_eq!(v, vec!["Integrated Webcam", "Capture Card", "screen-capture-recorder"]);
        assert_eq!(a, vec!["Microphone (USB)", "Capture Card", "virtual-audio-capturer"]);

        let avf = r#"
[AVFoundation indev @ 0x1] AVFoundation video devices:
[AVFoundation indev @ 0x1] [0] FaceTime HD Camera
[AVFoundation indev @ 0x1] [1] Capture screen 0
[AVFoundation indev @ 0x1] AVFoundation audio devices:
[AVFoundation indev @ 0x1] [0] MacBook Pro Microphone
"#;
        let (av_v, av_a) = parse_avfoundation_devices(avf);
        assert_eq!(av_v, vec!["0: FaceTime HD Camera", "1: Capture screen 0"]);
        assert_eq!(av_a, vec!["0: MacBook Pro Microphone"]);
        assert_eq!(av_v.iter().map(|e| avfoundation_video_value(e)).collect::<Vec<_>>(), ["FaceTime HD Camera", "Capture screen 0"]);
        assert_eq!(avfoundation_video_value("2: Camera: front"), "2");
    }

    #[test]
    fn fake_ffmpeg_script_integration_pause_concat_and_two_pass() {
        // Skip on non-Unix shells where /bin/sh is unavailable (runs on Linux/macOS CI).
        if Os::current() == Os::Windows {
            return;
        }

        let dir = temp_dir("integration");
        let fake_ffmpeg = dir.join("fake-ffmpeg.sh");
        let log_file = dir.join("invocations.log");

        // Fake ffmpeg script:
        // - Logs every invocation to invocations.log
        // - For `-f concat`, copies concatenated marker into the last arg (output path)
        // - For `-i <file>` (two-pass), emits Duration + time progress lines to stderr and writes output
        // - For recording (x11grab / rawvideo), prints "Press [q] to stop", waits for 'q' or EOF on stdin, writes output
        let script = format!(
            r#"#!/bin/sh
echo "CALL: $*" >> "{log}"
out=""
for arg in "$@"; do
    out="$arg"
done
case " $* " in
    *" -f concat "*)
        printf "CONCAT_OK\n" > "$out"
        exit 0
        ;;
    *" -lavfi "*)
        echo "  Duration: 00:00:04.00, start: 0.000000, bitrate: 1000 kb/s" >&2
        echo "frame=   60 fps=30 time=00:00:02.00 bitrate=1000kbits/s" >&2
        echo "frame=  120 fps=30 time=00:00:04.00 bitrate=1000kbits/s" >&2
        printf "GIF89a_TWO_PASS" > "$out"
        exit 0
        ;;
    *)
        echo "Press [q] to stop, [?] for help" >&2
        echo "frame=   45 fps=30 time=00:00:01.50 bitrate=1000kbits/s" >&2
        # Wait until 'q' is sent or stdin closes
        while IFS= read -r line; do
            case "$line" in
                q*) break ;;
            esac
        done
        printf "SEG_DATA" > "$out"
        exit 0
        ;;
esac
"#,
            log = log_file.display()
        );
        std::fs::write(&fake_ffmpeg, script).unwrap();
        // Make script executable without cfg(unix) using chmod.
        let status = Command::new("chmod")
            .args(["+x", &fake_ffmpeg.to_string_lossy()])
            .status()
            .unwrap();
        assert!(status.success());

        let out_path = dir.join("final.gif");
        let progress_events: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let progress_clone = progress_events.clone();
        let callbacks = RecorderCallbacks {
            on_diagnostic: None,
            on_encoding_progress: Some(Arc::new(move |pct| {
                progress_clone.lock().unwrap().push(pct);
            })),
        };

        let opts = RecordingOptions {
            output_path: out_path.clone(),
            target: RecordingTarget::Region(PixelRect::new(0, 0, 640, 480)),
            frames_per_second: 15,
            ..RecordingOptions::default()
        };
        let ffmpeg_opts = FFmpegOptions {
            video_source: DEVICE_X11_GRAB.into(),
            video_codec: FFmpegVideoCodec::gif,
            ..FFmpegOptions::default()
        };

        let mut recorder = FfmpegRecorder::new(opts, ffmpeg_opts, true, callbacks)
            .unwrap()
            .with_ffmpeg_path(&fake_ffmpeg)
            .with_platform(CapturePlatform::LinuxX11)
            .with_x11_display(":99");

        recorder.prepare().unwrap();
        recorder.start().unwrap();
        assert!(recorder.is_recording());

        // Pause after segment 0, then resume with moved region for segment 1
        recorder.pause().unwrap();
        assert!(recorder.is_paused());
        recorder
            .resume(Some(PixelRect::new(100, 100, 640, 480)))
            .unwrap();
        assert!(!recorder.is_paused());

        recorder.request_stop();
        let result = recorder.wait().unwrap();

        assert_eq!(result.output_path, out_path);
        assert_eq!(std::fs::read(&out_path).unwrap(), b"GIF89a_TWO_PASS");
        assert!(result.video_frames >= 90);
        assert_eq!(result.encoder.name, "FFmpeg (gif)");

        let pcts = progress_events.lock().unwrap().clone();
        assert_eq!(pcts, vec![50, 100]);

        let calls = std::fs::read_to_string(&log_file).unwrap();
        assert!(calls.contains("-f x11grab"));
        assert!(calls.contains("-f concat"));
        assert!(calls.contains("-lavfi palettegen=stats_mode=full"));

        // Temp segment files should be cleaned up
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".seg") || name.contains(".merged") || name.contains(".concat"))
            .collect();
        assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fake_ffmpeg_rawvideo_pipe_and_abort_cleanup() {
        if Os::current() == Os::Windows {
            return;
        }
        let dir = temp_dir("rawvideo");
        let fake_ffmpeg = dir.join("fake-ffmpeg-raw.sh");
        let script = r#"#!/bin/sh
out=""
for arg in "$@"; do
    out="$arg"
done
# Read stdin until EOF and write byte count to output
bytes=$(wc -c)
printf "RAW_%s" "$(echo "$bytes" | tr -d ' ')" > "$out"
exit 0
"#;
        std::fs::write(&fake_ffmpeg, script).unwrap();
        assert!(Command::new("chmod")
            .args(["+x", &fake_ffmpeg.to_string_lossy()])
            .status()
            .unwrap()
            .success());

        let out_path = dir.join("wayland.webm");
        let opts = RecordingOptions {
            output_path: out_path.clone(),
            target: RecordingTarget::Region(PixelRect::new(0, 0, 4, 4)),
            frames_per_second: 30,
            ..RecordingOptions::default()
        };
        let ffmpeg_opts = FFmpegOptions {
            video_source: DEVICE_RAWVIDEO_PIPE.into(),
            video_codec: FFmpegVideoCodec::libvpx_vp9,
            ..FFmpegOptions::default()
        };

        let mut recorder =
            FfmpegRecorder::new(opts, ffmpeg_opts, false, RecorderCallbacks::default())
                .unwrap()
                .with_ffmpeg_path(&fake_ffmpeg)
                .with_platform(CapturePlatform::LinuxWayland);

        recorder.start().unwrap();
        recorder.push_raw_frame(&[0xAA; 4 * 4 * 4]).unwrap();
        recorder.request_stop();
        let res = recorder.wait().unwrap();
        assert_eq!(res.output_path, out_path);
        assert_eq!(std::fs::read(&out_path).unwrap(), b"RAW_64");

        // Abort path cleans up segments and does not leave an output file.
        let aborted_path = dir.join("aborted.webm");
        let abort_opts = RecordingOptions {
            output_path: aborted_path.clone(),
            target: RecordingTarget::Region(PixelRect::new(0, 0, 4, 4)),
            frames_per_second: 30,
            ..RecordingOptions::default()
        };
        let abort_ffmpeg = FFmpegOptions {
            video_source: DEVICE_RAWVIDEO_PIPE.into(),
            video_codec: FFmpegVideoCodec::libvpx_vp9,
            ..FFmpegOptions::default()
        };
        let mut aborted = FfmpegRecorder::new(
            abort_opts,
            abort_ffmpeg,
            false,
            RecorderCallbacks::default(),
        )
        .unwrap()
        .with_ffmpeg_path(&fake_ffmpeg)
        .with_platform(CapturePlatform::LinuxWayland);
        aborted.start().unwrap();
        aborted.push_raw_frame(&[0x55; 64]).unwrap();
        aborted.request_abort();
        assert!(aborted.wait().is_err());
        assert!(!aborted_path.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dshow_args_have_no_literal_embedded_quotes() {
        let mut win = base_cmd(CapturePlatform::Windows);
        win.ffmpeg.video_source = FFmpegOptions::DEVICE_GDI_GRAB.into();
        win.ffmpeg.audio_source = "Microphone (USB)".into();
        let args = build_ffmpeg_args(&win, false).unwrap();
        assert!(args.iter().any(|a| a == "audio=Microphone (USB)"));
        assert!(!args.iter().any(|a| a.contains('"')));
        let preview = format_cli_args(&args);
        assert!(preview.contains("\"audio=Microphone (USB)\""));
        assert!(!preview.contains("\\\""));

        win.ffmpeg.video_source = FFmpegOptions::DEVICE_SCREEN_CAPTURE_RECORDER.into();
        let dshow_args = build_ffmpeg_args(&win, false).unwrap();
        assert!(
            dshow_args
                .iter()
                .any(|a| a == "video=screen-capture-recorder:audio=Microphone (USB)")
        );
        assert!(!dshow_args.iter().any(|a| a.contains('"')));
    }

    #[test]
    fn two_pass_video_extension_matches_result_and_exhausted_duration_stops_on_resume() {
        if Os::current() == Os::Windows {
            return;
        }
        let dir = temp_dir("two-pass-ext");
        let fake_ffmpeg = dir.join("fake-ffmpeg-2p.sh");
        let log_file = dir.join("calls.log");
        let script = format!(
            r#"#!/bin/sh
echo "CALL: $*" >> "{log}"
out=""
for arg in "$@"; do
    out="$arg"
done
case " $* " in
    *" -c:v libvpx-vp9 "*)
        printf "WEBM_2P" > "$out"
        exit 0
        ;;
    *)
        while IFS= read -r line; do
            case "$line" in
                q*) break ;;
            esac
        done
        printf "LOSSLESS_SEG" > "$out"
        exit 0
        ;;
esac
"#,
            log = log_file.display()
        );
        std::fs::write(&fake_ffmpeg, script).unwrap();
        assert!(Command::new("chmod")
            .args(["+x", &fake_ffmpeg.to_string_lossy()])
            .status()
            .unwrap()
            .success());

        // Pass `.mp4` output path with VP9 codec (which writes `.webm`):
        // RecordingResult.output_path must match the actual written `.webm` file.
        let requested_path = dir.join("clip.mp4");
        let expected_path = dir.join("clip.webm");
        let opts = RecordingOptions {
            output_path: requested_path,
            target: RecordingTarget::Region(PixelRect::new(0, 0, 320, 240)),
            frames_per_second: 30,
            duration: Duration::from_millis(50),
            ..RecordingOptions::default()
        };
        let ffmpeg_opts = FFmpegOptions {
            video_source: DEVICE_X11_GRAB.into(),
            video_codec: FFmpegVideoCodec::libvpx_vp9,
            ..FFmpegOptions::default()
        };

        let mut recorder =
            FfmpegRecorder::new(opts, ffmpeg_opts, true, RecorderCallbacks::default())
                .unwrap()
                .with_ffmpeg_path(&fake_ffmpeg)
                .with_platform(CapturePlatform::LinuxX11)
                .with_x11_display(":99");

        recorder.start().unwrap();
        // Wait until the 50ms fixed duration is exhausted before pausing and resuming.
        thread::sleep(Duration::from_millis(70));
        recorder.pause().unwrap();
        // Resuming after fixed duration is exhausted must not spawn a second unbounded segment.
        recorder.resume(None).unwrap();
        assert!(recorder.active_process.is_none());

        let result = recorder.wait().unwrap();
        assert_eq!(result.output_path, expected_path);
        assert_eq!(std::fs::read(&expected_path).unwrap(), b"WEBM_2P");

        // Verify only 1 recording pass + 1 encode pass occurred (no second unbounded capture).
        let calls = std::fs::read_to_string(&log_file).unwrap();
        // Not counting the option probe of `prepare`.
        let passes = calls.lines().filter(|c| !c.contains("sharex-probe")).count();
        assert_eq!(passes, 2, "unexpected calls:\n{calls}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Hands out frames filled with a counter, then reports that nothing changed.
    struct CountingFrames(u8);

    impl RawFrameSource for CountingFrames {
        fn capture_frame(
            &mut self,
            _region: PixelRect,
            width: u32,
            height: u32,
            bgra: &mut [u8],
            _timeout: Duration,
            _stop: &Arc<AtomicBool>,
        ) -> Result<bool> {
            assert_eq!(bgra.len(), (width * height * 4) as usize);
            if self.0 >= 3 {
                return Ok(false);
            }
            self.0 += 1;
            bgra.fill(self.0);
            Ok(true)
        }
    }

    #[test]
    fn wayland_and_x11_record_the_default_setting_from_their_own_source() {
        let args = |platform| {
            let mut cmd = base_cmd(platform);
            cmd.ffmpeg.video_source = FFmpegOptions::default().video_source;
            build_ffmpeg_args(&cmd, false).unwrap()
        };
        let x11 = args(CapturePlatform::LinuxX11).join(" ");
        assert!(x11.contains("-f x11grab"), "{x11}");
        assert!(!x11.contains("gdigrab") && !x11.contains("dshow"), "{x11}");
        let wayland = args(CapturePlatform::LinuxWayland);
        assert!(args_read_stdin(&wayland), "{wayland:?}");
        assert!(!args_read_stdin(&args(CapturePlatform::LinuxX11)));

        // With audio, the pipe's end has to end the recording too.
        let with_audio = |platform| {
            let mut cmd = base_cmd(platform);
            cmd.ffmpeg.audio_source = DEVICE_PULSE_DEFAULT.into();
            build_ffmpeg_args(&cmd, false).unwrap()
        };
        assert!(with_audio(CapturePlatform::LinuxWayland).iter().any(|a| a == "-shortest"));
        assert!(!with_audio(CapturePlatform::LinuxX11).iter().any(|a| a == "-shortest"));
        assert!(!wayland.iter().any(|a| a == "-shortest"));
    }

    /// Copies stdin to the last argument when that is an absolute path (the output), so the option probe writes nothing.
    const COPY_STDIN_FFMPEG: &str = "#!/bin/sh\nfor out; do :; done\ncase \"$out\" in /*) cat > \"$out\" ;; esac\n";

    #[test]
    fn a_window_target_records_at_the_size_of_the_captured_window() {
        if sharex_session::Os::current() == Os::Windows {
            return;
        }
        let dir = temp_dir("window");
        let fake_ffmpeg = dir.join("ffmpeg");
        std::fs::write(&fake_ffmpeg, COPY_STDIN_FFMPEG).unwrap();
        assert!(Command::new("chmod")
            .args(["+x", &fake_ffmpeg.to_string_lossy()])
            .status()
            .unwrap()
            .success());

        let opts = RecordingOptions {
            output_path: dir.join("window.webm"),
            target: RecordingTarget::Window(1),
            frames_per_second: 30,
            ..RecordingOptions::default()
        };
        let ffmpeg_opts = FFmpegOptions {
            video_codec: FFmpegVideoCodec::libvpx_vp9,
            ..FFmpegOptions::default()
        };
        let mut recorder = FfmpegRecorder::new(opts, ffmpeg_opts, false, RecorderCallbacks::default())
            .unwrap()
            .with_ffmpeg_path(&fake_ffmpeg)
            .with_platform(CapturePlatform::LinuxWayland);
        recorder.frame_source_opener = Some(|_| Ok((Box::new(CountingFrames(0)), (641, 481))));
        recorder.prepare().unwrap();
        assert_eq!(recorder.capture_rect(), PixelRect::new(0, 0, 640, 480));
        within(Duration::from_secs(60), move || {
            recorder.start().unwrap();
            // Stopping before the first frame would leave an empty recording on a busy machine (#1808).
            frames_written(&recorder, 1);
            recorder.request_stop();
            recorder.wait().unwrap();
        });
    }

    /// Waits until the frame thread has written `frames` frames into FFmpeg's pipe, and fails instead of hanging.
    fn frames_written(recorder: &FfmpegRecorder, frames: u64) {
        let process = recorder.active_process.as_ref().expect("the recording has not started");
        let feeder = process.0.feeder.as_ref().expect("the recording has no frame thread");
        let deadline = Instant::now() + Duration::from_secs(30);
        while feeder.written.load(Ordering::Acquire) < frames {
            assert!(Instant::now() < deadline, "the frame thread did not write {frames} frames");
            // Counted again after it ended, since it may have written its last frames since the count above.
            let ended = feeder.handle.is_finished();
            let written = feeder.written.load(Ordering::Acquire);
            assert!(!ended || written >= frames, "the frame thread ended after writing {written} of {frames} frames");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Hands out the frames of `.0`, and says on its channel when it is asked for its `.2`-th frame.
    struct SignalsOnCall<S>(S, u32, u32, std::sync::mpsc::Sender<()>);

    impl<S: RawFrameSource> RawFrameSource for SignalsOnCall<S> {
        fn capture_frame(
            &mut self,
            region: PixelRect,
            width: u32,
            height: u32,
            bgra: &mut [u8],
            timeout: Duration,
            stop: &Arc<AtomicBool>,
        ) -> Result<bool> {
            self.1 = self.1.saturating_add(1);
            if self.1 == self.2 {
                let _ = self.3.send(());
            }
            self.0.capture_frame(region, width, height, bgra, timeout, stop)
        }
    }

    /// Hands out two frames, then fails as a screen capture that stopped being shared does, and says so on its channel.
    struct FailingFrames(u8, std::sync::mpsc::Sender<()>);

    impl RawFrameSource for FailingFrames {
        fn capture_frame(
            &mut self,
            _region: PixelRect,
            _width: u32,
            _height: u32,
            bgra: &mut [u8],
            _timeout: Duration,
            _stop: &Arc<AtomicBool>,
        ) -> Result<bool> {
            if self.0 >= 2 {
                let _ = self.1.send(());
                bail!("sharing stopped");
            }
            self.0 += 1;
            bgra.fill(self.0);
            Ok(true)
        }
    }

    #[test]
    fn a_lost_screen_capture_keeps_what_was_recorded() {
        if sharex_session::Os::current() == Os::Windows {
            return;
        }
        let dir = temp_dir("lost");
        let fake_ffmpeg = dir.join("ffmpeg");
        std::fs::write(&fake_ffmpeg, COPY_STDIN_FFMPEG).unwrap();
        assert!(Command::new("chmod")
            .args(["+x", &fake_ffmpeg.to_string_lossy()])
            .status()
            .unwrap()
            .success());

        let out_path = dir.join("lost.webm");
        let opts = RecordingOptions {
            output_path: out_path.clone(),
            target: RecordingTarget::Region(PixelRect::new(0, 0, 4, 4)),
            frames_per_second: 30,
            ..RecordingOptions::default()
        };
        let ffmpeg_opts = FFmpegOptions {
            video_codec: FFmpegVideoCodec::libvpx_vp9,
            ..FFmpegOptions::default()
        };
        let messages = Arc::new(Mutex::new(Vec::new()));
        let sink = messages.clone();
        let callbacks = RecorderCallbacks {
            on_diagnostic: Some(Arc::new(move |m| sink.lock().unwrap().push(m))),
            on_encoding_progress: None,
        };
        let (failed, capture_failed) = std::sync::mpsc::channel();
        let mut recorder = FfmpegRecorder::new(opts, ffmpeg_opts, false, callbacks)
            .unwrap()
            .with_ffmpeg_path(&fake_ffmpeg)
            .with_platform(CapturePlatform::LinuxWayland)
            .with_frame_source(Box::new(FailingFrames(0, failed)));
        within(Duration::from_secs(60), move || {
            recorder.start().unwrap();
            capture_failed
                .recv_timeout(Duration::from_secs(30))
                .expect("the frame source never failed");
            frame_thread_ended(&recorder);
            // Pausing and resuming after the loss must not start a segment that would fail the whole recording.
            recorder.pause().unwrap();
            recorder.resume(None).unwrap();
            recorder.request_stop();
            recorder.wait().unwrap();
        });

        assert!(!std::fs::read(&out_path).unwrap().is_empty());
        let messages = messages.lock().unwrap();
        assert!(messages.iter().any(|m| m.contains("sharing stopped")), "{messages:?}");
    }

    /// The frame thread ends right after the capture fails; pausing or stopping before that would count the error as
    /// the stop's own.
    fn frame_thread_ended(recorder: &FfmpegRecorder) {
        let feeder = &recorder.active_process.as_ref().unwrap().0.feeder;
        let deadline = Instant::now() + Duration::from_secs(30);
        while !feeder.as_ref().unwrap().handle.is_finished() {
            assert!(Instant::now() < deadline, "the frame thread did not end after the capture failed");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Hands out two frames, then says so on the channel and waits for the segment to end before failing, as a capture
    /// lost on a busy machine only after a pause does. Every later call fails at once, and the first says so too.
    struct LateFailingFrames(u8, std::sync::mpsc::Sender<()>);

    impl RawFrameSource for LateFailingFrames {
        fn capture_frame(
            &mut self,
            _region: PixelRect,
            _width: u32,
            _height: u32,
            bgra: &mut [u8],
            _timeout: Duration,
            stop: &Arc<AtomicBool>,
        ) -> Result<bool> {
            self.0 = self.0.saturating_add(1);
            if self.0 == 3 {
                let _ = self.1.send(());
                while !stop.load(Ordering::Acquire) {
                    thread::sleep(Duration::from_millis(5));
                }
            }
            if self.0 == 4 {
                let _ = self.1.send(());
            }
            if self.0 >= 3 {
                bail!("sharing stopped");
            }
            bgra.fill(self.0);
            Ok(true)
        }
    }

    /// The capture is lost only after the pause, so the next segment gets no frames at all (#1784).
    #[test]
    fn a_capture_lost_after_a_pause_keeps_the_first_segment() {
        if sharex_session::Os::current() == Os::Windows {
            return;
        }
        let dir = temp_dir("lost-late");
        let fake_ffmpeg = dir.join("ffmpeg");
        std::fs::write(&fake_ffmpeg, COPY_STDIN_FFMPEG).unwrap();
        assert!(Command::new("chmod")
            .args(["+x", &fake_ffmpeg.to_string_lossy()])
            .status()
            .unwrap()
            .success());

        let out_path = dir.join("lost.webm");
        let opts = RecordingOptions {
            output_path: out_path.clone(),
            target: RecordingTarget::Region(PixelRect::new(0, 0, 4, 4)),
            frames_per_second: 30,
            ..RecordingOptions::default()
        };
        let ffmpeg_opts = FFmpegOptions {
            video_codec: FFmpegVideoCodec::libvpx_vp9,
            ..FFmpegOptions::default()
        };
        let messages = Arc::new(Mutex::new(Vec::new()));
        let sink = messages.clone();
        let callbacks = RecorderCallbacks {
            on_diagnostic: Some(Arc::new(move |m| sink.lock().unwrap().push(m))),
            on_encoding_progress: None,
        };
        let (failed, capture_failed) = std::sync::mpsc::channel();
        let mut recorder = FfmpegRecorder::new(opts, ffmpeg_opts, false, callbacks)
            .unwrap()
            .with_ffmpeg_path(&fake_ffmpeg)
            .with_platform(CapturePlatform::LinuxWayland)
            .with_frame_source(Box::new(LateFailingFrames(0, failed)));
        within(Duration::from_secs(60), move || {
            let next_call = || capture_failed.recv_timeout(Duration::from_secs(30)).expect("no frame was asked for");
            recorder.start().unwrap();
            // Both frames are in; the capture has not failed yet.
            next_call();
            recorder.pause().unwrap();
            recorder.resume(None).unwrap();
            // The second segment loses the capture before its first frame.
            next_call();
            frame_thread_ended(&recorder);
            recorder.request_stop();
            recorder.wait().unwrap();
        });
        let messages = messages.lock().unwrap();
        assert!(messages.iter().any(|m| m.contains("sharing stopped")), "{messages:?}");

        // Only the first segment's two frames (4 x 4 BGRA): nothing was concatenated with an empty second segment.
        let bytes = std::fs::read(&out_path).unwrap();
        assert!(!bytes.is_empty());
        assert_eq!(bytes.len() % 64, 0);
    }

    /// Runs `body` on its own thread and fails the test when it takes longer than `limit`, instead of hanging CI.
    fn within(limit: Duration, body: impl FnOnce() + Send + 'static) {
        let (done, finished) = std::sync::mpsc::channel();
        let handle = thread::spawn(move || {
            body();
            let _ = done.send(());
        });
        match finished.recv_timeout(limit) {
            Ok(()) => handle.join().unwrap(),
            // The body panicked: report its panic.
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                if let Err(panic) = handle.join() {
                    std::panic::resume_unwind(panic);
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => panic!("still running after {limit:?}"),
        }
    }

    /// The raw video input gets frames at the recording's rate until the recording stops.
    #[test]
    fn the_raw_video_pipe_is_fed_screen_frames_until_stopped() {
        if sharex_session::Os::current() == Os::Windows {
            return;
        }
        let dir = temp_dir("feed");
        let fake_ffmpeg = dir.join("ffmpeg");
        // Copies stdin to the last argument, the output file.
        std::fs::write(&fake_ffmpeg, COPY_STDIN_FFMPEG).unwrap();
        assert!(Command::new("chmod")
            .args(["+x", &fake_ffmpeg.to_string_lossy()])
            .status()
            .unwrap()
            .success());

        // Well past the source's 3 frames, so the ones after them repeat the last.
        const ASKED_FOR: u32 = 8;
        let (asked, frames_asked_for) = std::sync::mpsc::channel();
        let out_path = dir.join("fed.webm");
        let opts = RecordingOptions {
            output_path: out_path.clone(),
            target: RecordingTarget::Region(PixelRect::new(0, 0, 5, 5)),
            frames_per_second: 30,
            ..RecordingOptions::default()
        };
        let ffmpeg_opts = FFmpegOptions {
            video_codec: FFmpegVideoCodec::libvpx_vp9,
            ..FFmpegOptions::default()
        };
        let mut recorder = FfmpegRecorder::new(opts, ffmpeg_opts, false, RecorderCallbacks::default())
            .unwrap()
            .with_ffmpeg_path(&fake_ffmpeg)
            .with_platform(CapturePlatform::LinuxWayland)
            .with_frame_source(Box::new(SignalsOnCall(CountingFrames(0), 0, ASKED_FOR, asked)));
        within(Duration::from_secs(60), move || {
            recorder.start().unwrap();
            // Waiting on the frame source rather than the clock: a busy machine runs the frame thread late (#1808).
            frames_asked_for
                .recv_timeout(Duration::from_secs(30))
                .expect("the frame thread stopped asking for frames");
            recorder.request_stop();
            recorder.wait().unwrap();
        });

        // 4 x 4 (5 x 5 made even) BGRA frames; the last one repeats while the screen does not change. By its 8th call
        // the frame thread has written a frame for each of the 7 before, so 5 is more than the source's 3 with room to
        // spare.
        let bytes = std::fs::read(&out_path).unwrap();
        assert_eq!(bytes.len() % 64, 0);
        assert!(bytes.len() / 64 >= 5, "{} frames", bytes.len() / 64);
        assert_eq!(bytes[0], 1);
        assert_eq!(bytes[bytes.len() - 1], 3);
    }

    /// Records two seconds with the default settings (`VideoSource` = `gdigrab`) in the current X11 or Wayland session,
    /// with a pause in the middle. Run with `--ignored` under Xvfb or a wlroots compositor.
    #[test]
    #[ignore = "needs a live X11 or Wayland session and FFmpeg"]
    fn live_ffmpeg_recording_from_the_default_source() {
        let dir = temp_dir("live");
        let out_path = dir.join("live.mp4");
        let opts = RecordingOptions {
            output_path: out_path.clone(),
            target: RecordingTarget::Region(PixelRect::new(10, 10, 321, 241)),
            frames_per_second: 30,
            ..RecordingOptions::default()
        };
        let mut recorder =
            create_ffmpeg_recorder_with_two_pass(opts, FFmpegOptions::default(), false, RecorderCallbacks::default()).unwrap();
        recorder.prepare().unwrap();
        recorder.start().unwrap();
        thread::sleep(Duration::from_secs(1));
        recorder.pause().unwrap();
        recorder.resume(None).unwrap();
        thread::sleep(Duration::from_secs(1));
        recorder.request_stop();
        recorder.wait().unwrap();
        let probe = Command::new("ffprobe")
            .args(["-v", "error", "-count_frames", "-show_entries", "stream=width,height,nb_read_frames,duration", "-of", "compact"])
            .arg(&out_path)
            .output()
            .unwrap();
        println!("{:?}: {}", CapturePlatform::current(), String::from_utf8_lossy(&probe.stdout).trim());
        assert!(std::fs::metadata(&out_path).unwrap().len() > 1000);
    }

    #[test]
    fn input_thread_queue_size_is_dropped_only_before_inputs() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let input = args(&[
            "-f", "x11grab", "-thread_queue_size", "1024", "-i", ":0", "-f", "pulse", "-thread_queue_size", "1024",
            "-i", "default", "-thread_queue_size", "8", "out.mp4",
        ]);
        assert_eq!(
            without_input_thread_queue_size(input),
            args(&["-f", "x11grab", "-i", ":0", "-f", "pulse", "-i", "default", "-thread_queue_size", "8", "out.mp4"])
        );
    }

    #[test]
    fn an_ffmpeg_that_refuses_input_thread_queue_size_is_detected() {
        if sharex_session::Os::current() == Os::Windows {
            return;
        }
        let dir = temp_dir("probe");
        let probe = |name: &str, message: &str| {
            let path = dir.join(name);
            std::fs::write(&path, format!("#!/bin/sh\necho '{message}' >&2\nexit 1\n")).unwrap();
            assert!(Command::new("chmod").args(["+x", &path.to_string_lossy()]).status().unwrap().success());
            rejects_input_thread_queue_size(&path)
        };
        assert!(probe("new", "Option thread_queue_size (...) cannot be applied to input url sharex-probe/missing"));
        assert!(!probe("old", "sharex-probe/missing: No such file or directory"));

        // The answer is remembered per path, and a probe that hangs is given up.
        std::fs::write(dir.join("new"), "#!/bin/sh\nexit 1\n").unwrap();
        assert!(rejects_input_thread_queue_size(&dir.join("new")));
        let hangs = dir.join("hangs");
        std::fs::write(&hangs, "#!/bin/sh\nexec sleep 30\n").unwrap();
        assert!(Command::new("chmod").args(["+x", &hangs.to_string_lossy()]).status().unwrap().success());
        assert_eq!(probe_input_thread_queue_size(&hangs, Duration::from_millis(100)), None);
    }
}
