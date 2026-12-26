//! Video converter (`ShareX.Tools/Tools/VideoConverter`): FFmpeg arguments for each encoder, the output path,
//! a conversion with progress that can be stopped, and what the converted file turned out to be. Port of
//! `VideoConverterViewModel.BuildArguments`, `TaskHelpers.RunVideoConversionAsync`, `FFmpegCLIManager` (progress and
//! `Close`) and `VideoConversionOutputInfo.FromFFmpegOutput`.

use anyhow::{Context, Result};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// `VideoConverterCodec`, in the settings' `ConverterVideoCodecs` order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    X264,
    X265,
    H264Nvenc,
    HevcNvenc,
    H264Amf,
    HevcAmf,
    H264Qsv,
    HevcQsv,
    Vp8,
    Vp9,
    Av1,
    Xvid,
    Gif,
    Webp,
    Apng,
}

impl Codec {
    pub const ALL: [Codec; 15] = [
        Codec::X264,
        Codec::X265,
        Codec::H264Nvenc,
        Codec::HevcNvenc,
        Codec::H264Amf,
        Codec::HevcAmf,
        Codec::H264Qsv,
        Codec::HevcQsv,
        Codec::Vp8,
        Codec::Vp9,
        Codec::Av1,
        Codec::Xvid,
        Codec::Gif,
        Codec::Webp,
        Codec::Apng,
    ];

    /// `VideoConverterViewModel.Codecs`' display names.
    pub fn display_name(self) -> &'static str {
        match self {
            Codec::X264 => "H.264 / x264",
            Codec::X265 => "H.265 / x265",
            Codec::H264Nvenc => "H.264 / NVENC",
            Codec::HevcNvenc => "HEVC / NVENC",
            Codec::H264Amf => "H.264 / AMF",
            Codec::HevcAmf => "HEVC / AMF",
            Codec::H264Qsv => "H.264 / Quick Sync",
            Codec::HevcQsv => "HEVC / Quick Sync",
            Codec::Vp8 => "VP8",
            Codec::Vp9 => "VP9",
            Codec::Av1 => "AV1",
            Codec::Xvid => "MPEG-4 / Xvid",
            Codec::Gif => "GIF",
            Codec::Webp => "WebP",
            Codec::Apng => "APNG",
        }
    }

    /// `GetFileExtension`.
    pub fn extension(self) -> &'static str {
        match self {
            Codec::Vp8 | Codec::Vp9 => "webm",
            Codec::Av1 => "mkv",
            Codec::Xvid => "avi",
            Codec::Gif => "gif",
            Codec::Webp => "webp",
            Codec::Apng => "apng",
            _ => "mp4",
        }
    }

    /// `ShowsQualityControls`: the animation formats have none.
    pub fn has_quality_controls(self) -> bool {
        !matches!(self, Codec::Gif | Codec::Webp | Codec::Apng)
    }

    /// `CanChooseRateControl`: constant quality or a target bitrate; the hardware encoders take a bitrate only.
    pub fn can_choose_rate_control(self) -> bool {
        matches!(self, Codec::X264 | Codec::X265 | Codec::Vp8 | Codec::Vp9 | Codec::Av1 | Codec::Xvid)
    }

    /// `QualityMinimum` and `QualityMaximum`.
    pub fn quality_range(self) -> (i32, i32) {
        match self {
            Codec::Vp8 => (4, 63),
            Codec::Vp9 | Codec::Av1 => (0, 63),
            Codec::Xvid => (1, 31),
            _ => (0, 51),
        }
    }
}

/// What a conversion is made of.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub input: PathBuf,
    pub codec: Codec,
    pub use_bitrate: bool,
    pub quality: i32,
    /// kb/s.
    pub bitrate: i32,
}

/// `OutputFilePath`: the folder and name, with the encoder's extension when the name has none; empty without both.
pub fn output_file_path(folder: &str, name: &str, codec: Codec) -> Option<PathBuf> {
    if folder.trim().is_empty() || name.trim().is_empty() {
        return None;
    }
    let path = Path::new(folder).join(name);
    // `Path.HasExtension`: a name ending in a point has none.
    let has_extension = Path::new(name).extension().is_some_and(|e| !e.is_empty());
    Some(if has_extension { path } else { path.with_extension(codec.extension()) })
}

/// `AnimationOnlyExtensions`: inputs without sound.
fn is_animation_only(input: &Path) -> bool {
    input.extension().and_then(|e| e.to_str()).is_some_and(|e| ["gif", "webp", "png", "apng"].iter().any(|a| e.eq_ignore_ascii_case(a)))
}

/// `BuildArguments`, as separate arguments (C# builds one quoted string).
pub fn build_args(s: &Settings, output: &Path) -> Vec<String> {
    let (min, max) = s.codec.quality_range();
    let quality = s.quality.clamp(min, max).to_string();
    let bitrate = format!("{}k", s.bitrate.max(0));
    let mut a: Vec<String> = crate::FFMPEG_LOCAL_INPUT.map(String::from).to_vec();
    a.extend(["-i".into(), s.input.to_string_lossy().into_owned()]);
    let mut push = |items: &[&str]| a.extend(items.iter().map(|x| x.to_string()));
    match s.codec {
        Codec::X264 => {
            push(&["-c:v", "libx264", "-preset", "medium"]);
            if s.use_bitrate { push(&["-b:v", &bitrate]) } else { push(&["-crf", &quality]) }
            push(&["-pix_fmt", "yuv420p", "-movflags", "+faststart"]);
        }
        Codec::X265 => {
            push(&["-c:v", "libx265", "-preset", "medium"]);
            if s.use_bitrate { push(&["-b:v", &bitrate]) } else { push(&["-crf", &quality]) }
        }
        Codec::H264Nvenc => push(&["-c:v", "h264_nvenc", "-preset", "p4", "-tune", "hq", "-profile:v", "high", "-b:v", &bitrate]),
        Codec::HevcNvenc => push(&["-c:v", "hevc_nvenc", "-preset", "p4", "-tune", "hq", "-profile:v", "main", "-b:v", &bitrate]),
        Codec::H264Amf => push(&["-c:v", "h264_amf", "-usage", "transcoding", "-profile", "main", "-quality", "balanced", "-b:v", &bitrate]),
        Codec::HevcAmf => push(&["-c:v", "hevc_amf", "-usage", "transcoding", "-profile", "main", "-quality", "balanced", "-b:v", &bitrate]),
        Codec::H264Qsv => push(&["-c:v", "h264_qsv", "-preset", "medium", "-b:v", &bitrate]),
        Codec::HevcQsv => push(&["-c:v", "hevc_qsv", "-preset", "medium", "-b:v", &bitrate]),
        Codec::Vp8 => {
            push(&["-c:v", "libvpx"]);
            if s.use_bitrate { push(&["-b:v", &bitrate]) } else { push(&["-crf", &quality, "-b:v", "100M"]) }
        }
        Codec::Vp9 => {
            push(&["-c:v", "libvpx-vp9"]);
            if s.use_bitrate { push(&["-b:v", &bitrate]) } else { push(&["-crf", &quality, "-b:v", "0"]) }
        }
        Codec::Av1 => {
            push(&["-c:v", "libsvtav1"]);
            if s.use_bitrate { push(&["-b:v", &bitrate]) } else { push(&["-crf", &quality]) }
        }
        Codec::Xvid => {
            push(&["-c:v", "libxvid"]);
            if s.use_bitrate { push(&["-b:v", &bitrate]) } else { push(&["-q:v", &quality]) }
        }
        Codec::Gif => push(&["-lavfi", "palettegen=stats_mode=full[palette],[0:v][palette]paletteuse=dither=sierra2_4a"]),
        Codec::Webp => push(&["-c:v", "libwebp", "-lossless", "0", "-preset", "default", "-loop", "0"]),
        Codec::Apng => push(&["-f", "apng", "-plays", "0"]),
    }
    if matches!(s.codec, Codec::X265 | Codec::HevcNvenc | Codec::HevcAmf | Codec::HevcQsv) {
        push(&["-tag:v", "hvc1"]);
    }
    if !is_animation_only(&s.input) {
        match s.codec {
            Codec::X264 | Codec::X265 | Codec::H264Nvenc | Codec::HevcNvenc | Codec::H264Amf | Codec::HevcAmf | Codec::H264Qsv | Codec::HevcQsv => {
                push(&["-c:a", "aac", "-b:a", "128k"])
            }
            Codec::Vp8 | Codec::Vp9 => push(&["-c:a", "libvorbis", "-q:a", "3"]),
            Codec::Av1 => push(&["-c:a", "libopus", "-b:a", "128k"]),
            Codec::Xvid => push(&["-c:a", "libmp3lame", "-q:a", "4"]),
            _ => {}
        }
    }
    a.push("-y".into());
    a.push(output.to_string_lossy().into_owned());
    a
}

/// `VideoConversionOutputInfo`: the converted file's size, average bitrate (kb/s) and size in pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct OutputInfo {
    pub file_size: u64,
    pub bitrate_kbps: Option<f64>,
    pub resolution: Option<(u32, u32)>,
}

/// `hh:mm:ss[.ff]` in seconds.
fn parse_clock(s: &str) -> Option<f64> {
    let mut parts = s.split(':');
    let h: f64 = parts.next()?.trim().parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    let sec_text: String = parts.next()?.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let sec: f64 = sec_text.parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + sec)
}

/// `FromFFmpegOutput`: the bitrate FFmpeg reports, else the size over the duration (GIF and APNG say `N/A`); the first
/// video stream's `WxH`.
pub fn parse_output_info(output: &str, file_size: u64) -> OutputInfo {
    let duration_line = output.lines().find(|l| l.contains("Duration:"));
    let reported = duration_line.and_then(|l| {
        let rest = &l[l.find("bitrate:")? + "bitrate:".len()..];
        let number: String = rest.trim_start().chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        let after = rest.trim_start()[number.len()..].trim_start();
        after.starts_with("kb/s").then(|| number.parse::<f64>().ok()).flatten()
    });
    let bitrate = reported.filter(|b| *b > 0.0).or_else(|| {
        let l = duration_line?;
        let seconds = parse_clock(l[l.find("Duration:")? + "Duration:".len()..].trim_start())?;
        (seconds > 0.0 && file_size > 0).then(|| file_size as f64 * 8.0 / 1000.0 / seconds)
    });
    let resolution = output.lines().filter(|l| l.contains("Stream #") && l.contains(": Video: ")).find_map(|l| {
        let rest = &l[l.find(": Video: ")?..];
        rest.match_indices(", ").find_map(|(i, _)| {
            let after = &rest[i + 2..];
            let w: String = after.chars().take_while(char::is_ascii_digit).collect();
            let after = after[w.len()..].strip_prefix('x')?;
            let h: String = after.chars().take_while(char::is_ascii_digit).collect();
            let (w, h) = (w.parse::<u32>().ok()?, h.parse::<u32>().ok()?);
            (w > 0 && h > 0).then_some((w, h))
        })
    });
    OutputInfo { file_size, bitrate_kbps: bitrate, resolution }
}

/// How a conversion ended (`VideoConversionResult`).
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Succeeded(Option<OutputInfo>),
    Stopped,
    /// FFmpeg's last output line.
    Failed(Option<String>),
}

/// `FFmpegCLIManager.UpdateEncodeProgress`: `Duration:` gives the length, `time=... bitrate=` how far it is.
#[derive(Debug, Default)]
pub struct Progress {
    duration: Option<f64>,
}

impl Progress {
    /// The percentage after `line`, when it reports one.
    pub fn feed(&mut self, line: &str) -> Option<f64> {
        if self.duration.is_none()
            && let Some(i) = line.find("Duration:")
        {
            self.duration = parse_clock(line[i + "Duration:".len()..].trim_start()).filter(|d| *d > 0.0);
            return None;
        }
        let i = line.find("time=")?;
        let rest = line[i + 5..].trim_start();
        let end = rest.find(char::is_whitespace)?;
        if !rest[end..].trim_start().starts_with("bitrate=") {
            return None;
        }
        let time = parse_clock(&rest[..end])?;
        Some((time / self.duration?) * 100.0)
    }
}

/// `RunVideoConversionAsync`: runs FFmpeg with `args`, reporting the percentage, until it ends or `stop` is set
/// (`Close`: `q` to FFmpeg, then a kill if it keeps going). `finished` runs as soon as FFmpeg succeeded (the folder
/// opens there), before the finished file's details are read with `ffmpeg -i`.
pub fn convert(ffmpeg: &Path, args: &[String], output: &Path, stop: Arc<AtomicBool>, mut progress: impl FnMut(f64), finished: impl FnOnce()) -> Result<Outcome> {
    let mut child = crate::sys::background_command(ffmpeg)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .context("starting FFmpeg")?;
    let mut stdin = child.stdin.take();
    let stderr = child.stderr.take().context("FFmpeg's output")?;
    // FFmpeg ends its progress lines with `\r`: read them as lines too.
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let reader = std::thread::spawn(move || {
        let mut reader = BufReader::new(stderr);
        let mut buf = Vec::new();
        let mut byte = [0u8; 1];
        while reader.read(&mut byte).map(|n| n > 0).unwrap_or(false) {
            if byte[0] == b'\n' || byte[0] == b'\r' {
                if !buf.is_empty() {
                    let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
                    buf.clear();
                }
            } else {
                buf.push(byte[0]);
            }
        }
        if !buf.is_empty() {
            let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
        }
    });
    let mut parser = Progress::default();
    let mut last_line = None;
    let mut stop_tries = 0;
    let status = loop {
        while let Ok(line) = rx.try_recv() {
            if let Some(p) = parser.feed(&line) {
                progress(p.clamp(0.0, 100.0));
            }
            if !line.trim().is_empty() {
                last_line = Some(line);
            }
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if stop.load(Ordering::Relaxed) && stop_tries < 3 {
            // `Close`: `q` twice, then the process is killed.
            stop_tries += 1;
            if stop_tries >= 3 {
                let _ = child.kill();
            } else if let Some(input) = stdin.as_mut() {
                let _ = input.write_all(b"q");
                let _ = input.flush();
            }
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    drop(stdin);
    let _ = reader.join();
    while let Ok(line) = rx.try_recv() {
        if !line.trim().is_empty() {
            last_line = Some(line);
        }
    }
    if stop.load(Ordering::Relaxed) {
        return Ok(Outcome::Stopped);
    }
    if !status.success() {
        return Ok(Outcome::Failed(last_line));
    }
    finished();
    let info = std::fs::metadata(output).ok().map(|m| m.len()).and_then(|size| {
        let report = crate::sys::background_command(ffmpeg).arg("-i").arg(output).output().ok()?;
        Some(parse_output_info(&String::from_utf8_lossy(&report.stderr), size))
    });
    Ok(Outcome::Succeeded(info))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(codec: Codec, use_bitrate: bool, input: &str) -> Settings {
        Settings { input: PathBuf::from(input), codec, use_bitrate, quality: 23, bitrate: 3000 }
    }

    fn joined(s: &Settings) -> String {
        build_args(s, Path::new("out.mp4")).join(" ")
    }

    #[test]
    fn arguments_match_build_arguments() {
        assert_eq!(
            joined(&settings(Codec::X264, false, "in.mov")),
            "-protocol_whitelist file,pipe -i in.mov -c:v libx264 -preset medium -crf 23 -pix_fmt yuv420p -movflags +faststart -c:a aac -b:a 128k -y out.mp4"
        );
        assert_eq!(joined(&settings(Codec::X265, true, "in.mov")), "-protocol_whitelist file,pipe -i in.mov -c:v libx265 -preset medium -b:v 3000k -tag:v hvc1 -c:a aac -b:a 128k -y out.mp4");
        assert_eq!(joined(&settings(Codec::Vp9, false, "in.mov")), "-protocol_whitelist file,pipe -i in.mov -c:v libvpx-vp9 -crf 23 -b:v 0 -c:a libvorbis -q:a 3 -y out.mp4");
        // VP8's quality starts at 4, Xvid's ends at 31.
        let mut vp8 = settings(Codec::Vp8, false, "in.mov");
        vp8.quality = 1;
        assert!(joined(&vp8).contains("-crf 4 -b:v 100M"));
        let mut xvid = settings(Codec::Xvid, false, "in.mov");
        xvid.quality = 40;
        assert!(joined(&xvid).contains("-q:v 31 -c:a libmp3lame -q:a 4"));
        // Animations get no audio encoder.
        assert_eq!(joined(&settings(Codec::X264, false, "in.GIF")), "-protocol_whitelist file,pipe -i in.GIF -c:v libx264 -preset medium -crf 23 -pix_fmt yuv420p -movflags +faststart -y out.mp4");
        assert_eq!(
            build_args(&settings(Codec::Gif, false, "in.mp4"), Path::new("o.gif"))[4..6],
            ["-lavfi".to_string(), "palettegen=stats_mode=full[palette],[0:v][palette]paletteuse=dither=sierra2_4a".to_string()]
        );
        assert!(joined(&settings(Codec::HevcNvenc, false, "in.mov")).contains("-profile:v main -b:v 3000k -tag:v hvc1"));
    }

    #[test]
    fn output_path_takes_the_encoder_extension() {
        assert_eq!(output_file_path("C:/v", "clip-output", Codec::Vp9), Some(PathBuf::from("C:/v").join("clip-output.webm")));
        assert_eq!(output_file_path("C:/v", "clip.mkv", Codec::Vp9), Some(PathBuf::from("C:/v").join("clip.mkv")));
        assert_eq!(output_file_path("", "clip", Codec::X264), None);
        assert_eq!(output_file_path("C:/v", " ", Codec::X264), None);
        assert_eq!(output_file_path("C:/v", "clip.", Codec::X264), Some(PathBuf::from("C:/v").join("clip.mp4")));
    }

    #[test]
    fn reads_the_converted_file() {
        let report = "  Duration: 00:00:10.00, start: 0.000000, bitrate: 1234 kb/s\n  Stream #0:0[0x1](und): Video: h264 (High) (avc1 / 0x31637661), yuv420p(progressive), 1280x720 [SAR 1:1 DAR 16:9], 30 fps";
        assert_eq!(parse_output_info(report, 5000), OutputInfo { file_size: 5000, bitrate_kbps: Some(1234.0), resolution: Some((1280, 720)) });
        // GIF: `bitrate: N/A`, worked out from the size.
        let gif = "  Duration: 00:00:02.00, start: 0.000000, bitrate: N/A\n  Stream #0:0: Video: gif, bgra, 320x240, 10 fps";
        let info = parse_output_info(gif, 250_000);
        assert_eq!(info.bitrate_kbps, Some(1000.0));
        assert_eq!(info.resolution, Some((320, 240)));
        assert_eq!(parse_output_info("nothing", 1), OutputInfo { file_size: 1, bitrate_kbps: None, resolution: None });
    }

    #[test]
    fn progress_follows_time_over_duration() {
        let mut p = Progress::default();
        assert_eq!(p.feed("  Duration: 00:01:40.00, start: 0.000000, bitrate: 900 kb/s"), None);
        assert_eq!(p.feed("frame=  942 fps=187 q=35.0 size=    3072kB time=00:00:25.00 bitrate= 660.5kbits/s speed=7.55x"), Some(25.0));
        assert_eq!(p.feed("frame= 10 fps=0.0 q=0.0 size= 0kB time=N/A bitrate=N/A"), None);
        assert_eq!(Progress::default().feed("time=00:00:01.00 bitrate=1"), None);
    }

    #[test]
    fn codec_rules() {
        assert!(!Codec::Gif.has_quality_controls() && Codec::H264Nvenc.has_quality_controls());
        assert!(Codec::Av1.can_choose_rate_control() && !Codec::H264Qsv.can_choose_rate_control());
        assert_eq!(Codec::Vp9.quality_range(), (0, 63));
        assert_eq!(Codec::Apng.extension(), "apng");
    }
}
